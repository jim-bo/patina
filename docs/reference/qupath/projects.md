# QuPath: projects

A QuPath project is a folder that lists images (by path or URI, never copied)
and stores everything made for them: objects, metadata, classifiers,
scripts and thumbnails. It is the unit people share and the unit batch
analysis runs over. Patina's P3 replaces the folder of JSON with SQLite
behind `ProjectStore`, adds datasets, and keeps the same "images stay where
they are" rule.

![Import images dialog listing image paths with options for reader, image type and rotation](../images/qupath/project_import.png)

*Adding images to a project. Source: [QuPath docs, Projects](https://qupath.readthedocs.io/en/stable/docs/tutorials/projects.html), CC BY 4.0.*

Compared with OMERO, with the proposed Phase 3 scope: [../projects-compared.md](../projects-compared.md).

Sources: [Projects](https://qupath.readthedocs.io/en/stable/docs/tutorials/projects.html),
[Project structure](https://qupath.readthedocs.io/en/stable/docs/reference/projects_structure.html).

## Creating and opening

- **What it is:** Create a project in an empty folder; open one by choosing or
  dropping the folder. Recent projects are remembered.
- **How users use it:** Drag an empty folder onto QuPath, then drag images
  onto the window.
- **Patina:** **MVP (P3).** Drag-and-drop of a folder and of images is worth
  copying exactly.

## Adding images

- **What it is:** Add files or URIs (including OMERO links) with options:
  which reader to use, image type, rotate by 90° steps, auto-build a pyramid
  for large single-resolution images, import objects stored in the file, and
  pick which series to add from multi-image files.
- **Patina:** **MVP (P3)** for files, image type and series choice;
  **Later** for rotation and auto-pyramids; **Later (P5)** for remote URIs.

## Project image list

- **What it is:** The Project tab lists images with thumbnails; hover shows a
  bigger thumbnail and file info; double-click opens. Sort by name, URI,
  import order or any metadata key; filter by text; remove images (data goes
  to the recycle bin where possible).
- **Patina:** **MVP (P3).** Group by dataset as well, so the local tree
  matches the server's project > dataset > slide shape.

## Image metadata

- **What it is:** Free key-value pairs per image (for example `Patient: 12`,
  `Stain: Ki67`), used for sorting, grouping and filtering. The Image tab
  shows reader metadata (size, pixel size, channels, magnification) and lets
  users fix wrong values; edits are remembered and can be reset.
- **Tags:** current QuPath source also stores a set of string `tags` per
  entry, but the project browser does not show them yet.
- **Grouping:** "Sort by" a metadata key groups the image list under that
  key's values; this is QuPath's only hierarchy.
- **Patina:** **MVP (P3)** for key-value metadata, tags, group-by-key and editable pixel size;
  this lines up with OMERO's map annotations (see
  [../omero/data-model.md](../omero/data-model.md)).

## Blinding

- **What it is:** "Mask image names" swaps names for random IDs, and
  thumbnails can be hidden, for blinded scoring.
- **Patina:** **Later.** Cheap and useful for research scoring studies.

## Moved files

- **What it is:** If images move, QuPath asks for new locations and can fix
  many paths at once by search-and-replace on the path prefix ("Check project
  URIs").
- **Patina:** **MVP (P3).** Store paths relative to the project where
  possible and offer prefix replacement.

## What is stored

| QuPath file | Contents | Patina equivalent (P3) |
| --- | --- | --- |
| `project.qpproj` | JSON list of entries: reader and URI, entry ID, name, a random masked name, metadata | `slides` and `datasets` tables |
| `data/<id>/data.qpdata` | Serialised object hierarchy for one image | `annotations` and `detections` tables (detections maybe as a blob or Parquet per slide) |
| `data/<id>/summary.json` | Small summary for previews | Derived columns or a cache table |
| `data/<id>/thumbnail.jpg` | Thumbnail | Thumbnail blob or cache file |
| `classifiers/classes.json` | Project class list | `classes` table |
| `classifiers/pixel_classifiers/`, `object_classifiers/` | Saved classifiers as JSON | `classifiers` table (JSON) |
| `scripts/` | Project scripts | Later |

A project can have several `.qpproj` files that point at the same data, for
example one per computer with different image paths, or a train/test subset.
**Patina:** **Skip** that trick; per-machine path mapping and saved filters
solve the same problems more safely.

## Standalone `.qpdata` files

- **What it is:** Objects for an image can be saved without a project, next
  to the image or anywhere.
- **Patina:** **Skip.** Use GeoJSON export for single-image exchange, and
  auto-create a scratch project when someone opens a lone slide.
