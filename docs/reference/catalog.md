# Public datasets: catalog, lock files and streaming

[Datasets in the catalog](../datasets.md) lists what is in it. This page explains
how it works.

Built in Phase 13a and 13b (first part). The design and the inventory of
public sources are in [public-datasets.md](public-datasets.md).

The Patina project hosts none of this data. Patina reads public datasets from
the buckets their publishers keep, streams slides from there with range
requests, and keeps a size-capped block cache on the person's own computer.
Nothing more is copied unless you ask for a [local copy](#keep-a-local-copy)
of a study, on your own disk or server.

## In the app

![The Data catalog searching by organ: filters on the left, the matches in the middle, the chosen one's summary on the right](../screenshots/data-catalog.png)

**File > Data catalog…** fills the window with the catalog until you close it
(**Close**, or Escape). The search box takes words and `facet:value` terms;
every word must appear somewhere in an entry (title, description, organs,
stains, contents, citation, source). The column on the left lists each
facet's values with how many datasets each would match; clicking one adds it
to the search, and the picks show as chips above the results that remove
themselves when clicked. A long list shows its first eight values and **Show
all**. Values of one facet are alternatives (`organ:eye organ:breast` is
either); different facets must all hold. The highlighted dataset's summary is
on the right: slides, scans, size, licence, organ, stain, how it loads, state,
licence note, citation, its homepage and its page in the knowledge base. Only
datasets Patina can load are in the catalog.

The filter and summary columns can be dragged wider. Below 1,000 points the
summary goes and a click on a dataset opens it; below 700 the filters move
behind a **Filters** button.

| Facet | Values |
| --- | --- |
| `loads` | `streams` (its slides stream), `download` (scans only, or files that must be copied) |
| `has` | the entry's `contents`: `slides`, `scans`, `region-annotations`, `cell-labels`, `slide-labels`, `masks`, `cell-tables`, `gene-counts`, `clinical`, `embeddings` |
| `organ` | the entry's own list, in lower case |
| `stain` | the entry's stains by family: `h&e`, `ihc`, `ish`, `multiplex if`, … (one marker is a word: `cd20`) |
| `modality` | shown as **Image type**: `brightfield`, `multiplex`, `spatial transcriptomics`, `ct`, `mr`, `pet` |
| `licence` | `open` (CC0, CC BY, public domain), `non-commercial` (any NC), `not-stated` (`NOASSERTION`), `other` |
| `access` | `open` (anyone can read it), `needs-access` ([your own account](#datasets-that-need-your-own-account), with the terms accepted) |
| `source` | Where the files are: `aws` (S3), `google` (GCS), `geo` (Gene Expression Omnibus), `zenodo`, `biostudies` (BioImage Archive), `figshare`, `10x`, `huggingface`, `synapse`, `general-commons` (NCI) |
| `state` | `loadable`, `verified`; `retired` entries only show when asked for |

**Open dataset** (or a double click) shows its slides, listed straight away
from the last lock file saved in the config folder under `catalog-locks/`,
else by listing the source (a second or so; **About this dataset > List the
source again** refreshes it). **‹ Data catalog** goes back to the search. The
table sorts by case, slide, label or size, filters by text and by the fields
in the column on the left, groups by case, and has a tick box per row; with
nothing ticked the actions apply to every row shown. **Open** streams one
slide into the viewer, by itself: it joins an open project only when you press
**Add to** beside the breadcrumb.

A dataset can also hold **CT, MRI and PET scans**, one row per DICOM series.
**Open** on a scan fetches its folder into
`<config>/catalog-files/<dataset>/scans/` (the slice viewer reads local
files), with progress and **Stop**, then shows it in the
[slice viewer](../radiology.md); opening it again uses the copy. A scan marked
*outlined* comes with [outlines others published](../radiology.md#outlines-published-with-a-scan);
`outlines:>0` finds them. Projects in
the app hold slides, so **Add** leaves scans out; [on a server](clinical.md#scans-in-a-project)
a project can hold them.

The bar at the bottom stays in view:

- **Add to** the open project or the slide library on this computer, the
  open server project, or a project (found or created by name) on any server
  you are signed in to. Slides stream from the source, so this copies
  nothing. Server adds run in the background with a progress bar, in batches
  through the same code as `patina catalog add`, and the outcome (added,
  already there, failed) shows in the bar. When the open project that was
  chosen is closed, the choice goes back to the slide library and the bar says
  so; open it again and it is the choice again.
- **Local copy** keeps the study, or the slides ticked, on a disk of yours:
  see [Keep a local copy](#keep-a-local-copy).

The same works from the command line and for agents:

```sh
patina s3://camelyon-dataset/CAMELYON16/images/normal_001.tif   # stream one slide
patina catalog list
patina catalog search breast has:region-annotations --facets   # facet values with counts too
patina catalog show orion-crc
patina catalog access hest-1k                         # can I read a dataset that needs an account?
patina catalog resolve camelyon16                     # writes camelyon16@2016.1.lock.tsv
patina catalog resolve camelyon16 --against catalog/locks/camelyon16@2016.1.lock.tsv
patina catalog fetch camelyon16@2016.1.lock.tsv annotations/tumor_001.xml --to data/
patina catalog fetch tcga-chol@2026-12-13.lock.tsv --all --filter DX1 --to data/   # space checked first
```

| Command | What it does |
| --- | --- |
| `catalog.browse` | Show the Data catalog (on one dataset with `id`, or with a search `query`) |
| `catalog.search` | Datasets matching a query, best first, and every facet's values with counts |
| `catalog.list` | Datasets: id, title, licence, terms, slides, size, source, organs, contents, state |
| `catalog.show` | One dataset, with its file rules and last resolve |
| `catalog.access` | Whether you can read a dataset that [needs your own account](#datasets-that-need-your-own-account), and what is missing |
| `catalog.resolve` | List the source, save the lock file, report drift since the last one |
| `catalog.slides` | Slides of a resolved dataset, with a filter |
| `catalog.open` | Stream a slide (`id` and `slide`, or `url`), or fetch a scan in the background and open it. A slide opens by itself, with an open project kept behind it |
| `catalog.section` | Go to another section of the stack the open slide belongs to, by `number` or by `step`; `catalog.next-section` and `catalog.previous-section` move by one |
| `catalog.add-open` | Add the slide `catalog.open` opened to that project, and show it there |
| `catalog.add-to-project` | Add a resolved dataset's slides (all, a `filter`, or named `slides`) to the open project, streamed, with catalog info, a dataset per label and its annotation layers |
| `catalog.add-layer` | Put a dataset's annotation layers on the project's slides from it (see below) |
| `catalog.keep-copy` | Keep a [local copy](#keep-a-local-copy) of a study, or of chosen slides, downloading in the background |
| `catalog.copies` | The local copies: folder, state, files and bytes done, what failed |
| `catalog.pause-copy` | Pause a copy's download, or carry on with it (`paused: false`) |

Resolving only reads the source's listing, so it is safe for agents.

`catalog.add-to-project` (the dataset page's **Add** button, for this computer) records
what the lock says about each slide on its entry in the project, never in the
image file: key-values `Catalog` (id and version), `Case`, `Label`, `Stain`,
`Licence` and `Source file`, under the metadata source `catalog:<id>`. With
`group` on (the default) each slide also goes into a dataset named after its
label (`normal` becomes **Normal**), reusing a dataset of that name if the
project has one. Download-only slides are skipped and listed. Adding again is
safe: the same URL is the same slide.

### Datasets that need your own account

Some publishers ask each reader to sign in, or to accept terms first. The
catalog lists such a dataset with a **Needs access** chip, and its page has a
card with the steps. Patina can sign in to two sites: Hugging Face and
[Synapse](#synapse). For a dataset on Hugging Face, such as
[HEST-1k](https://huggingface.co/datasets/MahmoodLab/hest):

1. **Read and accept the terms** opens the dataset's page. You do this on
   Hugging Face, with your own account. Hugging Face may give your username and
   email address to the dataset's owners.
2. **Create a token** opens Hugging Face's form, filled in to allow only what
   Patina needs: reading gated repositories you have access to.
3. Paste the token in the card and press **Connect**. Patina asks Hugging Face
   whose it is and whether it can read the dataset, and says what is missing if
   it cannot. After accepting terms later, press **Check again**.

The list of files is public, so the slides show before you have access;
**Open**, **Add** and **Keep a copy** wait for it.

- **Where the token is kept**: in the operating system's credential store (the
  Mac's keychain). Where there is none, Patina holds it until you close it and
  writes it nowhere. It is never in a file, a log, a project or an agent's
  answer. **Disconnect** forgets it here; delete it on Hugging Face to cancel it.
- **Where it is sent**: only to the site it belongs to (`huggingface.co`, or
  `repo-prod.prod.sagebase.org` for Synapse). The site answers with a
  short-lived address on another host, and Patina reads the slide there without
  the token.
- **Scripts**: `patina catalog` uses the account connected in the app, else the
  token in `HF_TOKEN` or `SYNAPSE_AUTH_TOKEN`. `patina catalog access hest-1k` says whether you can read
  the dataset, and exits with an error if not.
- **Agents** can ask with `catalog.access`. They cannot accept terms or connect
  an account, and no command takes a token.
- **Servers refuse these slides**, the one on your own computer included,
  because a slide on a server is open to everyone in the project, whoever has
  accepted the terms. A server whose administrator turned on
  [people's own accounts](../server.md#slides-that-need-each-persons-own-account)
  takes them, and shows each to the people who have access and to nobody else.
- **Nothing on disk is locked**: a local copy, and the parts of slides in the
  stream cache, stay readable to anyone who can read your files. The dataset's
  terms still apply to them.

#### Synapse

Synapse, run by Sage Bionetworks, holds images of the Human Tumor Atlas Network
(HTAN) that are nowhere else in the open. Anyone can make a free account, and
these files ask for no other terms.

1. **Create a token** opens the page for tokens on Synapse, which asks you to
   sign in or make an account first. Allow **View** and **Download**, nothing
   else.
2. Paste the token in the card and press **Connect**. If you cannot read the
   dataset, the card says why.

| Dataset | Images | Opens |
| --- | --- | --- |
| `htan-em-overviews` | 21 electron microscopy overviews of breast cancer, 463 GB | Streams |
| `htan-em-stacks` | 22 stacks of electron microscopy sections of breast cancer, 36,051 sections, about 940 GB | Streams, one section at a time: [Go through a stack](#go-through-a-stack-of-sections) |
| `htan-visium-ovary`, `htan-visium-lung`, `htan-visium-wustl`, `htan-visium-vanderbilt` | 233 H&E images of the sections used for 10x Visium | From a local copy: each file is one full-size image, so streaming it would fetch nearly all of it |

HTAN names no licence for these files. Left out are 97 GeoMx slides that HTAN
lists but Synapse does not let an ordinary account download, and one overview
that is cut short at the source.

Servers refuse Synapse slides for now, also those with people's own accounts
turned on.

### Go through a stack of sections

Some tissue is imaged as a stack: hundreds or thousands of sections of the same
small block, one after another, each an image of its own. `htan-em-stacks`
lists each stack as one slide, the section in its middle. Open it, and a
control under the image says which section you see, such as **Section 1,263 of
2,525**:

- The arrows, or the keys `[` and `]`, go to the section before or after.
- The slider goes further. The section opens when you let go.

The place, the zoom and the display settings stay as you go. Each section is a
slide of its own in your slide library, so what you draw on one stays on that
one. Patina fetches a section when you go to it, 12 to 92 MB each.

Limits: adding a stack to a project, or keeping a local copy, takes only its
middle section. There is no view from the side or in 3D. The stacks are as the
source aligned them; the distance between sections is not stated reliably there,
so Patina doesn't show one. The control is in the desktop app only.

### Keep a local copy

![TCGA-CHOL with 6 of 11 chosen files on disk, the download's speed and time left, and Pause and Delete copy](../screenshots/local-copy.png)

Browse now, fill in behind: slides open straight away by streaming while the
study downloads in the background, and each one is read from your disk as
soon as its file is there. When it finishes, the whole study is on your disk
and its slides open without a network.

Some datasets can't stream, such as ACROBAT, whose slides are inside zip files.
Theirs open once they are downloaded, one by one as they arrive.

1. **File > Data catalog…**, then **Open dataset**.
2. In the **Local copy** row at the bottom, choose a **Folder…**: any folder
   on this computer or an attached drive. The row shows the size against the
   free space there, and the button works only when it fits with 1 GB to
   spare.
3. **Keep a copy**. With nothing ticked or filtered that is the whole study,
   including its scans, masks and annotation files; with slides ticked it is
   those slides and their annotation layers. Doing it again with other slides
   adds them.

The row then shows files and bytes done, the speed and the time left, with
**Pause** and **Resume**. A tick beside a size in the table marks a file that
is on your disk. You can open slides, add the study to a project, or close the
catalog meanwhile. The search page lists every copy under **Local copies**.

- **A slide stays the same slide.** A project goes on knowing it by its
  publisher's URL, so its annotations, detections, links, case and licence
  are untouched whether it is streamed or read from the copy. Slides already
  in a project change over too, an open one within about 20 seconds.
- **What you open comes first.** A slide opened while it still streams goes to
  the front of the queue. Three files download side by side.
- **Every file is checked** against the lock (size, then its checksum when the
  source gives one) before it is used. One that fails is tried four times,
  then named in the row; **Try again** repeats it.
- **It carries on by itself** after a lost connection, a restart of Patina or
  an unplugged drive, from the part of each file already there. A paused copy
  stays paused.
- **If the drive is away**, its slides stream again until it is back.
- **Delete copy…** asks first, then deletes the files Patina put there and
  nothing else in the folder. The slides stay in your projects and stream
  again. Agents can start and pause a copy but not delete one.

```sh
patina catalog keep tcga-chol --to /data/slides        # all of it; Ctrl+C and run again to carry on
patina catalog keep tcga-chol --filter DX1             # just those slides, in the last folder used
patina catalog copies                                  # what is kept, and how far along
patina catalog copies pause tcga-chol                  # or resume, or delete
```

The files are in `<folder>/<dataset id>/` under the publisher's own names, so
other programs can read them. Beside them, `patina-copy.tsv` lists what the
copy holds. The list of copies is `local-copies.json` in the settings folder.

`patina catalog fetch` is the plain download for scripts: it puts files in a
folder and Patina does not link them to the slides that stream.

**On a server** an administrator can keep a copy for everybody. The server
then reads those slides from its own disk, in every project that has them:

| Tool | Route | What |
| --- | --- | --- |
| `catalog_keep_copy` | `POST /catalog/{id}/copy` | keep the study, or the slides chosen with `slides`, `where` or `filter` |
| `catalog_copies` | `GET /catalog/copies` | every copy and how far along it is |
| `catalog_pause_copy` | `PATCH /catalog/{id}/copy` | pause it, or carry on |
| | `DELETE /catalog/{id}/copy` | delete its files |

Copies go to `<data dir>/catalog-copies` unless `folder` names another: a full
path, or a `loc://` address in a [storage location](../storage.md) that is a
shared folder (not a bucket). There is no screen for this in the browser yet.
The desktop app and the `patina serve` server on the same computer use each
other's copies.

### Annotation layers

![CAMELYON16 tumor_001 streamed from S3 with its two tumour contours, locked and credited to the CAMELYON pathologists](../screenshots/camelyon16-contours.png)

Some datasets come with labels their publishers (or others) made for the
slides. An entry lists them as **annotation layers**; the dataset page shows
each one with who made it and how many of the slides it covers, ticked, and
**Add** brings the ticked layers with the slides (to this computer or to a
server project). CAMELYON16's tumour contours are the first: 160 of its 399
slides have one ASAP XML file each.

Each layer file is fetched once into `<config>/catalog-files/<dataset>/`,
checked against the lock (size, then MD5), read, and added to the slide's
annotations as **locked** shapes, their classes named by the dataset's
[mapping](mappings.md#annotation-labels), which also says what each label
means and which standard term it fits. Each shape has the id
`catalog-<dataset>-<layer>-<n>`, the properties `catalogLayer`
(`camelyon16/tumour-contours`) and `catalogLabel` (its label as published),
and its maker as author. Adding a layer again replaces that layer's shapes and leaves every
other annotation alone, including your own on the same slide. If the slide is
open, the viewer picks the shapes up straight away.

| Command | What it does |
| --- | --- |
| `catalog.add-to-project` | also takes `layers`: ids to bring (default: all but those on request; `[]` for none) |
| `catalog.add-layer` | Put layers (`layers`, default all but those on request, unless there are no others) on the open project's slides from that dataset, matched by source URL, or only on named `slides` |
| `catalog.show` | lists the layers with their coverage, size and whether they come only on request |

A layer in the entry:

```toml
[[layers]]
id = "tumour-contours"          # lower case, digits and -; unique in the entry
title = "Tumour contours"
maker = "The CAMELYON16 team at Radboud UMC and UMC Utrecht, checked by breast pathologists"
role = "annotation"             # the lock rows that hold it, matched to slides by slide name
files = ""                      # start of their path, when several layers have this role
format = "asap-xml"             # asap-xml | geojson
becomes = "annotations"         # the only kind yet (detections, overlays and tables come later)
licence = ""                    # when it differs from the dataset's
description = "…"
```

#### Nuclei from the Imaging Data Commons (detection layers)

![TCGA-WC-A885 streamed from the GDC copy in tcga-2-open, with IDC's Pan-Cancer nuclei outlines on it as 176,866 detections](../screenshots/tcga-uvm-nuclei.png)

A layer can also come from somewhere other than the dataset's own files.
**TCGA-UVM** has a `nuclei` layer: every nucleus on 62 of its 80 diagnostic
slides, outlined by Stony Brook's Pan-Cancer segmentation model (Hou et al.,
*Sci Data* 2020, doi:10.7937/TCIA.2019.4A4DKP9U) and published by the
Imaging Data Commons as DICOM bulk annotations (Bridge et al. 2024,
doi:10.5281/zenodo.11099004; CC BY 4.0). Between 176,000 and 1.75 million
nuclei per slide, 12.7 GB for the 62.

- **Same slide, two copies.** IDC drew the outlines on its own DICOM copy of
  each GDC slide. The layer table matches them by slide barcode (IDC's
  `ContainerIdentifier` is the GDC slide name) and records the IDC copy's
  series and size. IDC converted the SVS files without resampling, so its
  pixel coordinates are the SVS's level-0 pixels; the level-0 size of all 62
  was checked against the SVS headers (2026-12-16).
- **They become detections**, not annotations: that many shapes belong in
  Patina's detection store, where the measurement table, classifiers, Explore
  plots and CSV/GeoJSON export use them like Patina's own. Each keeps its
  area as `Nucleus: Area µm^2`, and has the layer (`tcga-uvm/nuclei`) as its
  parent; the slide's detection runs record the source series, maker and
  licence. Adding the layer again replaces those detections and keeps any
  others on the slide. The open slide reloads them at once.
- **Fetched once.** Each slide's series (one `.dcm`, 50 to 610 MB) is fetched
  into `<config>/catalog-files/tcga-uvm/<series>/`, each file checked by its
  MD5, and kept; adding it again reads the copy there. Reading 177,000
  nuclei takes about 0.1 s.

**Thirteen more TCGA studies** have the same layer: BLCA, BRCA, CESC, COAD,
GBM, LUAD, LUSC, PAAD, PRAD, READ, SKCM, STAD and UCEC, 6,003 slides and
1.8 TB of files in all. Their slides stream from IDC, so the outlines go on
the very images they were drawn on. A test checks each one's image and size
against the entry's slides.

- **They come when asked for.** Tick **Nuclei** on the dataset's page, or name
  the layer (`"layers": ["nuclei"]`, or `patina catalog keep tcga-paad --layer
  nuclei`). Otherwise adding slides or keeping a copy leaves them out: all of
  TCGA-BRCA's are 238 GB. `on_request = true` in the entry says so.
- **The makers' own check comes along.** They sampled every slide of ten of
  these cancers, and marked 561 of the 5,022 as not acceptable. They did not
  check COAD, READ, STAD and UVM slide by slide, and say those outlines are not
  as good. The layer's details say which a slide is (**Checked**), from the
  list published with the outlines; it is the `check` column of the table.
- **Cells per mm².** The makers state where they looked: over the whole slide,
  in tiles of 4,000 by 4,000 pixels, without some of the narrow tiles left at
  its edges. `searched_tiles = 4000` in the entry says so, and lets Patina
  [count them per mm²](clinical.md#cells-on-slides) inside outlines. An outline
  that reaches past the last whole tile at the right or lower edge gets no
  density, nor does a slide the makers marked as not acceptable. A nucleus on
  the line between two tiles is in the data as two, so counts are slightly high.
  Slides that got their nuclei in an earlier version of Patina need the layer
  added again.
- **Very large sets are for your own computer.** The largest slide has 6.2
  million nuclei. Adding them to a project on your computer takes about 3 GB of
  memory, and as much again as the download (1.7 GB) in the project file. A
  server doesn't take the 155 slides with more than about 3.5 million: they are
  added without their nuclei, with the reason, before anything is downloaded.

The layer in `catalog/tcga-uvm.toml`:

```toml
[[layers]]
id = "nuclei"
title = "Nuclei (Pan-Cancer segmentation)"
maker = "Stony Brook University (Hou et al. 2020), converted to DICOM by the Imaging Data Commons"
role = "nuclei"
table = "tcga-uvm-nuclei.tsv"   # a layer table in catalog/tables: slide -> IDC series folder
format = "dicom-ann"            # DICOM Microscopy Bulk Simple Annotations
becomes = "detections"          # or annotations, for labels placed by hand
searched_tiles = 4000           # only where the makers state where they looked for cells
licence = "CC-BY-4.0"
```

The layer table comes from `scripts/make-idc-layer-table.py <collection>
<analysis result> <out.tsv>` (idc-index-data plus its `ann_index` and
`ann_group_index` tables): one row per annotation series with `series`,
`case`, `slide`, `size`, `annotations`, `graphic`, `image_series`, `width`,
`height` and `check`. `scripts/make-idc-entries.py` then writes the layer into
the entry of a collection that has such a table. The DICOM reader (`patina_slide::read_annotations`) takes 2D
annotations in explicit or implicit VR little endian: points, polylines,
polygons, rectangles and ellipses, single or double precision coordinates,
and per-annotation measurements. 3D (slide coordinate) annotations are
refused.

#### Tumour areas and lymphoid structures on TCGA slides (annotation layers)

Two groups outlined tissue on TCGA's diagnostic slides by hand and put the files
on Zenodo. Both are small, so they come with the slides:

| Layer | Slides | What it holds |
| --- | --- | --- |
| `tumour-outlines` | 10,096 in 24 studies | Areas of invasive tumour, outlined roughly by trained observers to pick tissue for models (Loeffler and Kather 2021, CC BY 4.0) |
| `lymphoid-structures` | 923 in TCGA-BLCA, KIRC and LUSC | Tertiary lymphoid structures, germinal centres and lymph nodes, looked for on the whole slide, with examples of other tissue (van Rijthoven et al. 2024, CC BY-NC 4.0) |

- **Where they come from:** the layer's `from` is what comes before each
  `series` in its table, here the record's address, and `series` names a zip
  archive and the file in it (`BLCA.zip#BLCA/<slide>.csv`). An archive up to 32 MB is
  downloaded once and kept while files are taken from it, so that adding hundreds of slides
  doesn't ask Zenodo for each.
- **The tumour files** (`format = "outline-csv"`) hold only points. Some also hold
  the square tiles QuPath cut from an outline, and join its rings without saying
  where one ends. Patina leaves out the tiles, specks of a few cells and slivers under 1% of the
  outline they were cut from, and splits the rings where the next point is far off. On files that have both, the
  rings cover what the tiles do within 5% for 98 in 100; the other 67 slides are
  not listed. Neither are 373 empty files.
- **A slide with no outline** was not necessarily free of tumour.

`scripts/make-slide-outline-tables.py <folder>` writes the tables, and
`scripts/make-idc-entries.py slide-outlines` the layers.

#### Cell types on bone marrow smears (annotation layers)

![A bone marrow smear with a box on each cell of a marked region, coloured by the cell type the experts agreed on](../screenshots/bone-marrow-cells.png)

The childhood leukaemia bone marrow smears (Höfener et al. 2025,
arXiv:2509.15895; CC BY 4.0) come with labels people placed, also as DICOM
bulk annotations. They are small, so they come with the slides:

| Layer | Slides | What it holds |
| --- | --- | --- |
| `labelled-cells` | 114 | 28,459 boxes, each with the type the experts agreed on: 49 classes |
| `unlabelled-cells` | 97 others | 16,346 boxes around cells nobody named |
| `regions` | all 246 | 815 areas chosen for labelling |

- **They become annotations**, locked, because there are at most 782 on a
  slide. The label of the DICOM annotation group is the published class, and
  `catalog/mappings/bonemarrowwsi-pediatricleukemia.toml` gives it a readable
  name and its standard term.
- **They are not a count of the smear.** Cells were boxed inside the marked
  regions, with some rare ones added from elsewhere.
- **One set of names.** The files also hold what each reader said in turn,
  before they agreed. Patina shows only the agreed names. 684 cells have none:
  their class is **No agreed label**.

These labels belong to the collection, not to an analysis result, so their
tables come from `scripts/make-idc-layer-table.py` with `-` and the series
description. The layers are in `LAYERS` in `scripts/make-idc-entries.py`.

### Per-cell tables (Orion CRC)

A dataset's own single-cell table can be a layer too: `format =
"cell-table"` reads the CSV MCMICRO's quantification writes (`CellID`, a
mean intensity column per marker, `X_centroid`, `Y_centroid`, `Area`,
`MajorAxisLength`, `MinorAxisLength`, `Eccentricity`, `Solidity`,
`Extent`, `Orientation`), one row per cell, in the image's level-0 pixels.
The table holds no outlines, so each cell is drawn as the ellipse its axes
and orientation describe (scikit-image's orientation: radians between the
row axis and the major axis). Cells become detections, with each marker as
`Cell: <marker> mean` (the names multiplex gating uses) plus `Cell: Area
px^2`, `Cell: Eccentricity` and `Cell: Solidity`. Orion CRC's tables have
role `cells` (`markers.csv` stays a `sidecar`), matched to the Orion image
by slide name:

```toml
[[layers]]
id = "cells"
title = "Cells (MCMICRO single-cell table)"
maker = "Lin, Chen, Campton et al. 2023 (...)"
role = "cells"
format = "cell-table"
becomes = "detections"
```

CRC33_01's table (223 MB) gives 443,514 cells; reading it takes a few
seconds. The ellipses line up with the Hoechst nuclei (checked on CRC33_01,
2026-12-18).

### Channel views from a Minerva story

Many multiplex datasets from the Human Tumor Atlas Network come with a
Minerva story, a web viewer page whose channel groups ("Overview",
"Immune 1": Hoechst, CD45RO, CD20, CD3e, PD-1, and so on) show the panel a
few markers at a time. An entry that names its story gets those groups as
one-tap **channel views** on each slide it loads (the Views row of the
channel panel; `channels.views` and `channels.view` for agents):

```toml
[views]
minerva = "https://labsyspharm.github.io/orion-crc/minerva/P37_S76_01-CRC33_01/index.html"
stain = "Orion 19-channel IF"   # only slides of this stain; leave out for all
```

The story is read once per load (its `index.html` or `exhibit.json`).
Views name markers, not channel numbers, so one story serves every case of
a panel: `CD45` finds `05_CD45_Argo555L`, `α-SMA` finds `20_SMA_Argo875` and
`Autofluorescence` finds `AF1`. A group with too few of its markers on a
slide (the story's H&E group on an immunofluorescence slide) is not shown.
If the story cannot be read the load goes on without views and says why.

A dataset with a [mapping](mappings.md) gets the mapping's channel names and
groups instead: the story's "Immune 2" is shown as "Macrophages", with the
published name on hover.

Importing a whole dataset as a project with cases (patients) on your own
computer still waits for the bulk import pipeline (Phase 12a). On a Patina
server it is one command, below.

### Large loads run in the background

An agent can load any amount from the catalog without asking first.
Streamed slides cost nothing to add; annotation layers can be large (the
TCGA-UVM nuclei are 12.7 GB, one ORION cell table is 634 MB). So layers a
person adds, and an agent's `catalog.add-to-project` or `catalog.add-layer`
with more than 20 MB of layer files, are fetched and added in the background
while the window stays usable. The slides themselves are added at once; the
call returns with `{"background": true, "job": …}` for the layers. The bar of
the Data catalog, or a strip across the top of the window while the catalog
is closed, shows the job ("Adding Nuclei to 62 tcga-uvm slides (started by an
agent)"), how much of the files is here, and **Stop**. `background: true` or
`false` overrides the rule.

| Command | What it does |
| --- | --- |
| `catalog.job` | the running job (`running`, `label`, `done`, `total`, `unit`), or the last one's `result` or `error` |
| `catalog.stop` | stop it, also in the middle of a file; what is done stays, and adding again picks up the rest |

When the job ends its outcome shows as a notice, and if the open slide got
shapes or detections the viewer reloads them. Downloads still check the free
space first.

## Onto a server: `patina catalog add`

```sh
patina serve &                                  # or any server, with --server URL
patina catalog add tcga-chol --wait             # project "TCGA-CHOL: cholangiocarcinoma"
patina catalog add tcga-uvm --project "TCGA-UVM" --filter Diagnostic
```

It resolves the dataset (or reads `--lock FILE`), creates the project when
none has that name, and registers the slides in batches of 25 through
`POST /projects/{p}/slides/register`: each slide is the lock's `s3://` URL,
named by its slide name, with its case (the `Case` key-value) and the
`Catalog`, `Label`, `Stain`, `Licence` and `Source file` key-values under the
metadata source `catalog:<id>`, linked to a dataset per label. Nothing is
downloaded: the server streams each slide from the publisher's bucket
through its own block cache. Adding again reuses the slides already there.

It signs in with `PATINA_TOKEN`, else the token `patina serve` keeps in the
settings folder. Registering a URL rather than a file under `--slides` needs
an administrator (the one account of `patina serve` is one), since the
server fetches it.

### PHI: not checked unless asked

A public dataset's slides were released by their publisher, so loading them
does not run the PHI check (it would flag every TCGA slide for its Aperio
header and spend about 4.7 s a slide streaming it). They get the PHI state
**`public_source`** instead, which counts as released, as `no_findings`
does, and records who added them and from which dataset. To check them
anyway:

| Where | How |
| --- | --- |
| Data catalog window | tick **Scan for PHI as they load** beside Add |
| `catalog.add-to-project` (desktop, `patina-desktop` MCP) | `phi_check: true`; on this computer the check runs as each slide is added, on a server project the server runs it |
| `patina catalog add` | `--phi-check` (`--wait` then waits for the checks) |
| `register_slides` (`patina-server` MCP) and `POST /projects/{p}/slides/register` | `source: "catalog:<id>"` with `phi_check: true` |

The rules, in `patina_core::setup`:

- Only a slide streamed from a bucket or the web (`s3://`, `gs://`,
  `https://`) can be `public_source`. A file on this computer or under the
  server's slide folders is checked as before, whatever source the request
  names.
- Nobody sets `public_source` by hand, agents and people alike; it is set
  only as the slide is added, and never over a state already set.
- The PHI check can still run on such a slide later (Review > Check for PHI,
  `phi_check`): a finding makes it `flagged`; finding nothing leaves it
  `public_source`.

## Plan before you load: `catalog.plan`

`catalog.plan` (`catalog_plan` over `patina-desktop` MCP) takes the same
arguments as `catalog.add-to-project` and says what the add would do without
doing it:

```json
{"id": "tcga-uvm", "target": {"kind": "project on this computer"},
 "slides": 2, "cases": 1, "datasets": {"Diagnostic": 1, "Frozen": 1},
 "stream_bytes": 767066266, "copied_bytes": 0, "download_only": [],
 "layers": [{"id": "nuclei", "becomes": "detections", "slides": 1,
             "bytes": 49723062, "bytes_to_fetch": 49723062}],
 "fetch_bytes": 49723062, "free_bytes": 31473242112, "fits": true,
 "phi": {"check": false, "state": "public_source"}}
```

Slides stream, or are read from a [local copy](#keep-a-local-copy), so adding
them copies nothing; layer files are fetched into the
settings folder, and `fits` compares what is still to fetch (plus 1 GB
spare, as `patina catalog fetch` keeps) with the free space there. An agent
can load any size from the catalog (no approval step); the plan is how it
sees what that means first.

## On a server: the catalog over `/mcp`

A Patina server has the catalog too: the entries built into it plus any TOML
files in `<data dir>/catalog`. An agent connected to `patina-server` finds and
loads datasets with the same answers the desktop gives (both use
`patina_catalog::api`):

| Tool | Route | What |
| --- | --- | --- |
| `catalog_search` | `GET /catalog?q=` | loadable datasets that match, with facet counts |
| `catalog_describe` | `GET /catalog/{id}` | licence, citation, files, layers and slide totals |
| `catalog_slides` | `GET /catalog/{id}/slides?where=&filter=&limit=` | the slides with their fields, and field facets |
| | `GET /catalog/{id}/croissant` | the dataset as [Croissant](#croissant) JSON-LD |
| `catalog_plan` | `POST /projects/{p}/catalog/{id}/plan` | what a load would do (as `catalog.plan`) |
| `catalog_load` | `POST /projects/{p}/catalog/{id}/load` | load slides and layers into the project, as a job |

`catalog_plan` and `catalog_load` take `slides` (names or keys), `where`,
`filter`, `layers` (ids; all but those on request when left out, none when `[]`) and `phi_check`.
The load is a server job (`catalog_load`): `job_status` follows it and
`cancel_job` stops it between slides. It registers the slides 25 at a time
as `patina catalog add` does (case, a dataset per label, the catalog's
key-values under `catalog:<id>`; slides already in the project are reused),
then puts the layers on them with the same code as the desktop
(`patina_catalog::layers_onto`): outlines become annotations, IDC nuclei
become detections. The job's result counts what was added and lists each
layer's slides and shapes; the audit log keeps it as `catalog_load`.

- **Who may load**: anyone who may organise and annotate in the project,
  not only administrators. The slide URLs come from the server's own
  catalog, not from the caller, so they need not be under the server's
  slide folders. `register_slides` with a URL still needs an administrator.
- **Locks**: the first `catalog_slides`, `catalog_plan` or `catalog_load`
  of a dataset lists its source and keeps the lock in
  `<data dir>/catalog-locks`; later calls use that lock. Layer files go to
  `<data dir>/catalog-files/<id>`, and the plan's `fits` is about the
  server's disk there.
- **PHI**: as everywhere, not checked unless `phi_check` is true; the
  slides become `public_source`.
- **Datasets that need an account** are listed but not loaded, planned or
  copied, for anyone: see
  [Datasets that need your own account](#datasets-that-need-your-own-account).

## Keeping the catalog healthy

Publishers move, rename and remove files, so a dataset that loaded last month
may not load today. A nightly workflow,
[catalog.yml](https://github.com/jim-bo/patina/blob/main/.github/workflows/catalog.yml),
runs `patina catalog check` over every entry not retired:

```sh
patina catalog check --locks catalog-locks --report health.md --json health.json --tries 4
patina catalog check tcga-uvm --probes 5 --no-open    # one dataset, no open
```

For each dataset it:

1. lists the source afresh (a new lock) and compares it with the lock kept
   from the last run in `--locks`, then keeps the new one;
2. compares the slide count with the entry's `slides`;
3. reads the first 16 bytes of `--probes` slides (default 3: first, middle,
   last) and checks each file's size against the lock;
4. opens the first slide as Patina streams it (skip with `--no-open`);
5. counts the slides each annotation layer covers;
6. reads the channel names of a few slides, one of each panel, where the
   dataset has a [mapping](mappings.md).

Archives drop a connection now and then. With `--tries 4` a dataset that has an
error is checked again after 1, 2 and 4 minutes, and only the last answer counts.
A host that sends nothing for a minute counts as one that dropped it.

**Errors** fail the run: a source that cannot be listed or lists no slides, a
slide that cannot be read or has changed size, a slide that will not open, a
layer that covers no slides, an entry with no licence. **Warnings** are for a
person to look at: files added, removed or changed since the last run (the
first 20 of each are listed), a slide count that moved, or a channel name the
mapping does not cover. The report
(`health.md`) goes to the run's summary; the report, the JSON, the locks and
a Croissant file per dataset are kept as the run's artifact, and the locks
are cached for the next night's drift check.

A dataset that [needs an account](#datasets-that-need-your-own-account) is only
listed, unless `HF_TOKEN` (or `SYNAPSE_AUTH_TOKEN`) holds a token that can read it: steps 3, 4 and 6 are
left out, and the report says so.

The first run, 2026-12-16 from the cloud container: all 8 datasets ok (1,504
slides, 5.7 TB at their sources) in 19 s.

## Croissant

[Croissant](https://mlcommons.org/croissant/) is MLCommons' JSON-LD format
for describing machine-learning datasets; Hugging Face, Kaggle, OpenML and
`mlcroissant` read it. Any catalog dataset can be written as Croissant 1.0:

```sh
patina catalog croissant camelyon16 --lock camelyon16@2016.1.lock.tsv -o camelyon16.json
```

or `GET /api/v1/catalog/{id}/croissant` on a server (with its files once the
server has resolved the dataset). Without a lock the files are described by
the entry's rules (a `cr:FileSet` per rule, its pattern as a glob); with one,
every slide is a `cr:FileObject` with its URL, size and MD5 (or a
`cr:FileSet` when the source gives no checksum, as for IDC's DICOM series),
and a `slides` record set lists each slide's case, name, label, stain and
file. Licence, citation, version, homepage and terms come from the entry.
Every URL is the publisher's. The CAMELYON16, CPTAC-OV
and TCGA-UVM files load in `mlcroissant` 1.0 (warnings only: versions that
are not semver and no `datePublished`).

## Catalog entries (schema 1)

One TOML file per dataset in [`catalog/`](https://github.com/jim-bo/patina/tree/main/catalog), compiled into the
app. A group can keep its own entries (for example its hospital bucket) in
`<config>/catalog/` or a folder named by `PATINA_CATALOG` or
`patina catalog --catalog DIR`; an entry with the same id replaces the
built-in one.

After changing a built-in entry, update [the list of datasets](../datasets.md)
with `PATINA_UPDATE_DOCS=1 cargo test -p patina-catalog --test datasets_page`;
a test fails while the two disagree.

```toml
schema = 1                      # this format's version; others are refused
id = "camelyon16"               # lower case, digits and -
version = "2016.1"              # the dataset's release, or the date pinned
title = "CAMELYON16: lymph node metastases in breast cancer"
homepage = "https://camelyon16.grand-challenge.org"
citation = "doi:10.1001/jama.2017.14585"
licence = "CC0-1.0"             # SPDX, or NOASSERTION when the publisher states none
licence_note = ""               # what the licence field cannot say
terms = "none"                  # none | accept-on-source | login | request | controlled
modalities = ["brightfield"]
stains = ["H&E"]
slides = 399                    # from the last resolve, for the list
size_bytes = 762_000_000_000
description = "…"
organs = ["lymph node", "breast"]   # terms of lists/filters.toml; a search facet
contents = ["slides", "region-annotations", "slide-labels", "masks"]   # from the list above
kb = "camelyon16"               # its page in the knowledge base (core/wiki/datasets/<kb>.md)
state = "verified"              # loadable (default) | verified | retired
retired = ""                    # for a retired entry: when and why (required then)

[source]
adapter = "s3"                  # or idc, zenodo, biostudies, huggingface, synapse, general-commons, zip, aspera, xenium, visium-hd: see "Other sources"
bucket = "camelyon-dataset"
region = "us-east-1"
prefix = "CAMELYON16/"
anonymous = true                # false when terms is not "none"; only huggingface and synapse can sign in
checksums = { file = "checksums.md5", kind = "md5" }   # md5sum/sha256sum list, relative to prefix
keys = []                       # the files, when the bucket is too big to list (see TCGA)

[[files]]                       # first matching rule wins; unmatched files are left out
match = "images/{label:normal|tumor|test}_{n:\\d+}.tif"
role = "slide"                  # slide | annotation | mask | sidecar | cells | other
case = "{label}_{n}"
slide = "{label}_{n}"
dataset = "{label}"
stain = "H&E"
action = ""                     # stream | download; default streams TIFF-based slides
```

In `match`, `{name}` matches one path part and `{name:regex}` matches the
regex; the names fill `case`, `slide`, `dataset` and `stain`, along with
`{path}`, `{file}` and `{stem}`. Unknown fields are errors, so a typo is
caught when the entry is read, and so are `contents` words outside the list,
organs not in lower case, and a retired entry with no `retired` note.

**Other sources.** Each has its own fields instead of `bucket` and `prefix`:

| `adapter` | Fields | What it lists | Checksums | Opens |
| --- | --- | --- | --- | --- |
| `idc` | `collection`, `table` | The entry's slide table | None in the lock | Streams |
| `zenodo` | `record` | A record's files | MD5 | Streams, if TIFF-based |
| `biostudies` | `record`, `list` | The files named in one of a BioImage Archive study's own lists | None published; size only | Streams, if TIFF-based |
| `huggingface` | `repo`, `revision`, `prefix` | A dataset repository's files at one commit | SHA-256 | Streams, if TIFF-based; [with your own account](#datasets-that-need-your-own-account) |
| `synapse` | `table`, `record` (one of its files, to test access with) | The entry's slide table | MD5 | Streams, if TIFF-based; [with your own account](#datasets-that-need-your-own-account) |
| `general-commons` | `table` | The entry's slide table | MD5 | Streams, except rows with `download` under `action`; no account |
| `zip` | `archives` | The files inside zip archives | CRC-32 | From a local copy |
| `aspera` | `table` | The entry's slide table | MD5, where the archive gives one | From a local copy |
| `xenium` | `table` | The entry's table of Xenium runs | None in the lock; CRC-32 inside zip archives | The whole run is fetched, then opened |
| `visium-hd` | `table` | The entry's table of Space Ranger 4+ Visium HD runs | None in the lock; tar headers and gzip stream checked as read | The run is fetched (only needed files kept on disk), then opened |

A slide in a zip archive is downloaded by itself: Patina reads the archive's
table of contents, then only that slide. Two ACROBAT slides came out of a
23 GB archive in 38 seconds. The host has to answer range requests.

#### Datasets sent by Aspera

An `aspera` entry is one of the slide sets that the
[Cancer Imaging Archive](https://www.cancerimagingarchive.net) sends only by
IBM Aspera, a protocol of IBM's own that is not HTTP. Patina ships no IBM
software. It runs IBM's open-source
[`ascli`](https://github.com/IBM/aspera-cli) to fetch such a slide, so that
has to be on the computer that keeps the copy. Where it is not, the dataset's page
in the Data catalog has a **Set up Aspera** button. It says what it will install and
does nothing until you press it. `patina catalog set-up-aspera` does the same in a
terminal. The steps, which you can also type yourself:

```sh
brew install ruby                         # only where Ruby is older than 3.3 or missing
gem install aspera-cli --user-install     # IBM's open-source program, about 30 MB
ascli transferd install                   # IBM's transfer program, about 60 MB
```

It all goes in your own account, apart from Homebrew's Ruby, and asks for no
password. IBM's own terms apply to its programs. The Ruby that comes with macOS is
too old, so a Mac needs [Homebrew](https://brew.sh), which you install yourself
because it asks for an administrator's password. On an older macOS, Homebrew
builds Ruby and what it needs itself, which can take hours, and may upgrade
programs you already have. Patina looks first, says what Homebrew would do and
waits for your answer; in a terminal, `patina catalog set-up-aspera --yes` goes
ahead. Any other Ruby 3.3 or newer does as well. On Windows, use
`choco install aspera-cli`. To take it all away again, run
`gem uninstall aspera-cli` and delete the folder `~/.aspera`.

Patina looks for `ascli` on the `PATH` and where Ruby puts it on a Mac or
Linux; set `PATINA_ASCLI` to the program itself if it is somewhere else. No
IBM or archive account is needed. The network has to allow outgoing
connections on port 33001, TCP and UDP, which hospital networks often do not.
A lock row's address names the dataset's page, the package and the path in it:
`aspera://www.cancerimagingarchive.net/collection/sln-breast/#749/SLN-Breast/HobI16-053768896760.svs`.
The public link to the package is read from that page for each download.
The tables are made in two steps, the first where Aspera works:
[`scripts/tcia-files.py`](https://github.com/jim-bo/patina/blob/main/scripts/tcia-files.py)
lists the files with their sizes and MD5s, and
[`scripts/make-tcia-tables.py`](https://github.com/jim-bo/patina/blob/main/scripts/make-tcia-tables.py)
adds the patients from the archive's spreadsheets.

patina.bio opens slides from `s3` and `idc` only. It lists the others under
[For the desktop app](../view-only.md#datasets-that-dont-open-on-the-site).

**States.** `loadable` resolves; `verified` means sample slides were opened
and the lock is committed under `catalog/locks/`; `retired` keeps an entry
whose source went away, so projects that used it still say where their
slides came from. Retired entries are never deleted.

This is a narrower, checked version of the entry sketched in the design
(which had `[layout]`, `[[sidecar]]` and `[[annotations]]` tables): those
become rules with a role. Annotation labels are in the
dataset's [mapping](mappings.md#annotation-labels). Sidecar joins, `same_as`
links and the GDC adapter arrive with 13c
and 13d and will bump the schema when they do.

### TCGA

`tcga-dlbc`, `tcga-chol` and `tcga-uvm` are the three smallest TCGA slide
studies, chosen by size and slide count (checked 2026-12-13):

| Entry | Slides | Patients | Diagnostic (FFPE) | Frozen | Size | JPEG 2000 |
| --- | --- | --- | --- | --- | --- | --- |
| `tcga-dlbc` | 103 | 48 | 44 | 59 | 53.9 GB | 36 |
| `tcga-chol` | 110 | 51 | 39 | 71 | 95.1 GB | 1 |
| `tcga-uvm` | 150 | 80 | 80 | 70 | 97.3 GB | 7 |

The slides are GDC's open-access SVS files as NCI keeps them in the AWS Open
Data bucket `tcga-2-open`, one folder per GDC file id. The cloud container
that wrote the entries cannot reach the GDC API, and the bucket holds about
1.5 million files, so the entries name their files in `[source] keys`: the
bucket was listed once (30,742 SVS files) and slides were matched to their
study by patient barcode through the IDC index (`idc-index-data` 25.1.1).
Resolving looks each key up on its own (one request each, eight at a time,
about a second for a study) and fails if any has gone. The case is the
patient barcode (`TCGA-ZH-A8Y3`), the slide is the slide barcode
(`TCGA-ZH-A8Y3-01Z-00-DX1`), and the label is `Diagnostic` (`DX` slides) or
`Frozen` (`TS`, `BS`, `MS`). TCGA has no SPDX licence: GDC open-access data is
available without restriction under the NIH Genomic Data Sharing policy, IDC
distributes the same slides as DICOM under CC BY 3.0, and the entries say so
in `licence_note`. ACC, often called small, is not: 295 slides and 415 GB.

IDC's DICOM copies of the same slides stream too (below). TCGA-UVM's
diagnostic slides are linked to their IDC copies by slide barcode, which
brings IDC's nuclei outlines onto them (see "Nuclei from the Imaging Data
Commons" above). The other studies that have them stream from IDC. CHOL and
DLBC have none.

### Imaging Data Commons (`idc`)

![A CPTAC-OV slide streamed from IDC as DICOM, with its label](../screenshots/cptac-ov-streamed.png)

The [Imaging Data Commons](https://portal.imaging.datacommons.cancer.gov)
keeps slides (TCGA, CPTAC, GTEx, the Cancer Moonshot Biobank, HTAN and more)
and radiology scans as DICOM in `s3://idc-open-data`, one folder per series. The
bucket holds a million folders, so an `idc` entry does not list it: its lock
comes from a **slide table** committed beside it in
[`catalog/tables/`](https://github.com/jim-bo/patina/tree/main/catalog/tables), made by
[`scripts/make-idc-entries.py`](https://github.com/jim-bo/patina/blob/main/scripts/make-idc-entries.py) from the
IDC index (`idc-index-data`). The script writes both the entry and its table:
it joins IDC's main and slide microscopy indexes, gives stains and organs
short common names, and lists each series folder for its exact size. To add a
collection, add a line to its `SLIDES` or `SCANS` list and run it with the
collection's id. Resolving such an entry needs no network. The tables are
compiled into Patina gzipped.

```toml
[source]
adapter = "idc"
bucket = "idc-open-data"
collection = "cptac_ov"        # the IDC collection id
table = "cptac-ov.tsv"         # in catalog/tables/
```

A table has one row per slide or scan: `series` (the folder), `case` (the
patient, left empty where the source doesn't say who that is or the slide holds
several), `slide` (the container id), `size`, and what IDC knows about the specimen:
`modality` (`Slide`, `CT`, `MR`, `PET`), `dataset`, `stain`, `organ`,
`fixative`, `embedding`, `objective`, `mpp`, `width`, `height`, `images` (for
a scan), and `bucket` when a collection uses more than one. Each becomes a lock row whose key and URL
end in `/` (`s3://idc-open-data/<series>/`), which streams as a DICOM series.
**Download** fetches a series folder file by file, checked by each file's
MD5 and the folder's total size.

`scan-outlines.tsv` is a table of its own: which published masks and
radiotherapy contours belong to which scan, and how each was made (`automatic`:
only software did), written by `scripts/make-idc-entries.py outlines` after the
others. `catalog/lists/outline-sets.toml` says who published each set and what to
know before trusting it. To check that a sample of them goes on its scans, run the
`outlines_check` example of `patina-radiology`.

The entries hold about 77,600 slides and 177,000 scans (one per DICOM series) from IDC release 26
(December 2026). Left out:

- NLST's CT scans (the collection has 203,000 series; its
  slides are in).
- Mouse, phantom and test-object collections, and scans of fewer than 5 images
  (localisers).
- Scans stored as colour or as secondary captures (screenshots), which the
  slice viewer does not read, and ultrasound, X-ray and mammography.
- TCGA CHOL, DLBC and UVM, which have their own entries (above).

`tcga-rad-path` is a small set beside them: one H&E slide (from
`tcga-2-open`) for each of three TCGA patients whose CT, MRI or PET is in IDC
too, used on [patina.bio's front page](../view-only.md).

![An HTAN-OHSU slide streamed from IDC with its 12 markers as channels](../screenshots/htan-multiplex.png)

**Multiplex slides** (HTAN) keep one DICOM file per marker and pyramid level.
They open as one slide with a channel per marker, named as the file names it.
Such a slide can be tens of gigabytes in hundreds of files, so opening one
takes some seconds.

### NCI's General Commons (`general-commons`)

The [General Commons](https://general.datacommons.cancer.gov) holds the images of
the Human Tumor Atlas Network (HTAN), study `phs002371_image`, in the formats the
centres made: SVS, QPTIFF, NDPI and OME-TIFF. They are open to everyone, but
their bucket is not: NCI hands out an address for one file that works for an
hour. Patina asks for it when you open a slide, with no account, and again before
it runs out. If NCI's service is down, as it was for a day in December 2026, the
slide says so and doesn't open; a [local copy](#keep-a-local-copy) still does.

The 22 entries, `htan-<atlas>-he`, `-cores` and `-multiplex`, have 7,288 images,
36 TB. `scripts/make-general-commons-entries.py` writes them and their tables. It lists
the files, and every one of them was opened in Patina, so none is
listed that can't be shown. A row has the file's id (`series`), `case`, `slide`,
`size`, `md5`, `file`, and what is known of it: `stain`, `organ`, `scanner`,
`mpp`, `width`, `height` and `channels`, how many.

- **Patients are HTAN's portal's** for Boston, Dana-Farber and Vanderbilt: the General
  Commons names a biopsy instead of the patient in 26 cases.
- **The stain is not in the source.** The colour slides were looked at, some of
  every scanner, by the agent that made the list, not by a pathologist.
- **Some are also at the Imaging Data Commons** as DICOM (`htan-hms`,
  `htan-ohsu`, `htan-tnp-sardana`, `htan-vanderbilt`, `htan-wustl`). The
  descriptions say which.
- **69 images of DFCI, 93 of Vanderbilt, 66 of Harvard and one of OHSU don't name their
  markers**: the channels have numbers. The names are in separate tables that
  Patina doesn't read yet.

Left out are:

- MERFISH, and CODEX of the HTAPP atlas: thousands of single camera fields, not
  joined into an image
- imaging mass cytometry kept as `.mcd`
- 42 images of Stanford whose staining rounds can't be told apart in the file
- 32 images of Stanford that need a reader for TIFFs with four samples per pixel
- one image of OHSU that is cut short at the source, and one that is listed twice
- 10 slides of Boston that are there a second time as a `_deid` copy: the copy is
  listed, with what the source says about the specimen of the first.

Such slides open in the desktop app and on a server. On patina.bio they are
listed only: a browser can't read them from NCI directly.

### Xenium runs (`xenium`)

A [Xenium run](../xenium.md) is a folder of files that make one slide with its cells and
genes. Studies publish it file by file or as an archive, under names of their own and often
incomplete. The entry's table in `catalog/tables/` has a row for each run: `series` (its id), `case`,
`slide`, `dataset`, `stain`, `organ`, `size` and `url`. The `url` names each file that Patina reads:

| `url` | Means |
| --- | --- |
| `https://host/GSM1_a_{cells.parquet=cells.parquet.gz,cell_feature_matrix.h5}` | Files whose addresses begin the same. Before the `=` is the instrument's name for the file, after it the rest of its address where that differs. A file that is gzipped only at the source is unpacked. |
| `https://host/a.zip#outs/{cells.parquet,…}` | Files in a zip archive. Only these are downloaded |
| `https://host/a.tar.gz#{}` | An archive that can't be read in parts. All of it is downloaded, and the files that a run needs are kept. After the `#` comes the folder in the archive, if there are several |

`size` is what is downloaded. **Open** fetches the run into `<config>/catalog-files/<dataset>/`
and opens it under the name in `slide`. A run needs an image and either a table of cells with counts or the transcripts. The
stack of focal planes is taken only where the image in focus was not published.

The entries were made in December 2026 from the publishers' own file lists: the Gene Expression
Omnibus, Zenodo, the BioImage Archive, Figshare and 10x Genomics' examples. They hold human cancers, tumours that
border on cancer, and the controls of those studies. Left out are:

- studies that published the image or the cells but not both, or only tables made for R or Python
- studies whose files have to be asked for, or come only after signing in
- mouse tissue, and studies without a tumour
- copies: a study that is in two archives, or in two GEO series, is here once.

A run can be added to a project from its folder on disk (**File > Add slides…**), but not from the catalog
or on a server yet.

### Visium HD runs (`visium-hd`)

A [Visium HD run](../visium-hd.md) from Space Ranger 4 or later is an H&E microscope image (`.btf` or `.tif`) paired with Space Ranger's `segmented_outputs/` folder (cell and nucleus outlines, gene-by-cell counts, and scale factors). The entry's table in `catalog/tables/` has the same columns as a Xenium table, and its `url` mixes plain files with named members of a `.tar.gz` archive under one common prefix:

```text
https://host/Run_{tissue_image.btf=tissue_image.btf,outs/segmented_outputs/cell_segmentations.geojson=segmented_outputs.tar.gz#segmented_outputs/cell_segmentations.geojson,…}
```

Each `.tar.gz` archive is streamed once: Patina extracts only the named members (cell outlines, nucleus outlines, `filtered_feature_cell_matrix.h5`, `spatial/scalefactors_json.json`, and `spatial/tissue_lowres_image.png`), stops reading once every named member has landed, and never writes `cloupe.cloupe`, secondary `analysis/` outputs, `cell_types/`, `raw_feature_cell_matrix/`, or `tissue_hires_image.png` to disk. Because `cloupe.cloupe` sits before `filtered_feature_cell_matrix.h5` and `nucleus_segmentations.geojson` inside Space Ranger's tar archive, `size` is the full download size (H&E image plus `segmented_outputs.tar.gz`), while the optional `kept` column records what stays on disk (H&E image, extracted cell files, and stored cells and gene counts in the project). Disk-space checks use `kept` when set, and the catalog shows both the download size and the kept-on-disk size. Space Ranger 4.0.1 and 4.1.0 both bundle `segmented_outputs/spatial/` inside `segmented_outputs.tar.gz`, so `_spatial.tar.gz` is not needed.

The initial catalog entry (`visium-hd-10x`) was audited in December 2026 across 10x Genomics' public datasets (CC BY 4.0) and all 66 human Visium HD series on the Gene Expression Omnibus. It lists all 13 openly downloadable Space Ranger 4.0.1 and 4.1.0 human cancer runs with cell segmentations (brain, breast, colon, lung, ovary, pancreas, and prostate; both standard Visium HD and Visium HD 3'). Left out are:

- Space Ranger 3.x and earlier binned-only runs, which have no `segmented_outputs/` cell outlines
- immunofluorescence runs (such as 10x's 11 mm ovarian cancer IF example), which have no Space Ranger `segmented_outputs.tar.gz`
- downsampled minimum-depth duplicates (`*_Min_Depth`) of runs already listed at full sequencing depth
- non-cancer human tissues (normal kidney, pancreas, heart) and animal or xenograft studies
- GEO human Visium HD series, none of which yet publish Space Ranger 4+ `cell_segmentations.geojson` alongside the full-resolution H&E image.

Like Xenium runs, a fetched Visium HD run opens in the slide library and can be added to a project from disk (**File > Add slides…**), but cannot be added from the catalog or on a server yet.

### Challenge datasets

CAMELYON17, TIGER, MONKEY, LEOPARD, CHIMERA, COBRA and REG2026 stream from
the public buckets their organisers keep, with the published tumour, tissue
and cell annotations of CAMELYON17, TIGER and MONKEY as layers. All but
CAMELYON17 are for non-commercial use; each entry has its licence.

### Choosing slides by their fields

![CMB-PCA narrowed to its lung slides with the Organ filter](../screenshots/data-catalog-fields.png)

Every slide has fields: the lock's `case`, `slide`, `label`, `stain` and
`size`, and for an entry with a slide table every table column (`organ`,
`fixative`, `embedding`, `objective`, `mpp`, `width`, `height`). The dataset
page's search box takes words and field terms, and the column on the left
lists each field with 2 to 60 values (12 for numbers), with counts; clicking
one adds or removes its term.

| Term | Means |
| --- | --- |
| `01OV007` | a word: in the case, slide, label or stain |
| `organ:lung` | a field equals a value (any case); `"organ:lymph node"` keeps the space |
| `"organ:head of pancreas"` | the publisher's own word, narrower than `organ:pancreas` ([shared terms](#shared-filter-terms)) |
| `organ:lung organ:prostate` | one field, several values: either |
| `organ:lung fixative:formalin` | different fields: both |
| `-organ:lung` | not |
| `objective:>=40`, `size:<500000000` | numbers compare with `>`, `>=`, `<`, `<=` |

`catalog.slides` and `catalog.add-to-project` take the same terms as `where`
(and words as `filter`); `catalog.slides` returns each slide's fields and the
choices with counts (`facets`), so an agent can ask for, say, "the lung
slides of CMB-PCA" with `where: "organ:lung"`.

### Shared filter terms

Publishers name one thing in many ways: "head of pancreas", "Pancreas, NOS",
"tail of pancreas". Filters offer one term for all of them, from
`catalog/lists/filters.toml`:

- **Organ, Stain and Label** of a slide or scan, here and on the public site.
  A value that names two places is under both: a scan of "chest and abdomen" is
  found by either. Antibodies are under `IHC` and under their own name. "Site not
  specific" holds values that name no organ, such as "genitourinary tract".
- **Primary site, Sample site and Diagnosis** of [patients](clinical.md#on-screen).

The published word is never changed. It stays in the slide's fields, is what
the list shows beside a slide, and can be typed as a filter.

A dataset whose organs or stains are not on the list fails
`every_filter_value_is_a_shared_term` (`cargo test -p patina-catalog`). Add the
word to the `also` of the term people would look for, or make a new term if there
is none. An entry's own `organs` have to be terms. No pathologist or radiologist
has checked the list.

## Lock files

`patina catalog resolve` writes `<id>@<version>.lock.tsv`:

```text
# patina-lock 1
# catalog camelyon16 2016.1
# source s3://camelyon-dataset/CAMELYON16/
# resolved 2026-12-13T03:08:03Z
# checksums md5 from checksums.md5 for 959 of 1358 files; S3 ETags otherwise (etag: = multipart, size check only)
key  url  size  checksum  case  slide  role  dataset  stain  licence  action
```

- `key` is the path under the prefix; `url` is the `s3://` address.
- `checksum` is `md5:` or `sha256:` from the publisher's list, else `md5:`
  from a single-part S3 ETag, else `etag:` (a multipart ETag, which is not a
  content hash: such files are checked by size only).
- `--against OLD` reports files added, removed and changed (size or
  checksum) and exits non-zero when there are any.
- Locks for small datasets are committed under
  [`catalog/locks/`](https://github.com/jim-bo/patina/tree/main/catalog/locks) (decision 6), and a unit test checks
  they still follow their entry's rules.

`patina catalog fetch` downloads a file of a lock into `<name>.part`,
resuming a partial download with a range request, checks the size first (so
a truncated transfer is caught before hashing), then the checksum, and only
then renames it into place. With `--all` (and optionally `--filter`) it
fetches every slide of the lock. Before starting it adds up what is still to
download and refuses when the folder lacks the space, keeping 1 GB spare:
`not enough space: this needs 95.1 GB and data/ has 52.9 GB free`. A
transfer that drops is resumed up to twice.

## Streaming

`patina_slide::open` streams any `s3://`, `gs://` or S3/GCS `https://`
address. Under the readers sits a `ByteSource` (`len`, `read_at`): a local
file, or an `HttpSource` that

- rounds reads out to 256 KiB blocks and fetches the missing neighbouring
  blocks in one range request (range coalescing, up to 16 MiB);
- makes threads that need the same block wait for one fetch;
- keeps 64 MiB of blocks per slide in memory and every block on disk in
  the system cache folder (`~/Library/Caches/Patina/stream` on macOS,
  `$XDG_CACHE_HOME/patina/stream` on Linux), keyed by URL, size and ETag,
  capped at 20 GB (`PATINA_STREAM_CACHE_GB`, such as `0.25`), least recently used first;
  `PATINA_STREAM_CACHE=DIR` moves it and `PATINA_STREAM_CACHE=off` turns it
  off;
- sends `If-Match` with the ETag seen at open, so a file replaced at the
  source mid-session fails instead of mixing old and new bytes;
- refuses servers that answer a range request with the whole file.

Streamed slides are read with Patina's own TIFF reader (wsi-rs opens by
path only): OME-TIFF as before, and now plain pyramidal TIFF too (main-chain
levels, padded to whole tiles as ASAP writes them; untiled IFDs become
thumbnail, label and macro images). That covers CAMELYON, Orion and other
OME-TIFF, and SVS. SVS tiles in JPEG 2000 (Aperio compression 33003 and
33005) are decoded with the `j2k` crate wsi-rs already uses, as YCbCr unless
the codestream applied its own colour transform; JPEG tiles of an image whose
Photometric is RGB (Aperio "JPEG/RGB") are decoded without a colour
transform, as libtiff does; levels Aperio rounded down (34018 / 4 = 8504) are
found; and the pixel size comes from the Aperio description's `MPP` when the
TIFF resolution tags have none. MRXS and OME-Zarr do not stream yet:
download them.

**Zeiss CZI** opens from a local copy (SurGen). A CZI with several fluorescence
channels does not open yet, so those sets are not in the catalog.

**Hamamatsu NDPI** keeps each level as one huge JPEG that starts afresh at
restart markers, and lists where. Patina's reader takes each stretch between
two markers as a tile of its own (4,096 x 8 pixels in GRAPE), so a view reads
that part of the file only: 36 tiles at full resolution took 102 MB of a
3.6 GB slide, because a row of tiles lies side by side in the file. The macro
image comes too. Slides over 4 GB and slides without markers must be
downloaded.

**DICOM** streams as a series: a URL ending in `/` (an `s3://` folder) is
listed, and its `.dcm` files become the pyramid levels (VOLUME) and the
label, overview and thumbnail images. Patina's own reader takes explicit
and implicit VR little endian, JPEG baseline, JPEG 2000 (YCbCr converted as
for SVS) and uncompressed frames, `TILED_FULL` and `TILED_SPARSE`, and the
first focal plane and optical path. IDC's files, like many converters',
leave out the frame offsets (empty Basic Offset Table, no Extended Offset
Table), so the reader walks each level's fragments once to find them: in the
background, smallest level first, reading 8 MB pieces eight at a time. A tile
whose frame is not reached yet waits for it. The table is saved beside the
level's cached blocks, so opening the slide again needs no walk. A single
`.dcm` URL opens as a one-instance series.

### Measured (2026-12-13, from the cloud container)

`cargo run --release -p patina-slide --example stream-probe -- URL [--compare FILE]`,
cold cache:

| Slide | Open | 36 full-resolution tiles | Fetched |
| --- | --- | --- | --- |
| CAMELYON16 `normal_001.tif` (1.26 GB, 97,792 × 221,184) | 2.7 s | 1.0 s, 22 requests | 7.0 MB (0.56%) |
| Orion CRC01 H&E (1.03 GB) | 1.8 s | 0.8 s, 16 requests | 4.8 MB (0.47%) |
| Orion CRC01 19-channel IF (112.8 GB) | 4.5 s | 21 s, every channel, 220 requests | 220 MB (0.20%) |

| TCGA-GR-7353 DX1, JPEG 2000 SVS (158 MB) | 1.4 s | 1.6 s, 26 requests | 6.6 MB (4.2%) |
| TCGA-W5-AA34 TSA, JPEG/RGB SVS (30 MB) | 1.2 s | 0.3 s, 10 requests | 2.6 MB (8.7%) |

IDC DICOM series (2026-12-16): TCGA-W5-AA34 (JPEG, 33 MB) and a CPTAC-OV
slide (JPEG 2000, 19 MB) open in about 0.5 to 2 s and match the same files
read by wsi-rs to within 1 of 255. A 1.5 GB TCGA-CHOL series opened in 1.5 s,
showed its smallest level at once, and had every frame of its 103,583 ×
81,903 base level found in 13 s (about 110 MB/s); opened again, a base tile
came in under 0.1 s. In the app, a CPTAC-OV slide (109,440 × 60,110) opened
and drew its first screen in about 6 s.

The two TCGA slides match a downloaded copy read by wsi-rs (largest
difference 0 and 1 of 255) on every level both readers store. Adding all 103
`tcga-dlbc` slides to a `patina serve` project took about 2 minutes, and the
server's PHI check about 4.7 s a diagnostic slide with OCR.

A warm cache opens the same slide in 0.2 s with no requests. In the app,
`catalog.open` on CAMELYON16 `normal_108` showed its first screen of tiles
in 1.0 s. Streamed tiles of `normal_108` match a downloaded copy read by
wsi-rs to within JPEG decoder rounding (largest difference 4 to 5 of 255,
mean 0.1 to 0.2) on every level both readers store; the two smallest
overview levels differ because wsi-rs builds them another way.

### Tests

- `crates/patina-slide/src/stream.rs`: coalescing, the disk cache and its
  cap, one fetch shared by threads.
- `crates/patina-slide/tests/stream.rs`: a local range server on 127.0.0.1
  serves a pyramidal TIFF written by the test; the streamed slide must read
  the same pixels as the file. Offline, so it runs in CI.
- `crates/patina-catalog`: entries, patterns, S3 listing pages, lock round
  trips and drift, size-then-checksum, the committed locks.
- `crates/patina-catalog/src/layers.rs`: ASAP XML (order, closed rings,
  dots), classes from the mappings, ids, and merging that replaces only the layer.
- `crates/patina-slide/src/dicom/ann.rs`: DICOM bulk annotations (polygons
  cut by the 1-based point index list, measurements, the slide's barcode),
  and bad index lists refused.
- `crates/patina-app/tests/catalog.rs`: the commands and the window offline,
  and a layer landing on its slide (locked, classed, not doubled, your own
  annotations kept); with `PATINA_NETWORK_TESTS=1` it resolves CAMELYON16,
  streams a slide, and adds `tumor_001` with its real contours.
  `tcga_uvm_nuclei_come_as_detections` puts the nuclei layer on a TCGA-UVM
  slide from a stand-in series offline (area column, parent, run record,
  replaced not doubled, your own detections kept); with
  `PATINA_NETWORK_TESTS=1` it fetches the real series (176,866 nuclei,
  about 10 s) and with `PATINA_SCREENSHOT_DIR` saves the view above.
- `patina-server` `tests/web.rs`: `catalog_tools_load_a_dataset_as_a_job`
  runs search, describe, slides, plan and a load as a group member from a
  server-side entry (offline); `catalog_load_brings_nuclei_as_detections`
  (with `PATINA_NETWORK_TESTS=1`) loads a TCGA-UVM slide and its 176,866
  nuclei on a server.

## Not built yet

- **More than about 3.5 million nuclei on a slide on a server.** Windows get a
  slide's detections in one answer, of a gigabyte at most.
- **TIL maps.** They need an overlay kind of layer.

- **The test corpus on the catalog.** `test-corpus/corpus.toml` still uses
  `scripts/fetch-corpus.py`. Moving it needs an `https` file-list adapter,
  zip unpacking, OME-Zarr folders copied over HTTP, generated files and the
  `expect` field, which is more than this step; it fits with 13c's adapters.
  The size-then-checksum rule it needs (the BIF and LuCa truncations) is in
  `patina catalog fetch` already.
- **Other adapters**: GCS listing, plain HTTPS lists, GDC (13c). `gs://` slides already stream; only listing is missing.
- **Other sign-ins**: Synapse, Kaggle, and datasets whose owners approve each
  request by hand.
- **Datasets that need an account, on servers**: each person would connect
  their own, and see those slides only while they have access.
- **Streaming other formats**: OME-Zarr over HTTP, MRXS, NDPI over 4 GB.
- **Scans in projects**: a scan opens from the catalog, but a project has no
  place for it yet.
- **Clinical fields** (stage, diagnosis, age) are not in IDC's slide index;
  they need IDC's clinical tables or GDC.
- **TCGA clinical data**: cases carry only the patient barcode; diagnosis,
  stage and the rest are in GDC's clinical files, which need the GDC adapter.
- **Other URLs for non-administrators**: group members load catalog
  datasets with `catalog_load`, but `register_slides` takes a URL only from
  an administrator; other buckets would need an allowed list in
  `server.toml`.
- **Quick fingerprint and pin**: the bulk import fingerprint by two range
  reads and "keep this slide offline" both come with Phase 12a.
- **Pixel size from the catalog**: CAMELYON16 TIFFs carry none, so measured
  lengths show in pixels; an entry-level `mpp` override would fix it.
- **The browser build** does not stream public slides (no CORS on S3).
