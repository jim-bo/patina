# Red ink and red tissue

Rules "2026-12-24" against "2026-12-22", for issues
[306](https://github.com/jim-bo/patina/issues/306) and
[362](https://github.com/jim-bo/patina/issues/362). Everything else in the ink
pass is as before.

- **A long pinkish red line** (a ring or an arc) is now ink only if ink covers
  at least 15% of the joined-up line, or 3% of it is a deeper red than eosin,
  or 35% of it is clear glass. The muscle in an artery's wall is none of the
  three: eosin passes for red ink pixel by pixel, in flecks that joining made
  into a ring.
- **A scarlet line on glass** now counts. It was left out because blood is the
  same colour. It has to be at least 2.5 mm long, with a stroke of 1.2 mm at
  most and clear glass over 70% of what lies round it.

One Claude session, not a person, chose the numbers and looked at the
overviews. "Pen" below means that the slide's strongest finding is a pen mark.

## Slides used to choose the numbers

| Set | Slides | Pen before, nothing now | Nothing before, pen now |
|---|---|---|---|
| New TCGA slides, first draw | 350 | 25 | 8 |
| New TCGA slides, second draw | 288 | 17 | 7 |
| GTEx arteries | 80 | 5 flagged before, 2 now | |
| GTEx, other tissues | 399 | 124 flagged before, 51 now | |

A worn red ring, a pale one, and slides whose scarlet line had been noticed
only through a wrong box on the tissue were all lost by earlier versions of
these rules, and set the numbers above.

## Slides not looked at until the rules were final

| Set | Slides | Pen before, nothing now | Nothing before, pen now |
|---|---|---|---|
| TCGA | 300 | 15 | 1 |
| GTEx | 300 | 59 (87 flagged before, 29 now) | 1 |

All 15 TCGA slides were looked at. Every box that went was on tissue, and no
pen was lost. The new one is red pen that had been missed. The new GTEx one is
a false alarm, a small loose piece of muscle. The 59 GTEx slides were not
looked at one by one.

## The scores that were already published

| Set | Before | Now |
|---|---|---|
| 900 TCGA slides (`ink-held-out.txt`): possible writing | 29 | 29 |
| the same: pen mark only | 168 | 122 |
| the same: nothing | 703 | 749 |
| 51 labelled TCGA slides (`ink-tcga.toml`): on target | 42 | 42 |
| the same: questions on clean slides | 0 | 0 |
| Drawn-in writing, set made again: possible writing, of 136 | 120 | 120 |
| the same: pen mark | 6 | 15 |
| the same: nothing | 10 | 1 |
| 50 brightfield pilot slides: drawn-in writing called writing, of 25 | 24 | 24 |
| the same: clean slides with a question, of 25 | 15 | 14 |

On the 900, 51 slides went from pen to nothing and 5 from nothing to pen. The
drawn-in set found room on 136 slides this time and not 143, so its numbers
are to be compared with each other and not with `ink-held-out.md`. The one
pilot slide without a finding is the same under both rules.

## Lost and still missed

- TCGA-EB-A5SE has a faint red ring. It used to raise a question, but only
  through a box on its tissue, and now raises none.
- Red dabs shorter than 2.5 mm, and scarlet lines over tissue, raise no
  question. Some of those slides used to raise one through a wrong box
  elsewhere.
- Dense muscle and thyroid are still sometimes called pen marks: 29 of the 300
  GTEx slides had a question.

## 2026-12-30: glass alone is not worn ink

Rules "2026-12-30" against "2026-12-24", for issue
[1085](https://github.com/jim-bo/patina/issues/1085). The third way for a long
pinkish red line to count, 35% clear glass along it, was meant for pen that has
worn off. Tissue that splits has as much glass. The line now also needs ink, bright
or deep, on 1% of it.

| Set | Slides | Pass on their glass alone before | Of those, still pen |
|---|---|---|---|
| 51 labelled and 900 held-out TCGA slides | 951 | 1, on tissue | 1 |
| New TCGA slides, drawn for this | 1,180 | 5: one worn red pen line, four on tissue | 4, with the pen line |
| The nerve of the guided demo (`demo-slide-3`) | 1 | 1, on tissue | 0 |

The worn pen line, on TCGA-85-A50Z, has ink on 5% of it, five times the limit.
Everything else about the 2,131 TCGA slides is the same under both rules: one
slide changed, TCGA-UW-A7GU, and its box was on tissue. So no pen mark was lost
on them. One real worn line is little to go by, which is why the limit is low
and most of the wrong boxes stay. All six TCGA slides were looked at by one
Claude session, not by a person.

GTEx muscle and thyroid are still often called pen marks, for other reasons. The
guided demo now shows one of those, a skeletal muscle.
