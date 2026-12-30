//! StarDist and KongNet cell detection over a slide region, as a
//! [`Detector`]. KongNet also says what type of cell a nucleus belongs to.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use patina_core::analysis::{CANCELLED, MadeFor};
use patina_core::detection::ring_centroid;
use patina_core::stain::Stain;
use patina_core::{
    Channels, Detection, Detector, DetectorOutput, Plan, Progress, Region, Share, TileSource,
};
use serde_json::{Value, json};

use crate::image::{Bands, Image, percentiles, read_region};
use crate::kongnet::{self, KongNet, MAPS};
use crate::kongnet_cells::{self, Maps, Settings};
use crate::measure::{self, Poly};
use crate::model::{InputKind, ModelCard, WeightsFormat};
use crate::net::{Network, TractNetwork};
use crate::stardist;
use crate::stardist_net::StarDistNet;

/// Default cell expansion around each nucleus, as QuPath's.
pub const DEFAULT_CELL_EXPANSION_UM: f64 = 5.0;

/// Pixels coarser than this, in µm, and than twice the model's own, and
/// StarDist misses many of the nuclei (docs/analysis.md).
const COARSEST_UM: f64 = 1.0;

/// Largest side, in pixels, of the image percentiles are computed from.
const NORMALISE_MAX_SIDE: usize = 2048;

/// With `skip_empty`, how many tiles the percentiles come from instead.
const NORMALISE_TILES: usize = 24;

/// With `compact`, how far an outline may move, in analysis pixels.
const THIN_PX: f64 = 0.25;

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
    /// What a brightfield slide is stained with, and whether nobody said.
    pub stain: Stain,
    pub stain_assumed: bool,
    /// Leave out the tiles with nothing in them ([`crate::empty`]).
    pub skip_empty: bool,
    /// Keep less of each object.
    pub compact: bool,
    pub threads: usize,
}

/// The tiles of a run, in analysis pixels.
struct Grid {
    /// Level-0 pixels per analysis pixel.
    ds: f64,
    x0: i64,
    y0: i64,
    /// The region's size.
    w: usize,
    h: usize,
    nx: usize,
    ny: usize,
    pad: usize,
    stride: usize,
}

impl Grid {
    fn new(card: &ModelCard, p: &Params, region: &Region, mpp: Option<f64>) -> Self {
        let ds = mpp
            .filter(|m| *m > 0.0)
            .map_or(1.0, |m| p.pixel_size_um / m);
        let pad = card.tile_overlap.min(card.tile_size / 4);
        let stride = card.tile_size - 2 * pad;
        let x0 = (region.bounds[0] / ds).floor() as i64;
        let y0 = (region.bounds[1] / ds).floor() as i64;
        let w = ((region.bounds[2] / ds).ceil() as i64 - x0).max(1) as usize;
        let h = ((region.bounds[3] / ds).ceil() as i64 - y0).max(1) as usize;
        Self {
            ds,
            x0,
            y0,
            w,
            h,
            nx: w.div_ceil(stride),
            ny: h.div_ceil(stride),
            pad,
            stride,
        }
    }

    /// Where the core of tile `k` starts, in analysis pixels.
    fn core(&self, k: usize) -> (i64, i64) {
        let (tx, ty) = ((k % self.nx) as i64, (k / self.nx) as i64);
        let stride = self.stride as i64;
        (self.x0 + tx * stride, self.y0 + ty * stride)
    }

    /// Tile `k` for a network that takes any size from `least` up: where it
    /// starts, and its size. It ends with the region and the slide, whose size
    /// is `slide`, so that the network is shown no more than there is.
    fn fitted(&self, k: usize, slide: [i64; 2], least: usize) -> ([i64; 2], [usize; 2]) {
        let (cx, cy) = self.core(k);
        let side = |core: i64, end: i64, slide: i64| {
            let (pad, least) = (self.pad as i64, least as i64);
            let last = (core + self.stride as i64).min(end) + pad;
            let last = last.min(slide.max(core + 1));
            let first = (core - pad).max(0).min(last - least).max(0);
            (first, (last - first).max(least) as usize)
        };
        let (x, w) = side(cx, self.x0 + self.w as i64, slide[0]);
        let (y, h) = side(cy, self.y0 + self.h as i64, slide[1]);
        ([x, y], [w, h])
    }

