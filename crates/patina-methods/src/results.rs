//! Reading what a method left in `out/`.
//!
//! A map or a set of points keeps the JSON shape of a prediction layer
//! (`name`, `channels`, `tiles`, `values`, or `points`), checked against the
//! slide. Who made it, and that nobody has reviewed it, is Patina's to say:
//! whatever the method wrote there is replaced.

use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::Method;

/// Above this a result file is refused, not read into memory.
const MAX_BYTES: u64 = 512 << 20;
/// The numbers and what a method says of itself are kept with its layers and
/// read with every list of them, so they stay small.
const MAX_NUMBERS: usize = 1000;
const MAX_CLAIMS: usize = 64 << 10;

/// The most letters of changed settings in a layer's name.
const MAX_CHANGED: usize = 120;

/// One layer to put on the slide.
#[derive(Debug, Clone, PartialEq)]
pub struct Layer {
    /// The same method, command and parameters give the same id, so a repeat
    /// replaces its own layer and nothing else.
    pub id: String,
    pub name: String,
    /// The whole layer as prediction-layer JSON.
    pub json: Value,
}

/// One number about the slide or the area.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Summary {
    pub name: String,
    pub value: f64,
    #[serde(default)]
    pub unit: String,
    /// What the value is out of or per, in words.
    #[serde(default)]
    pub denominator: String,
    #[serde(default)]
    pub area_mm2: Option<f64>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Results {
    pub layers: Vec<Layer>,
    pub summary: Vec<Summary>,
    /// What the method says of itself: weights, versions, device.
    pub claims: Value,
    /// Files it wrote that its manifest does not name, and that were not read.
    pub ignored: Vec<String>,
}

pub(crate) struct Context<'a> {
    pub method: &'a Method,
    /// Of the digest, the parameters and the area.
    pub key: &'a str,
    pub params: &'a Value,
    /// The outlined area it ran on, null for the whole slide.
    pub area: &'a Value,
    /// [`crate::outlines_digest`] of the outlines it was given.
    pub outlines: Option<&'a str>,
    pub size: [u64; 2],
    pub um_per_px: Option<f64>,
}

const POINTS: &str = "scored_points.json";
const MAP: &str = "prediction_map.json";
const SUMMARY: &str = "summary.json";
const CLAIMS: &str = "provenance.json";

pub(crate) fn read(out: &Path, cx: &Context) -> Result<Results, String> {
    let o = cx.method.outputs;
    let mut r = Results::default();
    if o.prediction_map {
        let v = file(out, MAP)?.ok_or_else(|| missing(MAP))?;
        check_map(&v, cx.size).map_err(|e| format!("{MAP}: {e}"))?;
        r.layers.push(layer(v, "map", cx));
    }
    if o.scored_points {
        let v = file(out, POINTS)?.ok_or_else(|| missing(POINTS))?;
        check_points(&v, cx.size).map_err(|e| format!("{POINTS}: {e}"))?;
        r.layers.push(layer(v, "points", cx));
    }
    if o.summary_table {
        let v = file(out, SUMMARY)?.ok_or_else(|| missing(SUMMARY))?;
        r.summary = serde_json::from_value(v["values"].clone())
            .map_err(|e| format!("{SUMMARY}: `values` must list the numbers: {e}"))?;
        if r.summary.len() > MAX_NUMBERS {
            return Err(format!("{SUMMARY}: more than {MAX_NUMBERS} numbers"));
        }
    }
    if let Some(v) = file(out, CLAIMS)? {
        if v.to_string().len() > MAX_CLAIMS {
            return Err(format!("{CLAIMS}: larger than {} kB", MAX_CLAIMS >> 10));
        }
        r.claims = v;
    }
    for l in &mut r.layers {
        l.json["provenance"]["run"] = json!({
            "params": cx.params,
            "area": cx.area,
            "outlines": cx.outlines,
            "um_per_px": cx.um_per_px,
            "numbers": r.summary,
            "settings": settings(cx.method, cx.params, |_, _| true),
            "limits": cx.method.limits,
            "says": r.claims,
        });
    }
    let read = [
        (o.prediction_map, MAP),
        (o.scored_points, POINTS),
        (o.summary_table, SUMMARY),
        (true, CLAIMS),
    ];
    if let Ok(entries) = std::fs::read_dir(out) {
        for name in entries.filter_map(|e| Some(e.ok()?.file_name())) {
            let name = name.to_string_lossy().into_owned();
            if !read.contains(&(true, name.as_str())) {
                r.ignored.push(name);
            }
        }
    }
    r.ignored.sort();
    Ok(r)
}

fn missing(name: &str) -> String {
    format!("the method ended without writing out/{name}, which its method.toml promises")
}

