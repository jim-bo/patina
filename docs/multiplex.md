# Multiplex: compartments, gating, phenotypes and the channel lens

This is Patina's first multiplex phase (CyCIF, CODEX and other multiplexed
immunofluorescence). After cell detection (see [analysis.md](analysis.md)) it
measures every channel in each cell's compartments, calls each cell positive or
negative per marker, classifies cells into phenotypes, counts them per region,
and exports the calls so that two readers, or a reader and a model, can be
compared. It follows QuPath's conventions where QuPath has one, so a QuPath user
finds the same names: single-measurement thresholds per marker, composite
classes such as `CD3: CD8`, and `Negative` for a cell with no positive marker.

Everything is a command in the registry, so the menus, the `--automation`
scripts and the MCP server (`multiplex_set_gate` and so on) all do the same
thing.

![The gating panel and the channel lens on MCMICRO exemplar-001, cycle 6](screenshots/multiplex-cycif.png)

## Channel names

Multi-cycle images often arrive with channel names such as `cycle3_CD8`,
`R2 CD3`, `CD45 (cycle 6)` or `reg001_cyc002_ch003_CD20`, or with no names at
all. `multiplex.markers` lists the channels as markers: the marker name, the
cycle (when the name says), and whether it is a nuclear stain (DAPI, Hoechst,
DNA and DRAQ5) or a background/blank channel.

