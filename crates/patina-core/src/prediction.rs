//! First-class prediction layers: [`PredictionMap`] (tiled/patch score,
//! probability, attention or feature maps), [`ScoredPoints`] (scored point
//! candidates such as mitotic figures or landmarks) and [`KeptCells`] (a set
//! of cells beside the slide's current one, see [`crate::cell_sets`]).
//!
//! Each prediction layer carries its own provenance (`reviewed: false` by
//! default), lives apart from human annotations and cell detections so running
//! a model never overwrites earlier work, encodes into a compact binary format
//! (`PPRD` v1) that streams quickly to desktop, browser (`wasm32`) and phone
//! viewers, and exports to GeoJSON and CSV for external tools.

use std::collections::HashMap;
use std::io::{self, Cursor, Read, Write};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::Detections;
use crate::prediction_fit::{LayerReach, Outside};

/// Compact binary format header magic (`PPRD`) and version.
const MAGIC: &[u8; 4] = b"PPRD";
const VERSION: u32 = 1;
/// Hard cap on decoded metadata header size (16 MiB) and item count (10M)
/// so corrupted inputs cannot exhaust memory.
const MAX_HEADER_BYTES: usize = 16 << 20;
const MAX_ITEMS: usize = 10_000_000;
const MAX_CHANNELS: usize = 256;

/// Continuous or categorical colour palette for rendering prediction layers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "lowercase")]
pub enum ColorMap {
    #[default]
    Viridis,
    Magma,
    Diverging,
    Categorical,
}

impl ColorMap {
    pub const ALL: [ColorMap; 4] = [
        ColorMap::Viridis,
        ColorMap::Magma,
        ColorMap::Diverging,
        ColorMap::Categorical,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            ColorMap::Viridis => "viridis",
            ColorMap::Magma => "magma",
            ColorMap::Diverging => "diverging",
            ColorMap::Categorical => "categorical",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ColorMap::Viridis => "Viridis",
            ColorMap::Magma => "Magma",
            ColorMap::Diverging => "Blue–Red",
            ColorMap::Categorical => "Classes",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "viridis" => Some(ColorMap::Viridis),
            "magma" => Some(ColorMap::Magma),
            "diverging" | "blue-red" | "diff" => Some(ColorMap::Diverging),
            "categorical" | "classes" => Some(ColorMap::Categorical),
            _ => None,
        }
    }
}

/// Where a prediction layer came from and whether a person has reviewed it.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct PredictionProvenance {
    /// Method or notebook identifier (e.g. `"notebook"`, `"lab.mitosis-detector"`).
    pub method: String,
    /// Model or method version.
    pub version: String,
    /// Optional digest of weights or manifest.
    pub digest: String,
    /// RFC 3339 UTC timestamp when the layer was produced.
    pub created_at: String,
    /// Person or agent who saved the layer.
    pub created_by: String,
    /// False until accepted in a review workflow; unreviewed layers show a
    /// clear "Unreviewed model output" badge.
    pub reviewed: bool,
    /// What an outside method was run with (`params`, `area`) and what else it
    /// gave (`numbers`, and what it `says` of itself). Null for other layers.
    #[serde(skip_serializing_if = "Value::is_null")]
    pub run: Value,
}

/// Display defaults stored with a prediction layer (and adjustable in the UI).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct PredictionDisplay {
    pub colormap: ColorMap,
    pub opacity: f32,
    pub channel: usize,
    /// Optional explicit `[min, max]` display range; when `None`, derived from
    /// the finite values of the active channel or point scores.
    pub range: Option<[f32; 2]>,
    /// Optional cut-off below which tiles or points are hidden.
    pub threshold: Option<f32>,
}

impl Default for PredictionDisplay {
    fn default() -> Self {
        Self {
            colormap: ColorMap::Viridis,
            opacity: 0.65,
            channel: 0,
            range: None,
            threshold: None,
        }
    }
}

/// One patch/tile rectangle in level-0 slide pixels.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PredictionTile {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl PredictionTile {
    pub fn contains(self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }

    pub fn center(self) -> [f64; 2] {
        [
            f64::from(self.x) + f64::from(self.w) * 0.5,
            f64::from(self.y) + f64::from(self.h) * 0.5,
        ]
    }
}

/// Regular grid layout detected for a [`PredictionMap`], enabling single-texture
/// GPU rendering even for slides with tens of thousands of patches.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GridLayout {
    pub origin_x: f32,
    pub origin_y: f32,
    pub step_x: f32,
    pub step_y: f32,
    pub cols: usize,
    pub rows: usize,
}

/// Tiled or patch-level prediction map: level-0 boxes with 1..K float channels
/// (scores, attention weights, class probabilities or reduced features).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct PredictionMap {
    /// Channel names (at least 1).
    pub channels: Vec<String>,
    /// Optional RGB class colours for [`ColorMap::Categorical`].
    #[serde(default)]
    pub class_colors: Vec<[u8; 3]>,
    /// Patch boxes in level-0 pixels.
    pub tiles: Vec<PredictionTile>,
    /// Row-major `tiles.len() * channels.len()` values (`NaN` for missing).
    pub values: Vec<f32>,
}

impl PredictionMap {
    pub fn channel_count(&self) -> usize {
        self.channels.len()
    }

    /// Value of `tile` in `channel`, or `None` if out of bounds or non-finite.
    pub fn value(&self, tile: usize, channel: usize) -> Option<f32> {
        let nc = self.channels.len();
        if nc == 0 || channel >= nc {
            return None;
        }
        let v = *self.values.get(tile * nc + channel)?;
        v.is_finite().then_some(v)
    }

    /// Finite `[min, max]` of `channel`, or `[0.0, 1.0]` when empty.
    pub fn value_range(&self, channel: usize) -> [f32; 2] {
        let nc = self.channels.len();
        if nc == 0 || channel >= nc || self.tiles.is_empty() {
            return [0.0, 1.0];
        }
        let mut lo = f32::INFINITY;
        let mut hi = f32::NEG_INFINITY;
        for i in 0..self.tiles.len() {
            if let Some(&v) = self.values.get(i * nc + channel)
                && v.is_finite()
            {
                lo = lo.min(v);
                hi = hi.max(v);
            }
        }
        if lo.is_finite() && hi.is_finite() {
            [lo, hi]
        } else {
            [0.0, 1.0]
        }
    }

    /// Per-channel finite ranges.
    pub fn channel_ranges(&self) -> Vec<[f32; 2]> {
        (0..self.channels.len())
            .map(|c| self.value_range(c))
            .collect()
    }

