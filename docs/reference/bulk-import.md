# Bulk slide import and study import (research)

Researched 2026-12-13 for a proposed Phase 12. Nothing here is built yet.

**Recommendation in one paragraph.** Make bulk import one pipeline in one new
crate, `patina-import`, that the desktop app, a new `patina import` command
and the server all run, so a folder of 500 slides behaves the same wherever
it is imported. Every bulk import starts as a **plan**: Patina walks the
folder, groups files into slides (multi-file formats, scenes), proposes
projects, datasets and key-values from the folder layout, file-name patterns
and any sidecar CSV, checks every file for truncation, and shows the plan for
review before anything is written. The plan is a plain table a person, a
script or an agent can edit. Running a plan creates a **job** whose items move
through fixed stages (validate, fingerprint, place, prepare, PHI check,
organise), each recorded, so a re-run skips finished items, a crash resumes
where it stopped and nothing is imported twice. Slides are identified by a
content fingerprint, not by their path, which makes dedup and moved-file
relinking work. On a server, the default is to **register slides in place**
on shared storage, with named storage locations mapping each computer's mount
path to the server's; uploading into server-managed storage over a resumable
chunked protocol (tus) is the second mode, needed by the browser and by labs
without shared storage. Originals stay the source of truth; OME-Zarr is an
optional derivative for the cases that need it, not a conversion of every
slide. A desktop project reaches a server by a one-way **publish** that reuses
the `.patina` export file and uploads only the slides the server cannot
already see or already has.

**The owner's direction (2026-12-12).** Two paths: adding slides one at a
time stays as it is, and a separate, formal **study import** designs a study
from a folder, using predefined study layouts worked out by importing public
studies, with an AI assistant later that looks at the data and asks questions
to fill the study in. Slides are identified by content. The desktop app
orchestrates submissions, and an installable command-line tool loads data
where it lives, for example on a remote data server. Newly imported slides
show as "in process" to others and open only for the submitter until they
are released. The decisions are recorded at the end of this page.

The rest of this page covers where Patina is today, the two paths, prior art, the pipeline,
grouping, validity checks, identity and dedup, the server's ingest modes,
derivatives, how desktop and server relate, permissions and audit, agents, a
build order with gates, and the decisions the owner needs to make.

## Where Patina is today

| Piece | What exists | Where |
| --- | --- | --- |
| Slide library | One `library.db` per computer indexes slides in place; projects are collections; a slide may be in several projects and datasets | `patina-project` (PR 24), [projects.md](../projects.md) |
| Folder scan | **Add folder of slides…** walks a folder (depth 8, hidden entries skipped), picks files by extension, treats an OME-Zarr folder as one slide, leaves out DICOM of scans and counts it, optional dataset and tags | `expand_slide_paths` in `patina-app/src/project.rs`, `project.add` / `project.add-folder` |
| Multi-file slides | `slide_file` rows with a `role` (default `main`); a `series` column on `slide`. Readers do not list series yet, so multi-image files add their first image | `patina-project/src/lib.rs` |
| Dedup | A slide is the same slide when its main file path is the same | library |
| Metadata | CSV import: one column names slides, every other column becomes a key; dry-run preview; re-importing the same file replaces its earlier values | `patina-core/src/metadata_csv.rs` |
| QuPath | `project.qpproj` import, with relinking when the project folder moved | `patina-project/src/qupath.rs` |
| Moving projects | `.patina` export and import (SQLite), paths relative to the file when slides sit below it | `patina-project/src/transfer.rs` |
| Server | `POST /api/v1/projects/{p}/slides` takes a server-side path inside `--slides` roots (administrators anywhere), opens it before adding, audits `slide_add`; a server file picker lists those roots | `patina-server/src/server.rs` |
| Browser | Everything comes from the server; it cannot read local paths | [web.md](../web.md) |
| PHI | `slide_flag.phi` stored on the server (default `unknown`), not enforced; Phase 10 proposes the checks | [phi-checks.md](phi-checks.md) |
| Registration pairs | `registration` table (fixed, moving, method, JSON) | Phase 7, PR 23 |
| Jobs | None yet on the server. Server-side detection is being built now and will need the same kind of queue | — |

What is missing for hundreds of slides: no plan or preview for slide files
(only for CSV metadata), no grouping beyond "one file is one slide", no
validity check before a slide lands (the server opens the header, the desktop
does not), no content identity, no resumable jobs or progress, no upload at
all, and no way to move a desktop project's slides to a server.

## Two paths: add slides, or import a study

| | Add slides (ad hoc) | Import a study (formal) |
| --- | --- | --- |
| For | A few slides, now | A folder of tens to thousands of slides that make a study |
| How | **Add slides…**, drag and drop, `project.add` (as today) | **Import study…** in the desktop app, `patina-import` on a data server, or a plan from an agent |
| Plan | None: each file becomes a slide at once | Always: a study plan is built, reviewed and saved before anything runs |
| Structure | Slide, then dataset and tags by hand | Study layout: project, cases, slides, stains, pairs, key-values, from a template |
| Checks | Header check; fingerprint and PHI check in the background | Full validation, fingerprint and PHI check as job stages |
| Visibility on a server | Visible at once, as today | "In process" until the submitter releases it |

