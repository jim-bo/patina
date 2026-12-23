# How well slide QC works

On 281 cases whose problems people outlined, slide QC found about half of the out-of-focus area and a sixth of the folds. Before this version it outlined none of them. When it did outline blur or a fold there, it was usually right. It does not look for bubbles. Use the outlines to direct a person's eye. A slide with nothing outlined is not a clean slide.

This page is for someone deciding how far to trust the outlines. What slide QC does is in [Slide QC](workflows.md#slide-qc). How to repeat the scores is in the [benchmark's README](https://github.com/jim-bo/patina/blob/main/e2e/qc-benchmark/README.md).

## Real problems, outlined by people

GrandQC's test set comes from other labs, and nothing in Patina was trained or tuned on it. This is the score to judge slide QC by. It was scored twice, the second time after those outlines of bubbles, mostly wrong, were turned off. The blur and fold outlines are the same in both. Two changes were made because of what this set showed: bubbles were turned off, and holes over pale tissue were filled, with the limit chosen on other slides. For those two the score is not a fresh test.

| Problem | Outlined by people | Found, by area | Of what Patina outlined, right | Cases with a quarter or more found |
| --- | --- | --- | --- | --- |
| Out of focus | 772 mm² | 52% | 83% | 41 of 179 |
| Fold | 328 mm² | 16% | 99% | 25 of 130 |
| Bubble or slide edge | 735 mm² | not looked for (was 8%) | (was 16%) | |
| Any problem | 1908 mm² | 27% | 98% | 83 of 281 |

- **Blur is found where it is large.** Half of the area is found but under a quarter of the cases, so small patches are mostly missed.
- **"Right" counts only the areas people labelled.** Outlines elsewhere on those slides are not judged.
- **The set has no pen labels**, so pen is tested only on drawn marks.

## Tissue and glass

The tissue is told from glass by colour, about 8 to 30 µm at a time. On GrandQC's set, 84% of the area labelled as tissue is outlined.

- **What is missed:** of the other 16%, about two fifths is empty glass that the labels cover, such as wide gaps between pieces. About two fifths is real pale tissue: fat, foamy (clear cell) tumor and mucin. The rest is in between. This was judged from how even each patch is, and by eye on six slides.
- **Holes:** a hole is left open only when it is empty glass. Holes over fat or other pale tissue are filled in the outline. The areas in mm² and the averages still leave those pale patches out, as every version has.
- **Glass included by mistake:** GrandQC's labels cannot show this, because they do not mark glass. On the 20 good slides below, about 1% of the outlined area was flat and bright like glass. It was under 1% on 19 of them and 8% on one.

## Damage drawn on good slides

Damage of a known size was drawn on 20 good public slides that were not used for training or for choosing thresholds.

| Drawn | Tries | Outlined before | Outlined now |
| --- | --- | --- | --- |
| Blur, 3 to 24 µm, over 5% or 25% of the tissue | 64 | 0 | 63 |
| Folds, 60 to 250 µm wide | 24 | 0 | 24 |
| Bubbles, 0.6 to 4 mm wide | 24 | 0 | not looked for |
| Pen, four colours | 32 | 0 (22 counted as pen marks) | 32 |

A try counts when a quarter or more of the damage is outlined as its own kind.

**These scores are far better than the real ones above, and the real ones count.** The same author wrote the drawing code for this test and for the training, so real folds and bubbles look different from anything the model has seen. This table mostly shows that the outlines work as built and that a later change has not broken them.

The scoring script had a fault when these slides were first scored: it shifted outlines by up to 1%, which made thin folds look missed. The same saved results were scored again after the fix. The model and its thresholds were not changed.

### Good slides with something outlined

On the same 20 slides with nothing drawn on them, 5 had more than 1% of their tissue outlined:

- dark cartilage and blood called folds,
- a blood clot called pen, on one of those slides,
- patches called blur on three slides, one of them coarse tissue.

A very dark, overstained slide was also partly called fold and pen when the model was being built.

## What is not looked for

- **Air bubbles and the edge of the cover glass.** The model can outline drawn bubbles but not real ones, so its bubble outlines are off. Some large bubbles are outlined as `Out of focus` instead.
- **Stain that is too pale, too dark or off colour.** The mean colour is reported, but nothing judges it. Very pale eosin can also make tissue go missing: in the worst try 56% was kept.
- **Dust, threads, tears, knife marks and dark spots.**
- **Fine focus.** The model reads 2 µm pixels, so a slide that is only slightly soft at 40x passes.
- **Multiplex slides.** Only brightfield H&E was tested.

## What nobody has tested yet

Whether the numbers agree with a person's decision to accept, rescan or exclude a slide. A set of 96 public slides is ready for two or three people to judge.

## Time

The check now reads the tissue at 2 µm instead of only the overview. Half of the test slides took more than 14 seconds, with four being checked at once on a 4-core machine; the longest took 75. The old check took under a second.
