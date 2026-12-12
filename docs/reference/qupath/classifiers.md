# QuPath: classifications and classifiers

QuPath has two kinds of classifier. **Object classifiers** assign a class to
existing objects (usually cells) from their measurements. **Pixel
classifiers** assign a class to every pixel, which can then be measured or
turned into annotations. Both are trained interactively by drawing
annotations, with a live preview, and saved by name in the project. This
"draw a few examples, see the result immediately" loop is the part to get
right.

Sources: [Classifications](https://qupath.readthedocs.io/en/stable/docs/concepts/classifications.html),
[Cell classification](https://qupath.readthedocs.io/en/stable/docs/tutorials/cell_classification.html),
[Pixel classification](https://qupath.readthedocs.io/en/stable/docs/tutorials/pixel_classification.html),
[Measuring areas](https://qupath.readthedocs.io/en/stable/docs/tutorials/measuring_areas.html),
[Multiplexed analysis](https://qupath.readthedocs.io/en/stable/docs/tutorials/multiplex_analysis.html).

## Classifications (classes)

### Class list

- **What it is:** A project-wide list of classes with colours (Tumor, Stroma,
  Immune cells, Necrosis, Other, Region\*, Ignore\*, Positive, Negative…),
  stored in the project's `classes.json`.
- **How users use it:** Annotations tab, right of the annotation list. Add,
  remove, rename, recolour; "Populate from image channels" creates one class
  per channel for multiplex; "Populate from existing objects".
- **Patina:** **MVP (P2).** Project-level in P3; per-image fallback before
  that.

### Derived (compound) classes

- **What it is:** A class can be a combination, written with colons, such as
  `Tumor: Positive` or `CD3: CD8` (double positive). Each part is a separate
  name; display colour comes from the combination.
- **How users use it:** Created by intensity classification or by applying
  several classifiers in sequence; filtering and counting use any part.
- **Patina:** **MVP (P4)**; essential for **Later (M)** multiplex
  phenotyping. Store classes as an ordered set of names, not a single string.

### Intensity classes

- **What it is:** Built-in Negative, 1+, 2+, 3+ (and Positive) classes that
  feed summary measures such as positive % and H-score.
- **Patina:** **MVP (P4).**

### Ignored classes

- **What it is:** Classes ending with `*` (for example `Ignore*`,
  `Region*`) are excluded from area measurements and some summaries. Used to
  mark background or whitespace during pixel classifier training.
- **Patina:** **MVP (P4).** Use an explicit "ignored" flag on the class instead
  of a naming convention.

## Object classifiers

### Single measurement classifier

- **What it is:** Threshold one measurement (for example `Nucleus: CD3 mean`)
  to set a class above and below. Optional filter by object type and class.
- **How users use it:** Classify > Object classification > Create single
  measurement classifier; pick channel and measurement; drag the threshold
  with live preview; save.
- **Patina:** **MVP (P4).** Simple, explainable, and the backbone of
  multiplex marker calling.

### Trained (machine-learning) object classifier

![Cells coloured by a measurement map next to the measurement map panel](../images/qupath/ki67_auto_map_raw.jpg)

*Measurement map used while designing a cell classifier. Source: [QuPath docs, Cell classification](https://qupath.readthedocs.io/en/stable/docs/tutorials/cell_classification.html), CC BY 4.0.*

- **What it is:** Random trees or a small neural network trained on cells that
  fall inside class-labelled annotations (or points). Choose which
  measurements are features, how to normalise them, and whether to train from
  several images. Live update shows classes on all cells as you add training
  regions.
- **How users use it:** Detect cells; optionally "Add smoothed features" so
  each cell knows its neighbourhood; draw small annotations over example
  tumour, stroma and immune cells and give them classes; open Train object
  classifier with live update on; add annotations where it is wrong; save.
- **Patina:** **MVP (P4).** Random forest in Rust (for example `smartcore` or
  `linfa`) is enough to start. Live update needs training to take well under a
  second for tens of thousands of cells.

### Composite classifiers

- **What it is:** Chain several saved classifiers so their classes combine
  (CD3 classifier, then CD8 classifier, gives `CD3: CD8`).
- **How users use it:** Classify > Create composite classifier, pick saved
  classifiers in order.
- **Patina:** **Later (M).** Core of multiplex phenotyping.

### Set cell intensity classifications

- **What it is:** Applies Negative/1+/2+/3+ thresholds on one measurement to
  existing cells, for H-scores.
- **Patina:** **MVP (P4).**

## Pixel classifiers

![Pixel classifier preview overlay in red and green on an H&E slide, with the training dialog](../images/qupath/pixel_os1_preview.jpg)

*Pixel classifier live preview. Source: [QuPath docs, Pixel classification](https://qupath.readthedocs.io/en/stable/docs/tutorials/pixel_classification.html), CC BY 4.0.*

### Thresholder

- **What it is:** A pixel classifier that thresholds one channel at one
  resolution. See [detection.md](detection.md#tissue-detection-with-thresholders).
- **Patina:** **MVP (P4).**

### Trained pixel classifier

- **What it is:** Per-pixel classification at a chosen resolution using
  handcrafted features at several scales: Gaussian, Laplacian of Gaussian,
  weighted deviation, gradient magnitude, structure tensor eigenvalues and
  coherence, Hessian determinant and eigenvalues, computed on chosen channels.
  Classifier types include random trees, an artificial neural network and
  k-nearest neighbour. Output is a class per pixel or a pseudo-probability per
  class (scaled to 0–255).
- **How users use it:** Draw a few annotations for each class (Ignore\* for
  background), open Train pixel classifier, choose resolution and features,
  watch the overlay update; add training where it is wrong; "Load training"
  from other images in the project; save. Then use it to:
  - **Measure** class areas inside annotations,
  - **Create objects** (annotations or detections) from class regions, with
    minimum size and hole filling,
  - **Classify detections** by the class under each centroid.
- **Patina:** **MVP (P4)** for a thresholder and a random-forest pixel
  classifier with a small feature set. A small ONNX segmentation model (for
  example tissue/tumour) could replace the handcrafted features in many cases,
  so the feature set can stay small.

### Training images and project-wide training

- **What it is:** "Create region annotations" places fixed-size boxes;
  "Create training image" stitches regions from many images into one
  synthetic image so a classifier sees variety; "Split project
  train/validation/test" partitions images.
- **Patina:** **Later.**

### Bioimage Model Zoo models as pixel classifiers

- **What it is:** An extension loads a Bioimage Model Zoo model and wraps it
  as a pixel classifier.
- **Patina:** **Later**, through the same ONNX path.

## Saving and reuse

All classifiers are saved as JSON under `classifiers/` in the project and
listed by name in Load dialogs; scripts apply them by name. Patina should do
the same: classifiers are project resources, serialisable, versioned, and
runnable from the command line and the future server (P5).
