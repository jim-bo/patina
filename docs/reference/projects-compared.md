# Projects: OMERO, QuPath and Patina Phase 3

OMERO and QuPath organise slides in opposite ways. OMERO is a shared
database: images sit in a project > dataset hierarchy and carry
annotations (tags, key-value pairs, comments, ratings, files) that many
users add and filter on. QuPath is a folder on one computer: a flat list of
images with free key-value metadata, where the real work is the objects
drawn on each image. Patina's Phase 3 takes QuPath's "folder you own,
images stay where they are" model and gives it OMERO's shape, so a local
project and a future server project look the same.

This page compares the two, then proposes what Phase 3 builds and what
waits. The details behind each row are in
[omero/organising-data.md](omero/organising-data.md) and
[qupath/projects.md](qupath/projects.md). If this page and the plan doc
disagree, the plan doc wins.

Researched December 2026: OMERO 5.6 (docs at `45ef386`, OMERO.web at
`27235a9`) and QuPath source at `1657097` (0.8.0 in progress; 0.7.1 is
the latest release).

## Side by side

| Concept | OMERO | QuPath | Patina Phase 3 proposal |
| --- | --- | --- | --- |
| Unit people open and share | A server login; the user browses groups | A project folder with `project.qpproj` | A project: one SQLite file (`*.patina`) plus a sidecar folder for thumbnails and caches |
| Hierarchy | Project > Dataset > Image; Screen > Plate > Well > Image; API-only Folders | None: a flat image list. "Sort by" a metadata key groups the list under that key's values | Project > Dataset > Slide, plus a virtual **Unsorted** node |
| Image in several groups | Yes: "Copy Link" puts one image in several datasets and one dataset in several projects | Only by duplicating the entry (with or without its data) | A slide can be in several datasets of its own project; a dataset belongs to one project |
| Images without a group | "Orphaned Images" virtual container | Not applicable | Unsorted |
| Where pixels live | Uploaded to the server's managed repository as filesets | Left in place; the entry stores a URI and reader | Left in place; the slide stores path(s), series index and reader |
| Multi-image files | One fileset, many images, deleted together | Choose series in the import dialog; one entry each | Series grouped under their file in the add dialog; one slide each |
| Free metadata | Key-value blocks per user and namespace, ordered, duplicates allowed | One `Map<String,String>` per entry | Ordered key-value pairs per slide with a `source` (user, reader, import) |
| Labels | Tags and tag sets, shared across users | Entry `tags` exist in the data model (current source) but the project browser does not show them | Project-wide tags on slides |
| Description | Project, dataset, image | Per entry | Project, dataset, slide |
| Bulk metadata | `omero metadata populate` from CSV | Scripting only | Import metadata from CSV with a match preview |
| Comments, ratings, files | Yes, per user | No | Later |
| Finding slides | Stackable filters in a dataset (name, tag, rating, key-value with `<` `>` `=`); server-wide Lucene search | Text or regex filter on names; sort or group by a metadata key | Stackable filters over the whole project (name, tag, key-value with numeric comparisons); group by key |
| Display settings | Per image per user; copy, paste, save to all in dataset | Saved with the image data | Per slide; copy, paste, apply to a dataset |
| Objects on the image | ROIs, saved explicitly, per image | The object hierarchy in `data.qpdata` (annotations, detections, TMA) | Annotations (already in Phase 2), per slide with revisions |
| Classes | None (ROIs have no class) | Project class list in `classifiers/classes.json` | Project class list (already in Phase 2) |
| Owner and history | Owner, group and events on every object | None | `created_by`, `created_at`, `updated_at` on every row |
| Deleting | Final; contents linked elsewhere survive; deleting an image removes it from every dataset | Removing an entry deletes its data folder (to the recycle bin where possible) | Never touches originals; deleting a dataset moves slides to Unsorted; removed slides' data goes to a project trash |
| Moved files | Not an issue (files are on the server) | "Check project URIs" with prefix replacement | Paths stored relative to the project where possible; prefix relink dialog |
| Blinding | No | "Mask image names" | Later (Phase 6 reader studies need it) |
| Access control | Groups with four permission levels | None | None locally; Phase 5 server |

