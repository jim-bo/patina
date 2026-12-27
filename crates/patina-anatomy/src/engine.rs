//! Outlining a whole scan, as nnU-Net does.
//!
//! The scan is brought to the voxel size the network learnt on, and the
//! network looks at it in overlapping blocks. Where blocks overlap, what they
//! say is averaged, counting more towards a block's middle. The scores are
//! then brought back to the scan's own voxels, and each voxel goes to the
//! structure with the highest.
//!
//! Scores for 118 structures at every voxel of a scan take tens of gigabytes.
//! They are never all kept (Isensee et al. 2026,
//! <https://arxiv.org/abs/2611.27630>): blocks are averaged as the network's
//! 32 features instead, of which the scores are a weighted sum, so the result
//! is the same. The features are kept for one block's thickness of slices,
//! and the scores for two slices.

use pulp::Arch;
use rayon::prelude::*;

use crate::net::{Net, Processor};
use crate::ops::{Map, conv};

/// A scan, by slice (from the feet up), row (from back to front) and column
/// (from the patient's left to their right).
#[derive(Debug, Clone, PartialEq)]
pub struct Volume {
    /// Slices, rows and columns.
    pub size: [usize; 3],
    /// Between slices, rows and columns, in mm.
    pub spacing: [f64; 3],
    /// Hounsfield units.
    pub values: Vec<f32>,
}

/// How a network expects its scans, from its plan.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Plan {
    /// Voxel size it learnt on, in mm, the same in every direction.
    pub voxel_mm: f64,
    /// Block it looks at: slices, rows and columns.
    pub block: [usize; 3],
    /// Attenuation below and above which all is taken as the same.
    pub range: [f32; 2],
    /// What is taken off the attenuation, and what it is then divided by.
    pub mean: f64,
    pub deviation: f64,
}

impl Plan {
    /// Voxels the network sees of a scan, in each direction.
    pub(crate) fn working(&self, volume: &Volume) -> [usize; 3] {
        std::array::from_fn(|i| {
            let n = volume.size[i] as f64 * (volume.spacing[i] / self.voxel_mm);
            (n.round_ties_even() as usize).max(1)
        })
    }
}

/// What [`outline`] tells and asks while it runs.
pub trait Watch: Sync {
    /// `done` of `total` blocks are through the network.
    fn blocks(&self, done: usize, total: usize);
    /// Whether to give up.
    fn stop(&self) -> bool {
        false
    }
}

impl Watch for () {
    fn blocks(&self, _: usize, _: usize) {}
}

/// Which structure each voxel of `volume` belongs to, 0 for none of them.
/// None if `watch` said to stop. `step` is how far a block is from the next,
/// as a share of its size: nnU-Net takes 0.5, and 0.8 needs far fewer blocks.
pub fn outline(
    net: &Net,
    plan: &Plan,
    volume: Volume,
    step: f64,
    watch: &dyn Watch,
) -> Option<Vec<u8>> {
    assert!(net.head.outputs <= 256);
    assert_eq!(volume.values.len(), volume.size.iter().product::<usize>());
    let to = volume.size;
    let working = plan.working(&volume);
    let scan = prepare(&volume, plan, working);
    drop(volume);
    let mut up = Up::new(working, to, net.head.outputs);
    features(net, plan, &scan, working, step, watch, |slice, y, x| {
        up.slice(scores(net, slice, y, x));
    })?;
    Some(up.labels)
}

