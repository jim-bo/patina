//! Keypoints, descriptors and matching for rigid registration.
//!
//! VALIS 1.2 finds features with BRISK keypoints and VGG descriptors (and,
//! by default for the final match, DISK + LightGlue, two neural networks).
//! Neither is available in pure Rust without shipping model weights, so this
//! module uses the classic ORB recipe (Rublee et al. 2011): Harris corners
//! over a small scale pyramid, orientation from the intensity centroid, and
//! a rotated 256-bit BRIEF descriptor, matched by Hamming distance with a
//! ratio test and a mutual-best check. RANSAC (in [`crate::fit`]) then
//! removes the remaining outliers, as VALIS does.

use patina_types::Vec2;

use crate::fit::Rng;
use crate::gray::Gray;

/// Half-size of the descriptor patch, in pixels of its pyramid level.
const PATCH: f64 = 15.0;
const BITS: usize = 256;

/// A keypoint in base-image pixels, with its orientation and descriptor.
#[derive(Debug, Clone)]
pub struct Keypoint {
    pub pos: Vec2,
    pub angle: f64,
    pub scale: f64,
    pub response: f32,
    pub desc: [u64; BITS / 64],
}

/// Settings for [`detect`].
#[derive(Debug, Clone, Copy)]
pub struct DetectOptions {
    pub max_keypoints: usize,
    /// Pyramid levels, each `1/sqrt(2)` the size of the last.
    pub levels: usize,
    /// Rotate each descriptor by the local intensity-centroid angle. Disable
    /// when the images are already coarsely de-rotated so cross-stain contrast
    /// differences cannot scramble descriptor orientation.
    pub oriented: bool,
}

impl Default for DetectOptions {
    fn default() -> Self {
        Self {
            max_keypoints: 3000,
            levels: 4,
            oriented: true,
        }
    }
}

/// The BRIEF sampling pattern: pairs of points in a disc of radius
/// [`PATCH`], Gaussian distributed (Calonder et al. 2010, pattern G II).
fn pattern() -> Vec<[f64; 4]> {
    let mut r = Rng::new(0x05EE_D0FB_41EF);
    let sigma = PATCH / 2.5;
    let mut out = Vec::with_capacity(BITS);
    while out.len() < BITS {
        let p = [
            r.normal() * sigma,
            r.normal() * sigma,
            r.normal() * sigma,
            r.normal() * sigma,
        ];
        if p.iter().all(|v| v.abs() <= PATCH - 1.0) {
            out.push(p);
        }
    }
    out
}

/// Find keypoints in `img` where `mask` (same size, optional) is set.
pub fn detect(img: &Gray, mask: Option<&[bool]>, opts: DetectOptions) -> Vec<Keypoint> {
    let pat = pattern();
    let mut all = Vec::new();
    let mut level = img.clone();
    let mut scale = 1.0;
    let per_level = opts.max_keypoints / opts.levels.max(1) + 1;
    for _ in 0..opts.levels.max(1) {
        if level.width < 4 * PATCH as usize || level.height < 4 * PATCH as usize {
            break;
        }
        let smooth = level.blur(1.0);
        let response = harris(&smooth);
        let desc_img = level.blur(2.0);
        let corners = select_corners(&response, per_level, mask.map(|m| (m, img, scale)));
        for (x, y, r) in corners {
            let angle = if opts.oriented {
                orientation(&smooth, x as f64, y as f64)
            } else {
                0.0
            };
            let desc = describe(&desc_img, x as f64, y as f64, angle, &pat);
            all.push(Keypoint {
                pos: Vec2::new(
                    (x as f64 + 0.5) * scale - 0.5,
                    (y as f64 + 0.5) * scale - 0.5,
                ),
                angle,
                scale,
                response: r,
                desc,
            });
        }
        let s = std::f64::consts::SQRT_2;
        let w = ((level.width as f64 / s).round() as usize).max(1);
        let h = ((level.height as f64 / s).round() as usize).max(1);
        scale *= level.width as f64 / w as f64;
        level = level.resize(w, h);
    }
    all
}

