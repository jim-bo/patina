# Proposed design: panes, layers, transforms, selections

How synced panes, the lens and linked statistics could fit Patina's
existing pieces: the `Viewport` in `patina-core`, the `Viewer` trait and
command `Registry` in `patina-api`, the `ProjectStore`, Phase 2 annotations
and Phase 4 detections. This is a proposal for review, not settled design.

## Coordinates

- **Slide space:** level-0 pixels of one slide, as `Viewport` uses today.
- **Physical space:** microns, from the slide's pixel size. Two views of the
  same slide, or a re-scan, link here.
- **Reference space:** the slide space of a chosen reference slide in a
  **registration group** (usually the H&E or the first CyCIF cycle). Every
  other slide in the group has a transform into it.

## Transforms

```rust
/// Maps level-0 pixels of one slide into reference space.
pub enum Transform {
    Identity,
    /// Row-major 2x3 matrix: rotation, scale, shear, translation.
    Affine([f64; 6]),
    /// An affine plus a coarse displacement field (non-rigid), sampled on a
    /// regular grid in reference space and interpolated bilinearly.
    Warp { affine: [f64; 6], field: DisplacementField },
    /// Applied in order; used for "registration, then a manual nudge".
    Chain(Vec<Transform>),
}

pub trait Mapping {
    fn forward(&self, p: Vec2) -> Vec2;        // slide -> reference
    fn inverse(&self, p: Vec2) -> Option<Vec2>; // reference -> slide
    /// Local linear part at p: gives the zoom and rotation a follower pane
    /// needs, also for non-rigid warps.
    fn jacobian(&self, p: Vec2) -> [f64; 4];
}
```

Stored in the project (a new `registration` table) with: fixed and moving
slide ids, the transform, method (`import`, `landmarks`, `auto-rigid`,
`auto-affine`, `external:<tool>`), landmark pairs, residual error in microns,
author and time. Registrations are revisioned like annotations, so a
server project keeps history (Phase 5).

## Panes and link groups

```rust
pub struct Pane {
    pub id: PaneId,
    pub slide: Option<SlideId>,
    pub viewport: Viewport,          // in this pane's slide space
    pub layers: Vec<LayerId>,        // what this pane draws, in order
    pub channels: Vec<ChannelDisplay>, // per-pane display settings
    pub link: Option<LinkGroupId>,
}

pub struct LinkGroup {
    pub id: LinkGroupId,
    pub mode: LinkMode,      // ScreenRelative | Physical | Offset | Registered
    pub link_zoom: bool,
    pub link_rotation: bool,
    pub shared_cursor: bool,
    /// Manual offset per pane for Offset mode, or a nudge on top of the
    /// registration in Registered mode.
    pub offsets: HashMap<PaneId, Transform>,
}

pub struct Layout { pub rows: u8, pub cols: u8, pub panes: Vec<PaneId>, pub focused: PaneId }
```

The existing single viewer becomes a layout with one pane, so nothing
changes for today's users and today's commands act on the focused pane.
When the driving pane's viewport changes, each follower's viewport is
`inverse(follower, forward(driver, centre))`, with zoom scaled by the
pixel-size ratio (Physical) or the Jacobian determinant (Registered).

## Layers

A pane draws an ordered list of layers. Today's `Layer` enum (overview,
annotations, fills...) is a list of UI toggles; data layers would be:

| Layer kind | Data | Transform |
| --- | --- | --- |
| `Image` | The pane's slide, with its channel displays | Identity |
| `RegisteredImage` | Another slide's tiles, with its own channel displays and an opacity | The registration into this pane's slide |
| `Annotations` | Phase 2 objects | Identity, or the registration when showing another slide's annotations |
| `Detections` | Phase 4 cells, coloured by class, a measurement or selection | As annotations |
| `DensityMap` | A raster (counts or % positive per area, Gaussian smoothed) in slide space, with a colour map | As annotations |
| `ModelOutput` | Tiles from a model (probability maps) | Identity |

