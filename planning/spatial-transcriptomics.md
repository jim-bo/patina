# Spatial transcriptomics

**Goal:** Patina opens public spatial transcriptomics data of cancer and shows
which genes are found where, on the tissue image and beside the cells.

**Status, 2027-01-02:** the Mac app opens Xenium runs, and the data catalog
has the public ones of cancer: 80 datasets with 990 runs. Visium HD was agreed
on 2026-12-31 as the second platform, and its first steps are built: a run
folder opens with its cells and genes on the H&E, 13 runs are in the catalog,
and three open in the browser.
How it works today: [Xenium runs](../docs/xenium.md) and
[Visium HD runs](../docs/visium-hd.md).

## Decided

- **Xenium first, then Visium HD** (agreed 2026-12-31). Its steps and reasons are in
  [the design](designs/visium-hd.md). Visium spots, CosMx and MERSCOPE are on hold.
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
| 6. Every openly available cancer Xenium dataset in the [data catalog](../docs/datasets.md) | Done, Mac app only: 80 datasets, 990 runs. [Left out](../docs/reference/catalog.md#xenium-runs-xenium): those that need a sign-in, and those without an image or cells. 31 runs were opened, and their counts match the published files | [#648](https://github.com/jim-bo/patina/pull/648) |
| 7. A few runs in the browser, also on a phone: image, cells, and colours by any gene | Done: four small runs are on [patina.bio](https://patina.bio/app/#/catalog/xenium-10x) since 2026-12-27 | [#673](https://github.com/jim-bo/patina/pull/673) |
| 8. Sets of genes to see together, from the datasets' papers ([design](designs/gene-sets.md)) | Done in the Mac app and the browser: 73 sets from 29 studies. No specialist has checked them | [#1188](https://github.com/jim-bo/patina/pull/1188) |

## Not tried yet

- How smoothly a whole section moves on a real Mac: step 4 was measured on a
  cloud machine.
- Having a pathologist look at the results.

## Not agreed

- Adding a run to a project straight from the catalog, and catalog runs on a
  server.
- Whole sections of several hundred thousand cells in the browser: all outlines
  are downloaded at once, so they would have to be cut into areas first.
- All genes of a run on a Patina server. It keeps the cells and the genes someone
  coloured by, not the counts of the others.
- Single transcripts in the browser.
- Visium HD squares of 8 and 16 µm as a map by a gene
  ([step 4](designs/visium-hd.md#steps)).
- Visium spots, CosMx and MERSCOPE.
- A guided demo.
