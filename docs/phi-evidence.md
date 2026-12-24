# How well the PHI check works

Patina's PHI check found possible writing on 129 of 143 test slides (90%) that its rules had never been tuned on. It called 11 of the other 14 pen marks, which a person is still asked about, and found nothing on 3. That is good enough to point a reviewer at the right places. It is not good enough to replace the reviewer, and Patina does not let it.

This page is for someone deciding how far to trust the check. It covers what was tested, on which slides, what was missed, and what nobody has tested yet. How the check works is in [PHI check](phi.md).

## What the check claims

- **It claims** to read a slide file's metadata, file name, label and macro images, and to look for ink on the glass. It lists what it finds as questions for a person.
- **It does not claim** that a slide with no findings is free of PHI. Only a person can mark a slide de-identified, by signing off its questions.
- **It does not claim a miss rate for real hospital slides.** Every number here comes from public slides, or from made-up writing drawn on them.
- **It is not a certified or validated medical or privacy product.** Your privacy office decides whether it is enough for your use.

## Results on slides the rules were not tuned on

These are the numbers to judge the check by. The rules were frozen before each set was scored.

### Made-up writing on brightfield slides

One made-up name, date or number was drawn on each of 143 public TCGA slides with no ink on them. The handwriting fonts were not used in tuning.

| Where the writing is | Slides | Called possible writing | Called a pen mark | Nothing found |
| --- | --- | --- | --- | --- |
| On bare glass | 7 | 7 | 0 | 0 |
| Dark ink over tissue | 22 | 21 | 1 | 0 |
| Red, blue or green ink over tissue | 32 | 27 | 4 | 1 |
| On a label edge caught in the scan | 30 | 30 | 0 | 0 |
| Small, 1 to 1.6 mm tall | 24 | 22 | 0 | 2 |
| Worn grey ink | 3 | 3 | 0 | 0 |
| Cut off by the edge of the scan | 25 | 19 | 6 | 0 |
| **All** | **143** | **129** | **11** | **3** |

With 143 slides, the 95% range for "called possible writing" is 84% to 95%. The previous rules scored 74 of 143 on the same slides.

This set shares its drawing code with the slides used for tuning, so it is a fair test of new handwriting and new tissue, not a fully independent one.

### Public slides as they are

The check was run on 900 more TCGA slides, one per patient, with nothing drawn on them.

- **29 slides were called possible writing.** 26 of them do have marker on them. The other three are pale tissue, a fold and margin dye.
- **168 slides were called pen marks only.** One of these has a loop that could be a handwritten 6.
- **Six slides have real writing or cut-off letters.** All six were called possible writing.
- **703 slides had nothing found, and nobody has looked at them.** Writing the check missed there would not show in these numbers.

One Claude session, not a person, looked at the 197 slides with a mark.

Many of those pen marks were red tissue, such as the wall of an artery. Rules `2026-12-24` tell the two apart better: on the same 900 slides, 122 are called pen marks only and still 29 possible writing. On 600 further slides that had not been looked at before:

| Slides | Called pen marks or writing before | Now |
| --- | --- | --- |
| 300 GTEx slides | 87 | 29 |
| 300 TCGA slides: pen mark that went away | | 15, all of them on tissue |
| 300 TCGA slides: pen mark that is new | | 1, real red pen |

One slide among the 900 lost a question it should have had: a faint red ring that had been noticed only through a wrong box on its tissue.

### Simulated writing on multiplex slides

Marker blocks light at every wavelength, so on a multiplex slide the check looks for the same shape in every channel. No public multiplex slide with real marker was found, so this ink is simulated. These are 12 ORION slides with 19 channels that the check had never seen.

| Drawn on each slide | Slides | Called possible writing |
| --- | --- | --- |
| Nothing | 12 | 0 |
| Black writing | 12 | 12 |
| Blue writing | 12 | 12 |
| Green writing | 12 | 11 |
| Writing in glowing ink | 12 | 11 |
| Black writing on the back of the slide | 12 | 3 |
| Red writing | 12 | 0 |

