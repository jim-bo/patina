use std::collections::BTreeMap;

use crate::Region;

/// How the 13 directions of a co-occurrence or run length matrix make one
/// set of features.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Merge {
    /// Features of each direction, averaged.
    Average,
    /// Features of one matrix that counts every direction.
    Combine,
}

/// A region in grey levels: 0 outside, 1 and up inside.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Levels {
    size: [usize; 3],
    grey: Vec<u32>,
    most: u32,
    count: usize,
}

type List = Vec<(&'static str, f64)>;

/// One of each pair of opposite directions to a neighbour.
fn directions() -> Vec<[i64; 3]> {
    let all = neighbours();
    all.into_iter()
        .filter(|[x, y, z]| (*z, *y, *x) > (0, 0, 0))
        .collect()
}

fn neighbours() -> Vec<[i64; 3]> {
    let mut out = Vec::with_capacity(26);
    for z in -1..=1 {
        for y in -1..=1 {
            for x in -1..=1 {
                if (x, y, z) != (0, 0, 0) {
                    out.push([x, y, z]);
                }
            }
        }
    }
    out
}

impl Levels {
    /// Levels `width` wide, the first from `low` up.
    pub fn new(r: &Region, low: f64, width: f64) -> Self {
        let grey: Vec<u32> = r
            .values
            .iter()
            .zip(&r.inside)
            .map(|(v, i)| {
                if *i {
                    ((f64::from(*v) - low) / width).floor().max(0.0) as u32 + 1
                } else {
                    0
                }
            })
            .collect();
        Self {
            size: r.size,
            most: grey.iter().copied().max().unwrap_or(0),
            count: r.count(),
            grey,
        }
    }

    fn get(&self, p: [i64; 3]) -> u32 {
        let inside = p
            .iter()
            .zip(&self.size)
            .all(|(v, n)| *v >= 0 && *v < *n as i64);
        if !inside {
            return 0;
        }
        let [x, y, z] = p.map(|v| v as usize);
        self.grey[(z * self.size[1] + y) * self.size[0] + x]
    }

    fn each(&self) -> impl Iterator<Item = ([i64; 3], u32)> + '_ {
        let [w, h, _] = self.size;
        self.grey
            .iter()
            .enumerate()
            .filter(|(_, g)| **g > 0)
            .map(move |(i, g)| ([i % w, i / w % h, i / (w * h)].map(|v| v as i64), *g))
    }
}

fn step(p: [i64; 3], d: [i64; 3]) -> [i64; 3] {
    [p[0] + d[0], p[1] + d[1], p[2] + d[2]]
}

/// The mean of each feature over several lists of the same names.
fn average(lists: &[List]) -> List {
    let names = lists.first().into_iter().flatten().enumerate();
    names
        .map(|(i, (name, _))| {
            let sum: f64 = lists.iter().map(|l| l[i].1).sum();
            (*name, sum / lists.len() as f64)
        })
        .collect()
}

/// The five texture families, by name.
pub fn texture(l: &Levels, merge: Merge) -> Vec<(&'static str, List)> {
    vec![
        ("glcm", glcm(l, merge)),
        ("glrlm", glrlm(l, merge)),
        ("glszm", glszm(l)),
        ("ngtdm", ngtdm(l)),
        ("ngldm", ngldm(l)),
    ]
}

/// Grey level co-occurrence: which levels lie next to which.
pub fn glcm(l: &Levels, merge: Merge) -> List {
    let mut pairs: Vec<BTreeMap<(u32, u32), f64>> = Vec::new();
    for d in directions() {
        let mut m = BTreeMap::new();
        for (p, a) in l.each() {
            let b = l.get(step(p, d));
            if b > 0 {
                *m.entry((a, b)).or_default() += 1.0;
                *m.entry((b, a)).or_default() += 1.0;
            }
        }
        pairs.push(m);
    }
    match merge {
        Merge::Average => {
            // A flat region has no pairs in some directions.
            pairs.retain(|m| !m.is_empty());
            if pairs.is_empty() {
                pairs.push(BTreeMap::new());
            }
            average(&pairs.iter().map(|m| glcm_of(m, l.most)).collect::<Vec<_>>())
        }
        Merge::Combine => {
            let mut all = BTreeMap::new();
            for (k, n) in pairs.into_iter().flatten() {
                *all.entry(k).or_default() += n;
            }
            glcm_of(&all, l.most)
        }
    }
}

