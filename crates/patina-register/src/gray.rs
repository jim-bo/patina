//! A small single-channel float image and the operations registration
//! needs: resampling, Gaussian blur, gradients, warping and statistics.

/// A row-major single-channel image.
#[derive(Debug, Clone, PartialEq)]
pub struct Gray {
    pub width: usize,
    pub height: usize,
    pub data: Vec<f32>,
}

impl Gray {
    pub fn new(width: usize, height: usize, fill: f32) -> Self {
        Self {
            width,
            height,
            data: vec![fill; width * height],
        }
    }

    pub fn from_fn(width: usize, height: usize, f: impl Fn(usize, usize) -> f32) -> Self {
        let mut data = Vec::with_capacity(width * height);
        for y in 0..height {
            for x in 0..width {
                data.push(f(x, y));
            }
        }
        Self {
            width,
            height,
            data,
        }
    }

    #[inline]
    pub fn get(&self, x: usize, y: usize) -> f32 {
        self.data[y * self.width + x]
    }

    #[inline]
    pub fn set(&mut self, x: usize, y: usize, v: f32) {
        self.data[y * self.width + x] = v;
    }

    /// The value at pixel (`x`, `y`), clamped to the edge.
    #[inline]
    pub fn get_clamped(&self, x: i64, y: i64) -> f32 {
        let x = x.clamp(0, self.width as i64 - 1) as usize;
        let y = y.clamp(0, self.height as i64 - 1) as usize;
        self.data[y * self.width + x]
    }

    /// Bilinear sample at continuous position (`x`, `y`) where pixel
    /// centres sit at integers; `fill` outside the image.
    #[inline]
    pub fn sample(&self, x: f64, y: f64, fill: f32) -> f32 {
        if !(x > -1.0 && y > -1.0 && x < self.width as f64 && y < self.height as f64) {
            return fill;
        }
        let (fx, fy) = (x.floor(), y.floor());
        let (tx, ty) = ((x - fx) as f32, (y - fy) as f32);
        let (ix, iy) = (fx as i64, fy as i64);
        let g = |x: i64, y: i64| {
            if x < 0 || y < 0 || x >= self.width as i64 || y >= self.height as i64 {
                fill
            } else {
                self.data[y as usize * self.width + x as usize]
            }
        };
        let top = g(ix, iy) * (1.0 - tx) + g(ix + 1, iy) * tx;
        let bot = g(ix, iy + 1) * (1.0 - tx) + g(ix + 1, iy + 1) * tx;
        top * (1.0 - ty) + bot * ty
    }

    /// Bilinear sample clamped to the edge.
    #[inline]
    pub fn sample_clamped(&self, x: f64, y: f64) -> f32 {
        let x = x.clamp(0.0, (self.width - 1) as f64);
        let y = y.clamp(0.0, (self.height - 1) as f64);
        self.sample(x, y, 0.0)
    }

    /// Resize to `width` x `height`, averaging over each output pixel's
    /// footprint when shrinking (no aliasing) and bilinear when growing.
    pub fn resize(&self, width: usize, height: usize) -> Gray {
        let sx = self.width as f64 / width as f64;
        let sy = self.height as f64 / height as f64;
        if sx <= 1.0 && sy <= 1.0 {
            return Gray::from_fn(width, height, |x, y| {
                self.sample_clamped((x as f64 + 0.5) * sx - 0.5, (y as f64 + 0.5) * sy - 0.5)
            });
        }
        // Box filter: blur by the scale, then sample.
        let blurred = self.blur(0.5 * sx.max(sy).max(1.0) as f32);
        Gray::from_fn(width, height, |x, y| {
            blurred.sample_clamped((x as f64 + 0.5) * sx - 0.5, (y as f64 + 0.5) * sy - 0.5)
        })
    }

    /// Shrink so the longer side is at most `max_dim`; returns the image
    /// and the scale (input pixels per output pixel).
    pub fn fit_within(&self, max_dim: usize) -> (Gray, f64) {
        let long = self.width.max(self.height);
        if long <= max_dim {
            return (self.clone(), 1.0);
        }
        let s = long as f64 / max_dim as f64;
        let w = ((self.width as f64 / s).round() as usize).max(1);
        let h = ((self.height as f64 / s).round() as usize).max(1);
        (self.resize(w, h), self.width as f64 / w as f64)
    }

    /// Separable Gaussian blur, edges clamped.
    pub fn blur(&self, sigma: f32) -> Gray {
        if sigma <= 0.05 {
            return self.clone();
        }
        let r = (sigma * 3.0).ceil() as i64;
        let k: Vec<f32> = (-r..=r)
            .map(|i| (-(i * i) as f32 / (2.0 * sigma * sigma)).exp())
            .collect();
        let sum: f32 = k.iter().sum();
        let k: Vec<f32> = k.iter().map(|v| v / sum).collect();
        let (w, h) = (self.width, self.height);
        let tmp = par_rows(w, h, |y, out| {
            let row = &self.data[y * w..(y + 1) * w];
            for (x, o) in out.iter_mut().enumerate() {
                let mut acc = 0.0;
                for (j, kv) in k.iter().enumerate() {
                    let xi = (x as i64 + j as i64 - r).clamp(0, w as i64 - 1) as usize;
                    acc += row[xi] * kv;
                }
                *o = acc;
            }
        });
        let out = par_rows(w, h, |y, dst| {
            for (j, kv) in k.iter().enumerate() {
                let yi = (y as i64 + j as i64 - r).clamp(0, h as i64 - 1) as usize;
                let src = &tmp[yi * w..(yi + 1) * w];
                for (d, s) in dst.iter_mut().zip(src) {
                    *d += s * kv;
                }
            }
        });
        Gray {
            width: w,
            height: h,
            data: out,
        }
    }

