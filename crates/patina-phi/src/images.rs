//! Reading the images a slide carries besides the tissue: barcodes and text
//! on the label and macro, and (optionally) writing on the slide itself,
//! found on an overview of the whole slide.
//!
//! Text is read by an [`TextReader`]; [`Ocrs`] is the built-in one (ocrs,
//! pure Rust on rten, Latin script). Barcodes (DataMatrix, QR, Code 128,
//! PDF417 and the other 1D codes) are read with rxing. Neither sends
//! anything anywhere.

use std::path::Path;

use patina_core::{Tile, TileData, TileKey, TileSource};

/// A piece of text or a barcode found in an image, with its box in that
/// image's pixels: `[left, top, right, bottom]`. Writing the reader found
/// but could not read (handwriting, a smudge) has empty `text`.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub text: String,
    pub bbox: [f32; 4],
}

/// Something that reads text in an image.
pub trait TextReader: Send + Sync {
    /// Engine name and version, for the report.
    fn engine(&self) -> String;
    /// Text lines in an upright RGB image (`width * height * 3` bytes),
    /// including lines it found but could not read (empty `text`).
    fn read(&self, rgb: &[u8], width: u32, height: u32) -> Result<Vec<Found>, String>;
}

/// Whether a box holds marks that stand out from their surroundings: some
/// pixels well darker than the box's typical brightness. Text detectors
/// report lines on blank cards and smooth gradients; this drops those.
pub fn has_ink(img: &Rgb, bbox: [f32; 4]) -> bool {
    let x0 = bbox[0].max(0.0) as u32;
    let y0 = bbox[1].max(0.0) as u32;
    let x1 = (bbox[2].max(0.0) as u32).min(img.width);
    let y1 = (bbox[3].max(0.0) as u32).min(img.height);
    if x1 <= x0 || y1 <= y0 {
        return false;
    }
    let mut luma: Vec<u8> = Vec::with_capacity(((x1 - x0) * (y1 - y0)) as usize);
    for y in y0..y1 {
        for x in x0..x1 {
            let i = ((y * img.width + x) * 3) as usize;
            let p = &img.pixels[i..i + 3];
            luma.push(
                ((u32::from(p[0]) * 299 + u32::from(p[1]) * 587 + u32::from(p[2]) * 114) / 1000)
                    as u8,
            );
        }
    }
    let mut sorted = luma.clone();
    sorted.sort_unstable();
    let typical = sorted[sorted.len() * 3 / 4];
    let dark = luma
        .iter()
        .filter(|&&v| v.saturating_add(60) < typical)
        .count();
    dark * 200 >= luma.len()
}

/// Read an image in all four orientations (labels are often written
/// across the slide, so the text runs up or down the image), with every box
/// mapped back to the image as given. Lines found in more than one
/// orientation are kept once, the one with the most letters winning.
pub fn read_any_orientation(reader: &dyn TextReader, img: &Rgb) -> Result<Vec<Found>, String> {
    let (w, h) = (img.width as f32, img.height as f32);
    let mut all: Vec<Found> = Vec::new();
    for turn in 0..4 {
        let r = rotate(img, turn);
        for mut f in reader.read(&r.pixels, r.width, r.height)? {
            let [l, t, rr, b] = f.bbox;
            f.bbox = match turn {
                // Turned clockwise: new (x, y) came from (y, h - 1 - x).
                1 => [t, h - rr, b, h - l],
                2 => [w - rr, h - b, w - l, h - t],
                // Turned anticlockwise: new (x, y) came from (w - 1 - y, x).
                3 => [w - b, l, w - t, rr],
                _ => [l, t, rr, b],
            };
            all.push(f);
        }
    }
    all.retain(|f| has_ink(img, f.bbox));
    let letters = |f: &Found| f.text.chars().filter(|c| c.is_alphanumeric()).count();
    all.sort_by_key(|f| std::cmp::Reverse(letters(f)));
    let mut out: Vec<Found> = Vec::new();
    for f in all {
        if out.iter().any(|o| mostly_inside(&f.bbox, &o.bbox)) {
            continue;
        }
        out.push(f);
    }
    Ok(out)
}

