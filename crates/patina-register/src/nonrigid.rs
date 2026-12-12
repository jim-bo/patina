//! Dense non-rigid alignment of two processed images on the same grid.
//!
//! VALIS's default non-rigid step (`non_rigid_registrars.OpticalFlowWarper`)
//! computes a dense optical flow (OpenCV's DeepFlow) from the fixed image to
//! the rigidly aligned moving image, on processed images up to 2048 pixels,
//! and uses it as a backward displacement field. DeepFlow is a large
//! variational method from OpenCV's contrib module; this module computes the
//! same kind of field with a coarse-to-fine symmetric demons scheme
//! (Thirion 1998; Vercauteren et al. 2009) on locally normalised images:
//! a bounded update along the image gradient, a small Gaussian on each
//! update ("fluid") and on the whole field ("diffusion"), which keeps the
//! field smooth the way VALIS's Gaussian smoothing option does.

use crate::gray::Gray;

/// Settings for [`flow`].
#[derive(Debug, Clone, Copy)]
pub struct FlowOptions {
    /// Iterations at each pyramid level, finest last.
    pub iterations: usize,
    /// Gaussian sigma (pixels) applied to each update.
    pub fluid_sigma: f32,
    /// Gaussian sigma (pixels) applied to the field after each update.
    pub diffusion_sigma: f32,
    /// Smallest pyramid level side, in pixels.
    pub min_size: usize,
    /// Sigma (pixels) of the local mean and contrast used to normalise both
    /// images before matching; 0 turns it off.
    pub normalise_sigma: f32,
}

impl Default for FlowOptions {
    fn default() -> Self {
        Self {
            iterations: 60,
            fluid_sigma: 1.0,
            diffusion_sigma: 2.0,
            min_size: 24,
            normalise_sigma: 6.0,
        }
    }
}

/// A displacement field on an image grid: fixed pixel `q` corresponds to
/// moving pixel `q + (dx, dy)`.
#[derive(Debug, Clone)]
pub struct Flow {
    pub dx: Gray,
    pub dy: Gray,
}

impl Flow {
    pub fn zeros(w: usize, h: usize) -> Self {
        Self {
            dx: Gray::new(w, h, 0.0),
            dy: Gray::new(w, h, 0.0),
        }
    }

    /// Upsample to `w` x `h`, scaling the vectors with the grid.
    fn upsample(&self, w: usize, h: usize) -> Self {
        let sx = w as f32 / self.dx.width as f32;
        let sy = h as f32 / self.dx.height as f32;
        let mut dx = self.dx.resize(w, h);
        let mut dy = self.dy.resize(w, h);
        dx.data.iter_mut().for_each(|v| *v *= sx);
        dy.data.iter_mut().for_each(|v| *v *= sy);
        Self { dx, dy }
    }

    /// `moving` resampled onto the fixed grid through this flow.
    pub fn warp(&self, moving: &Gray, fill: f32) -> Gray {
        let w = self.dx.width;
        Gray::from_fn(w, self.dx.height, |x, y| {
            let i = y * w + x;
            moving.sample(
                x as f64 + f64::from(self.dx.data[i]),
                y as f64 + f64::from(self.dy.data[i]),
                fill,
            )
        })
    }
}

/// Local contrast normalisation: `(I - mean) / std` over a Gaussian window.
/// Makes nuclei in H&E optical density and in DAPI look alike, whatever
/// their absolute brightness.
pub fn local_normalise(g: &Gray, sigma: f32) -> Gray {
    normalise_with_confidence(g, sigma).0
}

