# Gene sets for spatial runs

A panel has hundreds to thousands of genes, and a person who opens a run has to know which to
look at. A **gene set** is two to five genes worth seeing together, each in its own colour, taken
from a published study. It does for a spatial run what a channel group does for a multiplex image.
[Gene sets from papers](../xenium.md#gene-sets-from-papers) says how to use them.

## Where the files are

`catalog/gene-sets/<dataset>.toml` holds the sets of one dataset's paper. They are built into
Patina, so a new one reaches people with the next release or deploy. **Merging a change to a file
is how it is approved.**

## The format

```toml
schema = 1
dataset = "xenium-gbm-cxcl12"             # the catalog id
paper = "Giordano et al. 2026"
url = "https://doi.org/10.1038/s41467-026-71362-7"
tissue = "glioblastoma"                   # what it is a study of

[[also]]                                  # other runs of the same cancer
dataset = "xenium-10x"
slides = ["Glioblastoma", "Glioblastoma, added genes"]

[[sets]]
name = "Macrophages and microglia"
genes = ["CD14", "CD163", "P2RY12", "TMEM119", "CX3CR1"]
about = "Macrophages (CD14, CD163) and microglia (P2RY12, TMEM119, CX3CR1)"
```

- `slides`, at the top, names the runs that are the paper's own when not all of the dataset's are.
- `genes` are in the order of their colours: pink, yellow, blue, green, orange. A gene that the panel lacks
  takes no colour.
- `about` says what each gene stands for or what the paper found. It has no full stop.
- `anywhere = true` on a set offers it on every run, whatever the tissue. Only immune cells and
  chemokines have it so far.

The tests check that each file is built in, each run is in the catalog, and each set has a name, two to
five different genes and an explanation.

## Which sets a run is offered

1. Those of its own paper.
2. Those of other studies of the same cancer, from `also`.
3. Those for any tissue.

A run is known by the address it was fetched from, so one that was downloaded by hand has the last
kind only. Searching finds the sets of all studies, on any run. Genes are matched by their human symbols.
A gene that the panel lacks is left out and named, and a set with fewer than two genes left is not offered.

## How the first ones were chosen

They come from the open full text of each dataset's paper, where it has one. An agent picked genes that
the authors name together: to tell cells apart, in a figure of the tissue, or as a finding about it. A script then
checked that every gene is in the paper's text, and on the panel where the panel could be read. **No
pathologist or biologist has checked them.** The panels of six datasets could not be read
(`xenium-gbm-space`, `xenium-glioma-matrisome`, `xenium-hnscc-bintrafusp`, `xenium-medulloblastoma-nodular`,
`xenium-tnbc-stroma`, `xenium-gbm-niches`), nor those of `xenium-breast-xen-spat` and
`xenium-oropharynx-hpv`, so their sets may turn out smaller.

To add a study, write its file and add it to the list in `crates/patina-core/src/gene_sets.rs`. Take the
genes from the paper, not from memory, and use the words of the
[pathology guide](../../crates/patina-app/claude-code/patina-pathology-language/SKILL.md).
