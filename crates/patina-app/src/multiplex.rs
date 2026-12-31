//! Multiplex phenotyping in the viewer: the `multiplex.*` and `lens.*`
//! commands.
//!
//! The work is in `patina_core::multiplex` (gating, phenotypes, counts,
//! comparison), `patina_core::markers` (cycle names, `markers.csv`) and
//! `patina_analysis::compartments` (measurements). These commands put them
//! on the registry, so the gating panel, scripts and agents (MCP) share
//! one path. Every change to a gate, phenotype or override re-classifies
//! the cells at once (the live preview) and is saved with the detections.

use patina_api::{
    Command, CommandResult, Key, Layer, Menu, Modifiers, Registry, Value, Viewer, json,
};
use patina_core::Channels;
use patina_core::markers::{self, parse_name};
use patina_core::multiplex::{
    AutoMethod, Calls, Gating, MarkerGate, Phenotype, compare, histogram, positivity_csv,
    region_counts, region_counts_csv,
};

use crate::analysis::region_arg;
use crate::objects::write_file;

/// The `multiplex.*` and `lens.*` commands.
pub struct MultiplexCommands;

impl patina_api::Extension for MultiplexCommands {
    fn name(&self) -> &'static str {
        "multiplex"
    }

    fn register(&self, r: &mut Registry) {
        register(r);
    }
}

/// Colours for new phenotypes: distinct on a dark slide and on white
/// (Tableau 10, brightened).
const PHENOTYPE_COLORS: [[u8; 3]; 10] = [
    [78, 154, 255],
    [255, 157, 40],
    [80, 220, 100],
    [240, 70, 70],
    [190, 130, 255],
    [255, 120, 200],
    [60, 220, 220],
    [230, 220, 60],
    [190, 140, 100],
    [200, 200, 200],
];

// ---- helpers ----

fn channel_names(v: &dyn Viewer) -> Vec<String> {
    match v.slide_info().map(|i| &i.channels) {
        Some(Channels::Multi { channels, .. }) => channels.iter().map(|c| c.name.clone()).collect(),
        Some(Channels::Rgb) => v.slide_stain().unwrap_or_default().channels(),
        None => Vec::new(),
    }
}

fn str_list(v: &Value) -> Vec<String> {
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(|s| s.trim().to_owned()))
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

/// The measurement to gate a marker on, when none is given: the cell mean,
/// then membrane, nucleus or cytoplasm mean, then any column that names the
/// marker.
pub fn default_measurement(columns: &[String], marker: &str) -> Option<String> {
    let of = markers::measurements_of(columns, marker);
    ["Cell", "Membrane", "Nucleus", "Cytoplasm"]
        .iter()
        .find_map(|comp| {
            of.iter()
                .find(|c| c.starts_with(&format!("{comp}: ")) && c.ends_with(" mean"))
        })
        .or(of.first())
        .map(|c| (*c).clone())
}

fn values_of(v: &dyn Viewer, measurement: &str) -> Result<Vec<f32>, String> {
    let d = v.detections().ok_or("no slide open")?;
    let c = d
        .column_index(measurement)
        .ok_or_else(|| format!("no measurement named {measurement:?}"))?;
    Ok((0..d.len()).map(|i| d.value(i, c)).collect())
}

fn gating(v: &dyn Viewer) -> Gating {
    v.detections()
        .and_then(|d| d.gating.clone())
        .unwrap_or_default()
}

/// Classify the cells with `g`, keep it with the detections and report the
/// class counts. A gating with no markers just clears the classes it set.
fn apply(v: &mut dyn Viewer, mut g: Gating) -> CommandResult {
    g.author = Some(v.actor());
    g.updated = v.now();
    let d = v.detections_mut().ok_or("no slide open")?;
    if d.is_empty() {
        return Err("no detections: run Analyze > Detect cells first".into());
    }
    if g.markers.is_empty() {
        d.set_classes(vec![None; d.len()]);
        d.gating = Some(g);
        return Ok(json!({"classes": {}, "markers": []}));
    }
    let counts = g.apply(d)?;
    summary(v, Some(counts))
}

fn summary(
    v: &dyn Viewer,
    counts: Option<std::collections::BTreeMap<String, usize>>,
) -> CommandResult {
    let d = v.detections().ok_or("no slide open")?;
    let g = d.gating.clone().unwrap_or_default();
    let p = g.positivity(d)?;
    let markers: Vec<Value> = g
        .markers
        .iter()
        .enumerate()
        .map(|(k, m)| {
            let (pos, known) = p.count(k);
            json!({
                "marker": m.marker,
                "measurement": m.measurement,
                "threshold": m.threshold,
                "positive": pos,
                "cells": known,
                "fraction": if known > 0 { pos as f64 / known as f64 } else { 0.0 },
            })
        })
        .collect();
    Ok(json!({
        "cells": d.len(),
        "markers": markers,
        "phenotypes": g.phenotypes,
        "classes": counts.unwrap_or_else(|| d.class_counts()),
        "overrides": g.overrides.len(),
    }))
}