/// [`local_normalise`], plus a confidence map: local contrast relative to
/// the image's typical tissue contrast, 0..1. Regions with no structure
/// (glass, or fat in a nuclear stain) get little confidence, so the field
/// there follows its neighbours instead of chasing noise.
pub fn normalise_with_confidence(g: &Gray, sigma: f32) -> (Gray, Gray) {
    if sigma <= 0.0 {
        return (g.clone(), Gray::new(g.width, g.height, 1.0));
    }
    let mean = g.blur(sigma);
    let mut d = g.clone();
    for (v, m) in d.data.iter_mut().zip(&mean.data) {
        *v -= m;
    }
    let mut sq = d.clone();
    sq.data.iter_mut().for_each(|v| *v *= *v);
    let var = sq.blur(sigma);
    // Floor the contrast at a fraction of its typical value, so glass
    // noise is not amplified into structure.
    let mut sorted: Vec<f32> = var.data.clone();
    sorted.sort_by(f32::total_cmp);
    let typical = sorted[sorted.len() / 2].max(1e-8);
    let floor = 0.25 * typical;
    let mut conf = Gray::new(g.width, g.height, 0.0);
    for ((v, s), c) in d.data.iter_mut().zip(&var.data).zip(conf.data.iter_mut()) {
        *v /= (s.max(floor)).sqrt();
        *v = v.clamp(-4.0, 4.0) / 4.0;
        *c = ((s / typical).sqrt() / 0.3).clamp(0.02, 1.0);
    }
    (d, conf)
}

/// Dense flow from `fixed` to `moving` (same size): `fixed(q) ≈ moving(q +
/// flow(q))`.
pub fn flow(fixed: &Gray, moving: &Gray, opts: FlowOptions) -> Flow {
    assert_eq!((fixed.width, fixed.height), (moving.width, moving.height));
    let (f, cf) = normalise_with_confidence(fixed, opts.normalise_sigma);
    let (m, cm) = normalise_with_confidence(moving, opts.normalise_sigma);
    // Both images must show structure for a match to mean anything.
    let mut conf = cf;
    for (a, b) in conf.data.iter_mut().zip(&cm.data) {
        *a = a.min(*b);
    }
    // Pyramids, finest first.
    let mut fp = vec![f];
    let mut mp = vec![m];
    let mut cp = vec![conf];
    while fp
        .last()
        .is_some_and(|g| g.width.min(g.height) / 2 >= opts.min_size)
    {
        let nf = fp.last().map(Gray::half).unwrap_or_else(|| unreachable!());
        let nm = mp.last().map(Gray::half).unwrap_or_else(|| unreachable!());
        let nc = cp.last().map(Gray::half).unwrap_or_else(|| unreachable!());
        fp.push(nf);
        mp.push(nm);
        cp.push(nc);
    }
    let coarsest = fp.len() - 1;
    let mut u = Flow::zeros(fp[coarsest].width, fp[coarsest].height);
    for level in (0..=coarsest).rev() {
        let (fl, ml) = (&fp[level], &mp[level]);
        if (u.dx.width, u.dx.height) != (fl.width, fl.height) {
            u = u.upsample(fl.width, fl.height);
        }
        let iters = opts.iterations + 10 * level;
        demons_level(fl, ml, &cp[level], &mut u, iters, opts);
    }
    u
}

