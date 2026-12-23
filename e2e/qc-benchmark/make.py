"""Damage the good slides in sources.json, one kind at a time, and keep an answer key.

    python make.py [tune|held-out ...]

SHARD=2/8 makes the second of eight shares of the source slides, for several machines.

Writes $QC_BENCH/slides/<id>.tif, key/<id>.png (what was damaged, at KEY_UM) and
key-<split>.csv.
"""
import csv, hashlib, json, os, sys, zlib
from concurrent.futures import ProcessPoolExecutor

import numpy as np
import tifffile
from PIL import Image

import damage

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.environ.get("QC_BENCH", "/tmp/qc-bench")
KEY_UM = 8.0
PER_TYPE = 8  # slides per kind and size, in each split

SPEC = (
    [("blur", dict(share=s, radius_um=r)) for s in (.05, .25) for r in (3, 6, 12, 24)]
    + [("fold", dict(width_um=w, length_mm=l)) for w, l in ((60, 2), (120, 3), (250, 4))]
    + [("bubble", dict(diameter_mm=d)) for d in (.6, 1.5, 4)]
    + [("pen", dict(ink=i, length_mm=6, width_mm=.8)) for i in ("black", "blue", "green", "red")]
    + [("stain", dict(h=h, e=e)) for h, e in ((.4, .4), (.25, 1), (1, .25), (1.9, 1.9))]
)


def label(kind, o):
    return kind + " " + " ".join(f"{k}={v}" for k, v in o.items()) if o else kind


def save(path, a, um):
    """A tiled pyramid with its pixel size, as a scanner writes."""
    import cv2
    with tifffile.TiffWriter(path, bigtiff=True) as t:
        i = 0
        while True:
            res = 1e4 / (um * 2**i)
            t.write(a, tile=(256, 256), compression="jpeg", compressionargs={"level": 90}, photometric="rgb",
                    resolution=(res, res), resolutionunit="CENTIMETER", subfiletype=1 if i else 0,
                    software=False, metadata=None)
            if max(a.shape[:2]) < 700:
                return
            a = cv2.resize(a[: a.shape[0] // 2 * 2, : a.shape[1] // 2 * 2], None, fx=.5, fy=.5, interpolation=cv2.INTER_AREA)
            i += 1


def key_mask(m, um):
    k = max(1, round(KEY_UM / um))
    h, w = m.shape[0] // k, m.shape[1] // k
    return m[: h * k, : w * k].reshape(h, k, w, k).mean((1, 3)) >= .5


def one(job):
    src, split, kind, o = job
    j = json.load(open(f"{ROOT}/src/{src}.tif.json"))
    um = j["um"]
    name = "Q" + hashlib.sha256(f"{src}|{label(kind, o)}".encode()).hexdigest()[:9]
    row = dict(id=name, split=split, kind=kind, size=label(kind, o), source_slide=src, um_per_px=round(um, 4),
               options=json.dumps(o))
    p = f"{ROOT}/slides/{name}.tif"
    if os.path.exists(p) and os.path.exists(f"{ROOT}/key/{name}.png"):
        return row
    a = tifffile.imread(f"{ROOT}/src/{src}.tif")
    if kind == "good":
        m = np.zeros(a.shape[:2], bool)
    else:
        g = np.random.default_rng(zlib.crc32(name.encode()))
        m = damage.KINDS[kind](a, um, g, **o)
    Image.fromarray(key_mask(m, um)).save(f"{ROOT}/key/{name}.png")
    save(p + ".part", a, um)
    os.replace(p + ".part", p)
    return row


def shard(L):
    """This machine's share of a list."""
    k, n = map(int, os.environ.get("SHARD", "1/1").split("/"))
    return L[k - 1::n]


def jobs(split, names):
    out = [(s, split, "good", {}) for s in names]
    # Each kind and size goes on PER_TYPE slides, dealt round so every slide gets its share.
    i = 0
    for kind, o in SPEC:
        for _ in range(PER_TYPE):
            out.append((names[i % len(names)], split, kind, o))
            i += 1
        if len(names) % PER_TYPE == 0:
            i += 1
    return out


if __name__ == "__main__":
    want = sys.argv[1:] or ["tune", "held-out"]
    S = json.load(open(HERE + "/sources.json"))
    os.makedirs(ROOT + "/slides", exist_ok=True)
    os.makedirs(ROOT + "/key", exist_ok=True)
    # By source slide: a damaged slide is scored against the good one it was made from.
    mine = {s["slide"] for s in shard(S)}
    J = [x for sp in want for x in jobs(sp, [s["slide"] for s in S if s["split"] == sp]) if x[0] in mine]
    with ProcessPoolExecutor(3) as ex:
        rows = list(ex.map(one, J))
    for sp in want:
        mine = list({r["id"]: r for r in rows if r["split"] == sp}.values())
        with open(f"{ROOT}/key-{sp}.csv", "w", newline="") as f:
            w = csv.DictWriter(f, mine[0])
            w.writeheader()
            w.writerows(mine)
        print(sp, len(mine), "slides")
