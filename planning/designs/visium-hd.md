# Visium HD: cells and genes on the H&E

**Being built.** Designed 2026-12-30, agreed 2026-12-31. Steps 0, 1 ([#1148](https://github.com/jim-bo/patina/pull/1148),
[#1160](https://github.com/jim-bo/patina/pull/1160), [#1164](https://github.com/jim-bo/patina/pull/1164))
and 2 ([#1167](https://github.com/jim-bo/patina/pull/1167)) are merged, and Step 3 is built.
It is the next platform after [Xenium](../../docs/xenium.md), and ends the line "Visium is on hold" in the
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
| **Visium HD** | 10x Genomics publishes runs of human colorectal, colon, ovarian, breast, and lung/breast/colon tissue-array cancers under **CC BY 4.0** by direct download, analysed with Space Ranger 4.0.1 and 4.1.0 (examples below) | Cells on H&E; the counts are in the same `.h5` format as Xenium's `cell_feature_matrix.h5`, which Patina reads already | **First** |
| MERSCOPE (Vizgen) | 16 human cancer runs ([release roadmap](https://vizgen.com/human-ffpe-immunooncology-release-roadmap/)), behind a registration form rather than direct download, so not in the catalog by its own rules | Closest to Xenium: cells, outlines, single transcripts, in CSV and Parquet | Later, for people's own runs only. No openly downloadable runs to test with |
| CosMx (Bruker) | Few, mostly behind sign-in | Fields of view to be stitched into one picture | Not now |
| Visium (55 µm spots) | 233 H&E images of HTAN are in the catalog already, without their counts | Spots, not cells: needs a kind of object Patina doesn't have | After Visium HD, which needs the same matrix reader |
| SpatialData / AnnData | Many tools write them | Covers every platform, in many variants | A separate design, with the [adoption gaps](adoption-gaps.md) |

Verified **CC BY 4.0** Space Ranger 4 human cancer datasets on 10x Genomics (each page
states *"This dataset is licensed under the Creative Commons Attribution 4.0
International (CC BY 4.0) license"*):

- [Human Colorectal Cancer (FFPE), 6.5 mm, Space Ranger 4.0.1](https://www.10xgenomics.com/datasets/visium-hd-cytassist-gene-expression-libraries-of-human-crc-v4) (220,704 cell outlines / 220,703 counted cells; primary fixture for Step 1)
- [Human Ovarian Cancer (Fresh Frozen), 6.5 mm, Space Ranger 4.0.1](https://www.10xgenomics.com/datasets/visium-hd-cytassist-gene-expression-ovarian-cancer-discovery-fresh-frozen) (also has adjacent Xenium v1 and Xenium Prime 5K sections)
- [Human Breast Cancer (Fresh Frozen), Space Ranger 4.0.1](https://www.10xgenomics.com/datasets/visium-hd-cytassist-gene-expression-libraries-human-breast-cancer-ff-ultima-4)
- [Human Colon Cancer (Fresh Frozen), 11 mm, Space Ranger 4.1.0](https://www.10xgenomics.com/datasets/visium-hd-cytassist-11mm-human-colon-cancer-HE)
- [Human Lung, Breast and Colon Cancer Tissue Array (FFPE), 11 mm, Space Ranger 4.1.0](https://www.10xgenomics.com/datasets/visium-hd-cytassist-11mm-human-TA)

## What Space Ranger writes

Checked against 10x Genomics' documentation for
[Space Ranger 4.0 / latest segmented outputs](https://www.10xgenomics.com/support/software/space-ranger/4.0/analysis/outputs/segmented-outputs)
and verified on the real CRC 4.0.1 run (2026-12-31):

- `outs/segmented_outputs/` (9.5 GB compressed on the CRC run, of which 7.5 GB unpacked
  is `cloupe.cloupe`, which Patina does not need):
  - `cell_segmentations.geojson` (98 MB on the CRC run: 220,704 `Polygon` outlines,
    averaging 17 vertices) and `nucleus_segmentations.geojson`: cell and nucleus
    outlines in **full-resolution microscope image pixels** (`Polygon` or
    `MultiPolygon` geometries; Space Ranger 4.1+ also includes `properties.centroid`
    and `nucleus_instance_mask.tiff`). Outlines near the tissue edge can extend
    slightly outside `[0, width] × [0, height]` (e.g. `y = -28.8` on the CRC run).
  - `filtered_feature_cell_matrix.h5` (and MEX folder): sparse gene-by-cell counts in
    the same 10x HDF5 CSC layout as Xenium's `cell_feature_matrix.h5`.
  - **Cell ID mapping & unmatched outlines:** cell IDs differ between the GeoJSON and
    the matrix. Integer `cell_id: 1` in `cell_segmentations.geojson` corresponds to
    `cellid_000000001-1` in `filtered_feature_cell_matrix.h5` (9-digit zero-padded
    integer plus `-1` suffix; confirmed `cell_id: 3` ↔ `cellid_000000003-1` on the
    CRC run). Step 1 must parse and unit-test this join. Some outlines can have no
    entry in the filtered count matrix (on the CRC run: 220,704 outlines vs 220,703
    counted cells); Patina must keep those outlines and show them as **no counts**,
    not as zero.
  - `analysis/`: graph-based clustering, PCA, UMAP, differential expression.
  - `cell_types/` / `celltype_annotated_segmentations/` (Space Ranger 4.1+): optional
    Pan-Human Azimuth cell-type calls.
- `outs/binned_outputs/square_002um`, `square_008um`, `square_016um`: counts per
  square, each with `spatial/tissue_positions.parquet` and `scalefactors_json.json`
  (which includes `microns_per_pixel` directly for Visium HD).
- `outs/barcode_mappings.parquet`: maps each 2 µm square (`Square_002um`) to its
  8 µm / 16 µm bin and inferred `Cell_id`, plus `In_nucleus` / `In_cell`.
- **The full-size H&E is not in `outs/`:** it is the microscope image that went into
  Space Ranger, published beside the run as a separate download with a dataset-specific
  filename (on the CRC run: 11 GB `.btf`, 75,250 × 48,740 px, tiled 512 × 512
  uncompressed 8-bit RGB OME-TIFF with no pyramid levels plus a second 27 × 34 image).
  `outs/spatial/` has only small copies (`tissue_hires_image.png`,
  `tissue_lowres_image.png`, and `cytassist_image.tiff`).

## Decisions proposed

- **Cells first, squares later.** A run opens with Space Ranger's cells, coloured by
  a gene as Xenium runs are, with the same scales, words and limits. The 8 and 16 µm
  squares come in a later step, as a map, because 2 µm squares are ~10.6 million
  objects on a 6.5 × 6.5 mm capture area (3,250 × 3,250) and ~30.25 million on an
  11 × 11 mm capture area (5,500 × 5,500), and look like noise one by one.
- **Fix single-level tiled RGB OME-TIFF loading first (#1134, merged in
  [#1148](https://github.com/jim-bo/patina/pull/1148)).** `patina_slide::open`
  previously handed every tiled RGB OME-TIFF to `wsi-rs`, which exposes no overview
  levels when the file has none — causing a debug build to exceed 13 GB RAM and get
  killed on the 11 GB CRC `.btf`. `OmeTiffSlide` already kept RAM around ~350 MB, but
  building the smallest tile took ~95 s in a **release** build. `#1148` keeps
  level-less tiled RGB OME-TIFFs on `OmeTiffSlide`, adds `"btf"` to
  `supported_extensions()`, and speeds up overview generation (4.6 s and 0.35 GB RAM on
  the 11 GB CRC `.btf`; follow-up for zoomed-out speckling tracked in `#1162`).
- **Reuse the Xenium path, not a copy of it.** The gene list, **Colour by**, several
  genes at once, zoomed-out averages, and compact delta/varint count storage in
  `patina_core::genes::Genes` are shared. What is new is:
  - A Space Ranger 4+ run-folder reader and the `cell_id` ↔ `cellid_000000001-1` join,
    preserving outlines that lack matrix rows as **no counts** (never as `0`).
  - Streaming typed GeoJSON outline parsing (supporting `Polygon` and `MultiPolygon`,
    never loading a 100+ MB `serde_json::Value` DOM).
  - Whole-transcriptome import memory discipline: `xenium::matrix_h5` currently
    transposes counts into `Vec<Vec<(u32, u32)>>` (8 bytes/non-zero) before encoding
    into `Genes` (~2 bytes/non-zero). For ~18,000-gene sections, Step 1 should encode
    directly into varint buffers or benchmark peak RAM and library DB size on the CRC
    `.h5` so import stays fast and bounded.
- **Full-size H&E pairing, pixel size, and alignment guard.**
  - Because the full-size H&E has an arbitrary filename beside `outs/`, opening a run
    folder looks for a single full-size slide image (`.btf`, `.tif`, `.tiff`,
    `.ome.tif`, etc.) next to `outs/` (or in the chosen folder). If none or more than
    one is found, Patina asks the person to pick the matching full-size H&E rather
    than failing silently or falling back to low-resolution `tissue_hires_image.png`.
  - GeoJSON outlines are already in full-resolution microscope image pixels (unlike
    Xenium's µm outlines), so they overlay directly on level-0 slide pixels. Before
    attaching cells, Patina checks **both** that the opened image's dimensions match
    the full-resolution size Space Ranger aligned to (derived from
    `scalefactors_json.json` + `tissue_hires_image.png` / `tissue_lowres_image.png`,
    since cells cover only part of the slide) **and** that nearly all cell centroids
    fall within the image (allowing a small edge margin for expanded outlines like
    `y = -28.8` on the CRC run).
  - Physical pixel size (`µm/px`, for areas, scale bar, and densities per mm²) is read
    in strict priority order: **OME-XML `PhysicalSizeX` first** (0.2738 µm/px on the
    CRC `.btf`), then `microns_per_pixel` in `scalefactors_json.json`, and **never**
    from TIFF `XResolution` alone (the CRC `.btf` carries a screen default of 96 dpi
    ≈ 265 µm/px).
- **Needs a run of Space Ranger 4 or later.** Older runs have no cells. Patina says
  so and opens the image alone rather than making cells up from squares.
- **Omit Space Ranger's guessed cell types in Step 1 (never shown by default).**
  10x Genomics' own dataset notes state that Pan-Human Azimuth v1 *"excluded cancer
  datasets from the training process"* and that *"performance may be impacted for
  cancer tissues"*. Showing non-cancer guesses by default on cancer slides would
  mislead readers. If surfaced later, require an explicit opt-in clearly labelled as
  unchecked software output trained without cancer tissue.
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
| 0. Pre-flight check on one real H&E `.btf` | **Done (CRC 4.0.1, 2026-12-31):** confirmed tiled 512 × 512 uncompressed RGB OME-TIFF without pyramid levels (11 GB, 75,250 × 48,740 px; OME-XML 0.2738 µm/px vs 96 dpi `XResolution`), 220,704 Polygon outlines (98 MB) vs 220,703 counted cells, `cell_id` ↔ `cellid_…` match, and filed #1134 |
| 1. Fix #1134 and open a run folder: H&E pairing, Space Ranger's cells, `cell_id` ↔ `cellid_…` join, and gene counts coloured by a gene | **Done ([#1148](https://github.com/jim-bo/patina/pull/1148), [#1160](https://github.com/jim-bo/patina/pull/1160), [#1164](https://github.com/jim-bo/patina/pull/1164) merged):** 11 GB CRC `.btf` opens cleanly without speckling (0.3 s smallest overview, ~1.2–1.6 mean error vs exact box average); real CRC 4.0.1 run (220,704 outlines / 220,703 counted cells, 18,132 genes) opens aligned on H&E, counted `0` cells draw outline-only on H&E, and unmatched outlines stay grey (`no counts`) |
| 2. The runs in the [data catalog](../../docs/datasets.md) | **Done ([#1167](https://github.com/jim-bo/patina/pull/1167) merged, `visium-hd-10x`, 13 runs, 202.0 GB):** every openly downloadable CC BY 4.0 human cancer Space Ranger 4.0.1 and 4.1.0 run with cell outlines (7 organs, 6.5 mm and 11 mm), audited against 10x Genomics and all 66 human Visium HD GEO series; Space Ranger 4.1.0 verified end-to-end on `Visium_HD_6p5mm_Human_Brain_Cancer` (104,369 outlines / 104,359 counted cells, 18,085 genes); `runs.rs` streams `segmented_outputs.tar.gz` once per run and writes only the 5 needed files (~206 MB vs >3.5 GB unpacked), skipping `cloupe.cloupe` on disk |
| 3. A few runs in the browser and on a phone | **Built (`deploy/cloudflare/visium-hd.tsv`, 3 CC BY 4.0 runs):** `patina-server pack-tiles` packs Visium HD runs into RGB H&E tile packs (preserving OME-XML / scalefactors pixel size) and per-gene cell packs (keeping unmatched outlines as `no counts`); Cloudflare Worker (`cells.js` 128 KB initial read for ~18,000-gene headers), `catalog.py`, `prepare-xenium.mjs`, and `web-shell` brightfield wording/`no counts` cards verified on laptop and phone via `e2e/shell/visium-hd.mjs`; real 3.1 GB `Visium_HD_FF_Human_Breast_Cancer` run (38,993 cells, 18,132 genes) packs to 160 MB tiles + 99 MB cells and opens on a phone at 10 Mbit/s in 1.5 s (image) / 7.2 s (cells + 18k gene list) / 10 KB for EPCAM |
| 4. Squares of 8 and 16 µm as a map by a gene | Not agreed |

Each step comes with a behaviour file and a tryout by an agent that did not build it.

## Open questions

- **Space Ranger 4.1 runs (resolved in Step 2):** Verified end-to-end on `Visium_HD_6p5mm_Human_Brain_Cancer` (anaplastic oligodendroglioma, FFPE, 6.5 mm, Space Ranger 4.1.0): `cell_segmentations.geojson` adds `properties.cell_centroid` and `properties.nucleus_centroid` (ignored cleanly by our streaming parser), `segmented_outputs/spatial/` is bundled inside `segmented_outputs.tar.gz`, 104,369 outlines (104,359 counted, 10 uncounted) and 18,085 genes load aligned on the 2.8 GB `.btf` with `OLIG2` and `GFAP` matching tumour vs reactive glia on H&E.
- **Catalog archive size (resolved in Step 2):** 10x Genomics does not publish `cell_segmentations.geojson` or `filtered_feature_cell_matrix.h5` outside `segmented_outputs.tar.gz`, and `cloupe.cloupe` sits alphabetically before `filtered_feature_cell_matrix.h5` and `nucleus_segmentations.geojson` inside the tar stream. Patina streams `segmented_outputs.tar.gz` once without writing `cloupe.cloupe`, `analysis/`, `cell_types/`, `raw_feature_cell_matrix/`, or `tissue_hires_image.png` to disk (~200 MB kept beside the H&E image), and stops reading the stream as soon as the 5 needed files are extracted.
- **Whole sections in the browser:** A 6.5 mm or 11 mm Visium HD section holds
  hundreds of thousands of cells (up to 1.3 million on the 11 mm colon cancer run), as large as the largest Xenium run tried. The
  browser limits are the same as there (tiling outlines before streaming whole
  sections).
- **A pathologist's look** at the first runs, as for Xenium.

## Proposed not to do

- **Making cells from 2 µm squares in Patina** (as bin2cell does). Space Ranger does
  it now, and a second way would give two sets of counts for the same cells with no
  way to tell which is right.
