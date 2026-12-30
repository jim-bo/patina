//! Synthetic slides and their matching detections and annotations.
//!
//! The tile source itself (`SyntheticSource`) lives in `patina-types` so
//! `patina-slide` and `patina-register` can use it without depending on
//! `patina-core`. Detections and GeoJSON annotations for a synthetic slide
//! live here as free functions.

pub use patina_types::synthetic::{SYNTHETIC_URI, SyntheticCell, SyntheticSource};

use crate::{Channels, TileSource};

/// Detections for every cell in [`SyntheticSource::cells`], as cell
/// detection would find them: a nucleus and a cell outline, an area,
/// a mean per channel (multiplex) or a stain value (RGB), and a class
/// from the markers that are on.
pub fn detections(source: &SyntheticSource) -> crate::Detections {
    let channel_names: Vec<String> = match &source.info().channels {
        Channels::Multi { channels, .. } => channels.iter().map(|c| c.name.clone()).collect(),
        _ => Vec::new(),
    };
    let mut columns = vec!["Nucleus: area".to_owned()];
    if channel_names.is_empty() {
        columns.push("Nucleus: hematoxylin mean".to_owned());
    } else {
        for (c, name) in channel_names.iter().enumerate() {
            let comp = if c == 0 { "Nucleus" } else { "Cell" };
            columns.push(format!("{comp}: {name} mean"));
        }
    }
    let on = |cell: &SyntheticCell, name: &str| {
        channel_names
            .iter()
            .position(|n| n == name)
            .is_some_and(|c| cell.markers & (1 << c) != 0)
    };
    let rows = source
        .cells()
        .into_iter()
        .map(|cell| {
            let jitter = |k: u32| f64::from((cell.hash >> k) & 0xff) / 255.0;
            let ring = |r: f64, n: usize, squash: f64| -> crate::Ring {
                (0..n)
                    .map(|i| {
                        let a = i as f64 / n as f64 * std::f64::consts::TAU;
                        [
                            (cell.x + r * a.cos()) as f32,
                            (cell.y + r * squash * a.sin()) as f32,
                        ]
                    })
                    .collect()
            };
            let squash = 0.8 + 0.2 * jitter(24);
            let mut vals = vec![(std::f64::consts::PI * cell.radius.powi(2) * squash) as f32];
            if channel_names.is_empty() {
                vals.push((0.4 + 0.4 * jitter(4)) as f32);
            } else {
                for c in 0..channel_names.len() {
                    let bg = 1050.0 + 300.0 * jitter((c as u32 * 5) % 24);
                    let v = if c == 0 || (c < 64 && cell.markers & (1 << c) != 0) {
                        bg + 14_000.0 + 8_000.0 * jitter((c as u32 * 3 + 7) % 24)
                    } else {
                        bg
                    };
                    vals.push(v as f32);
                }
            }
            let class = if channel_names.is_empty() {
                match cell.hash % 10 {
                    0..=4 => "Tumor",
                    5..=7 => "Stroma",
                    _ => "Immune cells",
                }
            } else if on(&cell, "PanCK") {
                "Tumor"
            } else if on(&cell, "CD8") {
                "CD8 T cell"
            } else if on(&cell, "CD3") {
                "T cell"
            } else if on(&cell, "CD20") {
                "B cell"
            } else if on(&cell, "CD68") {
                "Macrophage"
            } else {
                "Other"
            };
            let d = crate::Detection {
                id: 0,
                nucleus: ring(cell.radius, 12, squash),
                cell: ring(cell.radius + 7.0, 16, squash),
                class: Some(class.to_owned()),
                parent: None,
            };
            (d, vals)
        })
        .collect();
    let mut out = crate::Detections::new();
    out.append(&columns, rows);
    out
}

