# Explore: linked plots, populations, embeddings and density maps

Explore is Patina's Phase 8. It treats the detected cells as data to look
at: one cell selection is shared by the slide, the measurement table and
every plot, so cells brushed in a scatter plot light up on the tissue, and
cells drawn around on the tissue show up in the plots. In visualisation
research this is "coordinated multiple views" with "brushing and linking";
[the research notes](reference/viewer-research/linked-stats.md) compare the
tools it borrows from (Facetto, Scope2Screen, Mantis Viewer, Vitessce,
TissUUmaps, QuPath's density maps).

It needs detections (Analyze > Detect cells) and works best with
compartment measurements and gates from [multiplex.md](multiplex.md), but any
measurement column can be plotted, including H&E nucleus measurements.

Everything is a command in the registry, so the panel, `--automation`
scripts and the MCP server (`selection_set`, `stats_summary` and so on) do the
same thing. A lasso on a scatter plot is a `selection.set` call with a
`lasso` query, exactly as an agent would send it.

![The Explore panel: a CD8 histogram and a PCA scatter brushed together, the selected cells in yellow on the slide, and a density map](screenshots/explore.png)

## The cell selection

Analyze > Explore panel (`explore.panel`) opens **Select and plot** in the Cells card. Its
top line counts the selected cells. Ways to select:

| Where | How |
|---|---|
| Scatter plot | Drag a lasso around points; click a point |
| Histogram | Drag across a range of values |
| Heatmap | Click a class row |
| Slide | Click a cell; or selection mode (S) with the rectangle, ellipse, polygon or brush: the shape selects the annotations and the cells inside it |
| Measurement table | Click a row; "Selected" shows only the selected cells |
| Panel | Clear, Invert, Go to (centre the view), In annotation (cells in the selected area annotations), a population's Select |

Shift adds to the selection, Alt removes from it, and Cmd (Ctrl) keeps only
the cells in both. On the slide the selected cells are outlined in yellow and
the rest fade; zoomed far out they are yellow dots. The plots draw the
selection in the same yellow.

`selection.set` takes a query and an `op` (`set`, `add`, `remove`,
`intersect`). A query is any of:

- `column` with `min` and/or `max`: a measurement range
- `class`: cells of a class (`""` for unclassified)
- `population`: a saved population
- `polygon` (level-0 `[[x, y], ...]`), `rect` (`[x, y, width, height]`),
  `circle` (`{center, radius}`), `annotation` (an area annotation's id,
  holes respected)
- `lasso`: `{x: column, y: column, points}` in measurement units
- `ids` (numbers or the UUIDs of the CSV and GeoJSON exports) or `indices`
  (table rows)
- `scope`: see below
- `query`: the general form, tagged by `kind` (`range`, `class`, `polygon`,
  `rect`, `circle`, `lasso`, `population`, `ids`, `all`, `and`, `or`, `not`)

Several criteria in one call are combined with "and". `selection.get` returns
the selection's count, rows, ids, bounds and class counts.

## Scopes and statistics

A scope is the set of cells a statistic is computed over. They are all the
same computation over a different set:

| Scope | Cells |
|---|---|
| `slide` | every cell |
| `view` | cells on screen |
| `lens` | cells under the channel lens (View > Channel lens) |
| `selection` | the selected cells |
| `annotation` | cells in the selected area annotations; or `{"annotation": id}` |
| `{"population": name}` | a saved population |

`stats.summary` gives the cell count, class counts, and per measurement the
count, mean, standard deviation, 5th, 25th, 50th, 75th and 95th percentiles,
minimum and maximum, optionally per class (`group_by: "class"`). Measurement
names take `*` as a wildcard (`"Cell: * mean"`). `stats.histogram` bins one
measurement with the selected cells counted apart; `stats.class-means` is the
data of the heatmap. The panel's Summary section shows class counts for the
slide, the view or the selection.

A pattern for agents: put the lens over each region of interest and ask for
`stats.summary` with `scope: "lens"`, or pass each annotation's id.

## Plots

The Plots row adds a histogram, a scatter plot or a heatmap
(`stats.open-plot` with `kind`, `x`, `y`, `columns`, `log`; `stats.set-plot`
changes one and `stats.close-plot` closes it). Plots show every cell, with
the selection on top:

- **Histogram**: 60 bins between the 0.5th and 99.5th percentiles (outliers
  fall in the end bins), counts on a log axis by default because marker
  intensities are skewed. Drag across a range to select it.
- **Scatter**: every cell in its class colour up to 30,000 cells; above
  that, binned density with the selected share of each bin in yellow. The
  lasso always tests every cell, so nothing is lost to the binning (Mantis
  Viewer turns selection off on downsampled plots; Patina does not).
- **Heatmap**: the mean of each measurement per class, as z-scores across
  classes (blue low, red high). Click a row to select that class.

## Populations

A population is a named, saved set of cells: "Save selection" in the panel,
or `population.save` with a name and either nothing (the current selection)
or a query. It keeps the cells' ids and the query that made it, and is saved
with the detections in the project. `population.combine` makes the union,
intersection or difference of two; `population.apply-class` sets the cells'
class to the population's name (or another class), so it shows in counts and
in QuPath-compatible exports, coloured like the population. Gating again
re-classifies those cells. Saving, combining and deleting a population, and
classing its cells, can be undone.

## Embeddings: UMAP and PCA

Embedding > Compute (`embedding.compute`) reduces standardised measurements
(by default the cell means of a multiplex slide, else the nucleus means) to
two dimensions and writes them back as measurement columns, `UMAP 1` and
`UMAP 2` or `PC 1` and `PC 2`, so they are saved, exported to CSV and plotted
like any other. The method, input columns, parameters and seed are recorded
with the detections (`explore.state` lists them), so a result can be
reproduced. A scatter of the result opens.

- **PCA**: the covariance of the standardised measurements, diagonalised
  with Jacobi rotations; reports the variance each component explains.
- **UMAP**: written in Rust from McInnes, Healy and Melville (2018) and
  umap-learn's defaults (15 neighbours, `min_dist` 0.1, 5 negative samples,
  `a` and `b` fitted to `min_dist` as umap-learn does). It works on the
  first 10 principal components, finds exact nearest neighbours with a k-d
  tree, builds the fuzzy simplicial set and optimises with stochastic
  gradient descent. Two differences from umap-learn: it starts from PCA
  rather than a spectral layout, and above `sample` cells (default 20,000)
  it fits a random sample and places the other cells at the
  membership-weighted mean of their nearest fitted neighbours, without
  further optimisation. It is single-threaded and gives the same result for
  the same seed on every platform. UMAP of more than 5,000 cells runs in the
  background; `analysis.status` reports when it is done (`wait` overrides).

