#!/usr/bin/env python3
"""Export the StarDist 2D models Patina uses to ONNX.

Downloads each model's bioimage.io package from Zenodo (weights and
configuration only), rebuilds the network with the `stardist` package,
converts it with tf2onnx and writes, for each model:

    <out>/<name>.onnx   inputs "input" (1, H, W, C) float32, normalised;
                        outputs "prob" (1, H/2, W/2, 1), "dist" (1, H/2, W/2, 32)
    <out>/<name>.json   the Patina model card (thresholds, pixel size, licence)

It checks the ONNX outputs against Keras on a random tile before writing.

Needs: pip install "stardist>=0.9" tensorflow-cpu tf2onnx onnxruntime pyyaml
(Python 3.10 to 3.12). Then point Patina at the folder with PATINA_MODELS,
or copy the files to Patina's model folder (Analyze > Cell detection names it
while no model is installed; so does the analysis.detectors command).

    python3 scripts/export-stardist-onnx.py --out ~/patina-models
"""

import argparse
import hashlib
import json
import os
import sys
import tempfile
import urllib.request

MODELS = {
    # bioimage.io "chatty-frog": StarDist H&E Nuclei Segmentation.
    "stardist-he": {
        "zenodo": "11127229",
        "title": "StarDist H&E nuclei (2D_versatile_he)",
        "input": "rgb",
        "pixel_size_um": 0.5,
        "training_data": "MoNuSeg 2018 training data and TNBC (Naylor et al. 2018)",
        "training_data_licence": "MoNuSeg: CC BY-NC-SA 4.0",
    },
    # bioimage.io "fearless-crab": StarDist Fluorescence Nuclei Segmentation.
    "stardist-fluo": {
        "zenodo": "6348085",
        "title": "StarDist fluorescence nuclei (2D_versatile_fluo)",
        "input": "nuclear",
        "pixel_size_um": 0.5,
        "training_data": "Subset of the DSB 2018 nuclei segmentation challenge (BBBC038)",
        "training_data_licence": "CC0",
    },
}


def fetch(record, name, dest):
    url = f"https://zenodo.org/api/records/{record}/files/{name}/content"
    print(f"  downloading {url}")
    with urllib.request.urlopen(url, timeout=300) as r, open(dest, "wb") as f:
        f.write(r.read())


def export(name, spec, out, work):
    import numpy as np
    import onnxruntime as ort
    import tensorflow as tf
    import tf2onnx
    import yaml
    from stardist.models import Config2D, StarDist2D

    print(f"{name}:")
    rdf_path = os.path.join(work, f"{name}.rdf.yaml")
    weights = os.path.join(work, f"{name}.h5")
    fetch(spec["zenodo"], "rdf.yaml", rdf_path)
    fetch(spec["zenodo"], "stardist_weights.h5", weights)
    rdf = yaml.safe_load(open(rdf_path))
    sd = rdf["config"]["stardist"]
    cfg = {k: v for k, v in sd["config"].items() if k != "n_dim"}
    model = StarDist2D(Config2D(**cfg), name=name, basedir=work)
    model.keras_model.load_weights(weights)
    keras = model.keras_model
    n_in = cfg["n_channel_in"]
    sig = (tf.TensorSpec((1, None, None, n_in), tf.float32, name="input"),)
    onnx_path = os.path.join(out, f"{name}.onnx")
    model_proto, _ = tf2onnx.convert.from_keras(keras, input_signature=sig, opset=17)
    # Name the outputs so the app does not depend on tf2onnx's names.
    outs = [o.name for o in model_proto.graph.output]
    rename = dict(zip(outs, ["prob", "dist"]))
    for node in model_proto.graph.node:
        node.output[:] = [rename.get(o, o) for o in node.output]
    for o in model_proto.graph.output:
        o.name = rename[o.name]
    with open(onnx_path, "wb") as f:
        f.write(model_proto.SerializeToString())

    x = np.random.default_rng(1).random((1, 256, 256, n_in), dtype=np.float32)
    want = keras.predict(x, verbose=0)
    got = ort.InferenceSession(onnx_path).run(["prob", "dist"], {"input": x})
    err = max(float(np.abs(a - b).max()) for a, b in zip(want, got))
    print(f"  ONNX matches Keras to {err:.2e}")
    if err > 1e-3:
        sys.exit(f"{name}: ONNX output differs from Keras by {err}")

    sha = hashlib.sha256(open(onnx_path, "rb").read()).hexdigest()
    card = {
        "name": name,
        "title": spec["title"],
        "kind": "stardist",
        "file": f"{name}.onnx",
        "sha256": sha,
        "input": spec["input"],
        "channels_in": n_in,
        "pixel_size_um": spec["pixel_size_um"],
        "grid": cfg["grid"],
        "n_rays": cfg["n_rays"],
        "prob_threshold": sd["thresholds"]["prob"],
        "nms_threshold": sd["thresholds"]["nms"],
        "normalize_percentiles": [1.0, 99.8],
        "tile_size": 512,
        "tile_overlap": 64,
        "licence": rdf.get("license", "BSD-3-Clause"),
        "training_data": spec["training_data"],
        "training_data_licence": spec["training_data_licence"],
        "source": f"https://zenodo.org/records/{spec['zenodo']}",
        "citation": "Schmidt, Weigert, Broaddus, Myers. Cell Detection with Star-Convex Polygons. MICCAI 2018.",
    }
    with open(os.path.join(out, f"{name}.json"), "w") as f:
        json.dump(card, f, indent=2)
        f.write("\n")
    print(f"  wrote {onnx_path} ({os.path.getsize(onnx_path) // 1024} KB)")


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--out", required=True, help="folder for the .onnx and .json files")
    ap.add_argument("--only", choices=sorted(MODELS), action="append", help="export only this model")
    args = ap.parse_args()
    os.makedirs(args.out, exist_ok=True)
    with tempfile.TemporaryDirectory() as work:
        for name in args.only or sorted(MODELS):
            export(name, MODELS[name], args.out, work)


if __name__ == "__main__":
    main()
