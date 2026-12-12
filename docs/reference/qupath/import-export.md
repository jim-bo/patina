# QuPath: import and export

QuPath reads slides through OpenSlide and Bio-Formats, reads and writes
objects as GeoJSON, and exports pixels, overlays, masks and tables for other
tools (notably for training deep-learning models). Patina reads slides
through `wsi-rs` with an OpenSlide fallback, and the plan already commits to
QuPath-compatible GeoJSON.

Sources: [Supported image formats](https://qupath.readthedocs.io/en/stable/docs/intro/formats.html),
[Exporting annotations](https://qupath.readthedocs.io/en/stable/docs/advanced/exporting_annotations.html),
[Exporting images](https://qupath.readthedocs.io/en/stable/docs/advanced/exporting_images.html),
[QuPath v0.7.0 release](https://github.com/qupath/qupath/releases).

## Reading images

### Image readers

- **What it is:** Two main readers. OpenSlide: fast, 2D 8-bit RGB only
  (Aperio SVS, Hamamatsu NDPI, MIRAX, Leica SCN, Ventana BIF, generic tiled
  TIFF). Bio-Formats: many more formats, including multichannel, z and t
  (OME-TIFF, CZI, VSI, QPTIFF, and so on). QuPath picks one or the user
  chooses. ImageIO handles small PNG/JPEG/TIFF. v0.7 adds Zarr (OME-Zarr)
  reading. QuPath documents known gaps, for example JPEG-XR CZI on Apple
  silicon.
- **How users use it:** Usually invisible: drop a file. When a file opens
  wrongly, they switch reader in the import dialog.
- **Patina:** **MVP (P1)** for SVS, NDPI, MIRAX, generic tiled TIFF and
  OME-TIFF through `wsi-rs`/OpenSlide; **Later (M)** for multichannel
  OME-TIFF and QPTIFF; **Later** for OME-Zarr reading (planned for the server
  anyway) and CZI. A per-format test matrix with sample slides is worth more
  than a long format list.

### Pixel size and magnification

- **What it is:** Read from metadata, editable in the Image tab; all
  measurements in µm depend on it.
- **Patina:** **MVP (P1).** Show it, warn when missing, allow override (P3
  saves it).

### Remote images

- **What it is:** "Open URI" opens images over HTTP; the OMERO extension
  browses an OMERO server and streams pixels or rendered tiles.
- **Patina:** **Later (P5)** through the remote `TileSource`. OMERO itself is
  out of scope.

## Objects

### GeoJSON import and export

- **What it is:** Export selected or all objects as a GeoJSON
  `FeatureCollection`. Each feature carries the geometry plus properties:
  object type (annotation, detection, cell, tile), classification (name and
  colour), name, measurements, lock state, and for cells the nucleus geometry
  as an extra property. Ellipses become polygons. Import accepts the same,
  and also `.qpdata` files. Copy and paste uses GeoJSON too.
- **How users use it:** File > Export objects as GeoJSON; drag a `.geojson`
  file onto an image to import. Common for moving annotations between tools
  (for example to and from Python, or deep-learning pipelines).
- **Patina:** **MVP (P2).** Round-trip compatibility with QuPath's GeoJSON is
  a stated goal: write tests that import files exported by QuPath v0.6/0.7
  and check QuPath can read ours.

### Other shape formats

- **What it is:** WKT and WKB through scripting; ImageJ `.roi` and RoiSet
  `.zip` import and export.
- **Patina:** **Later** for WKT; **Skip** ImageJ ROIs unless users ask.

## Pixels

### Export image region

- **What it is:** Export the selected region (or whole image) as original
  pixels at a chosen downsample, or as rendered RGB with overlays; OME-TIFF
  with a pyramid; SVG with annotations as vectors.
- **How users use it:** File > Export images; pick format and downsample.
  Rendered PNGs and SVGs go into papers and slides.
- **Patina:** **MVP (P2)** for rendered PNG of the current view (also needed
  for snapshot tests); **MVP (P4)** for original-pixel region export;
  **Later** for OME-TIFF pyramids (the plan lists OME-TIFF export) and SVG.

### Snapshots and clipboard

- **What it is:** Copy the viewer, the main window or the whole screen to the
  clipboard or a file.
- **Patina:** **MVP (P1)** for "copy viewer to clipboard"; the rest **Skip**.

### Masks, labelled images and tile export for training

- **What it is:** From annotations, write binary masks (one channel per
  class), labelled images (one integer per class or per object), and a tile
  exporter that writes matching image and mask tiles at a chosen size,
  overlap and downsample, optionally only tiles containing annotations.
- **How users use it:** Scripts, to build training sets for deep-learning
  segmentation.
- **Patina:** **Later** (soon after v0.1). Very common request from ML users;
  a `patina export-tiles` subcommand would cover it.

## Tables

Measurement tables and project-wide CSV export are covered in
[measurements.md](measurements.md#exporting-measurements).

## TMA data

- **What it is:** Import a TMA map (core → case ID); export per-core data;
  view it in the TMA data viewer.
- **Patina:** **Later**, with TMA support.
