//! Where a place on one CT is on another CT of the same patient.
//!
//! Both scans are averaged to voxels of 3 mm. The earlier one is laid on the
//! later one: first along the body, then moved, turned, stretched and sheared
//! as a whole (an affine map) until the two agree, on coarser copies first.
//! The surroundings of the place are then moved a little further by
//! themselves, which takes up most of the breath and the bending that one map
//! for the whole body leaves.
//!
//! The result is a place to look at, not an outline: it says nothing of
//! whether the lesion is still there or how large it is now.

use rayon::prelude::*;

use crate::engine::Volume;

/// Voxel size the scans are compared at, in mm.
const GRID: f64 = 3.0;
/// Coarser copies above it, each half as fine as the one before.
const COARSER: usize = 3;
/// Attenuation outside this says nothing more of where things are.
const RANGE: (f32, f32) = (-1000.0, 500.0);
/// Below this is air, table padding and lung: HU.
const BODY: f32 = -500.0;
/// The surroundings compared: this far beyond the outline's own radius.
const AROUND: f64 = 36.0;
/// How far the surroundings may move by themselves, in mm.
const REACH: f64 = 24.0;
/// The least of the earlier scan's body, or of the later one's, that has to
/// be on the other, as a share of the smaller.
const LEAST_SHARED: f64 = 0.25;
/// How alike (correlation) the scans must be as a whole, once laid on each
/// other, for a place to be offered. Pairs of one patient reached 0.87 or
/// more; most pairs of different patients, or of chest and abdomen, less.
pub const LEAST_ALIKE: f64 = 0.85;
/// Below this the surroundings of a place look different on the two scans, and
/// the person is told. It happens on good pairs, so nothing is refused for it.
pub const SURE: f64 = 0.6;

/// Slice, row and column direction in mm from the volume's first corner.
pub type Point = [f64; 3];
type Mat = [[f64; 3]; 3];

/// A scan at one voxel size.
struct Level {
    size: [usize; 3],
    mm: f64,
    v: Vec<f32>,
}

/// A scan made small for comparing.
pub struct Small {
    /// Finest first.
    levels: Vec<Level>,
    /// In mm.
    extent: Point,
}

impl Small {
    pub fn of(volume: &Volume) -> Self {
        let extent: Point = std::array::from_fn(|i| volume.size[i] as f64 * volume.spacing[i]);
        let mut levels = vec![shrink(volume)];
        for _ in 0..COARSER {
            let next = halve(&levels[levels.len() - 1]);
            levels.push(next);
        }
        Self { levels, extent }
    }
}

/// For each new voxel of [`GRID`] along an axis, the old ones it covers and
/// by how much.
fn covers(n: usize, mm: f64) -> Vec<Vec<(usize, f32)>> {
    let count = ((n as f64 * mm) / GRID).ceil().max(1.0) as usize;
    (0..count)
        .map(|j| {
            let (a, b) = (j as f64 * GRID, (j + 1) as f64 * GRID);
            let first = (a / mm) as usize;
            let mut all: Vec<(usize, f32)> = (first..n)
                .take_while(|i| (*i as f64) * mm < b)
                .map(|i| {
                    let lap = ((i + 1) as f64 * mm).min(b) - (i as f64 * mm).max(a);
                    (i, lap as f32)
                })
                .filter(|x| x.1 > 0.0)
                .collect();
            if all.is_empty() {
                all.push((n - 1, 1.0));
            }
            let sum: f32 = all.iter().map(|x| x.1).sum();
            all.iter_mut().for_each(|x| x.1 /= sum);
            all
        })
        .collect()
}

fn shrink(volume: &Volume) -> Level {
    let [_, h, w] = volume.size;
    let [zs, ys, xs] = std::array::from_fn(|i| covers(volume.size[i], volume.spacing[i]));
    let size = [zs.len(), ys.len(), xs.len()];
    let mut v = vec![0.0f32; size.iter().product()];
    v.par_chunks_mut(size[1] * size[2])
        .zip(&zs)
        .for_each(|(out, zs)| {
            for (row, ys) in out.chunks_mut(size[2]).zip(&ys) {
                for &(z, a) in zs {
                    for &(y, b) in ys {
                        let from = &volume.values[(z * h + y) * w..][..w];
                        for (to, xs) in row.iter_mut().zip(&xs) {
                            for &(x, c) in xs {
                                *to += a * b * c * from[x].clamp(RANGE.0, RANGE.1);
                            }
                        }
                    }
                }
            }
        });
    Level { size, mm: GRID, v }
}

