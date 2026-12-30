"""Runs the authors' own program on a set, with the settings in runs.toml.

    python original.py METHOD SET [IMAGE...]

Each method needs the package runs.toml names, in an environment of its own.
$NUC_MODELS is a folder of model files, as Patina's example `fetch_models` fills it.
"""
import os
import sys
import tempfile
import time
import tomllib
from importlib.metadata import version
from pathlib import Path

import numpy as np
from PIL import Image
from sets import HERE, ROOT, SETS, listed, share

MODELS = Path(os.environ.get("NUC_MODELS", ROOT / "models"))


def stardist(um, s):
    from csbdeep.utils import normalize
    from stardist.models import StarDist2D

    model = StarDist2D.from_pretrained("2D_versatile_he")
    k = um / s["pixel_size_um"]

    def run(path):
        im = normalize(np.asarray(Image.open(path).convert("RGB")), 1, 99.8, axis=(0, 1, 2))
        labels, _ = model.predict_instances(
            im, scale=None if k == 1 else (k, k, 1), prob_thresh=s["prob_threshold"], nms_thresh=s["nms_threshold"])
        return labels

    return run


def cellpose(um, s):
    from cellpose.models import CellposeModel

    # float32, as Patina computes: bfloat16 is only there to save memory.
    model = CellposeModel(gpu=False, pretrained_model=str(MODELS / "cellpose-sam.pt"), use_bfloat16=False)
    return lambda path: model.eval(np.asarray(Image.open(path).convert("RGB")), **s)[0]


def drawn(found):
    """Without the nuclei of a few pixels in a line, which TIAToolbox leaves out of
    what it saves, because they have no outline."""
    import cv2
    from scipy import ndimage

    found = np.array(found)
    for k, at in enumerate(ndimage.find_objects(found), 1):
        if at:
            mine = found[at] == k
            rings, _ = cv2.findContours(mine.astype(np.uint8), cv2.RETR_EXTERNAL, cv2.CHAIN_APPROX_SIMPLE)
            if max(rings, key=cv2.contourArea).shape[0] < 3:
                found[at][mine] = 0
    return found


def kongnet(um, s):
    import torch
    import zarr
    from tiatoolbox.models.architecture import get_pretrained_model
    from tiatoolbox.models.architecture.kongnet import KongNetSegmentor
    from tiatoolbox.models.engine.io_config import IOSegmentorConfig
    from tiatoolbox.models.engine.multi_task_segmentor import MultiTaskSegmentor

    class Outlines(KongNetSegmentor):
        """TIAToolbox lists this model for centres only, from the maps of its five
        types (`target_channels`). Its class for outlines takes the same weights but
        starts nuclei from the sixth map, "all nuclei", too. `original` keeps to the
        five; `original-6` has all six."""

        def extract_component_maps(self, output, **how):
            c = super().extract_component_maps(output, **how)
            return type(c)(*(m[..., self.heads_used] for m in (c.mask, c.boundary, c.centroid)))

        def postproc(self, raw_maps, **how):
            self.heads_used = list(range(self.num_heads))
            self.six = drawn(super().postproc(raw_maps, **how)[0]["predictions"])
            self.heads_used = [c // 3 for c in self.target_channels]
            out = super().postproc(raw_maps, **how)
            self.five = out[0]["predictions"] = drawn(out[0]["predictions"])
            return out

    weights = MODELS / "kongnet-he.pth"
    base, _ = get_pretrained_model("KongNet_PanNuke_1", pretrained_weights=str(weights))
    model = Outlines(
        num_heads=base.num_heads, num_channels_per_head=base.num_channels_per_head,
        target_channels=base.target_channels, min_distance=base.min_distance,
        threshold_abs=base.threshold_abs, class_dict=base.class_dict)
    model.load_state_dict(base.state_dict())
    engine = MultiTaskSegmentor(model=model, batch_size=4, verbose=False)
    at = [{"units": "mpp", "resolution": s["pixel_size_um"]}]
    io = IOSegmentorConfig(
        input_resolutions=at, output_resolutions=at, patch_input_shape=[s["patch"]] * 2,
        patch_output_shape=[s["patch"]] * 2, stride_shape=[s["stride"]] * 2, tile_shape=(2048, 2048),
        save_resolution={"units": "baseline", "resolution": 1.0})

    def run(path):
        with tempfile.TemporaryDirectory() as d, Image.open(path) as im:
            if im.size == (s["patch"],) * 2 and um == s["pixel_size_um"]:
                # One patch: the engine takes it as it is, with nothing round it.
                engine.run(np.asarray(im.convert("RGB"))[None], patch_mode=True, ioconfig=io)
                return model.five, model.six
            made = engine.run(
                [path], patch_mode=False, ioconfig=io, auto_get_mask=False, save_dir=Path(d) / "out",
                output_type="zarr", wsireader_kwargs={"mpp": (um, um)}, return_predictions=(True,))
            found = np.asarray(zarr.open(str(made[path]), mode="r")["predictions"])
            assert found.shape == model.six.shape
            return tuple(
                np.asarray(Image.fromarray(m.astype(np.int32)).resize(im.size, Image.Resampling.NEAREST))
                for m in (found, model.six))

    return run


PROGRAMS = {"stardist-he": stardist, "cellpose-sam": cellpose, "kongnet-he": kongnet}


def main(method, name, *only):
    with open(HERE / "runs.toml", "rb") as f:
        runs = tomllib.load(f)[method]
    package, pinned = runs["package"].split("==")
    if version(package) != pinned:
        sys.exit(f"{package} {version(package)} is installed; the benchmark uses {pinned}")
    names = ["original", *runs.get("also", [])]
    outs = [ROOT / "runs" / method / n / name for n in names]
    for out in outs:
        out.mkdir(parents=True, exist_ok=True)
    run = PROGRAMS[method](SETS[name]["um"], runs["original"])
    for r in share(listed(name)):
        file = f"{r['id']}.npz"
        if only and r["id"] not in only or (outs[-1] / file).exists():
            continue
        started = time.monotonic()
        made = run(ROOT / "images" / name / f"{r['id']}.png")
        seconds = time.monotonic() - started
        for out, labels in zip(outs, made if isinstance(made, tuple) else (made,), strict=True):
            np.savez_compressed(out / file, labels=labels.astype(np.int32), seconds=seconds)
            print(f"{method} {out.parent.name} {name} {r['id']}: {len(np.unique(labels)) - 1} nuclei, {seconds:.1f} s", flush=True)


if __name__ == "__main__":
    main(*sys.argv[1:])
