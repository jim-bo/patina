"""Score Patina's slide QC against the answer keys.

    python score.py planted tune|held-out [OUT.csv]
    python score.py labelled grandqc [OUT.csv]

--few scores one slide per planted damage, for a quick look while tuning.
--sum FILE.csv ... adds up the per-slide results of several machines (SHARD, see make.py)
instead of scoring.

Run from anywhere, with $QC_BENCH as for make.py. QC_EVAL names another build of the
qc_eval example, to score an older Patina. Reports are kept in $QC_BENCH/reports/<name>.jsonl
and read again with --again.
"""
import csv, json, os, subprocess, sys
from collections import defaultdict

import cv2
import numpy as np
from PIL import Image

from make import KEY_UM

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.environ.get("QC_BENCH", "/tmp/qc-bench")
EVAL = os.environ.get("QC_EVAL", HERE + "/../../target/release/examples/qc_eval")
TAG = os.environ.get("QC_TAG", "now")
Image.MAX_IMAGE_PIXELS = None
KINDS = ["blur", "fold", "bubble", "pen"]
FOUND = .25  # share of the damage that must be outlined


def reports(name, paths):
    """Patina's report on each slide, by file name without its ending."""
    p = f"{ROOT}/reports/{name}-{TAG}.jsonl"
    os.makedirs(ROOT + "/reports", exist_ok=True)
    if "--again" not in sys.argv or not os.path.exists(p):
        open(p + ".list", "w").write("\n".join(paths))
        with open(p, "w") as f:
            subprocess.run([EVAL, p + ".list"], stdout=f, check=True)
    R = {}
    for line in open(p):
        r = json.loads(line)
        if "error" in r:
            print("ERROR", r["path"], r["error"], file=sys.stderr)
        else:
            R[os.path.basename(r["path"])[:-4]] = dict(r["report"], seconds=r["seconds"])
    return R


def draw(polys, shape, scale):
    """Polygons (outer ring, then holes) in slide pixels as a mask at `scale`. Older reports have
    bare rings."""
    m = np.zeros(shape, np.uint8)
    for rings in polys:
        if rings and isinstance(rings[0][0], (int, float)):
            rings = [rings]
        one = np.zeros(shape, np.uint8) if len(rings) > 1 else m
        for i, r in enumerate(rings):
            cv2.fillPoly(one, [np.round(np.array(r) * scale * 16).astype(np.int32)], 1 if i == 0 else 0, shift=4)
        if one is not m:
            m |= one
    return m > 0


def artefacts(r, shape, scale):
    out = {k: np.zeros(shape, bool) for k in KINDS}
    for a in r.get("artefacts", []):
        if a["kind"] in out:
            out[a["kind"]] |= draw([a["outline"]], shape, scale)
    return out


def key(path):
    return np.asarray(Image.open(path))


def write(rows, default):
    out = [a for a in sys.argv[3:] if not a.startswith("--")]
    p = out[0] if out else default
    with open(p, "w", newline="") as f:
        w = csv.DictWriter(f, rows[0], extrasaction="ignore")
        w.writeheader()
        w.writerows(rows)


def planted(split):
    K = list(csv.DictReader(open(f"{ROOT}/key-{split}.csv")))
    if "--few" in sys.argv:  # one slide per damage, on one good slide where that can be: a quick look
        names = sorted({k["source_slide"] for k in K}, key=lambda s: sum(k["source_slide"] == s for k in K), reverse=True)
        first = {}
        for k in sorted(K, key=lambda k: names.index(k["source_slide"])):
            if k["kind"] != "good":
                first.setdefault(k["size"], k)
        of = {k["source_slide"] for k in first.values()}
        K = [k for k in K if k in list(first.values()) or k["kind"] == "good" and k["source_slide"] in of]
    R = reports(split, [f"{ROOT}/slides/{k['id']}.tif" for k in K])
    good = {k["source_slide"]: k for k in K if k["kind"] == "good"}
    rows, base = [], {}
    for k in sorted(K, key=lambda k: k["kind"] != "good"):
        if k["id"] not in R:
            continue
        r, m = R[k["id"]], key(f"{ROOT}/key/{k['id']}.png") > 0
        scale = 1 / max(1, round(KEY_UM / float(k["um_per_px"])))  # a key cell is a whole number of pixels, as in make.py
        T = draw(r["tissue"], m.shape, scale)
        A = artefacts(r, m.shape, scale)
        g = good[k["source_slide"]]["id"]
        if k["kind"] == "good":
            base[g] = (A, T, r)
        A0, T0, r0 = base[g]
        row = dict(k, tissue_mm2=round(r["tissue_mm2"], 2), blur=round(r["blur"], 3), pen_marks=r["pen_marks"],
                   seconds=round(r["seconds"], 2))
        for a in KINDS:
            row["share_" + a] = round(float((A[a] & T0).sum() / max(1, T0.sum())), 4)
        kind = k["kind"]
        if kind in KINDS:
            on = m & (T0 | T) if kind != "pen" else m
            row["damaged_share"] = round(float((m & T0).sum() / max(1, T0.sum())), 4)
            # What was outlined there before the damage does not count.
            new = lambda a: float((A[a] & ~A0[a] & on).sum() / max(1, on.sum()))
            row["outlined"] = round(new(kind), 3)
            anyk = np.any([A[a] & ~A0[a] for a in KINDS], 0)
            row["outlined_any"] = round(float((anyk & on).sum() / max(1, on.sum())), 3)
            # The numbers alone, which every version of slide QC reports.
            if kind == "blur":
                row["number_moved"] = r["blur"] - r0["blur"] >= row["damaged_share"] / 2
            elif kind == "pen":
                row["number_moved"] = r["pen_marks"] > r0["pen_marks"]
            else:
                row["number_moved"] = False
            row["result"] = "outlined" if row["outlined"] >= FOUND else "outlined as something else" if row["outlined_any"] >= FOUND else "number only" if row["number_moved"] else "missed"
        elif kind == "stain":
            row["tissue_kept"] = round(float((T & T0).sum() / max(1, T0.sum())), 3)
        rows.append(row)
    F = list(dict.fromkeys(x for r in rows for x in r))
    rows = [{f: r.get(f, "") for f in F} for r in rows]
    show_planted(split, rows)
    write(rows, f"{ROOT}/planted-{split}.csv")


