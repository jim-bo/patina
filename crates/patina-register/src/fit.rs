//! Fitting transforms to point pairs: least squares for landmarks, and
//! RANSAC for feature matches with outliers.

use patina_types::Vec2;
use patina_types::transform::{Affine, IDENTITY, apply};
use serde::{Deserialize, Serialize};

/// Which family of transform to fit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Model {
    /// Translation only.
    Translation,
    /// Rotation and translation (VALIS's `EuclideanTransform`).
    Rigid,
    /// Rotation, uniform scale and translation (VALIS's default
    /// `SimilarityTransform`).
    #[default]
    Similarity,
    /// Full 2x3 affine.
    Affine,
}

impl Model {
    /// Points needed for a unique fit.
    pub fn min_points(self) -> usize {
        match self {
            Self::Translation => 1,
            Self::Rigid | Self::Similarity => 2,
            Self::Affine => 3,
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "translation" => Self::Translation,
            "rigid" => Self::Rigid,
            "similarity" => Self::Similarity,
            "affine" => Self::Affine,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Translation => "translation",
            Self::Rigid => "rigid",
            Self::Similarity => "similarity",
            Self::Affine => "affine",
        }
    }
}

/// Least-squares fit of `model` mapping `src[i]` onto `dst[i]`.
pub fn fit(model: Model, src: &[Vec2], dst: &[Vec2]) -> Option<Affine> {
    fit_weighted(model, src, dst, &vec![1.0; src.len()])
}

/// [`fit`], with each pair's squared distance counted `weights[i]` times.
fn fit_weighted(model: Model, src: &[Vec2], dst: &[Vec2], weights: &[f64]) -> Option<Affine> {
    let n = src.len().min(dst.len());
    let total: f64 = weights.iter().sum();
    if n < model.min_points() || total <= 0.0 {
        return None;
    }
    match model {
        Model::Translation => {
            let (mut tx, mut ty) = (0.0, 0.0);
            for i in 0..n {
                tx += weights[i] * (dst[i].x - src[i].x);
                ty += weights[i] * (dst[i].y - src[i].y);
            }
            Some([1.0, 0.0, tx / total, 0.0, 1.0, ty / total])
        }
        Model::Rigid | Model::Similarity => umeyama(src, dst, weights, model == Model::Similarity),
        Model::Affine => fit_affine(src, dst, weights),
    }
}

/// Umeyama (1991): the least-squares rotation, optional uniform scale and
/// translation. Reflections are not allowed.
fn umeyama(src: &[Vec2], dst: &[Vec2], weights: &[f64], with_scale: bool) -> Option<Affine> {
    let n: f64 = weights.iter().sum();
    let (mut ms, mut md) = (Vec2::new(0.0, 0.0), Vec2::new(0.0, 0.0));
    for ((s, d), w) in src.iter().zip(dst).zip(weights) {
        ms.x += w * s.x;
        ms.y += w * s.y;
        md.x += w * d.x;
        md.y += w * d.y;
    }
    ms = Vec2::new(ms.x / n, ms.y / n);
    md = Vec2::new(md.x / n, md.y / n);
    // In 2D the optimal rotation follows from two sums.
    let (mut a, mut b, mut var) = (0.0, 0.0, 0.0);
    for ((s, d), w) in src.iter().zip(dst).zip(weights) {
        let (sx, sy) = (s.x - ms.x, s.y - ms.y);
        let (dx, dy) = (d.x - md.x, d.y - md.y);
        a += w * (sx * dx + sy * dy);
        b += w * (sx * dy - sy * dx);
        var += w * (sx * sx + sy * sy);
    }
    if var < 1e-12 {
        return None;
    }
    let theta = b.atan2(a);
    let scale = if with_scale {
        (a * a + b * b).sqrt() / var
    } else {
        1.0
    };
    let (sn, cs) = theta.sin_cos();
    let (m0, m1, m3, m4) = (scale * cs, -scale * sn, scale * sn, scale * cs);
    Some([
        m0,
        m1,
        md.x - (m0 * ms.x + m1 * ms.y),
        m3,
        m4,
        md.y - (m3 * ms.x + m4 * ms.y),
    ])
}

