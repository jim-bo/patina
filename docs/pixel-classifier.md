# Pixel classifier

A pixel classifier labels every pixel of a slide as one of a few tissue
classes, such as tumour, stroma and necrosis, and draws the result as
annotations. It learns the classes from a few areas you draw, in the way
QuPath's pixel classifier does. Brightfield (H&E and other RGB) slides
only.

![The pixel classifier after training](screenshots/pixel-classifier-dialog.png)

## Train one

1. Open a slide and draw a few areas of each class with the rectangle,
   polygon or brush tools. Give each its class (for example **Tumor** and
   **Stroma**). Cover the variety you expect: pale and dark tumour, loose
   and dense stroma.
2. **Analyze > Pixel classifier…** lists the classes it found on the
   slide, with how many areas of each. Untick any you don't want to learn.
3. Pick a resolution. 4 µm per pixel suits tissue classes; 2 µm sees finer
   texture but is slower; 8 or 16 µm is for coarse regions on large
   slides.
4. Name it and click **Train**. It reports how many example pixels it
   learnt from, and the share of held-back example pixels it labels right.
   A low share means the classes look alike at that resolution: draw more
   examples, or try another resolution.

Training again with the same name replaces the classifier.

## Apply it

**Apply to this slide** or **Apply to all slides** labels every pixel and
adds one annotation per class. They are named after the class and carry
`pixelClassifier` with the classifier's name. Running it again replaces its
own annotations and leaves yours alone. Glass is left out. Parts smaller
than 2,500 µm² (a 50 µm square) are dropped.

Each class's area in mm² is kept with the slide as pairs under the source
`classify`, for example `Tissue Tumor mm2`.

![Tumour and stroma from the classifier](screenshots/pixel-classifier-result.png)

The H&E tumour workflow runs a classifier as one of its steps, by name;
see [workflows.md](workflows.md#tissue-and-tumour-segmentation-he).

## How it works

Each pixel is described by 27 numbers. Colour deconvolution (Ruifrok and
Johnston 2001) gives the haematoxylin, eosin and total optical density.
Each is smoothed at 1, 2 and 4 pixels, and at each scale the smoothed
value, its gradient and a difference of Gaussians are taken. A random
forest (Breiman 2001) of 24 trees, at most 12 deep, learns the classes from
up to 4,000 example pixels per class, with one in five held back to
measure the accuracy. Training is deterministic, so the same examples give
the same classifier.

Classifiers are kept as JSON files in the settings folder, under
`pixel-classifiers/`. They are not tied to a project, so one trained on one
project can be applied to another.

Not built yet: classifying only inside an annotation, ONNX tissue models,
and running classifiers on the server. A workflow step that runs a
classifier comes with the H&E tumour segmentation workflow.

## Commands

| Command | What it does |
| --- | --- |
| `classify.dialog` | Open the dialog; returns the open slide's classes and the classifiers kept (`close: true` closes it) |
| `classify.train` | Train `name` on `classes` at `um_per_px` (default 4) from `slides` (default the open slide) |
| `classify.pixels` | Apply `classifier` to `slides` (or `all`); `min_area_um2` drops small parts |
| `classify.list` | The classifiers kept, with their classes, resolution and accuracy |
| `classify.delete` | Delete a classifier; its annotations stay |