fn halve(l: &Level) -> Level {
    let size = l.size.map(|n| n.div_ceil(2));
    let mut v = vec![0.0f32; size.iter().product()];
    v.par_chunks_mut(size[1] * size[2])
        .enumerate()
        .for_each(|(z, out)| {
            for (i, to) in out.iter_mut().enumerate() {
                let (y, x) = (i / size[2], i % size[2]);
                let (mut sum, mut n) = (0.0, 0.0);
                for a in 2 * z..(2 * z + 2).min(l.size[0]) {
                    for b in 2 * y..(2 * y + 2).min(l.size[1]) {
                        for c in 2 * x..(2 * x + 2).min(l.size[2]) {
                            sum += l.v[l.at(a, b, c)];
                            n += 1.0;
                        }
                    }
                }
                *to = sum / n;
            }
        });
    Level {
        size,
        mm: l.mm * 2.0,
        v,
    }
}

impl Level {
    fn at(&self, z: usize, y: usize, x: usize) -> usize {
        (z * self.size[1] + y) * self.size[2] + x
    }

    /// The middle of a voxel, in mm.
    fn middle(&self, z: usize, y: usize, x: usize) -> Point {
        [z, y, x].map(|i| (i as f64 + 0.5) * self.mm)
    }

    /// The value at `p` and how it changes for each mm, or None outside.
    fn look(&self, p: Point) -> Option<(f32, [f32; 3])> {
        let (mut i, mut f) = ([0usize; 3], [0f32; 3]);
        for k in 0..3 {
            let at = p[k] / self.mm - 0.5;
            if self.size[k] < 2 || at < 0.0 || at > (self.size[k] - 1) as f64 {
                return None;
            }
            i[k] = (at as usize).min(self.size[k] - 2);
            f[k] = (at - i[k] as f64) as f32;
        }
        let (a, b) = (self.at(i[0], i[1], i[2]), self.size[2]);
        let c = b * self.size[1];
        let v = |o: usize| (self.v[a + o], self.v[a + o + 1]);
        // Along columns, then rows, then slices.
        let mix = |(p, q): (f32, f32), t: f32| p + (q - p) * t;
        let corners = [v(0), v(b), v(c), v(c + b)];
        let [e, g, h, j] = corners.map(|x| mix(x, f[2]));
        let dx = corners.map(|(p, q)| q - p);
        let (m, n) = (mix((e, g), f[1]), mix((h, j), f[1]));
        let slope = [
            n - m,
            mix((g - e, j - h), f[0]),
            mix((mix((dx[0], dx[1]), f[1]), mix((dx[2], dx[3]), f[1])), f[0]),
        ];
        Some((mix((m, n), f[0]), slope.map(|s| s / self.mm as f32)))
    }
}

/// From the earlier scan to the later one.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Map {
    about: Point,
    to: Point,
    turn: Mat,
}

impl Map {
    fn of(&self, p: Point) -> Point {
        let d: Point = std::array::from_fn(|i| p[i] - self.about[i]);
        std::array::from_fn(|i| self.to[i] + (0..3).map(|j| self.turn[i][j] * d[j]).sum::<f64>())
    }
}

fn add<const N: usize>(mut a: [f64; N], b: [f64; N]) -> [f64; N] {
    a.iter_mut().zip(b).for_each(|(a, b)| *a += b);
    a
}

/// From n and the sums of a, b, aa, bb and ab.
fn correlation([n, a, b, aa, bb, ab, _]: [f64; 7]) -> f64 {
    let (va, vb) = (aa - a * a / n, bb - b * b / n);
    if n < 1.0 || va <= 1e-6 || vb <= 1e-6 {
        return 0.0;
    }
    (ab - a * b / n) / (va * vb).sqrt()
}

/// Which part of the earlier scan is compared.
#[derive(Clone, Copy)]
enum Part {
    /// The patient, everywhere.
    Body,
    /// Everything this near a place.
    Near(Point, f64),
}