Each layer has `visible`, `opacity`, `in_lens_only` and `owner` (for the
reader-study phase). The renderer samples `RegisteredImage` tiles through
the inverse transform: affine in the vertex shader; warps by a displacement
texture in the fragment shader.

## Lens

```rust
pub struct Lens {
    pub shape: LensShape,          // Circle { radius_pt } | Rect { w_pt, h_pt } | Annotation(ObjectId)
    pub anchor: LensAnchor,        // FollowPointer | Pinned(Vec2 /* slide space */)
    pub magnification: f64,        // 1.0 = same zoom as the pane
    pub source: LensSource,        // Channels(Vec<ChannelDisplay>) | Layer(LayerId) | Pane(PaneId) | AutoContrast
    pub mode: LensMode,            // Replace | Blend { opacity } | Split { angle }
    pub show_stats: bool,
}
```

One lens per pane at first. The lens's slide-space footprint is a scope for
statistics (below). `Pane(PaneId)` shows what another pane shows at the
same place, which reuses the link-group mapping.

## Cell table, selections and views

- **Cell table:** Phase 4's `Detections` store already holds id, centroid,
  outline, class and measurements per cell. Add typed columns for
  embeddings (`umap_1`, `umap_2` with the parameters and seed recorded) and
  cluster labels, importable from CSV or AnnData.
- **Spatial index:** an R-tree (`rstar`, already in the stack) over
  centroids, for "cells in view, lens or polygon" queries.
- **Selection:** one `SelectionSet` (a bitmap over cell row ids) for the
  whole app, plus a hover set. Every view reads it; every brush writes it
  through a registry command, so agents and scripts can do the same.
- **Populations:** named, saved selections with the query that made them
  (a gate range, a lasso polygon, a class, a set operation). Applying one as
  a class goes through the object model's undo.
- **Scopes:** `Slide`, `View(PaneId)`, `Lens(PaneId)`, `Annotation(ObjectId)`,
  `Selection`, `Population(name)`.
- **Views** (egui panels with a wgpu paint callback for points):
  histogram or ridgeplot per measurement with gate handles; 2D scatter of
  any two columns or the embedding (GPU instanced points; binned density at
  low zoom; hit tests on the full set); class by measurement heatmap; a
  summary card for the current scope. The views are dockable beside the
  panes.

## Commands and MCP tools

Every new action is a registry command with a JSON schema, so it appears as
an MCP tool and in `--automation` scripts (ids with `.` and `-` become `_`
for MCP, as today). Commands without a `pane` argument act on the focused
pane.

| Command | Arguments | Returns |
| --- | --- | --- |
| `layout.set` | `rows`, `cols` | pane ids |
| `pane.open` | `pane`, `slide` | |
| `pane.focus` / `pane.close` | `pane` | |
| `view.set` (existing viewport commands gain `pane`) | `pane`, `center_um` or `center_px`, `zoom` | viewport |
| `link.set` | `panes`, `mode`, `zoom`, `rotation`, `cursor` | link group |
| `link.nudge` | `pane`, `dx_um`, `dy_um`, `angle_deg` | |
| `registration.run` | `fixed`, `moving`, `method` (`rigid`, `affine`) | registration id, residual error |
| `registration.add-landmark` / `-remove` | `registration`, `fixed_px`, `moving_px` | residuals |
| `registration.import` | `path`, `format` (`valis`, `qupath`, `csv`, `zarr-field`) | registration id |
| `registration.export` | `registration`, `path` | |
| `layer.add-registered` | `pane`, `slide`, `opacity` | layer id |
| `layer.set` | `layer`, `visible`, `opacity`, `in_lens_only` | |
| `lens.set` | `pane`, `shape`, `radius`, `magnification`, `source`, `mode`, `pinned_at` | lens state |
| `lens.off` | `pane` | |
| `stats.summary` | `scope`, `columns`, `group_by` (class) | JSON: counts, means, quantiles, histograms |
| `stats.open-plot` | `kind` (`histogram`, `scatter`, `heatmap`), `x`, `y`, `color` | view id |
| `selection.set` | `ids` or `query` (`{"column": "CD8: Mean", "min": 0.3}`) or `polygon` or `population`; `op` (`set`, `add`, `remove`, `intersect`) | count |
| `population.save` / `population.apply-class` | `name` / `name`, `class` | |
| `embedding.compute` | `columns`, `method` (`umap`, `pca`), `params`, `seed` | column names |
| `density.create` | `class` or `filter`, `radius_um`, `measure` (`count`, `percent_positive`) | layer id |

