//! An example Patina extension. `EXTENDING.md` walks through it.
//!
//! It adds two things through the same [`Registry`] the built-in features
//! use:
//!
//! * a **detector**, `example.threshold-nuclei`: finds dark (H&E) or bright
//!   (fluorescence) blobs by a fixed threshold and reports each as a
//!   detection with its area and mean intensity. It needs no model file, so
//!   it is also handy for tests. Because it is a detector, it appears in
//!   Analyze > Cell detection, in `analysis.detect` and as an MCP tool
//!   choice with no further work.
//! * a **command**, `example.class-counts`: counts detections per class and
//!   can write the counts as CSV, which shows how a command takes JSON
//!   arguments, reads app state and returns JSON.
//!
//! Build the app with it: `cargo run -p patina-app --features ext-example`.

use std::sync::Arc;

use patina_analysis::image::{Bands, read_region};
use patina_api::{
    Command, Detection, Detector, DetectorOutput, Extension, Menu, Progress, Region, Registry,
    TileSource, Value, json,
};

/// The extension. List it in `patina-app/src/extensions.rs`.
pub struct Example;

impl Extension for Example {
    fn name(&self) -> &'static str {
        "example"
    }

    fn register(&self, registry: &mut Registry) {
        registry.add_detector(Arc::new(ThresholdNuclei));
        registry.add(
            Command::with_args(
                "example.class-counts",
                "Count detections by class",
                Menu::Analyze,
                json!({"type": "object", "properties": {
                    "path": {"type": "string", "description": "Also write the counts to this CSV file"}
                }}),
                |v, args| {
                    let d = v.detections().ok_or("no slide open")?;
                    let counts = d.class_counts();
                    if let Some(p) = args["path"].as_str() {
                        let mut csv = String::from("Class,Count\n");
                        for (k, n) in &counts {
                            let k = if k.is_empty() { "Unclassified" } else { k };
                            csv.push_str(&format!("{k},{n}\n"));
                        }
                        std::fs::write(p, csv).map_err(|e| format!("{p}: {e}"))?;
                    }
                    let total = d.len();
                    v.notify(format!("{total} detections in {} classes", counts.len()));
                    Ok(json!({ "total": total, "classes": counts }))
                },
            )
            .needs_slide()
            .read_only()
            .describe("Count detections per class; optionally write the counts as CSV."),
        );
    }
}

/// Dark (brightfield) or bright (fluorescence) blobs above a threshold.
pub struct ThresholdNuclei;

impl Detector for ThresholdNuclei {
    fn id(&self) -> &str {
        "example.threshold-nuclei"
    }

    fn label(&self) -> &str {
        "Threshold nuclei (example)"
    }

    fn description(&self) -> &str {
        "Find nuclei by a fixed intensity threshold and connected components. An example \
         detector with no model file; use StarDist for real work."
    }

    fn params(&self) -> Value {
        json!({"type": "object", "properties": {
            "channel": {"type": "integer", "description": "Channel of a fluorescence slide (default 0)"},
            "threshold": {"type": "number", "description": "Brightfield: darkness 0-255 (default 100). Fluorescence: raw value (default: mean + 2 std of the region)"},
            "pixel_size_um": {"type": "number", "description": "Resolution to run at (default 1)"},
            "min_area_px": {"type": "integer", "description": "Smallest blob kept, in analysis pixels (default 10)"}
        }})
    }

