# Slide QC benchmark

How well does Patina's slide QC outline what spoils a slide? Four sets answer
different parts of that. The scores, and what they do and do not show, are in
[How well slide QC works](../../docs/slide-qc-evidence.md); per-slide results
are in [`results/`](results/).

| Set | What it is | What it can show |
| --- | --- | --- |
| Planted damage | 40 good public slides, each kind of damage drawn on 8 slides per half | Which size and kind is found. Exact answers, but made up |
| GrandQC's test set | 281 cases whose problems people outlined | Real folds, bubbles and blur, from labs Patina never saw |
| Tissue outlines | 48 TCGA images whose tissue people outlined (Conflux, CC0) | Tissue missed, and glass taken for tissue |
| People's verdicts | 96 public slides, waiting for reviewers | Whether the numbers agree with accept, rescan or exclude |

The planted set has two halves of 20 slides, with no patient in both. `tune` is
for choosing thresholds. `held-out` is only for the final score, and so is
GrandQC's set: change nothing because of what they show, or say so next to the
new score.

## Run it

```sh
export QC_BENCH=/tmp/qc-bench                # about 15 GB in all
pip install numpy scipy opencv-python-headless pillow tifffile imagecodecs pydicom fsspec requests
cargo build --release -p patina-phi --example qc_eval

python fetch.py                              # the 40 slides, at about 2 µm a pixel
python make.py                               # 22 damages x 8 slides, and the good ones, per half
python score.py planted tune
python score.py planted held-out

# MPP20.tar from https://zenodo.org/records/14039591, unpacked
python labelled.py grandqc MPP20
python score.py labelled grandqc

python tissue.py fetch                       # Conflux's 48 test images, about 200 MB
python tissue.py score

python under_pen.py held-out                 # the tissue outline under pen
python fetch.py review.json                  # 96 slides; a part will do
python edge_strips.py fresh                  # strips along the edge left as pieces
```

On GitHub, Actions > Benchmarks does all this on twelve machines. `SHARD=2/8`
is how one of them takes its share, and `score.py ... --sum` adds up the
per-slide results.

`QC_EVAL` scores another build of the `qc_eval` example, such as an older
Patina's, and `QC_TAG` keeps its reports apart.

A planted damage counts as **outlined** when a quarter of it or more is
outlined as its own kind, not counting what was already outlined there before
the damage. **Other kind** means a quarter was outlined, but as something else.
**Number only** means nothing was outlined but the slide's blur or pen number
moved.

Patina does not outline bubbles: on GrandQC's set five in six of those outlines
were wrong. The bubble rows stay, so a better model can be compared.

## Files

- `damage.py` draws the damage, `make.py` applies it and keeps the answer key.
- `sources.json`, `training.json` and `review.json` list the slides, with the
  licence of each. No patient is in both the training list and another list.
- `patches.py` and `train.py` make the model Patina ships
  (`crates/patina-phi/models/qc-artefacts.onnx`) from `training.json`'s slides:
  `python fetch.py training.json && python patches.py && python train.py 45 OUT.onnx`,
  then again for 40 minutes with the first round's `.pt` as a third argument.
  It takes a 4-core machine and no GPU.
- `tissue.py` scores the tissue outline alone. The tissue model Patina ships
  (`crates/patina-phi/models/tissue-conflux.onnx`) is Conflux's, made from the
  other 194 images of the same set. `qc.rs`'s rule for small loose pieces was
  chosen on 65 of those 194, never on the 48.
- `under_pen.py` draws strokes on the good slides and compares the tissue
  outline under them with the outline without pen.
- `edge_strips.py` counts the small pieces outlined beside the tissue instead
  of as part of it.
- `review.py` makes the folder for reviewers and scores their sheets.

## Data left out

- **GrandQC's set and models** are for non-commercial research (CC BY-NC-SA
  4.0). The set is used here only to score. Nothing Patina ships was trained or
  tuned on it, and no part of it is copied into this repository.
- **Artefact-LISA** (Zenodo 3773097): the page says CC BY, the licence file
  inside says non-commercial.
- **HistoArtifacts** (Zenodo 10809442, CC BY): tiles 56 µm wide, too small to
  judge outlines on.
- **AIRAQc's labels**: no licence or download page found.