/// Whether most of `a` lies inside `b`.
fn mostly_inside(a: &[f32; 4], b: &[f32; 4]) -> bool {
    let iw = (a[2].min(b[2]) - a[0].max(b[0])).max(0.0);
    let ih = (a[3].min(b[3]) - a[1].max(b[1])).max(0.0);
    let area = ((a[2] - a[0]) * (a[3] - a[1])).max(1.0);
    iw * ih / area > 0.5
}

/// An image turned clockwise by `turns` quarter turns.
pub fn rotate(img: &Rgb, turns: u32) -> Rgb {
    let (w, h) = (img.width as usize, img.height as usize);
    if turns.is_multiple_of(4) {
        return Rgb {
            width: img.width,
            height: img.height,
            pixels: img.pixels.clone(),
        };
    }
    let (nw, nh) = if turns % 2 == 1 { (h, w) } else { (w, h) };
    let mut out = vec![0u8; nw * nh * 3];
    for y in 0..h {
        for x in 0..w {
            let (nx, ny) = match turns % 4 {
                1 => (h - 1 - y, x),
                2 => (w - 1 - x, h - 1 - y),
                _ => (y, w - 1 - x),
            };
            let from = (y * w + x) * 3;
            let to = (ny * nw + nx) * 3;
            out[to..to + 3].copy_from_slice(&img.pixels[from..from + 3]);
        }
    }
    Rgb {
        width: nw as u32,
        height: nh as u32,
        pixels: out,
    }
}

/// The ocrs engine with its two models.
pub struct Ocrs {
    engine: ocrs::OcrEngine,
}

impl Ocrs {
    /// Load the models from a folder (see [`crate::models`]).
    pub fn load(dir: &Path) -> Result<Self, String> {
        let [det, rec] = crate::models::OCRS_FILES;
        let load = |name: &str| {
            let p = dir.join(name);
            rten::Model::load_file(&p).map_err(|e| format!("{}: {e}", p.display()))
        };
        let engine = ocrs::OcrEngine::new(ocrs::OcrEngineParams {
            detection_model: Some(load(det.name)?),
            recognition_model: Some(load(rec.name)?),
            ..Default::default()
        })
        .map_err(|e| format!("OCR: {e}"))?;
        Ok(Self { engine })
    }
}

impl TextReader for Ocrs {
    fn engine(&self) -> String {
        format!("ocrs 0.14 ({})", crate::models::OCRS_MODELS)
    }

    fn read(&self, rgb: &[u8], width: u32, height: u32) -> Result<Vec<Found>, String> {
        let src = ocrs::ImageSource::from_bytes(rgb, (width, height)).map_err(|e| e.to_string())?;
        let input = self.engine.prepare_input(src).map_err(|e| e.to_string())?;
        let words = self
            .engine
            .detect_words(&input)
            .map_err(|e| e.to_string())?;
        let lines = self.engine.find_text_lines(&input, &words);
        let texts = self
            .engine
            .recognize_text(&input, &lines)
            .map_err(|e| e.to_string())?;
        Ok(texts
            .into_iter()
            .zip(&lines)
            .map(|(l, words)| {
                // A line the recogniser could not read (or read as one stray
                // character) is still writing; its box comes from the words.
                let text = l.map(|l| l.to_string()).unwrap_or_default();
                let text = if text.chars().filter(|c| c.is_alphanumeric()).count() < 2 {
                    String::new()
                } else {
                    text.trim().to_owned()
                };
                let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
                for w in words {
                    for c in w.corners() {
                        x0 = x0.min(c.x);
                        y0 = y0.min(c.y);
                        x1 = x1.max(c.x);
                        y1 = y1.max(c.y);
                    }
                }
                Found {
                    text,
                    bbox: [x0, y0, x1, y1],
                }
            })
            .filter(|f| f.bbox[2] > f.bbox[0] && f.bbox[3] > f.bbox[1])
            .collect())
    }
}

