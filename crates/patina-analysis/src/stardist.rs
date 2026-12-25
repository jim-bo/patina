//! StarDist post-processing: star-convex polygons from the network's
//! object probabilities and ray distances, then non-maximum suppression.
//!
//! This follows the `stardist` Python package (0.9): candidates are grid
//! points whose probability is above the threshold (ignoring `b` grid
//! points at the border), sorted by probability; each becomes a polygon of
//! `n_rays` vertices at angles `2πk/n`; a candidate is dropped when its
//! overlap with a kept, more probable polygon (intersection over the
//! smaller area) is above the NMS threshold.

use std::collections::HashMap;

use geo::{Area, BooleanOps, Coord, LineString, Polygon};

/// One candidate object in tile pixels.
#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    /// Centre `[x, y]` in tile pixels (full resolution).
    pub point: [f32; 2],
    pub prob: f32,
    /// Ray lengths in tile pixels.
    pub dist: Vec<f32>,
}

impl Candidate {
    /// The polygon `[x, y]` vertices, as `stardist.geometry.dist_to_coord`.
    pub fn polygon(&self) -> Vec<[f32; 2]> {
        let n = self.dist.len();
        self.dist
            .iter()
            .enumerate()
            .map(|(k, &d)| {
                let phi = 2.0 * std::f32::consts::PI * k as f32 / n as f32;
                [self.point[0] + d * phi.cos(), self.point[1] + d * phi.sin()]
            })
            .collect()
    }

    /// The longest ray.
    pub fn radius(&self) -> f32 {
        self.dist.iter().copied().fold(0.0, f32::max)
    }
}

/// Candidates from `prob` (`gh` x `gw`) and `dist` (`gh` x `gw` x
/// `n_rays`), most probable first. `grid` is the network's output stride.
#[allow(clippy::too_many_arguments)]
pub fn candidates(
    prob: &[f32],
    dist: &[f32],
    gh: usize,
    gw: usize,
    n_rays: usize,
    grid: [usize; 2],
    threshold: f32,
    border: usize,
) -> Vec<Candidate> {
    let mut out = Vec::new();
    for y in border..gh.saturating_sub(border) {
        for x in border..gw.saturating_sub(border) {
            let i = y * gw + x;
            let p = prob[i];
            if p > threshold {
                let d = dist[i * n_rays..(i + 1) * n_rays]
                    .iter()
                    .map(|&v| v.max(1e-3))
                    .collect();
                out.push(Candidate {
                    point: [(x * grid[1]) as f32, (y * grid[0]) as f32],
                    prob: p,
                    dist: d,
                });
            }
        }
    }
    // Stable sort, highest first; ties keep raster order like numpy's
    // argsort()[::-1] would reverse them, which only matters for exact
    // ties.
    out.sort_by(|a, b| b.prob.total_cmp(&a.prob));
    out
}

fn to_geo(p: &[[f32; 2]]) -> Polygon<f64> {
    let mut ring: Vec<Coord<f64>> = p
        .iter()
        .map(|v| Coord {
            x: f64::from(v[0]),
            y: f64::from(v[1]),
        })
        .collect();
    if let Some(f) = ring.first().copied() {
        ring.push(f);
    }
    Polygon::new(LineString(ring), vec![])
}

