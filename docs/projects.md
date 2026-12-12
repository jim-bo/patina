# Projects

A Patina project is one file, `NAME.patina`, that keeps everything you do
with a set of slides: which slides belong to it, how they are grouped, their
tags and metadata, each slide's annotations and display settings. The slide
files stay where they are. Patina never moves, changes or deletes them.

The project file is SQLite, so it is a single file you can copy, back up or
open with any SQLite tool. Slide paths inside the project's folder are stored
relative to it, so a project folder with its slides can move as a whole.

The design, and how it compares with OMERO and QuPath, is in
[reference/projects-compared.md](reference/projects-compared.md).

![A project in the browser](screenshots/project-browser.png)

## Starting

With nothing open, Patina shows a start screen: open a slide, try the demo
slide, create a project or open one, and a list of the last ten projects you
opened. A project whose file has moved or gone shows greyed out, with its
path on hover.

### Slides opened without a project

A slide file opened with no project open (File > Open slide…, drag and drop,
or `patina SLIDE`) goes into a scratch project, `scratch.patina` in Patina's
settings folder. Its annotations and display settings are saved there the
same way as in any project, so opening the same file again later brings them
back. The scratch project stays out of the way: it has no browser, it is not
in the recent list, and `project.*` commands treat it as "no project open".
Open or create a real project to organise slides; slides opened while a real
project is open are not added to either.

The settings folder is `PATINA_CONFIG_DIR` if set, otherwise
`~/.config/patina` (or `$XDG_CONFIG_HOME/patina`) on Linux,
`~/Library/Application Support/Patina` on macOS and `%APPDATA%\Patina` on
Windows. It also holds `recent-projects.json`.

## Organising slides

- **Datasets** group slides inside a project. A slide can be in several
  datasets at once ("Add to dataset"), or moved between them ("Move to
  dataset"). Slides in no dataset show under **Unsorted**. Deleting a
  dataset never removes its slides; they stay in their other datasets or go
  to Unsorted.
- **Tags** are project-wide labels. Add them to one slide or a whole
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

File > New project… or Open project… (Ctrl/Cmd+Shift+O) shows the project
browser, laid out like OMERO.web:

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
else's work. Removing a slide from the project puts its record, annotations
and display settings in the project trash (`project.trash` lists it).

## Display settings

Each slide keeps its brightness, contrast, gamma and, for multichannel
slides, each channel's colour, range and visibility. Image > Copy display
settings (Ctrl/Cmd+Shift+C) and Paste display settings (Ctrl/Cmd+Shift+V)
copy them between slides; in the browser, paste onto a selection, or use
`project.paste-display` with a `dataset` to apply them to every slide in
it. Channel settings apply only to slides with the same number of channels.

## Importing

- **Slides:** File > Add slides… takes files or a folder (searched for
  slide files; `.zarr` folders count as one slide). Pick a dataset or name a
  new one and add tags in the same step. Dropping files on the browser adds
  them too.
- **Metadata from CSV:** File > Import metadata from CSV… One column names
  the slides, by slide name or file name, with or without the extension;
  Patina picks the column that matches the most slides and shows a preview of
  matched and unmatched rows before writing anything. Every other column
  becomes a key. Importing a file with the same name again replaces what the
  last import wrote and leaves your own pairs alone.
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
| `project.new`, `project.open`, `project.close` | Create (`path`, `name`), open (`path`) or close a project |
| `project.info`, `project.recent` | Name, counts, datasets and tags; recently opened projects |
| `project.add-slides` | `paths` (files or folders), optional `dataset` (created if new) and `tags` |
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
| `project.import-qupath` | `qpproj`, and `path` to create a new Patina project for it |
| `project.copy-display`, `project.paste-display`, `project.reset-display` | Display settings between slides or onto a `dataset` |
| `project.relink` | Replace a path prefix (`from`, `to`) for moved files |
| `project.trash` | What was removed, for recovery |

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

## For developers

`ProjectStore` in `patina-core` is the interface: the Phase 3 calls
(datasets, tags, key-values, `query_slides`, display settings, thumbnails,
trash, relink) have default bodies that return `Unsupported`, so the future
server store (Phase 5) can implement them one at a time. `patina-project`
holds the SQLite store (`LocalStore`, schema version 1) and the QuPath
reader. The CSV import and the filter logic live in `patina-core`, so a
server can reuse them.

## Not yet

- No tag sets, ratings, comments, file attachments or full-text search;
  see the "Later" table in
  [reference/projects-compared.md](reference/projects-compared.md).
- Multi-image files are added as their first image; Patina's readers do not
  list series yet, so there is nothing to group.
