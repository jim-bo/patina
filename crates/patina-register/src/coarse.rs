//! Coarse whole-slide rigid search by rotation sweep and 2D FFT correlation.
//!
//! Used only when feature matching finds too few inliers (for example, faint
//! IHC paired with H&E, or sections with more non-rigid bending than RANSAC's
//! inlier band allows). The resulting candidate poses are refined and checked
//! independently on interior tissue patches before any alignment is accepted.

use std::f64::consts::TAU;

use patina_types::transform::{Affine, compose, invert};

use crate::gray::Gray;
use crate::preprocess::Prepared;

/// Longer side of the coarse images used for the rotation sweep. Keeping this
/// at 88 guarantees the rotated diagonal fits inside 128, so the zero-padded
/// 2D FFT always stays at 256×256.
const COARSE_DIM: usize = 88;

/// Step size in degrees for the full-circle coarse sweep.
const COARSE_STEP_DEG: i32 = 5;

/// Minimum angular separation (degrees) between the top two candidate peaks.
const MIN_PEAK_GAP_DEG: f64 = 30.0;

/// Keep a second distinct peak when its score is at least this share of the
/// best peak (e.g. a nearly symmetric section rotated by 180°).
const RUNNER_UP_RATIO: f64 = 0.80;

/// A candidate rigid transform (`moving` -> `fixed`, processed pixels) and its
/// normalised whole-slide cross-correlation score.
#[derive(Debug, Clone, Copy)]
pub struct Candidate {
    pub affine: Affine,
    pub score: f64,
    pub angle_deg: f64,
}

