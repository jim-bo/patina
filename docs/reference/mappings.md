# Dataset mappings: clean channel names and groups

Publishers name channels for their own pipeline: `06_CD68_Argo535` is the
sixth channel, the marker CD68 and the dye ArgoFluor 535. A **mapping** is a
file that says how Patina shows such names: `CD68` in the channel panel, with
the number, dye, antibody and purpose on hover, and where each fact comes
from.

A mapping changes only what is shown. The image file, the channel names read
from it and the published cell tables stay as they are, and every slide can
go back to its published names.

## Where the files are

| File | Holds |
| --- | --- |
| `catalog/lists/markers.toml` | The shared marker list: a fixed id, the short label, the full name, gene symbols and other spellings |
| `catalog/mappings/<dataset>.toml` | One dataset version: its channels, its groups and the sources |

Both are built into Patina, so a new mapping reaches people with the next
release or deploy. **Merging a change to a mapping is how it is approved.**

## The format

```toml
schema = 1
dataset = "orion-crc@2023.1"       # catalog id @ version
panel = "Why the authors chose these markers, in a sentence or two."
panel_evidence = ["paper"]

[evidence.paper]                   # sources, named once and cited by row
text = "Lin, Chen, Campton et al., Nature Cancer 2023"
url = "https://doi.org/10.1038/s43018-023-00576-1"

[[channels]]
source = "06_CD68_Argo535"         # exactly as in the file
marker = "cd68"                    # an id from the marker list
number = 6
dye = "ArgoFluor 535"
excitation_nm = 520
purpose = "Macrophages"
shows = "Macrophages"
evidence = ["table-s2"]

[[groups]]
name = "Macrophages"
source = "Immune 2"                # the published name it replaces, if any
markers = ["hoechst", "cd68", "pd-l1", "cd163", "ki67"]
colors = ["ffffff", "00ff00", "ff00ff", "ffff00", "007fff"]
about = "The authors' name for this set in their CRC04 story"
evidence = ["story-crc04"]
```

Rules the tests hold every mapping to: each marker is in the shared list,
each row cites a source that the file names, no two channels of a dataset
show the same name, and a group's markers are channels of the dataset. An
alias in the marker list is another spelling of the *same* target: CD45RO is
never an alias of CD45.

A channel with no antibody has a `role` (`autofluorescence`, `blank`) and,
where the marker's label would say too little, its own `label`
(`Blank (Argo 550)`).

## How a slide gets clean names

- **A slide newly loaded from the catalog** gets them at load, when the
  dataset has a mapping for that version. The groups become its
  [channel views](../multiplex.md#channel-views).
- **A slide already in a project** changes nothing by itself. The channel
  panel offers "Cleaner names are available" to people who may organise the
  project. **Review…** shows published and clean names side by side, with the
  sources, before anyone takes them, for one slide or for all the project's
  slides with the same channels.
- **A slide that has them** keeps its own copy. When the mapping changes, the
  panel offers the newer one in the same way.

On a Patina server, slides that were added by hand and never read have no
stored channel names, so "all the project's slides" there means those loaded
from the same catalog dataset; others are taken one at a time.

The offer matches on the channel names themselves, so it also covers a copy
of a public image added from disk.

The command is `channels.clean-names` with `action` `preview`, `apply` or
`remove`. Agents may preview; only a person applies or removes.

Views that people saved stay, unless one has the same name as a group of the
mapping. Going back restores the published groups.

## What follows the clean names

- Figures, region images, the web viewer and the quick look show them.
- Gates keep working: they are carried from the old name to the new one.
- A channel finds its column in the published cell table by marker, not by
  exact spelling, so `CD8` finds `Cell: CD8a mean`. Eighteen of ORION's
  19 channels pair up this way; the blank channel has no marker to pair.
- Commands accept the published name and the clean one.

One thing to know: measuring compartments in Patina names its columns after
the channel shown. With clean names on, a new `Cell: CD68 mean` replaces a
published column of exactly that name on that slide's detections.

## Adding a mapping

1. Read the channel names from the files themselves, and check that every
   image of the dataset uses the same ones.
2. Take dyes, antibodies and purposes from the paper or its tables, and cite
   them per row. Leave a field out rather than guess.
3. Add missing markers to the shared list.
4. List the file in `crates/patina-core/src/mapping.rs` and run
   `cargo test -p patina-core mapping`.

Annotation labels, agent drafting and private datasets are planned next and
are not built.