    /// Tile `k` for StarDist, whose own program shows the network an image
    /// from its first pixel to its last, and past that only what is missing
    /// to the network's next size. So a tile starts and ends with the slide.
    /// More of a mirror image makes a nucleus that the edge cuts through look
    /// like a whole one centred on the edge, which is then left out.
    /// `step`: the sizes the network takes are multiples of it; without one it
    /// takes only `tile`.
    fn edge_origin(
        &self,
        k: usize,
        slide: [i64; 2],
        tile: usize,
        step: Option<usize>,
    ) -> ([i64; 2], [usize; 2]) {
        let (cx, cy) = self.core(k);
        let up = |n: i64| (n.max(1) as usize).next_multiple_of(step.unwrap_or(16)) as i64;
        let side = |core: i64, slide: i64| {
            let tile = tile as i64;
            let end = up(slide);
            let first = (core - self.pad as i64).max(0);
            if step.is_none() {
                (first.min(end - tile).max(0), tile as usize)
            } else {
                let last = (first + tile).min(end);
                (first, up(last - first) as usize)
            }
        };
        let (x, w) = side(cx, slide[0]);
        let (y, h) = side(cy, slide[1]);
        ([x, y], [w, h])
    }
}

/// A StarDist or KongNet model as a detector. The network loads on first use.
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
            InputKind::CytoNuclear | InputKind::Fluorescence => "cells",
        };
        let how = if card.kind == KONGNET {
            let types: Vec<&str> = card.classes.iter().map(String::as_str).collect();
            let types: Vec<&str> = types.into_iter().filter(|c| !c.is_empty()).collect();
            format!(
                "with KongNet, say what type of cell each belongs to ({})",
                types.join(", ")
            )
        } else {
            "with StarDist".to_owned()
        };
        Self {
            id: card.name.clone(),
            label: format!("Cell detection: {}", card.title),
            description: format!(
                "Find nuclei in {what} {how}, grow cells around them and measure shape and \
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

    /// Whether the model says what type a cell is.
    fn typed(&self) -> bool {
        self.card.kind == KONGNET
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
            WeightsFormat::Pytorch if self.typed() => {
                let used = |(i, c): (usize, &String)| (!c.is_empty()).then_some(i);
                let heads = self.card.classes.iter().enumerate().filter_map(used);
                Arc::new(KongNet::load(&path, &heads.collect::<Vec<_>>())?)
            }
            WeightsFormat::Onnx => Arc::new(TractNetwork::load(
                &path,
                self.card.tile_size,
                self.card.channels_in,
            )?),
            WeightsFormat::KerasH5 => Arc::new(StarDistNet::load(&path, self.card.grid)?),
            WeightsFormat::Pytorch | WeightsFormat::Safetensors => {
                return Err(format!(
                    "{}: StarDist weights are Keras or ONNX files, KongNet's PyTorch files",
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
            InputKind::CytoNuclear | InputKind::Fluorescence => {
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
        let stain = Stain::from_params(params)?;
        if card.kind == KONGNET && stain == Some(Stain::HDab) {
            return Err(format!(
                "{} knows H&E only, so its types mean nothing on IHC. Choose another detector",
                card.title
            ));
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
            stain: stain.unwrap_or_default(),
            stain_assumed: stain.is_none(),
            skip_empty: params["skip_empty"].as_bool().unwrap_or(false),
            compact: params["compact"].as_bool().unwrap_or(false),
            threads,
        })
    }

    /// The bands the network reads, and the fill for pixels off the slide
    /// (white for brightfield, black for fluorescence).
    fn input<'a>(&self, nuclear: &'a [u32]) -> (Bands<'a>, f32) {
        match self.card.input {
            InputKind::Rgb => (Bands::All, 255.0),
            InputKind::Nuclear | InputKind::CytoNuclear | InputKind::Fluorescence => {
                (Bands::Some(nuclear), 0.0)
            }
        }
    }

    /// The tiles to look at.
    fn tiles(
        &self,
        source: &dyn TileSource,
        region: &Region,
        p: &Params,
        grid: &Grid,
    ) -> Result<Vec<usize>, String> {
        let n = grid.nx * grid.ny;
        if !p.skip_empty {
            return Ok((0..n).collect());
        }
        let nuclear: Vec<u32> = p.channel.map(|c| c as u32).into_iter().collect();
        let (bands, fill) = self.input(&nuclear);
        let at = [grid.x0 as f64 * grid.ds, grid.y0 as f64 * grid.ds];
        let step = grid.stride as f64 * grid.ds;
        let seen = crate::empty::something(source, at, step, [grid.nx, grid.ny], bands, fill)?;
        let near = |k: usize| {
            // A rectangle around the tile's core meets the region's outline,
            // or the outline is all inside: the corners and the middle tell
            // for all but slivers, so ask at a few points more.
            region.rings.is_empty() || {
                let (cx, cy) = grid.core(k);
                let on = |i: usize, o: i64| (o as f64 + step / grid.ds * i as f64 / 8.0) * grid.ds;
                (0..=8).any(|i| (0..=8).any(|j| region.contains([on(i, cx), on(j, cy)])))
            }
        };
        Ok((0..n).filter(|&k| seen[k] && near(k)).collect())
    }

    /// The intensities that become 0 and 1.
    fn normalise(
        &self,
        source: &dyn TileSource,
        p: &Params,
        grid: &Grid,
        tiles: &[usize],
    ) -> Result<(f32, f32), String> {
        if self.typed() {
            // The network knows the colours it learnt from.
            return Ok((0.0, 1.0));
        }
        let nuclear: Vec<u32> = p.channel.map(|c| c as u32).into_iter().collect();
        let (bands, fill) = self.input(&nuclear);
        let [plo, phi] = self.card.normalize_percentiles;
        let ds = grid.ds;
        if p.skip_empty {
            // Some of the tiles, in full. On an overview of a whole slide
            // each pixel is the mean of many, so its darkest is far from a
            // nucleus.
            let some = tiles.len().min(NORMALISE_TILES);
            let mut data = Vec::new();
            for i in 0..some {
                let (x, y) = grid.core(tiles[i * tiles.len() / some]);
                let side = grid.stride;
                let (x, y) = (x as f64 * ds, y as f64 * ds);
                let img = read_region(source, x, y, side, side, ds, bands, fill)
                    .map_err(|e| e.to_string())?;
                data.extend(img.data);
            }
            return Ok(percentiles(&data, plo, phi));
        }
        // Percentiles over the whole region, read small enough to be quick
        // (exact for regions up to 2048 analysis pixels on a side).
        let f = (grid.w.max(grid.h) as f64 / NORMALISE_MAX_SIDE as f64).max(1.0);
        let small = read_region(
            source,
            grid.x0 as f64 * ds,
            grid.y0 as f64 * ds,
            ((grid.w as f64 / f).ceil() as usize).max(1),
            ((grid.h as f64 / f).ceil() as usize).max(1),
            ds * f,
            bands,
            fill,
        )
        .map_err(|e| e.to_string())?;
        Ok(percentiles(&small.data, plo, phi))
    }

    /// The names of what [`TileCtx::run`] measures.
    fn columns(&self, p: &Params, unit: &str, channels: &[String]) -> Vec<String> {
        let mut columns = vec![PROBABILITY.to_owned()];
        columns.extend(
            types(&self.card)
                .iter()
                .map(|t| format!("Probability: {t}")),
        );
        if !p.measure {
            return columns;
        }
        let cells = p.cell_expansion_um > 0.0;
        let names = measure::shape_names(unit);
        columns.extend(names.iter().map(|n| format!("Nucleus: {n}")));
        if cells {
            columns.extend(names.iter().map(|n| format!("Cell: {n}")));
            columns.push("Nucleus/Cell area ratio".into());
        }
        for ch in channels {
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
        columns
    }
}

/// The first column: how sure the model is.
const PROBABILITY: &str = "Detection probability";

/// The kind of the models that say what type a cell is.
const KONGNET: &str = "kongnet";

/// The types of cell a model tells apart.
fn types(card: &ModelCard) -> Vec<&String> {
    card.classes.iter().filter(|c| !c.is_empty()).collect()
}

/// Whether `compact` leaves out the measurement `name`.
fn left_out(name: &str) -> bool {
    [" std", " min", " max"].iter().any(|s| name.ends_with(s))
}

/// An outline with fewer points, none of it further than [`THIN_PX`] from
/// where it was, on a grid fine enough not to show and coarse enough to
/// compress well.
fn thin(ring: &[[f32; 2]], ds: f64) -> Vec<[f32; 2]> {
    use geo::Simplify;
    let mut line: Vec<geo::Coord<f64>> = ring
        .iter()
        .map(|p| geo::Coord {
            x: f64::from(p[0]),
            y: f64::from(p[1]),
        })
        .collect();
    line.extend(line.first().copied());
    let step = (THIN_PX * ds).max(0.125);
    let out = geo::LineString(line).simplify(THIN_PX * ds);
    let on = |v: f64| ((v / step).round() * step) as f32;
    let mut out: Vec<[f32; 2]> = out.0.iter().map(|c| [on(c.x), on(c.y)]).collect();
    out.pop();
    if out.len() < 4 { ring.to_vec() } else { out }
}

/// The likely nuclear channel: the first cycle's DAPI, Hoechst or DNA by
/// name, else 0 (see [`patina_core::markers::nuclear_channel`]).
pub fn nuclear_channel(names: &[String]) -> usize {
    patina_core::markers::nuclear_channel(names)
}

/// A nucleus in a tile, in the tile's pixels.
struct Seen {
    outline: Poly,
    point: [f32; 2],
    prob: f32,
    /// Its place in [`types`], and how likely each of them is.
    kind: Option<usize>,
    kinds: Vec<f32>,
}

/// One object found in a tile, in level-0 pixels.
struct Found {
    class: Option<String>,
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

    fn seconds_a_tile(&self) -> usize {
        // Nine pieces for the network, at 0.8 s each on four cores.
        if self.typed() { 7 } else { 1 }
    }

    fn about(&self) -> &str {
        if !self.typed() {
            return "";
        }
        "Gives each nucleus a type: Neoplastic, Inflammatory, Connective, Dead or Epithelial (not \
         neoplastic). The types are the model's guess. It can call whole tumour glands Connective, \
         so compare the cells with the slide before you count them. Slow without a graphics card: \
         about 5 minutes for each mm² of tissue."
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
                "skip_empty": {"type": "boolean", "description": "Leave out glass and dark background, and set the contrast by the rest: for whole slides (default false)"},
                "compact": {"type": "boolean", "description": "Keep less of each object: outlines with fewer points, and only the mean of each channel (default false)"},
                "stain": {"type": "string", "enum": ["H&E", "H-DAB"], "description": "Brightfield: what the slide is stained with, for the stain measurements; H-DAB for IHC. Default: what the slide's Stain value says, else H&E"},
                "threads": {"type": "integer"}
            }
        });
        if self.card.input == InputKind::Nuclear {
            schema["properties"]["channel"] = json!({"type": ["integer", "string"], "description": "Nuclear channel (index or name); default DAPI/Hoechst by name, else 0"});
        }
        if self.typed() {
            // KongNet's nuclei grow from their centres until they meet, so
            // they never overlap.
            schema["properties"]["prob_threshold"]["description"] = json!(format!(
                "How likely the middle of a nucleus has to be (default {})",
                self.card.prob_threshold
            ));
            if let Some(all) = schema["properties"].as_object_mut() {
                all.remove("nms_threshold");
            }
        }
        schema
    }

    fn made_for(&self) -> MadeFor {
        let mut stains = std::collections::BTreeMap::new();
        if self.card.input == InputKind::Rgb {
            let text = if self.typed() {
                "This model knows H&E only, and doesn't run on immunostains."
            } else {
                "This model was trained on H&E, not on immunostains. It leaves out some nuclei, \
                 brown and blue. Check the outlines before you use a count or a percentage of \
                 positive cells."
            };
            stains.insert(Stain::HDab.id().to_owned(), text.to_owned());
        }
        let twice = self.card.pixel_size_um * 2.0;
        MadeFor {
            // KongNet was tried at twice its own pixel size and no coarser.
            coarsest_um: Some(if self.typed() {
                twice
            } else {
                twice.max(COARSEST_UM)
            }),
            stains,
        }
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
        let all = self.detect_share(source, region, params, Share::ALL, progress)?;
        let out = self.join(vec![all])?;
        progress.set_message(format!(
            "{}: {} objects in {:.1} s",
            self.card.title,
            out.rows.len(),
            out.run["seconds"].as_f64().unwrap_or_default()
        ));
        Ok(out)
    }

    fn plan(
        &self,
        source: &dyn TileSource,
        region: &Region,
        params: &Value,
    ) -> Result<Option<Plan>, String> {
        let p = self.params(source, params)?;
        let mpp = source.info().microns_per_pixel.filter(|m| *m > 0.0);
        let grid = Grid::new(&self.card, &p, region, mpp);
        let tiles = self.tiles(source, region, &p, &grid)?.len();
        let side_mm = grid.stride as f64 * p.pixel_size_um / 1000.0;
        Ok(Some(Plan {
            tiles,
            area_mm2: mpp.map(|_| tiles as f64 * side_mm * side_mm),
        }))
    }

    fn detect_share(
        &self,
        source: &dyn TileSource,
        region: &Region,
        params: &Value,
        share: Share,
        progress: &Progress,
    ) -> Result<DetectorOutput, String> {
        let started = Instant::now();
        let p = self.params(source, params)?;
        let card = &self.card;
        let info = source.info();
        let mpp = info.microns_per_pixel.filter(|m| *m > 0.0);
        let grid = Grid::new(card, &p, region, mpp);
        let ds = grid.ds;
        let (unit, um) = match mpp {
            Some(m) => ("µm", ds * m),
            None => ("px", 1.0),
        };
        progress.set_message(format!("{}: loading the model", card.title));
        let net = self.network()?;
        progress.set_message(format!("{}: normalising", card.title));
        let all = self.tiles(source, region, &p, &grid)?;
        let tiles = &all[share.range(all.len())];
        progress.set_total(tiles.len());
        // The same for every share.
        let norm = self.normalise(source, &p, &grid, &all)?;
        let (_, fill) = self.input(&[]);

        let channel_names: Vec<String> = match &info.channels {
            Channels::Rgb => p.stain.channels(),
            Channels::Multi { channels, .. } => channels.iter().map(|c| c.name.clone()).collect(),
        };
        let columns = self.columns(&p, unit, &channel_names);

        let found: Mutex<Vec<Found>> = Mutex::new(Vec::new());
        let next = std::sync::atomic::AtomicUsize::new(0);
        let failure: Mutex<Option<String>> = Mutex::new(None);
        progress.set_message(format!("{}: detecting", card.title));
        let slide = [info.width(), info.height()].map(|n| (n as f64 / ds).floor() as i64);
        let workers = p.threads.min(tiles.len()).max(1);
        std::thread::scope(|s| {
            for _ in 0..workers {
                s.spawn(|| {
                    loop {
                        if progress.cancelled() || failure.lock().expect("lock").is_some() {
                            return;
                        }
                        let k = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some(&k) = tiles.get(k) else {
                            return;
                        };
                        let (cx, cy) = grid.core(k);
                        let ([ox, oy], size) = if card.kind == KONGNET {
                            grid.fitted(k, slide, kongnet::TILE)
                        } else {
                            grid.edge_origin(k, slide, card.tile_size, net.size_step())
                        };
                        let ctx = TileCtx {
                            source,
                            region,
                            card,
                            p: &p,
                            net: net.as_ref(),
                            progress,
                            ds,
                            um,
                            ox,
                            oy,
                            size,
                            core: [(cx - ox) as f32, (cy - oy) as f32],
                            stride: grid.stride,
                            norm,
                            fill,
                            cells: p.cell_expansion_um > 0.0,
                            expand_px: (p.cell_expansion_um / p.pixel_size_um) as f32,
                            slide_w: slide[0],
                            slide_h: slide[1],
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
        let found = found.into_inner().expect("lock");
        let kept: Vec<bool> = columns
            .iter()
            .map(|c| !(p.compact && left_out(c)))
            .collect();
        let only = |values: Vec<f32>| -> Vec<f32> {
            let v = values.into_iter().zip(&kept);
            v.filter(|(_, k)| **k).map(|(v, _)| v).collect()
        };
        let rows = found.into_iter().map(|f| {
            let d = Detection {
                nucleus: f.nucleus,
                cell: f.cell,
                class: f.class,
                parent: region.parent.clone(),
                ..Default::default()
            };
            (d, only(f.values))
        });
        let rows: Vec<(Detection, Vec<f32>)> = rows.collect();
        let columns = columns.iter().zip(&kept).filter(|(_, k)| **k);
        let columns = columns.map(|(c, _)| c.clone()).collect();
        let run = json!({
            "detector": self.id,
            "model": card.title,
            "model_file": card.file,
            "model_sha256": card.sha256,
            "licence": card.licence,
            "source": card.source,
            "citation": card.citation,
            "backend": if card.format == WeightsFormat::Onnx { "tract" } else { "candle" },
            "region": region.bounds,
            "parent": region.parent,
            "stain": info.channels.is_rgb().then(|| p.stain.id()),
            "stain_assumed": (info.channels.is_rgb() && p.stain_assumed).then_some(true),
            "cautions": self.made_for().cautions(mpp, (!p.stain_assumed).then_some(p.stain), params),
            "channel": p.channel.map(|c| channel_names.get(c).cloned().unwrap_or_default()),
            "pixel_size_um": p.pixel_size_um,
            "slide_pixel_size_known": mpp.is_some(),
            "slide_pixels_per_pixel": ds,
            "prob_threshold": p.prob_threshold,
            "nms_threshold": (!self.typed()).then_some(p.nms_threshold),
            "types": self.typed().then(|| types(card)),
            "check": self.typed().then_some("The types are the model's guess. Nobody has checked them."),
            "cell_expansion_um": p.cell_expansion_um,
            "skip_empty": p.skip_empty,
            "compact": p.compact,
            "normalise": [norm.0, norm.1],
            "tiles": tiles.len(),
            "objects": rows.len(),
            "seconds": to_hundredths(started.elapsed().as_secs_f64()),
        });
        Ok(DetectorOutput { columns, rows, run })
    }

    fn join(&self, shares: Vec<DetectorOutput>) -> Result<DetectorOutput, String> {
        let started = Instant::now();
        let mut shares = shares.into_iter();
        let DetectorOutput {
            columns,
            mut rows,
            mut run,
        } = shares.next().ok_or("no shares")?;
        let mut tiles = run["tiles"].as_u64().unwrap_or(0);
        let mut seconds = run["seconds"].as_f64().unwrap_or(0.0);
        for s in shares {
            if s.columns != columns || s.run["normalise"] != run["normalise"] {
                return Err("the shares are not of the same run".into());
            }
            rows.extend(s.rows);
            tiles += s.run["tiles"].as_u64().unwrap_or(0);
            // They ran side by side.
            seconds = seconds.max(s.run["seconds"].as_f64().unwrap_or(0.0));
        }
        // Objects that straddle a seam can be found by both tiles; run NMS
        // once more over everything, most probable first. Two as probable go
        // by their place, so that the order they were found in is no matter.
        let first = |r: &(Detection, Vec<f32>)| r.0.nucleus.first().copied().unwrap_or_default();
        rows.sort_by(|a, b| {
            let place = || {
                let (a, b) = (first(a), first(b));
                a[1].total_cmp(&b[1]).then(a[0].total_cmp(&b[0]))
            };
            b.1[0].total_cmp(&a.1[0]).then_with(place)
        });
        let threshold = run["nms_threshold"].as_f64();
        let threshold = threshold.map_or(self.card.nms_threshold, |t| t as f32);
        let keep: HashSet<usize> = {
            let nuclei: Vec<&[[f32; 2]]> = rows.iter().map(|r| r.0.nucleus.as_slice()).collect();
            stardist::nms(&nuclei, threshold).into_iter().collect()
        };
        let mut i = 0;
        rows.retain(|_| {
            i += 1;
            keep.contains(&(i - 1))
        });
        if run["compact"] == true {
            let ds = run["slide_pixels_per_pixel"].as_f64().unwrap_or(1.0);
            for (d, _) in &mut rows {
                d.nucleus = thin(&d.nucleus, ds);
                if !d.cell.is_empty() {
                    d.cell = thin(&d.cell, ds);
                }
            }
        }
        run["tiles"] = json!(tiles);
        run["objects"] = json!(rows.len());
        run["seconds"] = json!(to_hundredths(seconds + started.elapsed().as_secs_f64()));
        Ok(DetectorOutput { columns, rows, run })
    }
}

fn to_hundredths(seconds: f64) -> f64 {
    (seconds * 100.0).round() / 100.0
}

/// Everything one tile needs.
struct TileCtx<'a> {
    source: &'a dyn TileSource,
    region: &'a Region,
    card: &'a ModelCard,
    p: &'a Params,
    net: &'a dyn Network,
    progress: &'a Progress,
    ds: f64,
    um: f64,
    /// Tile origin in analysis pixels.
    ox: i64,
    oy: i64,
    stride: usize,
    /// Across and down, in pixels.
    size: [usize; 2],
    /// Where its core starts, in its own pixels.
    core: [f32; 2],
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
            self.size[0],
            self.size[1],
            self.ds,
            bands,
            self.fill,
        )
        .map_err(|e| e.to_string())?;
        // Tiles end with the slide, but for the few pixels that a network
        // needs to its next size ([`Grid::edge_origin`]). StarDist mirrors the
        // image there.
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
        let seen = self.look(&input)?;
        let nuclei: Vec<Poly> = seen.iter().map(|s| s.outline.clone()).collect();
        let cells = if self.cells {
            measure::expand_cells(&nuclei, self.expand_px)
        } else {
            Vec::new()
        };
        // Measure the stains' optical density for brightfield, raw values for
        // fluorescence.
        let measured = if self.p.measure {
            Some(if info.channels.is_rgb() {
                measure::deconvolve(&img, self.p.stain)
            } else {
                img
            })
        } else {
            None
        };
        let core = |i: usize| self.core[i]..self.core[i] + self.stride as f32;
        let mut out = Vec::new();
        for (k, c) in seen.into_iter().enumerate() {
            // This tile owns objects whose centre point is in its core.
            if !core(0).contains(&c.point[0]) || !core(1).contains(&c.point[1]) {
                continue;
            }
            // Nor is a centre past the slide's edge an object of it. (Those
            // in the outer two grid steps of a tile are left out before, as
            // StarDist does.)
            let (gx, gy) = (self.ox + c.point[0] as i64, self.oy + c.point[1] as i64);
            if gx < 0 || gy < 0 || gx >= self.slide_w || gy >= self.slide_h {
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
            values.extend(c.kinds);
            if let Some(m) = &measured {
                values.extend(self.measure(m, &nuclei[k], cells.get(k)));
            }
            out.push(Found {
                class: c.kind.map(|k| types(card)[k].clone()),
                nucleus,
                cell,
                values,
            });
        }
        Ok(out)
    }

    /// The nuclei in a tile.
    fn look(&self, input: &Image) -> Result<Vec<Seen>, String> {
        let card = self.card;
        let out = self.net.run_until(input, &|| self.progress.cancelled())?;
        if card.kind == KONGNET {
            let values = out.into_iter().next().map(|o| o.0).unwrap_or_default();
            let [width, height] = self.size;
            if values.len() != types(card).len() * MAPS * width * height {
                return Err(format!("{}: maps for other types of cell", card.title));
            }
            let maps = Maps {
                width,
                height,
                values,
            };
            let (labels, nuclei) = maps.nuclei(&Settings {
                centre: self.p.prob_threshold,
                ..Settings::default()
            });
            let seen = (1..).zip(nuclei).filter(|(_, n)| n.area >= card.min_size);
            return Ok(seen
                .map(|(label, n)| {
                    let outline = kongnet_cells::outline(&labels, width, n.bounds, label);
                    let [x, y] = ring_centroid(&outline);
                    Seen {
                        outline,
                        point: [x as f32, y as f32],
                        prob: n.probability,
                        kind: Some(n.kind),
                        kinds: n.kinds,
                    }
                })
                .collect());
        }
        let (prob, dist) = pick_outputs(self.net.outputs(), out)?;
        let g = card.grid;
        let (gh, gw) = (self.size[1] / g[0], self.size[0] / g[1]);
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
        let seen = |i: usize| Seen {
            outline: polys[i].clone(),
            point: cands[i].point,
            prob: cands[i].prob,
            kind: None,
            kinds: Vec::new(),
        };
        Ok(kept.into_iter().map(seen).collect())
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
