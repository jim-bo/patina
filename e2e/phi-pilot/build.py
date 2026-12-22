"""Build the 60 pilot slides: made-up identifiers in the pixels, and an answer key."""
import csv, glob, hashlib, json, os, random, sys
import numpy as np, tifffile
from PIL import Image, ImageDraw, ImageFont
from scipy import ndimage as nd
from fontTools.ttLib import TTFont
HERE = os.path.dirname(os.path.abspath(__file__)); ROOT = os.environ.get('PHI_PILOT', '/tmp/phi-pilot') + '/'; SRC, OUT = ROOT + 'src/', ROOT + 'slides/'
FONTS = []
for w in sorted(glob.glob(ROOT + 'fonts/*/files/*.woff')):
    t = w[:-5] + '.ttf'
    if not os.path.exists(t): f = TTFont(w); f.flavor = None; f.save(t)
    FONTS.append(t)
PRINT = '/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf'
# How much light each marker lets through, per colour channel, read off real marks on public slides.
INK = dict(black=(.14, .14, .17), blue=(.06, .32, .80), green=(.05, .48, .40), red=(.88, .10, .14), faint=(.72, .72, .75))
FIRST = 'Marigold Tobias Wilhelmina Cornelius Ottoline Barnaby Philippa Leopold Rosalind Ambrose'.split()
LAST = 'Quillfeather Thistlewood Penhaligon Brackenridge Fennimore Oakshott Winterbourne Larkspur Addlestone Merriweather'.split()

def identifiers(rng, n):
    out = []; kinds = ['name', 'record number', 'accession number', 'date of birth', 'initials and date']
    for i in range(n):
        k = kinds[i % 5]; f, l = rng.choice(FIRST), rng.choice(LAST); d = f'{rng.randint(1,12)}/{rng.randint(1,28)}/{rng.randint(1931,1999) if k == "date of birth" else rng.randint(2009,2024)}'
        out.append((k, dict(zip(kinds, (f'{l}, {f}', f'MRN {rng.randint(1000000, 9999999)}', f'S{rng.randint(10,24)}-{rng.randint(1000,49999)}', f'DOB {d}', f'{f[0]}{l[0]} {d}')))[k]))
    return out

def writing(text, height_mm, stroke_mm, um, rng, font=None, wobble=True):
    k = max(1, round(height_mm * 1000 / um / 260))  # drawn small, then enlarged smoothly
    m = drawn(text, height_mm, stroke_mm, um * k, rng, font, wobble)
    return np.clip(nd.zoom(m, k, order=1), 0, 1.15) if k > 1 else m

