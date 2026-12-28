//! Cell detection in the viewer: the `analysis.*` and `detections.*`
//! commands, the detection overlay, the measurement table, the detection
//! dialog and the background run with progress and cancel.
//!
//! Detectors come from the registry ([`patina_api::Registry::add_detector`]),
//! so an extension's detector gets the same menu entry, dialog, commands
//! and MCP tools as the built-in StarDist models.

use std::sync::Arc;

use egui::{Color32, Pos2, Rect as ERect};
use patina_api::{
    Command, CommandResult, Detections, Detector, DetectorOutput, Key, Layer, Menu, Modifiers,
    PathClass, Progress, Region, Registry, Shape, Value, Viewer, json,
};
use patina_core::markers;
use patina_core::stain::Stain;
use patina_core::{Rect, Vec2, Viewport};

use crate::annotate::Edit;
use crate::loader::Job;
use crate::objects::write_file;

pub(crate) const SELECTED: Color32 = Color32::from_rgb(255, 255, 0);
/// Above this many detections on screen, draw a density map rather than
/// outlines, so panning stays smooth when zoomed out (in the browser too).
const MAX_OUTLINES: usize = 10_000;

// ---- the background run ----

/// A detection running on a worker thread.
pub struct AnalysisRun {
    pub detector: String,
    pub label: String,
    pub region: Region,
    pub progress: Arc<Progress>,
    pub job: Job<Result<DetectorOutput, String>>,
    /// The slide it runs on, so results never land on another slide.
    pub source: Arc<dyn patina_core::TileSource>,
    pub started: std::time::Instant,
}

impl AnalysisRun {
    pub fn start(
        ctx: &egui::Context,
        detector: Arc<dyn Detector>,
        source: Arc<dyn patina_core::TileSource>,
        info: patina_core::SlideInfo,
        region: Region,
        params: Value,
    ) -> Self {
        let progress = Arc::new(Progress::new());
        // The detector sees the slide as the viewer shows it, with a
        // project's channel names and pixel size, so measurements are named
        // after the channels on screen.
        // Sources are `Send + Sync` on native targets; the browser build has
        // one thread, where the trait asks for neither.
        #[cfg_attr(target_arch = "wasm32", allow(clippy::arc_with_non_send_sync))]
        let s: Arc<dyn patina_core::TileSource> =
            Arc::new(patina_core::WithInfo::new(source.clone(), info));
        let (p, r, d) = (progress.clone(), region.clone(), detector.clone());
        let job = Job::spawn(ctx, move || d.detect(s.as_ref(), &r, &params, &p));
        Self {
            detector: detector.id().to_owned(),
            label: detector.label().to_owned(),
            region,
            progress,
            job,
            source,
            started: std::time::Instant::now(),
        }
    }

    pub fn status(&self) -> Value {
        let (done, total) = self.progress.counts();
        json!({
            "state": if self.progress.cancelled() { "cancelling" } else { "running" },
            "detector": self.detector,
            "region": self.region.bounds,
            "parent": self.region.parent,
            "tiles_done": done,
            "tiles": total,
            "fraction": self.progress.fraction(),
            "message": self.progress.message(),
            "seconds": self.started.elapsed().as_secs_f64(),
        })
    }
}

/// Put a finished run's objects into `dets`, replacing those whose
/// centroid lies in the region. Returns how many were added.
pub fn apply(dets: &mut Detections, region: &Region, out: DetectorOutput) -> usize {
    patina_core::analysis::merge_detections(dets, region, out)
}

// ---- regions ----

/// The region a command names: `annotation` (an id, default the selected
/// area annotation), `rect` (`[x, y, width, height]`) or `whole_slide`.
pub fn region_arg(v: &dyn Viewer, args: &Value) -> Result<Region, String> {
    let info = v.slide_info().ok_or("no slide open")?;
    let (w, h) = (info.width() as f64, info.height() as f64);
    if let Some(r) = Region::from_args(args, w, h)? {
        return Ok(r);
    }
    let anns = v.annotations().ok_or("no slide open")?;
    let a = match args["annotation"].as_str() {
        Some(id) => anns.get(id).ok_or_else(|| format!("no annotation {id}"))?,
        None => anns
            .selected()
            .filter(|a| a.shape.is_area())
            .last()
            .ok_or("Select an area annotation to analyse (or pass rect or whole_slide)")?,
    };
    Region::of_annotation(a, w, h)
}

fn need_detections(v: &mut dyn Viewer) -> Result<&mut Detections, String> {
    v.detections_mut().ok_or_else(|| "no slide open".to_owned())
}

/// The colour of detections with no class yet: a neutral grey, so cells
/// nobody has typed don't read as a class (annotations keep QuPath's red).
pub const UNTYPED_COLOR: [u8; 3] = [168, 170, 178];

/// The colour of a detection class, from the annotation class list or
/// else a stable colour from the name; grey when it has none.
pub fn class_color(classes: &[PathClass], class: Option<&str>) -> [u8; 3] {
    let Some(c) = class else {
        return UNTYPED_COLOR;
    };
    classes.iter().find(|k| k.name == c).map_or_else(
        || {
            let h = c
                .bytes()
                .fold(7u32, |h, b| h.wrapping_mul(31).wrapping_add(u32::from(b)));
            patina_core::channels::palette_color(h as usize % 6)
        },
        |k| k.color,
    )
}

/// A detection's colour: its phenotype's colour from the multiplex gating,
/// else its class colour.
pub fn det_color(dets: &Detections, classes: &[PathClass], class: Option<&str>) -> [u8; 3] {
    class
        .and_then(|c| dets.gating.as_ref().and_then(|g| g.color_of(c)))
        .or_else(|| class.and_then(|c| dets.explore.population(c).map(|p| p.color)))
        .unwrap_or_else(|| class_color(classes, class))
}

/// How strongly a cell is filled in its class colour.
const FILL: f32 = 0.3;

/// How one cell is drawn: its colour, and how strongly it is filled. By a
/// measurement if the person chose one, else by its class.
pub fn cell_look(dets: &Detections, classes: &[PathClass], i: usize) -> ([u8; 3], f32) {
    let Some((by, column)) = dets.colored_by() else {
        let class = dets.items()[i].class.as_deref();
        return (det_color(dets, classes, class), FILL);
    };
    measured_look(by.place(dets.value(i, column)))
}

/// The look of a cell at this place of the scale; grey without a value.
/// The more there is, the less the image shows through.
fn measured_look(place: Option<f32>) -> ([u8; 3], f32) {
    place.map_or((UNTYPED_COLOR, 0.15), |t| {
        (crate::explore_ui::viridis(t), 0.35 + 0.5 * t)
    })
}

/// The triangles that fill an outline which can't be filled by a fan from
/// `middle`, because it bends in on itself; none where a fan will do, as it
/// does for most cells.
pub fn bent_fill(ring: &[[f32; 2]], middle: [f32; 2]) -> Option<Vec<[usize; 3]>> {
    let n = ring.len();
    let side = |k: usize| {
        let (a, b) = (ring[k], ring[(k + 1) % n]);
        (a[0] - middle[0]) * (b[1] - middle[1]) - (a[1] - middle[1]) * (b[0] - middle[0])
    };
    let fan = (0..n).all(|k| side(k) >= 0.0) || (0..n).all(|k| side(k) <= 0.0);
    if fan {
        return None;
    }
    use geo::TriangulateEarcut;
    let line: Vec<geo::Coord<f64>> = ring
        .iter()
        .map(|p| geo::coord! { x: f64::from(p[0]), y: f64::from(p[1]) })
        .collect();
    let poly = geo::Polygon::new(line.into(), Vec::new());
    let t = poly.earcut_triangulation();
    // The closing corner is the first again.
    let (thirds, _) = t.triangle_indices.as_chunks::<3>();
    Some(thirds.iter().map(|t| t.map(|i| i % n)).collect())
}

// ---- commands ----

/// The `analysis.*` and `detections.*` commands.
pub struct AnalysisCommands;

impl patina_api::Extension for AnalysisCommands {
    fn name(&self) -> &'static str {
        "analysis"
    }

    fn register(&self, r: &mut Registry) {
        register(r);
    }
}

