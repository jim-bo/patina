# Patina

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="brand/logo-with-name/patina-beside-color-on-dark.svg">
  <img src="brand/logo-with-name/patina-beside-color-on-light.svg" alt="Patina logo: a copper letter P with a bowl of green cells" height="80">
</picture>

Patina is an open-source viewer for cancer imaging: pathology slides and
radiology scans, in one place. It is written in Rust and runs as a desktop
app and in a browser, phones included. Look at public slides and scans at
[patina.bio](https://patina.bio), with nothing to install.

![A 12-channel tissue slide from the Human Tumor Atlas Network, open in the desktop app](docs/screenshots/htan-multiplex.png)

Patina is in early development and for research use only, not for diagnosis.

## What it does

- **View slides**: brightfield, and multiplexed or fluorescence images with
  many channels. It reads Aperio SVS, Hamamatsu NDPI, MIRAX, Philips, Leica
  SCN, Ventana BIF, Zeiss ZVI, Olympus VSI, OME-TIFF, OME-Zarr, DICOM and
  plain tiled TIFF.
- **View scans**: [CT, MRI and PET series](docs/radiology.md) from DICOM files,
  a server or the Imaging Data Commons, slice by slice.
- **Open public data**: the Data catalog lists public slide and scan
  collections and opens them from where they are published. See [every dataset
  in it](docs/datasets.md).
- **Annotate** with QuPath's tools, and exchange annotations with QuPath as
  GeoJSON.
- **Organise** slides into [projects](docs/projects.md) with datasets, tags
  and metadata, and import QuPath projects.
- **Measure cells**: [detection](docs/analysis.md) with StarDist or
  Cellpose-SAM, a [pixel classifier](docs/pixel-classifier.md), [marker gating
  and phenotypes](docs/multiplex.md), and [linked plots](docs/explore.md) with
  UMAP and PCA.
- **Compare** slides side by side, [registered](docs/compare.md), with an overlay
  or a lens.
- **Review**: hand out cases through [review workflows](docs/workflows.md), and
  run blinded [reader studies](docs/studies.md) with agreement statistics.
- **Check for patient information** in metadata, labels and pixels, and make
  [de-identified copies](docs/phi.md).
- **Make figures** with [panels, scale bars and insets](docs/figures.md) at
  journal sizes.
- **Work with AI agents**: nearly every action is also an [MCP
  tool](docs/mcp.md), and agents can leave [notes on a slide](docs/notes.md)
  for you to review.

Where Patina is going, and how far it is, is in [the plan](planning/README.md).

[Getting around](docs/getting-around.md) shows where each of these is in the
app. The full manual is at
[jim-bo.github.io/patina](https://jim-bo.github.io/patina/), built from
[docs/](docs/README.md).

## Ways to run it

| You want to | Use |
| --- | --- |
| Look at public slides and scans | [patina.bio](https://patina.bio), with nothing to install |
| Work on your own slides and scans | [The app](#install), on a Mac or Linux |
| Share projects in a lab or a hospital | [A server on your own hardware](docs/on-premise.md), with Docker Compose |
| See what a server is like, then delete it | [A server on Google Cloud](docs/google-cloud.md), started with one command. Not for patient data |
| Put public slides on a site of your own | [A public server](docs/deploy.md) or [a view-only site](docs/view-only.md) |

[Ways to run Patina](docs/ways-to-run.md) compares them: what you need, what it
costs, how people sign in, whether it suits patient data and how well it is
tested.

## Install

Each [release](https://github.com/jim-bo/patina/releases) has the app for macOS
and Linux. The builds are not signed yet, so
[packaging/README.md](packaging/README.md) explains how to open one the first
time. Recent releases have no Windows build; on Windows, build from source.

To build from source you need Rust 1.99 or newer and a C compiler (on a Mac,
the Xcode command line tools). There is no C library or cmake to install.

```sh
cargo run --release -p patina-app                       # empty window: File menu to open a slide
cargo run --release -p patina-app -- slide.svs          # open a slide file
cargo run --release -p patina-app -- --demo             # a generated H&E-like slide, no file needed
cargo run --release -p patina-app -- --demo-multiplex   # a generated 6-channel, 16-bit slide
```

Drag to pan, scroll or pinch to zoom, double-click to zoom in. **⌘K** (Ctrl+K)
finds any command by name. These are the most used shortcuts:

| Key | Command |
| --- | --- |
| `+` / `-` / `0` | Zoom in / out / fit the slide |
| `Cmd+0` (`Ctrl+0`) | Actual pixels (one slide pixel per screen pixel) |
| `1` to `9` | Show or hide channel 1 to 9 (multichannel slides, as in QuPath) |
| `M` `R` `O` `L` `P` `V` `B` `.` | Tools: move, rectangle, ellipse, line, polygon, polyline, brush, points (as in QuPath) |
| `Space` (hold) | Pan with any tool |
| `Shift+O` / `Shift+B` / `I` | Overview map / scale bar / slide details |
| `Cmd+Z` / `Cmd+Shift+Z` | Undo / redo |
| `Cmd+O` / `Cmd+L` | Open a slide / open from a server |
| `Cmd+1` to `Cmd+5` | Home, Projects, Viewer, Catalog, Work |

## Public datasets

![The Data catalog, searching for eye datasets](docs/screenshots/data-catalog.png)

**File > Data catalog…** searches public pathology and radiology collections,
among them TCGA, CPTAC, GTEx, HTAN and CAMELYON. By default nothing is copied
up front: slides stream from the publisher's own storage, and a scan is
fetched when you open it. You can also [keep a local
copy](docs/reference/catalog.md#keep-a-local-copy) of a whole study on your
own disk or server: it downloads from the publisher while you browse.

- [Datasets in the catalog](docs/datasets.md) lists every one, with body site,
  stain, size and licence.
- [Public dataset catalog](docs/reference/catalog.md) explains searching,
  loading into a project, and adding a dataset.

## Server and browser

The desktop app never needs a server. A server adds accounts, groups with
permission levels, shared projects, annotation history, an audit log, a DICOM
archive and the browser version:

```sh
patina serve                                                # one account, http://127.0.0.1:7272
patina-server --data /srv/patina user add alice --admin     # a shared server
patina-server --data /srv/patina --addr 0.0.0.0:7171 --slides /data/slides --tls-cert cert.pem --tls-key key.pem
```

In the app, **Sign in to a server…** on Home adds the server, and its projects
open like local ones.

| To | Read |
| --- | --- |
| Choose where to run it and set it up | [docs/ways-to-run.md](docs/ways-to-run.md) |
| Understand groups, permissions and every setting | [docs/server.md](docs/server.md) |
| Sign in through Keycloak, Entra ID, Google or another OpenID Connect provider | [docs/sign-in.md](docs/sign-in.md) |
| Use or build the browser version | [docs/web.md](docs/web.md) |
| Store and search radiology studies over DICOMweb | [docs/dicom-server.md](docs/dicom-server.md) |
| Run analysis next to the data, on Slurm for example | [docs/compute.md](docs/compute.md) |
| Put your own name, logo and colours on the front page | [docs/site.md](docs/site.md) |

## Driving it from an AI agent

```sh
patina --mcp                  # MCP on stdio, with the window
patina --mcp --headless       # no window, offscreen rendering
patina --mcp-http             # the same tools at http://127.0.0.1:7273/mcp, with a token
claude mcp add patina-desktop -- /path/to/patina --mcp
```

Agents read state and annotations as JSON and GeoJSON and take screenshots.
Their changes go into the same undo history and action log as yours. A server
has its own MCP endpoint at `/mcp`, limited by the user's permissions.
[docs/mcp.md](docs/mcp.md) has the tool list, and
[docs/commands.md](docs/commands.md) every command.

## Workspace

| Crate | What it holds |
| --- | --- |
| `crates/patina-types` | The `TileSource` trait; slide, tile and channel types; the encoded-tile LRU cache; viewport maths and prefetching; display adjustments; histograms; transforms and progress tracking; region pixel reading; and synthetic RGB and multiplex tile sources. Pure Rust, no GUI or slide-format dependencies, so it builds for wasm32 and lets `patina-slide` and `patina-register` stay independent of `patina-core`. |
| `crates/patina-core` | The `ProjectStore` trait; annotations (shapes, classes, undo, geometry operations through `geo`) and QuPath-compatible GeoJSON; detections, predictions, clinical/study/workflow/review/notes models; re-exports `patina-types`. No GUI or file-format dependencies, so it builds for wasm32. |
| `crates/patina-stats` | Agreement statistics for reader studies (Cohen's, weighted and Fleiss' kappa, Krippendorff's alpha, ICC, Bland-Altman, AUC, point matching, bootstrap), and tests that compare groups of patients (Welch, Fisher, Spearman, false-discovery rate, Kaplan-Meier, log-rank, hazard ratio), with no dependencies. |
| `crates/patina-api` | The small, stable surface extensions build against: `Command` (optionally with JSON arguments and results), `Registry`, `Extension`, `Tool` and the `Viewer` interface commands drive. |
| `crates/patina-slide` | Local slide files: a `TileSource` backed by wsi-rs. An openslide-rs fallback can slot in behind a Cargo feature if wsi-rs mis-reads a format. |
| `crates/patina-remote` | The server from the client side: `HttpSource`, a `TileSource` over HTTP(S) behind the encoded-tile cache, and `ServerStore`, a server's projects behind `ProjectStore`. Builds for wasm32, where it uses the page's own XHR and fetch with the session cookie. |
| `crates/patina-analysis` | Cell detection: StarDist and Cellpose-SAM built natively (candle) from the weights their authors publish, downloaded from a built-in catalogue; tiling with seam handling, cell expansion, shape and intensity measurements, H&E colour deconvolution, model cards and folders. ONNX models through tract. Native only. |
| `crates/patina-phi` | The local PHI check: a raw inventory of every TIFF tag, vendor XML field, DICOM attribute, MRXS and Zarr attribute, file name and label or macro image; field rules as data (`rules/default.toml`, fail-closed); value detectors; a report with masked excerpts; `patina phi`. Native only. |
| `crates/patina-figure` | Figure mode's engine: multipanel layout at journal widths, scale bars from pixel size, inset boxes, panel letters and colour keys, checks against published figure guidance, colour-blindness simulation, draft legend and methods, and PNG/TIFF (with dpi) and SVG export. Reads pixels through a trait, so it has no slide or GUI dependencies. |
| `crates/patina-project` | The slide library and project files: a `ProjectStore` backed by SQLite (bundled), one library per computer holding every slide with projects as collections, standalone `.patina` project files to import and export, and the QuPath `project.qpproj` reader. |
| `crates/patina-app` | The desktop app (`patina` binary, eframe/egui) and the slide canvas the browser version uses. Tiles load and decode on worker threads and draw through a wgpu shader that applies brightness, contrast and gamma. `trunk build` here makes the browser version (`index.html`, `web/`, `src/web.rs`). |
| `crates/patina-server` | The optional server (axum, rustls, moka): accounts, groups and permission levels, projects stored as Patina project files, annotation checks and history, audit log, browser sessions, the landing and sign-in pages (themeable, `site.rs`), the browser version at `/app/` and remote MCP at `/mcp`; `patina-server` and `patina serve`. The desktop app never needs it. |
| `crates/patina-catalog` | The Data catalog: reads the entries in `catalog/`, searches them, lists each dataset's files into a lock file, and fetches or streams them from the publisher. |
| `crates/patina-radiology` | CT, MRI and PET series: finds them in DICOM files, sorts the slices in patient space, decodes them to Hounsfield or other modality values and renders window/level views. |
| `crates/patina-radiomics` | Features of an outlined region of a CT: shape, intensity, texture, and Laws, Gabor and Laplacian-of-Gaussian filters, checked against the reference values of the Image Biomarker Standardisation Initiative. No dependencies. |
| `crates/patina-anatomy` | Outlines of 117 organs, bones, muscles and vessels on CT (`patina anatomy`): runs TotalSegmentator's networks on the processor or a graphics card from the weights their authors publish. Native only. |
| `crates/patina-cohort` | Cohort studies (`patina cohort`): measures every patient's tumour, groups the patients by a network of features, and compares survival and immune cells between the groups. Native only. |
| `crates/patina-predict` | Studies that predict an outcome from slides (`patina predict`): reads the patients and their slides' embeddings, keeps patients and hospitals whole, locks the test set, trains an attention model and reports how it did. Native only. |
| `crates/patina-dicom-store` | The server's DICOM archive: instances as files with an SQLite index, behind a `DicomStore` trait that an Orthanc server can also fill. |
| `crates/patina-dicom-codecs` | Pure-Rust decoders for JPEG-LS and 12-bit JPEG, so DICOM needs no C libraries. |
| `crates/patina-register` | Slide registration in pure Rust: landmark fits, automatic rigid and affine registration, and deformable (non-rigid) registration after VALIS's method. |
| `crates/patina-macos` | The few AppKit calls the Mac app needs: files opened from Finder, the pasteboard, the accent colour. |
| `web-shell` | The browser version's pages, toolbar and panels (Svelte), around the Rust slide canvas. |
| `extensions/example` | An example extension (a threshold detector and a command), built into the app with `--features ext-example`. |

Two design rules hold throughout:

- **Every tile and project read is async.** `TileSource` and `ProjectStore`
  are async traits, so local files, a server and the browser are
  implementations of the same interface.
- **The server is optional.** The desktop app sees projects only through
  `ProjectStore`: the local SQLite store (`patina-project`) or
  `ServerStore` (`patina-remote`). The permission rules live in
  `patina_core::access`, shared by the server and the app.

Extensions are compile-time crates against `patina-api`, not runtime plugins,
and register through the same `Registry` as the built-in commands.
[EXTENDING.md](EXTENDING.md) walks through `extensions/example`, which adds a
command and a cell detector.

## Development

[CONTRIBUTING.md](CONTRIBUTING.md) says how to pick an issue and send a change.

```sh
cargo test --workspace
PATINA_TEST_SLIDE=/path/to/CMU-1-Small-Region.svs cargo test -p patina-slide
cargo check -p patina-core -p patina-api -p patina-app --lib --target wasm32-unknown-unknown
```

The real-slide test reads OpenSlide's public
[CMU-1-Small-Region.svs](https://openslide.cs.cmu.edu/download/openslide-testdata/Aperio/)
and is skipped when `PATINA_TEST_SLIDE` is unset. Pull requests get quick
checks on Linux; UI snapshots, macOS, the slide corpus and end-to-end runs are
in a separate workflow. [docs/testing.md](docs/testing.md) says what runs when,
and how to test the app itself.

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
to open does not.

`patina SLIDE --bench` pans across the slide at full resolution for 8 seconds
with vsync off, then prints the mean and 95th-percentile frame times and how
many frames showed a blank tile. The goal is 60 fps on a laptop GPU with no
blank tiles after the first frame.

### Known constraint

egui is pinned to 0.37. wsi-rs 0.9.2 pins `fearless_simd = 1.0.0` and egui 0.38
needs `fearless_simd ^1.1`, so the two cannot share a build until wsi-rs moves
to a newer `jxr`.

## Releases

Pushing a version tag builds and publishes a release:

```sh
git tag v0.1.0-rc.1 && git push origin v0.1.0-rc.1   # pre-release
git tag v0.1.0      && git push origin v0.1.0        # release
```

The [Release workflow](.github/workflows/release.yml) builds the platforms
named in the repository variable `RELEASE_PLATFORMS` (macOS alone when it is
unset) and attaches them to a GitHub Release. Run it by hand from the Actions
tab to build any platform without releasing. It never runs on pull requests or
branch pushes, because macOS minutes are expensive.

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
