//! Run a Cellpose model on one PNG or JPEG and write the cells as a label
//! image, for the parity check against the `cellpose` Python package
//! (`scripts/compare-cellpose.py`).
//!
//!     cargo run --release -p patina-analysis --example cellpose_image -- \
//!         MODEL.json IMAGE LABELS.u32 [--gray] [--channel C] [--nuclear N] \
//!         [--diameter PX]
//!
//! Without `--gray` the image's R, G and B are read as three fluorescence
//! channels named R, G and B, so `--channel G --nuclear B` is Cellpose's
//! `channels=[2, 3]`; with `--gray` it is a brightfield slide, read as
//! grayscale (`channels=[0, 0]`). The diameter is in pixels (default the
//! model's mean diameter, so the image is not rescaled). LABELS.u32 is
//! little-endian u32, row-major, 0 for background; a JSON summary goes to
//! stdout.

use std::path::Path;
use std::sync::Arc;

use patina_analysis::memory::MemorySource;
use patina_analysis::{CellposeDetector, ModelCard, measure};
use patina_core::{Detector, Progress, Region, TileSource};
use serde_json::json;

fn arg(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1).cloned())
}

fn main() -> Result<(), String> {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 4 {
        return Err(
            "usage: cellpose_image MODEL.json IMAGE LABELS.u32 [--gray] [--channel C] \
                    [--nuclear N] [--diameter PX]"
                .into(),
        );
    }
    let card = ModelCard::read(Path::new(&args[1]))?;
    let gray = args.iter().any(|a| a == "--gray");
    let rgb = MemorySource::open_rgb(Path::new(&args[2]), None)?;
    let (w, h) = (rgb.info().width() as usize, rgb.info().height() as usize);
    let source: Arc<dyn TileSource> = if gray {
        Arc::new(rgb)
    } else {
        let img = image::open(&args[2])
            .map_err(|e| e.to_string())?
            .into_rgb8();
        let planes = ["R", "G", "B"]
            .iter()
            .enumerate()
            .map(|(c, n)| {
                let v = img.pixels().map(|p| f32::from(p.0[c])).collect();
                (n.to_string(), v)
            })
            .collect();
        Arc::new(MemorySource::channels(w as u32, h as u32, planes, None))
    };
    let mut params = json!({ "measure": false });
    if let Some(c) = arg(&args, "--channel") {
        params["channel"] = json!(c);
    }
    params["nuclear_channel"] = json!(arg(&args, "--nuclear").unwrap_or_else(|| "none".into()));
    if let Some(d) = arg(&args, "--diameter") {
        params["diameter"] = json!(d.parse::<f64>().map_err(|e| e.to_string())?);
    }
    let region = Region::rect(0.0, 0.0, w as f64, h as f64);
    let det = CellposeDetector::new(card);
    let progress = Progress::new();
    let t = std::time::Instant::now();
    let out = det.detect(source.as_ref(), &region, &params, &progress)?;
    let secs = t.elapsed().as_secs_f64();
    // Fill each outline (pixel centres inside) with its label.
    let mut labels = vec![0u32; w * h];
    for (k, (d, _)) in out.rows.iter().enumerate() {
        let shifted: Vec<[f32; 2]> = d.nucleus.iter().map(|p| [p[0] - 0.5, p[1] - 0.5]).collect();
        for (x, y) in measure::rasterize(&shifted, w, h) {
            labels[y * w + x] = k as u32 + 1;
        }
    }
    let bytes: Vec<u8> = labels.iter().flat_map(|v| v.to_le_bytes()).collect();
    std::fs::write(&args[3], bytes).map_err(|e| e.to_string())?;
    println!(
        "{}",
        json!({ "objects": out.rows.len(), "seconds": secs, "width": w, "height": h, "run": out.run })
    );
    Ok(())
}
