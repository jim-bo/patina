//! From KongNet's maps to nuclei with a type each.
//!
//! Follows `kongnet_instance_postproc` in TIAToolbox
//! (<https://github.com/TissueImageAnalytics/tiatoolbox>), step by step: a
//! nucleus grows from each peak of the maps of centres, over the pixels that
//! are likely to be in a nucleus, and stops at likely edges and where it
//! meets the next one. Its type is the one whose map is highest over it, on
//! average.

use std::cmp::Ordering;
use std::collections::{BinaryHeap, VecDeque};

use geo::{Coord, LineString, Simplify};

use crate::cellpose;
use crate::kongnet::MAPS;

/// What the network says of a piece of a slide: for each type, how likely
/// each pixel is to be in a nucleus, on its edge, and at its centre.
pub struct Maps {
    pub width: usize,
    pub height: usize,
    /// By type, map, row and column.
    pub values: Vec<f32>,
}

/// Where the line is drawn.
#[derive(Debug, Clone, Copy)]
pub struct Settings {
    /// How likely a centre has to be, at least.
    pub centre: f32,
    /// Pixels between two centres, more than.
    pub apart: usize,
    /// How likely a pixel has to be in a nucleus.
    pub inside: f32,
}

impl Default for Settings {
    /// As its authors have it, at 0.25 µm per pixel.
    fn default() -> Self {
        Self {
            centre: 0.5,
            apart: 11,
            inside: 0.5,
        }
    }
}

/// One nucleus. Its pixels are those with its label, which is its place in
/// the list, counted from 1.
#[derive(Debug, Clone, PartialEq)]
pub struct Nucleus {
    /// Height of its centre's peak, from 0 to 1.
    pub probability: f32,
    /// Its type, counted from 0.
    pub kind: usize,
    /// The mean over the nucleus of each type's map.
    pub kinds: Vec<f32>,
    /// `[y0, y1, x0, x1)`.
    pub bounds: [usize; 4],
    /// How many pixels it has.
    pub area: usize,
}

/// How far an outline may be from the pixels it goes round, in pixels, beyond
/// cutting their corners.
const OFF: f64 = 0.3;

/// The outline of the nucleus with this label, where whole numbers are the
/// middles of pixels. It goes through the middle of each side of the pixels at
/// its border: along the sides, stairs would make every nucleus a quarter
/// longer round than it is.
pub fn outline(labels: &[u32], width: usize, bounds: [usize; 4], label: u32) -> Vec<[f32; 2]> {
    let mut corners = cellpose::outline(labels, width, bounds, label);
    // It starts anywhere, and which points are left depends on where.
    let first = |p: &[f32; 2], q: &[f32; 2]| p[1].total_cmp(&q[1]).then(p[0].total_cmp(&q[0]));
    if let Some(i) = (0..corners.len()).min_by(|i, j| first(&corners[*i], &corners[*j])) {
        corners.rotate_left(i);
    }
    let mut line: Vec<Coord<f64>> = Vec::new();
    for (i, [ax, ay]) in corners.iter().enumerate() {
        let [bx, by] = corners[(i + 1) % corners.len()];
        let sides = (bx - ax).abs().max((by - ay).abs()) as usize;
        line.extend((0..sides).map(|k| {
            let t = (k as f64 + 0.5) / sides as f64;
            Coord {
                x: f64::from(*ax) + f64::from(bx - ax) * t - 0.5,
                y: f64::from(*ay) + f64::from(by - ay) * t - 0.5,
            }
        }));
    }
    line.extend(line.first().copied());
    let mut ring = LineString(line).simplify(OFF).0;
    ring.pop();
    ring.iter().map(|c| [c.x as f32, c.y as f32]).collect()
}

impl Maps {
    pub fn kinds(&self) -> usize {
        self.values.len() / (MAPS * self.width * self.height).max(1)
    }

    fn map(&self, kind: usize, map: usize) -> &[f32] {
        let n = self.width * self.height;
        &self.values[(kind * MAPS + map) * n..][..n]
    }

