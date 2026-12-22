# Patina

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="brand/logo-with-name/patina-beside-color-on-dark.svg">
  <img src="brand/logo-with-name/patina-beside-color-on-light.svg" alt="Patina logo: a copper letter P with a bowl of green cells" height="80">
</picture>

Patina is an open-source whole-slide image viewer and annotator for digital
pathology, written in Rust. It aims to do what QuPath does for viewing and
annotating slides, in a single fast binary for macOS, Windows and Linux.

**Status: Phase 4 (analysis, toward v0.1).** It opens slides from disk or
from a Patina server, pans and zooms on the GPU with an overview map and scale
bar, adjusts brightness, contrast and gamma, and shows the label and macro
images. You can draw and edit annotations with QuPath's tools (rectangle,
ellipse, line, polygon, polyline, brush, points), classify them, undo, and
move them in and out as QuPath-compatible GeoJSON. AI agents can drive all of
it over MCP (`patina --mcp`). One slide library per computer indexes every
slide you open or add, wherever it lives, with tags, key-value metadata (with
CSV and QuPath project import), annotations and display settings; projects
are collections in it, with datasets and a browser laid out like OMERO.web,
and can be saved as a single `.patina` file to share; see
[docs/projects.md](docs/projects.md). It reads multichannel images
(fluorescence and multiplexed imaging) as well as brightfield. Cell
detection runs StarDist (H&E and fluorescence) in pure Rust, grows cells,
measures shape and per-channel intensity with QuPath's measurement names, and
exports CSV and QuPath GeoJSON; see [docs/analysis.md](docs/analysis.md).
For multiplexed images it measures every channel per cell compartment, gates
markers, classifies phenotypes, counts them per region, exports and compares
readers' calls, and has a channel lens; see [docs/multiplex.md](docs/multiplex.md).
Compare puts slides side by side in linked panes, registers them in pure Rust
(landmarks, automatic similarity and non-rigid alignment after VALIS's
method), and shows the registered slide as an overlay or a lens with its
measured error; see [docs/compare.md](docs/compare.md).
Explore links the cells to plots: one cell selection shared by the slide, the
table, histograms, scatter plots and heatmaps, with saved populations, UMAP
and PCA computed in Rust, and density maps; see [docs/explore.md](docs/explore.md).
On a server it runs blinded reader studies, with AI as a reader or an aid,
agreement statistics and iMRMC export; see [docs/studies.md](docs/studies.md).
Review queues step through a project's tagged slides, one decision each,
with the label and macro images large, and export the decisions and any
regions drawn to redact; see [docs/review.md](docs/review.md). My work, at
the top of the start screen, lists the cases each person has to review, and
a server project's owner hands cases out to reviewers; see
[docs/workflows.md](docs/workflows.md).
`patina phi check` reads a slide's own metadata, file name and images for
protected health information, on this computer, and reports what it found
with the values masked; see [docs/phi.md](docs/phi.md).
Extensions are compile-time crates; see [EXTENDING.md](EXTENDING.md).
On the Mac it is a Mac app: the system menu bar, a unified title bar, the
system font and accent colour, trackpad panning and files opened from
Finder; see [docs/mac.md](docs/mac.md).

