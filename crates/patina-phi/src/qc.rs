//! Slide QC on the overview: where the tissue is, how much there is, and
//! whether it is in focus, evenly stained and free of pen, after HistoQC
//! (Janowczyk et al. 2019), which measures the same things on a low-power
//! image and leaves the limits to each lab.
//!
//! It reads the same overview the PHI check's ink pass reads (no larger
//! than [`images::OVERVIEW_MAX`] on its longer side), averages it to about
//! [`WORK_UM`] µm per pixel and then:
//!
//! - **tissue**: pixels that are coloured (the spread of R, G, B at least
//!   [`MIN_SPREAD`]) or darker than [`MAX_GREY`], and not marker ink; parts
//!   smaller than [`MIN_PART_MM2`] are dropped. The area is in mm² from
//!   the slide's pixel size.
//! - **blur**: the share of tissue blocks whose Laplacian (on the
//!   overview, before averaging) varies less than [`SHARP_VARIANCE`]. An
//!   overview is a low-power image, so this finds smeared or badly
//!   out-of-focus areas, not the fine focus a 40× field needs.
//! - **brightness** and **contrast**: mean and spread of grey over the
//!   tissue; **stain**: its mean colour.
//! - **pen marks**: marker-ink marks bigger than a speck ([`ink`]).
//!
//! [`record`] keeps the numbers as pairs under the source `qc`
//! ([`patina_core::workflow::QC_KEYS`]) and the tissue as `Tissue`
//! annotations, replacing those of an earlier run.

use std::path::Path;

use geo::{Area, MapCoords, Simplify};
use patina_core::TileSource;
use patina_core::project::{ProjectId, ProjectStore, SlideId};
use patina_core::workflow::QC_SOURCE;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::images::{self, Rgb};
use crate::ink;

/// The QC rules' version, kept with the results.
pub const RULES: &str = "2026-12-16: tissue by colour, blur by Laplacian at 8 µm";
/// Working pixel size, µm.
pub const WORK_UM: f64 = 8.0;
/// A pixel whose largest and smallest of R, G, B differ by this much is
/// stained.
pub const MIN_SPREAD: u8 = 18;
/// Grey below this is tissue even when unstained.
pub const MAX_GREY: u8 = 205;
/// Grey below this is the slide's edge or a label, not tissue.
pub const MIN_GREY: u8 = 25;
/// Tissue parts smaller than this (mm²) are dust.
pub const MIN_PART_MM2: f64 = 0.02;
/// Variance of the Laplacian below which a block is blurred.
pub const SHARP_VARIANCE: f64 = 25.0;
/// Annotation class of the tissue outline.
pub const TISSUE_CLASS: &str = "Tissue";
const TISSUE_COLOR: &str = "#3fb950";

/// What slide QC measured.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct QcReport {
    pub tissue_mm2: f64,
    /// Tissue over the whole slide.
    pub tissue_share: f64,
    /// Share of the tissue that is blurred.
    pub blur: f64,
    /// Mean grey of the tissue, 0 to 255.
    pub brightness: f64,
    /// Standard deviation of grey over the tissue.
    pub contrast: f64,
    /// Mean colour of the tissue, `#rrggbb`.
    pub stain: String,
    pub pen_marks: usize,
    /// Tissue outlines, in the measured image's pixels (level 0 after
    /// [`check_source`]).
    #[serde(default)]
    pub tissue: Vec<Vec<[f64; 2]>>,
}

fn grey(p: &[u8]) -> f64 {
    0.299 * f64::from(p[0]) + 0.587 * f64::from(p[1]) + 0.114 * f64::from(p[2])
}

fn is_tissue(p: [u8; 3]) -> bool {
    let (mx, mn) = (p[0].max(p[1]).max(p[2]), p[0].min(p[1]).min(p[2]));
    let g = grey(&p);
    (mx - mn >= MIN_SPREAD || g < f64::from(MAX_GREY))
        && g >= f64::from(MIN_GREY)
        && !ink::is_ink(p)
}

