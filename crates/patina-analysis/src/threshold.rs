//! Nuclei without a model: haematoxylin optical density on brightfield
//! slides, after separating the slide's two stains, or the nuclear channel (DAPI,
//! Hoechst) of fluorescence slides, smoothed and thresholded, each
//! connected part a nucleus, and cells grown around them. In the spirit of QuPath's built-in cell
//! detection, without its watershed split of touching nuclei, so dense
//! clumps count as one. It needs no download, so a workflow can run on any
//! computer; StarDist is better.

use std::time::Instant;

use patina_core::analysis::{Detector, DetectorOutput, MadeFor, Plan, Progress, Region, Share};
use patina_core::detection::{Detection, ring_area, ring_centroid};
use patina_core::stain::Stain;
use patina_core::{Channels, TileSource};
use serde_json::{Value, json};

use crate::image::{Bands, read_region};
use crate::measure::{Poly, deconvolve, expand_cells, shape, shape_names};

pub const ID: &str = "nuclei-threshold";
const DEFAULT_PIXEL_UM: f64 = 0.5;
const DEFAULT_THRESHOLD: f64 = 0.2;
const DEFAULT_MIN_AREA_UM2: f64 = 10.0;
const DEFAULT_MAX_AREA_UM2: f64 = 400.0;
const DEFAULT_EXPANSION_UM: f64 = 5.0;
/// Coarser than this it finds few of the nuclei (docs/analysis.md).
const COARSEST_UM: f64 = 0.6;
/// With more than this share of the stained area in clumps too large to be a
/// nucleus, the count is said to be too low. On 38 fields with marked nuclei
/// (docs/analysis.md) most counts were good below it and poor well above it.
const CLUMPED: f64 = 1.0 / 3.0;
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
    /// The areas a nucleus may have, as the table reports them.
    area_um2: [f64; 2],
    /// What a brightfield slide is stained with; `None` when nobody said.
    stain: Option<Stain>,
    expand_um: f64,
    skip_empty: bool,
    compact: bool,
}

/// Where a run looks.
struct Grid {
    p: Params,
    /// The nuclear channel of a fluorescence slide.
    nuclear: Option<u32>,
    /// Level-0 pixels per analysis pixel.
    ds: f64,
    /// The region's size in analysis pixels, and in tiles.
    size: [usize; 2],
    n: [usize; 2],
    /// The tiles to look at.
    tiles: Vec<usize>,
}

impl Grid {
    fn new(source: &dyn TileSource, region: &Region, p: &Value) -> Result<Self, String> {
        let p = params(p)?;
        let info = source.info();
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
        let ds = mpp.map_or(1.0, |m| (p.pixel_um / m).max(1.0));
        let across = |v: f64| (v / ds).ceil().max(1.0) as usize;
        let size = [across(region.width()), across(region.height())];
        let n = size.map(|v| v.div_ceil(TILE));
        let mut tiles: Vec<usize> = (0..n[0] * n[1]).collect();
        if p.skip_empty {
            let (bands, fill) = input(&nuclear);
            let at = [region.bounds[0], region.bounds[1]];
            let step = TILE as f64 * ds;
            let seen = crate::empty::something(source, at, step, n, bands, fill)?;
            tiles.retain(|&k| seen[k]);
        }
        Ok(Self {
            p,
            nuclear,
            ds,
            size,
            n,
            tiles,
        })
    }
}

/// What to read, and what there is off the slide.
fn input(nuclear: &Option<u32>) -> (Bands<'_>, f32) {
    match nuclear {
        Some(c) => (Bands::Some(std::slice::from_ref(c)), 0.0),
        None => (Bands::All, 255.0),
    }
}