/// Least-squares affine via the 3x3 normal equations, solved for x' and y'
/// separately.
fn fit_affine(src: &[Vec2], dst: &[Vec2], weights: &[f64]) -> Option<Affine> {
    // Centre for numerical stability.
    let n = src.len().min(dst.len()) as f64;
    let cx = src.iter().map(|p| p.x).sum::<f64>() / n;
    let cy = src.iter().map(|p| p.y).sum::<f64>() / n;
    let mut ata = [[0.0f64; 3]; 3];
    let mut atx = [0.0f64; 3];
    let mut aty = [0.0f64; 3];
    for ((s, d), w) in src.iter().zip(dst).zip(weights) {
        let r = [s.x - cx, s.y - cy, 1.0];
        for i in 0..3 {
            for j in 0..3 {
                ata[i][j] += w * r[i] * r[j];
            }
            atx[i] += w * r[i] * d.x;
            aty[i] += w * r[i] * d.y;
        }
    }
    let px = solve3(ata, atx)?;
    let py = solve3(ata, aty)?;
    // Undo the centring: x' = px0 (x - cx) + px1 (y - cy) + px2.
    Some([
        px[0],
        px[1],
        px[2] - px[0] * cx - px[1] * cy,
        py[0],
        py[1],
        py[2] - py[0] * cx - py[1] * cy,
    ])
}

/// Solve a 3x3 system by Gaussian elimination with partial pivoting.
fn solve3(mut a: [[f64; 3]; 3], mut b: [f64; 3]) -> Option<[f64; 3]> {
    for col in 0..3 {
        let piv = (col..3).max_by(|&i, &j| a[i][col].abs().total_cmp(&a[j][col].abs()))?;
        if a[piv][col].abs() < 1e-12 {
            return None;
        }
        a.swap(col, piv);
        b.swap(col, piv);
        for row in col + 1..3 {
            let f = a[row][col] / a[col][col];
            for k in col..3 {
                a[row][k] -= f * a[col][k];
            }
            b[row] -= f * b[col];
        }
    }
    let mut x = [0.0; 3];
    for row in (0..3).rev() {
        let mut s = b[row];
        for k in row + 1..3 {
            s -= a[row][k] * x[k];
        }
        x[row] = s / a[row][row];
    }
    Some(x)
}

/// Fit with the smallest sum of distances rather than of squares, by
/// reweighting: places that moved on their own (a tear, a fold) pull on it
/// far less. `noise[i]` is how exactly pair `i` is known, in the units of
/// `dst`; closer than that counts no further.
pub fn fit_robust(model: Model, src: &[Vec2], dst: &[Vec2], noise: &[f64]) -> Option<Affine> {
    let mut m = fit(model, src, dst)?;
    for _ in 0..30 {
        let weights: Vec<f64> = residuals(&m, src, dst)
            .iter()
            .zip(noise)
            .map(|(r, n)| 1.0 / r.max(*n).max(1e-6))
            .collect();
        m = fit_weighted(model, src, dst, &weights)?;
    }
    Some(m)
}

/// Distance between `apply(m, src[i])` and `dst[i]` for every pair.
pub fn residuals(m: &Affine, src: &[Vec2], dst: &[Vec2]) -> Vec<f64> {
    src.iter()
        .zip(dst)
        .map(|(s, d)| {
            let p = apply(m, *s);
            (p.x - d.x).hypot(p.y - d.y)
        })
        .collect()
}

/// Median of a list (0 when empty).
pub fn median(v: &[f64]) -> f64 {
    quantile(v, 0.5)
}

/// Quantile `q` (0..1) of a list, nearest rank (0 when empty).
pub fn quantile(v: &[f64], q: f64) -> f64 {
    let mut s: Vec<f64> = v.iter().copied().filter(|x| x.is_finite()).collect();
    if s.is_empty() {
        return 0.0;
    }
    s.sort_by(f64::total_cmp);
    s[((q * (s.len() - 1) as f64).round() as usize).min(s.len() - 1)]
}

/// A small deterministic random number generator (xorshift64*), so
/// registrations are reproducible.
#[derive(Debug, Clone)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed.max(1))
    }

    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    pub fn below(&mut self, n: usize) -> usize {
        (self.next_u64() % n.max(1) as u64) as usize
    }

    /// Uniform in [0, 1).
    pub fn unit(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }

    /// Standard normal (Box-Muller).
    pub fn normal(&mut self) -> f64 {
        let u = self.unit().max(1e-12);
        let v = self.unit();
        (-2.0 * u.ln()).sqrt() * (std::f64::consts::TAU * v).cos()
    }
}

