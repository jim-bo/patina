"""python far.py   Tissue far out of focus: is it still taken for tissue, and is it called out of focus?

1. On each whole slide at 4 µm a pixel, a disc over a fifth of the tissue is
   blurred before the tissue is looked for. Prints how much of the tissue there is
   still found, by its fine texture alone and with the second look in Patina
   (`low` in crates/patina-phi/src/multiplex_qc.rs), and what the second look adds
   to the untouched slide.
2. Each plain area is blurred as a whole. Prints how many are flagged at lenient,
   standard and strict (FAR_BLUR in crates/patina-core/src/multiplex_qc.rs).

Takes about a minute and a half on four processors.
"""
import json, warnings, zlib
from concurrent.futures import ProcessPoolExecutor
import numpy as np
from scipy import ndimage as nd
from skimage.filters import threshold_otsu
from damage import grain
from remote import ROOT, SLIDES
from rules import blocks

warnings.filterwarnings("ignore")
UM = (2, 4, 6, 10, 15)
CUTS = (0.7, 0.55, 0.4)
SOFT, GLASS = 0.35, 0.25


def fine(a):
    return nd.gaussian_filter(np.abs(a - nd.gaussian_filter(a, 2)), 6)[::4, ::4]


def light(a):
    """Brightness at 16 µm a pixel, and how strong the pattern in it is"""
    H, W = a.shape
    full = np.pad(a, ((0, -H % 4), (0, -W % 4)), "edge")
    b = full.reshape(full.shape[0] // 4, 4, -1, 4).mean((1, 3))
    s = nd.gaussian_filter(b, 2)
    return s, nd.gaussian_filter(np.abs(b - s), 2)


def by_texture(textures, scan):
    t = 0
    for s in textures:
        lo, hi = np.percentile(s[scan], [5, 99.5])
        t = t + np.clip((s - lo) / (hi - lo), 0, 1)
    v = np.sqrt(t)
    return nd.binary_opening((v > threshold_otsu(v[scan])) & scan, iterations=3)


def second_look(t, bright, pattern, glass, scan):
    m = scan & (pattern > SOFT * np.median(pattern[t]))
    for i, (b, g) in enumerate(zip(bright, glass)):
        m &= b < np.percentile(b[t], 99)
        if i:
            m &= b >= g + GLASS * (np.median(b[t]) - g)
    return t | nd.binary_opening(t | m, iterations=3)


def whole(slide):
    low = np.load(f"{ROOT}/{slide}_low.npy", mmap_mode="r")
    a = [np.asarray(low[c]).astype("f4") for c in (0, 7)]
    scan = nd.binary_erosion(nd.binary_opening(a[1][::4, ::4] > 0, iterations=2), iterations=4)
    glass = [np.percentile(c[c > 0][::7], 5) for c in a]
    tex, lit = [fine(c) for c in a], [light(c) for c in a]
    t = by_texture(tex, scan)
    both = second_look(t, [l[0] for l in lit], lit[0][1], glass, scan)
    out = dict(added=float((both & ~t).sum() / t.sum()))
    rng = np.random.default_rng(zlib.crc32(slide.encode()))
    ys, xs = np.where(t)
    i = rng.integers(len(ys))
    y0, x0 = ys[i], xs[i]
    r = np.quantile(np.hypot(ys - y0, xs - x0), 0.2)
    y, x = np.ogrid[: t.shape[0], : t.shape[1]]
    disc = np.hypot(y - y0, x - x0) < r
    s = np.s_[max(int(y0 - r) - 16, 0) : int(y0 + r) + 16, max(int(x0 - r) - 16, 0) : int(x0 + r) + 16]
    big = tuple(slice(q.start * 4, q.stop * 4) for q in s)
    inside = disc[s].repeat(4, 0).repeat(4, 1)
    for um in UM:
        tex2, lit2 = [c.copy() for c in tex], [(l[0].copy(), l[1].copy()) for l in lit]
        for c, plane in enumerate(a):
            q = plane[big]
            b = nd.gaussian_filter(q, um / 4) + rng.standard_normal(q.shape) * 0.3
            b = np.where(inside[: q.shape[0], : q.shape[1]], np.clip(np.round(b), 0, 255), q).astype("f4")
            for to, new in ((tex2[c], fine(b)), *zip(lit2[c], light(b))):
                to[s][: new.shape[0], : new.shape[1]] = new
        t2 = by_texture(tex2, scan)
        both = second_look(t2, [l[0] for l in lit2], lit2[0][1], glass, scan)
        was = t & disc
        out[um] = [float((m & was).sum() / was.sum()) for m in (t2, both)]
    return out


def softness(px, bright):
    """Detail of 4 to 16 µm against 1.5 to 3 µm, in the two dense bands. `px` is above glass, 1 µm a pixel."""
    got = []
    for a, b in zip(px, bright):
        g = lambda s: nd.gaussian_filter(a, s)
        mid, coarse = blocks(g(1.5) - g(3)).std(-1), blocks(g(4) - g(16)).std(-1)
        v = (np.log(mid + 0.1) - np.log(coarse + 0.1))[coarse >= 0.015 * b]
        if v.size > 9:
            got.append(np.median(v))
    return -np.mean(got) if got else np.nan


def areas(slide):
    lv = [json.load(open(f"{ROOT}/{slide}_levels.json"))[b] for b in (0, 7)]
    z = np.load(f"{ROOT}/{slide}.npz")
    px = z["px"][[i for i, a in enumerate(json.loads(str(z["areas"]))) if a["kind"] == "plain"]]
    noise = np.asarray(grain(px[:, :, :667, :667]))[[0, 7]][:, None, None]
    px = px[:, [0, 7]].astype("f4")
    glass, bright = np.array([l["glass"] for l in lv], "f4")[:, None, None], [l["bright"] for l in lv]
    half = lambda p: (p - glass)[:, :666, :666].reshape(2, 333, 2, 333, 2).mean((2, 4))
    rng = np.random.default_rng(5)
    out = {0: [softness(half(p), bright) for p in px]}
    for um in UM:
        out[um] = []
        for p in px[UM.index(um) % 2 :: 2]:
            b = np.stack([nd.gaussian_filter(np.maximum(c, 0), um * 2, truncate=3) for c in p - glass])
            seen = np.clip(np.round(glass + b + rng.standard_normal(p.shape) * noise), 0, 255)
            out[um].append(softness(half(seen), bright))
    middle = np.nanmedian(out[0])
    return {k: np.nan_to_num(np.array(v) - middle, nan=-9).tolist() for k, v in out.items()}


def main():
    names = [s["slide"] for s in SLIDES]
    with ProcessPoolExecutor(4) as e:
        found, soft = e.map(whole, names), e.map(areas, names)
        found, soft = dict(zip(names, found)), dict(zip(names, soft))
    print("Share of blurred tissue still found, by texture > with the second look")
    for n in names:
        f = found[n]
        print(f"  {n:12} adds {f['added']:.1%};", ", ".join(f"{u} µm {f[u][0]:.0%} > {f[u][1]:.0%}" for u in UM))
    for split in ("tune", "held-out"):
        of = [soft[s["slide"]] for s in SLIDES if s["split"] == split]
        print(f"Areas flagged at lenient, standard, strict on {split}")
        for k in (0, *UM):
            v = np.concatenate([o[k] for o in of])
            print(f"  {'plain' if k == 0 else f'{k} µm':6}", *[f"{(v > c).sum()}/{len(v)}" for c in CUTS], f"highest {v.max():.2f}" if k == 0 else "")


if __name__ == "__main__":
    main()