    /// The label of each pixel, 0 for none, and the nuclei.
    pub fn nuclei(&self, s: &Settings) -> (Vec<u32>, Vec<Nucleus>) {
        let (w, h, kinds) = (self.width, self.height, self.kinds());
        let n = w * h;
        let seeds = self.centres(s);
        if seeds.is_empty() {
            return (vec![0; n], Vec::new());
        }

        let mut inside = vec![false; n];
        let mut score = vec![f32::MIN; n];
        for k in 0..kinds {
            let (mask, edge) = (self.map(k, 0), self.map(k, 1));
            for i in 0..n {
                inside[i] |= mask[i] >= s.inside;
                score[i] = score[i].max(mask[i] - edge[i]);
            }
        }
        fill_holes(&mut inside, w, h);
        let mut labels = vec![0u32; n];
        for (label, (at, _)) in (1..).zip(&seeds) {
            inside[*at] = true;
            labels[*at] = label;
        }
        grow(&mut labels, &inside, &score, w, h);

        let empty = [h, 0, w, 0];
        let mut found = vec![(empty, 0usize, vec![0f64; kinds]); seeds.len()];
        for (i, label) in labels.iter().enumerate().filter(|(_, l)| **l > 0) {
            let (b, area, sums) = &mut found[*label as usize - 1];
            let (y, x) = (i / w, i % w);
            *b = [b[0].min(y), b[1].max(y + 1), b[2].min(x), b[3].max(x + 1)];
            *area += 1;
            for (k, sum) in sums.iter_mut().enumerate() {
                *sum += f64::from(self.map(k, 0)[i]);
            }
        }
        let nuclei = found
            .into_iter()
            .zip(seeds)
            .map(|((bounds, area, sums), (_, probability))| {
                let kinds: Vec<f32> = sums.iter().map(|s| (s / area as f64) as f32).collect();
                let mut kind = 0;
                for (k, v) in kinds.iter().enumerate() {
                    if *v > kinds[kind] {
                        kind = k;
                    }
                }
                Nucleus {
                    probability,
                    kind,
                    kinds,
                    bounds,
                    area,
                }
            })
            .collect();
        (labels, nuclei)
    }

    /// Where the maps of centres peak and how high, in reading order. Of
    /// peaks too near each other, of one type or of two, the highest stays.
    fn centres(&self, s: &Settings) -> Vec<(usize, f32)> {
        let (w, h) = (self.width, self.height);
        let mut peaks = vec![0f32; w * h];
        for k in 0..self.kinds() {
            let map = self.map(k, 2);
            let around = highest_around(map, w, h, s.apart);
            for (i, v) in map.iter().enumerate() {
                if *v > s.centre && *v == around[i] {
                    peaks[i] = peaks[i].max(*v);
                }
            }
        }
        let around = highest_around(&peaks, w, h, s.apart);
        let mut kept: Vec<(usize, f32)> = Vec::new();
        for (i, v) in peaks.iter().enumerate() {
            // Two as high as each other: the first is enough.
            let near = |at: usize| {
                (i / w).abs_diff(at / w) < s.apart && (i % w).abs_diff(at % w) < s.apart
            };
            let recent = kept
                .iter()
                .rev()
                .take_while(|(at, _)| i / w - at / w < s.apart);
            if *v > 0.0 && *v == around[i] && !recent.into_iter().any(|(at, p)| p == v && near(*at))
            {
                kept.push((i, *v));
            }
        }
        kept
    }
}

/// The highest value within `reach` pixels, up, down and to the sides.
fn highest_around(map: &[f32], w: usize, h: usize, reach: usize) -> Vec<f32> {
    // The highest of each run of a line: a queue of those still in reach,
    // falling.
    let line = |get: &dyn Fn(usize) -> f32, n: usize, set: &mut dyn FnMut(usize, f32)| {
        let mut queue: VecDeque<(usize, f32)> = VecDeque::new();
        for i in 0..n + reach {
            if i < n {
                let v = get(i);
                while queue.back().is_some_and(|b| b.1 <= v) {
                    queue.pop_back();
                }
                queue.push_back((i, v));
            }
            if i >= reach {
                let at = i - reach;
                while queue.front().is_some_and(|f| f.0 + reach < at) {
                    queue.pop_front();
                }
                set(at, queue.front().map_or(f32::MIN, |f| f.1));
            }
        }
    };
    let mut across = vec![0f32; w * h];
    for y in 0..h {
        line(&|x| map[y * w + x], w, &mut |x, v| across[y * w + x] = v);
    }
    let mut out = vec![0f32; w * h];
    for x in 0..w {
        line(&|y| across[y * w + x], h, &mut |y, v| out[y * w + x] = v);
    }
    out
}

/// The pixels above, left, right and below of `i`.
fn beside(i: usize, w: usize, h: usize) -> impl Iterator<Item = usize> {
    let (y, x) = (i / w, i % w);
    [
        (y > 0).then(|| i - w),
        (x > 0).then(|| i - 1),
        (x + 1 < w).then_some(i + 1),
        (y + 1 < h).then_some(i + w),
    ]
    .into_iter()
    .flatten()
}

/// Add the pixels that no way leads to from the border.
fn fill_holes(inside: &mut [bool], w: usize, h: usize) {
    let border =
        (0..w * h).filter(|i| i / w == 0 || i / w == h - 1 || i % w == 0 || i % w == w - 1);
    let mut open: Vec<usize> = border.filter(|i| !inside[*i]).collect();
    let mut outside = vec![false; w * h];
    for i in &open {
        outside[*i] = true;
    }
    while let Some(i) = open.pop() {
        for j in beside(i, w, h) {
            if !inside[j] && !outside[j] {
                outside[j] = true;
                open.push(j);
            }
        }
    }
    for (i, o) in inside.iter_mut().zip(&outside) {
        *i = !o;
    }
}

