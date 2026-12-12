#!/usr/bin/env python3
"""Write a tiny StarDist-shaped ONNX model for tests (no training, a few
hundred bytes), so CI can run the whole detection pipeline without the
real weights.

    input "input" (1, H, W, 1) -> "prob" (1, H/2, W/2, 1): 2x2 average
    "dist" (1, H/2, W/2, 32): every ray 6 pixels

Bright disks of radius ~6 on a dark background therefore come out as one
circle each after non-maximum suppression.

    pip install onnx && python3 scripts/make-test-model.py
"""

import json
import os

import onnx
from onnx import TensorProto, helper

OUT = os.path.join(os.path.dirname(__file__), "..", "crates", "patina-analysis", "tests", "fixtures")

nodes = [
    helper.make_node("Transpose", ["input"], ["nchw"], perm=[0, 3, 1, 2]),
    helper.make_node("AveragePool", ["nchw"], ["pooled"], kernel_shape=[2, 2], strides=[2, 2]),
    helper.make_node("Transpose", ["pooled"], ["prob"], perm=[0, 2, 3, 1]),
    # dist = prob * 0 + 6, repeated to 32 channels.
    helper.make_node("Mul", ["prob", "zero"], ["z"]),
    helper.make_node("Add", ["z", "six"], ["d1"]),
    helper.make_node("Tile", ["d1", "reps"], ["dist"]),
]
inits = [
    helper.make_tensor("zero", TensorProto.FLOAT, [], [0.0]),
    helper.make_tensor("six", TensorProto.FLOAT, [], [6.0]),
    helper.make_tensor("reps", TensorProto.INT64, [4], [1, 1, 1, 32]),
]
graph = helper.make_graph(
    nodes,
    "tiny-stardist",
    [helper.make_tensor_value_info("input", TensorProto.FLOAT, [1, None, None, 1])],
    [
        helper.make_tensor_value_info("prob", TensorProto.FLOAT, [1, None, None, 1]),
        helper.make_tensor_value_info("dist", TensorProto.FLOAT, [1, None, None, 32]),
    ],
    inits,
)
model = helper.make_model(graph, opset_imports=[helper.make_opsetid("", 17)])
model.ir_version = 8
onnx.checker.check_model(model)
os.makedirs(OUT, exist_ok=True)
onnx.save(model, os.path.join(OUT, "tiny-stardist.onnx"))
card = {
    "name": "tiny-stardist",
    "title": "Tiny test model",
    "kind": "stardist",
    "file": "tiny-stardist.onnx",
    "input": "nuclear",
    "channels_in": 1,
    "pixel_size_um": 1.0,
    "grid": [2, 2],
    "n_rays": 32,
    "prob_threshold": 0.5,
    "nms_threshold": 0.3,
    "normalize_percentiles": [0.0, 100.0],
    "tile_size": 128,
    "tile_overlap": 16,
    "licence": "CC0-1.0",
    "training_data": "none (fixed weights for tests)",
}
with open(os.path.join(OUT, "tiny-stardist.json"), "w") as f:
    json.dump(card, f, indent=2)
    f.write("\n")
print("wrote", OUT)
