#!/usr/bin/env python3
"""Export the Cellpose 3 `cyto3` model to ONNX for Patina.

Downloads the weights from www.cellpose.org, loads them with the
`cellpose` package (3.x), exports the network with torch.onnx and checks
the ONNX output against PyTorch on a random tile. Writes:

    <out>/cellpose-cyto3.onnx  input "input" (1, 224, 224, 2) float32: the
                               cytoplasm channel and the nuclear channel (or
                               zeros), each normalised to its 1st..99th
                               percentile; output "flows" (1, 224, 224, 3):
                               Y flow, X flow, cell probability (logit)
    <out>/cellpose-cyto3.json  the Patina model card

Needs: pip install "cellpose>=3.1,<4" onnx onnxruntime (Python 3.10 to 3.12).

    python3 scripts/export-cellpose-onnx.py --out ~/patina-models
"""

import argparse
import hashlib
import json
import os
import sys
import tempfile
import urllib.request

URL = "https://www.cellpose.org/models/cyto3"
TILE = 224


def sha256(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--out", required=True, help="folder for the .onnx and .json files")
    ap.add_argument("--weights", help="cyto3 weights already downloaded (default: download)")
    args = ap.parse_args()
    os.makedirs(args.out, exist_ok=True)

    import numpy as np
    import onnxruntime as ort
    import torch
    from cellpose import models

    weights = args.weights
    if not weights:
        weights = os.path.join(tempfile.mkdtemp(), "cyto3")
        print(f"downloading {URL}")
        urllib.request.urlretrieve(URL, weights)
    model = models.CellposeModel(gpu=False, pretrained_model=weights)
    net = model.net.eval()
    net.mkldnn = False  # ONNX cannot export MKL-DNN tensors
    diam_mean = float(model.diam_mean)

    class Flows(torch.nn.Module):
        def __init__(self, net):
            super().__init__()
            self.net = net

        def forward(self, x):
            # Channels last in and out, as Patina's other models.
            return self.net(x.permute(0, 3, 1, 2))[0].permute(0, 2, 3, 1)

    wrapped = Flows(net).eval()
    name = "cellpose-cyto3"
    onnx_path = os.path.join(args.out, f"{name}.onnx")
    dummy = torch.zeros(1, TILE, TILE, 2)
    torch.onnx.export(wrapped, dummy, onnx_path, input_names=["input"], output_names=["flows"],
                      opset_version=17, dynamo=False)

    rng = np.random.default_rng(0)
    x = rng.random((1, TILE, TILE, 2), dtype=np.float32)
    with torch.no_grad():
        ref = wrapped(torch.from_numpy(x)).numpy()
    got = ort.InferenceSession(onnx_path).run(["flows"], {"input": x})[0]
    err = float(np.abs(ref - got).max())
    print(f"ONNX vs PyTorch: max abs difference {err:.2e}")
    if err > 1e-3:
        sys.exit("ONNX output does not match PyTorch")

    card = {
        "name": name,
        "title": "Cellpose cyto3 (whole cells)",
        "kind": "cellpose",
        "file": f"{name}.onnx",
        "sha256": sha256(onnx_path),
        "input": "cyto_nuclear",
        "channels_in": 2,
        "diam_mean": diam_mean,
        "default_diameter_um": 12.0,
        "tile_size": TILE,
        "tile_overlap_fraction": 0.1,
        "normalize_percentiles": [1.0, 99.0],
        "cellprob_threshold": 0.0,
        "flow_threshold": 0.4,
        "min_size": 15,
        "licence": "BSD-3-Clause",
        "training_data": "Cellpose 3 training set: Cellpose, TissueNet, LIVECell, Omnipose, YeaZ, DeepBacs and nuclear datasets",
        "training_data_licence": "includes non-commercial datasets (TissueNet, LIVECell CC BY-NC 4.0)",
        "source": URL,
        "citation": "Stringer, Pachitariu. Cellpose3: one-click image restoration for improved cellular segmentation. Nature Methods 2025.",
    }
    with open(os.path.join(args.out, f"{name}.json"), "w") as f:
        json.dump(card, f, indent=2)
        f.write("\n")
    print(f"wrote {onnx_path}")


if __name__ == "__main__":
    main()
