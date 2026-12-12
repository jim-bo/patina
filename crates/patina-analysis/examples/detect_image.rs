//! Run a StarDist model on one image file and print the nuclei as JSON, for
//! the parity check against the `stardist` Python package
//! (`scripts/compare-stardist.py`).
//!
//!     cargo run --release -p patina-analysis --example detect_image -- \
//!         MODEL.json IMAGE [--npy-gray] [--no-measure] > out.json
//!
//! IMAGE is a PNG or JPEG (RGB models) or, with `--npy-gray`, a raw
//! little-endian f32 file `IMAGE` with `IMAGE.shape` holding "H W"
//! (fluorescence models). Coordinates in the output are image pixels with
//! pixel centres at whole numbers, as in StarDist.

use std::path::Path;
use std::sync::Arc;

use patina_analysis::memory::MemorySource;
use patina_analysis::{ModelCard, StarDistDetector};
use patina_core::{Detector, Progress, Region, TileSource};
use serde_json::json;

fn main() -> Result<(), String> {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3 {
        return Err("usage: detect_image MODEL.json IMAGE [--npy-gray] [--no-measure]".into());
    }
    let card = ModelCard::read(Path::new(&args[1]))?;
    let gray = args.iter().any(|a| a == "--npy-gray");
    let measure = !args.iter().any(|a| a == "--no-measure");
    // Run at the image's own resolution: pixel size = model pixel size.
    let mpp = Some(card.pixel_size_um);
    let source: Arc<dyn TileSource> = if gray {
        let shape =
            std::fs::read_to_string(format!("{}.shape", args[2])).map_err(|e| e.to_string())?;
        let d: Vec<u32> = shape
            .split_whitespace()
            .filter_map(|s| s.parse().ok())
            .collect();
        let bytes = std::fs::read(&args[2]).map_err(|e| e.to_string())?;
        let v: Vec<f32> = bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| f32::from_le_bytes(*b))
            .collect();
        Arc::new(MemorySource::channels(
            d[1],
            d[0],
            vec![("DAPI".into(), v)],
            mpp,
        ))
    } else {
        Arc::new(MemorySource::open_rgb(Path::new(&args[2]), mpp)?)
    };
    let info = source.info();
    let region = Region::rect(0.0, 0.0, info.width() as f64, info.height() as f64);
    let det = StarDistDetector::new(card);
    let progress = Progress::new();
    let t = std::time::Instant::now();
    let out = det.detect(
        source.as_ref(),
        &region,
        &json!({ "measure": measure }),
        &progress,
    )?;
    eprintln!(
        "{} objects in {:.2} s",
        out.rows.len(),
        t.elapsed().as_secs_f64()
    );
    let objects: Vec<_> = out
        .rows
        .iter()
        .map(|(d, v)| {
            // Back to StarDist's pixel-centre coordinates.
            let poly: Vec<[f32; 2]> = d.nucleus.iter().map(|p| [p[0] - 0.5, p[1] - 0.5]).collect();
            json!({ "prob": v[0], "polygon": poly })
        })
        .collect();
    println!("{}", json!({ "objects": objects, "run": out.run }));
    Ok(())
}