The manual is at [jim-bo.github.io/patina](https://jim-bo.github.io/patina/)
(built from [docs/](docs/README.md) with mdBook).

![The demo slide, zoomed in](docs/screenshots/demo-zoomed.png)

## Try it

```sh
cargo run --release -p patina-app                       # empty window: File menu to open a slide
cargo run --release -p patina-app -- slide.svs          # open a slide file
cargo run --release -p patina-app -- --demo             # a generated H&E-like slide, no file needed
cargo run --release -p patina-app -- --demo-multiplex   # a generated 6-channel, 16-bit slide
```

Drag to pan, scroll or pinch to zoom, double-click to zoom in. With a
drawing tool, drag (or click vertices) to draw; the middle or right button
still pans. The Objects menu has merge, subtract, fill holes, simplify and
lock; File has GeoJSON import and export. Click or drag in
the overview map to jump. Every action is a command in the menus, with a
shortcut:

| Key | Command |
| --- | --- |
| `+` / `-` | Zoom in / out |
| `0` | Fit the slide |
| `Ctrl+0` (`Cmd+0`) | Actual pixels (one slide pixel per screen pixel) |
| `1` to `9` | Show or hide channel 1 to 9 (multichannel slides, as in QuPath) |
| Arrow keys | Pan a quarter screen |
| `Shift+O` / `Shift+B` / `I` | Overview map / scale bar / slide details |
| `A` / `Shift+R` | Brightness and contrast panel / reset the display |
| `M` `R` `O` `L` `P` `V` `B` `.` | Tools: move, rectangle, ellipse, line, polygon, polyline, brush, points (as in QuPath) |
| `Space` (hold) | Pan with any tool |
| `F` / `N` / `Shift+A` | Fill annotations / show names / annotation panel |
| `Enter` / `Delete` | Annotation properties / delete selected |
| `Ctrl+Z` / `Ctrl+Shift+Z` | Undo / redo |
| `Ctrl+C` / `Ctrl+V` | Copy selected annotations as GeoJSON / paste GeoJSON |
| `Ctrl+O` (`Cmd+O`) | Open a slide |
| `Ctrl+L` (`Cmd+L`) | Open from a server |

### Channels

Multichannel slides (fluorescence, CODEX, CyCIF) get a row per channel in the
Display panel, after OMERO.iviewer: click the coloured name to show or hide
the channel, right-click it or use the swatch for its colour, and set its
display range with the min and max fields or the two-handle slider. Above the
rows is a histogram of the channel last changed; below them **Auto**
(saturate 0.1% at each end, QuPath's default), **Min/Max** and **Full range**
apply to every channel. Ranges are set to Auto when a slide opens, from a
level of about one megapixel, so this is quick on any slide size.

Default colours follow QuPath and OMERO: the colour stored in the file first,
then the name (nuclear stains such as DAPI or Hoechst in blue, a fluorophore
such as `Opal 570` or `AF647` by its emission), then the emission wavelength
(blue below 500 nm and green to 560 nm as in OMERO; Patina then uses yellow,
red, magenta and cyan rather than OMERO's all-red), then QuPath's palette by
channel number. A single channel is white.

The status bar shows the pixel under the pointer: its position, and the raw
value of each visible channel in its colour (R, G, B for brightfield), read
from the pyramid level on screen.

Patina reads slides with [wsi-rs](https://github.com/frames-sg/wsi-rs), a
pure-Rust reader for Aperio SVS, Hamamatsu NDPI, MIRAX, Philips TIFF, OME-TIFF,
DICOM WSI and more, so there is no C library or cmake to install. Rust 1.99 or
newer and a C compiler are needed (on a Mac, the Xcode command line tools).

### From a server

The server is optional; the app never needs it. It adds accounts, groups with
OMERO-style permission levels (private, read-only, read-annotate,
read-write), shared projects, annotation history and an audit log, over
HTTPS. A lab runs it centrally, or you run it on your own computer:

```sh
patina serve                                                # one account, http://127.0.0.1:7272
patina-server --data /srv/patina user add alice --admin     # a shared server: see docs/server.md
patina-server --data /srv/patina --addr 0.0.0.0:7171 --slides /data/slides --tls-cert cert.pem --tls-key key.pem
```

In the app, **Sign in to a server…** on the start screen adds the server to
the Sources list; its projects open in the same browser as local ones, with
what your group's level forbids greyed out and the reason on hover.
[docs/server.md](docs/server.md) covers groups, permissions, the app and the
API; [docs/sign-in.md](docs/sign-in.md) covers single sign-on through
Keycloak, Entra ID, Google or any OpenID Connect provider, and signing in
headless tools with a code. The Phase 1 prototype still serves
plain slide files with no accounts, for quick remote viewing:

```sh
cargo run --release -p patina-server -- --demo slide.svs   # prints the slide URLs
cargo run --release -p patina-app -- http://127.0.0.1:7171/slides/demo
```

Remote tiles arrive as JPEG and are kept encoded in a 256 MB cache, so
revisiting a region does not touch the network.

### In a browser

The same viewer runs in a browser, served by a Patina server: its projects,
browser and tools, with slides read from the server and sign-in kept in an
HttpOnly session cookie. Agents in the page get every tool through
`window.patina` and, where the browser supports it, WebMCP.

```sh
cd crates/patina-app && trunk build --release && cd ../..
patina serve --web crates/patina-app/dist    # prints a one-time sign-in link
```

A shared server's front page and sign-in page can carry your own name,
logo, colours and text, set in `server.toml` and a theme folder, with no
Rust: see [docs/site.md](docs/site.md).

[docs/web.md](docs/web.md) covers building, sign-in, WebMCP, the server's
remote MCP endpoint (`/mcp`, scoped by the user's permissions) and the
accessible controls beside the canvas.

### Driving it from an AI agent

```sh
patina --mcp                  # MCP on stdio, with the window
patina --mcp --headless       # no window, offscreen rendering
patina --mcp-http             # the same tools at http://127.0.0.1:7273/mcp, with a token
claude mcp add patina-desktop -- /path/to/patina --mcp
```

Every registry command is an MCP tool, plus `screenshot` (the canvas or a
slide region as an image) and `wait`. Agents read state and annotations as
JSON and GeoJSON, and their changes go into the same undo history and action
log as yours. [docs/mcp.md](docs/mcp.md) has the tool list, and
[docs/commands.md](docs/commands.md) every command.

### Checking performance

`patina SLIDE --bench` pans across the slide at full resolution for 8 seconds
with vsync off, then prints the mean and 95th-percentile frame times and how
many frames showed a blank tile. The Phase 1 gate is 60 fps on a laptop GPU
with no blank tiles after the first frame.

## Workspace

| Crate | What it holds |
| --- | --- |
| `crates/patina-core` | The `TileSource` and `ProjectStore` traits; slide, tile and channel types; the encoded-tile LRU cache; viewport maths and prefetching; display adjustments; synthetic RGB and multiplex slides; annotations (shapes, classes, undo, geometry operations through `geo`) and QuPath-compatible GeoJSON. No GUI or file-format dependencies, so it builds for wasm32. |
| `crates/patina-stats` | Agreement statistics for reader studies (Cohen's, weighted and Fleiss' kappa, Krippendorff's alpha, ICC, Bland-Altman, AUC, point matching, bootstrap), with no dependencies. |
| `crates/patina-api` | The small, stable surface extensions build against: `Command` (optionally with JSON arguments and results), `Registry`, `Extension`, `Tool` and the `Viewer` interface commands drive. |
| `crates/patina-slide` | Local slide files: a `TileSource` backed by wsi-rs. An openslide-rs fallback can slot in behind a Cargo feature if wsi-rs mis-reads a format. |
| `crates/patina-remote` | The server from the client side: `HttpSource`, a `TileSource` over HTTP(S) behind the encoded-tile cache, and `ServerStore`, a server's projects behind `ProjectStore`. Builds for wasm32, where it uses the page's own XHR and fetch with the session cookie. |
| `crates/patina-analysis` | Cell detection: StarDist and Cellpose-SAM built natively (candle) from the weights their authors publish, downloaded from a built-in catalogue; tiling with seam handling, cell expansion, shape and intensity measurements, H&E colour deconvolution, model cards and folders. ONNX models through tract. Native only. |
| `crates/patina-phi` | The local PHI check (Phase 10a): a raw inventory of every TIFF tag, vendor XML field, DICOM attribute, MRXS and Zarr attribute, file name and label or macro image; field rules as data (`rules/default.toml`, fail-closed); value detectors; a report with masked excerpts; `patina phi`. Native only. |
| `crates/patina-figure` | Figure mode's engine: multipanel layout at journal widths, scale bars from pixel size, inset boxes, panel letters and colour keys, checks against published figure guidance, colour-blindness simulation, draft legend and methods, and PNG/TIFF (with dpi) and SVG export. Reads pixels through a trait, so it has no slide or GUI dependencies. |
| `extensions/example` | An example extension (a threshold detector and a command), built into the app with `--features ext-example`. |
| `crates/patina-project` | The slide library and project files: a `ProjectStore` backed by SQLite (bundled), one library per computer holding every slide with projects as collections, standalone `.patina` project files to import and export, and the QuPath `project.qpproj` reader. |
| `crates/patina-app` | The eframe/egui viewer (`patina` binary). Tiles load and decode on worker threads and draw through a wgpu shader that applies brightness, contrast and gamma. `trunk build` here makes the browser version (`index.html`, `web/`, `src/web.rs`). |
| `crates/patina-server` | The optional server (axum, rustls, moka): accounts, groups and permission levels, projects stored as Patina project files, annotation checks and history, audit log, browser sessions, the landing and sign-in pages (themeable, `site.rs`), the browser version at `/app/` and remote MCP at `/mcp`; `patina-server` and `patina serve`. The desktop app never needs it. |

Two design rules from the plan are already in place:

- **Every tile and project read is async.** `TileSource` and `ProjectStore`
  are async traits, so a remote server and a browser client are new
  implementations, not a rewrite.
- **The server is optional.** The desktop app sees projects only through
  `ProjectStore`: the local SQLite store (`patina-project`) and
  `ServerStore` (`patina-remote`) for a server, so both open in the same
  project browser. The permission rules live in `patina_core::access`,
  shared by the server and the app.

Extensions are compile-time crates against `patina-api`, not runtime plugins.
The built-in commands in `crates/patina-app/src/builtin.rs` register through
the same `Registry` an extension uses. [EXTENDING.md](EXTENDING.md) walks
through `extensions/example`, which adds a command and a cell detector.

### Multichannel images

`SlideInfo.channels` is either RGB brightfield or N intensity channels with a
pixel type (8, 16 or 32-bit integer, or float) and per-channel names,
wavelengths and colours. Tiles can carry one plane per channel, and
`TileSource::tile_channels` reads only the channels on screen, which matters
for 40 to 60-channel CODEX or CyCIF images. The viewer blends visible
channels additively. Channel colours, ranges and toggles in the UI, GPU
blending and large OME-TIFF and OME-Zarr files are the multiplex phase after
the MVP.

## Development

```sh
cargo test --workspace
PATINA_TEST_SLIDE=/path/to/CMU-1-Small-Region.svs cargo test -p patina-slide
cargo check -p patina-core -p patina-api -p patina-app --lib --target wasm32-unknown-unknown
```

### Test slides and benchmarks

`test-corpus/corpus.toml` lists public test slides in every format we care
about (SVS, NDPI, MRXS, generic TIFF, OME-TIFF, OME-Zarr and, in the extended
tier, Philips, Leica SCN, DICOM, Zeiss and Olympus), plus multiplex
immunofluorescence: a raw CyCIF cycle and a synthetic 12-channel 16-bit
OME-TIFF and OME-Zarr. They are downloaded or generated,
never committed:

```sh
python3 scripts/fetch-corpus.py                  # core tier, into test-data/corpus/
pip install numpy tifffile imagecodecs
python3 scripts/make-generated-samples.py        # OME-TIFF/OME-Zarr from the SVS, synthetic multiplex
python3 scripts/fetch-corpus.py --index-only
PATINA_CORPUS_DIR=test-data/corpus cargo test -p patina-slide --test corpus -- --nocapture
PATINA_CORPUS_DIR=test-data/corpus cargo bench -p patina-slide --bench tiles
```

Full-size real slides (whole SVS and NDPI scans, DICOM, more CyCIF cycles, a
real OME-Zarr from the IDR) are in the `large` tier, several GB, never run in
CI. Fetch them once on your own machine; every later corpus test and benchmark
there picks them up (anything not downloaded is skipped):

```sh
python3 scripts/fetch-corpus.py --tier large
PATINA_CORPUS_DIR=$PWD/test-data/corpus cargo test --release -p patina-slide --test corpus -- --nocapture
```

The corpus test prints a format-support matrix and fails if a slide expected
to open does not. CI runs the core tier on Linux for every PR; the extended
tier and the benchmarks run weekly (and on PRs that touch them).

The real-slide test reads OpenSlide's public
[CMU-1-Small-Region.svs](https://openslide.cs.cmu.edu/download/openslide-testdata/Aperio/)
and is skipped when `PATINA_TEST_SLIDE` is unset. CI downloads it, runs the
tests on all three platforms, checks the wasm32 build, and saves screenshots of
the app as build artifacts.

### Testing the app end to end

[docs/testing.md](docs/testing.md) has the details. In short:

- **UI tests** (`crates/patina-app/tests/ui.rs`) run the real `ViewerApp` in
  [egui_kittest](https://crates.io/crates/egui_kittest). They find menus and
  labels through the accessibility tree, click, drag and press keys, and
  compare wgpu-rendered frames with the PNGs in `tests/snapshots/` within a
  tolerance. A mismatch writes `NAME.diff.png`; `UPDATE_SNAPSHOTS=1 cargo test`
  accepts new images.
- **Automation** drives the real release app: `patina --automation
  script.txt` runs commands such as `open`, `zoom`, `drag`, `key`,
  `channel 2 off` and `screenshot out.png`, and `patina
  --automation-port 7878` takes the same commands over a local socket with JSON
  replies. CI runs [e2e/viewer.txt](e2e/viewer.txt) under Xvfb against a local
  `patina-server` and uploads the screenshots.

### Known constraint

egui is pinned to 0.37. wsi-rs 0.9.2 pins `fearless_simd = 1.0.0` and egui 0.38
needs `fearless_simd ^1.1`, so the two cannot share a build until wsi-rs moves
to a newer `jxr`.

## Releases

Release builds run only when a version tag is pushed, never on pull requests
or branch pushes, because macOS Actions minutes are expensive:

```sh
git tag v0.1.0-rc.1 && git push origin v0.1.0-rc.1   # pre-release
git tag v0.1.0      && git push origin v0.1.0        # release
```

The [Release workflow](.github/workflows/release.yml) builds a universal macOS
`.dmg` (arm64 and x86_64), a Windows `.zip` and a Linux AppImage and tarball,
and attaches them to a GitHub Release. A tag with a suffix such as `-rc.1`
becomes a pre-release. You can also run the workflow by hand from the Actions
tab to build one or all platforms without releasing. The builds are not signed
yet; [packaging/README.md](packaging/README.md) explains how to open them.

## Licence

Patina is released under the [MIT licence](LICENSE). Contributions are
accepted under the same licence.

Some material in the repository or used by the app comes from elsewhere and
keeps its own licence:

- **QuPath documentation images** in
  [docs/reference/images/qupath/](docs/reference/images/qupath/) are
  CC BY 4.0, © QuPath docs authors. They are not covered by the MIT licence;
  [docs/reference/ATTRIBUTION.md](docs/reference/ATTRIBUTION.md) lists each
  file and its source.
- **Analysis models** are not stored in the repository; *Analyze > Download
  models* fetches them. The StarDist weights are BSD-3-Clause. The H&E
  model was trained on MoNuSeg (CC BY-NC-SA 4.0), so check that suits your
  use. Patina shows each model's licence before download (see
  [docs/analysis.md](docs/analysis.md)).
- **Registration** in `crates/patina-register` reimplements methods from
  [VALIS](https://github.com/MathOnco/valis) (MIT, © 2021-2025
  Chandler Gatenbee); its notice is in
  [crates/patina-register/NOTICE-VALIS.md](crates/patina-register/NOTICE-VALIS.md).
- **Dependencies** are permissively licensed (MIT, Apache-2.0, BSD and
  similar). CI runs `cargo deny check licenses` against the list in
  [deny.toml](deny.toml). egui bundles fonts under the SIL Open Font
  Licence and the Ubuntu Font Licence.
