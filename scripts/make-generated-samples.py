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

It also writes a synthetic multiplex image (CODEX/CyCIF-like: 12 channels,
16-bit, 2048x2048, blob-shaped "cells" with a different pattern per channel):

  multiplex-ome-tiff-generated/multiplex.ome.tiff
      Planar CYX, tiled 512x512, zlib, SubIFD pyramid, channel names in OME-XML.
  multiplex-ome-zarr-generated/multiplex.ome.zarr
      OME-NGFF v0.4, Zarr v2, (c, y, x) chunks of 1x512x512, zlib.

Needs numpy, tifffile and imagecodecs:
    pip install numpy tifffile imagecodecs
"""

from __future__ import annotations

import argparse
import json
import os
import shutil
import sys
import zlib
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


def write_ome_zarr(
    levels: list[np.ndarray],
    path: Path,
    names: list[str] | None = None,
    compress: bool = False,
    name: str = "CMU-1-Small-Region",
) -> None:
    """Minimal OME-NGFF v0.4 writer: Zarr v2 arrays, raw or zlib chunks.

    `levels` are (y, x, c) for RGB or (c, y, x) when `names` is given.
    """
    if path.exists():
        shutil.rmtree(path)
    path.mkdir(parents=True)
    (path / ".zgroup").write_text(json.dumps({"zarr_format": 2}))
    datasets = []
    for i, lvl in enumerate(levels):
        cyx = lvl if names else np.moveaxis(lvl, -1, 0)
        cyx = np.ascontiguousarray(cyx)
        c, h, w = cyx.shape
        cc = 1 if names else c  # multiplex: one channel per chunk
        arr = path / str(i)
        arr.mkdir()
        (arr / ".zarray").write_text(
            json.dumps(
                {
                    "zarr_format": 2,
                    "shape": [c, h, w],
                    "chunks": [cc, TILE, TILE],
                    "dtype": cyx.dtype.str,
                    "compressor": {"id": "zlib", "level": 1} if compress else None,
                    "fill_value": 0,
                    "order": "C",
                    "filters": None,
                    "dimension_separator": "/",
                }
            )
        )
        for c0 in range(0, c, cc):
            for ty in range(0, h, TILE):
                for tx in range(0, w, TILE):
                    chunk = np.zeros((cc, TILE, TILE), cyx.dtype)
                    part = cyx[c0 : c0 + cc, ty : ty + TILE, tx : tx + TILE]
                    chunk[:, : part.shape[1], : part.shape[2]] = part
                    data = chunk.tobytes()
                    if compress:
                        data = zlib.compress(data, 1)
                    d = arr / str(c0 // cc) / str(ty // TILE)
                    d.mkdir(parents=True, exist_ok=True)
                    (d / str(tx // TILE)).write_bytes(data)
        scale = MPP * (2**i)
        datasets.append(
            {
                "path": str(i),
                "coordinateTransformations": [{"type": "scale", "scale": [1.0, scale, scale]}],
            }
        )
    if names:
        maxv = int(np.iinfo(levels[0].dtype).max)
        channels = [
            {"label": n, "color": "FFFFFF", "window": {"start": 0, "end": maxv, "min": 0, "max": maxv}}
            for n in names
        ]
        omero = {"rdefs": {"model": "greyscale"}, "channels": channels}
    else:
        omero = {
            "rdefs": {"model": "color"},
            "channels": [
                {"label": n, "color": col, "window": {"start": 0, "end": 255, "min": 0, "max": 255}}
                for n, col in (("R", "FF0000"), ("G", "00FF00"), ("B", "0000FF"))
            ],
        }
    attrs = {
        "multiscales": [
            {
                "version": "0.4",
                "name": name,
                "axes": [
                    {"name": "c", "type": "channel"},
                    {"name": "y", "type": "space", "unit": "micrometer"},
                    {"name": "x", "type": "space", "unit": "micrometer"},
                ],
                "datasets": datasets,
            }
        ],
        "omero": omero,
    }
    (path / ".zattrs").write_text(json.dumps(attrs, indent=1))
    print(f"wrote {path} ({len(levels)} levels)")


MULTIPLEX_CHANNELS = [
    "DAPI", "CD3", "CD4", "CD8", "CD20", "CD45", "CD68",
    "PanCK", "Ki67", "aSMA", "PD1", "PDL1",
]


def make_multiplex(size: int = 2048, seed: int = 7) -> np.ndarray:
    """(c, y, x) uint16 image of Gaussian 'cells', a subset lit per channel."""
    rng = np.random.default_rng(seed)
    n_cells = 3000
    ys = rng.uniform(0, size, n_cells)
    xs = rng.uniform(0, size, n_cells)
    out = np.zeros((len(MULTIPLEX_CHANNELS), size, size), np.float32)
    r = 6
    yy, xx = np.mgrid[-3 * r : 3 * r + 1, -3 * r : 3 * r + 1]
    blob = np.exp(-(yy**2 + xx**2) / (2 * r * r)).astype(np.float32)
    k = blob.shape[0] // 2
    for ci in range(len(MULTIPLEX_CHANNELS)):
        frac = 1.0 if ci == 0 else 0.1 + 0.05 * ci
        lit = rng.random(n_cells) < frac
        amp = rng.uniform(2000, 50000, n_cells)
        for y, x, a in zip(ys[lit].astype(int), xs[lit].astype(int), amp[lit]):
            y0, y1 = max(0, y - k), min(size, y + k + 1)
            x0, x1 = max(0, x - k), min(size, x + k + 1)
            out[ci, y0:y1, x0:x1] += a * blob[y0 - y + k : y1 - y + k, x0 - x + k : x1 - x + k]
        out[ci] += rng.normal(300, 3, (size, size)).astype(np.float32)
    return np.clip(out, 0, 65535).astype(np.uint16)


def pyramid_cyx(img: np.ndarray) -> list[np.ndarray]:
    levels = [img]
    while max(levels[-1].shape[1:]) > TILE:
        a = levels[-1]
        h, w = a.shape[1] // 2 * 2, a.shape[2] // 2 * 2
        a = a[:, :h, :w].astype(np.uint32)
        a = (a[:, 0::2, 0::2] + a[:, 1::2, 0::2] + a[:, 0::2, 1::2] + a[:, 1::2, 1::2] + 2) // 4
        levels.append(a.astype(np.uint16))
    return levels


def write_multiplex_ome_tiff(levels: list[np.ndarray], path: Path) -> None:
    import tifffile

    path.parent.mkdir(parents=True, exist_ok=True)
    metadata = {
        "axes": "CYX",
        "Channel": {"Name": MULTIPLEX_CHANNELS},
        "PhysicalSizeX": MPP,
        "PhysicalSizeXUnit": "µm",
        "PhysicalSizeY": MPP,
        "PhysicalSizeYUnit": "µm",
    }
    opts = dict(tile=(TILE, TILE), photometric="minisblack", compression="zlib")
    with tifffile.TiffWriter(path, bigtiff=False, ome=True) as tif:
        tif.write(levels[0], subifds=len(levels) - 1, metadata=metadata, **opts)
        for lvl in levels[1:]:
            tif.write(lvl, subfiletype=1, **opts)
    print(f"wrote {path} ({len(levels)} levels, {levels[0].shape[0]} channels)")


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--out", type=Path, default=Path(os.environ.get("PATINA_CORPUS_DIR", DEFAULT_OUT)))
    ap.add_argument("--synthetic", action="store_true", help="use a test pattern, not the SVS")
    args = ap.parse_args()
    levels = pyramid(load_source(args.out, args.synthetic))
    write_ome_tiff(levels, args.out / "ome-tiff-generated" / "generated.ome.tiff")
    write_ome_zarr(levels, args.out / "ome-zarr-generated" / "generated.ome.zarr")
    mx = pyramid_cyx(make_multiplex())
    write_multiplex_ome_tiff(mx, args.out / "multiplex-ome-tiff-generated" / "multiplex.ome.tiff")
    write_ome_zarr(
        mx,
        args.out / "multiplex-ome-zarr-generated" / "multiplex.ome.zarr",
        names=MULTIPLEX_CHANNELS,
        compress=True,
        name="synthetic-multiplex",
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
