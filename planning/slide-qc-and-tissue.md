# Slide QC and tissue maps

**Goal:** slide QC and tissue maps have been compared with people's judgement.

**Status, 2026-12-23:** both are built and scored on public sets. Slide QC is
waiting for reviewers.
Tasks: [milestone](https://github.com/jim-bo/patina/milestone/4).

## Slide QC

It outlines blur, folds and pen, and tells tissue from glass. On 281 cases
labelled by people outside this project it finds 53% of the out-of-focus area,
16% of the folds and 95% of the tissue. The rest of the scores are in
[How well slide QC works](../docs/slide-qc-evidence.md).

| Step | Status | Work |
| --- | --- | --- |
| 1. Benchmark, and outlines of blur, folds and pen | Done | [#271](https://github.com/jim-bo/patina/pull/271) |
| 2. A model that tells tissue from glass | Done | [#276](https://github.com/jim-bo/patina/pull/276) |
| 3. Hide the background, or the flagged areas | Done | [#273](https://github.com/jim-bo/patina/pull/273) |
| 4. Two or three people judge 96 slides: accept, rescan or exclude | Waiting for people | [#280](https://github.com/jim-bo/patina/issues/280) |
| 5. Accept, rescan or exclude in the browser and on a phone, and a trial of the whole workflow on a real server | Done: the trial ran from start to finish, which says nothing about how well the outlines are judged (step 4) | [#833](https://github.com/jim-bo/patina/pull/833), [how](../docs/testing.md#a-whole-workflow-on-a-real-server) |
| 6. Stop calling dark blood and cartilage a fold | Not agreed | |
| 7. Clean tissue outline under pen strokes | Not started | [#307](https://github.com/jim-bo/patina/issues/307) |
| 8. Say in the check which colour each outline is, and zoom in on what was flagged: found in the trial, where a phone showed no blur with the whole slide in view | Done | [#869](https://github.com/jim-bo/patina/pull/869) |

The current held-out slides have been looked at, so the next change to the
model needs fresh ones.

Multiplex slides need other checks: see
[Quality checks for whole multiplex slides](designs/mxif-slide-qc.md).

## Tissue maps

A [classifier](../docs/pixel-classifier.md) marks tumor, stroma, immune cells
and necrosis on breast H&E slides.

| Step | Status | Work |
| --- | --- | --- |
| 1. A classifier built on DINOv2, and a workflow to teach it | Done | [#269](https://github.com/jim-bo/patina/pull/269) |
| 2. Teach it on published expert outlines (105 slides) | Done: agrees with the experts on 77% of the tissue in 45 other slides (75% when taught on 16) | The trained classifier is not in this repository |
| 3. A pathologist checks the maps, necrosis above all | Not agreed. Maps of 8 slides are ready to look at | |

About half of what it marks as necrosis is something else. Fat, ducts and blood
have no class of their own.

## Rules

- Never score on slides that were used for training or for choosing settings.
- Prefer models with an open licence. Non-commercial ones may be used, because
  this project is non-commercial, but their other terms still apply.
- Patina does not host model weights made by others. The app downloads them
  from their authors.
