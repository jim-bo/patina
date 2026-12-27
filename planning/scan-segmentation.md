# Outlining anatomy on scans

**Goal:** Patina outlines organs, bones, muscles and vessels on a CT, and later
tumours, with its own Rust code and models that anyone can use. The outlines
are for research, and Patina says that a model drew them.

**Status, 2026-12-27:** all seven steps are done. The Mac app and the
browser outline up to 117 structures on a CT, a server does so for a whole
project, and what is measured goes beside the patient data. No radiologist has
looked at the outlines in Patina.
How it works today: [Outlining anatomy](../docs/anatomy.md) and
[Measuring outlines](../docs/features.md).

## Decided

- **Start with TotalSegmentator's networks**, which know the whole body on CT.
- **Rust only, and few dependencies.** Patina's own code runs the networks, so
  there is no Python and no CUDA to install.
- **Patina hosts no models.** They come from their authors, with a fixed
  checksum.

## Steps

1. **Done: the engine, on the processor.** Both networks (1.5 mm and 3 mm), run
   from the command line. On ten public CT series at most 0.004% of voxels differ
   from the original.
2. **Done on NVIDIA: graphics cards.** Patina's own code was more than four times as fast as
   the Burn library and takes twice as long as PyTorch
   ([numbers](../docs/anatomy.md#how-it-works)). An Apple card is still to be
   measured, on a Mac.
3. **Done: "Outline anatomy" in the Mac app**, with volumes, undo, and the same for
   agents.
4. **Done: servers and the browser**, for one scan or every CT of a project. Not
   on a cluster yet.
5. **Done: features of any outline**, listed beside the scan, and on a server put
   in the tables of patients.
6. **Done: a workflow over a whole study**, on a server: a person checks the outlines
   before they are measured. Not on a cluster yet.
7. **Done: accuracy against outlines people checked**, on TotalSegmentator's 109 test
   scans: mean Dice 0.903, as its makers report. Weakest in children, in kidney
   cysts, and where a person has an extra vertebra
   ([numbers](../docs/anatomy.md#how-close-it-is-to-outlines-people-checked)).

Steps 3 to 6 follow the list in [Adding a method](../docs/new-methods.md).

## What is left of these steps

- Running on a cluster, for steps 4 and 6.
- The speed on a Mac's graphics card.
- Public scans that are streamed: a server can't outline them until the study is
  copied into the project.
- Accuracy on scans with thick slices, and of the fast network.

[Adding a method](../docs/new-methods.md#where-each-method-stands) keeps the
full list of what each method still lacks in the app.

## The lung CT study

`patina cohort` measures the outlined tumour of every patient in a study and
compares groups by survival and immune cells
([how it works](../docs/cohorts.md), [#603](https://github.com/jim-bo/patina/pull/603)).
It repeated a published study on the same public patients: the survival result
held up, the immune result did not. It has no screen in the app yet, and
its settings are for lung CT only.

## Not agreed

Proposed next steps, which need the owner's yes first.

- MRI, and tumours and nodules.
- Trying the lung CT grouping on patients the published study did not use.
