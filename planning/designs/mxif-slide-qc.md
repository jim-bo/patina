# Quality checks for whole multiplex slides

**Started.** Designed 2026-12-29. Steps 1 to 4 are built: a benchmark, and two workflows in
the app ([manual](../../docs/multiplex-qc.md)). Step 5 is not agreed.
The benchmark and its scores: [e2e/mxif-qc-benchmark](../../e2e/mxif-qc-benchmark/README.md).

Patina's slide QC works on H&E. A multiplex immunofluorescence (mxIF) slide can be
spoiled in other ways: one stain fails while the rest are fine, antibody clumps look
like cells, debris glows in several bands. Today people find these by eye and mask
them by hand. The aim is a report for each slide that says, marker by marker, what
can be used, what can't, and what a person should look at.

**It is a starting point, not a certified method.** What counts as a fault depends on the
use: a research study can lose some tissue that a clinical test can't, and the reverse.
So Patina offers a workflow with sensible first settings and the means to check them, and
each lab sets, validates and signs off its own version. In the United States a clinical
lab that develops or changes a test has to
[establish its performance](https://codes.findlaw.com/cfr/title-42-public-health/cfr-sect-42-493-1253/)
before it reports results, whatever Patina has shown.

## Steps

| Step | What it adds | Status |
| --- | --- | --- |
| 1. A public test set | Whole slides from several cancers, with drawn faults and areas that operators excluded | Built |
| 2. Score what exists | Simple rules and QUALIFAI on that set | Built |
| 3. A workflow to adapt | The rules as a template, `mxif-qc`: which faults matter, for which markers, how strict, and what a person must decide | Built; QUALIFAI not yet |
| 4. Validation by the lab | A sample of the lab's own slides, judged by its own people, a report with ranges, and a locked version: the template `mxif-qc-check` | Built |
| 5. A detector of our own | Only for faults that labs find missed | Not agreed |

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

- **The settings, the rules and the report are signed together.** A run says "Checked by
  your lab" only while its settings and Patina's rules are those that were signed. Patina
  never says "validated" or "certified": that is the lab's word.
- **Limits come before results.** A lab sets what its check must reach when it sets the
  check up, and can't sign below that.
- **The judges are not told what was flagged.** Half of the areas they see are flagged,
  half are not, and the outlines are hidden wherever the slide is opened. Saving a slide is
  final, since the outlines are shown then.
- **At least five slides, and the report says how much hangs on one answer.** In a trial
  on three slides one changed answer took the share caught from 100% to 56%.
- **Rules first, QUALIFAI later.** QUALIFAI finds more blur and debris, but needs 2.4 GB of
  weights and minutes a slide. It fits better as an
  [outside method](../../docs/outside-methods.md), which the workflow could then name.
- **An area is also compared with its slide, for blur.** The rules compare the parts of an
  area with each other, so an area that was out of focus all over passed. Trying the same
  for dim areas and failed stains flagged too much ordinary tissue
  ([scores](../../e2e/mxif-qc-benchmark/README.md#faults-wider-than-an-area)).
- **Tissue far out of focus counts as tissue, and is flagged** (2026-12-29). It was taken for
  glass and left out without a word, the worst kind of miss for a quality check. It is told from
  glass by the coarse pattern of its nuclear stain, and from glowing drops and dirt by its
  brightness and autofluorescence.

## What the first scores say

On five slides kept aside, rules and QUALIFAI together flag 85% of drawn blur, over 90%
of fibres and glowing debris, and under 5% of ordinary areas. They miss drawn folds, dim
patches, antibody specks and a failed marker, and most of what operators outlined. So:

- **Blur and debris need no detector of our own.** Use QUALIFAI and the rules.
- **Folds and marker-by-marker faults are the gap**, and what step 5 would be for.
- **Cut-offs must be set for each lab.** At its own cut-off QUALIFAI flags four in ten
  ordinary areas.

No specialist has judged the areas, so these scores say where to start, not how well the
workflow does in a lab. The page of 100 areas stays as an example of a lab's own check.

## The public data

[IMMUcan's multiplex slides](https://zenodo.org/records/12699335) (CC BY 4.0): ten whole
slides, five cancers, six markers with a nuclear stain and autofluorescence, stained in
one round. Their operators outlined what they left out of the analysis. The
outlines don't say why, and
[the paper](https://doi.org/10.1016/j.crmeth.2025.101170) says tissue types were outlined
as well as faults, so an outline is a hint, not an answer.

No other public set of whole multiplex slides with people's quality outlines was found.

## Turned down

- **One central review by specialists, before anything else is built** (2026-12-29). It asks
  pathologists for hours with little in it for them, and its answer would hold for one use
  only: what is good enough for research may not be for a clinical test. A lab's own
  reviewers do a check their lab needs anyway. Labs that want to publish could pool theirs.
- **A large general model as the detector.** Nothing published shows that one finds these
  faults, and it would need a graphics card for each slide.
- **Checking only the nuclear stain**, as most published detectors do. A failed marker
  doesn't show there.
