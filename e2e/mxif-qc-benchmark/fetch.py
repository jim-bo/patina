"""python fetch.py [SLIDE ...]   (all ten by default)

Per slide: the outlines, all eight bands at 4 µm a pixel, and up to 70 areas of
333 x 333 µm at full detail (0.5 µm a pixel, all bands):
- 40 `plain` areas, at random in the tissue, touching no outline. They come in
  pairs side by side, because a pair costs Zenodo one request instead of two
- up to 30 `outlined` areas, each on one outline that IMMUcan's operators drew
Which areas is fixed by the slide's name, so everybody gets the same ones.
"""
import collections, concurrent.futures as cf, csv, io, json, os, sys, zlib
import numpy as np, tifffile
from PIL import Image, ImageDraw
from scipy import ndimage as nd
from remote import ROOT, SLIDES, Remote, members, small

SIDE, PLAIN, OUTLINED = 666, 40, 30


def outlines(slide, files):
    p = f"{ROOT}/{slide}.csv"
    if not os.path.exists(p):
        open(p, "wb").write(small(slide, next(v for k, v in files.items() if k.endswith("excluded_regions.csv"))))
    got = collections.OrderedDict()
    for r in csv.DictReader(open(p)):
        got.setdefault(r["id"], []).append((float(r["x"]), float(r["y"])))
    return got


def filled(shape, points, d):
    im = Image.new("1", shape[::-1])
    ImageDraw.Draw(im).polygon([(x / d, y / d) for x, y in points], fill=1, outline=1)
    return np.asarray(im)


def tissue(low):
    """Texture of the nuclear stain and the autofluorescence, from 4 µm a pixel. Glass, haze and glow are smooth."""
    from skimage.filters import threshold_otsu

    H, W = low.shape[1:]
    scan = nd.binary_erosion(nd.binary_opening(low[7, ::4, ::4] > 0, iterations=2), iterations=4)
    t = 0
    for c in (0, 7):
        a = low[c].astype("f4")
        s = nd.gaussian_filter(np.abs(a - nd.gaussian_filter(a, 2)), 6)[::4, ::4]
        lo, hi = np.percentile(s[scan], [5, 99.5])
        t = t + np.clip((s - lo) / (hi - lo), 0, 1)
    v = np.sqrt(t)
    m = nd.binary_opening((v > threshold_otsu(v[scan])) & scan, iterations=3)
    return m.repeat(4, 0).repeat(4, 1)[:H, :W]