fn read_text(path: &str) -> Result<String, String> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = path;
        Err("files are not available in the browser".into())
    }
}

fn slide_name(v: &dyn Viewer) -> String {
    v.slide_info().map(|i| i.name.clone()).unwrap_or_default()
}

/// Detection index from `index` or `id` arguments.
fn cell_arg(v: &dyn Viewer, args: &Value) -> Result<usize, String> {
    let d = v.detections().ok_or("no slide open")?;
    if let Some(i) = args["index"].as_u64() {
        let i = i as usize;
        return (i < d.len())
            .then_some(i)
            .ok_or_else(|| format!("no detection {i}; there are {}", d.len()));
    }
    if let Some(id) = args["id"].as_u64() {
        return d
            .index_of(id)
            .ok_or_else(|| format!("no detection with id {id}"));
    }
    d.selected()
        .ok_or_else(|| "pass index or id, or select a detection".into())
}

/// Regions for counts: the given annotations, else the selected area
/// annotations, else every area annotation; plus the whole slide when asked
/// or when there are no area annotations.
type Regions = Vec<(String, Option<String>, patina_core::Region, Option<f64>)>;

fn regions(v: &dyn Viewer, args: &Value) -> Result<Regions, String> {
    let anns = v.annotations().ok_or("no slide open")?;
    let mut ids = str_list(&args["annotations"]);
    if ids.is_empty() {
        ids = anns
            .selected()
            .filter(|a| a.shape.is_area())
            .map(|a| a.id.clone())
            .collect();
    }
    if ids.is_empty() {
        ids = anns
            .all()
            .iter()
            .filter(|a| a.shape.is_area() && a.visible)
            .map(|a| a.id.clone())
            .collect();
    }
    let mut out = Vec::new();
    for id in &ids {
        let a = anns.get(id).ok_or_else(|| format!("no annotation {id}"))?;
        let r = region_arg(v, &json!({ "annotation": id }))?;
        let name = a
            .name
            .clone()
            .or_else(|| a.class.clone())
            .unwrap_or_else(|| format!("{} {}", a.shape.kind(), &id[..id.len().min(8)]));
        // No cell lies beyond the slide's edge.
        let size = v.slide_info().map(crate::objects::slide_size);
        let area = size.and_then(|s| a.shape.area_within(s));
        let area = area.unwrap_or_else(|| a.shape.area());
        out.push((name, Some(id.clone()), r, Some(area)));
    }
    if args["whole_slide"].as_bool() == Some(true) || out.is_empty() {
        let r = region_arg(v, &json!({ "whole_slide": true }))?;
        out.push(("Whole slide".into(), None, r, None));
    }
    Ok(out)
}

fn counts(
    v: &dyn Viewer,
    args: &Value,
) -> Result<Vec<patina_core::multiplex::RegionCounts>, String> {
    let rs = regions(v, args)?;
    let d = v.detections().ok_or("no slide open")?;
    let g = d.gating.clone().unwrap_or_default();
    let pos = if g.markers.is_empty() {
        None
    } else {
        Some(g.positivity(d)?)
    };
    let mpp = v.slide_info().and_then(|i| i.microns_per_pixel);
    Ok(region_counts(d, pos.as_ref(), &rs, mpp))
}

/// Calls from a file: a positivity CSV, or a gating JSON applied to the
/// open slide's detections. `current` means the gating on screen.
fn calls_from(v: &dyn Viewer, what: &str) -> Result<Calls, String> {
    let d = v.detections().ok_or("no slide open")?;
    if what == "current" {
        let g = d.gating.clone().ok_or("no gating on this slide yet")?;
        return Calls::from_gating(d, &g);
    }
    let text = read_text(what)?;
    if text.trim_start().starts_with('{') {
        let j: Value = serde_json::from_str(&text).map_err(|e| format!("{what}: {e}"))?;
        return Calls::from_gating(d, &Gating::from_json(&j)?);
    }
    Calls::from_csv(&text)
}

// ---- lens ----

