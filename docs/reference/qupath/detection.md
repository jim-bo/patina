# QuPath: detection and cell segmentation

QuPath turns pixels into objects through a handful of commands: tissue
detection by thresholding, classic watershed cell detection, and deep-learning
segmentation through extensions (StarDist, InstanSeg, Cellpose from the
community). These produce the detections that everything in
[measurements.md](measurements.md) and [classifiers.md](classifiers.md) works
on. Patina's P4 covers this, with ONNX models instead of Java/DJL.

Sources: [Cell detection](https://qupath.readthedocs.io/en/stable/docs/tutorials/cell_detection.html),
[Detecting tissue](https://qupath.readthedocs.io/en/stable/docs/tutorials/thresholding.html),
[Separating stains](https://qupath.readthedocs.io/en/stable/docs/tutorials/separating_stains.html),
[StarDist](https://qupath.readthedocs.io/en/stable/docs/deep/stardist.html),
[InstanSeg](https://qupath.readthedocs.io/en/stable/docs/deep/instanseg.html),
[WSInfer](https://qupath.readthedocs.io/en/stable/docs/deep/wsinfer.html),
[Superpixels](https://qupath.readthedocs.io/en/stable/docs/tutorials/superpixels.html).

## Before detecting: image type and stains

### Image type

- **What it is:** Each image is tagged Brightfield (H&E), Brightfield
  (H-DAB), Brightfield (other), Fluorescence or Other. Commands use it to
  decide whether nuclei are dark-on-light or bright-on-dark and which stain
  channels exist.
- **How users use it:** QuPath asks (or guesses) when an image is opened; the
  Image tab shows and edits it.
- **Patina:** **MVP (P3/P4).** Store it as slide metadata in P3; use it in P4.

### Stain vectors and colour deconvolution

- **What it is:** Optical-density vectors for each stain (hematoxylin, eosin,
  DAB, residual) plus a background (white) value, used to split RGB into
  per-stain channels. "Estimate stain vectors" fits them from a
  representative region; values can be set per image or copied across a
  project by script.
- **How users use it:** Draw a small region with both stains and some
  background, run the estimate, check the scatter plot, accept.
- **Patina:** **MVP (P4).** Needed for H-DAB positivity, which is one of the
  most common QuPath uses (Ki67, ER, PR).

## Region detection

### Tissue detection with thresholders

- **What it is:** A "thresholder" is a simple pixel classifier: pick a
  resolution, a channel (or average of channels), optional smoothing and a
  threshold; areas above (or below) become annotations. Saved by name in the
  project and reusable.
- **How users use it:** Classify > Pixel classification > Create thresholder;
  watch the live overlay while adjusting; then "Create objects" with minimum
  object and hole sizes. Usually the first step, to outline tissue.
- **Patina:** **MVP (P4).** Cheap and needed before cell detection on whole
  slides. Live preview at the current zoom is the important UX detail.

### Tiles and superpixels

- **What it is:** Cover an area with square tiles, or with SLIC or
  difference-of-Gaussians superpixels, then add features, classify them and
  merge same-class tiles into annotations.
- **Patina:** **Later.** Largely replaced by pixel classifiers and deep
  learning; worth keeping square tiles because patch models need them
  (see WSInfer below).

## Cell detection

### Watershed cell detection

![Ki67 IHC with detected nuclei coloured blue (negative) and brown (positive) inside an annotation](../images/qupath/ki67_detecting_final_markup.jpg)

*Positive cell detection on Ki67. Source: [QuPath docs, Cell detection](https://qupath.readthedocs.io/en/stable/docs/tutorials/cell_detection.html), CC BY 4.0.*

- **What it is:** QuPath's built-in, general-purpose nucleus detector:
  choose a detection channel (for example hematoxylin OD, or DAPI), a
  resolution, background radius, smoothing (sigma), min/max nucleus area and
  an intensity threshold; nuclei are found by thresholding and watershed
  splitting, then expanded by a fixed distance to approximate the cell
  boundary. It measures every channel in nucleus, cytoplasm, membrane and
  cell compartments.
- **How users use it:** Select an annotation (or several, or none to run on
  all), open Analyze > Cell detection, tweak parameters, Run. Runs tiles in
  parallel. Results are children of the annotation.
- **Patina:** **MVP (P4).** A classic, explainable detector is worth having
  even with deep models: it needs no download and is predictable. Parameter
  names and defaults can mirror QuPath's so people can transfer settings.

### Positive cell detection

- **What it is:** Cell detection plus a "score compartment" (for example
  nucleus DAB OD mean) with one or three thresholds, giving Negative or
  1+/2+/3+ classes and summary measurements (positive %, H-score) on the
  parent annotation.
- **How users use it:** The standard Ki67 labelling index workflow in the
  tutorial above.
- **Patina:** **MVP (P4).**

### Deep-learning nucleus and cell segmentation

| Method | In QuPath | Patina |
| --- | --- | --- |
| StarDist | Extension; TensorFlow or OpenCV DNN; pretrained H&E and fluorescence nucleus models; cell expansion and measurements as for watershed. | **MVP (P4)** as an ONNX model (StarDist exports work with ONNX; the star-convex polygon post-processing must be ported to Rust). |
| InstanSeg | Extension from the QuPath team (2024+); PyTorch via DJL; channel-invariant, so one model works across brightfield and multiplex; downloads models into a managed folder. | **MVP (P4) or Later (M).** Strong candidate as the first model: one network for H&E and multiplex. Needs ONNX export to be confirmed. |
| Cellpose | Community extension (BIOP) that calls a Python Cellpose install. | **Later.** Python dependency; revisit with pyo3. |

![StarDist nuclei on a multiplex image coloured by a measurement map](../images/qupath/stardist_cells_luca.jpg)

*StarDist cells on the LuCa-7color image. Source: [QuPath docs, StarDist](https://qupath.readthedocs.io/en/stable/docs/deep/stardist.html), CC BY 4.0.*

How users use them: open the extension's dialog (or a script), choose a model
and device (CPU/GPU), tile size and padding, input channels, whether to
measure; run on selected annotations.

**Patina design note:** treat a segmentation model as a plug-in behind a
`Segmenter` trait: input tile and channels, output polygons with optional
probabilities. ONNX via `ort` covers StarDist and InstanSeg if export works;
the rest (tiling, overlap merge, expansion, measurement) is shared Rust code.

### Subcellular detection and fast cell counts

- **What it is:** Spot detection inside cells (experimental); a quick
  brightfield nucleus counter that does not produce full cell shapes.
- **Patina:** **Later** for spots (useful for FISH), **Skip** for fast counts.

## Patch classification (WSInfer)

- **What it is:** Runs a patch-level model (for example tumour vs normal, or
  tumour-infiltrating lymphocytes) over tiles of an annotation and assigns a
  class and probability to each tile. Models come from a public zoo.
- **How users use it:** Pick a model, select an annotation, Run; view tiles as
  a heat map. Two models can be overlaid (for example TILs within tumour).
- **Patina:** **Later** (after v0.1). Straightforward once tiles and ONNX
  exist; WSInfer models are TorchScript, so they would need converting.

## Manual counting

- **What it is:** The Points tool with one point set per class, optionally
  with a counting grid overlay; "Convert detections to points" turns automatic
  detections into editable points for correction.
- **Patina:** **MVP (P2)** for points per class; **MVP (P4)** for convert
  detections to points.
