# OMERO: import

Getting data into OMERO is a deliberate step: files are uploaded (or linked)
into the server's managed repository, read with Bio-Formats, and placed in a
dataset. Patina's desktop app does not import (it reads files in place), so
this page matters for the optional server (P5) and for how projects
reference slides.

![OMERO.insight importer showing a queue of files and their target dataset](https://raw.githubusercontent.com/ome/omero-guide-upload/master/docs/images/importinsight4.png)

*Desktop import in OMERO.insight. Source: [OMERO guide, Import using the desktop client](https://omero-guides.readthedocs.io/en/latest/upload/docs/import-desktop-client.html), © OME, BSD licence; linked, not copied.*

Sources: [Import guides](https://omero-guides.readthedocs.io/en/latest/upload/docs/import.html),
[CLI import](https://omero-guides.readthedocs.io/en/latest/upload/docs/import-cli.html),
[OMERO.dropbox](https://omero-guides.readthedocs.io/en/latest/upload/docs/import-dropbox.html),
[In-place import](https://omero.readthedocs.io/en/stable/sysadmins/in-place-import.html),
[Import scenarios](https://omero.readthedocs.io/en/stable/sysadmins/import-scenarios.html),
[Metadata import](https://omero-guides.readthedocs.io/en/latest/upload/docs/metadata.html),
[OMERO.FS](https://omero.readthedocs.io/en/stable/developers/ImportFS.html).

## Ways to import

| Method | What it is | How users use it | Patina |
| --- | --- | --- | --- |
| Desktop importer (OMERO.insight) | Pick files or folders, choose target project/dataset (or a new one), queue, upload; per-file progress and errors. | The main route for most users; OMERO.web cannot import. | **Later (P5)**: "add slides" in the Patina app, pointed at a remote project, uploads them. Same dialog as local add. |
| Command line (`omero import`) | Scripted import with target (`-d Dataset:123`), name, description, bulk-import YAML, skip options (for example skip thumbnails or checksum). | Facilities and power users; cron jobs. | **Later (P5)**: `patina upload` |
| In-place import (`--transfer=ln_s`) | Admin-only: register files already on the server's filesystem by symlink instead of copying. | Facilities with big data on shared storage. Docs warn files must never move or be deleted. | **Later (P5)**: the Patina server should read slides from mounted storage by path, since hospitals keep archives in place. |
| OMERO.dropbox | Watched folder per user on the server; files copied there are imported automatically. | Microscope PCs that drop files into a share. | **Later**; a "watch folder" is useful for scanners, but not before P5 is solid. |
| Import as another user | Admins or restricted admins import on behalf of a user (`--sudo`), into that user's group. | Imaging facility imports for its customers. | **Later (P5)** |

## What happens during import

- **Upload and checksum** of every original file into the managed
  repository, grouped as a fileset, under a user/date folder layout.
- **Bio-Formats** reads metadata and pixels; the image appears in the chosen
  dataset with thumbnails.
- **Pyramid generation** runs in the background for large images that are not
  already pyramidal; the image is viewable at low resolution until it
  finishes.
- **Errors** (unsupported format, partial files) are reported per file, with
  a way to send the error report.

**Patina:** for P5, record file → slide provenance with checksums, and
convert to OME-Zarr in the background where the plan calls for it, while the
original stays readable. Show conversion progress on the slide card.

## Importing metadata

- **What it is:** CSV files mapped to key-value pairs (or OMERO.tables) on
  projects, datasets or images, using the `omero metadata populate` CLI
  plugin and a "bulkmap" YAML config. The web app OMERO.mde (metadata editor)
  helps fill in structured metadata by hand.
- **How users use it:** Prepare a spreadsheet with one row per image name and
  columns per key; run the CLI; check the key-value pairs in the web client.
- **Patina:** **MVP (P3)** for "import a CSV of slide metadata" matched by
  file name, in the app, with a preview of what will be set. This is a
  common need for cohort studies.

## Formats and OME-Zarr

OMERO relies on Bio-Formats for reading, and the OME community now promotes
OME-Zarr (NGFF) for cloud-friendly storage; `omero-zarr` exports OMERO
images to OME-Zarr. **Patina:** OME-Zarr is already the plan's server
storage format; reading OME-Zarr on desktop is **Later**.