/// RANSAC (Fischler and Bolles 1981) for `model`, with `threshold` in
/// destination units. Returns the model refitted to all inliers and the
/// inlier flags.
pub fn ransac(
    model: Model,
    src: &[Vec2],
    dst: &[Vec2],
    threshold: f64,
    iterations: usize,
    seed: u64,
) -> Option<(Affine, Vec<bool>)> {
    let n = src.len().min(dst.len());
    let k = model.min_points();
    if n < k {
        return None;
    }
    let mut rng = Rng::new(seed);
    let mut best: Option<(usize, f64, Affine)> = None;
    let mut s = Vec::with_capacity(k);
    let mut d = Vec::with_capacity(k);
    for _ in 0..iterations {
        s.clear();
        d.clear();
        let mut picked = Vec::with_capacity(k);
        while picked.len() < k {
            let i = rng.below(n);
            if !picked.contains(&i) {
                picked.push(i);
            }
        }
        for &i in &picked {
            s.push(src[i]);
            d.push(dst[i]);
        }
        let Some(m) = fit(model, &s, &d) else {
            continue;
        };
        // Reject implausible scales outright.
        let det = m[0] * m[4] - m[1] * m[3];
        if !(0.25..4.0).contains(&det.abs()) || det < 0.0 {
            continue;
        }
        let r = residuals(&m, src, dst);
        let count = r.iter().filter(|e| **e < threshold).count();
        let cost: f64 = r.iter().map(|e| e.min(threshold)).sum();
        if best
            .as_ref()
            .is_none_or(|(c, bc, _)| count > *c || (count == *c && cost < *bc))
        {
            best = Some((count, cost, m));
        }
    }
    let (_, _, mut m) = best?;
    // Refit on inliers twice (inliers can change after the first refit).
    let mut inliers = vec![false; n];
    for _ in 0..2 {
        let r = residuals(&m, src, dst);
        for (f, e) in inliers.iter_mut().zip(&r) {
            *f = *e < threshold;
        }
        let (si, di): (Vec<Vec2>, Vec<Vec2>) = src
            .iter()
            .zip(dst)
            .zip(&inliers)
            .filter(|(_, f)| **f)
            .map(|((a, b), _)| (*a, *b))
            .unzip();
        if let Some(refit) = fit(model, &si, &di) {
            m = refit;
        }
    }
    let r = residuals(&m, src, dst);
    for (f, e) in inliers.iter_mut().zip(&r) {
        *f = *e < threshold;
    }
    Some((m, inliers))
}

/// The identity, for callers that need a default.
pub const fn identity() -> Affine {
    IDENTITY
}

#[cfg(test)]
mod tests {
    use super::*;
    use patina_types::transform::similarity;

    fn pts() -> Vec<Vec2> {
        let mut r = Rng::new(7);
        (0..40)
            .map(|_| Vec2::new(r.unit() * 1000.0, r.unit() * 800.0))
            .collect()
    }

    /// A quarter of the tissue moved on its own (a tear): the fit follows
    /// the rest, where plain least squares splits the difference.
    #[test]
    fn a_robust_fit_ignores_a_torn_quarter() {
        let src = pts();
        let truth = similarity(1.0, 0.2, 40.0, -15.0);
        let dst: Vec<Vec2> = src
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let q = apply(&truth, *p);
                let torn = if i < src.len() / 4 { 60.0 } else { 0.0 };
                Vec2::new(q.x + torn, q.y)
            })
            .collect();
        let kept = src.len() / 4..src.len();
        let off = |m: &Affine| median(&residuals(m, &src[kept.clone()], &dst[kept.clone()]));
        let plain = off(&fit(Model::Similarity, &src, &dst).unwrap());
        let robust =
            off(&fit_robust(Model::Similarity, &src, &dst, &vec![0.5; src.len()]).unwrap());
        assert!(plain > 10.0 && robust < 1.0, "{plain} against {robust}");
    }

    #[test]
    fn fits_recover_known_transforms() {
        let src = pts();
        let truth = similarity(1.2, 0.3, 40.0, -15.0);
        let dst: Vec<Vec2> = src.iter().map(|p| apply(&truth, *p)).collect();
        for model in [Model::Similarity, Model::Affine] {
            let m = fit(model, &src, &dst).unwrap();
            for (a, b) in m.iter().zip(&truth) {
                assert!((a - b).abs() < 1e-6, "{model:?} {m:?}");
            }
        }
        let rigid = similarity(1.0, -0.7, 3.0, 9.0);
        let dst: Vec<Vec2> = src.iter().map(|p| apply(&rigid, *p)).collect();
        let m = fit(Model::Rigid, &src, &dst).unwrap();
        assert!(median(&residuals(&m, &src, &dst)) < 1e-6);
    }

    #[test]
    fn ransac_ignores_outliers() {
        let src = pts();
        let truth = similarity(0.9, -0.2, 100.0, 50.0);
        let mut dst: Vec<Vec2> = src.iter().map(|p| apply(&truth, *p)).collect();
        let mut r = Rng::new(3);
        for d in dst.iter_mut().take(15) {
            *d = Vec2::new(r.unit() * 1000.0, r.unit() * 1000.0);
        }
        let (m, inl) = ransac(Model::Similarity, &src, &dst, 2.0, 500, 1).unwrap();
        assert_eq!(inl.iter().filter(|f| **f).count(), 25);
        for (a, b) in m.iter().zip(&truth) {
            assert!((a - b).abs() < 1e-6);
        }
    }
}