    /// Bounding box `[min_x, min_y, max_x, max_y]` of all tiles in level-0 pixels.
    pub fn bounds(&self) -> Option<[f32; 4]> {
        let first = self.tiles.first()?;
        let mut b = [first.x, first.y, first.x + first.w, first.y + first.h];
        for t in &self.tiles[1..] {
            b[0] = b[0].min(t.x);
            b[1] = b[1].min(t.y);
            b[2] = b[2].max(t.x + t.w);
            b[3] = b[3].max(t.y + t.h);
        }
        Some(b)
    }

    /// Index of the tile covering `(x, y)` in level-0 pixels.
    pub fn tile_at(&self, x: f32, y: f32) -> Option<usize> {
        self.tiles.iter().position(|t| t.contains(x, y))
    }

    /// Top `limit` tiles ordered by descending finite value in `channel`.
    pub fn top_tiles(&self, channel: usize, limit: usize) -> Vec<(usize, f32)> {
        let mut scored: Vec<(usize, f32)> = (0..self.tiles.len())
            .filter_map(|i| Some((i, self.value(i, channel)?)))
            .collect();
        scored.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        scored.truncate(limit);
        scored
    }

    /// Detect whether all tiles have uniform positive dimensions and align cleanly
    /// onto a bounded 2D grid (up to 4096×4096 cells) suitable for single-texture
    /// GPU rendering.
    pub fn grid_layout(&self) -> Option<GridLayout> {
        let first = self.tiles.first()?;
        let (w, h) = (first.w, first.h);
        if !(w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0) {
            return None;
        }
        let eps_x = (w * 1e-3).max(1e-3);
        let eps_y = (h * 1e-3).max(1e-3);
        let mut min_x = first.x;
        let mut min_y = first.y;
        let mut max_x = first.x;
        let mut max_y = first.y;
        for t in &self.tiles {
            if (t.w - w).abs() > eps_x || (t.h - h).abs() > eps_y {
                return None;
            }
            min_x = min_x.min(t.x);
            min_y = min_y.min(t.y);
            max_x = max_x.max(t.x);
            max_y = max_y.max(t.y);
        }
        // Verify every tile sits on an integer grid cell and total size fits in a texture.
        let mut max_col = 0usize;
        let mut max_row = 0usize;
        for t in &self.tiles {
            let fx = (t.x - min_x) / w;
            let fy = (t.y - min_y) / h;
            let cx = fx.round();
            let cy = fy.round();
            if (fx - cx).abs() > 0.02 || (fy - cy).abs() > 0.02 || cx < 0.0 || cy < 0.0 {
                return None;
            }
            max_col = max_col.max(cx as usize);
            max_row = max_row.max(cy as usize);
        }
        let cols = max_col + 1;
        let rows = max_row + 1;
        if cols > 4096 || rows > 4096 || cols.saturating_mul(rows) > 4_194_304 {
            return None;
        }
        Some(GridLayout {
            origin_x: min_x,
            origin_y: min_y,
            step_x: w,
            step_y: h,
            cols,
            rows,
        })
    }

    /// Compute a difference map (`self[ch_a] - other[ch_b]`) across tiles that
    /// share the same level-0 coordinates (rounded to 0.5 px).
    pub fn diff(
        &self,
        other: &PredictionMap,
        ch_a: usize,
        ch_b: usize,
        channel_name: String,
    ) -> Result<PredictionMap, String> {
        if ch_a >= self.channels.len() || ch_b >= other.channels.len() {
            return Err("channel index out of range".into());
        }
        let key = |t: PredictionTile| -> (i64, i64, i64, i64) {
            (
                (t.x * 2.0).round() as i64,
                (t.y * 2.0).round() as i64,
                (t.w * 2.0).round() as i64,
                (t.h * 2.0).round() as i64,
            )
        };
        let mut by_key: HashMap<(i64, i64, i64, i64), f32> =
            HashMap::with_capacity(other.tiles.len());
        for (i, &t) in other.tiles.iter().enumerate() {
            if let Some(v) = other.value(i, ch_b) {
                by_key.insert(key(t), v);
            }
        }
        let mut tiles = Vec::new();
        let mut values = Vec::new();
        for (i, &t) in self.tiles.iter().enumerate() {
            if let (Some(va), Some(&vb)) = (self.value(i, ch_a), by_key.get(&key(t))) {
                tiles.push(t);
                values.push(va - vb);
            }
        }
        if tiles.is_empty() {
            return Err("the two maps have no tiles in the same places, so they can't be compared tile by tile"
                .into());
        }
        Ok(PredictionMap {
            channels: vec![channel_name],
            class_colors: Vec::new(),
            tiles,
            values,
        })
    }
}

/// One scored point candidate (e.g. mitotic figure, rare cell or landmark).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ScoredPoint {
    pub x: f32,
    pub y: f32,
    pub score: f32,
    #[serde(default)]
    pub class: String,
    /// Optional radius in level-0 pixels (`0.0` draws a constant screen-space marker).
    #[serde(default)]
    pub radius: f32,
}

/// Lightweight scored point layer.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ScoredPoints {
    pub points: Vec<ScoredPoint>,
    #[serde(default)]
    pub class_colors: Vec<(String, [u8; 3])>,
}

impl ScoredPoints {
    pub fn score_range(&self) -> [f32; 2] {
        let mut lo = f32::INFINITY;
        let mut hi = f32::NEG_INFINITY;
        for p in &self.points {
            if p.score.is_finite() {
                lo = lo.min(p.score);
                hi = hi.max(p.score);
            }
        }
        if lo.is_finite() && hi.is_finite() {
            [lo, hi]
        } else {
            [0.0, 1.0]
        }
    }

    /// Top `limit` points ordered by descending finite score.
    pub fn top_points(&self, limit: usize) -> Vec<(usize, f32)> {
        let mut scored: Vec<(usize, f32)> = self
            .points
            .iter()
            .enumerate()
            .filter_map(|(i, p)| p.score.is_finite().then_some((i, p.score)))
            .collect();
        scored.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        scored.truncate(limit);
        scored
    }

    /// Nearest point within `radius_px` (level-0 pixels) of `(x, y)` that passes
    /// `threshold`.
    pub fn point_near(
        &self,
        x: f32,
        y: f32,
        radius_px: f32,
        threshold: Option<f32>,
    ) -> Option<usize> {
        let mut best: Option<(usize, f32)> = None;
        for (i, p) in self.points.iter().enumerate() {
            if let Some(th) = threshold
                && (!p.score.is_finite() || p.score < th)
            {
                continue;
            }
            let r = radius_px.max(p.radius);
            let d2 = (p.x - x).powi(2) + (p.y - y).powi(2);
            if d2 <= r * r && best.is_none_or(|(_, bd2)| d2 < bd2) {
                best = Some((i, d2));
            }
        }
        best.map(|(i, _)| i)
    }
}