fn register(r: &mut Registry) {
    let none = Modifiers::NONE;
    r.add(
        Command::new(
            "analysis.detect-dialog",
            "Detect cells…",
            Menu::Analyze,
            |v| v.request_analysis_dialog("detect"),
        )
        .needs_slide()
        .describe("Open the cell detection dialog for the selected annotation."),
    );
    r.add(
        Command::with_args(
            "analysis.detectors",
            "List detectors",
            Menu::Analyze,
            json!({"type": "object", "properties": {}}),
            |v, _| {
                let as_json = |d: &Arc<dyn Detector>| {
                    json!({
                        "id": d.id(),
                        "label": d.label(),
                        "description": d.description(),
                        "available": d.available().err().map_or(Value::Bool(true), Value::String),
                        "params": d.params(),
                    })
                };
                let list: Vec<Value> = v.detectors().iter().map(as_json).collect();
                let mut out = json!({ "detectors": list, "model_folders": model_folders() });
                // Whether the brightfield slide's stain is known, or has to
                // be asked before its cells are measured.
                if v.slide_info().is_some_and(|i| i.channels.is_rgb()) {
                    out["stain"] = json!(v.slide_stain().map(Stain::id));
                }
                if let Some(server) = v.server_detectors() {
                    out["server_detectors"] = Value::Array(server.iter().map(as_json).collect());
                }
                Ok(out)
            },
        )
        .read_only()
        .hidden()
        .describe(
            "List the cell detectors (models) this build has, whether each can run, and their \
             parameters, with the open brightfield slide's stain (null when not known); for a slide on a server, also the server's (server_detectors).",
        ),
    );
    r.add(
        Command::with_args(
            "analysis.detect",
            "Detect cells",
            Menu::Analyze,
            json!({"type": "object", "properties": {
                "detector": {"type": "string", "description": "Detector id from analysis.detectors; default the first available one that suits the slide"},
                "annotation": {"type": "string", "description": "Area annotation to analyse; default the selected one"},
                "rect": {"type": "array", "items": {"type": "number"}, "description": "Or a rectangle [x, y, width, height] in slide pixels"},
                "whole_slide": {"type": "boolean", "description": "Or the whole slide (slow on large slides)"},
                "params": {"type": "object", "description": "Detector parameters, such as channel, prob_threshold, cell_expansion_um, and stain (H&E or H-DAB) for a brightfield slide without a Stain value"},
                "on": {"type": "string", "enum": ["local", "server"], "description": "Where to run: this computer, or the server the slide is on (which stores the results with the slide). Default here when this computer has the model, else the server."}
            }}),
            detect,
        )
        .needs_slide()
        .hidden()
        .describe(
            "Start cell detection in the background on an area annotation, a rectangle or the \
             whole slide, here or on the slide's server. Detections already inside the region \
             are replaced. Poll analysis.status or call wait.",
        ),
    );
    r.add(
        Command::new(
            "analysis.download-models-dialog",
            "Download models…",
            Menu::Analyze,
            |v| v.request_analysis_dialog("models"),
        )
        .describe("Open the dialog to download detection models and choose the data folder."),
    );
    r.add(
        Command::with_args(
            "analysis.list-models",
            "Models available to download",
            Menu::Analyze,
            json!({"type": "object", "properties": {
                "source": {"type": "string", "description": "A mirror (URL or folder) with the weights files by name, or with its own models.json; default the built-in catalogue, which downloads from where each model's authors publish it (or PATINA_MODELS_URL)"}
            }}),
            |_v, args| {
                #[cfg(not(target_arch = "wasm32"))]
                {
                    crate::models::available(args["source"].as_str().map(str::to_owned))
                }
                #[cfg(target_arch = "wasm32")]
                {
                    let _ = args;
                    Err("not available in the browser".into())
                }
            },
        )
        .read_only()
        .hidden()
        .describe("List the models a source offers, with licences, sizes and whether each is installed."),
    );
    r.add(
        Command::with_args(
            "analysis.download-models",
            "Download models",
            Menu::Analyze,
            json!({"type": "object", "properties": {
                "models": {"type": "array", "items": {"type": "string"}, "description": "Model names; default all on offer (Cellpose-SAM alone is 1.2 GB)"},
                "source": {"type": "string", "description": "A mirror (URL or folder) with the weights files by name; default the built-in catalogue (or PATINA_MODELS_URL)"}
            }}),
            |v, args| {
                let names = args["models"]
                    .as_array()
                    .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_owned)).collect())
                    .unwrap_or_default();
                v.start_model_download(names, args["source"].as_str().map(str::to_owned))
            },
        )
        .hidden()
        .describe(
            "Download models into the data folder's models folder in the background, checking \
             each file's SHA-256. Poll analysis.download-status or call wait; new models then \
             appear in analysis.detectors.",
        ),
    );
    r.add(
        Command::with_args(
            "analysis.download-status",
            "Model download status",
            Menu::Analyze,
            json!({"type": "object", "properties": {}}),
            |v, _| Ok(v.model_download_status()),
        )
        .read_only()
        .hidden()
        .describe("Progress of the running model download, or the outcome of the last one."),
    );
    r.add(
        Command::with_args(
            "settings.data-folder",
            "Data folder",
            Menu::Analyze,
            json!({"type": "object", "properties": {
                "path": {"type": "string", "description": "Absolute path of the new data folder (created if missing)"},
                "reset": {"type": "boolean", "description": "Go back to the default folder"}
            }}),
            |v, args| {
                if args["reset"].as_bool() == Some(true) {
                    v.set_data_folder(None)
                } else if let Some(p) = args["path"].as_str() {
                    v.set_data_folder(Some(p.to_owned()))
                } else {
                    Ok(v.data_folder())
                }
            },
        )
        .hidden()
        .describe(
            "Get or set the data folder, where Patina keeps downloaded models (in its models \
             folder). PATINA_DATA_DIR overrides it.",
        ),
    );
    r.add(
        Command::with_args(
            "analysis.status",
            "Analysis status",
            Menu::Analyze,
            json!({"type": "object", "properties": {}}),
            |v, _| Ok(v.analysis_status()),
        )
        .read_only()
        .hidden()
        .describe("Progress of the running analysis, or the outcome of the last one."),
    );
    r.add(
        Command::new("analysis.cancel", "Cancel analysis", Menu::Analyze, |v| {
            v.cancel_analysis()
        })
        .hidden()
        .describe("Stop the running analysis; detections stay as they were."),
    );
    r.add(
        Command::with_args(
            "detections.summary",
            "Detection summary",
            Menu::Analyze,
            json!({"type": "object", "properties": {}}),
            |v, _| {
                let d = v.detections().ok_or("no slide open")?;
                let cols: Vec<Value> = d
                    .summary()
                    .into_iter()
                    .map(|s| {
                        json!({"name": s.name, "count": s.count, "mean": finite(s.mean),
                               "std": finite(s.std), "min": finite(s.min), "max": finite(s.max)})
                    })
                    .collect();
                let known = v
                    .annotations()
                    .map(|a| a.classes().to_vec())
                    .unwrap_or_default();
                let d = v.detections().ok_or("no slide open")?;
                // The colour each class is drawn in, so a page listing the
                // classes matches the slide.
                let colors: serde_json::Map<String, Value> = d
                    .class_counts()
                    .keys()
                    .map(|k| {
                        let [r, g, b] = class_color(&known, Some(k));
                        (k.clone(), json!(format!("#{r:02x}{g:02x}{b:02x}")))
                    })
                    .collect();
                Ok(json!({
                    "count": d.len(),
                    "colors": colors,
                    // Every detection is one cell, as Explore counts them; some also
                    // carry a cell outline around the nucleus (N64).
                    "cells": d.len(),
                    "cell_outlines": d.items().iter().filter(|x| x.is_cell()).count(),
                    "classes": d.class_counts(),
                    "measurements": cols,
                    "runs": d.runs,
                    "selected": d.selected(),
                }))
            },
        )
        .needs_slide()
        .read_only()
        .hidden()
        .describe("Count, classes and per-measurement mean, std, min and max of the detections."),
    );
    r.add(
        Command::with_args(
            "detections.table",
            "Detection table",
            Menu::Analyze,
            json!({"type": "object", "properties": {
                "offset": {"type": "integer"},
                "limit": {"type": "integer", "description": "Rows to return, at most 1000 (default 100)"},
                "columns": {"type": "array", "items": {"type": "string"}, "description": "Measurements to include; default all"}
            }}),
            table,
        )
        .needs_slide()
        .read_only()
        .hidden()
        .describe("Rows of the measurement table: id, class, parent, centroid and measurements."),
    );
    r.add(
        Command::with_args(
            "detections.select",
            "Select detection",
            Menu::Analyze,
            json!({"type": "object", "properties": {
                "index": {"type": "integer", "description": "Row in the table; omit to clear"},
                "center": {"type": "boolean", "description": "Centre the view on it"}
            }}),
            |v, args| {
                let i = args["index"].as_u64().map(|i| i as usize);
                let d = need_detections(v)?;
                if let Some(i) = i
                    && i >= d.len()
                {
                    return Err(format!("no detection {i}; there are {}", d.len()));
                }
                d.select(i);
                let c = i.map(|i| d.centroid(i));
                if let (Some(c), true) = (c, args["center"].as_bool().unwrap_or(false)) {
                    v.look_at(Vec2::new(f64::from(c[0]), f64::from(c[1])));
                }
                Ok(json!({ "selected": i }))
            },
        )
        .needs_slide()
        .hidden()
        .describe("Select a detection by table row, optionally centring the view on it."),
    );
    r.add(
        Command::with_args(
            "detections.classify",
            "Classify by measurement",
            Menu::Analyze,
            json!({"type": "object", "required": ["measurement", "threshold"], "properties": {
                "measurement": {"type": "string", "description": "Column name, such as \"Nucleus: CD8 mean\""},
                "threshold": {"type": "number"},
                "above": {"type": "string", "description": "Class at or above the threshold (default Positive)"},
                "below": {"type": "string", "description": "Class below it (default Negative)"}
            }}),
            |v, args| {
                let m = args["measurement"].as_str().ok_or("measurement is required")?;
                let t = args["threshold"].as_f64().ok_or("threshold is required")? as f32;
                let above = args["above"].as_str().unwrap_or("Positive").to_owned();
                let below = args["below"].as_str().unwrap_or("Negative").to_owned();
                let d = need_detections(v)?;
                let [high, low] = d.classify_threshold(m, t, Some(&above), Some(&below))?;
                let mut out = json!({ above: high, below: low });
                // Never counted as below: nobody measured them.
                let left = d.len() - high - low;
                if left > 0 {
                    out["not measured, left as they were"] = json!(left);
                }
                Ok(out)
            },
        )
        .needs_slide()
        .hidden()
        .describe(
            "Classify detections by one measurement against a threshold, as QuPath's single \
             measurement classifier.",
        ),
    );
    r.add(
        Command::with_args(
            "detections.export-csv",
            "Export measurements…",
            Menu::Analyze,
            json!({"type": "object", "properties": {
                "path": {"type": "string", "description": "Where to write CSV. Without it, a file dialog opens."}
            }}),
            |v, args| match args["path"].as_str() {
                None => {
                    v.request_analysis_dialog("export-csv");
                    Ok(Value::Null)
                }
                Some(p) => {
                    let name = v.slide_info().map(|i| i.name.clone()).unwrap_or_default();
                    let mpp = v.slide_info().and_then(|i| i.microns_per_pixel);
                    let d = v.detections().ok_or("no slide open")?;
                    write_file(p, &d.to_csv(&name, mpp))?;
                    Ok(json!({ "path": p, "rows": d.len(), "columns": d.columns().len() + 7 }))
                }
            },
        )
        .needs_slide()
        .describe("Write the measurement table as CSV with QuPath's columns."),
    );
    r.add(
        Command::with_args(
            "detections.export-geojson",
            "Export detections as GeoJSON…",
            Menu::Analyze,
            json!({"type": "object", "properties": {
                "path": {"type": "string", "description": "Where to write GeoJSON. Without it, a file dialog opens."}
            }}),
            |v, args| match args["path"].as_str() {
                None => {
                    v.request_analysis_dialog("export-geojson");
                    Ok(Value::Null)
                }
                Some(p) => {
                    let classes = v.annotations().map(|a| a.classes().to_vec()).unwrap_or_default();
                    let d = v.detections().ok_or("no slide open")?;
                    let fc = d.to_geojson(&classes);
                    write_file(p, &serde_json::to_string(&fc).expect("json"))?;
                    Ok(json!({ "path": p, "count": d.len() }))
                }
            },
        )
        .needs_slide()
        .describe("Write the detections as QuPath-compatible GeoJSON cells with measurements."),
    );
    r.add(
        Command::with_args(
            "detections.import-geojson",
            "Import detections…",
            Menu::Analyze,
            json!({"type": "object", "properties": {
                "path": {"type": "string", "description": "A GeoJSON file of QuPath cells or detections. Without it, a file dialog opens."}
            }}),
            |v, args| match args["path"].as_str() {
                None => {
                    v.request_analysis_dialog("import-geojson");
                    Ok(Value::Null)
                }
                Some(p) => {
                    let text = crate::objects::read_file(p)?;
                    let gj: Value = serde_json::from_str(&text).map_err(|e| format!("{p}: {e}"))?;
                    let (incoming, _) = Detections::from_geojson(&gj);
                    let n = incoming.len();
                    let cols = incoming.columns().to_vec();
                    let rows = (0..n)
                        .map(|i| (incoming.items()[i].clone(), incoming.row(i).to_vec()))
                        .collect();
                    need_detections(v)?.append(&cols, rows);
                    Ok(json!({ "path": p, "count": n }))
                }
            },
        )
        .needs_slide()
        .describe("Add cells or detections from GeoJSON written by QuPath or Patina."),
    );
    r.add(
        Command::with_args(
            "detections.clear",
            "Clear detections",
            Menu::Analyze,
            json!({"type": "object", "properties": {
                "in_selected": {"type": "boolean", "description": "Only those inside the selected area annotation"}
            }}),
            |v, args| {
                let region = if args["in_selected"].as_bool() == Some(true) {
                    Some(region_arg(v, &json!({}))?)
                } else {
                    None
                };
                let d = need_detections(v)?;
                let (before, n) = match region {
                    Some(r) => {
                        let before = d.clone();
                        let inside = |c: [f32; 2]| r.contains([f64::from(c[0]), f64::from(c[1])]);
                        let n = d.remove_where(|_, c| inside(c));
                        (before, n)
                    }
                    None => {
                        // Moved, not copied: there may be millions.
                        let before = d.exchange(Detections::new());
                        let n = before.len();
                        (before, n)
                    }
                };
                if n > 0 {
                    v.detections_cleared(before, n);
                }
                Ok(json!({ "removed": n }))
            },
        )
        .needs_slide()
        .describe("Delete all detections, or those inside the selected annotation. Undo brings them back until the slide closes."),
    );
    for (id, label, layer, key, desc) in [
        (
            "view.detections",
            "Show detections",
            Layer::Detections,
            Some(Key::D),
            "Show or hide detected nuclei and cells.",
        ),
        (
            "view.fill-detections",
            "Fill detections",
            Layer::DetectionFill,
            Some(Key::G),
            "Fill detections with their class colour.",
        ),
        (
            "view.measurements",
            "Measurement table",
            Layer::MeasurementPanel,
            None,
            "Show or hide the measurement table of the detections.",
        ),
    ] {
        let mut c = Command::new(id, label, Menu::Analyze, move |v| {
            let on = v.layer_visible(layer);
            v.set_layer_visible(layer, !on);
        })
        .describe(desc);
        if let Some(k) = key {
            c = c.shortcut(none, k);
        }
        r.add(c);
    }
}