/// Bring the scan to the network's voxel size and range of values.
pub(crate) fn prepare(volume: &Volume, plan: &Plan, to: [usize; 3]) -> Vec<f32> {
    let [_, rows, cols] = volume.size;
    let at: [Vec<Between>; 3] = std::array::from_fn(|i| between(volume.size[i], to[i]));
    let arch = Arch::new();
    let [low, high] = plan.range;
    let (mean, scale) = (plan.mean as f32, (1.0 / plan.deviation) as f32);
    let mut out = vec![0.0f32; to.iter().product()];
    out.par_chunks_exact_mut(to[1] * to[2])
        .zip(&at[0])
        .for_each_init(
            || (vec![0.0f32; rows * cols], vec![0.0f32; cols]),
            |(slice, row), (out, z)| {
                arch.dispatch(
                    #[inline(always)]
                    || {
                        let of = |k: usize| &volume.values[k * rows * cols..][..rows * cols];
                        for ((s, a), b) in slice.iter_mut().zip(of(z.low)).zip(of(z.high)) {
                            let a = (a.clamp(low, high) - mean) * scale;
                            let b = (b.clamp(low, high) - mean) * scale;
                            *s = a + (b - a) * z.share;
                        }
                        for (out, y) in out.chunks_exact_mut(to[2]).zip(&at[1]) {
                            let of = |k: usize| &slice[k * cols..][..cols];
                            for ((r, a), b) in row.iter_mut().zip(of(y.low)).zip(of(y.high)) {
                                *r = a + (b - a) * y.share;
                            }
                            for (o, x) in out.iter_mut().zip(&at[2]) {
                                *o = row[x.low] + (row[x.high] - row[x.low]) * x.share;
                            }
                        }
                    },
                );
            },
        );
    out
}

/// Where a voxel of one grid lies on another: between two voxels, and how far
/// along from the first.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Between {
    pub low: usize,
    pub high: usize,
    pub share: f32,
}

/// Where each of `to` voxels lies among `from` over the same length.
pub(crate) fn between(from: usize, to: usize) -> Vec<Between> {
    let scale = from as f64 / to as f64;
    (0..to)
        .map(|i| {
            let at = ((i as f64 + 0.5) * scale - 0.5).max(0.0);
            let low = (at as usize).min(from - 1);
            Between {
                low,
                high: (low + 1).min(from - 1),
                share: (at - low as f64) as f32,
            }
        })
        .collect()
}

/// Where blocks of `block` voxels start along `size`, at most `step` of a
/// block apart.
fn starts(size: usize, block: usize, step: f64) -> Vec<usize> {
    let last = size.saturating_sub(block);
    let gaps = (last as f64 / (block as f64 * step)).ceil() as usize;
    let apart = last as f64 / gaps.max(1) as f64;
    (0..=gaps)
        .map(|i| (apart * i as f64).round_ties_even() as usize)
        .collect()
}

/// How much each voxel along a block counts: most in the middle.
fn weights(block: usize) -> Vec<f32> {
    let deviation = block as f64 / 8.0;
    (0..block)
        .map(|i| {
            let far = i as f64 - (block / 2) as f64;
            (-0.5 * (far / deviation).powi(2)).exp() as f32
        })
        .collect()
}

/// Where the blocks over a scan lie, and how they are averaged.
pub(crate) struct Grid {
    /// The scan's size, or a block's where that is larger.
    pub full: [usize; 3],
    /// Zeros before the scan where it is smaller than a block.
    pub rim: [usize; 3],
    /// Where blocks start.
    pub at: [Vec<usize>; 3],
    /// How much each voxel along a block counts.
    pub count: [Vec<f32>; 3],
    /// What the blocks over a voxel count together, one direction at a time:
    /// every row of blocks lies over the same voxels.
    pub sum: [Vec<f32>; 3],
}

impl Grid {
    pub fn new(size: [usize; 3], block: [usize; 3], step: f64) -> Self {
        let full: [usize; 3] = std::array::from_fn(|i| size[i].max(block[i]));
        let at: [Vec<usize>; 3] = std::array::from_fn(|i| starts(full[i], block[i], step));
        let count: [Vec<f32>; 3] = std::array::from_fn(|i| weights(block[i]));
        let sum = std::array::from_fn(|i| {
            let mut sum = vec![0.0f32; full[i]];
            for start in &at[i] {
                for (s, w) in sum[*start..].iter_mut().zip(&count[i]) {
                    *s += w;
                }
            }
            sum
        });
        Self {
            full,
            rim: std::array::from_fn(|i| (full[i] - size[i]) / 2),
            at,
            count,
            sum,
        }
    }
}

