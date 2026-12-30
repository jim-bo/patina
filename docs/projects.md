# The slide library and projects

Patina keeps one **slide library** on your computer: a single database in
Patina's settings folder that indexes every slide you have opened or added,
wherever the file lives, with its tags, metadata, annotations and display
settings. **Projects** are collections of those slides, organised into
datasets. A slide can be in any number of projects and is still one record:
tag it, annotate it or change its display settings in one project and every
other project sees the same. It works like a Lightroom catalog: one place
that knows everything, with collections inside it.

A project can still be saved as a standalone file, `NAME.patina`, to share
or back up, and a `.patina` file someone gives you is imported into your
library when you open it. The slide files stay where they are. Patina never
moves, copies, changes or deletes them.

The library and project files are SQLite, so each is a single file you can
copy, back up or open with any SQLite tool. Inside a project file, slide
paths in the file's folder are stored relative to it, so a project folder
with its slides can move as a whole.

The design, and how it compares with OMERO and QuPath, is in
[reference/projects-compared.md](reference/projects-compared.md).

![A project in the browser](screenshots/project-browser.png)

## Starting

With nothing open, Patina shows Home: buttons to open a slide, create a
project, open a project file, open the slide library or try the demo slide.
Below them are the slide you have open, if any, to carry on with; the
library's projects as cards, last opened first, each with a picture from its
first slide; your recent slides; and the cases waiting for you. Click a card
to open it.

### Where the library is

The library is `library.db` in Patina's settings folder:
`PATINA_CONFIG_DIR` if set, otherwise `~/.config/patina` (or
`$XDG_CONFIG_HOME/patina`) on Linux, `~/Library/Application Support/Patina`
on macOS and `%APPDATA%\Patina` on Windows. Back it up like any other file
(with Patina closed).

### Slides opened on their own

A slide file opened with File > Open slide…, drag and drop, or `patina
SLIDE` opens by itself, in the library. Its annotations and display settings
are saved the same way as in any project, so opening the same file again later
brings them back, and it shows in File > Slide library (Ctrl/Cmd+Shift+L)
under "Not in a project" until you put it in one. A file that the open project
has already opens there.

So does a slide opened from the [Data catalog](reference/catalog.md), under the
name the catalog gives it.

A project that is open stays open behind the slide: **Projects** in the rail
goes to it, and **Viewer** back to the slide. **Add to** the project, beside the
breadcrumb, puts the slide in the project and carries on there. The button is
there for projects on this computer.

### Upgrading from an older Patina

Before the library, each project was its own file, slides opened on their
own went into `scratch.patina` in the settings folder, and the start screen
listed `recent-projects.json`. The first time a newer Patina starts, it
creates the library and imports the scratch project's slides and every
project file in that recent list that still exists. The old files are read,
never changed, and can be deleted once you are happy. Any other project file
is imported when you open it.

## The library view

![The slide library](screenshots/library-browser.png)

File > Slide library shows every slide on this computer in the same browser
as a project, with the projects where a project's datasets go:

- **All slides**, each **project** with its slide count, and **Not in a
  project**. Drop slides on a project to add them to it, double-click a
  project (or right-click > Open project) to open it, right-click to rename
  or delete it. Deleting a project never removes its slides from the
  library; the project goes to the library trash.
- Add slides or a whole folder here to index them without putting them in a
  project.
- **Remove from library** forgets a slide everywhere: it leaves every
  project, and its record, annotations and display settings go to the
  library trash. The file is not touched.

Inside a project, the **Library** button at the top of the tree goes back.
**Remove from project** takes a slide out of that project only; it stays in
the library with everything recorded about it.

## Sharing a project

- **Save project as file…** (`project.export`) writes the open project to a
  new `.patina` file: its slides, datasets, tags, metadata, display
  settings, annotations, detections and thumbnails. It never overwrites a
  file. Save it next to the slides (or in a folder above them) and the paths
  are stored relative to it, so the whole folder can be zipped and sent.
