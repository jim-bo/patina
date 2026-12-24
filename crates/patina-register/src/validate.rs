//! Measuring a registration's error on tissue the fit did not choose.
//!
//! Matched-feature distances (VALIS's rTRE) only say how well the fit
//! agrees with the features it kept. This module checks the alignment
//! independently: it samples patches of tissue spread over the fixed slide,
//! resamples the moving slide onto each through the transform, and finds
//! the remaining shift by normalised cross-correlation.
//!
//! Each patch is tried at several scales, finest first. On one section (or
//! a restained one) single nuclei match, so the finest scale answers. On
//! neighbouring sections the nuclei are different cells and only larger
//! structure (glands, vessels, the tissue's edge) matches, so a coarser
//! scale does. Coarser scales also search further. A patch that matches at
//! no scale is not evidence of anything: [`Outcome`] counts it as unknown,
//! never leaves it out of the median.
//! [`crate::refine`] measures shifts the same way to improve the fit, at
//! places of its own that are kept away from the checked ones.

use patina_analysis::image::{Bands, read_region};
use patina_core::{PatinaError, TileSource, Transform, Vec2};
use serde::{Deserialize, Serialize};

use crate::fit;
use crate::gray::Gray;
use crate::nonrigid::local_normalise;
use crate::preprocess::{self, Modality};

/// One checked patch.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Check {
    /// Patch centre on the fixed slide, level-0 pixels.
    pub at: [f64; 2],
    /// Remaining shift, microns (or fixed pixels without a pixel size).
    pub error: f64,
    /// Peak normalised cross-correlation, 0..1: how sure the match is.
    pub score: f64,
    /// The size of a patch pixel, in the unit of `error`: a shift smaller
    /// than this cannot be told from none.
    pub resolution: f64,
}

/// What [`check`] found at the sampled places.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Outcome {
    /// Places looked at.
    pub sampled: usize,
    /// Those where the two slides could be matched.
    pub patches: Vec<Check>,
}

/// Fewer matched patches than this say nothing about a slide.
pub const MIN_PATCHES: usize = 5;

/// How sure a stated [limit](Outcome::limit) is, if the checked places are a
/// fair sample of the tissue.
pub const CONFIDENCE: f64 = 0.95;

/// Which of `n` sorted values, counted from 1, is at or above the `q`
/// quantile of what they were drawn from, with [`CONFIDENCE`]. This is the
/// usual limit from order statistics and assumes nothing about how the values
/// are spread: the `r`-th is too low only when `r` or more of the `n` fall
/// below the quantile, and that count is binomial. `None` when `n` is too
/// small for any to do.
fn limit_rank(n: usize, q: f64) -> Option<usize> {
    let mut p = (1.0 - q).powi(n as i32);
    let mut below = 0.0;
    for r in 1..=n {
        below += p;
        if below >= CONFIDENCE {
            return Some(r);
        }
        p *= (n - r + 1) as f64 / r as f64 * q / (1.0 - q);
    }
    None
}

impl Outcome {
    /// The error that a share `q` of all sampled places is within, `None`
    /// when too few could be matched to know. Unmatched places count as
    /// worse than any matched one, and no error is finer than its patch
    /// could resolve.
    pub fn quantile(&self, q: f64) -> Option<f64> {
        if self.patches.len() < MIN_PATCHES {
            return None;
        }
        let v = self.errors();
        let i = (q * (self.sampled.max(v.len()) - 1) as f64).round() as usize;
        v.get(i).copied()
    }

    pub fn median(&self) -> Option<f64> {
        self.quantile(0.5)
    }

    /// An upper limit on the error of a share `q` of the whole tissue: with
    /// [`CONFIDENCE`], at least that share is no further off than this.
    /// [`quantile`](Self::quantile) is as likely too low as too high, as
    /// other places would have given another one. `None` when the limit lies
    /// among the places that did not match.
    pub fn limit(&self, q: f64) -> Option<f64> {
        if self.patches.len() < MIN_PATCHES {
            return None;
        }
        let v = self.errors();
        v.get(limit_rank(self.sampled.max(v.len()), q)? - 1)
            .copied()
    }