fn finite(v: f64) -> Value {
    if v.is_finite() { json!(v) } else { Value::Null }
}

fn model_folders() -> Vec<String> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        patina_analysis::model_dirs()
            .iter()
            .map(|p| p.display().to_string())
            .collect()
    }
    #[cfg(target_arch = "wasm32")]
    {
        Vec::new()
    }
}

fn detect(v: &mut dyn Viewer, args: &Value) -> CommandResult {
    let local = v.detectors();
    let multi = v.slide_info().is_some_and(|i| !i.channels.is_rgb());
    let on = args["on"].as_str();
    let server = match on {
        Some("local") => None,
        Some("server") | None => v.server_detectors(),
        Some(x) => return Err(format!("on: use local or server, not {x}")),
    };
    let on_server = match on {
        Some("server") => {
            if server.is_none() {
                return Err("the open slide is not on a server".into());
            }
            true
        }
        Some(_) => false,
        // Here when this computer can run it, else on the slide's server.
        None => {
            let here = match args["detector"].as_str() {
                Some(id) => local.iter().any(|d| d.id() == id && d.available().is_ok()),
                None => pick_detector(&local, multi).is_some(),
            };
            !here && server.is_some()
        }
    };
    let detectors = if on_server {
        server.unwrap_or_default()
    } else {
        local
    };
    let det = match args["detector"].as_str() {
        Some(id) => detectors
            .iter()
            .find(|d| d.id() == id)
            .cloned()
            .ok_or_else(|| {
                let ids: Vec<&str> = detectors.iter().map(|d| d.id()).collect();
                let place = if on_server { "the server has" } else { "have" };
                format!("no detector {id}; {place} {ids:?}")
            })?,
        None if on_server => pick_detector(&detectors, multi).ok_or(
            "The server has no detection models yet; an administrator can download them \
             (patina-server models download, or the server's download_models tool)",
        )?,
        None => pick_detector(&detectors, multi).ok_or_else(|| {
            format!(
                "No cell detection model is installed. Download one with Analyze > \
                 Download models (analysis.download-models), or put a model card and its \
                 weights into one of {:?}",
                model_folders()
            )
        })?,
    };
    det.available()?;
    if let Some(info) = v.slide_info() {
        det.fits(&info.channels)?;
    }
    let region = region_arg(v, args)?;
    let params = args.get("params").cloned().unwrap_or_else(|| json!({}));
    if on_server {
        return v.start_server_analysis(json!({
            "kind": "detect",
            "detector": det.id(),
            "region": region,
            "params": params,
        }));
    }
    v.start_detection(det, region, params)
}

/// The detector to use when none is named: the fast ones first (N63:
/// Cellpose-SAM took 21 s for a small region on CPU). StarDist for the
/// slide's kind, then nuclei by threshold, then any other available one
/// that suits the slide (an id saying `fluo` for multichannel slides).
pub fn pick_detector(detectors: &[Arc<dyn Detector>], multi: bool) -> Option<Arc<dyn Detector>> {
    let ok: Vec<&Arc<dyn Detector>> = detectors.iter().filter(|d| d.available().is_ok()).collect();
    let rank = |d: &Arc<dyn Detector>| {
        let id = d.id();
        let suits = id.contains("fluo") == multi;
        if id.starts_with("stardist") && suits {
            0
        } else if id == "nuclei-threshold" {
            1
        } else if suits {
            2
        } else {
            3
        }
    };
    ok.into_iter().min_by_key(|d| rank(d)).cloned()
}

fn table(v: &mut dyn Viewer, args: &Value) -> CommandResult {
    let d = v.detections().ok_or("no slide open")?;
    let offset = args["offset"].as_u64().unwrap_or(0) as usize;
    let limit = args["limit"].as_u64().unwrap_or(100).min(1000) as usize;
    let wanted: Vec<usize> = match args["columns"].as_array() {
        Some(a) => a
            .iter()
            .filter_map(Value::as_str)
            .map(|n| {
                d.column_index(n)
                    .ok_or_else(|| format!("no measurement {n:?}"))
            })
            .collect::<Result<_, _>>()?,
        None => (0..d.columns().len()).collect(),
    };
    let rows: Vec<Value> = (offset..d.len().min(offset + limit))
        .map(|i| {
            let x = &d.items()[i];
            let c = d.centroid(i);
            let mut vals = serde_json::Map::new();
            for &k in &wanted {
                vals.insert(d.columns()[k].clone(), finite(f64::from(d.value(i, k))));
            }
            json!({
                "index": i,
                "id": patina_core::detection::uuid_for(x.id),
                "type": x.object_type(),
                "class": x.class,
                "parent": x.parent,
                "centroid": [c[0], c[1]],
                "measurements": vals,
            })
        })
        .collect();
    Ok(json!({ "total": d.len(), "offset": offset, "rows": rows }))
}

// ---- drawing ----

fn to_screen(vp: &Viewport, screen: Rect, p: [f32; 2]) -> Pos2 {
    let s = vp.slide_to_screen(Vec2::new(f64::from(p[0]), f64::from(p[1])), screen);
    Pos2::new(s.x as f32, s.y as f32)
}

/// Which detections are drawn: sources (catalog layers, by the tag their
/// detections carry as parent; "" for everything else) and classes (""
/// for unclassified) the user switched off.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DetectionFilter {
    pub hidden_sources: std::collections::BTreeSet<String>,
    pub hidden_classes: std::collections::BTreeSet<String>,
}

impl DetectionFilter {
    pub fn is_empty(&self) -> bool {
        self.hidden_sources.is_empty() && self.hidden_classes.is_empty()
    }

    /// Whether detection `i` is drawn.
    pub fn shows(&self, dets: &Detections, sources: &[String], i: usize) -> bool {
        if self.is_empty() {
            return true;
        }
        let d = &dets.items()[i];
        let class = d.class.as_deref().unwrap_or("");
        if self.hidden_classes.contains(class) {
            return false;
        }
        let source = d
            .parent
            .as_deref()
            .filter(|p| sources.iter().any(|s| s == p))
            .unwrap_or("");
        !self.hidden_sources.contains(source)
    }
}

/// The catalog layers a slide's detections came from: each run's
/// `catalogLayer` tag, which its detections carry as their parent.
pub fn detection_sources(dets: &Detections) -> Vec<String> {
    let mut out: Vec<String> = dets
        .runs
        .iter()
        .filter_map(|r| r["catalogLayer"].as_str().map(str::to_owned))
        .collect();
    out.dedup();
    out
}

/// One source of detections in the layer list: a catalog layer, or the
/// slide's other detections.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DetLayer {
    /// The catalog layer tag its detections carry as parent; "" for the rest.
    pub tag: String,
    pub title: String,
    /// Who made them (a catalog layer's maker), or what (a detection run).
    pub maker: String,
    pub count: usize,
    /// Its classes, most common first, unclassified ("") last:
    /// (class, colour, count).
    pub classes: Vec<(String, [u8; 3], usize)>,
}

/// The runs behind the cells that belong to no catalog layer
/// ([`patina_core::analysis::runs_behind`]).
pub fn other_runs(dets: &Detections) -> Vec<(Option<&Value>, usize)> {
    let sources = detection_sources(dets);
    patina_core::analysis::runs_behind(dets, |d| {
        !d.parent
            .as_deref()
            .is_some_and(|p| sources.iter().any(|s| s == p))
    })
}

/// The slide's detections by source, for the layer list, each with its
/// own class counts.
pub fn detection_layers(dets: &Detections, classes: &[PathClass]) -> Vec<DetLayer> {
    let sources = detection_sources(dets);
    let mut counts: Vec<std::collections::BTreeMap<String, usize>> =
        vec![Default::default(); sources.len() + 1];
    for d in dets.items() {
        let at = d
            .parent
            .as_deref()
            .and_then(|p| sources.iter().position(|s| s == p))
            .unwrap_or(sources.len());
        *counts[at]
            .entry(d.class.clone().unwrap_or_default())
            .or_default() += 1;
    }
    let legend = |m: &std::collections::BTreeMap<String, usize>| {
        let mut v: Vec<(String, [u8; 3], usize)> = m
            .iter()
            .map(|(c, n)| {
                let color = det_color(dets, classes, (!c.is_empty()).then_some(c.as_str()));
                (c.clone(), color, *n)
            })
            .collect();
        v.sort_by_key(|(c, _, n)| (c.is_empty(), std::cmp::Reverse(*n)));
        v
    };
    let mut out: Vec<DetLayer> = sources
        .iter()
        .enumerate()
        .map(|(k, tag)| {
            let run = dets
                .runs
                .iter()
                .find(|r| r["catalogLayer"].as_str() == Some(tag));
            let text = |key: &str| run.and_then(|r| r[key].as_str()).unwrap_or("").to_owned();
            let title = Some(text("model"))
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| tag.clone());
            DetLayer {
                tag: tag.clone(),
                title,
                maker: text("maker"),
                count: counts[k].values().sum(),
                classes: legend(&counts[k]),
            }
        })
        .collect();
    let rest = &counts[sources.len()];
    let n: usize = rest.values().sum();
    if n > 0 {
        // The runs whose cells these are name them.
        let mut names: Vec<&str> = Vec::new();
        for (run, _) in other_runs(dets) {
            let name = run.and_then(patina_core::analysis::run_name);
            let name = name.unwrap_or("cells added another way");
            if !names.contains(&name) {
                names.push(name);
            }
        }
        let found = names != ["cells added another way"];
        let title = match (found, sources.is_empty()) {
            (true, _) => names.join(" and "),
            (false, true) => "Detections".to_owned(),
            (false, false) => "Other detections".to_owned(),
        };
        out.push(DetLayer {
            tag: String::new(),
            title,
            maker: if found {
                "Cell detection".into()
            } else {
                String::new()
            },
            count: n,
            classes: legend(rest),
        });
    }
    out
}