/// A set of cells kept beside the slide's current one, with its
/// measurements and gene counts. Clones share the cells.
#[derive(Debug, Clone)]
pub struct KeptCells(pub Arc<Detections>);

impl PartialEq for KeptCells {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0) || self.0.encode() == other.0.encode()
    }
}

impl KeptCells {
    /// The set as [`Detections::encode_into`] writes it, after its length,
    /// and then its gene counts, unless there are none here.
    fn write(&self, out: &mut dyn Write) -> io::Result<()> {
        out.write_all(&(self.0.encoded_len() as u64).to_le_bytes())?;
        self.0.encode_into(out)?;
        match self.0.genes().filter(|g| !g.listed_only()) {
            Some(g) => out.write_all(&g.encode()),
            None => Ok(()),
        }
    }

    fn read(bytes: &[u8]) -> Result<Self, String> {
        let cut = || "truncated prediction data".to_owned();
        let (len, rest) = bytes.split_first_chunk::<8>().ok_or_else(cut)?;
        let len = usize::try_from(u64::from_le_bytes(*len)).map_err(|_| cut())?;
        let (cells, genes) = rest.split_at_checked(len).ok_or_else(cut)?;
        let mut cells = Detections::decode(cells)?;
        if !genes.is_empty() {
            cells.set_genes(Arc::new(crate::genes::Genes::decode(genes)?));
        }
        Ok(KeptCells(Arc::new(cells)))
    }
}

/// The payload of a [`PredictionLayer`].
#[derive(Debug, Clone, PartialEq)]
pub enum PredictionData {
    Map(PredictionMap),
    Points(ScoredPoints),
    Cells(KeptCells),
}

/// A first-class prediction layer attached to a slide.
#[derive(Debug, Clone, PartialEq)]
pub struct PredictionLayer {
    pub id: String,
    pub name: String,
    pub provenance: PredictionProvenance,
    pub display: PredictionDisplay,
    pub data: PredictionData,
}

/// Lightweight summary of a stored prediction layer (for listing, API and web UI).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PredictionSummary {
    pub id: String,
    pub name: String,
    /// `"map"`, `"points"` or `"cells"`.
    pub kind: String,
    /// Number of tiles, points or cells.
    pub count: usize,
    /// Channel names (for `"map"`), otherwise empty.
    pub channels: Vec<String>,
    pub provenance: PredictionProvenance,
    pub display: PredictionDisplay,
    /// Finite `[min, max]` of the active channel (or point scores).
    pub value_range: [f32; 2],
    /// Fingerprint of the layer as it is stored (hex FNV-1a 64-bit of the
    /// encoded binary).
    pub fingerprint: String,
    /// Fingerprint of what it says: its name and values, without its colours
    /// or who saved it. See [`PredictionLayer::content_fingerprint`].
    #[serde(default)]
    pub content: String,
    /// How far its tiles or points reach. Layers saved before 2026-12-29
    /// don't say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reach: Option<LayerReach>,
    /// Set when some or all of it lies outside the slide, where nobody can
    /// see it. The server works it out when it answers; it is not stored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outside: Option<Outside>,
}

/// Validate a prediction layer id: 1..=128 ASCII chars from `[A-Za-z0-9._:-]`,
/// no leading/trailing `.` and no `..`.
pub fn validate_layer_id(id: &str) -> Result<(), String> {
    if id.is_empty() || id.len() > 128 {
        return Err("prediction layer id must be 1 to 128 characters".into());
    }
    if id.starts_with('.') || id.ends_with('.') || id.contains("..") {
        return Err(format!("invalid prediction layer id: {id:?}"));
    }
    if !id
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'))
    {
        return Err(format!(
            "prediction layer id {id:?} may only contain letters, digits, '-', '_', '.' and ':'"
        ));
    }
    Ok(())
}

/// The id of the layer called `name`: `"Tumour score"` is `"tumour-score"`.
///
/// A name that says more than its id can hold (`"PD-L1 +"`, `"腫瘍"`, a very
/// long one) gets a short code from the whole name too, so that two names
/// never take each other's place. `training/patina_project.py` does the same.
pub fn slugify_layer_id(name: &str) -> String {
    let mut out = String::new();
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    let plain = name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '-' | '_'));
    let short = out.len() <= 64;
    out.truncate(64);
    let out = out.trim_matches('-');
    let out = if out.is_empty() { "layer" } else { out };
    if plain && short {
        return out.to_owned();
    }
    let code = name.bytes().fold(0x811c_9dc5_u32, |h, b| {
        (h ^ u32::from(b)).wrapping_mul(0x0100_0193)
    });
    format!("{out}-{code:08x}")
}

/// Stable 64-bit FNV-1a hex fingerprint for compact prediction bytes.
pub fn fingerprint(bytes: &[u8]) -> String {
    let mut h = Fnv::default();
    h.add(bytes);
    h.hex()
}

/// Works out a [`fingerprint`] piece by piece.
struct Fnv(u64);

impl Default for Fnv {
    fn default() -> Self {
        Fnv(0xcbf2_9ce4_8422_2325)
    }
}

impl Fnv {
    fn add(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = (self.0 ^ u64::from(b)).wrapping_mul(0x100_0000_01b3);
        }
    }

    fn hex(&self) -> String {
        format!("{:016x}", self.0)
    }
}