    /// The matched places' errors, smallest first, none finer than its patch
    /// could resolve.
    fn errors(&self) -> Vec<f64> {
        let mut v: Vec<f64> = self
            .patches
            .iter()
            .map(|c| c.error.max(c.resolution))
            .collect();
        v.sort_by(f64::total_cmp);
        v
    }

    /// Whether this says less, or worse, of an alignment than `other` does.
    pub fn worse_than(&self, other: &Self) -> bool {
        match (self.median(), other.median()) {
            (Some(new), Some(old)) => new > old * 1.05,
            (Some(_), None) => false,
            (None, Some(_)) => true,
            (None, None) => self.patches.len() < other.patches.len(),
        }
    }

    /// The typical size of a patch pixel among the matched patches.
    pub fn resolution(&self) -> f64 {
        fit::median(
            &self
                .patches
                .iter()
                .map(|c| c.resolution)
                .collect::<Vec<_>>(),
        )
    }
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
    /// Correlation below which a patch counts as unmatched. Unrelated tissue
    /// passes it at well under 1 place in 50, and half the places must match
    /// before an error is given.
    pub min_score: f64,
}

impl ValidateOptions {
    /// The side of the finest compared area, in the fixed slide's level-0
    /// pixels.
    pub fn reach(&self, fixed: &dyn TileSource, moving: &dyn TileSource) -> f64 {
        (self.patch - 2 * self.search) as f64 * sizes(fixed, moving, self).0
    }

    /// The size of a patch pixel at the finest scale, in the unit of
    /// [`Check::error`].
    pub fn finest(&self, fixed: &dyn TileSource, moving: &dyn TileSource) -> f64 {
        sizes(fixed, moving, self).2
    }
}

impl Default for ValidateOptions {
    fn default() -> Self {
        Self {
            patch: 160,
            search: 24,
            um_per_px: 1.0,
            min_score: 0.22,
        }
    }
}

/// Where the fixed slide's tissue lies, without the holes in it. The check
/// compares only what is inside: two different tissues can share an outline
/// (round cores do), and a rough guess lines outlines up on purpose, so an
/// outline that matches says nothing.
pub struct Inside {
    width: usize,
    height: usize,
    downsample: f64,
    tissue: Vec<bool>,
}

impl Inside {
    pub fn new(p: &preprocess::Prepared) -> Self {
        let (width, height) = (p.image.width, p.image.height);
        // Glass reachable from the slide's border is outside; the rest is a
        // hole.
        let mut tissue = vec![true; width * height];
        let mut open: Vec<(usize, usize)> = (0..width)
            .flat_map(|x| [(x, 0), (x, height - 1)])
            .chain((0..height).flat_map(|y| [(0, y), (width - 1, y)]))
            .collect();
        while let Some((x, y)) = open.pop() {
            let i = y * width + x;
            if p.mask[i] || !tissue[i] {
                continue;
            }
            tissue[i] = false;
            if x > 0 {
                open.push((x - 1, y));
            }
            if y > 0 {
                open.push((x, y - 1));
            }
            if x + 1 < width {
                open.push((x + 1, y));
            }
            if y + 1 < height {
                open.push((x, y + 1));
            }
        }
        Self {
            width,
            height,
            downsample: p.downsample,
            tissue,
        }
    }

    /// How much of the square of `side` level-0 pixels around `c` is tissue,
    /// 0 to 1.
    pub(crate) fn share(&self, c: Vec2, side: f64) -> f64 {
        const N: i32 = 9;
        let at = |i: i32| (f64::from(i) + 0.5) / f64::from(N) - 0.5;
        let n = (0..N)
            .flat_map(|y| (0..N).map(move |x| (x, y)))
            .filter(|(x, y)| self.at(Vec2::new(c.x + at(*x) * side, c.y + at(*y) * side)))
            .count();
        n as f64 / f64::from(N * N)
    }

    fn at(&self, p: Vec2) -> bool {
        let (x, y) = (p.x / self.downsample, p.y / self.downsample);
        x >= 0.0
            && y >= 0.0
            && (x as usize) < self.width
            && (y as usize) < self.height
            && self.tissue[y as usize * self.width + x as usize]
    }