Every miss in this table is a slide where nothing was found at all. Rings drawn on the same slides were called pen marks, except one blue ring in 12 that was called writing. On HTAN slides, which had been used to fix an earlier version, the check drew nine false boxes across 12 clean slides.

## Results on slides the rules were tuned on

The rules were changed until these slides came out well, so these scores show what the check was built to do. They do not predict how it does on new slides.

| Set | Before | After tuning |
| --- | --- | --- |
| 30 pilot slides with made-up writing: called possible writing | 10 | 30 |
| 30 clean pilot slides: wrongly called possible writing | 0 | 4 |
| 34 TCGA slides with real handwriting: called possible writing | 11 | 28 |
| 51 TCGA slides labelled by eye: gave the intended answer | 48 | 42 |

The last row went down on purpose. The new rules prefer a needless look to a missed name, so six slides with drawings, smears or cut-off marks are now called possible writing. None of the clean slides in that set raises a question.

## The other steps

- **Metadata and labels.** On 35 synthetic slides with invented patients, the check caught all 75 planted metadata values and flagged all 15 labels. The same project wrote the slides and the check. Clean controls were flagged too, because the text reader sees text in tissue.
- **Blackout.** On the 30 pilot slides with writing, blacking out the known area left no ink at any zoom level or in any channel. This shows that a blackout empties its box. It does not show that a box drawn by a person or by the check covers all the writing.
- **AI agent as a second look.** A Claude that had not seen the answers sorted the 60 pilot slides. It called all 30 with writing "text", and none of the 30 clean ones. It said "look closer" on three clean slides. The writing was large and legible, and a Claude also wrote the slides, so treat this as an easy test.

## Known misses

- Red marker on multiplex slides scanned in one round, and most writing on the back of a multiplex slide.
- Widely spaced letters in red or worn ink, which are not joined into a line.
- Colour ink over tissue and letters cut off by the scan edge, which are sometimes called pen marks.
- Red dabs shorter than 2.5 mm, and bright red lines over tissue.
- Writing under 1 mm tall, which is listed in the report but raises no question.
- Fluorescence images with a single channel, which are not searched for ink.

## Known false alarms

- Rings, arrows and other strokes that run off the edge of the scan.
- Drawings in several colours, and broad smears.
- Dense red tissue, mostly muscle and thyroid. 29 of 300 GTEx slides had a question.
- Margin dye, folds and pigment. These were called pen marks on 5 of 10 pilot slides chosen because they are hard.
- Folds and tears on multiplex slides.

## Not tested yet

- **Real marker on a multiplex slide.** It needs a few blank slides marked by hand and scanned.
- **A hidden test set.** It would be built by someone who has not worked on the check, and its answers would never be published.
- **People.** No study has yet measured how often a reviewer using Patina misses writing.
- **Real hospital batches.** The plan is to mix planted slides into routine work and count how many come out the other end.
- **Other scanners and stains.** Nearly all the brightfield results come from H&E slides in TCGA.

## Check it yourself

The code, the slide lists and the results for each slide are public.

- [Scores on slides the rules were not tuned on](https://github.com/jim-bo/patina/blob/main/crates/patina-phi/eval/ink-held-out.md), with the [900 slide names](https://github.com/jim-bo/patina/blob/main/crates/patina-phi/eval/ink-held-out.txt)
- [Red ink and red tissue](https://github.com/jim-bo/patina/blob/main/crates/patina-phi/eval/ink-red.md), the change of 2026-12-24
- [Multiplex scores](https://github.com/jim-bo/patina/blob/main/crates/patina-phi/eval/ink-multiplex.md)
- [The 51 TCGA slides labelled by eye](https://github.com/jim-bo/patina/blob/main/crates/patina-phi/eval/ink-tcga-after.md)
- [The 60-slide pilot](https://github.com/jim-bo/patina/tree/main/e2e/phi-pilot), with the commands that rebuild and score it

These results are for ink rules `2026-12-22`, except where `2026-12-24` is named. That change touched only red marks. With it, the made-up writing on brightfield slides came out the same or better when it was drawn and scored again. A slide's report names the rules it was checked with.
