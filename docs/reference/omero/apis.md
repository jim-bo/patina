# OMERO: APIs and scripting

OMERO exposes almost everything through APIs, and a large part of its
value comes from that: Python notebooks, Fiji, QuPath, CellProfiler and
web apps all talk to the same server. For Patina's server (P5), the lesson
is to make the HTTP API the product, not an afterthought, and to make the
desktop app one client of it.

![OMERO.web script dialog generated from a script's parameter definitions](https://raw.githubusercontent.com/ome/omero-documentation/develop/omero/images/scriptUI.png)

*A server-side script's parameter dialog, generated automatically. Source: [OMERO docs](https://omero.readthedocs.io/en/stable/developers/scripts/index.html), © University of Dundee & OME, BSD licence; linked, not copied.*

Sources: [Developer documentation](https://omero.readthedocs.io/en/stable/developers/index.html),
[JSON API](https://omero.readthedocs.io/en/stable/developers/json-api.html),
[Python BlitzGateway](https://omero.readthedocs.io/en/stable/developers/PythonBlitzGateway.html),
[WebGateway](https://omero.readthedocs.io/en/stable/developers/Web/WebGateway.html),
[OMERO.tables](https://omero.readthedocs.io/en/stable/developers/Tables.html),
[Scripts guide](https://omero-guides.readthedocs.io/en/latest/scripts/docs/index.html),
[CLI](https://omero.readthedocs.io/en/stable/users/cli/index.html).

## API surfaces

| API | What it is | Who uses it | Patina |
| --- | --- | --- | --- |
| OMERO.blitz (Ice RPC) | The core API: services for queries (HQL), updates, rendering, raw pixels, files, admin. Bindings for Java, Python, C++ (deprecated) and MATLAB. Stateful sessions. | All official clients; QuPath (optionally); analysis code. | **Skip** RPC. Patina uses HTTP + JSON (axum) with streaming for tiles. |
| Python (`omero-py`, BlitzGateway) | A friendly wrapper: `conn.getObject("Image", id)`, get planes as NumPy arrays, add annotations, save ROIs. Community `ezomero` simplifies further. | Data scientists in Jupyter. | **Later (P5)**: a small Python client for the Patina HTTP API is high value; generate it from an OpenAPI spec. |
| Java gateway | Similar wrapper for Java; used by Fiji, QuPath and OMERO.insight. | Tool integrators. | **Skip.** |
| JSON API (`/api/v0/`) | REST-style CRUD over projects, datasets, images, ROIs, screens, plates; paginated with `limit`/`offset`; objects as JSON with `@id`, `@type`, `omero:details` and `url:` links. Versioned separately from the server. | Web apps and scripts that only need metadata. | **Later (P5)**: model Patina's API on this: versioned paths, pagination, embedded URLs, ownership details in every object. |
| WebGateway URLs | Rendered images by URL: thumbnails, regions, tiles, full planes with rendering parameters in the query string; `imgData` for image metadata as JSON. | Web viewers, embedding images in other pages, figures. | **Later (P5)**: raw tile endpoint for the WASM client plus a rendered thumbnail/region endpoint for sharing and embedding. |
| OMERO.cli | `omero` command with plugins: login, import, `obj` (create/link objects), `chgrp`, `chown`, `delete`, `metadata populate`, `render` (copy rendering settings), admin commands. | Facilities and automation. | **Later (P5)**: `patina` subcommands for upload, project admin and user admin. |

## Server-side scripts (OMERO.scripts)

- **What it is:** Python scripts installed on the server that declare typed
  parameters (data type, IDs, numbers, enums). Clients generate a dialog
  from the declaration, run the script on the server against the selected
  images, and show the output (files, new images, messages). Built-in scripts
  include movie making, batch ROI export, figure export, and annotation
  import/export from CSV. Admins upload scripts; users can be allowed to
  upload their own.
- **How users use it:** Select images in the web client, click the scripts
  icon, pick a script, fill the auto-generated form, Run, watch the
  activities panel for completion.
- **Patina:** **Later (P5)**. The pattern to borrow is "declared parameters
  → auto-generated dialog → job with progress → outputs attached to the
  data". Patina's command registry can use the same declaration for
  desktop commands, server jobs (for example server-side ONNX in P5) and the
  CLI, so one definition drives all three.

## OMERO.tables

- **What it is:** Column-typed tables (HDF5 on the server) attached to an
  object, with columns that can reference image, ROI or well IDs. Supports
  appending, reading slices and simple queries. Used for per-object
  measurements and screening results; read by OMERO.parade and
  OMERO.figure scripts.
- **Patina:** **Later (P5)**. Patina's detection measurement storage (P4)
  plays this role. Store it columnar (Parquet or Arrow) so the server can
  serve slices of millions of rows, and reference annotations by their stable
  IDs.

## Web extension points

- **What it is:** OMERO.web is Django; apps plug in as Python packages and
  can add viewers ("Open with"), right-panel plugins, centre-panel plugins
  and top-bar links. iviewer, figure, parade and mde are all such apps.
- **Patina:** **Skip** (no runtime plugins, decided). The equivalent is a
  public HTTP API that other web tools can call.

## Events and sessions

- **What it is:** Session keys that clients can share (for example a
  browser session handed to a script), session timeouts, and an event log of
  every change.
- **Patina:** **Later (P5)**: short-lived tokens via OIDC, API tokens for
  scripts, and the audit log already in the plan.