fn demons_level(
    f: &Gray,
    m: &Gray,
    conf: &Gray,
    u: &mut Flow,
    iterations: usize,
    opts: FlowOptions,
) {
    let (w, h) = (f.width, f.height);
    let (fgx, fgy) = f.gradients();
    let (mgx, mgy) = m.gradients();
    // The intensity range is about -1..1 after normalisation; alpha bounds
    // each step to 0.5 / alpha pixels.
    let alpha2 = 1.0f32;
    let mut ux = Gray::new(w, h, 0.0);
    let mut uy = Gray::new(w, h, 0.0);
    let mut it = 0;
    for _ in 0..iterations {
        // Rows of [ux..., uy...], computed in parallel.
        let both = crate::gray::par_rows(2 * w, h, |y, row| {
            let (rx, ry) = row.split_at_mut(w);
            for x in 0..w {
                let i = y * w + x;
                let sx = x as f64 + f64::from(u.dx.data[i]);
                let sy = y as f64 + f64::from(u.dy.data[i]);
                let mw = m.sample_clamped(sx, sy);
                let diff = mw - f.data[i];
                let gx = 0.5 * (fgx.data[i] + mgx.sample_clamped(sx, sy));
                let gy = 0.5 * (fgy.data[i] + mgy.sample_clamped(sx, sy));
                let den = gx * gx + gy * gy + alpha2 * diff * diff;
                if den >= 1e-9 {
                    let c = conf.data[i];
                    rx[x] = -c * diff * gx / den;
                    ry[x] = -c * diff * gy / den;
                }
            }
        });
        for y in 0..h {
            ux.data[y * w..(y + 1) * w].copy_from_slice(&both[y * 2 * w..y * 2 * w + w]);
            uy.data[y * w..(y + 1) * w].copy_from_slice(&both[y * 2 * w + w..(y + 1) * 2 * w]);
        }
        let ux_s = ux.blur(opts.fluid_sigma);
        let uy_s = uy.blur(opts.fluid_sigma);
        for i in 0..w * h {
            u.dx.data[i] += ux_s.data[i];
            u.dy.data[i] += uy_s.data[i];
        }
        u.dx = u.dx.blur(opts.diffusion_sigma);
        u.dy = u.dy.blur(opts.diffusion_sigma);
        it += 1;
        if it % 10 == 0 || it == iterations {
            fill_low_confidence(u, conf, 8.0);
        }
    }
}

/// Normalised convolution (Knutsson and Westin 1993): where confidence is
/// low, replace the field with the confidence-weighted average of its
/// surroundings, so unstructured regions move with their neighbours.
fn fill_low_confidence(u: &mut Flow, conf: &Gray, sigma: f32) {
    let wsum = conf.blur(sigma);
    let mut cx = u.dx.clone();
    let mut cy = u.dy.clone();
    for i in 0..cx.data.len() {
        cx.data[i] *= conf.data[i];
        cy.data[i] *= conf.data[i];
    }
    let (bx, by) = (cx.blur(sigma), cy.blur(sigma));
    for i in 0..u.dx.data.len() {
        let c = conf.data[i];
        let w = wsum.data[i].max(1e-6);
        u.dx.data[i] = c * u.dx.data[i] + (1.0 - c) * bx.data[i] / w;
        u.dy.data[i] = c * u.dy.data[i] + (1.0 - c) * by.data[i] / w;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fit::Rng;

    #[test]
    fn recovers_a_smooth_shift() {
        let mut r = Rng::new(5);
        let c: Vec<(f64, f64)> = (0..300)
            .map(|_| (r.unit() * 160.0, r.unit() * 160.0))
            .collect();
        let img = Gray::from_fn(160, 160, |x, y| {
            c.iter()
                .map(|(cx, cy)| {
                    let d2 = (x as f64 - cx).powi(2) + (y as f64 - cy).powi(2);
                    (-d2 / 18.0).exp()
                })
                .sum::<f64>()
                .min(1.0) as f32
        });
        // fixed(q) = moving(q + d(q)) with a smooth d up to ~3 px.
        let d = |x: f64, y: f64| {
            (
                3.0 * (x / 160.0 * std::f64::consts::PI).sin(),
                2.0 * (y / 160.0 * std::f64::consts::PI).cos(),
            )
        };
        let fixed = img.warp(160, 160, 0.0, |x, y| {
            let (a, b) = d(x, y);
            (x + a, y + b)
        });
        let u = flow(&fixed, &img, FlowOptions::default());
        let mut err = 0.0;
        let mut n = 0.0;
        for y in 30..130 {
            for x in 30..130 {
                let (a, b) = d(x as f64, y as f64);
                let i = y * 160 + x;
                err += (f64::from(u.dx.data[i]) - a).hypot(f64::from(u.dy.data[i]) - b);
                n += 1.0;
            }
        }
        let mean = err / n;
        assert!(mean < 0.6, "mean flow error {mean}");
    }
}