impl Write for Fnv {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.add(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Header JSON stored inside the compact `PPRD` binary format.
#[derive(Serialize, Deserialize)]
struct WireHeader {
    id: String,
    name: String,
    provenance: PredictionProvenance,
    display: PredictionDisplay,
    /// `"map"`, `"points"` or `"cells"`.
    kind: String,
    count: usize,
    #[serde(default)]
    channels: Vec<String>,
    #[serde(default)]
    channel_ranges: Vec<[f32; 2]>,
    #[serde(default)]
    class_colors: Vec<[u8; 3]>,
    #[serde(default)]
    point_classes: Vec<String>,
    #[serde(default)]
    point_class_colors: Vec<(String, [u8; 3])>,
    #[serde(default)]
    score_range: [f32; 2],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reach: Option<LayerReach>,
}

impl WireHeader {
    /// The start of a [`PredictionLayer::content_fingerprint`]; the values
    /// follow. The ranges are left out, as they come from the values.
    fn content(mut self) -> io::Result<Fnv> {
        self.provenance = PredictionProvenance::default();
        self.display = PredictionDisplay::default();
        self.channel_ranges.clear();
        self.score_range = [0.0, 1.0];
        self.reach = None;
        let mut h = Fnv::default();
        h.add(&serde_json::to_vec(&self).map_err(io::Error::other)?);
        Ok(h)
    }

    fn summary(&self, fingerprint: String, content: String) -> PredictionSummary {
        let ranges = &self.channel_ranges;
        let ch = self.display.channel.min(ranges.len().saturating_sub(1));
        PredictionSummary {
            id: self.id.clone(),
            name: self.name.clone(),
            kind: self.kind.clone(),
            count: self.count,
            channels: self.channels.clone(),
            provenance: self.provenance.clone(),
            display: self.display.clone(),
            value_range: match self.kind.as_str() {
                "map" => ranges.get(ch).copied().unwrap_or([0.0, 1.0]),
                _ => self.score_range,
            },
            fingerprint,
            content,
            reach: self.reach,
            outside: None,
        }
    }
}

impl PredictionLayer {
    /// A fingerprint of what the layer says (its name and its values), which
    /// stays the same when only its colours or who saved it differ. A stored
    /// layer has it in its summary, so the layer itself need not be read.
    pub fn content_fingerprint(&self) -> String {
        let (header, classes) = self.header();
        let mut h = header.content().expect("a header is always JSON");
        self.payload(&classes, &mut h).expect("nothing to fail");
        h.hex()
    }

    pub fn summary(&self) -> PredictionSummary {
        self.summary_with_fingerprint(fingerprint(&self.encode()))
    }

    pub fn summary_with_fingerprint(&self, fp: String) -> PredictionSummary {
        self.header().0.summary(fp, self.content_fingerprint())
    }

    /// Roughly how much memory its values take, in bytes.
    pub fn size(&self) -> usize {
        match &self.data {
            PredictionData::Map(m) => {
                size_of_val(m.tiles.as_slice()) + size_of_val(m.values.as_slice())
            }
            PredictionData::Points(p) => {
                let text: usize = p.points.iter().map(|p| p.class.len()).sum();
                size_of_val(p.points.as_slice()) + text
            }
            PredictionData::Cells(c) => c.0.encoded_len(),
        }
    }

    /// Validate layer structure before encoding or saving.
    pub fn validate(&self) -> Result<(), String> {
        validate_layer_id(&self.id)?;
        if self.name.trim().is_empty() {
            return Err("prediction layer name cannot be empty".into());
        }
        match &self.data {
            PredictionData::Map(m) => {
                if m.channels.is_empty() || m.channels.len() > MAX_CHANNELS {
                    return Err(format!(
                        "prediction map must have 1..={MAX_CHANNELS} channels, got {}",
                        m.channels.len()
                    ));
                }
                if m.tiles.len() > MAX_ITEMS {
                    return Err(format!("too many tiles ({} > {MAX_ITEMS})", m.tiles.len()));
                }
                let want = m
                    .tiles
                    .len()
                    .checked_mul(m.channels.len())
                    .ok_or_else(|| "tile * channel count overflow".to_owned())?;
                if m.values.len() != want {
                    return Err(format!(
                        "prediction map has {} values for {} tiles × {} channels (expected {want})",
                        m.values.len(),
                        m.tiles.len(),
                        m.channels.len()
                    ));
                }
            }
            PredictionData::Points(p) => {
                if p.points.len() > MAX_ITEMS {
                    return Err(format!(
                        "too many scored points ({} > {MAX_ITEMS})",
                        p.points.len()
                    ));
                }
            }
            PredictionData::Cells(c) => {
                if c.0.len() > MAX_ITEMS {
                    return Err(format!("too many cells ({} > {MAX_ITEMS})", c.0.len()));
                }
            }
        }
        Ok(())
    }

    /// Encode into Patina's compact `PPRD` v1 binary format.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        self.encode_into(&mut out).expect("Vec write cannot fail");
        out
    }

    pub fn encode_into(&self, out: &mut dyn Write) -> io::Result<()> {
        out.write_all(MAGIC)?;
        out.write_all(&VERSION.to_le_bytes())?;
        let (header, classes) = self.header();
        let header = serde_json::to_vec(&header).map_err(io::Error::other)?;
        out.write_all(&(header.len() as u32).to_le_bytes())?;
        out.write_all(&header)?;
        self.payload(&classes, out)
    }

    /// The header, and for points the number of each one's class in it.
    fn header(&self) -> (WireHeader, Vec<u32>) {
        let mut header = WireHeader {
            id: self.id.clone(),
            name: self.name.clone(),
            provenance: self.provenance.clone(),
            display: self.display.clone(),
            kind: String::new(),
            count: 0,
            channels: Vec::new(),
            channel_ranges: Vec::new(),
            class_colors: Vec::new(),
            point_classes: Vec::new(),
            point_class_colors: Vec::new(),
            score_range: [0.0, 1.0],
            reach: LayerReach::of(&self.data),
        };
        let mut indices = Vec::new();
        match &self.data {
            PredictionData::Map(m) => {
                header.kind = "map".into();
                header.count = m.tiles.len();
                header.channels.clone_from(&m.channels);
                header.channel_ranges = m.channel_ranges();
                header.class_colors.clone_from(&m.class_colors);
            }
            PredictionData::Points(p) => {
                let mut known: HashMap<&str, u32> = HashMap::new();
                indices.reserve(p.points.len());
                for pt in &p.points {
                    indices.push(*known.entry(&pt.class).or_insert_with(|| {
                        header.point_classes.push(pt.class.clone());
                        header.point_classes.len() as u32 - 1
                    }));
                }
                header.kind = "points".into();
                header.count = p.points.len();
                header.point_class_colors.clone_from(&p.class_colors);
                header.score_range = p.score_range();
            }
            PredictionData::Cells(c) => {
                header.kind = "cells".into();
                header.count = c.0.len();
            }
        }
        (header, indices)
    }

    /// What follows the header.
    fn payload(&self, classes: &[u32], out: &mut dyn Write) -> io::Result<()> {
        match &self.data {
            PredictionData::Map(m) => {
                out.write_all(&(m.tiles.len() as u32).to_le_bytes())?;
                out.write_all(&(m.channels.len() as u32).to_le_bytes())?;
                for t in &m.tiles {
                    for v in [t.x, t.y, t.w, t.h] {
                        out.write_all(&v.to_le_bytes())?;
                    }
                }
                for &v in &m.values {
                    out.write_all(&v.to_le_bytes())?;
                }
            }
            PredictionData::Points(p) => {
                out.write_all(&(p.points.len() as u32).to_le_bytes())?;
                for (pt, class) in p.points.iter().zip(classes) {
                    for v in [pt.x, pt.y, pt.score, pt.radius] {
                        out.write_all(&v.to_le_bytes())?;
                    }
                    out.write_all(&class.to_le_bytes())?;
                }
            }
            PredictionData::Cells(c) => c.write(out)?,
        }
        Ok(())
    }

    /// Decode a compact `PPRD` v1 binary buffer.
    pub fn decode(bytes: &[u8]) -> Result<Self, String> {
        let mut r = Cursor::new(bytes);
        let header = read_header(&mut r)?;
        match header.kind.as_str() {
            "map" => {
                let n_tiles = read_u32(&mut r)? as usize;
                let n_ch = read_u32(&mut r)? as usize;
                if n_tiles > MAX_ITEMS
                    || n_ch == 0
                    || n_ch > MAX_CHANNELS
                    || n_ch != header.channels.len()
                {
                    return Err("invalid prediction map dimensions".into());
                }
                let mut tiles = Vec::with_capacity(n_tiles);
                for _ in 0..n_tiles {
                    tiles.push(PredictionTile {
                        x: read_f32(&mut r)?,
                        y: read_f32(&mut r)?,
                        w: read_f32(&mut r)?,
                        h: read_f32(&mut r)?,
                    });
                }
                let n_vals = n_tiles
                    .checked_mul(n_ch)
                    .ok_or_else(|| "prediction map size overflow".to_owned())?;
                let mut values = Vec::with_capacity(n_vals);
                for _ in 0..n_vals {
                    values.push(read_f32(&mut r)?);
                }
                let layer = PredictionLayer {
                    id: header.id,
                    name: header.name,
                    provenance: header.provenance,
                    display: header.display,
                    data: PredictionData::Map(PredictionMap {
                        channels: header.channels,
                        class_colors: header.class_colors,
                        tiles,
                        values,
                    }),
                };
                layer.validate()?;
                Ok(layer)
            }
            "points" => {
                let n_pts = read_u32(&mut r)? as usize;
                if n_pts > MAX_ITEMS {
                    return Err("too many scored points".into());
                }
                let mut points = Vec::with_capacity(n_pts);
                for _ in 0..n_pts {
                    let x = read_f32(&mut r)?;
                    let y = read_f32(&mut r)?;
                    let score = read_f32(&mut r)?;
                    let radius = read_f32(&mut r)?;
                    let cls_idx = read_u32(&mut r)? as usize;
                    let class = header
                        .point_classes
                        .get(cls_idx)
                        .cloned()
                        .unwrap_or_default();
                    points.push(ScoredPoint {
                        x,
                        y,
                        score,
                        class,
                        radius,
                    });
                }
                let layer = PredictionLayer {
                    id: header.id,
                    name: header.name,
                    provenance: header.provenance,
                    display: header.display,
                    data: PredictionData::Points(ScoredPoints {
                        points,
                        class_colors: header.point_class_colors,
                    }),
                };
                layer.validate()?;
                Ok(layer)
            }
            "cells" => {
                let layer = PredictionLayer {
                    id: header.id,
                    name: header.name,
                    provenance: header.provenance,
                    display: header.display,
                    data: PredictionData::Cells(KeptCells::read(&bytes[r.position() as usize..])?),
                };
                layer.validate()?;
                Ok(layer)
            }
            other => Err(format!("unknown prediction layer kind {other:?}")),
        }
    }

    /// The summary of an encoded layer, without unpacking its values. It goes
    /// through all of `bytes` for the fingerprints, so a store keeps it beside
    /// the layer rather than asking for it at every listing.
    pub fn decode_summary(bytes: &[u8]) -> Result<PredictionSummary, String> {
        let mut r = Cursor::new(bytes);
        let header = read_header(&mut r)?;
        let summary = header.summary(fingerprint(bytes), String::new());
        let mut content = header.content().map_err(|e| e.to_string())?;
        content.add(&bytes[r.position() as usize..]);
        Ok(PredictionSummary {
            content: content.hex(),
            ..summary
        })
    }

    /// Export to standard GeoJSON (`FeatureCollection`) for external tools.
    pub fn to_geojson(&self) -> Value {
        let features: Vec<Value> = match &self.data {
            PredictionData::Cells(c) => match c.0.to_geojson(&[])["features"].take() {
                Value::Array(cells) => cells,
                _ => Vec::new(),
            },
            PredictionData::Map(m) => m
                .tiles
                .iter()
                .enumerate()
                .map(|(i, t)| {
                    let (x0, y0, x1, y1) = (
                        f64::from(t.x),
                        f64::from(t.y),
                        f64::from(t.x + t.w),
                        f64::from(t.y + t.h),
                    );
                    let mut scores = Map::new();
                    for (c, ch) in m.channels.iter().enumerate() {
                        if let Some(v) = m.value(i, c) {
                            scores.insert(ch.clone(), json!(v));
                        }
                    }
                    json!({
                        "type": "Feature",
                        "geometry": {
                            "type": "Polygon",
                            "coordinates": [[[x0, y0], [x1, y0], [x1, y1], [x0, y1], [x0, y0]]]
                        },
                        "properties": {
                            "layer": self.id,
                            "objectType": "prediction_tile",
                            "scores": scores,
                            "reviewed": self.provenance.reviewed,
                        }
                    })
                })
                .collect(),
            PredictionData::Points(p) => p
                .points
                .iter()
                .map(|pt| {
                    let mut props = Map::new();
                    props.insert("layer".into(), json!(self.id));
                    props.insert("objectType".into(), json!("scored_point"));
                    props.insert("score".into(), json!(pt.score));
                    if !pt.class.is_empty() {
                        props.insert("class".into(), json!(pt.class));
                    }
                    if pt.radius > 0.0 {
                        props.insert("radius".into(), json!(pt.radius));
                    }
                    props.insert("reviewed".into(), json!(self.provenance.reviewed));
                    json!({
                        "type": "Feature",
                        "geometry": {
                            "type": "Point",
                            "coordinates": [f64::from(pt.x), f64::from(pt.y)]
                        },
                        "properties": props
                    })
                })
                .collect(),
        };
        json!({
            "type": "FeatureCollection",
            "properties": {
                "id": self.id,
                "name": self.name,
                "provenance": self.provenance,
                "display": self.display,
            },
            "features": features
        })
    }

    /// Export to RFC 4180 CSV (`x,y,w,h,<channels...>` or `x,y,score,class,radius`).
    /// Cells come with their measurements, in level-0 pixels.
    pub fn to_csv(&self) -> String {
        let mut out = String::new();
        match &self.data {
            PredictionData::Cells(c) => out = c.0.to_csv(&self.name, None),
            PredictionData::Map(m) => {
                out.push_str("x,y,w,h");
                for ch in &m.channels {
                    out.push(',');
                    push_csv(&mut out, ch);
                }
                out.push('\n');
                for (i, t) in m.tiles.iter().enumerate() {
                    out.push_str(&format!("{},{},{},{}", t.x, t.y, t.w, t.h));
                    for c in 0..m.channels.len() {
                        out.push(',');
                        if let Some(v) = m.value(i, c) {
                            out.push_str(&v.to_string());
                        }
                    }
                    out.push('\n');
                }
            }
            PredictionData::Points(p) => {
                out.push_str("x,y,score,class,radius\n");
                for pt in &p.points {
                    out.push_str(&format!("{},{},{},", pt.x, pt.y, pt.score));
                    push_csv(&mut out, &pt.class);
                    out.push_str(&format!(",{}\n", pt.radius));
                }
            }
        }
        out
    }

    /// Structured JSON representation (used by REST API `?format=json` and MCP).
    pub fn to_json(&self) -> Value {
        match &self.data {
            PredictionData::Map(m) => json!({
                "id": self.id,
                "name": self.name,
                "kind": "map",
                "provenance": self.provenance,
                "display": self.display,
                "channels": m.channels,
                "class_colors": m.class_colors,
                "tiles": m.tiles.iter().map(|t| [t.x, t.y, t.w, t.h]).collect::<Vec<_>>(),
                "values": m.values,
            }),
            PredictionData::Points(p) => json!({
                "id": self.id,
                "name": self.name,
                "kind": "points",
                "provenance": self.provenance,
                "display": self.display,
                "class_colors": p.class_colors,
                "points": p.points,
            }),
            PredictionData::Cells(_) => json!({
                "id": self.id,
                "name": self.name,
                "kind": "cells",
                "provenance": self.provenance,
                "display": self.display,
                "cells": self.to_geojson(),
            }),
        }
    }

    /// Parse a structured JSON payload (from REST API, MCP or Python SDK) into a
    /// [`PredictionLayer`].
    pub fn from_json(v: &Value, default_id: Option<&str>) -> Result<Self, String> {
        let name = v["name"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or(default_id)
            .ok_or_else(|| "prediction layer requires a non-empty \"name\"".to_owned())?
            .to_owned();
        let id = v["id"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or(default_id)
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| slugify_layer_id(&name));
        validate_layer_id(&id)?;
        let provenance: PredictionProvenance = if v.get("provenance").is_some_and(|p| !p.is_null())
        {
            serde_json::from_value(v["provenance"].clone())
                .map_err(|e| format!("invalid provenance: {e}"))?
        } else {
            PredictionProvenance::default()
        };
        let display: PredictionDisplay = if v.get("display").is_some_and(|d| !d.is_null()) {
            serde_json::from_value(v["display"].clone())
                .map_err(|e| format!("invalid display settings: {e}"))?
        } else {
            PredictionDisplay::default()
        };
        let kind = v["kind"].as_str().unwrap_or(if v.get("cells").is_some() {
            "cells"
        } else if v.get("points").is_some() {
            "points"
        } else {
            "map"
        });
        let data = match kind {
            "map" => {
                let channels: Vec<String> = if let Some(arr) = v["channels"].as_array() {
                    arr.iter()
                        .map(|c| {
                            c.as_str()
                                .map(ToOwned::to_owned)
                                .ok_or_else(|| "channel names must be strings".to_owned())
                        })
                        .collect::<Result<_, _>>()?
                } else {
                    vec![name.clone()]
                };
                let class_colors: Vec<[u8; 3]> = v
                    .get("class_colors")
                    .and_then(|c| serde_json::from_value(c.clone()).ok())
                    .unwrap_or_default();
                let raw_tiles = v["tiles"]
                    .as_array()
                    .ok_or_else(|| "prediction map requires \"tiles\" array".to_owned())?;
                let mut tiles = Vec::with_capacity(raw_tiles.len());
                for item in raw_tiles {
                    if let Some(a) = item.as_array() {
                        if a.len() != 4 {
                            return Err("each tile array must be [x, y, w, h]".into());
                        }
                        tiles.push(PredictionTile {
                            x: a[0].as_f64().ok_or("tile x must be a number")? as f32,
                            y: a[1].as_f64().ok_or("tile y must be a number")? as f32,
                            w: a[2].as_f64().ok_or("tile w must be a number")? as f32,
                            h: a[3].as_f64().ok_or("tile h must be a number")? as f32,
                        });
                    } else {
                        let t: PredictionTile = serde_json::from_value(item.clone())
                            .map_err(|e| format!("invalid tile: {e}"))?;
                        tiles.push(t);
                    }
                }
                let raw_vals = v["values"]
                    .as_array()
                    .ok_or_else(|| "prediction map requires \"values\" array".to_owned())?;
                let mut values = Vec::with_capacity(raw_vals.len());
                for val in raw_vals {
                    if val.is_null() {
                        values.push(f32::NAN);
                    } else if let Some(n) = val.as_f64() {
                        values.push(n as f32);
                    } else if let Some(arr) = val.as_array() {
                        // Also accept nested [[c0, c1], ...] per tile for convenience.
                        for inner in arr {
                            values.push(inner.as_f64().map_or(f32::NAN, |x| x as f32));
                        }
                    } else {
                        return Err("prediction map values must be numbers or null".into());
                    }
                }
                PredictionData::Map(PredictionMap {
                    channels,
                    class_colors,
                    tiles,
                    values,
                })
            }
            "points" => {
                let raw_pts = v["points"]
                    .as_array()
                    .ok_or_else(|| "scored points layer requires \"points\" array".to_owned())?;
                let mut points = Vec::with_capacity(raw_pts.len());
                for item in raw_pts {
                    let pt: ScoredPoint = serde_json::from_value(item.clone())
                        .map_err(|e| format!("invalid scored point: {e}"))?;
                    points.push(pt);
                }
                let class_colors: Vec<(String, [u8; 3])> = v
                    .get("class_colors")
                    .and_then(|c| serde_json::from_value(c.clone()).ok())
                    .unwrap_or_default();
                PredictionData::Points(ScoredPoints {
                    points,
                    class_colors,
                })
            }
            "cells" => {
                if !v["cells"]["features"].is_array() {
                    return Err(
                        "a set of cells requires \"cells\", a GeoJSON FeatureCollection".into(),
                    );
                }
                let (cells, _) = Detections::from_geojson(&v["cells"]);
                PredictionData::Cells(KeptCells(Arc::new(cells)))
            }
            other => return Err(format!("unknown prediction layer kind {other:?}")),
        };
        let layer = PredictionLayer {
            id,
            name,
            provenance,
            display,
            data,
        };
        layer.validate()?;
        Ok(layer)
    }
}

fn push_csv(out: &mut String, s: &str) {
    if s.contains([',', '"', '\n', '\r']) {
        out.push('"');
        out.push_str(&s.replace('"', "\"\""));
        out.push('"');
    } else {
        out.push_str(s);
    }
}

fn read_u32(r: &mut Cursor<&[u8]>) -> Result<u32, String> {
    let mut b = [0u8; 4];
    r.read_exact(&mut b)
        .map_err(|e| format!("truncated prediction data: {e}"))?;
    Ok(u32::from_le_bytes(b))
}

fn read_f32(r: &mut Cursor<&[u8]>) -> Result<f32, String> {
    let mut b = [0u8; 4];
    r.read_exact(&mut b)
        .map_err(|e| format!("truncated prediction data: {e}"))?;
    Ok(f32::from_le_bytes(b))
}

fn read_header(r: &mut Cursor<&[u8]>) -> Result<WireHeader, String> {
    let mut magic = [0u8; 4];
    r.read_exact(&mut magic)
        .map_err(|_| "not a Patina prediction layer (too short)".to_owned())?;
    if &magic != MAGIC {
        return Err("not a Patina prediction layer".into());
    }
    let ver = read_u32(r)?;
    if ver != VERSION {
        return Err(format!("unsupported prediction layer version {ver}"));
    }
    let hlen = read_u32(r)? as usize;
    if hlen == 0 || hlen > MAX_HEADER_BYTES {
        return Err(format!("invalid prediction header size {hlen}"));
    }
    let mut hbuf = vec![0u8; hlen];
    r.read_exact(&mut hbuf)
        .map_err(|e| format!("truncated prediction header: {e}"))?;
    serde_json::from_slice(&hbuf).map_err(|e| format!("corrupt prediction header: {e}"))
}

// ---- Colourmaps ----

const VIRIDIS: [[u8; 3]; 6] = [
    [68, 1, 84],
    [65, 68, 135],
    [42, 120, 142],
    [34, 168, 132],
    [122, 209, 81],
    [253, 231, 37],
];

const MAGMA: [[u8; 3]; 6] = [
    [0, 0, 4],
    [59, 15, 112],
    [140, 41, 129],
    [222, 73, 104],
    [254, 159, 109],
    [252, 253, 191],
];

/// Diverging blue → neutral light → red, ideal for `A - B` comparison maps.
const DIVERGING: [[u8; 3]; 5] = [
    [33, 102, 172],
    [103, 169, 207],
    [247, 247, 247],
    [239, 138, 98],
    [178, 24, 43],
];

/// Distinct qualitative palette for categorical predictions and scored-point classes.
const CATEGORICAL: [[u8; 3]; 10] = [
    [230, 159, 0],
    [86, 180, 233],
    [0, 158, 115],
    [240, 228, 66],
    [0, 114, 178],
    [213, 94, 0],
    [204, 121, 167],
    [153, 153, 153],
    [102, 194, 165],
    [252, 141, 98],
];

fn sample_stops(stops: &[[u8; 3]], t: f32) -> [u8; 3] {
    let t = t.clamp(0.0, 1.0);
    let pos = t * (stops.len() - 1) as f32;
    let i = (pos.floor() as usize).min(stops.len() - 2);
    let f = pos - i as f32;
    let (a, b) = (stops[i], stops[i + 1]);
    [
        (f32::from(a[0]) + (f32::from(b[0]) - f32::from(a[0])) * f).round() as u8,
        (f32::from(a[1]) + (f32::from(b[1]) - f32::from(a[1])) * f).round() as u8,
        (f32::from(a[2]) + (f32::from(b[2]) - f32::from(a[2])) * f).round() as u8,
    ]
}

/// Sample a colourmap for normalized `t` in `[0.0, 1.0]` (or integer class index
/// when `map == ColorMap::Categorical`).
pub fn colormap_rgb(map: ColorMap, value: f32, range: [f32; 2], custom: &[[u8; 3]]) -> [u8; 3] {
    match map {
        ColorMap::Viridis => sample_stops(&VIRIDIS, normalize(value, range)),
        ColorMap::Magma => sample_stops(&MAGMA, normalize(value, range)),
        ColorMap::Diverging => {
            // Center diverging maps symmetrically around 0 when the range spans 0.
            let t = if range[0] < 0.0 && range[1] > 0.0 {
                let m = range[0].abs().max(range[1].abs()).max(1e-6);
                (value / (2.0 * m)) + 0.5
            } else {
                normalize(value, range)
            };
            sample_stops(&DIVERGING, t)
        }
        ColorMap::Categorical => {
            let idx = value.round().max(0.0) as usize;
            class_rgb(idx, custom)
        }
    }
}

pub fn class_rgb(index: usize, custom: &[[u8; 3]]) -> [u8; 3] {
    custom
        .get(index)
        .copied()
        .unwrap_or(CATEGORICAL[index % CATEGORICAL.len()])
}

fn normalize(value: f32, range: [f32; 2]) -> f32 {
    let span = range[1] - range[0];
    if !span.is_finite() || span.abs() < 1e-12 {
        0.5
    } else {
        ((value - range[0]) / span).clamp(0.0, 1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_map() -> PredictionLayer {
        PredictionLayer {
            id: "tumour-score".into(),
            name: "Tumour score".into(),
            provenance: PredictionProvenance {
                method: "notebook".into(),
                version: "1.0".into(),
                digest: "sha256:abc".into(),
                created_at: "2026-12-28T22:00:00Z".into(),
                created_by: "alice".into(),
                reviewed: false,
                run: Default::default(),
            },
            display: PredictionDisplay {
                colormap: ColorMap::Viridis,
                opacity: 0.7,
                channel: 0,
                range: Some([0.0, 1.0]),
                threshold: Some(0.25),
            },
            data: PredictionData::Map(PredictionMap {
                channels: vec!["Tumour".into(), "Stroma".into()],
                class_colors: Vec::new(),
                tiles: vec![
                    PredictionTile {
                        x: 0.0,
                        y: 0.0,
                        w: 256.0,
                        h: 256.0,
                    },
                    PredictionTile {
                        x: 256.0,
                        y: 0.0,
                        w: 256.0,
                        h: 256.0,
                    },
                    PredictionTile {
                        x: 0.0,
                        y: 256.0,
                        w: 256.0,
                        h: 256.0,
                    },
                ],
                values: vec![0.1, 0.9, 0.85, 0.15, f32::NAN, 0.5],
            }),
        }
    }

    fn sample_points() -> PredictionLayer {
        PredictionLayer {
            id: "mitoses".into(),
            name: "Mitosis candidates".into(),
            provenance: PredictionProvenance {
                method: "mitosis-v1".into(),
                reviewed: false,
                run: Default::default(),
                ..Default::default()
            },
            display: PredictionDisplay::default(),
            data: PredictionData::Points(ScoredPoints {
                points: vec![
                    ScoredPoint {
                        x: 100.0,
                        y: 200.0,
                        score: 0.92,
                        class: "Mitosis".into(),
                        radius: 12.0,
                    },
                    ScoredPoint {
                        x: 400.0,
                        y: 500.0,
                        score: 0.41,
                        class: "Atypical".into(),
                        radius: 0.0,
                    },
                ],
                class_colors: vec![("Mitosis".into(), [255, 80, 80])],
            }),
        }
    }

    #[test]
    fn binary_round_trip_map_and_summary() {
        let layer = sample_map();
        let bytes = layer.encode();
        let summary = PredictionLayer::decode_summary(&bytes).unwrap();
        assert_eq!(summary.id, "tumour-score");
        assert_eq!(summary.kind, "map");
        assert_eq!(summary.count, 3);
        assert_eq!(summary.channels, vec!["Tumour", "Stroma"]);
        assert_eq!(summary.value_range, [0.1, 0.85]);
        assert!(!summary.provenance.reviewed);

        let decoded = PredictionLayer::decode(&bytes).unwrap();
        assert_eq!(decoded.id, layer.id);
        assert_eq!(decoded.provenance, layer.provenance);
        let PredictionData::Map(m) = decoded.data else {
            panic!("expected map")
        };
        assert_eq!(m.tiles.len(), 3);
        assert_eq!(m.value(0, 0), Some(0.1));
        assert_eq!(m.value(1, 0), Some(0.85));
        assert_eq!(m.value(2, 0), None);
        assert_eq!(m.value(2, 1), Some(0.5));
        assert_eq!(m.top_tiles(0, 5), vec![(1, 0.85), (0, 0.1)]);
        assert_eq!(m.tile_at(300.0, 10.0), Some(1));
        assert_eq!(m.tile_at(300.0, 300.0), None);
        let grid = m.grid_layout().expect("regular 2x2 grid");
        assert_eq!((grid.cols, grid.rows), (2, 2));
    }

    #[test]
    fn a_summary_says_whether_the_content_changed() {
        for layer in [sample_map(), sample_points()] {
            let was = PredictionLayer::decode_summary(&layer.encode()).unwrap();
            assert_eq!(was, layer.summary());
            assert_eq!(was.content, layer.content_fingerprint());

            let mut seen = layer.clone();
            seen.display.opacity = 0.1;
            seen.provenance.created_by = "someone else".into();
            let now = PredictionLayer::decode_summary(&seen.encode()).unwrap();
            assert_ne!(now.fingerprint, was.fingerprint);
            assert_eq!(now.content, was.content);

            let mut other = layer.clone();
            match &mut other.data {
                PredictionData::Cells(_) => unreachable!("not made here"),
                PredictionData::Map(m) => m.values[0] = 0.123,
                PredictionData::Points(p) => p.points[0].class = "Other".into(),
            }
            assert_ne!(other.summary().content, was.content);
            other = layer;
            other.name.push('!');
            assert_ne!(other.summary().content, was.content);
        }
    }

    #[test]
    fn binary_round_trip_points() {
        let layer = sample_points();
        let bytes = layer.encode();
        let summary = PredictionLayer::decode_summary(&bytes).unwrap();
        assert_eq!(summary.kind, "points");
        assert_eq!(summary.count, 2);
        assert_eq!(summary.value_range, [0.41, 0.92]);

        let decoded = PredictionLayer::decode(&bytes).unwrap();
        assert_eq!(decoded, layer);
        let PredictionData::Points(p) = decoded.data else {
            panic!("expected points")
        };
        assert_eq!(p.top_points(1), vec![(0, 0.92)]);
        assert_eq!(p.point_near(105.0, 200.0, 10.0, Some(0.5)), Some(0));
        assert_eq!(p.point_near(400.0, 500.0, 10.0, Some(0.5)), None);
    }

    #[test]
    fn json_geojson_and_csv_round_trip() {
        let map = sample_map();
        let j = map.to_json();
        let back = PredictionLayer::from_json(&j, None).unwrap();
        assert_eq!(back.id, map.id);
        let gj = map.to_geojson();
        assert_eq!(gj["type"], "FeatureCollection");
        assert_eq!(gj["features"].as_array().unwrap().len(), 3);
        assert_eq!(
            gj["features"][1]["properties"]["scores"]["Tumour"],
            json!(0.85_f32)
        );
        let csv = map.to_csv();
        assert!(csv.starts_with("x,y,w,h,Tumour,Stroma\n"), "{csv}");
        assert!(csv.contains("256,0,256,256,0.85,0.15\n"), "{csv}");

        let pts = sample_points();
        let pts_back = PredictionLayer::from_json(&pts.to_json(), None).unwrap();
        assert_eq!(pts_back, pts);
        let pts_csv = pts.to_csv();
        assert!(pts_csv.starts_with("x,y,score,class,radius\n"), "{pts_csv}");
        assert!(pts_csv.contains("100,200,0.92,Mitosis,12\n"), "{pts_csv}");
    }

    #[test]
    fn diff_compares_matching_tiles() {
        let PredictionData::Map(a) = sample_map().data else {
            unreachable!()
        };
        let b = PredictionMap {
            channels: vec!["Tumour".into()],
            class_colors: Vec::new(),
            tiles: vec![
                PredictionTile {
                    x: 0.0,
                    y: 0.0,
                    w: 256.0,
                    h: 256.0,
                },
                PredictionTile {
                    x: 256.0,
                    y: 0.0,
                    w: 256.0,
                    h: 256.0,
                },
            ],
            values: vec![0.4, 0.35],
        };
        let d = a.diff(&b, 0, 0, "A - B".into()).unwrap();
        assert_eq!(d.tiles.len(), 2);
        assert!((d.value(0, 0).unwrap() - (-0.3)).abs() < 1e-5);
        assert!((d.value(1, 0).unwrap() - 0.5).abs() < 1e-5);
    }

    #[test]
    fn layer_id_validation_and_slugify() {
        assert!(validate_layer_id("tumour-score_v1.2").is_ok());
        assert!(validate_layer_id("").is_err());
        assert!(validate_layer_id("../etc").is_err());
        assert!(validate_layer_id("a/b").is_err());
        assert_eq!(slugify_layer_id("Tumour score v2"), "tumour-score-v2");
        // Names that differ never share an id. The same codes are checked in
        // training/test_patina_project.py.
        assert_eq!(slugify_layer_id("PD-L1 +"), "pd-l1-a7d418be");
        assert_eq!(slugify_layer_id("PD-L1 -"), "pd-l1");
        assert_eq!(slugify_layer_id("腫瘍"), "layer-bdb3b73f");
        let long = |end: &str| slugify_layer_id(&format!("{}{end}", "score ".repeat(20)));
        assert_ne!(long("a"), long("b"));
        assert!(validate_layer_id(&long("a")).is_ok());
    }
}
