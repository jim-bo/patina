//! Nuclei without a model: haematoxylin optical density after colour
//! deconvolution on brightfield slides, or the nuclear channel (DAPI,
//! Hoechst) of fluorescence slides, smoothed and thresholded, each
//! connected part a nucleus, and cells grown around them. In the spirit of QuPath's built-in cell
//! detection, without its watershed split of touching nuclei, so dense
//! clumps count as one. It needs no download, so a workflow can run on any
//! computer; StarDist is better.

use std::time::Instant;

use patina_core::analysis::{Detector, DetectorOutput, Progress, Region};
use patina_core::detection::{Detection, ring_centroid};
use patina_core::{Channels, TileSource};
use serde_json::{Value, json};

use crate::image::{Bands, read_region};
use crate::measure::{Poly, deconvolve_he, expand_cells, shape, shape_names};

pub const ID: &str = "nuclei-threshold";
const DEFAULT_PIXEL_UM: f64 = 0.5;
const DEFAULT_THRESHOLD: f64 = 0.2;
const DEFAULT_MIN_AREA_UM2: f64 = 10.0;
const DEFAULT_MAX_AREA_UM2: f64 = 400.0;
const DEFAULT_EXPANSION_UM: f64 = 5.0;
/// Analysis tiles, in analysis pixels, and their overlap.
const TILE: usize = 1024;
const PAD: usize = 32;

pub struct ThresholdDetector;

struct Params {
    pixel_um: f64,
    /// Haematoxylin OD on brightfield; on fluorescence, the nuclear
    /// channel's intensity (`None`: Otsu's threshold on the region).
    threshold: Option<f32>,
    channel: Option<String>,
    min_px: usize,
    max_px: usize,
    expand_um: f64,
}

fn params(p: &Value) -> Result<Params, String> {
    let f = |k: &str, d: f64| p[k].as_f64().unwrap_or(d);
    let pixel_um = f("pixel_size_um", DEFAULT_PIXEL_UM);
    if !(0.1..=4.0).contains(&pixel_um) {
        return Err("pixel_size_um must be between 0.1 and 4".into());
    }
    let px2 = pixel_um * pixel_um;
    let (lo, hi) = (
        f("min_area_um2", DEFAULT_MIN_AREA_UM2),
        f("max_area_um2", DEFAULT_MAX_AREA_UM2),
    );
    if lo < 0.0 || hi <= lo {
        return Err("min_area_um2 must be below max_area_um2".into());
    }
    let expand_um = f("cell_expansion_um", DEFAULT_EXPANSION_UM);
    if !(0.0..=100.0).contains(&expand_um) {
        return Err("cell_expansion_um must be between 0 and 100".into());
    }
    Ok(Params {
        pixel_um,
        threshold: p["threshold"].as_f64().map(|t| t as f32),
        channel: p["channel"].as_str().map(str::to_owned),
        min_px: (lo / px2).ceil().max(1.0) as usize,
        max_px: (hi / px2).floor().max(1.0) as usize,
        expand_um,
    })
}

fn blur(v: &[f32], w: usize, h: usize) -> Vec<f32> {
    // 1-2-1 twice: about a Gaussian of one pixel.
    let mut tmp = vec![0f32; v.len()];
    for y in 0..h {
        for x in 0..w {
            let l = v[y * w + x.saturating_sub(1)];
            let r = v[y * w + (x + 1).min(w - 1)];
            tmp[y * w + x] = (l + 2.0 * v[y * w + x] + r) / 4.0;
        }
    }
    let mut out = vec![0f32; v.len()];
    for y in 0..h {
        for x in 0..w {
            let u = tmp[y.saturating_sub(1) * w + x];
            let d = tmp[(y + 1).min(h - 1) * w + x];
            out[y * w + x] = (u + 2.0 * tmp[y * w + x] + d) / 4.0;
        }
    }
    out
}