/// Draw the detections on screen: cell outlines in the class colour,
/// nuclei fainter, the selected one in yellow. With too many on screen to
/// outline smoothly, a density map instead: small squares shaded by how
/// many cells fall in each, in their colour.
#[allow(clippy::too_many_arguments)]
pub fn paint(
    painter: &egui::Painter,
    dets: &Detections,
    classes: &[PathClass],
    vp: &Viewport,
    screen: Rect,
    fill: bool,
    opacity: f32,
    filter: &DetectionFilter,
    gpu: Option<&mut crate::outlines::OutlineGpu>,
) {
    if dets.is_empty() {
        return;
    }
    let vis = vp.visible_slide_rect(screen);
    let rect = [
        vis.min.x as f32,
        vis.min.y as f32,
        vis.max.x as f32,
        vis.max.y as f32,
    ];
    // Screen points per slide pixel.
    let scale = vp.zoom as f32;
    // With cells selected (Explore), the rest fade so the selection
    // stands out wherever it is brushed from.
    let cells = dets.cell_selection();
    // One cell (a click) is highlighted without fading the others, as a
    // plain detection selection always was.
    let fade = if cells.count() > 1 { 0.35 } else { 1.0 };
    // Too many to outline: the density map. Counted, not listed, so a
    // zoomed-out frame does not touch every cell.
    if scale < 0.02 || dets.more_in_rect_than(rect, MAX_OUTLINES) {
        paint_density(painter, dets, classes, vp, screen, filter, fade, opacity);
        // Selected cells on top.
        if !cells.is_empty() {
            let mut top = egui::Mesh::default();
            for i in cells.iter() {
                let c = dets.centroid(i);
                if c[0] >= rect[0] && c[0] <= rect[2] && c[1] >= rect[1] && c[1] <= rect[3] {
                    let p = to_screen(vp, screen, c);
                    top.add_colored_rect(
                        ERect::from_center_size(p, egui::vec2(2.5, 2.5)),
                        SELECTED,
                    );
                }
            }
            painter.add(top);
        }
        return;
    }
    // Outlines kept on the GPU between frames; Explore's faded selection
    // recolours every cell, so it is drawn here as before.
    if let Some(gpu) = gpu
        && cells.count() <= 1
    {
        gpu.paint(painter, dets, classes, vp, screen, fill, opacity, filter);
        let mut top = egui::Mesh::default();
        let line =
            |r: &[[f32; 2]]| -> Vec<Pos2> { r.iter().map(|p| to_screen(vp, screen, *p)).collect() };
        for i in dets.selected().into_iter().chain(cells.iter()) {
            let d = &dets.items()[i];
            if d.is_cell() {
                ring_quads(&mut top, &line(&d.cell), 2.0, SELECTED);
            }
            ring_quads(&mut top, &line(&d.nucleus), 2.0, SELECTED);
        }
        painter.add(top);
        return;
    }
    let mut idx = dets.in_rect(rect);
    if !filter.is_empty() {
        let sources = detection_sources(dets);
        idx.retain(|&i| filter.shows(dets, &sources, i));
    }
    let alpha = |c: [u8; 3], a: f32| {
        Color32::from_rgba_unmultiplied(c[0], c[1], c[2], (a * opacity * 255.0) as u8)
    };
    let selected = dets.selected();
    // Every outline goes into one mesh of thin quads: far cheaper than a
    // path per cell, which egui would tessellate with feathering.
    let mut lines = egui::Mesh::default();
    let mut fills = egui::Mesh::default();
    let mut top = egui::Mesh::default();
    for &i in &idx {
        let d = &dets.items()[i];
        let (c, filled) = cell_look(dets, classes, i);
        let is_sel = selected == Some(i) || cells.contains(i);
        let alpha = |c: [u8; 3], a: f32| alpha(c, if is_sel { a } else { a * fade });
        let line =
            |r: &[[f32; 2]]| -> Vec<Pos2> { r.iter().map(|p| to_screen(vp, screen, *p)).collect() };
        if fill {
            // Most outlines are star-shaped about the nucleus centroid, so
            // a fan from it fills them exactly.
            let ring = line(d.outline());
            let col = alpha(c, filled);
            let base = fills.vertices.len() as u32;
            fills.colored_vertex(to_screen(vp, screen, dets.centroid(i)), col);
            for p in &ring {
                fills.colored_vertex(*p, col);
            }
            let n = ring.len() as u32;
            if let Some(bent) = bent_fill(d.outline(), dets.centroid(i)) {
                for [a, b, c] in bent.iter().map(|t| t.map(|k| base + 1 + k as u32)) {
                    fills.add_triangle(a, b, c);
                }
            } else {
                for k in 0..n {
                    fills.add_triangle(base, base + 1 + k, base + 1 + (k + 1) % n);
                }
            }
        }
        let width = if is_sel { 2.0 } else { 1.0 };
        let target = if is_sel { &mut top } else { &mut lines };
        if d.is_cell() {
            let col = if is_sel { SELECTED } else { alpha(c, 0.9) };
            ring_quads(target, &line(&d.cell), width, col);
        }
        let ncol = if is_sel {
            SELECTED
        } else if d.is_cell() {
            alpha(c, 0.5)
        } else {
            alpha(c, 0.9)
        };
        ring_quads(target, &line(&d.nucleus), width, ncol);
    }
    painter.add(fills);
    painter.add(lines);
    painter.add(top);
}

/// A closed ring as quads `width` points wide, added to `mesh`.
fn ring_quads(mesh: &mut egui::Mesh, ring: &[Pos2], width: f32, col: Color32) {
    let n = ring.len();
    if n < 2 {
        return;
    }
    let h = width / 2.0;
    for k in 0..n {
        let (a, b) = (ring[k], ring[(k + 1) % n]);
        let d = b - a;
        let len = d.length();
        if len < 1e-3 {
            continue;
        }
        let nrm = egui::vec2(-d.y, d.x) / len * h;
        let base = mesh.vertices.len() as u32;
        // Run the quad a half width past each end so corners close.
        let ext = d / len * h;
        mesh.colored_vertex(a - ext + nrm, col);
        mesh.colored_vertex(a - ext - nrm, col);
        mesh.colored_vertex(b + ext - nrm, col);
        mesh.colored_vertex(b + ext + nrm, col);
        mesh.add_triangle(base, base + 1, base + 2);
        mesh.add_triangle(base, base + 2, base + 3);
    }
}

/// Smallest side of a density square, in points; squares are 1-2 times
/// this, as their side in slide pixels is a power of two.
const DENSITY_CELL: f32 = 6.0;
/// Density grids kept, one per square size, so zooming back and forth does
/// not count the cells again.
const DENSITY_GRIDS: usize = 4;
/// Up to this many squares over the cells' extent, they are counted into
/// an array (16 bytes a square) rather than a hash map.
const DENSE_SQUARES: usize = 1 << 21;

/// One square of a density grid: its row and column (in squares of the
/// grid's side), how many cells fall in it and their summed colour.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Square {
    row: i32,
    col: i32,
    n: u32,
    rgb: [u32; 3],
    /// How strongly it is filled, when the cells are coloured by a
    /// measurement; else that goes by how many cells there are.
    fill: Option<f32>,
}

/// What a density grid was counted from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct DensityKey {
    /// The detections (their address, generation and count).
    dets: usize,
    generation: u64,
    len: usize,
    /// The filter and the class colours, hashed.
    filter: u64,
    colours: u64,
    /// Side of a square, as a power of two of slide pixels.
    side_log2: i32,
}

/// Detections counted into squares of the slide: the non-empty squares,
/// row by row. Counted once per detections, filter, colours and square
/// size, so a frame only draws the squares in view. The squares belong to
/// the slide, not the screen, so they stay put while the view pans.
struct DensityGrid {
    key: DensityKey,
    side: f32,
    squares: Vec<Square>,
    /// Each row and the index of its first square.
    rows: Vec<(i32, usize)>,
    /// The fullest square's count.
    max: u32,
    /// The classes the cells have, to notice a colour change.
    classes: Vec<Option<String>>,
}

thread_local! {
    static DENSITY: std::cell::RefCell<Vec<Arc<DensityGrid>>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// A fast hash for square keys (FxHash's step).
#[derive(Default)]
struct FxHasher(u64);

impl std::hash::Hasher for FxHasher {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.write_u64(u64::from(b));
        }
    }
    fn write_u64(&mut self, n: u64) {
        self.0 = (self.0.rotate_left(5) ^ n).wrapping_mul(0x51_7c_c1_b7_27_22_0a_95);
    }
}

fn hash_of(v: &impl std::hash::Hash) -> u64 {
    use std::hash::Hasher;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    v.hash(&mut h);
    h.finish()
}

/// The colours the classes in `names` are drawn in, hashed.
fn colours_hash(dets: &Detections, classes: &[PathClass], names: &[Option<String>]) -> u64 {
    let cs: Vec<[u8; 3]> = names
        .iter()
        .map(|c| det_color(dets, classes, c.as_deref()))
        .collect();
    hash_of(&cs)
}

