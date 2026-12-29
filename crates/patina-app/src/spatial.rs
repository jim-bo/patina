//! How the open slide's cells are arranged (`spatial.*`): how near those of
//! one class lie to those of another, which classes are neighbours more
//! often than chance, and cells in bands along an outline's border.
//! [`patina_core::spatial`] measures; one result is kept with the cells.

use std::collections::BTreeSet;

use patina_api::{Command, Extension, Layer, Menu, Registry, Value, Viewer, json};
use patina_core::spatial::groups::{self, Groups};
use patina_core::spatial::{self, Settings, Spatial};

/// The commands that change what is kept, and so make a step of undo.
pub const MEASURE: &str = "spatial.measure";
pub const REMOVE: &str = "spatial.remove";
const GROUP: &str = "spatial.group";
const UNGROUP: &str = "spatial.remove-groups";
pub const KEEPS: [&str; 4] = [MEASURE, REMOVE, GROUP, UNGROUP];

pub struct SpatialCommands;

/// Read settings from a command's arguments, or say what is wrong with them.
pub fn settings(args: &Value) -> Result<Settings, String> {
    let given = if args.is_null() {
        json!({})
    } else {
        args.clone()
    };
    let mut s: Settings = serde_json::from_value(given).map_err(|e| e.to_string())?;
    for name in [&mut s.from, &mut s.to, &mut s.within, &mut s.border] {
        *name = name.trim().to_owned();
    }
    s.check()?;
    Ok(s)
}

/// The same for groups by neighbourhood.
pub fn group_settings(args: &Value) -> Result<groups::Settings, String> {
    let given = if args.is_null() {
        json!({})
    } else {
        args.clone()
    };
    let mut s: groups::Settings = serde_json::from_value(given).map_err(|e| e.to_string())?;
    s.within = s.within.trim().to_owned();
    s.check()?;
    Ok(s)
}

/// Name the classes there are when one was asked for that isn't.
fn known(v: &dyn Viewer, s: &Settings) -> Result<(), String> {
    let d = v.detections().ok_or("no slide open")?;
    let name = |c: Option<&str>| match c {
        None | Some("") => spatial::UNCLASSIFIED.to_owned(),
        Some(c) => c.to_owned(),
    };
    let there: BTreeSet<String> = d.items().iter().map(|c| name(c.class.as_deref())).collect();
    for c in [&s.from, &s.to] {
        if !c.is_empty() && !there.contains(c) {
            let there: Vec<String> = there.into_iter().collect();
            return Err(format!(
                "no cells on this slide are classed as {c}; the classes are {}",
                there.join(", ")
            ));
        }
    }
    Ok(())
}

fn measure(v: &mut dyn Viewer, args: &Value) -> Result<Value, String> {
    let s = settings(args)?;
    known(v, &s)?;
    let mpp = v.slide_info().and_then(|i| i.microns_per_pixel);
    let drawn = v.annotations().ok_or("no slide open")?.all();
    let d = v.detections().ok_or("no slide open")?;
    let mut m = spatial::measure(d, drawn, mpp, &s)
        .map_err(|e| format!("this slide can't be measured: {e}"))?;
    m.result.author = Some(v.actor());
    m.result.created = now(v);
    let out = spatial::describe(&m.result, true);
    spatial::keep(v.detections_mut().ok_or("no slide open")?, m);
    Ok(out)
}

fn group(v: &mut dyn Viewer, args: &Value) -> Result<Value, String> {
    let s = group_settings(args)?;
    let mpp = v.slide_info().ok_or("no slide open")?.microns_per_pixel;
    let name = v.slide_name().unwrap_or_default();
    let drawn = v.annotations().ok_or("no slide open")?.all();
    let d = v.detections().ok_or("no slide open")?;
    let (mut r, each) = groups::group(d, drawn, mpp, &s)
        .map_err(|e| format!("this slide's cells can't be grouped: {e}"))?;
    if r.learned_on.is_none() {
        r.model.learned_on = name;
    }
    r.author = Some(v.actor());
    r.created = now(v);
    let out = groups::describe(&r, true);
    groups::keep(v.detections_mut().ok_or("no slide open")?, (r, each));
    // Colours that nobody sees would look like a failure.
    v.set_layer_visible(Layer::Detections, true);
    v.set_layer_visible(Layer::DetectionFill, true);
    Ok(out)
}