/// Harris corner response (k = 0.04) with a Gaussian window (sigma 1.5).
fn harris(img: &Gray) -> Gray {
    let (gx, gy) = img.gradients();
    let n = img.data.len();
    let mut xx = Gray::new(img.width, img.height, 0.0);
    let mut yy = xx.clone();
    let mut xy = xx.clone();
    for i in 0..n {
        let (a, b) = (gx.data[i], gy.data[i]);
        xx.data[i] = a * a;
        yy.data[i] = b * b;
        xy.data[i] = a * b;
    }
    let (xx, yy, xy) = (xx.blur(1.5), yy.blur(1.5), xy.blur(1.5));
    let mut r = Gray::new(img.width, img.height, 0.0);
    for i in 0..n {
        let det = xx.data[i] * yy.data[i] - xy.data[i] * xy.data[i];
        let tr = xx.data[i] + yy.data[i];
        r.data[i] = det - 0.04 * tr * tr;
    }
    r
}

/// Local maxima of `r` (5x5), away from the border, spread over a grid so
/// one textured region cannot take every keypoint.
fn select_corners(
    r: &Gray,
    max: usize,
    mask: Option<(&[bool], &Gray, f64)>,
) -> Vec<(usize, usize, f32)> {
    let border = PATCH as usize + 2;
    let (w, h) = (r.width, r.height);
    if w <= 2 * border || h <= 2 * border {
        return Vec::new();
    }
    let peak = r.data.iter().copied().fold(0.0f32, f32::max);
    let floor = peak * 1e-4;
    let mut cands = Vec::new();
    for y in border..h - border {
        for x in border..w - border {
            let v = r.get(x, y);
            if v <= floor {
                continue;
            }
            if let Some((m, base, s)) = mask {
                let bx = (((x as f64 + 0.5) * s) as usize).min(base.width - 1);
                let by = (((y as f64 + 0.5) * s) as usize).min(base.height - 1);
                if !m[by * base.width + bx] {
                    continue;
                }
            }
            let mut is_max = true;
            'n: for dy in -2i64..=2 {
                for dx in -2i64..=2 {
                    if (dx, dy) != (0, 0) && r.get_clamped(x as i64 + dx, y as i64 + dy) >= v {
                        is_max = false;
                        break 'n;
                    }
                }
            }
            if is_max {
                cands.push((x, y, v));
            }
        }
    }
    // Keep the strongest few per grid cell, then the strongest overall.
    let cells = 8usize;
    let per_cell = (max / (cells * cells)).max(4) * 2;
    cands.sort_by(|a, b| b.2.total_cmp(&a.2));
    let mut counts = vec![0usize; cells * cells];
    let mut out = Vec::new();
    for c in cands {
        let cx = (c.0 * cells / w).min(cells - 1);
        let cy = (c.1 * cells / h).min(cells - 1);
        let k = &mut counts[cy * cells + cx];
        if *k < per_cell {
            *k += 1;
            out.push(c);
        }
        if out.len() >= max {
            break;
        }
    }
    out
}

/// Orientation from the intensity centroid of a disc of radius PATCH.
fn orientation(img: &Gray, x: f64, y: f64) -> f64 {
    let r = PATCH as i64;
    let (mut m10, mut m01) = (0.0f64, 0.0f64);
    for dy in -r..=r {
        for dx in -r..=r {
            if dx * dx + dy * dy > r * r {
                continue;
            }
            let v = f64::from(img.get_clamped(x as i64 + dx, y as i64 + dy));
            m10 += dx as f64 * v;
            m01 += dy as f64 * v;
        }
    }
    m01.atan2(m10)
}