def choose(slide, low, lines, full):
    rng = np.random.default_rng(zlib.crc32(slide.encode()))
    H, W = low.shape[1:]
    t = tissue(low)
    anyline = np.zeros((H, W), bool)
    spots = []
    for i, p in lines.items():
        m = filled((H, W), p, 8)
        anyline |= m
        q = np.array(p)
        # The big outlines cut the glass away. Only the small ones are about the tissue.
        if np.ptp(q, 0).max() < 2400 and q.min() > 0 and (q.max(0) < full[::-1]).all():
            # The middle of a curved outline can lie outside it, so take its innermost point.
            x0, y0 = (q.min(0) // 8).astype(int)
            x1, y1 = (q.max(0) // 8).astype(int) + 1
            deep = nd.distance_transform_edt(np.pad(m[y0:y1, x0:x1], 1))
            y, x = np.array(np.unravel_index(deep.argmax(), deep.shape)) - 1 + (y0, x0)
            near = t[max(0, int(y) - 40) : int(y) + 40, max(0, int(x) - 40) : int(x) + 40]
            if near.size and near.mean() > 0.5:
                spots.append((i, y * 8, x * 8))
    k = SIDE // 8 + 1
    out = []
    lim = np.array(full) - SIDE
    for i, y, x in [spots[j] for j in rng.permutation(len(spots))[:OUTLINED]]:
        y0, x0 = np.clip([int(y) - SIDE // 2, int(x) - SIDE // 2], 0, lim)
        out.append(dict(kind="outlined", outline=i, y=int(y0), x=int(x0)))
    ok = t & ~anyline
    ys, xs = np.where(ok[::8, ::8])
    used, tries = set(), 0

    def good(y0, x0):
        s = np.s_[y0 // 8 : y0 // 8 + k, x0 // 8 : x0 // 8 + k]
        near = any((y0 + a, x0 + b) in used for a in (-512, 0, 512) for b in (-512, 0, 512))
        return 0 <= y0 <= lim[0] and 0 <= x0 <= lim[1] and t[s].mean() >= 0.8 and not anyline[s].any() and not near

    order = rng.permutation(len(ys))
    for j in [*order, *order]:
        # On the slide's tile grid, so that each area needs four tiles, not nine.
        y0, x0 = int(ys[j]) * 64 // 512 * 512, int(xs[j]) * 64 // 512 * 512
        tries += 1
        # First pairs. In a thin biopsy the second round fills up with single areas.
        two = [(y0, x0), (y0, x0 + 1024)] if tries <= len(ys) else [(y0, x0)]
        if len(used) + len(two) <= PLAIN and all(good(*p) for p in two):
            used |= set(two)
            out += [dict(kind="plain", y=y, x=x, pair=n + 1 if len(two) == 2 else 0) for n, (y, x) in enumerate(two)]
    return out, dict(small_outlines=len(spots), outlines=len(lines), tissue_mm2=round(float(t.sum()) * 16e-6, 1))


def area(f, pages, a, pool, wide=SIDE):
    """One area in all bands. Neighbouring tiles in a row are one request."""
    jobs = []
    T = pages[0].tilewidth
    across = -(-pages[0].shape[1] // T)
    rows = range(a["y"] // T, (a["y"] + SIDE - 1) // T + 1)
    c0, c1 = a["x"] // T, (a["x"] + wide - 1) // T
    big = np.zeros((len(pages), len(rows) * T, (c1 - c0 + 1) * T), "u1")

    def get(b, r):
        p = pages[b]
        i, j = r * across + c0, r * across + c1
        first, n = p.dataoffsets[i], p.dataoffsets[j] + p.databytecounts[j] - p.dataoffsets[i]
        if n > 0 and n < 4 * sum(p.databytecounts[i : j + 1]) + 1:
            d = f.span(first, n)
            parts = [d[p.dataoffsets[q] - first :][: p.databytecounts[q]] for q in range(i, j + 1)]
        else:
            parts = [f.span(p.dataoffsets[q], p.databytecounts[q]) for q in range(i, j + 1)]
        for q, part in enumerate(parts):
            v = p.decode(part, i + q)[0]
            if v is not None:
                v = np.squeeze(v)
                y = (r - rows[0]) * T
                big[b, y : y + v.shape[0], q * T : q * T + v.shape[1]] = v

    for b in range(len(pages)):
        for r in rows:
            jobs.append(pool.submit(get, b, r))
    [j.result() for j in jobs]
    y, x = a["y"] - rows[0] * T, a["x"] - c0 * T
    return big[:, y : y + SIDE, x : x + wide]


def main(slide):
    os.makedirs(ROOT, exist_ok=True)
    if os.path.exists(f"{ROOT}/{slide}.npz"):
        return print(slide, "is here")
    files = members(slide)
    lines = outlines(slide, files)
    f = Remote(slide, next(v for k, v in files.items() if k.endswith(".qptiff")))
    pages = [p for p in tifffile.TiffFile(f).pages if p.ndim == 2]
    full = pages[0].shape
    low = f"{ROOT}/{slide}_low.npy"
    with cf.ThreadPoolExecutor(32) as pool:
        if not os.path.exists(low):
            f.block = 2**22
            f.cache = {}
            L = [p for p in pages if abs(p.shape[0] - full[0] / 8) < 2]
            np.save(low, np.stack([p.asarray() for p in L]))
        L = np.load(low)
        areas, info = choose(slide, L, lines, full)
        # A pair is fetched as one wide area. Several at a time, because Zenodo
        # now and then takes half a minute over one request.
        def one(i):
            two = areas[i].get("pair") == 1
            got = area(f, pages[:8], areas[i], pool, 1024 + SIDE if two else SIDE)
            return [got[:, :, :SIDE], got[:, :, 1024:]] if two else [got]

        with cf.ThreadPoolExecutor(8) as many:
            px = [p for ps in many.map(one, [i for i, a in enumerate(areas) if a.get("pair") != 2]) for p in ps]
        assert len(px) == len(areas)
        px = np.stack(px)
    np.savez(f"{ROOT}/{slide}.npz", px=px, areas=json.dumps(areas), info=json.dumps(info), full=full)
    print(slide, full, info, px.shape, flush=True)


if __name__ == "__main__":
    for s in sys.argv[1:] or [s["slide"] for s in SLIDES]:
        main(s)
