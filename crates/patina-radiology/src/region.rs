//! An outline and the scan under it as one block of voxels: what
//! `patina-radiomics` measures.

use patina_radiomics::{Feature, Region, Settings, features};

use crate::seg::{Loop, Placed, pixel_size, places};
use crate::{Error, Plane, Result, Series};

/// Slices whose distances differ by more than this share are not even: a
/// slice is missing, or the scan was made in parts.
const UNEVEN: f64 = 0.1;

fn bad(why: impl std::fmt::Display) -> Error {
    Error::Unsupported(format!("This outline can't be measured: {why}"))
}

/// What was measured of one structure.
#[derive(Debug, Clone, PartialEq)]
pub struct Measured {
    pub features: Vec<Feature>,
    /// Slices within the structure that the outline leaves out: more than 0
    /// means a structure in pieces, or one measured too small.
    pub slices_skipped: usize,
}

impl Placed {
    /// Every feature of structure `number`. `read` gives a slice's values.
    pub fn measure(
        &self,
        series: &Series,
        number: u16,
        settings: &Settings,
        read: impl FnMut(usize) -> Result<Plane>,
    ) -> Result<Measured> {
        let reach = settings
            .filters
            .iter()
            .map(|f| f.reach_mm())
            .fold(settings.voxel_mm, f64::max);
        let region = self.region(series, number, reach + settings.voxel_mm, read)?;
        Ok(Measured {
            features: features(&region, settings).map_err(bad)?,
            slices_skipped: self.slices_skipped(number),
        })
    }

    /// Slices between the first and the last with structure `number` that
    /// show none of it. In a tumour of one piece the outline skipped them,
    /// and what is measured from it is too small.
    pub fn slices_skipped(&self, number: u16) -> usize {
        let mut slices = self.slices(number);
        let Some(first) = slices.next() else { return 0 };
        let (last, more) = slices.fold((first, 0), |(_, n), k| (k, n + 1));
        last - first - more
    }

    /// Structure `number` with `margin_mm` of the scan around it. `read`
    /// gives a slice's values.
    ///
    /// The distance between slices is that between their positions, never
    /// the slice thickness. A scan with uneven slices there is refused.
    pub fn region(
        &self,
        series: &Series,
        number: u16,
        margin_mm: f64,
        mut read: impl FnMut(usize) -> Result<Plane>,
    ) -> Result<Region> {
        let [dy, dx] = pixel_size(series)?;
        let along: Vec<f64> = places(series)?.into_iter().map(|p| p.1).collect();
        let slices: Vec<usize> = self.slices(number).collect();
        let (Some(&first), Some(&last)) = (slices.first(), slices.last()) else {
            return Err(bad("the outline is empty"));
        };
        let dz = series
            .slice_spacing
            .map(f64::abs)
            .filter(|d| *d > 0.0)
            .ok_or_else(|| bad("the scan has one slice, so the outline has no depth"))?;
        let even = |k: usize| ((along[k + 1] - along[k]).abs() / dz - 1.0).abs() <= UNEVEN;
        if let Some(k) = (first..last).find(|k| !even(*k)) {
            return Err(bad(format!(
                "slices {} and {} are {:.1} mm apart where the others are {dz:.1} mm",
                k + 1,
                k + 2,
                (along[k + 1] - along[k]).abs()
            )));
        }
        // Around the outline, as far as the slices stay even.
        let more = (margin_mm / dz).ceil() as usize;
        let mut from = first;
        while from > 0 && first - from < more && even(from - 1) {
            from -= 1;
        }
        let mut to = last;
        while to + 1 < series.slices.len() && to - last < more && even(to) {
            to += 1;
        }
        let loops: Vec<Vec<Loop>> = (from..=to).map(|k| self.outlines(k, number)).collect();
        let points = || loops.iter().flatten().flatten();
        let bounds = |a: usize, long: u32, mm: f64| {
            let low = points().map(|p| p[a]).fold(f64::INFINITY, f64::min);
            let high = points().map(|p| p[a]).fold(f64::NEG_INFINITY, f64::max);
            let m = margin_mm / mm;
            let low = (low - m).floor().max(0.0) as usize;
            let high = (high + m).ceil().clamp(0.0, f64::from(long)) as usize;
            (low, high)
        };
        let (x0, x1) = bounds(0, series.cols, dx);
        let (y0, y1) = bounds(1, series.rows, dy);
        if x1 <= x0 || y1 <= y0 {
            return Err(bad("the outline lies outside the scan"));
        }
        let (w, h) = (x1 - x0, y1 - y0);
        let n = w * h * loops.len();
        let (mut values, mut inside) = (Vec::with_capacity(n), Vec::with_capacity(n));
        for (k, loops) in (from..=to).zip(&loops) {
            let plane = read(k)?;
            for y in y0..y1 {
                let cuts = crossings(loops, y as f64 + 0.5);
                for x in x0..x1 {
                    let v = plane.get(x as u32, y as u32);
                    values.push(v.ok_or_else(|| bad("a slice is smaller than the scan"))?);
                    let left = cuts.partition_point(|c| *c <= x as f64 + 0.5);
                    inside.push(left % 2 == 1);
                }
            }
        }
        Region::new([w, h, loops.len()], [dx, dy, dz], values, inside).map_err(bad)
    }
}

/// Where the edges in `loops` cross the line at height `y`, in order. A
/// point is inside if an odd number of them are to its left.
fn crossings(loops: &[Loop], y: f64) -> Vec<f64> {
    let mut out = Vec::new();
    for l in loops.iter().filter(|l| l.len() > 2) {
        for (i, a) in l.iter().enumerate() {
            let b = l[(i + 1) % l.len()];
            if (a[1] <= y) != (b[1] <= y) {
                out.push(a[0] + (y - a[1]) / (b[1] - a[1]) * (b[0] - a[0]));
            }
        }
    }
    out.sort_by(f64::total_cmp);
    out
}
