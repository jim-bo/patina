"""Scores maps of nuclei against people's labels, or against another program's map.

    python score.py                 every run in $NUC_BENCH/runs, into results/

A run is a folder runs/METHOD/RUN/SET with an .npz for each image: `labels`, a map
as in sets.py. RUN is a name in runs.toml.

Two rules say when a nucleus is found, each label and each outline used once:
  outline  they overlap by at least half (intersection over union >= 0.5)
  centre   their centres are within 3 µm, nearest first
Counts are added up over images, then F1 is worked out. Its 95% range comes from
drawing the groups (patients, or images where the patient isn't known) again.
"""
import csv
import sys
from concurrent.futures import ProcessPoolExecutor

import numpy as np
from scipy.spatial import cKDTree
from sets import HERE, ROOT, SETS, from_map, listed

HALF, REACH_UM, DRAWS = 0.5, 3.0, 2000
EDGE_UM = 8.0
SPECK = 10  # pixels


def by_outline(a, b):
    """Pairs of numbers whose outlines overlap by at least half. a and b are maps."""
    na, nb = int(a.max()), int(b.max())
    if not na or not nb:
        return []
    both = np.bincount(a.ravel().astype(np.int64) * (nb + 1) + b.ravel(), minlength=(na + 1) * (nb + 1))
    both = both.reshape(na + 1, nb + 1)
    size_a, size_b = both.sum(1), both.sum(0)
    inner = both[1:, 1:]
    iou = inner / (size_a[1:, None] + size_b[None, 1:] - inner + 1e-12)
    # Above a half a pair is the only one for both. At exactly a half there can be
    # two, so take the best first.
    i, j = np.nonzero(iou >= HALF - 1e-9)
    return once(i, j, -iou[i, j])


def by_centre(a, b, reach):
    if not len(a) or not len(b):
        return []
    near = cKDTree(a).sparse_distance_matrix(cKDTree(b), reach, output_type="coo_matrix")
    return once(near.row, near.col, near.data)


def once(i, j, cost):
    used_i, used_j, out = set(), set(), []
    for k in np.argsort(cost, kind="stable"):
        p, q = int(i[k]), int(j[k])
        if p not in used_i and q not in used_j:
            used_i.add(p), used_j.add(q), out.append((p, q))
    return out


def count(found, truth, rule, um):
    """(right, found, there) for one image. `found` and `truth` are label forms."""
    if rule == "outline":
        pairs = by_outline(found["labels"], truth["labels"])
    else:
        pairs = by_centre(found["centres"], truth["centres"], REACH_UM / um)
    n = len(found["centres"])
    if truth.get("unsure") is not None and n:
        # What people could not tell counts neither for nor against.
        h, w = truth["unsure"].shape
        x, y = np.floor(found["centres"]).astype(int).T
        vague = truth["unsure"][np.clip(y, 0, h - 1), np.clip(x, 0, w - 1)]
        vague[[p for p, _ in pairs]] = False
        n -= int(vague.sum())
    return len(pairs), n, len(truth["centres"])


def agreement(ours, theirs, um, edge):
    """(right, found, there) for Patina's map against the original's. With `edge`,
    without the nuclei whose centre is within 8 µm of the image's edge: at the edge
    each program makes up its own surroundings, which a whole slide has not."""
    pairs = by_outline(ours["labels"], theirs["labels"])
    h, w = ours["labels"].shape
    m = EDGE_UM / um if edge else 0

    def inner(centres):
        return ((centres >= m) & (centres <= np.array([w, h]) - m)).all(1)

    a, b = inner(ours["centres"]), inner(theirs["centres"])
    # A pair counts when both are inside, and is left out whole when one is not.
    for i, j in pairs:
        a[i] = b[j] = a[i] and b[j]
    return sum(bool(a[i]) for i, _ in pairs), int(a.sum()), int(b.sum())


def f1(right, found, there):
    return 2 * right / (found + there) if found + there else float("nan")


def summary(counts, groups):
    """counts: one (right, found, there) per image. groups: whom each belongs to."""
    counts = np.asarray(counts, float).reshape(-1, 3)
    names, at = np.unique(groups, return_inverse=True)
    per = np.zeros((len(names), 3))
    np.add.at(per, at, counts)
    right, found, there = counts.sum(0)
    pick = np.random.default_rng(1).integers(len(names), size=(DRAWS, len(names)))
    drawn = per[pick].sum(1)
    low, high = np.nanpercentile(2 * drawn[:, 0] / np.maximum(drawn[:, 1] + drawn[:, 2], 1), [2.5, 97.5])
    each = np.array([f1(*c) for c in counts])
    each = np.sort(each[~np.isnan(each)])
    worst = each[: max(1, round(len(each) / 10))].mean() if len(each) else float("nan")
    return {
        "images": len(counts), "labelled": int(there), "outlined": int(found), "f1": f1(right, found, there),
        "f1_low": low, "f1_high": high, "share_found": right / there if there else float("nan"),
        "share_right": right / found if found else float("nan"),
        "count_ratio": found / there if there else float("nan"), "worst_tenth_f1": worst,
    }


