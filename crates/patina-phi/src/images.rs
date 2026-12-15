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
pub fn overview(src: &dyn TileSource) -> Option<(Rgb, f64)> {
    let info = src.info();
    if !matches!(info.channels, patina_core::Channels::Rgb) {
        return None;
    }
    let levels = &info.levels;
    // The finest level that fits; else the coarsest.
    let level = (0..levels.len())
        .find(|&l| levels[l].width.max(levels[l].height) <= u64::from(OVERVIEW_MAX))
        .unwrap_or(levels.len().saturating_sub(1));
    let lv = levels.get(level)?;
    let (w, h) = (lv.width.min(8192) as u32, lv.height.min(8192) as u32);
    let (cols, rows) = info.tile_grid(level as u32)?;
    let mut out = vec![255u8; (w * h * 3) as usize];
    for row in 0..rows {
        for col in 0..cols {
            let key = TileKey::new(level as u32, col, row);
            let (x0, y0, _, _) = info.tile_bounds(key)?;
            let Some(t) = pollster::block_on(src.tile(key))
                .ok()
                .as_ref()
                .and_then(tile_rgb)
            else {
                continue;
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
    let down = info.width() as f64 / f64::from(w.max(1));
    Some((
        Rgb {
            width: w,
            height: h,
            pixels: out,
        },
        down,
    ))
}

/// Whether a pixel looks like marker ink rather than stained tissue or
/// glass: saturated blue or green (H&E is pink to purple; DAB is brown), or
/// near-black and unsaturated (a black marker; tissue folds stay purple).
fn is_ink(p: &[u8]) -> bool {
    let (r, g, b) = (f32::from(p[0]), f32::from(p[1]), f32::from(p[2]));
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let v = max / 255.0;
    let s = if max > 0.0 { (max - min) / max } else { 0.0 };
    if v < 0.22 && s < 0.45 {
        return true;
    }
    if s < 0.35 || v < 0.15 {
        return false;
    }
    let d = max - min;
    let h = if max == r {
        60.0 * ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    (85.0..=255.0).contains(&h)
}

/// Boxes around marker ink on an overview, in its pixels: the solid ink
/// mask on a grid of 4-pixel cells, closed by one cell, split into connected
/// parts. Specks (parts with few ink cells of their own), and parts
/// covering most of the slide, are left out.
///
/// Only solid ink counts: a pixel whose eight neighbours are ink too. A
/// marker lays down strokes many pixels wide even on an overview, while
/// stained tissue that happens to be blue or green (hematoxylin-rich edges,
/// green margin dye, a light-green counterstain) comes out as a speckle of
/// single ink-coloured pixels with tissue between them.
pub fn ink_regions(img: &Rgb) -> Vec<[f32; 4]> {
    const CELL: usize = 4;
    let (w, h) = (img.width as usize, img.height as usize);
    let (gw, gh) = (w.div_ceil(CELL), h.div_ceil(CELL));
    if gw == 0 || gh == 0 {
        return Vec::new();
    }
    let ink: Vec<bool> = img
        .pixels
        .as_chunks::<3>()
        .0
        .iter()
        .map(|p| is_ink(p))
        .collect();
    let solid = |x: usize, y: usize| {
        x > 0
            && y > 0
            && x + 1 < w
            && y + 1 < h
            && (y - 1..=y + 1).all(|yy| (x - 1..=x + 1).all(|xx| ink[yy * w + xx]))
    };
    // A cell is ink when a quarter of its pixels are solid ink.
    let mut grid = vec![false; gw * gh];
    for gy in 0..gh {
        for gx in 0..gw {
            let mut n = 0;
            let mut total = 0;
            for y in gy * CELL..((gy + 1) * CELL).min(h) {
                for x in gx * CELL..((gx + 1) * CELL).min(w) {
                    total += 1;
                    if solid(x, y) {
                        n += 1;
                    }
                }
            }
            grid[gy * gw + gx] = n * 4 >= total;
        }
    }
    // Close small gaps between strokes.
    let mut closed = grid.clone();
    for gy in 0..gh {
        for gx in 0..gw {
            if grid[gy * gw + gx] {
                for (dx, dy) in [
                    (-1i64, 0i64),
                    (1, 0),
                    (0, -1),
                    (0, 1),
                    (1, 1),
                    (-1, -1),
                    (1, -1),
                    (-1, 1),
                ] {
                    let (x, y) = (gx as i64 + dx, gy as i64 + dy);
                    if x >= 0 && y >= 0 && (x as usize) < gw && (y as usize) < gh {
                        closed[y as usize * gw + x as usize] = true;
                    }
                }
            }
        }
    }
    let mut seen = vec![false; gw * gh];
    let mut out = Vec::new();
    let min_cells = ((gw * gh) / 5000).max(6);
    for start in 0..gw * gh {
        if !closed[start] || seen[start] {
            continue;
        }
        let mut stack = vec![start];
        seen[start] = true;
        // `n` counts the part's ink cells before closing: a scatter of
        // specks that closing joined up is still specks.
        let (mut x0, mut y0, mut x1, mut y1, mut n) = (usize::MAX, usize::MAX, 0, 0, 0usize);
        while let Some(i) = stack.pop() {
            let (x, y) = (i % gw, i / gw);
            n += usize::from(grid[i]);
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x);
            y1 = y1.max(y);
            for (dx, dy) in [(-1i64, 0i64), (1, 0), (0, -1), (0, 1)] {
                let (nx, ny) = (x as i64 + dx, y as i64 + dy);
                if nx >= 0 && ny >= 0 && (nx as usize) < gw && (ny as usize) < gh {
                    let j = ny as usize * gw + nx as usize;
                    if closed[j] && !seen[j] {
                        seen[j] = true;
                        stack.push(j);
                    }
                }
            }
        }
        let area = (x1 - x0 + 1) * (y1 - y0 + 1);
        if n < min_cells || area * 3 > gw * gh {
            continue;
        }
        out.push([
            (x0 * CELL) as f32,
            (y0 * CELL) as f32,
            (((x1 + 1) * CELL).min(w)) as f32,
            (((y1 + 1) * CELL).min(h)) as f32,
        ]);
        if out.len() >= 64 {
            break;
        }
    }
    out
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A tiny deterministic random number generator for the test images.
    struct Lcg(u64);
    impl Lcg {
        fn next(&mut self) -> u32 {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (self.0 >> 33) as u32
        }
        /// A number in `0..n`.
        fn below(&mut self, n: u32) -> u32 {
            self.next() % n
        }
    }

    /// Bare glass with a little scanner noise.
    fn glass(w: u32, h: u32, rng: &mut Lcg) -> Rgb {
        let mut pixels = Vec::with_capacity((w * h * 3) as usize);
        for _ in 0..w * h {
            let n = rng.below(9) as u8;
            pixels.extend_from_slice(&[232 + n, 230 + n, 238 + n]);
        }
        Rgb {
            width: w,
            height: h,
            pixels,
        }
    }

    fn set(img: &mut Rgb, x: i64, y: i64, c: [u8; 3]) {
        if x < 0 || y < 0 || x >= i64::from(img.width) || y >= i64::from(img.height) {
            return;
        }
        let i = ((y as u32 * img.width + x as u32) * 3) as usize;
        img.pixels[i..i + 3].copy_from_slice(&c);
    }

    /// Half way between a pixel and `c`: a stroke's soft edge.
    fn blend(img: &mut Rgb, x: i64, y: i64, c: [u8; 3]) {
        if x < 0 || y < 0 || x >= i64::from(img.width) || y >= i64::from(img.height) {
            return;
        }
        let i = ((y as u32 * img.width + x as u32) * 3) as usize;
        for k in 0..3 {
            img.pixels[i + k] = ((u16::from(img.pixels[i + k]) + u16::from(c[k])) / 2) as u8;
        }
    }

    /// A marker stroke through `points`, `width` pixels wide, with a soft
    /// one-pixel edge and some noise in the ink.
    fn stroke(img: &mut Rgb, points: &[(f32, f32)], width: f32, c: [u8; 3], rng: &mut Lcg) {
        let r = width / 2.0;
        for seg in points.windows(2) {
            let ((x0, y0), (x1, y1)) = (seg[0], seg[1]);
            let steps = ((x1 - x0).hypot(y1 - y0) * 2.0).ceil().max(1.0) as usize;
            for s in 0..=steps {
                let t = s as f32 / steps as f32;
                let (cx, cy) = (x0 + (x1 - x0) * t, y0 + (y1 - y0) * t);
                let reach = (r + 1.0).ceil() as i64;
                for dy in -reach..=reach {
                    for dx in -reach..=reach {
                        let (x, y) = (cx.round() as i64 + dx, cy.round() as i64 + dy);
                        let d = (x as f32 - cx).hypot(y as f32 - cy);
                        if d <= r {
                            let n = rng.below(21) as i16 - 10;
                            let px = c.map(|v| (i16::from(v) + n).clamp(0, 255) as u8);
                            set(img, x, y, px);
                        } else if d <= r + 1.0 {
                            blend(img, x, y, c);
                        }
                    }
                }
            }
        }
    }

    /// A ring of points: a pen circle around something.
    fn ring(cx: f32, cy: f32, radius: f32) -> Vec<(f32, f32)> {
        (0..=64)
            .map(|i| {
                let a = i as f32 / 64.0 * std::f32::consts::TAU;
                (cx + radius * a.cos(), cy + radius * a.sin())
            })
            .collect()
    }

    /// Lightly stained tissue over a box: pale blue with blue-ish texture,
    /// and `speckle` of its pixels (per thousand) in a stronger colour
    /// `strong`, in clumps of up to two by two pixels.
    fn tissue(img: &mut Rgb, bbox: [i64; 4], speckle: u32, strong: [u8; 3], rng: &mut Lcg) {
        for y in bbox[1]..bbox[3] {
            for x in bbox[0]..bbox[2] {
                let n = rng.below(30) as u8;
                set(img, x, y, [190 + n / 2, 200 + n / 2, 222 + n / 3]);
            }
        }
        for y in bbox[1]..bbox[3] {
            for x in bbox[0]..bbox[2] {
                if rng.below(1000) < speckle {
                    let (cw, ch) = (1 + rng.below(2) as i64, 1 + rng.below(2) as i64);
                    for yy in y..y + ch {
                        for xx in x..x + cw {
                            set(img, xx, yy, strong);
                        }
                    }
                }
            }
        }
    }

    /// Whether `inner` lies inside `outer`, give or take `slack` pixels.
    fn covers(outer: [f32; 4], inner: [f32; 4], slack: f32) -> bool {
        outer[0] <= inner[0] + slack
            && outer[1] <= inner[1] + slack
            && outer[2] >= inner[2] - slack
            && outer[3] >= inner[3] - slack
    }

    #[test]
    fn marker_strokes_on_glass_are_ink() {
        let mut rng = Lcg(1);
        let mut img = glass(640, 400, &mut rng);
        // A blue circle, a green tick and black writing-like zigzag.
        stroke(
            &mut img,
            &ring(120.0, 120.0, 70.0),
            7.0,
            [40, 70, 170],
            &mut rng,
        );
        stroke(
            &mut img,
            &[(330.0, 80.0), (370.0, 160.0), (460.0, 40.0)],
            6.0,
            [30, 130, 70],
            &mut rng,
        );
        stroke(
            &mut img,
            &[
                (80.0, 320.0),
                (110.0, 270.0),
                (140.0, 330.0),
                (170.0, 270.0),
                (200.0, 330.0),
            ],
            5.0,
            [25, 25, 30],
            &mut rng,
        );
        let boxes = ink_regions(&img);
        assert_eq!(boxes.len(), 3, "{boxes:?}");
        for want in [
            [50.0, 50.0, 190.0, 190.0],
            [330.0, 40.0, 460.0, 160.0],
            [80.0, 270.0, 200.0, 330.0],
        ] {
            assert!(
                boxes.iter().any(|b| covers(*b, want, 8.0)),
                "nothing covers {want:?}: {boxes:?}"
            );
        }
    }

    #[test]
    fn thin_marker_line_is_ink() {
        let mut rng = Lcg(2);
        let mut img = glass(300, 200, &mut rng);
        stroke(
            &mut img,
            &[(30.0, 100.0), (270.0, 110.0)],
            4.0,
            [20, 60, 190],
            &mut rng,
        );
        let boxes = ink_regions(&img);
        assert_eq!(boxes.len(), 1, "{boxes:?}");
        assert!(covers(boxes[0], [30.0, 100.0, 270.0, 110.0], 8.0));
    }

    #[test]
    fn green_margin_dye_on_tissue_is_not_ink() {
        // Tissue with green marking dye speckled along its edge (OS-2.ndpi
        // had 12 of these flagged): close together, but never solid.
        let mut rng = Lcg(3);
        let mut img = glass(640, 400, &mut rng);
        tissue(&mut img, [60, 60, 580, 340], 0, [0, 0, 0], &mut rng);
        for band in [[60, 50, 580, 72], [50, 60, 72, 340], [560, 60, 590, 340]] {
            tissue(&mut img, band, 40, [40, 140, 80], &mut rng);
        }
        assert_eq!(ink_regions(&img), Vec::<[f32; 4]>::new());
    }

    #[test]
    fn dark_blue_stained_tissue_is_not_ink() {
        // Hematoxylin-rich tissue at a section's edge: blue nuclei close
        // together in a pale blue background.
        let mut rng = Lcg(4);
        let mut img = glass(400, 300, &mut rng);
        tissue(&mut img, [40, 40, 360, 260], 40, [70, 95, 160], &mut rng);
        assert_eq!(ink_regions(&img), Vec::<[f32; 4]>::new());
    }

    #[test]
    fn marker_circle_over_stained_tissue_is_ink() {
        let mut rng = Lcg(5);
        let mut img = glass(500, 400, &mut rng);
        tissue(&mut img, [40, 40, 460, 360], 40, [40, 140, 80], &mut rng);
        stroke(
            &mut img,
            &ring(250.0, 200.0, 110.0),
            8.0,
            [30, 50, 160],
            &mut rng,
        );
        let boxes = ink_regions(&img);
        assert_eq!(boxes.len(), 1, "{boxes:?}");
        assert!(covers(boxes[0], [140.0, 90.0, 360.0, 310.0], 8.0));
    }
}