/// Search all 360° rotations and translations to align `m` onto `f`
/// (returning up to two well-separated candidate rigid transforms in processed
/// pixel coordinates, best first).
pub fn search(f: &Prepared, m: &Prepared) -> Vec<Candidate> {
    let long = f
        .image
        .width
        .max(f.image.height)
        .max(m.image.width)
        .max(m.image.height);
    if long == 0 {
        return Vec::new();
    }
    let scale = (long as f64 / COARSE_DIM as f64).max(1.0);
    let fw = ((f.image.width as f64 / scale).round() as usize).max(1);
    let fh = ((f.image.height as f64 / scale).round() as usize).max(1);
    let mw = ((m.image.width as f64 / scale).round() as usize).max(1);
    let mh = ((m.image.height as f64 / scale).round() as usize).max(1);

    let fc = f.image.resize(fw, fh);
    let mc = m.image.resize(mw, mh);

    let diag = ((mw * mw + mh * mh) as f64).sqrt().ceil() as usize;
    let rot_side = diag.max(mw).max(mh);
    let n = (fw.max(fh).max(rot_side) * 2)
        .next_power_of_two()
        .clamp(64, 512);
    let rot_side = rot_side.min(n);

    // Embed fixed coarse image centred in an N×N buffer and compute its 2D FFT.
    let fx0 = (n - fw) / 2;
    let fy0 = (n - fh) / 2;
    let mut fp = vec![Complex::ZERO; n * n];
    let mut f_norm2 = 0.0f64;
    for y in 0..fh {
        for x in 0..fw {
            let v = f64::from(fc.get(x, y));
            fp[(fy0 + y) * n + (fx0 + x)] = Complex::new(v, 0.0);
            f_norm2 += v * v;
        }
    }
    let f_norm = f_norm2.sqrt();
    if f_norm < 1e-9 {
        return Vec::new();
    }
    fft2d(&mut fp, n, false);

    let m_norm2: f64 = mc.data.iter().map(|&v| f64::from(v) * f64::from(v)).sum();
    if m_norm2 < 1e-18 {
        return Vec::new();
    }

    let eval_deg =
        |deg: f64| -> (f64, f64, f64, f64) { eval_angle(&fp, f_norm, &mc, n, rot_side, deg) };

    // Stage 1: coarse 5-degree sweep across 0..360° (parallelised across threads).
    let angles: Vec<f64> = (0..360)
        .step_by(COARSE_STEP_DEG as usize)
        .map(f64::from)
        .collect();
    let coarse_scores = par_eval(&angles, eval_deg);

    // Pick best peak and, if competitive and well separated, a second peak.
    let mut ranked: Vec<(f64, f64)> = angles
        .iter()
        .zip(&coarse_scores)
        .map(|(&deg, &(s, _, _, _))| (deg, s))
        .collect();
    ranked.sort_by(|a, b| b.1.total_cmp(&a.1));

    let mut seeds = Vec::new();
    if let Some(&(best_deg, best_s)) = ranked.first() {
        if best_s <= 0.0 {
            return Vec::new();
        }
        seeds.push(best_deg);
        for &(deg, s) in ranked.iter().skip(1) {
            if s < best_s * RUNNER_UP_RATIO {
                break;
            }
            if angular_gap_deg(deg, best_deg) >= MIN_PEAK_GAP_DEG {
                seeds.push(deg);
                break;
            }
        }
    }

    // Stage 2: refine each seed in 1-degree steps over ±4°.
    let mut fine_angles = Vec::new();
    for &seed in &seeds {
        for off in -4..=4 {
            fine_angles.push((seed + f64::from(off)).rem_euclid(360.0));
        }
    }
    let fine_scores = par_eval(&fine_angles, eval_deg);

    // Coordinate lift from coarse pixel centres back to processed pixel centres.
    let sf = scale_xy(
        f.image.width as f64 / fw as f64,
        f.image.height as f64 / fh as f64,
    );
    let sm_inv = invert(&scale_xy(
        m.image.width as f64 / mw as f64,
        m.image.height as f64 / mh as f64,
    ))
    .unwrap_or(patina_types::transform::IDENTITY);

    let mcx = (mw as f64 - 1.0) * 0.5;
    let mcy = (mh as f64 - 1.0) * 0.5;
    let scx = (rot_side as f64 - 1.0) * 0.5;
    let scy = (rot_side as f64 - 1.0) * 0.5;
    let mx0 = (n - rot_side) / 2;
    let my0 = (n - rot_side) / 2;

    let mut out = Vec::new();
    for (s_idx, _) in seeds.iter().enumerate() {
        let slice = &fine_scores[s_idx * 9..(s_idx + 1) * 9];
        let a_slice = &fine_angles[s_idx * 9..(s_idx + 1) * 9];
        let best_i = (0..slice.len())
            .max_by(|&a, &b| slice[a].0.total_cmp(&slice[b].0))
            .unwrap_or(0);
        let (score, sx, sy, _) = slice[best_i];
        let deg = a_slice[best_i];
        let rad = deg.to_radians();
        let (sin_t, cos_t) = rad.sin_cos();
        let tx_c = mx0 as f64 + scx + sx - fx0 as f64;
        let ty_c = my0 as f64 + scy + sy - fy0 as f64;
        let a_coarse: Affine = [
            cos_t,
            -sin_t,
            tx_c - (cos_t * mcx - sin_t * mcy),
            sin_t,
            cos_t,
            ty_c - (sin_t * mcx + cos_t * mcy),
        ];
        let affine_init = compose(&sf, &compose(&a_coarse, &sm_inv));
        let (affine, polished_score, polished_deg) = polish(&f.image, &m.image, affine_init, deg);
        out.push(Candidate {
            affine,
            score: polished_score.max(score),
            angle_deg: polished_deg,
        });
    }
    out.sort_by(|a, b| b.score.total_cmp(&a.score));
    out
}

