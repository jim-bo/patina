"""Cut the training patches for the artefact model: 768 x 768 pixels at 2 µm, mostly on tissue.

    QC_BENCH=... python patches.py      # reads src/ of training.json's slides, writes patches.npz
"""
import json, os, sys, zlib
from concurrent.futures import ProcessPoolExecutor

import cv2
import numpy as np
import tifffile

import damage

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.environ.get("QC_BENCH", "/tmp/qc-bench")
SIDE = 768


def cut(name):
    p = f"{ROOT}/src/{name}.tif"
    if not os.path.exists(p):
        return []
    a = tifffile.imread(p)
    g = np.random.default_rng(zlib.crc32(name.encode()))
    t = damage.tissue(a).astype(np.float32)
    share = cv2.boxFilter(t, -1, (SIDE // 8, SIDE // 8))
    h, w = a.shape[0] - SIDE, a.shape[1] - SIDE
    if h <= 0 or w <= 0:
        return []
    ys, xs = np.nonzero(share > .15)
    n = int(np.clip(t.sum() * 64 / SIDE**2 * 1.5, 12, 70))
    out = []
    for i in range(n):
        if i % 8 == 7 or not len(ys):  # some of the glass and the slide's edge too
            y, x = g.integers(h + 1), g.integers(w + 1)
        else:
            k = g.integers(len(ys))
            y, x = np.clip(ys[k] * 8 - SIDE // 2, 0, h), np.clip(xs[k] * 8 - SIDE // 2, 0, w)
        ok, b = cv2.imencode(".jpg", a[y:y + SIDE, x:x + SIDE, ::-1], [cv2.IMWRITE_JPEG_QUALITY, 95])
        out.append((name, int(y), int(x), b))
    return out


if __name__ == "__main__":
    S = json.load(open(HERE + "/training.json"))
    with ProcessPoolExecutor(3) as ex:
        P = [x for L in ex.map(cut, [s["slide"] for s in S]) for x in L]
    np.savez(ROOT + "/patches.npz", slide=np.array([p[0] for p in P]), at=np.array([p[1:3] for p in P]),
             size=np.array([len(p[3]) for p in P]), data=np.concatenate([p[3] for p in P]))
    print(len(P), "patches from", len({p[0] for p in P}), "slides")