fn glcm_of(m: &BTreeMap<(u32, u32), f64>, most: u32) -> List {
    let total: f64 = m.values().sum();
    let top = most as usize;
    let (mut one, mut diff, mut sum) = (
        vec![0.0; top + 1],
        vec![0.0; top + 1],
        vec![0.0; 2 * top + 1],
    );
    let p: Vec<(f64, f64, f64)> = m
        .iter()
        .map(|((i, j), n)| {
            let p = n / total;
            one[*i as usize] += p;
            diff[i.abs_diff(*j) as usize] += p;
            sum[(i + j) as usize] += p;
            (f64::from(*i), f64::from(*j), p)
        })
        .collect();
    let over = |f: &dyn Fn(f64, f64) -> f64| p.iter().map(|(i, j, p)| p * f(*i, *j)).sum::<f64>();
    let entropy = |v: &[f64]| -> f64 {
        let some = v.iter().filter(|p| **p > 0.0);
        -some.map(|p| p * p.log2()).sum::<f64>() + 0.0
    };
    let spread = |v: &[f64]| -> (f64, f64) {
        let mean: f64 = v.iter().enumerate().map(|(k, p)| k as f64 * p).sum();
        let var = v
            .iter()
            .enumerate()
            .map(|(k, p)| p * (k as f64 - mean).powi(2));
        (mean, var.sum())
    };
    let ((mean, var), (diff_mean, diff_var), (sum_mean, sum_var)) =
        (spread(&one), spread(&diff), spread(&sum));
    let joint = -p.iter().map(|(_, _, p)| p * p.log2()).sum::<f64>() + 0.0;
    let single = entropy(&one);
    // What the joint entropy would be if neighbours were independent. The
    // matrix is symmetric, so both of IBSI's versions are twice `single`.
    let apart = 2.0 * single;
    let levels = f64::from(most);
    let cluster = |k: i32| over(&|i, j| (i + j - 2.0 * mean).powi(k));
    let far = |f: &dyn Fn(f64) -> f64| {
        let d = diff.iter().enumerate();
        d.map(|(k, p)| p * f(k as f64)).sum::<f64>()
    };
    vec![
        (
            "joint_maximum",
            p.iter().map(|x| x.2).fold(f64::NAN, f64::max),
        ),
        ("joint_average", mean),
        ("joint_variance", var),
        ("joint_entropy", joint),
        ("difference_average", diff_mean),
        ("difference_variance", diff_var),
        ("difference_entropy", entropy(&diff)),
        ("sum_average", sum_mean),
        ("sum_variance", sum_var),
        ("sum_entropy", entropy(&sum)),
        ("angular_second_moment", p.iter().map(|x| x.2 * x.2).sum()),
        ("contrast", far(&|k| k * k)),
        ("dissimilarity", far(&|k| k)),
        ("inverse_difference", far(&|k| 1.0 / (1.0 + k))),
        (
            "normalised_inverse_difference",
            far(&|k| 1.0 / (1.0 + k / levels)),
        ),
        ("inverse_difference_moment", far(&|k| 1.0 / (1.0 + k * k))),
        (
            "normalised_inverse_difference_moment",
            far(&|k| 1.0 / (1.0 + (k / levels).powi(2))),
        ),
        (
            "inverse_variance",
            far(&|k| if k > 0.0 { 1.0 / (k * k) } else { 0.0 }),
        ),
        ("correlation", over(&|i, j| (i - mean) * (j - mean)) / var),
        ("autocorrelation", over(&|i, j| i * j)),
        ("cluster_tendency", cluster(2)),
        ("cluster_shade", cluster(3)),
        ("cluster_prominence", cluster(4)),
        ("information_correlation_1", (joint - apart) / single),
        (
            "information_correlation_2",
            (1.0 - (-2.0 * (apart - joint)).exp()).max(0.0).sqrt(),
        ),
    ]
}

/// Counts of (grey level, size): of runs, zones or dependences.
type Sizes = BTreeMap<(u32, u32), f64>;

