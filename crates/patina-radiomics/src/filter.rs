use std::f64::consts::PI;

use crate::Region;

/// One of Laws' kernels: averaging, edges or spots.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Law {
    /// Level: a smooth average.
    L5,
    /// Edge.
    E5,
    /// Spot.
    S5,
}

impl Law {
    fn weights(self) -> [f64; 5] {
        let (w, n) = match self {
            Law::L5 => ([1.0, 4.0, 6.0, 4.0, 1.0], 70f64),
            Law::E5 => ([-1.0, -2.0, 0.0, 2.0, 1.0], 10f64),
            Law::S5 => ([-1.0, 0.0, 2.0, 0.0, -1.0], 6f64),
        };
        w.map(|v| v / n.sqrt())
    }
}

/// A filter, applied before the intensities are described. Beyond the
/// region's edge the scan is taken to be mirrored.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Filter {
    /// Laplacian of Gaussian, in 3D: blobs about `sigma_mm` wide.
    Log {
        /// Width of the Gaussian, in mm. It is cut off at four times this.
        sigma_mm: f64,
    },
    /// Laws' texture energy, in 3D: the mean size of the response over the
    /// voxels up to `energy` away along each axis.
    Laws {
        /// The kernel along columns, rows and slices.
        kernels: [Law; 3],
        /// Take the largest response over all right-angled turns.
        rotate: bool,
        /// Reach of the mean, in voxels.
        energy: usize,
    },
    /// Gabor: stripes, in each axial slice. The size of the response,
    /// averaged over directions `step_degrees` apart.
    Gabor {
        /// Width of the Gaussian, in mm.
        sigma_mm: f64,
        /// Distance between stripes, in mm.
        wavelength_mm: f64,
        /// How much narrower the Gaussian is along the stripes.
        aspect: f64,
        /// Angle between directions.
        step_degrees: f64,
    },
}

/// Where `i` falls in 0..n when the ends are mirrors (… 1 0 0 1 2 …).
fn mirror(i: i64, n: usize) -> usize {
    let n = n as i64;
    let i = i.rem_euclid(2 * n);
    (if i < n { i } else { 2 * n - 1 - i }) as usize
}

/// Convolve `v` with `kernel` along `axis`.
fn along(v: &[f64], size: [usize; 3], axis: usize, kernel: &[f64]) -> Vec<f64> {
    let stride = [1, size[0], size[0] * size[1]][axis];
    let n = size[axis];
    let reach = (kernel.len() / 2) as i64;
    let mut out = vec![0.0; v.len()];
    let mut line = vec![0.0; n + 2 * reach as usize];
    for start in (0..v.len()).filter(|i| (i / stride).is_multiple_of(n)) {
        for (k, l) in line.iter_mut().enumerate() {
            *l = v[start + mirror(k as i64 - reach, n) * stride];
        }
        for i in 0..n {
            let near = &line[i..i + kernel.len()];
            // A convolution runs the kernel backwards.
            let sum = near.iter().zip(kernel.iter().rev()).map(|(a, b)| a * b);
            out[start + i * stride] = sum.sum();
        }
    }
    out
}

impl Filter {
    /// A short name with the settings in it.
    pub fn name(&self) -> String {
        match self {
            Filter::Log { sigma_mm } => format!("log_{sigma_mm}mm"),
            Filter::Laws {
                kernels: [a, b, c],
                rotate,
                ..
            } => format!(
                "laws_{a:?}{b:?}{c:?}{}",
                if *rotate { "_rotated" } else { "" }
            )
            .to_lowercase(),
            Filter::Gabor {
                sigma_mm,
                wavelength_mm,
                ..
            } => format!("gabor_{sigma_mm}mm_{wavelength_mm}mm"),
        }
    }

    /// How far outside the outline the filter looks, in mm, for voxels of
    /// 1 mm.
    pub fn reach_mm(&self) -> f64 {
        match self {
            Filter::Log { sigma_mm } => 4.0 * sigma_mm + 1.0,
            Filter::Laws { energy, .. } => 2.0 + *energy as f64,
            Filter::Gabor {
                sigma_mm, aspect, ..
            } => 4.0 * sigma_mm * (1.0 / aspect).max(1.0) + 1.0,
        }
    }

    /// The filter's result at every voxel inside the region; 0 may stand at
    /// those outside.
    pub fn apply(&self, r: &Region) -> Vec<f32> {
        let v: Vec<f64> = r.values.iter().map(|v| f64::from(*v)).collect();
        let out = match *self {
            Filter::Log { sigma_mm } => laplacian(&v, r, sigma_mm),
            Filter::Laws {
                kernels,
                rotate,
                energy,
            } => laws(&v, r, kernels, rotate, energy),
            Filter::Gabor {
                sigma_mm,
                wavelength_mm,
                aspect,
                step_degrees,
            } => gabor(&v, r, sigma_mm, wavelength_mm, aspect, step_degrees),
        };
        out.into_iter().map(|v| v as f32).collect()
    }
}

