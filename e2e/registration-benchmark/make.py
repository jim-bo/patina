"""Make the pairs and their answers.

    A   one slide against a changed copy of itself: the answer is exact
    A2  H&E and multiplex already aligned by their authors, one of them moved:
        the answer is the authors' alignment plus a known move
    B   two slides that do not match: the only right answer is to refuse

Every answer is a file of points (moving_x, moving_y, fixed_x, fixed_y) in
full-resolution pixels, the corner of the image being (0, 0).

    python make.py [A|A2|B|pair id ...]

SHARD=2/6 makes the second of six shares of the pairs, for several machines.
"""
import json, os, sys
from concurrent.futures import ProcessPoolExecutor
import cv2, numpy as np, tifffile
from scipy.ndimage import map_coordinates

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.environ.get('REG_BENCH', '/tmp/registration-benchmark')
SEED = 20261223
POINTS = 300


def load(i):
    a = np.load(f'{ROOT}/src/{i}.npy')
    return a, json.load(open(f'{ROOT}/src/{i}.json'))


def save(path, a, um, names=None):
    if names:
        tifffile.imwrite(path, np.moveaxis(a, 2, 0), ome=True, tile=(512, 512), compression='zlib', photometric='minisblack',
                         metadata=dict(axes='CYX', Channel=dict(Name=names), PhysicalSizeX=um, PhysicalSizeY=um))
    else:
        tifffile.imwrite(path, a, ome=True, tile=(512, 512), compression='jpeg', compressionargs=dict(level=88), photometric='rgb',
                         metadata=dict(axes='YXS', PhysicalSizeX=um, PhysicalSizeY=um))


def tissue(a, fluorescence):
    """Tissue as a mask at 1/8 size."""
    s = cv2.resize(a, None, fx=1 / 8, fy=1 / 8, interpolation=cv2.INTER_AREA).astype(np.float32)
    if fluorescence:
        g = cv2.GaussianBlur(np.log1p(s[..., 0]), (0, 0), 4)
        g = cv2.normalize(g, None, 0, 255, cv2.NORM_MINMAX).astype(np.uint8)
        return cv2.threshold(g, 0, 1, cv2.THRESH_OTSU)[1] > 0
    # Stained is coloured: grey pen, dust and shadows do not count.
    g = cv2.GaussianBlur(s.max(2) - s.min(2), (0, 0), 2)
    return g > 18


def background(a, fluorescence):
    s = a[::16, ::16].reshape(-1, a.shape[2])
    return [float(v) for v in (np.percentile(s, 5, axis=0) if fluorescence else np.percentile(s, 99, axis=0))]