/// Connected parts of `mask` (4-connected), each as its pixel indices.
fn parts(mask: &[bool], w: usize, h: usize) -> Vec<Vec<usize>> {
    let mut seen = vec![false; mask.len()];
    let mut out = Vec::new();
    for start in 0..mask.len() {
        if !mask[start] || seen[start] {
            continue;
        }
        seen[start] = true;
        let mut part = vec![start];
        let mut i = 0;
        while i < part.len() {
            let p = part[i];
            let (x, y) = (p % w, p / w);
            let mut push = |q: usize| {
                if mask[q] && !seen[q] {
                    seen[q] = true;
                    part.push(q);
                }
            };
            if x > 0 {
                push(p - 1);
            }
            if x + 1 < w {
                push(p + 1);
            }
            if y > 0 {
                push(p - w);
            }
            if y + 1 < h {
                push(p + w);
            }
            i += 1;
        }
        out.push(part);
    }
    out
}

/// A part's outline in tile pixels.
fn outline(part: &[usize], w: usize) -> Option<Poly> {
    let (mut x0, mut y0, mut x1, mut y1) = (usize::MAX, usize::MAX, 0, 0);
    for &p in part {
        let (x, y) = (p % w, p / w);
        x0 = x0.min(x);
        y0 = y0.min(y);
        x1 = x1.max(x);
        y1 = y1.max(y);
    }
    let (bw, bh) = (x1 - x0 + 1, y1 - y0 + 1);
    let mut m = vec![false; bw * bh];
    for &p in part {
        m[(p / w - y0) * bw + (p % w - x0)] = true;
    }
    let mp = patina_core::wand::mask_to_polygons(&m, bw, bh);
    let poly =
        mp.0.iter()
            .max_by(|a, b| geo::Area::unsigned_area(*a).total_cmp(&geo::Area::unsigned_area(*b)))?;
    let mut ring: Poly = poly
        .exterior()
        .0
        .iter()
        .map(|c| [c.x as f32 + x0 as f32, c.y as f32 + y0 as f32])
        .collect();
    // The ring closes on its first point; the measurements want it open.
    if ring.len() > 1 && ring.first() == ring.last() {
        ring.pop();
    }
    (ring.len() >= 4).then(|| smooth(&ring))
}

/// Cut the corners of a pixel-edge outline: each edge's midpoint becomes
/// a vertex, twice. The staircase of a traced mask is longer than the
/// boundary it follows (a disc's is 4/π too long), which made round nuclei
/// measure a circularity near 0.4 (N24); the cut outline is close to the
/// true boundary and still holds the same pixels' centres.
fn smooth(ring: &[[f32; 2]]) -> Poly {
    let mut r = ring.to_vec();
    for _ in 0..2 {
        let n = r.len();
        r = (0..n)
            .map(|i| {
                let (a, b) = (r[i], r[(i + 1) % n]);
                [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0]
            })
            .collect();
    }
    r
}

impl Detector for ThresholdDetector {
    fn id(&self) -> &str {
        ID
    }

    fn label(&self) -> &str {
        "Nuclei by threshold (no model)"
    }

    fn description(&self) -> &str {
        "Nuclei from the haematoxylin stain (brightfield) or the nuclear channel (fluorescence) alone: a threshold, and each connected part a nucleus, with cells grown around them. Needs no model download; touching nuclei are not split, so StarDist counts dense tissue better."
    }