- **Open project file…** (`project.open` with a path) imports a `.patina`
  file into the library and opens it. The file is read, never changed;
  files from older Patina versions are upgraded in memory. The project keeps
  its id, so opening the same file again opens the project already in the
  library instead of importing it twice. Slides the library already has (the
  same file) are not added again: the project gets the existing slide, keeps
  the library's tags, values and annotations, and adds what the file has
  that the library does not. Annotations that differ go to the library trash
  (`project.trash`), so nothing is lost.

## Organising slides

- **Datasets** group slides inside a project. A slide can be in several
  datasets at once ("Add to dataset"), or moved between them ("Move to
  dataset"). Slides in no dataset show under **Unsorted**. Deleting a
  dataset never removes its slides; they stay in their other datasets or go
  to Unsorted.
- **Tags** are labels in the library; a project lists the tags its slides
  use. Renaming a tag renames it everywhere; deleting one in a project takes
  it off that project's slides (and deletes it once no slide has it). Add them to one slide or a whole
  selection, drag slides onto a tag in the tree, or click a tag to see its
  slides.
- **Key-value pairs** are free metadata per slide. Each pair records its
  source: `user` for what you type, `reader` for what Patina read from the
  file (size, levels, vendor, pixel size), `import:FILE` for a CSV import and
  `import:qupath` for a QuPath project. A slide has one value per key per
  source.
- **Details**: every project, dataset, slide and tag records who made it and
  when (`created_by`, `created_at`, `updated_at`). Changes an agent makes are
  recorded as `agent`, scripts as `script`.

## The browser

File > New project… asks for a name and opens the new, empty project;
opening a project shows its browser, laid out like OMERO.web:

- **Left:** All slides, the datasets, Unsorted and the tags, with counts.
  Right-click a dataset to rename or delete it. Drop slides on a dataset to
  add them to it (hold Shift to move them out of the dataset you are
  viewing), or on a tag to tag them.
- **Centre:** thumbnails (or a list with the first metadata columns), with a
  size slider. Filters stack: name text, any number of tags, and key-value
  conditions (`=`, `!=`, `<`, `<=`, `>`, `>=`, `contains`, `exists`). Values
  that are numbers compare as numbers, so `age > 60` does what you expect.
  Sort by name, date added or any key.
- **Right:** the selection's details. For one slide: name, path, reader,
  pixel size (edit it, or Reset to the file's value), channel names,
  description, datasets, tags, key-value pairs and annotation counts by
  class. For several: add or remove tags and pairs on all of them at once.

Click to select, Ctrl/Cmd-click to add to the selection, Shift-click for a
range. Double-click a slide to open it; the button in the menu bar (or
Ctrl/Cmd+Shift+P) switches back to the browser.

Thumbnails and file details are read in the background when slides are
added. A slide whose file cannot be read shows "missing"; use File > Relink
moved slides… to point every path under one folder at another.

## Saving

Annotations and display settings are saved to the project automatically, a
second after the last change, when you switch slides, close the project or
quit. A crash loses at most that last second.

Annotations use the revision check from Phase 1: a save based on an older
revision than the stored one is refused rather than overwriting someone
else's work. Removing a slide from a project or a prediction layer from a
slide, deleting a dataset, project or tag, and import conflicts are recorded in the trash (`project.trash` lists
it; in the library view it lists everything).

**Undo** (⌘Z) takes back changes to the open project too: tags, datasets,
values, names, saved display settings, and what was deleted or removed. The Edit
menu names the change it will take back. That includes importing, mapping and
removing patient data, which does not go to the trash. Adding slides and importing metadata or
a QuPath project are not undone this way.

**Trash…**, below the tags and in the File menu, shows what was removed from
the open project or the library and puts it back. A slide comes back with its
annotations, cells, notes, tags, values, display settings, datasets and
registrations; a dataset or a tag comes back on the slides that had it; in the
library a project comes back with its datasets, though not with what was in its
own trash. A prediction layer comes back on its slide, still saying who saved
it and when. If part of it is gone by now, such as a dataset deleted since,
Patina says what is missing. When a slide has been added again and has other
annotations by then, the two sets change places instead of one replacing the
other. A project deleted from a server is kept for its administrator, and does
not come back this way.

## Display settings

Each slide keeps its brightness, contrast, gamma and, for multichannel
slides, each channel's colour, range and visibility. View > Copy display
settings (Ctrl/Cmd+Shift+C) and Paste display settings (Ctrl/Cmd+Shift+V)
copy them between slides; in the browser, paste onto a selection, or use
`project.paste-display` with a `dataset` to apply them to every slide in
it. Channel settings apply only to slides with the same number of channels.

## Importing

- **Slides:** File > Add slides… takes files; File > Add folder of slides…
  takes a folder and finds every slide in it and its subfolders (hidden
  folders are skipped). An OME-Zarr image counts as one slide, whether its
  folder is named `.zarr` or just holds Zarr metadata (`.zattrs` or
  `zarr.json`); picking a folder or file inside one adds the whole image.
  Files of CT, MRI and PET scans in the folder stay out, and Patina says how
  many: open them with File > Open folder.
  Pick a dataset or name a new one and add tags in the same step. Dropping
  files or folders on the browser adds them too. With nothing open, slides
  are added to the library. A file the library already knows is the same
  slide, never a copy.
- **Metadata from CSV:** File > Import metadata from CSV… One column names
  the slides, by slide name or file name, with or without the extension;
  Patina picks the column that matches the most slides and shows a preview of
  matched and unmatched rows before writing anything. Every other column
  becomes a key. Importing a file with the same name again replaces what the
  last import wrote and leaves your own pairs alone.
- **Patient data from a file:** File > Import patient data… takes a table with
  one row for each patient or sample: CSV, TSV, a cBioPortal clinical file or an
  Excel workbook. Patients are matched to the slides' `Case` values. Before
  anything is stored, Patina shows how many of the project's patients are in the
  table, which columns it left out because they may identify a person, and which
  columns could be compared with other studies. Untick what is wrong. The same
  file again replaces the table.
- **Published patient data:** File > Add published patient data… reads the
  tables that a catalog study published about its patients, now for TCGA and
  SurGen, and shows their licence and what can't be compared. Patient data is
  kept in a project: for a slide that is open by itself, Patina offers to make
  one with it. See
  [Patient and sample data](reference/clinical.md).
- **QuPath projects:** File > Import QuPath project… reads `project.qpproj`
  and adds its images with their names, descriptions, metadata and tags. If
  the QuPath project folder has moved since it was saved, images that were
  inside it are found at the same place in the new location. QuPath's
  objects (`data.qpdata`) are Java-serialised and are not read; export them
  from QuPath as GeoJSON and import that into the opened slide.

## Commands, scripts and agents

Every project action is a registry command, so `--automation` scripts and AI
agents (`patina --mcp`, where `project.add-slides` becomes the tool
`project_add_slides`) can do everything the browser does. Commands that take
`slides` accept ids or exact names and default to the browser's selection,
then the open slide.

| Command | What it does |
| --- | --- |
| `project.new`, `project.open`, `project.close` | Create (`name`) in the library, open (`path`: a library project's id or name, or a `.patina` file to import) or close a project |
| `library.open` | Open the whole library: every slide, with the projects as its groups |
| `project.export` | Write the open project to a new `.patina` file (`path`) |
| `project.info`, `project.recent` | Name, counts, datasets and tags; the library's projects, last opened first |
| `project.add-slides` | `paths` (files or folders, searched recursively), optional `dataset` (created if new) and `tags`; into the library if no project is open |
| `project.list-slides`, `project.slide` | Slides that pass a query, or one slide with everything recorded about it |
| `project.filter`, `project.select` | Set the browser's tree node, filters and order; select slides |
| `project.open-slide` | Open a slide with its saved annotations and display settings |
| `project.update-slide` | `name`, `description`, `pixel_size` (`[x, y]`, a number, or `null` to reset), `channel_names` |
| `project.remove-slides` | Remove from the project (files untouched; annotations to the trash) |
| `project.create-dataset`, `project.update-dataset`, `project.delete-dataset` | Datasets by id or name |
| `project.link`, `project.unlink`, `project.move` | Add slides to, take them out of, or move them into a dataset |
| `project.tag`, `project.update-tag`, `project.delete-tag`, `project.tags` | `add` and `remove` tag names on slides; rename, recolour, delete |
| `project.set-metadata`, `project.remove-metadata` | Pairs as `{"key": "value"}`; `source` defaults to `user` |
| `project.import-csv` | `path`, optional `column`; `dry_run` returns the match preview only |
| `clinical.import`, `clinical.add-published` | Patient data from a file (`path`) or from the study's publisher; `dry_run` says what it would add. In the Mac app only |
| `clinical.tables`, `clinical.map`, `clinical.remove` | The stored tables; which columns give a shared field; remove one |
| `clinical.fields`, `clinical.patients` | The fields that can be compared; the patients that pass conditions on them (`where`) |
| `project.import-qupath` | `qpproj`, and `path` to create a new Patina project for it |
| `project.copy-display`, `project.paste-display`, `project.reset-display` | Display settings between slides or onto a `dataset` |
| `project.relink` | Replace a path prefix (`from`, `to`) for moved files |
| `project.trash`, `project.restore` | What was removed; put one back by its `entry` id |

A query looks like this, and every part is optional:

```json
{
  "filter": {
    "scope": {"dataset": "3"},
    "name": "lung",
    "tags": ["review"],
    "metadata": [{"key": "age", "op": ">", "value": "60"}]
  },
  "sort_by": "age",
  "descending": true
}
```

`scope` is `"all"`, `"unsorted"`, `{"dataset": ID}` or `{"tag": NAME}`.
In the library view, every command works on the whole library and the
"datasets" are its projects: `{"dataset": PROJECT_ID}` is a project's
slides, `"unsorted"` the slides in no project, `project.link` and
`project.unlink` put slides into or take them out of a project, and
`project.create-dataset` makes a project.

Without a settings folder (`StartOptions::config_dir` is `None`, as in most
tests) there is no library: `project.new` with a `path` creates a project
file and `project.open` opens one directly, as before.

## For developers

`ProjectStore` in `patina-core` is the interface: the Phase 3 calls
(datasets, tags, key-values, `query_slides`, display settings, thumbnails,
trash, relink) have default bodies that return `Unsupported`, so a store can
implement them one at a time. The server (`ServerStore`) and the desktop
use the same trait, so the browser works the same on both.

`patina-project` holds the SQLite store, `LocalStore`, for both kinds of
file. Schema version 2 holds any number of projects: `project_slide` says
which slides each project holds, datasets belong to a project, and every
slide-level table (files, tags, key-values, display settings, annotations,
detections) hangs off the slide, so it is shared by every project that holds
it. A store opened as the library also answers to the pseudo-project
`library` (`LIBRARY_ID`), whose "datasets" are the projects. A project file
is the same schema with one project. `LocalStore::open` upgrades version 1
files (one project per file) in place, which is what the server does with
its project files; `import_file` reads a temporary copy and leaves the file
alone. A slide's detections are one value in `detection_set`, or, over 256 MB,
rows of `detection_part`, read and written one at a time (`detections.rs`); a
Patina from before the parts says that such a set is newer than it is. `import_file` and `export_project` (in `transfer.rs`) copy a project
between stores, joining slides by their main file. The QuPath reader lives
there too. The CSV import and the filter logic live in `patina-core`, so a
server can reuse them.

## Not yet

- No tag sets, ratings, comments, file attachments or full-text search;
  see the "Later" table in
  [reference/projects-compared.md](reference/projects-compared.md).
- Multi-image files are added as their first image; Patina's readers do not
  list series yet, so there is nothing to group.
- The library is per computer. Sharing between people is by project files,
  or through a Patina server.
