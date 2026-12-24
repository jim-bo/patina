"""How well the tissue outline holds under pen.

    python under_pen.py tune | held-out

Draws strokes 5 to 6 mm long and 0.8 mm wide on the good slides, in four
colours, on tissue and across its edge, at 8 um a pixel (where the outline is
made). Under each stroke it compares the outline with that of the same slide
without pen: the share that differs, and in how many pieces the tissue and the
gaps are. $QC_EVAL and $QC_BENCH are as in score.py.
"""
import glob, json, os, subprocess, sys, zlib
from collections import defaultdict
from concurrent.futures import ProcessPoolExecutor

import cv2
import numpy as np
import tifffile

import damage
from make import save
from score import EVAL, ROOT

DIR = ROOT + "/under-pen/"


def across_edge(a, um, g, ink):
    """A stroke centred on the tissue's outer edge."""
    t = cv2.resize(damage.tissue(a, 4).astype(np.uint8), a.shape[1::-1], interpolation=cv2.INTER_NEAREST)
    k = np.ones((max(int(200 / um), 3) | 1,) * 2)
    t = cv2.morphologyEx(cv2.morphologyEx(t, cv2.MORPH_CLOSE, k), cv2.MORPH_OPEN, k)
    at = np.argwhere(cv2.morphologyEx(t, cv2.MORPH_GRADIENT, np.ones((3, 3))) > 0)
    m = int(3500 / um)
    at = at[(at > m).all(1) & (at < np.array(t.shape) - m).all(1)]
    if not len(at):
        return None
    d = damage.line_mask(a.shape[:2], damage.path(g, 5000 / um, 0.06) + at[g.integers(len(at))], 800 / um)
    ink_mask = np.clip((1 - d) / 0.15, 0, 1) * np.clip(1 + 0.16 * damage.smooth_noise(g, d.shape, 40), 0.6, 1.2)
    a[:] = damage.light(damage.od(a) - ink_mask[..., None] * np.log(np.array(damage.INK[ink], np.float32))).astype(np.uint8)
    return d < 1


def make(slide):
    a = tifffile.imread(f"{ROOT}/src/{slide}.tif")
    um = json.load(open(f"{ROOT}/src/{slide}.tif.json"))["um"]
    k = round(8 / um)
    a = cv2.resize(a[: a.shape[0] // k * k, : a.shape[1] // k * k], None, fx=1 / k, fy=1 / k, interpolation=cv2.INTER_AREA)
    um *= k
    for ink in ["black", "blue", "green", "red"]:
        for where in ["in", "edge"]:
            g = np.random.default_rng(zlib.crc32((slide + ink + where).encode()))
            b = a.copy()
            stroke = damage.pen(b, um, g, ink, 6, 0.8) if where == "in" else across_edge(b, um, g, ink)
            if stroke is not None:
                cv2.imwrite(f"{DIR}{slide}.{ink}-{where}.png", stroke.astype(np.uint8) * 255)
                save(f"{DIR}{slide}.{ink}-{where}.tif", b, um)
    save(f"{DIR}{slide}.good.tif", a, um)


def draw(polygons, shape):
    out = np.zeros(shape, bool)
    for rings in polygons:
        one = np.zeros(shape, np.uint8)
        for i, ring in enumerate(rings):
            cv2.fillPoly(one, [np.round(np.array(ring)).astype(int)], int(i == 0))
        out |= one > 0
    return out


def pieces(tissue, stroke):
    return sum(cv2.connectedComponents((m & stroke).astype(np.uint8))[0] - 1 for m in (tissue, ~tissue))


if __name__ == "__main__":
    cv2.setNumThreads(1)
    os.makedirs(DIR, exist_ok=True)
    here = os.path.dirname(os.path.abspath(__file__))
    slides = [s["slide"] for s in json.load(open(here + "/sources.json")) if s["split"] == sys.argv[1]]
    with ProcessPoolExecutor(3) as pool:
        list(pool.map(make, slides))
    files = [f for s in slides for f in sorted(glob.glob(f"{DIR}{s}.*.tif"))]
    open(DIR + "list", "w").write("\n".join(files))
    out = subprocess.run([EVAL, DIR + "list"], stdout=subprocess.PIPE, check=True, text=True).stdout
    reports = {os.path.basename(r["path"])[:-4]: r["report"] for r in map(json.loads, out.splitlines())}
    rows, area = defaultdict(list), 0
    for name, report in reports.items():
        slide, kind = name.rsplit(".", 1)
        if kind == "good":
            area += report["tissue_mm2"]
            continue
        stroke = cv2.dilate(cv2.imread(f"{DIR}{name}.png", 0), np.ones((9, 9))) > 0
        good, now = (draw(r["tissue"], stroke.shape) for r in (reports[slide + ".good"], report))
        rows[kind].append(((now ^ good)[stroke].mean(), pieces(now, stroke), pieces(good, stroke)))
    print(f"{sys.argv[1]}: {len(slides)} slides, {area:.1f} mm2 of tissue without pen")
    for kind in sorted(rows):
        wrong, now, good = np.mean(rows[kind], 0)
        print(f"  {kind:11} {len(rows[kind]):3}  wrong {wrong:.1%}  pieces {now:.1f} (without pen {good:.1f})")
