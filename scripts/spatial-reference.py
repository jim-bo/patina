#!/usr/bin/env python3
"""Numbers from other people's programs that patina-core/tests/spatial.rs is held to.

Needs squidpy, scipy, scikit-learn, shapely, and R with spatstat and jsonlite. Makes up a field of cells and a ring-shaped
outline, and writes both with the results to the fixture:

    python3 scripts/spatial-reference.py crates/patina-core/tests/fixtures/spatial.json

With the cells and a clustering of a Xenium run, distances and neighbours on
real cells (docs/spatial.md, "Checked against other programs"):

    python3 scripts/spatial-reference.py lung.json cells.csv.gz clusters.csv
    PATINA_SPATIAL_REFERENCE=$PWD/lung.json cargo test --release -p patina-core \\
        --test spatial -- distances_agree neighbours_agree
"""
import json
import pathlib
import subprocess
import sys
import tempfile

import anndata
import numpy as np
import pandas as pd
import shapely
import squidpy as sq
from scipy.spatial import cKDTree
from sklearn.cluster import KMeans

MPP, RADIUS, BAND, BANDS = 0.5, 30.0, 50.0, 3
NAMES = ["Immune cells", "Stroma", "Tumor"]
real = sys.argv[2:]
DRAWS = 1000 if real else 5000

rng = np.random.default_rng(717)
# Pixels. Tumour cells in nests, immune cells about their edges, stroma anywhere.
nests = rng.uniform(600, 3400, (6, 2))
tumor = np.concatenate([rng.normal(c, 130, (90, 2)) for c in nests])
turn = rng.uniform(0, 2 * np.pi, 220)
immune = nests[rng.integers(0, 6, 220)] + (rng.normal(300, 60, 220) * [np.cos(turn), np.sin(turn)]).T
stroma = rng.uniform(100, 3900, (500, 2))
xy = np.round(np.concatenate([immune, stroma, tumor]) * 4) / 4
kind = np.repeat([0, 1, 2], [220, 500, 540])
if real:
    at = pd.read_csv(real[0]).merge(pd.read_csv(real[1]), left_on="cell_id", right_on="Barcode")
    # On quarter pixels, which both programs hold exactly.
    MPP, xy = 0.2125, np.round(at[["x_centroid", "y_centroid"]].to_numpy() / 0.2125 * 4) / 4
    kind = at["Cluster"].to_numpy() - 1
    NAMES = [f"Cluster {k + 1}" for k in range(kind.max() + 1)]
um = xy * MPP

# A star with a hole, inside a tissue outline that the slide's edge cuts.
a = np.linspace(0, 2 * np.pi, 41)[:-1]
r = np.where(np.arange(40) % 2, 900, 1300)
star = np.round(np.c_[2000 + r * np.cos(a), 2000 + r * np.sin(a)])
hole = [[1800, 1800], [2200, 1800], [2200, 2200], [1800, 2200]]
tissue = [[300, 200], [3800, 300], [3700, 3300], [500, 3600]]
border = shapely.Polygon(star, [hole])
ground = shapely.Polygon(tissue)

out = {"mpp": MPP, "radius_um": RADIUS, "band_um": BAND, "bands": BANDS, "names": NAMES}
out |= {"xy": xy.tolist(), "class": kind.tolist(), "star": star.tolist(), "hole": hole, "tissue": tissue}

# scipy: the nearest of each class.
near = {}
for f in range(3):
    for t in range(3):  # Of a real slide, the three largest clusters.
        d, _ = cKDTree(um[kind == t]).query(um[kind == f], k=2 if f == t else 1)
        d = d[:, 1] if f == t else d
        n = cKDTree(um[kind == t]).query_ball_point(um[kind == f], RADIUS, return_length=True) - (f == t)
        near[f"{f}-{t}"] = [*np.quantile(d, [0.25, 0.5, 0.75]), d.mean(), 100 * (d <= RADIUS).mean(), n.mean()]
out["nearest"] = near

# squidpy: neighbours within a radius, and its permutations.
data = anndata.AnnData(np.zeros((len(um), 1)), obs=pd.DataFrame({"class": pd.Categorical.from_codes(kind, NAMES)}, index=map(str, range(len(um)))))
data.obsm["spatial"] = um
sq.gr.spatial_neighbors(data, coord_type="generic", radius=RADIUS)
sq.gr.nhood_enrichment(data, "class", n_perms=DRAWS, seed=1, n_jobs=1, show_progress_bar=False)
got = data.uns["class_nhood_enrichment"]
out["squidpy"] = {"version": sq.__version__, "count": np.asarray(got["count"]).tolist(), "draws": DRAWS, "zscore": np.asarray(got["zscore"]).tolist()}