fn laplacian(v: &[f64], r: &Region, sigma_mm: f64) -> Vec<f64> {
    // For each axis, the Gaussian and its second derivative.
    let kernels: Vec<[Vec<f64>; 2]> = r
        .spacing
        .iter()
        .map(|mm| {
            let s = sigma_mm / mm;
            let reach = (4.0 * s + 0.5).floor() as i64;
            let gauss = |x: f64| (-x * x / (2.0 * s * s)).exp() / ((2.0 * PI).sqrt() * s);
            let x = (-reach..=reach).map(|x| x as f64);
            [
                x.clone().map(gauss).collect(),
                x.map(|x| (x * x / (s * s) - 1.0) / (s * s) * gauss(x))
                    .collect(),
            ]
        })
        .collect();
    let mut out = vec![0.0; v.len()];
    for second in 0..3 {
        let mut one = v.to_vec();
        for (axis, k) in kernels.iter().enumerate() {
            one = along(&one, r.size, axis, &k[usize::from(axis == second)]);
        }
        out.iter_mut().zip(one).for_each(|(o, v)| *o += v);
    }
    out
}

fn laws(v: &[f64], r: &Region, kernels: [Law; 3], rotate: bool, energy: usize) -> Vec<f64> {
    let one = |k: [Law; 3]| {
        let mut out = v.to_vec();
        for (axis, law) in k.into_iter().enumerate() {
            out = along(&out, r.size, axis, &law.weights());
        }
        out
    };
    let mut response = if rotate {
        // Turning a kernel end to end changes at most its sign, so the
        // largest response is the largest size over the ways to order them.
        let [a, b, c] = kernels;
        let mut orders = Vec::new();
        for k in [
            [a, b, c],
            [a, c, b],
            [b, a, c],
            [b, c, a],
            [c, a, b],
            [c, b, a],
        ] {
            if !orders.contains(&k) {
                orders.push(k);
            }
        }
        let signed = kernels.contains(&Law::E5);
        let mut most = vec![f64::NEG_INFINITY; v.len()];
        for k in orders {
            for (m, v) in most.iter_mut().zip(one(k)) {
                *m = m.max(if signed { v.abs() } else { v });
            }
        }
        most
    } else {
        one(kernels)
    };
    response.iter_mut().for_each(|v| *v = v.abs());
    let mean = vec![1.0 / (2 * energy + 1) as f64; 2 * energy + 1];
    for axis in 0..3 {
        response = along(&response, r.size, axis, &mean);
    }
    response
}

fn gabor(
    v: &[f64],
    r: &Region,
    sigma_mm: f64,
    wavelength_mm: f64,
    aspect: f64,
    step_degrees: f64,
) -> Vec<f64> {
    let [w, h, _] = r.size;
    let mm = [r.spacing[0], r.spacing[1]];
    let reach = mm.map(|mm| (4.0 * sigma_mm * (1.0 / aspect).max(1.0) / mm).ceil() as i64);
    // Half a turn: the other half gives the same sizes.
    let count = (180.0 / step_degrees).round().max(1.0) as usize;
    // Every offset with, for each direction, its real and imaginary weight.
    // The response at −offset is the conjugate, so half of them will do.
    let mut offsets = Vec::new();
    for y in 0..=reach[1] {
        for x in -reach[0]..=reach[0] {
            if (y, x) < (0, 0) {
                continue;
            }
            let (px, py) = (x as f64 * mm[0], y as f64 * mm[1]);
            let weights: Vec<[f64; 2]> = (0..count)
                .map(|k| {
                    let (s, c) = (k as f64 * step_degrees).to_radians().sin_cos();
                    let (a, b) = (px * c + py * s, -px * s + py * c);
                    let g =
                        (-(a * a + aspect * aspect * b * b) / (2.0 * sigma_mm * sigma_mm)).exp();
                    let (im, re) = (2.0 * PI * a / wavelength_mm).sin_cos();
                    [g * re, g * im]
                })
                .collect();
            if weights.iter().flatten().any(|w| w.abs() > 1e-6) {
                offsets.push((x, y, weights));
            }
        }
    }
    let mut out = vec![0.0; v.len()];
    let mut sums = vec![[0.0; 2]; count];
    for [x, y, z] in r.places() {
        sums.fill([0.0; 2]);
        let get = |dx: i64, dy: i64| {
            let (x, y) = (mirror(x as i64 + dx, w), mirror(y as i64 + dy, h));
            v[r.at([x, y, z])]
        };
        for (dx, dy, weights) in &offsets {
            let a = get(*dx, *dy);
            let b = if (*dx, *dy) == (0, 0) {
                0.0
            } else {
                get(-dx, -dy)
            };
            let (plus, minus) = (a + b, a - b);
            for (s, w) in sums.iter_mut().zip(weights) {
                s[0] += plus * w[0];
                s[1] += minus * w[1];
            }
        }
        let size: f64 = sums.iter().map(|[re, im]| re.hypot(*im)).sum();
        out[r.at([x, y, z])] = size / count as f64;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mirrors_repeat_the_edge() {
        let at: Vec<usize> = (-4..7).map(|i| mirror(i, 3)).collect();
        assert_eq!(at, [2, 2, 1, 0, 0, 1, 2, 2, 1, 0, 0]);
    }

    #[test]
    fn a_flat_scan_has_no_edges() {
        let r = Region::new([9; 3], [1.0; 3], vec![40.0; 729], vec![true; 729]).unwrap();
        for law in [Law::E5, Law::S5] {
            let f = Filter::Laws {
                kernels: [law; 3],
                rotate: true,
                energy: 1,
            };
            assert!(f.apply(&r).iter().all(|v| v.abs() < 1e-4));
        }
        let log = Filter::Log { sigma_mm: 1.5 }.apply(&r);
        assert!(log.iter().all(|v| v.abs() < 0.2), "{}", log[0]);
    }
}