def drawn(text, height_mm, stroke_mm, um, rng, font, wobble):
    """A 0..1 mask of `text`, capitals `height_mm` tall, strokes about `stroke_mm` wide."""
    px = height_mm * 1000 / um; f = ImageFont.truetype(font or rng.choice(FONTS), 200)
    l, t, r, b = f.getbbox('H'); size = max(8, round(200 * px / (b - t))); f = ImageFont.truetype(f.path, size)
    probe = Image.new('L', (size * 2, size * 2)); ImageDraw.Draw(probe).text((size // 2, 0), 'l', 255, f)
    native = 2 * nd.distance_transform_edt(np.asarray(probe) > 128).max()
    grow = max(0, round((stroke_mm * 1000 / um - native) / 2)) if wobble else 0
    lines = text.split(' ') if wobble and len(text) > 8 else [text]   # people wrap long notes
    canvas = Image.new('L', (int(max(f.getlength(t) for t in lines) * 1.3) + size * 2, int(size * (1.6 + 1.05 * len(lines))))); d = ImageDraw.Draw(canvas)
    for row, line in enumerate(lines):
        x = rng.uniform(0, .3) * px if wobble else 0
        for ch in line:
            d.text((size // 2 + x, size * (.4 + 1.02 * row) + (rng.uniform(-.05, .05) * px if wobble else 0)), ch, 255, f, stroke_width=grow)
            x += f.getlength(ch) * (rng.uniform(.98, 1.08) if wobble else 1) + grow * .8
    m = np.asarray(canvas, np.float32) / 255
    if wobble:
        g = np.random.default_rng(rng.randrange(1 << 30)); s = size * .35
        yy, xx = np.mgrid[:m.shape[0], :m.shape[1]].astype(np.float32); k = max(1, int(s))
        def field():
            c = g.normal(size=(m.shape[0] // k + 3, m.shape[1] // k + 3)); z = nd.zoom(c, k, order=1)[:m.shape[0], :m.shape[1]]; return z * px * .035
        m = nd.map_coordinates(m, [yy + field(), xx + field()], order=1)
        dens = nd.zoom(g.uniform(.72, 1.12, (m.shape[0] // 24 + 3, m.shape[1] // 24 + 3)), 24, order=1)[:m.shape[0], :m.shape[1]]
        m = m * dens
        m = nd.rotate(m, rng.choice([0, 0, 90, 180, 270]) + rng.uniform(-9, 9), order=1)
    m = np.clip(m, 0, 1.15); ys, xs = np.where(m > .2); return m[ys.min():ys.max() + 1, xs.min():xs.max() + 1].astype(np.float32)

def tissue(a, k=16):
    s = a[::k, ::k].astype(np.int16); t = (s.max(2) - s.min(2) > 22) | (s.max(2) < 200); return nd.binary_dilation(nd.binary_opening(t), iterations=2)
def place(t, hw, want, rng, k=16):
    """A corner where the box's share of tissue is `want` ('glass' or 'tissue')."""
    h, w = hw[0] // k + 2, hw[1] // k + 2
    if h >= t.shape[0] or w >= t.shape[1]: return None
    c = np.pad(t.astype(np.int64), ((1, 0), (1, 0))).cumsum(0).cumsum(1); s = (c[h:, w:] - c[:-h, w:] - c[h:, :-w] + c[:-h, :-w]) / (h * w)
    ys, xs = np.where(s <= .01 if want == 'glass' else s >= .75)
    if not len(ys): return None
    i = rng.randrange(len(ys)); return ys[i] * k, xs[i] * k

def put_ink(a, m, y, x, ink):
    H, W = a.shape[:2]; y0, x0, y1, x1 = max(y, 0), max(x, 0), min(y + m.shape[0], H), min(x + m.shape[1], W)
    p = m[y0 - y:y1 - y, x0 - x:x1 - x, None]; T = np.array(INK[ink], np.float32)
    a[y0:y1, x0:x1] = np.clip(a[y0:y1, x0:x1] * np.exp(np.log(T) * p), 0, 255).astype(np.uint8)
    full = np.zeros((H, W), bool); full[y0:y1, x0:x1] = p[..., 0] > .35; return full

def sticker(a, text, um, rng):
    """A corner of a paper label at the left or right edge, with printed and handwritten lines."""
    mm = 1000 / um; H, W = a.shape[:2]; w, h = int(rng.uniform(6, 9) * mm), int(rng.uniform(8, 11) * mm); h = min(h, H - 20); w = min(w, W // 2)
    paper = np.array(rng.choice([(244, 243, 238), (250, 236, 150), (205, 226, 240)]), np.float32); L = np.ones((h, w, 3), np.float32) * paper
    ink = np.zeros((h, w), bool); y = int(.8 * mm)
    for i, (s, tall, font) in enumerate([('SURGICAL PATHOLOGY', .9, PRINT), (text, 1.5, None), ('Block A' + str(rng.randint(1, 9)), .9, PRINT)]):
        m = writing(s, tall, .25, um, rng, font or FONTS[i % len(FONTS)], wobble=False); m = m[:max(0, h - y), :max(0, w - int(.5 * mm))]
        x = int(.5 * mm); L[y:y + m.shape[0], x:x + m.shape[1]] *= (1 - .88 * m[..., None])
        if i == 1: ink[y:y + m.shape[0], x:x + m.shape[1]] = m > .4
        y += m.shape[0] + int(.7 * mm)
    L = nd.rotate(np.dstack([L, np.ones((h, w)) * 255, ink * 255.]), ang := rng.uniform(-5, 5), order=1)
    right = rng.random() < .5; h2, w2 = L.shape[:2]; h2 = min(h2, H); L = L[:h2]
    y = rng.randrange(0, H - h2 + 1); x = W - w2 + int(.8 * mm) if right else -int(.3 * mm)
    X0, X1 = max(0, x), min(W, x + w2); S = L[:, X0 - x:X1 - x]; al = (S[..., 3:4] / 255) * .985
    a[y:y + h2, X0:X1] = np.clip(a[y:y + h2, X0:X1] * (1 - al) + S[..., :3] * al, 0, 255).astype(np.uint8)
    full = np.zeros((H, W), bool); full[y:y + h2, X0:X1] = S[..., 4] > 128; return full

def save_rgb(p, a, um):
    with tifffile.TiffWriter(p, bigtiff=True) as t:
        i = 0
        while True:
            t.write(a, tile=(256, 256), compression='jpeg', compressionargs={'level': 90}, photometric='rgb', resolution=(1e4 / (um * 2**i), 1e4 / (um * 2**i)), resolutionunit='CENTIMETER', subfiletype=1 if i else 0, software=False, metadata=None)
            if max(a.shape[:2]) < 700: break
            a = half(a); i += 1
def half(a):
    h, w = a.shape[0] // 2 * 2, a.shape[1] // 2 * 2; b = a[:h, :w].astype(np.uint32)
    return ((b[::2, ::2] + b[1::2, ::2] + b[::2, 1::2] + b[1::2, 1::2] + 2) // 4).astype(a.dtype)
def save_mx(p, a, um):
    L = [a]
    while max(L[-1].shape[1:]) > 700: L.append(np.stack([half(c) for c in L[-1]]))
    with tifffile.TiffWriter(p, bigtiff=True, ome=True) as t:
        o = dict(tile=(256, 256), compression='zlib', photometric='minisblack')
        t.write(a, subifds=len(L) - 1, metadata=dict(axes='CYX', PhysicalSizeX=um, PhysicalSizeY=um, Channel=dict(Name=[f'Channel {i+1}' for i in range(len(a))])), software=False, **o)
        for b in L[1:]: t.write(b, subfiletype=1, **o)