impl Part {
    /// The voxels to go over, as a range on each axis.
    fn bounds(self, l: &Level) -> [std::ops::Range<usize>; 3] {
        std::array::from_fn(|k| match self {
            Self::Body => 0..l.size[k],
            Self::Near(c, r) => {
                let low = ((c[k] - r) / l.mm).floor().max(0.0) as usize;
                let high = ((c[k] + r) / l.mm).ceil().max(0.0) as usize;
                low.min(l.size[k])..high.min(l.size[k])
            }
        })
    }

    fn has(self, p: Point) -> bool {
        match self {
            Self::Body => true,
            Self::Near(c, r) => (0..3).map(|k| (p[k] - c[k]).powi(2)).sum::<f64>() <= r * r,
        }
    }
}

/// Go over the voxels of `part` that lie on both scans.
fn over<const N: usize>(
    a: &Level,
    b: &Level,
    map: &Map,
    part: Part,
    each: impl Fn(&mut [f64; N], Point, f32, f32, [f32; 3]) + Sync,
) -> [f64; N] {
    let [zs, ys, xs] = part.bounds(a);
    zs.into_par_iter()
        .map(|z| {
            let mut sum = [0.0; N];
            for y in ys.clone() {
                for x in xs.clone() {
                    let p = a.middle(z, y, x);
                    if !part.has(p) {
                        continue;
                    }
                    let Some((v, slope)) = b.look(map.of(p)) else {
                        continue;
                    };
                    let u = a.v[a.at(z, y, x)];
                    // Air on both says nothing.
                    if u > -950.0 || v > -950.0 {
                        each(&mut sum, p, u, v, slope);
                    }
                }
            }
            sum
        })
        .reduce(|| [0.0; N], add)
}

/// How alike the scans are where they overlap, and how much of the patient
/// is there (mm³).
fn alike(a: &Level, b: &Level, map: &Map, part: Part) -> (f64, f64) {
    let s: [f64; 7] = over(a, b, map, part, |s, _, u, v, _| {
        let in_body = f64::from(u8::from(u > BODY));
        let (u, v) = (f64::from(u) / 100.0, f64::from(v) / 100.0);
        *s = add(*s, [1.0, u, v, u * u, v * v, u * v, in_body]);
    });
    (correlation(s), s[6] * a.mm.powi(3))
}

const UNKNOWNS: usize = 12;
/// The normal equations of 12 unknowns (half a matrix, a vector), then the
/// error and the weight.
const TERMS: usize = UNKNOWNS * (UNKNOWNS + 1) / 2 + UNKNOWNS + 2;
/// What a turn or a stretch is counted in, so that it weighs like 1 mm.
const LEVER: f64 = 100.0;

/// Move `map` until the scans agree best, by weighted least squares
/// (Gauss-Newton). Places that differ much, such as the table, a lesion that
/// grew, bowel gas, count for little. `free`: how many unknowns, 3 to move
/// only or 12.
fn improve(a: &Level, b: &Level, map: &mut Map, part: Part, free: usize, rounds: usize) {
    for _ in 0..rounds {
        // How far apart values that belong together still are.
        let [n, off] = over(a, b, map, part, |s: &mut [f64; 2], _, u, v, _| {
            *s = add(*s, [1.0, f64::from((u - v).abs())]);
        });
        if n < 50.0 {
            return;
        }
        let scale = (off / n).max(10.0);
        let sums: [f64; TERMS] = over(a, b, map, part, |s, p, u, v, slope| {
            let e = f64::from(u - v) / scale;
            let w = 1.0 / (1.0 + e * e).powi(2);
            let mut j = [0.0; UNKNOWNS];
            for i in 0..3 {
                let g = f64::from(slope[i]) / scale;
                j[i] = g;
                for k in 0..3 {
                    j[3 + 3 * i + k] = g * (p[k] - map.about[k]) / LEVER;
                }
            }
            let mut at = 0;
            for r in 0..free {
                for c in 0..=r {
                    s[at] += w * j[r] * j[c];
                    at += 1;
                }
            }
            for r in 0..free {
                s[at + r] += w * j[r] * e;
            }
        });
        let mut m = vec![vec![0.0; free + 1]; free];
        let mut at = 0;
        for r in 0..free {
            for c in 0..=r {
                m[r][c] = sums[at];
                m[c][r] = sums[at];
                at += 1;
            }
        }
        for r in 0..free {
            m[r][r] *= 1.001;
            m[r][free] = sums[at + r];
        }
        let Some(step) = solve(m) else { return };
        // A step longer than a voxel or two leaves where the slopes hold.
        let long = step.iter().map(|s| s.abs()).fold(0.0, f64::max);
        let cut = (2.0 * a.mm / long).min(1.0);
        for i in 0..3 {
            map.to[i] += cut * step[i];
            if free == UNKNOWNS {
                for k in 0..3 {
                    map.turn[i][k] += cut * step[3 + 3 * i + k] / LEVER;
                }
            }
        }
        if long < 0.02 * a.mm {
            return;
        }
    }
}

