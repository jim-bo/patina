#!/usr/bin/env python3
"""Write a small made-up Space Ranger 4+ Visium HD run for the tests, matching
the layout of 10x Genomics' public Space Ranger 4.0.1 runs: a tiled RGB `.btf`
OME-TIFF H&E beside `outs/`, `outs/segmented_outputs/cell_segmentations.geojson`,
`nucleus_segmentations.geojson`, `filtered_feature_cell_matrix.h5`, and
`outs/binned_outputs/square_008um/spatial/scalefactors_json.json` +
`tissue_hires_image.png`. Nothing in it comes from a real sample.

    python3 scripts/make-visium-hd-fixture.py

Writes crates/patina-analysis/tests/fixtures/visium-hd-run.
"""

import json
from pathlib import Path

import h5py
import numpy as np
from PIL import Image
import tifffile

OUT = Path(__file__).parent.parent / "crates/patina-analysis/tests/fixtures/visium-hd-run"
PIXEL = 0.2738  # micrometres, matching 10x CRC .btf OME-XML
SIZE = 512
HIRES_SCALEF = 0.25

# (cell_id, cx, cy, half_size):
# - cell 1: counted (EPCAM=12, KRT19=6, GAPDH=4)
# - cell 2: UNMATCHED outline (missing from matrix -> must stay "no counts", not 0)
# - cell 3: MultiPolygon, counted (EPCAM=3, KRT19=9, GAPDH=2)
# - cell 4: counted (PTPRC=8, GAPDH=5)
# - cell 5: near top edge (y = -8..48 overhang), counted with 0 transcripts of every gene
CELLS = [
    (1, 110, 120, 36),
    (2, 310, 120, 36),
    (3, 110, 320, 36),
    (4, 310, 320, 36),
    (5, 420, 20, 28),
]

FEATURES = [
    ("ENSG00000119888", "EPCAM", "Gene Expression"),
    ("ENSG00000081237", "PTPRC", "Gene Expression"),
    ("ENSG00000171345", "KRT19", "Gene Expression"),
    ("ENSG00000111640", "GAPDH", "Gene Expression"),
    ("NegControlProbe_00001", "NegControlProbe_00001", "Negative Control Probe"),
]

# Barcodes deliberately out of GeoJSON order; cell 2 omitted; cell 99 has no outline.
BARCODES = [
    "cellid_000000004-1",
    "cellid_000000001-1",
    "cellid_000000099-1",
    "cellid_000000003-1",
    "cellid_000000005-1",
]

# Rows correspond to BARCODES above; columns to FEATURES above.
COUNTS = np.array(
    [
        [0, 8, 0, 5, 0],   # cell 4
        [12, 0, 6, 4, 0],  # cell 1
        [99, 0, 0, 0, 0],  # cell 99 (no outline)
        [3, 0, 9, 2, 1],   # cell 3
        [0, 0, 0, 0, 0],   # cell 5 (counted, zero transcripts)
    ],
    dtype=np.int32,
)


def rect_ring(cx, cy, half):
    return [
        [float(cx - half), float(cy - half)],
        [float(cx + half), float(cy - half)],
        [float(cx + half), float(cy + half)],
        [float(cx - half), float(cy + half)],
        [float(cx - half), float(cy - half)],
    ]