fn file(out: &Path, name: &str) -> Result<Option<Value>, String> {
    let path = out.join(name);
    let meta = match std::fs::metadata(&path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{name}: {e}")),
    };
    if !meta.is_file() {
        return Err(format!("{name}: not a file"));
    }
    if meta.len() > MAX_BYTES {
        return Err(format!("{name}: larger than {} MB", MAX_BYTES >> 20));
    }
    let bytes = std::fs::read(&path).map_err(|e| format!("{name}: {e}"))?;
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|e| format!("{name}: {e}. Write a missing value as null, not NaN"))
}

fn list<'a>(v: &'a Value, key: &str) -> Result<&'a Vec<Value>, String> {
    v[key]
        .as_array()
        .ok_or_else(|| format!("needs a list `{key}`"))
}

/// Coordinates counted at a lower magnification are the usual mistake, and
/// look like a result in the wrong place. Only one direction can be caught.
fn on_slide(x: f64, y: f64, [w, h]: [u64; 2]) -> Result<(), String> {
    if x >= 0.0 && y >= 0.0 && x < w as f64 && y < h as f64 {
        return Ok(());
    }
    Err(format!(
        "({x}, {y}) is outside the slide, which is {w} × {h}. Give positions in full-size pixels"
    ))
}

fn check_map(v: &Value, size: [u64; 2]) -> Result<(), String> {
    let channels = match v.get("channels") {
        Some(_) => list(v, "channels")?.len(),
        None => 1,
    };
    let (tiles, values) = (list(v, "tiles")?, list(v, "values")?);
    for (i, t) in tiles.iter().enumerate() {
        let n: Vec<f64> = t
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_f64)
            .collect();
        let [x, y, w, h] = n[..] else {
            return Err(format!("tile {i} must be [x, y, width, height]"));
        };
        if !(w > 0.0 && h > 0.0) {
            return Err(format!("tile {i} has no size"));
        }
        on_slide(x, y, size).map_err(|e| format!("tile {i} at {e}"))?;
    }
    if let Some(bad) = values.iter().find(|v| !(v.is_number() || v.is_null())) {
        return Err(format!("`values` must be numbers or null, not {bad}"));
    }
    if channels == 0 || values.len() != tiles.len() * channels {
        return Err(format!(
            "{} tiles with {channels} channels need {} values, not {}",
            tiles.len(),
            tiles.len() * channels,
            values.len()
        ));
    }
    Ok(())
}

fn check_points(v: &Value, size: [u64; 2]) -> Result<(), String> {
    for (i, p) in list(v, "points")?.iter().enumerate() {
        let n = |key: &str| {
            p[key]
                .as_f64()
                .ok_or_else(|| format!("point {i} needs a number `{key}`"))
        };
        n("score")?;
        on_slide(n("x")?, n("y")?, size).map_err(|e| format!("point {i} at {e}"))?;
    }
    Ok(())
}

/// The parameters in the words of the form, those that `want` picks by their
/// part of the schema and their value.
fn settings(m: &Method, params: &Value, want: impl Fn(&Value, &Value) -> bool) -> Vec<String> {
    let props = &m.params_schema()["properties"];
    let all = params.as_object().into_iter().flatten();
    all.filter(|(key, v)| want(&props[key.as_str()], v))
        .map(|(key, v)| {
            let title = props[key.as_str()]["title"].as_str().unwrap_or(key);
            let value = v.as_str().map_or_else(|| v.to_string(), str::to_owned);
            format!("{title} {value}")
        })
        .collect()
}

/// The settings that are not the method's own, in words, to tell two of its
/// runs apart.
pub(crate) fn changed(m: &Method, params: &Value) -> String {
    let changed = settings(m, params, |p, v| p.get("default") != Some(v)).join(", ");
    let short: String = changed.chars().take(MAX_CHANGED).collect();
    let dots = if short.len() < changed.len() {
        "…"
    } else {
        ""
    };
    short + dots
}

pub(crate) fn layer_id(m: &Method, key: &str, kind: &str) -> String {
    // Only letters a prediction layer's id may have.
    format!("method:{}:{key}.{kind}", m.id)
}

fn layer(mut v: Value, kind: &str, cx: &Context) -> Layer {
    let m = cx.method;
    let id = layer_id(m, cx.key, kind);
    let given = v["name"].as_str().map(str::trim).filter(|n| !n.is_empty());
    let mut name = format!("{}: {}", m.name, given.unwrap_or(kind));
    let changed = changed(m, cx.params);
    if !changed.is_empty() {
        name += &format!(" ({changed})");
    }
    v["id"] = json!(id);
    v["name"] = json!(name);
    v["kind"] = json!(kind);
    v["provenance"] = json!({
        "method": m.id,
        "version": m.version,
        "digest": m.digest,
        "reviewed": false,
    });
    Layer { id, name, json: v }
}
