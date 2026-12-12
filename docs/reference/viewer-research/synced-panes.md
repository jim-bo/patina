# Synced panes

Several viewers in one window, each showing a slide, that pan and zoom
together. Pathologists use this to read an H&E beside its IHC or multiplex
sections; researchers use it to compare two channel sets of one image, or
two analysis results.

Knowledge base pages are under
`https://github.com/jim-bo/knowledge-claude/blob/main/` (KB below).

## What other tools do

| Tool | Layout | What is linked | How the link is computed |
| --- | --- | --- | --- |
| **QuPath** ([docs](https://qupath.readthedocs.io/en/stable/docs/starting/viewing.html)) | Grid of viewers (View > Multi-view, add or remove rows and columns); drag a slide from the project into a pane | Pan, zoom and rotation, when "Synchronize viewers" is on | Same relative movement in every pane; no registration. Interactive image alignment and the Warpy extension do alignment separately (see [../qupath/viewer.md](../qupath/viewer.md#multi-viewer-grid-and-synchronised-viewers)) |
| **Hyper-Stain Inspector** (Trahearn et al. 2017, [paper](https://pmc.ncbi.nlm.nih.gov/articles/PMC5514061/), [KB](https://github.com/jim-bo/knowledge-claude/blob/main/domains/spatial-immuno-oncology/wiki/papers/trahearn-2017-hyper-stain-inspector.md)) | Up to 16 serial-section slides; one panel per slide with a close-up view, an overview and a score box (Fig. 1 of the [paper](https://pmc.ncbi.nlm.nih.gov/articles/PMC5514061/)) | "Simultaneous slide manipulation" after registration | One rigid transform per slide into a user-chosen reference slide. The paper does not say how a pan is passed between panels |
| **Chen et al. 2015** (Microscopy and Microanalysis, [figure](https://pmc.ncbi.nlm.nih.gov/articles/PMC4729564/figure/F2/)) | Two WSIs side by side (H&E and P63/SMA) | Pan and zoom; annotations drawn on one appear on both | User rotates, scales and pans the two into alignment, then locks the relative transform. Users can unlock, nudge and relock |
| **napari** grid mode ([example](https://napari.org/stable/gallery/grid_mode.html)) and NAP-9 ([proposal](https://napari.org/dev/naps/9-multiple-canvases.html)) | Grid mode tiles layers in one canvas; NAP-9 (provisionally accepted, 2023) adds several views per window | Grid mode shares one camera and one set of dimensions | NAP-9 gives each view its own layer list, dims, canvas and camera; camera linking modes are left open. Layers carry their own affine transform into world coordinates |
| **Vitessce** (Keller et al. 2025, [paper](https://pmc.ncbi.nlm.nih.gov/articles/PMC11725496/), [KB](https://github.com/jim-bo/knowledge-claude/blob/main/core/wiki/methods/vitessce.md)) | Any number of views in a grid, defined in a JSON config | Over 50 parameters, including spatial target and zoom, through named **coordination scopes** | Views that share a scope value move together; a view can be in one scope for zoom and another for channel settings. The whole layout is a JSON document shareable by URL |
| **Scope2Screen** (Jessup et al. 2022, [paper](https://pmc.ncbi.nlm.nih.gov/articles/PMC8805697/), [KB](https://github.com/jim-bo/knowledge-claude/blob/main/core/wiki/methods/scope2screen.md)) | One overview with a split-screen lens instead of two panes | The lens content follows the lens | H&E registered to CyCIF beforehand with a non-rigid B-spline method |
| **OMERO.figure** ([../omero/figure-and-apps.md](../omero/figure-and-apps.md)) | Static figure panels | Panels can share a viewport for figure making | Same image region, no live link |

## Ways to link panes

1. **Screen-relative** (QuPath's sync): every pane moves by the same number of
   screen points and zooms by the same factor. Works for any slides, but drifts
   apart as soon as slides differ in pixel size or position.
2. **Physical, unregistered:** link the viewport centre in microns and the
   zoom in microns per screen point. Correct for two views of one image
   (different channels, a result overlay), and for re-scans of one slide.
3. **Offset lock** (Chen 2015): the user aligns panes by eye, then locks
   the offset, rotation and scale between them. This is a hand-made rigid
   transform and needs no registration code. Cheap, and pathologists already
   do it.
4. **Registered:** each slide has a transform into a shared reference frame
   (see [registration.md](registration.md)). The viewport centre of the
   driving pane is mapped through the transforms; zoom and rotation follow
   from the transform's local scale and angle. For non-rigid transforms, use
   the Jacobian at the centre point, so the view stays locally correct even
   if far edges disagree.

A good default is: physical link for panes showing the same image, offset
lock for different slides with no registration, registered link once a
registration exists. The pane header should show which mode is active.

## Behaviour to copy

- **One driver at a time.** The pane under the pointer drives; the others
  follow. This avoids feedback loops and matches QuPath.
- **Shared cursor.** Draw a small crosshair in every follower at the mapped
  pointer position. Hyper-Stain Inspector and the Chen tool both rely on the
  eye to match structures; a shared cursor makes it explicit (our design
  suggestion; no source here measures it).
- **Unlock, nudge, relock** (Chen 2015). Let the user fix a small local
  misalignment without re-running registration; store the correction as an
  extra translation on top of the registration.
- **Annotations follow the transform.** Drawing in one pane can show the
  shape in the others, mapped through the transforms (Chen 2015). DeeperHistReg
  and VALIS also warp annotations and masks between slides
  ([KB registration page](https://github.com/jim-bo/knowledge-claude/blob/main/domains/wsi-processing/wiki/pipeline_stages/registration.md)).
- **Per-pane display settings.** Channel display, brightness and layers are
  per pane, so one pane can show CD8 and the next PD-L1 of the same image
  (Vitessce scopes allow this; Minerva's channel groups do it one at a time).
- **Layout presets:** 1x2, 2x2, 1x3 and a "reference plus strip" layout
  (one large pane, small followers), like Hyper-Stain Inspector's list of
  slides that load on demand.

## Performance notes

Each pane is a viewer with its own visible tiles, so four panes ask for four
times the tiles. Patina's shared encoded-tile cache already lets panes that
show the same slide share tiles; the renderer should draw all panes in one
wgpu pass per frame, and the prefetcher should favour the driving pane.
The P1 gate (60 fps with no blank tiles) should hold per pane at 1x2 and
2x2 on the reference Mac.

## Patina

**Later, Phase 7 (Compare).** See [data-model.md](data-model.md) for panes,
link groups and the commands. Link modes 1 to 3 need no registration and
can ship first; mode 4 lands with registration.
