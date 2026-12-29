# /// script
# requires-python = ">=3.10"
# dependencies = [
#   "numpy>=2,<3", "openslide-bin==4.0.1.2", "openslide-python==1.4.7",
#   "huggingface-hub>=0.34,<1", "timm==1.0.20", "torch==2.9.0", "torchvision==0.24.0",
# ]
# [[tool.uv.index]]
# name = "pytorch-cpu"
# url = "https://download.pytorch.org/whl/cpu"
# explicit = true
# [tool.uv.sources]
# torch = { index = "pytorch-cpu" }
# torchvision = { index = "pytorch-cpu" }
# ///
"""Where does an H&E lymph node section look like breast cancer metastasis?

The model is TIAToolbox's ResNet-18 trained on PatchCamelyon: patches of 96
pixels at 0.97 µm per pixel, each labelled by whether its middle 32 pixels hold
tumour. The contract with Patina is in docs/outside-methods.md.
"""

import json
import os
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

os.environ.setdefault("HF_HUB_DISABLE_TELEMETRY", "1")

import numpy as np
import openslide
import timm
import torch
from PIL import Image

MODEL = "1aurent/resnet18.tiatoolbox-pcam"
REVISION = "6dc70bb7982717eb6c6d3b0ba1dbd9109d7308ae"
PATCH, UM = 96, 0.972
BATCH = 128
# Of a patch's middle, as a share of its pixels.
LEAST_TISSUE = 0.25


def say(**line):
    print(json.dumps(line), flush=True)


def tissue(slide):
    """A small picture of the slide, true where there is stained tissue."""
    level = max(range(slide.level_count), key=lambda k: slide.level_downsamples[k])
    for k in range(slide.level_count):
        if max(slide.level_dimensions[k]) <= 8000:
            level = k
            break
    rgba = np.asarray(slide.read_region((0, 0), level, slide.level_dimensions[level]))
    rgb = rgba[..., :3].astype(np.float32)
    most, least = rgb.max(axis=2), rgb.min(axis=2)
    saturation = (most - least) / np.maximum(most, 1)
    # Black is where the scanner saved nothing, or a pen.
    return (saturation > 0.08) & (most > 60) & (rgba[..., 3] > 0), slide.level_downsamples[level]


def main():
    request = json.loads((Path(os.environ["PATINA_JOB_DIR"]) / "request.json").read_text())
    out, params = Path(request["out"]), request["params"]
    um = request["slide"]["um_per_px"]
    if not um:
        say(error="The slide doesn't say how large its pixels are, and the model needs to know")
        raise SystemExit(1)
    say(done=0, total=0, message="Loading the model")
    device = "cuda" if torch.cuda.is_available() else "mps" if torch.backends.mps.is_available() else "cpu"
    model = timm.create_model(f"hf-hub:{MODEL}@{REVISION}", pretrained=True).eval().to(device)

    slide = openslide.OpenSlide(request["slide"]["path"])
    width, height = slide.dimensions
    scale = UM / um  # slide pixels in one pixel of the model
    level = slide.get_best_level_for_downsample(scale * 1.05)
    down = slide.level_downsamples[level]
    side = max(1, round(PATCH * scale / down))
    step = params["step_px"] * scale

    mask, mask_down = tissue(slide)
    centres = []
    for y in np.arange(step / 2, height, step):
        for x in np.arange(step / 2, width, step):
            x0, x1 = (int(max(0, v) / mask_down) for v in (x - step / 2, x + step / 2))
            y0, y1 = (int(max(0, v) / mask_down) for v in (y - step / 2, y + step / 2))
            seen = mask[y0 : max(y1, y0 + 1), x0 : max(x1, x0 + 1)]
            if seen.size and seen.mean() >= LEAST_TISSUE:
                centres.append((float(x), float(y)))
    if not centres:
        say(error="No tissue found")
        raise SystemExit(1)

    def patch(centre):
        x, y = (int(c - PATCH * scale / 2) for c in centre)
        rgba = slide.read_region((x, y), level, (side, side))
        white = Image.new("RGB", rgba.size, "white")
        white.paste(rgba, mask=rgba.split()[3])
        if side != PATCH:
            white = white.resize((PATCH, PATCH))
        return np.asarray(white, dtype=np.float32) / 255

    scores = []
    with ThreadPoolExecutor(4) as pool, torch.inference_mode():
        for i in range(0, len(centres), BATCH):
            batch = np.stack(list(pool.map(patch, centres[i : i + BATCH])))
            batch = torch.from_numpy(batch).permute(0, 3, 1, 2).to(device)
            scores += model(batch).softmax(dim=1)[:, 1].cpu().tolist()
            say(done=len(scores), total=len(centres), message="Scoring patches")

    tiles = []
    for x, y in centres:
        x0, y0 = max(0.0, x - step / 2), max(0.0, y - step / 2)
        tiles.append([x0, y0, min(step, width - x0), min(step, height - y0)])
    cut = params["cut_off"]
    high = sorted((i for i, s in enumerate(scores) if s >= cut), key=lambda i: -scores[i])
    # The highest of its neighbourhood only, so that one large metastasis
    # doesn't take every point.
    points = []
    for i in high:
        if len(points) >= params["most_points"]:
            break
        x, y = centres[i]
        if all((x - p["x"]) ** 2 + (y - p["y"]) ** 2 > (5 * step) ** 2 for p in points):
            points.append({"x": x, "y": y, "score": scores[i], "radius": step / 2})

    mm2 = (step * um / 1000) ** 2
    area = len(tiles) * mm2
    numbers = [
        {"name": f"Patches scored {cut:g} or more", "value": len(high),
         "denominator": f"of {len(tiles)} patches of tissue", "area_mm2": area},
        {"name": "Their area", "value": len(high) * mm2, "unit": "mm²"},
        {"name": "Highest score", "value": max(scores)},
    ]
    save = lambda name, value: (out / name).write_text(json.dumps(value))
    save("prediction_map.json", {"name": "score", "channels": ["Metastasis score"], "tiles": tiles, "values": scores})
    save("scored_points.json", {"name": "highest places", "points": points})
    save("summary.json", {"values": numbers})
    save("provenance.json", {"model": MODEL, "revision": REVISION, "torch": torch.__version__, "device": device})


if __name__ == "__main__":
    main()