/// Multi-resolution local coordinate-descent polish of a rigid candidate on
/// `(tx, ty, angle)` at 256 px and 512 px so it lands cleanly inside
/// [`crate::refine`]'s patch search radius.
fn polish(f: &Gray, m: &Gray, init: Affine, init_deg: f64) -> (Affine, f64, f64) {
    let long = f.width.max(f.height).max(m.width).max(m.height);
    // Parameterise as rotation around moving centre (mx, my) mapped to (cx, cy)
    // in fixed processed pixel coordinates.
    let mx = (m.width as f64 - 1.0) * 0.5;
    let my = (m.height as f64 - 1.0) * 0.5;
    let mut cx = init[0] * mx + init[1] * my + init[2];
    let mut cy = init[3] * mx + init[4] * my + init[5];
    let mut deg = init_deg;
    let mut best_score = 0.0f64;

    let build_affine = |deg: f64, cx: f64, cy: f64| -> Affine {
        let (s, c) = deg.to_radians().sin_cos();
        [c, -s, cx - (c * mx - s * my), s, c, cy - (s * mx + c * my)]
    };

    for &(dim, trans_steps, ang_steps) in &[
        (256usize, &[12.0f64, 6.0, 3.0][..], &[2.0f64, 1.0, 0.5][..]),
        (512usize, &[4.0f64, 2.0, 1.0][..], &[0.5f64, 0.25][..]),
    ] {
        let sc = (long as f64 / dim as f64).max(1.0);
        let fw = ((f.width as f64 / sc).round() as usize).max(1);
        let fh = ((f.height as f64 / sc).round() as usize).max(1);
        let mw = ((m.width as f64 / sc).round() as usize).max(1);
        let mh = ((m.height as f64 / sc).round() as usize).max(1);
        let fd = if fw == f.width && fh == f.height {
            f.clone()
        } else {
            f.resize(fw, fh)
        };
        let md = if mw == m.width && mh == m.height {
            m.clone()
        } else {
            m.resize(mw, mh)
        };
        let f_norm = fd
            .data
            .iter()
            .map(|&v| f64::from(v) * f64::from(v))
            .sum::<f64>()
            .sqrt();
        if f_norm < 1e-9 {
            continue;
        }
        let sfx = f.width as f64 / fw as f64;
        let sfy = f.height as f64 / fh as f64;
        let smx = m.width as f64 / mw as f64;
        let smy = m.height as f64 / mh as f64;
        let stride = if dim >= 512 { 2usize } else { 1usize };

        let eval = |deg: f64, cx: f64, cy: f64| -> f64 {
            let (s, c) = deg.to_radians().sin_cos();
            // Inverse map: fixed processed (fx, fy) -> moving processed (px, py)
            // fx - cx = c*(px - mx) - s*(py - my)
            // fy - cy = s*(px - mx) + c*(py - my)
            let (mut dot, mut m2) = (0.0f64, 0.0f64);
            let mut y = 0usize;
            while y < fh {
                let fy = (y as f64 + 0.5) * sfy - 0.5 - cy;
                let row = y * fw;
                let mut x = 0usize;
                while x < fw {
                    let fx = (x as f64 + 0.5) * sfx - 0.5 - cx;
                    let px = c * fx + s * fy + mx;
                    let py = -s * fx + c * fy + my;
                    let mx_d = (px + 0.5) / smx - 0.5;
                    let my_d = (py + 0.5) / smy - 0.5;
                    let mv = f64::from(md.sample(mx_d, my_d, 0.0));
                    if mv > 0.0 {
                        let fv = f64::from(fd.data[row + x]);
                        dot += fv * mv;
                        m2 += mv * mv;
                    }
                    x += stride;
                }
                y += stride;
            }
            let f_scaled = if stride == 1 {
                f_norm
            } else {
                f_norm / stride as f64
            };
            dot / (f_scaled * m2.sqrt()).max(1e-9)
        };

        best_score = eval(deg, cx, cy);
        for (&dt, &da) in trans_steps.iter().zip(ang_steps.iter().cycle()) {
            let dt_proc = dt * sc / 2.0;
            for _ in 0..3 {
                let mut improved = false;
                for &(dx, dy, dd) in &[
                    (dt_proc, 0.0, 0.0),
                    (-dt_proc, 0.0, 0.0),
                    (0.0, dt_proc, 0.0),
                    (0.0, -dt_proc, 0.0),
                    (0.0, 0.0, da),
                    (0.0, 0.0, -da),
                ] {
                    let s = eval(deg + dd, cx + dx, cy + dy);
                    if s > best_score + 1e-5 {
                        best_score = s;
                        cx += dx;
                        cy += dy;
                        deg = (deg + dd).rem_euclid(360.0);
                        improved = true;
                    }
                }
                if !improved {
                    break;
                }
            }
        }
    }
    (build_affine(deg, cx, cy), best_score, deg)
}

/// Maps coarse pixel centre `(x, y)` to original pixel `(x + 0.5) * sx - 0.5`.
fn scale_xy(sx: f64, sy: f64) -> Affine {
    [sx, 0.0, 0.5 * (sx - 1.0), 0.0, sy, 0.5 * (sy - 1.0)]
}

fn angular_gap_deg(a: f64, b: f64) -> f64 {
    let d = (a - b).rem_euclid(360.0);
    d.min(360.0 - d)
}

/// `(score, sx, sy, angle_deg)` returned for one tested angle.
type AngleEval = (f64, f64, f64, f64);

