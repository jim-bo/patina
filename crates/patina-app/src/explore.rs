//! Explore (Phase 8): the cell selection, scopes, populations, linked
//! plots, embeddings and density maps, as registry commands.
//!
//! The data work is in `patina_core::explore`. These commands put it on the
//! registry, so the Explore panel, the slide, `--automation` scripts and
//! agents (MCP) share one path: a lasso on a plot is a `selection.set` call
//! with a `lasso` query, exactly as an agent would send it.

use patina_api::{Command, Layer, Menu, Registry, Value, Viewer, json};
use patina_core::Shape;
use patina_core::detection::{Detections, uuid_for};
use patina_core::explore::{
    CellQuery, CellSet, DensityLayer, DensityMeasure, EmbeddingInfo, EmbeddingJob, ExploreState,
    Matrix, PlotKind, PlotSpec, Population, SetOp, UmapParams, class_means, density_map, histogram,
    standardized, summarize,
};
use patina_core::slide_cells::{Looked, looked_in};

/// UMAP of more cells than this runs on a worker thread.
pub const BACKGROUND_CELLS: usize = 5_000;

/// The `explore.*`, `select.*`, `stats.*`, `population.*`, `embedding.*`
/// and `density.*` commands.
pub struct ExploreCommands;

impl patina_api::Extension for ExploreCommands {
    fn name(&self) -> &'static str {
        "explore"
    }

    fn register(&self, r: &mut Registry) {
        register(r);
    }
}

/// Colours for new populations: distinct on dark and light slides, and
/// apart from the yellow of the selection.
pub const POPULATION_COLORS: [[u8; 3]; 8] = [
    [0, 200, 220],
    [240, 90, 160],
    [120, 220, 90],
    [255, 140, 50],
    [160, 120, 255],
    [70, 140, 255],
    [230, 70, 70],
    [200, 200, 200],
];

// ---- queries and scopes ----

const QUERY_PROPS: &str = r#"{
  "query": {"type": "object", "description": "A cell query, tagged by kind: all; ids {ids}; range {column, min, max}; class {class}; polygon {points}; rect {rect: [x0, y0, x1, y1]}; circle {center, radius}; lasso {x, y, points} (a polygon in measurement units on a scatter of columns x and y); population {name}; and/or {of: [queries]}; not {of: query}. Slide coordinates are level-0 pixels."},
  "scope": {"description": "slide, view (the cells on screen), lens (the cells under the channel lens), selection, annotation (the selected area annotations), or {\"annotation\": id} or {\"population\": name}"},
  "ids": {"type": "array", "description": "Detection ids (numbers, or the UUIDs of the CSV and GeoJSON exports)"},
  "indices": {"type": "array", "items": {"type": "integer"}, "description": "Rows of the measurement table, from 0"},
  "column": {"type": "string", "description": "A measurement, with min and/or max"},
  "min": {"type": "number"},
  "max": {"type": "number"},
  "class": {"type": "string", "description": "Cells of this class (\"\" for unclassified)"},
  "population": {"type": "string", "description": "Cells of a saved population"},
  "polygon": {"type": "array", "description": "[[x, y], ...] in level-0 slide pixels"},
  "rect": {"type": "array", "description": "[x, y, width, height] in level-0 slide pixels"},
  "circle": {"type": "object", "description": "{center: [x, y], radius} in level-0 slide pixels"},
  "lasso": {"type": "object", "description": "{x: column, y: column, points: [[x, y], ...]} in measurement units"},
  "annotation": {"type": "string", "description": "Cells inside this area annotation"}
}"#;

fn props(extra: Value) -> Value {
    let mut p: Value = serde_json::from_str(QUERY_PROPS).expect("query schema");
    if let (Some(p), Some(e)) = (p.as_object_mut(), extra.as_object()) {
        for (k, v) in e {
            p.insert(k.clone(), v.clone());
        }
    }
    json!({"type": "object", "properties": p})
}

fn need(v: &dyn Viewer) -> Result<&Detections, String> {
    let d = v.detections().ok_or("no slide open")?;
    if d.is_empty() {
        return Err("no detections: run Analyze > Detect cells first".into());
    }
    Ok(d)
}

/// The cells of an area shape, holes included, as a query.
fn shape_query(shape: &Shape) -> Result<CellQuery, String> {
    let mp = shape
        .to_multi_polygon()
        .ok_or("that annotation is not an area")?;
    let ring =
        |r: &geo::LineString<f64>| -> Vec<[f64; 2]> { r.0.iter().map(|c| [c.x, c.y]).collect() };
    let parts: Vec<CellQuery> = mp
        .iter()
        .map(|p| {
            let outer = CellQuery::Polygon {
                points: ring(p.exterior()),
            };
            if p.interiors().is_empty() {
                outer
            } else {
                CellQuery::And {
                    of: std::iter::once(outer)
                        .chain(p.interiors().iter().map(|h| CellQuery::Not {
                            of: Box::new(CellQuery::Polygon { points: ring(h) }),
                        }))
                        .collect(),
                }
            }
        })
        .collect();
    Ok(match parts.len() {
        0 => return Err("that annotation has no area".into()),
        1 => parts.into_iter().next().expect("one part"),
        _ => CellQuery::Or { of: parts },
    })
}

fn annotation_query(v: &dyn Viewer, id: Option<&str>) -> Result<CellQuery, String> {
    let anns = v.annotations().ok_or("no slide open")?;
    let shapes: Vec<&Shape> = match id {
        Some(id) => vec![
            &anns
                .get(id)
                .ok_or_else(|| format!("no annotation {id}"))?
                .shape,
        ],
        None => anns
            .selected()
            .filter(|a| a.shape.is_area())
            .map(|a| &a.shape)
            .collect(),
    };
    if shapes.is_empty() {
        return Err("select an area annotation first".into());
    }
    let qs = shapes
        .into_iter()
        .map(shape_query)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(if qs.len() == 1 {
        qs.into_iter().next().expect("one")
    } else {
        CellQuery::Or { of: qs }
    })
}

/// A scope as a query: `slide`, `view`, `lens`, `selection`, `annotation`
/// (the selected area annotations), `{"annotation": id}` or
/// `{"population": name}`.
pub fn scope_query(v: &dyn Viewer, scope: &Value) -> Result<CellQuery, String> {
    if let Some(id) = scope["annotation"].as_str() {
        return annotation_query(v, Some(id));
    }
    if let Some(name) = scope["population"].as_str() {
        return Ok(CellQuery::Population { name: name.into() });
    }
    match scope.as_str().unwrap_or("slide") {
        "slide" | "all" => Ok(CellQuery::All),
        "view" => {
            let vp = v.viewport().ok_or("no slide open")?;
            let r = vp.slide_rect_under(v.clear_canvas(), v.canvas());
            Ok(CellQuery::Rect {
                rect: [r.min.x, r.min.y, r.max.x, r.max.y],
            })
        }
        "lens" => {
            let l = v.lens();
            if l["on"] != true {
                return Err("the lens is off: turn it on with View > Channel lens".into());
            }
            let c = l["center"]
                .as_array()
                .and_then(|c| Some([c.first()?.as_f64()?, c.get(1)?.as_f64()?]))
                .ok_or("the lens is not over the slide yet")?;
            let radius = l["radius_slide_px"]
                .as_f64()
                .ok_or("the lens has no size yet")?;
            Ok(CellQuery::Circle { center: c, radius })
        }
        "selection" => {
            let d = v.detections().ok_or("no slide open")?;
            Ok(CellQuery::Ids {
                ids: d
                    .cell_selection()
                    .iter()
                    .filter_map(|i| d.get(i).map(|x| x.id))
                    .collect(),
            })
        }
        "annotation" => annotation_query(v, None),
        o => Err(format!(
            "unknown scope {o:?}: use slide, view, lens, selection, annotation, \
             {{\"annotation\": id}} or {{\"population\": name}}"
        )),
    }
}