/// A pixel waiting for its turn: the highest score first, and of two as high
/// the one that waited longest.
struct Next {
    score: f32,
    age: usize,
    at: usize,
}

impl Ord for Next {
    fn cmp(&self, other: &Self) -> Ordering {
        let score = self.score.total_cmp(&other.score);
        score.then(other.age.cmp(&self.age))
    }
}

impl PartialOrd for Next {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for Next {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for Next {}

/// Watershed by flooding from the labelled pixels, as scikit-image does it.
fn grow(labels: &mut [u32], inside: &[bool], score: &[f32], w: usize, h: usize) {
    let seeds = labels.iter().enumerate().filter(|(_, l)| **l > 0);
    let mut heap: BinaryHeap<Next> = seeds
        .map(|(at, _)| Next {
            score: score[at],
            age: 0,
            at,
        })
        .collect();
    let mut age = 0;
    while let Some(next) = heap.pop() {
        for at in beside(next.at, w, h) {
            if inside[at] && labels[at] == 0 {
                age += 1;
                labels[at] = labels[next.at];
                let score = score[at];
                heap.push(Next { score, age, at });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use patina_core::detection::{ring_area, ring_perimeter};

    use super::*;

    /// Discs of `(kind, x, y, radius, how likely)`, on a map of 80 x 60.
    fn discs(kinds: usize, list: &[(usize, f32, f32, f32, f32)]) -> Maps {
        let (width, height) = (80, 60);
        let n = width * height;
        let mut values = vec![0f32; kinds * MAPS * n];
        for (kind, cx, cy, r, p) in list {
            for i in 0..n {
                let d = ((i % width) as f32 - cx).hypot((i / width) as f32 - cy);
                let mut put = |map: usize, v: f32| {
                    let at = &mut values[(kind * MAPS + map) * n + i];
                    *at = at.max(v);
                };
                if d <= *r {
                    put(0, *p);
                    put(1, if d > r - 1.5 { 0.9 } else { 0.0 });
                    put(2, p * (1.0 - d / 10.0).max(0.0));
                }
            }
        }
        Maps {
            width,
            height,
            values,
        }
    }

    #[test]
    fn nuclei_that_touch_are_two_and_each_has_its_type() {
        let maps = discs(3, &[(0, 20.0, 30.0, 9.4, 0.9), (2, 38.0, 30.0, 9.4, 0.8)]);
        let (labels, nuclei) = maps.nuclei(&Settings::default());
        assert_eq!(nuclei.iter().map(|n| n.kind).collect::<Vec<_>>(), [0, 2]);
        assert!((nuclei[1].probability - 0.8).abs() < 1e-6);
        assert_eq!(nuclei[0].kinds[1], 0.0);
        for (label, x) in [(1, 20), (2, 38)] {
            let area = labels.iter().filter(|l| **l == label).count();
            assert!((255..290).contains(&area), "{area}");
            assert_eq!(labels[30 * 80 + x], label);
        }
        assert_eq!(nuclei[0].bounds[..2], [21, 40]);
        // Its outline is as large, and as long round, as the disc.
        let ring = outline(&labels, 80, nuclei[0].bounds, 1);
        assert!(ring.len() < 40, "{}", ring.len());
        let [area, round] = [ring_area(&ring), ring_perimeter(&ring)];
        let r = (nuclei[0].area as f64 / std::f64::consts::PI).sqrt();
        assert!((area / nuclei[0].area as f64 - 1.0).abs() < 0.03, "{area}");
        assert!(
            (round / (std::f64::consts::TAU * r) - 1.0).abs() < 0.06,
            "{round}"
        );
    }

    #[test]
    fn one_nucleus_two_types_claim_is_found_once() {
        let maps = discs(2, &[(0, 30.0, 30.0, 9.0, 0.6), (1, 33.0, 31.0, 9.0, 0.9)]);
        let (_, nuclei) = maps.nuclei(&Settings::default());
        assert_eq!(nuclei.len(), 1);
        assert_eq!(nuclei[0].kind, 1);
    }

    #[test]
    fn a_hole_is_filled_and_nothing_gives_nothing() {
        let mut maps = discs(1, &[(0, 30.0, 30.0, 9.0, 0.9)]);
        maps.values[27 * 80 + 30] = 0.0;
        let (labels, nuclei) = maps.nuclei(&Settings::default());
        assert_eq!((nuclei.len(), labels[27 * 80 + 30]), (1, 1));
        maps.values.fill(0.1);
        assert!(maps.nuclei(&Settings::default()).1.is_empty());
    }
}
