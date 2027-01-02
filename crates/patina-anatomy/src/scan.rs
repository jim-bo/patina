//! Between a CT series and what the engine works on.
//!
//! The networks learnt from scans laid out one way: slices from the feet up,
//! rows from back to front, columns from the patient's left to right. A
//! series is read into that order whichever way it was acquired or stored,
//! and the outlines are put back on its own slices.

use patina_radiology::{Plane, Series, SeriesSource, Values, decode_pixels};
use rayon::prelude::*;

use crate::engine::Volume;

/// Slices fetched at the same time: most of the wait is for the network or
/// the disk.
const AT_ONCE: usize = 8;

/// Where a series' pixels go in a [`Volume`].
#[derive(Debug, Clone, PartialEq)]
pub struct Layout {
    pub size: [usize; 3],
    pub spacing: [f64; 3],
    /// Slices, rows and columns of the series.
    own: [usize; 3],
    /// Place of its first pixel, and how far on each of the next slice, the
    /// next row and the next column are.
    first: usize,
    steps: [isize; 3],
    /// Of the series' slices, rows and columns: which axis of the volume each
    /// is, and whether it runs the other way.
    axes: [(usize, bool); 3],
}

impl Layout {
    /// Of a series the networks can outline, or why it is not one.
    pub fn of(series: &Series) -> Result<Self, String> {
        if series.modality != "CT" {
            return Err(format!(
                "these networks learnt from CT, and this is a {} series",
                series.modality
            ));
        }
        if series.frames > 1 {
            return Err(
                "this series keeps many slices in one file, which Patina can't outline yet".into(),
            );
        }
        let nowhere = "the files don't say where the slices are in the patient";
        let at: Vec<f64> = series.slices.iter().filter_map(|s| s.location).collect();
        let (Some(facing), Some([row_mm, col_mm])) = (series.orientation, series.pixel_spacing)
        else {
            return Err(nowhere.into());
        };
        if at.len() != series.slices.len() || at.len() < 2 {
            return Err(nowhere.into());
        }
        let usual = series.slice_spacing.ok_or(nowhere)?;
        if let Some((k, gap)) = series.uneven().first() {
            return Err(format!(
                "slices {} and {} are {gap:.2} mm apart, and the others {usual:.2} mm. A slice \
                 may be missing, or the series holds more than one scan",
                k + 1,
                k + 2
            ));
        }
        let slice_mm = (at[at.len() - 1] - at[0]) / (at.len() - 1) as f64;

        // Which way the slices, the rows and the columns go in the patient:
        // DICOM counts towards the left, the back and the head.
        let [a, b, c, d, e, f] = facing;
        let across = [a, b, c];
        let down = [d, e, f];
        let through = [b * f - c * e, c * d - a * f, a * e - b * d];
        let ways = [through, down, across].map(|[left, back, up]| [up, -back, -left]);
        // Each goes to the direction it is nearest to.
        let mut to = [usize::MAX; 3];
        for _ in 0..3 {
            let free = (0..3)
                .filter(|i| to[*i] == usize::MAX)
                .flat_map(|i| (0..3).map(move |j| (i, j)))
                .filter(|(_, j)| !to.contains(j));
            let best =
                free.max_by(|(i, j), (k, l)| ways[*i][*j].abs().total_cmp(&ways[*k][*l].abs()));
            if let Some((i, j)) = best {
                to[i] = j;
            }
        }
        let own = [
            series.slices.len(),
            series.rows as usize,
            series.cols as usize,
        ];
        let mm = [slice_mm, row_mm, col_mm];
        let (mut size, mut spacing) = ([0; 3], [0.0; 3]);
        for i in 0..3 {
            size[to[i]] = own[i];
            spacing[to[i]] = mm[i];
        }
        let strides = [size[1] * size[2], size[2], 1];
        let (mut first, mut steps, mut axes) = (0, [0; 3], [(0, false); 3]);
        for i in 0..3 {
            let stride = strides[to[i]];
            steps[i] = stride as isize;
            axes[i] = (to[i], ways[i][to[i]] < 0.0);
            if axes[i].1 {
                first += stride * (own[i] - 1);
                steps[i] = -steps[i];
            }
        }
        Ok(Self {
            size,
            spacing,
            own,
            first,
            steps,
            axes,
        })
    }