impl DensityGrid {
    /// Count the shown detections into squares `2^side_log2` slide pixels
    /// a side.
    fn build(
        dets: &Detections,
        classes: &[PathClass],
        filter: &DetectionFilter,
        mut key: DensityKey,
    ) -> Self {
        let side = (key.side_log2 as f32).exp2();
        let sources = if filter.is_empty() {
            Vec::new()
        } else {
            detection_sources(dets)
        };
        // Each shown cell's square and colour. Cells of one class tend to
        // come together, so the last class's colour is reused before the
        // class is looked up.
        let mut colours: std::collections::HashMap<Option<&str>, [u8; 3]> = Default::default();
        let mut last: Option<(Option<&str>, [u8; 3])> = None;
        let mut cells: Vec<(i32, i32, [u8; 3])> = Vec::with_capacity(dets.len());
        let (mut r0, mut r1, mut c0, mut c1) = (i32::MAX, i32::MIN, i32::MAX, i32::MIN);
        for (i, d) in dets.items().iter().enumerate() {
            if !filter.shows(dets, &sources, i) {
                continue;
            }
            let p = dets.centroid(i);
            let (row, col) = ((p[1] / side).floor() as i32, (p[0] / side).floor() as i32);
            let class = d.class.as_deref();
            let c = match last {
                Some((l, c)) if l == class => c,
                _ => {
                    let c = *colours
                        .entry(class)
                        .or_insert_with(|| det_color(dets, classes, class));
                    last = Some((class, c));
                    c
                }
            };
            (r0, r1, c0, c1) = (r0.min(row), r1.max(row), c0.min(col), c1.max(col));
            cells.push((row, col, c));
        }
        let measured = Self::means(dets, filter, &sources, side);
        let mut squares: Vec<Square> = Vec::new();
        let span = |a: i32, b: i32| (i64::from(b) - i64::from(a) + 1).max(0) as usize;
        let (h, w) = (span(r0, r1), span(c0, c1));
        if h.saturating_mul(w) <= DENSE_SQUARES {
            // Few enough squares over the cells' extent: count into an
            // array, already in row order.
            let mut n = vec![0u32; h * w];
            let mut rgb = vec![[0u32; 3]; h * w];
            for &(row, col, c) in &cells {
                let at = (row - r0) as usize * w + (col - c0) as usize;
                n[at] += 1;
                for k in 0..3 {
                    rgb[at][k] += u32::from(c[k]);
                }
            }
            for (at, &count) in n.iter().enumerate() {
                if count > 0 {
                    squares.push(Square {
                        row: r0 + (at / w) as i32,
                        col: c0 + (at % w) as i32,
                        n: count,
                        rgb: rgb[at],
                        fill: None,
                    });
                }
            }
        } else {
            let mut at: std::collections::HashMap<
                u64,
                usize,
                std::hash::BuildHasherDefault<FxHasher>,
            > = Default::default();
            for &(row, col, c) in &cells {
                let k = (u64::from(row as u32) << 32) | u64::from(col as u32);
                let j = *at.entry(k).or_insert_with(|| {
                    squares.push(Square {
                        row,
                        col,
                        n: 0,
                        rgb: [0; 3],
                        fill: None,
                    });
                    squares.len() - 1
                });
                let q = &mut squares[j];
                q.n += 1;
                for k in 0..3 {
                    q.rgb[k] += u32::from(c[k]);
                }
            }
            squares.sort_unstable_by_key(|q| (q.row, q.col));
        }
        // A square of cells coloured by a measurement has the colour of
        // their mean, not the mean of their colours.
        if let Some(mean) = measured {
            for q in &mut squares {
                let (c, fill) = measured_look(mean.get(&(q.row, q.col)).copied());
                q.rgb = c.map(|c| u32::from(c) * q.n);
                q.fill = Some(fill);
            }
        }
        let mut rows: Vec<(i32, usize)> = Vec::new();
        for (i, q) in squares.iter().enumerate() {
            if rows.last().is_none_or(|r| r.0 != q.row) {
                rows.push((q.row, i));
            }
        }
        let mut names: Vec<Option<String>> = colours.keys().map(|c| c.map(str::to_owned)).collect();
        names.sort();
        key.colours = colours_hash(dets, classes, &names);
        Self {
            key,
            side,
            max: squares.iter().map(|q| q.n).max().unwrap_or(0),
            squares,
            rows,
            classes: names,
        }
    }

    /// Where the mean of each square's cells is on the scale, when they are
    /// coloured by a measurement. Cells without a value don't count.
    fn means(
        dets: &Detections,
        filter: &DetectionFilter,
        sources: &[String],
        side: f32,
    ) -> Option<std::collections::HashMap<(i32, i32), f32>> {
        let (by, column) = dets.colored_by()?;
        let mut sums: std::collections::HashMap<(i32, i32), (f32, u32)> = Default::default();
        for i in 0..dets.len() {
            let Some(t) = by.place(dets.value(i, column)) else {
                continue;
            };
            if filter.shows(dets, sources, i) {
                let p = dets.centroid(i);
                let at = ((p[1] / side).floor() as i32, (p[0] / side).floor() as i32);
                let s = sums.entry(at).or_default();
                *s = (s.0 + t, s.1 + 1);
            }
        }
        let mean = |(at, (t, n)): (_, (f32, u32))| (at, t / n as f32);
        Some(sums.into_iter().map(mean).collect())
    }

    /// The squares that touch the slide rectangle `[x0, y0, x1, y1]`.
    fn visible(&self, r: [f32; 4]) -> impl Iterator<Item = &Square> {
        let cell = |v: f32| (v / self.side).floor() as i32;
        let (r0, r1, c0, c1) = (cell(r[1]), cell(r[3]), cell(r[0]), cell(r[2]));
        let first = self.rows.partition_point(|&(row, _)| row < r0);
        self.rows[first..]
            .iter()
            .enumerate()
            .take_while(move |(_, (row, _))| *row <= r1)
            .flat_map(move |(k, &(_, start))| {
                let end = self
                    .rows
                    .get(first + k + 1)
                    .map_or(self.squares.len(), |r| r.1);
                let row = &self.squares[start..end];
                let from = row.partition_point(|q| q.col < c0);
                row[from..].iter().take_while(move |q| q.col <= c1)
            })
    }
}

/// The density grid for these detections, filter and square size: the
/// one kept from an earlier frame, or a new one.
fn density_grid(
    dets: &Detections,
    classes: &[PathClass],
    filter: &DetectionFilter,
    side_log2: i32,
) -> Arc<DensityGrid> {
    let mut key = DensityKey {
        dets: std::ptr::from_ref(dets) as usize,
        generation: dets.generation(),
        len: dets.len(),
        filter: hash_of(&(&filter.hidden_sources, &filter.hidden_classes)),
        colours: 0,
        side_log2,
    };
    DENSITY.with_borrow_mut(|kept| {
        // The class colours, checked once a frame over the few classes.
        let same = |g: &DensityGrid, k: &DensityKey| {
            g.key.dets == k.dets && g.key.generation == k.generation && g.key.len == k.len
        };
        if let Some(g) = kept.iter().find(|g| same(g, &key)) {
            key.colours = colours_hash(dets, classes, &g.classes);
            // Other detections, or new colours: count again.
            kept.retain(|g| same(g, &key) && g.key.colours == key.colours);
        } else {
            kept.clear();
        }
        if let Some(i) = kept
            .iter()
            .position(|g| g.key.side_log2 == side_log2 && g.key.filter == key.filter)
        {
            let g = kept.remove(i);
            kept.push(g.clone());
            return g;
        }
        let g = Arc::new(DensityGrid::build(dets, classes, filter, key));
        if kept.len() >= DENSITY_GRIDS {
            kept.remove(0);
        }
        kept.push(g.clone());
        g
    })
}

/// Too many detections to outline: shade squares of the slide by how many
/// cells they hold, in the mean colour of those cells.
#[allow(clippy::too_many_arguments)]
fn paint_density(
    painter: &egui::Painter,
    dets: &Detections,
    classes: &[PathClass],
    vp: &Viewport,
    screen: Rect,
    filter: &DetectionFilter,
    fade: f32,
    opacity: f32,
) {
    // Squares 1-2 times DENSITY_CELL points a side, a power of two of
    // slide pixels, so a grid serves a range of zooms.
    let side_log2 = (f64::from(DENSITY_CELL) / vp.zoom).log2().ceil() as i32;
    let grid = density_grid(dets, classes, filter, side_log2);
    if grid.max == 0 {
        return;
    }
    let vis = vp.visible_slide_rect(screen);
    let rect = [
        vis.min.x as f32,
        vis.min.y as f32,
        vis.max.x as f32,
        vis.max.y as f32,
    ];
    let max = grid.max as f32;
    let side = grid.side;
    let mut mesh = egui::Mesh::default();
    for q in grid.visible(rect) {
        let c = q.rgb.map(|v| (v / q.n) as u8);
        // Square root, so sparse areas still show against dense ones.
        let by_count = || 0.1 + 0.45 * (q.n as f32 / max).sqrt();
        let a = q.fill.unwrap_or_else(by_count) * fade * opacity;
        let (x, y) = (q.col as f32 * side, q.row as f32 * side);
        let r = ERect::from_min_max(
            to_screen(vp, screen, [x, y]),
            to_screen(vp, screen, [x + side, y + side]),
        );
        mesh.add_colored_rect(
            r,
            Color32::from_rgba_unmultiplied(c[0], c[1], c[2], (a * 255.0) as u8),
        );
    }
    painter.add(mesh);
}

// ---- measurement table ----

/// Width of a measurement column in the table, in points.
const COL_W: f32 = 96.0;

/// What the table shows.
#[derive(Debug, Clone, Default)]
pub struct TableUi {
    /// Show column statistics instead of rows.
    pub summary: bool,
    /// Narrows the columns by name.
    pub filter: String,
    /// Show only the selected cells (Explore).
    pub selected_only: bool,
}