/// Run the network over the scan, and hand each slice of features to `ready`,
/// from the first on.
fn features(
    net: &Net,
    plan: &Plan,
    scan: &[f32],
    size: [usize; 3],
    step: f64,
    watch: &dyn Watch,
    mut ready: impl FnMut(&[f32], usize, usize),
) -> Option<()> {
    let block = plan.block;
    let Grid {
        full,
        rim,
        at,
        count,
        sum,
    } = Grid::new(size, block, step);
    let channels = net.head.inputs;
    let plane = size[1] * size[2];
    // Slice z of a channel is kept at z modulo the block's slices.
    let mut kept = vec![0.0f32; channels * block[0] * plane];
    let mut slice = vec![0.0f32; channels * plane];
    let total = at.iter().map(Vec::len).product();
    let mut done = 0;
    watch.blocks(done, total);
    for (i, &z) in at[0].iter().enumerate() {
        for &y in &at[1] {
            for &x in &at[2] {
                let part = cut(scan, size, rim, [z, y, x], block);
                let part = net.features(&Processor, Map::new(1, block, part), &|| watch.stop())?;
                kept.par_chunks_exact_mut(block[0] * plane)
                    .zip(part.values.par_chunks_exact(block.iter().product()))
                    .for_each(|(kept, part)| {
                        add(kept, part, size, rim, [z, y, x], block, &count);
                    });
                done += 1;
                watch.blocks(done, total);
            }
        }
        // No later block reaches the slices before the next one's first.
        let next = at[0].get(i + 1).copied().unwrap_or(full[0]);
        for z in z.max(rim[0])..next.min(rim[0] + size[0]) {
            let slot = z % block[0];
            slice
                .par_chunks_exact_mut(plane)
                .zip(kept.par_chunks_exact_mut(block[0] * plane))
                .for_each(|(to, kept)| {
                    let kept = &mut kept[slot * plane..][..plane];
                    let rows = to.chunks_exact_mut(size[2]).zip(kept.chunks_exact(size[2]));
                    for ((to, kept), y) in rows.zip(&sum[1][rim[1]..]) {
                        for ((to, v), x) in to.iter_mut().zip(kept).zip(&sum[2][rim[2]..]) {
                            *to = v / (sum[0][z] * y * x);
                        }
                    }
                    kept.fill(0.0);
                });
            ready(&slice, size[1], size[2]);
        }
    }
    Some(())
}

/// Of `block` voxels from `start` on, those that lie in the scan: how far
/// into the block the first is, where that is in the scan, and how many.
pub(crate) fn within(start: usize, block: usize, rim: usize, size: usize) -> (usize, usize, usize) {
    let into = rim.saturating_sub(start);
    let from = (start + into) - rim;
    (into, from, (block - into).min(size - from))
}

/// The block at `start`, with zeros where it reaches past the scan.
pub(crate) fn cut(
    scan: &[f32],
    size: [usize; 3],
    rim: [usize; 3],
    start: [usize; 3],
    block: [usize; 3],
) -> Vec<f32> {
    let mut out = vec![0.0f32; block.iter().product()];
    let [z, y, x] = std::array::from_fn(|i| within(start[i], block[i], rim[i], size[i]));
    for k in 0..z.2 {
        for r in 0..y.2 {
            let to = ((z.0 + k) * block[1] + y.0 + r) * block[2] + x.0;
            let from = ((z.1 + k) * size[1] + y.1 + r) * size[2] + x.1;
            out[to..][..x.2].copy_from_slice(&scan[from..][..x.2]);
        }
    }
    out
}

/// Add one channel of a block's features to those kept.
fn add(
    kept: &mut [f32],
    part: &[f32],
    size: [usize; 3],
    rim: [usize; 3],
    start: [usize; 3],
    block: [usize; 3],
    count: &[Vec<f32>; 3],
) {
    let [z, y, x] = std::array::from_fn(|i| within(start[i], block[i], rim[i], size[i]));
    for k in 0..z.2 {
        let slot = (z.1 + k + rim[0]) % block[0];
        for r in 0..y.2 {
            let weight = count[0][z.0 + k] * count[1][y.0 + r];
            let to = (slot * size[1] + y.1 + r) * size[2] + x.1;
            let from = ((z.0 + k) * block[1] + y.0 + r) * block[2] + x.0;
            let along = part[from..][..x.2].iter().zip(&count[2][x.0..]);
            for (to, (v, w)) in kept[to..][..x.2].iter_mut().zip(along) {
                *to += v * (w * weight);
            }
        }
    }
}

