# Clean names for published datasets

**Built.** Designed 2026-12-22.
How it works today: [Dataset mappings](../../docs/reference/mappings.md).

## Why

ORION's channels are called `06_CD68_Argo535`, and its groups "Immune 1". Its
cell table spells the same markers differently, so 18 of 19 channels found no
measurements and could not be gated.

## Decided

- **A mapping file for each dataset** says how published names become clean ones.
  The image files never change, and the published name is one hover away.
- **An agent drafts, and cites a source for each value. A person approves.**
- **Three layers, the most specific wins:** shared lists of markers and labels,
  the dataset's file, then a change made in one project.
- **Gates and saved views point to a marker's fixed id**, not to its name on
  screen, so renaming breaks nothing.
- **Channel fields follow the Human Tumor Atlas Network's table**, which carries
  the MITI reporting standard.

## Labels need more care than channels

The same word means different things in different datasets. "Epithelial" covers
only non-neoplastic cells in PanNuke, and healthy and neoplastic ones together
in Lizard. Renaming all of them to one list would corrupt comparisons without
anyone noticing. So a label keeps its published name and gains four facts:

- **kind:** region, cell, point or whole slide;
- **standard term**, from the Cell Ontology or the NCI Thesaurus;
- **fit:** exact, broader, narrower or close;
- **maker:** a pathologist, a model or a tool.