def show_planted(split, rows):
    by = defaultdict(list)
    for r in rows:
        by[r["size"]].append(r)
    print(f"{split}: {'damage':44} n  outlined  other kind  number only  missed")
    for s, L in by.items():
        c = lambda v: sum(r.get("result") == v for r in L)
        if L[0]["kind"] in KINDS:
            print(f"  {s:52} {len(L):2} {c('outlined'):6} {c('outlined as something else'):10} {c('number only'):10} {c('missed'):10}")
        elif L[0]["kind"] == "stain":
            print(f"  {s:52} {len(L):2}  tissue kept {np.median([r['tissue_kept'] for r in L]):.0%} (worst {min(r['tissue_kept'] for r in L):.0%})")
    G = by["good"]
    print(f"  good slides ({len(G)}): tissue wrongly outlined, median / worst; slides over 1%")
    for a in KINDS:
        v = [r["share_" + a] for r in G]
        print(f"    {a:7} {np.median(v):.2%} / {max(v):.2%}; {sum(x > .01 for x in v)}")
    print(f"    blur number: median {np.median([r['blur'] for r in G]):.3f}, worst {max(r['blur'] for r in G):.3f}; pen marks on {sum(r['pen_marks'] > 0 for r in G)}")
    print(f"  seconds a slide: median {np.median([r['seconds'] for r in rows]):.1f}, longest {max(r['seconds'] for r in rows):.1f}")


def labelled(name):
    """Pixels: of what people marked as each kind, how much Patina outlined as that kind, and of
    what Patina outlined inside the marked areas, how much people agree with."""
    from labelled import CLASSES, NONE
    D = f"{ROOT}/{name}"
    S = sorted(f[:-4] for f in os.listdir(D + "/slides") if f.endswith(".tif"))
    R = reports(name, [f"{D}/slides/{s}.tif" for s in S])
    rows = []
    for s in S:
        if s not in R:
            continue
        K = key(f"{D}/key/{s}.png")
        seen = K != NONE
        A = artefacts(R[s], K.shape, 2 / 8)
        T = draw(R[s]["tissue"], K.shape, 2 / 8)
        row = dict(slide=s)
        art = np.any([K == CLASSES.index(c) for c in ("fold", "dark spot", "pen", "bubble", "blur", "artefact")], 0)
        pairs = {a: (A[a], K == CLASSES.index(a)) for a in KINDS}
        pairs["any artefact"] = (np.any(list(A.values()), 0), art)
        pairs["tissue"] = (T, (K == 1) | (art & T))
        for a, (p, t) in pairs.items():
            p = p & seen
            row[a + "_marked"], row[a + "_outlined"], row[a + "_both"] = int(t.sum()), int(p.sum()), int((p & t).sum())
        rows.append(row)
    show_labelled(name, rows)
    write(rows, f"{ROOT}/labelled-{name}.csv")


def show_labelled(name, rows):
    tot = defaultdict(lambda: np.zeros(3))
    for row in rows:
        for a in KINDS + ["any artefact", "tissue"]:
            b, t, p = (row[f"{a}_{x}"] for x in ("both", "marked", "outlined"))
            tot[a] += [b, t, p]
            if t >= 80 and a != "tissue":  # 0.005 mm²
                tot[a + " slides"] += [b >= FOUND * t, 1, 0]
    print(f"{name}: {len(rows)} slides")
    for a in KINDS + ["any artefact", "tissue"]:
        b, t, p = tot[a]
        if not t:
            continue
        sl = tot.get(a + " slides", np.zeros(3))
        print(f"  {a:13} marked {t * 64e-6:7.1f} mm²: found {b / t:5.1%}, right {b / max(p, 1):5.1%}, Dice {2 * b / max(t + p, 1):.3f}"
              + (f"; slides with a quarter of it found {int(sl[0])} of {int(sl[1])}" if sl[1] else ""))


def parts(paths):
    """Per-slide results written by several machines, in one list."""
    def value(v):
        try:
            return float(v)
        except ValueError:
            return v
    return [{k: value(v) for k, v in r.items()} for p in paths for r in csv.DictReader(open(p))]


if __name__ == "__main__":
    what, which = sys.argv[1:3]
    if "--sum" in sys.argv:
        dict(planted=show_planted, labelled=show_labelled)[what](which, parts(sys.argv[sys.argv.index("--sum") + 1:]))
    else:
        dict(planted=planted, labelled=labelled)[what](which)