fn points(v: &Value) -> Result<Vec<[f64; 2]>, String> {
    v.as_array()
        .ok_or("points: use [[x, y], ...]")?
        .iter()
        .map(|p| {
            (|| Some([p.get(0)?.as_f64()?, p.get(1)?.as_f64()?]))()
                .ok_or_else(|| "points: use [[x, y], ...]".to_owned())
        })
        .collect()
}

fn parse_id(d: &Detections, v: &Value) -> Option<u64> {
    if let Some(n) = v.as_u64() {
        return Some(n);
    }
    let s = v.as_str()?;
    if let Ok(n) = s.parse::<u64>() {
        return Some(n);
    }
    // The UUIDs of the exports end in the id as 12 hex digits.
    let tail = s.rsplit('-').next()?;
    let n = u64::from_str_radix(tail, 16).ok()?;
    (uuid_for(n) == s || d.items().iter().any(|x| x.id == n)).then_some(n)
}

/// What a count of the cells in `set` needs said beside it: the cautions of
/// the runs that found them, and how much of the outline was looked in.
fn how_sure(v: &dyn Viewer, d: &Detections, set: &CellSet, args: &Value, out: &mut Value) {
    let ids: std::collections::HashSet<u64> =
        set.iter().filter_map(|i| d.get(i).map(|x| x.id)).collect();
    let cautions = patina_core::analysis::cautions_behind(d, |x| ids.contains(&x.id));
    out["cautions"] = json!(cautions);
    // What the classes among them were made from.
    let classes: std::collections::HashSet<&str> = set
        .iter()
        .filter_map(|i| d.get(i)?.class.as_deref())
        .collect();
    let has = |c: &Option<String>| c.as_deref().is_some_and(|c| classes.contains(c));
    out["classified_by"] = d
        .classified()
        .iter()
        .filter(|r| !r.cells.is_empty() && (has(&r.above) || has(&r.below)))
        .map(|r| {
            json!({
                "measurement": r.measurement,
                "threshold": r.threshold,
                "above": r.above,
                "below": r.below,
            })
        })
        .collect();
    let scope = &args["scope"];
    let (Some(drawn), Some(info)) = (v.annotations(), v.slide_info()) else {
        return;
    };
    let area = match scope["annotation"].as_str() {
        Some(id) => drawn.get(id),
        None if scope == "annotation" => {
            let mut of = drawn.selected();
            of.next().filter(|_| of.next().is_none())
        }
        None => return,
    };
    let size = [info.width() as f64, info.height() as f64];
    let looked = area.and_then(|a| looked_in(d, drawn.all(), a, size));
    out["looked_in"] = match looked {
        None => Value::Null,
        Some(Looked::All) => json!("all"),
        Some(Looked::Nowhere) => json!("nowhere"),
        Some(Looked::Unsure) => json!("unsure"),
        Some(Looked::Part(share)) => {
            out["looked_in_share"] = json!(share);
            json!("part")
        }
    };
}

