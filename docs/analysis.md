# Cell detection and measurements

Patina finds nuclei with [StarDist](https://github.com/stardist/stardist)
and grows a cell around each one, or finds whole cells with
[Cellpose-SAM](https://github.com/MouseLand/cellpose). On H&E,
[KongNet](https://github.com/Jiaqi-Lv/KongNet_Inference_Main) finds nuclei and
[suggests what type each one is](#the-types-kongnet-gives). Patina measures shape
and per-channel intensity, with the same measurement names QuPath uses. It
works on brightfield H&E and on fluorescence or multiplex images, runs in
the background with progress and cancel, and keeps the results with the
project. Everything is a registry command, so scripts and AI agents (MCP) can
do all of it. [How well each method works](evidence.md) sets these methods
side by side, with the cancers and tissues each was tested on.

## Models

| Model | For | Card name | Weights (from their authors) | Training data |
| --- | --- | --- | --- | --- |
| StarDist `2D_versatile_he` | H&E nuclei | `stardist-he` | BSD-3-Clause, 5.8 MB ([Zenodo 11127229](https://zenodo.org/records/11127229)) | MoNuSeg 2018 (CC BY-NC-SA 4.0) and TNBC |
| StarDist `2D_versatile_fluo` | DAPI / Hoechst nuclei | `stardist-fluo` | BSD-3-Clause, 5.8 MB ([Zenodo 6348085](https://zenodo.org/records/6348085)) | DSB 2018 subset (CC0) |
| Cellpose-SAM (`cpsam`) | Whole cells, brightfield or fluorescence | `cellpose-sam` | BSD-3-Clause, 1.2 GB ([Hugging Face mouseland/cellpose-sam](https://huggingface.co/mouseland/cellpose-sam)) | Cellpose-SAM training set; includes datasets under non-commercial licences (TissueNet, LIVECell CC BY-NC 4.0) |
| KongNet, trained on PanNuke | H&E nuclei and [their types](#the-types-kongnet-gives) | `kongnet-he` | CC BY-NC-SA 4.0, 2.1 GB ([Hugging Face TIACentre/KongNet_pretrained_weights](https://huggingface.co/TIACentre/KongNet_pretrained_weights)) | PanNuke (CC BY-NC-SA 4.0): about 190,000 nuclei in 19 tissues, mostly from TCGA |
| DINOv2 small | Tissue classes, through a [pixel classifier](pixel-classifier.md); it detects no cells | `dinov2-small` | Apache-2.0, 88 MB ([Hugging Face facebook/dinov2-small](https://huggingface.co/facebook/dinov2-small)) | LVD-142M: photographs Meta gathered from the web, not published; no pathology images |
| UNI2-h | Slides in numbers ([embedding](compute.md#pathology-encoders)); it detects no cells | `uni2-h` | CC BY-NC-ND 4.0, 2.7 GB, only for people the authors approve ([Hugging Face MahmoodLab/UNI2-h](https://huggingface.co/MahmoodLab/UNI2-h)) | Over 200 million H&E and IHC tiles, not published |
| CONCH v1.5 | The same, for slide-level models | `conch-v1.5` | CC BY-NC-ND 4.0, 1.2 GB, only for people the authors approve ([Hugging Face MahmoodLab/conchv1_5](https://huggingface.co/MahmoodLab/conchv1_5)) | 1.17 million histopathology images with captions, not published |

Patina hosts no model files: the weights are not in this repository, the
installers or any Patina release. The app downloads them from where their
authors publish them and builds the networks from those files on your
computer (below). Some training data carries non-commercial licences; check
that it suits your use. Patina records the model, its licence and its
SHA-256 with every run, so exports say which model made them.

**Nuclei by threshold** (`nuclei-threshold`) needs no model and is
always offered. On brightfield (H&E, H-DAB) it separates the haematoxylin
stain from the slide's other stain (eosin, or DAB for IHC) by colour
deconvolution and takes optical density above 0.2; on
fluorescence it reads the nuclear channel (one named DNA, DAPI, Hoechst or
nuclear, else the first, or `channel`) above Otsu's threshold for the
region (or `threshold`). Each connected part of 10 to 400 µm², by the area
in the table, is a nucleus, and cells grow 5 µm around them, at 0.5 µm per pixel. Touching
nuclei are not split, so dense clumps count as one; use StarDist when that
matters. The H&E tumour and ImmunoProfile workflows use it when StarDist
is not installed.

### Slides these methods do badly on

The window, and an agent's answer, say so before a run, and the run's record
keeps it (`cautions`):

- **Coarse pixels.** StarDist needs 1 µm per pixel or finer, Nuclei by
  threshold 0.6, and KongNet 0.5, the coarsest [it was tried at](#the-types-kongnet-gives).
- **Immunostains.** The H&E model was trained on H&E only. On Ki-67 it
  outlines most nuclei, brown and blue, but not all, and nobody has measured
  how that changes a percentage of positive cells. Nuclei by threshold misses
  many strongly brown nuclei. KongNet doesn't run on immunostains.

One more is said after a run, beside the count:

- **Clumps.** Nuclei by threshold leaves out a stained area larger than the
  largest nucleus allowed. When that is over a third of the stained area,
  nuclei are probably missing from the count. On 38 small public images with marked
  nuclei ([PanNuke and NuCLS](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/README.md)),
  19 were over a third: it counted 205 nuclei there and people had marked 796. On
  the other 19 it counted 417 and people had marked 471. Nuclei missed for
  another reason, such as pale stain.

Nothing is said for Cellpose-SAM, which was not measured on coarse pixels or immunostains, or when the slide's
pixel size or stain isn't known.

The limits come from small tests in December 2026. For StarDist, six
melanoma images with nuclei marked by hand
([PUMA](https://zenodo.org/records/15050523)) were made coarser. Their nuclei
are large, so expect more to be missed among small ones, such as lymphocytes:

| StarDist H&E | 0.23 µm | 0.46 µm | 0.69 µm | 0.92 µm | 1.4 µm |
| --- | --- | --- | --- | --- | --- |
| Marked nuclei that were found | 90% | 91% | 90% | 90% | 86% |
| Outlines that were a marked nucleus | 92% | 91% | 91% | 90% | 88% |

For Nuclei by threshold, public slides of the CGCI collections (400 × 400 µm
fields, scanned at 0.25 µm per pixel) were made coarser. This compares counts
with the count on fine pixels; nobody marked those nuclei by hand.

| Nuclei found, two H&E fields | 0.25 µm | 0.5 µm | 0.75 µm | 1 µm | 1.5 µm | 2 µm |
| --- | --- | --- | --- | --- | --- | --- |
| Nuclei by threshold | 424, 386 | 440, 395 | 229, 263 | 132, 187 | 54, 112 | 25, 76 |

On immunostains, Nuclei by threshold separates haematoxylin from DAB, not from
eosin. That changes little for a nuclear marker and finds more nuclei in one of
two fields of a marker that also stains cytoplasm:

| Nuclei by threshold, 0.25 µm | Ki-67 | Ki-67 | p16 | p16 |
| --- | --- | --- | --- | --- |
| Separated as H&E | 938 | 600 | 648 | 269 |
| Separated as haematoxylin and DAB | 961 | 601 | 771 | 266 |

In all four fields many strongly brown nuclei have no outline either way, so a
percentage of positive cells from it is not reliable.

### How the methods compare on H&E

On 18 cancers, Patina finds nuclei about as well as the original programs, or better: [the benchmark in one page](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/README.md).
We can't say which method is best: they are close, and may have learned from some of the patients.

- **Don't use Nuclei by threshold on H&E.** It misses most nuclei, and nearly all
  where the background is stained too ([issue 924](https://github.com/jim-bo/patina/issues/924)).
- **KongNet only outlines nuclei that it puts in one of its five types**, so it misses others.
- **StarDist is the fastest of the three networks:** about 7 seconds for 0.05 mm² on four
  processor cores, against 13 for KongNet and 55 for Cellpose-SAM.
- **Check counts by hand** on some fields of your own slides. A density needs an
  [area too](reference/clinical.md#cells-on-slides).

### How many nuclei StarDist finds on H&E

StarDist's H&E model learned from slides scanned at 40×, so Patina gives it
0.25 µm per pixel, and enlarges a slide scanned at 20×. It keeps nuclei with a
probability of 0.5 or more. Until December 2026 it used 0.5 µm and the model's
published threshold of 0.69, and missed more than half of the nuclei
([issue 828](https://github.com/jim-bo/patina/issues/828)). Compared with
nuclei marked by hand, none of them in the model's training images, a match
being an overlap (intersection over union) of at least 0.5:

| Images | Settings | Count, of those marked | Marked nuclei found | Outlines that were a marked nucleus |
| --- | --- | --- | --- | --- |
| Melanoma, 20 images, 10,459 nuclei ([PUMA](https://zenodo.org/records/15050523)) | before | 43% | 41% | 97% |
| | now | 98% | 89% | 91% |
| 23 human organs, 48 images, 2,241 nuclei ([NuInsSeg](https://zenodo.org/records/10518968)) | before | 44% | 37% | 84% |
| | now | 73% | 49% | 67% |

- **Look at the outlines.** Results differ a lot between tissues and scanners.
  NuInsSeg has thicker and less sharp sections, and half of its nuclei were
  not matched. Its pixel size isn't stated; 0.25 µm was assumed.
- **The threshold was chosen on 10 of the melanoma images.** On the other
  10 the result was the same to within 1 percentage point.
- **Runs take about four times as long as before**, because there are four
  times as many tiles. The times further down for StarDist on H&E were
  measured before. To go back, set the pixel size to 0.5 µm and the
  probability threshold to 0.69 in the desktop window, or in a command's
  `params` (`pixel_size_um`, `prob_threshold`).
- **Don't compare counts across the change.** Each run's record has the two
  settings it used.
- **Models that were already downloaded** use the new settings too, unless
  their card was edited.

### Installing the models

**Analyze > Download models…** lists the models with their size and
licences, downloads the ones you tick into the data folder, checks each
file's size and SHA-256 against Patina's built-in catalogue
(`crates/patina-analysis/src/catalogue.json`), writes each model's card
beside its weights, and makes them available right away. Nothing is
installed if a check fails. Agents and scripts use
`analysis.list-models`, `analysis.download-models` and
`analysis.download-status`; `cargo run --release -p patina-analysis
--example fetch_models -- DIR [NAME...]` does the same from a terminal.

The catalogue pins each file: StarDist's `stardist_weights.h5` from its
Zenodo record (as the BioImage Model Zoo publishes it), and Cellpose-SAM's
`cpsam` at a fixed Hugging Face commit. For a machine with no internet, or
a mirror inside a hospital network, put the files under the catalogue's
names (`stardist-he.h5`, `stardist-fluo.h5`, `cellpose-sam.pt`,
`kongnet-he.pth`, `dinov2-small.safetensors`, `uni2-h.bin`, `conch-v1.5.bin`) in a folder
or at a URL and set `PATINA_MODELS_URL` to it (or pass `source` to the
commands); they are checked against the catalogue just the same. A source
with its own `models.json` offers its own models. Downloads use the
system's trusted certificates and the usual `HTTPS_PROXY` settings. CI never
downloads models.

### Where models and data live

The **data folder** is where Patina keeps what it downloads; models go in
its `models` folder. It is, in order:

1. `PATINA_DATA_DIR`, if set (handy for shared or managed machines),
2. the folder chosen in Download models > Change…, or with
   `settings.data-folder {"path": ...}`, saved in `settings.json` in the
   settings folder,
3. the default: `~/Library/Application Support/Patina` on macOS,
   `%LOCALAPPDATA%\Patina` on Windows, `$XDG_DATA_HOME/patina` (or
   `~/.local/share/patina`) on Linux.

Patina also finds model cards (`*.json` next to their weights) in folders
given with `patina --models DIR` and in `PATINA_MODELS` (a path list), before
the data folder. Analyze > Detect cells offers the download while no model
is installed.

### Inference

Patina builds each network from its weights file as published, with
[candle](https://github.com/huggingface/candle), a pure-Rust ML library, so
nothing is converted beforehand and there is no runtime to install:

- **StarDist**: the U-Net of the `stardist` package, read from the Keras
  HDF5 file by a pure-Rust HDF5 reader. Its outputs match the TensorFlow
  model's to 2e-4. About 0.6 s per 512 × 512 tile on 4 cloud cores.
- **Cellpose-SAM**: Segment Anything's ViT-L image encoder with Cellpose's
  8-pixel patches and readout, read from the PyTorch file. Its outputs match
  PyTorch's to 4e-5 per tile. It is large (300 million parameters): about
  5 s per 256 × 256 tile on 4 cloud cores (PyTorch takes about 1 s there),
  so a 1 × 1 mm region of 12 µm cells (about 40 tiles) takes a few minutes. In the
  benchmark of December 2026 it took longer, about 17 minutes for each mm².
  On macOS, candle uses Apple's Accelerate framework.
- **KongNet**: an EfficientNetV2-L encoder with six decoders, read from the
  PyTorch file. Its outputs match PyTorch's to 4e-5. On a processor its
  convolutions run in Patina's own code, because candle's took several times as
  long: about 0.8 s per 256 × 256 tile on 4 cloud cores (PyTorch takes 0.33 s
  there), or 5 minutes for each mm² of tissue.

Any ONNX model with a card (`"format": "onnx"`) runs through
[tract](https://github.com/sonos/tract), on the CPU.

### On a GPU

StarDist, Cellpose-SAM, KongNet and the DINOv2 embedding (networks candle runs) can run on a GPU in a
build that has one compiled in:

```sh
cargo build --release -p patina-server --features cuda    # NVIDIA, needs the CUDA toolkit
cargo build --release -p patina-server --features metal   # Apple GPUs
```

Then choose the device with `PATINA_DEVICE=cuda` (or `cuda:1`, `metal`), or
a worker's `--device cuda`. A worker opens the device when it starts and
stops at once if it cannot, rather than fail every job; it tells the server
its device, which the worker list (`GET /api/v1/workers`) and each run's
record (`"device"`) show. Without a GPU build, asking for `cuda` says how to
make one. ONNX models stay on the CPU.

On a computer without a GPU, tell the CUDA build which kind to build for:
`CUDA_COMPUTE_CAP=80` is the A100, and newer GPUs run it too.

Patina's automated checks have no GPU. It was tried on 25 December
2026, on an NVIDIA L4 (driver 580) with a public H&E slide, against a
processor with 8 cores:

(StarDist's time is from before it read H&E at 0.25 µm per pixel. Now it takes about
2 minutes for each mm² on 4 cores.)

| Step | Same result? | GPU | Processor |
|---|---|---|---|
| StarDist, a 1 mm square | yes, all 4,764 cells | 1.5 s | 18 s |
| DINOv2 small embedding, 132 tiles | yes, to 0.00003 | 0.6 s | 16 s |
| Cellpose-SAM, a 250 µm square | yes, all 251 cells | 3.7 s | 88 s |
| KongNet, a 500 µm square (29 December) | the same number of cells, 953; on four other images, the same 1,675 cells and types | 9.6 s | 69 s |

At first Cellpose-SAM found 1 cell there instead of 251, without an error: its
work reached the GPU from many threads at once
([issue 544](https://github.com/jim-bo/patina/issues/544)). Now one network at
a time uses the GPU.

On a Mac with an M4 Pro, the results on its GPU were the same too (28 December
2026), but finding cells took longer than on its processor: 5.1 s against 3.5 s with
StarDist, 14.6 s against 10.2 s with Cellpose-SAM, 64 s against 23 s with KongNet. So a
Metal build isn't worth making for these yet.

[Which processors and graphics cards each method runs on](where-methods-run.md)
keeps track of this for all methods.

`scripts/gcp-gpu-test.mjs` makes this comparison on a rented GPU. It costs
money (at most about $1).

## Running it

1. Open a slide and draw (or select) an area annotation.
2. **Analyze > Detect cells…** Choose the model. For StarDist (H&E for
   brightfield, fluorescence for multichannel; the nuclear channel defaults
   to DAPI or Hoechst by name) set the pixel size to run at, the
   probability threshold and how far to grow cells. For Cellpose-SAM set the
   typical cell diameter, the cytoplasm (or membrane) and nuclear channels
   on fluorescence slides, and the cell probability and flow thresholds.
   For KongNet set the probability threshold and how far to grow cells.
   Tick **Whole slide** to skip the annotation.
3. **Detect cells.** A note at the bottom left shows progress with a Cancel button; you can keep
   panning. Cancelling leaves the detections as they were.

Running the same model again over the same region replaces the detections inside it. If some of them had a class, a message says how many, and its **Undo** brings them back: the new ones have no class until you classify them. When another model
replaces them, the cells from before are [kept as a set](#several-sets-of-cells-on-a-slide).
**Clear cells** above the measurement table takes every cell off the slide.
Undo takes back finding, measuring and clearing cells, with their classes and
measurements, until the slide closes; it keeps the last three times. Cells
that someone else saved while a run went on a server stay when you undo it. If
they changed the cells after the run, Patina says that it can't be undone.
Detections are kept apart from annotations, as QuPath does, so drawing a
million of them stays fast: outlines when
fewer than 10,000 are on screen, otherwise a smooth density map (shaded by
how many cells lie in each place, in their class colour). **D** shows
or hides them, **G** fills them by class, and **View > Measurement table**
opens the table.

The card on the left shows what is on the slide, each with its
count and an eye to show or hide it: annotations, detections, and, under
detections, each catalog layer they came from (such as Orion CRC's cell
table). **Classes** lists the classes in use on the slide first, with how
many annotations and detections have each and an eye to hide that class
(unclassified objects get a row of their own), then the rest of the
drawing classes.

### How the pipeline works

StarDist:

- The region is read at the model's pixel size (0.25 µm for H&E, 0.5 µm by
  default for fluorescence) in 512-pixel tiles with 64 pixels of overlap.
  A tile starts and ends with the slide, as StarDist shows its network an image;
  only what is missing to the network's next size is mirrored.
- Intensities are normalised once for the whole region (1st to 99.8th
  percentile over all channels, as StarDist's `normalize`) from a
  downsampled read, so tiles agree.
- Each tile's probability and distance maps give star-convex polygons;
  non-maximum suppression (overlap > 0.3 of the smaller polygon) removes
  duplicates. A tile keeps only objects whose centre is in its own core, and
  a final pass over the whole region removes seam duplicates.
- Cells grow from each nucleus along its rays by the expansion distance
  (5 µm by default, QuPath's default) and are clipped halfway between
  neighbouring nuclei, so cells never overlap.
- Brightfield images are separated into two stains before measuring, with
  QuPath's default stain vectors: haematoxylin and eosin, or haematoxylin and
  DAB for IHC. The slide's **Stain** value decides (`H&E`, `IHC: Ki-67`). When
  it has none, the window asks. A command can say `stain`; if it doesn't, H&E is
  assumed and the answer and the run's record say so (`stain_assumed`). Other
  stains, such as PAS, are not separated: choose the nearer of the two and don't
  use the numbers of the second.

Cellpose-SAM, following `CellposeModel.eval` in Cellpose 4 step by step:

- The region is read where a typical cell (the diameter you give, 12 µm by
  default) is 30 pixels across, as Cellpose rescales images, in blocks of
  1,024 pixels with 64 pixels of context (cut at the slide's edges, where
  the network sees zero padding as in Cellpose). A block keeps the cells
  whose centre is in its core, so cells on a seam are found once.
- Brightfield slides go in as R, G and B; fluorescence as the cytoplasm (or
  membrane) channel and, optionally, the nuclear channel. Each is
  normalised to its 1st and 99th percentile over the region.
- Each block is padded and cut into overlapping 256-pixel tiles whose
  outputs (Y flow, X flow, cell probability) are averaged with tapered
  weights.
- Pixels above the cell probability threshold follow the flows for 200
  steps; masks grow from where they converge, masks whose flows disagree
  with the network's (flow error above the threshold) are dropped, holes
  are filled and masks under 15 pixels dropped. This port gives masks
  identical to Python's for the same network output.
- Each mask becomes an outline along its pixel edges. Cells are whole-cell
  detections (no separate nucleus).

KongNet, following [TIAToolbox](https://github.com/TissueImageAnalytics/tiatoolbox), which has the authors' own version, step by step:

- The region is read at 0.25 µm per pixel (about 40x) in 704-pixel tiles with 48 pixels of
  overlap. Colours go in as they are: nothing is normalised.
- Each tile is cut into overlapping 256-pixel tiles whose outputs are averaged with
  tapered weights. For all nuclei and for each type, the network says how
  likely each pixel is to be inside a nucleus, on its edge, or at its centre.
- Centres at or above the probability threshold (0.5, the authors' value) become nuclei,
  and each grows until it reaches an edge or the next one. A nucleus gets the type with the highest
  probability inside it.
- At the edge of a slide the tile is cut, not padded or mirrored.
- Cells grow from each nucleus as they do with StarDist.

### Measurements

For each object, named as QuPath names them:

- `Detection probability`
- `Nucleus: Area µm^2`, `Perimeter µm`, `Circularity`, `Max caliper µm`,
  `Min caliper µm`, `Solidity`, and the same for `Cell:`
- `Nucleus/Cell area ratio`
- per channel (`Hematoxylin OD` and `Eosin OD` for H&E, `Hematoxylin OD` and
  `DAB OD` for IHC):
  `Nucleus: <channel> mean`, `std`, `min`, `max`; `Cytoplasm: <channel>
  mean`, `std`; `Cell: <channel> mean`, `std`, `min`, `max`

KongNet's cells also carry the probability of each type:
`Probability: Neoplastic`, `Probability: Inflammatory` and so on.

Cellpose-SAM cells carry `Cell probability` (the mean over the cell), the
shape measurements without a prefix (`Area µm^2`, ...) and `<channel> mean`,
`std`, `min`, `max` over the cell.

Without a pixel size on the slide, lengths and areas are in pixels (`px`,
`px^2`).

## Several sets of cells on a slide

A slide has one **current** set of cells: the one you measure, classify, gate, explore and export. Beside it you can keep
others, for example what another model found. They are under **Sets of cells** in the **Cells** card, in the Mac app
and the browser, and are saved with the slide.

- **Kept for you.** When a run by another model replaces cells that no kept set has, all the cells from before the run are kept
  first, with their classes and measurements. That also happens on a server, on a cluster and in a workflow.
- **Keep a copy** keeps the current cells as they are now, for example before you classify them another way.
- **The eye** draws a kept set over the slide in its own colour, together with the current cells: nuclei in a strong line, the cells
  grown around them in a faint one.
- **Switch to this** makes a kept set the current one. The cells that were current are kept as a set in its place.
- **Compare with current** counts the cells that are in both sets and those in only one. Two outlines are counted as the same cell when their centres
  are at most 3 µm apart (12 pixels on a slide without a pixel size), and each cell is paired once. Only the area searched for both
  sets counts, when that is recorded. It also gives Cohen's kappa for the classes of the shared cells. It says nothing about how well
  the outlines fit, and **neither set is the truth**. A clump that one
  model outlines as one nucleus and another as three counts as cells found by only one. Two buttons show where the sets differ: one
  selects the cells only in the current set, the other draws just those only in the kept set.
- **Rename** and **Remove** do what they say.
- **Found by more than one** appears when the current set holds cells of several models, for example after a run on part of the
  area. It says how many each found.

Undo takes back each of these. For a run on this computer, Undo also takes back the set that was kept for it. For a run on a server
or a cluster it brings the cells back and leaves the kept set, which you can remove.

Cells from an imported file have no record of where they were looked for. Comparing with them uses all cells of both sets, and the
card says so. So a set that covers the whole slide has many cells that one of a small region can't have.

A dashed line on the slide is the edge of where cells were looked for. Past it
none are shown because nobody looked. There is no line when all of the slide was
searched, or when some cells don't say where they were looked for: cells from a
file or a dataset, or from an outline deleted since.

## Classifying and exporting

- **Classify by one measurement** (`detections.classify`): at or above a
  threshold is one class (default Positive), below is another (Negative),
  as QuPath's single measurement classifier. In the browser the threshold is
  empty until you set it, and the mean is given only as a guide to the range:
  it is no cut-off. There the classes are called High and Low until you name
  them, unless the measurement is of a stain. The panel of a selected outline
  says under its shares which measurement and threshold they were made from.
  The layer's details, and **How the
  cells were found** in the browser, name each measurement and cut-off that
  still decides some cells' classes, with how many cells it put in each class,
  who ran it and when. A cell with no value for a measurement keeps the class it
  had, so more than one can be listed. If cells had a class from elsewhere (a
  model, a file or another measurement), a message says how many had theirs
  replaced, and its **Undo** brings the classes back. Another threshold for the
  same measurement replaces nothing but its own classes, and says nothing.
- **Export CSV** (`detections.export-csv`): one row per object, with
  QuPath's leading columns (Image, Object ID, Object type, Classification,
  Parent, Centroid X/Y µm) and every measurement.
- **Export GeoJSON** (`detections.export-geojson`): QuPath-compatible
  features, `objectType` `cell` with `nucleusGeometry`, and measurements
  under `properties.measurements`. QuPath imports it with
  File > Import objects. `detections.import-geojson` reads it back, and
  also reads detections and cells exported from QuPath.

## The types KongNet gives

KongNet puts each nucleus in one of the five classes of
[PanNuke](https://arxiv.org/abs/2003.10778), the data it learned from. Patina
keeps the names as published:

| Class | What the makers of PanNuke put in it |
| --- | --- |
| Neoplastic | Cells of any tumour, benign or malignant: carcinoma, sarcoma, melanoma, lymphoma |
| Epithelial | Epithelial cells outside a tumour. Dysplasia was put here, not under Neoplastic |
| Inflammatory | Lymphocytes, plasma cells, neutrophils, macrophages |
| Connective | Cells of soft tissue, such as fibroblasts and endothelial cells |
| Dead | Dead cells, of a tumour or not |

**A type is the model's guess, and nobody has checked it.** It is not a
diagnosis: "Neoplastic" doesn't say malignant, and a slide with no
Neoplastic cells is not shown to be free of tumour. The layer's
details and every run's record say so.

How often is it right? We ran it on nuclei that people had labelled (December 2026;
one is found when its centre is within 3 µm of the label's):

| | PanNuke, images it didn't learn from | Melanoma from another laboratory |
| --- | --- | --- |
| Images, labelled nuclei | 2,722, 66,654 | 205, 97,193 |
| Labelled nuclei it found | 78% | 79% |
| Found nuclei that are labelled | 89% | 96% |
| **Right type, of the nuclei found** | **87%** | **69%** |
| F1 score, Neoplastic | 0.77 | 0.65 |
| F1 score, Inflammatory | 0.70 | 0.68 |
| F1 score, Connective | 0.63 | 0.30 |
| F1 score, Epithelial | 0.79 | 0.14 |
| F1 score, Dead | 0.38 | 0.07 |

The first column is fold 3 of PanNuke. KongNet learned from images of the same fields, so its scores
there are likely too high. The second is [PUMA](https://doi.org/10.5281/zenodo.15050523), whose ten types we read as these five:
tumour as Neoplastic, histiocytes as Inflammatory, endothelium as
Connective. An F1 score of 1 is perfect, and 0 is never right.

What that means:

- **It depends on the image.** Among the 195 melanoma images with at least 50 tumour
  nuclei found, it called over 90% of them Neoplastic in 79 images and under half
  in 61. One slide that goes well says little about the next.
- **It can call whole tumour glands Connective.** On a TCGA slide of a bile duct tumour it
  did so with many glands whose nuclei were dark and narrow, so its share of tumour cells
  was far too low. The authors' own network, run in PyTorch on the same tissue, does the same.
- **Ordinary pancreas** came out as 38% Inflammatory, on a public slide (0.5 µm per pixel) without tumour. Most of those cells
  looked like acinar cells (seen by an AI reviewer, not by a pathologist).
- **Dead cells are mostly missed**, so don't use their number.
- **Normal epidermis was called Neoplastic** more often (49%) than Epithelial (22%) in
  the melanoma images. Next to a tumour, check the epithelium yourself.
- **Histiocytes** went to Connective as often as to Inflammatory.
- **Finding nuclei** holds up better than naming them. On the 205 melanoma images KongNet found
  79% of the labelled nuclei. Scored the same way on 50 of them, drawn at random, StarDist found 87%
  with [its settings since December 2026](#how-many-nuclei-stardist-finds-on-he), and 91% of what it
  outlined was labelled. With its earlier settings it found 39% on all 205.

To see whether it can be trusted on your slides:

1. Run it on a few small areas with different tissue, before the whole slide.
2. Fill the cells by class (**G**) and compare them with what you see.
3. Look first at tumour cells called Connective, Inflammatory or Epithelial, and at normal
   epithelium called Neoplastic.
4. Look at the `Probability:` columns in the measurement table. Two types with
   nearly the same number are a coin toss, but a high number can be wrong too. The five
   don't add up to 1, because the model scores each type by itself.

Patina can't change the type of a single cell yet. You can clear the cells, find them again
over a smaller area, or replace all types with a cut-off of your own
([Classify by one measurement](#classifying-and-exporting)).

Slides scanned at 0.5 µm per pixel (about 20x) work too: Patina enlarges them. On 119 PanNuke
images made that coarse, it found 71% of the nuclei instead of 78%, with the right type for 87% instead
of 88%.

## Commands (and MCP tools)

| Command | What it does |
| --- | --- |
| `analysis.detectors` | The detectors this build has, whether each can run, its parameters, and the model folders |
| `analysis.detect` | Start detection on an `annotation` (default: the selected one), a `rect` `[x, y, w, h]` or the `whole_slide`, with a `detector` id and `params`; `on` is `local` or `server` (see below) |
| `analysis.list-models`, `analysis.download-models`, `analysis.download-status`, `settings.data-folder` | Models on offer, downloading them in the background, and the data folder they go in |
| `analysis.status`, `analysis.cancel` | Progress of the running detection (or the outcome of the last one); stop it |
| `detections.summary` | Count, classes, runs, and mean, std, min, max of every measurement |
| `detections.table` | Rows of the measurement table (`offset`, `limit` up to 1000, `columns`) |
| `detections.select` | Select a row, optionally centring the view on it |
| `detections.classify` | Single-measurement classifier |
| `detections.export-csv`, `detections.export-geojson`, `detections.import-geojson`, `detections.clear` | Files and clearing |
| `cellsets.list`, `cellsets.keep`, `cellsets.add`, `cellsets.use`, `cellsets.set`, `cellsets.rename`, `cellsets.remove`, `cellsets.compare` | The sets of cells kept beside the current ones: list, keep a copy, add from GeoJSON, switch, show or hide, rename, remove and compare |
| `view.detections`, `view.fill-detections`, `view.measurements` | Overlay, fill and table |

An agent starts a run with `analysis_detect`, then calls `wait` (which
returns when the run and every visible tile have finished) or polls
`analysis_status`.

## On a cluster

The desktop app can run detection as a Slurm job on a cluster you sign in to
over SSH: choose it under **Run on** in the dialog. See
[Your cluster over SSH](clusters.md).

## On a Patina server

A slide in a server project can be analysed by the server itself: the
browser version has no detectors of its own and always does this, and the
desktop app offers it as a **Run on** choice (this computer, or the server by name) in the cell
detection and measure dialogs. The server reads the slide file directly,
runs the same Rust StarDist and Cellpose-SAM code as the desktop, and
stores the result with the slide, merged as a local run merges it (objects
inside the region replaced; measurements put on the cells they were taken
for; gating re-applied). The viewer reloads the slide's detections when the
job ends; nothing has to stay connected meanwhile.

- **Models.** The server hosts none and the project hosts none: an
  administrator downloads them from where their authors publish them, with
  the same pinned SHA-256 checksums
  (`patina-server --data DIR models download [NAME...]`, or the
  `download_models` tool / `POST /api/v1/analysis/models/download`). They go
  in `DIR/models` (`--models` to change it; `PATINA_MODELS` folders are
  searched too). `patina serve` uses the desktop app's model folder, so
  nothing is downloaded twice.
- **Jobs.** Each run is a background job with progress and cancel. Jobs run
  one at a time by default (`--analysis-workers N`), since each already
  uses every core; others wait in a queue. Jobs are kept in memory, so a
  restart forgets them; the audit log keeps who ran what.
- **Permissions.** Starting a job needs the right to annotate the project,
  the same as storing detections, and the check is repeated when results
  are written. Every start, finish, failure and cancel is in the audit log.
  A server open to the public can [limit it](server.md#a-server-open-to-the-public)
  to areas of some size and so many runs a day.
- **Agents.** In the viewer, `analysis.detect` and `multiplex.measure` take
  `on: "server"` (`analysis.detect` picks the server by itself when this
  computer lacks the model); `analysis.detectors` lists the server's as
  `server_detectors`; `analysis.status`, `analysis.cancel` and `wait` follow
  the job. Without a viewer, remote MCP has `list_detectors`, `list_models`,
  `download_models`, `detect_cells`, `measure_cells`, `start_run`, `job_status`,
  `list_jobs`, `cancel_job` and `detections_summary` ([web.md](web.md)).

## Does it match StarDist in Python?

The Phase 4 gate asks that the model's output matches the same model run in
Python. `scripts/compare-stardist.py` runs `stardist`'s
`predict_instances` and Patina's `detect_image` example on the same image
and matches nuclei at IoU ≥ 0.5. On the test images shipped with each
model's bioimage.io package (December 2026, with the network built from the Keras weights):

| Model | Objects (Python / Patina) | Away from the edges: F1, mean IoU | Identical polygons |
| --- | --- | --- | --- |
| H&E, probability threshold 0.5 | 254 / 254 | 1.000, 1.000 | 254 |
| Fluorescence | 65 / 65 | 1.000, 1.000 | 65 |

Every nucleus matches, those cut by the edge of the image too. Until December
2026 Patina mirrored the image at the edge, and missed nuclei there that StarDist
finds ([issue 996](https://github.com/jim-bo/patina/issues/996)).

On images that people marked, Patina's F1 at StarDist's own settings is now this
close to the original program's (StarDist 0.9.2):

| Images | Rule | Original | Patina before | Patina now |
| --- | --- | --- | --- | --- |
| PanNuke, 380 images | outline | 0.709 | 0.677 | 0.709 |
| PUMA, 100 images | outline | 0.860 | 0.846 | 0.860 |
| NuInsSeg, 115 images | outline | 0.513 | 0.490 | 0.513 |
| CellBinDB, 99 images | outline | 0.728 | 0.702 | 0.728 |
| NuCLS, 356 images | centre | 0.784 | 0.810 | 0.789 |

"Outline" counts a nucleus as found when the outlines overlap by at least half,
"centre" when the centres are within 3 µm. On NuCLS the older version scored
higher because it left out nuclei at the edge that people hadn't marked. The
[benchmark](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/README.md)'s own tables are
from before the change and haven't been made again.

```sh
python3 scripts/compare-stardist.py --models ~/patina-models --model stardist-he
python3 scripts/compare-stardist.py --models ~/patina-models --model stardist-fluo
```

`scripts/compare-cellpose.py` does the same for Cellpose-SAM against
`CellposeModel.eval` (Cellpose 4.2, float32) with the same weights file. On
the Cellpose gallery image `img02.png` (467 × 349, cells about 30 px across;
December 2026):

| Input | Cells (Python / Patina) | F1 | Mean IoU of matched cells |
| --- | --- | --- | --- |
| RGB (brightfield path) | 100 / 100 | 1.000 | 0.9998 |
| Cytoplasm G, nuclear B | 103 / 103 | 1.000 | 1.000 |

Given the same network output, Patina's mask step (flow following, seeds,
flow error check, hole filling) gives label images identical to Python's,
pixel for pixel. The network itself agrees with PyTorch to 4 × 10⁻⁵ per
tile. Regions wider than 1,024 analysis pixels are cut into blocks, which
Python does not do, so cells near block seams can differ slightly there.

```sh
pip install "cellpose>=4,<5" pillow
python3 scripts/compare-cellpose.py --models ~/patina-models --rgb
python3 scripts/compare-cellpose.py --models ~/patina-models --channel G --nuclear B
```

### Does KongNet match the original?

On one tile, yes. On eight tiles its network's outputs are within 4 × 10⁻⁵ of PyTorch's, on a
processor and on an NVIDIA GPU. Given the same outputs, Patina finds the same 239 nuclei
as TIAToolbox 2, with the same pixels and types. On PanNuke's fold 3 it scores
0.83 (F1) for finding nuclei; the authors report 0.84 over all folds.
Larger images are cut into tiles, and the network's answer depends on where the cuts
are, in the authors' program too. There the two agree less, at F1 0.78 to 0.89
([results](https://github.com/jim-bo/patina/blob/main/e2e/nuclei-benchmark/results/details.md#does-patina-give-what-the-original-gives)).

`scripts/score-cell-types.py` makes the scores in
[the types KongNet gives](#the-types-kongnet-gives):

```sh
cargo run --release -p patina-analysis --example cell_types -- \
  ~/patina-models/kongnet-he.json 0.2263 cells.jsonl puma/*.png
python3 scripts/score-cell-types.py cells.jsonl puma-labels
```

## Testing

- `crates/patina-analysis/tests/pipeline.rs` runs the whole pipeline (tiling,
  seams, ONNX through tract, cells, measurements, cancel) on a synthetic
  image with a tiny fixed-weight model in `tests/fixtures`
  (`scripts/make-test-model.py`), so CI needs no weights. With
  `PATINA_TEST_MODELS` set to a model folder it also runs the real StarDist
  models.
- `crates/patina-analysis/tests/cellpose.rs` runs the Cellpose pipeline
  (blocks, tiles, flows, masks, outlines, measurements, cancel) with a
  stand-in network, since the real weights are 1.2 GB.
- `crates/patina-analysis/tests/kongnet.rs` runs the KongNet pipeline (tiles, seams,
  the edge of the slide, types, cancel) with a stand-in network, since the
  real weights are 2.1 GB.
- `fetch.rs` tests install from a local folder and check the catalogue;
  CI never downloads models. To check the catalogue's addresses by hand,
  run the `fetch_models` example.
- `crates/patina-app/tests/analysis.rs` drives the app: the menu and dialog,
  a run, the table, classify, export and import, cancel, and detections
  saved with a project.
- `e2e/analysis.txt` is the end-to-end script CI runs under xvfb.
- `crates/patina-analysis/src/threshold.rs` has a unit test for the
  model-free detector; `crates/patina-app/tests/he_tumour.rs` runs it in
  the H&E tumour workflow.

## Not yet

- Cellpose as a whole-cell model is next, as a follow-up.
- Training, and running ONNX models on a GPU.
- Object classifiers beyond one measurement, and measurement maps. (Marker
  gating and phenotype rules for multiplex are in [multiplex.md](multiplex.md).)
