# QuPath: measurements

Measurements are the output most users publish: counts, positive
percentages, H-scores, areas, densities, distances. QuPath separates
measurements stored on an object from those computed on demand, and shows
them in sortable tables with plots, maps and CSV export.

![Measurement list for one cell on the left; annotation table with summary and shape columns on the right](../images/qupath/measurement_types.jpg)

*The three kinds of measurement. Source: [QuPath docs, Measurements](https://qupath.readthedocs.io/en/stable/docs/concepts/measurements.html), CC BY 4.0.*

Sources: [Measurements](https://qupath.readthedocs.io/en/stable/docs/concepts/measurements.html),
[Exporting measurements](https://qupath.readthedocs.io/en/stable/docs/tutorials/exporting_measurements.html),
[Density maps](https://qupath.readthedocs.io/en/stable/docs/tutorials/density_maps.html),
[Commands: Measure and Analyze menus](https://qupath.readthedocs.io/en/stable/docs/reference/commands.html).

## Kinds of measurement

| Kind | What it is | Stored or computed | Patina |
| --- | --- | --- | --- |
| Measurement list | Name → number map on each object, written by commands (cell detection, add features). Mainly on detections; the features for classifiers. | Stored | **MVP (P4)** |
| Shape statistics | Area, perimeter, length, point count, centroid, and shape descriptors for each ROI, in µm when pixel size is known. | Computed | **MVP (P2)** for area, perimeter, length, count |
| Summary statistics | For annotations and TMA cores: counts of descendant detections per class, positive %, H-score, Allred score, cells per mm². | Computed, live | **MVP (P4)** |

QuPath's docs warn that users cannot always tell whether a measurement is
live or stored, and stored ones go stale when objects change. **Patina
design note:** make the distinction visible (for example an icon or column
group), and recompute summary values whenever the hierarchy under an
annotation changes.

## Viewing measurements

### Measurement table

![Detection measurement table with one row per cell and columns for class, centroid and nucleus area](../images/qupath/measurement_table.png)

*Detection measurement table. Source: [QuPath docs, Exporting measurements](https://qupath.readthedocs.io/en/stable/docs/tutorials/exporting_measurements.html), CC BY 4.0.*

- **What it is:** A table per object type (annotations, detections, TMA
  cores) for the current image, with thumbnails, sortable columns, a column
  filter, histograms and scatter plots. Selecting a row selects and centres the
  object in the viewer, and the reverse.
- **How users use it:** Measure > Show annotation/detection measurements, or
  the toolbar table button. Look at a histogram to pick a threshold; copy or
  save as CSV.
- **Patina:** **MVP (P2)** for an annotation table with shape statistics and
  CSV export; **MVP (P4)** for detection tables (virtualised rows for 10⁶
  cells), histograms and two-way selection. Scatter plots **Later**.

### Measurement maps

- **What it is:** Colour every detection by one measurement with a chosen
  colour map and adjustable range.
- **How users use it:** Measure > Show measurement maps; pick a measurement;
  drag the range sliders. Used to sanity-check features and thresholds.
- **Patina:** **MVP (P4).** Cheap on the GPU, and very useful.

### Measurement manager

- **What it is:** Lists measurement names on detections and deletes chosen
  ones to save memory or clean exports.
- **Patina:** **Later.**

### Annotation and TMA grid views

- **What it is:** A gallery of annotation or core thumbnails, sortable by a
  measurement.
- **Patina:** **Later.**

## Adding features

| Command | What it computes | Patina |
| --- | --- | --- |
| Add intensity features | Mean, standard deviation, min/max, Haralick texture and so on, per channel, at a chosen resolution, inside each object or a circle around it. | **MVP (P4)** for basic stats; Haralick **Later** |
| Add shape features | Area, perimeter, circularity, solidity, max/min diameter, and so on. | **MVP (P4)** |
| Add smoothed features | For each detection, a distance-weighted average of each measurement over neighbours (radius set in µm). Helps classifiers use context. | **MVP (P4)** |
| Distance to annotations 2D | For each detection, distance from its centroid to the nearest annotation of each class (0 inside). Signed version gives negative distances inside. | **MVP (P4)**; key for tumour-margin and infiltration studies |
| Detection centroid distances 2D | For each detection, distance to the nearest detection of each class. | **Later (M)** |
| Delaunay cluster features 2D | Builds a Delaunay graph of centroids; adds neighbour counts and cluster measures; can draw the graph. | **Later (M)** |

## Density maps

![Density map of positive tumour cell percentage overlaid on a slide](../images/qupath/density_map_tumor_positive_percent.jpg)

*Density map of positive tumour cells. Source: [QuPath docs, Density maps](https://qupath.readthedocs.io/en/stable/docs/tutorials/density_maps.html), CC BY 4.0.*

- **What it is:** A smooth map of object density (all cells, cells of a
  class, or the percentage positive) over a radius. Can find the N highest
  hotspots, threshold the map into annotations, or export it as an image.
- **How users use it:** Analyze > Density maps > Create density map; choose
  objects and radius; preview; "Find hotspots" for, say, a Ki67 hotspot
  score.
- **Patina:** **Later** (shortly after v0.1). Hotspot detection is
  clinically relevant for Ki67.

## Exporting measurements

- **What it is:** Save any table as CSV/TSV; the Measurement Exporter writes
  one combined table for chosen images in a project, filtered by object type
  and columns; scripts can write per-image or per-project tables.
- **How users use it:** Measure > Export measurements; pick images, object
  type, separator and columns.
- **Patina:** **MVP (P3/P4).** Per-image CSV at P2, project-wide export at P3,
  detections at P4. Consider Parquet as well as CSV for million-row tables.
