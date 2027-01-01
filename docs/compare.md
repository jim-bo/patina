# Comparing slides: panes, registration, overlays and the lens

Compare lets you look at several slides at once and line them up: an H&E
beside its IHC or multiplex section, two channel sets of one image, or a
re-scan. Panes move together through a link; a registration says exactly how
one slide's pixels map onto another's; a registered slide can be drawn over
the main one, or seen through a lens with how far to trust the registration on the rim.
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

In the Compare card's list of slides, a click opens a slide in an empty pane, or
makes the pane it is already in the active one. It never replaces a slide: drag
one onto a full pane to do that. `compare.select-pane {"pane": 1}` makes a pane
active.

Going to another task and back keeps the panes, their views and how they move
together, until you open another slide.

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

A slide can end before the position the other one shows, when one is smaller.
It then stays at its edge, and its header says "This slide does not reach the
other's position" (`ran_out` in `compare.state`).

**Shared cursor** (`compare.link {"cursor": true}`) draws the pointer's
matching position in every other pane. Each pane's header shows its slide,
the link mode and, when registered, how far to trust it.

While panes move through a registration, every pane is turned (and mirrored,
if a slide was scanned face down) so that its tissue lies as on the first
slide. A drag, a scroll or a zoom in any of them then moves the same tissue the
same way in all. The other links leave each slide as it was scanned.
Registering two slides that are side by side links them this way at once, if
the result is verified and they were not linked already.

## Registrations

A registration maps level-0 pixels of a **moving** slide onto a **fixed**
slide. It is stored in the project (`registration` table: slides, transform,
method, landmarks, status, error, author, revision), so synced panes,
overlays and the lens reuse it, and it survives reopening the project.
Transforms are affine (rigid, similarity or full affine) or a warp: an
affine plus a smooth displacement field on a coarse grid (deformable, or non-rigid).
Registrations chain: two slides registered to the same reference link to
each other through it.

Every registration has a **status**, and only a verified one carries an error:

| Status | Meaning |
| --- | --- |
| `verified` | An independent check matched the tissue in clearly more than half of the places it looked at (70 of 120), or five or more check points were placed. The error is an upper limit for half the tissue, or the median at the check points |
| `not_verified` | No error is known. Too few places matched, the result is deformable (a warp is fitted to the same detail the check reads), or it comes from landmarks or an import |
| `failed` | The slides could not be matched. The result is a rough guess, and no distance is given |

An unknown error is saved as unknown, never as 0. Registrations saved by
older versions with nothing checked read as not verified. Between two slides
Patina uses the newest registration, and a failed one only when there is no
other. `fit_residual_um` is how closely a fit follows its own points: it is
not an error.

Three ways to make one:

- **Landmarks.** **Compare > Place landmarks**, then click a point in pane 0
  and the same point in another pane; repeat. One pair fits a translation,
  two a similarity, three or more an affine. Each landmark shows its
  residual in microns; the median is saved as the fit residual (from the
  fourth pair, when it means something). The status stays not verified, as
  nothing but the landmarks themselves was compared. Check points (below) can
  verify it.
  `registration.add-landmark {"fixed_px": [x, y], "moving_px": [x, y]}`
  does the same for agents.
- **Automatic.** **Compare > Register panes (rigid)** or **(deformable)**, or
  `registration.run {"method": "similarity" | "rigid" | "affine" |
  "non_rigid"}`. It runs in the background (seconds for rigid, 10 to 30 s for
  deformable, also called non-rigid); poll `registration.status`, or call the `wait` tool. The result
  is saved whatever is on screen by then. Its progress and **Cancel** are at the
  bottom left (`registration.cancel`); a cancelled one saves nothing. When the slides cannot be matched
  the deformable step is not run, as it would warp tissue into a convincing
  wrong answer; `"continue_anyway": true` runs it all the same, and the
  result stays failed. When it ends, a message says how it went. For one that
  isn't verified, or failed, the message stays until you close it. The Compare
  card keeps the result under the buttons, with **Check registrations…** to look
  at it. Only a verified one links the panes by itself. See below for how it works.