    /// A place on the series, in mm from the volume's first corner. `slice`
    /// counts whole slices; `row` and `col` are in pixels from the corner of
    /// the picture, as outlines are drawn.
    pub fn place(&self, slice: usize, row: f64, col: f64) -> [f64; 3] {
        let mut mm = [0.0; 3];
        for ((to, back), at) in self.axes.into_iter().zip([slice as f64 + 0.5, row, col]) {
            let at = at * self.spacing[to];
            mm[to] = if back { self.long(to) - at } else { at };
        }
        mm
    }

    /// The slice, row and column of a place, the other way round. None
    /// beyond the first or the last slice, or outside the picture.
    pub fn on_slice(&self, mm: [f64; 3]) -> Option<(usize, f64, f64)> {
        let [slice, row, col] = self.axes.map(|(to, back)| {
            let at = if back { self.long(to) - mm[to] } else { mm[to] };
            at / self.spacing[to]
        });
        let inside = [slice, row, col]
            .iter()
            .zip(self.own)
            .all(|(v, n)| (0.0..=n as f64).contains(v));
        inside.then(|| ((slice as usize).min(self.own[0] - 1), row, col))
    }

    fn long(&self, axis: usize) -> f64 {
        self.size[axis] as f64 * self.spacing[axis]
    }

    /// Of one row of one slice of the series, the place of each pixel.
    fn row(&self, slice: usize, row: usize) -> impl Iterator<Item = usize> + use<> {
        let start =
            self.first as isize + slice as isize * self.steps[0] + row as isize * self.steps[1];
        let step = self.steps[2];
        (0..self.own[2] as isize).map(move |x| (start + x * step) as usize)
    }

    /// Put the slices in their places. `done` hears how many are read.
    pub fn read(
        &self,
        series: &Series,
        source: &(dyn SeriesSource + Sync),
        done: &(dyn Fn(usize) + Sync),
    ) -> Result<Volume, String> {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(AT_ONCE)
            .build()
            .map_err(|e| e.to_string())?;
        let count = std::sync::atomic::AtomicUsize::new(0);
        let planes: Result<Vec<Plane>, String> = pool.install(|| {
            (0..self.own[0])
                .into_par_iter()
                .map(|k| {
                    let plane = pollster::block_on(source.pixels(series, k))
                        .and_then(|p| decode_pixels(series, k, p))
                        .map_err(|e| e.to_string())?;
                    if [plane.height as usize, plane.width as usize] != self.own[1..] {
                        return Err(format!("slice {} is of another size", k + 1));
                    }
                    done(count.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1);
                    Ok(plane)
                })
                .collect()
        });
        let mut values = vec![0.0f32; self.size.iter().product()];
        let cols = self.own[2];
        for (k, plane) in planes?.into_iter().enumerate() {
            for y in 0..self.own[1] {
                let range = y * cols..(y + 1) * cols;
                match &plane.values {
                    Values::I16(v) => {
                        for (to, v) in self.row(k, y).zip(&v[range]) {
                            values[to] = f32::from(*v);
                        }
                    }
                    Values::F32(v) => {
                        for (to, v) in self.row(k, y).zip(&v[range]) {
                            values[to] = *v;
                        }
                    }
                }
            }
        }
        Ok(Volume {
            size: self.size,
            spacing: self.spacing,
            values,
        })
    }

    /// Turn what the engine made into the series' own slices, one after
    /// another.
    pub fn back(&self, labels: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(labels.len());
        for k in 0..self.own[0] {
            for y in 0..self.own[1] {
                out.extend(self.row(k, y).map(|at| labels[at]));
            }
        }
        out
    }
}
