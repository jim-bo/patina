# Outlining anatomy on scans

**Goal:** Patina outlines organs, bones, muscles and vessels on a CT, and later
tumours, with its own Rust code and models that anyone can use. The outlines
are for research, and Patina says that a model drew them.

**Status, 2026-12-27:** the first step is built. `patina anatomy` outlines 117
structures on a CT series and saves them as a DICOM Segmentation. The
[manual page](../docs/anatomy.md) says how to use it and how close it is to the
original tool.

## Decided

- **Start with TotalSegmentator's networks**, which know the whole body on CT.
- **Rust only, and few dependencies.** Patina's own code runs the networks, so
  there is no Python and no graphics library to install.
- **Patina hosts no models.** They come from their authors, with a fixed
  checksum.

## Steps

1. **Done: the engine, on the processor.** Both networks (1.5 mm and 3 mm), run
   from the command line.

## Not agreed

Proposed next steps, in this order. Each needs the owner's yes first.

2. Measure the accuracy against the outlines people drew on TotalSegmentator's
   test scans.
3. "Outline anatomy" in the app: a list of structures with volumes, undo, and
   the same for agents.
4. Run it on graphics cards.
5. Run it on a server and on Slurm clusters.
6. Use the outlines for tumour and organ features in
   [cohort studies](../docs/cohorts.md).
7. MRI, and tumours and nodules.
