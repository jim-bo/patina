# OMERO: how data is organised (deep dive)

This page goes deeper than [data-model.md](data-model.md) on one question:
how OMERO lets people organise, label, find and clean up their images, and
what each rule costs. It is the input for Phase 3 (Projects). The
side-by-side with QuPath projects and the proposed Phase 3 scope are in
[../projects-compared.md](../projects-compared.md).

Researched December 2026 against OMERO 5.6 docs (`ome/omero-documentation`
at `45ef386`), the OMERO user guides (`ome/omero-guide-introduction` at
`d903363`), the OMERO.web source (`ome/omero-web` at `27235a9`) and the
OMERO model mappings (`ome/omero-model`, `master`).

![OMERO.web data manager: tree with datasets on the left, thumbnails in the centre, annotation accordion on the right](https://raw.githubusercontent.com/ome/omero-guide-introduction/master/docs/images/management2.png)

*OMERO.web: Explore tree, thumbnail grid with "Add filter", and the General
tab's accordion (Tags, Key-Value Pairs, Attachments, Comments, Ratings,
Others) for an 8-image selection. Source: [OMERO guide, Data
management](https://omero-guides.readthedocs.io/en/latest/introduction/docs/data-management.html),
© OME, BSD licence; linked, not copied.*

## The big picture

OMERO has three separate ideas that people often blur together:

| Idea | What it answers | OMERO objects |
| --- | --- | --- |
| **Containers** | "Where does this image live?" | Project, Dataset, Screen, Plate, Well, Folder |
| **Annotations** | "What do we know about it?" | Tag, key-value map, comment, rating, file, table, typed values |
| **Details** | "Whose is it, and who may touch it?" | Owner, group, permissions, create and update events |

Every container link and every annotation link is itself an object with an
owner. That is what makes OMERO's sharing rules work, and also what makes its
delete and move rules complicated.

## Containers

### Project > Dataset > Image

- **What it is:** A fixed two-level hierarchy. Projects contain only
  datasets; datasets contain only images. Both links are **many-to-many**
  link objects (`ProjectDatasetLink`, `DatasetImageLink`), so one image can
  be in several datasets and one dataset in several projects. Projects and
  datasets have a name and a description; nothing else is built in.
- **How users use it:** One project per study or paper, one dataset per
  slide batch, condition or patient. Users create containers with the
  toolbar icons or the context menu, then drag images between datasets and
  datasets between projects.
- **Patina:** **MVP (P3).** Same two levels: project > dataset > slide. See
  the next three sections for the rules that matter.

### Images in more than one dataset ("Copy link")

![Tree showing image1.tiff under both dataset1 and dataset2](https://raw.githubusercontent.com/ome/omero-guide-introduction/master/docs/images/management3d.png)

*One image linked into two datasets. Source: OMERO guide, Data management;
linked, not copied.*

- **What it is:** *Edit > Copy Link* then *Paste Link* adds a second
  dataset link; it is the same image, not a copy. *Cut Link* removes one
  link. A true independent copy needs the separate `omero duplicate` CLI
  plugin (it hard-links the pixel files on the server).
- **The catch:** deleting a dataset only unlinks images that are linked
  elsewhere, but **deleting the image** from either place deletes it
  everywhere. OMERO.web shows a red warning for this:

  ![Delete dialog warning that images linked to multiple datasets will be deleted from all of them](https://raw.githubusercontent.com/ome/omero-guide-introduction/master/docs/images/management3e.png)

  *Source: OMERO guide, Data management; linked, not copied.*
- **How users use it:** Put the same slides in a "Training set" and in
  their acquisition batch; build a figure dataset from several experiments.
- **Patina:** **MVP (P3)** in the schema: store dataset membership as a
  link table so a slide *can* be in several datasets of the same project.
  In the UI, offer "Add to dataset" next to "Move to dataset". Copy OMERO's
  warning, and make "remove from dataset" and "remove from project" two
  different commands.

### Orphaned images

![Explore tree with a user's Big images dataset and a Drop Box container](https://raw.githubusercontent.com/ome/omero-documentation/develop/omero/images/orphans.png)

*Source: [OMERO docs, Customization](https://omero.readthedocs.io/en/stable/sysadmins/customization.html);
linked, not copied. The orphans container can be renamed, as here.*

- **What it is:** Images in no dataset appear in a virtual "Orphaned
  Images" container at the bottom of each user's tree (name, description and
  visibility are server settings). Datasets with no project sit at the top
  level of the tree. Imports with no target land in orphans.
- **How users use it:** Import first, sort later by dragging from orphans
  into datasets.
- **Patina:** **MVP (P3)** as a virtual **"Unsorted"** node per project.
  Slides added without a dataset go there, and slides whose last dataset is
  deleted fall back to it rather than vanishing.

### Deleting containers

- **What it is:** Deleting a project or dataset asks whether to also
  delete its contents and its annotations. Contents that are also linked
  to another container are unlinked, not deleted. Images delete with their
  comments, ratings, ROIs and every user's rendering settings; tags and
  file attachments are only deleted if you ask and no one else uses them.
  Deletion is final: no recycle bin on the server.
- **Patina:** **MVP (P3)**, safer by default. Deleting a dataset never
  deletes slides (they fall back to Unsorted). Removing a slide from a
  project moves its annotations to a project trash that can be emptied.
  The desktop app never deletes the original slide file.

### Screen > Plate > Well

![OMERO.web plate view: a coloured well grid, the selected well's field thumbnails below](https://raw.githubusercontent.com/ome/omero-guide-introduction/master/docs/images/management4.png)

*Plate view for high-content screening data from the IDR. Source: OMERO
guide, Data management; linked, not copied.*

- **What it is:** A parallel hierarchy for multi-well plates: Screen >
  Plate > (Plate Acquisition, called a "Run") > Well > Well Sample
  ("field") > Image. The centre pane shows the plate as a grid and the
  well's fields underneath. A plate comes from one fileset and is deleted
  as a whole.
- **Patina:** **Skip.** Not a pathology workflow. The nearest pathology
  analogue, tissue microarrays, is a grid *inside* one slide and follows
  QuPath's TMA model instead.

### Folders

- **What it is:** Arbitrary-depth folders (OMERO 5.3+) that can hold images,
  ROIs and other folders, with a no-cycles rule. OMERO.web still does not
  show them; they are an API feature.
- **Patina:** **Skip.** Two fixed levels plus tags and metadata cover the
  same needs and keep permissions simple.

## Images, files and import

### Filesets

- **What it is:** Import uploads the original files unchanged into the
  managed repository as a **fileset**. One fileset can give several images
  (a Leica `.lif` with many series, a slide file with label and macro
  images) and one image can need several files (DeltaVision plus its log).
  A fileset can only be deleted, or moved to another group, as a whole.
  The right-hand panel lists a fileset's file paths.
- **Patina:** **MVP (P3)** in a light form: a slide record stores its source
  file(s) and series index, and the add-slides dialog groups the series of
  one file. **Later (P5)** for server-side filesets, where the "delete or
  move together" rule matters.

### Image identity and built-in fields

- **What it is:** An image has a name (file name, with the series name for
  multi-series files), a description, an acquisition date, the import date,
  a series index and a link to its fileset; pixel metadata (size, pixel
  size, channels) hangs off it. Name and description are editable; channel
  names can be edited and applied to every image in a dataset.
- **Patina:** **MVP (P3)** for name, description, added date, source path,
  series, pixel size and channel names, with "apply channel names to the
  dataset".

### Import targets

- **What it is:** Importers can target a dataset (or create one by name),
  can attach tags at import, and otherwise land images in orphans. Bulk
  metadata is often added after import from a CSV (see below).
- **Patina:** **MVP (P3)**: the add-slides dialog picks or creates a
  dataset and can apply tags.

## Annotations

OMERO calls all attached metadata "annotations" (ROIs are separate). An
annotation is its own object with an owner, an optional **namespace** and
optional name and description, joined to any number of objects through
link objects. Projects, datasets, images, plates, wells, ROIs, channels and
annotations themselves can be annotated. The right-hand panel shows one
accordion section per type, each with a count and a "+":

![Dataset details panel with Tags, Key-Value Pairs, Attachments, Comments, Ratings and Others sections](https://raw.githubusercontent.com/ome/omero-documentation/develop/omero/images/omero-tables-web-screenshot-dataset.png)

*Source: [OMERO docs, OMERO.tables](https://omero.readthedocs.io/en/stable/developers/Tables.html);
linked, not copied.*

### Tags and tag sets

- **What it is:** A tag is a short text label (with optional description)
  that is created once and linked to many objects. A **tag set** is a tag
  that groups other tags, one level deep; a tag can be in several sets.
  Tags belong to their creator, but in read-annotate and read-write groups
  everyone can use anyone's tags. A tag that others have used cannot be
  deleted by its owner. The tree has a **Tags** tab: tag sets > tags >
  tagged projects, datasets and images.
- **How users use it:** Select many thumbnails, open the tag dialog, pick
  tags from a filterable list (or create new ones), save. Then filter the
  centre pane by tag, or browse via the Tags tab.
- **Patina:** **MVP (P3)** for project-wide tags on slides, bulk tagging
  of a selection, tag filtering and a "browse by tag" view. **Later** for
  tag sets (key-value pairs already cover "Stage: T2" style vocabularies)
  and tags on datasets and projects.

### Key-value pairs (map annotations)

![Key-value table with keys mitomycin-A, PBS, incubation, temperature and Organism](https://raw.githubusercontent.com/ome/omero-guide-introduction/master/docs/images/annotate2.png)

*One user's key-value block on an image. Source: [OMERO guide, Annotate
data](https://omero-guides.readthedocs.io/en/latest/introduction/docs/annotate.html);
linked, not copied.*

- **What it is:** An **ordered list** of key/value strings; duplicate keys
  are allowed (OMERO says "last one wins" if read as a map). Each block has
  an owner and a namespace. OMERO.web only lets you edit blocks in its own
  client namespace (`openmicroscopy.org/omero/client/mapAnnotation`) that
  you own; blocks from tools, such as bulk CSV imports
  (`openmicroscopy.org/omero/bulk_annotations`), show read-only. Several
  users each get their own block on the same image. OMERO.web can add a
  new block to several selected objects at once and delete keys.
- **How users use it:** Patient, block, stain, scanner and treatment fields;
  usually bulk-loaded from a spreadsheet, then searched and filtered.
- **Patina:** **MVP (P3).** Ordered key-value pairs per slide with a
  `source` (namespace) column: `user`, `reader` (from the file) and
  `import:<file>`; user pairs are editable, the rest read-only unless
  copied. Bulk edit on a selection. Allow one value per key per source in
  P3 (simpler to filter and to round-trip QuPath's map); revisit duplicates
  if a real OMERO import needs them.

### Bulk metadata from CSV

- **What it is:** The `omero metadata populate` plugin reads a CSV whose
  rows name images (or wells) and attaches the rows as an OMERO.table to
  the project, dataset or plate; a second pass turns each row into a
  read-only key-value block on its image. The IDR and the `omero-mapr` app
  are built on this: browse all images whose key "Gene Symbol" is "CDK5".
- **Patina:** **MVP (P3)** as "Import metadata from CSV": match rows to
  slides by name or path, preview the match, write pairs under
  `import:<file>`. Re-importing the same file replaces that source. A
  "browse by key" view is **Later**.

### Comments

- **What it is:** Free-text comments with author and time, shown as a
  thread. Users can only delete their own.
- **Patina:** **Later (P5)**; a single-user desktop has the slide
  description instead.

### Ratings

![Five-star rating with average 5 from 1 vote](https://raw.githubusercontent.com/ome/omero-guide-introduction/master/docs/images/annotate3.png)

*Source: OMERO guide, Annotate data; linked, not copied.*

- **What it is:** 1–5 stars, one per user per object (a long annotation in
  the `openmicroscopy.org/omero/insight/rating` namespace); the panel shows
  the average and vote count. Filter by rating or "Unrated".
- **Patina:** **Later.** Cheap on desktop (one column), but its value is
  per-user triage on a server, and Phase 6 reader studies define their own
  scoring.

### File attachments

- **What it is:** Any uploaded file linked to one or more objects. The
  minus button unlinks; the cross deletes. PDF, CSV and text content is
  indexed for search.
- **Patina:** **Later.** On desktop, a link to a file path is enough when
  someone asks; uploads are **Later (P5)**.

### Tables

- **What it is:** OMERO.tables are HDF5-backed tables attached like files,
  shown in a "Tables" section, read by apps such as OMERO.parade; rows can
  point at images or ROIs.
- **Patina:** **P4**, as measurement storage; not part of Phase 3.

### Typed and XML annotations

- **What it is:** Boolean, number, timestamp, term, XML and list
  annotations, shown under "Others"; mostly written by tools.
- **Patina:** **Skip.** Key-value pairs with a source cover tool metadata.

## ROIs and the containers

ROIs belong to exactly one image (they are not in datasets) and can be
annotated themselves; Folders can also group ROIs but no client shows that.
See [rois.md](rois.md). **Patina:** no change; annotations stay per slide.

## Finding things

### Filters in the centre pane

![Add filter chooser with a key-value filter temperature greater than 45](https://raw.githubusercontent.com/ome/omero-guide-introduction/master/docs/images/annotate4.png)

*Source: OMERO guide, Annotate data; linked, not copied.*

- **What it is:** "Add filter" stacks filters on the current container:
  name, tag (several), rating, unrated and key-value. A key whose values
  are all numbers gets `<`, `>` and `=`. Filters work within the open
  dataset only.
- **Patina:** **MVP (P3)**, the same stackable filters, but able to run
  over the whole project, not just one dataset.

### Search

- **What it is:** A server-wide Lucene index, updated in the background,
  over names, descriptions, tags, key-value pairs (`key:value` syntax),
  comments and attached file text. An Advanced tab passes Lucene syntax
  through (`AND`, `NOT`, `name:`, fuzzy `~`). The docs warn against
  spaces, `*`, `?` and `^` in keys.
- **Patina:** **Later.** Project-level filtering covers P3; full-text search
  across projects (SQLite FTS5 locally, the server's index remotely) comes
  with the server. Do not copy the key syntax pitfalls: keys are matched
  exactly, never parsed.

## Display settings as organisation

- **What it is:** Rendering settings are saved per image and per user.
  OMERO.web can copy and paste them, "Save to All" for a dataset, reset a
  dataset to imported settings, and show other users' settings as
  thumbnails to apply.
- **Patina:** **MVP (P3)** for saved settings per slide, copy and paste,
  and "apply to all slides in dataset" (key for multiplex cohorts).
  **Later (P5)** for per-user settings and "use another user's settings".

## Ownership, groups and moving data

Covered in [permissions.md](permissions.md). The parts that shape
organisation:

- Every container, link and annotation has one owner and one group. You
  cannot put your image into a colleague's dataset in a read-annotate
  group, or take theirs out of it.
- Moving data to another group (`chgrp`) carries containers, images and
  annotations, but **drops links** to anything that stays behind, such as a
  colleague's dataset or a tag used elsewhere. OMERO.web lists what will be
  moved and what will be unlinked before it acts.
- Changing owner (`chown`) is for admins and group owners.
- "Shares" (ad hoc sharing outside groups) are discontinued; duplicating
  data is the suggested replacement.

**Patina:** record `created_by`, `created_at` and `updated_at` on every row
from P3 (the OS user name locally), so server projects add owner and group
without a migration. Moving between projects or groups is **Later (P5)**,
and should copy OMERO's "what will be unlinked" preview.

## How OMERO.web presents it

| Area | What it does | Patina |
| --- | --- | --- |
| Header | Group and user switcher ("Lab1 > All members"), search box, Activities spinner for long jobs | Source switcher (This computer, servers) in P3; group switcher P5; activity list P4 |
| Left tree | Tabs: **Explore** (projects, datasets, orphans; screens, plates), **Tags**, **Public**; toolbar: new project, dataset, tag, tag set; copy, cut, paste link; delete; refresh | Project tree with datasets and Unsorted in P3; By tag view in P3; Public is P5+ |
| Centre | Thumbnails with a zoom slider, or a list ("table") layout; Add filter bar; Shift/Ctrl multi-select | Thumbnail grid and list in P3, with the filter bar |
| Right | Tabs General, Acquisition, Preview; General is the annotation accordion; works on multi-selections | Details panel in P3: Slide (name, description, file, pixel size), Tags, Key-values, Summary (annotation counts); Preview is our viewer |
| Context menu | Open with (viewers, OMERO.figure), Move to group, Change owner, Rendering settings, Download, Scripts | Open, Add to dataset, Move to dataset, Remove, Copy and paste display settings, Reveal file in P3 |
| Deep links | `webclient/?show=image-123` opens the tree at that image | `patina://` links and `--open` paths Later; server URLs P5 |

## What not to copy

- **Link ownership surprises.** OMERO's docs spend pages on who owns a link
  made by an admin on someone's behalf. Patina's local store has one user;
  the server should make container membership belong to the container's
  owner.
- **Delete that reaches into other datasets.** Keep "remove from this
  dataset" and "remove from project" apart, and never delete originals.
- **Explicit Save buttons** for metadata edits; autosave as the rest of
  Patina does.
- **Folders and typed annotations** that the main client cannot show.

## Sources

- [Folders in the OMERO model](https://omero.readthedocs.io/en/stable/developers/Model/Containers.html)
- [Working with annotations](https://omero.readthedocs.io/en/stable/developers/Model/StructuredAnnotations.html)
- [Map annotations](https://omero.readthedocs.io/en/stable/developers/Model/KeyValuePairs.html)
- [Deleting in OMERO](https://omero.readthedocs.io/en/stable/developers/Modules/Delete.html)
- [Manage tags (CLI)](https://omero.readthedocs.io/en/stable/users/cli/tag.html)
- [Search and indexing](https://omero.readthedocs.io/en/stable/sysadmins/search.html)
- [Customization: orphaned container](https://omero.readthedocs.io/en/stable/sysadmins/customization.html)
- [OMERO guide: Data management](https://omero-guides.readthedocs.io/en/latest/introduction/docs/data-management.html)
- [OMERO guide: Annotate data and filter](https://omero-guides.readthedocs.io/en/latest/introduction/docs/annotate.html)
- [OMERO guide: Search for data](https://omero-guides.readthedocs.io/en/latest/introduction/docs/search-omero.html)
- OMERO.web source: `omeroweb/webclient/templates/webclient/data/icon_header_underscore.html`
  (filters and layouts), `static/webclient/javascript/ome.right_panel_mapanns_pane.js`
  (which key-value blocks are editable), `tree.py` (ratings, tag sets)
- OMERO model mappings: `containers.ome.xml`, `fs.ome.xml`, `annotations.ome.xml`, `screen.ome.xml`
