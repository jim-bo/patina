# Patina

Patina is an open-source whole-slide image viewer and annotator for digital
pathology, written in Rust. It aims to do what QuPath does for viewing and
annotating slides, in a single fast binary for macOS, Windows and Linux.

**Status: Phase 0 (spike).** It opens a slide and pans and zooms. Annotation,
projects and analysis come in later phases.

![The demo slide, zoomed in](docs/screenshots/demo-zoomed.png)

## Try it

```sh
cargo run --release -p patina-app                 # empty window: open a slide or the demo slide
cargo run --release -p patina-app -- slide.svs    # open a slide file
cargo run --release -p patina-app -- --demo       # a generated slide, no file needed
```

Drag to pan. Scroll, pinch or press `+` and `-` to zoom. Double-click zooms in;
`0` or **Fit** shows the whole slide. You can also drop a slide file on the
window.

Patina reads slides with [wsi-rs](https://github.com/frames-sg/wsi-rs), a
pure-Rust reader for Aperio SVS, Hamamatsu NDPI, MIRAX, Philips TIFF, OME-TIFF,
DICOM WSI and more, so there is no C library to install. Rust 1.99 or newer is
needed.

`--screenshot out.png` saves the window once every visible tile has loaded and
then quits; `--zoom F` starts at F times the fit zoom. CI uses both.

## Workspace

| Crate | What it holds |
| --- | --- |
| `crates/patina-core` | The `TileSource` and `ProjectStore` traits, slide and tile types, viewport maths and a synthetic slide. No GUI or file-format dependencies, so it builds for wasm32. |
| `crates/patina-slide` | Local slide files: a `TileSource` backed by wsi-rs. An openslide-rs fallback can slot in behind a Cargo feature if wsi-rs mis-reads a format. |
| `crates/patina-app` | The eframe/egui desktop viewer (`patina` binary). Tiles load on worker threads; coarser levels draw underneath while sharper tiles arrive. |
| `crates/patina-server` | A placeholder for the optional server (Phase 5). The desktop app never needs it. |

Two design rules from the plan are already in place:

- **Every tile and project read is async.** `TileSource` and `ProjectStore`
  are async traits, so a remote server and a browser client are new
  implementations, not a rewrite.
- **The server is optional.** The desktop app sees projects only through
  `ProjectStore`. A local store (SQLite, Phase 3) and a remote store (Phase 5)
  will drive the same UI.

Extensions will be compile-time crates against small traits and a registry,
not runtime plugins. The registry arrives in Phase 1 and the extension guide in
Phase 4.

## Development

```sh
cargo test --workspace
PATINA_TEST_SLIDE=/path/to/CMU-1-Small-Region.svs cargo test -p patina-slide
cargo check -p patina-core -p patina-app --lib --target wasm32-unknown-unknown
```

### Test slides and benchmarks

`test-corpus/corpus.toml` lists public test slides in every format we care
about (SVS, NDPI, MRXS, generic TIFF, OME-TIFF, OME-Zarr and, in the extended
tier, Philips, Leica, Ventana, DICOM, Zeiss and Olympus), plus multiplex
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

### Known constraint

egui is pinned to 0.37. wsi-rs 0.9.2 pins `fearless_simd = 1.0.0` and egui 0.38
needs `fearless_simd ^1.1`, so the two cannot share a build until wsi-rs moves
to a newer `jxr`.

## Licence

Not chosen yet.
