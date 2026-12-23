//! StarDist cell detection over a slide region, as a [`Detector`].

use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use patina_core::analysis::CANCELLED;
use patina_core::detection::ring_centroid;
use patina_core::{Channels, Detection, Detector, DetectorOutput, Progress, Region, TileSource};
use serde_json::{Value, json};

use crate::image::{Bands, Image, percentiles, read_region};
use crate::measure::{self, Poly};
use crate::model::{InputKind, ModelCard, WeightsFormat};
use crate::net::{Network, TractNetwork};
use crate::stardist;
use crate::stardist_net::StarDistNet;

/// Default cell expansion around each nucleus, as QuPath's.
pub const DEFAULT_CELL_EXPANSION_UM: f64 = 5.0;

/// Largest side, in pixels, of the image percentiles are computed from.
const NORMALISE_MAX_SIDE: usize = 2048;

/// Parameters of one run, after defaults are applied.
#[derive(Debug, Clone, PartialEq)]
pub struct Params {
    /// Nuclear channel for fluorescence models.
    pub channel: Option<usize>,
    pub pixel_size_um: f64,
    pub prob_threshold: f32,
    pub nms_threshold: f32,
    /// 0 for nuclei only.
    pub cell_expansion_um: f64,
    pub measure: bool,
    pub threads: usize,
}

/// A StarDist model as a detector. The network loads on first use.
pub struct StarDistDetector {
    card: ModelCard,
    id: String,
    label: String,
    description: String,
    net: Mutex<Option<Arc<dyn Network>>>,
    /// Swapped in by tests and benchmarks; normally `None`.
    custom: Option<Arc<dyn Network>>,
}

impl StarDistDetector {
    pub fn new(card: ModelCard) -> Self {
        let what = match card.input {
            InputKind::Rgb => "brightfield H&E",
            InputKind::Nuclear => "a nuclear channel (DAPI, Hoechst) of fluorescence or multiplex",
            InputKind::CytoNuclear => "cells",
        };
        Self {
            id: card.name.clone(),
            label: format!("Cell detection: {}", card.title),
            description: format!(
                "Find nuclei in {what} with StarDist, grow cells around them and measure shape and \
                 intensity per channel. Model licence {}; trained on {}.",
                if card.licence.is_empty() {
                    "not stated"
                } else {
                    &card.licence
                },
                if card.training_data.is_empty() {
                    "unstated data"
                } else {
                    &card.training_data
                },
            ),
            card,
            net: Mutex::new(None),
            custom: None,
        }
    }

    /// Use `net` in place of the ONNX file (tests).
    pub fn with_network(mut self, net: Arc<dyn Network>) -> Self {
        self.custom = Some(net);
        self
    }

    pub fn card(&self) -> &ModelCard {
        &self.card
    }

    fn network(&self) -> Result<Arc<dyn Network>, String> {
        if let Some(n) = &self.custom {
            return Ok(n.clone());
        }
        let mut slot = self.net.lock().expect("network lock");
        if let Some(n) = slot.as_ref() {
            return Ok(n.clone());
        }
        let path = self.card.weights_path();
        let n: Arc<dyn Network> = match self.card.format {
            WeightsFormat::Onnx => Arc::new(TractNetwork::load(
                &path,
                self.card.tile_size,
                self.card.channels_in,
            )?),
            WeightsFormat::KerasH5 => Arc::new(StarDistNet::load(&path, self.card.grid)?),
            WeightsFormat::Pytorch | WeightsFormat::Safetensors => {
                return Err(format!(
                    "{}: StarDist weights are Keras or ONNX files",
                    self.card.title
                ));
            }
        };
        *slot = Some(n.clone());
        Ok(n)
    }

