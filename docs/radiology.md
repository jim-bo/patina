# Radiology: the slice viewer

Patina opens CT, MRI and PET series and shows them one slice at a time: from
DICOM files on disk (desktop), from a study in a server project's DICOM archive
(desktop and browser, phones included) or straight from the Imaging Data
Commons' public bucket (browser, as patina.bio links to it). This is the first step of the radiology plan: research use
only, not for diagnosis.

## Opening a series

- **File > Open folder (OME-Zarr or DICOM)…** and pick a folder of DICOM files,
  or drop the folder (or one of its files) on the window.
- Patina looks up to four folders deep (patient, study, series) and reads at
  most 20,000 files. If it finds several series, the largest opens and the
  others are in the list at the top left. A single file opens its own series.
- Slices are put in order by their position in the patient, not by file name
  or instance number.
- A series that holds several orientations or image sizes (axial, coronal and
  sagittal reformats, say) shows as one entry for each in the list. Up to three
  images of another orientation or size, usually scouts, are left out; the
  corner of the view says how many.
- A scan with a slice missing, or with slices unevenly spaced, says so over the
  picture for as long as it is open, and names the slices. A slice missing at
  either end leaves no gap, so nothing can say it.
- DICOM whole-slide images (pathology) still open as slides.

The Data catalog lists public CT, MRI and PET scans from the Imaging Data
Commons (filter **Has > Scans**). **Open** on one fetches it and shows it here;
see [the catalog page](reference/catalog.md).

### In the browser and on a phone