    /// Central-difference gradients (edges clamped).
    pub fn gradients(&self) -> (Gray, Gray) {
        let (w, h) = (self.width, self.height);
        let mut gx = Gray::new(w, h, 0.0);
        let mut gy = Gray::new(w, h, 0.0);
        for y in 0..h {
            for x in 0..w {
                let (xi, yi) = (x as i64, y as i64);
                gx.data[y * w + x] =
                    0.5 * (self.get_clamped(xi + 1, yi) - self.get_clamped(xi - 1, yi));
                gy.data[y * w + x] =
                    0.5 * (self.get_clamped(xi, yi + 1) - self.get_clamped(xi, yi - 1));
            }
        }
        (gx, gy)
    }

    /// Half-size image (blur then decimate), for pyramids.
    pub fn half(&self) -> Gray {
        let w = self.width.div_ceil(2).max(1);
        let h = self.height.div_ceil(2).max(1);
        self.resize(w, h)
    }

    /// Resample into a `width` x `height` grid: output pixel `q` takes this
    /// image's value at `map(q)`, or `fill` outside.
    pub fn warp(
        &self,
        width: usize,
        height: usize,
        fill: f32,
        map: impl Fn(f64, f64) -> (f64, f64),
    ) -> Gray {
        Gray::from_fn(width, height, |x, y| {
            let (sx, sy) = map(x as f64, y as f64);
            self.sample(sx, sy, fill)
        })
    }

    /// The value at percentile `q` (0 to 100) of the pixels where `mask`
    /// is set (all pixels when `mask` is `None`).
    pub fn percentile(&self, q: f64, mask: Option<&[bool]>) -> f32 {
        let mut v: Vec<f32> = match mask {
            Some(m) => self
                .data
                .iter()
                .zip(m)
                .filter(|(_, k)| **k)
                .map(|(v, _)| *v)
                .collect(),
            None => self.data.clone(),
        };
        v.retain(|x| x.is_finite());
        if v.is_empty() {
            return 0.0;
        }
        let last = v.len() - 1;
        let i = (((q / 100.0) * last as f64).round() as usize).min(last);
        let (_, x, _) = v.select_nth_unstable_by(i, f32::total_cmp);
        *x
    }

    /// Linearly map `[lo, hi]` to `[0, 1]`, clipping.
    pub fn rescale(&mut self, lo: f32, hi: f32) {
        let span = (hi - lo).max(1e-6);
        for v in &mut self.data {
            *v = ((*v - lo) / span).clamp(0.0, 1.0);
        }
    }

    pub fn mean(&self) -> f32 {
        if self.data.is_empty() {
            return 0.0;
        }
        self.data.iter().sum::<f32>() / self.data.len() as f32
    }
}

/// Threads to use for per-row work.
pub(crate) fn threads() -> usize {
    std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .min(16)
}

/// Fill a `width` x `height` buffer row by row, rows split across threads.
/// `f(y, row)` writes row `y` (starting from zeros).
pub fn par_rows(width: usize, height: usize, f: impl Fn(usize, &mut [f32]) + Sync) -> Vec<f32> {
    let mut out = vec![0.0f32; width * height];
    let n = threads();
    if n <= 1 || width * height < 65_536 || width == 0 {
        for (y, row) in out.chunks_mut(width.max(1)).enumerate() {
            f(y, row);
        }
        return out;
    }
    let band = height.div_ceil(n).max(1);
    std::thread::scope(|s| {
        for (b, chunk) in out.chunks_mut(band * width).enumerate() {
            let f = &f;
            s.spawn(move || {
                for (i, row) in chunk.chunks_mut(width).enumerate() {
                    f(b * band + i, row);
                }
            });
        }
    });
    out
}

/// Pearson correlation of two equally sized images over the pixels where
/// `mask` is set.
pub fn correlation(a: &Gray, b: &Gray, mask: Option<&[bool]>) -> f64 {
    let (mut n, mut sa, mut sb, mut saa, mut sbb, mut sab) = (0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
    for i in 0..a.data.len().min(b.data.len()) {
        if mask.is_some_and(|m| !m[i]) {
            continue;
        }
        let (x, y) = (f64::from(a.data[i]), f64::from(b.data[i]));
        n += 1.0;
        sa += x;
        sb += y;
        saa += x * x;
        sbb += y * y;
        sab += x * y;
    }
    if n < 2.0 {
        return 0.0;
    }
    let cov = sab / n - sa * sb / n / n;
    let va = saa / n - sa * sa / n / n;
    let vb = sbb / n - sb * sb / n / n;
    cov / (va * vb).sqrt().max(1e-12)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blur_keeps_mean_and_resize_keeps_scale() {
        let g = Gray::from_fn(64, 48, |x, y| ((x * 7 + y * 3) % 11) as f32);
        let b = g.blur(2.0);
        assert!((b.mean() - g.mean()).abs() < 0.05);
        let (s, k) = g.fit_within(32);
        assert_eq!((s.width, s.height), (32, 24));
        assert!((k - 2.0).abs() < 1e-9);
    }

    #[test]
    fn sample_is_exact_on_pixel_centres() {
        let g = Gray::from_fn(4, 4, |x, y| (x + 10 * y) as f32);
        assert_eq!(g.sample(2.0, 1.0, -1.0), 12.0);
        assert_eq!(g.sample(1.5, 1.0, -1.0), 11.5);
        assert_eq!(g.sample(-2.0, 1.0, -1.0), -1.0);
    }
}