/// Measure an RGB image whose pixels are `um_per_px` µm.
pub fn measure(img: &Rgb, um_per_px: f64) -> QcReport {
    let um = if um_per_px.is_finite() && um_per_px > 0.0 {
        um_per_px
    } else {
        ink::ASSUMED_MPP * 16.0
    };
    let (w, h) = (img.width as usize, img.height as usize);
    let k = ((WORK_UM / um).round() as usize).max(1);
    let (ww, wh) = (w.div_ceil(k), h.div_ceil(k));
    let work_um = um * k as f64;
    // Average into work pixels.
    let mut sum = vec![[0u32; 4]; ww * wh];
    for y in 0..h {
        for x in 0..w {
            let p = &img.pixels[(y * w + x) * 3..(y * w + x) * 3 + 3];
            let c = &mut sum[(y / k) * ww + x / k];
            c[0] += u32::from(p[0]);
            c[1] += u32::from(p[1]);
            c[2] += u32::from(p[2]);
            c[3] += 1;
        }
    }
    let work: Vec<[u8; 3]> = sum
        .iter()
        .map(|c| {
            let n = c[3].max(1);
            [(c[0] / n) as u8, (c[1] / n) as u8, (c[2] / n) as u8]
        })
        .collect();
    let mut mask: Vec<bool> = work.iter().map(|&p| is_tissue(p)).collect();
    // Drop dust: parts smaller than MIN_PART_MM2.
    let px_mm2 = (work_um / 1000.0).powi(2);
    let min_px = (MIN_PART_MM2 / px_mm2).ceil() as usize;
    let mut seen = vec![false; mask.len()];
    for start in 0..mask.len() {
        if !mask[start] || seen[start] {
            continue;
        }
        let mut part = vec![start];
        seen[start] = true;
        let mut i = 0;
        while i < part.len() {
            let p = part[i];
            i += 1;
            let (x, y) = (p % ww, p / ww);
            let mut push = |q: usize| {
                if mask[q] && !seen[q] {
                    seen[q] = true;
                    part.push(q);
                }
            };
            if x > 0 {
                push(p - 1);
            }
            if x + 1 < ww {
                push(p + 1);
            }
            if y > 0 {
                push(p - ww);
            }
            if y + 1 < wh {
                push(p + ww);
            }
        }
        if part.len() < min_px {
            for p in part {
                mask[p] = false;
            }
        }
    }
    let n = mask.iter().filter(|&&m| m).count();
    // Grey and colour over the tissue.
    let (mut gs, mut gs2, mut rgb) = (0.0, 0.0, [0.0f64; 3]);
    for (p, _) in work.iter().zip(&mask).filter(|(_, m)| **m) {
        let g = grey(p);
        gs += g;
        gs2 += g * g;
        for c in 0..3 {
            rgb[c] += f64::from(p[c]);
        }
    }
    let nf = n.max(1) as f64;
    let mean = gs / nf;
    let contrast = (gs2 / nf - mean * mean).max(0.0).sqrt();
    let stain = format!(
        "#{:02x}{:02x}{:02x}",
        (rgb[0] / nf) as u8,
        (rgb[1] / nf) as u8,
        (rgb[2] / nf) as u8
    );
    // Blur: Laplacian variance per block of 4 × 4 work pixels that is
    // mostly tissue, on the image as read.
    let g: Vec<f64> = img
        .pixels
        .as_chunks::<3>()
        .0
        .iter()
        .map(|p| grey(p))
        .collect();
    let block = 4 * k;
    let (mut blocks, mut blurred) = (0usize, 0usize);
    for by in (1..h.saturating_sub(1)).step_by(block) {
        for bx in (1..w.saturating_sub(1)).step_by(block) {
            let (x1, y1) = ((bx + block).min(w - 1), (by + block).min(h - 1));
            let (mut t, mut all) = (0, 0);
            for y in (by..y1).step_by(k) {
                for x in (bx..x1).step_by(k) {
                    all += 1;
                    if mask[(y / k) * ww + x / k] {
                        t += 1;
                    }
                }
            }
            if all == 0 || t * 2 < all {
                continue;
            }
            let (mut s, mut s2, mut m) = (0.0, 0.0, 0.0);
            for y in by..y1 {
                for x in bx..x1 {
                    let i = y * w + x;
                    let l = g[i - 1] + g[i + 1] + g[i - w] + g[i + w] - 4.0 * g[i];
                    s += l;
                    s2 += l * l;
                    m += 1.0;
                }
            }
            let var = s2 / m - (s / m).powi(2);
            blocks += 1;
            if var < SHARP_VARIANCE {
                blurred += 1;
            }
        }
    }
    let pen_marks = ink::ink_marks(img, um)
        .iter()
        .filter(|m| m.class != ink::InkClass::Speck)
        .count();
    // Outlines in the image's pixels, simplified to about a work pixel.
    let polys = patina_core::wand::mask_to_polygons(&mask, ww, wh)
        .simplify(1.0)
        .map_coords(|c| geo::Coord {
            x: c.x * k as f64,
            y: c.y * k as f64,
        });
    let tissue = polys
        .0
        .iter()
        .filter(|p| p.unsigned_area() > 0.0)
        .map(|p| p.exterior().0.iter().map(|c| [c.x, c.y]).collect())
        .collect();
    QcReport {
        tissue_mm2: n as f64 * px_mm2,
        tissue_share: n as f64 / (ww * wh).max(1) as f64,
        blur: if blocks == 0 {
            0.0
        } else {
            blurred as f64 / blocks as f64
        },
        brightness: mean,
        contrast,
        stain,
        pen_marks,
        tissue,
    }
}

