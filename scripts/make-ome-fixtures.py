#!/usr/bin/env python3
"""Write small OME-TIFF and OME-Zarr files covering the layouts Patina's OME
readers handle, with the pixel values tifffile and zarr read from them, for
crates/patina-slide/tests/ome_fixtures.rs.

Each fixture is written with tifffile or zarr-python, then read back, and
`expected.json` records, per fixture, the size, channel names, stored and
averaged level sizes, and checksums of a few display tiles (512 px grid) on
several levels. The Rust test reads the same tiles and compares.

    pip install numpy tifffile imagecodecs "zarr>=3"
    python3 scripts/make-ome-fixtures.py --out target/ome-fixtures
    PATINA_OME_FIXTURES=target/ome-fixtures cargo test -p patina-slide --test ome_fixtures

OME-TIFF layouts: strips and tiles; none, LZW, Deflate (with predictors 2 and 3),
PackBits, JPEG, JPEG 2000 and Zstandard; big- and little-endian; BigTIFF; planar and
interleaved RGB; 8, 16 and 32-bit integers, signed integers and float; SubIFD
pyramids and none; several images per file (one per field of view, like
MCMICRO's raw CyCIF cycles) with a macro image.

OME-Zarr layouts: NGFF 0.4 on Zarr v2 with Blosc (LZ4, bit shuffle), NGFF 0.5
on Zarr v3 with sharding and Blosc Zstandard on a 5D (t, c, z, y, x) array,
and an 8-bit RGB image with the "color" rendering model.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import sys
from pathlib import Path

import numpy as np
import tifffile

TILE = 512


def blobs(c: int, h: int, w: int, dtype, seed: int) -> np.ndarray:
    """(c, h, w) image with structure everywhere, so misplaced reads show."""
    rng = np.random.default_rng(seed)
    y, x = np.mgrid[0:h, 0:w].astype(np.float64)
    out = []
    for i in range(c):
        a = np.sin(x / (17 + 3 * i)) * np.cos(y / (23 + 5 * i)) + 0.3 * rng.standard_normal((h, w))
        out.append(a)
    a = np.stack(out)
    a = (a - a.min()) / (a.max() - a.min())
    dt = np.dtype(dtype)
    if dt.kind == "f":
        return (a * 1000 - 200).astype(dt)
    info = np.iinfo(dt)
    lo, hi = max(info.min, -30000), min(info.max, 60000)
    return (lo + a * (hi - lo)).astype(dt)


def pyramid(img: np.ndarray, n: int, rgb: bool = False) -> list[np.ndarray]:
    """n extra levels by 2x2 striding (as tifffile examples do); the reader
    takes stored levels as they are."""
    levels = [img]
    for _ in range(n):
        a = levels[-1]
        levels.append(np.ascontiguousarray(a[::2, ::2] if rgb else a[..., ::2, ::2]))
    return levels


def average_level(a: np.ndarray, rgb: bool) -> np.ndarray:
    """One averaged level the way Patina makes it: 2x2 means, edges averaging
    only existing pixels, rounded half away from zero for integers."""
    if rgb:
        a = np.moveaxis(a, -1, 0)
    c, h, w = a.shape
    h2, w2 = (h + 1) // 2, (w + 1) // 2
    pad = np.zeros((c, h2 * 2, w2 * 2), np.float64)
    cnt = np.zeros((h2 * 2, w2 * 2), np.float64)
    pad[:, :h, :w] = a
    cnt[:h, :w] = 1
    s = pad[:, 0::2, 0::2] + pad[:, 1::2, 0::2] + pad[:, 0::2, 1::2] + pad[:, 1::2, 1::2]
    n = cnt[0::2, 0::2] + cnt[1::2, 0::2] + cnt[0::2, 1::2] + cnt[1::2, 1::2]
    m = s / n
    if a.dtype.kind in "iu":
        m = np.sign(m) * np.floor(np.abs(m) + 0.5)
    out = m.astype(a.dtype)
    return np.moveaxis(out, 0, -1) if rgb else out


def out_dtype(dt: np.dtype) -> np.dtype:
    """What Patina returns for a stored sample type."""
    if dt in (np.uint8, np.uint16, np.uint32, np.float32):
        return dt.newbyteorder("<")
    return np.dtype("<f4")


def tile_digest(level: np.ndarray, col: int, row: int, rgb: bool) -> list[str]:
    """SHA-256 of each channel plane (or of the RGBA tile) as Patina returns it."""
    ys, xs = row * TILE, col * TILE
    if rgb:
        t = level[ys : ys + TILE, xs : xs + TILE, :3]
        rgba = np.concatenate([t, np.full(t.shape[:2] + (1,), 255, np.uint8)], axis=-1)
        return [hashlib.sha256(np.ascontiguousarray(rgba).tobytes()).hexdigest()]
    t = level[:, ys : ys + TILE, xs : xs + TILE]
    od = out_dtype(t.dtype)
    return [hashlib.sha256(np.ascontiguousarray(p.astype(od)).tobytes()).hexdigest() for p in t]


def tile_blocks(level: np.ndarray, col: int, row: int, rgb: bool) -> list[list[float]]:
    """Means of 32x32 blocks of each channel of a tile, for lossy codecs where
    decoders differ by a few levels and checksums cannot match."""
    ys, xs = row * TILE, col * TILE
    t = level[ys : ys + TILE, xs : xs + TILE, :3] if rgb else level[:, ys : ys + TILE, xs : xs + TILE]
    if rgb:
        t = np.moveaxis(t, -1, 0)
    out = []
    for p in t.astype(np.float64):
        h, w = p.shape
        out.append([float(p[y : y + 32, x : x + 32].mean()) for y in range(0, h, 32) for x in range(0, w, 32)])
    return out


def expectations(stored: list[np.ndarray], rgb: bool, names: list[str]) -> dict:
    """Levels (stored, then averaged to fit one tile) and tile digests."""
    levels = list(stored)
    while True:
        h, w = levels[-1].shape[:2] if rgb else levels[-1].shape[1:]
        if max(h, w) <= TILE:
            break
        levels.append(average_level(levels[-1], rgb))
    tiles = []
    for li, lv in enumerate(levels):
        h, w = lv.shape[:2] if rgb else lv.shape[1:]
        cols, rows = -(-w // TILE), -(-h // TILE)
        for col, row in {(0, 0), (cols // 2, rows // 2), (cols - 1, rows - 1)}:
            tiles.append({
                "level": li, "col": col, "row": row,
                "sha256": tile_digest(lv, col, row, rgb),
                "blocks": tile_blocks(lv, col, row, rgb),
            })
    return {
        "levels": [list(lv.shape[:2] if rgb else lv.shape[1:]) for lv in levels],
        "stored_levels": len(stored),
        "rgb": rgb,
        "channels": names,
        "tiles": tiles,
    }


def write(path: Path, levels: list[np.ndarray], *, rgb: bool, names: list[str], **opts) -> None:
    axes = "YXS" if rgb else "CYX"
    if rgb and opts.get("planarconfig") == "separate":
        axes = "SYX"
        levels = [np.ascontiguousarray(np.moveaxis(lv, -1, 0)) for lv in levels]
    md = {"axes": axes, "PhysicalSizeX": 0.325, "PhysicalSizeXUnit": "µm",
          "PhysicalSizeY": 0.325, "PhysicalSizeYUnit": "µm"}
    if not rgb:
        md["Channel"] = {"Name": names}
    bigtiff = opts.pop("bigtiff", False)
    byteorder = opts.pop("byteorder", "<")
    photometric = "rgb" if rgb else "minisblack"
    with tifffile.TiffWriter(path, bigtiff=bigtiff, byteorder=byteorder, ome=True) as tif:
        tif.write(levels[0], subifds=len(levels) - 1, metadata=md, photometric=photometric, **opts)
        for lv in levels[1:]:
            tif.write(lv, subfiletype=1, photometric=photometric, **opts)


def write_ngff(path: Path, levels: list[np.ndarray], axes: list[str], *, version: str,
               labels: list[str], model: str = "greyscale", chunks=None, shards=None,
               compressor=None) -> None:
    """Write an OME-NGFF image with zarr-python: one array per level."""
    import shutil

    import zarr

    if path.exists():
        shutil.rmtree(path)
    v3 = version == "0.5"
    root = zarr.open_group(path, mode="w", zarr_format=3 if v3 else 2)
    datasets = []
    for i, lv in enumerate(levels):
        ch = tuple(min(c, s) for c, s in zip(chunks, lv.shape))
        kw = {}
        if v3:
            kw["compressors"] = compressor
            if shards:
                kw["shards"] = tuple(min(a, s) for a, s in zip(shards, lv.shape))
                kw["shards"] = tuple(-(-sh // c) * c for sh, c in zip(kw["shards"], ch))
        else:
            kw["compressors"] = compressor
            kw["chunk_key_encoding"] = {"name": "v2", "separator": "/"}
        arr = root.create_array(str(i), shape=lv.shape, chunks=ch, dtype=lv.dtype, **kw)
        arr[...] = lv
        scale = [1.0] * (len(axes) - 2) + [0.325 * 2**i] * 2
        datasets.append({"path": str(i), "coordinateTransformations": [{"type": "scale", "scale": scale}]})
    ax = [{"name": a, "type": {"t": "time", "c": "channel", "z": "space"}.get(a, "space")}
          | ({"unit": "micrometer"} if a in "zyx" else {}) for a in axes]
    ms = {"axes": ax, "datasets": datasets, "name": path.stem}
    omero = {"rdefs": {"model": model},
             "channels": [{"label": n, "color": "FFFFFF", "window": {"start": 0, "end": 255}} for n in labels]}
    if v3:
        root.attrs["ome"] = {"version": "0.5", "multiscales": [ms], "omero": omero}
    else:
        ms["version"] = version
        root.attrs.update({"multiscales": [ms], "omero": omero})


def write_zarr_fixtures(out: Path, expected: dict) -> None:
    import zarr
    from zarr.codecs import BloscCodec

    def add(name, levels_cyx, rgb=False, **kw):
        path = out / f"{name}.ome.zarr"
        write_ngff(path, kw.pop("store_levels"), kw.pop("axes"), **kw)
        back = [np.asarray(zarr.open_array(path / str(i), mode="r")[...]) for i in range(len(levels_cyx))]
        back = [kw_view(b) for b in back]
        stored = [np.moveaxis(b, 0, -1) if rgb else b for b in back]
        e = expectations(stored, rgb, [] if rgb else kw["labels"])
        e["file"] = path.name
        expected[name] = e
        print(f"wrote {path.name}: {[list(b.shape) for b in back]}")

    # Reduce any stored layout to (c, y, x) at t=0, z=0.
    def kw_view(b):
        return b.reshape((-1,) + b.shape[-2:]) if b.ndim == 3 else b[0, :, 0]

    import numcodecs

    img = blobs(3, 900, 700, np.uint16, 40)
    lv = pyramid(img, 1)
    add("zarr-v2-blosc-u16", lv, store_levels=lv, axes=["c", "y", "x"], version="0.4",
        labels=["DAPI", "CD3", "CD8"], chunks=(1, 256, 256),
        compressor=numcodecs.Blosc(cname="lz4", clevel=5, shuffle=numcodecs.Blosc.BITSHUFFLE))

    img = blobs(2, 1000, 1100, np.uint8, 41)
    lv = pyramid(img, 2)
    # 5D: t=1, c, z=2 (z=1 differs so reading the wrong plane shows).
    five = [np.stack([l, 255 - l], axis=1)[None] for l in lv]
    add("zarr-v3-sharded-5d-u8", lv, store_levels=five, axes=["t", "c", "z", "y", "x"], version="0.5",
        labels=["PanCK", "Ki67"], chunks=(1, 1, 1, 128, 128), shards=(1, 1, 1, 512, 512),
        compressor=BloscCodec(cname="zstd", clevel=3, shuffle="shuffle"))

    rgb = blobs(3, 700, 600, np.uint8, 42)
    lv = pyramid(rgb, 1)
    add("zarr-v3-rgb", lv, rgb=True, store_levels=lv, axes=["c", "y", "x"], version="0.5",
        labels=["R", "G", "B"], model="color", chunks=(3, 256, 256), compressor=None)


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--out", type=Path, required=True)
    args = ap.parse_args()
    out: Path = args.out
    out.mkdir(parents=True, exist_ok=True)
    expected: dict[str, dict] = {}

    def add(name: str, levels, *, rgb=False, names=None, **opts):
        names = names or ([] if rgb else [f"Marker{i}" for i in range(levels[0].shape[0])])
        path = out / f"{name}.ome.tiff"
        write(path, levels, rgb=rgb, names=names, **opts)
        # Use what tifffile reads back, so lossy codecs compare like for like.
        with tifffile.TiffFile(path) as t:
            s = t.series[0]
            back = [np.asarray(lv.asarray()) for lv in s.levels]
        if rgb and back[0].shape[0] == 3 and back[0].shape[-1] != 3:
            back = [np.moveaxis(b, 0, -1) for b in back]
        if not rgb and back[0].ndim == 2:
            back = [b[None] for b in back]
        e = expectations(back, rgb, names)
        e["file"] = path.name
        e["lossy"] = opts.get("compression") == "jpeg"
        expected[name] = e
        print(f"wrote {path.name}: {[list(b.shape) for b in back]}")

    # Multiplex, striped, uncompressed, no pyramid: like MCMICRO raw cycles.
    add("strip-raw-u16", [blobs(4, 1080, 1280, np.uint16, 1)], rowsperstrip=1)
    # Larger striped plane, LZW with predictor, big-endian, averaged levels.
    add("strip-lzw-pred-be-u16", [blobs(3, 1500, 2100, np.uint16, 2)],
        rowsperstrip=16, compression="lzw", predictor=True, byteorder=">")
    # Deflate strips with a SubIFD pyramid whose top is still > one tile.
    add("strip-deflate-pyramid-u8", pyramid(blobs(2, 2600, 3000, np.uint8, 3), 1),
        rowsperstrip=64, compression="zlib")
    # Float with the floating-point predictor, BigTIFF.
    add("strip-float-pred3-bigtiff", [blobs(2, 700, 900, np.float32, 4)],
        rowsperstrip=32, compression="zlib", predictor=3, bigtiff=True)
    # Signed 16-bit (returned as float), PackBits.
    add("strip-packbits-i16", [blobs(2, 600, 520, np.int16, 5)],
        rowsperstrip=8, compression="packbits")
    # 32-bit unsigned, Zstandard tiles.
    add("tile-zstd-u32", pyramid(blobs(2, 1100, 1300, np.uint32, 6), 1),
        tile=(256, 256), compression="zstd")
    # Brightfield RGB in JPEG strips with a pyramid: like older Bio-Formats
    # exports (Leica-1.ome.tiff).
    rgb = np.moveaxis(blobs(3, 1800, 2300, np.uint8, 7), 0, -1).copy()
    add("strip-jpeg-rgb", pyramid(rgb, 2, rgb=True), rgb=True, rowsperstrip=16,
        compression="jpeg", compressionargs={"level": 90})
    # Planar RGB, uncompressed strips.
    add("strip-planar-rgb", [rgb[:700, :800]], rgb=True, planarconfig="separate", rowsperstrip=100)
    # Tiled multiplex, zlib, SubIFDs: like the corpus synthetic.
    add("tile-zlib-u16", pyramid(blobs(5, 1400, 1700, np.uint16, 8), 2),
        tile=(512, 512), compression="zlib")

    # Lossless JPEG 2000 tiles, as 10x Genomics' Xenium writes (lossy ones
    # there), and in a big-endian file, whose samples are not swapped.
    add("tile-jpeg2000-u16", pyramid(blobs(2, 1100, 1300, np.uint16, 9), 1),
        tile=(1024, 1024), compression="jpeg2000")
    add("tile-jpeg2000-be-u16", [blobs(1, 600, 700, np.uint16, 10)],
        tile=(256, 256), compression="jpeg2000", byteorder=">")
    add("tile-jpeg2000-rgb", [rgb[:500, :480]], rgb=True,
        tile=(256, 256), compression="jpeg2000")

    # Several fields of view plus a macro image in one file.
    path = out / "multi-image.ome.tiff"
    fovs = [blobs(3, 300 + 10 * i, 400, np.uint16, 20 + i) for i in range(3)]
    macro = np.moveaxis(blobs(3, 120, 200, np.uint8, 30), 0, -1).copy()
    with tifffile.TiffWriter(path, ome=True) as tif:
        tif.write(macro, photometric="rgb", metadata={"axes": "YXS", "Name": "macro image"})
        for i, f in enumerate(fovs):
            tif.write(f, photometric="minisblack", rowsperstrip=1,
                      metadata={"axes": "CYX", "Name": f"field {i}"})
    names = [f"Channel {i + 1}" for i in range(3)]
    # The largest image is field 2 (320 rows).
    e = expectations([fovs[2]], False, names)
    e["file"] = path.name
    e["associated"] = ["macro"]
    expected["multi-image"] = e
    print(f"wrote {path.name}")

    write_zarr_fixtures(out, expected)

    (out / "expected.json").write_text(json.dumps(expected, indent=1))
    print(f"wrote {out / 'expected.json'} ({len(expected)} fixtures)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
