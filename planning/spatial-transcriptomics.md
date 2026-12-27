# Spatial transcriptomics

**Goal:** Patina opens public spatial transcriptomics data of cancer and shows
which genes are found where, on the tissue image and beside the cells.

**Status, 2026-12-27:** the Mac app opens Xenium runs. The public cancer Xenium
datasets are being added to the data catalog.
How it works today: [Xenium runs](../docs/xenium.md).

## Decided

- **Xenium first.** Visium is on hold.
- **Public data decides what comes next.** Patina supports what can be
  downloaded and tested openly.
- **Counts are the instrument's own.** Patina shows them as they are, not
  normalised, and says so.

## Steps

| Step | Status | Work |
| --- | --- | --- |
| 1. Open a run's images | Done | [#616](https://github.com/jim-bo/patina/pull/616) |
| 2. Cells and gene counts, coloured by a gene | Done, Mac app only | [#623](https://github.com/jim-bo/patina/pull/623) |
| 3. Single transcripts as points | Done, Mac app only | [#630](https://github.com/jim-bo/patina/pull/630) |
| 4. A whole section: 699,110 cells and 109 million transcripts | Done: opens in about 10 seconds, and the counts of four genes match the published files | [#639](https://github.com/jim-bo/patina/pull/639) |
| 5. No false pen marks from the PHI check on Xenium images | Done, on nine test images: where ink can't be told from tissue, a person is asked to look | [#644](https://github.com/jim-bo/patina/pull/644) |
| 6. Every openly available cancer Xenium dataset in the [data catalog](../docs/datasets.md) | In progress | |

## Not tried yet

- How smoothly a whole section moves on a real Mac: step 4 was measured on a
  cloud machine.
- Having a pathologist look at the results.

## Not agreed

- Opening runs in the browser. A server keeps the cells and the genes someone
  coloured by, not the counts of the others.
- Visium, CosMx and MERSCOPE.
- A guided demo.