    /// 1 for the pixels of a `w` x `w` patch that are inside, with everything
    /// within `rim` pixels of them, 0 for the others.
    fn patch(&self, w: usize, rim: usize, at: &dyn Fn(f64, f64) -> Vec2) -> Gray {
        let side = w + 2 * rim;
        let coord = |i: usize| i as f64 - rim as f64 + 0.5;
        let raw = Gray::from_fn(side, side, |x, y| {
            f32::from(u8::from(self.at(at(coord(x), coord(y)))))
        });
        let window = 2 * rim + 1;
        let rows = Gray::from_fn(w, side, |x, y| {
            (x..x + window).fold(1.0, |m, k| raw.get(k, y).min(m))
        });
        Gray::from_fn(w, w, |x, y| {
            (y..y + window).fold(1.0, |m, k| rows.get(x, k).min(m))
        })
    }
}

/// Reach of the local normalisation, in patch pixels: an edge changes what
/// is this near to it.
const SIGMA: f32 = 4.0;
const RIM: usize = 2 * SIGMA as usize;

/// Least share of a patch that must be inside the tissue to compare it.
const MIN_INSIDE: f64 = 0.2;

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
    let Some((data, n)) = read_raw(source, modality, w, map, ds)? else {
        return Ok(None);
    };
    let gray = Gray::from_fn(w, w, |x, y| data[(y * w + x) * n]);
    let rgb = (n == 3).then_some((data.as_slice(), 3usize));
    Ok(Some(process(gray, rgb, modality)))
}

