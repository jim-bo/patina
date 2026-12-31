# Visium HD: cells and genes on the H&E

Proposed 2026-12-30, **not agreed**. Nothing is built. It is the next platform after
[Xenium](../../docs/xenium.md), and it would end the line "Visium is on hold" in the
[spatial transcriptomics plan](../spatial-transcriptomics.md).

**Why.** Patina reads Xenium only. Of the other platforms that outline cells, Visium HD
fits best with what Patina does: it is made on an H&E section, so the picture is
one a pathologist already reads, and since Space Ranger 4.0 (June 2025) it gives
cells, not only squares. Its counts cover the whole transcriptome (about 18,000 genes),
where a Xenium panel has a few hundred to 5,000.

## Why Visium HD before the others

The plan says that **public data decides what comes next**. That rules the order:

| Platform | Public cancer data | Fit | Decision |
| --- | --- | --- | --- |
| **Visium HD** | 10x Genomics publishes runs of human colorectal, breast, pancreas and other cancers under CC BY 4.0, by direct download, several of them analysed again with Space Ranger 4 | Cells on H&E; the counts are in the same `.h5` format as Xenium's `cell_feature_matrix.h5`, which Patina reads already | **First** |
| MERSCOPE (Vizgen) | 16 human cancer runs, but only after a registration form with an indemnity clause, so not in the catalog by its own rules | Closest to Xenium: cells, outlines, single transcripts, in CSV and Parquet | Later, for people's own runs only. No openly downloadable runs to test with |
| CosMx (Bruker) | Few, mostly behind sign-in | Fields of view to be stitched into one picture | Not now |
| Visium (55 µm spots) | 233 H&E images of HTAN are in the catalog already, without their counts | Spots, not cells: needs a kind of object Patina doesn't have | After Visium HD, which needs the same matrix reader |
| SpatialData / AnnData | Many tools write them | Covers every platform, in many variants | A separate design, with the [adoption gaps](adoption-gaps.md) |

## What Space Ranger writes

Checked against 10x Genomics' documentation for Space Ranger 4.0, on 2026-12-30:

- `outs/segmented_outputs/`: `cell_segmentations.geojson` and
  `nucleus_segmentations.geojson`, the outlines; `filtered_feature_cell_matrix.h5`
  (also as a MEX folder), counts of each gene in each cell; `analysis/`, the
  clusters, and `cell_types/`, cell types that Space Ranger guessed.
- `outs/binned_outputs/square_002um`, `square_008um`, `square_016um`: counts per
  square, with `spatial/tissue_positions.parquet` and `scalefactors_json.json`.
- `outs/barcode_mappings.parquet`: which 2 µm square is in which cell.
- The H&E itself at full size is not in `outs/`: it is the microscope image that
  went into Space Ranger, published beside the run as a separate download.
  `outs/spatial/` has only small copies of it.

## Decisions proposed

- **Cells first, squares later.** A run opens with Space Ranger's cells, coloured by
  a gene as Xenium runs are, with the same scales, words and limits. The 8 and 16 µm
  squares come in a second step, as a map, because 2 µm squares are hundreds of
  millions of objects and look like noise one by one.
- **Reuse the Xenium path, not a copy of it.** The matrix reader, the gene list,
  **Colour by**, several genes at once, the averages when zoomed out and the
  storage of counts are the same. What is new is a reader for the folder, outlines
  from GeoJSON and the step from image pixels to µm.
- **Needs a run of Space Ranger 4 or later.** Older runs have no cells. Patina says
  so and opens the image alone rather than making cells up from squares.
- **Space Ranger's cell types are shown as the software's guess**, like the
  clusters on Xenium, and never as a diagnosis. Whether to show them at all is open.
- **Counts are the instrument's own**, not normalised, as for Xenium. With the whole
  transcriptome, most genes are zero in most cells. The key says so.
- **No single transcripts.** Visium HD captures RNA on squares, not as points. The
  **Transcripts** section is hidden for these runs.
- **The H&E is the slide.** Everything that works on an H&E (tissue QC, the
  pixel classifier, cell detection, annotations, the PHI check) works on it as on
  any slide, and Space Ranger's cells are one [set of cells](cell-sets.md) beside
  Patina's own, so the two can be compared.

## Steps

| Step | Done when |
| --- | --- |
| 1. Open a run folder: the H&E, Space Ranger's cells and their counts, coloured by a gene | A public colorectal cancer run opens on a Mac, and the counts of four genes match the published `.h5` |
| 2. The runs in the [data catalog](../../docs/datasets.md) | Every openly downloadable human cancer Visium HD run with cells is listed, with what was left out and why |
| 3. A few runs in the browser and on a phone | As step 7 for Xenium |
| 4. Squares of 8 and 16 µm as a map by a gene | Not agreed |

Each step comes with a behaviour file and a tryout by an agent that did not build it.

## Open questions

- **The full-size H&E.** It is a separate download of several GB, sometimes a
  BigTIFF without levels. Does Patina read all of them as they are?
- **Pixels to µm.** The outlines are in pixels of the full-size image. Is its pixel
  size always in the file, or does it have to come from `scalefactors_json.json`
  and the 2 µm squares?
- **Whole sections.** A Visium HD section can hold several hundred thousand cells,
  as large as the largest Xenium run tried. The limits for the browser are the
  same as there.
- **Space Ranger's cell types**: show them, hide them, or show them only on request?
- **A pathologist's look** at the first runs, as for Xenium.

## Proposed not to do

- **Making cells from 2 µm squares in Patina** (as bin2cell does). Space Ranger does
  it now, and a second way would give two sets of counts for the same cells with no
  way to tell which is right.
