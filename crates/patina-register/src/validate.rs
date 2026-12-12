//! Measuring a registration's error at fine resolution.
//!
//! Matched-feature distances (VALIS's rTRE) are measured at the resolution
//! the features were found at, about 1000 pixels across the slide, so on a
//! whole slide they say "within 30 µm" even when the alignment is within 5.
//! This module checks the alignment where it matters: it samples patches of
//! tissue spread over the fixed slide at close to cell resolution, resamples
//! the moving slide onto each through the transform, and finds the
//! remaining shift by normalised cross-correlation. The median and 90th
//! percentile of those shifts are the expected error the lens shows.
//! (VALIS's micro-registration looks at the same kind of high-resolution
//! patches to refine its result; here they are only measured.)

use patina_analysis::image::{Bands, read_region};
use patina_core::{PatinaError, TileSource, Transform, Vec2};

use crate::gray::Gray;
use crate::nonrigid::local_normalise;
use crate::preprocess::{self, Modality};

/// One checked patch.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Check {
    /// Patch centre on the fixed slide, level-0 pixels.
    pub at: Vec2,
    /// Remaining shift, microns (or fixed pixels without a pixel size).
    pub error: f64,
    /// Peak normalised cross-correlation, 0..1: how sure the match is.
    pub score: f64,
}

/// Settings for [`measure`].
#[derive(Debug, Clone, Copy)]
pub struct ValidateOptions {
    /// Patch side, in patch pixels.
    pub patch: usize,
    /// Search range each way, in patch pixels.
    pub search: usize,
    /// Patch resolution, microns per pixel (never finer than the slides).
    pub um_per_px: f64,
    /// Correlation below which a patch is ignored (no shared structure).
    pub min_score: f64,
}

impl Default for ValidateOptions {
    fn default() -> Self {
        Self {
            patch: 160,
            search: 24,
            um_per_px: 1.0,
            min_score: 0.3,
        }
    }
}

fn process(img: Gray, rgb: Option<(&[f32], usize)>, modality: Modality) -> Gray {
    match (modality, rgb) {
        (Modality::Brightfield, Some((data, ch))) => {
            preprocess::od_image(data, ch, img.width, img.height)
        }
        _ => {
            let mut g = img;
            let lo = g.percentile(0.5, None);
            let hi = g.percentile(99.9, None);
            g.rescale(lo, hi);
            g
        }
    }
}

/// Read a patch of `w` x `w` pixels at `ds` level-0 pixels per pixel whose
/// pixel (i, j) is level-0 position `map(i, j)` on `source`, processed for
/// `modality`.
fn read_mapped(
    source: &dyn TileSource,
    modality: Modality,
    w: usize,
    map: &dyn Fn(f64, f64) -> Option<Vec2>,
    ds: f64,
) -> Result<Option<Gray>, PatinaError> {
    // Bounding box of the mapped patch, read once, then resampled.
    let mut pts = Vec::with_capacity(w * w);
    let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for j in 0..w {
        for i in 0..w {
            let Some(p) = map(i as f64 + 0.5, j as f64 + 0.5) else {
                return Ok(None);
            };
            x0 = x0.min(p.x);
            y0 = y0.min(p.y);
            x1 = x1.max(p.x);
            y1 = y1.max(p.y);
            pts.push(p);
        }
    }
    let info = source.info();
    if x1 < 0.0 || y1 < 0.0 || x0 > info.width() as f64 || y0 > info.height() as f64 {
        return Ok(None);
    }
    let (bx, by) = (x0 - 2.0 * ds, y0 - 2.0 * ds);
    let bw = (((x1 - x0) / ds).ceil() as usize + 4).min(4 * w);
    let bh = (((y1 - y0) / ds).ceil() as usize + 4).min(4 * w);
    let (bands, fill, single) = match modality {
        Modality::Brightfield => (Bands::All, 255.0, false),
        Modality::Fluorescence { .. } => (Bands::All, 0.0, true),
    };
    let ch_buf;
    let bands = match modality {
        Modality::Fluorescence { channel } => {
            ch_buf = [channel];
            Bands::Some(&ch_buf)
        }
        _ => bands,
    };
    let img = read_region(source, bx, by, bw, bh, ds, bands, fill)?;
    let c = img.channels;
    let mut data = Vec::with_capacity(w * w * if single { 1 } else { 3 });
    for p in &pts {
        let sx = (p.x - bx) / ds - 0.5;
        let sy = (p.y - by) / ds - 0.5;
        for k in 0..c.min(3) {
            data.push(sample_channel(&img.data, bw, bh, c, k, sx, sy, fill));
        }
    }
    let n = c.min(3);
    let gray = Gray::from_fn(w, w, |x, y| data[(y * w + x) * n]);
    let rgb = (n == 3).then_some((data.as_slice(), 3usize));
    Ok(Some(process(gray, rgb, modality)))
}

#[allow(clippy::too_many_arguments)]
fn sample_channel(
    d: &[f32],
    w: usize,
    h: usize,
    c: usize,
    k: usize,
    x: f64,
    y: f64,
    fill: f32,
) -> f32 {
    if !(x > -1.0 && y > -1.0 && x < w as f64 && y < h as f64) {
        return fill;
    }
    let (fx, fy) = (x.floor(), y.floor());
    let (tx, ty) = ((x - fx) as f32, (y - fy) as f32);
    let g = |xi: i64, yi: i64| {
        let xi = xi.clamp(0, w as i64 - 1) as usize;
        let yi = yi.clamp(0, h as i64 - 1) as usize;
        d[(yi * w + xi) * c + k]
    };
    let (ix, iy) = (fx as i64, fy as i64);
    let top = g(ix, iy) * (1.0 - tx) + g(ix + 1, iy) * tx;
    let bot = g(ix, iy + 1) * (1.0 - tx) + g(ix + 1, iy + 1) * tx;
    top * (1.0 - ty) + bot * ty
}