A project's page shows the studies in its DICOM archive (stored with STOW-RS
or pulled from IDC, see [the DICOM server](dicom-server.md)) with its slides,
patient by patient; see [Scans and slides together](#scans-and-slides-together).
A study opens at `#/projects/P/studies/STUDY` (add `?series=UID` for
one series). The server sends each slice already decoded, so every transfer
syntax the server reads shows, and the pixels are the same as the desktop's
(the browser check compares them byte for byte).

`#radiology=idc:<CRDC series UUID>&slice=N` opens one public IDC series read
straight from the bucket, first showing slice N (from 0, in patient order). Add
`&window=W,L` to start with a window W wide centred on L. On a view-only site
that lists the series the link goes to `#/projects/P/scans/UUID`, in the
patient's project.

Slices load six at a time, always the not-yet-loaded slice nearest the one on
screen, so after a fast scroll the slice you stop on comes next. The browser
keeps up to 256 MB of decoded slices (about 500 CT slices); past that the ones
farthest from the slice shown are dropped and fetched again when you come back.

### Scans and slides together

In the browser a scan and a slide open in the same viewer, with the same name,
tasks, card, strip of images and zoom buttons around them.

- The project page groups images by patient. A slide's patient is its `Case`; a
  scan's is its DICOM Patient ID. A slide without a case goes with a scan
  whose Patient ID its name starts with. A Patient ID that no slide carries is
  not shown.
- A scan open by itself is titled with its patient, its kind and its own name, such as
  *P-07 CT · Chest*. A Patient ID that no slide of the project has isn't shown.
- The switch beside the name (above the tasks on a phone) goes between the
  patient's kinds of image, **CT | H&E** say. Both stay open, so each comes back at
  the slice, zoom and contrast it was left at. **X** goes to the next kind.
- From one scan to another the switch stays in the examination: from the
  second of two CTs, **PET** opens the PET of that examination. Patina takes two
  scans to be of one examination when their files name the same study or the same
  frame of reference. Where none does, it asks which one you mean or, with only
  one to open, opens it and says so. If the two share a frame of reference, the
  other opens at the level you were at.
- The last button of the switch, or **\\**, shows a scan and a slide side by side (one above
  the other on a phone), at `#/projects/P/slides/S?with=study:UID` or
  `?with=idc:UUID`. Each moves on its own: Patina does not know where on the
  scan the slide was cut. Both are of one patient: an image of another opens on its own.
- Over a scan scrolling moves through slices and dragging sets the window;
  over a slide scrolling zooms. **Scroll** and **Drag** by the zoom buttons
  (**Swipe** on a phone) switch either to what the other does, and a hint says so
  the first time. **×** or **Esc** closes the hint, and no more of them come. The
  browser remembers the choice.
- A scan you come back to has the window, zoom and slice you left it with, until
  you close it or the page. The slice is another where you asked for one, or where
  the scan opens at the level you were at.

Findings (below) can be drawn on both; the other annotation tools, cells and
review are for slides only so far, so their tabs are not there while a scan
is open by itself. The desktop app shows one at a time, and its drawing tools are
grey over a scan. With a slide's tool picked and a scan beside the slide, a
drag on the scan does nothing, and a message says why.

### Findings

A finding is something seen in a patient, kept as one entry with an outline
on each image that shows it: the nodule on the CT and the tumour on the H&E.
When a patient has a scan, **Look** starts with their findings.

- Pick a shape (ellipse, box, freehand or ruler) and press **New finding on
  the CT** or **on the H&E**, then drag over the image. Esc stops. On a scan, an
  outline that encloses next to nothing, such as a freehand line drawn straight
  across, is not kept: a message says so and you can draw again.
- The open finding offers **Outline it on the H&E** (or the CT) until it has
  an outline there. On a scan it opens the one of the same examination, as above,
  and asks before it uses any other, even the only one. If the two share a frame
  of reference and the outline is on the scan you are looking at, the other opens
  at the outline's level.
- Each outline is a button that goes to it: the right slice of the scan, or
  the place on the slide. A click on either outline picks both.
- Where the patient has several scans of one kind, each outline says which it is
  on, or **this scan**. Scans with the same name are numbered, such as
  **CT chest (2nd by date)**, where the 1st is the oldest. Where the dates are
  missing or the same it says **LUNG WINDOWS (2nd with this name)**, and the
  number is only the place in the list. Neither says which CT and PET belong to
  one examination. A size belongs to the scan it was measured on.
- On a CT of the project's archive, **Find it on the CT … days later** marks
  where to look for it on another CT of the patient: see
  [Finding a lesion on the next CT](follow-up.md).
- An annotation already on the slide becomes a finding with **Make it a
  finding**, or joins the open one.
- Deleting a finding asks first, because it can't be undone. Its outlines on
  scans go with it; those on slides stay as annotations.

An outline on a slide is an ordinary annotation, so it exports and is
measured like any other. An outline on a scan is on one slice, and its size
is its **longest diameter** on that slice, taken from the outline. A box shows
its width × height instead: its longest diameter would be the diagonal, longer
than what it was drawn around. Neither is a [RECIST 1.1](https://dctd.cancer.gov/research/ctep-trials/for-sites/recist-guidelines-v11.pdf)
measurement, and neither is the short axis that RECIST uses for a lymph node
(15 mm or more to be measurable), so don't compare them with its limits.
A scan whose files give no pixel size says
so, and outlines on it have no size. A finding says that two outlines are the
same thing, not that the images are registered. Anyone who can annotate in the
project can add findings; a view-only site shows them. The desktop app
shows the findings of a server project's scans and adds to them; a place on a
slide is marked in the browser only.

### From the scan into the slide

When you know where a slide's tissue was taken from, you can put the slide on
the scan and go between them by zooming.

1. On the slice, press **Place the H&E slide on the CT** under **Look**, then
   click the place. The box is as large as the slide's scanned area. Where the
   slide or the scan gives no pixel size, you drag the box yourself.
2. Zoom into the box, with the buttons, a pinch, or Ctrl and the wheel. When it
   fills most of the view the slide opens, fitted.
3. Zoom back out, a good way past fitted, and the scan returns with the box in
   the middle.

The box is kept as a finding, so it can be renamed or deleted like one, and
anyone who can see the project's findings can go through it. **It is placed by
hand**: it says where a person thinks the slide is from, at its true size, but
not which way round the slide lies. The scan and the slide are not registered.
A slide opened in any other way stays open however far you zoom out.

### What an agent draws on a scan

An agent asked to mark something on a scan outlines it with `series.marks`.
In the browser the outlines are listed under **Drawn by an agent**, each with
its colour, size and slice; a click goes to it. The eye hides them and
**Clear all** takes them off. They are not saved: they go when you leave the
scan or reload the page. Where you can add findings, **Keep … as a finding**
saves the one picked. The project's own findings are kept apart from them.
The desktop app draws them but has no list.

### Outlines published with a scan

Many public scans come with outlines someone else made: the tumour, the organs,
the nodules. They are drawn on every slice they cover and listed under
**Published outlines** with where they come from, how they were made and their
licence. A click on a structure goes to the slice that shows most of it, the eye
(a box in the desktop app) hides it, and the slice bar carries a line in its
colour along the slices it is on. A name with no room beside its outline, on
these or on findings, is left to the list.

27,718 of the catalog's scans have outlines, from 45 published sets. They are
read from the Imaging Data Commons each time, so they need a network connection.

- **People drew or corrected** those on 18,566 scans: lung nodules, prostates,
  lymph nodes, livers, kidneys, brain and breast tumours, tumours on CT, MRI and
  PET, and organs at risk in radiotherapy. They show when the scan opens.
- **Only software made** the others, such as whole-body anatomy on CT. Nobody drew
  or corrected them, and one file can outline a hundred structures, so they are
  listed apart, under **Made by software**, and each is read when you turn it on.
  Its lines are dashed and its name ends in "(software)", so that a picture tells
  them from a person's too.

They come with a scan opened from the desktop's Data catalog, where rows say
*outlined* and `outlines:>0` in the dataset's filter finds them, and with a scan
of the Imaging Data Commons opened in the browser, on patina.bio too. The site
leaves out those that may not be used commercially. In a project read
independently the browser doesn't show them.

They are the publisher's work, and so is the label of how they were made. Patina
draws them where the file puts them, changes nothing and measures nothing from
them.

They come in two formats, and look the same here. A DICOM Segmentation is a mask
of pixels, whose edge Patina traces. An RT Structure Set (RTSTRUCT), the format
radiotherapy is planned in, holds the lines themselves. Some files only mark
where something is, with a point (a small ring) or a short line.

`series.outlines` shows a file of either format on the open scan, from a path
(desktop) or an IDC series (`idc:UUID`, or `idc-nc:UUID` for one whose licence
rules out commercial use), so an agent can do it too. Its slices must be the
scan's own: outlines made on another scan, in another orientation, on a scan
that gives no pixel size or doesn't say where its slices are or which way they
face are refused with the reason. So is a map of a probability or a share (a
fractional segmentation), unless each of its pixels is all in or all out.

Two published sets name no scan that was published with them: the brain tumours of
ReMIND and the vertebrae and lesions of Spinal-Multiple-Myeloma-SEG. They go on
the scan of the same study that their publisher names, and only if both share a
frame of reference (`listed: true` in the command). Where such a mask lies on
another grid than the scan's, each pixel of the scan takes what the nearest pixel
of the mask says, so an edge can be a little off.

### Outlines stored with your own scans

Masks and radiotherapy contours that lie with a scan show by themselves, in
either format above, under **Outlines stored with the scan**:

- **in a project**, those in the same study of its DICOM archive, in the browser
  and in the desktop app. They get there as images do: sent by another program,
  such as 3D Slicer, or pulled from the Imaging Data Commons with the study.
- **on disk**, in the desktop app, those in the folder opened, or beside the
  file opened.

Each file is listed by its own title with what it says about how it was made: by
hand, by software (and which), or both. What a file says was made by software
alone starts hidden, because such masks often outline every organ and bury the
scan. The eye (a box in the desktop app) beside a title shows or hides all of
it, and a file with more than eight structures lists them when asked. Going to a
structure drawn on another series of the study opens that series. Where a file
has several structures of one name, each is listed and measured with who made it,
such as **(by hand)**, or with its number in the file's order, such as **(2)**.

At most 100 files show; the list says how many more there are, and how many are
of scans that aren't open.

### Outlines a model draws here

On a CT, **Outline anatomy…** has a model outline organs, bones, muscles and
vessels, and lists their volumes: see [Outlining anatomy on CT](anatomy.md).

## Moving around

The controls follow the OHIF viewer that the Imaging Data Commons uses.

| Do this | To |
|---|---|
| Mouse wheel, or ↑ ↓ Page Up Page Down | Move through slices |
| Home, End | First or last slice |
| Drag with the left button | Window/level: right and left for width, up and down for level |
| Drag with the right button, or pinch | Zoom |
| Drag with the middle button, or Shift and left drag | Pan |
| Double-click, or **Fit** | Fit the image to the view |
| The bar on the right | Jump to a slice |
| Touch: one finger up or down | Move through slices |
| Touch: **Swipe** set to **Window** (**W/L** on the desktop), then one finger | Window/level |
| Touch: two fingers | Pinch to zoom, move to pan |

Over a network the slices next to the one shown come first, then every
eighth, then the rest. Until a slice arrives the nearest loaded one is
shown, with a note saying which ("Loading slice 60, showing 57").

The files of a public IDC series are in no order, so the start of each has to be
read before you can move through the slices, which takes seconds for a few
hundred. In a series of more than 48 images, 15 of them are read first and the
one nearest the middle is shown at once, with the note "One slice from near the
middle, loading the rest". A link to one slice (`&slice=N`) waits for that slice.

**Window** presets for CT are the OHIF ones: Soft tissue (W 400, L 40), Lung
(1500, −600), Liver (150, 90), Bone (2500, 480) and Brain (80, 40). **Default**
is the window stored in the file and **Auto** spans the 1st to 99th percentile
of the whole series, taken from nine slices spread over it, so a series looks the
same whichever slice it opens on. While those slices load, Auto comes from the
slice shown. **Invert** turns the greys
round. **Overlay text** hides or shows the corner text.

The corners show the modality, series description and body part; the slice
number, its position in mm, the slice thickness and the image size; the
window and zoom; and, under the pointer, the value in Hounsfield units (CT) or
in the unit the files give (PET). On PET a corner also says what that unit is, or
that none is stated.
The text has a dark plate behind it, so it reads over a white picture too, and
messages keep off the slice's corner.
Patient names, IDs and dates are never drawn over the image.

## For agents and scripts

Every control is a command, so the same view can be driven over MCP or with
`--automation` scripts: `series.open`, `series.state`, `series.slice`,
`series.window`, `series.invert`, `series.zoom`, `series.choose`,
`series.probe` (the value at a pixel, with its unit), `series.overlay`,
`series.marks` (outline things) and `series.agent-marks` (read, hide or
remove those an agent made),
`series.show` (beside, over or behind the open slide, in the browser),
`series.gestures` (what scrolling, dragging and swiping do),
`series.touch-window`, `series.rendered` (a hash of the slice as shown, to
compare builds) and `series.close`. `series.open` takes `path` (files on
disk), `project` and `study` (a server's archive) or `source: "idc:<uuid>"`,
and `slice` to start on. In the browser, `window.patina.page().series` holds
the slice, the loading progress and the window. See
[the command reference](commands.md).

```text
open /data/ct/chest
wait
run series.window {"preset": "Lung"}
run series.slice {"location_mm": -40}
screenshot chest-lung.png
```

A scan whose files don't say where its slices are is shown in the order of its
image numbers. It then has no `location_mm`, and `series.slice` takes `index` or
`delta` only.

## What does not work yet

- Colour images (ultrasound, screenshots) and multi-frame (enhanced) objects:
  only the first frame of a multi-frame file shows.
- No SUV. PET values are shown in the files' own unit, most often Bq/mL. Those
  depend on the dose, the patient's weight and the time since injection, so don't
  compare them between scans or patients.
- No MPR or SR yet; those are later steps of the plan. Your own outlines and
  ruler lines are kept as findings in a server project only, and not exported.
- On the desktop, a server project's scans open from its **Scans** tab, and a
  series from IDC from **series.open** only (no menu item yet).

## Checks and speed

- `node e2e/radiology/series.mjs` opens a real IDC CT study (6 series, 583
  images) on a fresh server at laptop and phone sizes, works every control,
  swipes, pinches and compares three rendered slices with the desktop app's.
- `node e2e/radiology/together.mjs SNAPSHOT` works the project page, the
  switch, side by side and the scroll and drag choices on a copy of the
  view-only site, at both sizes.
- `node e2e/radiology/stored-outlines.mjs` pulls a real CT study with 12 masks
  and a set of contours into a project, and shows, hides and goes to them, at
  both sizes.
- `node e2e/radiology/made-up-scans.mjs` goes between a made-up CT and PET and
  checks that each comes back as it was left, that structures of one name are
  told apart, that messages keep off the corner text, and what can't be drawn,
  at both sizes. It fetches nothing and takes a minute, so the full checks run it.
- `node e2e/radiology/anatomy.mjs` outlines the anatomy on the guided demo's
  CT with the real model on a server, stops and starts it, reads the volumes
  and removes the outlines, at both sizes. The server downloads the model
  (205 MB), unless `ANATOMY_MODEL` is the file.
- `node e2e/radiology/agent-marks.mjs SNAPSHOT` draws on a scan as an agent
  does and lists, hides and clears the outlines, at both sizes.
- `node e2e/radiology/findings.mjs` draws, picks, renames and deletes findings and their outlines
  on a real CT and a slide of the same patient, at both sizes.
- `node e2e/radiology/scan-display.mjs` opens public PET, with and without
  attenuation correction, at several slices and checks its window, unit and
  picture, and measures on one of two CT series with the same name, at both sizes.
- `node e2e/radiology/same-exam.mjs` goes between the CTs and PETs of a patient with
  two examinations, and outlines a finding on the PET of its own, at both sizes.
- `node e2e/radiology/published-outlines.mjs` opens a public kidney CT and checks that
  what radiologists outlined shows, and what only software made waits to be turned
  on, at both sizes.
- `node e2e/radiology/one-patient.mjs` picks scans and slides of two patients in
  side by side and opens a link that names both, at both sizes.
- `node e2e/radiology/finding-tools.mjs` changes the shape while drawing, on a scan and on a slide,
  and checks that a message about one scan names it over another.
- `node e2e/radiology/zoom-in.mjs` puts a slide's box on a real CT, and zooms
  into the slide and back out with the buttons, the wheel and a pinch.
- `node e2e/radiology/series-perf.mjs [--phone] [--mbps 50]` times opening,
  fast scrolling to the end and back before slices load, flicking back and
  forth, zoom, pan, window drags, presets and the corner text on a throttled
  link. Frame times there come from a software GPU and are an upper bound;
  check smoothness on real hardware.
