#!/usr/bin/env python3
"""Score cell types against people's labels.

    score-cell-types.py CELLS.jsonl LABELS_FOLDER
    score-cell-types.py --pannuke FOLD.parquet FOLDER

CELLS.jsonl is what the example `cell_types` wrote. LABELS_FOLDER holds the
`*_nuclei.geojson` of PUMA (melanoma, doi:10.5281/zenodo.15050523, CC0), whose
ten types are read as the five of PanNuke; or the images and labels that
`--pannuke` takes from a fold of PanNuke, as on Hugging Face in
RationAI/PanNuke. A cell found is right when its middle is within 3 µm of a
labelled nucleus's middle, each used once, nearest first. Needs numpy and scipy;
`--pannuke` pyarrow and pillow too.
"""
import json
import sys
from collections import Counter
from pathlib import Path

import numpy as np
from scipy.spatial import cKDTree

REACH_UM = 3.0
TYPES = {
    "tumor": "Neoplastic",
    "lymphocyte": "Inflammatory",
    "plasma_cell": "Inflammatory",
    "neutrophil": "Inflammatory",
    "histiocyte": "Inflammatory",
    "melanophage": "Inflammatory",
    "stroma": "Connective",
    "endothelium": "Connective",
    "apoptosis": "Dead",
    "epithelium": "Epithelial",
}
CLASSES = ["Neoplastic", "Inflammatory", "Connective", "Dead", "Epithelial"]
TYPES.update({c: c for c in CLASSES})


def middle(ring):
    p = np.asarray(ring, float)
    p, o = p - p[0], p[0]
    q = np.roll(p, -1, 0)
    cross = p[:, 0] * q[:, 1] - q[:, 0] * p[:, 1]
    if abs(cross.sum()) < 1e-9:
        return p.mean(0) + o
    return ((p + q) * cross[:, None]).sum(0) / (3 * cross.sum()) + o


def labels(path):
    out = []
    for f in json.loads(path.read_text())["features"]:
        g = f["geometry"]
        parts = g["coordinates"] if g["type"] == "MultiPolygon" else [g["coordinates"]]
        ring = max((p[0] for p in parts), key=len)
        out.append((middle(ring), f["properties"]["classification"]["name"].removeprefix("nuclei_")))
    return out


def unpack(fold, folder):
    import io

    import pyarrow.parquet as pq
    from PIL import Image

    folder.mkdir(parents=True, exist_ok=True)
    n = 0
    for batch in pq.ParquetFile(fold).iter_batches(64):
        for row in batch.to_pylist():
            name = f"{Path(fold).stem}_{n:04}"
            (folder / f"{name}.png").write_bytes(row["image"]["bytes"])
            out = []
            for nucleus, kind in zip(row["instances"], row["categories"]):
                y, x = np.nonzero(np.asarray(Image.open(io.BytesIO(nucleus["bytes"]))))
                out.append([[x.mean() + 0.5, y.mean() + 0.5], CLASSES[kind]])
            (folder / f"{name}.json").write_text(json.dumps(out))
            n += 1


def pairs(a, b, reach):
    """Nearest first, each once."""
    if not len(a) or not len(b):
        return []
    near = cKDTree(a).sparse_distance_matrix(cKDTree(b), reach, output_type="coo_matrix")
    used_a, used_b, out = set(), set(), []
    for k in np.argsort(near.data, kind="stable"):
        i, j = int(near.row[k]), int(near.col[k])
        if i not in used_a and j not in used_b:
            used_a.add(i), used_b.add(j), out.append((i, j))
    return out


def f1(tp, found, there):
    return 2 * tp / (found + there) if found + there else float("nan")


def main():
    if sys.argv[1] == "--pannuke":
        return unpack(sys.argv[2], Path(sys.argv[3]))
    tables, missed, found, there, right, seen = Counter(), Counter(), Counter(), Counter(), Counter(), Counter()
    images = 0
    for line in open(sys.argv[1]):
        r = json.loads(line)
        cells, folder = r["cells"], Path(sys.argv[2])
        path, plain = folder / f"{r['image']}_nuclei.geojson", folder / f"{r['image']}.json"
        if path.exists():
            truth, mpp = labels(path), 0.2263
        elif plain.exists():
            truth, mpp = json.loads(plain.read_text()), 0.25
        else:
            continue
        images += 1
        at = np.array([c[0] for c in cells]).reshape(-1, 2)
        for i, j in pairs(at, np.array([t[0] for t in truth]).reshape(-1, 2), REACH_UM / mpp):
            tables[truth[j][1], cells[i][1]] += 1
        found.update(c[1] for c in cells)
        seen.update(t[1] for t in truth)
    there.update({c: sum(n for t, n in seen.items() if TYPES[t] == c) for c in CLASSES})
    matched = sum(tables.values())
    print(f"{images} images, {sum(seen.values())} labelled nuclei, {sum(found.values())} found")
    n, m = sum(found.values()), sum(seen.values())
    print(f"any type: F1 {f1(matched, n, m):.3f}, precision {matched / n:.3f}, recall {matched / m:.3f}")
    if set(found) <= {None}:
        return
    agree = 0
    for c in CLASSES:
        tp = sum(k for (t, p), k in tables.items() if TYPES[t] == c and p == c)
        agree += tp
        print(
            f"{c:13} F1 {f1(tp, found[c], there[c]):.3f}, precision {tp / max(found[c], 1):.3f}, "
            f"recall {tp / max(there[c], 1):.3f}, {there[c]} labelled, {found[c]} found"
        )
    print(f"right type, of the nuclei both have: {agree / matched:.3f}")
    print(f"{'labelled as':13}" + "".join(f"{c:>14}" for c in CLASSES) + f"{'not found':>14}")
    for t in sorted(seen, key=seen.get, reverse=True):
        row = [tables[t, c] for c in CLASSES]
        print(f"{t:13}" + "".join(f"{100 * k / seen[t]:13.0f}%" for k in row + [seen[t] - sum(row)]))


main()