    /// Fill in defaults and check `params` against the slide.
    pub fn params(&self, source: &dyn TileSource, params: &Value) -> Result<Params, String> {
        let info = source.info();
        let card = &self.card;
        fits_input(card, &info.channels)?;
        let channel = match card.input {
            InputKind::Rgb => None,
            InputKind::Nuclear => {
                let Channels::Multi { channels, .. } = &info.channels else {
                    unreachable!("fits_input checked");
                };
                let names: Vec<String> = channels.iter().map(|c| c.name.clone()).collect();
                Some(match &params["channel"] {
                    Value::Number(n) => {
                        let i = n.as_u64().unwrap_or(u64::MAX) as usize;
                        if i >= names.len() {
                            return Err(format!("no channel {i}; the slide has {}", names.len()));
                        }
                        i
                    }
                    Value::String(s) => names
                        .iter()
                        .position(|n| n.eq_ignore_ascii_case(s))
                        .ok_or_else(|| format!("no channel named {s:?}; channels: {names:?}"))?,
                    _ => nuclear_channel(&names),
                })
            }
            InputKind::CytoNuclear => {
                return Err(format!("{} is not a StarDist model", card.title));
            }
        };
        let f = |k: &str| params[k].as_f64();
        let pixel = f("pixel_size_um").unwrap_or(card.pixel_size_um);
        if pixel.is_nan() || pixel <= 0.0 {
            return Err("pixel_size_um must be positive".into());
        }
        let expand = f("cell_expansion_um").unwrap_or(DEFAULT_CELL_EXPANSION_UM);
        if !(0.0..=100.0).contains(&expand) {
            return Err("cell_expansion_um must be between 0 and 100".into());
        }
        let threads = params["threads"]
            .as_u64()
            .map(|t| t.max(1) as usize)
            .unwrap_or_else(|| std::thread::available_parallelism().map_or(4, |n| n.get()));
        Ok(Params {
            channel,
            pixel_size_um: pixel,
            prob_threshold: f("prob_threshold").map_or(card.prob_threshold, |v| v as f32),
            nms_threshold: f("nms_threshold").map_or(card.nms_threshold, |v| v as f32),
            cell_expansion_um: expand,
            measure: params["measure"].as_bool().unwrap_or(true),
            threads,
        })
    }
}

/// The likely nuclear channel: the first cycle's DAPI, Hoechst or DNA by
/// name, else 0 (see [`patina_core::markers::nuclear_channel`]).
pub fn nuclear_channel(names: &[String]) -> usize {
    patina_core::markers::nuclear_channel(names)
}

/// One object found in a tile, in level-0 pixels.
struct Found {
    prob: f32,
    nucleus: Vec<[f32; 2]>,
    cell: Vec<[f32; 2]>,
    values: Vec<f32>,
}

/// Whether a model reading `card.input` can read a slide with `channels`.
fn fits_input(card: &ModelCard, channels: &Channels) -> Result<(), String> {
    match (card.input, channels) {
        (InputKind::Rgb, Channels::Multi { .. }) => Err(format!(
            "{} reads brightfield RGB slides; this slide has {} channels. Use a \
             fluorescence model with a nuclear channel.",
            card.title,
            channels.count()
        )),
        (InputKind::Nuclear, Channels::Rgb) => Err(format!(
            "{} reads one nuclear channel of a fluorescence slide; this slide is RGB \
             (brightfield). Use an H&E model.",
            card.title
        )),
        _ => Ok(()),
    }
}

impl Detector for StarDistDetector {
    fn fits(&self, channels: &Channels) -> Result<(), String> {
        fits_input(&self.card, channels)
    }

    fn id(&self) -> &str {
        &self.id
    }

    fn label(&self) -> &str {
        &self.label
    }

    fn description(&self) -> &str {
        &self.description
    }

    fn params(&self) -> Value {
        let mut schema = json!({
            "type": "object",
            "properties": {
                "pixel_size_um": {"type": "number", "description": format!("Resolution to run at, µm per pixel (default {})", self.card.pixel_size_um)},
                "prob_threshold": {"type": "number", "description": format!("Object probability threshold (default {:.3})", self.card.prob_threshold)},
                "nms_threshold": {"type": "number", "description": format!("Overlap threshold (default {})", self.card.nms_threshold)},
                "cell_expansion_um": {"type": "number", "description": "Grow cells this far around nuclei; 0 for nuclei only (default 5)"},
                "measure": {"type": "boolean", "description": "Add shape and intensity measurements (default true)"},
                "threads": {"type": "integer"}
            }
        });
        if self.card.input == InputKind::Nuclear {
            schema["properties"]["channel"] = json!({"type": ["integer", "string"], "description": "Nuclear channel (index or name); default DAPI/Hoechst by name, else 0"});
        }
        schema
    }

