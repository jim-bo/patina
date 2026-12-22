# Comparing slides: panes, registration, overlays and the lens

Phase 7 lets you look at several slides at once and line them up: an H&E
beside its IHC or multiplex section, two channel sets of one image, or a
re-scan. Panes move together through a link; a registration says exactly how
one slide's pixels map onto another's; a registered slide can be drawn over
the main one, or seen through a lens with its expected error on the rim.
Everything is a registry command, so scripts and AI agents (MCP) can do all
of it. The design and the research behind it are in
[reference/viewer-research/](reference/viewer-research/README.md).

Try it without slide files: add `patina:demo` and `patina:demo-moved` (the
demo slide rotated 5° and shifted by a known amount) to a project.

## Panes

**Compare > Two panes side by side** (or `compare.layout {"rows": 1, "cols":
2}`, up to 4 x 4). The main slide is pane 0, the top-left cell: annotation
tools, channels, analysis and every older command act on it. Open another
project slide in a pane with `compare.open {"pane": 1, "slide": "<id, name
or path>"}`; a file path is added to the project (or to the scratch project
when none is open). Each pane keeps its own view, its saved display settings
and its own GPU tiles. Drag to pan and scroll to zoom in any pane.

### Channels and brightness of each slide

The Compare card has a section for every slide on the canvas ("Left:
brightness and colour", "Right: channels"), each with the full set of
controls: channels on and off, colours, display ranges, brightness,
contrast and gamma. They change only that slide, and are saved with it in
the project, so the slide looks the same when it is opened on its own.

The pane you last pressed has an outline. The channel keys (1 to 9) and the
display entries of the View menu act on it. Agents and scripts name the pane
instead: `image.set-channel {"pane": 1, "index": 3, "visible": false}`, and
likewise for every `image.*` display command and `channels.*` view command.
Without `pane` they act on the main slide. `compare.state` lists each pane's
channels and ranges under `display`.

A slide laid over pane 0 looks as it does in its pane. When no pane shows it,
it has a section of its own ("On top"), and `"pane": "overlay"` names it.

## Links

How the other panes follow the pane you move (the pane under the pointer
drives; the others follow, so there are no feedback loops):

| Mode | Command | What follows |
| --- | --- | --- |
| Off | `compare.link-off` | Nothing |
| Screen | `compare.link-screen` | The same screen movement and zoom factor (QuPath's "Synchronize viewers") |
| Physical | `compare.link-physical` | The same position and field of view in microns; right for two views of one image or a re-scan |
| Offset | `compare.link-offset` | Physical plus each pane's hand-set offset: nudge a pane into place (`compare.nudge {"pane": 1, "dx_um": 20}`), then move them together |
| Registered | `compare.link-registered` | Through the project's registrations: the follower centres on the matching point, at the matching scale. Pairs with no registration fall back to physical, and the pane header says so |

**Shared cursor** (`compare.link {"cursor": true}`) draws the pointer's
matching position in every other pane. Each pane's header shows its slide,
the link mode and, when registered, the expected error. Panes do not rotate:
a registered follower shows the right place at the right scale but keeps
north up; the overlay and the lens show the rotation.

## Registrations

A registration maps level-0 pixels of a **moving** slide onto a **fixed**
slide. It is stored in the project (`registration` table: slides, transform,
method, landmarks, expected error, author, revision), so synced panes,
overlays and the lens reuse it, and it survives reopening the project.
Transforms are affine (rigid, similarity or full affine) or a warp: an
affine plus a smooth displacement field on a coarse grid (non-rigid).
Registrations chain: two slides registered to the same reference link to
each other through it.

Three ways to make one:

- **Landmarks.** **Compare > Place landmarks**, then click a point in pane 0
  and the same point in another pane; repeat. One pair fits a translation,
  two a similarity, three or more an affine. Each landmark shows its
  residual in microns, and the median residual becomes the expected error
  (from the fourth pair, when it means something).
  `registration.add-landmark {"fixed_px": [x, y], "moving_px": [x, y]}`
  does the same for agents.
- **Automatic.** **Compare > Register panes (rigid)** or **(non-rigid)**, or
  `registration.run {"method": "similarity" | "rigid" | "affine" |
  "non_rigid"}`. It runs in the background (seconds for rigid, 10 to 30 s for
  non-rigid); poll `registration.status`. See below for how it works.
- **Import.** `registration.import` reads landmark CSVs
  (`moving_x,moving_y,fixed_x,fixed_y`, level-0 pixels, as written by
  `scripts/make-registration-pairs.py`) and Patina's own JSON (a transform or
  a whole registration, as written by `registration.export`).

## Overlay and lens

`compare.overlay {"slide": "<id>", "opacity": 0.5}` draws another slide over
pane 0 through the best registration between them (or one you name). Its
tiles are drawn as meshes: one quad per tile for an affine, an 8 x 8 grid
per tile for a warp, so non-rigid alignment shows correctly. With no
registration the slides are lined up physically.

The lens (**Lens** in the Compare card, **Compare > Lens: registered
slide** / **Lens: split**, or `compare.lens`) is a circle that follows the
pointer over any pane and shows the *other* slide there: with an H&E on the
left and its multiplex section on the right, it shows the multiplex over the
H&E and the H&E over the multiplex. It needs two panes or an overlay, not
both. The slide in it has the channels and brightness set for its own pane.
With several panes, over the main slide it shows the overlay's slide (or
else the first other pane's), and over any other pane the main slide. Pin it
with `"at": [x, y]` and `"pane"` for screenshots. Modes:

- **registered:** the other slide inside the circle, fully opaque, placed
  through the registration (or by position in microns when there is none);
- **split:** the other slide in the right half, the pane's own in the left
  (Scope2Screen's split-screen lens, the best-liked feature in its user
  study);
- **magnifier:** the pane's own slide magnified (2 to 16 x).

No fisheye: pathologists rejected it for distorting cell shape. The rim
shows the slide's name and the registration's expected error, with a plain
reading: "cell level" up to 5 µm, "a few cells" up to 30 µm, "region level
only" beyond. A cell is about 10 µm across.

## How automatic registration works

`patina-register` reimplements the method of
[VALIS](https://github.com/MathOnco/valis) (Gatenbee et al., *Nature
Communications* 2023) in pure Rust, with no Python, OpenCV or PyTorch.
VALIS is MIT licensed; its copyright notice and credit are kept in
[crates/patina-register/NOTICE-VALIS.md](https://github.com/jim-bo/patina/blob/main/crates/patina-register/NOTICE-VALIS.md).

1. **Processing** (VALIS defaults): brightfield slides become mean optical
   density clipped at the 95th percentile; fluorescence slides become their
   nuclear channel (DAPI, Hoechst...) with adaptive histogram equalisation.
   Both slides are read at the same microns per pixel, about 1024 pixels
   across.
2. **Normalisation** (`img_stats`): each image's 1st, 5th, 95th and 99th
   percentiles and mean are mapped onto those of both images pooled, so H&E
   and DAPI look alike.
3. **Rigid step:** keypoints and descriptors, matched with a ratio test and
   a mutual check, then RANSAC for a similarity (VALIS's default), rigid or
   affine transform. VALIS 1.2 uses BRISK and VGG features and, by default,
   the DISK and LightGlue networks; those need model weights, so Patina uses
   ORB-style features (Harris corners, intensity-centroid orientation,
   rotated BRIEF). If too few matches agree, it falls back to aligning the
   tissue's centre and principal axes and says so.
4. **Non-rigid step:** a dense displacement field between the processed
   fixed image and the rigidly aligned moving one, about 2048 pixels across
   (VALIS's default size). VALIS uses OpenCV's DeepFlow optical flow; Patina
   uses coarse-to-fine symmetric demons on locally normalised images, with
   Gaussian regularisation and a confidence weight, so regions with no
   structure in one stain (fat in DAPI) follow their neighbours. If the
   field makes matched features worse, the rigid result is kept.
5. **Expected error.** VALIS reports the distance between matched features
   (rTRE). Those are found at about 1000 pixels across the slide, so on a
   whole slide they overstate the error several times over (30 µm reported
   for a 5 µm alignment on the demo pair). Patina also checks 24 tissue
   patches spread over the slide at near-cell resolution (about 1/12 of the
   matching pixel size, never finer than the slides), finds the remaining
   shift in each by normalised cross-correlation, and reports their median
   and 90th percentile. Both numbers are kept in the registration's details.
   For non-rigid results the check is optimistic, because the field was fitted to the same
   images (below).

### Accuracy on the Orion CRC01 pairs

`scripts/make-registration-pairs.py` builds test pairs from the public Orion
CRC01 slide (same-section H&E and 6-channel IF; Lin et al. 2023), including
H&E warped by a known affine plus smooth non-rigid transform with 40 exact
landmark pairs. True error against those landmarks (for the same-section
pairs, against the identity at the landmarks' positions), with the defaults
(`cargo test -p patina-register --test orion`, on a 4-core container):

| Pair | Method | Target | True median | True p90 | Reported (patch check) | Time |
| --- | --- | --- | --- | --- | --- | --- |
| Tile (0.325 µm/px), H&E ← warped H&E | non-rigid | 0.65 µm | 0.03 µm | 0.04 µm | 0.01 µm | 16 s |
| Tile, IF ← warped H&E | non-rigid | 1.3 µm | 0.56 µm | 1.21 µm | 0.04 µm | 16 s |
| Tile, IF ← H&E (same section) | similarity | 2 µm | 0.57 µm | 0.70 µm | 0.62 µm | 1 s |
| Whole slide (10.4 µm/px), H&E ← warped H&E | non-rigid | 20.8 µm | 0.88 µm | 2.4 µm | 0.45 µm | 12 s |
| Whole, IF ← warped H&E | non-rigid | 41.6 µm | 1.14 µm | 5.3 µm | 0.52 µm | 12 s |
| Whole, IF ← H&E (same section) | similarity | 20.8 µm | 1.50 µm | 2.0 µm | 1.28 µm | 1 s |

Targets are from the script's `pairs.json`: two pixels for the synthetic
warps, 2 µm for the same section. The same-section "truth" is the released
H&E's own registration (PALOM), so errors there include PALOM's. Worst
landmarks: 93 µm (whole, H&E) and 138 µm (whole, IF), both in fat at the
tissue edge, where there is little to match. The patch check agrees with the
truth for rigid results (0.62 vs 0.57, 1.28 vs 1.50, demo 5.2 vs 5.1 µm) and
is low for non-rigid ones, as noted.

**Not compared with VALIS's own numbers yet.** Running VALIS needs Java
(Bio-Formats), libvips and PyTorch, which this container could not install;
the comparison on the same pairs is a follow-up (on a machine with VALIS, run
VALIS on `test-data/registration/*` and score its transforms with the same
landmarks). The Orion images' licence is not stated, so the pairs stay local
(`test-data/registration/`, or `PATINA_REGISTRATION_DATA`); the Orion tests
skip without them, and CI runs the synthetic tests instead.

## Commands (and MCP tools)

| Command | Arguments | Returns |
| --- | --- | --- |
| `compare.layout` | `rows`, `cols` | compare state |
| `compare.open` / `compare.close` | `pane`, `slide` | compare state |
| `compare.view` | `pane`, `center_px` or `center_um`, `zoom` | compare state (linked panes have followed) |
| `compare.link` | `mode` (`off`, `screen`, `physical`, `offset`, `registered`), `cursor` | compare state |
| `compare.nudge` | `pane`, `dx_um`, `dy_um`, `reset` | compare state |
| `compare.state` | | layout, panes (centre in pixels and microns, zoom, offset, display), link, overlay, lens, registrations, running job |
| `registration.run` | `fixed`, `moving`, `method`, `non_rigid_dim` | `{"state": "running"}` |
| `registration.status` | | state, registration id, `error_um`, `error_p90_um`, notes |
| `registration.list` / `registration.delete` | `registration` | registrations with error and details |
| `registration.add-landmark` | `fixed_px`, `moving_px`, optional `fixed`, `moving`, `registration` | model, residuals in µm, error |
| `registration.remove-landmark` | `registration`, `index` | as above |
| `registration.import` / `registration.export` | `path`, `format` / `registration`, `path` | registration id |
| `compare.overlay` | `slide`, `registration`, `opacity`, `visible`, `remove` | compare state |
| `compare.lens` | `mode`, `radius`, `magnification`, `at`, `pane`, `off` | compare state |

Fixed and moving default to panes 0 and 1. `state_json` (the `state` tool)
carries a `compare` block whenever panes, an overlay, a lens or
registrations exist. Agent pattern: open two slides, `registration.run`,
wait on `registration.status`, `compare.link registered`, `compare.overlay`,
`compare.lens {"at": ...}` and take a screenshot, all over MCP.

## Testing

- `crates/patina-register/tests/synthetic.rs`: rotations, a non-rigid bump,
  landmark fits and the demo pair, against known transforms. Runs in CI.
- `crates/patina-register/tests/orion.rs`: the table above; skipped
  without the Orion pairs.
- `crates/patina-project/tests/store.rs`: registrations saved, revised,
  reopened and removed with their slides.
- `crates/patina-app/tests/compare.rs`: two panes linked physically and
  with an offset; landmarks, automatic registration, the registered link,
  overlay and split lens (snapshots), export and import, all through
  commands; the second pane's own channels from the card, the keyboard and
  commands; the lens from either pane.

## Not yet

- **Micro-registration:** VALIS can refine a whole-slide result on
  high-resolution tiles. Patina measures there but does not refine yet, so
  on large slides the rigid result is good to about 1/6 of a matching pixel
  (5 µm on the 30 x 20 mm demo).
- **Rotated panes:** followers keep north up (above).
- **Annotations across slides:** drawing in one pane does not yet appear in
  the others through the registration.
- **Server projects:** registrations are stored in local projects; the
  optional server does not keep them yet.
- **More import formats:** VALIS's and QuPath's own transform files, and
  displacement fields saved as images or OME-Zarr.
- **Browser build:** registration needs threads and the slide readers, so it
  is desktop only; the browser build shows panes and stored registrations.
- **The 60 fps gate** for a 2 x 2 layout of real slides needs checking on the
  reference Mac.
