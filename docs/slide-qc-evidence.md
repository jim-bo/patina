# How well slide QC works

On 281 cases whose problems people outlined, slide QC found about half of the out-of-focus area, a sixth of the folds and a twelfth of the bubbles. Before this version it outlined none of them. When it did outline blur or a fold there, it was usually right. When it outlined a bubble, it was usually wrong. Use the outlines to direct a person's eye. A slide with nothing outlined is not a clean slide.

This page is for someone deciding how far to trust the outlines. What slide QC does is in [Slide QC](workflows.md#slide-qc). How to repeat the scores is in the [benchmark's README](https://github.com/jim-bo/patina/blob/main/e2e/qc-benchmark/README.md).

## Real problems, outlined by people

GrandQC's test set comes from other labs, and nothing in Patina was trained or tuned on it. This is the score to judge slide QC by. It was scored once with this version.

| Problem | Outlined by people | Found, by area | Of what Patina outlined, right | Cases with a quarter or more found |
| --- | --- | --- | --- | --- |
| Out of focus | 772 mm² | 52% | 83% | 41 of 179 |
| Fold | 328 mm² | 16% | 99% | 25 of 130 |
| Bubble or slide edge | 735 mm² | 8% | 16% | 25 of 94 |
| Any problem | 1908 mm² | 31% | 98% | 96 of 281 |

- **Blur is found where it is large.** Half of the area is found but under a quarter of the cases, so small patches are mostly missed.
- **"Right" counts only the areas people labelled.** Outlines elsewhere on those slides are not judged.
- **The set has no pen labels**, so pen is tested only on drawn marks.
- **Tissue:** 80% of the labelled tissue is outlined, down from 85%. The likely reason is that holes now stay open where the labels cover them, but the lost area was not looked at slide by slide.

## Damage drawn on good slides

Damage of a known size was drawn on 20 good public slides that were not used for training or for choosing thresholds.

| Drawn | Tries | Outlined before | Outlined now |
| --- | --- | --- | --- |
| Blur, 3 to 24 µm, over 5% or 25% of the tissue | 64 | 0 | 63 |
| Folds, 60 to 250 µm wide | 24 | 0 | 24 |
| Bubbles, 0.6 to 4 mm wide | 24 | 0 | 24 |
| Pen, four colours | 32 | 0 (22 counted as pen marks) | 32 |

A try counts when a quarter or more of the damage is outlined as its own kind.

**These scores are far better than the real ones above, and the real ones count.** The same author wrote the drawing code for this test and for the training, so real folds and bubbles look different from anything the model has seen. This table mostly shows that the outlines work as built and that a later change has not broken them.

The scoring script had a fault when these slides were first scored: it shifted outlines by up to 1%, which made thin folds look missed. The same saved results were scored again after the fix. The model and its thresholds were not changed.

### Good slides with something outlined

On the same 20 slides with nothing drawn on them, 5 had more than 1% of their tissue outlined:

- dark cartilage and blood called folds,
- a blood clot called pen,
- grey glass and the edge of the scan called bubbles, on two slides,
- a patch of coarse tissue called blur.

A very dark, overstained slide was also partly called fold and pen when the model was being built.

## What is not looked for

- **Stain that is too pale, too dark or off colour.** The mean colour is reported, but nothing judges it. Very pale eosin can also make tissue go missing: in the worst try 69% was kept.
- **Dust, threads, tears, knife marks and dark spots.**
- **Fine focus.** The model reads 2 µm pixels, so a slide that is only slightly soft at 40x passes.
- **Multiplex slides.** Only brightfield H&E was tested.

## What nobody has tested yet

Whether the numbers agree with a person's decision to accept, rescan or exclude a slide. A set of 96 public slides is ready for two or three people to judge.

## Time

The check now reads the tissue at 2 µm instead of only the overview. Half of the test slides took more than 14 seconds, with four being checked at once on a 4-core machine; the longest took 75. The old check took under a second.