/// [`read_mapped`] before processing: the values, and how many there are to
/// a pixel (3 for colour, 1 for one channel).
pub(crate) fn read_raw(
    source: &dyn TileSource,
    modality: Modality,
    w: usize,
    map: &dyn Fn(f64, f64) -> Option<Vec2>,
    ds: f64,
) -> Result<Option<(Vec<f32>, usize)>, PatinaError> {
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
    Ok(Some((data, c.min(3))))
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
/// (dx, dy), over the pixels `inside` in a window `margin` pixels in from
/// the edge.
fn ncc(a: &Gray, b: &Gray, inside: &Gray, dx: i64, dy: i64, margin: usize) -> f64 {
    let (w, h) = (a.width, a.height);
    let (mut sa, mut sb, mut saa, mut sbb, mut sab, mut n) = (0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
    for y in margin..h - margin {
        for x in margin..w - margin {
            let (bx, by) = (x as i64 + dx, y as i64 + dy);
            if inside.get(x, y) < 0.99 || bx < 0 || by < 0 || bx >= w as i64 || by >= h as i64 {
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
fn best_shift(a: &Gray, b: &Gray, inside: &Gray, range: i64, margin: usize) -> (f64, f64, f64) {
    // Coarse to fine: half resolution first.
    let (ah, bh, ih) = (a.half(), b.half(), inside.half());
    let r2 = (range / 2).max(1);
    let m2 = (margin / 2).max(1);
    let mut best = (0i64, 0i64, f64::MIN);
    for dy in -r2..=r2 {
        for dx in -r2..=r2 {
            let s = ncc(&ah, &bh, &ih, dx, dy, m2);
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
            let s = ncc(a, b, inside, dx, dy, margin);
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

/// How much coarser than the finest scale each further try is. The last is
/// the resolution the features were matched at.
pub const SCALES: [f64; 5] = [1.0, 2.0, 4.0, 8.0, 12.0];

/// Check `transform` (moving → fixed) at `points` (fixed level-0 pixels),
/// each at the finest of [`SCALES`] (times `opts.um_per_px`) that matches.
pub fn check(
    fixed: &dyn TileSource,
    moving: &dyn TileSource,
    transform: &Transform,
    inside: &Inside,
    points: &[Vec2],
    modalities: (Modality, Modality),
    opts: &ValidateOptions,
) -> Result<Outcome, PatinaError> {
    let found = shifts(fixed, moving, transform, inside, points, modalities, opts)?;
    Ok(Outcome {
        sampled: points.len(),
        patches: found.into_iter().map(|s| s.check).collect(),
    })
}

/// A checked patch, and which way it is off.
#[derive(Debug, Clone, Copy)]
pub struct Shift {
    pub check: Check,
    /// What lies at `check.at` on the fixed slide is drawn this much further
    /// on by the transform, in fixed level-0 pixels.
    pub by: Vec2,
}

/// The remaining shift at each of `points` that matches, as in [`check`].
pub fn shifts(
    fixed: &dyn TileSource,
    moving: &dyn TileSource,
    transform: &Transform,
    inside: &Inside,
    points: &[Vec2],
    modalities: (Modality, Modality),
    opts: &ValidateOptions,
) -> Result<Vec<Shift>, PatinaError> {
    let one = |p: Vec2| -> Result<Option<Shift>, PatinaError> {
        for k in SCALES {
            let o = ValidateOptions {
                um_per_px: opts.um_per_px * k,
                ..*opts
            };
            if let Some(c) = shift_at(fixed, moving, transform, inside, p, modalities, &o)? {
                return Ok(Some(c));
            }
        }
        Ok(None)
    };
    let n = crate::gray::threads().clamp(1, points.len().max(1));
    let next = std::sync::atomic::AtomicUsize::new(0);
    let mut found: Vec<(usize, Shift)> = std::thread::scope(|s| {
        let workers: Vec<_> = (0..n)
            .map(|_| {
                s.spawn(|| {
                    let mut out = Vec::new();
                    loop {
                        let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some(p) = points.get(i) else {
                            return Ok::<_, PatinaError>(out);
                        };
                        if let Some(c) = one(*p)? {
                            out.push((i, c));
                        }
                    }
                })
            })
            .collect();
        let mut all = Vec::new();
        for w in workers {
            match w.join() {
                Ok(r) => all.extend(r?),
                Err(e) => std::panic::resume_unwind(e),
            }
        }
        Ok::<_, PatinaError>(all)
    })?;
    found.sort_by_key(|(i, _)| *i);
    Ok(found.into_iter().map(|(_, s)| s).collect())
}

/// Level-0 pixels per patch pixel of the fixed and the moving slide, and the
/// size of a patch pixel in the error's unit.
fn sizes(
    fixed: &dyn TileSource,
    moving: &dyn TileSource,
    opts: &ValidateOptions,
) -> (f64, f64, f64) {
    let mpp = |s: &dyn TileSource| s.info().microns_per_pixel.filter(|u| *u > 0.0);
    match (mpp(fixed), mpp(moving)) {
        (Some(f), Some(m)) => {
            let um = opts.um_per_px.max(f).max(m);
            (um / f, um / m, um)
        }
        // Without both pixel sizes `um_per_px` counts fixed pixels.
        _ => {
            let d = opts.um_per_px.max(1.0);
            (d, d, d)
        }
    }
}

/// What of the patch around `c` can be compared, `None` when it is too
/// little.
fn comparable(inside: &Inside, c: Vec2, ds_f: f64, opts: &ValidateOptions) -> Option<Gray> {
    let half = opts.patch as f64 / 2.0;
    let at = |i: f64, j: f64| Vec2::new(c.x + (i - half) * ds_f, c.y + (j - half) * ds_f);
    let patch = inside.patch(opts.patch, RIM, &at);
    // Only the middle is compared; the rest is room to shift.
    let (lo, hi) = (opts.search, opts.patch - opts.search);
    let n: f64 = (lo..hi)
        .flat_map(|y| (lo..hi).map(move |x| (x, y)))
        .map(|(x, y)| f64::from(patch.get(x, y)))
        .sum();
    (n >= MIN_INSIDE * ((hi - lo) * (hi - lo)) as f64).then_some(patch)
}

/// Whether there is enough tissue around `c` to compare there at all. The
/// very edge of the tissue cannot be checked.
pub fn can_check(
    fixed: &dyn TileSource,
    moving: &dyn TileSource,
    inside: &Inside,
    c: Vec2,
    opts: &ValidateOptions,
) -> bool {
    comparable(inside, c, sizes(fixed, moving, opts).0, opts).is_some()
}

/// The remaining shift at one place and one scale, `None` when the slides
/// do not match there.
pub fn measure_at(
    fixed: &dyn TileSource,
    moving: &dyn TileSource,
    transform: &Transform,
    inside: &Inside,
    c: Vec2,
    modalities: (Modality, Modality),
    opts: &ValidateOptions,
) -> Result<Option<Check>, PatinaError> {
    let s = shift_at(fixed, moving, transform, inside, c, modalities, opts)?;
    Ok(s.map(|s| s.check))
}

fn shift_at(
    fixed: &dyn TileSource,
    moving: &dyn TileSource,
    transform: &Transform,
    inside: &Inside,
    c: Vec2,
    (fm, mm): (Modality, Modality),
    opts: &ValidateOptions,
) -> Result<Option<Shift>, PatinaError> {
    let (ds_f, ds_m, unit) = sizes(fixed, moving, opts);
    let w = opts.patch;
    let half = w as f64 / 2.0;
    let at = |i: f64, j: f64| Vec2::new(c.x + (i - half) * ds_f, c.y + (j - half) * ds_f);
    let Some(inside) = comparable(inside, c, ds_f, opts) else {
        return Ok(None);
    };
    let fmap = |i: f64, j: f64| Some(at(i, j));
    let mmap = |i: f64, j: f64| transform.inverse(at(i, j));
    let Some(a) = read_mapped(fixed, fm, w, &fmap, ds_f)? else {
        return Ok(None);
    };
    let Some(b) = read_mapped(moving, mm, w, &mmap, ds_m)? else {
        return Ok(None);
    };
    let (a, b) = (local_normalise(&a, SIGMA), local_normalise(&b, SIGMA));
    let (dx, dy, score) = best_shift(&a, &b, &inside, opts.search as i64, opts.search);
    // A best match at the edge of the search is one that lies beyond it.
    let edge = opts.search as f64 - 1.0;
    if score < opts.min_score || dx.abs() >= edge || dy.abs() >= edge {
        return Ok(None);
    }
    Ok(Some(Shift {
        check: Check {
            at: [c.x, c.y],
            error: dx.hypot(dy) * unit,
            score,
            resolution: unit,
        },
        by: Vec2::new(dx * ds_f, dy * ds_f),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The textbook ranks, and that they hold on places drawn at random.
    #[test]
    fn a_limit_is_rarely_too_low() {
        assert_eq!(limit_rank(40, 0.5), Some(26));
        assert_eq!(limit_rank(100, 0.5), Some(59));
        assert_eq!(limit_rank(100, 0.9), Some(96));
        assert_eq!(limit_rank(20, 0.9), None);

        // Errors spread evenly over 0..1 around a true median of 0.5.
        let mut state = 7_u64;
        let mut draw = || {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            (state >> 33) as f64 / (1_u64 << 31) as f64
        };
        let (mut limit, mut median) = (0, 0);
        for _ in 0..2000 {
            let o = Outcome {
                sampled: 40,
                patches: (0..40)
                    .map(|_| Check {
                        at: [0.0; 2],
                        error: draw(),
                        score: 1.0,
                        resolution: 0.0,
                    })
                    .collect(),
            };
            limit += usize::from(o.limit(0.5).unwrap() >= 0.5);
            median += usize::from(o.median().unwrap() >= 0.5);
        }
        assert!(limit >= 1900, "{limit} of 2000");
        assert!(median < 1200, "the median alone: {median} of 2000");
    }

    /// Places that did not match count as worse than all that did.
    #[test]
    fn unmatched_places_make_the_error_unknown() {
        let outcome = |sampled, matched: usize| Outcome {
            sampled,
            patches: (0..matched)
                .map(|i| Check {
                    at: [0.0; 2],
                    error: 1.0 + i as f64,
                    score: 1.0,
                    resolution: 0.5,
                })
                .collect(),
        };
        assert_eq!(outcome(40, 0).median(), None);
        assert_eq!(outcome(0, 0).median(), None);
        assert_eq!(outcome(4, 4).median(), None, "too few to tell");
        assert_eq!(outcome(40, 15).median(), None);
        assert!(outcome(40, 25).median().is_some());
        assert_eq!(outcome(40, 25).quantile(0.9), None);
        assert!(outcome(40, 40).quantile(0.9) > outcome(40, 40).median());
    }
}