/// The measurement table, at the bottom of the window. Returns commands to
/// run.
pub fn panel(ui: &mut egui::Ui, dets: &Detections, state: &mut TableUi) -> Vec<Edit> {
    let mut edits = Vec::new();
    ui.horizontal(|ui| {
        ui.strong(format!("{} detections", dets.len()));
        let counts = dets.class_counts();
        if counts.len() > 1 || counts.keys().any(|k| !k.is_empty()) {
            let parts: Vec<String> = counts
                .iter()
                .map(|(k, n)| format!("{}: {n}", if k.is_empty() { "Unclassified" } else { k }))
                .collect();
            ui.label(parts.join(", "));
        }
        ui.separator();
        ui.toggle_value(&mut state.summary, "Summary");
        let n_sel = dets.cell_selection().count();
        ui.add_enabled_ui(n_sel > 0 || state.selected_only, |ui| {
            ui.toggle_value(&mut state.selected_only, format!("Selected ({n_sel})"))
                .on_hover_text("Show only the selected cells");
        });
        ui.add(
            egui::TextEdit::singleline(&mut state.filter)
                .hint_text("Filter columns")
                .desired_width(140.0),
        )
        .accessible_name("Filter columns");
        ui.separator();
        if ui.button("Export CSV…").clicked() {
            edits.push(("detections.export-csv", json!({})));
        }
        if ui.button("Export GeoJSON…").clicked() {
            edits.push(("detections.export-geojson", json!({})));
        }
        let clear = ui.add_enabled(!dets.is_empty(), egui::Button::new("Clear cells"));
        if clear
            .on_hover_text("Remove every cell from this slide. Undo brings them back.")
            .clicked()
        {
            edits.push(("detections.clear", json!({})));
        }
    });
    ui.separator();
    if dets.is_empty() {
        ui.weak("No detections yet. Select an area annotation and choose Analyze > Detect cells.");
        return edits;
    }
    let f = state.filter.to_lowercase().replace("^2", "²");
    let cols: Vec<usize> = (0..dets.columns().len())
        .filter(|&c| f.is_empty() || shown_name(&dets.columns()[c]).to_lowercase().contains(&f))
        .collect();
    let row_h = ui.text_style_height(&egui::TextStyle::Body) + 4.0;
    // Each column is as wide as its heading (within limits) and keeps one
    // number of decimals all the way down, right-aligned, so values line up.
    let widths: Vec<f32> = cols
        .iter()
        .map(|&c| header_width(ui, &shown_name(&dets.columns()[c])))
        .collect();
    let decimals: Vec<usize> = cols.iter().map(|&c| column_decimals(dets, c)).collect();
    egui::ScrollArea::horizontal().show(ui, |ui| {
        if state.summary {
            let stats = dets.summary();
            ui.horizontal(|ui| {
                cell(ui, "Measurement", 240.0, true, false);
                for h in ["Count", "Mean", "Std", "Min", "Max"] {
                    cell(ui, h, COL_W, true, true);
                }
            });
            egui::ScrollArea::vertical().id_salt("summary").show_rows(
                ui,
                row_h,
                cols.len(),
                |ui, range| {
                    for (k, &c) in cols.iter().enumerate().skip(range.start).take(range.len()) {
                        let s = &stats[c];
                        let dp = decimals[k];
                        ui.horizontal(|ui| {
                            let name = shown_name(&s.name);
                            cell(ui, &name, 240.0, false, false).on_hover_text(&*name);
                            cell(ui, &s.count.to_string(), COL_W, false, true);
                            // The mean and spread of a whole-number column
                            // still need a decimal.
                            for (v, d) in [
                                (s.mean, dp.max(1)),
                                (s.std, dp.max(1)),
                                (s.min, dp),
                                (s.max, dp),
                            ] {
                                cell(ui, &fmt(v, d), COL_W, false, true);
                            }
                        });
                    }
                },
            );
            return;
        }
        ui.horizontal(|ui| {
            cell(ui, "#", 56.0, true, true);
            cell(ui, "Class", COL_W, true, false);
            for (k, &c) in cols.iter().enumerate() {
                let name = shown_name(&dets.columns()[c]);
                cell(ui, &name, widths[k], true, true).on_hover_text(&*name);
            }
        });
        let selected = dets.selected();
        let cells = dets.cell_selection();
        // Rows to show: every detection, or only the selected cells.
        let only: Option<Vec<usize>> = state.selected_only.then(|| cells.iter().collect());
        let n_rows = only.as_ref().map_or(dets.len(), Vec::len);
        egui::ScrollArea::vertical()
            .id_salt("rows")
            .show_rows(ui, row_h, n_rows, |ui, range| {
                for r in range {
                    let i = only.as_ref().map_or(r, |o| o[r]);
                    ui.horizontal(|ui| {
                        let sel = selected == Some(i) || cells.contains(i);
                        // Numbered from 1, as people count rows.
                        let num = egui::Button::selectable(sel, (i + 1).to_string());
                        if ui.add_sized([56.0, row_h - 2.0], num).clicked() {
                            let shift = ui.input(|inp| inp.modifiers.shift);
                            edits.push((
                                "detections.select",
                                json!({ "index": i, "center": !shift }),
                            ));
                            edits.push((
                                "selection.set",
                                json!({"indices": [i], "op": if shift { "add" } else { "set" }}),
                            ));
                        }
                        cell(
                            ui,
                            dets.items()[i].class.as_deref().unwrap_or(""),
                            COL_W,
                            false,
                            false,
                        );
                        for (k, &c) in cols.iter().enumerate() {
                            let v = f64::from(dets.value(i, c));
                            cell(ui, &fmt(v, decimals[k]), widths[k], false, true);
                        }
                    });
                }
            });
    });
    edits
}

/// A measurement's name as people write it: µm² for the µm^2 of the column.
pub fn shown_name(column: &str) -> std::borrow::Cow<'_, str> {
    if column.contains("^2") {
        column.replace("^2", "²").into()
    } else {
        column.into()
    }
}

/// A column wide enough for its heading, from [`COL_W`] to twice that;
/// longer headings are cut short and shown whole on hover.
fn header_width(ui: &egui::Ui, name: &str) -> f32 {
    let font = egui::TextStyle::Body.resolve(ui.style());
    let w = ui.fonts_mut(|f| {
        f.layout_no_wrap(name.to_owned(), font, egui::Color32::WHITE)
            .size()
            .x
    });
    (w + 16.0).clamp(COL_W, 2.0 * COL_W)
}

fn cell(ui: &mut egui::Ui, text: &str, w: f32, strong: bool, right: bool) -> egui::Response {
    let t = if strong {
        egui::RichText::new(text).strong()
    } else {
        egui::RichText::new(text)
    };
    let layout = if right {
        egui::Layout::right_to_left(egui::Align::Center)
    } else {
        egui::Layout::left_to_right(egui::Align::Center)
    };
    ui.allocate_ui_with_layout(
        egui::vec2(w, ui.text_style_height(&egui::TextStyle::Body)),
        layout,
        |ui| {
            ui.set_min_width(w);
            // Padding on the right so numbers do not run into the next
            // column's text.
            if right {
                ui.add_space(8.0);
            }
            ui.add(egui::Label::new(t).truncate())
        },
    )
    .inner
}

/// Decimals for a column, from its values: none for whole numbers, then
/// fewer the larger the values, so a column reads at one precision.
fn column_decimals(dets: &Detections, c: usize) -> usize {
    let n = dets.len().min(500);
    let mut whole = true;
    let mut big = 0.0f64;
    for i in 0..n {
        let v = f64::from(dets.value(i, c));
        if !v.is_finite() {
            continue;
        }
        whole &= v.fract() == 0.0;
        big = big.max(v.abs());
    }
    if whole {
        0
    } else if big >= 100.0 {
        1
    } else if big >= 1.0 {
        2
    } else {
        3
    }
}

fn fmt(v: f64, decimals: usize) -> String {
    if v.is_finite() {
        format!("{v:.decimals$}")
    } else {
        String::new()
    }
}

// ---- the detection dialog ----

/// The cell detection dialog's choices.
#[derive(Debug, Clone)]
pub struct DetectDraft {
    pub detector: String,
    pub channel: usize,
    pub pixel_size_um: f64,
    pub prob_threshold: f64,
    pub cell_expansion_um: f64,
    /// Cellpose: nuclear channel, if any (`channel` is the cytoplasm).
    pub nuclear_channel: Option<usize>,
    pub diameter_um: f64,
    pub cellprob_threshold: f64,
    pub flow_threshold: f64,
    pub whole_slide: bool,
    /// What a brightfield slide is stained with, once known or chosen.
    pub stain: Option<Stain>,
    /// Run on the server the slide is on, not this computer.
    pub on_server: bool,
    /// Or on this cluster.
    pub cluster: Option<String>,
    /// On a cluster: every selected slide, not only the open one.
    pub selected: bool,
}

/// A cluster by name, with its detectors once it was tested.
pub type ClusterChoice = (String, Option<Vec<Arc<dyn Detector>>>);

/// Whether a detector takes Cellpose's settings (a cell diameter) rather
/// than StarDist's.
fn is_cellpose(d: &dyn Detector) -> bool {
    d.params()["properties"]["diameter_um"].is_object()
}

impl DetectDraft {
    pub fn new(detectors: &[Arc<dyn Detector>], multi: bool, channels: &[String]) -> Self {
        let d = pick_detector(detectors, multi).or_else(|| detectors.first().cloned());
        let mut draft = Self {
            detector: d.as_ref().map(|d| d.id().to_owned()).unwrap_or_default(),
            channel: markers::nuclear_channel(channels),
            pixel_size_um: 0.5,
            prob_threshold: 0.5,
            cell_expansion_um: 5.0,
            nuclear_channel: None,
            diameter_um: 12.0,
            cellprob_threshold: 0.0,
            flow_threshold: 0.4,
            whole_slide: false,
            stain: None,
            on_server: false,
            cluster: None,
            selected: false,
        };
        if let Some(d) = d {
            draft.defaults_from(d.as_ref(), channels);
        }
        draft
    }

    fn defaults_from(&mut self, d: &dyn Detector, channels: &[String]) {
        let p = d.params();
        // "... (default 0.5)" or "...; default 12 µm".
        let num = |k: &str| {
            p["properties"][k]["description"]
                .as_str()
                .and_then(|s| s.split("default ").nth(1))
                .and_then(|s| {
                    let n: String = s
                        .chars()
                        .take_while(|c| c.is_ascii_digit() || *c == '.' || *c == '-')
                        .collect();
                    n.parse::<f64>().ok()
                })
        };
        if is_cellpose(d) {
            for (k, v) in [
                ("diameter_um", &mut self.diameter_um),
                ("cellprob_threshold", &mut self.cellprob_threshold),
                ("flow_threshold", &mut self.flow_threshold),
            ] {
                if let Some(x) = num(k) {
                    *v = x;
                }
            }
            // Cytoplasm: the first channel that is not nuclear.
            let nuc = markers::nuclear_channel(channels);
            let named = channels.get(nuc).is_some_and(|n| {
                let n = n.to_ascii_lowercase();
                n.contains("dapi") || n.contains("hoechst") || n.contains("nuclear")
            });
            self.nuclear_channel = named.then_some(nuc);
            self.channel = (0..channels.len())
                .find(|&i| Some(i) != self.nuclear_channel)
                .unwrap_or(0);
            return;
        }
        self.channel = markers::nuclear_channel(channels);
        if let Some(v) = num("pixel_size_um") {
            self.pixel_size_um = v;
        }
        if let Some(v) = num("prob_threshold") {
            self.prob_threshold = v;
        }
    }
}