`state_json` gains `layout`, `panes` (with viewports in slide and physical
units), `link_groups`, `lens`, `selection_count` and `populations`, so an
agent can see what the person sees. `screenshot` gains a `pane` argument
and an `all_panes` option. A useful agent pattern: "put the lens on each
tertiary lymphoid structure annotation, return `stats.summary` for the lens
scope, and take a screenshot of each", which needs no new tools beyond
these.

## Proposed phases

Two phases after Multiplex, plus one early item. Estimates are judgement,
part-time weeks, like the rest of the plan.

**In Multiplex: channel lens (about 1 week).** Magnifier and other-channel
lens on the same image, replace, blend and split modes, `lens.set`.
Gate: lens at 60 fps on a 40-channel CyCIF slide on the reference Mac.

**Phase 7, Compare (about 6 to 8 weeks).**

1. Layouts and panes; today's viewer becomes a one-pane layout; per-pane
   channels and layers; tile requests shared across panes.
2. Link groups: screen-relative, physical and offset modes; shared cursor;
   unlock, nudge, relock.
3. Transforms and the `registration` table; import from VALIS, QuPath and CSV.
4. Landmark registration in two linked panes, with residuals in microns.
5. Automatic rigid and affine registration on thumbnails (pure Rust).
6. `RegisteredImage` layers, registered link mode, registered-image lens with
   the expected error on the rim.
7. Commands, MCP tools and e2e tests for all of the above.

Gate: a 2x2 layout of four real slides stays at 60 fps with no blank tiles
on the reference Mac; on a public landmark set (ACROBAT or ANHIR), automatic
affine plus landmarks matches the published affine baselines; an agent can
open two slides, register them and screenshot the lens through MCP alone.
Non-rigid is a Rust port of VALIS's method (decided 2026-12-12), at the end of
the phase or just after it.

**Phase 8, Explore (about 6 to 8 weeks), after Phase 4 and Multiplex.**

1. Cell table columns for embeddings and clusters; CSV and AnnData import.
2. R-tree queries for scopes; `stats.summary` for slide, view, lens,
   annotation and selection.
3. Selection set and populations; brushing in the image (existing selection
   mode) writes it.
4. Views: histogram or ridgeplot with gates, scatter with GPU points and
   density binning, class by marker heatmap; all linked.
5. Density-map layers.
6. UMAP and PCA computed in-app (evaluate a Rust UMAP implementation; fall
   back to import only).
7. Commands, MCP tools and e2e tests.

Gate: on a 1-million-cell CyCIF slide, a lasso in the scatter highlights
the cells on the image in under 100 ms and panning stays at 60 fps with
the selection drawn; `stats.summary` for a lens scope returns in under
50 ms.

Later, not scheduled: SEAL-style image glyphs in the embedding,
Visinity-style neighbourhood search, set comparison of two populations,
HistoSearch-style "find similar regions".

## Decisions

- 2026-12-12: Compare (Phase 7) comes before Explore (Phase 8), since
  Compare needs no cell detection.
- 2026-12-12: registration stays in Rust. Non-rigid comes from a local
  Rust reimplementation of VALIS's approach (VALIS is MIT licensed; credit
  it in the code and docs), not a Python sidecar. VALIS depends on OpenCV,
  SimpleITK and PyTorch, so this is a port of the method, not vendored code.
- 2026-12-12: test pairs come from the public Orion CRC01 slide, cropped
  small by `scripts/make-registration-pairs.py` (see
  [registration.md](registration.md)); ACROBAT, ANHIR and HyReCo stay
  options for larger accuracy tests.