/// The 16 features that run length, size zone and dependence matrices share,
/// in IBSI's order. `voxels` is what the last-but-three is a share of.
fn sizes(m: &Sizes, voxels: f64) -> [f64; 16] {
    let n: f64 = m.values().sum();
    let over = |f: &dyn Fn(f64, f64) -> f64| {
        let each = m
            .iter()
            .map(|((g, s), c)| c / n * f(f64::from(*g), f64::from(*s)));
        each.sum::<f64>()
    };
    let (mut by_grey, mut by_size) = (BTreeMap::new(), BTreeMap::new());
    for ((g, s), c) in m {
        *by_grey.entry(*g).or_insert(0.0) += c;
        *by_size.entry(*s).or_insert(0.0) += c;
    }
    let squares = |v: &BTreeMap<u32, f64>| v.values().map(|c| c * c).sum::<f64>();
    let (grey, size) = (over(&|g, _| g), over(&|_, s| s));
    let entropy = -m.values().map(|c| c / n * (c / n).log2()).sum::<f64>() + 0.0;
    [
        over(&|_, s| 1.0 / (s * s)),
        over(&|_, s| s * s),
        over(&|g, _| 1.0 / (g * g)),
        over(&|g, _| g * g),
        over(&|g, s| 1.0 / (g * g * s * s)),
        over(&|g, s| g * g / (s * s)),
        over(&|g, s| s * s / (g * g)),
        over(&|g, s| g * g * s * s),
        squares(&by_grey) / n,
        squares(&by_grey) / (n * n),
        squares(&by_size) / n,
        squares(&by_size) / (n * n),
        n / voxels,
        over(&|g, _| (g - grey).powi(2)),
        over(&|_, s| (s - size).powi(2)),
        entropy,
    ]
}

/// Grey level run length: how far a level goes on in a straight line.
pub fn glrlm(l: &Levels, merge: Merge) -> List {
    const NAMES: [&str; 16] = [
        "short_run_emphasis",
        "long_run_emphasis",
        "low_grey_level_run_emphasis",
        "high_grey_level_run_emphasis",
        "short_run_low_grey_level_emphasis",
        "short_run_high_grey_level_emphasis",
        "long_run_low_grey_level_emphasis",
        "long_run_high_grey_level_emphasis",
        "grey_level_non_uniformity",
        "normalised_grey_level_non_uniformity",
        "run_length_non_uniformity",
        "normalised_run_length_non_uniformity",
        "run_percentage",
        "grey_level_variance",
        "run_length_variance",
        "run_entropy",
    ];
    let runs: Vec<Sizes> = directions()
        .into_iter()
        .map(|d| {
            let mut m = Sizes::new();
            for (p, g) in l.each() {
                if l.get(step(p, d.map(|v| -v))) == g {
                    continue;
                }
                let (mut at, mut long) = (step(p, d), 1);
                while l.get(at) == g {
                    at = step(at, d);
                    long += 1;
                }
                *m.entry((g, long)).or_default() += 1.0;
            }
            m
        })
        .collect();
    let voxels = l.count as f64;
    let name = |v: [f64; 16]| NAMES.into_iter().zip(v).collect::<List>();
    match merge {
        Merge::Average => {
            let each = runs.iter().map(|m| name(sizes(m, voxels)));
            average(&each.collect::<Vec<_>>())
        }
        Merge::Combine => {
            let mut all = Sizes::new();
            let directions = runs.len() as f64;
            for (k, n) in runs.into_iter().flatten() {
                *all.entry(k).or_default() += n;
            }
            name(sizes(&all, voxels * directions))
        }
    }
}