/// The cell detection window. Returns the draft to keep (None when closed)
/// and a command to run. `clusters`: those set up, and how many slides are
/// selected, which one can take together.
pub fn dialog(
    ctx: &egui::Context,
    mut d: DetectDraft,
    local: &[Arc<dyn Detector>],
    server: Option<(&str, &[Arc<dyn Detector>])>,
    (clusters, selected): (&[ClusterChoice], usize),
    (channels, brightfield): (&[String], bool),
    region: Result<String, String>,
) -> (Option<DetectDraft>, Option<Edit>) {
    let mut open = !crate::dialog::escape(ctx);
    let mut run = None;
    let mut cancel = false;
    crate::dialog::window("Detect cells", ctx)
        .open(&mut open)
        .resizable(false)
        .default_width(380.0)
        .show(ctx, |ui| {
            if let Some((name, _)) = server {
                let before = d.on_server;
                run_on_row(ui, &mut d.on_server, Some(name));
                if before != d.on_server {
                    let list = if d.on_server {
                        server.map_or(&[][..], |s| s.1)
                    } else {
                        local
                    };
                    let multi = channels.len() > 1;
                    if let Some(x) = pick_detector(list, multi).or_else(|| list.first().cloned()) {
                        d.detector = x.id().to_owned();
                        d.defaults_from(x.as_ref(), channels);
                    }
                }
                ui.separator();
            }
            if !clusters.is_empty() {
                let before = d.cluster.clone();
                ui.horizontal(|ui| {
                    let label = ui.label("Run on");
                    egui::ComboBox::from_id_salt("run-on-cluster")
                        .selected_text(d.cluster.as_deref().unwrap_or("This computer"))
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut d.cluster, None, "This computer");
                            for (name, _) in clusters {
                                ui.selectable_value(&mut d.cluster, Some(name.clone()), name)
                                    .on_hover_text("A Slurm job there; the cells come back here");
                            }
                        })
                        .response
                        .labelled_by(label.id);
                });
                if before != d.cluster {
                    let there = clusters.iter().find(|c| Some(&c.0) == d.cluster.as_ref());
                    let list = match there {
                        Some((_, l)) => l.as_deref().unwrap_or_default(),
                        None => local,
                    };
                    if let Some(x) =
                        pick_detector(list, channels.len() > 1).or_else(|| list.first().cloned())
                    {
                        d.detector = x.id().to_owned();
                        d.defaults_from(x.as_ref(), channels);
                    }
                }
                ui.separator();
            }
            let there = clusters.iter().find(|c| Some(&c.0) == d.cluster.as_ref());
            if let Some((name, None)) = there {
                ui.label(format!(
                    "Test the connection to {name} first, to see its models."
                ));
                if ui.button("Clusters…").clicked() {
                    run = Some(("cluster.dialog", json!({})));
                }
                return;
            }
            let detectors = match (server, there) {
                (_, Some((_, Some(list)))) => &list[..],
                (Some((_, list)), _) if d.on_server => list,
                _ => local,
            };
            if detectors.is_empty() && d.on_server {
                ui.label("The server has no detection models yet.");
                ui.weak(
                    "An administrator can download them (patina-server models download, or \
                     the download_models tool).",
                );
                return;
            }
            if detectors.is_empty() {
                ui.label("No detection models are installed.");
                if ui.button("Download models…").clicked() {
                    run = Some(("analysis.download-models-dialog", json!({})));
                }
                ui.weak("Or put a model card (.json) and its weights in one of:");
                for f in model_folders() {
                    ui.monospace(f);
                }
                return;
            }
            // The stains are only separated to measure the cells.
            let asks_stain = |d: &DetectDraft| {
                let x = detectors.iter().find(|x| x.id() == d.detector);
                brightfield && x.is_some_and(|x| x.params()["properties"]["stain"].is_object())
            };
            egui::Grid::new("detect-grid")
                .num_columns(2)
                .show(ui, |ui| {
                    let label = ui.label("Model");
                    let current = detectors.iter().find(|x| x.id() == d.detector);
                    egui::ComboBox::from_id_salt("detector")
                        .selected_text(current.map_or("Choose…", |x| x.label()))
                        .width(260.0)
                        .show_ui(ui, |ui| {
                            for x in detectors {
                                let ok = x.available();
                                let r = ui.add_enabled(
                                    ok.is_ok(),
                                    egui::Button::selectable(d.detector == x.id(), x.label()),
                                );
                                let r = match &ok {
                                    Ok(()) => r.on_hover_text(x.description()),
                                    Err(e) => r.on_disabled_hover_text(e),
                                };
                                if r.clicked() {
                                    d.detector = x.id().to_owned();
                                    d.defaults_from(x.as_ref(), channels);
                                }
                            }
                        })
                        .response
                        .labelled_by(label.id);
                    ui.end_row();
                    if current.is_some_and(|x| is_cellpose(x.as_ref())) {
                        cellpose_rows(ui, &mut d, channels);
                    } else {
                        stardist_rows(ui, &mut d, current, channels);
                    }
                    if asks_stain(&d) {
                        stain_combo(ui, &mut d.stain);
                        ui.end_row();
                    }
                });
            ui.separator();
            let many = there.is_some() && selected > 1;
            if many {
                ui.checkbox(
                    &mut d.selected,
                    format!("The {selected} selected slides, each as a whole"),
                );
            }
            let many = many && d.selected;
            if !many {
                ui.checkbox(&mut d.whole_slide, "Whole slide");
            }
            let ok = match (&region, d.whole_slide) {
                _ if many => true,
                (_, true) => {
                    ui.weak("Runs over every tile of the slide; this can take a while.");
                    true
                }
                (Ok(name), false) => {
                    ui.label(format!("Region: {name}"));
                    true
                }
                (Err(e), false) => {
                    ui.colored_label(crate::theme::tokens::WARNING, e);
                    false
                }
            };
            let ok = ok && (many || d.stain.is_some() || !asks_stain(&d));
            ui.add_space(4.0);
            let mut go = false;
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                go = ui
                    .add_enabled(
                        ok && !d.detector.is_empty(),
                        crate::theme::primary_button("Detect cells"),
                    )
                    .clicked();
                if ui.button("Cancel").clicked() {
                    cancel = true;
                }
            });
            if go {
                let chosen = detectors.iter().find(|x| x.id() == d.detector);
                let mut params = if chosen.is_some_and(|x| is_cellpose(x.as_ref())) {
                    let mut p = json!({
                        "diameter_um": d.diameter_um,
                        "cellprob_threshold": d.cellprob_threshold,
                        "flow_threshold": d.flow_threshold,
                    });
                    if !channels.is_empty() {
                        p["nuclear_channel"] =
                            d.nuclear_channel.map_or(json!("none"), |c| json!(c));
                    }
                    p
                } else {
                    json!({
                        "pixel_size_um": d.pixel_size_um,
                        "prob_threshold": d.prob_threshold,
                        "cell_expansion_um": d.cell_expansion_um,
                    })
                };
                let wants_channel =
                    chosen.is_some_and(|x| x.params()["properties"]["channel"].is_object());
                if wants_channel && !channels.is_empty() {
                    params["channel"] = json!(d.channel);
                }
                // Each of many slides goes by its own Stain value.
                if let Some(s) = d.stain.filter(|_| asks_stain(&d) && !many) {
                    params["stain"] = json!(s.id());
                }
                let mut args = json!({ "detector": d.detector, "params": params });
                if d.whole_slide {
                    args["whole_slide"] = json!(true);
                }
                if server.is_some() {
                    args["on"] = json!(if d.on_server { "server" } else { "local" });
                }
                if let Some((name, _)) = there {
                    args["cluster"] = json!(name);
                    args["step"] = json!("detect");
                    if many {
                        // The selection itself: `cluster.run` reads the open
                        // slide otherwise.
                        args["selected"] = json!(true);
                    }
                    run = Some(("cluster.run", args));
                    return;
                }
                run = Some(("analysis.detect", args));
            }
        });
    if run.is_some() || !open || cancel {
        (None, run)
    } else {
        (Some(d), None)
    }
}

/// The stain of a brightfield slide, which decides the colours to separate
/// when its cells are measured.
pub fn stain_combo(ui: &mut egui::Ui, value: &mut Option<Stain>) {
    let label = ui.label("Stain");
    egui::ComboBox::from_id_salt("stain")
        .selected_text(value.map_or("Choose…", Stain::label))
        .show_ui(ui, |ui| {
            for s in Stain::ALL {
                ui.selectable_value(value, Some(s), s.label());
            }
        })
        .response
        .labelled_by(label.id)
        .on_hover_text(
            "Which colours to measure in each cell. A Stain value on the slide fills this in",
        );
}

fn channel_combo(ui: &mut egui::Ui, id: &str, label: &str, value: &mut usize, channels: &[String]) {
    let label = ui.label(label);
    egui::ComboBox::from_id_salt(id)
        .selected_text(channels.get(*value).cloned().unwrap_or_default())
        .show_ui(ui, |ui| {
            for (i, n) in channels.iter().enumerate() {
                ui.selectable_value(value, i, n);
            }
        })
        .response
        .labelled_by(label.id);
    ui.end_row();
}

/// StarDist's settings: nuclear channel, resolution, threshold, cells.
fn stardist_rows(
    ui: &mut egui::Ui,
    d: &mut DetectDraft,
    current: Option<&Arc<dyn Detector>>,
    channels: &[String],
) {
    let wants_channel = current.is_some_and(|x| x.params()["properties"]["channel"].is_object());
    if wants_channel && !channels.is_empty() {
        channel_combo(ui, "channel", "Nuclear channel", &mut d.channel, channels);
    }
    let l = ui.label("Pixel size (µm)");
    ui.add(
        egui::DragValue::new(&mut d.pixel_size_um)
            .range(0.1..=10.0)
            .speed(0.01),
    )
    .labelled_by(l.id);
    ui.end_row();
    // Only for a detector that has one: finding by threshold does not.
    if current.is_some_and(|x| x.params()["properties"]["prob_threshold"].is_object()) {
        let l = ui.label("Probability threshold");
        ui.add(egui::Slider::new(&mut d.prob_threshold, 0.05..=0.95))
            .labelled_by(l.id);
        ui.end_row();
    }
    let l = ui.label("Cell expansion (µm)");
    ui.add(
        egui::DragValue::new(&mut d.cell_expansion_um)
            .range(0.0..=50.0)
            .speed(0.1),
    )
    .on_hover_text("Grow cells this far around each nucleus; 0 for nuclei only")
    .labelled_by(l.id);
    ui.end_row();
}

/// Cellpose's settings: channels (fluorescence), cell size, thresholds.
fn cellpose_rows(ui: &mut egui::Ui, d: &mut DetectDraft, channels: &[String]) {
    if !channels.is_empty() {
        channel_combo(ui, "channel", "Cytoplasm channel", &mut d.channel, channels);
        let label = ui.label("Nuclear channel");
        egui::ComboBox::from_id_salt("nuclear-channel")
            .selected_text(
                d.nuclear_channel
                    .and_then(|c| channels.get(c).cloned())
                    .unwrap_or_else(|| "None".into()),
            )
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut d.nuclear_channel, None, "None");
                for (i, n) in channels.iter().enumerate() {
                    ui.selectable_value(&mut d.nuclear_channel, Some(i), n);
                }
            })
            .response
            .labelled_by(label.id);
        ui.end_row();
    }
    let l = ui.label("Cell diameter (µm)");
    ui.add(
        egui::DragValue::new(&mut d.diameter_um)
            .range(2.0..=200.0)
            .speed(0.1),
    )
    .on_hover_text("Typical cell diameter; the slide is read so cells are about 30 pixels across")
    .labelled_by(l.id);
    ui.end_row();
    let l = ui.label("Cell probability threshold");
    ui.add(egui::Slider::new(&mut d.cellprob_threshold, -6.0..=6.0))
        .on_hover_text("Lower finds more and larger cells")
        .labelled_by(l.id);
    ui.end_row();
    let l = ui.label("Flow threshold");
    ui.add(egui::Slider::new(&mut d.flow_threshold, 0.0..=3.0))
        .on_hover_text("Largest flow error a cell may have; higher keeps more cells, 0 keeps all")
        .labelled_by(l.id);
    ui.end_row();
}

/// Whether this build runs analysis itself (the browser build does not).
pub const LOCAL: bool = !cfg!(target_arch = "wasm32");