/// Indices of the objects to keep, from `polys` sorted most probable
/// first. Two polygons overlap by their intersection area over the smaller
/// polygon's area.
pub fn nms<P: AsRef<[[f32; 2]]>>(polys: &[P], threshold: f32) -> Vec<usize> {
    let n = polys.len();
    if n == 0 {
        return Vec::new();
    }
    let bbox: Vec<[f32; 4]> = polys.iter().map(|p| bounds(p.as_ref())).collect();
    let cell = bbox
        .iter()
        .map(|b| (b[2] - b[0]).max(b[3] - b[1]))
        .fold(1.0f32, f32::max);
    let key = |b: &[f32; 4]| {
        (
            ((b[0] + b[2]) / 2.0 / cell).floor() as i32,
            ((b[1] + b[3]) / 2.0 / cell).floor() as i32,
        )
    };
    let mut grid: HashMap<(i32, i32), Vec<usize>> = HashMap::new();
    for (i, b) in bbox.iter().enumerate() {
        grid.entry(key(b)).or_default().push(i);
    }
    let geo: Vec<Polygon<f64>> = polys.iter().map(|p| to_geo(p.as_ref())).collect();
    let areas: Vec<f64> = geo.iter().map(|p| p.unsigned_area()).collect();
    let mut suppressed = vec![false; n];
    let mut kept = Vec::new();
    for i in 0..n {
        if suppressed[i] {
            continue;
        }
        kept.push(i);
        let (gx, gy) = key(&bbox[i]);
        for dy in -1..=1 {
            for dx in -1..=1 {
                let Some(list) = grid.get(&(gx + dx, gy + dy)) else {
                    continue;
                };
                for &j in list {
                    if j <= i || suppressed[j] || !overlaps(&bbox[i], &bbox[j]) {
                        continue;
                    }
                    let small = areas[i].min(areas[j]);
                    if small <= 0.0 {
                        suppressed[j] = true;
                        continue;
                    }
                    let inter = geo[i].intersection(&geo[j]).unsigned_area();
                    if inter / (small + 1e-10) > f64::from(threshold) {
                        suppressed[j] = true;
                    }
                }
            }
        }
    }
    kept
}

fn bounds(p: &[[f32; 2]]) -> [f32; 4] {
    let mut b = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
    for v in p {
        b[0] = b[0].min(v[0]);
        b[1] = b[1].min(v[1]);
        b[2] = b[2].max(v[0]);
        b[3] = b[3].max(v[1]);
    }
    b
}

fn overlaps(a: &[f32; 4], b: &[f32; 4]) -> bool {
    a[0] <= b[2] && a[2] >= b[0] && a[1] <= b[3] && a[3] >= b[1]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rays_go_right_then_down() {
        let c = Candidate {
            point: [10.0, 20.0],
            prob: 0.9,
            dist: vec![2.0; 4],
        };
        let p = c.polygon();
        assert!((p[0][0] - 12.0).abs() < 1e-5 && (p[0][1] - 20.0).abs() < 1e-5);
        // k = 1 is +90°: +y, which is down in image rows.
        assert!((p[1][0] - 10.0).abs() < 1e-5 && (p[1][1] - 22.0).abs() < 1e-5);
    }

    #[test]
    fn candidates_sorted_and_border_skipped() {
        let (gh, gw, n) = (6, 6, 4);
        let mut prob = vec![0.0; gh * gw];
        prob[2 * gw + 2] = 0.7;
        prob[3 * gw + 3] = 0.9;
        prob[0] = 0.99; // border
        let dist = vec![3.0; gh * gw * n];
        let c = candidates(&prob, &dist, gh, gw, n, [2, 2], 0.5, 2);
        assert_eq!(c.len(), 2);
        assert_eq!(c[0].point, [6.0, 6.0]);
        assert_eq!(c[1].prob, 0.7);
    }

    #[test]
    fn nms_drops_overlapping_keeps_apart() {
        let sq = |x: f32, s: f32| vec![[x, 0.0], [x + s, 0.0], [x + s, s], [x, s]];
        let polys = vec![sq(0.0, 10.0), sq(1.0, 10.0), sq(30.0, 10.0), sq(8.0, 10.0)];
        // 1 overlaps 0 by 90%: dropped. 3 overlaps 0 by 20%: kept.
        assert_eq!(nms(&polys, 0.3), vec![0, 2, 3]);
        // Small inside large: overlap is 1 against the smaller area.
        let polys = vec![sq(0.0, 20.0), sq(5.0, 4.0)];
        assert_eq!(nms(&polys, 0.5), vec![0]);
    }
}
