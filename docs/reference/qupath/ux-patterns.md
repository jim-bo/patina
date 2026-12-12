# QuPath: UX patterns to borrow

The other QuPath pages say *what* QuPath does. This page records *how* it
looks and behaves at the level of buttons, keys and layouts, so Patina can
copy decisions that a mature tool has already tested on many users instead
of reinventing them. Where Patina should differ, the page says why.

Behaviour below comes from the QuPath docs and from reading the QuPath
v0.7 source for the dialogs (`BrightnessContrastCommand`,
`BrightnessContrastChannelPane`, `BrightnessContrastSliderPane`,
`ImageDisplay`, and the GUI strings file). No QuPath code is copied: QuPath
is GPL-3.0, so describe behaviour, never port code.

## Main window layout

![QuPath main window: toolbar on top, analysis pane on the left with Project, Image, Annotations, Hierarchy and Workflow tabs, viewer on the right](../images/qupath/steps_annotation_panel.jpg)

*Main window with the Annotations tab open. Source: [QuPath docs, First steps](https://qupath.readthedocs.io/en/stable/docs/starting/first_steps.html), CC BY 4.0.*

- One window: menu bar, one toolbar row, a collapsible **analysis pane** on
  the left, viewer(s) filling the rest. Most other tools open as small
  non-modal windows that float over the viewer (Brightness & contrast,
  classifier dialogs, measurement tables).
- The analysis pane has five tabs: **Project** (image list with
  thumbnails), **Image** (properties of the open image), **Annotations**
  (object list + class list), **Hierarchy** (tree), **Workflow** (command
  history).
- Under the lists in each tab, a two-column **Key / Value** table shows the
  selected object's properties and measurements, with a second tab for the
  object's **Description**. Selecting anything anywhere updates it.
- The first toolbar button (ruler icon) hides or shows the whole analysis
  pane, giving the viewer the full window.

**Patina:** copy this layout. egui side panels and floating `Window`s map to
it directly. Floating, non-modal tool windows are a key reason QuPath feels
fast to work in: you adjust and watch the viewer at the same time.

## Toolbar

![QuPath toolbar from left: analysis pane, move, rectangle, ellipse, line, polygon, polyline, brush, wand, points, selection mode, brightness/contrast, zoom readout, zoom to fit, overlay toggles, opacity slider, tables, script editor, viewer options, help, log, preferences, extensions](../images/qupath/toolbar.png)

*Toolbar. Source: [QuPath docs, Annotating images](https://qupath.readthedocs.io/en/stable/docs/starting/annotating.html), CC BY 4.0.*

Left to right, in groups separated by thin dividers:

1. Analysis pane toggle.
2. Tools (one is active, like radio buttons): Move, Rectangle, Ellipse,
   Line (small triangle: right-click for arrowhead variants), Polygon,
   Polyline, Brush, Wand, Points.
3. Selection mode toggle (an "S" in a dashed circle): turns the drawing tools
   into lasso-style selectors.
4. Brightness & contrast button, then the current zoom as text (for example
   `1.19x`; double-click it to type a magnification), then Zoom to fit.
5. Overlay toggles: show annotations, fill annotations, show names, TMA grid,
   show detections, fill detections, object connections, pixel
   classification ("C"), and a slider for **overlay opacity**.
6. Measurement tables (dropdown), script editor.
7. Viewer display options (dropdown: overview, scale bar, cursor location,
   grid), help (with a dot badge when there are notices), log, preferences,
   extensions (dropdown).

Icons are monochrome; drawing tools are red, object-display toggles green,
the rest grey. Toggled-on buttons look pressed.

![Line tool options: line, arrow at start, arrow at end, double arrow](../images/qupath/annotating_line_options.png)

*Right-click options on the Line tool. Source: [QuPath docs, Annotating images](https://qupath.readthedocs.io/en/stable/docs/starting/annotating.html), CC BY 4.0.*

**Patina:** keep the order and grouping; it follows the workflow (navigate,
draw, adjust display, toggle overlays, analyse). Put tool variants behind
right-click or a small dropdown triangle as QuPath does, so the toolbar
stays one row. Keep the global overlay opacity slider on the toolbar: users
change it constantly.

## Brightness & contrast window (channel toggles and display range)

![Brightness & contrast window over a 7-colour multiplex image: channel list with colour swatches and Selected checkboxes, Show grayscale and Keep settings, Min/Max display sliders, Auto and Reset buttons, histogram](../images/qupath/multichannel_contrast.jpg)

*Brightness & contrast on an 8-channel image (older layout). Source: [QuPath docs, Images](https://qupath.readthedocs.io/en/stable/docs/concepts/images.html), CC BY 4.0.*

This window is the one to copy most carefully. In v0.7 it is a single
non-modal window titled "Brightness & contrast", top to bottom:

1. **Channel table.** Columns: a colour swatch and channel name, then a
   **Show** checkbox. The header of the Show column holds a tri-state
   "show/hide all" checkbox. A **filter box** under the table narrows the
   list by name (optionally by regular expression, case-insensitive by
   default), which matters at 40+ channels.
2. **Options row:** Show grayscale, Invert background, Log histogram, and
   "Apply to similar images" (keep these settings when opening images with
   the same channels).
3. **Sliders:** Channel min, Channel max, and Viewer gamma, each with the
   value shown at the right.
4. **Auto** and **Reset** buttons.
5. **Histogram** of the selected channel with min, max, mean and std. dev.
   and two vertical lines for the display range.
6. **Settings** row: a dropdown of display settings saved in the project
   that fit this image, with Save (by name) and apply.
7. **Warning labels** appear when gamma ≠ 1 ("shift+click to reset") or the
   background is inverted, with tooltips explaining the scientific risk.

### Channel toggles: exact behaviour

| Action | Result |
| --- | --- |
| Click a row | Selects it (the sliders and histogram now edit this channel). Clicking in the row but outside the checkbox also toggles visibility. |
| Shift+click a row | Adds to the selection. |
| Click the Show checkbox | Toggles visibility of that channel only. |
| Space or T | Toggles visibility of all selected rows. |
| Enter or S | Shows all selected rows. |
| Backspace or H | Hides all selected rows. |
| Right-click | Menu: Show channels, Hide channels, Toggle channels (for the selected rows). |
| Number keys 1–9 | Select and toggle channel 1–9. |
| Double-click a row | Dialog to rename the channel and pick its colour. |
| Click the colour swatch | Colour picker. |
| Ctrl/Cmd+C | Copies the selected channel names, one per line. |
| Ctrl/Cmd+V | Pastes names, one per line, onto the selected rows; refused if the line count differs or names are not unique; asks for confirmation. |
| Show/hide-all checkbox | Shows or hides every channel currently listed (respects the filter). |

**Additive versus exclusive channels.** Fluorescence channels are
*additive*: any number can be on at once and their colours add. Derived
brightfield channels (hematoxylin, eosin, DAB, optical density sum) and any
channel in "Show grayscale" mode are *exclusive*: turning one on turns the
others off, like radio buttons. Turning off the last channel of a
brightfield image falls back to the original RGB. This one rule lets the
same table serve H&E and 40-channel CyCIF.

### Display range: exact behaviour

- Min and max are per channel, in the image's own units (0–255 for 8-bit,
  real values for 16/32-bit). Slider step adapts: whole numbers for 8-bit and
  wide ranges, finer steps for small float ranges.
- Double-click the number next to a slider to type a value; typed values may
  go beyond the slider's range.
- The histogram's two vertical lines are the same min and max and can be
  dragged.
- **Auto** sets min and max so that a small fraction of pixels saturate at
  each end. The default is 0.1%, set in Preferences ("Auto
  Brightness/Contrast saturation %"). It applies to every selected channel.
- **Reset** returns the selected channels to their full range.
- Histograms are built from one low-resolution pyramid level (the largest
  level under about one megapixel), at the middle z-slice and time point, so
  Auto is instant even on huge slides.
- **Viewer gamma** (0.01–5) applies to all channels and all viewers;
  Shift+click resets it to 1. It is deliberately global and flagged, because
  non-linear display changes should be disclosed in figures.
- Settings changes never alter pixel values used for measurement.

**Patina:** copy all of the above as the P1 channel panel spec, including
the key bindings and the additive/exclusive rule. Two improvements to
consider: (1) per-channel gamma as an advanced option for multiplex, while
keeping the global gamma warning; (2) a compact "chip" strip of channel
toggles along the top of the viewer for the 3–8 channel case, mapped to the
same state as the table. Both QuPath and OMERO.iviewer (see
[../omero/ux-patterns.md](../omero/ux-patterns.md)) show the numbers next to
the sliders; keep that.

## Annotations tab

- Left list: the image's annotations, each with a coloured icon by class and
  its name or type. Selecting one centres the viewer on it.
- Right list: the **class list**, each with a colour square, a count in
  brackets once objects exist (`Tumor (1)`), and an eye-style toggle per
  class ("Class showing - click to toggle visibility"). A dropdown above it
  sets whether classes are shown or hidden by default, and a text filter sits
  below.
- Buttons: under the annotation list **Select all** and **Delete**; under
  the class list **Set selected** (give the selected objects this class) and
  **Auto set** (new annotations get the selected class automatically).
- Right-click the class list: add, remove, rename, set colour, populate
  from image channels, reset to defaults, show or hide a class.

**Patina:** copy for P2. "Auto set" is easy to miss but saves annotators
thousands of clicks; keep it and make its state visible.

## Image tab

![Image tab listing name, URI, pixel type, magnification, width, height, dimensions, pixel size, server type, pyramid levels, image type and stain vectors](../images/qupath/steps_image_tab.jpg)

*Image tab. Source: [QuPath docs, First steps](https://qupath.readthedocs.io/en/stable/docs/starting/first_steps.html), CC BY 4.0.*

A two-column property table: name, URI, pixel type, magnification, width,
height (pixels and µm), dimensions (CZT), pixel width/height, uncompressed
size, server type, pyramid levels, metadata changed (yes/no), image type,
stain vectors (coloured text), background. Double-click a row to edit it
(pixel size, image type, stains). "Metadata changed: Yes" can be
double-clicked to reset. Below it, the list of **associated images** (label,
macro, thumbnail) opens each one.

**Patina:** copy for P1 (read-only) and P3 (editable).

## Annotation display

![Annotations drawn with each tool, labelled with names in coloured boxes, with the selected rectangle showing square handles](../images/qupath/annotating_names.jpg)

*Names shown on annotations; selected rectangle shows handles. Source: [QuPath docs, Annotating images](https://qupath.readthedocs.io/en/stable/docs/starting/annotating.html), CC BY 4.0.*

- Outlines in the class colour, constant screen width regardless of zoom.
- Selected objects are drawn in a highlight colour (yellow by default) with
  small square handles on vertices or the bounding box.
- Names appear in a box filled with the class colour, centred on the object
  (toggle with N).
- Fill uses the class colour at low opacity; filling is per type (Shift+F
  annotations, F detections).
- Locked annotations cannot be moved or edited until unlocked (right-click
  or Objects menu).

**Patina:** copy for P2. Constant-width strokes and label boxes are cheap in
egui and make screenshots look like QuPath's, which helps users trust them.

## Analysis dialogs

QuPath's analysis dialogs share one pattern: a vertical form of grouped,
labelled parameters with units, hover tooltips on every label, and a single
**Run** button at the bottom. Users read them top to bottom.

![Positive cell detection dialog with grouped parameters: setup, nucleus, intensity, cell, general, intensity threshold](../images/qupath/ki67_detecting_positive_dialog.jpg)

*Positive cell detection dialog. Source: [QuPath docs, Cell detection](https://qupath.readthedocs.io/en/stable/docs/tutorials/cell_detection.html), CC BY 4.0.*

- Cell detection groups: **Setup** (detection image, requested pixel size
  in µm), **Nucleus** (background radius, opening by reconstruction, median
  filter radius, sigma, min/max area in µm²), **Intensity** (threshold, max
  background intensity, split by shape, exclude DAB), **Cell** (cell
  expansion in µm, include nucleus), **General** (smooth boundaries, make
  measurements), **Intensity threshold** (score compartment, thresholds 1+,
  2+, 3+, single threshold).
- Parameters persist between runs. Running with no annotation selected runs
  on all annotations.

![Pixel classifier dialog with classifier, resolution, features, output and region dropdowns, Load training and Advanced options buttons, Live prediction toggle, a pie chart of training classes, and Measure, Create objects and Classify buttons](../images/qupath/pixel_dialog.jpg)

*Pixel classifier dialog. Source: [QuPath docs, Pixel classification](https://qupath.readthedocs.io/en/stable/docs/tutorials/pixel_classification.html), CC BY 4.0.*

![Simple threshold dialog: resolution, channel, prefilter, smoothing sigma, threshold, above and below threshold classes, region, classifier name, and Measure, Create objects, Classify buttons](../images/qupath/threshold_dialog.png)

*Thresholder dialog. Source: [QuPath docs, Detecting tissue](https://qupath.readthedocs.io/en/stable/docs/tutorials/thresholding.html), CC BY 4.0.*

Classifier dialogs (pixel, thresholder, object) share a second pattern:

- Dropdowns on top, each with **Edit** (options) and **Show** (preview the
  features as images) buttons beside it.
- A **Live prediction** (or Live update) toggle that recolours the viewer as
  you change settings or draw more training.
- A **pie chart** of training samples per class, so imbalance is obvious.
- A **Classifier name** field and **Save** button; saving is required before
  the result can be reused or scripted.
- Action buttons at the bottom, disabled until saved: **Measure**, **Create
  objects**, **Classify**, plus a "⋮" menu.
- The **Resolution** dropdown shows both a word and a number ("High (0.91
  µm/px)", "Extremely low (31.94 µm/px)").

![Train object classifier dialog with live update while red and green cells update in the viewer](../images/qupath/ki67_auto_training_updated.jpg)

*Training an object classifier with live update. Source: [QuPath docs, Cell classification](https://qupath.readthedocs.io/en/stable/docs/tutorials/cell_classification.html), CC BY 4.0.*

**Patina:** copy both patterns for P4: grouped forms with units and
tooltips; live preview, pie chart, name + save, then actions. The
resolution label format is a small detail worth copying exactly.

## Small conventions worth copying

- Every command has a tooltip-style description, also shown in the command
  list (Ctrl/Cmd+L). Patina's command registry should carry a description
  string for the same purpose.
- Numeric labels can be double-clicked to type an exact value (zoom,
  display range, gamma).
- Shift+click resets a slider to its default (gamma).
- Dialogs remember their last values.
- Non-blocking toast notifications for errors and confirmations, with
  details in the log.
- Destructive actions (delete all objects, remove images) ask once; images
  go to the system recycle bin where possible.

## Things not to copy

- Some parameters (cell detection) are expert-level and unexplained beyond
  tooltips. Patina could add a "simple" view with 3–4 parameters and an
  "advanced" expander.
- Some commands are only in menus or only in the command list; discoverability
  depends on knowing the name. Patina's command palette should search
  descriptions too.
- QuPath turns undo off above an object-count threshold. Patina should keep
  undo for annotations regardless and treat detection runs as one undoable
  step.