def read(path):
    with np.load(path) as z:
        return {k: z[k] for k in z.files}


def read_run(folder, i):
    return from_map(read(folder / f"{i}.npz")["labels"])


def runs():
    for d in sorted((ROOT / "runs").glob("*/*/*")):
        if d.is_dir():
            yield d.parts[-3], d.parts[-2], d.parts[-1], d


def shattered(truth):
    """Whether a published label map is broken: most of its nuclei are specks under
    10 pixels. Known for one image of CellBinDB, whose 40 or so nuclei are in 5,500 pieces."""
    size = np.bincount(truth["labels"].ravel())[1:]
    return bool(truth["outlined"].all()) and len(size) > 0 and (size < SPECK).mean() > 0.5


def outlined(path):
    with np.load(path) as z:
        return bool(z["outlined"].all())


def by_part(rows, by_image):
    """The summary of a set, then of each of its parts."""
    rows = [r for r in rows if r["id"] in by_image]
    for part in ["", *sorted({r["part"] for r in rows if r["part"]})]:
        some = [r for r in rows if part in ("", r["part"])]
        yield part, summary([by_image[r["id"]] for r in some], [r["group"] for r in some])


def one(task):
    """The four tables' lines for one run on one set."""
    method, run, name, folder, original = task
    lines, agree, per_image = [], [], []
    rows, info = listed(name), SETS[name]
    missing = [r["id"] for r in rows if not (folder / f"{r['id']}.npz").exists()]
    if missing:
        sys.exit(f"{folder}: {len(missing)} of {len(rows)} images missing, such as {missing[0]}")
    head = {"method": method, "run": run, "set": name}
    took = [float(np.load(folder / f"{r['id']}.npz")["seconds"]) for r in rows]
    speed = [head | {"images": len(rows), "median_seconds": float(np.median(took))}]
    rules, against = [], ("", "without") if run == "patina-same" and original else ()
    if info["rule"]:
        whole = all(outlined(ROOT / "labels" / name / f"{r['id']}.npz") for r in rows)
        rules = ["outline", "centre"] if whole else ["centre"]
    # One image at a time: a set's maps together can be more than the memory holds.
    counts, same = {rule: {} for rule in rules}, {edge: {} for edge in against}
    for i in (r["id"] for r in rows):
        ours = read_run(folder, i)
        if rules:
            truth = read(ROOT / "labels" / name / f"{i}.npz")
            if shattered(truth):
                print(f"{method} {run}: left out {i}, whose labels are broken")
            else:
                for rule in rules:
                    counts[rule][i] = count(ours, truth, rule, info["um"])
        if against:
            theirs = read_run(original, i)
            for edge in against:
                same[edge][i] = agreement(ours, theirs, info["um"], edge)
    for rule, by_image in counts.items():
        lines += [head | {"part": part, "rule": rule} | s for part, s in by_part(rows, by_image)]
        per_image += [head | {"image": i, "rule": rule, "right": c[0], "found": c[1], "labelled": c[2]}
                      for i, c in by_image.items()]
    for edge, by_image in same.items():  # broken labels don't matter between two programs
        agree += [{"method": method, "set": name, "part": part, "edge": edge or "with"} | s
                  for part, s in by_part(rows, by_image)]
    return lines, agree, per_image, speed


def main():
    by_name = {(m, r, s): d for m, r, s, d in runs()}
    tasks = [(m, r, s, d, by_name.get((m, "original", s))) for (m, r, s), d in by_name.items()]
    with ProcessPoolExecutor() as pool:
        tables = [sum(t, []) for t in zip(*pool.map(one, tasks))]
    lines, agree, per_image, speed = tables
    out = HERE / "results"
    out.mkdir(exist_ok=True)
    for file, table in (("scores", lines), ("agreement", agree), ("images", per_image), ("speed", speed)):
        if table:
            with open(out / f"{file}.csv", "w", newline="") as f:
                w = csv.DictWriter(f, table[0], lineterminator="\n")
                w.writeheader()
                w.writerows({k: round(v, 4) if isinstance(v, float) else v for k, v in r.items()} for r in table)
    for r in lines:
        if not r["part"]:
            print(f"{r['method']:16} {r['run']:15} {r['set']:10} {r['rule']:8} F1 {r['f1']:.3f} "
                  f"({r['f1_low']:.3f} to {r['f1_high']:.3f}), found {r['share_found']:.1%}, right {r['share_right']:.1%}")
    for r in agree:
        if not r["part"]:
            print(f"{r['method']:16} against the original on {r['set']}, {r['edge']} the edge: F1 {r['f1']:.4f}")


if __name__ == "__main__":
    main()