Both paths share the fingerprint (so a slide added by hand and later found in
a study import is the same slide) and the PHI stage.

### Study templates

A study template is a saved set of import rules: folder template, file-name
pattern, sidecar columns and what they mean, which keys define a case, which
stain is the reference for registration, and the name template for slides.
Patina ships a few built in, and a group can save its own. The built-in ones
should come from trying to import real public studies, each one a test case
for the importer:

| Public study (candidate) | What it exercises |
| --- | --- |
| TCGA diagnostic slides (GDC) | Barcodes in file names (`TCGA-<site>-<participant>-<sample>…-DX1.<uuid>.svs`) that encode case and slide type; clinical data as a sidecar table |
| CAMELYON16/17 | Flat folders of TIFFs with separate annotation files and a label table |
| PANDA (prostate grading) | Thousands of slides with a `train.csv` sidecar of grades |
| Orion CRC (already in the test corpus) | H&E and multiplex IF of the same section: pairs to register |
| MCMICRO exemplars | CyCIF cycles and channel-name sidecars |
| An IDR or BioImage Archive study | A file list (first column the file, the rest attributes) and OME-Zarr |
| HTAN imaging | OME-TIFF with metadata manifests and multi-level case/sample ids |

Which of these are licensed for download and how large each is still needs a
check; the "never host data ourselves" rule means Patina fetches them from
their sources, as the test corpus does.

### The study import assistant (later)

An agent reads the scan of a folder (file names, folder shape, formats,
sidecar headers and a few rows) and fills in the study plan with the user,
asking only what it cannot infer: "These 312 files have names like
`S21-0412_A1_CD8.svs`. Is `S21-0412` the case and `A1` the block?", "Which
stain should the others be registered to?", "Column `dx` looks like a
diagnosis; keep it as a key?". It works through the `import.*` commands and
Phase 11's providers, so it gets the same permissions and PHI rules as any
agent (masked names for cloud models). It never starts the job; the person
does, from the reviewed plan.

## Prior art