/// `n` annotations spread over the tissue, as a GeoJSON
/// FeatureCollection a slide's annotations can be saved from: polygons
/// of up to a few hundred vertices, rectangles, ellipses, lines and
/// point sets, with classes, and names and descriptions of very
/// different lengths, so lists and labels are tested with long text.
pub fn annotations(source: &SyntheticSource, n: usize) -> serde_json::Value {
    let (w, h) = (
        source.info().levels[0].width as f64,
        source.info().levels[0].height as f64,
    );
    let classes = [
        "Tumor",
        "Stroma",
        "Immune cells",
        "Necrosis",
        "Other",
        "Region*",
    ];
    let names = [
        "ROI",
        "Tumour core",
        "Invasive margin, upper left, reviewed twice",
        "Tertiary lymphoid structure with germinal centre (needs second opinion before sign-off)",
        "Area excluded from analysis because of a fold and out-of-focus scanning across the whole strip",
    ];
    let mut set = crate::Annotations::new(0x5eed);
    let mut i = 0usize;
    let mut k = 0i64;
    while i < n && k < (n as i64) * 50 {
        k += 1;
        let hsh = hash(k, 7);
        let f = |s: u32| f64::from((hsh >> s) & 0xff) / 255.0;
        let (cx, cy) = (f(0) * w, f(8) * h);
        if patina_types::synthetic::tissue(cx, cy) <= 0.25 {
            continue;
        }
        let size = (200.0 + 4000.0 * f(16).powi(2)).min(w / 4.0).min(h / 4.0);
        let shape = match i % 8 {
            0 => crate::Shape::Rectangle {
                x: cx - size / 2.0,
                y: cy - size / 3.0,
                w: size,
                h: size / 1.5,
            },
            1 => crate::Shape::Ellipse {
                x: cx - size / 2.0,
                y: cy - size / 2.0,
                w: size,
                h: size * 0.7,
            },
            2 => crate::Shape::Line {
                a: [cx, cy],
                b: [cx + size, cy + size / 3.0],
            },
            3 => crate::Shape::Points(
                (0..40)
                    .map(|j| {
                        let a = j as f64 * 2.4;
                        let r = size / 2.0 * (j as f64 / 40.0).sqrt();
                        [cx + r * a.cos(), cy + r * a.sin()]
                    })
                    .collect(),
            ),
            _ => {
                // A wobbly outline, like a hand-drawn or brushed area.
                let m = 24 + (hsh as usize % 300);
                let ring: Vec<crate::annotation::Pt> = (0..m)
                    .map(|j| {
                        let a = j as f64 / m as f64 * std::f64::consts::TAU;
                        let r = size / 2.0 * (1.0 + 0.15 * (a * 5.0 + f(24) * 6.0).sin());
                        [cx + r * a.cos(), cy + r * 0.8 * a.sin()]
                    })
                    .collect();
                crate::Shape::polygon(&ring)
            }
        };
        let mut a = crate::Annotation::new(String::new(), shape);
        a.class = Some(classes[i % classes.len()].to_owned());
        if i % 3 != 2 {
            a.name = Some(format!("{} {}", names[i % names.len()], i + 1));
        }
        if i.is_multiple_of(4) {
            a.description = Some(
                "Drawn for layout tests: a long free-text note that wraps over several lines \
                 in any panel that shows it, with no natural break for a good while."
                    .to_owned(),
            );
        }
        a.author = Some(
            if i.is_multiple_of(5) {
                "agent"
            } else {
                "synthetic"
            }
            .to_owned(),
        );
        set.add(a);
        i += 1;
    }
    crate::geojson::export(&set)
}

fn hash(a: i64, b: i64) -> u32 {
    let mut x = (a as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (b as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F);
    x ^= x >> 31;
    x = x.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    (x >> 32) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detections_match_synthetic_cells() {
        let s = SyntheticSource::from_uri("patina:synthetic?size=6000x4000&channels=8").unwrap();
        let cells = s.cells();
        let d = detections(&s);
        assert_eq!(d.len(), cells.len());
        assert_eq!(d.columns().len(), 1 + 8);
        assert_eq!(d.columns()[2], "Cell: CD3 mean");
        assert!(d.items().iter().all(|i| i.is_cell() && i.class.is_some()));
        let back = crate::Detections::decode(&d.encode()).unwrap();
        assert_eq!(back.len(), d.len());
    }

    #[test]
    fn annotations_have_long_names_and_every_shape() {
        let s = SyntheticSource::from_uri("patina:synthetic?size=50000x50000").unwrap();
        let fc = annotations(&s, 200);
        let features = fc["features"].as_array().unwrap();
        assert_eq!(features.len(), 200);
        let text = fc.to_string();
        for kind in ["Polygon", "LineString", "MultiPoint"] {
            assert!(text.contains(kind), "no {kind}");
        }
        assert!(text.contains("needs second opinion"));
    }
}
