# QuPath: scripting and automation

Scripting is how QuPath scales from one slide to a study. Almost every
interactive command is recorded, can be turned into a Groovy script, and
can then run across a whole project or headless from the command line. Many
advanced users rely on community scripts shared on the
[image.sc forum](https://forum.image.sc/tag/qupath).

![Workflow panel listing recorded commands with a context menu to move or remove steps](../images/qupath/workflow_editing.png)

*Editing a recorded workflow. Source: [QuPath docs, Workflows](https://qupath.readthedocs.io/en/stable/docs/scripting/workflows.html), CC BY 4.0.*

Sources: [Workflows](https://qupath.readthedocs.io/en/stable/docs/scripting/workflows.html),
[Workflows to scripts](https://qupath.readthedocs.io/en/stable/docs/scripting/workflows_to_scripts.html),
[Custom scripts](https://qupath.readthedocs.io/en/stable/docs/scripting/overview.html),
[Command line](https://qupath.readthedocs.io/en/stable/docs/advanced/command_line.html).

## Command history (workflow)

- **What it is:** Each image keeps a log of the commands applied to it, with
  their parameters (set image type, set stains, detect cells, run a
  classifier). The Workflow tab shows it; steps can be reordered or removed.
  Not every action is recorded (manual drawing is not).
- **How users use it:** Do the analysis once by hand on one image, open the
  Workflow tab, click "Create script".
- **Patina:** **MVP (P4).** Every command already goes through the planned
  command registry, so recording `(command id, parameters)` is cheap. Use it
  for reproducibility records even before there is a script language.

## Script editor

- **What it is:** A built-in editor with syntax highlighting, autocompletion
  (Ctrl+Space) for QuPath's default imports, a console, and Run, Run for
  project, and Run selected. Groovy by default; other JVM languages are
  possible.
- **How users use it:** Automate > Script editor; paste a forum script or one
  generated from the workflow; "Run for project" and tick images.
- **Patina:** **Later.** An embedded editor is a big job. For v0.1, prefer
  (a) recorded command scripts as plain JSON/TOML that Patina can replay, and
  (b) the `--automation` mode in the plan. A real scripting language (Rhai,
  Lua, or Python via pyo3) is a post-v0.1 decision.

## Scripting API

- **What it is:** Groovy has full access to QuPath's Java API plus helper
  functions: get the current image and hierarchy, select and create objects,
  build ROIs, read pixels at a downsample, run commands, read and write
  measurements, export GeoJSON, label images and tiles. Java Topology Suite
  for geometry, OpenCV and ImageJ for pixel work.
- **How users use it:** Short scripts for things the GUI lacks (rename
  classes, transfer annotations between images, custom measurements, export
  tiles for training a model).
- **Patina:** **Later.** The plan's `qp-api` traits are the Rust equivalent
  for compile-time extensions; a Python binding (pyo3) is planned after v0.1
  and would cover most of what users script today. Keep the core operations
  (select, create, measure, export) as plain library functions so they can be
  bound later.

## Project scripts

- **What it is:** Groovy files in the project's `scripts/` folder appear under
  Automate > Project scripts. A user scripts folder works the same for all
  projects.
- **Patina:** **Later**, with the scripting language.

## Headless command line

- **What it is:** `QuPath script` runs a script on an image or every image in
  a project without opening the GUI, optionally saving results and passing
  `--args`. `QuPath convert-ome` writes an OME-TIFF pyramid from any readable
  image.
- **How users use it:** Batch jobs on a workstation or cluster.
- **Patina:** **MVP (P4)** for a `patina run` subcommand that replays a
  recorded workflow or applies a saved classifier to a project; **MVP (P1)**
  for the planned `--automation` testing mode. A `convert` subcommand to
  OME-TIFF or OME-Zarr is **Later**, but cheap once export exists.

## Script interpreter and ImageJ macro runner

- **What it is:** A line-by-line interpreter; running ImageJ macros on a
  region and returning ROIs as QuPath objects.
- **Patina:** **Skip.** No ImageJ dependency in Patina.

## Python access (outside QuPath)

- **What it is:** No built-in Python. The QuPath team's
  [QuBaLab](https://github.com/qupath/qubalab) and the community
  [paquo](https://github.com/Bayer-Group/paquo) library read and write QuPath
  projects and GeoJSON from Python, and can talk to a running QuPath.
- **Patina:** **Later.** A documented project format and GeoJSON export cover
  most of this; a Python package can follow the pyo3 binding.
