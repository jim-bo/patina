# QuPath: multiplex and channels

Multiplex imaging (CODEX/PhenoCycler, CyCIF, Opal/Vectra, IMC) produces
images with 7 to 60+ channels. QuPath handles these with the same tools as
brightfield, plus a channel table, a channel viewer, and a per-marker
classification workflow that combines into phenotypes. Multiplex is in scope
for Patina: the core is multichannel-ready from P1, and a dedicated phase
(**M**) follows the MVP.

![Grid of individual channels from a 7-colour image with cell centroids drawn as coloured shapes](../images/qupath/multiplex_centroids.jpg)

*Channel viewer and derived-class centroids on the LuCa-7color image. Source: [QuPath docs, Multiplexed analysis](https://qupath.readthedocs.io/en/stable/docs/tutorials/multiplex_analysis.html), CC BY 4.0.*

Sources: [Multiplexed analysis](https://qupath.readthedocs.io/en/stable/docs/tutorials/multiplex_analysis.html),
[Images: channels and colours](https://qupath.readthedocs.io/en/stable/docs/concepts/images.html),
[Classifications](https://qupath.readthedocs.io/en/stable/docs/concepts/classifications.html),
[InstanSeg](https://qupath.readthedocs.io/en/stable/docs/deep/instanseg.html).

## Viewing many channels

### Channel table (Brightness/Contrast)

- **What it is:** One row per channel with a visibility checkbox, name,
  colour and min/max display range, plus a histogram. Supports any bit depth.
  Display settings can be saved by name and applied to other images.
  Number keys toggle channels on and off; "Show grayscale" shows one channel.
- **How users use it:** Rename channels to marker names (paste a list of names
  into the table in one go); pick a handful of channels to show; adjust
  ranges per channel; save as a preset for the project.
- **Patina:** **MVP (P1)** for a channel table on 3–8 channels with names,
  colours and ranges (core is multichannel-ready); **Later (M)** for 40+
  channel ergonomics: search/filter, groups, saved presets, paste names,
  per-channel auto-range from percentiles.

### Channel viewer

![Separate panels for each fluorescence channel shown next to the merged view](../images/qupath/multichannel_viewer.jpg)

*Channel viewer. Source: [QuPath docs, Images](https://qupath.readthedocs.io/en/stable/docs/concepts/images.html), CC BY 4.0.*

- **What it is:** A window showing each channel side by side for the area
  around the cursor, so users can check marker positivity without toggling.
- **Patina:** **Later (M).** Very useful when checking classifiers.

### Bit depth and rendering

- **What it is:** 8, 16 and 32-bit (float) channels; display uses per-channel
  lookup tables, additive blending of colours.
- **Patina:** **MVP (P1)** for 8 and 16-bit with GPU additive blending
  (shader does the mapping so contrast changes are instant); float **Later
  (M)**. Tiles stay encoded/raw in the cache and are mapped on the GPU.

## Analysis

### Channel names as classes

- **What it is:** "Populate from image channels" creates one class per
  channel, so that marker classifiers can assign classes like `CD8`.
- **Patina:** **Later (M).**

### Cell detection on multiplex

- **What it is:** Watershed or StarDist on the nuclear channel (DAPI); every
  channel is then measured in nucleus, cytoplasm, membrane and cell
  compartments, named `Nucleus: CD3 mean` and so on. InstanSeg can use all
  channels at once and is channel-invariant.
- **Patina:** **MVP (P4)** builds the per-channel compartment measurements;
  **Later (M)** tunes it for 40+ channels (memory, columnar storage).

### Per-marker classifiers

- **What it is:** For each marker, either a single measurement threshold
  classifier with live preview, or a trained object classifier. Training a
  classifier per marker is made easier by "Create duplicate channel training
  images", which clones the image once per channel so each clone holds
  training for one marker.
- **How users use it:** Work through markers one at a time, save each
  classifier by marker name.
- **Patina:** **Later (M).** Design a single "marker gating" panel that walks
  through markers with a histogram, threshold and live preview, instead of
  duplicating images.

### Composite classifier and phenotypes

- **What it is:** Apply the per-marker classifiers in sequence; each cell gets
  a derived class listing its positive markers (`CD3: CD8: PD1`). Centroid
  display draws each cell as a small shape whose colours reflect the classes.
- **How users use it:** Create composite classifier, apply, then count
  phenotypes per annotation from summary measurements or export the table.
- **Patina:** **Later (M).** Add explicit phenotype definitions (for example
  "Cytotoxic T = CD3+ CD8+") on top of marker classes, which QuPath leaves to
  scripts.

### Spatial analysis

- **What it is:** Distances from cells to annotations and to the nearest cell
  of each class; Delaunay neighbour features; density maps by class.
- **Patina:** **Later (M)** for nearest-class distances and neighbourhoods;
  see [measurements.md](measurements.md).

### What QuPath does not do

QuPath has no built-in clustering (UMAP, Leiden), neighbourhood analysis or
cross-sample cohort statistics. Users export cell tables to Python or R tools
for that. **Patina:** keep exports clean (Parquet or AnnData-friendly CSV
with stable cell IDs and coordinates), and consider showing externally
computed cluster labels back on the slide as classes. Built-in clustering is
**Later**.

## Formats

QPTIFF (Akoya), OME-TIFF from CyCIF/MCMICRO, CODEX processed outputs, and
OME-Zarr are the main inputs. QuPath reads them through Bio-Formats (Zarr
since v0.7). **Patina:** confirm `wsi-rs` coverage for multichannel
OME-TIFF and QPTIFF before phase M starts.
