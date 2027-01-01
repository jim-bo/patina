# More IHC and multiplex sets in the catalog

**Partly built.** Searched and decided 2027-01-01. How it works today:
[the datasets](../../docs/datasets.md) and
[catalog sources](../../docs/reference/catalog.md#catalog-entries-schema-1).

## What there is

About 760 Zenodo and 1,480 BioImage Archive records were read, with Hugging Face,
Figshare, Synapse, The Cancer Imaging Archive, public Amazon storage and recent
papers. 58 sets of IHC or multiplex images stood out.

## Decided

- **List them all, host none.** A set the site can't stream is described on
  patina.bio with what it needs. The desktop app opens it.
- **A set with no stated licence is listed too.** The desktop app streams it from
  its publisher. patina.bio describes it and doesn't show its slides, as it
  already did for other such sets.
- **Say only what the source says.** No patient, marker or diagnosis is guessed
  from a file name.

## Built

11 sets, 2,090 slides, 20 TB at their sources. The largest is HANCOCK, with 322 IHC
tissue microarray slides of head and neck cancer. Three large CyCIF and Orion sets
from Harvard Medical School state no licence.

## Left

- The Harvard sets' licence, and the marker names of the melanoma images and the
  CyCIF images of colorectal cancer.
- HANCOCK's tumour outlines, clinical tables and maps of which core is whose.
- The other sets: more streamed from the BioImage Archive, colorectal IHC in
  two-file VSI slides (not tried), and sets that need an account.
- Multichannel Zeiss CZI files, which Patina can't read. They hold several large
  sets of kidney and lung cancer.
- Two other kinds of file without a reader: raw imaging mass cytometry (`.mcd`), and
  multiplexed ion beam imaging saved as a TIFF per channel.