/// QC of a slide from its overview; outlines in level-0 pixels. `None`
/// for multichannel slides (no overview to read).
pub fn check_source(src: &dyn TileSource) -> Option<QcReport> {
    let (img, down) = images::overview(src)?;
    let mpp = src.info().microns_per_pixel.unwrap_or(ink::ASSUMED_MPP);
    let mut r = measure(&img, mpp * down);
    for poly in &mut r.tissue {
        for p in poly.iter_mut() {
            *p = [p[0] * down, p[1] * down];
        }
    }
    Some(r)
}

/// QC of a slide file.
pub fn check_path(path: &Path) -> Result<QcReport, String> {
    let src = patina_slide::open(path).map_err(|e| e.to_string())?;
    check_source(src.as_ref()).ok_or_else(|| "slide QC reads brightfield (RGB) slides only".into())
}

fn round(v: f64, places: i32) -> String {
    let f = 10f64.powi(places);
    format!("{}", (v * f).round() / f)
}

/// The pairs QC keeps (source `qc`).
pub fn pairs(r: &QcReport) -> Vec<(String, String)> {
    vec![
        ("QC tissue mm2".into(), round(r.tissue_mm2, 2)),
        ("QC blur".into(), round(r.blur, 3)),
        ("QC brightness".into(), round(r.brightness, 1)),
        ("QC contrast".into(), round(r.contrast, 1)),
        ("QC pen marks".into(), r.pen_marks.to_string()),
        ("QC stain".into(), r.stain.clone()),
        ("QC rules".into(), RULES.into()),
    ]
}

/// The tissue outlines as annotations.
pub fn tissue_features(r: &QcReport) -> Vec<Value> {
    r.tissue
        .iter()
        .enumerate()
        .map(|(i, ring)| {
            json!({
                "type": "Feature",
                "id": format!("qc-tissue-{i}"),
                "geometry": { "type": "Polygon", "coordinates": [ring] },
                "properties": {
                    "objectType": "annotation",
                    "name": "Tissue",
                    "classification": { "name": TISSUE_CLASS, "color": TISSUE_COLOR },
                    "qc": true,
                },
            })
        })
        .collect()
}