`embedding.import` reads coordinates, cluster labels or any per-cell columns
from a CSV written by another tool (scanpy, scimap, Squidpy), matched by the
`Object ID` UUIDs of Patina's own CSV export, by numeric id, or by row order;
`class_column` sets a label column as the cells' classes.

## Density maps

Density maps (`density.create`) draw, over the slide, the number of cells
per mm² or the percent of them that are positive (a class, population or
query), smoothed with a Gaussian whose sigma is `radius_um` (default 50 µm),
as QuPath's density maps do. Pick the cells and what counts as positive in
the panel's Density maps section. The map is a raster of at most 1,024
pixels on the long side, coloured with viridis, with a colour bar in the
corner of the slide. "Peak" centres the view on the hotspot, which
`density.create` and `density.list` also return; `density.value` reads the
value at a point. View > Show density maps hides them all.

## Speed

Measured on the cloud test machine (release build, one thread):

| Task | Time |
|---|---|
| Lasso query over a scatter of 1,000,000 cells (283,000 selected), before redrawing | 48 ms |
| Lens scope (circle) and its summary, 1,000,000 cells | 2 ms |
| UMAP of 200,000 cells with 12 measurements (fit on 20,000) | 18 s, in the background |

The Phase 8 gate also asks for 60 fps panning with a million-cell selection
drawn on the reference Mac, which has not been measured yet.

## Not yet

- AnnData/Zarr import (CSV only for now).
- SEAL-style image cut-outs at embedding positions, searches by
  neighbourhood (Visinity), and comparing two populations side by side.
  Distances and neighbours are in [Distances between cells](spatial.md).
- Plots of one slide at a time; nothing across a project yet.
- The scatter draws points with egui meshes; a GPU point renderer would
  allow every point to be drawn beyond 30,000.