/// Normalised cross-correlation of the centre of `a` against `b` shifted by
/// (dx, dy), over a window `margin` pixels in from the edge.
fn ncc(a: &Gray, b: &Gray, dx: i64, dy: i64, margin: usize) -> f64 {
    let (w, h) = (a.width, a.height);
    let (mut sa, mut sb, mut saa, mut sbb, mut sab, mut n) = (0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
    for y in margin..h - margin {
        for x in margin..w - margin {
            let (bx, by) = (x as i64 + dx, y as i64 + dy);
            if bx < 0 || by < 0 || bx >= w as i64 || by >= h as i64 {
                continue;
            }
            let va = f64::from(a.get(x, y));
            let vb = f64::from(b.get(bx as usize, by as usize));
            sa += va;
            sb += vb;
            saa += va * va;
            sbb += vb * vb;
            sab += va * vb;
            n += 1.0;
        }
    }
    if n < 16.0 {
        return -1.0;
    }
    let cov = sab / n - sa * sb / n / n;
    let var = (saa / n - sa * sa / n / n) * (sbb / n - sb * sb / n / n);
    cov / var.sqrt().max(1e-12)
}

/// Best shift of `b` against `a` within `range`, with sub-pixel refinement,
/// and its score.
fn best_shift(a: &Gray, b: &Gray, range: i64, margin: usize) -> (f64, f64, f64) {
    // Coarse to fine: half resolution first.
    let (ah, bh) = (a.half(), b.half());
    let r2 = (range / 2).max(1);
    let m2 = (margin / 2).max(1);
    let mut best = (0i64, 0i64, f64::MIN);
    for dy in -r2..=r2 {
        for dx in -r2..=r2 {
            let s = ncc(&ah, &bh, dx, dy, m2);
            if s > best.2 {
                best = (dx, dy, s);
            }
        }
    }
    let (cx, cy) = (best.0 * 2, best.1 * 2);
    let mut fine = (cx, cy, f64::MIN);
    let mut scores = std::collections::HashMap::new();
    for dy in cy - 2..=cy + 2 {
        for dx in cx - 2..=cx + 2 {
            let s = ncc(a, b, dx, dy, margin);
            scores.insert((dx, dy), s);
            if s > fine.2 {
                fine = (dx, dy, s);
            }
        }
    }
    // Parabola through the neighbours on each axis.
    let sub = |m: f64, c: f64, p: f64| {
        let d = m - 2.0 * c + p;
        if d.abs() < 1e-12 {
            0.0
        } else {
            (0.5 * (m - p) / d).clamp(-0.5, 0.5)
        }
    };
    let get = |dx: i64, dy: i64| scores.get(&(dx, dy)).copied().unwrap_or(fine.2);
    let (fx, fy) = (fine.0, fine.1);
    let ox = sub(get(fx - 1, fy), fine.2, get(fx + 1, fy));
    let oy = sub(get(fx, fy - 1), fine.2, get(fx, fy + 1));
    (fx as f64 + ox, fy as f64 + oy, fine.2)
}

/// Check `transform` (moving → fixed) at `points` (fixed level-0 pixels).
pub fn measure(
    fixed: &dyn TileSource,
    moving: &dyn TileSource,
    transform: &Transform,
    points: &[Vec2],
    opts: &ValidateOptions,
) -> Result<Vec<Check>, PatinaError> {
    let (fi, mi) = (fixed.info(), moving.info());
    let fu = fi.microns_per_pixel.filter(|u| *u > 0.0);
    let mu = mi.microns_per_pixel.filter(|u| *u > 0.0);
    let um_px = opts.um_per_px.max(fu.unwrap_or(0.0)).max(mu.unwrap_or(0.0));
    // Level-0 fixed pixels per patch pixel.
    let ds_f = fu.map_or(1.0, |u| um_px / u).max(1.0);
    let ds_m = mu.map_or(ds_f, |u| um_px / u).max(1.0);
    let w = opts.patch;
    let fm = preprocess::modality(fixed);
    let mm = preprocess::modality(moving);
    let mut out = Vec::new();
    for &c in points {
        let half = w as f64 / 2.0;
        let fmap =
            |i: f64, j: f64| Some(Vec2::new(c.x + (i - half) * ds_f, c.y + (j - half) * ds_f));
        let mmap = |i: f64, j: f64| {
            transform.inverse(Vec2::new(c.x + (i - half) * ds_f, c.y + (j - half) * ds_f))
        };
        let (Some(a), Some(b)) = (
            read_mapped(fixed, fm, w, &fmap, ds_f)?,
            read_mapped(moving, mm, w, &mmap, ds_m)?,
        ) else {
            continue;
        };
        let (a, b) = (local_normalise(&a, 4.0), local_normalise(&b, 4.0));
        let (dx, dy, score) = best_shift(&a, &b, opts.search as i64, opts.search);
        if score < opts.min_score {
            continue;
        }
        let px = dx.hypot(dy) * ds_f;
        out.push(Check {
            at: c,
            error: fu.map_or(px, |u| px * u),
            score,
        });
    }
    Ok(out)
}