/// Every barcode rxing can read in an RGB image.
pub fn barcodes(rgb: &[u8], width: u32, height: u32) -> Vec<Found> {
    let luma: Vec<u8> = rgb
        .as_chunks::<3>()
        .0
        .iter()
        .map(|p| {
            ((u32::from(p[0]) * 299 + u32::from(p[1]) * 587 + u32::from(p[2]) * 114) / 1000) as u8
        })
        .collect();
    let Ok(found) = rxing::helpers::detect_multiple_in_luma(luma, width, height) else {
        return Vec::new();
    };
    let mut out: Vec<Found> = Vec::new();
    for f in found.into_iter().map(|r| {
        let pts = r.getPoints();
        let (mut l, mut t, mut rr, mut b) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for p in pts {
            l = l.min(p.x);
            t = t.min(p.y);
            rr = rr.max(p.x);
            b = b.max(p.y);
        }
        if pts.is_empty() {
            (l, t, rr, b) = (0.0, 0.0, width as f32, height as f32);
        }
        Found {
            text: r.getText().to_owned(),
            bbox: [l, t, rr, b],
        }
    }) {
        // The multi-reader can find one code more than once.
        if !out
            .iter()
            .any(|o| o.text == f.text && overlap(&o.bbox, &f.bbox))
        {
            out.push(f);
        }
    }
    out
}

fn overlap(a: &[f32; 4], b: &[f32; 4]) -> bool {
    a[0] <= b[2] && b[0] <= a[2] && a[1] <= b[3] && b[1] <= a[3]
}

/// An image as tightly packed 8-bit RGB.
#[derive(Clone)]
pub struct Rgb {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// A tile as RGB, decoding JPEG or PNG when the source hands those back.
/// Multichannel tiles are not images to read.
pub fn tile_rgb(tile: &Tile) -> Option<Rgb> {
    let rgba = match &tile.data {
        TileData::Rgba8(p) => p.clone(),
        TileData::Encoded { bytes, .. } => {
            image::load_from_memory(bytes).ok()?.into_rgba8().into_raw()
        }
        TileData::Channels { .. } => return None,
    };
    let (w, h) = (tile.width, tile.height);
    if rgba.len() < (w * h * 4) as usize {
        return None;
    }
    Some(Rgb {
        width: w,
        height: h,
        pixels: rgba
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[1], p[2]])
            .collect(),
    })
}

/// Largest side of the overview the writing pass reads.
pub const OVERVIEW_MAX: u32 = 2048;

/// The whole slide at the coarsest level no larger than about
/// [`OVERVIEW_MAX`] on its longer side, stitched from tiles, and the
/// downsample from level 0. `None` for multichannel slides.
pub fn overview(src: &dyn TileSource) -> Option<(Rgb, f64, Unread)> {
    let info = src.info();
    if !matches!(info.channels, patina_core::Channels::Rgb) {
        return None;
    }
    let level = overview_level(info);
    let (img, unread) = stitch(src, level, 8192)?;
    let down = info.width() as f64 / f64::from(img.width.max(1));
    Some((img, down, unread))
}

/// The finest level no larger than [`OVERVIEW_MAX`] on its longer side;
/// else the coarsest.
fn overview_level(info: &patina_core::SlideInfo) -> usize {
    let levels = &info.levels;
    (0..levels.len())
        .find(|&l| levels[l].width.max(levels[l].height) <= u64::from(OVERVIEW_MAX))
        .unwrap_or(levels.len().saturating_sub(1))
}

/// Several intensity images of the same area: a multichannel overview.
#[derive(Debug, Clone, PartialEq)]
pub struct Planes {
    pub width: u32,
    pub height: u32,
    /// One image per channel, `width * height` samples each, row by row.
    /// Pixels that could not be read are NaN.
    pub planes: Vec<Vec<f32>>,
}