/// "Run on: This computer / <server>" for the analysis dialogs, when the
/// slide is on a server. In the browser only the server can run it.
pub fn run_on_row(ui: &mut egui::Ui, on_server: &mut bool, server: Option<&str>) {
    let Some(name) = server else {
        *on_server = false;
        return;
    };
    if !LOCAL {
        *on_server = true;
        ui.weak(format!("Runs on {name}; results are saved with the slide."));
        return;
    }
    ui.horizontal(|ui| {
        let label = ui.label("Run on");
        egui::ComboBox::from_id_salt("run-on")
            .selected_text(if *on_server { name } else { "This computer" })
            .show_ui(ui, |ui| {
                ui.selectable_value(on_server, false, "This computer");
                ui.selectable_value(on_server, true, name)
                    .on_hover_text("The server reads the slide and stores the results with it");
            })
            .response
            .labelled_by(label.id);
    });
}

/// The selected area annotation's name, for the dialog.
pub fn region_name(v: &dyn Viewer) -> Result<String, String> {
    let anns = v.annotations().ok_or("no slide open")?;
    let a = anns
        .selected()
        .filter(|a| a.shape.is_area())
        .last()
        .ok_or("Select an area annotation first, or tick Whole slide.")?;
    let what = match &a.shape {
        Shape::Rectangle { .. } => "rectangle",
        Shape::Ellipse { .. } => "ellipse",
        _ => "area",
    };
    Ok(a.name.clone().unwrap_or_else(|| format!("selected {what}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cells(points: &[([f32; 2], Option<&str>)]) -> Detections {
        let mut d = Detections::new();
        d.append(
            &[],
            points
                .iter()
                .map(|(p, class)| {
                    let [x, y] = *p;
                    (
                        patina_api::Detection {
                            nucleus: vec![
                                [x - 2.0, y - 2.0],
                                [x + 2.0, y - 2.0],
                                [x + 2.0, y + 2.0],
                                [x - 2.0, y + 2.0],
                            ],
                            class: class.map(str::to_owned),
                            ..Default::default()
                        },
                        Vec::new(),
                    )
                })
                .collect(),
        );
        d
    }

    /// The density map counts cells into squares of the slide once, and a
    /// frame finds the squares in view: the same counts a frame-by-frame
    /// count would give, at any view.
    #[test]
    fn a_bent_outline_is_filled_once_and_only_inside() {
        let square = [[0., 0.], [4., 0.], [4., 4.], [0., 4.]];
        assert_eq!(bent_fill(&square, [2., 2.]), None);
        // An L, with the middle outside the reach of its far corner.
        let l: [[f32; 2]; 6] = [[0., 0.], [9., 0.], [9., 1.], [1., 1.], [1., 9.], [0., 9.]];
        let area = |t: &[usize; 3]| {
            let [a, b, c] = t.map(|k| l[k]);
            ((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])).abs() / 2.0
        };
        let all: f32 = bent_fill(&l, [3., 3.]).unwrap().iter().map(area).sum();
        assert!((all - 17.0).abs() < 1e-4, "{all}");
    }

    #[test]
    fn density_squares_belong_to_the_slide() {
        let mut pts = Vec::new();
        for i in 0..400 {
            let f = i as f32;
            pts.push((
                [(f * 37.0) % 3000.0, (f * 91.0) % 2000.0],
                if i % 3 == 0 { Some("Tumor") } else { None },
            ));
        }
        let dets = cells(&pts);
        let classes = vec![PathClass::new("Tumor", [200, 0, 0])];
        let filter = DetectionFilter::default();
        let g = density_grid(&dets, &classes, &filter, 7);
        assert_eq!(g.side, 128.0);
        assert_eq!(g.squares.iter().map(|q| q.n).sum::<u32>(), 400);
        // Every view: the squares listed are exactly those that hold cells
        // in it, with the right counts.
        for r in [
            [0.0f32, 0.0, 3000.0, 2000.0],
            [300.0, 200.0, 900.0, 700.0],
            [1000.5, 1000.5, 1001.5, 1001.5],
            [-100.0, -100.0, 50.0, 50.0],
        ] {
            let mut want = std::collections::BTreeMap::new();
            for (p, _) in &pts {
                let (row, col) = ((p[1] / 128.0).floor() as i32, (p[0] / 128.0).floor() as i32);
                let (r0, r1) = ((r[1] / 128.0).floor() as i32, (r[3] / 128.0).floor() as i32);
                let (c0, c1) = ((r[0] / 128.0).floor() as i32, (r[2] / 128.0).floor() as i32);
                if (r0..=r1).contains(&row) && (c0..=c1).contains(&col) {
                    *want.entry((row, col)).or_insert(0u32) += 1;
                }
            }
            let got: std::collections::BTreeMap<_, _> =
                g.visible(r).map(|q| ((q.row, q.col), q.n)).collect();
            assert_eq!(got, want, "{r:?}");
        }
        // The same grid comes back while nothing changes...
        assert!(Arc::ptr_eq(&g, &density_grid(&dets, &classes, &filter, 7)));
        // ...and a new one for a new class colour or a hidden class.
        let red = vec![PathClass::new("Tumor", [0, 200, 0])];
        let g2 = density_grid(&dets, &red, &filter, 7);
        assert!(!Arc::ptr_eq(&g, &g2));
        let hide = DetectionFilter {
            hidden_classes: ["Tumor".to_owned()].into(),
            ..Default::default()
        };
        let g3 = density_grid(&dets, &red, &hide, 7);
        assert_eq!(g3.squares.iter().map(|q| q.n).sum::<u32>(), 400 - 134);
    }

    /// How long a zoomed-out frame of ORION's size spends on the cell
    /// layer (443,514 cells). `cargo test -p patina-app --release --lib
    /// density_frame_time -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn density_frame_time() {
        let mut pts = Vec::new();
        let mut seed = 1u32;
        let mut next = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) as f32 / (1u32 << 24) as f32
        };
        let names = ["A", "B", "C", "D", "E"];
        for i in 0..443_514 {
            pts.push(([next() * 36_000.0, next() * 40_000.0], Some(names[i % 5])));
        }
        let dets = cells(&pts);
        let classes: Vec<_> = names
            .iter()
            .map(|n| PathClass::new(n, [100, 150, 200]))
            .collect();
        let ctx = egui::Context::default();
        let screen = Rect::from_min_max(Vec2::new(85.0, 55.0), Vec2::new(1262.0, 1268.0));
        let filter = DetectionFilter::default();
        for zoom in [0.02, 0.04, 0.08] {
            let mut times = Vec::new();
            for k in 0..30 {
                let vp = Viewport {
                    center: Vec2::new(18_000.0 + f64::from(k) * 40.0 / zoom, 20_000.0),
                    zoom,
                };
                let t = std::time::Instant::now();
                let _ = ctx.run_ui(Default::default(), |ui| {
                    let painter = ui.ctx().layer_painter(egui::LayerId::background());
                    paint(
                        &painter, &dets, &classes, &vp, screen, true, 1.0, &filter, None,
                    );
                });
                times.push(t.elapsed().as_secs_f64() * 1000.0);
            }
            let first = times[0];
            times.sort_by(f64::total_cmp);
            println!(
                "zoom {zoom}: first frame {first:.1} ms, median {:.2} ms",
                times[15]
            );
        }
    }

    struct Fake(&'static str);
    impl Detector for Fake {
        fn id(&self) -> &str {
            self.0
        }
        fn label(&self) -> &str {
            self.0
        }
        fn detect(
            &self,
            _: &dyn patina_api::TileSource,
            _: &patina_api::Region,
            _: &Value,
            _: &Progress,
        ) -> Result<patina_api::DetectorOutput, String> {
            Err("fake".into())
        }
    }

    /// N63: with no detector named, H&E got Cellpose-SAM (21 s for a small
    /// region). The fast ones come first.
    #[test]
    fn the_default_detector_is_a_fast_one() {
        let list = |ids: &[&'static str]| -> Vec<Arc<dyn Detector>> {
            ids.iter()
                .map(|i| Arc::new(Fake(i)) as Arc<dyn Detector>)
                .collect()
        };
        let pick =
            |ids: &[&'static str], multi| pick_detector(&list(ids), multi).unwrap().id().to_owned();
        let all = [
            "cellpose-sam",
            "stardist-fluo",
            "nuclei-threshold",
            "stardist-he",
        ];
        assert_eq!(pick(&all, false), "stardist-he");
        assert_eq!(pick(&all, true), "stardist-fluo");
        assert_eq!(
            pick(&["cellpose-sam", "nuclei-threshold"], false),
            "nuclei-threshold"
        );
        assert_eq!(pick(&["cellpose-sam"], false), "cellpose-sam");
    }

    /// The layer list gets one card per source, each with its own legend:
    /// a catalog layer's cells untyped (grey), a detection run's typed.
    #[test]
    fn detection_layers_split_by_source_with_their_own_classes() {
        use patina_core::detection::Detection;
        let mut d = Detections::new();
        let cell = |parent: Option<&str>, class: Option<&str>| {
            (
                Detection {
                    parent: parent.map(str::to_owned),
                    class: class.map(str::to_owned),
                    ..Default::default()
                },
                Vec::new(),
            )
        };
        d.append(
            &[],
            vec![
                cell(Some("orion/cells"), None),
                cell(Some("orion/cells"), None),
                cell(None, Some("Tumor")),
                cell(None, Some("Tumor")),
                cell(None, None),
            ],
        );
        d.runs.push(json!({"catalogLayer": "orion/cells", "model": "Cells (MCMICRO single-cell table)", "maker": "Lin et al."}));
        d.runs.push(json!({"model": "StarDist (H&E)"}));
        let l = detection_layers(&d, &PathClass::defaults());
        assert_eq!(l.len(), 2, "{l:?}");
        assert_eq!(l[0].title, "Cells (MCMICRO single-cell table)");
        assert_eq!(l[0].maker, "Lin et al.");
        assert_eq!(l[0].classes, vec![(String::new(), UNTYPED_COLOR, 2)]);
        assert_eq!(l[1].title, "StarDist (H&E)");
        assert_eq!(l[1].count, 3);
        let names: Vec<&str> = l[1].classes.iter().map(|c| c.0.as_str()).collect();
        assert_eq!(names, ["Tumor", ""], "unclassified last");
        // Cells found in the same place by a threshold later are not the
        // model's.
        let run = json!({"detector": "nuclei-threshold", "name": "Nuclei by threshold", "threshold": 0.15, "threshold_of": "haematoxylin optical density", "min_area_um2": 10.0});
        let again = patina_core::DetectorOutput {
            columns: Vec::new(),
            rows: vec![cell(None, None), cell(None, None)],
            run,
        };
        let everywhere = Region::rect(-1.0, -1.0, 2.0, 2.0);
        patina_core::analysis::merge_detections(&mut d, &everywhere, again);
        let l = detection_layers(&d, &PathClass::defaults());
        let last = l.last().unwrap();
        assert_eq!(last.title, "Nuclei by threshold", "{l:?}");
        let all = crate::layer_info::records(None, Some(&d), &PathClass::defaults());
        let how = all.last().unwrap()["method"].as_str().unwrap_or_default();
        assert!(how.contains("above 0.15"), "{all:?}");
    }
}
