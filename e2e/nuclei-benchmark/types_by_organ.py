"""KongNet's types of nuclei by organ, on PanNuke fold 3, into results/types-by-organ.csv.

    python types_by_organ.py list FOLD.parquet FOLDER > images.txt
    cell_types kongnet-he.json 0.25 cells.jsonl $(cat images.txt)     (an example of patina-analysis)
    python types_by_organ.py score FOLD.parquet FOLDER cells.jsonl...

FOLDER is what `scripts/score-cell-types.py --pannuke FOLD.parquet FOLDER` made. 50 images of
each of the 19 organs in a fixed order, or all where there are fewer. PanNuke names no patients.
"""
import csv
import hashlib
import json
import sys
from collections import defaultdict
from pathlib import Path

import numpy as np
from by_cancer import ORGANS
from score import DRAWS, REACH_UM, by_centre
from sets import HERE

EACH, UM = 50, 0.25


def tissues(fold):
    import pyarrow.parquet as pq

    table = pq.read_table(fold, columns=["tissue"])
    names = json.loads(pq.read_schema(fold).metadata[b"huggingface"])["info"]["features"]["tissue"]["names"]
    of = defaultdict(list)
    for i, k in enumerate(table["tissue"].to_pylist()):
        of[names[k].lower()].append(f"{Path(fold).stem}_{i:04}")
    return {ORGANS.get(t, t): sorted(ids, key=lambda i: hashlib.sha256(f"patina-types-1|{i}".encode()).hexdigest())[:EACH]
            for t, ids in of.items()}


def ranged(counts, value):
    """value(sums) with its 95% range, from drawing the images again."""
    a = np.array(counts, float)
    drawn = a[np.random.default_rng(1).integers(len(a), size=(DRAWS, len(a)))].sum(1)
    return [round(float(v), 4) for v in (value(a.sum(0)), *np.percentile(value(drawn.T), [2.5, 97.5]))]


def score(fold, folder, *files):
    of, counts = tissues(fold), {}
    wanted = {i for ids in of.values() for i in ids}
    for file in files:
        for line in open(file):
            r = json.loads(line)
            if r["image"] not in wanted:
                continue
            truth = json.loads((Path(folder) / f"{r['image']}.json").read_text())
            at, marked = (np.array([c[0] for c in rows]).reshape(-1, 2) for rows in (r["cells"], truth))
            pairs = by_centre(at, marked, REACH_UM / UM)
            same = sum(r["cells"][i][1] == truth[j][1] for i, j in pairs)
            counts[r["image"]] = (len(pairs), len(at), len(marked), same)
    if missing := wanted - set(counts):
        sys.exit(f"{len(missing)} images missing, such as {min(missing)}")
    lines = []
    for organ, ids in [*sorted(of.items()), ("all", sorted(wanted))]:
        some = [counts[i] for i in ids]
        right, right_low, right_high = ranged(some, lambda s: s[3] / s[0])
        f1, f1_low, f1_high = ranged(some, lambda s: 2 * s[0] / (s[1] + s[2]))
        lines.append({"method": "kongnet-he", "run": "patina-shipped", "set": "pannuke", "organ": organ, "images": len(some),
                      "labelled": sum(c[2] for c in some), "right_type": right, "right_type_low": right_low,
                      "right_type_high": right_high, "f1": f1, "f1_low": f1_low, "f1_high": f1_high})
    with open(HERE / "results/types-by-organ.csv", "w", newline="") as f:
        w = csv.DictWriter(f, lines[0], lineterminator="\n")
        w.writeheader()
        w.writerows(lines)


if __name__ == "__main__":
    if sys.argv[1] == "list":
        print("\n".join(f"{sys.argv[3]}/{i}.png" for ids in tissues(sys.argv[2]).values() for i in ids))
    else:
        score(*sys.argv[2:])
