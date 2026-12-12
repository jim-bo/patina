# Viewer research: synced panes, lenses, linked statistics

Research for three post-v0.1 features the owner asked for in December 2026:

1. **Synced panes**: several viewers side by side that move together.
2. **Lens**: a magnifying glass that shows other channels, another layer or a
   registered (aligned) image inside a movable window.
3. **Linked statistics**: plots of the cells (or other detected objects) that
   stay in step with the image: histograms, density maps, UMAPs, with brushing
   and linking in both directions.

The research draws on the owner's knowledge base,
[jim-bo/knowledge-claude](https://github.com/jim-bo/knowledge-claude), which
already compiles most of the Sorger lab and Harvard Visual Computing Group
viewer papers (Minerva, Facetto, Scope2Screen, Visinity, psudo, SEAL), the
Gehlenborg lab tools (Viv, Vitessce), TissUUmaps 3, histoCAT, SpatialData and
the slide-registration literature (ASHLAR, PALOM, VALIS, ACROBAT, ANHIR). Four
gap sources were added for this work in
[knowledge-claude PR 42](https://github.com/jim-bo/knowledge-claude/pull/42):
Mistic (image t-SNE), Hyper-Stain Inspector (synced registered serial
sections), ImaCytE (abstract only) and a 2025 design space for lens
visualisations.

## Pages

| Page | What it covers |
| --- | --- |
| [synced-panes.md](synced-panes.md) | Multi-pane layouts and how other tools link them; what "same position" means across different slides |
| [lens.md](lens.md) | Lens designs in Scope2Screen, Viv, psudo and the visualisation literature; what pathologists liked and rejected |
| [linked-stats.md](linked-stats.md) | Coordinated views of cells: Facetto, Visinity, SEAL, Mistic, Vitessce, TissUUmaps, Mantis, histoCAT, QuPath |
| [registration.md](registration.md) | What alignment the lens and synced panes need, how accurate it can be, and which tools to borrow from |
| [data-model.md](data-model.md) | Proposed Patina design: panes, layers, transforms, selections, and the commands and MCP tools |

## Findings in one screen

- **The lens is the best-liked idea in the literature we have.** In the
  Scope2Screen user study the split-screen lens (CyCIF beside registered H&E)
  was the most liked feature (three of three experts strongly agreed), and all
  three preferred focus+context to overview+detail. They rejected the fisheye
  lens because it distorts cell shape. Viv shows the same lens can be a shader
  effect on the client GPU, which suits Patina's wgpu renderer.
- **Linked views are standard; the image is always one of them.** Facetto,
  Visinity, SEAL, Vitessce, TissUUmaps and Mantis all pair the slide with
  feature-space plots and carry selections both ways. The common pieces are a
  per-cell table (id, centroid, outline, class, measurements), one shared
  selection, and named populations. Statistics computed for "what is under
  the lens" or "what is in view" recur (Scope2Screen, TissUUmaps' histogram
  plugin).
- **Synced panes are simple until slides differ.** QuPath, napari's grid mode
  and Hyper-Stain Inspector lock pan and zoom; for different sections the
  link has to go through a registration transform. A slide-to-slide transform
  in microns, applied to the viewport centre, is enough for rigid and affine
  alignment; non-rigid alignment needs the local Jacobian.
- **Registration accuracy decides what the overlay can promise.** Re-stained
  or same-section pairs reach about 1 to 2 µm, so cell-level overlay works
  (Orion's same-section H&E and IF; restained HyReCo median 0.9 to 2.2 µm).
  Consecutive sections are 6.5 to 24 µm median, and non-consecutive H&E-to-IHC
  pairs 60 to 123 µm at the 90th percentile (ACROBAT), so the lens is
  region-level there and the UI must say so.
- **Scale targets exist.** TissUUmaps 3 draws up to 7 x 10^7 markers with
  WebGL instancing, Vitessce stalled above 2 x 10^7; Scope2Screen handled
  images of about 100 GB and 1.3 million cells. A desktop wgpu build should
  aim for millions of cells in a scatter with interactive brushing.

## Proposed phases

Added to the plan doc as two phases after Multiplex (details and gates in
[data-model.md](data-model.md#proposed-phases)):

- **Phase 7, Compare:** multi-pane layouts with linked navigation, slide
  registration (import, landmarks, automatic rigid and affine; non-rigid
  later), registered overlay layers and the lens.
- **Phase 8, Explore:** a cell table, linked histogram, scatter and embedding
  views with brushing, density-map layers, populations, and statistics for the
  lens, the view and annotations.

Decided 2026-12-12: Compare comes before Explore.

A channel-only lens (other channels of the same image, no registration) is
cheap and can ship early with the Multiplex phase.

## Images and licences

No figures are copied. Each page links to the figure in the open-access paper
(PubMed Central or the publisher) and names the source. Text is our own
summary; short quotes are marked. Claims trace to the knowledge base pages
linked on each page, which cite the papers line by line.

Researched 2026-12-12.
