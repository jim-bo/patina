//! Cellpose whole-cell detection over a slide region, as a [`Detector`].
//!
//! The region is read at the resolution where cells are the model's mean
//! diameter (30 pixels for cyto3), in blocks of about 1,000 pixels with a
//! margin of context (cut at the slide's edges), so memory stays bounded
//! on large regions. Each block goes
//! through [`cellpose::run_tiled`] and [`cellpose::compute_masks`]; a
//! block keeps the cells whose centre is in its core, so cells on a seam
//! are found once.

use std::sync::{Arc, Mutex};
use std::time::Instant;

use patina_core::analysis::CANCELLED;
use patina_core::detection::ring_centroid;
use patina_core::stain::Stain;
use patina_core::{Channels, Detection, Detector, DetectorOutput, Progress, Region, TileSource};
use serde_json::{Value, json};

use crate::cellpose::{self, MaskParams, Planes};
use crate::cpsam::CpSam;
use crate::detect::nuclear_channel;
use crate::image::{Bands, Image, percentiles, read_region};
use crate::measure;
use crate::model::{ModelCard, WeightsFormat};
use crate::net::{Network, TractNetwork};

/// Side of a block's core, in analysis pixels.
const BLOCK_CORE: usize = 1024;
/// Context around each block's core, in analysis pixels (about two cell
/// diameters).
const BLOCK_MARGIN: usize = 64;
/// Largest side, in pixels, of the image percentiles are computed from.
const NORMALISE_MAX_SIDE: usize = 2048;

/// Parameters of one run, after defaults are applied.
#[derive(Debug, Clone, PartialEq)]
pub struct CellposeParams {
    /// Cytoplasm (or membrane) channel; `None` on RGB slides, which go in
    /// as R, G and B (or as grayscale, the mean, for two-channel models).
    pub channel: Option<usize>,
    /// Optional nuclear channel, the model's second input.
    pub nuclear_channel: Option<usize>,
    /// Typical cell diameter, in µm (pixels when the slide's pixel size is
    /// unknown).
    pub diameter: f64,
    pub cellprob_threshold: f32,
    pub flow_threshold: f32,
    /// Invert the cytoplasm channel after normalising (dark cells on a
    /// light background).
    pub invert: bool,
    pub measure: bool,
    /// What a brightfield slide is stained with, and whether nobody said.
    pub stain: Stain,
    pub stain_assumed: bool,
    pub threads: usize,
}

/// A Cellpose model as a detector. The network loads on first use.
pub struct CellposeDetector {
    card: ModelCard,
    id: String,
    label: String,
    description: String,
    net: Mutex<Option<Arc<dyn Network>>>,
    custom: Option<Arc<dyn Network>>,
}

