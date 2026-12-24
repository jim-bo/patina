"""How many small pieces slide QC leaves beside the tissue instead of joining to it.

    python tissue.py fetch
    python fetch.py review.json       # or part of it
    python edge_strips.py choose | fresh

`choose` is what the rule in qc.rs was chosen on: 40 of the tissue model's
training images, and the fetched slides of the `tune` half. `fresh` is 50 more
of those images, and the fetched ones of 24 slides of review.json. Counts the
pieces "too small to measure" by their distance from tissue of 0.25 mm² or
more.
$QC_EVAL, $QC_TAG and $QC_BENCH are as in score.py.
"""
import json, os, random, sys
from collections import Counter
from concurrent.futures import ProcessPoolExecutor, ThreadPoolExecutor

import cv2
import numpy as np
import tifffile

import tissue
from make import HERE, ROOT, save
from score import draw, reports

UM = 8.0
LARGE_MM2 = .25


def review_slides():
    """24 slides of the reviewers' set, at most 5 of a source, no patient used elsewhere."""
    lists = [json.load(open(f"{HERE}/{n}.json")) for n in ("sources", "training", "review")]
    used = {s["case"] for s in lists[0] + lists[1]}
    left = [s for s in lists[2] if s["case"] not in used]
    random.Random(345).shuffle(left)
    count, out = Counter(), []
    for s in left:
        if count[s["source"]] < 5 and len(out) < 24:
            count[s["source"]] += 1
            out.append(s["slide"])
    return out


def outlined(part):
    """Images from the tissue model's training list; the 48 test images are tissue.py's."""
    names = sorted(tissue.get("train-slides.txt").decode().split())
    random.Random(345).shuffle(names)
    names = names[:40] if part == "choose" else names[40:90]
    with ThreadPoolExecutor(8) as ex:
        list(ex.map(tissue.fetch_one, names))
    with ProcessPoolExecutor(3) as ex:
        list(ex.map(tissue.slide, names))
    return [f"{tissue.D}/slides/{n}.tif" for n in names]


def coarse(slide):
    """The slide at about 8 µm a pixel: the outline is made from no finer."""
    src, out = f"{ROOT}/src/{slide}.tif", f"{ROOT}/edge-strips/{slide}.tif"
    if os.path.exists(src + ".json") and not os.path.exists(out):
        a = tifffile.imread(src)
        a = cv2.resize(a[: a.shape[0] // 4 * 4, : a.shape[1] // 4 * 4], None, fx=.25, fy=.25, interpolation=cv2.INTER_AREA)
        save(out, a, json.load(open(src + ".json"))["um"] * 4)
    return out if os.path.exists(out) else None


def gaps(job):
    """The distance (µm) from each ignored piece to the nearest large tissue."""
    path, report = job
    with tifffile.TiffFile(path) as t:
        n, d = t.pages[0].tags["XResolution"].value
    s = 1e4 * d / n / UM
    rings = [np.array(r) for p in report["tissue"] + report["ignored"] for r in p]
    if not rings:
        return []
    w, h = (np.concatenate(rings).max(0) * s + 10).astype(int)
    large = [p for p in report["tissue"]
             if cv2.contourArea(np.array(p[0], np.float32) * s) * (UM / 1000) ** 2 >= LARGE_MM2]
    if not large:
        return []
    far = cv2.distanceTransform((~draw(large, (h, w), s)).astype(np.uint8), cv2.DIST_L2, 5) * UM
    masks = (draw([p], (h, w), s) for p in report["ignored"])
    return [float(far[m].min()) for m in masks if m.any()]


if __name__ == "__main__":
    os.makedirs(ROOT + "/edge-strips", exist_ok=True)
    for d in ("images", "masks", "slides"):
        os.makedirs(f"{tissue.D}/{d}", exist_ok=True)
    part = sys.argv[1]
    slides = review_slides() if part == "fresh" else [
        s["slide"] for s in json.load(open(HERE + "/sources.json")) if s["split"] == "tune"]
    with ProcessPoolExecutor(2) as ex:
        slides = [p for p in ex.map(coarse, slides) if p]
    for name, paths in ("public slides", slides), ("outlined images", outlined(part)):
        if not paths:
            continue
        R = reports(f"edge-strips-{part}-{name.split()[0]}", paths)
        jobs = [(p, R[os.path.basename(p)[:-4]]) for p in paths if os.path.basename(p)[:-4] in R]
        with ProcessPoolExecutor(3) as ex:
            all_gaps = [g for gs in ex.map(gaps, jobs) for g in gs]
        near = sum(g < 60 for g in all_gaps)
        print(f"{part}, {len(jobs)} {name}: {sum(r['tissue_mm2'] for _, r in jobs):.1f} mm² of tissue; pieces too "
              f"small to measure: {near} within 60 µm of the tissue, {len(all_gaps) - near} further away")