impl Planes {
    /// Every plane averaged over `k` by `k` blocks. A block with an
    /// unread pixel is unread.
    pub fn shrink(&self, k: u32) -> Self {
        let k = k.max(1);
        let (w, h) = (self.width / k, self.height / k);
        let (kk, ww, sw) = (k as usize, w as usize, self.width as usize);
        let planes = self.planes.iter().map(|p| {
            let mut out = vec![0f32; ww * h as usize];
            for (y, row) in p.chunks_exact(sw).take(h as usize * kk).enumerate() {
                let line = &mut out[y / kk * ww..][..ww];
                for (o, block) in line.iter_mut().zip(row.chunks_exact(kk)) {
                    *o += block.iter().sum::<f32>();
                }
            }
            let n = (kk * kk) as f32;
            out.iter_mut().for_each(|v| *v /= n);
            out
        });
        Self {
            width: w,
            height: h,
            planes: planes.collect(),
        }
    }
}

/// Largest side of a level [`channel_overview`] reads: a slide without
/// smaller levels would take too long.
const CHANNEL_LEVEL_MAX: u64 = 16_384;

/// The whole of a multichannel slide, every channel, averaged down to about
/// [`OVERVIEW_MAX`] when its coarsest level is larger, and the downsample
/// from level 0. `None` for RGB slides, for slides whose coarsest level is
/// far too large, and when nothing could be read.
pub fn channel_overview(src: &dyn TileSource) -> Option<(Planes, f64)> {
    let info = src.info();
    let patina_core::Channels::Multi { channels, .. } = &info.channels else {
        return None;
    };
    let level = overview_level(info);
    let lv = info.levels.get(level)?;
    let side = lv.width.max(lv.height);
    if channels.is_empty() || side > CHANNEL_LEVEL_MAX {
        return None;
    }
    // Averaged tile by tile, so memory stays small however large the level.
    let k = side.div_ceil(u64::from(OVERVIEW_MAX)).max(1) as usize;
    let (w, h) = (lv.width as usize / k, lv.height as usize / k);
    if w == 0 || h == 0 {
        return None;
    }
    let (cols, rows) = info.tile_grid(level as u32)?;
    let mut planes = vec![vec![0f32; w * h]; channels.len()];
    let mut counts = vec![vec![0u16; w * h]; channels.len()];
    for row in 0..rows {
        for col in 0..cols {
            let key = TileKey::new(level as u32, col, row);
            let (x0, y0, _, _) = info.tile_bounds(key)?;
            let Ok(t) = pollster::block_on(src.tile(key)) else {
                continue;
            };
            let TileData::Channels {
                pixel_type,
                channels: have,
                planes: tile,
            } = &t.data
            else {
                continue;
            };
            let (x0, y0, tw) = (x0 as usize, y0 as usize, t.width as usize);
            for (c, samples) in have.iter().zip(tile) {
                let c = *c as usize;
                let (Some(out), Some(count)) = (planes.get_mut(c), counts.get_mut(c)) else {
                    continue;
                };
                for ty in 0..(t.height as usize).min((h * k).saturating_sub(y0)) {
                    for tx in 0..tw.min((w * k).saturating_sub(x0)) {
                        let i = (y0 + ty) / k * w + (x0 + tx) / k;
                        out[i] += pixel_type.sample(samples, ty * tw + tx);
                        count[i] += 1;
                    }
                }
            }
        }
    }
    let whole = (k * k) as u16;
    let mut read = false;
    for (v, n) in planes
        .iter_mut()
        .flatten()
        .zip(counts.into_iter().flatten())
    {
        if n == whole {
            *v /= f32::from(whole);
            read = true;
        } else {
            *v = f32::NAN;
        }
    }
    let down = info.width() as f64 / w as f64;
    read.then_some((
        Planes {
            width: w as u32,
            height: h as u32,
            planes,
        },
        down,
    ))
}

/// Tiles that could not be read: white in the image, which must not pass
/// for empty glass.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Unread {
    pub tiles: usize,
    pub of: usize,
    /// Why the first of them could not be read.
    pub why: String,
}

