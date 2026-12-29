//! Find cells on images and write each one's place, type and outline, to
//! score a model against people's labels (`scripts/score-cell-types.py`):
//! `cell_types MODEL.json MPP OUT IMAGE...`, where MPP is the images' pixel
//! size in µm and OUT gets one line of JSON for each image. Places are in the
//! image's pixels.

use std::io::Write;
use std::path::Path;
use std::time::Instant;

use patina_analysis::memory::MemorySource;
use patina_analysis::{ModelCard, StarDistDetector};
use patina_core::detection::ring_centroid;
use patina_core::{Detector, Progress, Region, TileSource};
use serde_json::json;

fn main() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [card, mpp, out, images @ ..] = args.as_slice() else {
        return Err("usage: cell_types MODEL.json MPP OUT IMAGE...".into());
    };
    let detector = StarDistDetector::new(ModelCard::read(Path::new(card))?);
    let mpp: f64 = mpp.parse().map_err(|_| "MPP: a number")?;
    let mut out = std::fs::File::create(out).map_err(|e| e.to_string())?;
    let started = Instant::now();
    for image in images {
        let source = MemorySource::open_rgb(Path::new(image), Some(mpp))?;
        let info = source.info();
        let region = Region::rect(0.0, 0.0, info.width() as f64, info.height() as f64);
        let params = json!({ "measure": false, "cell_expansion_um": 0 });
        let found = detector.detect(&source, &region, &params, &Progress::new())?;
        let cells: Vec<_> = found
            .rows
            .iter()
            .map(|(d, v)| json!([ring_centroid(&d.nucleus), d.class, v, d.nucleus]))
            .collect();
        let name = Path::new(image).file_stem().and_then(|n| n.to_str());
        let line = json!({ "image": name, "columns": found.columns, "cells": cells });
        writeln!(out, "{line}").map_err(|e| e.to_string())?;
    }
    let s = started.elapsed().as_secs_f64();
    let on = patina_analysis::device::describe();
    eprintln!("{} images in {s:.1} s on {on}", images.len());
    Ok(())
}
