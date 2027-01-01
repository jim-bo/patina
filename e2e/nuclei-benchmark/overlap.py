"""Looked for test images in PanNuke, which KongNet and Cellpose-SAM learned from. Kept to show how.

    python overlap.py folds FOLD1.npy FOLD2.npy FOLD3.npy      how many images of fold 3 border one of folds 1 and 2
    python overlap.py find  FOLD1.npy FOLD2.npy FOLD3.npy DIR  which images in DIR show tissue that is in PanNuke

FOLD*.npy hold the images of a fold, (n, 256, 256, 3). DIR has our test images as PNG, at 0.25 µm per pixel. `find` needs
opencv-python-headless, and about 5 minutes for all of PanNuke. It finds the same place, not another place on the same slide.
"""
import collections
import pathlib
import sys
from multiprocessing import Pool

import numpy as np

ALIKE = 0.9  # correlation of two edges. Two columns side by side in one image: see `folds`


def folds(images, fold):
    """An image borders another when the pixels along their edges run on."""
    def edge(e):
        e = e.astype(np.float32).reshape(len(e), -1)
        e -= e.mean(1, keepdims=True)
        return e / (np.linalg.norm(e, axis=1, keepdims=True) + 1e-6)

    print("two columns side by side in one image, median:", np.median((edge(images[:, :, 100]) * edge(images[:, :, 101])).sum(1)))
    sides = {"right": edge(images[:, :, -1]), "left": edge(images[:, :, 0]), "below": edge(images[:, -1]), "above": edge(images[:, 0])}
    test = fold == 3
    for name, others in (("folds 1 and 2", fold != 3), ("fold 1", fold == 1)):
        best = np.max([(sides[a][test] @ sides[b][others].T).max(1) for a, b in
                       (("right", "left"), ("left", "right"), ("below", "above"), ("above", "below"))], axis=0)
        print(f"images of fold 3 that border one of {name}: {(best > ALIKE).mean():.0%}")


def points(image, most=150):
    import cv2

    at, what = cv2.SIFT_create(most).detectAndCompute(cv2.cvtColor(image, cv2.COLOR_RGB2GRAY), None)
    if what is None:
        return np.zeros((0, 2), np.float32), np.zeros((0, 128), np.float32)
    return np.float32([p.pt for p in at]), what.astype(np.float32)


def find(images, where):
    """Points that look alike, and lie alike once one image is turned, moved and resized."""
    import cv2
    from PIL import Image

    with Pool() as p:
        known = p.map(points, images, chunksize=50)
    at, what = (np.concatenate([k[i] for k in known]) for i in (0, 1))
    owner = np.repeat(np.arange(len(known)), [len(k[0]) for k in known])
    index = cv2.flann.Index(what, {"algorithm": 1, "trees": 4})
    for file in sorted(pathlib.Path(where).glob("*.png")):
        image = np.asarray(Image.open(file).convert("RGB"))
        here, looks = points(image, max(200, image.shape[0] * image.shape[1] // 500))
        if len(here) < 4:
            continue
        near, far = index.knnSearch(looks, 2, params={"checks": 48})
        good = (far[:, 0] < 0.64 * far[:, 1]) | (owner[near[:, 0]] == owner[near[:, 1]])
        for which, n in collections.Counter(owner[near[good, 0]]).most_common(3):
            if n < 4:
                break
            mine = good & (owner[near[:, 0]] == which)
            turn, kept = cv2.estimateAffinePartial2D(here[mine], at[near[mine, 0]], ransacReprojThreshold=3)
            if turn is not None and 0.5 < np.hypot(turn[0, 0], turn[1, 0]) < 2 and kept.sum() >= 8:
                print(f"{file.name}: {kept.sum()} points in image {which} of PanNuke")


if __name__ == "__main__":
    each = [np.load(f) for f in sys.argv[2:5]]
    every = np.concatenate(each)
    folds(every, np.repeat([1, 2, 3], [len(x) for x in each])) if sys.argv[1] == "folds" else find(every, sys.argv[5])
