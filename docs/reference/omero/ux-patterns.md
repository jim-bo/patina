# OMERO: UX patterns to borrow

OMERO.web and OMERO.iviewer solve some of the same UI problems as QuPath in
a different way, and a few of their answers are better. This page records
the control-level details worth copying. Read it alongside
[../qupath/ux-patterns.md](../qupath/ux-patterns.md); where the two differ,
it suggests which to follow.

All images on this page are linked from the public OME guide repositories
(© OME, BSD licence), not copied.

## Channel controls in OMERO.iviewer

![iviewer Settings tab: Save, Save to All, Undo, Redo, Copy, Paste; Grayscale, Histogram, Interpolate checkboxes; a histogram; one row per channel with a coloured name button, min field, gradient slider and max field](https://raw.githubusercontent.com/ome/omero-guide-iviewer/master/docs/images/Iviewer0b.png)

*Settings tab with the histogram on. Source: [OMERO guide, View images in OMERO.iviewer](https://omero-guides.readthedocs.io/en/latest/iviewer/docs/iviewer_viewing.html).*

The Settings tab in the right-hand panel, top to bottom:

1. **Action buttons:** Save, Save to All (apply to every image in the
   dataset), Undo, Redo, Copy, Paste (rendering settings between images).
2. **Checkboxes:** Grayscale, Histogram, Interpolate.
3. **Histogram** (when ticked) of the most recently adjusted channel.
4. **One row per channel**, all visible at once:
   - a **coloured button** showing the channel name in the channel colour.
     Clicking it toggles the channel on or off (the button greys out when
     off). This is the channel toggle; there is no separate checkbox.
   - a small **caret** next to it opens the colour menu (below);
   - a **min number field**, a **slider with two handles** whose track is a
     gradient from black to the channel colour, and a **max number field**.
     Typing a number or dragging either handle updates the image live.
5. **Range buttons:** Min/Max (fit each channel's range to its data
   min/max), Full Range (whole pixel-type range), Imported (the settings
   from import).
6. **User settings:** small thumbnails of the same image as rendered with
   each user's saved settings; click one to apply it.

![Channel colour menu: Invert checkbox, list of named colours and lookup tables, colour picker, Advanced Settings](https://raw.githubusercontent.com/ome/omero-guide-iviewer/master/docs/images/Iviewer1c.png)

*Channel colour and LUT menu. Source: [OMERO guide, View images in OMERO.iviewer](https://omero-guides.readthedocs.io/en/latest/iviewer/docs/iviewer_viewing.html).*

The **channel menu** (caret) holds an Invert checkbox, a list of named
colours (red, green, blue, white, yellow, magenta, cyan) followed by lookup
tables shown as gradient swatches (all ImageJ LUTs), a colour picker, and
"Advanced Settings…".

### Compared with QuPath

| Aspect | QuPath | OMERO.iviewer | Suggestion for Patina |
| --- | --- | --- | --- |
| Channel toggle | Checkbox column in a table; keyboard toggles; 1–9 keys | Click the coloured name button | Both: a compact row of coloured name buttons for ≤ 8 channels (iviewer style), the full table with filter for many channels (QuPath style), sharing one state |
| Range editing | Sliders for the selected channel only, values double-click to edit | Min field, two-handle slider, max field for every channel at once | iviewer style for ≤ 8 channels (no need to select first); QuPath style when the list is long |
| Slider look | Plain slider | Track is a gradient in the channel colour | iviewer style: the gradient tells you which channel you're editing |
| Presets | Auto (0.1% saturation) and Reset | Min/Max, Full Range, Imported | Offer Auto (percentile), Min/Max, Full range and Reset |
| Colour | Colour picker | Named colours, LUT gradients, invert, picker | iviewer style menu; LUTs matter for single-channel heat maps |
| Saving | Named display settings in the project; "apply to similar images" | Save per user; Save to All; Copy/Paste; other users' thumbnails | Named presets (QuPath) plus copy/paste between slides (iviewer); other users' settings in P5 |

## Viewer chrome in OMERO.iviewer

- **Zoom controls** at the top left (+, −, 1:1 and the zoom percentage); mouse-wheel zoom;
  Shift+drag rotates.
- **Z slider** vertical along the left edge; **T slider** along the bottom,
  each with play buttons; a stack icon under the z-slider starts a
  projection, turning the z-slider into a range with two knobs.
- **Pixel readout:** a crosshair toggle; hovering then shows X/Y and a small
  table of channel name → intensity for every channel at the cursor.

![Hover readout showing X and Y and a Channel / Intensity table for four channels](https://raw.githubusercontent.com/ome/omero-guide-iviewer/master/docs/images/Iviewer4.png)

*Per-channel intensity readout. Source: [OMERO guide, Work with ROIs in OMERO.iviewer](https://omero-guides.readthedocs.io/en/latest/iviewer/docs/iviewer_rois.html).*

**Patina:** the per-channel intensity table at the cursor is a better
multiplex readout than QuPath's single status line; copy it for phase M,
shown in the status bar or as a hover card.

## Selective sync between viewers

![Sync bar with a lock icon and group number, and checkboxes for Z/T, View and Channels](https://raw.githubusercontent.com/ome/omero-guide-iviewer/master/docs/images/Iviewer14.png)

*Sync group controls. Source: [OMERO guide, View images in OMERO.iviewer](https://omero-guides.readthedocs.io/en/latest/iviewer/docs/iviewer_viewing.html).*

Each viewer window has a small bar: a lock icon with a sync-group number,
and checkboxes for what to sync: **Z/T**, **View** (pan, zoom, rotation)
and **Channels**. **Patina:** copy this instead of QuPath's single
"Synchronize viewers" toggle when the multi-viewer lands (Later).

## ROI drawing and review

![ROI tab: Save, Undo, Redo, Show comments; fill colour, stroke colour, width, arrow; comment field; Z and T fields with locks; tool buttons; shape table](https://raw.githubusercontent.com/ome/omero-guide-iviewer/master/docs/images/Iviewer7.png)

*ROIs tab with drawing tools and shape table. Source: [OMERO guide, Work with ROIs in OMERO.iviewer](https://omero-guides.readthedocs.io/en/latest/iviewer/docs/iviewer_rois.html).*

- Style controls sit above the tool row and apply to the selected shapes or
  the next one drawn: fill colour, stroke colour, stroke width, arrowhead
  toggle, and a **Comment** field.
- **Z and T fields with lock icons**: locked means the shape lives on that
  plane only; unlocked means all planes.
- Shape table with a **Show** checkbox per row and a header checkbox for all,
  sortable Z and T columns.
- Clicking a shape opens a **popup card** at the shape with an editable
  comment, the shape's points and its area in µm²; popups can be turned off
  for the image.

![ROI popup over a cell outline with a comment field and the area in square microns](https://raw.githubusercontent.com/ome/omero-guide-iviewer/master/docs/images/Iviewer11.png)

*ROI popup. Source: [OMERO guide, Work with ROIs in OMERO.iviewer](https://omero-guides.readthedocs.io/en/latest/iviewer/docs/iviewer_rois.html).*

**Patina:** the popup card (comment + key measurements next to the object)
is a good review UX for pathologists and complements QuPath's measurement
table; consider it for P2/P4 as an option. Keep QuPath's class-centric
annotation list as the primary panel.

## Data manager layout (OMERO.web)

![OMERO.web: tree left, thumbnail grid centre, metadata accordion right](https://raw.githubusercontent.com/ome/omero-documentation/develop/omero/images/omero_web.png)

*Three-pane layout. Source: [OMERO docs, Clients overview](https://omero.readthedocs.io/en/stable/users/clients-overview.html).*

- **Left:** tree (Explore, Tags, Public tabs) with a group/user switcher in
  the header.
- **Centre:** thumbnails with a size slider and a filter bar (name, tag,
  rating, key-value), or a table view; multi-select with Shift/Ctrl.
- **Right:** a tabbed panel (General, Acquisition, Preview) where General is
  an **accordion** of collapsible sections: Image details, Tags, Key-Value
  Pairs, Tables, Attachments, Comments, Ratings, Others, each with a count
  and a "+" to add. Works on a multi-selection to annotate in bulk.
- Drag-and-drop images between datasets in the tree.

**Patina:** for P3, the project view can follow this three-pane layout
(tree with datasets, slide thumbnails, slide details accordion with
metadata, tags and summary results). Bulk tagging and key-value editing of a
multi-selection is a must for cohorts.

## Things not to copy

- iviewer's explicit **Save** for ROIs and rendering settings is a
  server/web constraint; unsaved changes are easy to lose. Patina should
  autosave locally and show a sync state.
- OMERO.web has two viewers (the old Preview/"web viewer" and iviewer) with
  different controls; Patina should have one viewer everywhere.
- OMERO's group switcher changes the whole context; users often cannot find
  data because they are in the wrong group. Patina's server UI should show
  data from all of a user's groups at once, labelled by group.
