#!/usr/bin/env python3
"""Check Patina's StarDist cell detection against the `stardist` Python package.

Runs both on the same image with the same model and thresholds, then matches
the nuclei (intersection over union >= 0.5) and reports precision, recall,
F1 and the mean IoU of matched pairs. This is the Phase 4 gate: "its output
matches the same model run in Python".

    python3 scripts/compare-stardist.py --models ~/patina-models \
        --model stardist-he --image he.png
    python3 scripts/compare-stardist.py --models ~/patina-models \
        --model stardist-fluo --image dapi.tif

Without --image it uses the test image shipped in the model's bioimage.io
package (downloaded from Zenodo). Needs the same Python packages as
`pip install "stardist>=0.9" tensorflow-cpu` plus tifffile and Pillow, and builds the
`detect_image` example with cargo.
"""

import argparse
import json
import os
import subprocess
import sys
import tempfile
import urllib.request

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
ZENODO = {"stardist-he": "11127229", "stardist-fluo": "6348085"}


def load_image(path, card, work):
    import numpy as np

    if path is None:
        rec = ZENODO[card["name"]]
        path = os.path.join(work, "test_input.npy")
        url = f"https://zenodo.org/api/records/{rec}/files/test_input.npy/content"
        urllib.request.urlretrieve(url, path)
    if path.endswith(".npy"):
        img = np.load(path)
        img = img.reshape(img.shape[-3:]) if img.ndim == 4 else img
    elif path.lower().endswith((".tif", ".tiff")):
        import tifffile

        img = tifffile.imread(path)
    else:
        from PIL import Image

        img = np.asarray(Image.open(path).convert("RGB" if card["input"] == "rgb" else "F"))
    if card["input"] == "rgb":
        img = img[..., :3]
    elif img.ndim == 3:
        img = img[..., 0]
    return img


def run_python(img, card, work):
    import yaml  # noqa: F401  (stardist's config reader)
    from csbdeep.utils import normalize
    from stardist.models import Config2D, StarDist2D

    rec = ZENODO[card["name"]]
    rdf = os.path.join(work, "rdf.yaml")
    weights = os.path.join(work, "weights.h5")
    for name, dest in (("rdf.yaml", rdf), ("stardist_weights.h5", weights)):
        urllib.request.urlretrieve(f"https://zenodo.org/api/records/{rec}/files/{name}/content", dest)
    import yaml

    cfg = {k: v for k, v in yaml.safe_load(open(rdf))["config"]["stardist"]["config"].items() if k != "n_dim"}
    model = StarDist2D(Config2D(**cfg), name="m", basedir=work)
    model.keras_model.load_weights(weights)
    lo, hi = card["normalize_percentiles"]
    x = normalize(img.astype("float32"), lo, hi, axis=None)
    labels, details = model.predict_instances(
        x, prob_thresh=card["prob_threshold"], nms_thresh=card["nms_threshold"]
    )
    return labels, details


def run_patina(img, card_path, card, work):
    import numpy as np

    exe = ["cargo", "run", "-q", "--release", "-p", "patina-analysis", "--example", "detect_image", "--"]
    if card["input"] == "rgb":
        from PIL import Image

        p = os.path.join(work, "img.png")
        Image.fromarray(img.astype("uint8")).save(p)
        args = [card_path, p, "--no-measure"]
    else:
        p = os.path.join(work, "img.f32")
        img.astype("<f4").tofile(p)
        open(p + ".shape", "w").write(f"{img.shape[0]} {img.shape[1]}")
        args = [card_path, p, "--npy-gray", "--no-measure"]
    out = subprocess.run(exe + args, cwd=ROOT, check=True, capture_output=True, text=True)
    sys.stderr.write(out.stderr)
    objs = json.loads(out.stdout)["objects"]
    from stardist.geometry import polygons_to_label_coord

    if not objs:
        return np.zeros(img.shape[:2], np.int32), 0, []
    # (n, 2, rays) as (row, col)
    coord = np.array([[[p[1] for p in o["polygon"]], [p[0] for p in o["polygon"]]] for o in objs])
    order = np.argsort([o["prob"] for o in objs])  # draw most probable last, as StarDist
    return polygons_to_label_coord(coord[order], img.shape[:2]), len(objs), coord


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--models", required=True, help="model folder (Patina's data folder models, or the fetch_models example's)")
    ap.add_argument("--model", required=True, choices=sorted(ZENODO))
    ap.add_argument("--image", help="image to test on (default: the model's bioimage.io test input)")
    ap.add_argument("--min-f1", type=float, default=0.98, help="fail below this F1 away from the edges")
    ap.add_argument("--edge-margin", type=int, default=48, help="pixels from the edge left out of the interior check")
    args = ap.parse_args()
    from stardist.matching import matching

    card_path = os.path.abspath(os.path.join(args.models, args.model + ".json"))
    card = json.load(open(card_path))
    with tempfile.TemporaryDirectory() as work:
        img = load_image(args.image, card, work)
        py_labels, details = run_python(img, card, work)
        rs_labels, n_rs, rs_coord = run_patina(img, card_path, card, work)
    import numpy as np

    m = matching(py_labels, rs_labels, thresh=0.5)
    # Away from the image edges both see the same context, so the polygons
    # should agree exactly; near the edges padding differs (StarDist pads
    # with zeros inside the network, Patina mirrors the slide).
    margin = args.edge_margin
    h, w = img.shape[:2]

    def interior(lbl):
        out = lbl.copy()
        for i in np.unique(lbl)[1:]:
            ys, xs = np.nonzero(lbl == i)
            cy, cx = ys.mean(), xs.mean()
            if cy < margin or cx < margin or cy >= h - margin or cx >= w - margin:
                out[lbl == i] = 0
        return out

    mi = matching(interior(py_labels), interior(rs_labels), thresh=0.5)
    # Same polygon: every vertex within half a pixel of Python's.
    same = 0
    if len(rs_coord):
        centres = rs_coord.mean(axis=2)
        for c in details["coord"]:
            j = np.linalg.norm(centres - c.mean(axis=1), axis=1).argmin()
            same += bool(np.abs(rs_coord[j] - c).max() < 0.5)
    result = {
        "model": args.model,
        "image": args.image or "bioimage.io test input",
        "shape": list(img.shape),
        "python_objects": int(len(details["points"])),
        "patina_objects": n_rs,
        "matched": int(m.tp),
        "precision": round(float(m.precision), 4),
        "recall": round(float(m.recall), 4),
        "f1": round(float(m.f1), 4),
        "mean_matched_iou": round(float(m.mean_matched_score), 4),
        "same_polygon_within_half_pixel": same,
        "interior_margin_px": margin,
        "interior_f1": round(float(mi.f1), 4),
        "interior_mean_matched_iou": round(float(mi.mean_matched_score), 4),
    }
    print(json.dumps(result, indent=2))
    if mi.f1 < args.min_f1:
        sys.exit(f"interior F1 {mi.f1:.3f} is below {args.min_f1}")


if __name__ == "__main__":
    main()
