# Radiology and the DICOM archive

**Largely built; some parts later.** Designed 2026-12-19, extended to
2026-12-22.
How it works today: [the slice viewer](../../docs/radiology.md) and
[the DICOM server](../../docs/dicom-server.md).
Where it went from there: [Scans and slides together](../scans-and-slides.md),
[outlines on scans](scan-outlines.md) and
[anatomy on scans](../scan-segmentation.md).

## Decided

- **For research, not for reading live cases.** Patina is not a hospital's main
  image archive. Studies come from public sources or files; pulling them from a
  hospital's PACS can come later.
- **CT first**, then MRI, PET/CT and the rest.
- **A simple stack of slices first**, before other planes and 3D.
- **Our own viewer, on every platform.** Embedding OHIF in the browser would
  have split the app in two, and agents would lose the shared commands. OHIF and
  3D Slicer are what we test against.
- **The server stores DICOM itself.** Orthanc can take its place, for a site
  that already runs it, and is the reference: tests send both the same requests
  and compare the answers.
- **Slides stay in their own formats.** Turning them into DICOM is not required.
- **Outlines keep DICOM's coordinates.** NIfTI fixes no patient coordinate
  system, so it is for exchange only.
- **The aim is one case with its scan and its slide**, which no open tool was
  found to do.

## Why DICOM-rs

Two Rust libraries were tried on four public CT series, checked against pydicom
value by value ([#170](https://github.com/jim-bo/patina/pull/170)). DICOM-rs
never gave a wrong pixel: what it could not read, it refused. dicom-toolkit-rs
returned signed JPEG 2000 off by 32,768 without a warning, the worst kind of
failure for CT. The C decoders used at first were
[replaced by Rust ones](https://github.com/jim-bo/patina/pull/218) later.

## Left, not scheduled

- Pulling studies from a PACS.
- Views in other planes, maximum intensity projection, and PET over CT.
- Reading and writing structured reports, and exporting the outlines people
  draw.

The [simulated clinician review](clinician-review.md) asked for several of
these. None has been agreed.