/// Gaussian elimination of a matrix with its right side as the last column.
fn solve(mut m: Vec<Vec<f64>>) -> Option<Vec<f64>> {
    let n = m.len();
    for c in 0..n {
        let best = (c..n).max_by(|a, b| m[*a][c].abs().total_cmp(&m[*b][c].abs()))?;
        if m[best][c].abs() < 1e-12 {
            return None;
        }
        m.swap(c, best);
        let top = m[c].clone();
        for (r, row) in m.iter_mut().enumerate() {
            if r != c {
                let f = row[c] / top[c];
                for k in c..=n {
                    row[k] -= f * top[k];
                }
            }
        }
    }
    Some((0..n).map(|r| m[r][n] / m[r][r]).collect())
}

/// Middle of the patient in mm, and their volume in mm³.
fn body(l: &Level) -> (Point, f64) {
    let mut sum = [0.0; 4];
    for z in 0..l.size[0] {
        for y in 0..l.size[1] {
            for x in 0..l.size[2] {
                if l.v[l.at(z, y, x)] > BODY {
                    let [a, b, c] = l.middle(z, y, x);
                    sum = add(sum, [1.0, a, b, c]);
                }
            }
        }
    }
    let n = sum[0].max(1.0);
    ([sum[1] / n, sum[2] / n, sum[3] / n], sum[0] * l.mm.powi(3))
}

/// An earlier scan laid on a later one.
pub struct Laid<'a> {
    from: &'a Small,
    onto: &'a Small,
    map: Map,
    /// How alike the two are where they overlap: 1 is the same.
    pub alike: f64,
    /// The share of the smaller one that is on the other.
    pub shared: f64,
}

/// A place carried over.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Place {
    /// In mm on the later scan.
    pub at: Point,
    /// How alike its surroundings are on the two scans: 1 is the same.
    pub alike: f64,
}

/// Lay `from` on `onto`, or say why that can't be done.
pub fn lay<'a>(from: &'a Small, onto: &'a Small) -> Result<Laid<'a>, String> {
    let coarse = COARSER - 1;
    let (a, b) = (&from.levels[coarse], &onto.levels[coarse]);
    let ((ca, va), (cb, vb)) = (body(a), body(b));
    let least = LEAST_SHARED * va.min(vb);
    if least <= 0.0 {
        return Err("there is no patient to see on one of the scans".into());
    }
    let none = || {
        "the two scans don't show enough of the same part of the body to be laid on each other"
            .to_owned()
    };
    // Slide one along the other, from end to end.
    let reach = from.extent[0].max(onto.extent[0]);
    let steps = (reach / a.mm).ceil() as i64;
    let mut starts: Vec<(f64, Map)> = (-steps..=steps)
        .filter_map(|k| {
            let map = Map {
                about: ca,
                to: [ca[0] + k as f64 * a.mm, cb[1], cb[2]],
                turn: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            };
            let (r, on) = alike(a, b, &map, Part::Body);
            (on >= least).then_some((r, map))
        })
        .collect();
    starts.sort_by(|x, y| y.0.total_cmp(&x.0));
    // The best few that are not next to each other.
    let mut tried: Vec<(f64, Map)> = Vec::new();
    for (r, map) in starts {
        if tried.len() < 4 && tried.iter().all(|t| (t.1.to[0] - map.to[0]).abs() > 40.0) {
            tried.push((r, map));
        }
    }
    let best = tried
        .into_iter()
        .map(|(_, mut map)| {
            let (x, y) = (&from.levels[COARSER], &onto.levels[COARSER]);
            improve(x, y, &mut map, Part::Body, 3, 10);
            improve(a, b, &mut map, Part::Body, 3, 10);
            improve(a, b, &mut map, Part::Body, 12, 15);
            (alike(a, b, &map, Part::Body), map)
        })
        .filter(|((_, on), _)| *on >= least)
        .max_by(|x, y| x.0.0.total_cmp(&y.0.0));
    let Some((_, mut map)) = best else {
        return Err(none());
    };
    for (k, rounds) in [(1, 15), (0, 6)] {
        let (a, b) = (&from.levels[k], &onto.levels[k]);
        improve(a, b, &mut map, Part::Body, 12, rounds);
    }
    let (r, on) = alike(&from.levels[1], &onto.levels[1], &map, Part::Body);
    let shared = on / va.min(vb);
    if shared < LEAST_SHARED {
        return Err(none());
    }
    if r < LEAST_ALIKE {
        return Err(
            "the two scans look too different once laid on each other. They may show different \
             parts of the body, or the patient may lie another way"
                .into(),
        );
    }
    Ok(Laid {
        from,
        onto,
        map,
        alike: r,
        shared,
    })
}

