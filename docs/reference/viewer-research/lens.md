# Lens

A movable window on the slide whose contents are drawn differently from the
rest: magnified, other channels, another layer, or a registered image of a
neighbouring section. The surroundings stay in view, so the user keeps
context while inspecting detail ("focus+context").

## What other tools do

### Scope2Screen (Sorger lab and Harvard VCG, 2022)

Jessup et al., *Scope2Screen: Focus+Context Techniques for Pathology Tumor
Assessment in Multivariate Image Data*, IEEE TVCG 2022
([paper](https://pmc.ncbi.nlm.nih.gov/articles/PMC8805697/),
[KB source](https://github.com/jim-bo/knowledge-claude/blob/main/domains/spatial-immuno-oncology/wiki/papers/jessup-2022-scope2screen-focus-context.md),
[KB tool page](https://github.com/jim-bo/knowledge-claude/blob/main/core/wiki/methods/scope2screen.md)).
The reference design for this feature.

- **Magnification lenses:** a normal magnifier, a fisheye, and a "plateau"
  lens (75% of the radius at true resolution, the outer 25% compressed), with
  micron scale axes on the rim. Lens figure:
  Fig. 5 of the [paper](https://pmc.ncbi.nlm.nih.gov/articles/PMC8805697/).
- **Channel lenses:** single-channel, multi-channel, and a **split-screen
  lens** that shows CyCIF on one half and the registered adjacent H&E on the
  other (Fig. 4 of the [paper](https://pmc.ncbi.nlm.nih.gov/articles/PMC8805697/)).
  The H&E was registered to CyCIF with a non-rigid B-spline method beforehand.
- **Statistics beside the lens:** log2 histograms of each marker for the
  cells inside the lens (cut at the 1st and 99th percentiles), a radial chart
  of marker means against whole-slide means, and cell-type counts. Cells under
  the lens are found with a ball-tree range query.
- **HistoSearch:** finds regions whose greyscale histograms resemble the
  region under the lens (sliding window, chi-square distance, integral
  histograms), drawn as contours.
- **Rich snapshots:** save the lens region with its channels, colour ranges,
  the cells in scope and a note, in a side panel.
- **What users said** (three experts, 70 to 90 minute sessions): all agreed
  focus+context beat overview+detail; the split-screen lens was the most
  liked feature (3 of 3 strongly agree); similarity search got more cautious
  ratings. They found the **fisheye problematic because it distorts cell
  morphology** and preferred the plain magnifier; they preferred linear
  histograms to the radial chart.
- **Limits:** one local dataset at a time; users asked for spatial statistics
  (for example proliferation around immune clusters) that it lacked.

### Viv magic lenses (Gehlenborg lab, 2022)

Manz et al., *Viv: multiscale visualization of high-resolution multiplexed
bioimaging data on the web*, Nature Methods 2022
([paper](https://pmc.ncbi.nlm.nih.gov/articles/PMC9637380/),
[KB](https://github.com/jim-bo/knowledge-claude/blob/main/core/wiki/methods/viv.md)).
Viv renders full-bit-depth channels on the client GPU; colour maps, opacity,
channel visibility and affine transforms change with no new data transfer.
Custom WebGL shaders give "magic lenses" that apply a local transformation
such as rescaling brightness or filtering channels
(Fig. 1 of the [paper](https://pmc.ncbi.nlm.nih.gov/articles/PMC9637380/)). The
lesson for Patina: a lens is a second shader path over the tiles already
loaded, not a second viewer.

### psudo lens (2024 preprint)

Warchol et al., *psudo: Exploring Multi-Channel Biomedical Image Data with
Spatially and Perceptually Optimized Pseudocoloring*, bioRxiv 2024
([preprint](https://pmc.ncbi.nlm.nih.gov/articles/PMC11042212/),
[KB](https://github.com/jim-bo/knowledge-claude/blob/main/domains/spatial-immuno-oncology/wiki/papers/warchol-2024-psudo-exploring-multi.md)).
An interactive lens that re-optimises the colour palette and contrast limits
for the pixels inside it, and can show channel overlap and out-of-gamut
pixels. Blending is done in a perceptual space (OKLab colours mixed in CIE
XYZ). In a preregistered study with 150 people, its palettes beat standard
RGB palettes for estimating and comparing channel values, most clearly at four
channels. Relevant to Patina's default channel colours ([../omero/ux-patterns.md](../omero/ux-patterns.md))
and as a lens mode: "auto-contrast inside the lens".

### Minerva and Vitessce

Minerva has no lens; it guides users through waypoints with fixed channel
groups ([KB](https://github.com/jim-bo/knowledge-claude/blob/main/core/wiki/methods/minerva.md)).
Vitessce shows several views instead of one lens. Both are useful for the
"story" and "linked view" parts, not for this one.

### The lens design space (2025)

Mota, Sharlin and Alim, *Spatially-Embedded Lens Visualization: A Design
Space*, arXiv 2503.23441, 2025 (preprint)
([arXiv](https://arxiv.org/abs/2503.23441),
[KB](https://github.com/jim-bo/knowledge-claude/blob/main/domains/spatial-immuno-oncology/wiki/papers/mota-2025-spatially-embedded-lens.md)).
From 45 lens papers (2006 to 2020) they define seven dimensions. Patina's
choices for each, with the trade-offs the authors list:

| Dimension | Values in the paper | Patina v1 | Why |
| --- | --- | --- | --- |
| Position, orientation and scale | interactive; semi-automated | Interactive (follows pointer, or pinned); semi-automated "jump to next hotspot" later | Full control fosters exploration; automated targeting misleads when heuristics fail |
| Shape | fixed; user-driven dynamic (lasso, brush); data-driven dynamic (follows clusters or boundaries) | Fixed circle and rectangle; later "lens = any annotation" | Fixed is easy to use and build; an annotation-shaped lens reuses Phase 2 shapes |
| Dimensionality | 2D, 2.5D, 3D | 2D | Slides are 2D; z-stacks are not in scope |
| Effect scope | lens interior, side effects, separate view (from Tominski's schema) | Interior, plus a side panel of statistics | Matches Scope2Screen's statistics beside the lens |
| Effect imagery, encoding | how the effect is drawn | Replace, blend (opacity) and split (swipe line) | Split was the most liked mode in Scope2Screen |
| Viewpoint dependency | view-dependent or not | Not relevant in 2D | |

The authors adopt Tominski et al.'s model: a lens selects part of the data,
applies a function (alter, suppress or enrich) and joins the result back
into the view. The survey itself (Tominski et al., *Interactive Lenses for
Visualization: An Extended Survey*, Computer Graphics Forum 2017,
[doi:10.1111/cgf.12871](https://doi.org/10.1111/cgf.12871)) was not
ingested; its preprint host was unreachable from the research session.

## Lens sources for Patina

| Source inside the lens | Needs | Notes |
| --- | --- | --- |
| Same image, magnified (2x, 4x, 8x) | Nothing new | A second draw of the same tiles at higher zoom inside a clip circle; fetch the higher-resolution level for the lens area |
| Same image, other channels or display settings | Multiplex channel model (done in P1) | Its own `ChannelDisplay` list; the cheapest lens and the first to ship |
| Same image, auto-contrast inside the lens | Histogram of lens pixels | psudo-style; recompute ranges from the lens area each frame or on pause |
| Another layer: annotations, detections by class, a density map, a model output | Phase 2 and 4 layers | Toggle which overlay layers draw inside the lens only |
| A registered image (adjacent H&E, IHC, a restained round) | Registration and an overlay layer ([registration.md](registration.md)) | Tiles from the other slide, sampled through the transform. Show the expected alignment error on the lens rim |
| Statistics of what is under the lens | Phase 4 detections | Counts by class, marker histograms, mean against slide mean, in a side panel; also returned by `lens.stats` for agents |

Rendering: draw the base view, then draw the lens source into a clip region
(scissor for rectangles, a stencil or a fragment-shader discard for circles),
then the rim, scale ticks and a label. In split mode, the swipe line divides
the lens. Lens tiles go through the same cache with a lower prefetch
priority than the base view.

## Patina

- **Channel lens: Later (M).** Ships with the Multiplex phase: magnifier
  plus other channels of the same image, split and blend modes.
- **Registered-image lens and statistics: Later, Phase 7 and 8.** See
  [data-model.md](data-model.md).
- **Skip:** fisheye (distorts cell shape, rejected by the Scope2Screen
  experts); 3D lenses.
