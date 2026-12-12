//! The Cellpose pipeline (blocks, tiles with tapered averaging, flow
//! following, masks, outlines, measurements) on a synthetic slide, with a
//! stand-in network so it runs in CI without the 1.2 GB Cellpose-SAM
//! weights: its flows point up the gradient of a blurred input, which for a
//! bright disk points to the disk's centre, as Cellpose's flows do.

use std::sync::Arc;

use patina_analysis::image::Image;
use patina_analysis::memory::MemorySource;
use patina_analysis::net::{Network, Output};
use patina_analysis::{CellposeDetector, ModelCard};
use patina_core::{Detector, Progress, Region};
use serde_json::json;

struct FakeCellpose {
    names: Vec<String>,
}

impl Network for FakeCellpose {
    fn run(&self, input: &Image) -> Result<Vec<Output>, String> {
        let (w, h, c) = (input.width, input.height, input.channels);
        let v = |x: usize, y: usize| input.data[(y * w + x) * c];
        // Box blur of radius 8 through an integral image.
        let mut sum = vec![0.0f64; (w + 1) * (h + 1)];
        for y in 0..h {
            for x in 0..w {
                sum[(y + 1) * (w + 1) + x + 1] =
                    f64::from(v(x, y)) + sum[y * (w + 1) + x + 1] + sum[(y + 1) * (w + 1) + x]
                        - sum[y * (w + 1) + x];
            }
        }
        let blur = |x: i64, y: i64| -> f64 {
            let r = 8;
            let (x0, y0) = (
                (x - r).clamp(0, w as i64) as usize,
                (y - r).clamp(0, h as i64) as usize,
            );
            let (x1, y1) = (
                (x + r + 1).clamp(0, w as i64) as usize,
                (y + r + 1).clamp(0, h as i64) as usize,
            );
            sum[y1 * (w + 1) + x1] - sum[y0 * (w + 1) + x1] - sum[y1 * (w + 1) + x0]
                + sum[y0 * (w + 1) + x0]
        };
        let mut out = vec![0.0f32; w * h * 3];
        for y in 0..h {
            for x in 0..w {
                let (xi, yi) = (x as i64, y as i64);
                let dy = blur(xi, yi + 1) - blur(xi, yi - 1);
                let dx = blur(xi + 1, yi) - blur(xi - 1, yi);
                let n = (dx * dx + dy * dy).sqrt() + 1e-9;
                let o = (y * w + x) * 3;
                // Unit flows times 5, as Cellpose's network outputs.
                out[o] = (5.0 * dy / n) as f32;
                out[o + 1] = (5.0 * dx / n) as f32;
                out[o + 2] = if v(x, y) > 0.3 { 4.0 } else { -4.0 };
            }
        }
        Ok(vec![(out, vec![1, h, w, 3])])
    }

    fn outputs(&self) -> &[String] {
        &self.names
    }
}

fn detector() -> CellposeDetector {
    let card: ModelCard = serde_json::from_value(json!({
        "name": "fake-cellpose", "title": "Fake Cellpose", "kind": "cellpose",
        "file": "none", "input": "cyto_nuclear", "channels_in": 3,
        "diam_mean": 30.0, "default_diameter_um": 16.0, "tile_size": 256,
        "normalize_percentiles": [1.0, 99.0]
    }))
    .unwrap();
    CellposeDetector::new(card).with_network(Arc::new(FakeCellpose {
        names: vec!["flows".into()],
    }))
}

/// Cones of radius 8 µm (cytoplasm) every 45 µm, on a slide wide enough
/// for several 1,024-pixel blocks at the analysis resolution.
fn slide() -> (MemorySource, Vec<[f64; 2]>) {
    let (w, h) = (1200usize, 300usize);
    let mut cyto = vec![0.0f32; w * h];
    let mut dapi = vec![0.0f32; w * h];
    let mut centres = Vec::new();
    for cy in (30..h - 20).step_by(45) {
        for cx in (30..w - 20).step_by(45) {
            centres.push([cx as f64 + 0.5, cy as f64 + 0.5]);
            for y in cy - 9..=cy + 9 {
                for x in cx - 9..=cx + 9 {
                    let d2 = (x as f64 - cx as f64).powi(2) + (y as f64 - cy as f64).powi(2);
                    if d2 <= 64.0 {
                        // Brightest in the middle, so the stand-in's flows
                        // point to the centre everywhere in the disk.
                        cyto[y * w + x] = 100.0 - 5.0 * d2.sqrt() as f32;
                    }
                    if d2 <= 9.0 {
                        dapi[y * w + x] = 100.0;
                    }
                }
            }
        }
    }
    let src = MemorySource::channels(
        w as u32,
        h as u32,
        vec![("DAPI".into(), dapi), ("Membrane".into(), cyto)],
        Some(1.0),
    );
    (src, centres)
}

#[test]
fn finds_every_cell_once_across_blocks() {
    let (src, centres) = slide();
    let det = detector();
    let p = det.params(&src, &json!({})).unwrap();
    // Cytoplasm: the first channel that is not nuclear; nuclear by name.
    assert_eq!((p.channel, p.nuclear_channel), (Some(1), Some(0)));
    let region = Region::rect(0.0, 0.0, 1200.0, 300.0);
    let progress = Progress::new();
    let out = det
        .detect(&src, &region, &json!({"diameter_um": 16.0}), &progress)
        .unwrap();
    assert_eq!(out.run["blocks"], 3, "{}", out.run);
    let missing: Vec<&[f64; 2]> = centres
        .iter()
        .filter(|c| {
            !out.rows.iter().any(|(d, _)| {
                let m = patina_core::detection::ring_centroid(&d.nucleus);
                (m[0] - c[0]).hypot(m[1] - c[1]) < 3.0
            })
        })
        .collect();
    assert!(missing.is_empty(), "missing {missing:?}");
    assert_eq!(out.rows.len(), centres.len(), "{}", out.run);
    let area = out.columns.iter().position(|c| c == "Area µm^2").unwrap();
    let mean = out
        .columns
        .iter()
        .position(|c| c == "Membrane mean")
        .unwrap();
    for c in &centres {
        let (d, v) = out
            .rows
            .iter()
            .find(|(d, _)| {
                let m = patina_core::detection::ring_centroid(&d.nucleus);
                (m[0] - c[0]).hypot(m[1] - c[1]) < 3.0
            })
            .unwrap_or_else(|| panic!("no cell at {c:?}"));
        // A disk of radius 8 is about 201 µm².
        assert!(
            (170.0..240.0).contains(&v[area]),
            "area {} at {c:?}",
            v[area]
        );
        assert!(v[mean] > 60.0, "{}", v[mean]);
        assert!(d.cell.is_empty());
    }
}

#[test]
fn rgb_slides_and_cancelling() {
    let det = detector();
    let rgb = MemorySource::rgb(300, 300, vec![255u8; 300 * 300 * 3], Some(0.5));
    let p = det.params(&rgb, &json!({})).unwrap();
    assert_eq!((p.channel, p.nuclear_channel), (None, None));
    let progress = Progress::new();
    progress.cancel();
    let e = det
        .detect(
            &rgb,
            &Region::rect(0.0, 0.0, 300.0, 300.0),
            &json!({}),
            &progress,
        )
        .unwrap_err();
    assert_eq!(e, patina_core::analysis::CANCELLED);
}