- **Import.** `registration.import` reads landmark CSVs
  (`moving_x,moving_y,fixed_x,fixed_y`, level-0 pixels, as written by
  `scripts/make-registration-pairs.py`) and Patina's own JSON (a transform or
  a whole registration, as written by `registration.export`).

### Check points: measuring any registration

A warp cannot be checked automatically, and a landmark fit cannot be judged by
its own landmarks. **Check points** can judge both: matching points that no
registration is ever fitted to.

- **Place them:** **Compare > Place check points**, click a point in pane 0
  and the same point in another pane, and repeat. Choosing the command again
  stops. Agents use `registration.add-check-point`, and
  `registration.import {"path": "points.csv", "check": true}` reads a file.
- **They belong to the two slides**, not to one registration. They can be placed
  before anything is registered, and every registration of the pair is measured
  against the same points, also when the registration runs the other way round.
- **With five or more**, a registration's status becomes `verified` and its
  error is the median and 90th percentile at the points, in place of Patina's
  own check. A failed registration stays failed unless the points put it within
  30 µm. With fewer, each point's distance is shown but no error is given.
- **Points it was fitted to do not count:** a check point within 5 µm of a
  landmark of a landmark fit is left out for that fit.

Each point shows how far off the registration in use is there. Pick points by
looking at the tissue in both slides. A point found by mapping it through the
registration being checked only confirms that registration. Five points say little
about folds and edges: spread them, and use 20 or more when the number matters.

Fitting a landmark replaces the whole registration, so `registration.add-landmark`
refuses an automatic or imported registration and names the check point
command instead.

`compare.map-point {"point_px": [x, y]}` gives the matching place on the other
slide, with how far to trust it.

### Checking many registrations

**Compare > Check registrations…** goes through every registered pair of the
project in one window. The list has each pair once, with the registration that is
in use, in the order to look at them: failed, not verified (the least matched
first), then verified, starting with those where some of the tissue matched
nowhere. Up and down arrows move through it.

Each pair has one picture, drawn in the background from the slides themselves:

- **Left, large:** the whole tissue with the nuclei of the first slide in
  magenta and of the second, moved onto it, in green. Where they agree they are
  white, so a tear, a missing piece or the wrong slide shows at once.
- **Left, small:** each slide alone. The dots are the places checked: blue
  within 5 µm, yellow within 30 µm, red further off, a ring where no match was
  found. The words under the picture count each colour. A match found far off is
  not a good sign: it is a place where the slides are apart.
- **Right:** four places up close, picked by rule and not for looks. The first
  is the worst match, the second a place with no match if there is one, and the
  others are spread out. Click one to open both slides there.

A deformed image matches the checked places too easily, because it was warped to
fit them, so judge it by the nuclei. The picture changes no status: to verify a
pair, place [check points](#check-points-measuring-any-registration). Agents get
the same list from `registration.worklist` and the picture as a PNG file from
`registration.picture`. All of this is in the desktop app; the browser has no
registrations yet.

## Overlay and lens

`compare.overlay {"slide": "<id>", "opacity": 0.5}` draws another slide over
pane 0 through the best registration between them (or one you name). Its
tiles are drawn as meshes: one quad per tile for an affine, an 8 x 8 grid
per tile for a warp, so deformable registration shows correctly. With no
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
shows the slide's name and how far to trust the registration. A verified one
gives its error with a plain reading: "single-cell level" up to 5 µm, "a few cells"
up to 30 µm, "region level only" beyond (a cell is about 10 µm across). Any
other says "not verified" or "registration failed", and a failed one turns the
rim red.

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
   rotated BRIEF). If too few matches agree, it falls back to lining up the
   tissue's centre and principal axes and says so.
