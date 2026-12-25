# Dataset mappings: clean channel, group and annotation names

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
| `catalog/lists/labels.toml` | The shared label list for annotations: a fixed id, the class shown, its colour, what one shape stands for and a standard term |
| `catalog/mappings/<dataset>.toml` | One dataset version: its channels, its groups, its annotation labels and the sources |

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

A row can also carry a `note`, shown on hover: sources that disagree, or a
part of a name nobody explains.

A channel with no antibody has a `role` (`autofluorescence`, `blank`) and,
where the marker's label would say too little, its own `label`
(`Blank (Argo 550)`).

### Datasets with several panels

Where the slides do not all have the same channels, the file lists its
**panels**: each set of published names, and the slides that have it.

```toml
[[panels]]
name = "Myeloid"
channels = ["NUCLEI", "TRYPTASE", "CD68", "CSF1R"]
slides = ["HTA9_1_19356", "HTA9_1_19357"]     # names in the catalog
about = "The paper's myeloid panel"
evidence = ["ihc"]

[[channels]]
source = "CD45"
panels = ["Myeloid", "Lymphoid"]              # left out: every panel
marker = "cd45"
clone = "H130"
evidence = ["files"]
```

A slide gets the rows of its own panel, and the groups whose markers that
panel has. So `CD45` can name one antibody on one panel and another
elsewhere, and two spellings of a marker (`KI67`, `Ki67`) can both become
`Ki-67`, as long as no slide has both. A slide with only part of a panel's
channels is taken for some other image and gets nothing.

## Annotation labels

The same word means different things in different datasets, so a published
label is never only renamed. A row says which entry of the shared list it is
shown as, how closely it fits that entry's standard term, and what it means
here:

```toml
[[labels]]
layer = "regions"                  # the layer's id in the catalog entry
source = "inflamed stroma"         # exactly as in the file
label = "inflamed-stroma"          # an id from the label list
fit = "narrower"                   # than the standard term: see below
meaning = "Tumour-associated stroma dense with lymphocytes: an area, not a count of cells"
evidence = ["data"]
```

**Kind** is in the shared list and says what one shape stands for:

| Kind | One shape is | Has a standard term |
| --- | --- | --- |
| `region` | an area of tissue | yes, from the NCI Thesaurus |
| `cell` | one cell or its nucleus | yes, from the Cell Ontology, or the publisher's own code |
| `spot` | one spot that is not one type of cell: an artifact, a clump | no |
| `cut-out` | a part taken out of another outline | no |
| `frame` | the area that was labelled | no |
| `other` | everything the other labels leave over | no |

**Fit** compares the published label with the standard term: `exact`,
`narrower` (a lymph node metastasis is one kind of malignant neoplasm),
`broader`, or `close`. Compare two datasets only where both labels fit the
same term.

`source = "*"` describes every shape of a layer that has no classes, such as
TCGA-UVM's nuclei. `was` names the class Patina gave the label before it had
a mapping, where that differed.

Labels that look alike stay apart. TIGER's `invasive tumor` is **Invasive
tumor** (standard term: Invasive Breast Carcinoma), because the set also has
**Tumor in situ**, and its `tumor-bulk`, one outline around the whole tumour,
is **Tumor bulk**. CAMELYON's `Tumor` does not say invasive, so it stays
**Tumor**. A label nobody mapped keeps its published name.

The layer's details in the app, and the layer at the top of the annotation
list on the web, show each class with its published label, meaning, term, fit
and sources. Agents get the same from `layers.list` and `layers.describe`.

Every shape keeps its published label in the GeoJSON property `catalogLabel`,
with its kind, term, code and fit, so they go along in an export:

```json
{"published": "inflamed stroma", "kind": "region", "system": "NCI Thesaurus",
 "term": "Stroma", "code": "C67387", "fit": "narrower"}
```

Shapes already in a project keep the classes they have. Their details show
the mapping where the class came from one label only. To take the clean
classes, add the layer again from the data catalog; that replaces the layer's
shapes and nothing else.

## How a slide gets clean channel names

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

## Drafting a mapping with an agent

The steps are the same in the app, on the web, on a server and at the command
line. An agent can do all of them but the last.