| Tool | How bulk import works | What to borrow | What to avoid |
| --- | --- | --- | --- |
| [OMERO import](https://omero.readthedocs.io/en/stable/users/cli/import-bulk.html) | `omero import --bulk bulk.yml`: a YAML file points at a TSV whose rows are imports; columns name the target (`Dataset:name:training-set`), the image name and the path; `dry_run`, `continue` (keep going after errors), `exclude` (skip files already imported), `parallel_fileset`, `parallel_upload`, `checksum_algorithm` | The plan-as-a-table idea, dry run, continue-on-error, skip-already-imported, per-target columns | YAML plus TSV indirection; targets as `Type:name:value` strings |
| [OMERO.fs filesets](https://docs.openmicroscopy.org/latest/omero5.4/developers/ImportFS.html) | Bio-Formats turns selected files into import candidates; each candidate is a **fileset**: the files it reads, kept together, moved and deleted as one unit, in its own server folder. Client and server checksum each file and must agree before import starts. Steps: upload, metadata, pixel data, thumbnails | Filesets as the unit of import; the reader decides which files belong together; checksum agreement before commit | Five hard-coded steps with no resumable state |
| [OMERO in-place import](https://omero.readthedocs.io/en/stable/sysadmins/in-place-import.html) | `--transfer` modes: `upload` (default), `upload_rm`, `ln` (hard link), `ln_s` (symlink), `ln_rm`, `cp`, `cp_rm`. Files must not change, move or be renamed afterwards; the data owner protects the only copy; only from a shell on the server | Register-in-place as a first-class mode; the same pipeline with a different "place" step | Server-shell-only; links that silently break when originals move |
| [OMERO.dropbox](https://omero.readthedocs.io/en/stable/sysadmins/dropbox.html) | Per-user watch folders under the repository; waits `dirImportWait` (60 s) after the last new file; multi-file formats wait for their last file. Not for network shares, not for mass copies, write-once | A settle time before importing; waiting for complete filesets | File-system events (do not fire on NFS/SMB) |
| [omero-cli-transfer](https://pypi.org/project/omero-cli-transfer) (1.3.2, June 2026) | `pack` writes a project, dataset or image with `transfer.xml` (links, annotations, ROIs) into a folder, zip or tar; `unpack` imports on another server, optionally `--ln_s` in place and `--merge` into existing containers; `prepare` builds the XML from a plain folder; `--barchive` and `--rocrate` export for archives | One self-describing package for moving a project between machines: Patina already has it in the `.patina` file | Re-importing images that the target already has |
| [QuPath projects](https://qupath.readthedocs.io/en/0.6/docs/tutorials/projects.html) | **Add images** takes files, drag and drop, or a pasted list of URIs; options per batch: image server, image type, rotation, auto-generate pyramids for large single-resolution images, import objects from the file, and an image selector for files with several images. Moved files: missing images shown in red, **Search…** scans a folder and fixes matching paths | Per-batch options; a selector for multi-image files; search-to-relink | No grouping, no metadata, no server |
| [Cytomine](https://mont-cloud16.segi.ulg.ac.be/user-guide/storage) | Uploads go to a personal storage area and are linked to projects later without re-uploading. Format detection by content, not extension. Multi-file formats (VMS, MRXS, VSI) must be zipped. Non-native formats are converted. Visible statuses: UPLOADED, DETECTING FORMAT, EXTRACTING DATA, CONVERTING, DEPLOYING, then DEPLOYED/CONVERTED/EXTRACTED or ERROR FORMAT/EXTRACTION/CONVERSION/DEPLOYMENT. Bulk upload is a zip of many images | Content sniffing; storage separate from projects; a visible per-item status with a named failure stage | Zipping multi-file formats; converting by default |
| [Orbit](https://github.com/mstritt/orbit-image-analysis/blob/master/readme.md) | Image providers: local file system through Bio-Formats, or an OMERO server; import and organisation are left to OMERO | A clean split between "where pixels come from" and the app (Patina's `TileSource`) | — |
| [BioImage Archive](https://www.ebi.ac.uk/bioimage-archive/help-file-list) / [IDR](https://idr.openmicroscopy.org/about/submission.html) | BIA: a file list (TSV or Excel) whose first column is `Files`, every other column an attribute, one list per study component; OME-Zarr submitted as `.ome.zarr.zip`. IDR: study, assay and processed-data templates; image data as OME-Zarr on public object storage | A manifest whose first column is the file and the rest are attributes, the same shape Patina's CSV import reads; OME-Zarr as the exchange and archive format | — |

[bioformats2raw](https://github.com/glencoesoftware/bioformats2raw) is the
usual Java route from vendor formats to OME-Zarr; Patina would write
OME-Zarr itself with `zarrs` if it converts at all.

## The pipeline

One crate, three front ends. The desktop's **Import folder…**, `patina import`
and the server's `/api/v1/imports` all build the same plan and run the same
stages; only the "place" step differs between local, in-place and upload.

```mermaid
flowchart LR
  A[Discover] --> B[Group into slides]
  B --> C[Map to projects, datasets, keys]
  C --> P{{Plan: review and edit}}
  P --> D[Validate]
  D --> E[Fingerprint]
  E --> F[Place: in place, copy or upload]
  F --> G[Prepare: thumbnail, pyramid check]
  G --> H[PHI check]
  H --> I[Organise: project, dataset, tags, keys, pairs]
  I --> J[Done]
```

1. **Discover.** Walk the given folders (or read a manifest). Sniff each
   file's first bytes for its format instead of trusting the extension:
   TIFF/BigTIFF magic, DICOM `DICM` at byte 128, Zarr metadata, MRXS `.mrxs`
   plus its folder, VMS/VMU text headers, CZI `ZISRAWFILE`. Skip hidden
   files, partial-download names (`.part`, `.crdownload`, `.tmp`) and files
   still growing (size or mtime changed within a settle time, 60 s by
   default, as OMERO.dropbox does).
2. **Group** files into slides (next section).
3. **Map** each slide to a project, dataset, name and key-values from the
   rules the user picked.
4. **Plan.** Show the result as a table with counts and problems before
   anything is written. Below a threshold (say 20 slides, no warnings) the
   desktop can skip straight to running it.
5. **Validate** each slide: readable, complete, sensible (see below).
6. **Fingerprint** for identity and dedup.
7. **Place**: register where it is, copy, or upload.
8. **Prepare**: thumbnail from the lowest level, pixel size, channel names,
   label and macro presence; note single-resolution images that need a
   pyramid.
9. **PHI check**: Phase 10's tier-1 check when it exists; until then the slide
   is recorded as `unknown`.
10. **Organise**: add to project and dataset, tags, key-values, and pending
    registration pairs.

Each slide in a job is an **item** with a state (`planned`, `validated`,
`fingerprinted`, `placed`, `prepared`, `checked`, `done`, `skipped`,
`failed`) and, when it fails, the stage, a reason and whether a retry could
help. Stages are idempotent: re-running a job or the same plan finds items
already `done` by fingerprint and skips them.

### The plan file

The plan is a table, so it can be saved, edited in a spreadsheet, generated by
a script or written by an agent, and fed back in. It extends the shape of the
existing CSV metadata import and the BioImage Archive file list: the first
column is the file, the rest say where it goes.

| Column | Meaning |
| --- | --- |
| `file` | Main file or folder, relative to the plan's root |
| `files` | Other files of the same slide, `;`-separated (filled in by grouping) |
| `scene` | Which image in a multi-image file (blank: all, one slide each) |
| `project` | Project name (created if missing) |
| `dataset` | Dataset name, `;`-separated for several |
| `name` | Slide name (default: file stem) |
| `tags` | `;`-separated tags |
| `pair` | Name of a slide this one should be registered to (for H&E plus IF) |
| `action` | `add` (default), `skip`, `relink` (same content, new path) |
| any other column | A key-value, source `import:<plan name>` |

`patina import --plan plan.tsv` runs it; `--dry-run` prints what would happen
and writes nothing. Re-running the same plan is safe.

## Grouping files into slides

Grouping runs in a fixed order; an earlier rule wins.

1. **An explicit manifest.** A plan or sidecar CSV that names files decides.
2. **Format filesets.** The reader says which files belong together, like
   Bio-Formats' used files in OMERO. `TileSource` gains a
   `used_files() -> Vec<PathBuf>` and a `scenes()` listing:

   | Format | Files that make one slide | Scenes |
   | --- | --- | --- |
   | MRXS | `x.mrxs` plus folder `x/` (`Slidedat.ini`, `Data*.dat`) | One |
   | VMS / VMU | Header plus the JPEG or raw files it names (and `.opt` map) | One |
   | DICOM WSI | Every instance with the same Series Instance UID (one per level, plus label and overview instances); a folder may hold several series | One per series |
   | OME-TIFF multi-file | Files referenced by UUID in the OME-XML, or a `.companion.ome` | Per OME Image |
   | OME-Zarr | The folder; a bioformats2raw layout with several images | Per image in the series list |
   | CZI, Leica SCN, VSI | One file (VSI plus its `_name_` folder) | Per scene; QuPath-style selector |
   | SVS, NDPI, single TIFF | One file | One (label and macro are associated images, not scenes) |

   A fileset with a missing file is **incomplete**, not a slide: MRXS without
   its folder, a DICOM series without its base level.
3. **Folder template.** A pattern over the relative path, for example
   `{project}/{dataset}/{*}` or `{case}/{*}`. Patina proposes one by looking
   at depth: if every slide sits two levels down, it offers
   project/dataset; one level, dataset per folder; flat, nothing.
4. **File-name pattern.** A regular expression with named groups turns names
   into keys, for example
   `(?P<case>S\d{2}-\d+)_(?P<block>[A-Z]\d+)_(?P<stain>HE|CD3|CD8|PanCK)`.
   Named groups called `project`, `dataset` or `name` set those fields; all
   others become key-values. Patina suggests patterns by splitting names on
   `_`, `-` and spaces and finding columns that vary; an agent is good at
   this too (see Agents).
5. **Sidecar metadata.** A CSV beside the slides (or chosen) is joined the
   way the CSV import already joins: by slide name or file name, with or
   without extension, picking the column that matches most.

### Cases, serial sections and pairs

Hundreds of slides usually come as cases: one block cut into serial sections,
stained H&E and IF or several IHC markers. Patina already has what most of
this needs:

- **Case, block, section, stain** are key-values from the file-name pattern or
  the sidecar. Filters and browse-by-key already work on them.
- **Serial order** is a numeric `section` key; the browser sorts by it.
- **Pairs to register** are proposed when two slides share the grouping keys
  (by default `case` and `block`) and differ in `stain`, with one stain chosen
  as fixed (H&E by default). They land as **pending registrations**: a row in
  the existing `registration` table with method `pending`, which Phase 7's
  Compare view lists and can run as a batch later. Nothing is registered
  during import.

**Two ways to hold cases.** Option A keeps them as labels: every slide
carries `case`, `block` and `stain` values, and grouping, filtering and pairs
are worked out from those labels. Nothing new in the database, but a case has
nowhere to keep its own facts (diagnosis, age, outcome) except copied onto
every slide, and nothing can point at "case S21-0412" as one thing. Option B
adds a **case** record: a project holds cases, a case holds slides (and
blocks), and case-level facts live once on the case. Phase 6 reader studies
already have cases (study > arm > case), so a study import that creates cases
would feed reader studies directly. **Decided 2026-12-12: option B, a case
record** (project > case > slides), with case-level facts kept once and
registration pairs proposed within a case.

## Detecting format and validity at scale

Earlier in this project, re-downloads of two large test slides came back
truncated with a different hash each time. A bulk import must catch that
before a slide shows up blank halfway through a reading session. Three levels,
cheapest first:

| Level | What it checks | Cost | Default |
| --- | --- | --- | --- |
| Header | Format sniff matches extension; the reader opens it; dimensions, levels, pixel size and channel count are sane (flag pixel size outside 0.05 to 50 µm, like the generic-TIFF 1000 µm case) | Milliseconds | Always |
| Structure | Every TIFF tile or strip offset plus byte count lies inside the file; DICOM pixel data length matches the frame count; MRXS `Data*.dat` sizes cover their index; Zarr chunk listing covers the shape (sampled); every file of a fileset exists. This catches truncation without decoding | Under a second per slide; reads only directories | Always |
| Decode | Decode a sample of tiles: the last tile of the base level (truncation hits the end), corners and the centre of each level, and every tile of the lowest level (it is also the thumbnail) | A few seconds per slide | Always on server ingest; on desktop for slides added in bulk |
| Full | Decode every tile | Minutes per slide | Opt-in (`--verify full`) |

Results are `ok`, `warning` (opens, but something is odd: pixel size,
missing label, one corrupt tile) or `failed` (named stage and reason). A
failed slide is not added; a warning is added and tagged so it can be found.
Files still being written fail the settle check and are retried later, not
failed.

## Identity, dedup and idempotency

Today a slide is the same slide when its path is the same. With bulk import,
the same file often turns up under two paths (a copy on a USB drive, a share
mounted at a different place, a renamed folder), and a full checksum of
hundreds of multi-gigabyte files takes too long to do before showing anything.
Proposed: two fingerprints.

- **Quick fingerprint**, taken during validation: total size, plus a BLAKE3
  hash of the first and last 4 MiB of each file and of the reader's own
  identifiers (DICOM SOP Instance UIDs, OME UUIDs where present).
  Reads 8 MiB per file. Good enough to find "probably the same
  slide" and to notice a file that changed.
- **Content hash**, BLAKE3 over every byte (multi-file slides: hash of the
  sorted list of relative path and file hash), computed in the background
  after the slide is usable. Required before an upload is accepted and before
  two slides are merged as duplicates. BLAKE3 is several times faster than
  SHA-256 on the CPU, so the disk or network is the limit; 500 slides of
  2 GB is 1 TB, about 20 minutes at 1 GB/s on a local SSD and hours over a
  busy NFS share, which is why it runs in the background.

Dedup rules:

| Case | Result |
| --- | --- |
| Same path, same quick fingerprint | Already imported: skip |
| Same path, different fingerprint | The file changed: warn; the slide's PHI state goes back to `unknown`; re-prepare |
| Different path, same content hash | Same slide: add the new path as another location of the existing slide (or relink if the old path is gone) |
| Different path, same quick fingerprint, content hash pending | Hold as a probable duplicate until the hash finishes |

Fingerprints contain no PHI and can go to a server to ask "do you already
have this?" before uploading.

## Server ingest modes

| Mode | How | Good for | Costs and risks |
| --- | --- | --- | --- |
| **In place** (default) | The server reads the slide where it is, on a share it mounts (NFS, SMB) inside an allowed root. The client sends the server-side path, translated through a storage location (below) | Hospitals and cores with a slide share; hundreds of slides in minutes; no second copy | The share must stay mounted and the files must not change, as OMERO warns; the server re-checks the quick fingerprint when it opens a slide and marks it changed or missing |
| **Upload** | The client uploads to server-managed storage, `data/slides/<group>/<yyyy>/<mm>/<fileset id>/`, one folder per fileset as OMERO.fs does | The browser build; labs without shared storage; laptops | Storage doubles; upload time (100 GB at 100 MB/s is about 17 minutes); needs quotas |
| **Copy** | The server copies from an allowed root into managed storage | Moving off a scanner's temporary disk | Same as upload without the network |
| **Object storage** | Slides at `s3://` URIs read with range requests | OME-Zarr, which is made of small objects | Vendor formats need many small random reads; serve them from a local cache or convert (see Derivatives) |

### Resumable uploads

Use the [tus protocol](https://tus.io/protocols/resumable-upload) (v1.0.0,
an open HTTP spec with clients for browsers and every language): `POST`
creates an upload with its length and metadata, `PATCH` sends chunks at an
offset, `HEAD` asks how much arrived, and the checksum extension verifies
each chunk. A dropped connection resumes from the last offset. Chunks of 16
to 64 MiB; each fileset's files upload in parallel up to a limit; the
client sends the content hash at the end and the server checks it, as
OMERO.fs checks per-file checksums before import. Rust server crates exist
([fileloft-axum](https://docs.rs/crate/fileloft-axum/0.3.0), and the core
protocol is small enough to write in `patina-server`). The browser build
reads folders with a directory picker or drag and drop and slices files with
`Blob.slice`, so it never loads a whole slide into memory.

Before uploading, the client sends the quick fingerprints of the whole plan;
the server answers which it already has (by content hash), and those are
linked instead of uploaded, as `omero-cli-transfer unpack --merge` avoids
duplicates.

### The import tool near the data

Data often lives on a machine that is neither the desktop nor the Patina
server: a scanner's file server, an HPC filesystem, a lab NAS. A small,
installable command-line tool runs there:

- **`patina-import`**, a separate binary with no window or GPU code (a few
  MB, static builds for Linux, macOS and Windows), alongside the `import`
  subcommand of the full app. It signs in to the server with a token or a
  device code (Phase 9) and talks only to the server's HTTP API.
- **One-shot:** `patina-import study ./slides --template tcga --server
  https://patina.example.org --project "CRC cohort" --dry-run`, then without
  `--dry-run` to run it.
- **Worker mode:** `patina-import worker --location pathology-share` keeps
  running and registers with the server as the worker for a storage location.
  A study designed on the desktop can then be **submitted** to the server,
  and the job's items for files on that location are executed by the worker
  that can read them. That makes the desktop the orchestrator without the
  files ever passing through it.
- Where the server can read the same storage, the worker registers slides in
  place and sends only fingerprints and metadata; where it cannot, the worker
  uploads.

### Watch folder

A drop folder per group (`data/dropbox/<group>/`, or a folder on the share)
that the server **polls** every few minutes, rather than watching with file
system events, because those do not fire on NFS or SMB (OMERO.dropbox does
not support network shares for this reason). A slide is picked up after its
fileset is complete and has been stable for the settle time. If the folder
holds a `plan.tsv`, that plan decides; otherwise the group's default rules
(folder template and file-name pattern, set once by a group owner) apply. A
`.patina-ignore` file excludes paths. Useful for scanners that write to a
share overnight; not needed for the first version.

### The job queue

The server gets one job framework for import and for the server-side
detection now being built (decided: one framework, not two):

- `job` and `job_item` tables in `server.db` (kind, owner, group, plan, state,
  counts, timestamps; per-item state, stage, error, attempts, lease).
- Workers on Tokio with blocking work on `spawn_blocking`; separate limits
  for I/O (placing, hashing) and CPU (decoding, thumbnails, PHI OCR) so one
  large upload does not starve thumbnails.
- Leases with a heartbeat: after a restart, items whose lease expired go back
  to the queue. Retries with backoff for transient errors (network, share
  unavailable), at most 3; permanent errors fail the item, not the job.
- Progress as server-sent events at `/api/v1/jobs/{id}/events`, plus
  `GET /api/v1/jobs/{id}` for polling. The desktop's Imports panel, the
  browser and the CLI show the same counts.
- Cancel stops new items; finished items stay.

## Derivatives: OME-Zarr and pyramids

Patina already serves tiles from original files on the desktop, the server
and (through the server) the browser. Converting every slide to OME-Zarr would
double storage, re-encode lossy JPEG tiles (either losing quality or growing
the files), and take minutes per slide, for no gain on formats the readers
tile well. Proposed: keep originals as the source of truth and make
**derivatives** only where they help.

| Case | Derivative |
| --- | --- |
| Large single-resolution images (no pyramid) | A pyramid, as QuPath's "auto-generate pyramids" does, stored as OME-Zarr beside the slide's record |
| Striped or untiled files that read slowly | OME-Zarr |
| Multiplex images served to the browser channel by channel | OME-Zarr with one chunk per channel |
| Object-storage deployments, archive or IDR/BIA submission | OME-Zarr (v0.5, Zarr v3 with sharding so a slide is a few hundred objects, not hundreds of thousands) |
| Everything else | None |

A derivative is a slide file with role `derivative`, its own fingerprint and
the converter's version; the original stays linked and is what exports and
de-identified copies start from. Conversion is a job stage that can run
later, in bulk, on chosen slides.

## Distributing images for ML and other tools

Patina's own browser does not need OME-Zarr: it asks the server for tiles,
and the server reads the original file. OME-Zarr matters when something other
than Patina reads the pixels: an HTML viewer that reads storage directly
(Vizarr, Viv), a training job reading from S3, or an archive. Most ML
pipelines on a cluster (OpenSlide, cuCIM, TIAToolbox) read vendor files from
a shared filesystem without trouble; OME-Zarr helps most for object storage,
where each chunk is its own object and many GPUs read in parallel with no
vendor library.

So distribution is its own step, not a property of every slide:
**publish a dataset**.

- Pick what goes out: cases, a dataset, or a saved filter (for example
  "released, stain = H&E, diagnosis known").
- Patina writes a **distribution folder** to a path or an S3 prefix:
  - `manifest.parquet` and `manifest.csv`: one row per slide with the slide
    and case ids, file path or URL inside the folder, pixel size, channel
    names, labels and key-values chosen for export, and a train/validation/
    test split column (split by case, so one patient never lands in two
    splits);
  - images, as the originals (copied, or linked when the target is the same
    storage) or as OME-Zarr (v0.5, sharded), chosen per publish;
  - annotations as GeoJSON and detections and measurements as Parquet, per
    slide;
  - `dataset.json`: who published it, when, from which project, the filter,
    the Patina version and a content hash per file, so a training run can
    cite exactly what it used.
- Only **released** slides can be published, and a group can require a PHI
  state (Phase 10) of `deidentified`. Publishing is where de-identified copies
  are made, so converting to OME-Zarr and de-identifying are one pass over the
  pixels.
- Each publish is a job (same queue as import) and an audit entry.
- The cluster reads the folder; Patina stays the catalogue and is not in the
  training data path. Access to the folder or bucket is managed by the
  storage (POSIX groups, S3 policies), with optional time-limited presigned
  URLs in the manifest for S3.
- Re-publishing the same selection writes only what changed, by content hash.

Loading public datasets from their original sources (proposed separately in
[public-datasets.md](public-datasets.md) when that lands) is the reverse
direction and uses the same manifests.

## How the desktop library and a server relate

### Storage locations and path mapping

The same share is `/Volumes/pathology` on a Mac, `P:\` on Windows and
`/mnt/pathology` on the server. Storing absolute paths breaks as soon as a
project moves between them (QuPath's red "missing images" list). Proposed:
**named storage locations**.

- A location has a name and an id, and each computer keeps its own root for it
  (`settings/locations.toml` on the desktop; server config for the server).
- A slide file is stored as (location id, relative path) when it lies under a
  known location, else as an absolute path as today.
- The server lists its locations at `/api/v1/server`. When a desktop connects,
  it matches its roots to the server's by checking a few known slides'
  quick fingerprints under both, and asks once to confirm the mapping.
- With a mapping, "add these slides to the server project" sends the server
  path, and the server registers them in place without any upload.

### Pushing a local project to a server

**Publish to server…** (and `patina publish`) copies a desktop project into a
server project in one job:

1. Export the project as a `.patina` file (the existing export: slides,
   datasets, tags, key-values, display settings, annotations, detections,
   registrations), without thumbnails.
2. For each slide: if the server can see it through a storage location, send
   its server path; else if the server already has the content hash, link it;
   else upload it.
3. The server imports the `.patina` file with the existing import code,
   relinking slide paths to the server's locations, and stamps the publisher
   as the owner of what had no owner.

Publishing is a copy, not a sync: after it, the server project is the shared
one and the local project stays as it was. Pulling a server project down is
the reverse: export a `.patina` file from the server and open it locally,
fetching slides only if asked.

### Offline and online

- Local projects work offline, as now.
- Server projects are online, through `ServerStore`, as now.
- Two-way sync (edit offline, merge later) is decided for a later phase, not
  this one. The server already keeps annotation revisions, so that phase can
  cache a server project offline and replay edits on reconnect, with
  conflicts shown per annotation. To keep that open, publish keeps ids stable
  (project, slide, case and annotation feature ids) and records the server
  revision each local copy came from.

## Thumbnails, permissions, audit and PHI

- **Thumbnails** come from the lowest pyramid level during the prepare stage;
  label and macro images are recorded as present but are not shown in the
  import preview until PHI policy allows (Phase 10).
- **Ownership.** The importer owns the slides; the target project's group
  decides who sees them. Importing needs `Organise` on the project.
- **Who may register which paths.** Today: members inside `--slides` roots,
  administrators anywhere. Proposed: roots per group (each group's locations),
  so one group cannot register another group's share.
- **Quotas** for upload and copy, per group, in bytes.
- **Audit.** One `import_start` and one `import_end` entry per job (counts,
  plan hash, mode), and the existing `slide_add` entry per slide with the
  job id. The plan and the job's result table are kept with the job for as
  long as its slides exist. File paths can hold patient names, so the audit
  log keeps them, but the browser and agents see slide names, not paths.
- **In process.** On a server, slides from a study import are created in an
  `in_process` state. Other group members see them in the project as
  placeholders (name, case, status "in process", no thumbnail, label,
  metadata or pixels) and cannot open them; the submitter can open
  everything. The submitter **releases** the study (all of it or chosen
  cases) once validation and the PHI check have finished; failed or flagged
  slides cannot be released. The state is one more input to the access
  check in `patina_core::access`, so the browser, the desktop and agents get
  the same answer.
- **PHI.** Tier-1 PHI checking (Phase 10) is a stage of the pipeline, and it
  includes file names and folder names. An option to name slides from
  a template (`{case}-{stain}`) instead of the file name keeps identifying
  file names out of the project.

## Agents and MCP

Agents are good at the hard part of bulk import: reading a few hundred file
names and a sidecar spreadsheet and proposing the pattern and mapping. They
should not need a person to type a regular expression. Commands, available
through the registry, the local MCP server, WebMCP and remote MCP:

| Command | Does |
| --- | --- |
| `import.scan` | List what is in folders: counts by format, depth profile, a sample of file names, filesets found, problems. Writes nothing |
| `import.plan` | Build a plan from folders plus rules (folder template, file-name pattern, sidecar, mode); returns the plan table and a summary |
| `import.preview` | Re-run a plan as a dry run: what would be added, skipped, relinked, failed |
| `import.start` | Start a job from a plan; returns the job id |
| `import.status` | Job counts and failed items with reasons |
| `import.retry`, `import.cancel` | As named |

Guards:

- An agent can scan, plan and preview freely. It never starts a job: its
  `import.start` creates a pending request that a person starts from the
  reviewed plan (decided 2026-12-12). Adding single slides through the
  ordinary `project.add` command is unchanged.
- File names and paths may contain PHI. Under Phase 11's locality rule, a
  cloud model sees masked names (digits and capitalised words replaced) unless
  the slides are `deidentified` or the group allows it; a local model sees
  them as they are.
- Every job records whether a person or an agent built the plan and who
  started it.

## Rust building blocks

| Need | Crate or approach |
| --- | --- |
| Walking folders fast | `walkdir` or `jwalk` (parallel), with the existing hidden-file and Zarr rules |
| Hashing | `blake3` (multi-threaded with `rayon`) |
| Resumable upload | tus core protocol in `patina-server` (or `fileloft-axum`); client side in `patina-remote` with `ureq` on desktop and `fetch` on wasm |
| Jobs | `server.db` tables, Tokio workers, leases |
| Polling a watch folder | A periodic scan reusing discovery; `notify` only for local disks |
| OME-Zarr writing | `zarrs` (already used to read) |
| Object storage | `object_store` (used by `zarrs` for HTTP and S3) |
| Plans | `csv`, the same reader as the metadata import |

## Proposed Phase 12: Bulk import and study import

Needs nothing new on the desktop; 12b onwards needs Phase 5. The PHI stage is
a hook that Phase 10 fills; the assistant (12f) needs Phase 11.

| Step | Scope | Gate |
| --- | --- | --- |
| 12a Study import on the desktop | `patina-import` crate: discovery with content sniffing and settle check, fileset grouping (`used_files`, `scenes`) for MRXS, VMS, DICOM WSI, OME-TIFF, OME-Zarr and CZI scenes, folder templates, file-name patterns with suggestions, sidecar join, the study plan, header/structure/decode validation, quick fingerprint and background content hash, cases, pending registration pairs; **Import study…** with a plan review dialog and an Imports panel; ad hoc adding moves to fingerprints; `import.*` commands | A generated corpus of 300 fake slides in nested folders, with truncated copies, duplicates under other paths, MRXS and DICOM filesets with a missing file, and H&E/IF pairs: every truncated file fails at the structure level, every fileset groups correctly, every pair is proposed, a second run adds nothing, and killing the run halfway then re-running finishes with no duplicates |
| 12b Server jobs, in process, and the import tool | Job framework shared with server detection, `/api/v1/imports` and `/api/v1/jobs`, `in_process` state and release, storage locations and path mapping, roots per group, audit per job, progress events, `patina-import` binary with one-shot and worker modes, submit from the desktop | 300 slides on a share, designed on the desktop and executed by a worker on another machine, registered in place in under 5 minutes; other members see them as in process and cannot open them until released; restarting the server mid-job resumes |
| 12c Upload | tus endpoints, managed storage per fileset, chunk and content-hash checks, "already have it" check by fingerprint, quotas, browser folder upload, worker upload when the server cannot read the location | Uploads interrupted at random points (20 trials) all resume and finish with matching hashes; already-present slides are linked, not re-sent |
| 12d Publish to server | **Publish to server…** and `patina publish`: `.patina` export, per-slide in-place/link/upload choice, server-side import with relinking | A local project with datasets, tags, key-values, annotations, detections and registrations published and pulled back compares equal, and slides the server could see were not uploaded |
| 12e Study templates from public studies | Import the candidate public studies (TCGA, CAMELYON, PANDA, Orion CRC, MCMICRO, an IDR/BIA study, HTAN) and keep a built-in template for each layout that generalises | Each study imports from its template with no hand edits to the plan; a re-import adds nothing |
| 12f Study import assistant | Agent that scans, proposes a plan and asks questions, on Phase 11 providers | On the public studies, the assistant reaches the same plan as the template with at most five questions; no job starts without the person |
| 12h Publish a dataset | Distribution folders: manifest (Parquet and CSV) with case-level splits, originals or OME-Zarr, GeoJSON and Parquet results, `dataset.json` with hashes, release and PHI gate, presigned URLs, incremental re-publish | A 100-slide dataset publishes to a local folder and to S3 (MinIO in CI); a training-style reader loads every tile listed in the manifest; no case appears in two splits; a re-publish copies nothing unchanged |
| 12g Derivatives and watch folder (later) | Pyramid and OME-Zarr derivatives as a job stage; polled drop folders | A single-resolution 40k × 40k image gets a pyramid and opens as fast as an SVS; an overnight drop of 50 slides imports with no partial files |

## Decisions

Decided by the owner on 2026-12-12 (all of them):

1. **Two paths.** Ad hoc adding stays; formal study import with study
   templates learned from public studies; an AI assistant that asks questions
   comes later.
2. **Identity by content** (quick fingerprint, then full BLAKE3 hash).
3. **Desktop as orchestrator, CLI near the data.** The desktop designs and
   submits; `patina-import` runs where the data lives (one-shot or worker).
4. **In process, not hidden.** New server slides show as in process and open
   only for the submitter until released.
5. **One job framework** for import and server-side detection (an
   architecture call made in the design, since the two need the same queue,
   leases, retries and progress).
6. **Cases are records**, not only labels.
7. **In place first.** The server registers slides where they sit on shared
   storage (12b); upload into server storage follows (12c).
8. **OME-Zarr only when needed**: when a dataset is published, or for slides
   that read badly; originals are never converted wholesale.
9. **One-way publish now, two-way sync later.** Publish copies a desktop
   project up; a later phase adds offline editing of server projects that
   merges on reconnect. Publish keeps project, slide, case and annotation ids
   stable and records the server revision it started from, so sync can be
   added without migrating data.
10. **A person always starts an import job.** Agents scan, plan and preview;
    `import.start` from an agent creates a request that waits for a person to
    click Start on the reviewed plan.
11. **Named storage locations** with a root per computer, so one share is
    the same location on the Mac, on Windows and on the server.
12. **The submitter releases** an in-process study (all of it or chosen
    cases), and only after validation and PHI checks have passed.
13. **Order: after Phase 10's local PHI check.** Phase 10's tier-1 check
    (10a) is built first, so release can require it from the first study
    import; Phase 12 starts after it.

No decisions remain open for this phase.
