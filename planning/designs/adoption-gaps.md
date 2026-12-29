# What keeps Patina from being adopted by pathologists, scientists and method developers

**Review notes, not an agreed plan.** Written 2026-12-28 by an AI agent from a
review of the codebase, docs and plans. None of these items starts work without
an issue or design decision.
Related: [A simulated clinician review](clinician-review.md),
[The plan](../README.md),
[External methods proposal (#761)](https://github.com/jim-bo/patina/pull/761).

## In short

Patina already has an unusually wide and fast foundation: native and browser
viewing across brightfield slides, multiplex images, radiology scans and Xenium
runs, plus PHI review, reader studies, IBSI-verified radiomics, Slurm compute
and MCP tools. What keeps people from switching to it and living inside it is
not a shortage of built-in features—it is that Patina is still mostly a
**closed, single-slide viewer with built-in methods**, rather than an **open
workbench** where users run their own methods, audit results rapidly and work
across whole cohorts and cases.

## 1. The largest single gap: bring-your-own-method and first-class prediction layers

*Affects method developers most, and immediately unlocks modern models for
scientists.*

- Today Patina runs only networks hand-ported to Rust (`candle`) and CPU-only
  ONNX (`tract`), and adding a method requires writing a Rust crate and
  recompiling ([EXTENDING.md](../../EXTENDING.md)). Meanwhile, almost all
  computational pathology, spatial biology and radiology method development
  happens in Python, PyTorch, MONAI and containers.
- The viewer has no general raster or patch-prediction overlay layer:
  `project.show_scores` in [training](../../docs/training.md#from-a-notebook)
  has to overwrite the cell detections layer to draw patch scores, and folders
  of patches and features made by other tools can be inspected but neither run
  nor explored by feature.
- **What is needed:** a manifest-driven external method runner
  (`command` / `container` / `http`, keeping Python out of Patina) paired with
  six standard output primitives—especially **tiled/patch score and attention
  maps**, **scored points** and **dense pixel/voxel masks**—plus side-by-side
  model comparison (`Model A` vs `Model B` vs human) and active-learning error
  triage. Detailed design:
  [#761](https://github.com/jim-bo/patina/pull/761).

## 2. For pathologists: fast visual audit ("contact sheet" gallery) and case-first workflow

The [simulated clinician review](clinician-review.md) already filed the core
case and diagnostic gaps in the backlog: the case page ([#712](https://github.com/jim-bo/patina/issues/712)),
scoring forms, fixed-area counts such as mitoses per mm²
([#716](https://github.com/jim-bo/patina/issues/716)), tissue coverage maps
([#718](https://github.com/jim-bo/patina/issues/718)), orientation labels and
PET/CT comparison.

Two additional capabilities make the difference between polite interest and
daily trust:

- **A cell and patch contact-sheet gallery:** pathologists will not trust a
  summary percentage ("34% Ki-67 positive") from a black box, and they will not
  pan a gigapixel slide to spot-check tens of thousands of cells. A sortable
  thumbnail grid—borderline cells near a gate, top mitosis candidates, or
  lowest-confidence tumour patches—where clicking a tile flips/rejects a label
  or jumps to its slide context lets a reader audit an AI output in seconds.
  The same surface serves gating QA for scientists and hard-negative mining for
  method developers.
- **Case-first multi-stain slide tray with synced serial sections:** pathology
  review is rarely one slide in isolation; it is an H&E plus a serial IHC panel
  from the same block. Switching between aligned stains at the same gland with
  one keystroke is essential for real sign-out review, tumour boards and trial
  scoring.

## 3. For scientists: spatial TME statistics, `AnnData` / `SpatialData` and batch recipes

Patina covers part of what scientists use QuPath, HALO and Vitessce for, then
stops where spatial biology papers begin:

- **Spatial microenvironment statistics** (started: distances, neighbours and
  bands are in [spatial.md](../../docs/spatial.md), the curves and the
  clustering are not;
  [#717](https://github.com/jim-bo/patina/issues/717)): distance-to-boundary
  and invasive-margin bands (such as immune cell density in 50 µm bins inside
  and outside a tumour border), nearest-neighbour and co-occurrence metrics
  (Ripley's K, G-cross), and cellular neighbourhood clustering, with the method
  recorded alongside the numbers.
- **Native `AnnData` (`.h5ad`) and `SpatialData` (`.zarr`) round-trip**
  ([explore.md](../../docs/explore.md#not-yet)): spatial-omics and multiplex
  scientists live in Scanpy, Squidpy and scimap. Shuttling CSVs loses `obsm`,
  `uns`, cluster hierarchies and gene matrices.
- **Cohort-level linked plots** ([explore.md](../../docs/explore.md#not-yet)):
  Explore plots currently cover one slide at a time. Plotting across a project
  so that clicking an outlier patient or slide jumps straight into that tissue
  connects cohort statistics back to morphology.
- **Composable, batch-runnable pipelines ("Run for project"):** building a
  multi-step chain on one slide (tissue QC → pixel classifier → cell detection
  → compartment measurement → gating → spatial metrics) and running it
  reproducibly across a whole cohort on a server or cluster. (Today pixel
  classifiers do not yet run on the server;
  [pixel-classifier.md](../../docs/pixel-classifier.md#scores).)

## 4. For method developers: active-learning error triage and evaluation workbench

Beyond running custom models (#1), method developers spend most of their time
evaluating models across cohorts and diagnosing failure modes:

- **Patient-level splits, held-out testing and model comparison by patient:**
  training and evaluating slide-level or patient-level models across a cohort
  requires keeping all slides from one patient in the same split, tracking
  held-out test sets without leakage, and comparing candidate models per
  patient and per site (not just per tile or per slide).
- **Active-learning error triage:** ranking slides and tiles by highest error,
  highest disagreement between two models, or worst calibration, inspecting
  them alongside site/scanner metadata (to spot hospital batch effects), and
  pushing corrected outlines straight into the next versioned training set
  ([training.md](../../docs/training.md#from-a-notebook)).

## 5. Two adoption blockers underneath all three

1. **Signed Windows and macOS installers (and desktop/web parity):** recent
   releases have no Windows build and macOS builds are unsigned
   ([README.md](../../README.md#install)), while several features still need
   the desktop app (single Xenium transcripts, gene plots and local Xenium
   runs; local files; and pixel classifiers — Xenium images, cell outlines and
   colouring cells by a gene already work in the browser and on a phone,
   [xenium.md](../../docs/xenium.md#in-the-browser-and-on-a-phone)). Most
   hospital pathologists and many industry scientists work on managed Windows
   machines where building from source is not an option.
2. **Specialist validation of one end-to-end workflow:** as
   [planning/README.md](../README.md#waiting-for-a-person) notes, no pathologist
   or radiologist has yet checked Patina's outputs. One specialist-verified,
   benchmarked workflow (such as H&E/IHC biomarker scoring or multiplex TME
   profiling compared against QuPath/HALO) builds more credibility than adding
   more unvalidated modalities.

## Suggested priority order

1. **Specialist validation** (runs alongside coding since it mainly depends on
   people's time) and **signed Windows/macOS installers**
   ([#284](https://github.com/jim-bo/patina/issues/284)).
2. **First-class prediction layers and external method runner**
   ([#761](https://github.com/jim-bo/patina/pull/761)), starting with
   prediction layers before out-of-process execution.
3. **Cell and patch contact-sheet gallery** (serves pathologists, scientists
   and method developers with one surface) and **case-first multi-stain
   workflow**.
4. **Spatial TME statistics, `AnnData`/`SpatialData` interop, cohort-level
   linked plots and patient-level model evaluation**.