fn eval_angle(
    fp_fft: &[Complex],
    f_norm: f64,
    mc: &Gray,
    n: usize,
    rot_side: usize,
    deg: f64,
) -> AngleEval {
    let rad = deg.to_radians();
    let (sin_t, cos_t) = rad.sin_cos();
    let mcx = (mc.width as f64 - 1.0) * 0.5;
    let mcy = (mc.height as f64 - 1.0) * 0.5;
    let scx = (rot_side as f64 - 1.0) * 0.5;
    let scy = (rot_side as f64 - 1.0) * 0.5;
    let mx0 = (n - rot_side) / 2;
    let my0 = (n - rot_side) / 2;

    let mut mp = vec![Complex::ZERO; n * n];
    let mut m_norm2 = 0.0f64;
    for y in 0..rot_side {
        let dy = y as f64 - scy;
        let row = (my0 + y) * n + mx0;
        for x in 0..rot_side {
            let dx = x as f64 - scx;
            let xm = cos_t * dx + sin_t * dy + mcx;
            let ym = -sin_t * dx + cos_t * dy + mcy;
            let v = f64::from(mc.sample(xm, ym, 0.0));
            if v != 0.0 {
                mp[row + x] = Complex::new(v, 0.0);
                m_norm2 += v * v;
            }
        }
    }
    let m_norm = m_norm2.sqrt();
    if m_norm < 1e-9 {
        return (0.0, 0.0, 0.0, deg);
    }

    fft2d(&mut mp, n, false);
    for (p, &f) in mp.iter_mut().zip(fp_fft) {
        *p = f.mul(p.conj());
    }
    fft2d(&mut mp, n, true);

    let (mut best_v, mut best_x, mut best_y) = (f64::MIN, 0usize, 0usize);
    for y in 0..n {
        let row = y * n;
        for x in 0..n {
            let v = mp[row + x].re;
            if v > best_v {
                best_v = v;
                best_x = x;
                best_y = y;
            }
        }
    }
    let score = best_v / (f_norm * m_norm);
    let sx = if best_x <= n / 2 {
        best_x as f64
    } else {
        best_x as f64 - n as f64
    };
    let sy = if best_y <= n / 2 {
        best_y as f64
    } else {
        best_y as f64 - n as f64
    };
    (score, sx, sy, deg)
}