/// Rotated BRIEF: compare pairs of smoothed samples, rotated by `angle`.
fn describe(img: &Gray, x: f64, y: f64, angle: f64, pat: &[[f64; 4]]) -> [u64; BITS / 64] {
    let (s, c) = angle.sin_cos();
    let mut d = [0u64; BITS / 64];
    for (i, p) in pat.iter().enumerate() {
        let a = img.sample_clamped(x + c * p[0] - s * p[1], y + s * p[0] + c * p[1]);
        let b = img.sample_clamped(x + c * p[2] - s * p[3], y + s * p[2] + c * p[3]);
        if a < b {
            d[i / 64] |= 1 << (i % 64);
        }
    }
    d
}

#[inline]
fn hamming(a: &[u64; 4], b: &[u64; 4]) -> u32 {
    a.iter().zip(b).map(|(x, y)| (x ^ y).count_ones()).sum()
}

/// Match `a` to `b`: nearest neighbour by Hamming distance, kept when it is
/// clearly better than the second (ratio `ratio`) and mutual.
pub fn match_keypoints(a: &[Keypoint], b: &[Keypoint], ratio: f64) -> Vec<(usize, usize)> {
    let best = |from: &[Keypoint], to: &[Keypoint]| -> Vec<(usize, u32, u32)> {
        from.iter()
            .map(|k| {
                let (mut b1, mut d1, mut d2) = (usize::MAX, u32::MAX, u32::MAX);
                for (j, t) in to.iter().enumerate() {
                    let d = hamming(&k.desc, &t.desc);
                    if d < d1 {
                        d2 = d1;
                        d1 = d;
                        b1 = j;
                    } else if d < d2 {
                        d2 = d;
                    }
                }
                (b1, d1, d2)
            })
            .collect()
    };
    let ab = best(a, b);
    let ba = best(b, a);
    let mut out = Vec::new();
    for (i, (j, d1, d2)) in ab.into_iter().enumerate() {
        if j == usize::MAX {
            continue;
        }
        if f64::from(d1) > ratio * f64::from(d2) {
            continue;
        }
        if ba[j].0 == i {
            out.push((i, j));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blobs(w: usize, h: usize, seed: u64) -> Gray {
        let mut r = Rng::new(seed);
        let centres: Vec<(f64, f64, f64)> = (0..250)
            .map(|_| {
                (
                    r.unit() * w as f64,
                    r.unit() * h as f64,
                    2.0 + r.unit() * 5.0,
                )
            })
            .collect();
        Gray::from_fn(w, h, |x, y| {
            let mut v = 0.0;
            for (cx, cy, rad) in &centres {
                let d2 = (x as f64 - cx).powi(2) + (y as f64 - cy).powi(2);
                v += (-d2 / (2.0 * rad * rad)).exp();
            }
            v.min(1.0) as f32
        })
    }

    #[test]
    fn matches_survive_rotation() {
        let a = blobs(300, 300, 11);
        let angle: f64 = 0.5;
        let (s, c) = angle.sin_cos();
        // b(q) = a(R^-1 (q - centre) + centre)
        let b = a.warp(300, 300, 0.0, |x, y| {
            let (dx, dy) = (x - 150.0, y - 150.0);
            (c * dx + s * dy + 150.0, -s * dx + c * dy + 150.0)
        });
        let ka = detect(&a, None, DetectOptions::default());
        let kb = detect(&b, None, DetectOptions::default());
        let m = match_keypoints(&ka, &kb, 0.85);
        let good = m
            .iter()
            .filter(|(i, j)| {
                let p = ka[*i].pos;
                let (dx, dy) = (p.x - 150.0, p.y - 150.0);
                let q = (c * dx - s * dy + 150.0, s * dx + c * dy + 150.0);
                (q.0 - kb[*j].pos.x).hypot(q.1 - kb[*j].pos.y) < 3.0
            })
            .count();
        assert!(good >= 15, "{good} good of {} matches", m.len());
    }
}
