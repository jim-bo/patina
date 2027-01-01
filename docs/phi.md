# PHI check

Patina can check a slide for protected health information (PHI) before you
share it, publish it, or send it to an AI model. The check runs on your
computer, sends nothing anywhere, and never changes the slide. This is
Phase 10a of the plan; the research behind it is
[reference/phi-checks.md](reference/phi-checks.md).

A clean result means the check found nothing, not that the slide is
de-identified. Only a person can certify that, by signing off the slide's
decision sheet in the review panel
([review.md](review.md#the-phi-decision-sheet)): every finding becomes a
question, and the answers set the status to `contains_phi` or
`deidentified`. How often the check is right, what it misses and what is
still untested are in [How well the PHI check works](phi-evidence.md).

## Running it

```
patina phi check slide.svs other.ndpi folder-of-dicom/
patina phi check --json --out reports/ *.svs
patina phi inventory slide.svs
patina phi models                 # once: download the OCR models
patina phi check --overview slide.svs
patina phi images --out seen/ slide.svs
```

`check` prints each slide's result and findings. The exit status is 0 when
every slide has no findings, 1 when any is flagged and 2 on errors, so a
script can stop before an upload. `--json` prints the reports;
`--out DIR` writes `DIR/<slide>.phi.json`. `inventory` lists every field the
check found in one slide, with the class its rule gives it and a masked
value, which is what you need to write site rules. `models` downloads the
OCR models (below). `images` saves the label, macro and overview as PNGs,
so you can see what the check read.

## What it reads

The slide reader shows only what it understands, so the check reads the
file itself:

| Where | What |
| --- | --- |
| File name and up to five folders above it | Detectors only (`name`, `path/0`…) |
| TIFF, SVS, NDPI, Philips TIFF, OME-TIFF, SCN, BIF | Every tag of every page, SubIFDs and EXIF, GPS and interoperability IFDs, private tags included. ImageDescription is split when it is Aperio (`Key = Value` after `\|`), XML (OME, Philips, Leica, Ventana) or `key=value` lines (NDPI, ImageJ). XMP is read as XML. OME `OriginalMetadata` and map annotations are located by their keys |
| DICOM WSI | Every attribute of every instance in the folder, inside sequences too, without the pixel data |
| MRXS | `Slidedat.ini` in the slide's folder |
| Hamamatsu VMS and VMU | The key=value file |
| OME-Zarr | Every `.zattrs`, `zarr.json`, `.zarray`, `.zgroup` and bioformats2raw's `OME/METADATA.ome.xml`, in every series group. A bioformats2raw layout's other series (`1/`, `2/`, ...) are the file's associated images, named from the OME-XML: `label`, `macro` (a macro or overview), `thumbnail`, or `series-N` |
| Images | The label, macro and other non-pyramid images: barcodes, and text when the OCR models are installed (next section) |

Each value gets a location such as `tiff/ifd[0]/tag 270/aperio/Filename`,
`dicom/file[0]/(0010,0010)` or `zarr/.zattrs/omero/name`.

## Label, macro and overview

Barcodes are decoded with [rxing](https://github.com/rxing-core/rxing)
(QR, DataMatrix, PDF417, Code 128 and the rest). Text is read with
[ocrs](https://github.com/robertknight/ocrs), a pure Rust OCR engine, in all
four orientations, since labels are often scanned sideways; boxes with no
ink in them are dropped, so a blank label reads as blank. What it reads on
a label is `image/label/text[0]`, `image/label/barcode[0]` and so on; the
label and macro are always findings when they hold text or a code (medium
severity), with the masked text as the excerpt, because a name written by
hand reads badly but still counts.

The OCR models are not shipped. `patina phi models` downloads them from the
ocrs project's own storage, the same files its download script fetches,
pinned by size and SHA-256, into `<data dir>/models/ocrs`. Without them the
check still decodes barcodes and lists a label or macro image as a finding
of its own, and says that text was not read.

`--overview` also looks for writing on the slide itself: see the next
section. Every image finding carries its box, in level-0 pixels for the
overview, as `regions` in the report, so the review queue can show it as a
Candidate.

## Ink on the slide

Brightfield slides are described here; multichannel slides have their own
pass, [below](#ink-on-multiplex-slides).

The overview pass (`crates/patina-phi/src/ink.rs`) builds an overview of at
most 2048 pixels, finds marker ink in it, and sorts each mark by whether it
could hold something a person wrote. Sizes are in millimetres, from the
slide's pixel size (0.25 µm assumed when the slide records none), so the
same mark gets the same answer on a small biopsy and on a whole resection.

**Ink.** A pixel is ink when it is black or dark grey (but not dark brown:
melanin, haemosiderin and DAB), green or blue-green (hue 70-220°: nothing in
H&E), or a saturated blue (hue 220-250°, saturation at least 0.55;
haematoxylin reaches those hues but measured no higher than about 0.57 on
TCGA slides, against 0.85-0.92 for blue marker). Overviews finer than 4 µm a
pixel are averaged to about 4 µm first, so nuclei blur into the tissue.
Only solid ink counts (a pixel whose eight neighbours are ink too): marker
lays down strokes, while stained tissue and margin dye come out as
scattered pixels. Strokes broken by less than 0.25 mm are joined. Red
marker shares its hue with eosin and blood, so pinkish red (hue
325-351°, bright and saturated, unlike scarlet blood) counts only as a
thin line at least 6 mm long (a ring or an arc round tissue) or as a line of
writing, below. Such a line also has to be fairly solid, or partly a deeper
red than eosin, or partly on clear glass with some ink left on it: the muscle
in an artery's wall is flecks of the same red that join into a ring, and glass
shows through the splits of a nerve. Scarlet counts as a line at
least 2.5 mm long, no more than 1.2 mm wide, with clear glass round it, where
blood seldom is
([how the limits were chosen](https://github.com/jim-bo/patina/blob/main/crates/patina-phi/eval/ink-red.md)).

**Lines of writing.** A second look takes one marker colour at a time (dark,
green or blue, red, worn grey) and joins ink less than 0.8 mm apart into
bands. Nine lines are drawn along each band. Writing is crossed at least four
times on most of them, by strokes 0.08-1.6 mm wide (from 0.3 mm for red and
grey); a ring or an arc is crossed once or twice. This finds letters that
touch, dark and red marker over tissue, and small print on a label caught in
the scan. Grey counts only with clear glass between the strokes, and a mark
that encloses a quarter of its box is a ring. A mark 2.15-7 mm long that runs
into the edge of the scan is possible writing too: the rest of the word may be
on glass that was not scanned.

**Classes.**

| Class | What it is | Finding |
|---|---|---|
| speck | shorter than 1 mm, under 0.01 mm² of ink, narrower than 0.2 mm, or ink scattered over less than 1% of its joined-up area | none: listed in the report's `specks` only |
| pen mark | anything else: strokes, dots, arrows, edge lines, loops and rings (a loop at least 5 mm across is marked as a ring) | `image/overview/ink[n]`, `pen-mark`, low |
| possible writing | parts 1-8 mm long, at least three in a row; or one part 4-40 mm long and 1-8 mm tall that winds back and forth (outline at least 1.8 times its length), covers 12-50% of its box, has strokes under 1.2 mm, encloses no big loop and is drawn in one colour; light marks knocked out of a dark patch (a label or sticker); or a line of writing or a cut-off letter as above | `image/overview/writing[n]`, `possible-writing`, medium; with OCR loaded, text read in it becomes `image/overview/text[n]`, `slide-writing`, high |

**Why these sizes.** Handwriting in marker is about 1-5 mm tall (up to
about 8 mm for a sprawling capital or digit) with strokes about 0.2-0.5 mm
wide, fine to broad tip. On TCGA-P3-A6T3, the one slide in the evaluation
set with handwriting on the glass, the words ("0.2 mm", a vertical word
and "LN?") have letters about 3-5 mm tall and strokes about 0.5-0.75 mm,
and cover 15-20% of their boxes; rings and arcs drawn round tissue cover
3-10%. Nothing shorter than 1 mm holds a legible character, so specks only
go in the report. A 0.2 mm floor on width drops scratches, fibres and the
coverslip's edge, which a marker never draws that thin.

**Evaluation.** `crates/patina-phi/eval/ink-tcga.toml` lists 51 TCGA H&E
diagnostic slides from the open bucket `s3://tcga-2-open`, each labelled by
eye (clean, dye, pen marks, rings, writing). `cargo run --release -p
patina-phi --example ink_eval -- fetch MANIFEST CACHE` saves their
overviews; `... -- run MANIFEST CACHE [OUT]` prints a table per slide and
draws the boxes. It meets the
target on 42 of 51 with no questions on clean slides
([table](https://github.com/jim-bo/patina/blob/main/crates/patina-phi/eval/ink-tcga-after.md)).
Six of the nine misses are drawings in several colours, or marks cut off by
the edge, that it now calls possible writing: the rules prefer a needless look
to a missed name. On slides it was not tuned on
([held-out scores](https://github.com/jim-bo/patina/blob/main/crates/patina-phi/eval/ink-held-out.md))
it called possible writing on 129 of 143 with drawn-in writing (74 before) and
on 29 of 900 public slides (8 before), 26 of which do have marker on them.
Known misses: a pale teal ring and a ring of sub-millimetre dots are found
only in part (the slide still gets a pen-mark question), a single 0.8 mm
dot is a speck, widely spaced single letters in red or worn ink are not
joined into a line, and red dabs under 2.5 mm or a scarlet line over tissue
raise no question.

### Ink on multiplex slides

A stain changes its own channel. Ink on the glass is in the light's way at
every wavelength, so it leaves the same shape in the same place in every
channel, the blank and autofluorescence channels included. That is what
`crates/patina-phi/src/multiplex_ink.rs` looks for on a slide with two or
more channels, at 20 µm a pixel:

1. Each channel is compared with the tissue within 3 mm of the pixel. A
   pixel is ink where at least three quarters of the channels are darker
   together, or brighter together (ink that glows). For writing alone, half
   of the channels is enough, because red ink lets the far-red channels
   through; but at least eight, or all but one on a slide with fewer, since
   a few channels are often dark together by chance. Open glass, the frame's rim and parts that were not scanned do not count.
2. Strokes of an even width of 0.12-1.5 mm that stand in a row, or one long
   line that winds back and forth, are possible writing. A long stroke or a
   ring is a pen mark. They become the same findings as on a brightfield
   slide (`image/overview/writing[n]` and `ink[n]`).

No text is read in them. Some slides are not passed: they get the finding
`image/overview`, `overview-unread`, and a question on the decision sheet that
asks a person to look over the whole slide. These are:

- slides whose channels cannot be read at that size (a tile that does not
  decode, or a file without smaller levels whose side is over 16,384 pixels);
- slides on which ink cannot be told from the tissue. With a few stains,
  places with many cells are bright in every channel and the places between
  them dark, just as ink would leave them. This holds for the four-stain
  images of Xenium runs.

**Evaluation.** We found no public multiplex slide with marker on it and no
published measurement of marker in a fluorescence scan, so the writing is
simulated: `src/multiplex_writing.rs` draws made-up names, dates and numbers
in handwriting fonts into every channel, with the light each ink lets
through at that channel's wavelength. On six ORION slides that the pass had
never seen, black, blue and green writing was found on six of six, glowing
ink on five, black ink on the back of the slide on two and red ink on none,
with no false boxes on the clean slides; six more, cut down to six channels,
gave much the same. HTAN slides gave some false boxes.
[The full results](https://github.com/jim-bo/patina/blob/main/crates/patina-phi/eval/ink-multiplex.md)
list the limits. Real marker on a multiplex slide has not been tested, so a
person still looks at every image.

A multiplex slide checked before this pass existed was not searched for ink.
Its report does not become out of date by itself: run the check again. The
report's `engines` name `multiplex-ink` when the pass ran.

## In the app

Every slide file added from this computer is checked in the background,
as it is read for its thumbnail, with OCR when the models are installed and
the overview pass on. The result stays with the slide:

- key-value pairs under the source `phi`: `PHI check` (`flagged` or
  `no_findings`), `PHI findings`, `PHI checked`, `PHI rules`, and the whole
  masked report (`PHI report`, kept but not shown as a column);
- a flagged slide gets the tag `needs-review`, so Review > Start review
  ([review.md](review.md)) takes it up; a clean check never removes the tag;
- a check that was cut short, because Patina was closed or the computer went
  off, goes on when the project is opened again (`PHI check waiting` marks the
  slide until then);
- writing or ink on the slide becomes `Candidate` boxes; checking again
  replaces the check's own boxes and keeps any a reviewer reclassified.

Slide cards show a **PHI?** chip when the check found something and a quiet
**checked** chip when it found nothing. Once people have decided, the chip says
that instead: **PHI** on a slide that contains it, **original** on one with a
de-identified copy, **de-identified** on a slide or copy that was signed off, and
**check blackouts** on a copy that waits for its second check, and
**[out of date, don't share](review.md#out-of-date-copies)** on a copy that was
replaced or lost its sign-off.

A slide that was never checked has the chip **not checked**, and a line above
the slides says how many there are. **Check for PHI** there checks them in the
background. Once a project has reviews, [My work](workflows.md#my-work) says the
same. Slides streamed from elsewhere can't be checked on this computer, and the
line says how many of them there are; a public dataset's slides don't count. The list view has
a PHI check column. The review panel lists the open slide's findings.

| Command | What it does |
| --- | --- |
| `phi.check` | Check the selected slides, the open one, `slides` or `all` again (`overview` defaults to true; `background: true` returns at once and checks them one after another) |
| `phi.report` | One slide's stored report |
| `phi.install-models` | Download the OCR models, as `patina phi models` does |
| `phi.status` | Every slide's PHI status (`unknown`, `flagged`, `no_findings`, `contains_phi`, `deidentified`, `public_source`), who set it and when, and `standing`, what the slide lists show; `state` filters |
| `phi.set` | Set slides' status by hand: `flagged` or `contains_phi`, or (a person only) `unknown` to check again |

All of them are MCP tools too (`phi_check`, `phi_status`, `phi_set`). Slides
in a server project are not checked by the desktop; the server, which holds
the files, checks them, and `phi.status` and `phi.set` read and write the
server's status.

Each check also sets the slide's PHI status in the project, as a server
does: `flagged` or `no_findings`, recorded as set by `phi-check`, keeping a
person's `contains_phi` or `deidentified`. Nobody sets `no_findings` by
hand, `deidentified` comes only from a person's sign-off of the decision
sheet, and an agent or script may only tighten a status
(`flagged`, `contains_phi`), so it cannot move a person's `contains_phi`
back to `flagged`; these rules are in `patina_core::setup` and
are the same on a server. The status goes with the slide when a project is
saved as a file.

The recording step, `patina_phi::record::record`, works on any
`ProjectStore`, so the server and bulk import (Phase 12) use the same one.

## On a server

A Patina server ([server.md](server.md)) checks every slide added to a
project (`POST /projects/{p}/slides` or `.../slides/register`, so also the
`register_slides` MCP tool) in one background job per call, and keeps the
result as the desktop does. It also sets the slide's PHI status in
`server.db` to `flagged` or `no_findings`, recorded as set by `phi-check`.
A status a person set (`contains_phi`, `deidentified`) is kept.

Slides added from a public dataset in Patina's catalog are **not** checked
unless asked: they get the status `public_source` (released by their
publisher; see [reference/catalog.md](reference/catalog.md#phi-not-checked-unless-asked)).
Asked to check (`--phi-check`, `phi_check: true`, or the window's **Scan for
PHI as they load**), slides a server streams from a public bucket are checked
the same way as files: the
TIFF header is read with range requests, the object's name and the parts of
its URL stand in for the file name and folders, and the label, macro and
overview images are streamed for OCR. `patina phi check s3://…` does the same
from the command line. Registering a slide again that was never checked
(for instance after a registration was cut off) checks it.

The status belongs to the slide's file, not to one project: the server keeps
one image per file ([server.md](server.md#images-one-record-per-file-shared-by-projects)),
so every project holding the same file shows the same status, and a file
another project already had checked is not checked again.

TCGA slides (checked 2026-12-13) come out `flagged`: GDC removed the label
images, but each Aperio header keeps the scan date and time, the scanner and
DSR ids, the operator's id, the image id and the original file name, which
the default rules treat as possible identifiers.

- `POST /api/v1/projects/{p}/phi/check` with `{"slides": [...]}` (or none
  for every slide) checks again and returns a job; poll
  `GET /api/v1/jobs/{id}`. The MCP tool is `phi_check`. It needs the right
  to annotate.
- A check reads several slides at once (half the server's cores, at most
  eight). If the server stops part way, it goes on with the slides it had
  not come to when it starts again.
- OCR reads labels once the models are in the server's model folder, as
  `ocrs` beside the detectors. An administrator downloads them with
  `POST /api/v1/analysis/models/download` and `{"models": ["ocrs"]}` (or
  with no names, which fetches every model).
- `[phi] check_on_add = false` in `server.toml` turns off the check on add.
  `phi_check` still works.
- `[phi] rules = "submission"` in `server.toml` runs every check under the
  [submission rules](#certifying-a-de-identified-submission); a path there
  names a site rules file instead. The server refuses to start if the file
  is missing or does not parse.
- Every check is in the audit log as `phi_check`.

## Rules

[`crates/patina-phi/rules/default.toml`](https://github.com/jim-bo/patina/blob/main/crates/patina-phi/rules/default.toml)
sorts locations into three classes. The first rule that matches wins.

| Class | Meaning |
| --- | --- |
| `safe` | Not checked: dimensions, pixel size, compression, channel settings |
| `phi` | A finding whenever it holds a value: patient fields, accession and barcode fields, dates and times, operators, scanner serial numbers |
| `check` | The value detectors decide |

A `phi` rule's `kind` says what the field holds (`date`, `person`,
`device`, `identifier`, `uid`). DICOM UIDs are kind `uid`, low severity:
they name no one, but they tie the file to the source system's records.

On the decision sheet, fields of one kind in one format are one question:
an Aperio header's Date and Time are one item ("Date and Time"), its
ScanScope ID and DSR ID another, and the answer covers every field in the
item. A TCGA slide asks four questions about its header instead of eight.
Unclassified and unreadable fields stay one question each.

**A text field no rule knows is a finding** (`unclassified`, low severity).
A field nobody has looked at blocks a clean result instead of passing, as in
Kitware's ImageDePHI. Numbers no rule knows go to the detectors.

The field lists come from wsi-anon's per-format work (EMPAIA, MIT), Bauer et
al. 2023, ImageDePHI's rule sets and DICOM PS3.15 Annex E.

### Site rules

A site adds its own file with `--rules site.toml`. Its rules come before the
defaults, and its patterns are added to the detectors:

```toml
version = "site-2026-12"

[[rule]]
match = "tiff/**/aperio/Rack"   # we do not consider rack numbers PHI
class = "safe"

[[pattern]]
name = "accession"
regex = 'QX\d{2}-\d{5}'
```

`match` is a glob over the location, case-insensitive: `*` stays inside one
segment, `**` crosses segments, `{a,b}` gives alternatives.

### Certifying a de-identified submission

When files have already been through a de-identification pipeline, the
check is there to prove the pipeline worked. `--rules submission` (or
`[phi] rules = "submission"` on a server) adds
[`rules/submission.toml`](https://github.com/jim-bo/patina/blob/main/crates/patina-phi/rules/submission.toml)
in front of the defaults. Everything the defaults find is still found, and
**any associated image left in the file is a finding**, even when nothing
can be read on it: a label (`image/label/present`, `label-image`), a macro
or overview (`macro-image`), a thumbnail (`thumbnail-image`) and any other
picture beside the slide (`extra-image`). With the default rules a label
read as blank passes and a thumbnail is never a finding, because a blank
label and a thumbnail of the tissue identify no one; a submission should
have none of them at all, so each one is a sign the pipeline let something
through.

### Triage and the certificate

Over many cases, two read-only views come from what is stored on each
slide (no file is read):

- **Triage** (`GET /api/v1/projects/{p}/phi/triage`, MCP `phi_triage`)
  puts every slide in one bucket, riskiest first: `not_checked`; `writing`
  (possible writing or text on the slide itself); `leak` (a metadata
  field, the file name, or a label, macro or thumbnail flagged, which in a
  pipeline's output means something it should have removed); `look` (an
  agent could not settle something); `marks` (only
  pen marks); `clean` (nothing found); `signed_off`. Cases are listed with
  their worst bucket. When an agent has triaged a slide
  ([review.md](review.md#an-agents-triage)) its bucket is the riskier of
  the check's and the agent's (`text` with `writing`, `pen` with `marks`,
  `none` with `clean`), so an agent can move a slide up but never down.
  Each such slide lists both (`check`, `agent`) and, where they differ on
  what is on the slide, which saw more (`disagree`); `agent` counts them. **Leaks** are grouped by kind and field across all
  slides (`tiff/ifd[]/tag 306` counts once however many pages and slides
  carry it), with how many slides each touched and example names, so a
  fault in the pipeline shows once. An agent uses it to plan: tag slides
  by bucket, suggest answers ([review.md](review.md#suggested-answers-and-slides-with-nothing-found)),
  and report the leaks. A person signs the clean slides off together from
  My work.
- **Certificate** (`GET .../phi/certificate`, MCP `phi_certificate`)
  lists every slide with its case, the file's fingerprint as checked, when
  and under which rules it was checked, its findings, PHI status, who
  signed it off and when, any second check and any de-identified copy, how
  many regions are blacked out in each copy (`blackouts`), the agent's
  triage (tier, by which agent and model, when), how many of its suggested
  answers the person's answers match or differ from, and whether the slide
  was signed off with [Approve case](review-mode.md#approve-case). It says
  whether the set is `complete`: every slide signed off, every slide that
  needs a copy has one, and every copy with something blacked out confirmed
  by a second person (`blackouts_unchecked` counts the rest). A copy that is out of date has the
  reason in `copy_out_of_date`, and `copies_out_of_date` counts them; they don't
  hold up `complete`. `format=csv`
  adds the rows as CSV.
  `verify=true` fingerprints every file again and marks the ones that
  changed since their check (`file_changed`), which makes the set
  incomplete. Each call is audited as `phi_certificate`.

A report's fingerprint is the file's size, a SHA-256 of its first and its
last MiB (TIFF tags are often at the end), or, for a folder such as an
OME-Zarr, a SHA-256 of every file's name and size and one of its attribute
files' contents. **Signing off is refused when the file changed since its
check** (on a server and on this computer): check it again first. The
modification time is not compared, since copying a file changes it.

The overview pass runs on brightfield (RGB) slides and on slides with two or
more channels, each with its own way of finding ink
([above](#ink-on-the-slide)). A fluorescence image with a single channel gets
neither: one channel alone cannot tell ink from stain.

## Detectors

Dates (ISO, US and European orders, month names, `YYYYMMDD`), surgical
pathology accession numbers (`S24-01234`, `SP-24-1234`), MRN-like runs of 6
to 10 digits (not in numeric fields, where sizes and offsets look the same),
phone numbers, US social security numbers, e-mail addresses, and the site's
patterns. They are loose on purpose: a false alarm costs a reviewer a
second; a miss can leak a patient. Values that are never PHI are made safe
by a rule, not by narrowing a detector.

One kind of number passes though it has the shape of an accession number: the
Gene Expression Omnibus's own for a sample (`GSM9529929`) or a series
(`GSE311609`), which are public. Only the number itself passes. Anything beside
it in the same name or text is still checked, and a site whose own numbers look
the same can add them to its patterns.

## The report

```json
{
  "schema": 1,
  "status": "flagged",
  "checked_at": "2026-12-13T18:33:23Z",
  "format": "tiff",
  "rules_version": "2026-12-13.2",
  "engines": { "patina-phi": "0.1.0" },
  "file": { "size": 177552579, "modified": "…", "head_sha256": "…" },
  "counts": { "items": 140, "safe": 120, "checked": 18, "unclassified": 0, "images": 2 },
  "findings": [
    { "location": "tiff/ifd[0]/tag 270/aperio/Filename", "kind": "identifier",
      "severity": "high", "excerpt": "S**-0***4", "rule": "tiff/**/aperio/{Filename,…}", "repeats": 2 }
  ]
}
```

- **Excerpts are masked**: in each run of letters or digits the first
  character stays, and the last in runs of four or more. The report never
  holds a value from the slide, and leaves out the file's path, because a
  file name can itself be PHI.
- `repeats` counts the same finding in other pages, instances or sequence
  items. A DICOM field counts once however many instances hold it, even
  when each holds its own value (every instance has its own UIDs and
  times).
- `status` is `flagged` when there is any finding, else `no_findings`.
- The fingerprint lets a later check notice that the file changed.

On the public sample slides (OpenSlide's CMU-1 SVS, OS-2 NDPI, a JPEG 2000
DICOM WSI, CyCIF OME-TIFF, Leica OME-TIFF, CMU-1 VMS) a metadata check takes
about 0.1 s and flags the scan dates, file names, user and scanner fields
those files really carry. With label and macro OCR, on an M-series Mac
(Linux VM, models loaded per run) CMU-1 takes 0.69 s, OS-2 0.51 s, the
Leica OME-TIFF 0.87 s and the rest under 0.4 s: a median of about 0.3 s per
slide. `--overview` adds up to about 2 s (OS-2).

## Testing it

`cargo run --release -p patina-phi --example gate -- DIR N` writes a
synthetic corpus of N slides with invented patients (SVS with printed and
handwritten labels, sideways labels, OME-TIFF, Philips, marker writing on
the tissue, and clean controls), checks them, and scores the result
against the truth it wrote. The gate: every metadata field caught, at least
95% of labels flagged, no labelled slide returned as `no_findings`. On 35
slides: metadata 75/75, labels 15/15 (24 of 30 label lines read exactly),
file names 5/5, slide writing 5/5, no labelled slide missed. The slide
with marker writing on the glass records an overview's pixel size (32 µm),
so its writing is the size marker writing is.

## Not yet

- Clean controls are still flagged, because OCR reads tissue in the macro
  as text. That costs a reviewer a look, not a leak.
- De-identified copies (10c) are made from a signed-off decision sheet
  ([review.md](review.md#de-identified-copies)); still to come there:
  cropping the macro to tissue, NDPI, MRXS and DICOM, and a `patina phi
  deid` command line. The optional agentic check (10d) is not built.
