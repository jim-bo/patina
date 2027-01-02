# Outlines, volumes and radiomics on scans

**Showing outlines is built. Drawing volumes is open.** Designed 2026-12-24.
How it works today: [the slice viewer](../../docs/radiology.md) and
[measuring outlines](../../docs/features.md).
Work: [#404](https://github.com/jim-bo/patina/pull/404),
[#406](https://github.com/jim-bo/patina/pull/406),
[#411](https://github.com/jim-bo/patina/pull/411),
[#422](https://github.com/jim-bo/patina/pull/422),
[#471](https://github.com/jim-bo/patina/pull/471),
[#477](https://github.com/jim-bo/patina/pull/477).
Outlines made by a model came later:
[Outlining anatomy on scans](../scan-segmentation.md).

## Decided

- **Show the outlines that public scans already have, before drawing our own.**
  Of the catalog's 143 datasets from the Imaging Data Commons, 67 had some.
- **Who made an outline always shows.** Most of the volume is model output that
  nobody corrected, and a file's own label is not always right.
- **Everything published is offered, and what nobody checked waits.** Asked for on
  2026-12-30: outlines only software made are listed apart and read when turned
  on, in the browser as on the desktop. They used to be left out.
- **A mask belongs to its exact scan.** Shown over a sister scan, it says so.
- **Imported masks are never changed.** Editing one makes a copy.

## Rules for a volume

- **Use the spacing between slices, not their thickness.** One kidney scan has
  2.5 mm slices every 1.5 mm. Thickness would turn 832 mL into 1,387 mL.
- **One slice gives an area, never a volume.**
- **Two volumes compare only if they follow the same outlining rule**, such as
  whether dead tissue and cysts count.
- **Be careful with texture numbers.** They change with the reader and even more
  with the scanner's settings. Size holds up best.

## Open: drawing across slices

Not built, and to be agreed before it starts. Three words carry it: a *finding* is
one thing in a patient, an *outline* is its edge on one slice, and a *volume* is
worked out from its outlines.

1. Name the finding, and outline the first and last slices that show it, then
   some between.
2. Patina fills the slices between and shows them dashed. Correcting one makes
   it a drawn one. It never fills past the drawn ends.
3. The list says what a number rests on: "About 820 mL, 9 slices drawn, 71 filled
   in", or "Area, one slice".
4. An agent's outline is a suggestion until a person accepts it. "Accepted" and
   "checked by a radiologist" are recorded apart.

**About eight slices are enough to draw**, both ends included, whatever the size of
the tumour. This was tested on the public outlines of 105 kidney tumours, by
keeping some slices and filling in the rest:

| Slices kept | Tumours | Median volume error |
| --- | --- | --- |
| 3 | 105 | 34% too low |
| 5 | 105 | 9.7% too low |
| 8 | 89 | 3.6% too low |
| 12 | 70 | 1.7% too low |

The original plan also proposes a default rule for what counts as part of a tumour. It is
not on this page, because a radiologist should word and confirm it first.

Filling reads low, because it narrows the tumour towards its ends. The test took
the kept outlines as perfect, so it says nothing about how well people draw. A
radiologist should confirm the outlining rule.
