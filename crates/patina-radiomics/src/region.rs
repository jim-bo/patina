use crate::Error;

/// The most voxels a region may be resampled to: 512 MB of values.
const MOST_VOXELS: f64 = 128.0 * 1024.0 * 1024.0;

/// A block of a scan and which of its voxels are inside the outline.
/// Voxels are in order of column, then row, then slice.
#[derive(Debug, Clone, PartialEq)]
pub struct Region {
    /// Columns, rows and slices.
    pub size: [usize; 3],
    /// Distance between columns, rows and slices, in mm.
    pub spacing: [f64; 3],
    /// Hounsfield units, for CT.
    pub values: Vec<f32>,
    /// Whether each voxel is inside the outline.
    pub inside: Vec<bool>,
}

impl Region {
    /// A region from its parts, if they fit together.
    pub fn new(
        size: [usize; 3],
        spacing: [f64; 3],
        values: Vec<f32>,
        inside: Vec<bool>,
    ) -> Result<Self, Error> {
        let n = size.iter().product::<usize>();
        if n == 0 || values.len() != n || inside.len() != n {
            return Err(Error(format!(
                "{} values and {} mask voxels for {size:?}",
                values.len(),
                inside.len()
            )));
        }
        if !spacing.iter().all(|s| s.is_finite() && *s > 0.0) {
            return Err(Error(format!("voxels of {spacing:?} mm")));
        }
        Ok(Self {
            size,
            spacing,
            values,
            inside,
        })
    }

    pub(crate) fn at(&self, [x, y, z]: [usize; 3]) -> usize {
        (z * self.size[1] + y) * self.size[0] + x
    }

    /// How many voxels are inside.
    pub fn count(&self) -> usize {
        self.inside.iter().filter(|i| **i).count()
    }

    /// Where each voxel inside is.
    pub(crate) fn places(&self) -> impl Iterator<Item = [usize; 3]> + '_ {
        let [w, h, _] = self.size;
        (0..self.inside.len())
            .filter(|i| self.inside[*i])
            .map(move |i| [i % w, i / w % h, i / (w * h)])
    }

    /// The values inside.
    pub fn inside_values(&self) -> impl Iterator<Item = f32> + '_ {
        let both = self.values.iter().zip(&self.inside);
        both.filter(|(_, i)| **i).map(|(v, _)| *v)
    }

    /// The same region without the voxels outside `range`.
    pub fn within(&self, [low, high]: [f64; 2]) -> Self {
        let mut out = self.clone();
        for (i, v) in out.inside.iter_mut().zip(&self.values) {
            *i &= f64::from(*v) >= low && f64::from(*v) <= high;
        }
        out
    }

    /// The region cut down to its outline and `margin_mm` around it.
    pub fn crop(&self, margin_mm: f64) -> Self {
        let mut low = self.size;
        let mut high = [0; 3];
        for p in self.places() {
            for a in 0..3 {
                low[a] = low[a].min(p[a]);
                high[a] = high[a].max(p[a] + 1);
            }
        }
        if high[0] == 0 {
            return self.clone();
        }
        for a in 0..3 {
            let m = (margin_mm / self.spacing[a]).ceil() as usize;
            low[a] = low[a].saturating_sub(m);
            high[a] = (high[a] + m).min(self.size[a]);
        }
        let size: [usize; 3] = std::array::from_fn(|a| high[a] - low[a]);
        let n = size.iter().product();
        let (mut values, mut inside) = (Vec::with_capacity(n), Vec::with_capacity(n));
        for z in low[2]..high[2] {
            for y in low[1]..high[1] {
                let row = self.at([low[0], y, z])..self.at([low[0], y, z]) + size[0];
                values.extend_from_slice(&self.values[row.clone()]);
                inside.extend_from_slice(&self.inside[row]);
            }
        }
        Self {
            size,
            spacing: self.spacing,
            values,
            inside,
        }
    }

    /// Resampled to cubes of `mm`, by linear interpolation, with IBSI's
    /// choices: the grids share their centre, the values are rounded to
    /// whole numbers as Hounsfield units are, and a voxel is inside if at
    /// least half of what it is made from is.
    pub fn resample(&self, mm: f64) -> Result<Self, Error> {
        if !(mm.is_finite() && mm > 0.0) {
            return Err(Error(format!("voxels of {mm} mm")));
        }
        let long: [f64; 3] = std::array::from_fn(|a| {
            // Less a hair, so that 100 voxels of 0.7 mm are 70 mm.
            (self.size[a] as f64 * self.spacing[a] / mm - 1e-9).ceil()
        });
        if long.iter().product::<f64>() > MOST_VOXELS {
            return Err(Error(format!(
                "too large to measure in voxels of {mm} mm: {long:?}"
            )));
        }
        let size = long.map(|n| (n as usize).max(1));
        // For each new voxel along an axis, the old one before it and how far
        // it is to the next.
        let steps: [Vec<(usize, usize, f64)>; 3] = std::array::from_fn(|a| {
            let last = self.size[a] - 1;
            let first =
                0.5 * (last as f64 * self.spacing[a] - (size[a] - 1) as f64 * mm) / self.spacing[a];
            (0..size[a])
                .map(|i| {
                    let p = (first + i as f64 * mm / self.spacing[a]).clamp(0.0, last as f64);
                    let from = (p.floor() as usize).min(last);
                    (from, (from + 1).min(last), p - from as f64)
                })
                .collect()
        });
        let n = size.iter().product();
        let (mut values, mut inside) = (Vec::with_capacity(n), Vec::with_capacity(n));
        for &(z0, z1, fz) in &steps[2] {
            for &(y0, y1, fy) in &steps[1] {
                let rows = [
                    (self.at([0, y0, z0]), (1.0 - fy) * (1.0 - fz)),
                    (self.at([0, y1, z0]), fy * (1.0 - fz)),
                    (self.at([0, y0, z1]), (1.0 - fy) * fz),
                    (self.at([0, y1, z1]), fy * fz),
                ];
                for &(x0, x1, fx) in &steps[0] {
                    let (mut v, mut m) = (0.0, 0.0);
                    for (row, w) in rows {
                        for (x, w) in [(x0, w * (1.0 - fx)), (x1, w * fx)] {
                            v += w * f64::from(self.values[row + x]);
                            m += w * f64::from(u8::from(self.inside[row + x]));
                        }
                    }
                    values.push(v.round() as f32);
                    inside.push(m >= 0.5 - 1e-9);
                }
            }
        }
        Ok(Self {
            size,
            spacing: [mm; 3],
            values,
            inside,
        })
    }
}