def main():
    seg = OUT / "outs/segmented_outputs"
    spatial = OUT / "outs/binned_outputs/square_008um/spatial"
    seg.mkdir(parents=True, exist_ok=True)
    spatial.mkdir(parents=True, exist_ok=True)

    # Brightfield H&E-like RGB canvas (pale eosin background, purple nuclei, pink cytoplasm).
    img = np.full((SIZE, SIZE, 3), [244, 224, 232], dtype=np.uint8)
    for cid, cx, cy, h in CELLS:
        y0, y1 = max(0, cy - h), min(SIZE, cy + h)
        x0, x1 = max(0, cx - h), min(SIZE, cx + h)
        img[y0:y1, x0:x1] = [225, 168, 198]
        nh = h // 2
        ny0, ny1 = max(0, cy - nh), min(SIZE, cy + nh)
        nx0, nx1 = max(0, cx - nh), min(SIZE, cx + nh)
        img[ny0:ny1, nx0:nx1] = [92, 62, 138]

    # Single-level tiled RGB BigTIFF OME-TIFF with OME-XML PhysicalSizeX = 0.2738
    # AND 96 dpi XResolution (reproducing the real CRC .btf structure).
    tifffile.imwrite(
        OUT / "Visium_HD_Made_Up_tissue_image.btf",
        img,
        bigtiff=True,
        tile=(256, 256),
        photometric="rgb",
        compression="zlib",
        resolution=(96, 96),
        resolutionunit="INCH",
        ome=True,
        metadata={
            "axes": "YXS",
            "PhysicalSizeX": PIXEL,
            "PhysicalSizeXUnit": "µm",
            "PhysicalSizeY": PIXEL,
            "PhysicalSizeYUnit": "µm",
        },
    )

    # Auxiliary Space Ranger image that must be ignored when pairing the full-size H&E.
    tifffile.imwrite(
        OUT / "outs/cytassist_image.tiff",
        np.zeros((64, 64, 3), dtype=np.uint8),
        compression="zlib",
    )

    # Scale factors + hires PNG matching 512 x 512 * 0.25 = 128 x 128.
    (spatial / "scalefactors_json.json").write_text(
        json.dumps(
            {
                "microns_per_pixel": PIXEL,
                "tissue_hires_scalef": HIRES_SCALEF,
                "tissue_lowres_scalef": 0.125,
                "bin_size_um": 8.0,
            },
            indent=2,
        )
        + "\n"
    )
    hires_size = int(round(SIZE * HIRES_SCALEF))
    Image.fromarray(img).resize((hires_size, hires_size)).save(spatial / "tissue_hires_image.png")

    # cell_segmentations.geojson (cell 3 is a MultiPolygon to test largest-ring selection).
    cell_features = []
    for cid, cx, cy, h in CELLS:
        if cid == 3:
            geom = {
                "type": "MultiPolygon",
                "coordinates": [
                    [rect_ring(cx + 60, cy + 60, 4)],
                    [rect_ring(cx, cy, h)],
                ],
            }
        else:
            geom = {
                "type": "Polygon",
                "coordinates": [rect_ring(cx, cy, h)],
            }
        cell_features.append(
            {
                "type": "Feature",
                "id": f"ID_{cid}",
                "geometry": geom,
                "properties": {"cell_id": cid},
            }
        )
    (seg / "cell_segmentations.geojson").write_text(
        json.dumps({"type": "FeatureCollection", "features": cell_features}, indent=1) + "\n"
    )

    # nucleus_segmentations.geojson for cells 1, 3, and 4.
    nuc_features = [
        {
            "type": "Feature",
            "id": f"ID_{cid}",
            "geometry": {"type": "Polygon", "coordinates": [rect_ring(cx, cy, h // 2)]},
            "properties": {"cell_id": cid},
        }
        for cid, cx, cy, h in CELLS
        if cid in (1, 3, 4)
    ]
    (seg / "nucleus_segmentations.geojson").write_text(
        json.dumps({"type": "FeatureCollection", "features": nuc_features}, indent=1) + "\n"
    )

    # filtered_feature_cell_matrix.h5 (10x Genomics CSC HDF5 format).
    cell_idx, feat_idx = np.nonzero(COUNTS)
    with h5py.File(seg / "filtered_feature_cell_matrix.h5", "w", track_order=False) as f:
        def put(name, data):
            f.create_dataset(f"matrix/{name}", data=data, compression="gzip", chunks=True)

        put("data", COUNTS[cell_idx, feat_idx].astype(np.int32))
        put("indices", feat_idx.astype(np.int64))
        put("indptr", np.concatenate([[0], np.cumsum((COUNTS > 0).sum(1))]).astype(np.int64))
        put("shape", np.array([len(FEATURES), len(BARCODES)], np.int32))
        put("barcodes", np.array(BARCODES, "S24"))
        for k, name in enumerate(["id", "name", "feature_type"]):
            put(f"features/{name}", np.array([x[k] for x in FEATURES], "S25"))


if __name__ == "__main__":
    main()