/// Scores of one slice from its features: for each voxel, one after another
/// for every structure.
fn scores(net: &Net, slice: &[f32], rows: usize, cols: usize) -> Vec<f32> {
    // Rows go in as slices, which the convolution shares among threads.
    let map = Map::new(net.head.inputs, [rows, 1, cols], slice.to_vec());
    let by_structure = conv(&[&map], &net.head, 1).values;
    let structures = net.head.outputs;
    let mut out = vec![0.0f32; by_structure.len()];
    out.par_chunks_exact_mut(cols * structures)
        .enumerate()
        .for_each(|(y, out)| {
            for (s, all) in by_structure.chunks_exact(rows * cols).enumerate() {
                let row = &all[y * cols..][..cols];
                for (out, v) in out[s..].iter_mut().step_by(structures).zip(row) {
                    *out = *v;
                }
            }
        });
    out
}

/// Turns slices of scores into the scan's own voxels, and those into the
/// structure with the highest.
struct Up {
    structures: usize,
    from: [usize; 3],
    at: [Vec<Between>; 3],
    /// How many slices of scores have come, and the last of them.
    come: usize,
    last: Vec<f32>,
    /// How many slices of the scan are done.
    done: usize,
    labels: Vec<u8>,
}

impl Up {
    fn new(from: [usize; 3], to: [usize; 3], structures: usize) -> Self {
        Self {
            structures,
            from,
            at: std::array::from_fn(|i| between(from[i], to[i])),
            come: 0,
            last: Vec::new(),
            done: 0,
            labels: vec![0; to.iter().product()],
        }
    }

    /// Take the next slice of scores, and do all of the scan's slices it
    /// completes.
    fn slice(&mut self, scores: Vec<f32>) {
        let index = self.come;
        self.come += 1;
        let ready = self.at[0][self.done..]
            .iter()
            .take_while(|z| z.high <= index)
            .count();
        let (structures, cols) = (self.structures, self.from[2]);
        let across = self.at[2].len();
        let plane = self.at[1].len() * across;
        let arch = Arch::new();
        let wide = cols * structures;
        self.labels[self.done * plane..][..ready * plane]
            .par_chunks_exact_mut(across)
            .enumerate()
            .for_each_init(
                || (vec![0.0f32; wide], vec![0.0f32; structures]),
                |(row, here), (i, out)| {
                    let z = self.at[0][self.done + i / self.at[1].len()];
                    let y = self.at[1][i % self.at[1].len()];
                    let of = |k: usize| if k == index { &scores } else { &self.last };
                    let line = |k: usize, r: usize| &of(k)[r * wide..][..wide];
                    let four = [
                        line(z.low, y.low),
                        line(z.high, y.low),
                        line(z.low, y.high),
                        line(z.high, y.high),
                    ];
                    arch.dispatch(
                        #[inline(always)]
                        || {
                            blend(row, four, z.share, y.share);
                            for (out, x) in out.iter_mut().zip(&self.at[2]) {
                                let a = &row[x.low * structures..][..structures];
                                let b = &row[x.high * structures..][..structures];
                                for ((h, a), b) in here.iter_mut().zip(a).zip(b) {
                                    *h = a + (b - a) * x.share;
                                }
                                *out = highest(here);
                            }
                        },
                    );
                },
            );
        self.done += ready;
        self.last = scores;
    }
}

/// A row between four: two slices, and in each the rows before and after.
#[inline(always)]
fn blend(out: &mut [f32], [a, b, c, d]: [&[f32]; 4], z: f32, y: f32) {
    let four = a.iter().zip(b).zip(c.iter().zip(d));
    for (out, ((a, b), (c, d))) in out.iter_mut().zip(four) {
        let (before, after) = (a + (b - a) * z, c + (d - c) * z);
        *out = before + (after - before) * y;
    }
}