![QuPath's Import images dialog](images/qupath/project_import.png)

*QuPath's add-images dialog. Source: [QuPath docs,
Projects](https://qupath.readthedocs.io/en/stable/docs/tutorials/projects.html),
CC BY 4.0.*

## What a QuPath project file holds

From `DefaultProject.writeProject` in the QuPath source, `project.qpproj`
is JSON with `version`, `createTimestamp`, `modifyTimestamp`, `uri` (the
project's own location, used to fix moved projects), `lastID` and
`images`. Each image entry holds the server builder (reader and URI), an
`entryID`, `imageName`, a `randomizedName` (for masking), `description`,
`metadata` (a string map) and `tags` (a string set). Everything else is in
`data/<entryID>/`: `data.qpdata` (Java-serialised objects), `server.json`,
`summary.json` and `thumbnail.jpg`. Project classes and classifiers sit in
`classifiers/`.

**Patina:** read `project.qpproj` to import a QuPath project's slides,
names, descriptions, metadata and tags (**P3**). Do not parse
`data.qpdata`; users bring objects across as GeoJSON, which Phase 2
already imports.

## Phase 3 scope

Built in December 2026; [../projects.md](../projects.md) describes what
shipped and what is still open.

The user's guidance (December 2026): document everything, but Phase 3 need
not build it all. "Later" items keep their place in the schema where that is
cheap, so they do not force a migration.

### Build in Phase 3

1. **Project file.** One SQLite file per project, opened by double-click,
   drag and drop or File > Open; recent projects list. A lone slide opened
   without a project goes into a scratch project.
2. **Datasets.** Create, rename, describe, delete (slides fall back to
   Unsorted). Slides can be in several datasets; the UI offers "Add to
   dataset" and "Move to dataset", and drag and drop in the tree.
3. **Adding slides.** Files and folders, drag and drop; series of one file
   grouped; pick or create a target dataset and apply tags in the same
   dialog. Thumbnails generated in the background.
4. **Slide fields.** Name, description, added date, source path(s), series,
   reader, pixel size (editable, with reset) and channel names (editable,
   "apply to dataset").
5. **Tags.** Project-wide tags; add or remove on a multi-selection; filter
   by tag; a "By tag" view in the tree.
6. **Key-value metadata.** Ordered pairs per slide with a source; bulk edit
   on a selection; one value per key per source.
7. **CSV metadata import.** Match rows by slide name or path, preview
   matched and unmatched rows, write pairs under `import:<file name>`;
   re-import replaces.
8. **Finding.** Stackable filters (name, tag, key-value with `=`, `<`, `>`)
   over the whole project; sort and group by any key.
9. **Browser layout.** OMERO.web's three panes: tree (datasets, Unsorted, By
   tag) on the left; thumbnail grid or list with a size slider in the
   centre; a details panel on the right (Slide, Tags, Key-values, Summary of
   annotation counts by class).
10. **Display settings.** Saved per slide; copy and paste; apply to all
    slides in a dataset; reset to defaults.
11. **Safety.** Never delete originals; project trash for removed slides'
    annotations; relink moved files by prefix; autosave.
12. **QuPath import.** Read `project.qpproj` into a new Patina project.
13. **Details on every row.** `created_by`, `created_at`, `updated_at`.
14. **Commands and MCP.** Every action above is a registry command, so the
    MCP server and `--automation` can create datasets, tag slides, set
    metadata and run filters.

### Later

| Feature | When | Why it waits |
| --- | --- | --- |
| Tag sets; tags on datasets and projects | Later | Key-value pairs cover controlled vocabularies for now |
| Ratings | Later (P5) | Most useful per user on a server |
| Comments | P5 | Needs multiple users |
| File attachments | Later; uploads P5 | Not needed for analysis; a path link is enough on desktop |
| Measurement tables (OMERO.tables role) | P4 | Belongs with measurements |
| Full-text search across projects | Later (FTS5); server P5 | Filters cover a single project |
| Browse by key ("mapr" style) | Later | Group-by covers the common case |
| Blinded names | Phase 6 | Reader studies define the rules |
| Duplicate a slide entry with its data | Later | Rarely needed; datasets cover most reuse |
| Owners, groups, permissions; move between projects or groups with an "unlinked" preview | P5 | Server features |
| Per-user display settings | P5 | Server feature |
| Deep links (`patina://`) | A dataset's page: `patina://catalog/ID` | Other places later. A link only shows a place, never changes anything |
| Screen, plate, well; folders; typed annotations | Skip | Not pathology workflows, or not shown in OMERO's own client |

### Data sketch

A starting point for the SQLite schema, not a final design:

| Table | Columns (besides `id`, `created_by`, `created_at`, `updated_at`) |
| --- | --- |
| `project` | `name`, `description`, `schema_version` |
| `dataset` | `name`, `description`, `sort_order` |
| `slide` | `name`, `description`, `reader`, `series`, `pixel_size_x`, `pixel_size_y`, `pixel_size_overridden`, `thumbnail` |
| `slide_file` | `slide_id`, `path`, `is_relative`, `role` (main, companion) |
| `dataset_slide` | `dataset_id`, `slide_id` (unique pair) |
| `tag` | `name`, `description`, `colour` |
| `slide_tag` | `slide_id`, `tag_id` |
| `slide_kv` | `slide_id`, `source`, `position`, `key`, `value` (unique `slide_id`, `source`, `key`) |
| `channel_name` | `slide_id`, `index`, `name` |
| `display_settings` | `slide_id`, `json` |
| `annotation_set` | as Phase 2: `slide_id`, `revision`, GeoJSON |
| `path_class` | as Phase 2 |
| `trash` | `kind`, `payload`, `deleted_at` |

`ProjectStore` grows matching async calls: datasets (list, create, rename,
delete, link and unlink slides), slides (add, update fields, remove), tags
(list, create, set on slides), key-values (get, set on slides, import
CSV), `query_slides(filter)` and display settings. The remote store
implements the same calls in Phase 5, adding owner and group.

### Gate

The plan's existing gate stands (closing and reopening restores every
slide, annotation, class and view setting; a crash loses at most the last
autosave). Proposed additions:

- A 100-slide project with a 100-row metadata CSV: import, tag 20 slides in
  one action, and filter by tag plus a numeric key in under 200 ms.
- A QuPath project with metadata and tags opens as a Patina project with
  the same slides, names and metadata.
- Deleting a dataset leaves every slide reachable (in another dataset or
  Unsorted) and never touches an original file.
