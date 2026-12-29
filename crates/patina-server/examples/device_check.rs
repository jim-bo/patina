//! Run Patina's networks on one slide and write what they made and how long
//! it took, to compare a GPU with the processor:
//!
//!     PATINA_DEVICE=cpu  device_check MODELS SLIDE cpu.json
//!     PATINA_DEVICE=cuda device_check MODELS SLIDE gpu.json
//!     device_check --compare cpu.json gpu.json
//!
//! Two cells are the same when each is the other's nearest and their centres
//! are less than half a pixel apart. Of those, it says how many have the same
//! type, where the model gives one.

use std::path::{Path, PathBuf};
use std::time::Instant;

use patina_analysis::embed::{Params, embed};
use patina_core::detection::ring_centroid;
use patina_core::{Progress, Region};
use serde_json::{Value, json};

type Result<T> = std::result::Result<T, String>;

/// Detectors, and the side of the square each works on, microns.
const DETECTORS: [(&str, f64); 3] = [
    ("stardist-he", 1000.0),
    ("cellpose-sam", 250.0),
    ("kongnet-he", 500.0),
];

fn check(models: &str, slide: &str) -> Result<Value> {
    // Says why, where the library would quietly go on with the processor.
    let name = std::env::var("PATINA_DEVICE").unwrap_or_else(|_| "cpu".into());
    patina_analysis::device::choose(&name)?;
    let dirs = [PathBuf::from(models)];
    let source = patina_slide::open(slide).map_err(|e| e.to_string())?;
    let info = source.info();
    let um = info.microns_per_pixel.ok_or("no pixel size")?;
    let (w, h) = (info.width() as f64, info.height() as f64);
    let mut out = json!({ "device": patina_analysis::device::describe(), "slide": slide });
    let detectors = patina_analysis::detectors_in(&dirs);
    for (id, side) in DETECTORS {
        let Some(d) = detectors.iter().find(|d| d.id() == id) else {
            eprintln!("{id} is not installed");
            continue;
        };
        let half = side / um / 2.0;
        let (x, y) = (w / 2.0, h / 2.0);
        let region = Region::rect(
            (x - half).max(0.0),
            (y - half).max(0.0),
            (x + half).min(w),
            (y + half).min(h),
        );
        // The first run also loads the model and warms the device up.
        let mut seconds = Vec::new();
        let mut cells = Vec::new();
        let mut classes = Vec::new();
        for _ in 0..2 {
            let t = Instant::now();
            let r = d.detect(source.as_ref(), &region, &json!({}), &Progress::new())?;
            seconds.push(t.elapsed().as_secs_f64());
            cells = r
                .rows
                .iter()
                .map(|(c, _)| ring_centroid(&c.nucleus))
                .collect();
            classes = r.rows.into_iter().map(|(c, _)| c.class).collect();
        }
        eprintln!("{id}: {} cells, {seconds:.1?} s", cells.len());
        out[id] = json!({ "seconds": seconds, "cells": cells, "classes": classes });
    }
    let net = match patina_analysis::dinov2::open(patina_analysis::dinov2::SMALL, &dirs) {
        Ok(net) => net,
        Err(e) => {
            eprintln!("no embedding: {e}");
            return Ok(out);
        }
    };
    let params = Params::from_value(&json!({ "pixel_size_um": 0.5 }))?;
    let mut seconds = Vec::new();
    let mut made = None;
    for _ in 0..2 {
        let t = Instant::now();
        let r = embed(source.as_ref(), net.as_ref(), &params, &Progress::new())?;
        seconds.push(t.elapsed().as_secs_f64());
        made = Some(r);
    }
    let r = made.ok_or("nothing embedded")?;
    eprintln!("embedding: {} tiles, {seconds:.1?} s", r.coords.len());
    out["embedding"] = json!({ "seconds": seconds, "dim": r.dim, "features": r.features });
    Ok(out)
}

/// For each of `a`, the nearest of `b`: its number and distance.
fn nearest(a: &[[f64; 2]], b: &[[f64; 2]]) -> Vec<(usize, f64)> {
    let near = |p: &[f64; 2]| {
        let d = b.iter().map(|q| (p[0] - q[0]).hypot(p[1] - q[1]));
        let best = d.enumerate().min_by(|x, y| x.1.total_cmp(&y.1));
        best.unwrap_or((usize::MAX, f64::INFINITY))
    };
    a.iter().map(near).collect()
}

fn compare(a: &Value, b: &Value) -> Result<Value> {
    let mut out = json!({ "devices": [a["device"], b["device"]] });
    let get = |v: &Value| -> Result<Vec<[f64; 2]>> {
        serde_json::from_value(v["cells"].clone()).map_err(|e| e.to_string())
    };
    for (id, _) in DETECTORS {
        if a[id].is_null() || b[id].is_null() {
            continue;
        }
        let (p, q) = (get(&a[id])?, get(&b[id])?);
        let (there, back) = (nearest(&p, &q), nearest(&q, &p));
        let same: Vec<(usize, usize, f64)> = (there.iter().enumerate())
            .filter(|(i, (j, d))| *d < 0.5 && back[*j].0 == *i)
            .map(|(i, (j, d))| (i, *j, *d))
            .collect();
        let class = |v: &Value, i: usize| v[id]["classes"][i].clone();
        let typed = same.iter().filter(|s| class(a, s.0) == class(b, s.1));
        out[id] = json!({
            "cells": [p.len(), q.len()], "same": same.len(), "same_type": typed.count(),
            "farthest_apart_px": same.iter().map(|s| s.2).fold(0.0, f64::max),
            "seconds": [a[id]["seconds"], b[id]["seconds"]],
        });
    }
    if a["embedding"].is_null() || b["embedding"].is_null() {
        return Ok(out);
    }
    let get = |v: &Value| -> Result<Vec<f64>> {
        serde_json::from_value(v["embedding"]["features"].clone()).map_err(|e| e.to_string())
    };
    let (p, q) = (get(a)?, get(b)?);
    if p.len() != q.len() {
        return Err("other tiles were embedded".into());
    }
    let largest = |v: &[f64]| v.iter().fold(0.0, |m: f64, x| m.max(x.abs()));
    let apart: Vec<f64> = p.iter().zip(&q).map(|(x, y)| x - y).collect();
    let dim = a["embedding"]["dim"].as_u64().unwrap_or(1).max(1);
    out["embedding"] = json!({
        "tiles": p.len() as u64 / dim, "largest_difference": largest(&apart),
        "of_values_up_to": largest(&p),
        "seconds": [a["embedding"]["seconds"], b["embedding"]["seconds"]],
    });
    Ok(out)
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let read = |p: &str| -> Result<Value> {
        let text = std::fs::read_to_string(p).map_err(|e| format!("{p}: {e}"))?;
        serde_json::from_str(&text).map_err(|e| format!("{p}: {e}"))
    };
    match args[..] {
        ["--compare", a, b] => {
            let r = compare(&read(a)?, &read(b)?)?;
            println!("{r:#}");
            Ok(())
        }
        [models, slide, out] => {
            let r = check(models, slide)?;
            std::fs::write(Path::new(out), r.to_string()).map_err(|e| e.to_string())
        }
        _ => Err("usage: device_check MODELS SLIDE OUT | --compare A B".into()),
    }
}
