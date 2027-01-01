# Reference specs: QuPath and OMERO

These pages describe what [QuPath](https://qupath.github.io) and
[OMERO](https://www.openmicroscopy.org/omero/) do, feature by feature, and
how their interfaces look and behave, so we can decide what Patina should
build and when. They are a reference, not a promise: Patina is not trying to
be compatible with either product, except where a page says so (for example
QuPath-style GeoJSON).

**Design stance:** both tools are mature and their UX has been tested by many
users. Patina should borrow their interaction design heavily (channel
toggles, display range controls, toolbar order, keyboard shortcuts, dialog
patterns) and only depart where there is a clear reason, which the pages
note. The two `ux-patterns.md` pages are the starting point for UI work.

Researched December 2026 against QuPath v0.7.x (docs at commit `1e5537b`,
source read for dialog behaviour) and OMERO 5.6 (docs at commit `45ef386`,
user guides at `master`).

## How each feature is written up

Every feature has three parts:

- **What it is**: a short description in our own words.
- **How users use it**: the typical workflow, so we can design the UX.
- **Patina**: a suggested priority and the phase it maps to.

### Priority labels

| Label | Meaning |
| --- | --- |
| **MVP (P1–P4)** | Needed for v0.1. The phase number says where it lands. |
| **Later (M)** | The multiplex phase that follows the MVP (CODEX/CyCIF). |
| **Later (P5)** | The optional server and web phase. |
| **Later** | Worth doing after v0.1, no phase yet. |
| **Skip** | Out of scope, or replaced by a different Patina design. |

### Phases (from the plan doc)

| Phase | Scope |
| --- | --- |
| P0 Spike | Done. Workspace, async `TileSource` and `ProjectStore`, egui viewer. |
| P1 Viewer | Tile cache, overview, scale bar, contrast and gamma, command registry. |
| P2 Annotate | Drawing tools, object model, classes, GeoJSON. |
| P3 Projects | Project > dataset > slide, SQLite store, metadata. |
| P4 Analysis, v0.1 | Cell detection, measurements, classifiers, ONNX models. |
| M Multiplex | Channel-heavy viewing and per-marker analysis. |
| P5 Server and web | Accounts, groups and permissions, server annotations, WASM client. |
| P6 Reader studies | Blinded multi-reader studies and AI-assisted reading. |
| P7 Compare | Proposed: multi-pane layouts, linked navigation, registration, registered layers and the lens. |
| P8 Explore | Proposed: linked statistics views, selections, populations, density maps. |
| P9 Single sign-on | Proposed: server-brokered OIDC for desktop, browser and headless clients. |
| P10 PHI checks | Proposed: fast local PHI check on import, optional agentic check, PHI states and gates, de-identified copies. |

The plan itself lives in the project's plan doc; if this table and the plan
disagree, the plan wins.

## Viewer research: synced panes, lens, linked statistics

[viewer-research/](viewer-research/README.md) surveys multi-pane viewers,
lens (magnifying-glass) views over other channels or registered images, and
linked statistics views, from the Sorger lab, Gehlenborg lab and other
papers in the knowledge base, and proposes Phases 7 and 8.

## Projects: OMERO and QuPath compared

[projects-compared.md](projects-compared.md) sets OMERO's and QuPath's
project models side by side and proposes the Phase 3 scope.

## Single sign-on

[sign-in.md](sign-in.md) researches pluggable sign-in (OIDC providers such as
Keycloak, Entra ID and Google) for the desktop app, the browser build and
headless tools, and proposes a later phase.

## PHI checks and de-identification

[phi-checks.md](phi-checks.md) maps where PHI hides in each slide format,
reviews DICOM PS3.15, wsi-anon, ImageDePHI and NCI practice, and proposes
Phase 10: a fast local check on every import, an optional agentic check with
the user's own model provider, five PHI states with one server-side
enforcement point, and de-identified copies that never touch the original.

## Built-in AI

[built-in-ai.md](built-in-ai.md) designs an embedded AI layer: provider
profiles (Claude, OpenAI, Gemini, local OpenAI-compatible servers), keys in
the OS keychain or server secrets, an in-app agent that drives Patina through
the command registry with the user's permissions, PHI gating by locality,
audit and budgets, and how it relates to external MCP agents. Proposes
Phase 11.

## Bulk import

[bulk-import.md](bulk-import.md) designs importing hundreds of slides across
the desktop, server and browser: a reviewable import plan, grouping into
slides and cases (filesets, folder templates, file-name patterns, sidecar
CSV), truncation checks, content fingerprints for dedup, resumable jobs,
in-place registration with storage locations, resumable uploads, OME-Zarr as
an optional derivative, publishing a desktop project to a server, and agent
control. Proposes Phase 12.

## Public datasets

[public-datasets.md](public-datasets.md) inventories public pathology and
spatial imaging data (IDC, GDC, TCIA, HTAN, IDR and BioImage Archive, HuBMAP,
CAMELYON, PANDA, TIGER, ACROBAT, ANHIR, Orion CRC, MCMICRO, HEST-1k and
others) with access, licence, size, formats and range-read support, and
proposes Phase 13: a versioned catalog of public datasets, lock files with
checksums that feed the bulk import pipeline, and streaming in place with
range reads instead of hosting any data. [catalog.md](catalog.md) documents
what is built of it (13a and the first part of 13b): catalog schema 1, lock
files, `patina catalog`, the `catalog.*` commands, the Data catalog screen
(search with facets) and slide streaming from S3 with a disk block cache.
[mappings.md](mappings.md) describes the files that turn published channel names,
groups and annotation labels into clean ones, and
[gene-sets.md](gene-sets.md) those that say which genes to see together on a spatial run.

## QuPath

| Area | Page |
| --- | --- |
| Overview and summary of priorities | [qupath/README.md](qupath/README.md) |
| **UX patterns: controls, keys, layouts** | [qupath/ux-patterns.md](qupath/ux-patterns.md) |
| Viewer | [qupath/viewer.md](qupath/viewer.md) |
| Annotations and drawing tools | [qupath/annotations.md](qupath/annotations.md) |
| Objects and the object hierarchy | [qupath/object-hierarchy.md](qupath/object-hierarchy.md) |
| Detection and cell segmentation | [qupath/detection.md](qupath/detection.md) |
| Classifiers | [qupath/classifiers.md](qupath/classifiers.md) |
| Measurements | [qupath/measurements.md](qupath/measurements.md) |
| Scripting and automation | [qupath/scripting.md](qupath/scripting.md) |
| Projects | [qupath/projects.md](qupath/projects.md) |
| Import and export | [qupath/import-export.md](qupath/import-export.md) |
| Multiplex and channels | [qupath/multiplex.md](qupath/multiplex.md) |
| Extensions | [qupath/extensions.md](qupath/extensions.md) |

## OMERO

| Area | Page |
| --- | --- |
| Overview and summary of priorities | [omero/README.md](omero/README.md) |
| **UX patterns: controls, layouts** | [omero/ux-patterns.md](omero/ux-patterns.md) |
| Data model | [omero/data-model.md](omero/data-model.md) |
| **Organising data (deep dive)** | [omero/organising-data.md](omero/organising-data.md) |
| Users, groups and permissions | [omero/permissions.md](omero/permissions.md) |
| Web client and OMERO.iviewer | [omero/web-viewer.md](omero/web-viewer.md) |
| ROIs | [omero/rois.md](omero/rois.md) |
| Import | [omero/import.md](omero/import.md) |
| APIs | [omero/apis.md](omero/apis.md) |
| OMERO.figure and other apps | [omero/figure-and-apps.md](omero/figure-and-apps.md) |

## Screenshots and licences

- **QuPath** documentation is licensed
  [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/), and its
  screenshots use slides that are CC0, CC BY 4.0 or freely distributable. We
  copied a set of 28 into [images/qupath/](images/qupath/), some scaled down
  to 1200 px wide. Every copied file, its source and its licence are listed in
  [ATTRIBUTION.md](ATTRIBUTION.md).
- **OMERO** documentation and user guides are under a BSD-style licence
  (University of Dundee and Open Microscopy Environment), and their screenshots
  show third-party sample data. We do not copy them. OMERO pages embed images by
  linking to the files in the public `ome/*` GitHub repositories, with the
  source named under each image.
- Text is our own summary. Short quotes are marked as quotes.

## Institutional compute

[compute-status.md](compute-status.md) is the handover note for running jobs
on institutional clusters and clouds. It covers what is built (storage
locations, durable jobs, Slurm, placement, launchers, compute targets), what
is left (the cloud launchers first), the decisions taken, and how to set up
the Google Cloud test account. The work was paused on 2026-12-22.