# Curves over distance: co-occurrence from squidpy; how often a cell has one
# near when the classes are dealt out anew, and how much the pairs then vary.
AT = np.arange(1, 21) * 5.0
occ, _ = sq.gr.co_occurrence(data, cluster_key="class", spatial_key="spatial", interval=np.r_[0, AT], copy=True)
curves = {"at": AT.tolist(), "co_occurrence": occ.tolist()}
if not real:
    pairs = cKDTree(um).query_pairs(AT[-1], output_type="ndarray")
    step = np.ceil(np.linalg.norm(um[pairs[:, 0]] - um[pairs[:, 1]], axis=1) / 5).astype(int).clip(1) - 1
    both = np.r_[pairs, pairs[:, ::-1]]
    g, count, ring = {}, {}, {}
    draws = [rng.permutation(kind) for _ in range(2000)]
    for f, t in [(0, 2), (2, 2)]:
        def shares(k):
            on = (k[both[:, 0]] == f) & (k[both[:, 1]] == t)
            first = np.full(len(k), 99)
            np.minimum.at(first, both[on, 0], np.r_[step, step][on])
            return np.cumsum(np.bincount(first[k == f], minlength=100)[:20]) / (k == f).sum(), np.bincount(np.r_[step, step][on], minlength=20)
        dealt = [shares(k) for k in draws]
        g[f"{f}-{t}"] = np.mean([d[0] for d in dealt], axis=0).tolist()
        rings = np.array([d[1] for d in dealt])
        ring[f"{f}-{t}"] = (shares(kind)[1] / rings.mean(axis=0)).tolist(), (rings.std(axis=0) / rings.mean(axis=0)).tolist()
        n = rings.cumsum(axis=1)
        count[f"{f}-{t}"] = (n.std(axis=0) / n.mean(axis=0)).tolist()
    curves |= {"g_chance": g, "chance_sd": count, "ring": ring}
    # spatstat, in the tissue outline.
    with tempfile.TemporaryDirectory() as tmp:
        ask, got = f"{tmp}/ask.json", f"{tmp}/got.json"
        json.dump({"um": um.tolist(), "class": kind.tolist(), "window": (np.array(tissue) * MPP).tolist(), "at": AT.tolist(), "pairs": ["0-2", "2-2", "1-0"]}, open(ask, "w"))
        subprocess.run(["Rscript", "--vanilla", pathlib.Path(__file__).with_suffix(".R"), ask, got], check=True)
        curves["spatstat"] = json.load(open(got))
def brief(v):
    """Seven digits, to keep the file small."""
    if isinstance(v, dict):
        return {k: brief(x) for k, x in v.items()}
    return [brief(x) for x in v] if isinstance(v, list) else float(f"{v:.7g}") if isinstance(v, float) else v


out["curves"] = brief(curves)

# scikit-learn: k-means on the classes of the ten cells nearest to each, itself
# among them. Of cells equally far, the first counts.
NEAR, GROUPS = 10, 8 if real else 4
_, by = cKDTree(xy).query(xy, k=NEAR + 6)
square = ((xy[by] - xy[:, None]) ** 2).sum(axis=2)
square[by == np.arange(len(xy))[:, None]] = -1
by = np.take_along_axis(by, np.lexsort((by, square)), axis=1)[:, :NEAR]
mix = np.stack([(kind[by] == c).sum(axis=1) for c in range(len(NAMES))], axis=1)
fit = KMeans(GROUPS, n_init=20, random_state=1).fit(mix / NEAR)
order = np.argsort(-np.bincount(fit.labels_))
out["groups"] = brief({
    "near": NEAR, "around": mix.sum(axis=0).tolist(), "different": len(np.unique(mix, axis=0)),
    "cost": fit.inertia_ / len(xy), "centres": fit.cluster_centers_[order].tolist(), "cells": np.bincount(fit.labels_)[order].tolist(),
})

# shapely: the area of each band, and each cell's distance to the border.
if not real:
    steps = [k * BAND / MPP for k in range(-BANDS, BANDS + 1)]
    grown = [border.buffer(s, quad_segs=64) for s in steps]
    area, count = [], []
    line, points = border.boundary, shapely.points(xy)
    far = shapely.distance(points, line) * np.where(shapely.contains(border, points), -1, 1)
    for k in range(2 * BANDS):
        ring = grown[k + 1].difference(grown[k])
        if k >= BANDS:
            ring = ring.intersection(ground)
        area.append(ring.area * MPP**2 / 1e6)
        on = (far >= steps[k]) & (far < steps[k + 1])
        if k >= BANDS:
            on &= shapely.contains(ground, points)
        count.append([int((on & (kind == c)).sum()) for c in range(3)])
    out["bands"] = {"area_mm2": area, "count": count}
    out["border_um"] = (far * MPP).round(4).tolist()
with open(sys.argv[1], "w") as f:
    json.dump(out, f, separators=(",", ":"))
    f.write("\n")
