# OMERO reference

[OMERO](https://www.openmicroscopy.org/omero/) is the Open Microscopy
Environment's client-server platform for image data management: import,
organise, view, annotate, share under group permissions, analyse through
APIs. Java server (Ice, PostgreSQL), Python/Django web client, maintained by
the University of Dundee and Glencoe Software. Reviewed version: OMERO 5.6
(docs at omero.readthedocs.io, December 2026).

Patina is **not** OMERO-compatible (decided December 2026). Its optional
server (P5) borrows OMERO's ideas: accounts, groups with OMERO-style
permission levels, project > dataset > slide, server-side annotations and an
audit log.

Cite: Allan, C. et al. (2012) [OMERO: flexible, model-driven data
management for experimental biology](https://doi.org/10.1038/nmeth.1896).
*Nature Methods* 9, 245–253.

## Pages

| Page | Covers |
| --- | --- |
| [ux-patterns.md](ux-patterns.md) | **Start here for design:** iviewer channel buttons, sliders and range presets; pixel readout; selective sync; ROI popups; data manager layout |
| [data-model.md](data-model.md) | Containers, filesets, structured annotations, ownership, rendering settings, search |
| [organising-data.md](organising-data.md) | **Deep dive for Phase 3:** multi-dataset links, orphans, delete rules, filesets, tags and tag sets, key-value namespaces, CSV bulk metadata, filters, search, OMERO.web layout |
| [permissions.md](permissions.md) | Roles, the four group levels, moving data, authentication, public data, audit |
| [web-viewer.md](web-viewer.md) | OMERO.web data manager, OMERO.iviewer, server-side rendering |
| [rois.md](rois.md) | ROI and shape model, drawing and review in iviewer, scale limits |
| [import.md](import.md) | Import routes, what happens on import, metadata import |
| [apis.md](apis.md) | Blitz, Python, JSON API, WebGateway, CLI, server-side scripts, tables |
| [figure-and-apps.md](figure-and-apps.md) | OMERO.figure, OMERO.parade and other web apps |

## Priority summary

| Phase | OMERO ideas suggested for it |
| --- | --- |
| **P1 Viewer** | Per-channel intensity readout at the cursor (also M); scale bar in exports |
| **P2 Annotate** | Shape types (rectangle, ellipse, point, line with arrows, polyline, polygon); stroke/fill overrides; description on annotations; ROI table; popup card with comment and area (option) |
| **P3 Projects** | Project > dataset > slide with multi-dataset links and an Unsorted node; safe delete rules; tags; key-value metadata with a source; CSV metadata import; saved, copyable display settings; stackable filters by name, tag and key-value; three-pane project view with bulk tagging (see [../projects-compared.md](../projects-compared.md)) |
| **P4 Analysis, v0.1** | Intensity statistics per annotation; columnar measurement storage that can later be served like OMERO.tables |
| **M Multiplex** | iviewer-style channel rows (coloured toggle button, min field, gradient two-handle slider, max field); Min/Max, Full range presets; LUT menu |
| **P5 Server and web** | Roles and the four permission levels; chgrp/chown; OIDC login; per-user rendering settings; comments; attachments; upload, in-place server storage, import-as-user; provenance and checksums; OME-Zarr conversion; versioned JSON API with pagination; tile and thumbnail endpoints; declared-parameter jobs; audit log; download policy |
| **Later** | Tag sets; full-text search; browse by key; selective sync groups for multi-viewer; ratings; public read-only links; watch folders; figure export with metadata labels and insets; numeric filters and cross-slide plots (parade-like); mask and text shapes |
| **Skip** | Screen/plate/well; folders; Ice RPC and Java gateway; OMERO.web plug-in apps; OMERO.insight; FPBioimage; OMERO compatibility and the QuPath-OMERO bridge |

## Licensing note

OMERO documentation and user guides are © University of Dundee and the Open
Microscopy Environment under a BSD-style licence, and their screenshots show
third-party sample data. These pages link to images in the public `ome/*`
repositories instead of copying them; see [../README.md](../README.md).
