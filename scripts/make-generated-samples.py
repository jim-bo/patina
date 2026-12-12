#!/usr/bin/env python3
"""Build the corpus slides that are generated rather than downloaded.

Takes the full-resolution image of OpenSlide's CMU-1-Small-Region.svs (from
the corpus folder, so run scripts/fetch-corpus.py first) and writes it as:

  ome-tiff-generated/generated.ome.tiff
      Tiled 512x512 JPEG, pyramid in SubIFDs, OME-XML in the first IFD:
      the layout tifffile, bfconvert and QuPath write.
  ome-zarr-generated/generated.ome.zarr
      OME-NGFF v0.4 multiscales (Zarr v2), 512x512 chunks, uncompressed so
      no codec library is needed to write it.

With --synthetic (or when the SVS is missing) a generated test pattern is used
instead, which is enough to check the readers but not to benchmark decode.

Needs numpy, tifffile and imagecodecs:
    pip install numpy tifffile imagecodecs
"""

from __future__ import annotations

import argparse
import json
import os
import shutil
import sys
from pathlib import Path

import numpy as np

ROOT = Path(__file__).resolve().parent.parent
DEFAULT_OUT = ROOT / "test-data" / "corpus"
TILE = 512
MPP = 0.499  # CMU-1-Small-Region's microns per pixel


def load_source(out: Path, synthetic: bool) -> np.ndarray:
    svs = out / "aperio-small" / "CMU-1-Small-Region.svs"
    if not synthetic and svs.exists():
        import tifffile

        with tifffile.TiffFile(svs) as t:
            img = t.pages[0].asarray()
        print(f"source: {svs} {img.shape}")
        return np.ascontiguousarray(img[..., :3])
    print("source: synthetic test pattern")
    h, w = 2967, 2220
    y, x = np.mgrid[0:h, 0:w]
    img = np.stack(
        [
            (128 + 100 * np.sin(x / 37.0)).astype(np.uint8),
            (128 + 100 * np.cos(y / 53.0)).astype(np.uint8),
            ((x ^ y) & 0xFF).astype(np.uint8),
        ],
        axis=-1,
    )
    return img


def pyramid(img: np.ndarray) -> list[np.ndarray]:
    levels = [img]
    while max(levels[-1].shape[:2]) > TILE:
        a = levels[-1]
        h, w = a.shape[0] // 2 * 2, a.shape[1] // 2 * 2
        a = a[:h, :w].astype(np.uint16)
        a = (a[0::2, 0::2] + a[1::2, 0::2] + a[0::2, 1::2] + a[1::2, 1::2] + 2) // 4
        levels.append(a.astype(np.uint8))
    return levels


def write_ome_tiff(levels: list[np.ndarray], path: Path) -> None:
    import tifffile

    path.parent.mkdir(parents=True, exist_ok=True)
    metadata = {
        "axes": "YXS",
        "PhysicalSizeX": MPP,
        "PhysicalSizeXUnit": "µm",
        "PhysicalSizeY": MPP,
        "PhysicalSizeYUnit": "µm",
    }
    opts = dict(
        tile=(TILE, TILE),
        photometric="rgb",
        compression="jpeg",
        compressionargs={"level": 90},
    )
    with tifffile.TiffWriter(path, bigtiff=False, ome=True) as tif:
        tif.write(levels[0], subifds=len(levels) - 1, metadata=metadata, **opts)
        for lvl in levels[1:]:
            tif.write(lvl, subfiletype=1, **opts)
    print(f"wrote {path} ({len(levels)} levels)")


def write_ome_zarr(levels: list[np.ndarray], path: Path) -> None:
    """Minimal OME-NGFF v0.4 writer: Zarr v2 arrays with raw chunks."""
    if path.exists():
        shutil.rmtree(path)
    path.mkdir(parents=True)
    (path / ".zgroup").write_text(json.dumps({"zarr_format": 2}))
    datasets = []
    for i, lvl in enumerate(levels):
        cyx = np.ascontiguousarray(np.moveaxis(lvl, -1, 0))  # (c, y, x)
        c, h, w = cyx.shape
        arr = path / str(i)
        arr.mkdir()
        (arr / ".zarray").write_text(
            json.dumps(
                {
                    "zarr_format": 2,
                    "shape": [c, h, w],
                    "chunks": [c, TILE, TILE],
                    "dtype": "|u1",
                    "compressor": None,
                    "fill_value": 0,
                    "order": "C",
                    "filters": None,
                    "dimension_separator": "/",
                }
            )
        )
        for ty in range(0, h, TILE):
            for tx in range(0, w, TILE):
                chunk = np.zeros((c, TILE, TILE), np.uint8)
                part = cyx[:, ty : ty + TILE, tx : tx + TILE]
                chunk[:, : part.shape[1], : part.shape[2]] = part
                d = arr / "0" / str(ty // TILE)
                d.mkdir(parents=True, exist_ok=True)
                (d / str(tx // TILE)).write_bytes(chunk.tobytes())
        scale = MPP * (2**i)
        datasets.append(
            {
                "path": str(i),
                "coordinateTransformations": [{"type": "scale", "scale": [1.0, scale, scale]}],
            }
        )
    attrs = {
        "multiscales": [
            {
                "version": "0.4",
                "name": "CMU-1-Small-Region",
                "axes": [
                    {"name": "c", "type": "channel"},
                    {"name": "y", "type": "space", "unit": "micrometer"},
                    {"name": "x", "type": "space", "unit": "micrometer"},
                ],
                "datasets": datasets,
            }
        ],
        "omero": {
            "rdefs": {"model": "color"},
            "channels": [
                {"label": n, "color": col, "window": {"start": 0, "end": 255, "min": 0, "max": 255}}
                for n, col in (("R", "FF0000"), ("G", "00FF00"), ("B", "0000FF"))
            ],
        },
    }
    (path / ".zattrs").write_text(json.dumps(attrs, indent=1))
    print(f"wrote {path} ({len(levels)} levels)")


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--out", type=Path, default=Path(os.environ.get("PATINA_CORPUS_DIR", DEFAULT_OUT)))
    ap.add_argument("--synthetic", action="store_true", help="use a test pattern, not the SVS")
    args = ap.parse_args()
    levels = pyramid(load_source(args.out, args.synthetic))
    write_ome_tiff(levels, args.out / "ome-tiff-generated" / "generated.ome.tiff")
    write_ome_zarr(levels, args.out / "ome-zarr-generated" / "generated.ome.zarr")
    return 0


if __name__ == "__main__":
    sys.exit(main())