fn par_eval<F>(angles: &[f64], f: F) -> Vec<AngleEval>
where
    F: Fn(f64) -> AngleEval + Sync,
{
    let n_threads = crate::gray::threads().clamp(1, angles.len().max(1));
    if n_threads <= 1 || angles.len() <= 2 {
        return angles.iter().map(|&a| f(a)).collect();
    }
    let next = std::sync::atomic::AtomicUsize::new(0);
    let mut out = vec![(0.0, 0.0, 0.0, 0.0); angles.len()];
    let f_ref = &f;
    let results: Vec<Vec<(usize, AngleEval)>> = std::thread::scope(|s| {
        let handles: Vec<_> = (0..n_threads)
            .map(|_| {
                s.spawn(|| {
                    let mut local = Vec::new();
                    loop {
                        let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        if i >= angles.len() {
                            return local;
                        }
                        local.push((i, f_ref(angles[i])));
                    }
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().unwrap_or_else(|e| std::panic::resume_unwind(e)))
            .collect()
    });
    for chunk in results {
        for (i, v) in chunk {
            out[i] = v;
        }
    }
    out
}

#[derive(Debug, Clone, Copy)]
struct Complex {
    re: f64,
    im: f64,
}

impl Complex {
    const ZERO: Self = Self { re: 0.0, im: 0.0 };

    #[inline]
    const fn new(re: f64, im: f64) -> Self {
        Self { re, im }
    }

    #[inline]
    const fn conj(self) -> Self {
        Self {
            re: self.re,
            im: -self.im,
        }
    }

    #[inline]
    fn add(self, o: Self) -> Self {
        Self {
            re: self.re + o.re,
            im: self.im + o.im,
        }
    }

    #[inline]
    fn sub(self, o: Self) -> Self {
        Self {
            re: self.re - o.re,
            im: self.im - o.im,
        }
    }

    #[inline]
    fn mul(self, o: Self) -> Self {
        Self {
            re: self.re * o.re - self.im * o.im,
            im: self.re * o.im + self.im * o.re,
        }
    }
}

/// In-place radix-2 Cooley-Tukey 1D FFT (`buf.len()` must be a power of two).
fn fft1d(buf: &mut [Complex], inverse: bool) {
    let n = buf.len();
    let mut j = 0usize;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            buf.swap(i, j);
        }
    }
    let sign = if inverse { 1.0 } else { -1.0 };
    let mut len = 2usize;
    while len <= n {
        let ang = sign * TAU / len as f64;
        let wlen = Complex::new(ang.cos(), ang.sin());
        let half = len / 2;
        for start in (0..n).step_by(len) {
            let mut w = Complex::new(1.0, 0.0);
            for k in 0..half {
                let u = buf[start + k];
                let v = buf[start + k + half].mul(w);
                buf[start + k] = u.add(v);
                buf[start + k + half] = u.sub(v);
                w = w.mul(wlen);
            }
        }
        len <<= 1;
    }
    if inverse {
        let inv = 1.0 / n as f64;
        for c in buf.iter_mut() {
            c.re *= inv;
            c.im *= inv;
        }
    }
}

/// In-place 2D FFT of an `n × n` row-major buffer (`n` a power of two).
fn fft2d(buf: &mut [Complex], n: usize, inverse: bool) {
    for y in 0..n {
        fft1d(&mut buf[y * n..(y + 1) * n], inverse);
    }
    let mut col = vec![Complex::ZERO; n];
    for x in 0..n {
        for y in 0..n {
            col[y] = buf[y * n + x];
        }
        fft1d(&mut col, inverse);
        for y in 0..n {
            buf[y * n + x] = col[y];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preprocess::Modality;
    use patina_types::Vec2;
    use patina_types::transform::apply;

    fn asymmetric_tissue(w: usize, h: usize) -> Gray {
        // An asymmetric L-shaped tissue mass with distinct interior lobes.
        Gray::from_fn(w, h, |x, y| {
            let (fx, fy) = (x as f64, y as f64);
            let mut v = 0.0f64;
            for &(cx, cy, rx, ry, amp) in &[
                (w as f64 * 0.45, h as f64 * 0.42, 34.0, 22.0, 0.9),
                (w as f64 * 0.62, h as f64 * 0.36, 18.0, 28.0, 0.7),
                (w as f64 * 0.38, h as f64 * 0.62, 16.0, 14.0, 0.8),
                (w as f64 * 0.56, h as f64 * 0.58, 10.0, 10.0, 1.0),
            ] {
                let d2 = ((fx - cx) / rx).powi(2) + ((fy - cy) / ry).powi(2);
                v += amp * (-0.5 * d2).exp();
            }
            v.min(1.0) as f32
        })
    }

    #[test]
    fn recovers_large_rotation_and_shift() {
        let f_img = asymmetric_tissue(240, 200);
        for &(deg, tx, ty) in &[(37.0f64, 14.0, -11.0), (173.0, -18.0, 9.0)] {
            let rad = deg.to_radians();
            let (s, c) = rad.sin_cos();
            let (cx, cy) = (120.0, 100.0);
            // Forward moving -> fixed: rotate by +deg around (cx,cy), then shift by (tx,ty).
            // So moving(p) = fixed(forward(p)).
            let m_img = Gray::from_fn(240, 200, |x, y| {
                let (dx, dy) = (x as f64 - cx, y as f64 - cy);
                let fx = c * dx - s * dy + cx + tx;
                let fy = s * dx + c * dy + cy + ty;
                f_img.sample(fx, fy, 0.0)
            });
            let f = Prepared {
                mask: vec![true; f_img.data.len()],
                image: f_img.clone(),
                downsample: 1.0,
                modality: Modality::Brightfield,
            };
            let m = Prepared {
                mask: vec![true; m_img.data.len()],
                image: m_img,
                downsample: 1.0,
                modality: Modality::Brightfield,
            };
            let cands = search(&f, &m);
            assert!(!cands.is_empty());
            let best = cands[0];
            // Check centre point mapping error.
            let got = apply(&best.affine, Vec2::new(cx, cy));
            let err = (got.x - (cx + tx)).hypot(got.y - (cy + ty));
            assert!(
                err < 4.0,
                "deg={deg}: recovered angle={} err={err:.2} px (score={:.3})",
                best.angle_deg,
                best.score
            );
            assert!(
                angular_gap_deg(best.angle_deg, deg) <= 2.0,
                "deg={deg}: recovered angle={}",
                best.angle_deg
            );
        }
    }
}
