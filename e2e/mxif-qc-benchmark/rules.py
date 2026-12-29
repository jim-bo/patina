"""Eight simple rules, one for each drawn kind. Each gives an area one number: higher is worse.

Brightness is measured against the slide itself: 0 is empty glass, 1 is the
middle of the slide's tissue in that band. Nothing is learned here. The cut-offs
come from `score.py`, which sets them on the `tune` slides.
"""
import warnings

import numpy as np
from scipy import ndimage as nd

warnings.filterwarnings("ignore", "Mean of empty slice")
GLASS = 0.25  # a block darker than this share of ordinary tissue may be glass
CELL = 37  # blocks of 37 µm, 9 x 9 in an area
RULES = {
    "blur": "less fine detail than elsewhere in the area, in the nuclear stain and autofluorescence",
    "fold": "nuclear stain and autofluorescence both brighter than around them",
    "all bands bright": "a place bright in every band at once",
    "glow": "nuclear stain very bright over tens of µm, wider than a nucleus",
    "specks": "many small bright spots in one marker's band and no other",
    "dim": "all bands but one darker than around it",
    "lost": "autofluorescence down to the level of empty glass",
    "one stain fails": "one marker's background gone while autofluorescence stays",
}


def blocks(x):
    n = x.shape[-1] // CELL
    x = x[..., : n * CELL, : n * CELL]
    return np.moveaxis(x.reshape(*x.shape[:-2], n, CELL, n, CELL), -3, -2).reshape(*x.shape[:-2], n, n, -1)


def top(v, k=3):
    """The third worst of the 81 blocks, so that one odd block is not a finding"""
    return float(np.sort(v[np.isfinite(v)], axis=None)[-k]) if np.isfinite(v).sum() >= k else 0.0


def measure(px, levels):
    glass = np.array([l["glass"] for l in levels], "f4")[:, None, None]
    unit = np.array([max(l["middle"] - l["glass"], 1) for l in levels], "f4")[:, None, None]
    bright = np.array([l["bright"] for l in levels], "f4")[:, None, None]
    a = px[:, :666, :666].astype("f4") - glass
    a = a.reshape(8, 333, 2, 333, 2).mean((2, 4))  # 1 µm a pixel
    out = {}
    d = a[0]
    m = np.maximum(blocks(a).mean(-1) / unit[:, :, 0][:, :, None], 0)
    # Glass, and the blocks beside it, are neither dim nor out of focus.
    lit = np.pad((m[0] > GLASS) | (m[7] > GLASS), 1, constant_values=True)
    inside = lit[1:-1, 1:-1] & lit[:-2, 1:-1] & lit[2:, 1:-1] & lit[1:-1, :-2] & lit[1:-1, 2:]
    sharp = []
    for b in (0, 7):
        x = nd.gaussian_filter(a[b], 0.6)
        fine = blocks(x - nd.gaussian_filter(x, 1.2)).std(-1)
        coarse = blocks(nd.gaussian_filter(x, 2) - nd.gaussian_filter(x, 8)).std(-1)
        v = np.log(fine + 0.02) - np.log(coarse + 0.1)
        v[coarse < 0.06 * bright[b]] = np.nan
        v[~inside] = np.nan
        sharp.append(v - np.nanmedian(v) if np.isfinite(v).any() else v)
    out["blur"] = top(-np.nanmean(sharp, axis=0), 5)
    here = np.log(m + 0.1)
    step = here - np.median(here, axis=(1, 2), keepdims=True)
    out["fold"] = top(np.minimum(step[0], step[7]))
    out["all bands bright"] = top(np.percentile(blocks((np.maximum(a, 0) / bright).min(0)), 95, axis=-1))
    out["glow"] = top(blocks(nd.gaussian_filter(d, 12)).max(-1) / bright[0, 0, 0])
    half = px[:, :666, :666].astype("f4") - glass
    s = np.stack([nd.gaussian_filter(c, 1.2) - nd.gaussian_filter(c, 3) for c in half]) / bright
    wide = np.stack([nd.gaussian_filter(c, 3) - nd.gaussian_filter(c, 12) for c in half]) / bright
    spots = []
    for b in range(1, 7):
        peak = (s[b] == nd.maximum_filter(s[b], 7)) & (s[b] > 0.1) & (s[b] > wide[b])  # smaller than a cell
        alone = np.delete(s, b, 0)[:, peak].max(0) < 0.3 * s[b][peak]  # in no other band
        spots.append(alone.sum())
    out["specks"] = float(np.log1p(max(spots)))
    out["dim"] = top(np.where(inside, -np.sort(step, 0)[-2], np.nan), 5)
    out["lost"] = top(-here[7])
    low = np.log(np.maximum(np.percentile(blocks(a), 25, axis=-1) / unit, 0) + 0.1)
    low -= np.median(low, axis=(1, 2), keepdims=True)
    out["one stain fails"] = max(top(low[7] - low[b], 5) for b in range(1, 7))
    return out
