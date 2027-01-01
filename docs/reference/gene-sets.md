# Gene sets for spatial runs

A panel has hundreds to thousands of genes, and a person who opens a run has to know which to
look at. A **gene set** is two to five genes worth seeing together, each in its own colour, taken
from a published study. It does for a spatial run what a channel group does for a multiplex image.
[Gene sets from papers](../xenium.md#gene-sets-from-papers) says how to use them.

## Where the files are

`catalog/gene-sets/<dataset>.toml` holds the sets of one dataset's paper. They are built into
Patina. `paper-<name>.toml` holds those of a paper whose own data is not in the catalog, for cancers that had no set.
A new file reaches people with the next release or deploy. **Merging a change to a file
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
needs = [["CD14", "CD163"], ["P2RY12", "TMEM119", "CX3CR1"]]
about = "Macrophages (CD14, CD163) and microglia (P2RY12, TMEM119, CX3CR1)"
```

- `dataset` is left out in a `paper-` file. Its `also` says which runs the sets are for.
- `also` without `slides` means every run of that dataset.
- `slides`, at the top, names the runs that are the paper's own when not all of the dataset's are.
- `genes` are in the order of their colours: pink, yellow, blue, green, orange. A gene that the panel lacks
  takes no colour.
- `needs` is what the name promises: the panel has to have a gene of each list. Without it, *Vessels and immune cells*
  would be offered on a panel with no gene of vessels, and its immune cells taken for vessels.
- `about` says what each gene stands for or what the paper found. It has no full stop.
- `anywhere = true` on a set offers it on every run, whatever the tissue. Only immune cells and
  chemokines have it so far.
- `also` can name runs of a close relative of the cancer, such as another glioma. The heading over the sets
  says what was studied, so `tissue` has to be exact.

The tests check that each file is built in, each run is in the catalog, and each set has a name, two to
five different genes and an explanation.

## Which sets a run is offered

1. Those of its own paper.
2. Those of other studies of the same cancer or a close relative, from `also`.
3. Those for any tissue.

A run is known by the address it was fetched from, so one that was downloaded by hand has the last
kind only. Searching finds the sets of all studies, on any run. Genes are matched by their human symbols.
A gene that the panel lacks is left out and named. A set is not offered when the panel lacks more than half of its genes, or
all genes of one list in `needs`, and two sets that come down to the same genes are shown as one.

## How the first ones were chosen

They come from the open full text of each dataset's paper, where it has one. An agent picked genes that
the authors name together: to tell cells apart, in a figure of the tissue, or as a finding about it. A script then
checked that every gene is in the paper's text, and on the panel where the panel could be read. **No
pathologist or biologist has checked them.** The panels of six datasets could not be read
(`xenium-gbm-space`, `xenium-glioma-matrisome`, `xenium-hnscc-bintrafusp`, `xenium-medulloblastoma-nodular`,
`xenium-tnbc-stroma`, `xenium-gbm-niches`), nor those of `xenium-breast-xen-spat` and
`xenium-oropharynx-hpv`, so their sets may turn out smaller.

For cancers whose datasets have no paper, or one that names no fitting genes, an agent searched other published
papers and took the genes from their text in the same way: prostate, liver and kidney cancer, melanoma, neuroblastoma,
small cell lung cancer and bone marrow. Some of them studied tissue without cancer, and the heading says so. Where a gene is
well known from another kind of cell too, the set says so, which is not from the paper. None of the papers
searched had a set for cervical cancer.

To add a study, write its file and add it to the list in `crates/patina-core/src/gene_sets.rs`. Take the
genes from the paper, not from memory, and use the words of the
[pathology guide](https://github.com/jim-bo/patina/blob/main/crates/patina-app/claude-code/patina-pathology-language/SKILL.md).
