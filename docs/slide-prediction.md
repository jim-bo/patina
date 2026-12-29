# Predicting an outcome from slides

`patina predict` runs a study that asks whether an outcome, such as microsatellite instability, can be read from a patient's
slides. It counts who has the outcome, divides the patients into a test set and folds for training, locks that division, trains a
model and tests it.

It works on the command line only, and [one study on real slides](#a-study-on-real-slides) has been done with it. **Its scores rank
patients well, but its cut-off did not hold on new patients** ([issue 857](https://github.com/jim-bo/patina/issues/857)). It is for research use only: nothing it says is for the care of a patient.

## Describe the study

A study is a folder with three files. `study.toml` says what is asked:

```toml
name = "MSI from H&E in colorectal cancer"
patients = "patients.csv"
slides = "slides.csv"
hospital = "site"                     # the column that names each patient's hospital
clinical = ["age", "sex"]             # may be left out: columns to compare the model with
encoder_saw_slides = false            # may be left out: was the encoder trained on these slides?
sensitivity = 0.9                     # the cut-off finds this share of positive training patients

[outcome]
column = "msi"
positive = ["MSI-H"]
negative = ["MSS"]

[test]                                # patients kept back for the test
column = "cohort"
values = ["CPTAC"]

[split]                               # may be left out: these are the defaults
folds = 5
seed = 1
```

`patients.csv` has a row for each patient, named in the column `patient`, with the columns that the study names:

```csv
patient,msi,site,cohort,age,sex
P1,MSI-H,hospital-a,TCGA,71,female
P2,MSS,hospital-b,CPTAC,64,male
```

`slides.csv` has a row for each slide. `embedding` is a file, from the table's folder:

```csv
slide,patient,embedding
P1-1,P1,embeddings/P1-1.h5
P1-2,P1,embeddings/P1-2.h5
P2-1,P2,embeddings/P2-1.h5
```

An embedding holds each tile of the slide's tissue as a row of numbers. Patina makes them on a [server](compute.md) or a
[cluster](clusters.md). Files from other tools work if they hold `features` and `coords` in the same layout.

## Check it

```sh
patina predict check study.toml
```

This prints the patients and slides on each side, who is left out and why, the outcome in each hospital and in each fold, and
whether the embeddings belong together. It writes nothing.

## Lock the patients' places

```sh
patina predict split study.toml --out results
```

This writes `results/split.json`: every patient's outcome, hospital, slides and place. Run it again and it finds the same places.
**If the study has changed since, it is refused**, and the message says what changed. Lock the study before anyone sees a result.
To ask something else, start another folder.

## Train

```sh
patina predict train study.toml --out results
```

This teaches a model for each fold on the patients of the other folds, and scores each patient with the model that never saw them
or their hospital. It locks the patients' places first if you haven't. It leaves in `results`:

| File | What it holds |
| --- | --- |
| `report.html` | The results, and how they were reached. It opens in any browser |
| `scores.csv` | Each patient's score by each model |
| `models-1` | The trained models |

The model is attention pooling ([Ilse et al. 2018](https://arxiv.org/abs/1802.04712)): it gives every tile a weight and predicts
from the weighted average. Two simpler models are trained beside it: one on the plain average of all tiles, one on the clinical
columns. **If the attention model isn't better than those, the slides' details added nothing.**

Allow a few hours for some hundreds of patients on an ordinary computer: one round of all five folds took under 7 minutes with 498
patients on a cloud machine with 4 processors, and the usual settings have 20 rounds. If training is stopped, run the same command
again: folds that were finished are kept, unless a setting changed. On a processor the folds are taught side by side, so they
finish at about the same time.

Training again needs `--again`. The report says how often a study was trained.

The usual settings can be changed in `study.toml`:

```toml
[learning]
rounds = 20             # times through all patients
rate = 0.0001           # size of the first steps; they shrink to nothing
weight_decay = 0.00001
dropout = 0.25          # share of numbers left out at random
hidden = 512            # numbers a tile is brought down to
tiles = 4096            # most tiles of a patient in one round, drawn anew each time
```

## Test

```sh
patina predict test study.toml --out results
```

This scores the test set with all the models together and writes the report again. **Do it once, at the end.** Every time is
counted and shown in the report, because settings changed after a look at the test set make its result too good.

## Read the report

- **AUROC** is the chance that a positive patient scores higher than a negative one: 0.5 is guessing, 1 is perfect. It comes with
  a 95% interval over patients. Training patients are compared within their fold, because each fold has its own model.
- **Sensitivity and specificity** use a cut-off chosen on the training patients, never on the test set.
- **Other cut-offs** shows what finding more or fewer of the positive patients would cost, and how far that could move with other
  patients. **Read it before you open the test set.** If the report says that the cut-off is not settled, don't expect it to hold: set
  a lower `sensitivity` and run `train` again, or find more positive patients. The models are kept as long as only `sensitivity`
  changes and the test set has not been opened.
- **Are the scores true as percentages?** Of patients who score about 30%, about 30% should be positive. Each model is sure of itself
  in its own way, so its scores are first brought to a common scale, fitted on the training patients it had not seen
  (Platt scaling). That leaves the order of a model's scores as it was.
- **By hospital** shows whether the result holds everywhere or comes from one place.
- **Furthest off** lists the patients whose slides to look at first.
- **How it was done** has the settings, the encoder and its licence. Some licences also cover models trained on an encoder's
  output, so check it before you share a model.

Say whether the encoder was trained on the study's slides. If it was, the result may be better than on new slides.

## How it is checked

The model and its training give PyTorch's numbers, and the simpler models give scikit-learn's. On made-up slides, a signal placed
in 3 of 30 tiles is found. With the same outcomes dealt out at random 20 times, the mean AUROC was 0.50 on the training patients
and 0.52 on the test set.

## A study on real slides

Can microsatellite instability be read from H&E slides of colorectal cancer? The models learned from 498 TCGA patients (63 of them
MSI-H, 505 slides) and were tried once on 105 CPTAC patients (24 MSI-H, 221 slides). The embeddings were
[published UNI2-h ones](https://huggingface.co/datasets/MahmoodLab/UNI2-h-features). UNI2-h was not trained on either collection. All
settings were the usual ones, chosen before the run.

| | Training patients, by models that never saw them | CPTAC |
| --- | --- | --- |
| AUROC, attention model | 0.92 (0.86 to 0.96) | 0.95 (0.90 to 0.99) |
| AUROC, average of all tiles | 0.89 (0.84 to 0.93) | 0.85 (0.73 to 0.95) |
| Sensitivity at the cut-off | 90% (57 of 63) | 100% (24 of 24) |
| Specificity at the cut-off | 62% (269 of 435) | **19% (15 of 81)** |

- **The order of the scores is good.** A [large benchmark](https://arxiv.org/abs/2408.15823) reports 0.89 to 0.90 for this question
  with attention pooling over other encoders. With 24 positive patients the interval is wide, so this does not show that Patina does
  better.
- **The cut-off did not hold.** This run was made before scores were brought to a common scale. CPTAC has not been opened again since,
  so the table shows what happened then.

The common scale was then tried on TCGA alone: trained on 379 patients, tested on the 119 of the largest hospital (16 MSI-H), whom
the models had not seen. The AUROC there was 0.97 (0.93 to 1.00).

| Positive training patients to find | Found at the hospital | Specificity there, before | Specificity there, on a common scale |
| --- | --- | --- | --- |
| 90%, the usual setting | 16 of 16 | 13% | **26%** |
| 80% | 16 of 16 | 50% | 73% |
| 70% | 15 of 16 before, 14 of 16 after | 77% | 94% |

- **It helps, and at 90% it is not enough.** The models miss a few MSI-H tumors altogether. To find 90%, the cut-off has to go down
  among the MSS patients, and where it lands hangs on a handful of patients. The report now warns of this from the training patients
  alone: here, a specificity anywhere from 29% to 80%.
- The rows for 80% and 70% were worked out after the hospital was opened, so they are a guide and not a test.
- A cut-off that holds has not been shown on fresh patients yet ([issue 857](https://github.com/jim-bo/patina/issues/857)).
- Training took 2 hours 12 minutes on 4 processors, without a GPU.

A good result for this outcome promises nothing for others: microsatellite instability is known to change how a tumor looks.

## What it won't do

| It stops when | Because |
| --- | --- |
| A slide names no patient, or a patient is in the table twice | The same patient could be on both sides |
| A hospital has patients in training and in the test set | A model can tell hospitals apart by their stain and scanner, and use that as a shortcut ([Howard et al. 2021](https://doi.org/10.1038/s41467-021-24698-1)) |
| Fewer than 10 training patients are positive, or negative | There is too little to learn from |
| A fold would have no positive or no negative patients | It could not be scored. Use fewer folds |
| An embedding is missing, or was made by another encoder or at another pixel size | The numbers would not mean the same thing |

It goes on, with a note, when no hospitals are named, when there is no test set, and when the test set has fewer than 10 patients
who are positive, or negative.

**A hospital always stays whole**, so folds are only as even as the hospitals allow. Patients whose outcome is empty, or is not
one of the values you named, are left out and counted.