`multiplex.set-channel-names` (Analyze > Load channel names) renames the
channels from a plain list, from text, or from an MCMICRO `markers.csv`
(columns `cycle`, `marker_name`, optional `channel_number`, `background`,
`exposure`, `remove`). When the file lists more channels than the slide has,
as with one raw cycle of a CyCIF run, pass `cycle` to take that cycle's rows.
With a project slide open the names are saved with the slide. Cell detection
picks the nuclear channel by name (the earliest cycle's DNA/DAPI channel).

## Channel colours and ranges

Click a channel's colour to change it, and set its display range with the
two-handle slider under its histogram (the handle you press is the one that
moves) or, in the desktop app, by typing the numbers above it. They are pixel
values as stored in the image: **Black at** and anything less is black, **Full
colour at** and anything more has the channel's full colour. They change the
picture only, not measurements. Below the channels, **Auto** puts black at each channel's background level and saturates
the brightest 0.1% of pixels, and **Min/Max** and **Full range** use the
smallest and largest values or the whole pixel range. Each applies to every channel. Ranges
are set to Auto when a slide opens.

Where tissue covers less than half of the slide, as with core biopsies, Auto
saturates fewer pixels, the less tissue the fewer: 0.1% of a slide that is mostly glass can
be most of the cells a marker stains, which would show as solid blocks. The
nuclear stain (DAPI, Hoechst or DNA, by the channel's name) says where the
tissue is. It makes no channel more than
twice as dim as before, so that a speck of bright debris can't hide the cells.
Without a nuclear stain, Auto goes by the whole slide.

A slide opens with its first channels shown, but not those whose name says that they hold
no marker (blank, background, autofluorescence, a control), nor the nuclear stain of
later cycles, which repeats the first one's. They are in the list, to show with a click.

Default colours follow QuPath and OMERO: the colour stored in the file first,
then the name (nuclear stains such as DAPI or Hoechst in blue, a fluorophore
such as `Opal 570` or `AF647` by its emission), then the emission wavelength
(blue below 500 nm and green to 560 nm as in OMERO; Patina then uses yellow,
red, magenta and cyan rather than OMERO's all-red), then QuPath's palette by
channel number. A single channel is white.

The bottom left of the viewer shows the pixel under the pointer: its position, and the raw
value of each visible channel in its colour (R, G, B for brightfield), read
from the pyramid level on screen.

## Channel views

A 19-channel panel is easier to read a few markers at a time. **Views** are
named channel sets with their colours, such as "Lymphocytes" (Hoechst,
CD45RO, CD20, CD3, PD-1): one tap on a view in the channel panel shows its
channels in its colours and hides the rest, keeping each channel's range.
The button of the view on screen is highlighted. Views are saved with the
slide's display, so the web viewer and the view-only site have them too.

Catalog datasets with a Minerva story (ORION CRC) bring the authors' own
groups as views (see the catalog reference). `channels.save-view` saves
the channels shown now as a view, `channels.delete-view` removes one,
`channels.views` lists them (with any markers a slide lacks) and
`channels.view` shows one.

For a public dataset with a [mapping](reference/mappings.md) (ORION CRC so
far) the channels carry clean marker names, `CD68` rather than
`06_CD68_Argo535`, and the groups say what they show. Hover a channel for its
dye, antibody, purpose and source, and a view for its published name. Slides
already in a project keep their published names until someone chooses
**Review…** in the channel panel and takes the clean ones
(`channels.clean-names`); **Details** there goes back.

## Measuring compartments

Analyze > Measure cell compartments (`multiplex.measure`) measures each channel
in four compartments of every detected cell:

| Compartment | Pixels |
|---|---|
| Nucleus | inside the nucleus outline |
| Cytoplasm | inside the cell but outside the nucleus |
| Membrane | the band within `membrane_um` (default 1 µm) of the cell outline |
| Cell | the whole cell |

Statistics are `mean` (default), `median`, `std`, `min`, `max` and `total`.
Columns are named as in QuPath: `Cell: CD3 mean`, `Nucleus: DNA_6 mean`.
It runs in the background at full resolution by default (`pixel_size_um`
measures at a coarser level), in blocks of about 64 MB across up to eight
threads, and can be cancelled like detection. On an RGB slide it measures the
haematoxylin and eosin optical densities from colour deconvolution instead.

## Gates: calling cells positive

A gate is a threshold on one measurement for one marker (default: the Cell
mean, else Membrane, Nucleus, Cytoplasm). Above the threshold a cell is
positive. Set it by value, or automatically:

- `otsu` on the values, `otsu-log` on log values (the default, because
  marker intensities are skewed), or `percentile:N`.

In the gating panel (Analyze > Gating panel) each marker has a checkbox, its
threshold, the share of positive cells, and a menu for the auto methods and the
measurement. Clicking or dragging on the marker's histogram moves the
threshold; the cells' colours and classes update as you go.

A reader can override one cell's call for a marker (`multiplex.override`,
by object id or table row). Overrides are kept with the gating and win over the
threshold.

## Phenotypes

Without phenotypes each cell's class is the list of its positive markers in
marker order (`CD3: CD8`), or `Negative`. With phenotypes, each one names the
markers that must be positive and those that must be negative, and an optional
parent:

```json
{"name": "T cell", "positive": ["CD3"]}
{"name": "Cytotoxic T", "positive": ["CD8"], "parent": "T cell"}
{"name": "Helper T", "positive": ["CD4"], "negative": ["CD8"], "parent": "T cell"}
```

A cell takes the most specific phenotype whose rules (its own and its
ancestors') it matches; a cell that matches none is `Other`. Phenotypes have
colours (picked from an unused palette entry unless you set one), and
detections are drawn in their phenotype's colour.

The whole gating (gates, phenotypes, overrides, author and time) is one JSON
document (`"format": "patina-gating"`, version 1). Save it with
`multiplex.save-gating` and apply it to another slide with
`multiplex.load-gating` or `multiplex.set-gating`. It is also saved inside the
detections, so it comes back with a project slide.

## Counts per region

`multiplex.counts` gives, for each area annotation (or the whole slide), the
number of cells per phenotype and positive cells per marker, with densities in
cells/mm² when the pixel size is known. `multiplex.export-counts` writes the
same as CSV.

## Exporting and comparing calls

`multiplex.export-positivity` writes one row per cell: `Image`, `Object ID`
(stable across sessions), `Parent` annotation, centroid, `Class`, a
`Positive: <marker>` column per gated marker (1 or 0), and the measurements the
gates use. Next to it goes `<file>.gating.json`, the gating that produced it.

`multiplex.compare` takes two sets of calls (`a` and `b`: `"current"`, a
positivity CSV, or a gating JSON applied to the current cells), matches cells by
object id, and reports for each marker the agreement, Cohen's kappa, positive
counts and the 2×2 table, the mean kappa across markers, and class agreement.
This is what the reader-study phase uses to compare readers with each other and
with a model.

## The channel lens

View > Channel lens (`K`) shows a magnified circle under the pointer that
renders a different set of channels from the main view, in the style of
Scope2Screen's lens (no fisheye distortion): for example the main view shows
DNA and CD45 while the lens shows CD3 and CD8 at 3× over the same cells.
`lens.set` changes the magnification, radius, channels and position (or pins
it), and can draw the outlines of the cells inside it; `lens.stats` returns
those cells' classes and mean marker values. The lens is a second tile renderer
clipped to the circle, so it costs one extra set of tile draws.

## Channel blending on the GPU

Multichannel tiles reach the GPU as raw channel planes, one texture array
layer per channel (`R16Uint` for 8 and 16-bit data, `R32Float` for 32-bit).
A blend pass in `crates/patina-app/src/render.rs` turns them into the tile's
RGBA texture with each channel's colour, min/max and gamma (the formula of
`patina_core::composite`, which stays as the CPU reference for the overview,
thumbnails and the wand), then builds the mips on the GPU. Every draw path
(the view, the channel lens, Compare panes and overlays) samples that RGBA
texture, so they are unchanged.

What a display change costs:

- Colour, range, gamma, or hiding a channel: no reads. Tiles drawn in the
  last frame are re-blended at once; other cached tiles when next drawn.
- Showing a channel: only that channel is read for each tile on screen, and
  merged with the planes the tile already has.
- Until a newly shown channel has been read, a tile shows the visible
  channels it has, so switching channel views changes the picture at once.
  A tile with none of them keeps its last picture until one arrives.
- Channel planes are kept for at most 1.5 GB of tiles
  (`PATINA_GPU_CHANNEL_MB` changes it). Tiles past it keep only their blended
  RGBA and are read again after a display change.
- More than 256 visible channels in one tile fall back to CPU blending.

`state` reports `tiles_read`, `gpu_blends` and `gpu_channel_bytes`, so tests
and agents can check that a display change read nothing.

## Commands (and MCP tools)

| Command | What it does |
|---|---|
| `multiplex.panel` | Show or hide the gating panel |
| `multiplex.markers` | Channels as markers (cycle, nuclear, background) |
| `multiplex.set-channel-names`, `multiplex.load-markers` | Rename channels from `names`, `markers_text` or `markers_csv` (+ `cycle`) |
| `multiplex.measure-dialog`, `multiplex.measure` | Measure `compartments`, `stats`, `channels`, at `pixel_size_um`, with `membrane_um` |
| `multiplex.gating` | Gates, phenotypes and overrides with positive counts |
| `multiplex.set-gate`, `multiplex.remove-gate` | `marker`, `measurement`, `threshold` or `auto` |
| `multiplex.set-phenotype`, `multiplex.remove-phenotype` | `name`, `positive`, `negative`, `parent`, `color`, `rename` |
| `multiplex.set-gating`, `multiplex.save-gating`, `multiplex.load-gating` | The gating as JSON or a file |
| `multiplex.override` | One cell (`id` or `index`), `marker`, `positive` (true, false or null to clear) |
| `multiplex.histogram` | A marker's histogram and threshold |
| `multiplex.counts`, `multiplex.export-counts` | Counts and densities per region |
| `multiplex.export-positivity`, `multiplex.compare` | Export calls; compare two readers |
| `view.lens`, `lens.set`, `lens.state`, `lens.stats` | The channel lens |

## Testing

- `crates/patina-core/src/multiplex.rs` and `markers.rs`: unit tests for
  gating, phenotype hierarchies, auto thresholds, counts, CSV round trips,
  kappa, and channel-name parsing.
- `crates/patina-analysis/src/compartments.rs`: compartment pixels and
  statistics on known shapes.
- `crates/patina-app/tests/multiplex.rs`: on the synthetic multiplex demo
  (whose marker pattern is known), detect, measure, gate CD3/CD8 with
  `otsu-log` and check the calls against the ground truth (over 97% correct),
  phenotypes, overrides, counts, exports, compare, and snapshots of the
  gating panel and the lens.
- `real_cycif_cycle` in the same file runs on real data when
  `PATINA_TEST_CYCIF` (MCMICRO `exemplar-001-cycle-06.ome.tiff`, keep its
  file name: the OME-XML refers to it), `PATINA_TEST_CYCIF_MARKERS`
  (`markers.csv`) and `PATINA_TEST_MODELS` (and `PATINA_MODELS`, a folder
  with the `stardist-fluo` model, downloaded as
  [Installing the models](analysis.md#installing-the-models) describes) are set. On
  2026-12-12 it detected 2,278 nuclei on `DNA_6` in 2.8 s, measured 16 values
  per cell in 0.2 s (release build, cloud CPU), and Otsu-log called 35% ELANE+,
  14% CD57+ and 41% CD45+.

## Performance gate

The plan's gate: a 50-channel OME-Zarr over 100 GB opens and pans smoothly,
and toggling a channel redraws in under 100 ms. Make the file with

    cargo run --release -p patina-slide --example make_big_zarr -- big.ome.zarr

(50 channels, 40,000 x 30,000 uint16, 1024-pixel zstd chunks as bioformats2raw
writes them: 120 GB of samples at full resolution, about 48 GB on disk), then
run `patina big.ome.zarr --bench`. On a multichannel slide `--bench` pans for
8 s, times 30 channel toggles (hide a shown channel, show it again, show a
channel not read yet), shows every channel and pans again. A toggle is timed
from the change to the frame after every visible tile is current.
`--bench` opens slides outside the slide library, so it always starts from
the default display settings.

## Not yet

- Threshold suggestions from a reference population, cluster-based phenotyping
  (UMAP, Leiden) and linked plots: Phase 8, Explore.
- A lens over a different registered image: Phase 7, Compare.