/// The query in a command's arguments. Several criteria are combined with
/// "and"; none means every cell.
pub fn query_arg(v: &dyn Viewer, args: &Value) -> Result<CellQuery, String> {
    let mut of = Vec::new();
    if !args["query"].is_null() {
        let mut q = args["query"].clone();
        // A bare {column, min, max} is a range.
        if q.get("kind").is_none() && q.get("column").is_some() {
            q["kind"] = json!("range");
        }
        of.push(serde_json::from_value(q).map_err(|e| format!("query: {e}"))?);
    }
    if !args["scope"].is_null() {
        of.push(scope_query(v, &args["scope"])?);
    }
    if let Some(a) = args["ids"].as_array() {
        let d = v.detections().ok_or("no slide open")?;
        let ids = a
            .iter()
            .map(|x| parse_id(d, x).ok_or_else(|| format!("not a detection id: {x}")))
            .collect::<Result<Vec<_>, _>>()?;
        of.push(CellQuery::Ids { ids });
    }
    if let Some(a) = args["indices"].as_array() {
        let d = v.detections().ok_or("no slide open")?;
        let ids = a
            .iter()
            .map(|x| {
                x.as_u64()
                    .and_then(|i| d.get(i as usize))
                    .map(|x| x.id)
                    .ok_or_else(|| format!("no row {x}"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        of.push(CellQuery::Ids { ids });
    }
    if let Some(c) = args["column"].as_str() {
        of.push(CellQuery::Range {
            column: c.into(),
            min: args["min"].as_f64(),
            max: args["max"].as_f64(),
        });
    }
    if let Some(c) = args["class"].as_str() {
        of.push(CellQuery::Class { class: c.into() });
    }
    if let Some(p) = args["population"].as_str() {
        of.push(CellQuery::Population { name: p.into() });
    }
    if !args["polygon"].is_null() {
        of.push(CellQuery::Polygon {
            points: points(&args["polygon"])?,
        });
    }
    if let Some(r) = args["rect"].as_array() {
        let r: Vec<f64> = r.iter().filter_map(Value::as_f64).collect();
        if r.len() != 4 {
            return Err("rect: use [x, y, width, height] in slide pixels".into());
        }
        of.push(CellQuery::Rect {
            rect: [r[0], r[1], r[0] + r[2], r[1] + r[3]],
        });
    }
    if args["circle"].is_object() {
        let c = &args["circle"];
        let p = points(&json!([c["center"]]))?;
        of.push(CellQuery::Circle {
            center: p[0],
            radius: c["radius"].as_f64().ok_or("circle: radius is required")?,
        });
    }
    if args["lasso"].is_object() {
        let l = &args["lasso"];
        of.push(CellQuery::Lasso {
            x: l["x"].as_str().ok_or("lasso: x column is required")?.into(),
            y: l["y"].as_str().ok_or("lasso: y column is required")?.into(),
            points: points(&l["points"])?,
        });
    }
    if let Some(a) = args["annotation"].as_str() {
        of.push(annotation_query(v, Some(a))?);
    }
    Ok(match of.len() {
        0 => CellQuery::All,
        1 => of.into_iter().next().expect("one"),
        _ => CellQuery::And { of },
    })
}

fn eval(d: &Detections, q: &CellQuery) -> Result<CellSet, String> {
    q.eval(d, &d.explore.populations)
}

/// Apply `set` to the cell selection with `op`.
fn select(v: &mut dyn Viewer, set: &CellSet, op: SetOp) -> Result<usize, String> {
    let d = v.detections_mut().ok_or("no slide open")?;
    let mut cur = d.cell_selection().clone();
    cur.apply(set, op);
    let n = cur.count();
    // The single selected detection (the table's current row) follows a
    // one-cell selection.
    if n == 1 {
        d.select(cur.iter().next());
    }
    d.set_cell_selection(cur);
    Ok(n)
}

/// Select the cells of `query` with `op`, as the plots and the slide do.
pub fn select_query(v: &mut dyn Viewer, q: &CellQuery, op: SetOp) -> Result<usize, String> {
    let set = eval(need(v)?, q)?;
    select(v, &set, op)
}

fn op_arg(args: &Value) -> Result<SetOp, String> {
    args["op"].as_str().map_or(Ok(SetOp::Set), SetOp::parse)
}

/// Columns named in `args[key]`: exact names, or patterns with `*`. None
/// given means `default`.
fn columns_arg(
    d: &Detections,
    args: &Value,
    key: &str,
    default: Vec<usize>,
) -> Result<Vec<usize>, String> {
    let Some(a) = args[key].as_array() else {
        return Ok(default);
    };
    let mut out = Vec::new();
    for n in a.iter().filter_map(Value::as_str) {
        if n.contains('*') {
            let parts: Vec<&str> = n.split('*').collect();
            let hits: Vec<usize> = (0..d.columns().len())
                .filter(|&c| glob(parts.as_slice(), &d.columns()[c]))
                .collect();
            if hits.is_empty() {
                return Err(format!("no measurement matches {n:?}"));
            }
            out.extend(hits);
        } else {
            out.push(
                d.column_index(n)
                    .ok_or_else(|| format!("no measurement named {n:?}"))?,
            );
        }
    }
    Ok(out)
}

fn glob(parts: &[&str], s: &str) -> bool {
    let mut rest = s;
    for (k, p) in parts.iter().enumerate() {
        if k == 0 {
            if !rest.starts_with(p) {
                return false;
            }
            rest = &rest[p.len()..];
        } else if k == parts.len() - 1 {
            return rest.ends_with(p);
        } else {
            match rest.find(p) {
                Some(i) => rest = &rest[i + p.len()..],
                None => return false,
            }
        }
    }
    rest.is_empty() || parts.len() > 1
}

/// The measurements an embedding uses by default: the cell means of a
/// multiplex slide, else the nucleus means, else every measurement that is
/// not itself an embedding.
pub fn default_inputs(d: &Detections) -> Vec<usize> {
    let embedded: Vec<&String> = d
        .explore
        .embeddings
        .iter()
        .flat_map(|e| &e.columns)
        .chain(d.explore.spatial.iter().flat_map(|s| &s.columns))
        .collect();
    let embedded: Vec<&str> = embedded
        .into_iter()
        .map(String::as_str)
        .chain([patina_core::spatial::groups::COLUMN])
        .collect();
    let cols = d.columns();
    for prefix in ["Cell: ", "Nucleus: "] {
        let hits: Vec<usize> = (0..cols.len())
            .filter(|&c| cols[c].starts_with(prefix) && cols[c].ends_with(" mean"))
            .collect();
        if hits.len() >= 2 {
            return hits;
        }
    }
    (0..cols.len())
        .filter(|&c| !embedded.contains(&cols[c].as_str()))
        .collect()
}

fn next_color(d: &Detections) -> [u8; 3] {
    POPULATION_COLORS[d.explore.populations.len() % POPULATION_COLORS.len()]
}

fn color_arg(v: &Value) -> Result<Option<[u8; 3]>, String> {
    let Some(s) = v.as_str() else {
        return Ok(None);
    };
    let h = s.trim_start_matches('#');
    if h.len() != 6 {
        return Err(format!("color {s:?}: use RRGGBB"));
    }
    let p = |i: usize| {
        u8::from_str_radix(&h[i..i + 2], 16).map_err(|_| format!("color {s:?}: use RRGGBB"))
    };
    Ok(Some([p(0)?, p(2)?, p(4)?]))
}

fn population_json(d: &Detections, p: &Population) -> Value {
    let present = CellQuery::Population {
        name: p.name.clone(),
    }
    .eval(d, &d.explore.populations)
    .map_or(0, |s| s.count());
    json!({
        "name": p.name,
        "color": format!("{:02x}{:02x}{:02x}", p.color[0], p.color[1], p.color[2]),
        "cells": present,
        "saved_ids": p.ids.len(),
        "query": p.query.as_ref().map(CellQuery::describe),
        "author": p.author,
        "created": p.created,
    })
}

fn selection_json(d: &Detections, limit: usize) -> Value {
    let sel = d.cell_selection();
    let ids: Vec<String> = sel
        .iter()
        .take(limit)
        .filter_map(|i| d.get(i).map(|x| uuid_for(x.id)))
        .collect();
    let indices: Vec<usize> = sel.iter().take(limit).collect();
    let mut b = [
        f32::INFINITY,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::NEG_INFINITY,
    ];
    for i in sel.iter() {
        let c = d.centroid(i);
        b = [
            b[0].min(c[0]),
            b[1].min(c[1]),
            b[2].max(c[0]),
            b[3].max(c[1]),
        ];
    }
    json!({
        "count": sel.count(),
        "total": d.len(),
        "indices": indices,
        "ids": ids,
        "bounds": (sel.count() > 0).then_some(b),
        "classes": patina_core::explore::class_counts(d, sel),
    })
}

/// Centre the view on the selection's centroids.
fn center_on_selection(v: &mut dyn Viewer) {
    let Some(d) = v.detections() else { return };
    let sel = d.cell_selection();
    if sel.is_empty() {
        return;
    }
    let (mut sx, mut sy) = (0.0f64, 0.0f64);
    for i in sel.iter() {
        let c = d.centroid(i);
        sx += f64::from(c[0]);
        sy += f64::from(c[1]);
    }
    let n = sel.count() as f64;
    v.look_at(patina_core::Vec2::new(sx / n, sy / n));
}

fn show_panel(v: &mut dyn Viewer) {
    v.set_layer_visible(Layer::ExplorePanel, true);
}

fn explore_mut(v: &mut dyn Viewer) -> Result<&mut patina_core::explore::ExploreState, String> {
    v.explore_mut().ok_or_else(|| "no slide open".to_owned())
}

// ---- density maps ----

fn measure_arg(s: Option<&str>) -> Result<DensityMeasure, String> {
    match s.unwrap_or("count") {
        "count" | "density" => Ok(DensityMeasure::Count),
        "percent_positive" | "percent-positive" | "percent" => Ok(DensityMeasure::PercentPositive),
        o => Err(format!("measure {o:?}: use count or percent_positive")),
    }
}

/// Build (or rebuild) a density layer's raster from its queries.
fn compute_density(v: &dyn Viewer, layer: &mut DensityLayer) -> Result<(), String> {
    let d = need(v)?;
    let info = v.slide_info().ok_or("no slide open")?;
    let mpp = info.microns_per_pixel;
    let radius_px = match mpp {
        Some(m) if m > 0.0 => layer.radius_um / m,
        // No pixel size: treat the radius as pixels.
        _ => layer.radius_um,
    };
    let cells = eval(d, &layer.cells)?;
    let positive = layer.positive.as_ref().map(|q| eval(d, q)).transpose()?;
    layer.map = density_map(
        d,
        &cells,
        positive.as_ref(),
        [info.width() as f64, info.height() as f64],
        radius_px,
        layer.measure,
        mpp,
    )?;
    Ok(())
}

fn density_json(l: &DensityLayer) -> Value {
    json!({
        "id": l.id,
        "name": l.name,
        "cells": l.cells.describe(),
        "positive": l.positive.as_ref().map(CellQuery::describe),
        "measure": l.measure,
        "radius_um": l.radius_um,
        "visible": l.visible,
        "opacity": l.opacity,
        "max": l.map.max,
        "units": l.map.units,
        "peak": l.map.peak(),
        "raster": [l.map.width, l.map.height],
        "raster_pixel": l.map.pixel,
    })
}

// ---- commands ----

#[allow(clippy::too_many_lines)]
fn register(r: &mut Registry) {
    r.add(
        Command::new("explore.panel", "Explore panel", Menu::Analyze, |v| {
            let on = v.layer_visible(Layer::ExplorePanel);
            v.set_layer_visible(Layer::ExplorePanel, !on);
        })
        .describe(
            "Show or hide the Explore panel: the cell selection, populations, linked plots, \
             embeddings and density maps.",
        ),
    );
    r.add(
        Command::new("view.density-maps", "Show density maps", Menu::View, |v| {
            let on = v.layer_visible(Layer::DensityMaps);
            v.set_layer_visible(Layer::DensityMaps, !on);
        })
        .describe("Show or hide the density maps over the slide."),
    );

    r.add(
        Command::with_args(
            "stats.scatter",
            "Scatter points",
            Menu::Analyze,
            json!({"type": "object", "required": ["x", "y"], "properties": {
                "x": {"type": "string", "description": "Measurement across"},
                "y": {"type": "string", "description": "Measurement up"},
                "max": {"type": "integer", "description": "Most points to return, evenly spread over the cells (default 6000, at most 50000)"}
            }}),
            |v, args| {
                let d = need(v)?;
                let col = |k: &str| {
                    let n = args[k].as_str().ok_or(format!("{k} is required"))?;
                    d.column_index(n).ok_or(format!("no measurement {n:?}"))
                };
                let (cx, cy) = (col("x")?, col("y")?);
                let max = args["max"].as_u64().unwrap_or(6000).clamp(1, 50_000) as usize;
                let n = d.len();
                let step = n.div_ceil(max).max(1);
                let sel = d.cell_selection();
                let mut classes: Vec<String> = Vec::new();
                let (mut xs, mut ys, mut cl, mut picked) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
                for (k, i) in (0..n).step_by(step).enumerate() {
                    let (x, y) = (d.value(i, cx), d.value(i, cy));
                    xs.push(if x.is_finite() { Value::from(x) } else { Value::Null });
                    ys.push(if y.is_finite() { Value::from(y) } else { Value::Null });
                    let c = d.get(i).and_then(|x| x.class.clone()).unwrap_or_default();
                    let at = classes.iter().position(|k| *k == c).unwrap_or_else(|| {
                        classes.push(c);
                        classes.len() - 1
                    });
                    cl.push(at);
                    if sel.len() == n && sel.contains(i) {
                        picked.push(k);
                    }
                }
                Ok(json!({
                    "x": xs, "y": ys, "class": cl, "classes": classes,
                    "selected": picked, "cells": n, "step": step,
                    "selected_cells": if sel.len() == n { sel.count() } else { 0 },
                }))
            },
        )
        .needs_slide()
        .read_only()
        .hidden()
        .describe(
            "Two measurements of an even sample of the cells, for drawing a scatter plot, with \
             each point's class and whether it is in the cell selection.",
        ),
    );
    r.add(
        Command::with_args(
            "detections.show-class",
            "Show a cell class",
            Menu::View,
            json!({"type": "object", "required": ["class"], "properties": {
                "class": {"type": "string", "description": "Class name; empty for cells with no class"},
                "shown": {"type": "boolean", "description": "Default: flip it"}
            }}),
            |v, args| {
                let c = args["class"].as_str().ok_or("class is required")?;
                let hidden = v.hidden_cell_classes().iter().any(|h| h == c);
                let shown = args["shown"].as_bool().unwrap_or(hidden);
                v.set_cell_class_shown(c, shown);
                Ok(json!({"class": c, "shown": shown, "hidden": v.hidden_cell_classes()}))
            },
        )
        .needs_slide()
        .hidden()
        .describe("Show or hide the cells of one class on the slide, as the layer legend does."),
    );

    // ---- selection ----
    r.add(
        Command::with_args(
            "selection.set",
            "Select cells",
            Menu::Analyze,
            props(json!({
                "op": {"type": "string", "enum": ["set", "add", "remove", "intersect"], "description": "How to combine with the current selection (default set)"},
                "center": {"type": "boolean", "description": "Centre the view on the selected cells"}
            })),
            |v, args| {
                let q = query_arg(v, args)?;
                let op = op_arg(args)?;
                let n = select_query(v, &q, op)?;
                if args["center"].as_bool() == Some(true) {
                    center_on_selection(v);
                }
                let total = v.detections().map_or(0, Detections::len);
                Ok(json!({"count": n, "total": total, "query": q.describe(), "op": op}))
            },
        )
        .needs_slide()
        .hidden()
        .describe(
            "Select cells by a query (measurement range, class, population, a shape on the slide, \
             a lasso on a scatter of two measurements, ids or a scope). The selection is shared \
             by the slide, the measurement table and every plot.",
        ),
    );
    r.add(
        Command::new(
            "selection.clear",
            "Clear cell selection",
            Menu::Analyze,
            |v| {
                if let Some(d) = v.detections_mut() {
                    let n = d.len();
                    d.set_cell_selection(CellSet::new(n));
                    d.select(None);
                }
            },
        )
        .needs_slide()
        .describe("Clear the cell selection."),
    );
    r.add(
        Command::new(
            "selection.invert",
            "Invert cell selection",
            Menu::Analyze,
            |v| {
                if let Some(d) = v.detections_mut() {
                    // One never set has no rows to turn over yet.
                    let mut s = d.cell_selection().clone();
                    s.resize(d.len());
                    d.set_cell_selection(s.complement());
                }
            },
        )
        .needs_slide()
        .describe("Select every cell that is not selected, and none that is."),
    );
    r.add(
        Command::with_args(
            "selection.get",
            "Cell selection",
            Menu::Analyze,
            json!({"type": "object", "properties": {
                "limit": {"type": "integer", "description": "Ids to return, at most 10000 (default 100)"}
            }}),
            |v, args| {
                let d = v.detections().ok_or("no slide open")?;
                let limit = args["limit"].as_u64().unwrap_or(100).min(10_000) as usize;
                Ok(selection_json(d, limit))
            },
        )
        .needs_slide()
        .read_only()
        .hidden()
        .describe("The selected cells: count, table rows, ids, bounds and class counts."),
    );

    // ---- statistics ----
    r.add(
        Command::with_args(
            "stats.summary",
            "Summarise cells",
            Menu::Analyze,
            props(json!({
                "columns": {"type": "array", "items": {"type": "string"}, "description": "Measurements (\"*\" matches any text); default all"},
                "group_by": {"type": "string", "enum": ["class"], "description": "Also give the statistics per class"}
            })),
            |v, args| {
                let q = query_arg(v, args)?;
                let d = need(v)?;
                let set = eval(d, &q)?;
                let cols = columns_arg(d, args, "columns", (0..d.columns().len()).collect())?;
                let mut out = summarize(d, &set, &cols, args["group_by"] == "class");
                out["scope"] = json!(q.describe());
                how_sure(v, d, &set, args, &mut out);
                Ok(out)
            },
        )
        .needs_slide()
        .read_only()
        .hidden()
        .describe(
            "Statistics of the cells in a scope (slide, view, lens, annotation, selection, \
             population or any query): count, class counts, and per measurement the mean, \
             standard deviation, quantiles, minimum and maximum, optionally per class. \
             cautions: why the runs that found these cells may have done badly. For an \
             annotation, looked_in: whether cells were looked for in all of it, part (with \
             the share), nowhere, or unsure; null when not known. classified_by: the \
             measurements and thresholds that classes among them were made from.",
        ),
    );
    r.add(
        Command::with_args(
            "stats.histogram",
            "Histogram of a measurement",
            Menu::Analyze,
            props(json!({
                "measurement": {"type": "string", "description": "The measurement to bin"},
                "bins": {"type": "integer", "description": "Default 40"},
                "range": {"type": "array", "description": "[min, max]; default the 0.5 to 99.5 percentiles"}
            })),
            |v, args| {
                let m = args["measurement"]
                    .as_str()
                    .ok_or("measurement is required")?
                    .to_owned();
                let q = query_arg(v, args)?;
                let d = need(v)?;
                let c = d
                    .column_index(&m)
                    .ok_or_else(|| format!("no measurement named {m:?}"))?;
                let set = eval(d, &q)?;
                let range = args["range"]
                    .as_array()
                    .and_then(|r| Some((r.first()?.as_f64()?, r.get(1)?.as_f64()?)));
                let bins = args["bins"].as_u64().unwrap_or(40) as usize;
                let h = histogram(d, &set, Some(d.cell_selection()), c, bins, range);
                Ok(json!({"scope": q.describe(), "histogram": h, "selected_label": "highlighted"}))
            },
        )
        .needs_slide()
        .read_only()
        .hidden()
        .describe(
            "A histogram of one measurement over a scope, with the selected cells counted \
             separately (highlighted).",
        ),
    );
    r.add(
        Command::with_args(
            "stats.class-means",
            "Class by measurement means",
            Menu::Analyze,
            props(json!({
                "columns": {"type": "array", "items": {"type": "string"}, "description": "Measurements; default the cell (or nucleus) means"}
            })),
            |v, args| {
                let q = query_arg(v, args)?;
                let d = need(v)?;
                let set = eval(d, &q)?;
                let cols = columns_arg(d, args, "columns", default_inputs(d))?;
                Ok(class_means(d, &set, &cols))
            },
        )
        .needs_slide()
        .read_only()
        .hidden()
        .describe(
            "Mean of each measurement per class over a scope, and the same as z-scores across \
             classes: the data of the heatmap plot.",
        ),
    );
    r.add(
        Command::with_args(
            "stats.open-plot",
            "Open a plot",
            Menu::Analyze,
            json!({"type": "object", "properties": {
                "kind": {"type": "string", "enum": ["histogram", "scatter", "heatmap"]},
                "x": {"type": "string", "description": "Histogram: the measurement. Scatter: the horizontal axis"},
                "y": {"type": "string", "description": "Scatter: the vertical axis"},
                "columns": {"type": "array", "items": {"type": "string"}, "description": "Heatmap: the measurements; default the cell means"},
                "log": {"type": "boolean", "description": "Log scale for counts or density (default: on for histograms)"}
            }, "required": ["kind"]}),
            |v, args| {
                let kind = PlotKind::parse(args["kind"].as_str().unwrap_or(""))?;
                let d = need(v)?;
                let cols = d.columns().to_vec();
                let check = |k: &str| -> Result<Option<String>, String> {
                    match args[k].as_str() {
                        Some(n) if cols.iter().any(|c| c == n) => Ok(Some(n.to_owned())),
                        Some(n) => Err(format!("no measurement named {n:?}")),
                        None => Ok(None),
                    }
                };
                let (mut x, mut y) = (check("x")?, check("y")?);
                let defaults = default_inputs(d);
                let pick = |k: usize| defaults.get(k).or(defaults.first()).map(|&c| cols[c].clone());
                match kind {
                    PlotKind::Histogram => x = x.or_else(|| pick(0)),
                    PlotKind::Scatter => {
                        x = x.or_else(|| pick(0));
                        y = y.or_else(|| pick(1));
                    }
                    PlotKind::Heatmap => {}
                }
                let columns: Vec<String> = args["columns"]
                    .as_array()
                    .map(|a| a.iter().filter_map(|c| c.as_str().map(str::to_owned)).collect())
                    .unwrap_or_default();
                // Marker intensities are skewed (most cells near background),
                // so histograms start on a log count axis.
                let log = args["log"]
                    .as_bool()
                    .unwrap_or(kind == PlotKind::Histogram);
                let ex = explore_mut(v)?;
                let id = ex.next_id();
                ex.plots.push(PlotSpec {
                    id,
                    kind,
                    x,
                    y,
                    columns,
                    log,
                });
                let plot = ex.plots.last().cloned();
                show_panel(v);
                Ok(json!({"id": id, "plot": plot}))
            },
        )
        .needs_slide()
        .hidden()
        .describe(
            "Open a linked plot in the Explore panel: a histogram of a measurement, a scatter of \
             two (such as an embedding), or a class by measurement heatmap. Brushing in a plot \
             selects cells everywhere.",
        ),
    );
    r.add(
        Command::with_args(
            "stats.set-plot",
            "Change a plot",
            Menu::Analyze,
            json!({"type": "object", "properties": {
                "id": {"type": "integer"},
                "x": {"type": "string"}, "y": {"type": "string"},
                "columns": {"type": "array", "items": {"type": "string"}},
                "log": {"type": "boolean"}
            }, "required": ["id"]}),
            |v, args| {
                let id = args["id"].as_u64().ok_or("id is required")? as u32;
                let cols = v
                    .detections()
                    .map(|d| d.columns().to_vec())
                    .unwrap_or_default();
                for k in ["x", "y"] {
                    if let Some(n) = args[k].as_str()
                        && !cols.iter().any(|c| c == n)
                    {
                        return Err(format!("no measurement named {n:?}"));
                    }
                }
                let ex = explore_mut(v)?;
                let p = ex
                    .plots
                    .iter_mut()
                    .find(|p| p.id == id)
                    .ok_or_else(|| format!("no plot {id}"))?;
                if let Some(x) = args["x"].as_str() {
                    p.x = Some(x.into());
                }
                if let Some(y) = args["y"].as_str() {
                    p.y = Some(y.into());
                }
                if let Some(a) = args["columns"].as_array() {
                    p.columns = a
                        .iter()
                        .filter_map(|c| c.as_str().map(str::to_owned))
                        .collect();
                }
                if let Some(l) = args["log"].as_bool() {
                    p.log = l;
                }
                let out = json!(p);
                ex.generation += 1;
                Ok(out)
            },
        )
        .needs_slide()
        .hidden()
        .describe("Change a plot's measurements or log scale."),
    );
    r.add(
        Command::with_args(
            "stats.close-plot",
            "Close a plot",
            Menu::Analyze,
            json!({"type": "object", "properties": {"id": {"type": "integer"}}, "required": ["id"]}),
            |v, args| {
                let id = args["id"].as_u64().ok_or("id is required")? as u32;
                let ex = explore_mut(v)?;
                let before = ex.plots.len();
                ex.plots.retain(|p| p.id != id);
                if ex.plots.len() == before {
                    return Err(format!("no plot {id}"));
                }
                ex.generation += 1;
                Ok(json!({"closed": id}))
            },
        )
        .needs_slide()
        .hidden()
        .describe("Close a plot in the Explore panel."),
    );
    r.add(
        Command::with_args(
            "explore.state",
            "Explore state",
            Menu::Analyze,
            json!({"type": "object", "properties": {}}),
            |v, _| {
                let ex = v.explore().map(|e| e.json()).unwrap_or(Value::Null);
                let d = v.detections().ok_or("no slide open")?;
                Ok(json!({
                    "panel": v.layer_visible(Layer::ExplorePanel),
                    "density_maps_shown": v.layer_visible(Layer::DensityMaps),
                    "cells": d.len(),
                    "selected": d.cell_selection().count(),
                    "populations": d.explore.populations.iter().map(|p| population_json(d, p)).collect::<Vec<_>>(),
                    "embeddings": d.explore.embeddings,
                    "plots": ex["plots"],
                    "densities": ex["densities"],
                }))
            },
        )
        .needs_slide()
        .read_only()
        .hidden()
        .describe(
            "What the Explore panel shows: selection size, populations, embeddings, open plots \
             and density layers.",
        ),
    );

    // ---- populations ----
    r.add(
        Command::with_args(
            "population.save",
            "Save population",
            Menu::Analyze,
            props(json!({
                "name": {"type": "string", "description": "Population name; an existing one is replaced"},
                "color": {"type": "string", "description": "RRGGBB"}
            })),
            |v, args| {
                let name = args["name"]
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or("name is required")?
                    .to_owned();
                let color = color_arg(&args["color"])?;
                // With no query, save the current selection.
                let has_query = props(json!({}))["properties"]
                    .as_object()
                    .is_some_and(|p| p.keys().any(|k| !args[k].is_null()));
                let q = if has_query { Some(query_arg(v, args)?) } else { None };
                let (actor, now) = (v.actor(), v.now());
                let d = v.detections_mut().ok_or("no slide open")?;
                if d.is_empty() {
                    return Err("no detections: run Analyze > Detect cells first".into());
                }
                let set = match &q {
                    Some(q) => eval(d, q)?,
                    None => d.cell_selection().clone(),
                };
                if set.is_empty() {
                    return Err("no cells to save: select some first".into());
                }
                let color = color
                    .or_else(|| d.explore.population(&name).map(|p| p.color))
                    .unwrap_or_else(|| next_color(d));
                let mut p = Population::from_set(name, color, d, &set);
                p.query = q;
                p.author = Some(actor);
                p.created = now;
                d.explore.put_population(p.clone());
                d.touch();
                Ok(population_json(d, &p))
            },
        )
        .needs_slide()
        .requires(patina_core::Action::Annotate)
        .hidden()
        .describe(
            "Save the selected cells (or the cells of a query) as a named population, kept with \
             the detections in the project.",
        ),
    );
    r.add(
        Command::with_args(
            "population.list",
            "List populations",
            Menu::Analyze,
            json!({"type": "object", "properties": {}}),
            |v, _| {
                let d = v.detections().ok_or("no slide open")?;
                Ok(json!({"populations": d.explore.populations.iter().map(|p| population_json(d, p)).collect::<Vec<_>>()}))
            },
        )
        .needs_slide()
        .read_only()
        .hidden()
        .describe("The saved populations with their colours, cell counts and how they were made."),
    );
    r.add(
        Command::with_args(
            "population.delete",
            "Delete population",
            Menu::Analyze,
            json!({"type": "object", "properties": {"name": {"type": "string"}}, "required": ["name"]}),
            |v, args| {
                let name = args["name"].as_str().ok_or("name is required")?.to_owned();
                let d = v.detections_mut().ok_or("no slide open")?;
                let before = d.explore.populations.len();
                d.explore.populations.retain(|p| p.name != name);
                if d.explore.populations.len() == before {
                    return Err(format!("no population named {name:?}"));
                }
                d.touch();
                Ok(json!({"deleted": name}))
            },
        )
        .needs_slide()
        .requires(patina_core::Action::Annotate)
        .hidden()
        .describe("Delete a saved population (the cells stay)."),
    );
    r.add(
        Command::with_args(
            "population.combine",
            "Combine populations",
            Menu::Analyze,
            json!({"type": "object", "properties": {
                "name": {"type": "string", "description": "The new population"},
                "a": {"type": "string"}, "b": {"type": "string"},
                "op": {"type": "string", "enum": ["union", "intersect", "difference"]}
            }, "required": ["name", "a", "b", "op"]}),
            |v, args| {
                let s = |k: &str| {
                    args[k]
                        .as_str()
                        .map(str::to_owned)
                        .ok_or(format!("{k} is required"))
                };
                let (name, a, b) = (s("name")?, s("a")?, s("b")?);
                let op = match args["op"].as_str().unwrap_or("") {
                    "union" => SetOp::Add,
                    "intersect" => SetOp::Intersect,
                    "difference" => SetOp::Remove,
                    o => return Err(format!("op {o:?}: use union, intersect or difference")),
                };
                let q = |n: &str| CellQuery::Population { name: n.into() };
                let query = match op {
                    SetOp::Add => CellQuery::Or {
                        of: vec![q(&a), q(&b)],
                    },
                    SetOp::Intersect => CellQuery::And {
                        of: vec![q(&a), q(&b)],
                    },
                    _ => CellQuery::And {
                        of: vec![
                            q(&a),
                            CellQuery::Not {
                                of: Box::new(q(&b)),
                            },
                        ],
                    },
                };
                let (actor, now) = (v.actor(), v.now());
                let d = v.detections_mut().ok_or("no slide open")?;
                let set = eval(d, &query)?;
                let color = next_color(d);
                let mut p = Population::from_set(name, color, d, &set);
                p.query = Some(query);
                p.author = Some(actor);
                p.created = now;
                d.explore.put_population(p.clone());
                d.touch();
                Ok(population_json(d, &p))
            },
        )
        .needs_slide()
        .requires(patina_core::Action::Annotate)
        .hidden()
        .describe("Make a population from two others: their union, intersection or difference."),
    );
    r.add(
        Command::with_args(
            "population.apply-class",
            "Classify population",
            Menu::Analyze,
            json!({"type": "object", "properties": {
                "name": {"type": "string", "description": "The population"},
                "class": {"type": "string", "description": "The class to set; default the population's name"}
            }, "required": ["name"]}),
            |v, args| {
                let name = args["name"].as_str().ok_or("name is required")?.to_owned();
                let class = args["class"].as_str().unwrap_or(&name).to_owned();
                let d = v.detections_mut().ok_or("no slide open")?;
                let set = eval(d, &CellQuery::Population { name: name.clone() })?;
                let mut classes: Vec<Option<String>> = d.items().iter().map(|x| x.class.clone()).collect();
                for i in set.iter() {
                    classes[i] = Some(class.clone());
                }
                d.set_classes(classes);
                Ok(json!({"population": name, "class": class, "cells": set.count()}))
            },
        )
        .needs_slide()
        .requires(patina_core::Action::Annotate)
        .hidden()
        .describe(
            "Set the class of a population's cells (default: the population's name), so it shows \
             in counts and QuPath-compatible exports. Gating again re-classifies them.",
        ),
    );

    // ---- embeddings ----
    r.add(
        Command::with_args(
            "embedding.compute",
            "Compute embedding",
            Menu::Analyze,
            json!({"type": "object", "properties": {
                "method": {"type": "string", "enum": ["umap", "pca"], "description": "Default umap"},
                "columns": {"type": "array", "items": {"type": "string"}, "description": "Input measurements (\"*\" matches any text); default the cell (or nucleus) means"},
                "n_neighbors": {"type": "integer", "description": "UMAP neighbours (default 15)"},
                "min_dist": {"type": "number", "description": "UMAP minimum distance (default 0.1)"},
                "n_epochs": {"type": "integer", "description": "UMAP epochs (default 500 up to 10,000 cells, else 200)"},
                "seed": {"type": "integer", "description": "Random seed (default 42)"},
                "sample": {"type": "integer", "description": "UMAP fits at most this many cells (default 20000) and places the rest by their nearest neighbours"},
                "plot": {"type": "boolean", "description": "Open a scatter of the result (default true)"},
                "wait": {"type": "boolean", "description": "true: compute before replying; false: in the background. Default: background for UMAP of more than 5,000 cells"}
            }}),
            |v, args| {
                let method = args["method"].as_str().unwrap_or("umap").to_owned();
                if method != "umap" && method != "pca" {
                    return Err(format!("method {method:?}: use umap or pca"));
                }
                let d = need(v)?;
                let inputs = columns_arg(d, args, "columns", default_inputs(d))?;
                if inputs.len() < 2 {
                    return Err("an embedding needs at least 2 measurements".into());
                }
                let rows: Vec<usize> = (0..d.len()).collect();
                let mut p = UmapParams::default();
                if let Some(k) = args["n_neighbors"].as_u64() {
                    p.n_neighbors = (k as usize).clamp(2, 200);
                }
                if let Some(m) = args["min_dist"].as_f64() {
                    p.min_dist = m.clamp(0.0, 1.0);
                }
                if let Some(e) = args["n_epochs"].as_u64() {
                    p.n_epochs = (e as usize).min(2000);
                }
                if let Some(s) = args["seed"].as_u64() {
                    p.seed = s;
                }
                if let Some(s) = args["sample"].as_u64() {
                    p.sample = (s as usize).clamp(100, 200_000);
                }
                let job = EmbeddingJob {
                    method,
                    x: standardized(d, &rows, &inputs),
                    umap: p,
                    ids: d.items().iter().map(|x| x.id).collect(),
                    inputs: inputs.iter().map(|&c| d.columns()[c].clone()).collect(),
                    plot: args["plot"].as_bool().unwrap_or(true),
                };
                // UMAP of many cells takes seconds: run it in the background
                // where the viewer can. Small sets and PCA finish at once.
                let background = match args["wait"].as_bool() {
                    Some(wait) => !wait,
                    None => job.method == "umap" && job.x.n > BACKGROUND_CELLS,
                };
                let job = if background {
                    match v.spawn_embedding(job) {
                        Ok(status) => return Ok(status),
                        Err(job) => *job,
                    }
                } else {
                    job
                };
                let (y, params) = job.run()?;
                let now = v.now();
                let (d, ex) = v.detections_and_explore().ok_or("no slide open")?;
                let out = finish_embedding(d, ex, &job, &y, params, now);
                if job.plot {
                    show_panel(v);
                }
                Ok(out)
            },
        )
        .needs_slide()
        .requires(patina_core::Action::Annotate)
        .hidden()
        .describe(
            "Compute a 2D embedding of the cells (UMAP or PCA, in Rust) from standardised \
             measurements, stored as measurement columns (\"UMAP 1\", \"UMAP 2\" or \"PC 1\", \
             \"PC 2\") with the parameters and seed, and open a linked scatter of it. UMAP of \
             more than 5,000 cells runs in the background: the reply has state running, and \
             analysis.status reports when it is done.",
        ),
    );
    r.add(
        Command::with_args(
            "embedding.import",
            "Import embedding or clusters",
            Menu::Analyze,
            json!({"type": "object", "properties": {
                "path": {"type": "string", "description": "A CSV file"},
                "text": {"type": "string", "description": "Or the CSV contents"},
                "columns": {"type": "array", "items": {"type": "string"}, "description": "Numeric columns to import; default every column but the id"},
                "id_column": {"type": "string", "description": "Column of detection ids or UUIDs (default: Object ID, id, or none, matching rows in table order)"},
                "class_column": {"type": "string", "description": "A column of labels (such as clusters) to set as classes"}
            }}),
            |v, args| {
                let text = match (args["path"].as_str(), args["text"].as_str()) {
                    (Some(p), _) => read_text(p)?,
                    (None, Some(t)) => t.to_owned(),
                    _ => return Err("give path or text".into()),
                };
                let csv = patina_core::metadata_csv::parse(&text)?;
                let d = need(v)?;
                let id_col = match args["id_column"].as_str() {
                    Some(c) => Some(
                        csv.headers
                            .iter()
                            .position(|h| h == c)
                            .ok_or_else(|| format!("no column {c:?}"))?,
                    ),
                    None => csv
                        .headers
                        .iter()
                        .position(|h| h == "Object ID" || h.eq_ignore_ascii_case("id")),
                };
                let class_col = match args["class_column"].as_str() {
                    Some(c) => Some(
                        csv.headers
                            .iter()
                            .position(|h| h == c)
                            .ok_or_else(|| format!("no column {c:?}"))?,
                    ),
                    None => None,
                };
                let take: Vec<usize> = match args["columns"].as_array() {
                    Some(a) => a
                        .iter()
                        .filter_map(Value::as_str)
                        .map(|c| csv.headers.iter().position(|h| h == c).ok_or_else(|| format!("no column {c:?}")))
                        .collect::<Result<_, _>>()?,
                    None => (0..csv.headers.len())
                        .filter(|&k| Some(k) != id_col && Some(k) != class_col)
                        .filter(|&k| csv.rows.iter().take(50).all(|r| r.get(k).is_none_or(|s| s.trim().is_empty() || s.trim().parse::<f64>().is_ok())))
                        .collect(),
                };
                // Rows to detections.
                let rows: Vec<Option<usize>> = match id_col {
                    Some(k) => {
                        let index: std::collections::HashMap<u64, usize> =
                            d.items().iter().enumerate().map(|(i, x)| (x.id, i)).collect();
                        csv.rows
                            .iter()
                            .map(|r| {
                                r.get(k)
                                    .and_then(|s| parse_id(d, &json!(s.trim())))
                                    .and_then(|id| index.get(&id).copied())
                            })
                            .collect()
                    }
                    None => {
                        if csv.rows.len() != d.len() {
                            return Err(format!(
                                "{} rows for {} cells, and no id column to match them",
                                csv.rows.len(),
                                d.len()
                            ));
                        }
                        (0..d.len()).map(Some).collect()
                    }
                };
                let matched = rows.iter().flatten().count();
                if matched == 0 {
                    return Err("no row matched a detection".into());
                }
                let names: Vec<String> = take.iter().map(|&k| csv.headers[k].clone()).collect();
                let values: Vec<(usize, Vec<f32>)> = csv
                    .rows
                    .iter()
                    .zip(&rows)
                    .filter_map(|(r, i)| {
                        Some((
                            (*i)?,
                            take.iter()
                                .map(|&k| r.get(k).and_then(|s| s.trim().parse::<f32>().ok()).unwrap_or(f32::NAN))
                                .collect(),
                        ))
                    })
                    .collect();
                let labels: Option<Vec<(usize, String)>> = class_col.map(|k| {
                    csv.rows
                        .iter()
                        .zip(&rows)
                        .filter_map(|(r, i)| Some(((*i)?, r.get(k)?.trim().to_owned())))
                        .filter(|(_, s)| !s.is_empty())
                        .collect()
                });
                let now = v.now();
                let d = v.detections_mut().ok_or("no slide open")?;
                if !names.is_empty() {
                    d.set_values(&names, &values);
                    if names.len() >= 2 {
                        d.explore.put_embedding(EmbeddingInfo {
                            columns: names.clone(),
                            method: "import".into(),
                            inputs: Vec::new(),
                            params: json!({"source": args["path"]}),
                            created: now,
                        });
                    }
                }
                if let Some(labels) = &labels {
                    let mut classes: Vec<Option<String>> = d.items().iter().map(|x| x.class.clone()).collect();
                    for (i, l) in labels {
                        classes[*i] = Some(l.clone());
                    }
                    d.set_classes(classes);
                }
                Ok(json!({"matched": matched, "rows": csv.rows.len(), "columns": names, "classes": labels.map(|l| l.len())}))
            },
        )
        .needs_slide()
        .requires(patina_core::Action::Annotate)
        .hidden()
        .describe(
            "Import embedding coordinates, cluster labels or other per-cell columns from a CSV \
             (such as one written by scanpy, scimap or Squidpy), matched by detection id or UUID \
             or by row order.",
        ),
    );

    // ---- density maps ----
    r.add(
        Command::with_args(
            "density.create",
            "Create density map",
            Menu::Analyze,
            props(json!({
                "name": {"type": "string"},
                "measure": {"type": "string", "enum": ["count", "percent_positive"], "description": "Cells per mm², or the percent of the cells that are positive"},
                "positive": {"type": "object", "description": "For percent_positive: the positive cells, as a query (for example {\"kind\": \"class\", \"class\": \"CD8\"})"},
                "positive_class": {"type": "string", "description": "Or the positive cells' class"},
                "positive_population": {"type": "string", "description": "Or the positive cells' population"},
                "radius_um": {"type": "number", "description": "Smoothing radius (Gaussian sigma) in µm; default 50"},
                "opacity": {"type": "number", "description": "0 to 1, default 0.6"}
            })),
            |v, args| {
                let cells = query_arg(v, args)?;
                let measure = measure_arg(args["measure"].as_str())?;
                let positive = if args["positive"].is_object() {
                    Some(serde_json::from_value(args["positive"].clone()).map_err(|e| format!("positive: {e}"))?)
                } else if let Some(c) = args["positive_class"].as_str() {
                    Some(CellQuery::Class { class: c.into() })
                } else {
                    args["positive_population"]
                        .as_str()
                        .map(|p| CellQuery::Population { name: p.into() })
                };
                if measure == DensityMeasure::PercentPositive && positive.is_none() {
                    return Err("percent_positive needs positive, positive_class or positive_population".into());
                }
                let radius_um = args["radius_um"].as_f64().unwrap_or(50.0);
                let name = args["name"].as_str().map(str::to_owned).unwrap_or_else(|| match (&measure, &positive) {
                    (DensityMeasure::PercentPositive, Some(p)) => format!("% {} of {}", p.describe(), cells.describe()),
                    _ => format!("Density of {}", cells.describe()),
                });
                let mut layer = DensityLayer {
                    id: 0,
                    name,
                    cells,
                    positive,
                    radius_um,
                    measure,
                    opacity: args["opacity"].as_f64().unwrap_or(0.6).clamp(0.0, 1.0) as f32,
                    visible: true,
                    map: Default::default(),
                };
                compute_density(v, &mut layer)?;
                let ex = explore_mut(v)?;
                layer.id = ex.next_id();
                let out = density_json(&layer);
                ex.densities.push(layer);
                v.set_layer_visible(Layer::DensityMaps, true);
                Ok(out)
            },
        )
        .needs_slide()
        .hidden()
        .describe(
            "Draw a density map over the slide: cells per mm² of a set of cells, or the percent \
             of them that are positive (a class, population or query), smoothed with a Gaussian. \
             Returns the peak (hotspot) position.",
        ),
    );
    r.add(
        Command::with_args(
            "density.set",
            "Change density map",
            Menu::Analyze,
            json!({"type": "object", "properties": {
                "id": {"type": "integer"},
                "visible": {"type": "boolean"},
                "opacity": {"type": "number"},
                "radius_um": {"type": "number", "description": "Recompute with a new radius"},
                "recompute": {"type": "boolean", "description": "Recompute from the current cells and classes"}
            }, "required": ["id"]}),
            |v, args| {
                let id = args["id"].as_u64().ok_or("id is required")? as u32;
                let ex = v.explore().ok_or("no slide open")?;
                let mut layer = ex
                    .densities
                    .iter()
                    .find(|l| l.id == id)
                    .cloned()
                    .ok_or_else(|| format!("no density map {id}"))?;
                if let Some(b) = args["visible"].as_bool() {
                    layer.visible = b;
                }
                if let Some(o) = args["opacity"].as_f64() {
                    layer.opacity = o.clamp(0.0, 1.0) as f32;
                }
                let mut again = args["recompute"].as_bool().unwrap_or(false);
                if let Some(r) = args["radius_um"].as_f64() {
                    layer.radius_um = r;
                    again = true;
                }
                if again {
                    compute_density(v, &mut layer)?;
                }
                let out = density_json(&layer);
                let ex = explore_mut(v)?;
                if let Some(l) = ex.densities.iter_mut().find(|l| l.id == id) {
                    *l = layer;
                }
                ex.generation += 1;
                Ok(out)
            },
        )
        .needs_slide()
        .hidden()
        .describe("Show, hide, fade or recompute a density map."),
    );
    r.add(
        Command::with_args(
            "density.remove",
            "Remove density map",
            Menu::Analyze,
            json!({"type": "object", "properties": {"id": {"type": "integer"}}, "required": ["id"]}),
            |v, args| {
                let id = args["id"].as_u64().ok_or("id is required")? as u32;
                let ex = explore_mut(v)?;
                let before = ex.densities.len();
                ex.densities.retain(|l| l.id != id);
                if ex.densities.len() == before {
                    return Err(format!("no density map {id}"));
                }
                ex.generation += 1;
                Ok(json!({"removed": id}))
            },
        )
        .needs_slide()
        .hidden()
        .describe("Remove a density map."),
    );
    r.add(
        Command::with_args(
            "density.list",
            "List density maps",
            Menu::Analyze,
            json!({"type": "object", "properties": {}}),
            |v, _| {
                let ex = v.explore().ok_or("no slide open")?;
                Ok(json!({"densities": ex.densities.iter().map(density_json).collect::<Vec<_>>()}))
            },
        )
        .needs_slide()
        .read_only()
        .hidden()
        .describe("The density maps with their peaks, ranges and units."),
    );
    r.add(
        Command::with_args(
            "density.value",
            "Density map value",
            Menu::Analyze,
            json!({"type": "object", "properties": {
                "id": {"type": "integer"},
                "x": {"type": "number"}, "y": {"type": "number"}
            }, "required": ["id", "x", "y"]}),
            |v, args| {
                let id = args["id"].as_u64().ok_or("id is required")? as u32;
                let (x, y) = (
                    args["x"].as_f64().ok_or("x is required")?,
                    args["y"].as_f64().ok_or("y is required")?,
                );
                let ex = v.explore().ok_or("no slide open")?;
                let l = ex
                    .densities
                    .iter()
                    .find(|l| l.id == id)
                    .ok_or_else(|| format!("no density map {id}"))?;
                let val = l.map.value_at(x, y);
                Ok(json!({"value": val.is_finite().then_some(val), "units": l.map.units}))
            },
        )
        .needs_slide()
        .read_only()
        .hidden()
        .describe("The value of a density map at a level-0 slide position."),
    );
}

/// Put an embedding's coordinates on the cells it was computed for (by id),
/// record how it was made, and open a scatter of it. Returns the result for
/// the command or status.
pub fn finish_embedding(
    d: &mut Detections,
    ex: &mut ExploreState,
    job: &EmbeddingJob,
    y: &Matrix,
    params: Value,
    created: Option<String>,
) -> Value {
    let names = job.columns();
    let cols: Vec<String> = names.iter().map(|s| (*s).to_owned()).collect();
    let index: std::collections::HashMap<u64, usize> = d
        .items()
        .iter()
        .enumerate()
        .map(|(i, x)| (x.id, i))
        .collect();
    let values: Vec<(usize, Vec<f32>)> = job
        .ids
        .iter()
        .enumerate()
        .filter_map(|(r, id)| Some((*index.get(id)?, vec![y.data[r * 2], y.data[r * 2 + 1]])))
        .collect();
    let cells = values.len();
    d.set_values(&cols, &values);
    d.explore.put_embedding(EmbeddingInfo {
        columns: cols.clone(),
        method: job.method.clone(),
        inputs: job.inputs.clone(),
        params: params.clone(),
        created,
    });
    let mut plot = Value::Null;
    if job.plot {
        let existing = ex.plots.iter().find(|p| {
            p.kind == PlotKind::Scatter
                && p.x.as_deref() == Some(names[0])
                && p.y.as_deref() == Some(names[1])
        });
        plot = match existing {
            Some(p) => json!(p.id),
            None => {
                let id = ex.next_id();
                ex.plots.push(PlotSpec {
                    id,
                    kind: PlotKind::Scatter,
                    x: Some(names[0].into()),
                    y: Some(names[1].into()),
                    columns: Vec::new(),
                    log: false,
                });
                json!(id)
            }
        };
        ex.generation += 1;
    }
    json!({
        "state": "done",
        "task": "embedding",
        "method": job.method,
        "columns": cols,
        "inputs": job.inputs,
        "cells": cells,
        "params": params,
        "plot": plot,
    })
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

/// The cells inside a selection-mode shape on the slide, for brushing in
/// the image. `None` for lines and points.
pub fn cells_in_shape(d: &Detections, shape: &Shape) -> Option<CellSet> {
    let q = shape_query(shape).ok()?;
    eval(d, &q).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn globs_match_measurement_names() {
        let g = |p: &str, s: &str| glob(&p.split('*').collect::<Vec<_>>(), s);
        assert!(g("Cell: * mean", "Cell: CD8 mean"));
        assert!(!g("Cell: * mean", "Nucleus: CD8 mean"));
        assert!(g("*mean", "Cell: CD8 mean"));
        assert!(g("Cell:*", "Cell: CD8 mean"));
        assert!(!g("Cell: * median", "Cell: CD8 mean"));
    }
}