impl CellposeDetector {
    pub fn new(card: ModelCard) -> Self {
        Self {
            id: card.name.clone(),
            label: format!("Cell detection: {}", card.title),
            description: format!(
                "Find whole cells with Cellpose, from brightfield RGB or from a cytoplasm or \
                 membrane channel and an optional nuclear channel, and measure shape and \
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
            WeightsFormat::Pytorch => Arc::new(CpSam::load(&path)?),
            WeightsFormat::KerasH5 | WeightsFormat::Safetensors => {
                return Err(format!(
                    "{}: Cellpose weights are PyTorch or ONNX files",
                    self.card.title
                ));
            }
        };
        *slot = Some(n.clone());
        Ok(n)
    }

    /// Fill in defaults and check `params` against the slide.
    pub fn params(
        &self,
        source: &dyn TileSource,
        params: &Value,
    ) -> Result<CellposeParams, String> {
        let info = source.info();
        let card = &self.card;
        let (channel, nuclear) = match &info.channels {
            Channels::Rgb => (None, None),
            Channels::Multi { channels, .. } => {
                let names: Vec<String> = channels.iter().map(|c| c.name.clone()).collect();
                let pick = |v: &Value, what: &str| -> Result<Option<usize>, String> {
                    match v {
                        Value::Number(n) => {
                            let i = n.as_u64().unwrap_or(u64::MAX) as usize;
                            if i >= names.len() {
                                return Err(format!(
                                    "no {what} {i}; the slide has {} channels",
                                    names.len()
                                ));
                            }
                            Ok(Some(i))
                        }
                        Value::String(s) if s.is_empty() || s.eq_ignore_ascii_case("none") => {
                            Ok(None)
                        }
                        Value::String(s) => names
                            .iter()
                            .position(|n| n.eq_ignore_ascii_case(s))
                            .map(Some)
                            .ok_or_else(|| format!("no channel named {s:?}; channels: {names:?}")),
                        Value::Null => Err(String::new()),
                        _ => Err(format!("{what} must be a channel index or name")),
                    }
                };
                let named_nuclear = names.iter().any(|n| {
                    let n = n.to_ascii_lowercase();
                    n.contains("dapi")
                        || n.contains("hoechst")
                        || n.contains("nuclear")
                        || n == "dna"
                });
                let nuclear = match pick(&params["nuclear_channel"], "nuclear channel") {
                    Ok(v) => v,
                    Err(e) if e.is_empty() => named_nuclear.then(|| nuclear_channel(&names)),
                    Err(e) => return Err(e),
                };
                let channel = match pick(&params["channel"], "channel") {
                    Ok(Some(v)) => v,
                    Ok(None) => return Err("a cytoplasm channel is needed".into()),
                    Err(e) if e.is_empty() => {
                        (0..names.len()).find(|&i| Some(i) != nuclear).unwrap_or(0)
                    }
                    Err(e) => return Err(e),
                };
                (Some(channel), nuclear)
            }
        };
        let f = |k: &str| params[k].as_f64();
        let mpp_known = info.microns_per_pixel.is_some_and(|m| m > 0.0);
        let diameter = f("diameter_um").or(f("diameter")).unwrap_or(if mpp_known {
            card.default_diameter_um
        } else {
            card.diam_mean
        });
        if diameter.is_nan() || diameter <= 0.0 {
            return Err("diameter_um must be positive".into());
        }
        let stain = Stain::from_params(params)?;
        let threads = params["threads"]
            .as_u64()
            .map(|t| t.max(1) as usize)
            .unwrap_or_else(|| std::thread::available_parallelism().map_or(4, |n| n.get()));
        Ok(CellposeParams {
            channel,
            nuclear_channel: nuclear,
            diameter,
            cellprob_threshold: f("cellprob_threshold")
                .map_or(card.cellprob_threshold, |v| v as f32),
            flow_threshold: f("flow_threshold").map_or(card.flow_threshold, |v| v as f32),
            invert: params["invert"].as_bool().unwrap_or(false),
            measure: params["measure"].as_bool().unwrap_or(true),
            stain: stain.unwrap_or_default(),
            stain_assumed: stain.is_none(),
            threads,
        })
    }
}

/// The model's inputs from an image read with [`Bands::All`] (or with
/// just the input channels, remapped in `p`): R, G and B for brightfield
/// when the model takes three channels, else grayscale (the mean of R, G
/// and B, as Cellpose does); for fluorescence the cytoplasm and nuclear
/// channels. `None` is an empty (zero) channel.
fn inputs(img: &Image, rgb: bool, channels_in: usize, p: &CellposeParams) -> Vec<Option<Vec<f32>>> {
    let n = img.width * img.height;
    let c = img.channels;
    let band = |k: usize| (0..n).map(|i| img.data[i * c + k]).collect::<Vec<f32>>();
    if rgb && channels_in >= 3 {
        return (0..3).map(|k| Some(band(k))).collect();
    }
    if rgb {
        let gray = (0..n)
            .map(|i| (img.data[i * c] + img.data[i * c + 1] + img.data[i * c + 2]) / 3.0)
            .collect();
        return vec![Some(gray), None];
    }
    vec![p.channel.map(band), p.nuclear_channel.map(band)]
}

impl Detector for CellposeDetector {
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
        json!({
            "type": "object",
            "properties": {
                "diameter_um": {"type": "number", "description": format!("Typical cell diameter in µm (pixels if the slide's pixel size is unknown); default {} µm", self.card.default_diameter_um)},
                "channel": {"type": ["integer", "string"], "description": "Cytoplasm or membrane channel (index or name) of a fluorescence slide; default the first channel that is not nuclear. Brightfield slides are read as grayscale."},
                "nuclear_channel": {"type": ["integer", "string"], "description": "Nuclear channel (index or name), or \"none\"; default DAPI/Hoechst by name, else none"},
                "cellprob_threshold": {"type": "number", "description": format!("Cell probability threshold, as a logit; lower finds more and larger cells (default {})", self.card.cellprob_threshold)},
                "flow_threshold": {"type": "number", "description": format!("Largest flow error a cell may have; higher keeps more cells, 0 keeps all (default {})", self.card.flow_threshold)},
                "invert": {"type": "boolean", "description": "Invert the image first, for dark cells on a light background (default false)"},
                "measure": {"type": "boolean", "description": "Add shape and intensity measurements (default true)"},
                "stain": {"type": "string", "enum": ["H&E", "H-DAB"], "description": "Brightfield: what the slide is stained with, for the stain measurements; H-DAB for IHC. Default: what the slide's Stain value says, else H&E"},
                "threads": {"type": "integer"}
            }
        })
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
        let rgb = info.channels.is_rgb();
        let mpp = info.microns_per_pixel.filter(|m| *m > 0.0);
        // Analysis pixel size: where a typical cell is diam_mean pixels.
        let analysis_px = p.diameter / card.diam_mean;
        // Level-0 pixels per analysis pixel.
        let ds = match mpp {
            Some(m) => analysis_px / m,
            None => analysis_px,
        };
        let (unit, um) = match mpp {
            Some(m) => ("µm", ds * m),
            None => ("px", ds),
        };
        let ax0 = (region.bounds[0] / ds).floor() as i64;
        let ay0 = (region.bounds[1] / ds).floor() as i64;
        let aw = ((region.bounds[2] / ds).ceil() as i64 - ax0).max(1) as usize;
        let ah = ((region.bounds[3] / ds).ceil() as i64 - ay0).max(1) as usize;
        let slide_w = (info.width() as f64 / ds).floor() as i64;
        let slide_h = (info.height() as f64 / ds).floor() as i64;
        let (nx, ny) = (aw.div_ceil(BLOCK_CORE), ah.div_ceil(BLOCK_CORE));
        let net = self.network()?;
        progress.set_total(nx * ny);
        progress.set_message(format!("{}: normalising", card.title));

