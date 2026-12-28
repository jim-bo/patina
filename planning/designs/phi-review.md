# PHI review and blacked-out copies

**Built.** Designed 2026-12-14 (review) and 2026-12-22 (blackout).
How it works today: [review queues](../../docs/review.md),
[the PHI check](../../docs/phi.md), [PHI mode](../../docs/phi-mode.md).
Work: [#62](https://github.com/jim-bo/patina/pull/62),
[#63](https://github.com/jim-bo/patina/pull/63),
[#64](https://github.com/jim-bo/patina/pull/64),
[#198](https://github.com/jim-bo/patina/pull/198),
[#200](https://github.com/jim-bo/patina/pull/200),
[#203](https://github.com/jim-bo/patina/pull/203).

## Why

A flagged slide used to show boxes and no question to answer. One decision
covered the whole slide, a reviewed slide could never reach a finished state,
and nobody could see which slides were theirs.

## Decided: the review

- **Every finding is an item with its own answer.** The sheet asks about
  metadata, label, macro and marks on the slide, in that order.
- **A slide is finished by a sign-off**, not by the last click. Only a person's
  sign-off can clear a slide. A check or an agent can only flag.
- **A case is the unit people are handed.** Its slides share a label style and
  are released together.
- **"Unsure" sends the slide to a second person** instead of stopping the work.
- **A second check is optional**, for all slides or a sample, and can send a
  slide back with a note.
- **My work is the first page a reviewer sees**, not a project to browse.

These came from tools people review in all day (CVAT, Label Studio), which keep
apart who owns a task, what stage it is in and what each item needs. The first
version was made for PHI alone. It is now one of the
[workflow templates](workflows.md).

## Decided: blacking out

- **Solid boxes only.** Blurred or pixelated text can be recovered.
- **Every channel and every zoom level**, even if the writing shows in one.
  Published guidance asks for every level. Every channel is our own extension:
  no published procedure for multiplex images was found.
- **Boxes are widened by 3 pixels at each level.** Software that blends
  neighbouring pixels left up to 8% of the writing's contrast just outside a
  tight box in a simulation, and none 3 pixels out.
- **A blacked-out copy carries no label, macro or thumbnail.**
- **Patina reopens the copy and checks it**: zeros inside the boxes, everything
  else unchanged. A copy that fails is deleted.
- **A second person looks at every blacked-out copy**, with stretched contrast.
- **The file says where the boxes are, never what was there**, so that anyone
  measuring the image knows which zeros are real.
- **The copy keeps its format:** OME-Zarr stays OME-Zarr. This replaced an
  earlier choice of OME-TIFF for every copy.

Leaving the image out of a release is equally acceptable, and better when the
writing touches tissue that is needed.

## Left

See [what the PHI check does not do yet](../../docs/phi.md#not-yet) and the plan
for [PHI testing](../patient-data/phi-testing.md).