/// Grey level size zone: how large the patches of one level are.
pub fn glszm(l: &Levels) -> List {
    const NAMES: [&str; 16] = [
        "small_zone_emphasis",
        "large_zone_emphasis",
        "low_grey_level_zone_emphasis",
        "high_grey_level_zone_emphasis",
        "small_zone_low_grey_level_emphasis",
        "small_zone_high_grey_level_emphasis",
        "large_zone_low_grey_level_emphasis",
        "large_zone_high_grey_level_emphasis",
        "grey_level_non_uniformity",
        "normalised_grey_level_non_uniformity",
        "zone_size_non_uniformity",
        "normalised_zone_size_non_uniformity",
        "zone_percentage",
        "grey_level_variance",
        "zone_size_variance",
        "zone_size_entropy",
    ];
    let near = neighbours();
    let mut left = l.clone();
    let index =
        |[x, y, z]: [i64; 3]| (z as usize * l.size[1] + y as usize) * l.size[0] + x as usize;
    let mut m = Sizes::new();
    let mut open = Vec::new();
    for (start, g) in l.each() {
        if left.get(start) == 0 {
            continue;
        }
        left.grey[index(start)] = 0;
        open.push(start);
        let mut size = 0;
        while let Some(p) = open.pop() {
            size += 1;
            for d in &near {
                let q = step(p, *d);
                if left.get(q) == g {
                    left.grey[index(q)] = 0;
                    open.push(q);
                }
            }
        }
        *m.entry((g, size)).or_default() += 1.0;
    }
    NAMES.into_iter().zip(sizes(&m, l.count as f64)).collect()
}

/// Neighbouring grey level dependence: how many of a voxel's neighbours have
/// its own level.
pub fn ngldm(l: &Levels) -> List {
    // The dependence count percentage is always 1, so it is left out.
    const NAMES: [&str; 16] = [
        "low_dependence_emphasis",
        "high_dependence_emphasis",
        "low_grey_level_count_emphasis",
        "high_grey_level_count_emphasis",
        "low_dependence_low_grey_level_emphasis",
        "low_dependence_high_grey_level_emphasis",
        "high_dependence_low_grey_level_emphasis",
        "high_dependence_high_grey_level_emphasis",
        "grey_level_non_uniformity",
        "normalised_grey_level_non_uniformity",
        "dependence_count_non_uniformity",
        "normalised_dependence_count_non_uniformity",
        "",
        "grey_level_variance",
        "dependence_count_variance",
        "dependence_count_entropy",
    ];
    let near = neighbours();
    let mut m = Sizes::new();
    for (p, g) in l.each() {
        let same = near.iter().filter(|d| l.get(step(p, **d)) == g).count();
        *m.entry((g, same as u32 + 1)).or_default() += 1.0;
    }
    let n: f64 = m.values().sum();
    let energy = m.values().map(|c| (c / n).powi(2)).sum();
    NAMES
        .into_iter()
        .zip(sizes(&m, l.count as f64))
        .filter(|(name, _)| !name.is_empty())
        .chain([("dependence_count_energy", energy)])
        .collect()
}

/// Neighbourhood grey tone difference: how far each level is from the mean
/// of what is around it.
pub fn ngtdm(l: &Levels) -> List {
    let near = neighbours();
    // For each level, how many voxels, and their summed difference.
    let mut m = BTreeMap::<u32, (f64, f64)>::new();
    for (p, g) in l.each() {
        let (mut sum, mut n) = (0.0, 0.0);
        for d in &near {
            let q = l.get(step(p, *d));
            if q > 0 {
                sum += f64::from(q);
                n += 1.0;
            }
        }
        if n > 0.0 {
            let e = m.entry(g).or_default();
            e.0 += 1.0;
            e.1 += (f64::from(g) - sum / n).abs();
        }
    }
    let voxels: f64 = m.values().map(|v| v.0).sum();
    let v: Vec<(f64, f64, f64)> = m
        .iter()
        .map(|(g, (n, s))| (f64::from(*g), n / voxels, *s))
        .collect();
    let levels = v.len() as f64;
    let each: f64 = v.iter().map(|(_, p, s)| p * s).sum();
    let all: f64 = v.iter().map(|(_, _, s)| s).sum();
    let (mut contrast, mut busy, mut complex, mut strong) = (0.0, 0.0, 0.0, 0.0);
    for (i, pi, si) in &v {
        for (j, pj, sj) in &v {
            contrast += pi * pj * (i - j).powi(2);
            busy += (i * pi - j * pj).abs();
            complex += (i - j).abs() * (pi * si + pj * sj) / (pi + pj);
            strong += (pi + pj) * (i - j).powi(2);
        }
    }
    vec![
        // A flat region would be endlessly coarse; IBSI caps it.
        ("coarseness", if each > 0.0 { 1.0 / each } else { 1e6 }),
        (
            "contrast",
            contrast / (levels * (levels - 1.0)) * (all / voxels),
        ),
        ("busyness", each / busy),
        ("complexity", complex / voxels),
        ("strength", strong / all),
    ]
}
