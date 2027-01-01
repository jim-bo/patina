#!/usr/bin/env python3
"""Write a small made-up Xenium run for the tests, in the layout of 10x
Genomics' public example runs: a DAPI image in focus and the tables of four
cells. Nothing in it comes from a real sample.

    pip install numpy tifffile h5py pyarrow
    python3 scripts/make-xenium-fixture.py

Writes crates/patina-analysis/tests/fixtures/xenium-run, and xenium-genes beside
it: a matrix of other genes for the same cells, for tests of the gene sets.
"""

import gzip
import io
import json
from pathlib import Path

import h5py
import numpy as np
import pyarrow as pa
import pyarrow.parquet as pq
import tifffile

OUT = Path(__file__).parent.parent / "crates/patina-analysis/tests/fixtures/xenium-run"
PIXEL = 0.25  # micrometres
SIZE = 512
# Name, place of the middle and half the side, in pixels; nuclei half as wide.
CELLS = [("aaaaaaaa-1", 100, 100, 40), ("aaaaaaab-1", 300, 100, 40),
         ("aaaaaaac-1", 100, 300, 40), ("aaaaaaad-1", 300, 300, 40)]
FEATURES = [("ENSG00000119888", "EPCAM", "Gene Expression"),
            ("ENSG00000081237", "PTPRC", "Gene Expression"),
            ("NegControlProbe_00001", "NegControlProbe_00001", "Negative Control Probe")]
# Counts by the matrix's own order of cells, which is not that of the table.
ORDER = [3, 0, 2, 1]
COUNTS = np.array([[12, 0, 0], [0, 5, 0], [3, 0, 1], [0, 0, 0]])  # by CELLS


def table(name, rows):
    zipped(OUT / name, "".join(",".join(f'"{c}"' if isinstance(c, str) else str(c) for c in r) + "\n" for r in rows))


def zipped(path, text):
    raw = io.BytesIO()
    with gzip.GzipFile(fileobj=raw, mode="wb", mtime=0) as z:
        z.write(text.encode())
    path.write_bytes(raw.getvalue())


def other_genes():
    """Glioma and regulatory T cell genes, as the folder that can stand in
    for the matrix file."""
    out = OUT.parent / "xenium-genes/cell_feature_matrix"
    out.mkdir(parents=True, exist_ok=True)
    genes = ["SOX2", "OLIG1", "CD163", "FOXP3", "CTLA4", "EPCAM"]
    zipped(out / "features.tsv.gz", "".join(f"ENSGMADEUP{k}\t{g}\tGene Expression\n" for k, g in enumerate(genes)))
    zipped(out / "barcodes.tsv.gz", "".join(f"{c[0]}\n" for c in CELLS))
    # Gene, cell, count; numbered from 1.
    counts = [(1, 1, 9), (2, 1, 6), (3, 2, 8), (4, 3, 5), (5, 3, 7), (1, 4, 2), (6, 4, 3)]
    head = f"%%MatrixMarket matrix coordinate integer general\n{len(genes)} {len(CELLS)} {len(counts)}\n"
    zipped(out / "matrix.mtx.gz", head + "".join("%d %d %d\n" % c for c in counts))


def ring(name, x, y, half, label):
    corners = [(-1, -1), (1, -1), (1, 1), (-1, 1), (-1, -1)]
    return [(name, (x + half * a) * PIXEL, (y + half * b) * PIXEL, label) for a, b in corners]


def main():
    other_genes()
    (OUT / "morphology_focus").mkdir(parents=True, exist_ok=True)
    image = np.full((SIZE, SIZE), 100, np.uint16)
    for _, x, y, h in CELLS[:3]:
        image[y - h // 2:y + h // 2, x - h // 2:x + h // 2] = 3000
    tifffile.imwrite(
        OUT / "morphology_focus/morphology_focus_0000.ome.tif", image, tile=(256, 256),
        compression="zlib", ome=True,
        metadata={"axes": "YX", "PhysicalSizeX": PIXEL, "PhysicalSizeXUnit": "µm",
                  "PhysicalSizeY": PIXEL, "PhysicalSizeYUnit": "µm",
                  "Channel": {"Name": ["DAPI"]}},
    )
    (OUT / "experiment.xenium").write_text(json.dumps({
        "major_version": 4, "num_cells": len(CELLS), "pixel_size": PIXEL,
        "run_name": "made up", "region_name": "made up",
        "panel_name": "Made-up panel", "analysis_sw_version": "xenium-2.0.0.10",
        "images": {"morphology_focus_filepath": "morphology_focus/morphology_focus_0000.ome.tif"},
    }, indent=1) + "\n")
    head = ("cell_id", "vertex_x", "vertex_y", "label_id")
    table("cell_boundaries.csv.gz", [head, *(p for i, (n, x, y, h) in enumerate(CELLS) for p in ring(n, x, y, h, i + 1))])
    # The last cell has no nucleus.
    table("nucleus_boundaries.csv.gz",
          [head, *(p for i, (n, x, y, h) in enumerate(CELLS[:3]) for p in ring(n, x, y, h // 2, i + 1))])
    rows = [("cell_id", "x_centroid", "y_centroid", "transcript_counts", "control_probe_counts",
             "control_codeword_counts", "total_counts", "cell_area", "nucleus_area")]
    for (n, x, y, h), c in zip(CELLS, COUNTS):
        area = (2 * h * PIXEL) ** 2
        rows.append((n, x * PIXEL, y * PIXEL, int(c[:2].sum()), int(c[2]), 0, int(c.sum()), area,
                     area / 4 if n != CELLS[3][0] else float("nan")))
    table("cells.csv.gz", rows)
    # Each transcript that was counted, spread over its cell; then some of
    # EPCAM outside of cells, and some of a low quality.
    found = [(n, FEATURES[f][1], x + 3 * k - h // 2, y + 2 * k - h // 2, 40.0)
             for (n, x, y, h), c in zip(CELLS, COUNTS) for f in range(3) for k in range(c[f])]
    found += [("UNASSIGNED", "EPCAM", 200, 200 + k, 20.0) for k in range(2)]
    found += [(CELLS[0][0], "EPCAM", 100, 100, 19.5)] * 3
    cell, name, x, y, qv = zip(*found)
    pq.write_table(pa.table({
        "transcript_id": pa.array(range(len(found)), pa.uint64()), "cell_id": cell, "feature_name": name,
        "x_location": pa.array([v * PIXEL for v in x], pa.float32()),
        "y_location": pa.array([v * PIXEL for v in y], pa.float32()),
        "qv": pa.array(qv, pa.float32()),
    }), OUT / "transcripts.parquet", compression="zstd", row_group_size=12)
    m = COUNTS[ORDER]
    cell, feature = np.nonzero(m)
    with h5py.File(OUT / "cell_feature_matrix.h5", "w", track_order=False) as f:
        def put(name, data):
            f.create_dataset(f"matrix/{name}", data=data, compression="gzip", chunks=True)
        put("data", m[cell, feature].astype(np.int32))
        put("indices", feature.astype(np.int64))
        put("indptr", np.concatenate([[0], np.cumsum((m > 0).sum(1))]).astype(np.int64))
        put("shape", np.array([len(FEATURES), len(CELLS)], np.int32))
        put("barcodes", np.array([CELLS[i][0] for i in ORDER], "S10"))
        for k, name in enumerate(["id", "name", "feature_type"]):
            put(f"features/{name}", np.array([x[k] for x in FEATURES], "S25"))


main()
