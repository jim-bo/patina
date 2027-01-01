# The data catalog

**Built.** Designed 2026-12-15.
How it works today: [the datasets](../../docs/datasets.md) and
[how the catalog works](../../docs/reference/catalog.md).
Work: from [#71](https://github.com/jim-bo/patina/pull/71) to
[#85](https://github.com/jim-bo/patina/pull/85).

## Why

Public slides were a short list in the File menu, with no search. The window,
the command line and agents each needed the same way to find data and load it.

## Decided

- **Search shows only what Patina can load.** Datasets we know of but cannot
  open are a to-do list for us, not a card for the user.
- **One file for each dataset, in this repository, changed by pull request**,
  as the AWS Open Data registry does. Fields such as organ and stain come from
  controlled lists.
- **Never re-host the original files.** Patina reads each from its publisher.
- **The public site lists what it cannot open too** (2026-12-29), marked "Download
  required" or "Desktop app only", with the steps to get it. Hosting our own copy
  of the openly licensed ones was weighed and turned down for its cost.
- **A link from the site opens the dataset in the app** (2026-12-30),
  `patina://catalog/ID`. Any page can hold such a link, so it only shows a place:
  it never downloads, adds or changes anything.
- **The app sets up Aspera when asked** (2026-12-30), for the Cancer Imaging
  Archive's sets that come no other way. It runs the usual install commands for
  the person's own account, after saying what they install. Patina still ships
  nothing of IBM's.
- **Versions are new lock files, never edits.** A retired entry keeps its date
  and its reason.
- **Outlines, cells and maps are entries of their own**, laid over a dataset.
  They are credited to their maker and read-only.
- **One load plan, three ways in.** The window, `patina catalog load` and the
  MCP tools build the same plan, so they give the same result.
- **Agents may load what they plan without asking.** Patina shows a notice with
  the agent's name and a Stop button. A download still has to fit on the disk.
- **No PHI check by default.** The publishers removed identifying details
  already. A tick box scans at load.

## Borrowed

One file per entry from the AWS registry, versions as new rows from
Bioconductor's hubs, a compact index with tables on demand from the Imaging
Data Commons, and Croissant as the export format.
