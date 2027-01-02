# Review queues

A review queue takes the slides of a project that carry one tag and puts
them in front of a person one at a time, with a decision to record on each.
It was built for de-identification: a pipeline flags slides that may have
writing on them, and a person decides whether the marks are text to redact
or a pathologist's marker circling tissue. Nothing in it is specific to that
use; the queue is a tag and the answers are four fixed choices plus a note.

Everything is kept in the project file, so a review can stop and resume, be
shared by copying the `.patina` file, and be read by scripts.

## The PHI decision sheet

Cases to review are listed on My work, on Home and under Work, and
**Continue** opens the next slide with its sheet ([workflows.md](workflows.md)).
On a slide the PHI check ([phi.md](phi.md)) has flagged, the review panel
opens by itself, whether or not a review is running, and shows the
**decision sheet**: every finding of the check as a numbered question, so
the reviewer knows exactly what to decide and what to record. The answers
add up to the slide's PHI status when the reviewer signs off.

![The decision sheet beside a slide](screenshots/phi-decision-sheet.png)

The sheet has four sections, in the order a reviewer works. A section with
nothing in it says so ("No macro image"), so the reviewer sees it was
looked at. Under its items each section says how far it is ("2 of 4
answered"); once finished, "Done: 4 of 4 answered" and what is next
(another section, or **Sign off**), and its heading gets a tick and lists
its answers. A finished section stays open, so nothing moves under the
pointer, and is folded the next time the slide opens.

| Section | Question | Answers |
| --- | --- | --- |
| 1. Metadata | Should each flagged field be removed from a shared copy? | PHI: strip · Not PHI: keep |
| 2. Label image | Does the label identify anyone? | Has PHI: drop · No PHI: keep |
| 3. Macro and other images | Does the image show the label, writing or anything identifying? | Has PHI: drop · Crop to tissue (macro) · No PHI: keep |
| 4. Marks on the slide | Is each mark writing that could identify someone, or a pathologist's pen mark? | Writing: redact · Pen mark: keep · Not ink: dismiss |

Every item can also be answered **Unsure**. Each item shows a readable
name for the field ("Scan date and time (TIFF tag 306)", "Slide label text
(Hamamatsu tag 65427)", or "Vendor private tag 40001" with a note when
Patina does not know the field), a plain reason ("Looks like a surgical
pathology accession number") and, on hover, where the check found it and
which rule raised it. The person reviewing sees the field's **real value**,
read from the slide's file (on a server, through the audited
`review/values` route, which needs the right to annotate); the stored
report, logs, agents and `review.sheet` only ever see the masked excerpt.
Text read on the label and macro stays masked, since the images themselves
are shown. Each section carries a line of guidance. Marks are numbered the same way
on the slide ("4.2 Pen mark") and in the sheet, with the answer beside the
number once given; **Show** zooms to the box and selects it. `Candidate`
boxes that a person, an agent or another detector drew (below) are marks
too, titled "Area marked for review".

Under the sections, **Outcome so far** says what the answers mean, for
example "Contains PHI. A de-identified copy will strip 3 metadata fields,
drop the label and redact 1 region."

- **Sign off** is enabled once every item has an answer and none is unsure.
  It records the slide-level decision (writing redacted is `text`, a pen
  mark kept is `pen-mark`, otherwise `clear`), the note, who and when, and
  sets the slide's PHI status:
  - any answer that removes something (strip, drop, crop, redact):
    **`contains_phi`**, and `review.copy` is `needed`: make a de-identified
    copy to share (below);
  - otherwise **`deidentified`**: the signer certifies the slide as it
    stands. A slide the check found nothing on is signed off the same way.
- **A sign-off is for the answers it was given to.** Changing or clearing one
  ends it, with any second check and case approval: the slide goes back to
  **To review**, its PHI status to `flagged`, and someone signs it off again.
  On a server, whoever may annotate can do this, and the audit log says who did
  and whose sign-off it was. An answer to a question that came up after the
  sign-off changes nothing that was signed.
- **A sign-off made by mistake can be withdrawn.** Press **Withdraw
  sign-off…** on the sheet and give the reason. Anyone who may sign off may do
  this, whoever signed. The answers stay, and the slide goes back to
  **To review**, its PHI status to `flagged`, until someone signs it off again;
  "sign off slides with nothing found" leaves it out. `review.withdrawn` and the
  sheet keep who signed it off, who withdrew that, when and why. A
  de-identified copy already made stays in the project, marked **out of date,
  don't share** ([below](#out-of-date-copies)): make another once the slide is
  signed off again. A copy nobody signed off itself has nothing to
  withdraw. Undo doesn't take back a sign-off: right after one it says how to
  withdraw it, and changes nothing else.
- **Send for a second look** records the decision `unsure` with the note
  and leaves the PHI status as it is. The sheet then says "Sent for a
  second look", by whom and when, with the note, and the case shows as a
  second look on My work ([workflows.md](workflows.md)).

Each answer is saved the moment it is clicked, so a reviewer can stop and
come back; the note is saved when its box loses focus (`review.note`).

While a review runs, signing off or sending for a second look opens the next
undecided slide. A slide that was never checked has no sheet; the panel shows
the four decisions below instead, so queues for other purposes work as before.

### Suggested answers and slides with nothing found

On a large review an agent can triage first. It reads each sheet (masked
values and reasons only) and **suggests** answers with a sentence of
reasoning (`review.suggest`; `suggest_answers` on a server). A suggestion
is not an answer. The item shows "Suggested: Pen mark: keep", the reason
and who suggested it, with **Accept** beside it; **Accept N suggested
answers** under the sections takes every suggestion on an item the
reviewer has not answered (`review.accept-suggestions`). Answers the
reviewer gave stay, and the reviewer still signs off. Suggestions are kept
as the slide pair `review.suggestions`; `outcome.suggested` counts those
waiting.

#### An agent's triage

Before a person opens a case, an agent can also look at the images
themselves and record how risky each one looks (`review.triage`;
`suggest_triage` on a server):

| Tier | Meaning |
| --- | --- |
| `none` | nothing on the glass that could identify anyone |
| `pen` | pen marks with no characters |
| `look` | something the agent could not settle |
| `text` | writing, a label or a sticker |

Each comes with one line saying why, and a case can have a one-line
summary. The sheet shows the slide's tier and reason at the top, with the
agent, model and prompt version that made it; review mode's case bar shows
the case's ([review-mode.md](review-mode.md#the-case-bar)). A case's tier
is the riskiest of its slides'. An agent may set it higher
(`case_tier`), but a lower one never hides a slide's.

A triage is a note for the reviewer and nothing else: it answers no item,
changes no PHI status and signs nothing off. It is kept apart from the
answers, in the slide pairs `review.triage` and `review.case_triage` (the
case's, on each of its slides that is not signed off). A later call
replaces an earlier one, and the audit log keeps both; once a slide is
signed off its triage no longer changes. A reason should say what kind of
writing there is and where, never copy it.

Writing can be in one fluorescence channel only, and a slide opens with its
autofluorescence and blank channels off and at most six others on. Under the
triage the sheet names the channels that are off, with **Show every
channel**; `get_region` names them to an agent.

On a server the agent needs no Patina window for this. `get_region` gives
it any part of a slide as a picture, and the server records every region
it was given, so a tier can be read next to what was looked at
(`viewed_regions`). See
[server.md](server.md#pictures-of-regions-and-what-was-looked-at).

#### Slides with nothing found

A slide the check found nothing on has an empty sheet. My work offers
**Sign off N slides with nothing found** for each project with such slides
in the person's own cases (`work.sign-off-clean`; `review.sign-off-clean`
for the open project; `POST .../review/sign-off-clean` on a server). Each
is signed off as `deidentified` exactly as Sign off would, with the person
as signer and in the audit log. Slides with any finding, not checked,
checked under older rules, already signed off, or that an agent's triage
put above `none` are skipped with the reason. It is a person's step: agents are refused.

A whole case with nothing to remove can be signed off with one key: see
[Approve case](review-mode.md#approve-case).

Sign-off is the only way a person sets `deidentified`, and only a person
signs off: agents and scripts can read the sheet (`review.sheet`, and
`review_sheet` on a server) but `review.answer`, `review.sign-off` and
`review.second-look` refuse them. Answers are kept as the slide pair
`review.items` (a JSON object from item key to answer), the outcome as
`review.outcome`. An export counts marks answered *redact* as redaction
regions, alongside `Redact` annotations.

### De-identified copies

Once a slide is signed off, the sheet shows **Shared copy** with **Make
de-identified copy** (`review.make-copy`; on a server, the right to organise
the project). Patina writes a new file from the reviewer's answers and
leaves the original as it is:

- **A copy is only made of what was signed.** The sign-off keeps what a copy
  would leave out (`review.signed_plan`). If the answers or the boxes to black
  out differ now, or the slide was signed off by a version that didn't keep
  this, the sheet says so and offers **Sign off again** in place of the copy.
- **Pyramid tiles are copied byte for byte**. Tiles that a `Redact` region
  or a mark answered *redact* touches are decoded, blacked out over the
  region and encoded again in the slide's own compression (JPEG, LZW,
  Deflate, Zstandard or none, with either TIFF predictor). JPEG 2000 is
  refused. Tiles that depend on the file's byte order are encoded again,
  losslessly, when the original is big-endian.
- **A blackout is solid zeros in every channel and at every zoom level**,
  on multiplex slides as on H&E. A region drawn as another shape is blacked
  out over its bounding box, and each box is 3 pixels wider at every level,
  since a zoom level blends neighbouring pixels (in JPEG, out to whole
  16 x 16 blocks). An OME-TIFF that holds more than one image is refused,
  as the boxes were drawn on only one of them.
- **Label, macro and thumbnail** are left out unless answered *keep*, and
  always when anything is blacked out: they show the same glass.
  *Crop to tissue* leaves the macro out too for now, and the result says so.
- **OME-TIFF, or OME-Zarr for an OME-Zarr image.** An SVS or plain pyramidal TIFF becomes an OME-TIFF:
  the full-resolution image with its levels as SubIFDs, a kept label or
  macro as an image of its own, and new OME-XML with the image size,
  sample type and pixel size.
- **Vendor metadata comes across**, as the copy's original metadata (an
  `XMLAnnotation` in the `openmicroscopy.org/OriginalMetadata` namespace, as
  Bio-Formats writes it, so QuPath and other OME readers list it): every
  text field of the first image, such as the Aperio description's fields
  and TIFF text tags, that the PHI check passed or that the reviewer
  answered *keep*. Fields answered *strip*, and any flagged field nobody
  kept, are left out. In the copy, a TIFF tag is named `TIFF tag 306` and
  an Aperio field by its key. An OME-TIFF stays OME-TIFF, its OME-XML
  without people, dates, serial numbers, descriptions and annotations.
- **Checked before it is kept**: the PHI check runs on the copy and must
  find nothing the reviewer did not keep; every tile of every image in the
  copy is compared with the original's; every blacked-out area is read back
  and must be empty; the original's size and time are checked
  unchanged. A copy that fails is deleted and the reason shown.
- **An OME-Zarr image stays OME-Zarr**, in the same version and layout
  (bioformats2raw included), in a new folder. Chunks a blackout touches are
  encoded again with the array's own codecs and the rest are copied byte for
  byte. Metadata is written anew from the axes, scales, and the channels'
  names, colours and display ranges. Everything else in the folder is left
  out: a label, macro or thumbnail series, stored segmentations, other
  attributes and stray files. Channel names answered *strip*, or flagged and
  not kept, become `Channel 1`, `Channel 2` and so on. A folder that holds a
  second tissue image is refused.
- **The copy records its blackouts**: that pixels were set to zero, the
  margin, and each box in full-resolution pixels, never what was there. In
  an OME-TIFF it is an `XMLAnnotation` in the `patina.bio/Blackout`
  namespace; in an OME-Zarr it is `patina.blackout` in the image group's
  attributes.
- **A second person checks every copy with something blacked out**, whatever
  the workflow samples. The copy carries the pair `review.copy_blackouts`
  (how many regions) and shows *Needs a second check before it is shared*.
  Until someone other than its maker confirms it (whoever signed the original
  off may), with every question on its sheet answered, it is in the original's
  case at the second-check stage (in that person's My work) and the
  [certificate](phi.md) is not complete. Sent back, it is its maker's again:
  change the boxes on the original, make another copy and remove the old
  one, which is marked [out of date](#out-of-date-copies).
- **Other images of the same slide**: when something is to be blacked out,
  the sheet names the case's other slides with nothing marked, since a region
  image cut from the slide can show the same writing. The copy's result lists
  them too (`related`). Slides are matched by their `Case`.
- **A new name** (`deid-` and 12 letters, `.ome.tif` or `.ome.zarr`) that says nothing about the
  original. The copy is added to the project as a new slide with PHI status
  `deidentified`, the reviewer's answers (carried fields answered *keep* at
  their new place, so the copy's sheet has nothing open) and the pair
  `review.copy_profile` (`patina-basic-1`); the original names it in
  `review.copy_slide`, and **Open copy** opens it. The copy carries no
  link back.
- **Nobody signed the copy itself off, and its sheet says so**: who signed the
  original off and when, and who made the copy and when. Under the progress bar
  it counts the answers from the original, those Patina filled in and those given
  on the copy. Under each answer it
  says whether the reviewer gave it on the original or Patina filled it in, for
  a field that the original's sheet had not asked about. These are the pairs
  `review.copy_sign_off` (`carried`, or `own` once a person signs the copy off),
  `review.copy_signed_by`, `review.copy_signed_at` and `review.answers_from`. In
  the certificate, `sign_off_carried` marks such a copy, `signed_by` is the
  original's signer, and `copy_made_by` made the copy. A copy made before this
  was kept says that it is not recorded.
- <a id="out-of-date-copies"></a>**A copy that should no longer be shared says
  so.** Two things make one out of date: a newer copy of the same slide, and the
  end of the sign-off it was made from (withdrawn, an answer changed, or its
  second check sent back). Its card, its row in the slide list and the top of its
  sheet then say **out of date, don't share** and why, and it keeps saying so once
  there is a newer copy. It waits for nobody: no row in My work, and a second check
  of it is neither offered nor accepted.
  The pair is `review.copy_out_of_date` (`replaced` or `sign_off_ended`), and
  `phi.status` has `out_of_date_copy` under `standing`. The file itself stays
  where it was made, and any copy of it already sent out is unchanged. Copies
  that were replaced before Patina kept this can't be told apart.

Copies go in a `deidentified` folder beside the library (or project file),
and on a server in `deidentified/<project>` under its data folder (or
[`shared`](server.md#in-a-database-instead-of-files)). Aperio
SVS and pyramidal TIFF (classic or BigTIFF) are supported, and OME-TIFF
without label or macro images; a TIFF of several same-size pages without
OME-XML (channels nothing names) is refused, since a copy could lose some; NDPI, MRXS, DICOM and the rest are refused
with the reason. A TIFF copy is a little-endian BigTIFF.

Redacted JPEG tiles are encoded with the `jpeg-encoder` crate; this
software is based in part on the work of the Independent JPEG Group.

## Working through a queue

1. Put the slides in a project and tag the ones to check `needs-review`
   (File > Add slides… with that tag, a CSV import, or `project.tag`).
   Patina's own PHI check ([phi.md](phi.md)) does this for you: every new
   slide file it flags is tagged `needs-review`. Patina shows that tag as
   **needs-review (patient information)**, since it says nothing about the
   quality of the scan.
2. Review > Start review. The queue order is fixed, the review panel opens
   on the right and the first slide without a decision opens.
3. The panel shows progress, the slide's position in the queue, its label
   and macro images as wide as the panel, what the PHI check found (masked),
   a note field and the decisions.
4. Choose a decision. It is saved with your name and the time, and the next
   undecided slide opens.
5. To redact writing on the slide itself, draw regions of class `Redact`
   over it (any drawing tool) before choosing **Text: redact**. Every slide
   the queue opens gets the `Redact` and `Candidate` classes if it lacks
   them.
6. **Export decisions…** writes the decisions as CSV and every `Redact`
   region as one GeoJSON file next to it.

Review > Stop review hides the panel; Start review picks up where you left
off.

| Decision | Meaning | Shortcut |
| --- | --- | --- |
| Pen mark only | Marker ink (circling, dots, arrows); nothing to redact | Alt+1 |
| Text: redact | Writing that must go; `Redact` regions drawn over it | Alt+2 |
| Clear | Nothing written on the slide | Alt+3 |
| Unsure | Needs a second look | Alt+4 |

Alt+Right and Alt+Left move to the next and previous slide in the queue
(wrapping), Alt+N to the next undecided one. On a Mac, Alt is Option.
Shortcuts record a decision without the note field; the panel's buttons
save the note with it.

### Blind review

`review.start` with `"blind": true` hides slide names in the review panel,
the slide details and the menu bar, and queues new slides in a shuffled
order (give `seed` to repeat one). The order is kept when the review
resumes, so stopping and starting does not reshuffle; `"reshuffle": true`
does. Agents and scripts still see names through `project.*` commands and
`state`; blinding is for the person at the screen.

## What is stored

Decisions are slide key-value pairs from the source `review`, so they show
in the project browser, filter like any metadata (`review.decision = text`)
and never mix with pairs a person types (source `user`):

| Key | Value |
| --- | --- |
| `review.decision` | `pen-mark`, `text`, `clear` or `unsure` |
| `review.note` | The note, if one was given |
| `review.by` | Who decided: the user name, `agent` or `script` |
| `review.at` | When, RFC 3339 |
| `review.order` | The slide's place in the queue, `000001` on |

`Redact` and `Candidate` regions are ordinary annotations, saved with the
slide.

## Candidate regions

The PHI check adds a `Candidate` box wherever it finds writing or marker
ink on the slide itself; checking again replaces its own boxes and leaves
the ones a reviewer reclassified.

A detector run outside Patina (for text or ink on the label, macro or slide)
can hand its findings to the reviewer. Write one GeoJSON file per slide,
named after the slide (for a slide `Slide 12.ome.tiff`: `Slide 12.ome.tiff.geojson`,
`Slide 12.ome.geojson` or `Slide 12.geojson`), into one folder, then run
`review.import-candidates` with that folder. Features are added to each
queue slide's annotations (the open slide's go straight onto the screen);
those without a class get `Candidate`, drawn in the review colours unless the
file gives one. Importing again replaces earlier `Candidate` boxes, so a
detector can be re-run; boxes the reviewer reclassified (to `Redact`, say)
stay, and so do locked ones (`kept_locked` in the result counts them). Slides
with no file are listed in the result.

## Exports

`review.export` with `path` writes one CSV row per queue slide, in queue
order:

```
order,slide_id,slide,uri,decision,note,decided_by,decided_at
1,7,Slide 12.svs,/data/slides/Slide 12.svs,text,label in corner,alex,2026-12-12T15:04:05Z
```

With `redactions` it also writes a GeoJSON `FeatureCollection` of every
`Redact` annotation on queue slides, each feature naming its slide in
`properties.slide` and `properties.slide_id`. Coordinates are level-0
pixels, as in any Patina or QuPath GeoJSON. The open slide's latest edits
are included even before they are saved.

## Commands

Every button and shortcut runs one of these, so `--automation` scripts and
agents (`patina --mcp`, where `review.start` is the tool `review_start`) can
run a review or read one:

| Command | What it does |
| --- | --- |
| `review.start` | `tag` (default `needs-review`), `blind`, `seed`, `reshuffle`; opens the first undecided slide |
| `review.stop` | Hide the panel; decisions stay |
| `review.status` | Total, decided, remaining, counts per decision, the open slide's position, decision and note |
| `review.decide` | `decision`, optional `note`, `slide` (default the open one) and `advance` (default true) |
| `review.mark-pen`, `review.mark-text`, `review.mark-clear`, `review.mark-unsure` | The four decisions on the open slide, as the shortcuts run them |
| `review.next`, `review.previous`, `review.next-undecided` | Move through the queue |
| `review.export` | `path` for the CSV, optional `redactions` for the GeoJSON |
| `review.import-candidates` | `dir` of `<slide name>.geojson` files |
| `review.sheet` | A slide's decision sheet (the open one by default): items, answers, outcome, sign-off |
| `review.answer` | `key`, `answer` (null clears it), optional `slide`; a person only |
| `review.sign-off` | Optional `note`, `slide`, `advance`; a person only |
| `review.second-look` | Decision `unsure` with an optional `note`; a person only |
| `review.note` | Keep the reviewer's `note` on the slide without deciding anything |
| `review.suggest` | `suggestions`: `{key, answer, why}` (answer null takes one back), optional `slide`: suggested answers for the reviewer; agents may |
| `review.accept-suggestions` | Optional `keys`, `slide`: take the suggestions on unanswered items as answers; a person only |
| `review.sign-off-clean` | Optional `slides` (default every slide of the open project), `note`: sign off the slides whose check found nothing; a person only |
| `review.second-check` | `verdict` `confirm` or `send_back` (with a `note`), optional `slide`: a second reviewer's check of a sign-off ([workflows.md](workflows.md)); a person only |
| `review.withdraw` | `reason`, optional `slide`: withdraw a sign-off, anyone's; a person only |
| `review.make-copy` | Optional `slide`: make a de-identified copy of a signed-off slide and add it to the project |
| `review.show-item` | `key`: zoom to a mark and select its box |

## On a Patina server

A project on a Patina server ([server.md](server.md)) has the same queue,
with no viewer needed: an agent or a script can start it, put a detector's
boxes on the slides, record decisions and export them over HTTP. Decisions
and order are the same `review.*` pairs, so a review started on the server
can be finished in the desktop viewer and the other way round.
`review.by` is the signed-in user's login.

| Route | MCP tool | What it does |
| --- | --- | --- |
| `GET /api/v1/projects/{p}/review?tag=` | `review_status` | Every queue slide in order with its decision, note, who and when; counts per decision; the next undecided slide |
| `POST .../review/start` | `review_start` | `tag`, `reshuffle`: fix the queue order (slides with a place keep it, new ones follow by name) |
| `POST .../review/decide` | `review_decide` | `slide` (id, or a name unique in the queue), `decision`, optional `note` and `tag`; returns the queue with the next undecided slide (over `/mcp`: the counts and the next slide only) |
| `GET .../review/export?tag=` | `review_export` | `csv`: the decisions as above; `redactions`: the `Redact` regions as one FeatureCollection |
| `POST .../review/candidates` | `review_import_candidates` | `slides`: slide id or name to GeoJSON (a FeatureCollection, a Feature or a list); replaces each slide's earlier `Candidate` boxes, except locked ones (`kept_locked`) |
| `GET .../review/sheet?slide=` | `review_sheet` | One slide's decision sheet, as `review.sheet` returns it |
| `GET .../review/values?slide=` | | The real values of its metadata fields, for the person reviewing in the viewer (needs the right to annotate; audited as `review_values`) |
| `POST .../review/answer` | (none) | `slide`, `key`, `answer` (null clears it); changing an answer ends the sign-off |
| `POST .../review/suggest` | `suggest_answers` | `slide`, `suggestions`: `{key, answer, why}`; suggested answers the reviewer accepts or overrules; audited as `review_suggest` |
| `POST .../review/triage` | `suggest_triage` | `slides`: `{slide, tier, why}` (at most 200), `case` with `summary`, optional `case_tier`; `agent`, `model`, optional `prompt_version`; all or nothing; audited as `review_triage` per slide and `review_case_triage` |
| `POST .../review/approve-case` | (none) | `case`, `slides` (as the person was shown them), optional `note`: take the standing suggestions and sign off every slide of the case, or none; refused to agents; each audited as `review_sign_off` with `case_approval: true` |
| `POST .../review/sign-off-clean` | (none) | `slides` (at most 1000), optional `note`: sign off those whose check found nothing; refused to agents; each audited as `review_sign_off` with `clean: true` |
| `POST .../review/sign-off` | (none) | `slide`, optional `note`: checks the sheet, writes the sign-off pairs and sets the PHI status in `server.db`; the reply carries `phi` |
| `POST .../review/copy` | (none) | `slide`: make a de-identified copy of a signed-off slide in the server's data folder and add it to the project as `deidentified`; needs the right to organise; audited as `review_copy`. The reply names the file, never the folder |
| `POST .../review/second-check` | (none) | `slide`, `verdict`, `note`: someone other than the signer (for a copy, other than its maker) confirms the sign-off, once every question has an answer, or sends it back (status back to `flagged`); audited as `review_second_check` |
| `POST .../review/withdraw` | (none) | `slide`, `reason`: withdraw a sign-off (status back to `flagged`), keeping both steps in `review.withdrawn`; needs the right to annotate, refused to agents; audited as `review_withdraw` |

Answering and signing off have no MCP tools: a person does them, in the
desktop viewer (which calls these routes for a server project) or a script
acting for them. Signing off needs the right to annotate and is in the audit
log as `review_sign_off`, with the status before and after, the answers and
the outcome; each answer is `review_answer`.

Starting a review and recording decisions need the right to annotate.
Candidate boxes are saved like any annotations: each import is a new
revision in the slide's history, the boxes belong to whoever imported them,
and replacing someone else's boxes needs the right to edit others'
annotations. One slide that fails does not stop the others; the reply says
which and why. The CSV's `uri` is the slide's address on the server, since
the server keeps file paths private. Every start, decision and import is in
the audit log.

There is no blind review on the server: an agent sees slide names anyway,
and the people reviewing use the desktop viewer, which blinds its panel.