fn now(v: &dyn Viewer) -> Option<String> {
    let now = v.now();
    #[cfg(target_arch = "wasm32")]
    let now = now.or_else(|| js_sys::Date::new_0().to_iso_string().as_string());
    now
}

/// The groups kept with the cells, and whether they still describe them.
fn grouped(v: &dyn Viewer) -> Result<Option<(&Groups, bool)>, String> {
    let d = v.detections().ok_or("no slide open")?;
    let drawn = v.annotations().ok_or("no slide open")?.all();
    let r = d.explore.groups.as_ref();
    Ok(r.map(|r| (r, r.is_current(d, drawn))))
}

/// The result kept with the cells, and whether it still describes them.
fn kept(v: &dyn Viewer) -> Result<Option<(&Spatial, bool)>, String> {
    let d = v.detections().ok_or("no slide open")?;
    let drawn = v.annotations().ok_or("no slide open")?.all();
    let r = d.explore.spatial.as_ref();
    Ok(r.map(|r| (r, r.is_current(d, drawn))))
}

const NOTHING: &str = "no distances have been measured on this slide";

impl Extension for SpatialCommands {
    fn name(&self) -> &'static str {
        "spatial"
    }

    fn register(&self, r: &mut Registry) {
        r.add(
            Command::with_args(
                MEASURE,
                "Measure distances between cells",
                Menu::Analyze,
                json!({"type": "object", "properties": spatial::schema()}),
                measure,
            )
            .needs_slide()
            .requires(patina_core::Action::Annotate)
            .hidden()
            .describe(
                "Measure how the slide's cells are arranged, by their classes. pair: the distance from each cell of one class to the nearest of another (quartiles and mean in µm), the percent with one within the radius, and the mean number there. contacts: for every two classes, how many pairs of cells are neighbours, and ratio, how many times more than if the same cells had their classes dealt out at random; z is large on any slide with many cells, so report ratio. curves: the same from 5% of curve_um to all of it (at_um): g is G-cross in percent and g_chance what dealing the classes out gives, ripley the edge-corrected cross-K and L (l; compare with l_chance, not with an even field), times_chance the pairs up to that distance against chance, around the co-occurrence of each class with from. bands: cells of each class and cells per mm² at distances from an outline's border, negative inside. Read notes, and tell the person: they say why a density is missing. The classes are a model's or a threshold's unless checked says otherwise. The result is kept with the cells, replaces the one before, adds each cell's distances as measurements to plot or colour by, and can be undone.",
            ),
        );
        r.add(
            Command::with_args(
                "spatial.get",
                "Distances between cells",
                Menu::Analyze,
                json!({"type": "object", "properties": {
                    "csv": {"type": "boolean", "description": "Give the method and the numbers as CSV text"}
                }}),
                |v, args| {
                    let Some((r, current)) = kept(v)? else {
                        return Ok(json!({"measured": false}));
                    };
                    if args["csv"] == true {
                        return Ok(json!({"csv": r.csv(current), "current": current}));
                    }
                    Ok(spatial::describe(r, current))
                },
            )
            .needs_slide()
            .read_only()
            .hidden()
            .describe(
                "The last result of spatial.measure on this slide, with its settings, or measured: false. current is false when the cells, their classes or the outlines have changed since: measure again before using it.",
            ),
        );
        r.add(
            Command::new(
                REMOVE,
                "Remove distances between cells",
                Menu::Analyze,
                |v| {
                    if let Some(d) = v.detections_mut() {
                        spatial::remove(d);
                    }
                },
            )
            .needs_slide()
            .requires(patina_core::Action::Annotate)
            .hidden()
            .describe("Take the result of spatial.measure and its measurements off the slide's cells. The cells stay, and Undo brings it back."),
        );
        r.add(
            Command::with_args(
                "spatial.export",
                "Export distances between cells…",
                Menu::Analyze,
                json!({"type": "object", "properties": {
                    "path": {"type": "string", "description": "Where to write CSV. Without it, a file dialog opens."}
                }}),
                |v, args| {
                    let (r, current) = kept(v)?.ok_or(NOTHING)?;
                    let Some(path) = args["path"].as_str() else {
                        v.request_analysis_dialog("export-spatial");
                        return Ok(Value::Null);
                    };
                    // Spreadsheets read a file as UTF-8 only with the mark in front.
                    std::fs::write(path, format!("\u{feff}{}", r.csv(current)))
                        .map_err(|e| format!("{path}: {e}"))?;
                    Ok(json!({"path": path, "current": current}))
                },
            )
            .needs_slide()
            .read_only()
            .describe("Write the last result of spatial.measure as CSV, with what found the cells, the settings, gates and versions."),
        );
        r.add(
            Command::with_args(
                GROUP,
                "Group cells by neighbourhood",
                Menu::Analyze,
                json!({"type": "object", "properties": groups::schema()}),
                group,
            )
            .needs_slide()
            .requires(patina_core::Action::Annotate)
            .hidden()
            .describe(
                "Put the slide's cells in groups by who their neighbours are (cellular neighbourhoods): each cell is described by the classes of the cells nearest to it, itself among them, and k-means puts alike surroundings together. groups: for each, the cells in it, their percent, and around, the percent of each class among the cells near them; the names say what is most common there, and are no diagnosis: suggest what a group may be, and let a person look. The number of groups is a choice, not a finding. To compare slides, give the model of one result as like on the next, or use clinical.count-cells with groups for a whole project. The result is kept with the cells, replaces the one before, colours the cells and adds each one's group as a measurement, and can be undone.",
            ),
        );
        r.add(
            Command::with_args(
                "spatial.groups",
                "Neighbourhood groups",
                Menu::Analyze,
                json!({"type": "object", "properties": {
                    "csv": {"type": "boolean", "description": "Give the method and the numbers as CSV text"}
                }}),
                |v, args| {
                    let Some((r, current)) = grouped(v)? else {
                        return Ok(json!({"grouped": false}));
                    };
                    if args["csv"] == true {
                        return Ok(json!({"csv": r.csv(current), "current": current}));
                    }
                    Ok(groups::describe(r, current))
                },
            )
            .needs_slide()
            .read_only()
            .hidden()
            .describe(
                "The last result of spatial.group on this slide, or grouped: false. current is false when the cells, their classes or the outlines have changed since: group again before using it.",
            ),
        );
        r.add(
            Command::new(
                UNGROUP,
                "Remove neighbourhood groups",
                Menu::Analyze,
                |v| {
                    if let Some(d) = v.detections_mut() {
                        groups::remove(d);
                    }
                },
            )
            .needs_slide()
            .requires(patina_core::Action::Annotate)
            .hidden()
            .describe("Take the groups of spatial.group off the slide's cells. The cells stay, and Undo brings the groups back."),
        );
        r.add(
            Command::with_args(
                "spatial.export-groups",
                "Export neighbourhood groups…",
                Menu::Analyze,
                json!({"type": "object", "properties": {
                    "path": {"type": "string", "description": "Where to write CSV. Without it, a file dialog opens."}
                }}),
                |v, args| {
                    let (r, current) =
                        grouped(v)?.ok_or("the cells of this slide have not been grouped")?;
                    let Some(path) = args["path"].as_str() else {
                        v.request_analysis_dialog("export-groups");
                        return Ok(Value::Null);
                    };
                    std::fs::write(path, format!("\u{feff}{}", r.csv(current)))
                        .map_err(|e| format!("{path}: {e}"))?;
                    Ok(json!({"path": path, "current": current}))
                },
            )
            .needs_slide()
            .read_only()
            .describe("Write the groups of spatial.group as CSV: how many cells each has and what is around them, with the settings, gates and versions."),
        );
    }
}
