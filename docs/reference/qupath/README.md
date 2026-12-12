# QuPath reference

[QuPath](https://qupath.github.io) is the open-source desktop application
Patina is closest to: whole-slide viewing, annotation, cell detection,
classification and measurement, scripting in Groovy. It is written in Java
(JavaFX), GPL-3.0, led by Pete Bankhead's group at the University of
Edinburgh. Reviewed version: v0.7.x (v0.7.0 released March 2026; docs show
0.7.1).

Cite: Bankhead, P. et al. (2017) [QuPath: Open source software for digital
pathology image analysis](https://doi.org/10.1038/s41598-017-17204-5).
*Scientific Reports* 7, 16878.

## Pages

| Page | Covers |
| --- | --- |
| [ux-patterns.md](ux-patterns.md) | **Start here for design:** layout, toolbar, the Brightness & contrast window (channel toggles, display range, keys), annotation display, dialog patterns |
| [viewer.md](viewer.md) | Navigation, overview, multi-view, display settings, overlays, z/t, command list |
| [annotations.md](annotations.md) | Drawing tools, properties, locking, shape operations, copy/paste |
| [object-hierarchy.md](object-hierarchy.md) | Object types, anatomy of an object, parent/child rules, TMA |
| [detection.md](detection.md) | Image type, stains, tissue thresholding, cell detection, StarDist/InstanSeg, WSInfer |
| [classifiers.md](classifiers.md) | Classes, object classifiers, composite classifiers, pixel classifiers |
| [measurements.md](measurements.md) | Measurement kinds, tables, maps, added features, density maps, export |
| [scripting.md](scripting.md) | Workflow history, script editor, API, headless command line |
| [projects.md](projects.md) | Project folder, image list, metadata, blinding, what is stored |
| [import-export.md](import-export.md) | Readers, GeoJSON, image and mask export |
| [multiplex.md](multiplex.md) | Channel table, channel viewer, per-marker and composite classifiers |
| [extensions.md](extensions.md) | Extension manager and what extensions provide |

## Priority summary

The suggested Patina priority for each feature, collected from the pages.

| Phase | QuPath features suggested for it |
| --- | --- |
| **P1 Viewer** | Pan/zoom presets and keyboard; trackpad gestures; overview; scale bar; cursor and pixel readout; interpolation; brightness/contrast and gamma for RGB and a few channels; slide label; command list; log; preferences; keyboard shortcuts; copy view to clipboard; SVS/NDPI/MIRAX/OME-TIFF reading; pixel size display |
| **P2 Annotate** | Rectangle, ellipse, line, polygon, polyline, brush, points, selection mode; wand if time allows; name, class, colour, description, lock; vertex edit and move; merge/subtract/fill holes/simplify; full-image annotation; GeoJSON copy, paste, import, export; annotations tab and class list with Auto set; hierarchy tree and resolve rules; shape statistics and annotation table with CSV; rendered PNG export |
| **P3 Projects** | Project create/open by drag and drop; add images with type and series; image list with thumbnails, sorting, filtering, datasets; key-value metadata; editable pixel size; fix moved paths; saved display settings; project-wide CSV export |
| **P4 Analysis, v0.1** | Image type and stain vectors; colour deconvolution display; thresholder and tissue detection; watershed and positive cell detection; StarDist/InstanSeg via ONNX; detection and cell objects; intensity classes, H-score, derived classes; single-measurement and random-forest object classifiers with live update; random-forest pixel classifier; detection tables, measurement maps; shape, intensity and smoothed features; distance to annotations; expand/contract; workflow recording; `patina run` headless |
| **M Multiplex** | 40+ channel table (filter, presets, paste names); channel viewer; float channels; populate classes from channels; marker gating; composite classifiers and phenotypes; nearest-class distances; Delaunay neighbours; multichannel formats |
| **Later** | Multi-viewer grid and sync; mini viewer; rotation; z-stacks; counting grid; memory monitor; arrowheads; transform/rotate annotations; descriptions panel; tiles and superpixels; WSInfer-style patch models; spot detection; density maps and hotspots; training-image tools; scripting language and editor; Python package; blinding; OME-TIFF/SVG export; mask and tile export for ML; TMA; scatter plots; grid views; Haralick features; clustering |
| **Skip** | View tracker; input display; ImageJ integration and macros; fast cell counts; extension manager (no runtime plugins); multiple `.qpproj` files; standalone `.qpdata`; DJL |

## Licensing note

QuPath's code is GPL-3.0. Patina has no licence yet; do not copy QuPath code.
Describing behaviour, using the same keyboard shortcuts, and reading and
writing the same GeoJSON are fine. The docs' text and screenshots are CC BY
4.0; see [../ATTRIBUTION.md](../ATTRIBUTION.md).
