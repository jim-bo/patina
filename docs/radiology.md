# Radiology: the slice viewer

Patina opens CT, MR and PET series and shows them one slice at a time: from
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
- DICOM whole-slide images (pathology) still open as slides.

The Data catalog lists public CT, MRI and PET scans from the Imaging Data
Commons (filter **Has > Scans**). **Open** on one fetches it and shows it here;
see [the catalog page](reference/catalog.md).

### In the browser and on a phone

A project's page lists the radiology studies in its DICOM archive (stored with
STOW-RS or pulled from IDC, see [the DICOM server](dicom-server.md)) above its
slides. A study opens at `#/projects/P/studies/STUDY` (add `?series=UID` for
one series). The server sends each slice already decoded, so every transfer
syntax the server reads shows, and the pixels are the same as the desktop's
(the browser check compares them byte for byte).

`#radiology=idc:<CRDC series UUID>&slice=N` opens one public IDC series read
straight from the bucket, first showing slice N (from 0, in patient order).

Slices load six at a time, always the not-yet-loaded slice nearest the one on
screen, so after a fast scroll the slice you stop on comes next. The browser
keeps up to 256 MB of decoded slices (about 500 CT slices); past that the ones
farthest from the slice shown are dropped and fetched again when you come back.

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
| Touch: **W/L** on, then one finger | Window/level |
| Touch: two fingers | Pinch to zoom, move to pan |

Over a network the slices next to the one shown come first, then every
eighth, then the rest. Until a slice arrives the nearest loaded one is
shown, with a note saying which ("Loading slice 60, showing 57").

Over a network the slices next to the one shown come first, then every
eighth, then the rest. Until a slice arrives the nearest loaded one is
shown, with a note saying which ("Loading slice 60, showing 57").

**Window** presets for CT are the OHIF ones: Soft tissue (W 400, L 40), Lung
(1500, −600), Liver (150, 90), Bone (2500, 480) and Brain (80, 40). **Default**
is the window stored in the file and **Auto** spans the 1st to 99th percentile
of the slice. **Invert** shows black on white. **Overlay** hides or shows the
corner text.

The corners show the modality, series description and body part; the slice
number, its position in mm, the slice thickness and the image size; the
window and zoom; and, under the pointer, the value in Hounsfield units (CT).
Patient names, IDs and dates are never read.

## For agents and scripts

Every control is a command, so the same view can be driven over MCP or with
`--automation` scripts: `series.open`, `series.state`, `series.slice`,
`series.window`, `series.invert`, `series.zoom`, `series.choose`,
`series.probe` (the value at a pixel), `series.overlay`,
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

## What does not work yet

- Colour images (ultrasound, screenshots) and multi-frame (enhanced) objects:
  only the first frame of a multi-frame file shows.
- No MPR, measurements, SEG or SR yet; those are later steps of the plan.
- On the desktop, a series from a server's archive or IDC opens from
  **series.open** only (no menu item yet).

## Checks and speed

- `node e2e/radiology/series.mjs` opens a real IDC CT study (6 series, 583
  images) on a fresh server at laptop and phone sizes, works every control,
  swipes, pinches and compares three rendered slices with the desktop app's.
- `node e2e/radiology/series-perf.mjs [--phone] [--mbps 50]` times opening,
  fast scrolling to the end and back before slices load, flicking back and
  forth, zoom, pan, window drags, presets and the corner text on a throttled
  link. Frame times there come from a software GPU and are an upper bound;
  check smoothness on real hardware.
