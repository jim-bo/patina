# Guided demos

A guided demo walks you through a workflow in the real app, on public
slides and scans. A card over the window says what is going on
and what to do, a yellow ring shows where, and once you have done it the
card says what you should now see.

![A guided demo: two images of one tissue section are lined up](img/guide-alignment.gif)

## Start one

Any of these leads to the same demos:

- **Home**, under **Learn Patina**
- **Show me how** in the Compare panel, the Slide QC and Outline anatomy
  dialogs, and the PHI review
- **Help**, or **Go > Guided demos…**
- Find anything (⌘K), then "guided demos"

A demo opens a project of its own and starts fresh each time. Your own
project is saved and closed first, and your slide library is left alone.
The first demo of the table below also runs [in a browser](#in-a-browser);
the others are part of the desktop app.

The app does not carry the slides and scans. When you pick a demo, Patina
downloads the ones it needs from its [public repository](https://github.com/jim-bo/patina/tree/main/guides/slides)
(3 to 11 MB), checks that they arrived intact, and keeps them for next time.
For a computer without internet access, copy that folder over and point
`PATINA_GUIDE_SLIDES` at it.

| Registration | What it shows |
|---|---|
| Register an H&E to multiplex immunofluorescence | A good registration: its error, and how to check it on the tissue |
| An H&E from the wrong patient | Registration fails for a misfiled slide, then succeeds for the case's own H&E |
| A distorted section | Rigid and deformable registration of a section that deformed on the way to the glass |

| Slide QC | What it shows |
|---|---|
| A slide of good quality | Tissue area, a check for artefacts, and masking the glass |
| A slide with artefacts | Focus loss, folds and pen, how to confirm them, and masking them |
| Slide QC of a cohort: accept or rescan | The slide QC workflow on a project: the slide outside the limits comes first, and you decide |
| Multiplex slide QC: accept or repeat | The multiplex slide QC workflow: a fibre that spoils every marker under it, and what the check cannot tell you |

| PHI review | What it shows |
|---|---|
| A false-positive pen mark | Dismissing a finding that is tissue, and signing off |
| A patient name on the slide | PHI in the metadata, on the slide label and handwritten on the glass, and a de-identified copy |

| Scans | What it shows |
|---|---|
| Outline the anatomy on a CT | Outlines and volumes of the organs, how to check them, and what "≥" means |
| A CT with a slice missing | Patina says where the gap is and refuses to outline the scan |

The outlines in the first were made beforehand by the same model on the same
scan, so the demo does not download the model.

The artefacts and the patient in these are made up; the tissue is real and
public.

## During a demo

- Do the step yourself. However you do it, from a button, a menu or a
  shortcut, the guide notices.
- **Do it for me** does the step while you watch the pointer. **Watch it**,
  in the list of demos, does all of them.
- **Fold away** (⇧⌘G) shrinks the card to one line, to see what is behind
  it.
- **This looks wrong** saves your note, the step, the app's state and a
  picture of the window in `guides/reports` in Patina's settings folder.
  Nothing is sent anywhere.
- If the app does something else than the demo expects, the card says so.

## In a browser

[patina.bio](https://patina.bio) opens **Register an H&E to multiplex
immunofluorescence** in its viewer, on a laptop or a phone, with no account: from the
front page, from **Learn Patina** on the viewer's Home, or from **Show me
how** in Compare. The card and the ring work as in the app. Nothing is worked
out there and nothing is saved: **Register** shows the result the app found
beforehand, and the slides are files of the site. See
[Guided tours](view-only.md#guided-tours).

## Write one

**A new workflow comes with guided demos.** At least one shows it going
well, and one shows it going wrong or being refused, since that is what
people need to recognise. A test fails for a template in `workflows/` that
has none.

Write it in the words of pathology or radiology: see the
[language guides](claude-code.md) and check the text against them.

A demo is one TOML file in `guides/`, listed in
`crates/patina-app/src/guide.rs`:

```toml
workflow = "slide-qc"          # the template it shows, if it has one

[[steps]]
title = "Register them"
say = "What is going on, and why."
do = "Press **Register** and wait a few seconds."
click = ["Register"]
done = { "compare.last_run.state" = "done" }
expect = { "compare.last_run.status" = "verified" }
expect_say = "Patina should call this pair verified."
see = "What should be on screen now."
```

- `click` names the controls in order, as a screen reader would read them.
  `drag` moves a control onto a pane, and `on_slide` zooms or points at a
  place on the slide, given as fractions of its size.
- `done` and `expect` look at the state that the `state` command returns.
  A condition is a value, or `any`, `changed`, `min`, `max` or `count`. A
  step without `done` waits for **Next**; one with `done` but nothing to do
  waits for Patina.
- Where several controls have one name, `"PHI: strip #2"` is the second.
- `[scan]` with a `file` opens a CT series instead of slides: a zip with the
  slices in `scan/`, and in `outlines.dcm` what the model drew on it
  beforehand. `leave_out = 45` leaves out that slice. `python3
  guides/make-scans.py` makes the zip.
- `library = true` gives the demo a slide library of its own, which My
  work, PHI review and workflow runs need. `phi_check = true` lets Patina
  check its slides for PHI, as it does with slides people add.
- `command` does the step for **Do it for me** where the control is in the
  Mac's menu bar, which cannot be ringed.
- `web = { prepared = "FILE.json" }` at the top puts the demo in the browser
  too, with the results in `guides/web/FILE.json`. A `[steps.web]` table holds
  what a step says or does otherwise there, and `phone = { ... }` in it what a
  phone does otherwise. There, `done` can also look at `task`, and `pick` is
  the choice to make in a list. `python3 guides/make-web.py` makes the slides'
  tiles and the result; run it again when the demo's slides change.
- Slides go in `guides/slides`. Keep them to a few MB, with a licence that
  allows reposting, say where they come from in the README there, and list
  them in `index.toml` with their size and SHA-256 (the scripts in `guides/`
  do). Never change a slide that is on `main`: apps that are out there check
  it against the list they were built with. Give the new one a new name.

`cargo test -p patina-app --test app -- guides::` plays every demo with real pointer
input and fails if a control is gone, a step does nothing, or the result is
not what the demo promises. Set `PATINA_GUIDE_SHOTS=dir` for a picture of
each step. `node e2e/shell/tour.mjs` does the same for the browser, on a
laptop's and a phone's window.

## Record one

```sh
PATINA_GUIDE_SLIDES=guides/slides patina --record-guide alignment alignment.gif --size 1280x800
```

plays the demo offscreen and saves an animated GIF, with the waiting cut
out. Leave `PATINA_CONFIG_DIR` unset, or the profile's name is in the picture;
set `HOME` to an empty folder instead. `gifsicle -O3 --lossy=80 --colors 256` makes it about half the size.
The ones on this page are kept in `docs/img`. [patina.bio](https://patina.bio)
shows them too, as [videos with the steps to read](view-only.md#recordings-of-the-guided-demos):
add a new demo to the list in `deploy/cloudflare/scripts/guides.py`.

![A demo in which a model outlines the organs on a CT](img/guide-anatomy.gif)

![A demo in which a CT with a missing slice is refused](img/guide-anatomy-refused.gif)

![A demo in which slide QC finds out-of-focus tissue, folds and pen](img/guide-slide-qc-damaged.gif)

![A demo of the slide QC workflow on a project](img/guide-slide-qc-sort.gif)

![A demo of multiplex slide QC, in which a slide with a fibre on it is sent back](img/guide-mxif-qc-fibre.gif)

![A demo in which a slide of good quality passes slide QC](img/guide-slide-qc-good.gif)

![A demo of dismissing a false-positive pen mark in a PHI review](img/guide-phi-review-clean.gif)

![A demo of a patient name handwritten on the slide, blacked out in the de-identified copy](img/guide-phi-review-writing.gif)

![A demo in which another patient's H&E fails to register](img/guide-alignment-refused.gif)

![A demo in which a distorted section is registered by deforming it](img/guide-alignment-bent.gif)
