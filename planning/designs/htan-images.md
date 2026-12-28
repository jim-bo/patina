# All of HTAN's images and clinical data

**Partly built.** Designed 2026-12-27.
How it works today: [the datasets](../../docs/datasets.md),
[reading Synapse](../../docs/reference/catalog.md) and
[patient data](../../docs/reference/clinical.md).
Work: [#649](https://github.com/jim-bo/patina/pull/649),
[#653](https://github.com/jim-bo/patina/pull/653),
[#659](https://github.com/jim-bo/patina/pull/659),
[#664](https://github.com/jim-bo/patina/pull/664).

## What there is

Every released image of the Human Tumor Atlas Network is open access. None needs
a formal request.

| Source | What it holds | Files | In Patina |
| --- | --- | --- | --- |
| Imaging Data Commons | Five collections, 69 patients | 259 slides | Yes |
| Synapse | Electron microscopy, Visium, Xenium, cell tables | About 151,000 | 254 images and 22 stacks |
| NCI General Commons | The main images of all 14 atlases, 1,495 patients | 27,122, roughly 37 TB by estimate | Not yet |

Synapse and the General Commons need a free account of the person's own.

## Decided

- **Clinical tables first, then images.** The tables need no account.
- **List everything, and fetch a slide when someone opens it.** Patina does not
  copy the collection.
- **Everyone uses their own account** with the source.
- **Patients join on HTAN's own number.** Matching through a paper's numbers
  failed for one centre; the published tables match all 69.

## Left

- Reading the General Commons, H&E and multiplex first. Whether its images can be
  streamed is not known.
- Two formats without a reader: `.tif.zstd` (MERFISH) and `.mcd` (imaging mass
  cytometry).
- Synapse images on a server.
- The electron microscopy stacks in the browser and on a phone, set aside for now
  ([#665](https://github.com/jim-bo/patina/issues/665)).