class Move:
    """Where each point of the moved copy came from on the original slide."""

    def __init__(self, rng, shape, um, turn=0.0, scale=1.0, shift=0.03, bend=0.0, reach=4000.0, tear=False, mirror=False):
        h, w = shape
        self.turn, self.scale = turn, scale
        c, s = np.cos(turn), np.sin(turn)
        self.m = np.array([[c, -s], [s, c]]) * scale
        if mirror:
            self.m = self.m @ np.diag([-1, 1])
        span = np.abs(np.linalg.inv(self.m)) @ [w, h]
        self.w, self.h = int(span[0] * 1.04), int(span[1] * 1.04)
        self.mid = np.array([self.w, self.h]) / 2
        self.to = np.array([w, h]) / 2 + rng.uniform(-shift, shift, 2) * [w, h]
        self.um = um
        # A smooth bend: random pushes on a coarse grid, joined by cubics.
        self.grid = None
        if bend:
            n = [int(np.ceil(v * um / reach)) + 5 for v in (h, w)]
            z = rng.normal(size=(2, *n))
            # Drawn at 32-pixel steps once, so the image and the answers use one field.
            yy, xx = np.mgrid[0:h // 32 + 3, 0:w // 32 + 3] * (32 * um / reach) + 1.5
            f = np.stack([map_coordinates(k, [yy, xx], order=3, mode='nearest') for k in z])
            f -= f.mean((1, 2), keepdims=True)
            self.grid = f * (bend / um / np.sqrt((f ** 2).sum(0)).max())
        self.tear = None
        if tear:
            t = rng.uniform(0, np.pi)
            n = np.array([np.cos(t), np.sin(t)])
            self.tear = dict(at=np.array([w, h]) * rng.uniform(.42, .58, 2), n=n, gap=rng.uniform(300, 700) / um,
                             slide=rng.uniform(-200, 200) / um, turn=np.radians(rng.uniform(1, 3)) * rng.choice([-1, 1]),
                             hole=np.array([w, h]) * rng.uniform(.3, .7, 2), radius=rng.uniform(700, 1300) / um)

    def __call__(self, p):
        q = (p - self.mid) @ self.m.T + self.to
        if self.tear:
            t = self.tear
            n, along = t['n'], np.array([-t['n'][1], t['n'][0]])
            far = (q - t['at']) @ n > 0
            c, s = np.cos(t['turn']), np.sin(t['turn'])
            back = (q - t['at'] - t['gap'] * n - t['slide'] * along) @ np.array([[c, -s], [s, c]]).T
            open_ = far & (back @ n < 0)
            q = np.where(far[..., None], back + t['at'], q)
            q[open_ | (((q - t['hole']) ** 2).sum(-1) < t['radius'] ** 2)] = np.nan
        if self.grid is not None:
            at = [np.nan_to_num(q[..., 1]) / 32, np.nan_to_num(q[..., 0]) / 32]
            q = q + np.stack([map_coordinates(g, at, order=1, mode='nearest') for g in self.grid], -1)
        return q

    def image(self, a, fill):
        out = np.empty((self.h, self.w, a.shape[2]), a.dtype)
        for y in range(0, self.h, 512):
            yy, xx = np.mgrid[y:min(y + 512, self.h), 0:self.w]
            q = self(np.stack([xx + .5, yy + .5], -1).astype(np.float64)) - .5
            q = np.nan_to_num(q, nan=-1e4).astype(np.float32)
            out[y:y + len(q)] = cv2.remap(a, q[..., 0], q[..., 1], cv2.INTER_CUBIC, borderMode=cv2.BORDER_CONSTANT, borderValue=fill)
        return out


def rescanned(a, rng, fluorescence):
    """Another scan of the same glass: other brightness, new noise (and new JPEG on saving)."""
    out = np.empty_like(a)
    gain = rng.uniform(.7, 1.0) if fluorescence else rng.uniform(.92, 1.0)
    for y in range(0, len(a), 512):  # in strips, to keep memory low
        b = a[y:y + 512].astype(np.float32)
        if fluorescence:
            b += rng.standard_normal(b.shape[:2] + (1,), np.float32) * np.sqrt(np.maximum(b, 1))
        else:
            b += rng.standard_normal(b.shape, np.float32) * 4
        out[y:y + 512] = np.clip(b * gain, 0, np.iinfo(a.dtype).max)
    return out


def other_stain(a, bg):
    """The H&E's own shapes in blue and brown, as an antibody stain has them."""
    out = np.empty_like(a)
    he = np.array([[.65, .70, .29], [.07, .99, .11]])
    he /= np.linalg.norm(he, axis=1, keepdims=True)
    brown = np.array([[.55, .66, .29], [.27, .57, .78]])
    for y in range(0, len(a), 512):
        od = -np.log(np.clip((a[y:y + 512].astype(np.float32) + 1) / (np.array(bg, np.float32) + 1), 1e-3, 1))
        dose = np.maximum(od.reshape(-1, 3) @ np.linalg.pinv(he).astype(np.float32), 0)
        dose[:, 0] *= .7
        dose[:, 1] = np.minimum(dose[:, 1] ** 2 * .6, 1.5)
        out[y:y + 512] = (np.exp(-dose @ brown.astype(np.float32)) * bg).reshape(od.shape)
    return out


def answers(move, mask, extra, rng, um):
    """Points in the tissue of both images, spread at random."""
    got = []
    for _ in range(40):
        p = rng.uniform(0, 1, (4000, 2)) * [move.w, move.h]
        q = move(p)
        i = np.nan_to_num(q / 8, nan=-1).astype(int)
        ok = (i >= 0).all(1) & (i[:, 0] < mask.shape[1]) & (i[:, 1] < mask.shape[0])
        ok[ok] = mask[i[ok, 1], i[ok, 0]]
        got.append(np.hstack([p, q])[ok])
        if sum(map(len, got)) >= POINTS:
            break
    v = np.vstack(got)[:POINTS]
    assert len(v) == POINTS, 'too little tissue'
    return np.hstack([v, extra(v[:, 2:])])


def write(out, move, a, um, mask, rng, fluorescence, names, extra=lambda q: q, stain=False, blur=0, blind_scale=False):
    fill = background(a, fluorescence)
    b = move.image(a, fill)
    if stain:
        b = other_stain(b, fill)
    if blur:
        b = cv2.GaussianBlur(b, (0, 0), blur)
    moving_um = um if blind_scale else um * move.scale
    save(out + '-moving.ome.tif', rescanned(b, rng, fluorescence), moving_um, names)
    v = answers(move, mask, extra, rng, um)
    # moving x y, fixed x y, and for A2 the same point on the unmoved image.
    np.savetxt(out + '.csv', v[:, [0, 1, 4, 5]], fmt='%.3f', delimiter=',', header='moving_x,moving_y,fixed_x,fixed_y', comments='')
    np.savetxt(out + '-unmoved.csv', v[:, 2:4], fmt='%.3f', delimiter=',', header='x,y', comments='')


def turn(rng, most=180):
    return float(np.radians(rng.uniform(-most, most)))


KINDS = {  # part A: what changes besides noise, brightness and a small shift
    'turned': lambda r: dict(turn=turn(r)),
    'other pixel size': lambda r: dict(turn=turn(r, 10), scale=float(r.choice([.7, .8, 1.25, 1.35, 1.5]))),
    'gentle bend': lambda r: dict(turn=turn(r, 15), bend=float(r.uniform(15, 40))),
    'strong bend': lambda r: dict(turn=turn(r, 15), bend=float(r.uniform(80, 200))),
    'torn': lambda r: dict(turn=turn(r, 15), tear=True),
    'other stain': lambda r: dict(turn=turn(r, 15), bend=float(r.uniform(5, 15))),
    'out of focus': lambda r: dict(turn=turn(r, 15), bend=float(r.uniform(5, 15))),
    'multiplex': lambda r: dict(turn=turn(r), bend=float(r.uniform(5, 40))),
}


def job(j):
    out = f'{ROOT}/pairs/{j["id"]}'
    if os.path.exists(out + '.json'):
        return json.load(open(out + '.json'))
    rng = np.random.default_rng([SEED, *map(ord, j['id'])])
    j |= dict(moving=j['id'] + '-moving.ome.tif', fixed=j['id'] + '-fixed.ome.tif')
    if j['part'] == 'A':
        a, s = load(j['slides'][0])
        f = s['group'] == 'mx'
        names = s['channels'][:3] if f else None
        kw = KINDS[j['kind']](rng)
        save(out + '-fixed.ome.tif', a, s['um'], names)
        extra = dict(stain=True) if j['kind'] == 'other stain' else dict(blur=float(rng.uniform(1.5, 3))) if j['kind'] == 'out of focus' else {}
        if j.get('blind_scale') or os.environ.get('PATINA_BLIND_SCALE') == '1':
            extra['blind_scale'] = True
        write(out, Move(rng, a.shape[:2], s['um'], **kw), a, s['um'], tissue(a, f), rng, f, names, **extra)
        j |= dict(change={k: round(v, 4) if isinstance(v, float) else v for k, v in (kw | extra).items()})
    elif j['part'] == 'A2':
        from aligned import PAIRS
        fixed, moving, um_f, um_m, names, m = PAIRS[j['slides'][0]]()
        to_fixed = lambda q: q @ m[:, :2].T + m[:, 2]  # noqa: E731
        kw = {'as aligned': lambda: dict(shift=0.0), 'turned': lambda: dict(turn=turn(rng)),
              'gentle bend': lambda: dict(turn=turn(rng, 15), bend=min(30.0, .01 * um_m * min(moving.shape[:2]))),
              'strong bend': lambda: dict(turn=turn(rng, 15), bend=min(150.0, .03 * um_m * min(moving.shape[:2])))}[j['kind']]()
        kw['reach'] = min(4000.0, um_m * min(moving.shape[:2]) / 2.5)
        save(out + '-fixed.ome.tif', fixed, um_f, names)
        # Only where the multiplex image has tissue too.
        mask = tissue(moving, False)
        yy, xx = np.nonzero(mask)
        i = (to_fixed(np.stack([xx, yy], 1) * 8 + 4.) / 8).astype(int)
        other = tissue(fixed, True)
        ok = (i >= 0).all(1) & (i[:, 0] < other.shape[1]) & (i[:, 1] < other.shape[0])
        ok[ok] = other[i[ok, 1], i[ok, 0]]
        mask[yy[~ok], xx[~ok]] = False
        move = Move(rng, moving.shape[:2], um_m, **kw)
        write(out, move, moving, um_m, mask, rng, False, None, to_fixed)
        # Where the unmoved H&E's corner lies on its new canvas: the consistency score needs it.
        j |= dict(um_fixed=um_f, canvas=(move.mid - move.to).tolist(), change={k: round(v, 4) if isinstance(v, float) else v for k, v in kw.items()})
    else:
        side = []
        for i in j['slides']:
            a, s = load(i)
            side.append((a, s['um'], s['channels'][:3] if s['group'] == 'mx' else None))
        if j['kind'] == 'mirrored':
            a, um, _ = side[0]
            mv = Move(rng, a.shape[:2], um, turn=turn(rng, 15), bend=20.0, mirror=True)
            side.append((rescanned(mv.image(a, background(a, False)), rng, False), um, None))
        if j['kind'] == 'round cores':
            side = [(core(a, um, rng), um, None) for a, um, _ in side]
        for (a, um, names), name in zip(side, ('fixed', 'moving')):
            save(f'{out}-{name}.ome.tif', a, um, names)
    json.dump(j, open(out + '.json', 'w'))
    print(j['id'], j['kind'], flush=True)
    return j


def core(a, um, rng, mm=1.6):
    """A round core from a part full of tissue, on clean glass."""
    r = int(mm * 500 / um)
    share = cv2.blur(tissue(a, False).astype(np.float32), (r // 4, r // 4))
    edge = r // 8 + 1
    share[:edge] = share[-edge:] = 0
    share[:, :edge] = share[:, -edge:] = 0
    yy, xx = np.nonzero(share >= share.max() - .02)
    k = rng.integers(len(yy))
    y, x = yy[k] * 8 - r, xx[k] * 8 - r
    pad = r // 3
    out = np.full((2 * (r + pad),) * 2 + (3,), background(a, False), np.uint8)
    cut = a[max(y, 0):y + 2 * r, max(x, 0):x + 2 * r]
    yy, xx = np.ogrid[:cut.shape[0], :cut.shape[1]]
    inside = (yy - r) ** 2 + (xx - r) ** 2 < r * r
    out[pad:pad + cut.shape[0], pad:pad + cut.shape[1]][inside] = cut[inside]
    return out


def plan():
    S = json.load(open(HERE + '/sources.json'))
    ids = lambda g: [s['id'] for s in S if s['group'] == g]  # noqa: E731
    he, mx, people, donor, colon = map(ids, ('he', 'mx', 'people', 'donor', 'colon'))
    J = []
    # Every kind gets normal and tumour slides: deal them out in turn.
    dealt = np.random.default_rng(SEED).permutation(he[:21]).tolist() + np.random.default_rng(SEED).permutation(he[21:]).tolist()
    kinds = list(KINDS)
    for n, i in enumerate(dealt):
        J.append(dict(id=f'A{n + 1:02d}', part='A', kind=kinds[n % 7], slides=[i]))
    for n, i in enumerate(mx[:5]):
        J.append(dict(id=f'A{n + 36}', part='A', kind='multiplex', slides=[i]))
    B = [('same organ, two people', p) for p in zip(people[::2], people[1::2])]
    B += [('mirrored', (i,)) for i in dealt[1::4][:8]]
    B += [('round cores', p) for p in zip(he[21::2], he[22::2])] + [('round cores', (he[10], he[11]))]
    B += [('one donor, two samples', p) for p in zip(donor[::2], donor[1::2])]
    B += [('H&E and multiplex, two people', p) for p in zip(mx[5:], colon)]
    J += [dict(id=f'B{n + 1:02d}', part='B', kind=k, slides=list(p)) for n, (k, p) in enumerate(B)]
    n = 0
    for name in ('phenocycler', 'orion-tile', 'orion-whole'):
        for k in ('as aligned', 'turned', 'gentle bend', 'strong bend'):
            n += 1
            J.append(dict(id=f'M{n:02d}', part='A2', kind=k, slides=[name]))
    return J


def chosen(names):
    """The planned pairs called for by id or part (all without names), and of those this machine's share."""
    J = [j for j in plan() if not names or j['id'] in names or j['part'] in names]
    k, n = map(int, os.environ.get('SHARD', '1/1').split('/'))
    # Part A2 stays together: its score compares a moved pair with the unmoved one.
    return [j for i, j in enumerate(J) if (0 if j['part'] == 'A2' else i % n) == k - 1]


if __name__ == '__main__':
    os.makedirs(ROOT + '/pairs', exist_ok=True)
    J = chosen(sys.argv[1:])
    cv2.setNumThreads(1)
    with ProcessPoolExecutor(3) as ex:
        list(ex.map(job, J))