impl Laid<'_> {
    /// Where the map for the whole body alone puts `p`.
    pub fn whole(&self, p: Point) -> Point {
        self.map.of(p)
    }

    /// Where `p`, the middle of something of the given radius on the earlier
    /// scan, is on the later one, or why no place is offered.
    pub fn find(&self, p: Point, radius: f64) -> Result<Place, String> {
        let part = Part::Near(p, radius + AROUND);
        let level = |k: usize| (&self.from.levels[k], &self.onto.levels[k]);
        // Count from the place itself, so that moving the map moves it.
        let mut map = Map {
            about: p,
            to: self.map.of(p),
            turn: self.map.turn,
        };
        let inside = |q: Point| (0..3).all(|k| (0.0..=self.onto.extent[k]).contains(&q[k]));
        if !inside(map.to) {
            return Err("the other scan doesn't reach that part of the body".into());
        }
        let whole = map;
        let (a, b) = level(1);
        let n = (REACH / a.mm) as i64;
        let (first, _) = alike(a, b, &map, part);
        let mut best = (first, map);
        for z in -n..=n {
            for y in -n..=n {
                for x in -n..=n {
                    let by = [z, y, x].map(|i| i as f64 * a.mm);
                    let far = by.iter().map(|d| d * d).sum::<f64>().sqrt();
                    if far > REACH {
                        continue;
                    }
                    let mut m = whole;
                    (0..3).for_each(|k| m.to[k] += by[k]);
                    // The farther, the more it must gain.
                    let (r, _) = alike(a, b, &m, part);
                    if r - 0.1 * far / REACH > best.0 {
                        best = (r - 0.1 * far / REACH, m);
                    }
                }
            }
        }
        map = best.1;
        let (a, b) = level(0);
        improve(a, b, &mut map, part, 3, 10);
        let moved = (0..3)
            .map(|k| (map.to[k] - whole.to[k]).powi(2))
            .sum::<f64>();
        let (r, _) = alike(a, b, &map, part);
        let (r0, _) = alike(a, b, &whole, part);
        let (map, r) = if moved.sqrt() <= 1.25 * REACH && r >= r0 {
            (map, r)
        } else {
            (whole, r0)
        };
        if !inside(map.to) {
            return Err("the other scan doesn't reach that part of the body".into());
        }
        Ok(Place {
            at: map.to,
            alike: r,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A body of soft tissue with lungs, a spine that leans, and lumps whose
    /// places differ all along it, as the HU at a place in mm.
    fn body_at([z, y, x]: Point) -> f32 {
        let ball = |c: Point, r: Point| {
            (0..3)
                .map(|k| (([z, y, x][k] - c[k]) / r[k]).powi(2))
                .sum::<f64>()
                < 1.0
        };
        let tube = ((y - 130.0) / 90.0).powi(2) + ((x - 170.0) / 130.0).powi(2) < 1.0;
        if !tube {
            return -1000.0;
        }
        let lumps = (0..9).any(|i| {
            let t = f64::from(i);
            let side = 90.0 * (t * 2.4).sin();
            ball(
                [
                    20.0 + 30.0 * t,
                    110.0 + 20.0 * (t * 1.7).cos(),
                    170.0 + side,
                ],
                [9.0 + t, 14.0, 12.0],
            )
        });
        if ball([60.0, 190.0, 160.0 + 0.1 * z], [600.0, 18.0, 18.0]) {
            450.0
        } else if lumps {
            120.0
        } else if ball([230.0, 120.0, 110.0], [80.0, 55.0, 42.0])
            || ball([235.0, 120.0, 232.0], [75.0, 55.0, 40.0])
        {
            -850.0
        } else {
            40.0
        }
    }

    fn volume(size: [usize; 3], spacing: [f64; 3], at: impl Fn(Point) -> f32) -> Volume {
        let mut values = Vec::with_capacity(size.iter().product());
        for z in 0..size[0] {
            for y in 0..size[1] {
                for x in 0..size[2] {
                    let mid = |i: usize, k: usize| (i as f64 + 0.5) * spacing[k];
                    values.push(at([mid(z, 0), mid(y, 1), mid(x, 2)]));
                }
            }
        }
        Volume {
            size,
            spacing,
            values,
        }
    }

    /// Where a place of the first scan is on the second: moved, and 4% larger.
    const MOVED: Point = [31.0, -12.0, 9.0];
    fn there(p: Point) -> Point {
        std::array::from_fn(|k| p[k] * 1.04 + MOVED[k])
    }
    fn second(p: Point) -> f32 {
        body_at(std::array::from_fn(|k| (p[k] - MOVED[k]) / 1.04))
    }

    fn apart(a: Point, b: Point) -> f64 {
        (0..3).map(|k| (a[k] - b[k]).powi(2)).sum::<f64>().sqrt()
    }

    #[test]
    fn a_place_is_found_on_a_scan_taken_another_way() {
        let a = Small::of(&volume([60, 68, 86], [5.0, 4.0, 4.0], body_at));
        let b = Small::of(&volume([180, 88, 120], [2.0, 3.0, 3.0], second));
        let laid = lay(&a, &b).unwrap();
        for p in [
            [50.0, 100.0, 231.0],
            [140.0, 95.0, 120.0],
            [230.0, 120.0, 200.0],
        ] {
            let to = laid.find(p, 10.0).unwrap();
            assert!(apart(to.at, there(p)) < 3.0, "{p:?}: {to:?} {:?}", there(p));
        }
    }

    #[test]
    fn what_the_other_scan_does_not_show_is_refused() {
        let a = Small::of(&volume([60, 68, 86], [5.0, 4.0, 4.0], body_at));
        // Only its upper part: from 190 mm of it up.
        let b = volume([65, 88, 120], [2.5, 3.0, 3.0], |[z, y, x]| {
            second([z + 190.0, y, x])
        });
        let b = Small::of(&b);
        let laid = lay(&a, &b).unwrap();
        let low = laid.find([50.0, 100.0, 231.0], 10.0).unwrap_err();
        assert!(low.contains("doesn't reach"), "{low}");
        let high = laid.find([240.0, 120.0, 200.0], 10.0).unwrap().at;
        let mut want = there([240.0, 120.0, 200.0]);
        want[0] -= 190.0;
        assert!(apart(high, want) < 4.0, "{high:?} {want:?}");

        // Air, and a body that is nothing like it.
        let air = Small::of(&volume([40, 40, 40], [4.0; 3], |_| -1000.0));
        assert!(lay(&a, &air).is_err());
        let block = volume([60, 68, 86], [5.0, 4.0, 4.0], |[z, y, x]| {
            let stripes = ((z / 23.0) as i32 + (x / 31.0) as i32) % 2 == 0;
            match (y > 60.0 && y < 200.0 && x > 60.0 && x < 260.0, stripes) {
                (false, _) => -1000.0,
                (true, true) => -700.0,
                (true, false) => 300.0,
            }
        });
        let why = lay(&a, &Small::of(&block)).err().unwrap();
        assert!(why.contains("too different"), "{why}");
    }
}