        let fill = if rgb { 255.0 } else { 0.0 };
        // Per-channel 1st and 99th percentiles over the whole region (exact
        // for regions up to 2048 analysis pixels on a side), as Cellpose's
        // normalize99 over the image.
        let f = (aw.max(ah) as f64 / NORMALISE_MAX_SIDE as f64).max(1.0);
        let small = read_region(
            source,
            ax0 as f64 * ds,
            ay0 as f64 * ds,
            ((aw as f64 / f).ceil() as usize).max(1),
            ((ah as f64 / f).ceil() as usize).max(1),
            ds * f,
            Bands::All,
            fill,
        )
        .map_err(|e| e.to_string())?;
        let [plo, phi] = card.normalize_percentiles;
        let norms: Vec<Option<(f32, f32)>> = inputs(&small, rgb, card.channels_in, &p)
            .iter()
            .map(|v| v.as_ref().map(|v| percentiles(v, plo, phi)))
            .collect();
        drop(small);

        let channel_names: Vec<String> = match &info.channels {
            Channels::Rgb => p.stain.channels(),
            Channels::Multi { channels, .. } => channels.iter().map(|c| c.name.clone()).collect(),
        };
        let mask_params = MaskParams {
            cellprob_threshold: p.cellprob_threshold,
            flow_threshold: p.flow_threshold,
            min_size: card.min_size,
            ..MaskParams::default()
        };

        progress.set_message(format!("{}: detecting", card.title));
        let mut found: Vec<(Detection, Vec<f32>)> = Vec::new();
        for by in 0..ny {
            for bx in 0..nx {
                if progress.cancelled() {
                    return Err(CANCELLED.into());
                }
                let core_x0 = ax0 + (bx * BLOCK_CORE) as i64;
                let core_y0 = ay0 + (by * BLOCK_CORE) as i64;
                let core_w = BLOCK_CORE.min(aw - bx * BLOCK_CORE);
                let core_h = BLOCK_CORE.min(ah - by * BLOCK_CORE);
                // Context around the core, cut at the slide's edges: there
                // the network sees zero padding, as Cellpose pads an image.
                let (cx1, cy1) = (core_x0 + core_w as i64, core_y0 + core_h as i64);
                let m = BLOCK_MARGIN as i64;
                let x0 = (core_x0 - m).max(core_x0.min(0));
                let y0 = (core_y0 - m).max(core_y0.min(0));
                let x1 = (cx1 + m).min(cx1.max(slide_w));
                let y1 = (cy1 + m).min(cy1.max(slide_h));
                let block = Block {
                    ox: x0,
                    oy: y0,
                    w: (x1 - x0) as usize,
                    h: (y1 - y0) as usize,
                    core: [
                        (core_x0 - x0) as usize,
                        (core_y0 - y0) as usize,
                        (cx1 - x0) as usize,
                        (cy1 - y0) as usize,
                    ],
                };
                let ctx = BlockCtx {
                    source,
                    region,
                    p: &p,
                    net: net.as_ref(),
                    ds,
                    um,
                    norms: &norms,
                    fill,
                    rgb,
                    slide: [slide_w, slide_h],
                    overlap: card.tile_overlap_fraction,
                    tile: card.tile_size,
                    channels_in: card.channels_in,
                    format: card.format,
                    mask_params,
                    progress,
                };
                found.extend(ctx.run(&block)?);
                progress.step();
            }
        }