fn params(p: &Value) -> Result<Params, String> {
    let f = |k: &str, d: f64| p[k].as_f64().unwrap_or(d);
    let pixel_um = f("pixel_size_um", DEFAULT_PIXEL_UM);
    if !(0.1..=4.0).contains(&pixel_um) {
        return Err("pixel_size_um must be between 0.1 and 4".into());
    }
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
        area_um2: [lo, hi],
        stain: Stain::from_params(p)?,
        expand_um,
        skip_empty: p["skip_empty"].as_bool().unwrap_or(false),
        compact: p["compact"].as_bool().unwrap_or(false),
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
                "min_area_um2": {"type": "number", "description": format!("Smallest nucleus, µm², by the area in the table (default {DEFAULT_MIN_AREA_UM2})")},
                "max_area_um2": {"type": "number", "description": format!("Largest nucleus, µm², by the area in the table (default {DEFAULT_MAX_AREA_UM2})")},
                "cell_expansion_um": {"type": "number", "description": format!("Grow cells this far around nuclei; 0 for nuclei only (default {DEFAULT_EXPANSION_UM})")},
                "stain": {"type": "string", "enum": ["H&E", "H-DAB"], "description": "Brightfield: what the slide is stained with, to tell haematoxylin from the other stain; H-DAB for IHC. Default: what the slide's Stain value says, else H&E"},
                "skip_empty": {"type": "boolean", "description": "Leave out glass and dark background: for whole slides (default false)"},
                "compact": {"type": "boolean", "description": "Keep the nuclei only (default false)"}
            }
        })
    }

    fn made_for(&self) -> MadeFor {
        let brown = "On an immunostain this method misses many strongly brown nuclei. Check the \
                     outlines before you use a count or a percentage of positive cells.";
        MadeFor {
            coarsest_um: Some(COARSEST_UM),
            stains: [(Stain::HDab.id().to_owned(), brown.to_owned())].into(),
        }
    }

    fn detect(
        &self,
        source: &dyn TileSource,
        region: &Region,
        params_in: &Value,
        progress: &Progress,
    ) -> Result<DetectorOutput, String> {
        let all = self.detect_share(source, region, params_in, Share::ALL, progress)?;
        self.join(vec![all])
    }

    fn plan(
        &self,
        source: &dyn TileSource,
        region: &Region,
        params_in: &Value,
    ) -> Result<Option<Plan>, String> {
        let grid = Grid::new(source, region, params_in)?;
        let mpp = source.info().microns_per_pixel.filter(|m| *m > 0.0);
        let side_mm = |m: f64| TILE as f64 * grid.ds * m / 1000.0;
        let tiles = grid.tiles.len();
        Ok(Some(Plan {
            tiles,
            area_mm2: mpp.map(|m| tiles as f64 * side_mm(m).powi(2)),
        }))
    }

    /// The nuclei of a share, without cells or measurements: a cell stops
    /// where the next one begins, and that may be another share's.
    fn detect_share(
        &self,
        source: &dyn TileSource,
        region: &Region,
        params_in: &Value,
        share: Share,
        progress: &Progress,
    ) -> Result<DetectorOutput, String> {
        let started = Instant::now();
        let Grid {
            p,
            nuclear,
            ds,
            size: [aw, ah],
            n: [nx, _],
            tiles,
        } = Grid::new(source, region, params_in)?;
        let mpp = source.info().microns_per_pixel.filter(|m| *m > 0.0);
        let [rx0, ry0, ..] = region.bounds;
        // The pixels it reads: the slide's own, where those are coarser than
        // asked for.
        let read_um = mpp.map_or(p.pixel_um, |m| m * ds);
        // µm² per level-0 pixel, as the table has it.
        let um2 = (read_um / ds).powi(2);
        let stain = p.stain.unwrap_or_default();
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
        let tiles = &tiles[share.range(tiles.len())];
        progress.set_total(tiles.len());
        progress.set_message("Finding nuclei");
        let mut nuclei: Vec<Poly> = Vec::new();
        // Pixels above the threshold, and those of them in clumps left out
        // as too large.
        let (mut stained, mut clumped) = (0usize, 0usize);
        for k in tiles {
            let (tx, ty) = (k % nx, k / nx);
            if progress.cancelled() {
                return Err(patina_core::analysis::CANCELLED.into());
            }
            // The tile with its margin, in analysis pixels.
            let (cx0, cy0) = (tx * TILE, ty * TILE);
            let ox = cx0 as f64 - PAD as f64;
            let oy = cy0 as f64 - PAD as f64;
            let (w, h) = (TILE + 2 * PAD, TILE + 2 * PAD);
            let (bands, fill) = input(&nuclear);
            let img = read_region(source, rx0 + ox * ds, ry0 + oy * ds, w, h, ds, bands, fill)
                .map_err(|e| e.to_string())?;
            let signal: Vec<f32> = if nuclear.is_some() {
                img.data.clone()
            } else {
                let stains = deconvolve(&img, stain);
                (0..w * h).map(|i| stains.data[i * 2]).collect()
            };
            let signal = blur(&signal, w, h);
            let mask: Vec<bool> = signal.iter().map(|&v| v > threshold).collect();
            for part in parts(&mask, w, h) {
                // The margin is the next tile's.
                let own = part
                    .iter()
                    .filter(|&&q| {
                        (PAD..PAD + TILE).contains(&(q % w)) && (PAD..PAD + TILE).contains(&(q / w))
                    })
                    .count();
                stained += own;
                if part.len() as f64 * ds * ds * um2 > p.area_um2[1] {
                    clumped += own;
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
                // By the area of the outline, which the table reports: its
                // corners are cut, so it is less than that of the pixels.
                let area = ring_area(&ring) * um2;
                if area < p.area_um2[0] || area > p.area_um2[1] {
                    continue;
                }
                let c0 = ring_centroid(&ring);
                if region.contains([c0[0], c0[1]]) {
                    nuclei.push(ring);
                }
            }
            progress.step();
        }
        let nuclei = nuclei.into_iter().map(|nucleus| {
            let d = Detection {
                nucleus,
                parent: region.parent.clone(),
                ..Default::default()
            };
            (d, Vec::new())
        });
        Ok(DetectorOutput {
            columns: Vec::new(),
            rows: nuclei.collect(),
            run: json!({
                "detector": ID,
                "name": "Nuclei by threshold",
                "region": region.bounds,
                "parent": region.parent,
                "pixel_size_um": read_um,
                "slide_pixel_size_um": mpp,
                "threshold": threshold,
                "threshold_of": if nuclear.is_some() { "nuclear channel intensity" } else { "haematoxylin optical density" },
                "min_area_um2": p.area_um2[0],
                "max_area_um2": p.area_um2[1],
                "stain": nuclear.is_none().then(|| stain.id()),
                "stain_assumed": (nuclear.is_none() && p.stain.is_none()).then_some(true),
                "cautions": self.made_for().cautions(mpp, p.stain, params_in),
                "channel": nuclear,
                "cell_expansion_um": p.expand_um,
                "skip_empty": p.skip_empty,
                "compact": p.compact,
                "tiles": tiles.len(),
                "stained_px": stained,
                "clumped_px": clumped,
                "seconds": started.elapsed().as_secs_f64(),
            }),
        })
    }

    fn join(&self, shares: Vec<DetectorOutput>) -> Result<DetectorOutput, String> {
        let started = Instant::now();
        let mut shares = shares.into_iter();
        let mut first = shares.next().ok_or("no shares")?;
        let mut run = first.run.take();
        let mut tiles = run["tiles"].as_u64().unwrap_or(0);
        let mut seconds = run["seconds"].as_f64().unwrap_or(0.0);
        let count = |run: &Value, k: &str| run[k].as_u64().unwrap_or(0);
        let mut stained = count(&run, "stained_px");
        let mut clumped = count(&run, "clumped_px");
        let mut found = first.rows;
        for s in shares {
            if s.run["threshold"] != run["threshold"] {
                return Err("the shares are not of the same run".into());
            }
            tiles += count(&s.run, "tiles");
            stained += count(&s.run, "stained_px");
            clumped += count(&s.run, "clumped_px");
            seconds = seconds.max(s.run["seconds"].as_f64().unwrap_or(0.0));
            found.extend(s.rows);
        }
        let mpp = run["slide_pixel_size_um"].as_f64();
        let scale = mpp.unwrap_or(1.0);
        let names = shape_names(if mpp.is_some() { "µm" } else { "px" });
        let mut columns: Vec<String> = names.iter().map(|n| format!("Nucleus: {n}")).collect();
        let measured = |p: &Poly| shape(p, scale).map(|x| x as f32);
        for (d, v) in &mut found {
            v.extend(measured(&d.nucleus));
        }
        if run["compact"] != true {
            columns.extend(names.iter().map(|n| format!("Cell: {n}")));
            let expand = run["cell_expansion_um"].as_f64().unwrap_or(0.0) / scale;
            let nuclei: Vec<Poly> = found.iter().map(|(d, _)| d.nucleus.clone()).collect();
            let cells = if expand > 0.0 {
                expand_cells(&nuclei, expand as f32)
            } else {
                nuclei
            };
            for ((d, v), cell) in found.iter_mut().zip(cells) {
                v.extend(measured(&cell));
                d.cell = cell;
            }
        }
        // Kept as the share, which says it for any size of region.
        if let Some(run) = run.as_object_mut() {
            run.remove("stained_px");
            run.remove("clumped_px");
        }
        let share = clumped as f64 / stained.max(1) as f64;
        run["clumped_share"] = json!((share * 1000.0).round() / 1000.0);
        if share > CLUMPED
            && let Some(said) = run["cautions"].as_array_mut()
        {
            said.push(json!(format!(
                "Nuclei are probably missing from this count: {:.0}% of the stained area is in clumps \
                 too large to be one nucleus, which were left out. This method can't separate \
                 touching nuclei or work on dark, thick sections. StarDist counts them better.",
                (share * 100.0).min(99.0)
            )));
        }
        run["tiles"] = json!(tiles);
        run["objects"] = json!(found.len());
        run["seconds"] = json!(seconds + started.elapsed().as_secs_f64());
        Ok(DetectorOutput {
            columns,
            rows: found,
            run,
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
        let he = deconvolve(&rgb, Stain::He);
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

    /// A slide with a round nucleus of each radius (µm), in optical densities
    /// of `stain`'s two colours, at `mpp` µm per pixel.
    fn nuclei(radii: &[f64], stain: Stain, od: [f64; 2], mpp: f64) -> crate::memory::MemorySource {
        let side = (30.0 / mpp).round() as usize;
        let (w, h) = (side * radii.len(), side);
        let mut px = vec![255u8; w * h * 3];
        let unit = stain.vectors().map(|v| {
            let l = v.iter().map(|x| x * x).sum::<f64>().sqrt();
            v.map(|x| x / l)
        });
        for (i, r) in radii.iter().enumerate() {
            let c = [(side * i) as f64 + side as f64 / 2.0, side as f64 / 2.0];
            for y in 0..h {
                for x in 0..w {
                    let d = (x as f64 + 0.5 - c[0]).hypot(y as f64 + 0.5 - c[1]) * mpp;
                    if d <= *r {
                        for b in 0..3 {
                            let od = od[0] * unit[0][b] + od[1] * unit[1][b];
                            px[(y * w + x) * 3 + b] = (255.0 * 10f64.powf(-od)).round() as u8;
                        }
                    }
                }
            }
        }
        crate::memory::MemorySource::rgb(w as u32, h as u32, px, Some(mpp))
    }

    fn found(src: &dyn TileSource, params: Value) -> DetectorOutput {
        let info = src.info();
        let all = Region::rect(0.0, 0.0, info.width() as f64, info.height() as f64);
        ThresholdDetector
            .detect(src, &all, &params, &Progress::new())
            .unwrap()
    }

    /// Issue 775: the limit went by pixels, the table by the outline, whose
    /// corners are cut.
    #[test]
    fn no_nucleus_in_the_table_is_outside_the_limits() {
        // From 3 to 80 µm², in small steps.
        let radii: Vec<f64> = (0..80).map(|i| 1.0 + f64::from(i) * 0.05).collect();
        for mpp in [0.25, 0.5, 1.0] {
            let src = nuclei(&radii, Stain::He, [0.8, 0.0], mpp);
            let limits = json!({ "min_area_um2": 10, "max_area_um2": 40 });
            let out = found(&src, limits);
            let area = out.columns.iter().position(|c| c == "Nucleus: Area µm^2");
            let areas: Vec<f32> = out.rows.iter().map(|r| r.1[area.unwrap()]).collect();
            assert!(areas.len() > 10, "{mpp}: {areas:?}");
            assert!(
                areas.iter().all(|a| (10.0..=40.0).contains(a)),
                "{mpp}: {areas:?}"
            );
            assert_eq!(out.run["min_area_um2"], 10.0);
        }
    }

    /// Issue 736: on a slide coarser than the pixel size asked for, the
    /// limits were taken for pixels of that size, so that at 2 µm per pixel
    /// only nuclei of 160 µm² and more were kept.
    #[test]
    fn limits_are_in_the_slides_own_microns() {
        let src = nuclei(&[5.0; 6], Stain::He, [0.8, 0.0], 2.0);
        let out = found(&src, json!({}));
        assert_eq!(out.rows.len(), 6);
        assert_eq!(out.run["pixel_size_um"], 2.0);
        let said = out.run["cautions"][0].as_str().unwrap();
        assert!(said.contains("2 µm per pixel"), "{said}");
    }

    /// Issue 737: H&E's colours took haematoxylin away from brown nuclei.
    #[test]
    fn an_immunostain_is_separated_as_one() {
        let src = nuclei(&[4.0; 5], Stain::HDab, [0.27, 1.0], 0.5);
        let ihc = found(&src, json!({ "stain": "H-DAB" }));
        assert_eq!(ihc.rows.len(), 5);
        assert_eq!(ihc.run["stain"], "H-DAB");
        assert!(ihc.run["stain_assumed"].is_null());
        assert!(ihc.run["cautions"].to_string().contains("immunostain"));
        let he = found(&src, json!({}));
        assert_eq!(he.rows.len(), 0);
        assert_eq!(he.run["stain_assumed"], true);
        assert!(he.run["cautions"].as_array().unwrap().is_empty());
    }

    /// Issue 924: a clump larger than any nucleus was left out without a word.
    #[test]
    fn says_so_when_clumps_were_left_out() {
        let said = |radii: &[f64]| {
            let out = found(&nuclei(radii, Stain::He, [0.8, 0.0], 0.5), json!({}));
            (out.rows.len(), out.run["cautions"].to_string(), out.run)
        };
        // Four nuclei beside a clump of 14 µm radius, 616 µm².
        let (n, cautions, run) = said(&[4.0, 4.0, 14.0, 4.0, 4.0]);
        assert_eq!(n, 4);
        assert!(
            cautions.contains("% of the stained area is in clumps"),
            "{cautions}"
        );
        assert!(run["stained_px"].is_null());
        // Nuclei that lie apart: nothing to say.
        let (n, cautions, run) = said(&[4.0; 6]);
        assert_eq!((n, cautions.as_str()), (6, "[]"));
        assert_eq!(run["clumped_share"], 0.0);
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