| Step | For a catalog dataset | In a project |
| --- | --- | --- |
| **Inspect**: every channel name, how many slides have it, the marker it looks like, the antibody the file records and what to look at twice | `patina catalog names ID`, or `catalog_channels` on a server | `mapping.inspect` |
| **Draft**: a file filled in from the marker list and the files | the same with `--draft FILE`, or `draft: true` | `mapping.draft`, without `text` to start and with it to save |
| **Check**: names not covered, unknown markers, two channels with one name, facts with no source, antibodies that differ from the file's record | `patina catalog mapping FILE --files`, or `catalog_check_mapping` | `mapping.check` |
| **Preview**: published and clean names side by side | the pull request | `channels.clean-names` |
| **Approve** | a person merges the pull request | a person approves it in the Channel names window |

**What an agent may write.** Every fact cites a source on its row. The source
`files` stands for what the image files record, which can be a clone or a
target but never what a marker shows or why it was chosen, so a check refuses
those with no other source. Every other source needs a link. What no source
supports goes in the row's `question`:

```toml
[[channels]]
source = "CK5P"
question = "Not in the marker list. The paper does not say what P stands for"
evidence = ["files"]
```

A row with a question keeps its published name until someone settles it. A
file in `catalog/mappings/` may not have any.

**Files get things wrong.** DICOM slides can record each channel's target,
clone, maker and catalog number, and a draft copies them. The check asks for a
note where a row departs from them. In HTAN-OHSU, `CD320NKP46` is not CD320:
the file records CD3, CD20 and NKp46 antibodies in one channel.

**In a project** the draft is kept with the slides it knows and changes
nothing on screen. The channel panel says "A draft of cleaner names is ready"
to people who may organise the project. **Review…** shows each name, its
sources on hover, notes, and the channels that are not settled. **Approve** is
a person's, for one slide or all of them, and Patina keeps who approved it and
when. An agent cannot approve or discard a draft, or write clean names as
plain metadata. Inspecting reads names and staining records, never pixels.

**Every night** the catalog check reads a few slides of each dataset with a
mapping (one of each panel) and warns about names the mapping does not cover.

## Private slides: saved panels

For your own slides the mapping stays with the project, on your computer or
your server. It never goes to GitHub. The draft, the check and the review sheet
are the same as above, with these differences.

**An approved draft is a saved panel.** The review sheet asks what to call it.
Approving it is for anyone who may organise the project, never for an agent.

**The next slides start from it.**

- In the same project, a slide with the same channels says "A saved panel fits
  these channels". Review it and approve.
- In another project, run **Use channel names from another project** (View menu,
  or Find anything). It looks through the projects you can open, takes the
  panel that has most of the slide's channels, and starts a draft from it.
- `mapping.draft` without `text` starts from the project's saved panels too.

A panel fits when it has at least half of the slide's channels, and three of
them where there are that many. Channels it does not have are marked "new". So
is a channel whose file records another antibody clone than the panel's, and
that one waits with a question. Reusing a panel copies it: a later change in
one project does not reach the other.

If an agent writes a new draft over approved names, the approved ones stay on
screen and stay a saved panel until a person approves the new draft. Discarding
it brings them back.

**A source needs no link.** "Panel sheet, version 3" is enough. The agent asks
for the panel sheet or antibody list, and what neither says stays a question.

**What an agent sees.** `mapping.inspect` gives channel names, what the files
record about each stain, slide ids and the annotation classes of the open
slide with their counts. It gives no slide names, shape names or descriptions,
and no pixels. Text is checked first for the shapes the [PHI check](../phi.md)
looks for: dates, accession and record numbers, phone numbers, e-mail addresses
and social security numbers.

- A channel name with one reaches the agent as `withheld-1`. The agent can use
  that word in a draft, and Patina puts the real name back when it saves it.
- An annotation class with one is counted and not named.
- A draft whose own words hold one cannot be approved until they are gone.

Two limits. The check knows shapes, so it does not notice a patient's name
written in letters alone. And it covers these mapping commands only: other
commands an agent may use, such as the slide list, show what the project holds.

## Adding a mapping

1. Read the channel names from the files themselves with
   `patina catalog names ID --draft FILE`. Read every slide: the names often
   differ between them.
2. Take dyes, antibodies and purposes from the paper or its tables, and cite
   them per row. Leave a field out rather than guess.
3. Add missing markers to the shared list.
4. Check it with `patina catalog mapping FILE --files`, list it in
   `crates/patina-core/src/mapping.rs` and run
   `cargo test -p patina-core mapping`.

For annotation labels, count the labels in every file of the layer, take what
each means from the dataset's own description, and look up the codes in a
release of the Cell Ontology or the NCI Thesaurus. Two tests hold the rows to
the catalog: every layer has labels, and every row names a layer it has.

Annotation labels are not drafted by these tools yet, and an export of the
label rows as SSSOM is planned and not built.
