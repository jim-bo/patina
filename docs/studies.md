# Reader studies and AI-assisted reading

Phase 6 turns the [server](server.md) into a place to run reader studies:
several pathologists, and AI models, read the same cases under controlled
conditions, and Patina measures how much they agree. The first study task is
multiplex marker positivity calling, region selection and cell segmentation,
but the task form takes any mix of questions.

A study is **study > arm > case list > task form > read > reference**:

| Part | What it holds |
| --- | --- |
| Study | Title, protocol, readers, design (seed, crossover, washout, margin), blinding, AI model, status (draft, open, locked) |
| Arm | One reading condition, with a mode (below) |
| Case list | Slides of a server project, each with an optional region, a blinded id (`C001`...), a training flag and a seeded-error flag; frozen when the study opens |
| Task form | Questions: `category`, `ordinal`, `percentage` (optionally the share of cells positive for a marker), `count`, `points`, `region`, `cells` (outlines with per-marker positive/negative calls) |
| Read | One reader's answers for one case in one arm, with active time, the viewport trail, every AI event, and the first answers in a second-read arm |
| Reference | The coordinator's reference standard for each case |

The rules (assignment, washout, AI visibility, answer checks) are in
`patina_core::study`, the numbers in `patina_core::study_results` and the
`patina-stats` crate, and the server applies them in
`patina_server::studies`.

![The study panel during a second read, before the AI is revealed](https://raw.githubusercontent.com/jim-bo/patina/main/crates/patina-app/tests/snapshots/study_panel.png)

## Blinding is enforced by the server

- **Readers never get project access.** They reach a case's pixels through
  the study, at `/api/v1/studies/{id}/slides/{case}`, under the case id. With
  `hide_slide_names` (the default) the slide's name becomes the case id and
  the vendor is dropped; with `hide_label_images` (the default) label and
  macro images are not served at all.
- **Readers only ever get their own reads back.** There is no route that
  takes another reader's name, and the study a reader sees has no slide ids,
  reader list, seed or seeded-error flags.
- **AI output follows the arm's mode** (below), checked on every request.
- **A blinded coordinator** (`coordinator_blind`, the default) sees reads
  done per reader and arm, but no answers, results or exports until the
  study is locked.
- **Submitted reads are kept.** Changing a submitted read makes a new
  revision; every earlier one stays in `study_read_revision`, which cannot be
  updated.
- **Everything is audited**: opening, every submission and revision, every
  AI reveal, the reference, AI reads, locking and every export.

A study is a draft until the coordinator opens it. Opening checks the form,
the arms, that every slide is in the project and every reader has an
account, then freezes the case list.

## Arms and AI modes

| Mode | What the reader sees | What it measures |
| --- | --- | --- |
| `unaided` | No AI output | Baseline agreement |
| `ai_reader` | Nothing: the model is a reader | Human against AI |
| `second_read` | Answers first; the first Submit locks them and reveals the AI; the second Submit finishes | How often AI changes a decision, and whether toward the reference; both answers kept |
| `concurrent` | AI output from the start | Speed and accuracy with AI |
| `pre_annotation` | The AI's regions and cells as the starting point, to edit | Edit effort: AI shapes kept, changed, deleted, added |

AI output shows as locked annotations owned by `ai:<model>`, with each AI
cell named by its calls (`CD3+ CD8-`). Showing and hiding it is recorded with
the read.

**AI reads come from detector output for now.** `study.ai-reads` (`POST
/studies/{id}/ai-reads/from-detections`) builds the model's read of every
case from the detections and gating stored on the project's slides (Analyze >
Cell detection, then the gating panel): the cells in the case region with
their positivity calls, and marker percentages from them. Any other AI read
can be posted to `/studies/{id}/ai-reads`. A read posted with `seeded: true`
is the deliberately wrong one shown on cases flagged `seeded_ai_error`, to
measure automation bias; readers are not told which cases are seeded.

## Assignment

Each reader's worklist is every human arm's cases, training cases first.
With `crossover` (default on) reader *i* starts in arm *i* mod the number of
arms, so half the readers start in each of two arms. With `randomise`
(default on) cases are shuffled per reader and arm from the study's stored
seed, with a SplitMix64 generator, so the order is the same on every
machine. `washout_days` stops a reader from reading a case in a second arm
until that many days after they submitted it in another; the worklist shows
when each case opens.

## Reading in the app

Sign in to the server, then `study.list` and `study.open`. The study panel
opens on the right: the case, arm, time and status, then the task form.
Typed questions are answered on the panel. Region questions are drawn with
the annotation tools in the question's class (the class is added for you);
points with the Points tool; cells questions take the open case's
detections with the gating panel's calls. A `percentage` question tied to a
marker fills itself from the reader's cell calls if left empty. Save keeps
a draft; Submit locks the read; Next case saves and opens the next one.

The app records where the reader looks (the visible region, at most once a
second) and active time, and sends them with each save.

## Results

`study.results` (`GET /studies/{id}/results?reps=1000&adjudicate_above=0.25`)
returns, per question and arm:

| Question | Pairwise and against the reference and the AI | All readers |
| --- | --- | --- |
| Category | Cohen's kappa, agreement | Fleiss' kappa, Krippendorff's alpha (nominal) |
| Ordinal | Cohen's and quadratic weighted kappa | Fleiss' kappa, Krippendorff's alpha (interval) |
| Percentage, count | ICC(2,1), Bland-Altman bias and limits, RMSD | ICC(2,1), ICC(3,1), ICC(2,k), Krippendorff's alpha |
| Points | F1 after one-to-one matching within the question's radius | |
| Region | Dice, IoU, Hausdorff distance | |
| Cells | Object F1 at IoU 0.5 (`design.cell_iou`), aggregated Jaccard index, per marker: kappa on matched cells and ICC of percent positive | ICC of percent positive per marker |

Also: in second-read arms, how many answers changed after the reveal, how
many to the AI's answer, and how many closer to or further from the
reference; in assisted arms, how often readers gave the AI's answer on
seeded cases against other cases; in pre-annotation arms, the edit effort;
for category and ordinal questions, each assisted arm's mean kappa against
the reference minus the unaided arm's, with a 95% bootstrap interval over
cases and a non-inferiority call against `design.margin` (0.1, as AIM-NASH);
and every case ranked by disagreement, with those above the threshold listed
for adjudication.

Only submitted reads of non-training cases count.

### Checking the numbers

`patina-stats` follows the textbook definitions and its tests check them
against established packages on the same data: Cohen's and weighted kappa
against scikit-learn's `cohen_kappa_score`, ICC against Shrout and Fleiss
(1979) and pingouin, Krippendorff's alpha against the `krippendorff` package,
Fleiss' kappa against the worked example on Wikipedia's Fleiss' kappa page. The server test
recomputes a pairwise kappa from the exported CSV and compares it with the
dashboard's.

## Exports

`study.export` (`GET /studies/{id}/export/{kind}`):

| Kind | What |
| --- | --- |
| `reads.csv` | One row per read and question: reader and type (human, ai, reference), arm and mode, case, training and seeded flags, the answer (for shapes, area in pixels or the number of points or cells), the answer before any AI reveal, seconds, status, submitted time, revision and AI event count. For R or Python. |
| `shapes.geojson` | Every drawn answer as one FeatureCollection, each feature tagged with reader, arm, case and question |
| `imrmc.txt` | The input file for the FDA's [iMRMC](https://github.com/DIDSR/iMRMC) (Java program and R package): a header, `BEGIN DATA:`, a truth row per case (`-1, case, 0, 0/1`) from the reference, then `reader, case, arm, score`. Pass `question=<id>` and either `positive=<answers>` (category and ordinal) or `threshold=<n>` (numbers). |
| `protocol.json` | The study definition as frozen |
| `audit.json` | The study's audit trail |

Multi-reader multi-case analysis for regulatory work stays in iMRMC; Patina's
job is a clean export for it.

## HTTP API

| Route | Who | What |
| --- | --- | --- |
| `GET /studies` | anyone | studies you coordinate or read in |
| `POST /projects/{p}/studies` | may organise the project | create a draft |
| `GET, PUT, DELETE /studies/{id}` | coordinator (readers get the blinded view) | the study; edit or delete a draft |
| `POST /studies/{id}/open`, `.../lock` | coordinator | open to readers; lock |
| `GET /studies/{id}/worklist` | reader | your cases, in order, with status and washout |
| `GET, PUT /studies/{id}/reads/{arm}/{case}` | reader | your read; save (`answers`, `seconds`, `trail`, `events`, `submit`) |
| `GET /studies/{id}/reads/{arm}/{case}/ai` | reader | the AI output, when the mode allows |
| `GET /studies/{id}/slides/{case}/info`, `.../tiles/{level}/{col}/{row}`, `.../associated/{name}` | reader, coordinator | blinded pixels |
| `PUT /studies/{id}/reference/{case}` | coordinator | reference answers |
| `POST /studies/{id}/ai-reads`, `.../ai-reads/from-detections` | coordinator | AI reads |
| `GET /studies/{id}/progress` | coordinator | reads per reader and arm, no answers |
| `GET /studies/{id}/results`, `/export/{kind}` | coordinator, once locked if blinded | results and exports |

Multichannel tiles now travel from the server as raw planes
(`application/x-patina-channels`, see `patina_core::wire`), so blinded readers
see multiplex cases with their own channel settings.

## Agent commands

`study.list`, `study.open`, `study.state`, `study.worklist`, `study.start`,
`study.next`, `study.answer`, `study.save`, `study.submit`, `study.ai`,
`study.close`; for the coordinator `study.create`, `study.update`,
`study.publish`, `study.lock`, `study.reference`, `study.ai-reads`,
`study.progress`, `study.results`, `study.export`. An agent reads a case
through the same task form and the same server checks as a person.

## Not yet

- **A coordinator screen.** Studies are set up, monitored and exported with
  the commands above (or over MCP); the dashboard with the reader-by-reader
  matrix and the side-by-side discordance view is next.
- **STAPLE** for a reference estimated from all readers' outlines.
- **Studies in the browser build**: the commands are desktop-only until the
  browser build's server sign-in lands.
- **Viewing limits** (fixed region only, magnification cap, time limit) and
  **training feedback** against the reference.
- **Running the AI model inside the study** rather than from stored
  detections; the built-in AI layer (Phase 11) is design only.
