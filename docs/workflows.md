# My work and review workflows

A PHI review is a lot of slides and usually more than one person. A
**workflow** says who reviews which cases of a project; each person's
**My work** list, on Home and under Work, shows the cases that are
theirs, how far each has got and what to open next. Opening a case's slide
opens its PHI decision sheet ([review.md](review.md#the-phi-decision-sheet)),
and signing slides off is what moves a case along.

![My work on the start screen](screenshots/my-work-start-screen.png)

## My work

My work lists cases, not slides. A **case** is the slides that share a
`Case` key-value pair (set when slides are registered with their case, or
by hand); a slide without one is a case of its own. Cases are the unit
people are handed because a case's slides share a label style and a patient,
and are released together.

At the top are counts: slides to review, second looks (someone answered
*Unsure*), slides not checked for PHI or still waiting for the check, and slides
signed off. Below them, a line per project on this computer names the slides that
were never checked, with **Check for PHI**, which checks them in the background.
Then one row per case:

| Column | What it shows |
| --- | --- |
| Case | The case name |
| Project | The project, and the workflow's name on a server |
| Slides | One dot per slide coloured by stage (grey: waiting for the check, blue: to review, amber: second look, green: signed off), and signed off / total |
| Found | The PHI check's findings across the case, and the riskiest tier an agent's triage gave it (**Agent: Writing**) |
| Stage | The case's stage: the earliest of its slides that is not signed off, and the due date |
| Continue | Opens the next slide to review (second looks first) with its decision sheet, in [review mode](review-mode.md): a bar of every case along the top, and the next slide opens after each sign-off; a finished case has **Open** |

Open cases come first (sent back and second looks, then cases already
started, then those with the most left to do); signed-off cases are hidden
behind **Show signed-off cases**. **Refresh** reloads the list; closing a
project reads it again too, for the library and for the project's server.

Progress is not stored separately: each slide's stage is read from the pairs
the PHI check and the decision sheet already write (`PHI check`/`PHI report`
under the `phi` source, `review.decision` and `review.outcome` under
`review`), so a slide signed off in the desktop viewer, on the server or by
another reviewer counts the same everywhere.

### On this computer

PHI review needs no set up in the slide library: each library project has
one implicit PHI review with you as its only reviewer. Its cases on My work
are those with a slide the PHI check has seen or that is tagged
`needs-review`, with all their slides; a library of slides nobody has
checked is not work.

Other workflows, such as Slide QC, run on library projects too. Open the
project and click **Set up workflow…** in its details, or run
`workflow.create` with `server: "local"`. You are the only reviewer, so
there are no reviewers to name or cases to hand out. **Workflow
progress…** shows each step, and **Run automatic steps** measures the
slides on this computer, one after another. Its cases come to My work
and open in review mode with their check beside the slide, as on a server
(see [Checks in other workflows](#checks-in-other-workflows)). The runs are
kept in the slide library, and their results are kept with the slides.

### On a server

On a server's Home, My work lists the cases assigned to you in
that server's workflows, above the projects. A case drops off your list if
you lose access to its project.

## Setting up a workflow (server projects)

A project owner (anyone who may organise the project) clicks
**Set up review…** beside a project in the server's project list, or runs
`workflow.create`:

- **Name**, such as "PHI review, batch 1".
- **Reviewers**: logins of people who may annotate the project (answering
  the decision sheet is annotating). Anyone else is refused with the reason.
- **Due** date (optional) and **Guidance**: what reviewers should know, such
  as "Our IRB treats scanner serials as identifiers". It shows on hover in
  My work and above the decision sheet of each slide in the workflow.
- **Hand the cases out evenly now**: each unassigned case goes to the
  reviewer with the fewest slides so far, biggest cases first, as CVAT's
  "distribute among users" does.
- **Second check** (`second_check` on `workflow.create`): 0 for none, 1 for
  every signed-off slide, or `n` for about one slide in `n` (always the same
  slides, picked by a hash of the workflow and slide). Second checks go to
  the logins in `second_checkers`, or, when that is empty, to another of the
  reviewers; never to the person who signed the slide off.

A workflow covers every case in the project, new ones included, unless it
lists its cases. Cases can be moved between reviewers or taken back at any
time (`workflow.assign`), and the unassigned ones handed out again
(`workflow.distribute`); the slides' answers and sign-offs stay with the
slides. Every change is in the audit log.

Agents may set up workflows and assign cases too, over the server's MCP
(`create_workflow`, `assign_cases`, `distribute_cases`, `workflow_status`,
`my_work`) or through the desktop app's commands. They may also answer the
person steps a template opens to them (see [Agents and person
steps](#agents-and-person-steps)). Only a person signs a slide off.

## Stages

| Stage | Meaning |
| --- | --- |
| `check` | Waiting for Patina's PHI check, or checked under older PHI rules and waiting to be checked again (the answers given so far are kept) |
| `review` | Checked; a person has to answer its decision sheet |
| `second_look` | Someone was unsure and sent it for a second look |
| `sent_back` | A second checker sent the sign-off back with a note; the reviewer changes the answers and signs off again |
| `second_check` | Signed off, and picked for a second check that has not happened yet |
| `signed_off` | A person signed it off; its PHI status is `contains_phi` or `deidentified` |

## Second check and send-back

When a workflow has second checks, a slide that is signed off and picked for
one shows on the second checker's My work as **Second check for alice**,
with a **Check** button that opens the slide and its decision sheet. The
sheet shows the answers and a **Second check** box with a note:

- **Confirm sign-off** keeps the outcome and records who confirmed it.
- **Send back** needs a note saying what to change. The sign-off is undone
  (the outcome and copy plan are removed, the answers stay), the PHI status
  goes back to `flagged`, and the case comes first on the reviewer's My work
  as **Sent back**, with the note on the sheet and on hover. Once they sign
  off again it goes back to the second checker.

The verdict is kept on the slide as `review.second_check` (`confirmed` or
`sent_back`), `review.second_by`, `review.second_at` and
`review.second_note`, and is in the audit log as `review_second_check`. The
person who signed a slide off cannot second-check it, and only a person can
(there is no MCP tool).

## Progress (server projects)

**Progress…** beside a project you may organise opens a window with each of
its workflows: totals (cases, slides, signed off, to review, to
second-check, waiting for the PHI check, unassigned) over a bar coloured by
stage, then one row per case with its reviewer (a menu to move it to
someone else), its second checker, a dot per slide (hover for names,
stages, outcomes and notes), slides done, and the case's stage; then each
reviewer's share. **Hand out unassigned cases** runs `workflow.distribute`.
The window reloads after each change, or with **Reload**
(`workflow.progress` opens it; `close: true` closes it).

Above the cases, **Steps** shows the run's template one box per step (for
PHI review: PHI check, Decision sheet, De-identified copy), each with who
does it and a bar of its slides by state.

![Review progress window](screenshots/review-progress.png)

## Templates

Every workflow follows a **template**: a short TOML file in `workflows/`
that lists its steps. PHI review is the template `phi-review@1`; workflows
set up before templates existed follow it too. **Review > Templates…**
lists the templates Patina ships with:

| Template | Unit | Runs today |
| --- | --- | --- |
| `phi-review` | slide | yes |
| `slide-qc` | slide | yes |
| [`mxif-qc`](multiplex-qc.md) | slide | yes, on multiplex slides |
| [`mxif-qc-check`](multiplex-qc.md#test-it-on-your-own-slides) | slide | projects on a server only |
| `he-tumour` | slide | library projects only |
| `tissue-teach` | slide | library projects only |
| `mif-immunoprofile` | case | library projects only, on unmixed images |
| `cyclic-multiplex` | slide | library projects only, on registered images |
| `debris-cleanup` | slide | library projects only |
| `ct-anatomy` | CT series | projects on a server only |

A template is offered once it has run from set-up to the last sign-off on
real public slides. That shows that its steps work, not that its results are
right for your tissue: nobody has checked those as a pathologist, so each
template asks a person to look before it is done. "Library projects only"
means that a server can't run its automatic steps yet, so a server doesn't
offer it.

A template that hasn't been tested that way is **experimental** and not
offered (none is at the moment). Start the desktop app or the server with
`PATINA_EXPERIMENTAL_WORKFLOWS=1` to list those too, and the library-only ones
on a server. Runs already set up with one keep working either way.

What was run in December 2026, with the person's steps answered by a test
(`crates/patina-app/tests/real_workflows.rs`):

| Template | Slides | Result |
| --- | --- | --- |
| `slide-qc` | 8 slides from public collections, among them COBRA, ACROBAT and SurGen (TIFF, OME-TIFF and CZI files) | Tissue outlined on all; five bugs found and fixed |
| `tissue-teach` | 4 regions of breast cancer slides (TCGA) to teach from, 2 kept apart with outlines from experts (BCSS) | 73% of the kept-apart area given the experts' class; Dice for tumour 0.61, stroma 0.81, immune cells 0.59, necrosis 0.60 |
| `he-tumour` | The same 6 regions, with the classifier just taught | Tumour outlined and its nuclei counted; 3 regions with little tumour were sent to a person, as they should be |
| `mif-immunoprofile` | 1 region of a colorectal cancer slide (Orion, 8 channels) | Cells counted in 3 ROIs, thresholds, estimates and the case report |
| `debris-cleanup`, then `cyclic-multiplex` | 1 region of a colorectal cancer slide (CyCIF, 9 rounds, 36 channels) | 280 of 1,510 cells flagged and removed; four phenotypes called |
| `mxif-qc-check`, then `mxif-qc` | 3 whole slides of breast and head and neck cancer ([IMMUcan](https://zenodo.org/records/12699335), QPTIFF, 8 channels), on a server | Two AI agents, not specialists, judged areas on a laptop and a phone; blur flagged at sharp tissue edges, since fixed; folds missed |

A run of `cyclic-multiplex` detects cells afresh, so cells that a
`debris-cleanup` run removed come back.

A template can only start a run once Patina has every command its steps
name; a template naming one it doesn't have is shown as a draft, so its
steps can be read and argued with.
Each step says where it comes from: **From the paper** (a published
workflow states it; hover for the quote), **Assumed** (Patina's reading of
what the paper leaves out) or **Patina** (Patina's own).

![Workflow templates window](screenshots/workflow-templates.png)

### Steps

```toml
[[step]]
id = "copy"
name = "De-identified copy"
kind = "auto"                       # auto, human, gate or review
command = "review.make-copy"        # auto: a registry command
needs = ["decide"]                  # done (or skipped) first
when = "decide.outcome == 'contains_phi'"   # false skips the step
basis = "patina"                    # sourced, assumed or patina
```

A `human` step names a `role` and a `sheet` (the PHI decision sheet, or
items inline); a `review` step is a second look at another step
(`reviews`) by another role; a `gate` checks a condition and stops the
slide, or sends it back to a step, when it is false. Each slide's state in
each step (waiting, ready, running, unsure, sent back, checking, done,
skipped, failed, stale) is read from what the steps wrote, as stages are,
so nothing is stored twice. Steps that are not PHI review's own write
their result as a pair `step:<run>:<step>` under the source `workflow`.

`workflow.check-template` (MCP `check_template`) checks a template's TOML
without saving it.

### Agents and person steps

A `human` step's `sign_off` says who may answer it: `person` (the default)
or `any`, which opens it to agents and scripts too. Agents answer with
`workflow.answer` in the desktop app (over its MCP) or the server's MCP
tool `answer_step`; the record then carries `agent: true` beside the
account, and the task sheet shows "Done by alice (an agent)". Who answers
comes from where the call came from, never from an argument. `review`
steps are always a person's, and a template that marks one `any` does not
load. Counts that the slide answers itself (`annotations`, `examples` and
`thresholds` items) are counted from the slide, on the server too, so an agent draws or
gates first and then answers.

The built-in templates open the analyst's working steps to agents and keep
the sign-offs for people:

| Template | Agents may answer | A person only |
| --- | --- | --- |
| PHI review | | decision sheet and sign-off, second check |
| Slide QC | | QC check |
| H&E tumour | | tumour region, counts |
| Teach a tissue classifier | | example areas, map check |
| ImmunoProfile mIF | ROIs, classifier training | H&E check, ROI approval (review), sign-out |
| Cyclic multiplex | channel check, gates | verify phenotypes |
| Organ volumes and features (CT) | | outline check |
| Debris clean-up | artefact areas, cut-offs, cycle correlation | check what was removed |

## Slide QC

`slide-qc@1` follows HistoQC (Janowczyk et al. 2019): measure each slide,
stop the ones outside agreed limits, and have a person accept each slide,
ask for a rescan or exclude it.

1. **Tissue and artefact masks** and **Focus, fold, pen and stain
   metrics** (automatic, one pass). A small built-in model finds the tissue
   on the low-power overview, pale tissue such as fat included, and it is
   outlined as `Tissue` annotations. Glass is left out, and so are holes
   over glass. A thin strip beside the tissue's edge is part of the tissue.
   Pieces apart from it and smaller than `min_part_mm2` are outlined as
   `Ignored` and not measured. A second model then reads the tissue
   at about 2 µm per pixel and outlines its artefacts: `Out of focus`,
   `Fold` and `Pen`. Kept as pairs under the source `qc`: tissue
   and usable tissue in mm² (`QC tissue mm2`, `QC usable mm2`), the share of
   the tissue under each problem (`QC blur`, `QC fold`,
   `QC pen`), brightness, contrast, mean stain colour and the number of pen
   marks. Brightness, contrast, colour and focus are judged on the stained
   tissue only, because pale fat has none to judge.
   A slide that states no pixel size has no area in mm²: the pairs say
   `no pixel size`, and the next step sends the slide to the reviewer.
2. **Within limits?** (gate): at least `min_tissue_mm2` of tissue (1 mm²
   unless the run's settings say otherwise). **In focus?** (gate): at most
   `max_blur` of the tissue out of focus (0.3). A slide outside a limit is
   not dropped: it goes to the reviewer marked *sent back*.
3. **QC check** (the reviewer): accept, rescan or exclude, with reasons
   and a note. Rescan and exclude stop the slide.

`min_part_mm2` depends on the specimen. 0.02 mm² (the default, about
0.15 mm across) suits biopsies, where a small core counts; 0.25 mm² (half a
millimetre across) suits resections, where such pieces are usually debris.
Anything ignored is outlined, so a person can see what was left out. On
screen it is called **Too small to measure**.

The outlines are a layer of their own, **Slide QC**, apart from the
annotations people draw. **View > Show slide QC outlines** and the eye beside
the layer switch them. They start switched off in a project you can only look
at, such as those on a view-only site.

**View > Hide background** covers everything outside the tissue on a slide
that QC has read: in white on a brightfield slide such as H&E, and in black on
a fluorescence slide. **Switch background between white and black** changes
that for slides of the same kind until you close the window. **Hide flagged
areas too** covers what QC outlined as out of focus, fold or pen in grey, so
that it doesn't look like empty glass. Only the view changes: the slide file,
copies and exports keep every pixel. This is not the blackout that removes patient details from a copy. Some tissue can still be
hidden with the glass, mostly pale areas and small loose pieces that QC
missed. Draw round it and give it the class `Tissue` to bring it back.

This is for brightfield slides such as H&E. Fluorescence slides have
[checks of their own](multiplex-qc.md), marker by marker.

The outlines can be wrong or missing, and some things are not looked for at
all: read [How well slide QC works](slide-qc-evidence.md) before relying on
them. On a slide with no pixels of 2.6 µm or finer the three problems are not
outlined, the pairs say `not measured`, and blur is judged on the overview,
which finds only badly smeared areas.

On a server project, **Set up review…** offers the workflow to follow;
**Progress…** shows each step's counts and **Run automatic steps** runs
the measurements as a server job (`workflow.run`, MCP
`run_workflow_steps`). Opening a slide shows its QC check in a window
beside it; **Save** keeps the answers (`workflow.answer`, a person only).
The check says which limit the slide is outside of and lists what was measured.
In the browser, on a phone too, **Work** opens the slide with the same check
under **Review**. The dot beside a measurement is the colour of its outlines on the
slide. Press the measurement to zoom in on the largest of them, close enough to
judge the focus, and again for the next; pressing **Tissue** shows a place where
nothing was flagged, to compare with. Saving the check goes on to the next slide of the run that waits for
you, and **Back to** the one before lets you change that answer. Setting a run up
and starting its measurements is done in the Mac app or by an agent.
On a library project, **Set up workflow…** starts the same run (see
[On this computer](#on-this-computer)); **Analyze > Slide QC…** measures
library slides without a run: pick the smallest piece that counts, then
check this slide, the selected ones or all of them. It runs in the
background; the automatic steps of a run on a library project do not yet,
so the window waits for them.

![The Slide QC dialog](screenshots/slide-qc-dialog.png)

![Setting up Slide QC on a library project](screenshots/local-qc-setup.png)

![Slide QC progress](screenshots/slide-qc-progress.png)

![The QC check beside a slide](screenshots/slide-qc-check.png)

### Checks in other workflows

Runs other than PHI review list their cases on My work beside the PHI
review ones, one row per case, staged by the run's own steps: **Sent
back** when a gate found a slide outside the run's limits, **To check**
when a person step is ready (or its answer went stale), **Waiting for
automatic steps** until the steps before it have run, and **Done** once
every step is finished or the slide was stopped (a rescan, an
exclusion). The slides sent back to you come first. A case nobody is
assigned to is listed for every reviewer of the run. The run's totals
(`workflow.status`, Progress…) count the same way, so a finished slide
counts as done.

**Continue** enters [review mode](review-mode.md) on the run's cases. On
each slide only the run's check opens beside it; the PHI decision sheet
stays shut even when the slide was PHI-checked when it was added. Saving
the check moves on to the next slide that needs you, as a sign-off does
(**Move on when done** turns that off). Outside review mode a check opens
clear of the cards, so it never covers the PHI decision sheet.

When a gate sends a slide back, the viewer says so ("1 slide sent back to
you by Slide QC, outside its limits: thin.svs") once, when My work is next
read. `work.list` lists these cases under `items` (with `template`), and
each open step under `tasks`; a library run's `workflow.run` reply names
the slides it sent back under `sent_back`.

An answer remembers what it was given: when it is saved, a digest of the
earlier steps' results and the run's settings is kept with it. If a slide
is measured again and the numbers change, the answer turns **stale**: the
check says "Measured again since alice answered: check it again." and the
slide is back on My work until someone saves it again.

## Tissue and tumour segmentation (H&E)

`he-tumour@1` is a common pattern rather than one published protocol, so
every step is marked *assumed*. It needs a pixel classifier the lab
trained ([pixel-classifier.md](pixel-classifier.md)) with a tumour class.

1. **Slide QC** (automatic): the tissue, as in Slide QC.
2. **Classify tissue** (automatic): runs the classifier named in the run's
   `classifier` setting (`Tissue` by default). Its areas become annotations
   and `classify` pairs, and the step keeps each class's area
   (`tumor_mm2`, `stroma_mm2`, ...) and `tumour_mm2`, the area of the
   `tumour_class` setting (`Tumor`, QuPath's name, by default).
3. **Enough tumour?** (gate): `tumour_mm2` at least `min_tumour_mm2`
   (0.5 mm²). A slide with less goes to the region check marked *sent
   back*.
4. **Accept the tumour region** (a person): edit the tumour annotation on
   the slide with the brush or eraser if it is wrong, then say whether it
   was *accepted* or *edited* (an `accept-objects` item), and whether
   there is enough tumour to analyse. *No* stops the slide.
5. **Detect cells in the tumour** (automatic): cells are detected inside
   the union of the slide's areas of the tumour class, edits included.
   The detector is the run's `detector` setting; blank picks StarDist's
   H&E model when it is installed and otherwise **Nuclei by threshold**
   (`nuclei-threshold`, built in, no download; see
   [analysis.md](analysis.md)). `kongnet-he` also
   [suggests each cell's type](analysis.md#the-types-kongnet-gives). The step keeps `cells`, `region_mm2`,
   `cells_per_mm2` and `detector`.
6. **Check the counts** (a person, signed off): are the counts right?

Set up asks for the settings, with the defaults shown. The check beside a
slide lists what the automatic steps before it found, such as
"Tumour area: 0.672 mm²". A finished check makes way for the
run's next one.

Library projects run every step on this computer: **Run automatic
steps** keeps going until no automatic step is ready, so QC and the
classifier run together; cell detection runs after the region is
accepted. A step that fails on a slide (no classifier by that name, no
tumour region) stays ready and the answer says why. Server projects do
not run the classifier or the detection step yet: those steps stay ready
there.

![Setting up the H&E workflow](screenshots/he-tumour-setup.png)

![The tumour region check](screenshots/he-tumour-region.png)

![Checking the counts](screenshots/he-tumour-counts.png)

## Teach a tissue classifier (H&E)

`tissue-teach@1` turns a few corrected areas into a classifier that maps
tumour, stroma, immune cells and necrosis, or any classes you name. An
agent can prepare it by drafting example areas; the decisions are a
person's.

1. **Correct the example areas** (a person, signed off): drafts have a
   dashed outline. Fix outlines and classes, delete wrong ones, draw what
   is missing. The areas need not cover the slide. Saving with *yes*
   approves the areas on the slide; *leave this slide out* finishes it.
2. **Train the classifier** (automatic): once, on the approved areas of
   every slide so far, then scored on the
   [held-out slides](pixel-classifier.md#drafts-and-held-out-slides).
3. **Map the slide** (automatic): the new classifier labels the slide.
4. **Check the map** (a person): *approve* it, or *send back* with a note.
   A slide sent back reopens its examples. Once they change and are saved,
   the classifier is due for training again, and every slide whose map
   nobody has approved yet is mapped again with the new one. Slides you
   approved keep the map you approved.

You can train after one slide, as long as the approved areas cover every
class, or do several first: **Run automatic steps** (in the check beside
the slide, or in Progress) trains once for all of them. It runs in the
background, so you can go on to the next slide.

Settings: the `classifier` name to keep, the `classes`, the pretrained
`model` (blank for colour and texture) and the resolution `um_per_px`.
Slides with the pair `Classifier use` = `held out` have nothing to do in
the run; they only score it.

![The drafted areas and their check](screenshots/tissue-teach-examples.png)

![Checking the map](screenshots/tissue-teach-check.png)

A step's `rerun = "changed"` is what makes training and mapping due again:
an automatic step with it goes stale when what it was done from changes,
as a person's answer does. Use it only for results nobody edits, since
running again replaces them.

## ImmunoProfile mIF

`mif-immunoprofile@1` follows the clinical workflow of Alessi et al. 2025
(JCO Precision Oncology, Fig 1A). Each step says whether the paper states
it (*sourced*) or Patina assumes it. The slides come in **already
unmixed**: inForm or Phenochart component images, or any multichannel
OME-TIFF with the panel's channel names. Spectral unmixing inside Patina
is still to come, so the template has no unmix step yet.

1. **Case intake** (automatic): the slide's PHI check, which the library
   runs on import.
2. **H&E adequacy** (pathologist, for the whole case): at least 100
   viable tumour cells on the H&E? *No* stops the case. The paper asks for 100
   tumour cells; *viable* is Patina's addition, after
   [a PD-L1 scoring guide](https://pmc.ncbi.nlm.nih.gov/articles/PMC8505133/).
   Enough tumour on the H&E does not show that the stained section has enough
   too.
3. **Select ROIs and draw the tumour border** (technician): 3 to 6 areas of
   class `ROI` and at least one of class `Tumor`. The sheet counts them
   when it is saved and refuses too few or too many.
4. **Approve ROIs and border** (pathologist, a *review* step): approve, or
   send back with a note. Sent back, the technician's sheet comes back
   with the note ("Sent back by alice: Border misses the edge") and the
   review waits for it again.
5. **Detect cells** (automatic): in the union of the ROIs, then every
   channel measured in nucleus, cytoplasm, membrane and cell. StarDist's
   fluorescence model when installed, otherwise nuclei by threshold on
   the DAPI channel.
6. **Set the marker thresholds** (technician): a threshold for each marker
   of the run's `panel` setting (CD8, PD-1, PD-L1, FOXP3, CK) in the
   Gating panel. The sheet lists the markers still missing. The paper's
   technicians trained a random forest in inForm; Patina calls each
   marker by its threshold instead, so this step is marked *assumed*.
7. **Score** (automatic): in the ROIs, cells per mm² positive for each
   marker and for CD8+PD-1+, PD-L1 TPS (the share of tumour cells, those
   positive for `tumour_marker`, that are PD-L1+) and CPS (PD-L1+ cells
   per 100 tumour cells, at most 100). Kept as the step's outputs and as
   `scores` pairs (`Score pd_l1_tps`, ...). Both PD-L1 scores are Patina's
   estimates from the marker thresholds inside the ROIs, not clinical scores.
   The combined positive score is [usually defined](https://doi.org/10.1038/s41467-023-40890-x)
   as PD-L1+ tumour cells, lymphocytes and macrophages per 100 viable tumour
   cells; Patina counts every PD-L1+ cell, whatever its type. The sign-out
   sheet and the report say so beside the scores.
8. **Approve and sign out** (pathologist, for the case): the sheet lists
   the scores; *No* stops the case. "Sign out" is the paper's word. It approves
   the results in Patina, which does not issue a patient report.
9. **Report and archive** (automatic, for the case): a CSV with one row
   per slide of the case, every step's outputs and who answered each
   person's step, written to `reports/<run>/<case>.csv` beside the slide
   library.

A step **for the case** is answered once and kept on every slide of the
case. Library projects run every step here; on a server project the
detection, scoring and report steps wait, and sheets with ROI or
threshold items can't be answered there yet.

![Setting up ImmunoProfile](screenshots/mif-setup.png)

![ROIs sent back with a note](screenshots/mif-sent-back.png)

![Signing out with the scores](screenshots/mif-sign-out.png)

## Cyclic multiplex

`cyclic-multiplex@1` follows MCMICRO (Schapiro et al. 2022) and steinbock
(Windhager et al. 2023), with a person checking between the stages. The
slides come in **stitched and registered** (MCMICRO's ASHLAR output, or any
multichannel OME-TIFF with one channel per marker and cycle); registering
cycles inside Patina is still to come.

1. **Channel and cycle check** (analyst): are the cycles registered and the
   channels named? *No* stops the slide.
2. **Segment cells** (automatic): the whole slide, with StarDist's
   fluorescence model when installed, otherwise nuclei by threshold on the
   first DNA channel.
3. **Quantify** (automatic): every channel in nucleus, cytoplasm, membrane
   and cell (MCQuant's step).
4. **Gate each marker** (analyst): thresholds and phenotypes in the Gating
   panel. The run's `markers` setting lists the markers that must have a
   gate; blank needs at least one.
5. **Call phenotypes** (automatic): the gating classifies every cell; the
   step keeps the cells of each phenotype (`cytotoxic_t_cells`, ...).
6. **Verify phenotypes** (analyst, signed off): do they match the image?

![Verifying phenotypes](screenshots/cyclic-verify.png)

## Debris clean-up

`debris-cleanup@1` is a shortened run of CyLinter (Baker et al. 2024).

1. **Segment cells** (automatic): as above, measuring every channel.
2. **Mark artefact regions** (analyst): areas of class `Artefact` over
   folds, antibody aggregates, air bubbles and aberrations; none is fine.
3. **DNA intensity and nucleus area cut-offs** (analyst): lowest and
   highest nucleus mean of the first DNA channel and smallest and largest
   nucleus in µm², read off the histograms (Marker histogram). Blank is no
   cut-off.
4. **Cycle correlation** (analyst): the lowest last/first DNA ratio to keep
   (cells lost between cycles have a dim last DNA channel).
5. **Remove flagged cells** (automatic): removes the cells in artefacts or
   outside the cut-offs, and counts each reason (`in_artefacts`,
   `dna_cutoff`, `area_cutoff`, `cycle_loss`, `kept`). Where each was is
   kept as one locked Points annotation of class `Removed`.
6. **Check what was removed** (analyst, signed off): was anything real
   removed? *Yes* stops the slide.

DNA channels are the ones named DNA, DAPI or Hoechst, in channel order.

![Checking what was removed](screenshots/debris-check.png)

## Organ volumes and features (CT)

`ct-anatomy@1` goes through every CT series in a server project's
[DICOM archive](dicom-server.md). A model outlines the anatomy, a person
checks the outlines, and only accepted ones are measured.

1. **Outline anatomy** (automatic): organs, bones, muscles and vessels, as
   in [Outlining anatomy](anatomy.md). A series that is outlined already
   isn't outlined again.
2. **Check the outlines** (a person): accept them, or leave the scan out and
   say why. An agent can't answer this step.
3. **Measure features** (automatic): size, shape, attenuation and texture of
   the structures you name, as in [Measuring outlines](features.md). The
   numbers go into the project's patient data, marked "Outline checked by a
   person: yes".

To use it in the browser:

1. Open the project's **Images** and press **Set up…** under **Outline and
   measure every CT**. Name the structures, the network and who checks.
   You need the right to organise the project.
2. Press **Outline**. The jobs run one after another on the server and go on
   when you close the page. **Stop** ends them.
3. Press **Check**, or open a scan from **Work**. Under **Check the
   outlines**, show each structure, go through its slices, and save your
   answer. **Next scan to check** opens the next one.
4. Back in the project, press **Measure**.

What to know:

- **Which series:** every CT series with at least 10 slices. A study with
  several reconstructions has each of them outlined.
- **Changes:** when a scan is outlined again, or the run's settings change,
  the answer no longer counts and the scan is to be checked again. Leaving
  out a scan that was measured takes its numbers out of the patient data.
- **Measured by hand afterwards:** the new row replaces the run's row and
  doesn't say that a person checked the outline.
- **What can't be done:** a scan that can't be outlined or measured is
  listed with the reason, and the others go on. A structure that isn't
  outlined on a scan is left out there. A scan needs a Patient ID to be
  measured.
- **In the Mac app** a server's run shows its progress, and its scans open in
  the browser.
- **AI agents** may set a run up, start its automatic steps and read how far
  it is. The cases are Patient IDs, so on a server that asks for approval
  only approved AI connections see workflows where the archive holds
  studies that aren't public.

## Workflows menu

**Review > My work…** opens My work in a window from anywhere, with
this computer's cases and each signed-in server's. **Templates…** opens
the templates.

## Commands

| Command | What it does |
| --- | --- |
| `work.list` | My work for this computer (`local`) and each signed-in server (`servers`); `refresh: true` reloads first; `items` are cases (those of runs other than PHI review carry `template`), `tasks` the open steps of those runs |
| `work.open` | Open a case's slide: `project`, `slide`, and `server` for a server project |
| `work.enter`, `work.position`, `work.next-case`, ... | Review mode: see [review-mode.md](review-mode.md#commands) |
| `workflow.status` | A project's workflows (`server: "local"` for a library project) with totals; with `workflow`, every case, its assignee and its slides' stages, and each reviewer's share |
| `workflow.create` | Set up a workflow: `name`, `template`, `reviewers`, `cases`, `protocol`, `due`, `distribute`; on a library project `name`, `template`, `cases`, `protocol`, `due` |
| `workflow.assign` | Give `cases` to `assignee`, or take them back with `assignee: null` |
| `workflow.distribute` | Hand the unassigned cases to the workflow's reviewers |
| `workflow.progress` | Open the progress window for a project (returns its workflows in full); `close: true` closes it |
| `workflow.run` | Run a run's automatic steps (on the server, or here for a library project) where they are ready (`step`, `slides` optional). A step that is not run in bulk (the PHI review's `copy`) is refused with where it is done; with no `step`, such steps ready on some slides are listed under `elsewhere` |
| `workflow.tasks` | The person steps of a project's runs on a slide, with their sheets and answers |
| `workflow.answer` | `answers` to a step's sheet on a slide; agents only on steps with `sign_off = "any"`, recorded as an agent's |
| `qc.dialog` | Open the Slide QC dialog |
| `qc.check` | Slide QC on library slides on this computer (`min_part_mm2`, `background`) |
| `qc.status` | How a background check is going; `stop: true` stops it |
| `workflow.my-work` | Open the My work window (`close: true` closes it) |
| `workflow.templates` | Open the Templates window, showing `template` first; returns every template's summary |
| `workflow.template` | One template in full: steps, run order, problems and TOML |
| `workflow.check-template` | Check a template's `toml`: `ok`, `runnable`, `problems` |
| `review.second-check` | `verdict` (`confirm` or `send_back`), `note` (needed to send back), optional `slide`; a person only |

## Server routes

| Route | MCP tool | What it does |
| --- | --- | --- |
| `GET /api/v1/my-work` | `my_work` | The caller's cases in every workflow, open ones first, with counts |
| `GET /api/v1/projects/{p}/workflows` | `workflow_status` | The project's workflows with their totals (`summary`) |
| `POST .../workflows` | `create_workflow` | Create one (`second_check`, `second_checkers`, `template`, `settings` optional); needs the right to organise |
| `GET .../workflows/{w}` | `workflow_status` | One workflow: `case_rows` (each case with its slides' stages and assignee), `reviewer_rows`, `template_summary` and `grid` (each step's state per slide, with counts); for a run over scans also `jobs`, `problems` and `answers` |
| `PATCH .../workflows/{w}` | | Change the name, reviewers, protocol, due date or cases (`all_cases: true` covers every case again) |
| `DELETE .../workflows/{w}` | | Remove it; the slides' answers and sign-offs stay |
| `POST .../workflows/{w}/assign` | `assign_cases` | `{cases, assignee}`; at most 1000 cases per call |
| `POST .../workflows/{w}/distribute` | `distribute_cases` | Hand out the unassigned cases, optionally among other `reviewers` |
| `POST .../workflows/{w}/run` | `run_workflow_steps` | Run the automatic steps where they are ready (`step`, `slides` optional), as background jobs |
| `POST .../workflows/{w}/answer` | `answer_step` | `{slide, step, answers}`: answers to a step's sheet; the MCP tool sends `agent: true`, taken only on steps with `sign_off = "any"` |
| `GET /api/v1/workflow-templates` | `list_templates` | The templates, with `runnable` and `missing` commands |
| `GET /api/v1/workflow-templates/{t}` | `get_template` | One template (`id` or `id@version`) in full |
| `POST /api/v1/workflow-templates/check` | `check_template` | `{toml}`: check a template without saving it |
| `POST .../review/second-check` | (none) | `{slide, verdict, note}`: confirm a sign-off or send it back; needs the right to annotate |

Workflows are kept in the server database (`workflow` and `workflow_case`
tables, added when the server starts); the rules live in
`patina_core::work`, so the desktop start screen and the server agree.

## Stale checks

A PHI check records the rules it ran under (`PHI rules`, and the ink rules
in its report). When Patina's rules are newer, a slide not yet signed off
counts as `check` again and its `check` step as **Stale**: `workflow.run`
(or **Run automatic steps**) on a server checks it again, and in the
viewer its sheet says the check is out of date, with **Check again**, and
holds Sign off until then; the stores refuse the sign-off too, so the web
client and the API can't sign it off either. The answers given so far stay
on the slide. A sign-off made under older rules stands.

"Newer" means newer than the rules of whoever checks the slide. A server
says which rules it checks under (`phi_rules` in `GET /api/v1/server`), and
the desktop app judges that server's slides by those, not its own, so a
desktop app newer than the server does not hold up sign-offs that the
server can't clear. A server that does not say counts nothing as stale.

In review mode a slide to check again counts as the reviewer's: moving on
opens it, the bar counts it as "to check again", and the mode is not
finished while one is left.

## Shared copies

A slide signed off with PHI to remove gets a de-identified copy from its
answers: see [review.md](review.md#de-identified-copies). A slide streamed
from elsewhere (a catalog slide on GDC, say) is not a file to copy: its
sheet says so and its `copy` step shows **Not here**, which counts as
finished so the run can complete. Download the slide and add the file to
make a copy.

The copy is added to the project, signed off, but it is not another case
of the review: My work, review mode and the run's totals leave it out
(it is known by `review.copy_profile`, or by its original's
`review.copy_slide`).