impl Unread {
    /// An error naming the first reason when any tile is missing.
    pub fn none(&self) -> Result<(), String> {
        if self.tiles == 0 {
            return Ok(());
        }
        Err(format!(
            "{} of {} parts of the slide's image can't be read: {}",
            self.tiles, self.of, self.why
        ))
    }
}

/// One tile as RGB, or why there is none.
fn read_rgb(src: &dyn TileSource, key: TileKey) -> Result<Rgb, String> {
    let t = pollster::block_on(src.tile(key)).map_err(|e| e.to_string())?;
    tile_rgb(&t).ok_or_else(|| "a tile that is not RGB".into())
}

/// One level of an RGB slide, stitched from its tiles, at most `max` on
/// each side, and the tiles missing from it.
fn stitch(src: &dyn TileSource, level: usize, max: u64) -> Option<(Rgb, Unread)> {
    let info = src.info();
    let lv = info.levels.get(level)?;
    let (w, h) = (lv.width.min(max) as u32, lv.height.min(max) as u32);
    let (cols, rows) = info.tile_grid(level as u32)?;
    let mut out = vec![255u8; (w as usize) * (h as usize) * 3];
    let mut unread = Unread::default();
    for row in 0..rows {
        for col in 0..cols {
            let key = TileKey::new(level as u32, col, row);
            let (x0, y0, _, _) = info.tile_bounds(key)?;
            if x0 >= u64::from(w) || y0 >= u64::from(h) {
                continue;
            }
            unread.of += 1;
            let t = match read_rgb(src, key) {
                Ok(t) => t,
                Err(why) => {
                    unread.tiles += 1;
                    if unread.tiles == 1 {
                        unread.why = why;
                    }
                    continue;
                }
            };
            for ty in 0..t.height {
                let y = y0 + u64::from(ty);
                if y >= u64::from(h) {
                    break;
                }
                let n = (t.width as u64).min(u64::from(w).saturating_sub(x0)) as usize;
                let from = (ty * t.width * 3) as usize;
                let to = ((y * u64::from(w) + x0) * 3) as usize;
                out[to..to + n * 3].copy_from_slice(&t.pixels[from..from + n * 3]);
            }
        }
    }
    let img = Rgb {
        width: w,
        height: h,
        pixels: out,
    };
    Some((img, unread))
}

/// A part of one level of an RGB slide: `w` x `h` pixels from `(x, y)`,
/// which may lie past the slide's edge, where it is white. An error when a
/// tile can't be read.
pub fn region(
    src: &dyn TileSource,
    level: usize,
    x: i64,
    y: i64,
    w: u32,
    h: u32,
) -> Result<Rgb, String> {
    let info = src.info();
    let (wi, hi) = (i64::from(w), i64::from(h));
    let mut out = vec![255u8; w as usize * h as usize * 3];
    let blank = |pixels| Rgb {
        width: w,
        height: h,
        pixels,
    };
    let Some((cols, rows)) = info.tile_grid(level as u32) else {
        return Ok(blank(out));
    };
    let side = i64::from(info.tile_size.max(1));
    let range = |from: i64, len: i64, n: u64| {
        let first = from.div_euclid(side).max(0) as u64;
        let last = (from + len - 1).div_euclid(side);
        first..if last < 0 {
            0
        } else {
            (last as u64 + 1).min(n)
        }
    };
    for row in range(y, hi, rows) {
        for col in range(x, wi, cols) {
            let key = TileKey::new(level as u32, col, row);
            let Some((tx, ty, _, _)) = info.tile_bounds(key) else {
                continue;
            };
            let t = read_rgb(src, key)?;
            let (dx, dy) = (tx as i64 - x, ty as i64 - y);
            let (x0, x1) = (dx.max(0), (dx + i64::from(t.width)).min(wi));
            if x1 <= x0 {
                continue;
            }
            for oy in dy.max(0)..(dy + i64::from(t.height)).min(hi) {
                let from = (((oy - dy) * i64::from(t.width) + x0 - dx) * 3) as usize;
                let to = ((oy * wi + x0) * 3) as usize;
                let n = ((x1 - x0) * 3) as usize;
                out[to..to + n].copy_from_slice(&t.pixels[from..from + n]);
            }
        }
    }
    Ok(blank(out))
}

