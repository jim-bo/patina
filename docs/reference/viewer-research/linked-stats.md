# Linked statistics

Plots of the detected cells (or any objects with measurements) that stay in
step with the slide: select cells in a plot and they light up on the image;
draw on the image and the plots show only those cells. In visualisation
research this is "coordinated multiple views" with "brushing and linking".

## What other tools do

| Tool | Views next to the image | Linking | Scale reported | Source |
| --- | --- | --- | --- | --- |
| **Facetto** (Krueger et al. 2020, TVCG) | Ridgeplots per marker with range sliders for gating; parallel coordinates; sortable, editable cell table; UMAP or PCA scatter; a **phenotype tree** of saved subsets | Selections in image, table or plots filter the others; cluster or class colours render on the cells in the image | 36- to 44-channel CyCIF, up to 376,286 cells; EM clustering of 10^3 cells in 0.05 s | [paper](https://pmc.ncbi.nlm.nih.gov/articles/PMC7045445/), [KB](https://github.com/jim-bo/knowledge-claude/blob/main/core/wiki/methods/facetto.md) |
| **Scope2Screen** (Jessup et al. 2022) | Histograms, radial marker chart and cell-type counts for the cells under the lens | Statistics follow the lens | ~100 GB images, up to 1.28 million cells | [paper](https://pmc.ncbi.nlm.nih.gov/articles/PMC8805697/), [KB](https://github.com/jim-bo/knowledge-claude/blob/main/core/wiki/methods/scope2screen.md) |
| **Visinity** (Warchol et al. 2023) | UMAP of per-cell neighbourhood vectors; split-triangle correlation matrix of cell types; parallel-coordinates composition view with sketch queries | Select a region on the image to search for similar neighbourhoods across a cohort; clusters drawn back on the tissue | Linear scaling to 10^7 synthetic cells; case studies of 1.3 and 2.6 million cells | [paper](https://pmc.ncbi.nlm.nih.gov/articles/PMC10043053/), [KB](https://github.com/jim-bo/knowledge-claude/blob/main/core/wiki/methods/visinity.md) |
| **SEAL** (Warchol et al. 2026, TVCG) | "Hybrid embedding": each cell's image cut-out drawn at its UMAP, t-SNE or PCA position, with semantic zoom and a density contour; SHAP feature importance per set; set operations (union, difference...) | Lasso in either view, imported clusters, spatial neighbours (k-NN or radius); selections outlined and spotlighted in both | Case studies: 22-marker CRC, melanoma with H&E plus multiplex IF | [paper](https://pmc.ncbi.nlm.nih.gov/articles/PMC13130870/), [KB](https://github.com/jim-bo/knowledge-claude/blob/main/domains/spatial-immuno-oncology/wiki/papers/warchol-2026-seal-spatially-resolved.md) |
| **Mistic** (Prabhakaran et al. 2022) | Whole images (or TMA cores) as thumbnails at t-SNE/UMAP positions, next to a live scatter coloured by metadata | Positional (same coordinates) plus hover; no brushing between canvases | Up to 210 images per canvas | [paper](https://pmc.ncbi.nlm.nih.gov/articles/PMC9278502/), [KB](https://github.com/jim-bo/knowledge-claude/blob/main/domains/spatial-immuno-oncology/wiki/papers/prabhakaran-2022-mistic-open-source.md) |
| **Vitessce** (Keller et al. 2025) | Scatter (embeddings), heatmap, cell-set tree, feature lists, spatial view with segmentations | Coordination scopes over 50+ parameters, including the selected cell set and hovered cell | Scatterplots of millions of cells, heatmaps of tens of thousands of features | [paper](https://pmc.ncbi.nlm.nih.gov/articles/PMC11725496/), [KB](https://github.com/jim-bo/knowledge-claude/blob/main/core/wiki/methods/vitessce.md) |
| **TissUUmaps 3** (Pielawski et al. 2023) | Plugins: histogram of counts in a drawn region; FeatureSpace (2D/3D UMAP or t-SNE linked to tissue); ClassV&QC (two classifications with a confusion matrix) | Selection in feature space highlights markers on the image, and back | 7 x 10^7 markers drawn with WebGL instancing; Vitessce stalled above 2 x 10^7 in the same test | [paper](https://pmc.ncbi.nlm.nih.gov/articles/PMC10149187/), [KB](https://github.com/jim-bo/knowledge-claude/blob/main/domains/spatial-immuno-oncology/wiki/papers/pielawski-2023-tissuumaps-3-improvements.md) |
| **histoCAT** (Schapiro et al. 2017) | t-SNE, PhenoGraph clusters, neighbourhood-interaction heatmap (permutation test) | "Round trip" between image and single-cell data | 29 phenotype clusters across a breast cancer IMC cohort | [paper](https://pmc.ncbi.nlm.nih.gov/articles/PMC5617107/), [KB](https://github.com/jim-bo/knowledge-claude/blob/main/domains/spatial-immuno-oncology/wiki/papers/schapiro-2017-histocat-cell-phenotypes.md) |
| **Mantis Viewer** (Parker Institute / CANDEL, open source) | Scatter, contour, histogram and heatmap plots (heatmaps by mean or median, normalised per marker or population) | Lasso or box selection makes a **population**, shown on the image and in other plots; selection is off while a plot is downsampled | Not reported | [docs](https://candelbio.github.io/mantis-viewer/plots) (no paper) |
| **Minerva** (Hoffer et al. 2020; Rashid et al. 2022) | Interactive UMAP of 2,000 sampled cells; segmentation masks coloured by cluster | Each UMAP point links to the cell's position | Pre-rendered stories | [paper](https://pmc.ncbi.nlm.nih.gov/articles/PMC9079188/), [KB](https://github.com/jim-bo/knowledge-claude/blob/main/core/wiki/methods/minerva.md) |
| **QuPath** ([docs](https://qupath.readthedocs.io/en/stable/docs/tutorials/density_maps.html)) | Measurement tables with histograms; density maps (counts, % positive) as an overlay; no scatter in core | Selecting a row selects the cell; density maps feed hotspot annotations | Desktop, whole slides | [../qupath/measurements.md](../qupath/measurements.md) |
| **ImaCytE** (Somarakis et al. 2021, TVCG) | Linked views for cell types and their microenvironments in imaging mass cytometry | Abstract only in the KB; details not checked | Not checked | [doi](https://doi.org/10.1109/TVCG.2019.2931299), [KB](https://github.com/jim-bo/knowledge-claude/blob/main/core/wiki/methods/imacyte.md) |

## What the figures in these papers show

The recurring figure types, which tell us which views users expect:

1. **Image beside an embedding** with a selection highlighted in both
   (Facetto Fig. 1, SEAL Fig. 1 and 6, Minerva/Rashid Fig. 4, Visinity).
2. **Distributions per marker**, as ridgeplots or histograms, with gating
   ranges (Facetto, Scope2Screen, Mantis).
3. **Class by marker heatmaps** of mean expression (Mantis, Vitessce, SEAL's
   SHAP heatmap).
4. **Neighbourhood statistics**: interaction heatmaps (histoCAT), cell-type
   correlation matrices and neighbourhood UMAPs (Visinity).
5. **Spatial density or cluster maps** drawn back on the tissue (QuPath
   density maps, Visinity clusters).
6. **Image glyphs in feature space**: cut-outs or thumbnails at embedding
   positions (SEAL, Mistic), which let users judge clusters by morphology.

## Design rules drawn from them

- **One selection, everywhere.** A single set of selected object ids that
  every view reads and writes; hovering is a second, lighter set. Saved
  selections become named **populations** (Mantis) or nodes in a tree
  (Facetto's phenotype tree keeps how each subset was made).
- **Scopes.** Statistics for "the whole slide", "in view", "in the lens",
  "in this annotation" and "in the selection" are the same computation over a
  different id set (Scope2Screen, TissUUmaps' region histogram).
- **Never drop selection when downsampling.** Mantis disables selection on
  downsampled plots. Draw millions of points with GPU instancing or binned
  density at low zoom (TissUUmaps), but keep the full id set for hit tests.
- **Embeddings are data, not a view setting.** Store UMAP or t-SNE
  coordinates as measurement columns, with the parameters and seed, so they
  can be imported (from scimap, Squidpy, SpatialData) or computed, and
  reproduced. Visinity reports its parameters (n_neighbors 50, min_dist 0.01).
- **Gates are classes.** A range on a ridgeplot or a lasso on a scatter can
  set a class on the selected cells through the Phase 4 object model, so
  the result is undoable and shows in QuPath-compatible exports.
- **Compare two sets** (SEAL's set operations, TissUUmaps' ClassV&QC) is a
  later step, but the data model should allow it.

## Interoperability

Single-cell tables move between tools as CSV and AnnData/SpatialData
([KB](https://github.com/jim-bo/knowledge-claude/blob/main/core/wiki/methods/spatialdata.md)).
Patina should export its cell table as CSV (done in Phase 4) and later as
AnnData-compatible Zarr, and import embedding and cluster columns from either.

## Patina

**Later, Phase 8 (Explore).** Depends on Phase 4 detections and
measurements. See [data-model.md](data-model.md) for the cell table,
selection model, views and commands.
