#!/usr/bin/env python3
"""Check Patina's Cellpose-SAM cell detection against the `cellpose` Python package.

Runs both on the same image with the same weights file and settings, matches
the cells (intersection over union >= 0.5) and reports precision, recall,
F1 and the mean IoU of matched pairs, overall and away from the image edges.

    python3 scripts/compare-cellpose.py --models ~/patina-data/models \
        --image img02.png --channel G --nuclear B
    python3 scripts/compare-cellpose.py --models ~/patina-data/models \
        --image he.png --rgb

--models is a folder with the cellpose-sam card and weights, as Patina's
Analyze > Download models leaves them. Without --image it downloads img02.png
from the Cellpose gallery (www.cellpose.org; green cytoplasm, blue nuclei).
Needs `pip install "cellpose>=4,<5" pillow`, and builds the `cellpose_image`
example with cargo. Python runs in float32 (use_bfloat16=False) unless
--bfloat16, as Patina does.
"""

import argparse
import json
import os
import subprocess
import sys
import tempfile
import urllib.request

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
GALLERY = "https://www.cellpose.org/static/images/img02.png"
RGB = {"R": 0, "G": 1, "B": 2}


def run_python(img, card, card_path, args):
    from cellpose import models

    weights = os.path.join(os.path.dirname(card_path), card["file"])
    model = models.CellposeModel(pretrained_model=weights, gpu=False, use_bfloat16=args.bfloat16)
    if not args.rgb:
        idx = [RGB[args.channel]] + ([RGB[args.nuclear]] if args.nuclear else [])
        img = img[..., idx]
    masks, _, _ = model.eval(
        img,
        diameter=args.diameter or card.get("diam_mean", 30.0),
        flow_threshold=card["flow_threshold"],
        cellprob_threshold=card["cellprob_threshold"],
        min_size=card["min_size"],
    )
    return masks


def run_patina(image, card_path, args, shape, work):
    import numpy as np

    out = os.path.join(work, "labels.u32")
    exe = ["cargo", "run", "-q", "--release", "-p", "patina-analysis", "--example", "cellpose_image", "--"]
    extra = ["--rgb"] if args.rgb else ["--channel", args.channel] + (["--nuclear", args.nuclear] if args.nuclear else [])
    if args.diameter:
        extra += ["--diameter", str(args.diameter)]
    res = subprocess.run(exe + [card_path, image, out] + extra, cwd=ROOT, check=True, capture_output=True, text=True)
    sys.stderr.write(res.stderr)
    summary = json.loads(res.stdout)
    return np.fromfile(out, "<u4").reshape(shape).astype(np.int32), summary


def iou_pairs(a, b, thresh=0.5):
    """Pairs (label in a, label in b, IoU) with IoU >= thresh; at thresholds
    of 0.5 and above each label is in at most one pair."""
    import numpy as np

    na, nb = int(a.max()), int(b.max())
    if na == 0 or nb == 0:
        return []
    inter = np.zeros((na + 1, nb + 1), np.int64)
    np.add.at(inter, (a.ravel(), b.ravel()), 1)
    union = inter.sum(1)[:, None] + inter.sum(0)[None, :] - inter
    iou = inter[1:, 1:] / np.maximum(union[1:, 1:], 1)
    return [(i + 1, j + 1, float(iou[i, j])) for i, j in np.argwhere(iou >= thresh)]


def interior_labels(lbl, margin):
    """Labels whose centroid is at least `margin` pixels from every edge."""
    import numpy as np

    h, w = lbl.shape
    out = set()
    for i in np.unique(lbl)[1:]:
        ys, xs = np.nonzero(lbl == i)
        if margin <= ys.mean() < h - margin and margin <= xs.mean() < w - margin:
            out.add(int(i))
    return out


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--models", required=True, help="folder with the exported .onnx and .json")
    ap.add_argument("--model", default="cellpose-sam")
    ap.add_argument("--image", help="PNG or JPEG to test on (default: Cellpose gallery img02.png)")
    ap.add_argument("--rgb", action="store_true", help="read the image as a brightfield RGB slide")
    ap.add_argument("--bfloat16", action="store_true", help="run Python in bfloat16, Cellpose's default")
    ap.add_argument("--channel", default="G", choices=sorted(RGB), help="cytoplasm channel (default G)")
    ap.add_argument("--nuclear", default="B", help="nuclear channel R, G or B, or '' for none (default B)")
    ap.add_argument("--diameter", type=float, help="cell diameter in pixels (default the model's, no rescale)")
    ap.add_argument("--min-f1", type=float, default=0.95, help="fail below this F1 away from the edges")
    ap.add_argument("--edge-margin", type=int, default=40, help="pixels from the edge left out of the interior check")
    args = ap.parse_args()
    import numpy as np
    from PIL import Image

    card_path = os.path.abspath(os.path.join(args.models, args.model + ".json"))
    card = json.load(open(card_path))
    with tempfile.TemporaryDirectory() as work:
        image = args.image
        if image is None:
            image = os.path.join(work, "img02.png")
            urllib.request.urlretrieve(GALLERY, image)
        image = os.path.abspath(image)
        img = np.asarray(Image.open(image).convert("RGB"))
        py = run_python(img, card, card_path, args)
        rs, summary = run_patina(image, card_path, args, img.shape[:2], work)
    pairs = iou_pairs(py, rs)
    npy, nrs, tp = int(py.max()), int(rs.max()), len(pairs)
    miou = float(np.mean([p[2] for p in pairs])) if pairs else 0.0
    # Away from the edges: Python's interior cells found by Patina (recall)
    # and Patina's interior cells found by Python (precision).
    ipy, irs = interior_labels(py, args.edge_margin), interior_labels(rs, args.edge_margin)
    rec = sum(p[0] in ipy for p in pairs) / len(ipy) if ipy else 1.0
    prec = sum(p[1] in irs for p in pairs) / len(irs) if irs else 1.0
    inside = [p[2] for p in pairs if p[0] in ipy]
    imiou = float(np.mean(inside)) if inside else 0.0
    f1 = lambda tp, a, b: 2 * tp / (a + b) if a + b else 1.0  # noqa: E731
    result = {
        "model": args.model,
        "image": args.image or "cellpose gallery img02.png",
        "shape": list(img.shape),
        "input": "rgb" if args.rgb else f"cyto {args.channel}, nuclear {args.nuclear or 'none'}",
        "python_cells": npy,
        "patina_cells": nrs,
        "matched": tp,
        "precision": round(tp / nrs, 4) if nrs else 1.0,
        "recall": round(tp / npy, 4) if npy else 1.0,
        "f1": round(f1(tp, npy, nrs), 4),
        "mean_matched_iou": round(miou, 4),
        "matched_iou_above_0.9": sum(p[2] > 0.9 for p in pairs),
        "pixel_agreement": round(float(((py > 0) == (rs > 0)).mean()), 4),
        "interior_margin_px": args.edge_margin,
        "interior_f1": round(2 * prec * rec / (prec + rec), 4) if prec + rec else 0.0,
        "interior_mean_matched_iou": round(imiou, 4),
        "patina_seconds": round(summary["seconds"], 2),
    }
    print(json.dumps(result, indent=2))
    if result["interior_f1"] < args.min_f1:
        sys.exit(f"interior F1 {result['interior_f1']:.3f} is below {args.min_f1}")


if __name__ == "__main__":
    main()
