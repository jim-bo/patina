# Radiology: the slice viewer

Patina opens CT, MR and PET series from DICOM files on disk and shows them one
slice at a time. This is the first step of the radiology plan: research use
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

**Window** presets for CT are the OHIF ones: Soft tissue (W 400, L 40), Lung
(1500, −600), Liver (150, 90), Bone (2500, 480) and Brain (80, 40). **Default**
is the window stored in the file and **Auto** spans the 1st to 99th percentile
of the slice. **Invert** shows black on white.

The corners show the modality, series description and body part; the slice
number, its position in mm, the slice thickness and the image size; the
window and zoom; and, under the pointer, the value in Hounsfield units (CT).
Patient names, IDs and dates are never read.

## For agents and scripts

Every control is a command, so the same view can be driven over MCP or with
`--automation` scripts: `series.open`, `series.state`, `series.slice`,
`series.window`, `series.invert`, `series.zoom`, `series.choose`,
`series.probe` (the value at a pixel) and `series.close`. See
[the command reference](commands.md).

```text
open /data/ct/chest
wait
run series.window {"preset": "Lung"}
run series.slice {"location_mm": -40}
screenshot chest-lung.png
```

## What does not work yet

- JPEG-LS and JPEG 2000 compressed series need the `c-codecs` feature of
  `patina-radiology` (off for now; see `spikes/r0-dicom-toolkits`).
- 12-bit lossy JPEG (some older scanners and NLST) does not decode.
- Colour images (ultrasound, screenshots) and multi-frame (enhanced) objects:
  only the first frame of a multi-frame file shows.
- No MPR, measurements, SEG or SR yet; those are later steps of the plan.
- The browser build has no slice viewer.