/// The first of the highest values.
#[inline(always)]
fn highest(values: &[f32]) -> u8 {
    let most = values
        .iter()
        .fold(f32::NEG_INFINITY, |m, v| if *v > m { *v } else { m });
    values.iter().position(|v| *v == most).unwrap_or(0) as u8
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::Weights;

    /// Numbers that repeat for nobody: a fixed stream from `seed`.
    fn numbers(n: usize, mut seed: u32) -> Vec<f32> {
        (0..n)
            .map(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (seed >> 8) as f32 / (1 << 24) as f32 - 0.5
            })
            .collect()
    }

    /// A U-Net of two stages with weights from [`numbers`].
    fn small() -> Net {
        let mut weights = Weights::new();
        let mut seed = 1;
        let mut put = |name: &str, shape: &[usize]| {
            seed += 1;
            let n = shape.iter().product();
            // Kept even, so that every structure wins somewhere.
            let values = match name {
                l if l.ends_with("norm.weight") => vec![1.0; n],
                l if l.ends_with("norm.bias") => vec![0.0; n],
                "decoder.seg_layers.0.bias" => vec![0.0; n],
                _ => numbers(n, seed),
            };
            weights.insert(name.to_owned(), (shape.to_vec(), values));
        };
        for (name, outputs, inputs) in [
            ("encoder.stages.0.0.convs.0", 3, 1),
            ("encoder.stages.1.0.convs.0", 5, 3),
            ("decoder.stages.0.convs.0", 3, 6),
        ] {
            put(&format!("{name}.conv.weight"), &[outputs, inputs, 3, 3, 3]);
            put(&format!("{name}.conv.bias"), &[outputs]);
            put(&format!("{name}.norm.weight"), &[outputs]);
            put(&format!("{name}.norm.bias"), &[outputs]);
        }
        put("decoder.transpconvs.0.weight", &[5, 3, 2, 2, 2]);
        put("decoder.transpconvs.0.bias", &[3]);
        put("decoder.seg_layers.0.weight", &[4, 3, 1, 1, 1]);
        put("decoder.seg_layers.0.bias", &[4]);
        Net::new(weights).unwrap()
    }

    const PLAN: Plan = Plan {
        voxel_mm: 1.5,
        block: [8, 6, 10],
        range: [-900.0, 900.0],
        mean: 20.0,
        deviation: 400.0,
    };

    /// The value at a place between voxels, straight from the definition.
    fn at(values: &[f64], size: [usize; 3], place: [f64; 3]) -> f64 {
        let mut sum = 0.0;
        for corner in 0..8 {
            let (mut index, mut share) = (0, 1.0);
            for i in 0..3 {
                let p = place[i].clamp(0.0, (size[i] - 1) as f64);
                let far = corner >> i & 1;
                let k = (p.floor() as usize + far).min(size[i] - 1);
                share *= if far == 1 { p.fract() } else { 1.0 - p.fract() };
                index = index * size[i] + k;
            }
            sum += share * values[index];
        }
        sum
    }

    fn resampled(values: &[f64], from: [usize; 3], to: [usize; 3]) -> Vec<f64> {
        let place = |i: usize, k: usize| (k as f64 + 0.5) * from[i] as f64 / to[i] as f64 - 0.5;
        let mut out = Vec::new();
        for z in 0..to[0] {
            for y in 0..to[1] {
                for x in 0..to[2] {
                    out.push(at(values, from, [place(0, z), place(1, y), place(2, x)]));
                }
            }
        }
        out
    }

    /// Everything in memory at once and nothing clever: what [`outline`] has
    /// to agree with.
    fn plainly(net: &Net, volume: &Volume, step: f64) -> (Vec<u8>, Vec<f64>) {
        let working = std::array::from_fn(|i| {
            (volume.size[i] as f64 * volume.spacing[i] / 1.5).round() as usize
        });
        let values: Vec<f64> = volume.values.iter().map(|v| f64::from(*v)).collect();
        let values: Vec<f64> = values
            .iter()
            .map(|v| (v.clamp(-900.0, 900.0) - 20.0) / 400.0)
            .collect();
        let scan = resampled(&values, volume.size, working);
        let full: [usize; 3] = std::array::from_fn(|i| working[i].max(PLAN.block[i]));
        let rim: [usize; 3] = std::array::from_fn(|i| (full[i] - working[i]) / 2);
        let n: usize = working.iter().product();
        let inside = |p: [usize; 3]| {
            let mut index = 0;
            for i in 0..3 {
                let k = p[i].checked_sub(rim[i]).filter(|k| *k < working[i])?;
                index = index * working[i] + k;
            }
            Some(index)
        };
        let [bz, by, bx] = PLAN.block;
        let (mut sums, mut counts) = (vec![0.0; 4 * n], vec![0.0; n]);
        let places = |start: [usize; 3]| {
            (0..bz * by * bx).map(move |i| {
                let p = [i / (by * bx), i / bx % by, i % bx];
                (p, std::array::from_fn(|d| p[d] + start[d]))
            })
        };
        for z in starts(full[0], bz, step) {
            for y in starts(full[1], by, step) {
                for x in starts(full[2], bx, step) {
                    let part = places([z, y, x])
                        .map(|(_, p)| inside(p).map_or(0.0, |i| scan[i] as f32))
                        .collect();
                    let part = net
                        .features(&Processor, Map::new(1, PLAN.block, part), &|| false)
                        .unwrap();
                    let part = conv(&[&part], &net.head, 1);
                    for (i, (own, p)) in places([z, y, x]).enumerate() {
                        let Some(to) = inside(p) else { continue };
                        let far: f64 = (0..3)
                            .map(|d| {
                                let b = PLAN.block[d] as f64;
                                ((own[d] as f64 - (b / 2.0).floor()) / (b / 8.0)).powi(2)
                            })
                            .sum();
                        let weight = (-0.5 * far).exp();
                        counts[to] += weight;
                        for s in 0..4 {
                            sums[s * n + to] +=
                                weight * f64::from(part.values[s * bz * by * bx + i]);
                        }
                    }
                }
            }
        }
        let all: Vec<Vec<f64>> = (0..4)
            .map(|s| {
                let mean: Vec<f64> = (0..n).map(|i| sums[s * n + i] / counts[i]).collect();
                resampled(&mean, working, volume.size)
            })
            .collect();
        (0..all[0].len())
            .map(|i| {
                let mut order = [0, 1, 2, 3];
                order.sort_by(|a, b| all[*b][i].total_cmp(&all[*a][i]));
                let lead = all[order[0]][i] - all[order[1]][i];
                (order[0] as u8, lead)
            })
            .unzip()
    }

    #[test]
    fn little_memory_changes_nothing() {
        let net = small();
        // Several blocks each way; one with a side smaller than a block; and
        // one with fewer voxels than it is worked on in.
        for (size, spacing, step) in [
            ([17, 14, 25], [1.5, 1.2, 1.4], 0.5),
            ([19, 3, 12], [2.0, 1.5, 0.9], 0.8),
            ([4, 9, 9], [5.0, 1.5, 3.1], 0.8),
        ] {
            let n = size.iter().product();
            let values = numbers(n, 77).iter().map(|v| v * 2500.0).collect();
            let volume = Volume {
                size,
                spacing,
                values,
            };
            let (want, lead) = plainly(&net, &volume, step);
            let got = outline(&net, &PLAN, volume, step, &()).unwrap();
            for ((g, w), lead) in got.iter().zip(&want).zip(&lead) {
                assert!(g == w || *lead < 1e-4, "{g} for {w} by {lead}, {size:?}");
            }
            let there = (0..4).filter(|s| want.contains(s)).count();
            assert!(there >= 3, "a dull test: {there} structures in {size:?}");
        }
    }

    #[test]
    fn blocks_start_where_nnunet_starts_them() {
        assert_eq!(starts(110, 64, 0.5), [0, 23, 46]);
        assert_eq!(starts(64, 64, 0.5), [0]);
        assert_eq!(starts(200, 192, 0.8), [0, 8]);
    }

    #[test]
    fn stops_when_told() {
        struct Stop;
        impl Watch for Stop {
            fn blocks(&self, _: usize, _: usize) {}
            fn stop(&self) -> bool {
                true
            }
        }
        let volume = Volume {
            size: [8, 8, 8],
            spacing: [1.5; 3],
            values: vec![0.0; 512],
        };
        assert_eq!(outline(&small(), &PLAN, volume, 0.5, &Stop), None);
    }
}
