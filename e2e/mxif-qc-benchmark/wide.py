"""python wide.py   Faults that cover a whole area, which the rules of rules.py can't see.

Those compare the blocks of an area with each other, so a fault over all of it
hides itself. Here each plain area is compared with the middle of its slide's
plain areas instead, before and after a fault is drawn over all of it: out of
focus, dim, or one marker's stain gone. Prints what is flagged on `held-out`, with
cut-offs that flag 1, 2 and 4% of the plain areas of the `tune` slides.

Only blur separates, so well that its cut-offs are fixed in the gap: WIDE_BLUR in crates/patina-core/src/multiplex_qc.rs.
Takes about two minutes on four processors.
"""
import json
import numpy as np
import warnings
from concurrent.futures import ProcessPoolExecutor
from scipy import ndimage as nd
from damage import grain
from make import items
from remote import ROOT, SLIDES
from rules import blocks

warnings.filterwarnings("ignore")
RULES = ["blur", "dim", "one stain fails"]


def measure(px, lv):
    """How sharp the two dense bands are, then each band's brightness and its background"""
    glass = np.array([l["glass"] for l in lv], "f4")[:, None, None]
    unit = np.array([max(l["middle"] - l["glass"], 1) for l in lv], "f4")[:, None, None]
    a = (px[:, :666, :666].astype("f4") - glass).reshape(8, 333, 2, 333, 2).mean((2, 4))
    sharp = []
    for b in (0, 7):
        x = nd.gaussian_filter(a[b], 0.6)
        fine = blocks(x - nd.gaussian_filter(x, 1.2)).std(-1)
        coarse = blocks(nd.gaussian_filter(x, 2) - nd.gaussian_filter(x, 8)).std(-1)
        v = np.log(fine + 0.02) - np.log(coarse + 0.1)
        v[coarse < 0.06 * lv[b]["bright"]] = np.nan
        sharp.append(np.nanmedian(v))
    each = blocks(a)
    here = np.log(np.maximum(each.mean(-1) / unit, 0) + 0.1)
    low = np.log(np.maximum(np.percentile(each, 25, -1) / unit, 0) + 0.1)
    return [*sharp, *np.median(here, (1, 2)), *np.median(low, (1, 2))]


def one(slide):
    lv = json.load(open(f"{ROOT}/{slide}_levels.json"))
    glass = np.array([l["glass"] for l in lv], "f4")[:, None, None]
    plain = [px for it, px in items(slide) if it["kind"] == "plain"]
    noise = np.asarray(grain(np.stack([p[:, :667, :667] for p in plain])))[:, None, None]
    rng = np.random.default_rng(5)
    out = {k: [] for k in ["plain", *RULES]}
    for i, p in enumerate(plain):
        a = p.astype("f4")
        s = np.maximum(a - glass, 0)
        seen = lambda x: np.clip(np.round(glass + x + rng.standard_normal(a.shape) * noise), 0, 255)
        width = rng.uniform(3, 8)
        band = 1 + i % 6
        fails = a.copy()
        fails[band] = seen(s * 0.1)[band]
        out["plain"].append(measure(p, lv))
        out["blur"].append(measure(seen(np.stack([nd.gaussian_filter(c, width) for c in s])), lv))
        out["dim"].append(measure(seen(s * rng.uniform(0.3, 0.6)), lv))
        out["one stain fails"].append(measure(fails, lv))
    middle = np.nanmedian(out["plain"], 0)
    return slide, {k: worse(np.array(v) - middle) for k, v in out.items()}


def worse(x):
    here, low = x[:, 2:10], x[:, 10:18]
    v = [-np.nanmean(x[:, :2], 1), -np.sort(here, 1)[:, -2], (low[:, 7:] - low[:, 1:7]).max(1)]
    return np.nan_to_num(np.stack(v, 1))


def main():
    with ProcessPoolExecutor(4) as e:
        found = dict(e.map(one, [s["slide"] for s in SLIDES]))
    of = lambda split, kind, j: np.concatenate([found[s["slide"]][kind][:, j] for s in SLIDES if s["split"] == split])
    for j, rule in enumerate(RULES):
        for share, fixed in ((0.01, 0.6), (0.02, 0.45), (0.04, 0.3)):
            cut = fixed if rule == "blur" else np.quantile(of("tune", "plain", j), 1 - share)
            plain, bad = of("held-out", "plain", j) > cut, of("held-out", rule, j) > cut
            print(f"{rule:16} cut {cut:.4f}: held-out plain {plain.sum()}/{len(plain)}, over the whole area {bad.sum()}/{len(bad)}")


if __name__ == "__main__":
    main()
