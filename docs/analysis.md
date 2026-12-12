# Cell detection and measurements

Patina finds nuclei with [StarDist](https://github.com/stardist/stardist),
grows a cell around each one, and measures shape and per-channel intensity,
with the same measurement names QuPath uses. It works on brightfield H&E and
on fluorescence or multiplex images (a nuclear channel such as DAPI), runs in
the background with progress and cancel, and keeps the results with the
project. Everything is a registry command, so scripts and AI agents (MCP) can
do all of it.

## Models

| Model | For | Card name | Weights | Training data |
| --- | --- | --- | --- | --- |
| StarDist `2D_versatile_he` | H&E brightfield | `stardist-he` | BSD-3-Clause ([Zenodo 11127229](https://zenodo.org/records/11127229)) | MoNuSeg 2018 (CC BY-NC-SA 4.0) and TNBC |
| StarDist `2D_versatile_fluo` | DAPI / Hoechst | `stardist-fluo` | BSD-3-Clause ([Zenodo 6348085](https://zenodo.org/records/6348085)) | DSB 2018 subset (CC0) |

The weights are not in this repository or in the installers; the app
downloads them (below). The H&E
model's training data carries a non-commercial licence; check that it suits
your use. Patina records the model, its licence and its SHA-256 with every
run, so exports say which model made them.

### Installing the models

**Analyze > Download models…** lists the models on offer with their size
and licences, downloads the ones you tick into the data folder, checks each
file's size and SHA-256 against the manifest, and makes them available
right away. Nothing is installed if a check fails. Agents and scripts use
`analysis.models-available`, `analysis.download-models` and
`analysis.download-status`.

The files come from the `models-v1` release of this repository, which
`.github/workflows/models.yml` makes by hand (Actions > Models > Run
workflow): it runs `scripts/export-stardist-onnx.py`, writes `models.json`
with `scripts/make-models-manifest.py`, and uploads both with the StarDist
licence. To download from somewhere else, such as a mirror inside a
hospital network or a folder copied onto a machine with no internet, set
`PATINA_MODELS_URL` to a URL or folder with the same files, or pass
`source` to the commands. Downloads use the system's trusted certificates
and the usual `HTTPS_PROXY` settings.

To make the files yourself:

```sh
python3.11 -m venv /tmp/sd && . /tmp/sd/bin/activate
pip install "stardist>=0.9" tensorflow-cpu tf2onnx onnxruntime pyyaml
python3 scripts/export-stardist-onnx.py --out ~/patina-models
python3 scripts/make-models-manifest.py ~/patina-models   # only to serve them as a source
```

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

Patina also finds model cards (`*.json` next to their `.onnx`) in folders
given with `patina --models DIR` and in `PATINA_MODELS` (a path list), before
the data folder. Analyze > Cell detection offers the download while no model
is installed.

### Inference

Models run through [tract](https://github.com/sonos/tract), a pure-Rust ONNX
engine, so there is no native runtime to install and the installers stay
self-contained. It runs on the CPU, using every core: about 0.7 s per
512 × 512 tile per core on a cloud container, so a 2 × 2 mm region at
0.5 µm/px (about 70 tiles) takes a few seconds on a laptop. A GPU backend
(ONNX Runtime through `ort`) can sit behind the same `Network` trait later.

## Running it

1. Open a slide and draw (or select) an area annotation.
2. **Analyze > Cell detection…** Choose the model (H&E for brightfield,
   fluorescence for multichannel; the nuclear channel defaults to DAPI or
   Hoechst by name), the pixel size to run at, the probability threshold
   and how far to grow cells. Tick **Whole slide** to skip the annotation.
3. **Run.** The status bar shows progress with a Cancel button; you can keep
   panning. Cancelling leaves the detections as they were.

Running again over the same region replaces the detections inside it.
Detections are kept apart from annotations, as QuPath does: they are not in
the undo history, and drawing a million of them stays fast (outlines when
zoomed in, centroid dots when zoomed out). **D** shows or hides them, **G**
fills them by class, and **View > Measurement table** opens the table.

### How the pipeline works

- The region is read at the model's pixel size (0.5 µm for H&E, 1 µm by
  default for fluorescence) in 512-pixel tiles with 64 pixels of overlap,
  reflect-padded at the slide edge as StarDist pads its input.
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
- H&E images are separated into hematoxylin and eosin optical density with
  QuPath's default stain vectors before measuring.

### Measurements

For each object, named as QuPath names them:

- `Detection probability`
- `Nucleus: Area µm^2`, `Perimeter µm`, `Circularity`, `Max caliper µm`,
  `Min caliper µm`, `Solidity`, and the same for `Cell:`
- `Nucleus/Cell area ratio`
- per channel (`Hematoxylin OD` and `Eosin OD` for H&E):
  `Nucleus: <channel> mean`, `std`, `min`, `max`; `Cytoplasm: <channel>
  mean`, `std`; `Cell: <channel> mean`, `std`, `min`, `max`

Without a pixel size on the slide, lengths and areas are in pixels (`px`,
`px^2`).

## Classifying and exporting

- **Classify by one measurement** (`detections.classify`): at or above a
  threshold is one class (default Positive), below is another (Negative),
  as QuPath's single measurement classifier.
- **Export CSV** (`detections.export-csv`): one row per object, with
  QuPath's leading columns (Image, Object ID, Object type, Classification,
  Parent, Centroid X/Y µm) and every measurement.
- **Export GeoJSON** (`detections.export-geojson`): QuPath-compatible
  features, `objectType` `cell` with `nucleusGeometry`, and measurements
  under `properties.measurements`. QuPath imports it with
  File > Import objects. `detections.import-geojson` reads it back, and
  also reads detections and cells exported from QuPath.

## Commands (and MCP tools)

| Command | What it does |
| --- | --- |
| `analysis.detectors` | The detectors this build has, whether each can run, its parameters, and the model folders |
| `analysis.detect` | Start detection on an `annotation` (default: the selected one), a `rect` `[x, y, w, h]` or the `whole_slide`, with a `detector` id and `params` |
| `analysis.models-available`, `analysis.download-models`, `analysis.download-status`, `settings.data-folder` | Models on offer, downloading them in the background, and the data folder they go in |
| `analysis.status`, `analysis.cancel` | Progress of the running detection (or the outcome of the last one); stop it |
| `detections.summary` | Count, classes, runs, and mean, std, min, max of every measurement |
| `detections.table` | Rows of the measurement table (`offset`, `limit` up to 1000, `columns`) |
| `detections.select` | Select a row, optionally centring the view on it |
| `detections.classify` | Single-measurement classifier |
| `detections.export-csv`, `detections.export-geojson`, `detections.import-geojson`, `detections.clear` | Files and clearing |
| `view.detections`, `view.fill-detections`, `view.measurements` | Overlay, fill and table |

An agent starts a run with `analysis_detect`, then calls `wait` (which
returns when the run and every visible tile have finished) or polls
`analysis_status`.

## Does it match StarDist in Python?

The Phase 4 gate asks that the model's output matches the same model run in
Python. `scripts/compare-stardist.py` runs `stardist`'s
`predict_instances` and Patina's `detect_image` example on the same image
and matches nuclei at IoU ≥ 0.5. On the test images shipped with each
model's bioimage.io package (December 2026):

| Model | Objects (Python / Patina) | Away from the edges: F1, mean IoU | Identical polygons |
| --- | --- | --- | --- |
| H&E | 185 / 178 | 1.000, 0.998 | 167 |
| Fluorescence | 65 / 57 | 1.000, 0.999 | 42 |

Away from the image edge (48 px), every nucleus matches and polygons agree to
1.5 × 10⁻⁵ px. The differences are all within about 40 px of the image edge:
Python pads the whole image once and predicts it in one pass, while Patina
treats the edge of a slide the way StarDist treats it (reflect padding and
no objects centred within 4 px of it) but tiles the image. On a slide the
region edge is usually inside tissue, where Patina reads real pixels instead
of padding.

```sh
python3 scripts/compare-stardist.py --models ~/patina-models --model stardist-he
python3 scripts/compare-stardist.py --models ~/patina-models --model stardist-fluo
```

## Testing

- `crates/patina-analysis/tests/pipeline.rs` runs the whole pipeline (tiling,
  seams, ONNX through tract, cells, measurements, cancel) on a synthetic
  image with a tiny fixed-weight model in `tests/fixtures`
  (`scripts/make-test-model.py`), so CI needs no weights. With
  `PATINA_TEST_MODELS` set to the export folder it also runs the real models.
- `crates/patina-app/tests/analysis.rs` drives the app: the menu and dialog,
  a run, the table, classify, export and import, cancel, and detections
  saved with a project.
- `e2e/analysis.txt` is the end-to-end script CI runs under xvfb.

## Not yet

- Cellpose as a whole-cell model is next, as a follow-up.
- GPU inference and training.
- Object classifiers beyond one measurement, and measurement maps. (Marker
  gating and phenotype rules for multiplex are in [multiplex.md](multiplex.md).)
