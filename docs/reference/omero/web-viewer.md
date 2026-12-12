# OMERO: web client and OMERO.iviewer

OMERO's main user interface is OMERO.web, a Django web application with a
data manager (tree, thumbnails, metadata panel) and pluggable viewers. The
default full viewer is OMERO.iviewer, an OpenLayers-based 2D viewer with
multi-image comparison and ROI drawing. The desktop client OMERO.insight is
in maintenance mode. Patina's equivalent is the egui app compiled to WASM
against the Patina server (P5), with the same UI as desktop.

![OMERO.iviewer: thumbnails on the left, a three-channel image in the centre, channel sliders and histogram on the right](https://raw.githubusercontent.com/ome/omero-guide-iviewer/master/docs/images/Iviewer2.png)

*OMERO.iviewer. Source: [OMERO guide, View images in OMERO.iviewer](https://omero-guides.readthedocs.io/en/latest/iviewer/docs/iviewer_viewing.html), © OME, BSD licence; linked, not copied.*

Sources: [OMERO clients overview](https://omero.readthedocs.io/en/stable/users/clients-overview.html),
[View images in OMERO.iviewer](https://omero-guides.readthedocs.io/en/latest/iviewer/docs/iviewer_viewing.html),
[Work with ROIs in OMERO.iviewer](https://omero-guides.readthedocs.io/en/latest/iviewer/docs/iviewer_rois.html),
[Data management guide](https://omero-guides.readthedocs.io/en/latest/introduction/docs/data-management.html),
[WebGateway](https://omero.readthedocs.io/en/stable/developers/Web/WebGateway.html),
[OMERO.iviewer on PyPI](https://pypi.org/project/omero-iviewer/).

## OMERO.web data manager (webclient)

### Tree, thumbnails and metadata panel

- **What it is:** Three panes. Left: a tree of projects, datasets and images
  (or screens and plates), switchable to tags or to other users and groups.
  Centre: thumbnails, with filters by name, tag, rating and key-value. Right:
  details for the selection: owner, dimensions, acquisition metadata,
  annotations (tags, key-value pairs, attachments, comments, ratings,
  tables), and a Preview tab with channel controls.
- **How users use it:** Browse to a dataset, multi-select images, add tags
  or key-value pairs in bulk, open in a viewer, run a script on the selection.
- **Patina:** **MVP (P3)** for the desktop equivalent (project tree,
  thumbnail grid, metadata panel). **Later (P5)** for user/group switching
  in the tree. The same egui widgets serve desktop and web.

### "Open with" viewers and apps

- **What it is:** Images can be opened in any registered viewer or app
  (iviewer, OMERO.figure, community viewers such as Vizarr for OME-Zarr).
- **Patina:** **Skip** as a plug-in point; Patina has one viewer. A "open in
  external tool" command (copy a URL or path) is **Later**.

### Download and export

- **What it is:** Download original files (as a zip for multi-file formats),
  or export rendered JPEG/PNG/TIFF at full or reduced size, or OME-TIFF for
  small images. Admins can restrict downloads.
- **Patina:** **Later (P5)** with a per-group "allow download" switch;
  hospitals will want it off.

## OMERO.iviewer

### Navigation and rendering

- **What it is:** Zoom (buttons, mouse wheel), pan, Shift-drag rotate; z and
  t sliders and playback; per-channel on/off, colour, lookup table (all
  ImageJ LUTs), invert, window range sliders, optional histogram;
  interpolation on/off; greyscale; save or reset rendering settings, copy and
  paste them; see other users' saved settings as thumbnails.
- **How users use it:** Double-click a thumbnail to open; adjust channels in
  the Settings tab; "Save" to store settings for themselves.
- **Patina:** Covered by the QuPath viewer page
  ([../qupath/viewer.md](../qupath/viewer.md)) and the multiplex channel
  table. **Later (P5)** for "other users' settings".

### Multi-image view and sync groups

![Two iviewer panels side by side showing different channels of the same image](https://raw.githubusercontent.com/ome/omero-guide-iviewer/master/docs/images/Iviewer12.png)

*Two viewers in one sync group. Source: [OMERO guide, View images in OMERO.iviewer](https://omero-guides.readthedocs.io/en/latest/iviewer/docs/iviewer_viewing.html), © OME, BSD licence; linked, not copied.*

- **What it is:** Several images (or the same image twice) in floating panels
  on a canvas; panels can join a sync group so pan, zoom, z/t and channels
  move together.
- **Patina:** **Later**, same as QuPath's multi-viewer grid. iviewer's
  "sync group" idea (choose which properties sync) is nicer than an all-or-
  nothing toggle.

### Projections

- **What it is:** Maximum-intensity projection over a chosen z-range, previewed
  live; saved as a new image on the server.
- **Patina:** **Later** (z-stacks are rare in pathology).

### Pixel intensity readout

- **What it is:** A crosshair toggle shows pixel values for all channels under
  the cursor.
- **Patina:** **MVP (P1)**, as part of the cursor readout.

### Save viewport

- **What it is:** File > Save viewport as PNG.
- **Patina:** **MVP (P1/P2)**, same as QuPath's rendered snapshot.

### ROIs in iviewer

Covered in [rois.md](rois.md).

## Server-side rendering and tiles

- **What it is:** OMERO renders on the server. The rendering engine applies
  channel settings and returns JPEG (or PNG) tiles and region images via
  WebGateway URLs (`render_image_region`, `render_thumbnail`, `imgData` for
  metadata). Big images use tiled pyramids generated after import. Any web
  page can embed the viewport or a thumbnail by URL.
- **Patina:** **Later (P5).** Patina's plan is the reverse: the server sends
  encoded raw tiles and the client renders on the GPU, which keeps contrast
  and channel changes instant and works for 40+ channel images. A
  server-rendered thumbnail and region endpoint is still worth having for
  sharing links, previews and embedding.

## OMERO.insight (desktop)

- **What it is:** Java desktop client with data manager, image viewer, ROI
  measurement tool and import. In maintenance mode; users are steered to the
  web clients.
- **Patina:** No action. Worth noting that OMERO moved from desktop to web;
  Patina is going desktop-first with a shared UI for web, which avoids
  maintaining two clients.
