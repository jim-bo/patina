"""Turn GrandQC's test set, which people labelled, into slides and answer keys for score.py.

    python labelled.py grandqc MPP20-FOLDER     # zenodo 14039591, MPP20.tar unpacked

GrandQC's test set is for non-commercial research (CC BY-NC-SA 4.0). It is only for scoring: do
not copy it anywhere, and do not tune or train anything Patina ships on it.

Writes $QC_BENCH/<set>/slides/*.tif and <set>/key/*.png. A key pixel is 8 µm and holds one of
CLASSES, or 255 where nobody labelled.
"""
import glob, os, re, sys
from collections import defaultdict
from concurrent.futures import ProcessPoolExecutor

import numpy as np
from PIL import Image

from make import KEY_UM, ROOT, save, shard

CLASSES = ["background", "tissue", "fold", "dark spot", "pen", "bubble", "blur", "artefact"]
NONE = 255
# GrandQC's numbers: 0 not labelled, 1 tissue, 2 fold, 3 dark spot, 4 pen, 5 edge or bubble, 6 out of focus, 7 background
GRANDQC = np.array([NONE, 1, 2, 3, 4, 5, 6, 0] + [NONE] * 248, np.uint8)
GLASS = 244


def out(name):
    for d in ("slides", "key"):
        os.makedirs(f"{ROOT}/{name}/{d}", exist_ok=True)


def grandqc_slide(folder):
    """The labelled tiles of one slide, back in their places; glass where there is no tile."""
    T = []
    for p in glob.glob(glob.escape(folder) + "/ALL/*.jpg"):
        x, y, w = map(int, re.search(r"x=(\d+),y=(\d+),w=(\d+)", p).groups())
        T.append((x, y, w, p))
    if not T:
        return None
    step, um = 3889.15, 2.0
    x0, y0 = min(t[0] for t in T), min(t[1] for t in T)
    at = [(round((x - x0) / step) * 512, round((y - y0) / step) * 512, p) for x, y, _, p in T]
    W, H = max(t[0] for t in at) + 512, max(t[1] for t in at) + 512
    a = np.full((H, W, 3), GLASS, np.uint8)
    k = round(KEY_UM / um)
    key = np.full((H // k, W // k), NONE, np.uint8)
    for x, y, p in at:
        a[y:y + 512, x:x + 512] = np.asarray(Image.open(p).convert("RGB"))
        key[y // k:(y + 512) // k, x // k:(x + 512) // k] = GRANDQC[np.asarray(Image.open(p[:-3] + "png"))[k // 2::k, k // 2::k]]
    name = folder.split("/")[-2] + "-" + folder.split("/")[-1][:8] + folder.split("/")[-1][-6:]
    Image.fromarray(key).save(f"{ROOT}/grandqc/key/{name}.png")
    save(f"{ROOT}/grandqc/slides/{name}.tif", a, um)
    return name


if __name__ == "__main__":
    which, folder = sys.argv[1], sys.argv[2].rstrip("/")
    out(which)
    if which == "grandqc":
        with ProcessPoolExecutor(3) as ex:
            print(len([n for n in ex.map(grandqc_slide, shard(sorted(glob.glob(folder + "/*/*")))) if n]), "slides")
