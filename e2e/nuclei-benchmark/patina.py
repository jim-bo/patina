"""Runs Patina on a set, with the settings in runs.toml.

    python patina.py METHOD RUN SET [IMAGE...]      RUN is patina-same or patina-shipped

Build the program first: cargo build --release -p patina-analysis --example find_nuclei
$NUC_MODELS is a folder of model files, as the example `fetch_models` fills it.
"""
import json
import os
import subprocess
import sys
import tempfile
import tomllib
from pathlib import Path

import numpy as np
from PIL import Image
from sets import HERE, ROOT, SETS, from_rings, listed, share

MODELS = Path(os.environ.get("NUC_MODELS", ROOT / "models"))
PROGRAM = HERE.parents[1] / "target/release/examples/find_nuclei"


def as_map(r, size):
    """The outlines of one image as a map."""
    p = r["columns"].index("Detection probability") if "Detection probability" in r["columns"] else None
    # The most probable last, so that it wins where two overlap, as in StarDist.
    rows = sorted(r["cells"], key=lambda c: c[2][p]) if p is not None else r["cells"]
    return from_rings([c[3] for c in rows], size)["labels"], np.array([c[1] or "" for c in rows])


def main(method, run, name, *only):
    with open(HERE / "runs.toml", "rb") as f:
        settings = tomllib.load(f)[method][run]
    um = SETS[name]["um"]
    settings = settings.replace("{30um}", str(30 * um))
    out = ROOT / "runs" / method / run / name
    out.mkdir(parents=True, exist_ok=True)
    rows = [r for r in share(listed(name)) if not only or r["id"] in only]
    images = [ROOT / "images" / name / f"{r['id']}.png" for r in rows if not (out / f"{r['id']}.npz").exists()]
    if settings.startswith("as "):
        sys.exit(f"{method} {run} is the same run {settings}")
    if not images:
        return
    with tempfile.TemporaryDirectory() as d:
        made = Path(d) / "cells.jsonl"
        subprocess.run([PROGRAM, MODELS, method, settings, str(um), made, *images], check=True)
        with open(made) as f:
            for line in f:
                r = json.loads(line)
                with Image.open(ROOT / "images" / name / f"{r['image']}.png") as im:
                    labels, types = as_map(r, im.size)
                rings = [np.array(c[3], np.float32) for c in r["cells"]]
                np.savez_compressed(
                    out / f"{r['image']}.npz", labels=labels, types=types, seconds=r["seconds"],
                    # The outlines themselves, in the program's order: points, and how many each has.
                    points=np.concatenate(rings) if rings else np.zeros((0, 2), np.float32), sizes=[len(q) for q in rings])
                print(f"{method} {run} {name} {r['image']}: {len(types)} nuclei, {r['seconds']:.1f} s", flush=True)


if __name__ == "__main__":
    main(*sys.argv[1:])