    fn detect(
        &self,
        source: &dyn TileSource,
        region: &Region,
        params: &Value,
        progress: &Progress,
    ) -> Result<DetectorOutput, String> {
        let info = source.info();
        let rgb = info.channels.is_rgb();
        let pixel = params["pixel_size_um"].as_f64().unwrap_or(1.0);
        let ds = info.microns_per_pixel.map_or(1.0, |m| (pixel / m).max(1.0));
        let (w, h) = (
            (region.width() / ds).ceil().max(1.0) as usize,
            (region.height() / ds).ceil().max(1.0) as usize,
        );
        if w * h > 8192 * 8192 {
            return Err("region too large for the example detector; draw a smaller one".into());
        }
        progress.set_total(1);
        let channel = [params["channel"].as_u64().unwrap_or(0) as u32];
        let bands = if rgb {
            Bands::All
        } else {
            Bands::Some(&channel)
        };
        let img = read_region(
            source,
            region.bounds[0],
            region.bounds[1],
            w,
            h,
            ds,
            bands,
            0.0,
        )
        .map_err(|e| e.to_string())?;
        // One value per pixel: darkness for brightfield, raw for fluorescence.
        let v: Vec<f32> = if rgb {
            img.data
                .as_chunks::<3>()
                .0
                .iter()
                .map(|p| 255.0 - (p[0] + p[1] + p[2]) / 3.0)
                .collect()
        } else {
            img.data.clone()
        };
        let threshold = params["threshold"].as_f64().map_or_else(
            || {
                if rgb {
                    100.0
                } else {
                    let n = v.len() as f64;
                    let mean = v.iter().map(|&x| f64::from(x)).sum::<f64>() / n;
                    let var = v
                        .iter()
                        .map(|&x| (f64::from(x) - mean).powi(2))
                        .sum::<f64>()
                        / n;
                    (mean + 2.0 * var.sqrt()) as f32
                }
            },
            |t| t as f32,
        );
        let min_area = params["min_area_px"].as_u64().unwrap_or(10) as usize;
        let mut label = vec![0u32; w * h];
        let mut rows = Vec::new();
        let mut next = 0u32;
        for start in 0..w * h {
            if progress.cancelled() {
                return Err(patina_api::CANCELLED.into());
            }
            if label[start] != 0 || v[start] < threshold {
                continue;
            }
            // Flood fill one component.
            next += 1;
            let mut stack = vec![start];
            let mut pixels = Vec::new();
            label[start] = next;
            while let Some(i) = stack.pop() {
                pixels.push((i % w, i / w));
                let (x, y) = (i % w, i / w);
                let mut push = |j: usize| {
                    if label[j] == 0 && v[j] >= threshold {
                        label[j] = next;
                        stack.push(j);
                    }
                };
                if x > 0 {
                    push(i - 1);
                }
                if x + 1 < w {
                    push(i + 1);
                }
                if y > 0 {
                    push(i - w);
                }
                if y + 1 < h {
                    push(i + w);
                }
            }
            if pixels.len() < min_area {
                continue;
            }
            // The outline is the convex hull of the pixel corners: simple,
            // and enough for an example.
            let corners: Vec<[f32; 2]> = pixels
                .iter()
                .flat_map(|&(x, y)| {
                    let (x, y) = (x as f32, y as f32);
                    [[x, y], [x + 1.0, y], [x, y + 1.0], [x + 1.0, y + 1.0]]
                })
                .collect();
            let hull = hull(&corners);
            let to_l0 = |p: &[f32; 2]| {
                [
                    (region.bounds[0] + f64::from(p[0]) * ds) as f32,
                    (region.bounds[1] + f64::from(p[1]) * ds) as f32,
                ]
            };
            let nucleus: Vec<[f32; 2]> = hull.iter().map(to_l0).collect();
            let c = patina_api::detection::ring_centroid(&nucleus);
            if !region.contains(c) {
                continue;
            }
            let mean = pixels.iter().map(|&(x, y)| v[y * w + x]).sum::<f32>() / pixels.len() as f32;
            let scale = info.microns_per_pixel.map_or(1.0, |m| m * ds);
            let area = pixels.len() as f64 * scale * scale;
            rows.push((
                Detection {
                    nucleus,
                    parent: region.parent.clone(),
                    ..Default::default()
                },
                vec![area as f32, mean],
            ));
        }
        progress.step();
        let unit = if info.microns_per_pixel.is_some() {
            "µm"
        } else {
            "px"
        };
        Ok(DetectorOutput {
            columns: vec![format!("Area {unit}^2"), "Mean intensity".into()],
            rows,
            run: json!({ "detector": self.id(), "threshold": threshold, "pixel_size_um": pixel }),
        })
    }
}

fn hull(pts: &[[f32; 2]]) -> Vec<[f32; 2]> {
    let mut p = pts.to_vec();
    p.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])));
    p.dedup();
    if p.len() < 3 {
        return p;
    }
    let cross = |o: [f32; 2], a: [f32; 2], b: [f32; 2]| {
        (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0])
    };
    let mut out: Vec<[f32; 2]> = Vec::new();
    for pass in 0..2 {
        let start = out.len();
        let iter: Box<dyn Iterator<Item = &[f32; 2]>> = if pass == 0 {
            Box::new(p.iter())
        } else {
            Box::new(p.iter().rev())
        };
        for &q in iter {
            while out.len() >= start + 2 && cross(out[out.len() - 2], out[out.len() - 1], q) <= 0.0
            {
                out.pop();
            }
            out.push(q);
        }
        out.pop();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use patina_analysis::memory::MemorySource;

    #[test]
    fn finds_dark_blobs_in_a_brightfield_image() {
        let (w, h) = (64u32, 48u32);
        let mut rgb = vec![240u8; (w * h * 3) as usize];
        for (cx, cy) in [(12i32, 12i32), (40, 30)] {
            for y in 0..h as i32 {
                for x in 0..w as i32 {
                    if (x - cx).pow(2) + (y - cy).pow(2) <= 25 {
                        let i = ((y as u32 * w + x as u32) * 3) as usize;
                        rgb[i..i + 3].copy_from_slice(&[60, 40, 120]);
                    }
                }
            }
        }
        let src = MemorySource::rgb(w, h, rgb, Some(1.0));
        let out = ThresholdNuclei
            .detect(
                &src,
                &Region::rect(0.0, 0.0, w as f64, h as f64),
                &json!({}),
                &Progress::new(),
            )
            .unwrap();
        assert_eq!(out.rows.len(), 2);
        assert!((out.rows[0].1[0] - 81.0).abs() < 1.0);
    }
}
