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
4. Pick what it learns from. **Colour and texture** needs nothing else.
   **DINOv2 small**, a pretrained image model, is slower and carries over
   far better to slides it was not taught on; download it once with
   **Analyze > Download models…** (88 MB). See [the scores](#scores).
5. Name it and click **Train**. It reports how many example pixels (or,
   with a model, patches) it learnt from, and its accuracy on examples held
   back from the same slides: the share it labels right.
   A low accuracy means the classes look alike at that resolution: draw more
   examples, or try another resolution.

Training again with the same name replaces the classifier; Undo brings the
earlier one back.

## Drafts and held-out slides

An agent can draft example areas for you: `objects.add` with `draft: true`
marks an area as a draft, drawn with a dashed outline. Classifiers do not
learn from a draft until a person approves it, with **Approve** in this
dialog or by saving the examples step of
[the teaching workflow](workflows.md#teach-a-tissue-classifier-he). An
agent can't approve. `classify.train` with `drafts: true` learns from
them anyway and marks the classifier *Learnt from drafts nobody has
approved*.

The held-back examples come from the same slides as the others, so their
accuracy flatters a classifier. To measure it honestly, keep some slides out:
give each the pair `Classifier use` = `held out` and draw what is there.
Training skips those slides, and then compares the new classifier's map
with your areas on them. The dialog and `classify.list` show the result
for each class as a Dice score: 1 is perfect agreement, 0 none. Keep whole
patients (better, whole hospitals) on one side or the other. If you pick
between many classifiers by their held-out score, that score starts to
flatter them too.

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

With a pretrained model, the slide is read in 224 x 224 pixel tiles and
each 14 x 14 pixel patch (28 µm at 2 µm per pixel) is described by the
384 numbers DINOv2 (Oquab et al. 2024) gives it in the light of its tile.
A logistic regression learns the classes from up to 400 patches per class
and slide, each class weighing the same, and its probabilities are
blended between patches. Only that small part is trained; the model's own
weights stay as Meta published them. A classifier keeps the model's name,
not its weights, and needs the model installed to run.

Classifiers are kept as JSON files in the settings folder, under
`pixel-classifiers/`. They are not tied to a project, so one trained on one
project can be applied to another.

## Scores

Measured on breast H&E, for research use. Both classifiers learned from the
same draft areas: an agent, not a pathologist, drew them on 16 slides of
TCGA-BRCA. They were scored against the outlines of the BCSS study
([Amgad et al. 2019](https://doi.org/10.1093/bioinformatics/btz083)) on 45
slides from six hospitals that gave no teaching slides. Each number is Dice
(1 is a perfect match) over all scored tissue, with a 95% interval from
resampling the slides.

| | Stain colour and texture | DINOv2 small, agent's drafts | DINOv2 small, experts' outlines |
| --- | --- | --- | --- |
| Tumor | 0.55 (0.47 to 0.61) | 0.78 (0.74 to 0.81) | 0.80 (0.76 to 0.83) |
| Stroma | 0.38 (0.30 to 0.46) | 0.76 (0.70 to 0.81) | 0.78 (0.73 to 0.83) |
| Immune cells | 0.34 (0.24 to 0.42) | 0.57 (0.52 to 0.62) | 0.61 (0.55 to 0.66) |
| Necrosis | 0.12 (0.06 to 0.20) | 0.47 (0.32 to 0.56) | 0.53 (0.37 to 0.67) |
| Pixel accuracy | 40% (35 to 46) | 72% (69 to 75) | 75% (71 to 78) |

The last column was taught on the experts' outlines of the same 16 slides,
which cover far more tissue than the drafts. It suggests what correcting the
drafts could add. Necrosis stays the weakest class: a little over half of
what the starter calls necrosis is something else.

The model and its settings were picked on other slides. The held-out slides
were scored twice: the first time their image files had been written with
wrong colours, and nothing about the classifiers changed in between. The 16
teaching slides were picked with the help of the experts' class shares,
mostly to have enough necrosis; the areas on them were drawn from the images
alone. Glass and tissue outside the four classes are not scored.

Not built yet: classifying only inside an annotation, ONNX tissue models,
and running classifiers on the server. A workflow step that runs a
classifier comes with the H&E tumour segmentation workflow.

## Commands

| Command | What it does |
| --- | --- |
| `classify.dialog` | Open the dialog; returns the open slide's classes and the classifiers kept (`close: true` closes it) |
| `classify.train` | Train `name` on `classes` at `um_per_px` (default 4, or 2 with a model) from `slides` (default the open slide); `model` learns from a pretrained model, `drafts` includes unapproved areas |
| `classify.score` | Score `classifier` on the project's held-out slides |
| `classify.approve-drafts` | Approve the drafted areas on `slides`; a person only |
| `classify.pixels` | Apply `classifier` to `slides` (or `all`); `min_area_um2` drops small parts |
| `classify.list` | The classifiers kept, with their classes, resolution, accuracy and held-out score |
| `classify.delete` | Delete a classifier; its annotations stay |
