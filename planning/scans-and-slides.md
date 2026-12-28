# Scans and slides together

**Goal:** you can move between a patient's CT and slide as one case, with no
sense of switching programs.

**Status, 2026-12-26:** all three steps are done, in the browser.
Tasks: [milestone](https://github.com/jim-bo/patina/milestone/5).
How it works today: [the slice viewer](../docs/radiology.md).
The designs behind it: [radiology](designs/radiology.md) and
[outlines on scans](designs/scan-outlines.md).

## Steps

| Step | Status | Work |
| --- | --- | --- |
| 1. Projects by patient, and CT and slide side by side | Done, browser only | [#247](https://github.com/jim-bo/patina/pull/247) |
| 2. Findings that belong to the patient, with a mark on each image | Done, browser only | [#263](https://github.com/jim-bo/patina/pull/263) |
| 3. Zoom from the CT into the slide, and back out | Done, browser only | [#297](https://github.com/jim-bo/patina/issues/297) |

## Rules

- **Never suggest that the scan and the slide are aligned.** The slide's box on
  the scan is placed by hand.
- Each image keeps its natural controls: scrolling moves through a scan's
  slices and zooms a slide. A switch lets people change that.
- Test every step at laptop and phone sizes.

## Not agreed

- Shared findings in the desktop app.
- Views in other planes, and reading structured reports. Published outlines
  already show on their scans.
