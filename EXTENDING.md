# Extending Patina

Patina has no runtime plugin system. To add a feature you write a small Rust
crate against `patina-api`, list it in the app behind a Cargo feature, and
build. Your code then takes the same path as the built-in features: it shows
up in the menus, takes keyboard shortcuts, can be scripted with
`--automation`, and is an MCP tool for AI agents, with no extra work.

`extensions/example` is a complete extension to copy. It adds a cell
detector and a command, and this guide walks through it.

```sh
cargo run -p patina-app --features ext-example -- --demo-multiplex
cargo test -p patina-app --features ext-example --test app -- analysis::
```

## What an extension can add

| Thing | Trait or type | Where it appears |
| --- | --- | --- |
| A command | `patina_api::Command` | Its menu, its shortcut, `--automation run <id>`, MCP tool `<id>` with `.` and `-` as `_` |
| A cell or object detector | `patina_api::Detector` | Analyze > Detect cells, `analysis.detectors`, `analysis.detect` |

New drawing tools are not pluggable yet. Exporters and importers are commands that read or write files (see
`example.class-counts` below, and `detections.export-csv` in
`crates/patina-app/src/analysis.rs`).

Every built-in feature registers through the same `Registry`, first, so
`crates/patina-app/src/builtin.rs`, `analysis.rs` and `project_cmds.rs` are
larger examples. A later registration with the same id replaces an earlier
one, so an extension can also replace a built-in command or detector.

## 1. Make the crate

```toml
# extensions/my-ext/Cargo.toml
[package]
name = "patina-ext-my"
version.workspace = true
edition.workspace = true

[dependencies]
patina-api.workspace = true
# Optional: helpers to read slide regions and measure shapes.
patina-analysis.workspace = true
```

Add it to `members` (not `default-members`) in the workspace `Cargo.toml`.

## 2. Implement `Extension`

```rust
use std::sync::Arc;
use patina_api::{Command, Extension, Menu, Registry, json};

pub struct MyExt;

impl Extension for MyExt {
    fn name(&self) -> &'static str {
        "my-ext"
    }

    fn register(&self, registry: &mut Registry) {
        registry.add_detector(Arc::new(MyDetector));
        registry.add(/* commands, see below */);
    }
}
```

## 3. A command

A command has an id (`area.verb`), a label, a menu, and either a plain
function of the `Viewer` or, with `Command::with_args`, a JSON Schema for its
arguments and a function that returns JSON. From the example:

```rust
Command::with_args(
    "example.class-counts",
    "Count detections by class",
    Menu::Analyze,
    json!({"type": "object", "properties": {
        "path": {"type": "string", "description": "Also write the counts to this CSV file"}
    }}),
    |v, args| {
        let d = v.detections().ok_or("no slide open")?;
        let counts = d.class_counts();
        // ... write args["path"] if given ...
        v.notify(format!("{} detections", d.len()));
        Ok(json!({ "total": d.len(), "classes": counts }))
    },
)
.needs_slide()     // greyed out with no slide open
.read_only()       // not recorded in the action log
.describe("Count detections per class; optionally write the counts as CSV.")
```

Other builder methods: `.shortcut(Modifiers, Key)`, `.hidden()` (no menu
entry; still scriptable and an MCP tool). The description is what an AI
agent reads, so say what the command does and what it returns.

The `Viewer` trait (in `patina-api`) is everything a command can see and
change: the slide and its info, the viewport, annotations (through
commands, so they land in undo), detections, channels, display settings,
notices (`notify` for news, `notify_error` for a failure, which stays until
it is closed), and starting a detection. Commands never draw; they change state
and the app redraws.

**Rule:** anything a person can do in the UI must be a command, so scripts
and agents can do it too. UI code emits commands rather than editing state
directly.

## 4. A detector

A detector finds objects in a region of a slide. The app runs it on a worker
thread, shows progress with a Cancel button, puts the objects in the
detection layer and the measurement table, saves them with the project, and
exports them to CSV and GeoJSON.

```rust
impl Detector for ThresholdNuclei {
    fn id(&self) -> &str { "example.threshold-nuclei" }
    fn label(&self) -> &str { "Threshold nuclei (example)" }
    fn description(&self) -> &str { "..." }
    fn params(&self) -> Value { json!({"type": "object", "properties": { ... }}) }

    fn detect(
        &self,
        source: &dyn TileSource,   // the slide: read tiles or regions
        region: &Region,           // bounds and outline, level-0 pixels
        params: &Value,            // arguments, matching params()
        progress: &Progress,       // set_total / step / cancelled
    ) -> Result<DetectorOutput, String> { ... }
}
```

- Read pixels with `patina_analysis::image::read_region` (any pyramid level,
  any channels, resampled to the scale you want).
- Call `progress.set_total(n)` then `progress.step()` per unit of work, and
  return `Err(patina_api::CANCELLED.into())` when `progress.cancelled()`.
- Return `DetectorOutput { columns, rows, run }`: the measurement names, one
  `(Detection, Vec<f32>)` per object (outlines in level-0 pixels, a `cell`
  outline if it has one, the `parent` from the region), and a JSON record of
  the run (your detector id, parameters, versions) that is kept with the
  results.
- Keep objects whose centroid is inside `region` (`region.contains`).
- Optionally implement `available()` to say why it cannot run (a missing
  model file, for instance); the dialog shows it greyed out with the reason.

`patina_analysis::measure` has shape measurements (area, perimeter,
circularity, calipers, solidity), polygon rasterisation, per-channel
statistics, cell expansion and H&E colour deconvolution, with QuPath's
measurement names, if you want your output to line up with the built-in
detectors.

## 5. List it in the app

```toml
# crates/patina-app/Cargo.toml
[features]
ext-my = ["dep:patina-ext-my"]

[target.'cfg(not(target_arch = "wasm32"))'.dependencies]
patina-ext-my = { path = "../../extensions/my-ext", optional = true }
```

```rust
// crates/patina-app/src/extensions.rs, in registry()
#[cfg(all(feature = "ext-my", not(target_arch = "wasm32")))]
list.push(&patina_ext_my::MyExt);
```

Then `cargo run -p patina-app --features ext-my`.

## 6. Test it

- Unit-test the detector on a `patina_analysis::memory::MemorySource`, an
  in-memory slide (see `extensions/example/src/lib.rs`).
- Drive the app in a headless harness with `egui_kittest`, as
  `crates/patina-app/tests/analysis.rs` does for the example: invoke your
  commands with `ViewerApp::invoke` and check the JSON they return.
- Script it end to end with `patina --automation script.txt` (see
  [docs/testing.md](docs/testing.md)).

## Finish it

A method that works out a result needs more than a command: progress and Cancel,
results that say a model made them, Undo, runs over many images and more. The list
is in [docs/new-methods.md](docs/new-methods.md).

## Show it with a guided demo

A new workflow, or a feature with several steps, comes with guided demos: at
least one where it goes well and one where it goes wrong. They teach it,
test it with real pointer input, and make the animated picture for its page
in the manual. A template in `workflows/` without one fails a test. See
[docs/guided-demos.md](docs/guided-demos.md).

## Models instead of code

A new StarDist model needs no code: put its `stardist_weights.h5` (as the
BioImage Model Zoo publishes it) or an ONNX export into a model folder with a
model card (`name.json`; copy one Patina wrote after a download and change
`file`, `format` and the thresholds) and it appears as a detector. To offer a
model in Analyze > Download models, add it to
`crates/patina-analysis/src/catalogue.json` with the address its authors
publish it at and its SHA-256. See [docs/analysis.md](docs/analysis.md).
