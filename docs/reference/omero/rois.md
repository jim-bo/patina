# OMERO: ROIs

In OMERO, an ROI (region of interest) is a container of one or more shapes
on an image, stored on the server and shared under the group's permissions.
ROIs are what Patina calls annotations and detections. The model is simpler
than QuPath's (no hierarchy, no measurement list on the shape) but adds
per-plane placement, rich styling and server-side sharing.

![OMERO.iviewer ROI table with Show, Z, T and C columns for each shape](https://raw.githubusercontent.com/ome/omero-guide-iviewer/master/docs/images/Iviewer8.png)

*ROI table in OMERO.iviewer. Source: [OMERO guide, Work with ROIs in OMERO.iviewer](https://omero-guides.readthedocs.io/en/latest/iviewer/docs/iviewer_rois.html), © OME, BSD licence; linked, not copied.*

Sources: [Work with ROIs in OMERO.iviewer](https://omero-guides.readthedocs.io/en/latest/iviewer/docs/iviewer_rois.html),
[Java gateway: ROIs](https://omero.readthedocs.io/en/stable/developers/Java.html),
[Python BlitzGateway](https://omero.readthedocs.io/en/stable/developers/PythonBlitzGateway.html),
[OME model ROI schema](https://www.openmicroscopy.org/Schemas/Documentation/Generated/OME-2016-06/ome_xsd.html),
[QuPath OMERO extension](https://qupath.readthedocs.io/en/stable/docs/advanced/omero.html).

## Model

### ROI and shapes

- **What it is:** An ROI belongs to one image and holds one or more shapes.
  Shape types: rectangle, ellipse, point, line (with optional start/end
  arrow markers), polyline, polygon, label (text), and mask (a binary bitmap
  with a position). Each shape can be placed on a specific z-slice, time
  point and channel, or left unset to apply to all.
- **Patina:** **MVP (P2)** for the shape types except mask and text label.
  Grouping several shapes into one ROI (for example the same region on each
  z-slice) has no QuPath equivalent; Patina can model it with a shared
  "group" field if needed. **Later** for masks (useful for importing
  segmentation results) and text labels.

### Styling and text

- **What it is:** Each shape stores fill colour (with alpha), stroke colour
  and width, optional text, font settings and an affine transform.
- **How users use it:** In iviewer's ROI tab, pick fill and stroke colours,
  stroke width and arrowheads from small dropdowns above the table.
- **Patina:** **MVP (P2)** for stroke and fill colour overrides; QuPath's
  class-colour-by-default rule is better for analysis, so per-shape colours
  should be an override, not the norm.

### Annotating ROIs

- **What it is:** ROIs can carry comments, tags and key-value pairs like any
  other object. iviewer shows a comment popup when you click a shape.
- **Patina:** **MVP (P2)** for a description field; **Later (P5)** for
  threaded comments on annotations (useful for review between pathologists).

### Ownership

- **What it is:** Every ROI has an owner. In a read-annotate group, other
  members can add ROIs to your image but not edit yours; in read-only and
  private groups they can draw to measure but cannot save. See
  [permissions.md](permissions.md).
- **Patina:** **Later (P5)**; the plan's per-annotation author and revision
  (P2) is the groundwork.

## Using ROIs in OMERO.iviewer

### Drawing and editing

- **What it is:** An ROIs tab with tools: select, rectangle, ellipse, point,
  line/arrow, polyline, polygon; Shift+drag for freehand polygon, polyline,
  rectangle and ellipse; Save, Undo, Redo; copy and paste shapes between
  images; Z and T fields with lock icons that tie a shape to one plane or release it
  to all planes.
- **How users use it:** Draw, then press Save (changes are held locally until
  saved). Unsaved changes are flagged.
- **Patina:** Drawing is covered by
  [../qupath/annotations.md](../qupath/annotations.md). iviewer's explicit
  Save is a web constraint; Patina should autosave locally and sync to the
  server, showing a "synced" state instead.

### ROI table and planes view

- **What it is:** A table of shapes with show/hide checkboxes and Z, T, C
  columns; click a row to centre the view on the shape and jump to its plane.
  A "Planes" tab shows a grid of z/t boxes with the ROI count per plane.
- **Patina:** **MVP (P2)** for the table (same as QuPath's annotation list);
  **Skip** the planes view.

### Measurements and export

- **What it is:** Clicking a shape shows area, length and intensity
  statistics per channel in its popup; ROIs > Export (Excel) writes
  intensities, areas and lengths for selected shapes. The "Batch ROI Export"
  server script exports for a whole dataset.
- **Patina:** **MVP (P2)** for shape statistics, **MVP (P4)** for intensity
  statistics per annotation; CSV rather than Excel.

## Scale limits

OMERO stores each shape as a database row and the web clients load them
into the browser. This works for hundreds to low thousands of shapes per
image; whole-slide cell segmentations (10⁵–10⁶ cells) are usually stored as
OMERO.tables or label images instead, and QuPath users keep detections in
QuPath. **Patina:** treat detections as bulk data from the start (columnar,
tiled, spatially indexed) on both desktop and server, so a million cells is
normal rather than an edge case.

## Interoperability note

The QuPath OMERO extension sends QuPath annotations to OMERO as ROIs, keeping
QuPath-only information such as the class name in a comment on each ROI, and
can send measurements as file attachments and key-value pairs. Its docs say
it deliberately does not send detections, because thousands of objects can
make an OMERO server unresponsive. Since Patina is not
OMERO-compatible, **Skip** this; GeoJSON export lets users bridge to OMERO
through QuPath if they need to.