    fn available(&self) -> Result<(), String> {
        if self.custom.is_some() {
            return Ok(());
        }
        let p = self.card.weights_path();
        if p.is_file() {
            Ok(())
        } else {
            Err(format!("model file {} is missing", p.display()))
        }
    }

    fn detect(
        &self,
        source: &dyn TileSource,
        region: &Region,
        params: &Value,
        progress: &Progress,
    ) -> Result<DetectorOutput, String> {
        let started = Instant::now();
        let p = self.params(source, params)?;
        let card = &self.card;
        let info = source.info();
        let mpp = info.microns_per_pixel;
        // Level-0 pixels per analysis pixel.
        let ds = match mpp {
            Some(m) if m > 0.0 => p.pixel_size_um / m,
            _ => 1.0,
        };
        let (unit, um) = match mpp {
            Some(m) if m > 0.0 => ("µm", ds * m),
            _ => ("px", 1.0),
        };
        let tile = card.tile_size;
        let pad = card.tile_overlap.min(tile / 4);
        let stride = tile - 2 * pad;
        let ax0 = (region.bounds[0] / ds).floor() as i64;
        let ay0 = (region.bounds[1] / ds).floor() as i64;
        let aw = ((region.bounds[2] / ds).ceil() as i64 - ax0).max(1) as usize;
        let ah = ((region.bounds[3] / ds).ceil() as i64 - ay0).max(1) as usize;
        let (nx, ny) = (aw.div_ceil(stride), ah.div_ceil(stride));
        let net = self.network()?;
        progress.set_total(nx * ny);
        progress.set_message(format!("{}: normalising", card.title));

        // Input bands, and the fill for pixels off the slide (white for
        // brightfield, black for fluorescence).
        let in_bands: Vec<u32> = p.channel.map(|c| vec![c as u32]).unwrap_or_default();
        let (bands, fill) = match card.input {
            InputKind::Rgb => (Bands::All, 255.0),
            InputKind::Nuclear | InputKind::CytoNuclear => (Bands::Some(&in_bands), 0.0),
        };
        // Percentiles over the whole region, read small enough to be quick
        // (exact for regions up to 2048 analysis pixels on a side).
        let f = (aw.max(ah) as f64 / NORMALISE_MAX_SIDE as f64).max(1.0);
        let small = read_region(
            source,
            ax0 as f64 * ds,
            ay0 as f64 * ds,
            ((aw as f64 / f).ceil() as usize).max(1),
            ((ah as f64 / f).ceil() as usize).max(1),
            ds * f,
            bands,
            fill,
        )
        .map_err(|e| e.to_string())?;
        let [plo, phi] = card.normalize_percentiles;
        let (lo, hi) = percentiles(&small.data, plo, phi);
        drop(small);

        let channel_names: Vec<String> = match &info.channels {
            Channels::Rgb => vec!["Hematoxylin OD".into(), "Eosin OD".into()],
            Channels::Multi { channels, .. } => channels.iter().map(|c| c.name.clone()).collect(),
        };
        let cells = p.cell_expansion_um > 0.0;
        let expand_px = (p.cell_expansion_um / p.pixel_size_um) as f32;

        let found: Mutex<Vec<Found>> = Mutex::new(Vec::new());
        let next = std::sync::atomic::AtomicUsize::new(0);
        let failure: Mutex<Option<String>> = Mutex::new(None);
        progress.set_message(format!("{}: detecting", card.title));
        let workers = p.threads.min(nx * ny).max(1);
        std::thread::scope(|s| {
            for _ in 0..workers {
                s.spawn(|| {
                    loop {
                        if progress.cancelled() || failure.lock().expect("lock").is_some() {
                            return;
                        }
                        let k = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        if k >= nx * ny {
                            return;
                        }
                        let (tx, ty) = ((k % nx) as i64, (k / nx) as i64);
                        let ox = ax0 + tx * stride as i64 - pad as i64;
                        let oy = ay0 + ty * stride as i64 - pad as i64;
                        let ctx = TileCtx {
                            source,
                            region,
                            card,
                            p: &p,
                            net: net.as_ref(),
                            ds,
                            um,
                            ox,
                            oy,
                            pad,
                            stride,
                            norm: (lo, hi),
                            fill,
                            cells,
                            expand_px,
                            slide_w: (info.width() as f64 / ds).floor() as i64,
                            slide_h: (info.height() as f64 / ds).floor() as i64,
                        };
                        match ctx.run() {
                            Ok(mut v) => found.lock().expect("lock").append(&mut v),
                            Err(e) => {
                                *failure.lock().expect("lock") = Some(e);
                                return;
                            }
                        }
                        progress.step();
                    }
                });
            }
        });
        if let Some(e) = failure.into_inner().expect("lock") {
            return Err(e);
        }
        if progress.cancelled() {
            return Err(CANCELLED.into());
        }

        // Objects that straddle a seam can be found by both tiles; run NMS
        // once more over everything, most probable first.
        let mut found = found.into_inner().expect("lock");
        found.sort_by(|a, b| b.prob.total_cmp(&a.prob));
        let polys: Vec<Vec<[f32; 2]>> = found.iter().map(|f| f.nucleus.clone()).collect();
        let keep: HashSet<usize> = stardist::nms(&polys, p.nms_threshold).into_iter().collect();

        let mut columns = vec!["Detection probability".to_owned()];
        if p.measure {
            let names = measure::shape_names(unit);
            columns.extend(names.iter().map(|n| format!("Nucleus: {n}")));
            if cells {
                columns.extend(names.iter().map(|n| format!("Cell: {n}")));
                columns.push("Nucleus/Cell area ratio".into());
            }
            for ch in &channel_names {
                for stat in ["mean", "std", "min", "max"] {
                    columns.push(format!("Nucleus: {ch} {stat}"));
                }
                if cells {
                    for stat in ["mean", "std"] {
                        columns.push(format!("Cytoplasm: {ch} {stat}"));
                    }
                    for stat in ["mean", "std", "min", "max"] {
                        columns.push(format!("Cell: {ch} {stat}"));
                    }
                }
            }
        }
        let rows: Vec<(Detection, Vec<f32>)> = found
            .into_iter()
            .enumerate()
            .filter(|(i, _)| keep.contains(i))
            .map(|(_, f)| {
                (
                    Detection {
                        nucleus: f.nucleus,
                        cell: f.cell,
                        parent: region.parent.clone(),
                        ..Default::default()
                    },
                    f.values,
                )
            })
            .collect();
        let secs = started.elapsed().as_secs_f64();
        let run = json!({
            "detector": self.id,
            "model": card.title,
            "model_file": card.file,
            "model_sha256": card.sha256,
            "licence": card.licence,
            "source": card.source,
            "citation": card.citation,
            "backend": "tract",
            "region": region.bounds,
            "parent": region.parent,
            "channel": p.channel.map(|c| channel_names.get(c).cloned().unwrap_or_default()),
            "pixel_size_um": p.pixel_size_um,
            "slide_pixel_size_known": mpp.is_some(),
            "prob_threshold": p.prob_threshold,
            "nms_threshold": p.nms_threshold,
            "cell_expansion_um": p.cell_expansion_um,
            "normalise": [lo, hi],
            "tiles": nx * ny,
            "objects": rows.len(),
            "seconds": (secs * 100.0).round() / 100.0,
        });
        progress.set_message(format!(
            "{}: {} objects in {secs:.1} s",
            card.title,
            rows.len()
        ));
        Ok(DetectorOutput { columns, rows, run })
    }
}

