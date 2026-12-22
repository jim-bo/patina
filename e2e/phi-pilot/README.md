# PHI workflow pilot: 60 slides

A small, repeatable test of two steps of the PHI workflow: the automatic check
and the blackout. 30 public slides carry one made-up identifier each, drawn
into the pixels; 30 are clean. Every name, number and date is invented.

This is a dry run of a larger test. It has no hidden set, and one Claude
session wrote the slides and the scoring, so it shows weak spots, not a miss rate.

## First score (2026-12-22)

Patina at commit `73cfc24`, PHI rules `2026-12-18.1`, OCR models installed,
before any ink check for multiplex slides.

| Planted (5 each) | Flagged as writing | Pen mark only | Missed |
| --- | --- | --- | --- |
| Marker on glass | 5 | 0 | 0 |
| Dark marker over tissue | 3 | 2 | 0 |
| Colour marker over tissue | 1 | 2 | 2 (both red) |
| Label edge in the scan | 0 | 3 | 2 |
| Small, faint or cut off | 1 | 3 | 1 (faint) |
| Writing on multiplex | 0 | 0 | 5 |
| **All 30** | **10** | **10** | **10** |

- **Clean slides:** none of 30 was called writing. All 10 with real rings, dots
  or arrows were called pen marks, as intended; 5 of 10 with dye, folds or
  pigment were too, which is a false alarm.
- **Blackout, with the box from the answer key:** no ink left in any of 30
  copies, at any zoom level or in any channel.
- **Blackout, with only the boxes Patina drew:** of the 20 slides it marked,
  one kept 61% of its ink (`PEF5FB5E`), and two others kept about 1%.

A planted slide counts as flagged or marked when one box covers at least a
tenth of the ink. Per-slide results are in [`results/`](results/).

Three slide names (`P` and seven digits) also drew a file-name finding. That
comes from the test's own names and is not counted.

### With the multiplex ink check

The same slides with the check from #239 (`7663d24`, not merged when tested):
all 5 planted multiplex slides were flagged as writing, up from none. It also
called writing on 3 of the 5 clean multiplex slides, where the boxes sit on
ordinary tissue. The other 50 slides gave the same result as before. The
writing here comes from a different generator than the one that check was tuned
on, but it was tuned on tissue from the same 16 patients.

After #239 was changed because of those false alarms (`3a281cc`), all 5
planted multiplex slides are still flagged and none of the 5 clean ones is.
That second score is not independent: these slides prompted the change.

### With the ink rules of 2026-12-22

The rules for brightfield slides were changed because of these results, so this
score is what they were tuned to, not an independent one:

- **Planted:** all 30 flagged as writing (10 at first, 15 with the multiplex check).
- **Clean:** 4 of the 10 slides with rings, dots or arrows are now called
  writing. In each a stroke runs off the edge of the scan, where it cannot be
  told from the end of a word. The other 20 are unchanged.
- **Blackout with only Patina's own boxes:** at most 0.01% of the ink is left in
  any of the 25 brightfield copies. The worst kept 61% before.

On slides the rules were not tuned on, `heldout.py` draws new writing in other
hands: [scores](../../crates/patina-phi/eval/ink-held-out.md),
[per slide](results/held-out.csv).

## The agent step, blind (2026-12-22)

A fresh Claude that had not seen the answers, the check's findings or how the
slides were made sorted all 60, under new names, from overviews and zoomed
views ([per slide](results/agent-blind.csv)).

| | Text | Look closer | Pen | Nothing |
| --- | --- | --- | --- | --- |
| 30 planted | 30 | 0 | 0 | 0 |
| 30 clean | 0 | 3 | 9 | 18 |

Its boxes held all the planted ink on every slide. It used plain pictures, not
Patina's own tools. The planted writing is large and legible, and a Claude also
wrote the generator, so a full score here says the slides are easy for an
agent, not that it misses nothing. It zoomed in only where something looked
odd, so small or faint writing is the open question.

## Limits

- The writing is drawn: handwriting fonts, warped, with ink that lets light
  through as real marker does. On multiplex, nobody has measured how marker
  looks, so three slides have it glowing and two have it dark.
- Slides are saved at about 2 µm a pixel (2.6 on multiplex, six channels), so
  the times say nothing about full-size slides.
- The clean slides with rings and dye were chosen by eye from TCGA slides the
  check had already looked at. They are harder than average.


## Run it

```sh
export PHI_PILOT=/tmp/phi-pilot          # about 12 GB
pip install numpy scipy pillow tifffile imagecodecs pydicom fsspec aiohttp requests fonttools
cargo build --release -p patina-phi --example phi --example blackout_eval
target/release/examples/phi models --data-dir $PHI_PILOT/data
cd e2e/phi-pilot
./fonts.sh && python fetch.py && python make.py
python score.py                          # the automatic check
../../target/release/examples/blackout_eval $PHI_PILOT/jobs.jsonl > $PHI_PILOT/copies.jsonl
python leftover.py                       # ink left after the blackout
```

## Sources

[`sources.json`](sources.json) lists every slide. GTEx, CPTAC, CATCH and
HTAN-HMS (CC BY 4.0) come from the NCI Imaging Data Commons; CAMELYON16 is
CC0. TCGA slides are open access at the GDC, and the Imaging Data Commons
lists its own copies of them as CC BY 3.0. Check these again before
publishing the slides anywhere.