/// Cells under the lens: counts by class and positive marker.
fn lens_stats(v: &dyn Viewer) -> CommandResult {
    let l = v.lens();
    if l.is_null() || l["on"] != json!(true) {
        return Err("the lens is off (view.lens or lens.set {\"on\": true})".into());
    }
    let c = [
        l["center"][0].as_f64().unwrap_or(0.0),
        l["center"][1].as_f64().unwrap_or(0.0),
    ];
    let r = l["radius_slide_px"].as_f64().unwrap_or(0.0);
    let d = v.detections().ok_or("no slide open")?;
    let g = d.gating.clone().unwrap_or_default();
    let pos = (!g.markers.is_empty())
        .then(|| g.positivity(d))
        .transpose()?;
    let mut classes = std::collections::BTreeMap::new();
    let mut positive = std::collections::BTreeMap::new();
    let mut cells = 0usize;
    let rect = [
        (c[0] - r) as f32,
        (c[1] - r) as f32,
        (c[0] + r) as f32,
        (c[1] + r) as f32,
    ];
    for i in d.in_rect(rect) {
        let p = d.centroid(i);
        if (f64::from(p[0]) - c[0]).hypot(f64::from(p[1]) - c[1]) > r {
            continue;
        }
        cells += 1;
        *classes
            .entry(d.items()[i].class.clone().unwrap_or_default())
            .or_insert(0usize) += 1;
        if let Some(pz) = &pos {
            for (k, m) in pz.markers.iter().enumerate() {
                if pz.get(i, k) == patina_core::multiplex::Call::Positive {
                    *positive.entry(m.clone()).or_insert(0usize) += 1;
                }
            }
        }
    }
    let mpp = v.slide_info().and_then(|i| i.microns_per_pixel);
    let area_um2 = mpp.map(|m| std::f64::consts::PI * (r * m).powi(2));
    Ok(json!({
        "center": c,
        "radius_slide_px": r,
        "area_um2": area_um2,
        "cells": cells,
        "classes": classes,
        "positive": positive,
    }))
}

// ---- commands ----