        let mut columns = vec!["Cell probability".to_owned()];
        if p.measure {
            columns.extend(measure::shape_names(unit));
            for ch in &channel_names {
                for stat in ["mean", "std", "min", "max"] {
                    columns.push(format!("{ch} {stat}"));
                }
            }
        }
        let secs = started.elapsed().as_secs_f64();
        let name = |c: Option<usize>| c.map(|c| channel_names.get(c).cloned().unwrap_or_default());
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
            "stain": info.channels.is_rgb().then(|| p.stain.id()),
            "stain_assumed": (info.channels.is_rgb() && p.stain_assumed).then_some(true),
            "channel": name(p.channel),
            "nuclear_channel": name(p.nuclear_channel),
            "diameter": p.diameter,
            "diameter_unit": if mpp.is_some() { "µm" } else { "px" },
            "pixel_size": um,
            "slide_pixel_size_known": mpp.is_some(),
            "cellprob_threshold": p.cellprob_threshold,
            "flow_threshold": p.flow_threshold,
            "invert": p.invert,
            "normalise": norms,
            "blocks": nx * ny,
            "objects": found.len(),
            "seconds": (secs * 100.0).round() / 100.0,
        });
        progress.set_message(format!(
            "{}: {} objects in {secs:.1} s",
            card.title,
            found.len()
        ));
        Ok(DetectorOutput {
            columns,
            rows: found,
            run,
        })
    }
}

/// One block, in analysis pixels.
struct Block {
    ox: i64,
    oy: i64,
    w: usize,
    h: usize,
    /// `[x0, y0, x1, y1)` of the core inside the block.
    core: [usize; 4],
}

struct BlockCtx<'a> {
    source: &'a dyn TileSource,
    region: &'a Region,
    p: &'a CellposeParams,
    net: &'a dyn Network,
    ds: f64,
    um: f64,
    norms: &'a [Option<(f32, f32)>],
    fill: f32,
    rgb: bool,
    /// Slide size in analysis pixels.
    slide: [i64; 2],
    overlap: f64,
    tile: usize,
    channels_in: usize,
    format: WeightsFormat,
    mask_params: MaskParams,
    progress: &'a Progress,
}

