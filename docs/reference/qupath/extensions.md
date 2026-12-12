# QuPath: extensions

QuPath extensions are JAR files loaded at start-up that add menus,
commands, image readers and tools. An extension manager installs them from
catalogs (GitHub-hosted `catalog.json` files). Patina has decided against
runtime plugins; extensibility comes from compile-time crates behind Cargo
features and small `qp-api` traits. This page lists what QuPath users get
from extensions, so we can see which belong in Patina's core and which
should be example crates.

![Extension manager listing the QuPath catalog with install buttons](../images/qupath/extension_manager.png)

*Extension manager. Source: [QuPath docs, Extensions](https://qupath.readthedocs.io/en/stable/docs/intro/extensions.html), CC BY 4.0.*

Sources: [Extensions](https://qupath.readthedocs.io/en/stable/docs/intro/extensions.html),
[Deep learning](https://qupath.readthedocs.io/en/stable/docs/deep/index.html),
[OMERO extension](https://qupath.readthedocs.io/en/stable/docs/advanced/omero.html),
[ImageJ](https://qupath.readthedocs.io/en/stable/docs/advanced/imagej.html),
[extension-catalog-model](https://github.com/qupath/extension-catalog-model).

## The mechanism

### Extension manager and catalogs

- **What it is:** Extensions > Manage extensions lists extensions grouped by
  catalog (the QuPath catalog by default; others added by URL). Install a
  chosen version with optional dependencies, update, or remove. Manual
  install is dragging a JAR onto the window. Extensions live in the user
  directory. A restart is usually advised.
- **Patina:** **Skip** (decided). The equivalent is: enable a Cargo feature
  or add a crate, rebuild. Document it in `EXTENDING.md` with an example
  extension crate (P4 per the plan), and ship official builds with the
  common extensions already enabled.

### Extension points

QuPath extensions can add menu commands and toolbar buttons, image readers
(`ImageServerBuilder`), preferences, script helpers, and new object
classifiers and pixel classifiers. **Patina:** the `qp-api` registry should
cover commands, readers (`TileSource`), segmenters, classifiers, exporters
and settings pages; that is the list to design against.

## What extensions provide today

| Extension | Maintainer | What it adds | Patina |
| --- | --- | --- | --- |
| [InstanSeg](https://qupath.readthedocs.io/en/stable/docs/deep/instanseg.html) | QuPath team | Deep-learning cell/nucleus segmentation for brightfield and multiplex | Core, **MVP (P4)** or **Later (M)**, via ONNX |
| [Deep Java Library (DJL)](https://qupath.readthedocs.io/en/stable/docs/deep/djl.html) | QuPath team | PyTorch/TensorFlow/ONNX runtimes, model zoos, GPU support | **Skip**; `ort` (ONNX Runtime) fills this role in core |
| [StarDist](https://qupath.readthedocs.io/en/stable/docs/deep/stardist.html) | QuPath team | Star-convex nucleus segmentation | Core, **MVP (P4)** via ONNX |
| [WSInfer](https://qupath.readthedocs.io/en/stable/docs/deep/wsinfer.html) | QuPath team + Stony Brook | Patch classification models from a zoo | Example extension crate, **Later** |
| [Bioimage Model Zoo](https://qupath.readthedocs.io/en/stable/docs/deep/bioimage.html) | QuPath team | Load zoo models as pixel classifiers | **Later**, ONNX models only |
| [OMERO](https://qupath.readthedocs.io/en/stable/docs/advanced/omero.html) | QuPath team | Browse OMERO, stream images, send/receive annotations, key-value pairs, display settings | **Skip** (not OMERO-compatible); Patina's own server is P5 |
| Cellpose | BIOP (community) | Calls Python Cellpose for segmentation, can train | **Later**, via Python bridge or ONNX export |
| Warpy / ABBA | BIOP (community) | Registration of serial sections, atlas alignment | **Later**; slide registration is a frequent request |
| ImageJ (built in) | QuPath team | Send regions to ImageJ, run macros, import ROIs | **Skip** |
| Tablet / JPen | QuPath team | Pressure-sensitive brush | **Later** |
| SAM-based annotation | Community | Segment Anything prompts to make annotations | **Later**; a good candidate for an example extension crate |

Community extensions are listed on the image.sc forum under the
`qupath-catalog` tag and on GitHub.

## Lessons for Patina

- The most-installed extensions are segmentation models. A clean,
  documented "add a model" path (ONNX file + small manifest: inputs,
  channels, pixel size, post-processing) may deliver most of the value of a
  plugin system without one.
- Model downloads are managed by each extension in QuPath, with a models
  folder and a "downloaded vs local" split. Patina should have one model
  cache and one model manifest format for all model types.
