//! Run any cell detector on images with settings of your own, for the nuclei
//! benchmark (`e2e/nuclei-benchmark`):
//! `find_nuclei MODELS ID SETTINGS MPP OUT IMAGE...`, where MODELS is the folder
//! of models, ID the detector's, such as `stardist-he` or `nuclei-threshold`,
//! SETTINGS its settings as JSON (`{}` for those Patina ships with) and MPP the
//! images' pixel size in µm. OUT gets one line of JSON for each image, as from
//! `cell_types`, with the time it took and the settings the run reports.

use std::io::Write;
use std::path::Path;
use std::time::Instant;

use patina_analysis::memory::MemorySource;
use patina_core::detection::ring_centroid;
use patina_core::{Progress, Region, TileSource};
use serde_json::{Value, json};

fn main() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [models, id, settings, mpp, out, images @ ..] = args.as_slice() else {
        return Err("usage: find_nuclei MODELS ID SETTINGS MPP OUT IMAGE...".into());
    };
    let all = patina_analysis::detectors_in(&[models.into()]);
    let detector = all
        .iter()
        .find(|d| d.id() == id)
        .ok_or_else(|| format!("no detector {id} in {models}"))?;
    let mut settings: Value = serde_json::from_str(settings).map_err(|e| e.to_string())?;
    // Speed only: neither changes an outline.
    settings["measure"] = json!(false);
    settings["cell_expansion_um"] = json!(0);
    let mpp: f64 = mpp.parse().map_err(|_| "MPP: a number")?;
    let mut out = std::fs::File::create(out).map_err(|e| e.to_string())?;
    for image in images {
        let source = MemorySource::open_rgb(Path::new(image), Some(mpp))?;
        let info = source.info();
        let region = Region::rect(0.0, 0.0, info.width() as f64, info.height() as f64);
        let started = Instant::now();
        let found = detector.detect(&source, &region, &settings, &Progress::new())?;
        let seconds = started.elapsed().as_secs_f64();
        let cells: Vec<_> = found
            .rows
            .iter()
            .map(|(d, v)| json!([ring_centroid(&d.nucleus), d.class, v, d.nucleus]))
            .collect();
        let name = Path::new(image).file_stem().and_then(|n| n.to_str());
        let line = json!({
            "image": name, "columns": found.columns, "cells": cells,
            "seconds": seconds, "run": found.run,
        });
        writeln!(out, "{line}").map_err(|e| e.to_string())?;
    }
    Ok(())
}
