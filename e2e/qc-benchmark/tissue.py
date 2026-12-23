"""Score where Patina says the tissue is, against 48 TCGA images that people outlined.

    python tissue.py fetch          # Conflux's test images, CC0, about 200 MB
    python tissue.py score [--again]

The images are the test split of huggingface.co/datasets/conflux-xyz/tcga-tissue-segmentation.
Patina's tissue model was trained by its authors on the other split, never on these. Unlike
GrandQC's set, glass is labelled too, so this shows glass outlined by mistake.

Needs $QC_BENCH, as make.py does.
"""
import os, sys
from concurrent.futures import ProcessPoolExecutor, ThreadPoolExecutor

import cv2
import numpy as np
import requests

from make import ROOT, save
from score import draw, reports

URL = "https://huggingface.co/datasets/conflux-xyz/tcga-tissue-segmentation/resolve/main/"
D = ROOT + "/tcga-tissue"
UM = 10.0
MM2 = (UM / 1000) ** 2
SMALL = .02, .3  # mm²: loose pieces and small biopsies


def get(name):
    r = requests.get(URL + name, timeout=300)
    r.raise_for_status()
    return r.content


def names():
    return open(D + "/test-slides.txt").read().split()


def fetch_one(name):
    for part in ("images", "masks"):
        p = f"{D}/{part}/{name}.png"
        if not os.path.exists(p):
            data = get(f"{part}/{name}.png")
            open(p, "wb").write(data)


def slide(name):
    save(f"{D}/slides/{name}.tif", cv2.imread(f"{D}/images/{name}.png")[:, :, ::-1], UM)


def judge(job):
    name, polygons = job
    img = cv2.imread(f"{D}/images/{name}.png").astype(np.int16)
    tissue = cv2.imread(f"{D}/masks/{name}.png", 0) > 0
    out = draw(polygons, tissue.shape, 1.0)
    # Pale: nearly as bright as glass over 110 µm, but not empty.
    grey = cv2.blur(img.mean(2).astype(np.float32), (11, 11))
    marked = ((img.max(2) - img.min(2) >= 12) | (img.min(2) < 225)).astype(np.float32)
    pale = tissue & (grey >= 210) & (cv2.blur(marked, (7, 7)) >= .10)
    _, part, stats, _ = cv2.connectedComponentsWithStats(tissue.astype(np.uint8))
    area = stats[:, 4] * MM2
    small = [i for i in range(1, len(area)) if SMALL[0] <= area[i] < SMALL[1]]
    small_found = sum(out[part == i].mean() >= .5 for i in small)
    return [(out & tissue).sum(), (out & ~tissue).sum(), tissue.sum(), (out & pale).sum(), pale.sum(), small_found, len(small)]


if __name__ == "__main__":
    if sys.argv[1] == "fetch":
        for d in ("images", "masks", "slides"):
            os.makedirs(f"{D}/{d}", exist_ok=True)
        open(D + "/test-slides.txt", "wb").write(get("test-slides.txt"))
        with ThreadPoolExecutor(8) as ex:
            list(ex.map(fetch_one, names()))
        with ProcessPoolExecutor(3) as ex:
            list(ex.map(slide, names()))
    else:
        R = reports("tcga-tissue", [f"{D}/slides/{n}.tif" for n in names()])
        with ProcessPoolExecutor(3) as ex:
            V = np.array(list(ex.map(judge, [(n, R[n]["tissue"]) for n in names() if n in R])), float)
        hit, glass, tissue, pale_hit, pale, small_hit, small = V.sum(0)
        dice = 2 * V[:, 0] / (V[:, 0] + V[:, 1] + V[:, 2])
        print(f"{len(V)} slides, {tissue * MM2:.0f} mm² of tissue")
        print(f"  found {hit / tissue:.1%}; pale tissue ({pale * MM2:.0f} mm²) {pale_hit / pale:.1%}; "
              f"small pieces {small_hit:.0f} of {small:.0f}")
        print(f"  of what is outlined, glass {glass / (hit + glass):.1%}")
        print(f"  Dice {2 * hit / (hit + glass + tissue):.3f}; median slide {np.median(dice):.3f}, worst {dice.min():.3f}")
