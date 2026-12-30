# Slide-level prediction: learning an outcome from many slides

**Partly built.** Designed 2026-12-29. Steps 1 to 3 are done; the others are not agreed.
How it works today: [Predicting an outcome from slides](../../docs/slide-prediction.md).

Patina can turn a folder of slides into tile embeddings, but it can't learn from them.
This adds the missing part: a study with an outcome for each patient, a model, and a
test that can be believed. The model is small. Most of the work is in the study
around it.

## Steps

| Step | What it adds | Status |
| --- | --- | --- |
| 1. Study and splits | The study file, outcome counts, folds by patient and hospital, a locked test set | Built |
| 2. Model and testing | An attention model, two baselines, intervals, calibration, a report | Built, on the command line |
| 3. Proof | A study on public slides, with its result in the manual | [Done](../../docs/slide-prediction.md#a-study-on-real-slides). The ranking is good; the cut-off can fail at a new site ([issue 857](https://github.com/jim-bo/patina/issues/857)) |
| 4. In the app | A page for a study, heatmaps, scores in the patient table, Undo, server and cluster runs, agent commands | Not agreed |
| 5. New slides and teaching | Applying a model to another project, a workflow step, guided demos | Not agreed |
| 6. More encoders | H-Optimus-0, then Virchow2 | Not agreed |

It is finished when all of [the list for new methods](../../docs/new-methods.md) is.

## Decided

- **A patient and a hospital are never on two sides.** Models recognise the hospital
  a TCGA slide came from. With each hospital kept in one fold, 20 of 56 features
  that had looked predictable no longer were
  ([Howard et al. 2021](https://doi.org/10.1038/s41467-021-24698-1)).
- **The test set is locked before training**, in a file that a changed study can't
  replace.
- **Fewer than 10 training patients on either side: no training.** The
  [largest outside benchmark](https://arxiv.org/abs/2408.15823) used the same minimum
  for its tasks.
- **Start with attention pooling (ABMIL).** In that benchmark it averaged 0.01 AUROC
  below a transformer, and slide encoders helped only when training data were few.
- **Training patients are compared within their fold.** Each fold is scored by its
  own model. Pooled, the scores of a study with nothing to find come out below 0.5.
- **The models share one scale.** Each fold's scores are fitted to the patients it
  held back, and a test patient gets the mean log-odds. Without this, one model's
  scores decided the mean.
- **The report says when a cut-off is not settled**, from the training patients, so
  that it is known before the test set is opened.
- **A site can set its own cut-off** with a few known positive patients, who are
  then not tested. They are drawn by chance, and the cut-off is placed so that it
  finds the share asked for among new patients, not only among them.
- **Every look at the test set is counted**, and the report says how many there were.
- **In Rust, with no new dependency.** Models that need Python come through the
  [outside methods proposal](https://github.com/jim-bo/patina/pull/761), which leaves
  splits and testing to this page.
- **A model carries its encoder's licence.** Some encoders' terms count a model
  trained on their output as a derivative, so Patina must not offer to share one
  whose terms may forbid it.

## The proof

Microsatellite instability in colorectal cancer, trained on TCGA and tested on CPTAC,
because the benchmark above published AUROCs for that question: 0.89 to 0.90 with
attention pooling over the encoders CONCH, UNI, Virchow2 and H-Optimus-0. CPTAC has 105 patients
with a label, 24 of them positive, so the interval will be wide. It can show that
Patina works, not which encoder is best, and a good result promises nothing about
harder outcomes.

## Left out for now

Survival and continuous outcomes, slides combined with genomics or scans, training
encoders, and slide encoders built into Patina.
