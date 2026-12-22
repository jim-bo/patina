"""The 60 slides: which source gets what."""
from build import *
os.makedirs(OUT, exist_ok=True); os.makedirs(OUT + '../key', exist_ok=True)
rng = random.Random(20261222); meta = {}
for p in glob.glob(SRC + '*.json'): j = json.load(open(p)); meta[j['slide']] = j
plan = json.load(open(HERE + '/plan.json'))
ids = identifiers(rng, 30); rng.shuffle(ids); rows = []
def load(s):
    j = meta[s]; p = SRC + s + ('.npz' if j['source'].startswith('htan') else '.tif')
    return (np.load(p)['a'] if p.endswith('npz') else tifffile.imread(p)), j
SPEC = ([('marker on glass', dict(want='glass', ink=c, h=h)) for c, h in (('black', 4), ('blue', 3.2), ('green', 4.5), ('black', 3), ('blue', 4))]
      + [('dark marker over tissue', dict(want='tissue', ink='black', h=h)) for h in (4, 3, 3.5, 4.5, 2.6)]
      + [('colour marker over tissue', dict(want='tissue', ink=c, h=h)) for c, h in (('red', 4), ('red', 3), ('blue', 3.5), ('blue', 3), ('green', 4))]
      + [('label edge in the scan', dict(sticker=1))] * 5
      + [('small, faint or cut off', d) for d in (dict(want='glass', ink='black', h=1.2, stroke=.2), dict(want='tissue', ink='blue', h=1.3, stroke=.2), dict(want='glass', ink='faint', h=3.2), dict(cut='top', ink='black', h=4), dict(cut='right', ink='blue', h=4))])
def done(sid, j, typ, a, mask, kind='', text='', detail=''):
    name = 'P' + hashlib.sha256(f'pilot-60:{sid}'.encode()).hexdigest()[:7].upper(); um = j['um']; mx = a.shape[0] < 20
    p = OUT + name + ('.ome.tif' if mx else '.tif'); (save_mx if mx else save_rgb)(p, a, um); box = ''
    if mask is not None:
        ys, xs = np.where(mask); box = [int(xs.min()), int(ys.min()), int(xs.max()) + 1, int(ys.max()) + 1]
        Image.fromarray(mask).save(f'{OUT}../key/{name}.png')
    rows.append(dict(slide=os.path.basename(p), planted='yes' if mask is not None else 'no', type=typ, kind=kind, text=text, detail=detail, box=json.dumps(box) if box else '', um_per_px=round(um, 3), source=j['source'], source_slide=j['slide'], source_id=j.get('series') or j.get('key') or 's3://camelyon-dataset'))
    print(name, typ, j['slide'][:20], text, flush=True)
pool = list(plan['planted'])
from concurrent.futures import ThreadPoolExecutor
def look(s): a, j = load(s); return tissue(a), a.shape[:2]
with ThreadPoolExecutor(4) as ex: SEEN = dict(zip(pool, ex.map(look, pool)))
print('sources read', flush=True)
order = sorted(range(25), key=lambda i: 0 if SPEC[i][1].get('want') == 'tissue' else 1)
for i in order:   # sources that suit the mark: enough glass or enough tissue
    typ, o = SPEC[i]; kind, text = ids[i]
    made = {}
    for s, shrink in [(s, z) for z in (1, .8, .65, .5) for s in list(pool)]:
        j = meta[s]; um = j['um']; (H, W) = SEEN[s][1]
        if o.get('sticker'): a = load(s)[0]; m = sticker(a, text, um, rng); break
        tall = o['h'] * shrink
        if shrink not in made: made[shrink] = writing(text, tall, o.get('stroke', rng.uniform(.4, .65)), 2.0, rng)
        ink = made[shrink]
        if o.get('cut'):
            if o['cut'] == 'top': ink = ink if ink.shape[1] > ink.shape[0] else np.rot90(ink).copy(); y, x = -int(ink.shape[0] * .45), rng.randrange(0, max(1, W - ink.shape[1]))
            else: y, x = rng.randrange(0, max(1, H - ink.shape[0])), W - int(ink.shape[1] * .4)
        else:
            q = place(SEEN[s][0], ink.shape, o['want'], rng)
            if q is None: continue
            y, x = q
        a = load(s)[0]; m = put_ink(a, ink, y, x, o['ink']); break
    else: raise SystemExit(f'no source for {SPEC[i]}')
    pool.remove(s); done(s, j, typ, a, m, kind, text, o.get('ink', 'paper label') + (f", {tall:.1f} mm" if 'h' in o else ''))
for n, s in enumerate(plan['mx_planted']):
    a, j = load(s); kind, text = ids[25 + n]; dark = n >= 3; ink = writing(text, rng.uniform(3, 4.5), .5, j['um'], rng); C, H, W = a.shape
    t = nd.binary_closing(a[0][::16, ::16] > np.percentile(a[0][::16, ::16], 60), iterations=2)
    y, x = place(t, ink.shape, 'tissue' if dark else rng.choice(['glass', 'tissue']), rng) or (rng.randrange(max(1, H - ink.shape[0])), rng.randrange(max(1, W - ink.shape[1])))
    ink = ink[:H - y, :W - x]; sl = np.s_[y:y + ink.shape[0], x:x + ink.shape[1]]
    for c in range(C):
        b = a[c].astype(np.float32); top = np.percentile(b[::8, ::8], 99); f = rng.uniform(.5, 1.6)
        b[sl] = b[sl] * (.06 ** ink) if dark else b[sl] + ink * top * f; a[c] = np.clip(b, 0, 65535).astype(np.uint16)
    m = np.zeros((H, W), bool); m[sl] = ink > .35; done(s, j, 'writing on multiplex', a, m, kind, text, 'darker than tissue' if dark else 'glows in every channel')
for typ, key in (('clean: nothing on the glass', 'none'), ('clean: nothing on the glass', 'mx_clean'), ('clean: rings, dots, arrows', 'marks'), ('clean: dye, folds, pigment', 'dye')):
    for s in plan[key]: a, j = load(s); done(s, j, typ, a, None)
rows.sort(key=lambda r: r['slide'])
with open(OUT + '../answer-key.csv', 'w', newline='') as f: w = csv.DictWriter(f, rows[0]); w.writeheader(); w.writerows(rows)
print(len(rows), sum(r['planted'] == 'yes' for r in rows))