/// Everything one tile needs.
struct TileCtx<'a> {
    source: &'a dyn TileSource,
    region: &'a Region,
    card: &'a ModelCard,
    p: &'a Params,
    net: &'a dyn Network,
    ds: f64,
    um: f64,
    /// Tile origin in analysis pixels.
    ox: i64,
    oy: i64,
    pad: usize,
    stride: usize,
    norm: (f32, f32),
    fill: f32,
    cells: bool,
    expand_px: f32,
    /// Slide size in analysis pixels.
    slide_w: i64,
    slide_h: i64,
}

impl TileCtx<'_> {
    fn run(&self) -> Result<Vec<Found>, String> {
        let card = self.card;
        let t = card.tile_size;
        let info = self.source.info();
        let in_bands: Vec<u32> = self.p.channel.map(|c| vec![c as u32]).unwrap_or_default();
        // Measuring needs every channel; detection only the input ones.
        let bands = if self.p.measure || card.input == InputKind::Rgb {
            Bands::All
        } else {
            Bands::Some(&in_bands)
        };
        let img = read_region(
            self.source,
            self.ox as f64 * self.ds,
            self.oy as f64 * self.ds,
            t,
            t,
            self.ds,
            bands,
            self.fill,
        )
        .map_err(|e| e.to_string())?;
        // Mirror the slide at its edges, as StarDist pads images, so
        // objects at the edge see natural context rather than a flat fill.
        let img = reflect_outside(
            img,
            -self.ox,
            -self.oy,
            self.slide_w - self.ox,
            self.slide_h - self.oy,
        );
        let input = match (card.input, bands) {
            (InputKind::Nuclear, Bands::All) => img.select(&[self.p.channel.unwrap_or(0)]),
            _ => img.clone(),
        };
        let (lo, hi) = self.norm;
        let scale = 1.0 / (hi - lo + 1e-20);
        let mut input = input;
        for v in &mut input.data {
            *v = (*v - lo) * scale;
        }
        let out = self.net.run(&input)?;
        let (prob, dist) = pick_outputs(self.net.outputs(), out)?;
        let g = card.grid;
        let (gh, gw) = (t / g[0], t / g[1]);
        if prob.len() != gh * gw || dist.len() != gh * gw * card.n_rays {
            return Err(format!(
                "model output has {} probabilities and {} distances; expected {}x{} grid with {} rays",
                prob.len(),
                dist.len(),
                gh,
                gw,
                card.n_rays
            ));
        }
        let cands = stardist::candidates(
            &prob,
            &dist,
            gh,
            gw,
            card.n_rays,
            g,
            self.p.prob_threshold,
            2,
        );
        let polys: Vec<Poly> = cands.iter().map(|c| c.polygon()).collect();
        let kept = stardist::nms(&polys, self.p.nms_threshold);
        let nuclei: Vec<Poly> = kept.iter().map(|&i| polys[i].clone()).collect();
        let cells = if self.cells {
            measure::expand_cells(&nuclei, self.expand_px)
        } else {
            Vec::new()
        };
        // Measure in H&E optical density for brightfield, raw values for
        // fluorescence.
        let measured = if self.p.measure {
            Some(if info.channels.is_rgb() {
                measure::deconvolve_he(&img)
            } else {
                img
            })
        } else {
            None
        };
        let core = self.pad as f32..(self.pad + self.stride) as f32;
        let mut out = Vec::new();
        for (k, &i) in kept.iter().enumerate() {
            let c = &cands[i];
            // This tile owns objects whose centre point is in its core.
            if !core.contains(&c.point[0]) || !core.contains(&c.point[1]) {
                continue;
            }
            // Like StarDist, ignore centres in the outer two grid steps of
            // the image (here, the slide).
            let (gx, gy) = (self.ox + c.point[0] as i64, self.oy + c.point[1] as i64);
            let (bx, by) = (2 * card.grid[1] as i64, 2 * card.grid[0] as i64);
            if gx < bx || gy < by || gx >= self.slide_w - bx || gy >= self.slide_h - by {
                continue;
            }
            let to_l0 = |poly: &Poly| -> Vec<[f32; 2]> {
                poly.iter()
                    .map(|v| {
                        [
                            ((self.ox as f64 + f64::from(v[0]) + 0.5) * self.ds) as f32,
                            ((self.oy as f64 + f64::from(v[1]) + 0.5) * self.ds) as f32,
                        ]
                    })
                    .collect()
            };
            let nucleus = to_l0(&nuclei[k]);
            if !self.region.contains(ring_centroid(&nucleus)) {
                continue;
            }
            let cell = cells.get(k).map(to_l0).unwrap_or_default();
            let mut values = vec![c.prob];
            if let Some(m) = &measured {
                values.extend(self.measure(m, &nuclei[k], cells.get(k)));
            }
            out.push(Found {
                prob: c.prob,
                nucleus,
                cell,
                values,
            });
        }
        Ok(out)
    }

    fn measure(&self, img: &Image, nucleus: &Poly, cell: Option<&Poly>) -> Vec<f32> {
        let mut v = Vec::new();
        let ns = measure::shape(nucleus, self.um);
        v.extend(ns.iter().map(|x| *x as f32));
        if let Some(c) = cell {
            let cs = measure::shape(c, self.um);
            v.extend(cs.iter().map(|x| *x as f32));
            v.push(if cs[0] > 0.0 {
                (ns[0] / cs[0]) as f32
            } else {
                f32::NAN
            });
        }
        let npx = measure::rasterize(nucleus, img.width, img.height);
        let nst = measure::channel_stats(img, &npx);
        let (cst, cyst) = match cell {
            Some(c) => {
                let cpx = measure::rasterize(c, img.width, img.height);
                let inside: HashSet<(usize, usize)> = npx.iter().copied().collect();
                let cyto: Vec<(usize, usize)> = cpx
                    .iter()
                    .copied()
                    .filter(|p| !inside.contains(p))
                    .collect();
                (
                    Some(measure::channel_stats(img, &cpx)),
                    Some(measure::channel_stats(img, &cyto)),
                )
            }
            None => (None, None),
        };
        for ch in 0..img.channels {
            v.extend_from_slice(&nst[ch]);
            if let (Some(cs), Some(cy)) = (&cst, &cyst) {
                v.extend_from_slice(&cy[ch][..2]);
                v.extend_from_slice(&cs[ch]);
            }
        }
        v
    }
}