fn register(r: &mut Registry) {
    r.add(
        Command::new("multiplex.panel", "Gating panel", Menu::Analyze, |v| {
            let on = v.layer_visible(Layer::GatingPanel);
            v.set_layer_visible(Layer::GatingPanel, !on);
        })
        .needs_slide()
        .describe(
            "Show or hide the multiplex gating panel: marker thresholds, phenotypes and counts.",
        ),
    );
    r.add(
        Command::with_args(
            "multiplex.markers",
            "List markers",
            Menu::Analyze,
            json!({"type": "object", "properties": {}}),
            |v, _| {
                let names = channel_names(v);
                let cards: Vec<Option<Value>> = match v.slide_info().map(|i| &i.channels) {
                    Some(Channels::Multi { channels, .. }) => channels
                        .iter()
                        .map(|c| c.card.as_ref().map(|k| json!(k)))
                        .collect(),
                    _ => Vec::new(),
                };
                let cols: Vec<String> = v
                    .detections()
                    .map(|d| d.columns().to_vec())
                    .unwrap_or_default();
                let g = gating(v);
                let list: Vec<Value> = names
                    .iter()
                    .enumerate()
                    .map(|(i, n)| {
                        let l = parse_name(n);
                        let gate = g.markers.iter().find(|m| &m.marker == n);
                        let measurements = markers::measurements_of(&cols, n);
                        json!({
                            "channel": i,
                            "name": n,
                            "marker": l.marker,
                            "cycle": l.cycle,
                            "nuclear": l.nuclear,
                            "background": l.background,
                            "measurements": measurements,
                            "default_measurement": default_measurement(&cols, n),
                            "gate": gate,
                            "about": cards.get(i).cloned().flatten(),
                        })
                    })
                    .collect();
                Ok(json!({ "markers": list, "nuclear_channel": markers::nuclear_channel(&names) }))
            },
        )
        .needs_slide()
        .read_only()
        .hidden()
        .describe(
            "List the slide's channels as markers: cycle, nuclear or background stain, the \
             measurements each has and its gate, if any. `about` holds what the dataset's \
             mapping says: published name, dye, antibody, what it shows and sources.",
        ),
    );
    r.add(
        Command::with_args(
            "multiplex.set-channel-names",
            "Set channel names",
            Menu::Analyze,
            json!({"type": "object", "properties": {
                "names": {"type": "array", "items": {"type": "string"}, "description": "One name per channel"},
                "markers_csv": {"type": "string", "description": "Or the path of an MCMICRO markers.csv (channel_number, cycle_number, marker_name, …) or a file with one name per line"},
                "markers_text": {"type": "string", "description": "Or the same contents as text"},
                "cycle": {"type": "integer", "description": "Use only this cycle's rows of the markers file, for an image of one cycle"}
            }}),
            |v, args| {
                let count = channel_names(v).len();
                if v.slide_info().is_some_and(|i| i.channels.is_rgb()) {
                    return Err("brightfield slides have no channel names to set".into());
                }
                let text = match (args["markers_csv"].as_str(), args["markers_text"].as_str()) {
                    (Some(p), _) => Some(read_text(p)?),
                    (None, Some(t)) => Some(t.to_owned()),
                    _ => None,
                };
                let (names, rows) = match text {
                    Some(t) => {
                        let mut rows = markers::parse_markers_csv(&t)?;
                        if let Some(c) = args["cycle"].as_u64() {
                            rows = markers::cycle_rows(&rows, c as u32);
                            if rows.is_empty() {
                                return Err(format!("the markers file has no cycle {c}"));
                            }
                        }
                        (markers::names_for(&rows, count)?, Some(rows))
                    }
                    None => (str_list(&args["names"]), None),
                };
                if names.len() != count {
                    return Err(format!("{} names for {count} channels", names.len()));
                }
                v.set_channel_names(names.clone())?;
                Ok(json!({ "names": names, "markers": rows }))
            },
        )
        .needs_slide()
        .hidden()
        .describe(
            "Rename the slide's channels from a list or an MCMICRO markers.csv (cycle-aware), \
             saved with the project. Measure or detect again for measurement names to follow.",
        ),
    );
    r.add(
        Command::new(
            "multiplex.measure-dialog",
            "Measure cell compartments…",
            Menu::Analyze,
            |v| v.request_analysis_dialog("measure"),
        )
        .needs_slide()
        .describe(
            "Open the dialog to measure every channel in nucleus, cytoplasm, membrane and cell.",
        ),
    );
    r.add(
        Command::with_args(
            "multiplex.measure",
            "Measure cell compartments",
            Menu::Analyze,
            json!({"type": "object", "properties": {
                "compartments": {"type": "array", "items": {"type": "string", "enum": ["nucleus", "cytoplasm", "membrane", "cell"]}, "description": "Default all four"},
                "stats": {"type": "array", "items": {"type": "string", "enum": ["mean", "median", "std", "min", "max", "total"]}, "description": "Default mean"},
                "channels": {"type": "array", "items": {"type": ["integer", "string"]}, "description": "Channel indices or names; default all"},
                "pixel_size_um": {"type": "number", "description": "Measure at this pixel size; default the slide's full resolution"},
                "membrane_um": {"type": "number", "description": "Membrane thickness in µm (default 1, at least one pixel)"},
                "stain": {"type": "string", "enum": ["H&E", "H-DAB"], "description": "Brightfield slides: the stains to separate, H-DAB for IHC. Default what the slide's Stain value says, else H&E, which the answer then says was assumed"},
                "on": {"type": "string", "enum": ["local", "server"], "description": "Where to measure: this computer, or the server the slide is on (which reads the pixels directly and stores the results). Default this computer; the browser always uses the server."}
            }}),
            |v, args| {
                let mut params = args.clone();
                let on = params
                    .as_object_mut()
                    .and_then(|o| o.remove("on"))
                    .and_then(|x| x.as_str().map(str::to_owned));
                let server = match on.as_deref() {
                    Some("server") => true,
                    Some("local") => false,
                    None => !crate::analysis::LOCAL,
                    Some(x) => return Err(format!("on: use local or server, not {x}")),
                };
                if server {
                    v.start_server_analysis(json!({ "kind": "measure", "params": params }))
                } else {
                    v.start_measure(params)
                }
            },
        )
        .needs_slide()
        .hidden()
        .describe(
            "Measure intensity per channel in each cell's nucleus, cytoplasm, membrane and whole \
             cell, in the background, here or on the slide's server (poll analysis.status or \
             call wait). Columns are named \
             like 'Membrane: CD3 mean' and replace earlier ones.",
        ),
    );
    r.add(
        Command::with_args(
            "multiplex.gating",
            "Gating",
            Menu::Analyze,
            json!({"type": "object", "properties": {}}),
            |v, _| {
                let mut out = summary(v, None)?;
                out["gating"] = gating(v).to_json();
                Ok(out)
            },
        )
        .needs_slide()
        .read_only()
        .hidden()
        .describe(
            "The marker gates, phenotypes and overrides, with positive counts per marker and \
             cells per class.",
        ),
    );
    r.add(
        Command::with_args(
            "multiplex.set-gate",
            "Set marker gate",
            Menu::Analyze,
            json!({"type": "object", "properties": {
                "marker": {"type": "string", "description": "Marker (channel) name"},
                "measurement": {"type": "string", "description": "Measurement to threshold; default the cell mean (or the best match)"},
                "threshold": {"type": "number", "description": "Positive at or above this value"},
                "auto": {"type": "string", "description": "Or pick the threshold: otsu, otsu-log or percentile:<0-100>"}
            }, "required": ["marker"]}),
            |v, args| {
                let asked = args["marker"].as_str().ok_or("marker is required")?;
                // Any spelling of a channel's marker is that channel.
                let marker = match v.slide_info().map(|i| &i.channels) {
                    Some(Channels::Multi { channels, .. }) => {
                        patina_core::mapping::channel_for(asked, channels)
                            .map(|i| channels[i].name.clone())
                    }
                    _ => None,
                }
                .unwrap_or_else(|| asked.to_owned());
                let mut g = gating(v);
                let cols: Vec<String> = v.detections().map(|d| d.columns().to_vec()).unwrap_or_default();
                let old = g.markers.iter().find(|m| m.marker == marker).cloned();
                let measurement = match args["measurement"].as_str() {
                    Some(m) => m.to_owned(),
                    None => old
                        .as_ref()
                        .map(|o| o.measurement.clone())
                        .or_else(|| default_measurement(&cols, &marker))
                        .ok_or_else(|| {
                            format!("no measurement for {marker:?}; measure compartments first or pass measurement")
                        })?,
                };
                let threshold = match (args["threshold"].as_f64(), args["auto"].as_str()) {
                    (Some(t), _) => t as f32,
                    (None, Some(m)) => {
                        let vals = values_of(v, &measurement)?;
                        patina_core::multiplex::auto_threshold(&vals, AutoMethod::parse(m)?)
                            .ok_or("too few values to pick a threshold")?
                    }
                    (None, None) => match &old {
                        Some(o) => o.threshold,
                        None => {
                            let vals = values_of(v, &measurement)?;
                            patina_core::multiplex::auto_threshold(&vals, AutoMethod::OtsuLog)
                                .ok_or("too few values to pick a threshold")?
                        }
                    },
                };
                g.set_gate(MarkerGate { marker, measurement, threshold });
                apply(v, g)
            },
        )
        .needs_slide()
        .hidden()
        .describe(
            "Set one marker's positivity threshold (a value, or auto: otsu, otsu-log, \
             percentile:N) and re-classify the cells at once.",
        ),
    );
    r.add(
        Command::with_args(
            "multiplex.remove-gate",
            "Remove marker gate",
            Menu::Analyze,
            json!({"type": "object", "properties": {"marker": {"type": "string"}}, "required": ["marker"]}),
            |v, args| {
                let marker = args["marker"].as_str().ok_or("marker is required")?;
                let mut g = gating(v);
                if let Some(p) = g
                    .phenotypes
                    .iter()
                    .find(|p| p.positive.iter().chain(&p.negative).any(|m| m == marker))
                {
                    return Err(format!("phenotype {:?} uses {marker}; change it first", p.name));
                }
                let before = g.markers.len();
                g.markers.retain(|m| m.marker != marker);
                if g.markers.len() == before {
                    return Err(format!("{marker} has no gate"));
                }
                g.overrides.retain(|o| o.marker != marker);
                apply(v, g)
            },
        )
        .needs_slide()
        .hidden()
        .describe("Stop gating a marker and re-classify the cells."),
    );
    r.add(
        Command::with_args(
            "multiplex.set-phenotype",
            "Set phenotype",
            Menu::Analyze,
            json!({"type": "object", "properties": {
                "name": {"type": "string"},
                "positive": {"type": "array", "items": {"type": "string"}, "description": "Markers that must be positive"},
                "negative": {"type": "array", "items": {"type": "string"}, "description": "Markers that must be negative"},
                "parent": {"type": ["string", "null"], "description": "A broader phenotype this one refines"},
                "color": {"type": "array", "items": {"type": "integer"}, "description": "[r, g, b]; default a palette colour"},
                "rename": {"type": "string", "description": "New name for an existing phenotype"}
            }, "required": ["name"]}),
            |v, args| {
                let name = args["name"].as_str().ok_or("name is required")?.trim().to_owned();
                if name.is_empty() {
                    return Err("name is required".into());
                }
                let mut g = gating(v);
                let old = g.phenotypes.iter().find(|p| p.name == name).cloned();
                let color = match args["color"].as_array() {
                    Some(c) if c.len() == 3 => {
                        let c: Vec<u8> = c.iter().map(|x| x.as_u64().unwrap_or(0).min(255) as u8).collect();
                        Some([c[0], c[1], c[2]])
                    }
                    Some(_) => return Err("color is [r, g, b]".into()),
                    None => old.as_ref().and_then(|o| o.color).or_else(|| {
                        let used: Vec<[u8; 3]> = g.phenotypes.iter().filter_map(|p| p.color).collect();
                        PHENOTYPE_COLORS
                            .iter()
                            .find(|c| !used.contains(c))
                            .copied()
                            .or(Some(PHENOTYPE_COLORS[g.phenotypes.len() % PHENOTYPE_COLORS.len()]))
                    }),
                };
                let list = |key: &str, old: Option<&Vec<String>>| {
                    if args.get(key).is_some() {
                        str_list(&args[key])
                    } else {
                        old.cloned().unwrap_or_default()
                    }
                };
                let parent = match args.get("parent") {
                    Some(Value::String(s)) if !s.is_empty() => Some(s.clone()),
                    Some(_) => None,
                    None => old.as_ref().and_then(|o| o.parent.clone()),
                };
                let mut p = Phenotype {
                    name: name.clone(),
                    color,
                    positive: list("positive", old.as_ref().map(|o| &o.positive)),
                    negative: list("negative", old.as_ref().map(|o| &o.negative)),
                    parent,
                };
                // A phenotype with no markers and no parent would claim
                // every cell (N12).
                if p.positive.is_empty() && p.negative.is_empty() && p.parent.is_none() {
                    return Err(format!(
                        "{name} needs at least one marker: give positive or negative (for example \
                         positive [\"CD3\", \"CD8\"]), or a parent"
                    ));
                }
                if let Some(new) = args["rename"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
                    for q in &mut g.phenotypes {
                        if q.parent.as_deref() == Some(name.as_str()) {
                            q.parent = Some(new.to_owned());
                        }
                    }
                    g.phenotypes.retain(|q| q.name != name);
                    p.name = new.to_owned();
                }
                g.set_phenotype(p);
                g.validate()?;
                apply(v, g)
            },
        )
        .needs_slide()
        .hidden()
        .describe(
            "Add or change a phenotype (for example Cytotoxic T = CD3+ CD8+, parent T cell) and \
             re-classify the cells. Cells take the most specific phenotype that fits.",
        ),
    );
    r.add(
        Command::with_args(
            "multiplex.remove-phenotype",
            "Remove phenotype",
            Menu::Analyze,
            json!({"type": "object", "properties": {"name": {"type": "string"}}, "required": ["name"]}),
            |v, args| {
                let name = args["name"].as_str().ok_or("name is required")?;
                let mut g = gating(v);
                if g.phenotypes.iter().any(|p| p.parent.as_deref() == Some(name)) {
                    return Err(format!("other phenotypes refine {name}; remove them first"));
                }
                let before = g.phenotypes.len();
                g.phenotypes.retain(|p| p.name != name);
                if g.phenotypes.len() == before {
                    return Err(format!("no phenotype {name}"));
                }
                apply(v, g)
            },
        )
        .needs_slide()
        .hidden()
        .describe("Remove a phenotype and re-classify the cells."),
    );
    r.add(
        Command::with_args(
            "multiplex.set-gating",
            "Set gating",
            Menu::Analyze,
            json!({"type": "object", "properties": {
                "gating": {"type": "object", "description": "A whole gating, as multiplex.gating returns it"},
                "path": {"type": "string", "description": "Or a gating JSON file (from multiplex.save-gating)"},
                "keep_overrides": {"type": "boolean", "description": "Keep this slide's per-cell overrides (default true)"}
            }}),
            |v, args| {
                let mut g = match (&args["gating"], args["path"].as_str()) {
                    (Value::Object(_), _) => Gating::from_json(&args["gating"])?,
                    (_, Some(p)) => {
                        let j: Value = serde_json::from_str(&read_text(p)?).map_err(|e| format!("{p}: {e}"))?;
                        Gating::from_json(&j)?
                    }
                    _ => return Err("pass gating or path".into()),
                };
                if args["keep_overrides"].as_bool() != Some(false) && g.overrides.is_empty() {
                    g.overrides = gating(v).overrides;
                }
                g.validate()?;
                apply(v, g)
            },
        )
        .needs_slide()
        .hidden()
        .describe(
            "Replace the gating (from JSON or a file saved from another slide or reader) and \
             re-classify the cells.",
        ),
    );
    r.add(
        Command::with_args(
            "multiplex.save-gating",
            "Save gating…",
            Menu::Analyze,
            json!({"type": "object", "properties": {
                "path": {"type": "string", "description": "Where to write the gating JSON. Without it, a file dialog opens."}
            }}),
            |v, args| match args["path"].as_str() {
                None => {
                    v.request_analysis_dialog("save-gating");
                    Ok(Value::Null)
                }
                Some(p) => {
                    let g = gating(v);
                    let text = serde_json::to_string_pretty(&g.to_json()).map_err(|e| e.to_string())?;
                    write_file(p, &text)?;
                    Ok(json!({ "path": p, "markers": g.markers.len(), "phenotypes": g.phenotypes.len() }))
                }
            },
        )
        .needs_slide()
        .read_only()
        .describe("Write the marker gates and phenotypes as JSON, to reuse on other slides or compare readers."),
    );
    r.add(
        Command::new(
            "multiplex.load-gating",
            "Load gating…",
            Menu::Analyze,
            |v| v.request_analysis_dialog("load-gating"),
        )
        .needs_slide()
        .describe("Pick a gating JSON file and apply it to this slide's cells."),
    );
    r.add(
        Command::new(
            "multiplex.load-markers",
            "Load channel names (markers.csv)…",
            Menu::Analyze,
            |v| v.request_analysis_dialog("load-markers"),
        )
        .needs_slide()
        .describe("Pick an MCMICRO markers.csv or a list of names and rename the channels."),
    );
    r.add(
        Command::with_args(
            "multiplex.override",
            "Override a cell's call",
            Menu::Analyze,
            json!({"type": "object", "properties": {
                "index": {"type": "integer", "description": "Row in the measurement table; default the selected cell"},
                "id": {"type": "integer", "description": "Or the detection id"},
                "marker": {"type": "string"},
                "positive": {"type": ["boolean", "null"], "description": "true or false to override, null to go back to the threshold"}
            }, "required": ["marker"]}),
            |v, args| {
                let marker = args["marker"].as_str().ok_or("marker is required")?.to_owned();
                let i = cell_arg(v, args)?;
                let id = v.detections().ok_or("no slide open")?.items()[i].id;
                let mut g = gating(v);
                if g.marker_index(&marker).is_none() {
                    return Err(format!("{marker} has no gate"));
                }
                g.set_override(id, &marker, args["positive"].as_bool());
                let mut out = apply(v, g)?;
                out["cell"] = json!({
                    "index": i,
                    "id": id,
                    "class": v.detections().and_then(|d| d.items()[i].class.clone()),
                });
                Ok(out)
            },
        )
        .needs_slide()
        .hidden()
        .describe(
            "Call one cell positive or negative for a marker regardless of the threshold (a \
             reader's correction), or clear the override.",
        ),
    );
    r.add(
        Command::with_args(
            "multiplex.histogram",
            "Marker histogram",
            Menu::Analyze,
            json!({"type": "object", "properties": {
                "marker": {"type": "string", "description": "Marker whose gate measurement to use"},
                "measurement": {"type": "string", "description": "Or a measurement name"},
                "bins": {"type": "integer", "description": "Default 64"},
                "log": {"type": "boolean", "description": "Bins on ln(1 + value) (default true)"}
            }}),
            |v, args| {
                let g = gating(v);
                let cols: Vec<String> = v.detections().map(|d| d.columns().to_vec()).unwrap_or_default();
                let m = match (args["measurement"].as_str(), args["marker"].as_str()) {
                    (Some(m), _) => m.to_owned(),
                    (None, Some(k)) => g
                        .markers
                        .iter()
                        .find(|x| x.marker == k)
                        .map(|x| x.measurement.clone())
                        .or_else(|| default_measurement(&cols, k))
                        .ok_or_else(|| format!("no measurement for {k}"))?,
                    _ => return Err("pass marker or measurement".into()),
                };
                let vals = values_of(v, &m)?;
                let bins = args["bins"].as_u64().unwrap_or(64).clamp(2, 1024) as usize;
                let (edges, counts) = histogram(&vals, bins, args["log"].as_bool() != Some(false));
                let auto = |a| patina_core::multiplex::auto_threshold(&vals, a);
                Ok(json!({
                    "measurement": m,
                    "edges": edges,
                    "counts": counts,
                    "otsu": auto(AutoMethod::Otsu),
                    "otsu_log": auto(AutoMethod::OtsuLog),
                    "threshold": args["marker"].as_str().and_then(|k| g.markers.iter().find(|x| x.marker == k)).map(|x| x.threshold),
                }))
            },
        )
        .needs_slide()
        .read_only()
        .hidden()
        .describe("A histogram of one marker's measurement with the current and automatic thresholds."),
    );
    r.add(
        Command::with_args(
            "multiplex.counts",
            "Phenotype counts",
            Menu::Analyze,
            json!({"type": "object", "properties": {
                "annotations": {"type": "array", "items": {"type": "string"}, "description": "Area annotation ids; default the selected ones, else all"},
                "whole_slide": {"type": "boolean", "description": "Add the whole slide"}
            }}),
            |v, args| Ok(json!({ "regions": counts(v, args)? })),
        )
        .needs_slide()
        .read_only()
        .hidden()
        .describe(
            "Cells per phenotype and positive cells per marker in each area annotation, with \
             area and density per mm².",
        ),
    );
    r.add(
        Command::with_args(
            "multiplex.export-counts",
            "Export phenotype counts…",
            Menu::Analyze,
            json!({"type": "object", "properties": {
                "path": {"type": "string", "description": "Where to write CSV. Without it, a file dialog opens."},
                "annotations": {"type": "array", "items": {"type": "string"}},
                "whole_slide": {"type": "boolean"}
            }}),
            |v, args| match args["path"].as_str() {
                None => {
                    v.request_analysis_dialog("export-counts");
                    Ok(Value::Null)
                }
                Some(p) => {
                    let c = counts(v, args)?;
                    write_file(p, &region_counts_csv(&slide_name(v), &c))?;
                    Ok(json!({ "path": p, "regions": c.len() }))
                }
            },
        )
        .needs_slide()
        .read_only()
        .describe("Write cells per phenotype and positive marker per region, with densities, as CSV."),
    );
    r.add(
        Command::with_args(
            "multiplex.export-positivity",
            "Export positivity…",
            Menu::Analyze,
            json!({"type": "object", "properties": {
                "path": {"type": "string", "description": "Where to write CSV. Without it, a file dialog opens."}
            }}),
            |v, args| match args["path"].as_str() {
                None => {
                    v.request_analysis_dialog("export-positivity");
                    Ok(Value::Null)
                }
                Some(p) => {
                    let d = v.detections().ok_or("no slide open")?;
                    let g = d.gating.clone().ok_or("no gating on this slide yet")?;
                    let mpp = v.slide_info().and_then(|i| i.microns_per_pixel);
                    let csv = positivity_csv(d, &g, &slide_name(v), mpp)?;
                    let n = d.len();
                    write_file(p, &csv)?;
                    let sidecar = format!("{}.gating.json", p.trim_end_matches(".csv"));
                    let text = serde_json::to_string_pretty(&g.to_json()).map_err(|e| e.to_string())?;
                    write_file(&sidecar, &text)?;
                    Ok(json!({ "path": p, "gating": sidecar, "cells": n, "markers": g.markers.len() }))
                }
            },
        )
        .needs_slide()
        .read_only()
        .describe(
            "Write every cell's positive/negative call per marker and its class as CSV (stable \
             object ids, for reader studies), with the gating beside it as JSON.",
        ),
    );
    r.add(
        Command::with_args(
            "multiplex.compare",
            "Compare positivity",
            Menu::Analyze,
            json!({"type": "object", "properties": {
                "a": {"type": "string", "description": "A positivity CSV, a gating JSON (applied to this slide's cells) or \"current\""},
                "b": {"type": "string", "description": "The same for the second reader"}
            }, "required": ["a", "b"]}),
            |v, args| {
                let a = calls_from(v, args["a"].as_str().ok_or("a is required")?)?;
                let b = calls_from(v, args["b"].as_str().ok_or("b is required")?)?;
                Ok(compare(&a, &b))
            },
        )
        .read_only()
        .hidden()
        .describe(
            "Agreement between two readers' marker calls, matched by object id: per marker \
             agreement, Cohen's kappa and positive rates, and class agreement.",
        ),
    );

    // ---- lens ----
    r.add(
        Command::new("view.lens", "Channel lens", Menu::View, |v| {
            let on = v.layer_visible(Layer::Lens);
            v.set_layer_visible(Layer::Lens, !on);
        })
        .shortcut(Modifiers::NONE, Key::K)
        .describe(
            "Show or hide the channel lens: a magnifier under the pointer that shows other \
             channels of the same image.",
        ),
    );
    r.add(
        Command::with_args(
            "lens.set",
            "Set lens",
            Menu::View,
            json!({"type": "object", "properties": {
                "on": {"type": "boolean"},
                "magnification": {"type": "number", "description": "1, 2, 4 or 8 (times the view's zoom)"},
                "radius": {"type": "number", "description": "Radius on screen, in points (40 to 400)"},
                "channels": {"type": "array", "items": {"type": ["integer", "string"]}, "description": "Channels shown in the lens (names or indices); empty for the same as the view"},
                "center": {"type": ["array", "null"], "items": {"type": "number"}, "description": "Pin the lens at [x, y] slide pixels; null to follow the pointer"},
                "outlines": {"type": "boolean", "description": "Draw detection outlines inside the lens (default true)"}
            }}),
            |v, args| v.set_lens(args),
        )
        .needs_slide()
        .hidden()
        .describe("Turn the lens on or off, set its magnification, size and channels, and pin it to a point."),
    );
    r.add(
        Command::with_args(
            "lens.state",
            "Lens state",
            Menu::View,
            json!({"type": "object", "properties": {}}),
            |v, _| Ok(v.lens()),
        )
        .read_only()
        .hidden()
        .describe("The lens's settings and the slide region under it."),
    );
    r.add(
        Command::with_args(
            "lens.stats",
            "Cells under the lens",
            Menu::View,
            json!({"type": "object", "properties": {}}),
            |v, _| lens_stats(v),
        )
        .needs_slide()
        .read_only()
        .hidden()
        .describe("Cells under the lens by class and positive marker."),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_measurement_prefers_cell_mean() {
        let cols: Vec<String> = [
            "Nucleus: CD3 mean",
            "Cell: CD3 mean",
            "Membrane: CD8 mean",
            "Cell: CD8 std",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        assert_eq!(default_measurement(&cols, "CD3").unwrap(), "Cell: CD3 mean");
        assert_eq!(
            default_measurement(&cols, "CD8").unwrap(),
            "Membrane: CD8 mean"
        );
        assert!(default_measurement(&cols, "CD20").is_none());
    }
}
