# Multiplex slide QC benchmark

How well do existing methods find what spoils a whole multiplex immunofluorescence
(mxIF) slide? The reasons and the plan are in
[Quality checks for whole multiplex slides](../../planning/designs/mxif-slide-qc.md).
The rules are in the app as [quality checks for multiplex slides](../../docs/multiplex-qc.md);
QUALIFAI is not.

## The set

Ten public whole slides from [IMMUcan](https://zenodo.org/records/12699335) (CC BY 4.0):
two each from trials in breast, head and neck, lung, kidney and colorectal cancer, with
a nuclear stain (DAPI), six markers and autofluorescence. From each slide come areas of
333 x 333 µm at 0.5 µm a pixel, in all eight bands:

| Areas | What they are | What they can show |
| --- | --- | --- |
| Plain, 40 a slide | At random in the tissue, touching no outline | How often a method flags ordinary tissue. A few may have real faults that nobody marked |
| Drawn faults, 64 a slide | Eight kinds of fault, each drawn on 8 of the plain areas | Which kind is found. Exact answers, but made up |
| Outlined, up to 30 a slide | Centred on what IMMUcan's operators left out of their analysis | Real faults, but the outlines don't say why, and some are drawn round tissue that looks ordinary |

Five slides, one for each cancer, are `tune`: the rules and every cut-off were set on them.
The other five are `held-out`, only for the score. **Change nothing because of what they
show, or say so next to the new score.**

A method may flag 5% of the plain areas of the `tune` slides, whatever number of rules or
models it has. What it flags on the `held-out` slides is a result.

## Scores

On the five held-out slides, 2026-12-29: 200 plain areas, 40 of each drawn fault and
91 outlined areas.

| Share flagged | Rules | QUALIFAI | Both | QUALIFAI at its own cut-off |
| --- | --- | --- | --- | --- |
| **Plain areas** (less is better) | 6% | 6% | 4% | 42% |
| Out of focus, drawn | 55% | 82% | 85% | 100% |
| Fibre, drawn | 100% | 68% | 98% | 98% |
| Glowing debris, drawn | 72% | 95% | 95% | 100% |
| Tissue lost, drawn | 78% | 5% | 38% | 45% |
| Fold, drawn | 8% | 12% | 8% | 58% |
| Dim patch, drawn | 2% | 12% | 8% | 42% |
| Specks in one marker, drawn | 8% | 10% | 2% | 48% |
| One stain fails, drawn | 2% | 0% | 0% | 40% |
| Outlined by operators | 25% | 33% | 24% | 75% |

- **Blur, fibres and debris are within reach** of methods that already exist. Together they
  flag 85% of blurred areas and over 90% of those with fibres or debris, and under 5% of
  plain areas. Lost tissue is found only by the rules, about eight times in ten.
- **Drawn folds, dim patches, specks and a failed stain are missed.** They are flagged about
  as often as the same areas without the fault, so those flags mean nothing. QUALIFAI looks
  mainly at the nuclear stain and can't see a failed marker. Its model for antibody
  aggregates, run on the marker with the specks, flagged 10 of 40 areas with them and 1 of 40 without.
- **At its own cut-off QUALIFAI flags four in ten plain areas.** That is too many for a person
  to check. Its cut-offs have to be set on the lab's own slides.
- **About a third of the outlined areas are flagged at best**, but it differs by slide: 16 of
  30 on the colorectal slide, where many outlines follow bright folds, and 3 of 30 on
  the kidney slide, where many are drawn round tissue that looks ordinary.

What these numbers can't show:

- Five slides are few. Resampling them gives, for "Both", 72% to 98% for blur and
  8% to 55% for the outlined areas.
- All ten slides come from one project and one kind of scanner.
- The drawn faults are guesses at what faults look like. Real folds on these slides are
  often brighter than the drawn ones.
- Two outlined areas, on the `tune` slides BC2-0755 and RCC-0395, were cut a little off from
  where `fetch.py` now puts them. No cut-off depends on them.
- No specialist has looked at the areas. What is said here about the outlines is an AI's reading.
- QUALIFAI is used without its last step, a comparison with stored examples, and with the
  contrast set from the tissue instead of the whole slide. On a biopsy, where most of the
  slide is glass, the published way turned the tissue white: at QUALIFAI's own cut-off it
  flagged 29 of the 40 plain areas, against 10 with the contrast from the tissue.

## Faults wider than an area

The rules compare the parts of an area with each other, so a fault that covers all of it
hides itself. The app also compares each area with the middle of its slide, for blur only.
`wide.py` drew each fault over whole areas. For blur the cut-offs are fixed, in the gap
between ordinary areas (0.27 at most) and blurred ones (above 0.7 but for 2 of 400). For the
other two they flag 1, 2 and 4% of the plain areas of the `tune` slides. On the held-out
slides, 200 areas of each, at lenient, standard and strict:

| Over the whole area | Found | Plain areas flagged |
| --- | --- | --- |
| Out of focus | 200, 200, 200 | 0, 0, 0 |
| Dim | 87, 90, 102 | 4, 5, 6 |
| One stain fails | 15, 16, 29 | 1, 1, 3 |

Blur is in. Dim areas and failed stains are not: ordinary tissue differs as much. The rule for
blur and its cut-offs were chosen after looking at these numbers, so they flatter it a little.

**Far out of focus.** Blur of more than about 4 µm (the sigma of a Gaussian) hid itself twice. Tissue is
found by its fine texture, so the blurred part was taken for glass; and the rule for blur over a
whole area had no detail left to compare, so it said nothing. The app now also finds tissue by
the coarse pattern of its nuclear stain, if it has autofluorescence and is no brighter than other tissue,
and has a second limit for blur by coarser detail. `far.py` blurs a fifth of the tissue of each
slide before the tissue is looked for (lowest and highest of the ten slides), and whole plain areas:

| Blur | Tissue still found, before | Now | Areas flagged at lenient, standard, strict |
| --- | --- | --- | --- |
| None | | 0.3 to 8% more than before | 0, 0, 0 of 400 |
| 2 µm | 93 to 100% | 99 to 100% | 2, 32, 153 of 200 |
| 4 µm | 66 to 93% | 95 to 100% | 200, 200, 200 of 200 |
| 6 µm | 5 to 67% | 85 to 99% | 200, 200, 200 of 200 |
| 10 µm | 0 to 4% | 50 to 94% | 199, 199, 199 of 200 |
| 15 µm | 0 to 2% | 24 to 84% | 158, 158, 158 of 200 |

The limits were chosen after looking at all ten slides, `held-out` ones too, so these numbers
flatter them a little. The areas flagged are by the second limit alone. On three whole slides as they
are (SCCHN1-0394, BC2-0755 and BC3-0542), 3, 19 and 7 areas joined and the app flagged 18, 29 and 38
areas instead of 16, 23 and 36.

**Edges of the tissue.** An agent trying the app saw sharp tissue at a slide's edge flagged as
out of focus. Two causes: the first cut-offs for blur over a whole area were too near ordinary
tissue, and glass beside the tissue counted as dim and dull. The cut-offs moved, and blocks of
glass and those next to them no longer count for blur or for a dim patch.

## In the app

- `strictness.py` prints the cut-offs behind **lenient**, **standard** and **strict**, and what
  each flags.
- `parity.py` compares the app's Rust rules with `rules.py` on 160-odd areas of a slide. The
  largest difference was under 0.0001.

## Run it

```sh
export MXIF_BENCH=/tmp/mxif-bench        # about 5 GB
pip install numpy scipy scikit-image tifffile imagecodecs pillow h5py torch

python fetch.py                          # reads the parts it needs, not all 57 GB; about an hour
python make.py                           # the brightness of each slide
# models.tar.gz from https://zenodo.org/records/12699470 (2.4 GB), unpacked
for s in $(python -c 'import remote; print(*[s["slide"] for s in remote.SLIDES])'); do
  python qualifai.py MODELS_DIR $s       # 4 to 8 minutes a slide on 4 processor cores
done
python score.py                          # writes results/scores.json

python strictness.py
python wide.py                           # two minutes
python far.py                            # a minute and a half
cargo build --release -p patina-phi --example multiplex_qc_area
python parity.py ../../target/release/examples/multiplex_qc_area

python review.py make review.html        # 100 areas for a specialist, without saying which are which
python review.py score ANSWERS.csv
```

## Files

- `slides.json` lists the slides and the halves. `remote.py` reads parts of a slide inside
  a zip on Zenodo.
- `fetch.py` finds the tissue and picks the areas. `damage.py` draws the faults, and
  `make.py` puts them on the areas. All choices are fixed by the slide's name.
- `rules.py` has eight simple rules. `qualifai.py` runs QUALIFAI's published classifiers in
  PyTorch. `score.py` sets the cut-offs and scores both.
- `strictness.py`, `wide.py`, `far.py` and `parity.py` are for the app: see above.
- `review.py` and `review.html` make the page for a specialist.
- `results/scores.json` has every number, slide by slide and rule by rule.