/// Replace pixels outside `[x0, x1) x [y0, y1)` (tile coordinates) by
/// their mirror images inside it.
fn reflect_outside(mut img: Image, x0: i64, y0: i64, x1: i64, y1: i64) -> Image {
    let (w, h) = (img.width as i64, img.height as i64);
    let (x0, y0, x1, y1) = (x0.max(0), y0.max(0), x1.min(w), y1.min(h));
    if x1 - x0 < 2 || y1 - y0 < 2 || (x0 == 0 && y0 == 0 && x1 == w && y1 == h) {
        return img;
    }
    let mirror = |v: i64, a: i64, b: i64| -> i64 {
        // numpy 'reflect': edge pixel not repeated.
        let n = b - a;
        let period = 2 * (n - 1);
        let mut t = (v - a).rem_euclid(period);
        if t >= n {
            t = period - t;
        }
        a + t
    };
    let c = img.channels;
    for y in 0..h {
        let sy = if y < y0 || y >= y1 {
            mirror(y, y0, y1)
        } else {
            y
        };
        for x in 0..w {
            let sx = if x < x0 || x >= x1 {
                mirror(x, x0, x1)
            } else {
                x
            };
            if sx != x || sy != y {
                let (d, s) = (((y * w + x) as usize) * c, ((sy * w + sx) as usize) * c);
                for k in 0..c {
                    img.data[d + k] = img.data[s + k];
                }
            }
        }
    }
    img
}

/// The `prob` and `dist` outputs, by name or else in that order.
fn pick_outputs(
    names: &[String],
    mut out: Vec<crate::net::Output>,
) -> Result<(Vec<f32>, Vec<f32>), String> {
    if out.len() != 2 {
        return Err(format!(
            "a StarDist model has 2 outputs; this one has {}",
            out.len()
        ));
    }
    let pi = names.iter().position(|n| n == "prob").unwrap_or(0);
    let di = 1 - pi;
    let dist = std::mem::take(&mut out[di].0);
    let prob = std::mem::take(&mut out[pi].0);
    Ok((prob, dist))
}