4. **Second, finer fit:** one matching pixel of a whole slide is about 20 µm,
   so the first fit is easily 10 µm off. Patina then measures the shift left at
   up to 80 places at close to cell resolution, as the check below does, and
   fits the same kind of transform to those shifts, twice. The fit minimises
   distances rather than their squares, so a torn-off piece pulls on it less.
   At the finest scale these places share no tissue with the checked ones (at
   coarser scales they can), and the first fit is kept when the check finds
   the second one worse. A small image has no room for
   both sets of places; it is matched near its full resolution anyway and is
   not fitted again. VALIS's micro-registration measures similar patches, but
   to warp the image.
5. **Deformable (non-rigid) step:** a dense displacement field between the processed
   fixed image and the rigidly registered moving one, about 2048 pixels across
   (VALIS's default size). VALIS uses OpenCV's DeepFlow optical flow; Patina
   uses coarse-to-fine symmetric demons on locally normalised images, with
   Gaussian regularisation and a confidence weight, so regions with no
   structure in one stain (fat in DAPI) follow their neighbours. **The warp is
   kept only where it clearly beats the rigid result.** Patina measures the
   shift each leaves at up to 120 places, at the scale of single cells, and
   fades the field out around the places where rigid is better. So a slide with
   a torn-off part is warped in that part only. When fewer than a tenth of the
   places gain, the whole result stays rigid and says so. Neighbouring sections
   share few cells, so they nearly always stay rigid.
6. **The check.** VALIS reports the distance between matched features (rTRE).
   That is how well the fit follows its own points, so Patina keeps it only as
   the fit residual. To measure the error it looks at 120 places spread over
   the tissue (fewer on a small image) and finds the shift left in each by normalised
   cross-correlation. Every place is tried at five scales, from near-cell
   resolution to 12 times coarser: the same section matches at the finest,
   neighbouring sections, which share layers and glands but not nuclei, at the
   coarser ones. The finest scale that matches counts, and no place reports
   less than its own pixel size. Places that match at no scale count as worse
   than all that do. **The error stated is an upper limit, not the middle
   value**, which other places would put higher as often as lower: at least
   half the tissue is within it, with 95% confidence if the places are a fair sample of it. With 120 places that is
   the 70th smallest shift, so it is known only when 70 match, and otherwise
   the result is not verified. The limit for 90% of the tissue is the 114th.
   The first 40 places also judge the steps before; the other 80 are looked at
   last, and only when half of those 40 matched. Only what lies inside
   the tissue's outline is compared, as different tissues can share an
   outline (round cores do), so the very edge of the tissue is not checked.
   Black fill around a registered slide is not taken for tissue.

### Accuracy on the Orion CRC01 pairs

`scripts/make-registration-pairs.py` builds test pairs from the public Orion
CRC01 slide (same-section H&E and 6-channel IF; Lin et al. 2023), including
H&E warped by a known affine plus smooth deformable transform with 40 exact
landmark pairs. True error against those landmarks (for the same-section
pairs, against the identity at the landmarks' positions), with the defaults
(`cargo test -p patina-register --test orion`, on a 4-core container):

| Pair | Method | Target | True median | True p90 | Reported | Time |
| --- | --- | --- | --- | --- | --- | --- |
| Tile (0.325 µm/px), H&E ← warped H&E | deformable | 0.65 µm | 0.03 µm | 0.04 µm | not verified | 16 s |
| Tile, IF ← warped H&E | deformable | 1.3 µm | 0.56 µm | 1.21 µm | not verified | 16 s |
| Tile, IF ← H&E (same section) | similarity | 2 µm | 0.20 µm | 0.32 µm | 0.45 µm | 6 s |
| Whole slide (10.4 µm/px), H&E ← warped H&E | deformable | 20.8 µm | 0.88 µm | 2.4 µm | not verified | 12 s |
| Whole, IF ← warped H&E | deformable | 41.6 µm | 1.14 µm | 5.3 µm | not verified | 12 s |
| Whole, IF ← H&E (same section) | similarity | 20.8 µm | 0.40 µm | 0.43 µm | 10.4 µm (one pixel) | 6 s |

Targets are from the script's `pairs.json`: two pixels for the synthetic
warps, 2 µm for the same section. The same-section "truth" is the released
H&E's own registration (PALOM), so errors there include PALOM's. Worst
landmarks: 93 µm (whole, H&E) and 138 µm (whole, IF), both in fat at the
tissue edge, where there is little to match. The whole-slide
pair cannot report less than its 10.4 µm pixels.

### Neighbouring sections and wrong registrations

HTAN SARDANA (public, NCI Imaging Data Commons, CC BY 4.0) has an H&E of a
section next to its multiplex one, already registered by its authors. At
1.3 µm/px, from an unregistered start, the similarity fit lands a median 4.4 µm
from theirs. The check matches 26 of 40 places and reports 28 µm: the
sections themselves differ, so it reads high rather than low. The deformable
step makes this pair worse (11.5 µm from theirs), which is why a warp is never
called verified. These figures are from before the second, finer fit. With
another DNA channel of the same pair (cycle 10), that fit brings the similarity
result from 13.7 to 7.8 µm of the authors' registration, and 21 of 40 places match
instead of 18. With 120 places and an upper limit, both channels stay verified:
81 and 78 places match, and the stated error is 41 and 32 µm for 4.9 and 7.8 µm
from the authors' registration. It still reads high there.

The [registration benchmark](https://github.com/jim-bo/patina/tree/main/e2e/registration-benchmark)
scores 92 public pairs with known answers or no match.

Shifts put in on purpose, as measured by the check on the places that match:

| Shift | Orion whole (same section) | SARDANA (neighbouring) |
| --- | --- | --- |
| 20 µm | 19 µm | 24 µm |
| 60 µm | 58 µm | 61 µm |
| 170 µm | 169 µm | 171 µm |
| 400 µm | 398 µm | 400 µm |
| 800 µm and more | no place matches | 0 or 1 of 26 places match: no error given |

Of 3,380 patches compared with the wrong tissue on purpose, 4 passed the
check's cut-off; half the places must pass before an error is given. A
mirrored slide fails with no error given, and so did all 7 pairs of round
cores cut from separate parts of the SARDANA H&E.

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
| `registration.run` | `fixed`, `moving`, `method`, `non_rigid_dim`, `continue_anyway` | `{"state": "running"}` |
| `registration.cancel` | | stops the running registration; nothing is saved |
| `registration.status` | | state (while running, with `fraction` and `message`), registration id, `status`, `trust`, `error_um` and `error_p90_um` (verified only), `fit_residual_um`, notes |
| `registration.list` / `registration.delete` | `registration` | registrations with status, error and details |
| `registration.add-landmark` | `fixed_px`, `moving_px`, optional `fixed`, `moving`, `registration` | model, residuals in µm, status |
| `registration.remove-landmark` | `registration`, `index` | as above |
| `registration.add-check-point` / `registration.remove-check-point` | `fixed_px`, `moving_px` / `index`; optional `fixed`, `moving` | the points, and how far off each registration of the two is at every one |
| `registration.check-points` | optional `fixed`, `moving` | as above |
| `compare.map-point` | `point_px`, optional `from`, `to` | the point on the other slide in pixels and µm, status, trust, error |
| `registration.import` / `registration.export` | `path`, `format` / `registration`, `path` | registration id |
| `compare.overlay` | `slide`, `registration`, `opacity`, `visible`, `remove` | compare state |
| `compare.lens` | `mode`, `radius`, `magnification`, `at`, `pane`, `off` | compare state |

Fixed and moving default to panes 0 and 1. `state_json` (the `state` tool)
carries a `compare` block whenever panes, an overlay, a lens or
registrations exist. Agent pattern: open two slides, `registration.run`,
wait on `registration.status`, `compare.link registered`, `compare.overlay`,
`compare.lens {"at": ...}` and take a screenshot, all over MCP.

## Testing

- `crates/patina-register/tests/synthetic.rs`: rotations, a deformable bump,
  landmark fits, the demo pair, slides that do not match, shifts put in on
  purpose and black fill, against known transforms. Runs in CI.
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

- **Micro-registration:** VALIS can refine a warp on high-resolution tiles.
  Patina refines only the rigid step there, not the warp.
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