impl BlockCtx<'_> {
    fn run(&self, b: &Block) -> Result<Vec<(Detection, Vec<f32>)>, String> {
        let in_bands: Vec<u32> = [self.p.channel, self.p.nuclear_channel]
            .into_iter()
            .flatten()
            .map(|c| c as u32)
            .collect();
        let bands = if self.p.measure || self.rgb {
            Bands::All
        } else {
            Bands::Some(&in_bands)
        };
        let img = read_region(
            self.source,
            b.ox as f64 * self.ds,
            b.oy as f64 * self.ds,
            b.w,
            b.h,
            self.ds,
            bands,
            self.fill,
        )
        .map_err(|e| e.to_string())?;
        // With Bands::Some the image holds just the input channels, in order.
        let p_local;
        let p = if matches!(bands, Bands::Some(_)) {
            p_local = CellposeParams {
                channel: self.p.channel.map(|_| 0),
                nuclear_channel: self
                    .p
                    .nuclear_channel
                    .map(|_| usize::from(self.p.channel.is_some())),
                ..self.p.clone()
            };
            &p_local
        } else {
            self.p
        };
        let mut raw = inputs(&img, self.rgb, self.channels_in, p);
        // ONNX models take a fixed number of channels (missing ones are
        // zero); Cellpose-SAM takes 1 to 3, so trailing empty ones go.
        match self.format {
            WeightsFormat::Onnx => raw.resize(self.channels_in, None),
            _ => {
                while raw.len() > 1 && raw.last().is_some_and(Option::is_none) {
                    raw.pop();
                }
            }
        }
        // Normalise; pixels off the slide are zero, as Cellpose pads.
        let on_slide = |x: usize, y: usize| {
            let (gx, gy) = (b.ox + x as i64, b.oy + y as i64);
            gx >= 0 && gy >= 0 && gx < self.slide[0] && gy < self.slide[1]
        };
        let mut planes = Planes::new(raw.len(), b.h, b.w);
        for (c, (band, norm)) in raw.iter().zip(self.norms.iter()).enumerate() {
            let (Some(band), Some((lo, hi))) = (band, norm) else {
                continue;
            };
            // As normalize99: a channel with (almost) no range stays zero.
            if hi - lo <= 1e-3 {
                continue;
            }
            let scale = 1.0 / (hi - lo);
            for y in 0..b.h {
                for x in 0..b.w {
                    if on_slide(x, y) {
                        let mut v = (band[y * b.w + x] - lo) * scale;
                        if self.p.invert {
                            v = 1.0 - v;
                        }
                        planes.set(c, y, x, v);
                    }
                }
            }
        }
        // Networks built with candle use every core for each tile; tract
        // runs one tile per thread.
        let threads = match self.format {
            WeightsFormat::Onnx => self.p.threads,
            _ => 1,
        };
        let flows =
            cellpose::run_tiled(&planes, self.tile, self.overlap, self.net, threads, &|| {
                self.progress.cancelled()
            })?;
        let masks = cellpose::compute_masks(&flows, &self.mask_params);
        let n = masks.iter().copied().max().unwrap_or(0) as usize;
        if n == 0 {
            return Ok(Vec::new());
        }
        // Pixels of each mask, for centroids and measurements.
        let mut pixels: Vec<Vec<(usize, usize)>> = vec![Vec::new(); n];
        for y in 0..b.h {
            for x in 0..b.w {
                let m = masks[y * b.w + x] as usize;
                if m > 0 {
                    pixels[m - 1].push((x, y));
                }
            }
        }
        let boxes = cellpose::find_objects(&masks, b.h, b.w, n);
        let measured = if self.p.measure {
            Some(if self.rgb {
                measure::deconvolve(&img, self.p.stain)
            } else {
                img
            })
        } else {
            None
        };
        let cellprob = flows.plane(2);
        let [cx0, cy0, cx1, cy1] = b.core;
        let mut out = Vec::new();
        for (k, px) in pixels.iter().enumerate() {
            let Some(bb) = boxes[k] else { continue };
            let cnt = px.len() as f64;
            let mx = px.iter().map(|q| q.0 as f64 + 0.5).sum::<f64>() / cnt;
            let my = px.iter().map(|q| q.1 as f64 + 0.5).sum::<f64>() / cnt;
            // This block owns cells whose centre is in its core.
            if mx < cx0 as f64 || my < cy0 as f64 || mx >= cx1 as f64 || my >= cy1 as f64 {
                continue;
            }
            let ring = cellpose::outline(&masks, b.w, bb, (k + 1) as u32);
            if ring.len() < 3 {
                continue;
            }
            let l0: Vec<[f32; 2]> = ring
                .iter()
                .map(|v| {
                    [
                        ((b.ox as f64 + f64::from(v[0])) * self.ds) as f32,
                        ((b.oy as f64 + f64::from(v[1])) * self.ds) as f32,
                    ]
                })
                .collect();
            if !self.region.contains(ring_centroid(&l0)) {
                continue;
            }
            let prob = px
                .iter()
                .map(|&(x, y)| 1.0 / (1.0 + (-f64::from(cellprob[y * b.w + x])).exp()))
                .sum::<f64>()
                / cnt;
            let mut values = vec![prob as f32];
            if let Some(m) = &measured {
                values.extend(measure::shape(&ring, self.um).iter().map(|v| *v as f32));
                for s in measure::channel_stats(m, px) {
                    values.extend_from_slice(&s);
                }
            }
            out.push((
                Detection {
                    nucleus: l0,
                    parent: self.region.parent.clone(),
                    ..Default::default()
                },
                values,
            ));
        }
        Ok(out)
    }
}