/// Largest side [`at_resolution`] reads.
pub const RESOLUTION_MAX: u32 = 12_000;

/// The whole slide at about `um_per_px`: the finest pyramid level that is
/// not finer than it is stitched, then averaged down by a whole number.
/// Returns the image and its downsample from level 0 (its pixels are
/// `mpp x down` µm).
pub fn at_resolution(src: &dyn TileSource, um_per_px: f64) -> Result<(Rgb, f64), String> {
    let info = src.info();
    if !matches!(info.channels, patina_core::Channels::Rgb) {
        return Err("pixel classifiers read brightfield (RGB) slides".into());
    }
    let mpp = info
        .microns_per_pixel
        .filter(|m| *m > 0.0)
        .ok_or("the slide has no pixel size, so it can't be read at a resolution in µm")?;
    let want = (um_per_px / mpp).max(1.0);
    let full = info.width() as f64;
    let downs: Vec<f64> = info
        .levels
        .iter()
        .map(|l| full / l.width.max(1) as f64)
        .collect();
    let level = (0..downs.len())
        .filter(|&l| downs[l] <= want * 1.01)
        .max_by(|&a, &b| downs[a].total_cmp(&downs[b]))
        .unwrap_or(0);
    let k = ((want / downs[level]).round() as u32).max(1);
    let lv = &info.levels[level];
    let (ow, oh) = (
        lv.width.div_ceil(u64::from(k)),
        lv.height.div_ceil(u64::from(k)),
    );
    if ow.max(oh) > u64::from(RESOLUTION_MAX) {
        return Err(format!(
            "at {um_per_px} µm the slide is {ow} x {oh} pixels; use a coarser resolution (at most {RESOLUTION_MAX} on a side)"
        ));
    }
    let (img, unread) = stitch(src, level, u64::MAX).ok_or("could not read the slide")?;
    unread.none()?;
    Ok((shrink(&img, k), downs[level] * f64::from(k)))
}

/// Average `img` down by `k` in each direction.
pub fn shrink(img: &Rgb, k: u32) -> Rgb {
    if k <= 1 {
        return img.clone();
    }
    let (w, h, k) = (img.width as usize, img.height as usize, k as usize);
    let (ow, oh) = (w.div_ceil(k), h.div_ceil(k));
    let mut sum = vec![[0u32; 4]; ow * oh];
    for y in 0..h {
        for x in 0..w {
            let p = &img.pixels[(y * w + x) * 3..(y * w + x) * 3 + 3];
            let c = &mut sum[(y / k) * ow + x / k];
            c[0] += u32::from(p[0]);
            c[1] += u32::from(p[1]);
            c[2] += u32::from(p[2]);
            c[3] += 1;
        }
    }
    Rgb {
        width: ow as u32,
        height: oh as u32,
        pixels: sum
            .iter()
            .flat_map(|c| {
                let n = c[3].max(1);
                [(c[0] / n) as u8, (c[1] / n) as u8, (c[2] / n) as u8]
            })
            .collect(),
    }
}

/// A part of an image, with `pad` pixels around it.
pub fn crop(img: &Rgb, bbox: [f32; 4], pad: f32) -> Rgb {
    let x0 = (bbox[0] - pad).max(0.0) as u32;
    let y0 = (bbox[1] - pad).max(0.0) as u32;
    let x1 = ((bbox[2] + pad) as u32).min(img.width);
    let y1 = ((bbox[3] + pad) as u32).min(img.height);
    let (w, h) = (x1.saturating_sub(x0), y1.saturating_sub(y0));
    let mut pixels = Vec::with_capacity((w * h * 3) as usize);
    for y in y0..y1 {
        let from = ((y * img.width + x0) * 3) as usize;
        pixels.extend_from_slice(&img.pixels[from..from + (w * 3) as usize]);
    }
    Rgb {
        width: w,
        height: h,
        pixels,
    }
}
