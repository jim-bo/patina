# Quality checks for whole multiplex slides

**Started.** Designed 2026-12-29. Steps 1 and 2 are built as a benchmark; nothing is in
the app, and the later steps are not agreed.
The benchmark and its scores: [e2e/mxif-qc-benchmark](../../e2e/mxif-qc-benchmark/README.md).

Patina's slide QC works on H&E. A multiplex immunofluorescence (mxIF) slide can be
spoiled in other ways: one stain fails while the rest are fine, antibody clumps look
like cells, debris glows in several bands. Today people find these by eye and mask
them by hand. The aim is a report for each slide that says, marker by marker, what
can be used, what can't, and what a person should look at.

## Steps

| Step | What it adds | Status |
| --- | --- | --- |
| 1. A public test set | Whole slides from several cancers, with drawn faults and areas that people excluded | Built. A specialist has not judged the areas yet |
| 2. Score what exists | Simple rules and QUALIFAI on that set | Built |
| 3. A detector of our own | Only for faults that step 2 misses | Not agreed |
| 4. In the app | Outlines and a report for each marker, on one slide and on many, with Undo | Not agreed |

It is finished when all of [the list for new methods](../../docs/new-methods.md) is.

## Decided

- **Existing methods first.** A detector of our own is worth building only for what
  rules and QUALIFAI miss.
- **Whole slides, not chosen regions.** In a trial on 13 public slides, a detector that
  had learned only from regions picked for being good flagged 27% of the rest of the
  slide instead of the intended 5%.
- **Cut-offs come from other slides.** Setting them on the slide being scored, from a
  copy known to be clean, gives numbers no real slide could reach.
- **Slides are split, never areas.** Areas of one slide look alike.
- **Drawn faults are not enough.** They have exact answers, but a method can do well on
  them and miss the real thing. Areas that people excluded are scored next to them.
- **An unsure area goes to a person.** The report never excludes tissue by itself.

## What the first scores say

On five slides kept aside, rules and QUALIFAI together flag 85% of drawn blur, over 90%
of fibres and glowing debris, and under 5% of ordinary areas. They miss drawn folds, dim
patches, antibody specks and a failed marker, and most of what operators outlined. So:

- **Blur and debris need no detector of our own.** Use QUALIFAI and the rules.
- **Folds and marker-by-marker faults are the gap**, and what step 3 would be for.
- **Cut-offs must be set for each lab.** At its own cut-off QUALIFAI flags four in ten
  ordinary areas.

A specialist's judgement of 100 areas comes before step 3: without it nobody knows how many
of the outlines are faults.

## The public data

[IMMUcan's multiplex slides](https://zenodo.org/records/12699335) (CC BY 4.0): ten whole
slides, five cancers, six markers with a nuclear stain and autofluorescence, stained in
one round. Their operators outlined what they left out of the analysis. The
outlines don't say why, and
[the paper](https://doi.org/10.1016/j.crmeth.2025.101170) says tissue types were outlined
as well as faults, so an outline is a hint, not an answer.

No other public set of whole multiplex slides with people's quality outlines was found.

## Turned down

- **A large general model as the detector.** Nothing published shows that one finds these
  faults, and it would need a graphics card for each slide.
- **Checking only the nuclear stain**, as most published detectors do. A failed marker
  doesn't show there.
