# How well slide QC works

On 281 cases whose problems people outlined, slide QC found about half of the out-of-focus area and a sixth of the folds. Before this version it outlined none of them. When it did outline blur (the class `Out of focus`) or a fold there, it was usually right. It does not look for air bubbles. Use the outlines to direct a person's eye. A slide with nothing outlined is not a clean slide.

This page is for someone deciding how far to trust the outlines. What slide QC does is in [Slide QC](workflows.md#slide-qc). How to repeat the scores is in the [benchmark's README](https://github.com/jim-bo/patina/blob/main/e2e/qc-benchmark/README.md).

## Real problems, outlined by people

GrandQC's test set comes from other labs, and nothing in Patina was trained or tuned on it. This is the score to judge slide QC by. It was scored three times: at first, after outlines of bubbles, mostly wrong, were turned off, and after the tissue model came in. The blur and fold scores hardly moved. Two changes were made because of what this set showed: bubbles were turned off, and a model replaced the colour limit that told tissue from glass. For those two the score is not a fresh test.

| Problem | Outlined by people | Found, by area | Of what Patina outlined, right | Cases with a quarter or more found |
| --- | --- | --- | --- | --- |
| Out of focus | 772 mm² | 53% | 84% | 42 of 179 |
| Fold | 328 mm² | 16% | 99% | 25 of 130 |
| Bubble or slide edge | 735 mm² | not looked for (was 8%) | (was 16%) | |
| Any problem | 1908 mm² | 28% | 99% | 84 of 281 |

- **Blur is found where it is large.** Half of the area is found but under a quarter of the cases, so small patches are mostly missed.
- **"Right" counts only the areas people labelled.** Outlines elsewhere on those slides are not judged.
- **The set has no pen labels**, so pen is tested only on drawn marks.

## Tissue and glass

A small model tells tissue from glass. It is Conflux's [CxTissueSeg](https://huggingface.co/conflux-xyz/cx-tissue-seg) (Apache-2.0), which reads the slide at 40 µm per pixel. Before this version a colour limit did it, and missed tissue as pale as glass. Two sets that people outlined show the change:

| | Found before | Found now | Of what is outlined, glass before | Glass now |
| --- | --- | --- | --- | --- |
| GrandQC's 281 cases | 84% | 95% | not labelled | not labelled |
| 48 TCGA images, all tissue | 94% | 97% | 10% | 4% |
| 48 TCGA images, pale tissue only | 53% | 88% | | |

- **How fresh these are:** the model's authors trained it on 194 other images from the same TCGA set and never on these 48. No tissue model was trained on GrandQC's set here. A third of GrandQC's cases and the 48 images were used to choose this model over four others, including the colour limit. On the 187 cases that were not, it found 94%, against 84% before.
- **What is still missed on GrandQC's set:** nearly nine tenths of it is empty glass that the labels cover, such as wide gaps in prostate tissue. About 1% of the pale tissue is missed.
- **Small loose pieces** are the weak point: of 26 pieces of 0.02 to 0.3 mm² on the TCGA images, 12 were found, as many as before. The model alone finds fewer, so stained pieces that it only half sees are added back.
- **Areas in mm² are larger than in earlier versions**, because pale tissue now counts, and so do the small air spaces in lung. One airy lung slide went from 105 to 297 mm². Do not compare areas measured by different versions; `QC rules` says which version measured a slide.
- **Colour, brightness, contrast and focus** are judged on the stained tissue only.

### Under pen

Dark marker used to break the outline into ragged bits, because its darkest parts were taken for the black edge of the slide. Now a spot under pen counts as tissue when most of what lies round the stroke, in 16 directions, is tissue. Strokes 0.8 mm wide were drawn on the 20 good slides of the next section, and the outline under each was compared with the outline of the same slide without pen:

| Pen | On tissue: wrong before | Now | Across the tissue's edge: wrong before | Now |
| --- | --- | --- | --- | --- |
| Black | 49% | 9% | 33% | 10% |
| Blue | 24% | 12% | 26% | 14% |
| Green | 12% | 7% | 14% | 10% |
| Red | 4% | 4% | 8% | 8% |

- **Under a stroke nobody can see what is there**, so the outline is a guess from what lies beside it. Small gaps in the tissue are closed under pen.
- **Real pen:** three of the 48 TCGA images with thick marker on or round the tissue were looked at. The outline now runs clean through the strokes, and stays out of a thick ring drawn tight round one of the pieces. That ring led to the rule above: an earlier one, simpler and about as good on drawn strokes, spread into it. So these 48 images are not a fresh test of this rule.
- **Red pen was left as it was**, because tissue shows through it.
- **Slides without pen** measure the same: 1963.4 mm² before and 1963.6 mm² now over the 20 slides. On the 48 TCGA images, some with pen, 97.5% of the tissue is found (97.1% before) and 3.7% of what is outlined is glass (3.8% before).

### Strips along the edge

The outline runs a few tens of µm inside the tissue's real edge, and strips of stain beyond it used to be outlined as separate pieces "too small to measure". Now such a strip is joined to tissue within 60 µm of it. "Too small to measure" is kept for pieces lying apart. The rule was chosen on 56 slides and then scored once on 73 others:

| Slides not used to choose the rule | Small pieces within 60 µm of the tissue, before | Now | Tissue measured, before | Now |
| --- | --- | --- | --- | --- |
| 23 public slides from the set waiting for reviewers | 21 | 3 | 2772.5 mm² | 2772.6 mm² |
| 50 TCGA images that people outlined | 110 | 16 | 6412.7 mm² | 6413.6 mm² |

- **On the 50 outlined images** the tissue found (97.8%) and the glass outlined by mistake (4.1%) stayed the same. The tissue model was trained on these images, so they test this rule but not the model.
- **What is left**, on the slides used to choose the rule, was mostly under thick pen, next to the slide's black edge, or small islands in fat.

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

On the same 20 slides with nothing drawn on them, 3 had more than 1% of their tissue outlined (5 before the tissue model):

- dark cartilage and blood called folds,
- a blood clot called pen, on one of those slides,
- patches called blur on one slide of coarse tissue.

A very dark, overstained slide was also partly called fold and pen when the model was being built.

## What is not looked for

- **Air bubbles and the edge of the coverslip.** The model can outline drawn bubbles but not real ones, so its bubble outlines are off. Some large bubbles are outlined as `Out of focus` instead.
- **Stain that is too pale, too dark or off colour.** The mean colour is reported, but nothing judges it. Extreme stain can also make tissue go missing: in the worst try, on a very dark slide, 72% was kept.
- **Dust, threads, tears, knife marks and dark spots.**
- **Fine focus.** The model reads 2 µm pixels, so a slide that is only slightly soft at 40x passes.
- **Multiplex slides.** Only brightfield H&E was tested.

## What nobody has tested yet

Whether the numbers agree with a person's decision to accept, rescan or exclude a slide. A set of 96 public slides is ready for two or three people to judge.

## Time

The check now reads the tissue at 2 µm instead of only the overview. In the first version, half of the test slides took more than 14 seconds, with four being checked at once on a 4-core machine; the longest took 75. The old check took under a second. The tissue model takes about half a second of it.
