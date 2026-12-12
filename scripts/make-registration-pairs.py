#!/usr/bin/env python3
"""Make small paired slides for registration, synced-pane and lens tests.

Source: the Orion CRC data set (Lin et al., Nature Cancer 2023), case CRC01,
on the public S3 bucket `lin-2023-orion-crc`. Orion images H&E and 19-channel
immunofluorescence on the *same tissue section*, and the released H&E has
already been registered to the IF pixel grid (with PALOM), so a crop at the
same coordinates of both files is a pair whose true transform is the
identity. Only the tiles needed are read, with HTTP range requests, so the
script downloads tens of megabytes, not the 108 GB IF file.

For each region the script writes:

  he.ome.tif         H&E, 8-bit RGB, JPEG tiles, pyramid      (fixed)
  if.ome.tif         6 IF channels, 16-bit, Deflate, pyramid   (same grid)
  he-warped.ome.tif  the H&E resampled through a known transform (moving)
  transform.json     that transform: moving level-0 px -> fixed level-0 px,
                     an affine plus a smooth displacement field on a grid
  landmarks.csv      40 point pairs (moving x,y -> fixed x,y), exact

and a top-level pairs.json listing every pair with its kind and the error a
registration should reach. Regions:

  orion-crc01-tile   2048 x 2048 px at full resolution (0.325 um/px)
  orion-crc01-whole  the whole slide at pyramid level 5 (10.4 um/px)

Pairs: if/he (same section, identity, cell-level), he/he-warped (synthetic,
exact ground truth, affine + non-rigid), if/he-warped (cross-modal with
exact ground truth).

The outputs are not committed: the Orion image licence is not stated in the
release (the code is MIT), so treat the files as local test data.

    python3 -m venv .venv && .venv/bin/pip install numpy scipy tifffile imagecodecs fsspec aiohttp
    .venv/bin/python -I scripts/make-registration-pairs.py --out test-data/registration
"""

from __future__ import annotations

import argparse
import json
import math
from pathlib import Path

import fsspec
import numpy as np
import tifffile
from scipy import ndimage

BUCKET = "https://lin-2023-orion-crc.s3.amazonaws.com/data/CRC01/"
HE_URL = BUCKET + "18459_LSP10353_US_SCAN_OR_001__093059-registered.ome.tif"
IF_URL = BUCKET + "P37_S29_A24_C59kX_E15_20220106_014304_946511-zlib.ome.tiff"
PIXEL_UM = 0.325
# Channel index in the Orion file -> name.
CHANNELS = {0: "Hoechst", 3: "CD45", 8: "CD8a", 10: "CD20", 17: "Pan-CK", 18: "SMA"}
# Level-0 top-left (y, x) of the tile region: tumour glands with stroma.
TILE_ORIGIN = (13824, 29696)
TILE_SIZE = 2048
WHOLE_LEVEL = 5
SEED = 20261212


def open_tiff(url: str) -> tifffile.TiffFile:
    return tifffile.TiffFile(fsspec.open(url, "rb", block_size=2**20).open())


def level_page(t: tifffile.TiffFile, level: int, index: int = 0):
    pages = t.series[0].levels[level].pages
    return pages[index]