/// True for a tissue outline an earlier QC run added.
pub fn is_qc_feature(f: &Value) -> bool {
    f["properties"]["qc"].as_bool() == Some(true)
}

/// Keep `r` with `slide`: the pairs, and the tissue outlines in place of
/// an earlier run's.
/// What [`record`] changed on the slide's annotations.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Recorded {
    /// Tissue annotations from an earlier QC run, taken away.
    pub removed: usize,
    /// Tissue annotations added, one per piece of tissue.
    pub added: usize,
}

pub async fn record(
    store: &dyn ProjectStore,
    project: &ProjectId,
    slide: &SlideId,
    r: &QcReport,
) -> patina_core::Result<Recorded> {
    let ids = std::slice::from_ref(slide);
    store
        .set_metadata(project, ids, QC_SOURCE, &pairs(r))
        .await?;
    let saved = store.load_annotations(project, slide).await?;
    let mut all = saved.features["features"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let before = all.len();
    all.retain(|f| !is_qc_feature(f));
    let removed = before - all.len();
    let tissue = tissue_features(r);
    let added = tissue.len();
    all.extend(tissue);
    store
        .save_annotations(
            project,
            slide,
            json!({ "type": "FeatureCollection", "features": all }),
            saved.revision,
        )
        .await?;
    Ok(Recorded { removed, added })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// White glass with a pink disc of `r` pixels; `sharp` adds nuclei.
    fn slide(w: u32, h: u32, r: f64, sharp: bool) -> Rgb {
        let mut pixels = Vec::with_capacity((w * h * 3) as usize);
        let (cx, cy) = (f64::from(w) / 2.0, f64::from(h) / 2.0);
        for y in 0..h {
            for x in 0..w {
                let d = ((f64::from(x) - cx).powi(2) + (f64::from(y) - cy).powi(2)).sqrt();
                let p = if d > r {
                    [244, 244, 246]
                } else if sharp && (x * 7 + y * 13) % 5 == 0 {
                    [70, 40, 120]
                } else {
                    [222, 150, 190]
                };
                pixels.extend_from_slice(&p);
            }
        }
        Rgb {
            width: w,
            height: h,
            pixels,
        }
    }

    #[test]
    fn finds_and_measures_the_tissue() {
        // 8 µm pixels: a disc of radius 250 px has a 2 mm radius, π (2 mm)² ≈ 12.6 mm².
        let r = measure(&slide(800, 600, 250.0, true), 8.0);
        let want = std::f64::consts::PI * 2.0f64.powi(2);
        assert!((r.tissue_mm2 - want).abs() < 0.3, "{r:?}");
        assert!(r.blur < 0.1, "sharp tissue is not blurred: {}", r.blur);
        assert!(r.brightness < 200.0);
        assert_eq!(r.pen_marks, 0);
        assert_eq!(r.tissue.len(), 1);
        // A smooth disc has no texture: all blurred.
        let s = measure(&slide(800, 600, 250.0, false), 8.0);
        assert!(s.blur > 0.9, "{}", s.blur);
        // Bare glass.
        let g = measure(&slide(400, 300, 0.0, false), 8.0);
        assert_eq!(g.tissue_mm2, 0.0);
        assert!(g.tissue.is_empty());
        // Coarser pixels average down to the same area.
        let c = measure(&slide(200, 150, 62.5, true), 32.0);
        assert!((c.tissue_mm2 - want).abs() < 0.6, "{c:?}");
        let p = pairs(&r);
        assert_eq!(p[0].0, "QC tissue mm2");
        assert_eq!(
            tissue_features(&r)[0]["properties"]["classification"]["name"],
            TISSUE_CLASS
        );
    }
}
