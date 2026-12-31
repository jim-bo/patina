# All of HTAN's images and clinical data

**Partly built.** Designed 2026-12-27.
How it works today: [the datasets](../../docs/datasets.md),
[reading Synapse](../../docs/reference/catalog.md) and
[patient data](../../docs/reference/clinical.md).
Work: [#649](https://github.com/jim-bo/patina/pull/649),
[#653](https://github.com/jim-bo/patina/pull/653),
[#659](https://github.com/jim-bo/patina/pull/659),
[#664](https://github.com/jim-bo/patina/pull/664),
[#994](https://github.com/jim-bo/patina/pull/994) (the General Commons images).

## What there is

Every released image of the Human Tumor Atlas Network is open access. None needs
a formal request.

| Source | What it holds | Files | In Patina |
| --- | --- | --- | --- |
| Imaging Data Commons | Five collections, 69 patients | 259 slides | Yes |
| Synapse | Electron microscopy, Visium, Xenium, cell tables | About 151,000 | 254 images and 22 stacks |
| NCI General Commons | The main images of all 14 atlases, 1,495 patients | 27,122, roughly 37 TB by estimate | 7,288 images, 36 TB: [how](../../docs/reference/catalog.md#ncis-general-commons-general-commons) |

Synapse needs a free account of the person's own. The General Commons was thought
to; its open files turned out to need none. Most of its other files are single
camera fields, tables and channel lists, not images to view.

## Decided

- **Clinical tables first, then images.** The tables need no account.
- **List everything, and fetch a slide when someone opens it.** Patina does not
  copy the collection.
- **Everyone uses their own account** with a source that needs one.
- **Only what opens is listed.** Every General Commons image was opened once.
- **No diagnosis for Duke.** The source's two lists disagree for 481 of 598 patients.
- **Copies for three centres.** HTAN's portal has the 104 patients the General Commons
  lacks (Boston, Dana-Farber, Vanderbilt), but its files can't be fetched. Dated
  copies are in the repository, with the grades of Boston's biopsies:
  [how](../../docs/reference/clinical.md#copies-kept-in-patina).
- **Patients join on HTAN's own number.** Matching through a paper's numbers
  failed for one centre; the published tables match all 69.

## Left

- 74 Stanford images: 42 whose staining rounds can't be told apart, and 32 TIFFs
  with four samples per pixel.
- Marker names for 229 images, which the source keeps in separate tables.
- The General Commons images on patina.bio: a browser can't read them directly.
- Two formats without a reader: `.tif.zstd` (MERFISH) and `.mcd` (imaging mass
  cytometry).
- Synapse images on a server.
- The electron microscopy stacks in the browser and on a phone, set aside for now
  ([#665](https://github.com/jim-bo/patina/issues/665)).