    fn params(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "pixel_size_um": {"type": "number", "description": format!("Resolution to run at, µm per pixel (default {DEFAULT_PIXEL_UM})")},
                "threshold": {"type": "number", "description": format!("Brightfield: haematoxylin optical density a nucleus is darker than (default {DEFAULT_THRESHOLD}). Fluorescence: nuclear channel intensity a nucleus is brighter than (default: Otsu's threshold)")},
                "channel": {"type": "string", "description": "Fluorescence: the nuclear channel (default: one named DNA, DAPI, Hoechst or nuclear, else the first)"},
                "min_area_um2": {"type": "number", "description": format!("Smallest nucleus, µm² (default {DEFAULT_MIN_AREA_UM2})")},
                "max_area_um2": {"type": "number", "description": format!("Largest nucleus, µm² (default {DEFAULT_MAX_AREA_UM2})")},
                "cell_expansion_um": {"type": "number", "description": format!("Grow cells this far around nuclei; 0 for nuclei only (default {DEFAULT_EXPANSION_UM})")}
            }
        })
    }

    fn detect(
        &self,
        source: &dyn TileSource,
        region: &Region,
        params_in: &Value,
        progress: &Progress,
    ) -> Result<DetectorOutput, String> {
        let started = Instant::now();
        let p = params(params_in)?;
        let info = source.info();
        // The nuclear channel of a fluorescence slide.
        let nuclear: Option<u32> = match &info.channels {
            Channels::Rgb => None,
            Channels::Multi { channels, .. } => {
                let names: Vec<String> = channels.iter().map(|c| c.name.to_lowercase()).collect();
                let i = match &p.channel {
                    Some(c) => names
                        .iter()
                        .position(|n| *n == c.to_lowercase())
                        .ok_or_else(|| format!("no channel {c}"))?,
                    None => names
                        .iter()
                        .position(|n| {
                            ["dna", "dapi", "hoechst", "nuclear", "nuclei"]
                                .iter()
                                .any(|k| n.contains(k))
                        })
                        .unwrap_or(0),
                };
                Some(i as u32)
            }
        };
        let mpp = info.microns_per_pixel.filter(|m| *m > 0.0);
        // Level-0 pixels per analysis pixel.
        let ds = mpp.map_or(1.0, |m| (p.pixel_um / m).max(1.0));
        let um = mpp.map_or(1.0, |m| m * ds);
        let unit = if mpp.is_some() { "µm" } else { "px" };
        let [rx0, ry0, rx1, ry1] = region.bounds;
        let (aw, ah) = (
            ((rx1 - rx0) / ds).ceil().max(1.0) as usize,
            ((ry1 - ry0) / ds).ceil().max(1.0) as usize,
        );
        let (nx, ny) = (aw.div_ceil(TILE), ah.div_ceil(TILE));
        let threshold = match (nuclear, p.threshold) {
            (None, t) => t.unwrap_or(DEFAULT_THRESHOLD as f32),
            (Some(_), Some(t)) => t,
            (Some(c), None) => {
                // Otsu's threshold on an overview of the region.
                let k = (aw.max(ah) as f64 / 1024.0).max(1.0);
                let (w, h) = (
                    (aw as f64 / k).ceil() as usize,
                    (ah as f64 / k).ceil() as usize,
                );
                let img = read_region(source, rx0, ry0, w, h, ds * k, Bands::Some(&[c]), 0.0)
                    .map_err(|e| e.to_string())?;
                patina_core::multiplex::auto_threshold(
                    &img.data,
                    patina_core::multiplex::AutoMethod::Otsu,
                )
                .ok_or("the nuclear channel is empty here")?
            }
        };
        progress.set_total(nx * ny);
        progress.set_message("Finding nuclei");
        let mut nuclei: Vec<Poly> = Vec::new();
        for ty in 0..ny {
            for tx in 0..nx {
                if progress.cancelled() {
                    return Err(patina_core::analysis::CANCELLED.into());
                }
                // The tile with its margin, in analysis pixels.
                let (cx0, cy0) = (tx * TILE, ty * TILE);
                let ox = cx0 as f64 - PAD as f64;
                let oy = cy0 as f64 - PAD as f64;
                let (w, h) = (TILE + 2 * PAD, TILE + 2 * PAD);
                let (bands, fill) = match &nuclear {
                    Some(c) => (Bands::Some(std::slice::from_ref(c)), 0.0),
                    None => (Bands::All, 255.0),
                };
                let img = read_region(source, rx0 + ox * ds, ry0 + oy * ds, w, h, ds, bands, fill)
                    .map_err(|e| e.to_string())?;
                let signal: Vec<f32> = if nuclear.is_some() {
                    img.data.clone()
                } else {
                    let he = deconvolve_he(&img);
                    (0..w * h).map(|i| he.data[i * 2]).collect()
                };
                let signal = blur(&signal, w, h);
                let mask: Vec<bool> = signal.iter().map(|&v| v > threshold).collect();
                for part in parts(&mask, w, h) {
                    if part.len() < p.min_px || part.len() > p.max_px {
                        continue;
                    }
                    let Some(ring) = outline(&part, w) else {
                        continue;
                    };
                    // Each nucleus belongs to the tile its centre is in.
                    let c = ring_centroid(&ring);
                    let (lx, ly) = (c[0] - PAD as f64, c[1] - PAD as f64);
                    if lx < 0.0 || ly < 0.0 || lx >= TILE as f64 || ly >= TILE as f64 {
                        continue;
                    }
                    // In level-0 pixels.
                    let ring: Poly = ring
                        .iter()
                        .map(|q| {
                            [
                                (rx0 + (ox + f64::from(q[0])) * ds) as f32,
                                (ry0 + (oy + f64::from(q[1])) * ds) as f32,
                            ]
                        })
                        .collect();
                    let c0 = ring_centroid(&ring);
                    if region.contains([c0[0], c0[1]]) {
                        nuclei.push(ring);
                    }
                }
                progress.step();
            }
        }
        let cells = if p.expand_um > 0.0 {
            expand_cells(&nuclei, (p.expand_um / um * ds) as f32)
        } else {
            nuclei.clone()
        };
        let names = shape_names(unit);
        let mut columns: Vec<String> = names.iter().map(|n| format!("Nucleus: {n}")).collect();
        columns.extend(names.iter().map(|n| format!("Cell: {n}")));
        let scale = mpp.unwrap_or(1.0);
        let rows = nuclei
            .into_iter()
            .zip(cells)
            .map(|(n, c)| {
                let mut v: Vec<f32> = shape(&n, scale).iter().map(|x| *x as f32).collect();
                v.extend(shape(&c, scale).iter().map(|x| *x as f32));
                (
                    Detection {
                        id: 0,
                        nucleus: n,
                        cell: c,
                        class: None,
                        parent: region.parent.clone(),
                    },
                    v,
                )
            })
            .collect();
        Ok(DetectorOutput {
            columns,
            rows,
            run: json!({
                "detector": ID,
                "pixel_size_um": p.pixel_um,
                "threshold": threshold,
                "channel": nuclear,
                "cell_expansion_um": p.expand_um,
                "seconds": started.elapsed().as_secs_f64(),
            }),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_dark_blobs_and_skips_specks() {
        // Two 9 x 9 dark blobs and a 1-pixel speck on pink.
        let (w, h) = (64usize, 40usize);
        let mut img = vec![[235u8, 170, 200]; w * h];
        for (bx, by) in [(10usize, 10usize), (40, 20)] {
            for y in by..by + 9 {
                for x in bx..bx + 9 {
                    img[y * w + x] = [60, 40, 120];
                }
            }
        }
        img[35 * w + 5] = [60, 40, 120];
        let rgb = crate::image::Image {
            width: w,
            height: h,
            channels: 3,
            data: img
                .iter()
                .flat_map(|p| p.iter().map(|&v| f32::from(v)))
                .collect(),
        };
        let he = deconvolve_he(&rgb);
        let hema = blur(
            &(0..w * h).map(|i| he.data[i * 2]).collect::<Vec<_>>(),
            w,
            h,
        );
        let mask: Vec<bool> = hema.iter().map(|&v| v > DEFAULT_THRESHOLD as f32).collect();
        let found: Vec<Vec<usize>> = parts(&mask, w, h)
            .into_iter()
            .filter(|p| p.len() >= 8)
            .collect();
        assert_eq!(found.len(), 2);
        let ring = outline(&found[0], w).unwrap();
        let c = ring_centroid(&ring);
        assert!(
            (c[0] - 14.5).abs() < 1.5 && (c[1] - 14.5).abs() < 1.5,
            "{c:?}"
        );
        assert!(params(&json!({"min_area_um2": 50, "max_area_um2": 10})).is_err());
    }

    /// N24: round nuclei measured a circularity of 0.37 from the pixel
    /// staircase of their outline.
    #[test]
    fn round_nuclei_measure_round() {
        for r in [4.0f32, 6.0, 10.0] {
            let w = 40usize;
            let part: Vec<usize> = (0..w * w)
                .filter(|i| {
                    let (x, y) = ((i % w) as f32 + 0.5, (i / w) as f32 + 0.5);
                    (x - 20.0).powi(2) + (y - 20.0).powi(2) <= r * r
                })
                .collect();
            let ring = outline(&part, w).unwrap();
            let [area, _, circ, ..] = crate::measure::shape(&ring, 1.0);
            let disc = std::f64::consts::PI * f64::from(r * r);
            assert!(circ > 0.85, "radius {r}: circularity {circ}");
            assert!(
                (area / disc - 1.0).abs() < 0.15,
                "radius {r}: area {area} vs {disc}"
            );
        }
    }
}