def read_region(t: tifffile.TiffFile, page, y0: int, x0: int, h: int, w: int) -> np.ndarray:
    """Read a region of a tiled page, fetching only the tiles it covers."""
    th, tw = page.tilelength, page.tilewidth
    spp = page.samplesperpixel
    out = np.zeros((h, w, spp) if spp > 1 else (h, w), page.dtype)
    ntx = (page.imagewidth + tw - 1) // tw
    fh = t.filehandle
    for ty in range(y0 // th, (y0 + h - 1) // th + 1):
        for tx in range(x0 // tw, (x0 + w - 1) // tw + 1):
            i = ty * ntx + tx
            (data, _), = fh.read_segments([page.dataoffsets[i]], [page.databytecounts[i]], [i])
            tile, _, _ = page.decode(data, i, jpegtables=page.jpegtables)
            tile = tile.reshape((th, tw, spp) if spp > 1 else (th, tw))
            ys, xs = ty * th, tx * tw
            a0, a1 = max(y0, ys), min(y0 + h, ys + th)
            b0, b1 = max(x0, xs), min(x0 + w, xs + tw)
            out[a0 - y0 : a1 - y0, b0 - x0 : b1 - x0] = tile[a0 - ys : a1 - ys, b0 - xs : b1 - xs]
    return out


def read_pair(level: int, y0: int, x0: int, h: int | None, w: int | None):
    he_t, if_t = open_tiff(HE_URL), open_tiff(IF_URL)
    page = level_page(he_t, level)
    if h is None:
        h, w = page.imagelength - y0, page.imagewidth - x0
    he = read_region(he_t, page, y0, x0, h, w)
    chans = [read_region(if_t, level_page(if_t, level, c), y0, x0, h, w) for c in CHANNELS]
    return he, np.stack(chans)


def make_transform(h: int, w: int, rng: np.random.Generator, scale_px: float) -> dict:
    """Moving -> fixed: rotate about the centre, scale, shift, then a smooth
    displacement field (a few Gaussian bumps) sampled on a coarse grid."""
    angle = math.radians(6.0)
    s = 0.97
    cx, cy = w / 2, h / 2
    tx, ty = 0.03 * w, -0.02 * h
    c, si = s * math.cos(angle), s * math.sin(angle)
    # fixed = A @ [x, y, 1]
    a = [c, -si, cx - c * cx + si * cy + tx, si, c, cy - si * cx - c * cy + ty]
    grid = 33
    gy, gx = np.meshgrid(np.linspace(0, h - 1, grid), np.linspace(0, w - 1, grid), indexing="ij")
    dx = np.zeros_like(gx)
    dy = np.zeros_like(gy)
    for _ in range(4):
        bx, by = rng.uniform(0.2, 0.8) * w, rng.uniform(0.2, 0.8) * h
        sig = rng.uniform(0.15, 0.3) * min(h, w)
        amp = rng.uniform(-1, 1, 2) * scale_px
        g = np.exp(-((gx - bx) ** 2 + (gy - by) ** 2) / (2 * sig**2))
        dx += amp[0] * g
        dy += amp[1] * g
    return {
        "maps": "moving level-0 pixel -> fixed level-0 pixel",
        "affine": a,
        "affine_order": "[a, b, c, d, e, f]: x' = a x + b y + c, y' = d x + e y + f",
        "displacement": {
            "applied": "after the affine, in fixed pixels, interpolated bilinearly at the moving point",
            "grid_rows": grid,
            "grid_cols": grid,
            "spacing_moving_px": [(h - 1) / (grid - 1), (w - 1) / (grid - 1)],
            "dx": np.round(dx, 3).tolist(),
            "dy": np.round(dy, 3).tolist(),
        },
    }


def apply_transform(tr: dict, x: np.ndarray, y: np.ndarray) -> tuple[np.ndarray, np.ndarray]:
    a = tr["affine"]
    fx = a[0] * x + a[1] * y + a[2]
    fy = a[3] * x + a[4] * y + a[5]
    d = tr["displacement"]
    sy, sx = d["spacing_moving_px"]
    coords = np.stack([y / sy, x / sx])
    fx = fx + ndimage.map_coordinates(np.asarray(d["dx"]), coords, order=1, mode="nearest")
    fy = fy + ndimage.map_coordinates(np.asarray(d["dy"]), coords, order=1, mode="nearest")
    return fx, fy


def warp_rgb(fixed: np.ndarray, tr: dict) -> np.ndarray:
    """moving(p) = fixed(T(p)); outside the fixed image is white."""
    h, w = fixed.shape[:2]
    yy, xx = np.mgrid[0:h, 0:w].astype(np.float64)
    fx, fy = apply_transform(tr, xx.ravel(), yy.ravel())
    out = np.empty_like(fixed)
    for c in range(3):
        out[..., c] = ndimage.map_coordinates(
            fixed[..., c], [fy, fx], order=1, mode="constant", cval=245
        ).reshape(h, w)
    return out


def pyramid(img: np.ndarray, rgb: bool) -> list[np.ndarray]:
    levels = [img]
    while min(levels[-1].shape[:2] if rgb else levels[-1].shape[-2:]) > 512:
        a = levels[-1]
        if rgb:
            h, w = a.shape[0] // 2 * 2, a.shape[1] // 2 * 2
            a = a[:h, :w].reshape(h // 2, 2, w // 2, 2, 3).mean(axis=(1, 3))
        else:
            h, w = a.shape[1] // 2 * 2, a.shape[2] // 2 * 2
            a = a[:, :h, :w].reshape(a.shape[0], h // 2, 2, w // 2, 2).mean(axis=(2, 4))
        levels.append(a.astype(img.dtype))
    return levels


def write_ome(path: Path, img: np.ndarray, pixel_um: float, rgb: bool) -> None:
    levels = pyramid(img, rgb)
    meta = {"PhysicalSizeX": pixel_um, "PhysicalSizeY": pixel_um}
    if rgb:
        meta["axes"] = "YXS"
        opts = dict(photometric="rgb", compression="jpeg", compressionargs={"level": 90})
    else:
        meta["axes"] = "CYX"
        meta["Channel"] = {"Name": list(CHANNELS.values())}
        opts = dict(photometric="minisblack", compression="zlib", predictor=True)
    with tifffile.TiffWriter(path, bigtiff=False, ome=True) as tif:
        tif.write(levels[0], subifds=len(levels) - 1, tile=(512, 512), metadata=meta, **opts)
        for lv in levels[1:]:
            tif.write(lv, subfiletype=1, tile=(512, 512), **opts)


def make_region(out: Path, name: str, he: np.ndarray, ifc: np.ndarray, pixel_um: float, rng) -> dict:
    d = out / name
    d.mkdir(parents=True, exist_ok=True)
    h, w = he.shape[:2]
    write_ome(d / "he.ome.tif", he, pixel_um, rgb=True)
    write_ome(d / "if.ome.tif", ifc, pixel_um, rgb=False)
    # Non-rigid bumps of up to ~3% of the image size.
    tr = make_transform(h, w, rng, scale_px=0.03 * min(h, w))
    write_ome(d / "he-warped.ome.tif", warp_rgb(he, tr), pixel_um, rgb=True)
    (d / "transform.json").write_text(json.dumps(tr, indent=1) + "\n")
    xs = rng.uniform(0.1, 0.9, 40) * w
    ys = rng.uniform(0.1, 0.9, 40) * h
    fx, fy = apply_transform(tr, xs, ys)
    lines = ["moving_x,moving_y,fixed_x,fixed_y"]
    lines += [f"{a:.2f},{b:.2f},{c:.2f},{e:.2f}" for a, b, c, e in zip(xs, ys, fx, fy)]
    (d / "landmarks.csv").write_text("\n".join(lines) + "\n")
    print(f"{name}: {w} x {h} px at {pixel_um} um/px")
    return {"name": name, "width": w, "height": h, "pixel_um": pixel_um}


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--out", type=Path, default=Path("test-data/registration"))
    args = ap.parse_args()
    rng = np.random.default_rng(SEED)
    regions = []
    y0, x0 = TILE_ORIGIN
    he, ifc = read_pair(0, y0, x0, TILE_SIZE, TILE_SIZE)
    r = make_region(args.out, "orion-crc01-tile", he, ifc, PIXEL_UM, rng)
    r["origin_level0_yx"] = [y0, x0]
    regions.append(r)
    he, ifc = read_pair(WHOLE_LEVEL, 0, 0, None, None)
    r = make_region(args.out, "orion-crc01-whole", he, ifc, PIXEL_UM * 2**WHOLE_LEVEL, rng)
    r["source_level"] = WHOLE_LEVEL
    regions.append(r)
    pairs = []
    for r in regions:
        n = r["name"]
        pairs += [
            {"fixed": f"{n}/if.ome.tif", "moving": f"{n}/he.ome.tif", "kind": "same-section H&E to IF",
             "truth": "identity (released H&E is pre-registered with PALOM)", "target_error_um": 2.0},
            {"fixed": f"{n}/he.ome.tif", "moving": f"{n}/he-warped.ome.tif", "kind": "synthetic affine + non-rigid",
             "truth": f"{n}/transform.json, {n}/landmarks.csv", "target_error_um": 2 * r["pixel_um"]},
            {"fixed": f"{n}/if.ome.tif", "moving": f"{n}/he-warped.ome.tif", "kind": "synthetic, cross-modal",
             "truth": f"{n}/transform.json, {n}/landmarks.csv", "target_error_um": 4 * r["pixel_um"]},
        ]
    manifest = {
        "source": "Orion CRC01, Lin et al. 2023 (doi:10.1038/s43018-023-00576-1), s3://lin-2023-orion-crc",
        "licence": "not stated for the images; keep local, do not commit",
        "channels": list(CHANNELS.values()),
        "seed": SEED,
        "regions": regions,
        "pairs": pairs,
    }
    (args.out / "pairs.json").write_text(json.dumps(manifest, indent=1) + "\n")


if __name__ == "__main__":
    main()
