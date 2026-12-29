//! What a 3D U-Net is made of, on the processor.
//!
//! A convolution of 3 × 3 × 3 is done by Winograd's method (Lavin and Gray
//! 2016, <https://arxiv.org/abs/1509.09308>) in all three directions: blocks
//! of the map and the weights are turned into another form in which the
//! convolution takes a fraction of the multiplications.

use pulp::Arch;
use rayon::prelude::*;

use patina_analysis::mult::{HIGH, WIDE, multiply, packed_at, packed_len};

/// Values on a grid, channel after channel; within one, slice after slice and
/// row after row.
#[derive(Debug, Clone, PartialEq)]
pub struct Map {
    pub channels: usize,
    /// Slices, rows and columns.
    pub size: [usize; 3],
    pub values: Vec<f32>,
}

impl Map {
    pub fn new(channels: usize, size: [usize; 3], values: Vec<f32>) -> Self {
        assert_eq!(values.len(), channels * size.iter().product::<usize>());
        Self {
            channels,
            size,
            values,
        }
    }

    /// Voxels in one channel.
    fn voxels(&self) -> usize {
        self.size.iter().product()
    }
}

/// A convolution's weights, by output, input, slice, row and column, and what
/// it adds to each output.
#[derive(Debug, Clone, PartialEq)]
pub struct Conv {
    pub outputs: usize,
    pub inputs: usize,
    /// 1 or 3, in every direction.
    pub kernel: usize,
    pub weight: Vec<f32>,
    /// One for each output, or none at all.
    pub bias: Vec<f32>,
}

/// How a convolution is worked out: `m` voxels at a time in each direction,
/// from `m + 2`.
pub(crate) struct Winograd {
    pub m: usize,
    /// Of the map, of the weights and back, one row after another.
    pub of_map: &'static [&'static [f32]],
    pub of_weight: &'static [[f32; 3]],
    pub back: &'static [&'static [f32]],
}

pub(crate) const TWO: Winograd = Winograd {
    m: 2,
    of_map: &[
        &[1.0, 0.0, -1.0, 0.0],
        &[0.0, 1.0, 1.0, 0.0],
        &[0.0, -1.0, 1.0, 0.0],
        &[0.0, -1.0, 0.0, 1.0],
    ],
    of_weight: &[
        [1.0, 0.0, 0.0],
        [0.5, 0.5, 0.5],
        [0.5, -0.5, 0.5],
        [0.0, 0.0, 1.0],
    ],
    back: &[&[1.0, 1.0, 1.0, 0.0], &[0.0, 1.0, -1.0, 1.0]],
};

pub(crate) const FOUR: Winograd = Winograd {
    m: 4,
    of_map: &[
        &[4.0, 0.0, -5.0, 0.0, 1.0, 0.0],
        &[0.0, -4.0, -4.0, 1.0, 1.0, 0.0],
        &[0.0, 4.0, -4.0, -1.0, 1.0, 0.0],
        &[0.0, -2.0, -1.0, 2.0, 1.0, 0.0],
        &[0.0, 2.0, -1.0, -2.0, 1.0, 0.0],
        &[0.0, 4.0, 0.0, -5.0, 0.0, 1.0],
    ],
    of_weight: &[
        [1.0 / 4.0, 0.0, 0.0],
        [-1.0 / 6.0, -1.0 / 6.0, -1.0 / 6.0],
        [-1.0 / 6.0, 1.0 / 6.0, -1.0 / 6.0],
        [1.0 / 24.0, 1.0 / 12.0, 1.0 / 6.0],
        [1.0 / 24.0, -1.0 / 12.0, 1.0 / 6.0],
        [0.0, 0.0, 1.0],
    ],
    back: &[
        &[1.0, 1.0, 1.0, 1.0, 1.0, 0.0],
        &[0.0, 1.0, -1.0, 2.0, -2.0, 0.0],
        &[0.0, 1.0, 1.0, 4.0, 4.0, 0.0],
        &[0.0, 1.0, -1.0, 8.0, -8.0, 1.0],
    ],
};

/// Convolve the channels of `maps`, taken together, moving `stride` voxels at
/// a time. The map is taken to be zero outside.
pub fn conv(maps: &[&Map], conv: &Conv, stride: usize) -> Map {
    let size = maps[0].size;
    let inputs: usize = maps.iter().map(|m| m.channels).sum();
    assert!(maps.iter().all(|m| m.size == size));
    assert_eq!(inputs, conv.inputs);
    let channels: Vec<&[f32]> = maps
        .iter()
        .flat_map(|m| m.values.chunks_exact(m.voxels()))
        .collect();
    if conv.kernel == 3 && stride == 1 {
        // Turning the weights costs about as much as a few blocks do.
        let cost = |w: &Winograd| {
            let blocks: usize = size.iter().map(|n| n.div_ceil(w.m)).product();
            (w.m + 2).pow(3) * (blocks + 4)
        };
        let w = if cost(&TWO) < cost(&FOUR) {
            &TWO
        } else {
            &FOUR
        };
        winograd(&channels, size, conv, w)
    } else {
        direct(&channels, size, conv, stride)
    }
}

/// Split `values`, channels of `slices` slices each, into runs of `run`
/// slices: for each run, its part of every channel.
fn slabs(values: &mut [f32], voxels: usize, run: usize) -> Vec<Vec<&mut [f32]>> {
    let mut out: Vec<Vec<&mut [f32]>> = Vec::new();
    for channel in values.chunks_exact_mut(voxels) {
        for (i, part) in channel.chunks_mut(run).enumerate() {
            if out.len() == i {
                out.push(Vec::new());
            }
            out[i].push(part);
        }
    }
    out
}

/// `out += k × row`, for each row whose `k` isn't 0.
#[inline(always)]
fn combine<'a>(out: &mut [f32], ks: &[f32], row: impl Fn(usize) -> &'a [f32]) {
    out.fill(0.0);
    for (i, k) in ks.iter().enumerate() {
        if *k == 1.0 {
            for (o, v) in out.iter_mut().zip(row(i)) {
                *o += v;
            }
        } else if *k != 0.0 {
            for (o, v) in out.iter_mut().zip(row(i)) {
                *o += k * v;
            }
        }
    }
}

fn winograd(channels: &[&[f32]], size: [usize; 3], conv: &Conv, w: &Winograd) -> Map {
    let (m, a) = (w.m, w.m + 2);
    let points = a * a * a;
    let (inputs, outputs) = (conv.inputs, conv.outputs);
    let arch = Arch::new();

    let each = packed_len(outputs, inputs);
    let mut weights = vec![0.0f32; points * each];
    turn_weights(conv, w, &mut weights, each);

    let [slices, rows, cols] = size;
    let voxels = slices * rows * cols;
    let across = cols.div_ceil(m);
    // Rows of blocks done together: enough to fill the product's width.
    let together = (3 * WIDE).div_ceil(across).min(rows.div_ceil(m));
    let mut values = vec![0.0f32; outputs * voxels];
    let zeros = vec![0.0f32; cols];
    let high = outputs.next_multiple_of(HIGH);

    slabs(&mut values, voxels, m * rows * cols)
        .into_par_iter()
        .enumerate()
        .for_each_init(Scratch::default, |scratch, (slab, mut out)| {
            for first in (0..rows.div_ceil(m)).step_by(together) {
                let lines = first..(first + together).min(rows.div_ceil(m));
                let wide = (lines.len() * across).div_ceil(WIDE);
                scratch.fit(points, inputs, high, wide, a, across * m + 2);
                arch.dispatch(
                    #[inline(always)]
                    || {
                        for (c, channel) in channels.iter().enumerate() {
                            for (l, line) in lines.clone().enumerate() {
                                turn_line(
                                    w,
                                    scratch,
                                    |z, y| {
                                        let z = (slab * m + z).wrapping_sub(1);
                                        let y = (line * m + y).wrapping_sub(1);
                                        if z < slices && y < rows {
                                            &channel[(z * rows + y) * cols..][..cols]
                                        } else {
                                            &zeros
                                        }
                                    },
                                    (c, inputs),
                                    l * across,
                                    across,
                                );
                            }
                        }
                    },
                );
                let len = wide * inputs * WIDE;
                let got = wide * high * WIDE;
                for p in 0..points {
                    multiply(
                        arch,
                        &weights[p * each..][..each],
                        &scratch.turned[p * len..][..len],
                        inputs,
                        &mut scratch.done[p * got..][..got],
                    );
                }
                arch.dispatch(
                    #[inline(always)]
                    || {
                        for (o, out) in out.iter_mut().enumerate() {
                            let bias = conv.bias.get(o).copied().unwrap_or(0.0);
                            for (l, line) in lines.clone().enumerate() {
                                turn_back(w, scratch, (o, high), l * across, across);
                                for (i, row) in scratch.last.chunks_exact(across * m).enumerate() {
                                    let (z, y) = (i / m, line * m + i % m);
                                    let at = (z * rows + y) * cols;
                                    if y < rows && at < out.len() {
                                        for (o, v) in out[at..at + cols].iter_mut().zip(row) {
                                            *o = v + bias;
                                        }
                                    }
                                }
                            }
                        }
                    },
                );
            }
        });
    Map::new(outputs, size, values)
}

/// Room one thread works in.
#[derive(Default)]
struct Scratch {
    /// By point, group of places, input and place.
    turned: Vec<f32>,
    /// The same, by output.
    done: Vec<f32>,
    one: Vec<f32>,
    two: Vec<f32>,
    last: Vec<f32>,
    pick: Vec<f32>,
}

impl Scratch {
    fn fit(
        &mut self,
        points: usize,
        inputs: usize,
        high: usize,
        wide: usize,
        a: usize,
        line: usize,
    ) {
        // Places past the end of the last line stay as they are; nothing
        // reads what comes of them.
        self.turned.resize(points * wide * inputs * WIDE, 0.0);
        self.done.resize(points * wide * high * WIDE, 0.0);
        self.one.resize(a * a * line, 0.0);
        self.two.resize(a * a * line, 0.0);
        let m = a - 2;
        self.last.resize(m * m * (line - 2), 0.0);
        self.pick.resize(a * (line - 2) / m, 0.0);
    }
}

/// Turn one line of blocks of one channel. `row` gives the map's rows, from
/// one before the block.
#[inline(always)]
fn turn_line<'a>(
    w: &Winograd,
    s: &mut Scratch,
    row: impl Fn(usize, usize) -> &'a [f32],
    (c, inputs): (usize, usize),
    place: usize,
    across: usize,
) {
    let (m, a) = (w.m, w.m + 2);
    let line = across * m + 2;
    let Scratch {
        turned,
        one,
        two,
        pick,
        ..
    } = s;
    // Along the slices, then along the rows. A row starts one voxel late,
    // with zeros before it and after its end.
    for y in 0..a {
        for (p, ks) in w.of_map.iter().enumerate() {
            let out = &mut one[(p * a + y) * line..][..line];
            let cols = row(0, y).len();
            combine(&mut out[1..=cols], ks, |z| row(z, y));
            // Turning back works in the same room.
            out[0] = 0.0;
            out[cols + 1..].fill(0.0);
        }
    }
    for p in 0..a {
        for (q, ks) in w.of_map.iter().enumerate() {
            let out = &mut two[(p * a + q) * line..][..line];
            combine(out, ks, |y| &one[(p * a + y) * line..][..line]);
        }
    }
    let wide = turned.len() / (a * a * a * inputs * WIDE);
    let len = wide * inputs * WIDE;
    for (pq, line) in two.chunks_exact(line).enumerate() {
        for (k, pick) in pick.chunks_exact_mut(across).enumerate() {
            for (v, from) in pick.iter_mut().zip(line[k..].iter().step_by(m)) {
                *v = *from;
            }
        }
        for (r, ks) in w.of_map.iter().enumerate() {
            let out = &mut turned[(pq * a + r) * len..][..len];
            let mut t = 0;
            // The places of a line can start and end within a group.
            while t < across {
                let (group, within) = ((place + t) / WIDE, (place + t) % WIDE);
                let n = (WIDE - within).min(across - t);
                let at = (group * inputs + c) * WIDE + within;
                combine(&mut out[at..at + n], ks, |k| &pick[k * across + t..][..n]);
                t += n;
            }
        }
    }
}

/// Turn one line of blocks of one output back, into `last`: `m × m` rows.
#[inline(always)]
fn turn_back(
    w: &Winograd,
    s: &mut Scratch,
    (o, high): (usize, usize),
    place: usize,
    across: usize,
) {
    let (m, a) = (w.m, w.m + 2);
    let line = across * m;
    let Scratch {
        done,
        one,
        two,
        last,
        pick,
        ..
    } = s;
    let wide = done.len() / (a * a * a * high * WIDE);
    let len = wide * high * WIDE;
    for pq in 0..a * a {
        for (r, pick) in pick.chunks_exact_mut(across).enumerate() {
            let from = &done[(pq * a + r) * len..][..len];
            let mut t = 0;
            while t < across {
                let (group, within) = ((place + t) / WIDE, (place + t) % WIDE);
                let n = (WIDE - within).min(across - t);
                let at = (group * high + o) * WIDE + within;
                pick[t..t + n].copy_from_slice(&from[at..at + n]);
                t += n;
            }
        }
        let out = &mut one[pq * line..][..line];
        let [sum, ..] = [&mut two[..across]];
        for (x, ks) in w.back.iter().enumerate() {
            combine(sum, ks, |r| &pick[r * across..][..across]);
            for (v, o) in sum.iter().zip(out[x..].iter_mut().step_by(m)) {
                *o = *v;
            }
        }
    }
    for p in 0..a {
        for (y, ks) in w.back.iter().enumerate() {
            let out = &mut two[(p * m + y) * line..][..line];
            combine(out, ks, |q| &one[(p * a + q) * line..][..line]);
        }
    }
    for (z, ks) in w.back.iter().enumerate() {
        for y in 0..m {
            let out = &mut last[(z * m + y) * line..][..line];
            combine(out, ks, |p| &two[(p * m + y) * line..][..line]);
        }
    }
}

/// The weights at each point, packed for [`multiply`].
fn turn_weights(conv: &Conv, w: &Winograd, out: &mut [f32], each: usize) {
    let a = w.m + 2;
    let inputs = conv.inputs;
    // Each point's weights are written on their own, so the weights are first
    // turned along the slices and rows only: 3 numbers left for each.
    let half: Vec<f32> = conv
        .weight
        .par_chunks_exact(27)
        .flat_map_iter(|k| {
            w.of_weight.iter().flat_map(move |z| {
                w.of_weight.iter().flat_map(move |y| {
                    (0..3).map(move |x| {
                        let mut sum = 0.0;
                        for (i, z) in z.iter().enumerate() {
                            for (j, y) in y.iter().enumerate() {
                                sum += z * y * k[(i * 3 + j) * 3 + x];
                            }
                        }
                        sum
                    })
                })
            })
        })
        .collect();
    out.par_chunks_exact_mut(each)
        .enumerate()
        .for_each(|(p, out)| {
            let (pq, r) = (p / a, w.of_weight[p % a]);
            for (i, k) in half.chunks_exact(a * a * 3).enumerate() {
                let k = &k[pq * 3..][..3];
                out[packed_at(i / inputs, i % inputs, inputs)] =
                    r[0] * k[0] + r[1] * k[1] + r[2] * k[2];
            }
        });
}

/// As the sum it is: for a kernel of 1, and where the stride leaves little to
/// save.
fn direct(channels: &[&[f32]], size: [usize; 3], conv: &Conv, stride: usize) -> Map {
    let kernel = conv.kernel;
    let points = kernel.pow(3);
    let reach = kernel / 2;
    let inputs = conv.inputs * points;
    let mut weights = vec![0.0f32; packed_len(conv.outputs, inputs)];
    for (i, w) in conv.weight.iter().enumerate() {
        weights[packed_at(i / inputs, i % inputs, inputs)] = *w;
    }
    let to = size.map(|n| n.div_ceil(stride));
    let [_, rows, cols] = to;
    let high = conv.outputs.next_multiple_of(HIGH);
    let arch = Arch::new();
    let mut values = vec![0.0f32; conv.outputs * to.iter().product::<usize>()];
    let voxels = to.iter().product();
    slabs(&mut values, voxels, rows * cols)
        .into_par_iter()
        .enumerate()
        .for_each_init(
            || (vec![0.0f32; inputs * WIDE], vec![0.0f32; high * WIDE]),
            |(near, sums), (z, mut out)| {
                for y in 0..rows {
                    for first in (0..cols).step_by(WIDE) {
                        let n = WIDE.min(cols - first);
                        for (c, channel) in channels.iter().enumerate() {
                            for k in 0..points {
                                let at = [
                                    z * stride + k / kernel / kernel,
                                    y * stride + k / kernel % kernel,
                                    first * stride + k % kernel,
                                ];
                                let row = &mut near[(c * points + k) * WIDE..][..n];
                                pick(
                                    channel,
                                    size,
                                    at.map(|v| v.wrapping_sub(reach)),
                                    stride,
                                    row,
                                );
                            }
                        }
                        multiply(arch, &weights, near, inputs, sums);
                        for (o, out) in out.iter_mut().enumerate() {
                            let bias = conv.bias.get(o).copied().unwrap_or(0.0);
                            let out = &mut out[y * cols + first..][..n];
                            for (v, s) in out.iter_mut().zip(&sums[o * WIDE..]) {
                                *v = s + bias;
                            }
                        }
                    }
                }
            },
        );
    Map::new(conv.outputs, to, values)
}

/// Every `stride`th voxel along a row from `at`, 0 outside the map.
fn pick(channel: &[f32], size: [usize; 3], at: [usize; 3], stride: usize, out: &mut [f32]) {
    let [z, y, x] = at;
    if z >= size[0] || y >= size[1] {
        out.fill(0.0);
        return;
    }
    let row = &channel[(z * size[1] + y) * size[2]..][..size[2]];
    if stride == 1 && x < row.len() && x + out.len() <= row.len() {
        out.copy_from_slice(&row[x..x + out.len()]);
        return;
    }
    for (i, o) in out.iter_mut().enumerate() {
        *o = row.get(x.wrapping_add(i * stride)).copied().unwrap_or(0.0);
    }
}

/// Instance normalisation: each channel is brought to a mean of 0 and a
/// variance of 1, then scaled and moved by its weight and bias. With `leaky`,
/// values below 0 are then made a hundredth of what they are.
pub fn normalise(map: &mut Map, weight: &[f32], bias: &[f32], leaky: bool) {
    let n = map.voxels();
    let arch = Arch::new();
    map.values
        .par_chunks_exact_mut(n)
        .zip(weight.par_iter().zip(bias))
        .for_each(|(values, (weight, bias))| {
            arch.dispatch(
                #[inline(always)]
                || {
                    let mean = total(values, |v| v) / n as f64;
                    let m = mean as f32;
                    let variance = total(values, |v| (v - m) * (v - m)) / n as f64;
                    let scale = weight / (variance + 1e-5).sqrt() as f32;
                    let below = if leaky { 0.01 } else { 1.0 };
                    for v in values {
                        let x = (*v - m) * scale + bias;
                        *v = if x < 0.0 { x * below } else { x };
                    }
                },
            );
        });
}

/// The sum over all values, in short runs so that rounding doesn't add up.
#[inline(always)]
fn total(values: &[f32], of: impl Fn(f32) -> f32) -> f64 {
    values
        .chunks(1024)
        .map(|run| {
            let mut sums = [0.0f32; 16];
            let (whole, rest) = run.as_chunks::<16>();
            for part in whole {
                for (s, v) in sums.iter_mut().zip(part) {
                    *s += of(*v);
                }
            }
            f64::from(sums.iter().sum::<f32>())
                + rest.iter().map(|v| f64::from(of(*v))).sum::<f64>()
        })
        .sum()
}

/// Add `other` to `map`; then, as in [`normalise`], shrink what is below 0.
pub fn add_leaky(map: &mut Map, other: &Map) {
    assert_eq!((map.channels, map.size), (other.channels, other.size));
    let n = map.voxels();
    map.values
        .par_chunks_exact_mut(n)
        .zip(other.values.par_chunks_exact(n))
        .for_each(|(a, b)| {
            for (a, b) in a.iter_mut().zip(b) {
                let x = *a + b;
                *a = if x < 0.0 { x * 0.01 } else { x };
            }
        });
}

/// The mean of each block of 2 × 2 × 2 voxels.
pub fn halve(map: &Map) -> Map {
    let size = map.size.map(|n| n / 2);
    let [_, rows, cols] = map.size;
    let values = map
        .values
        .par_chunks_exact(map.voxels())
        .flat_map_iter(|channel| {
            (0..size[0]).flat_map(move |z| {
                (0..size[1]).flat_map(move |y| {
                    (0..size[2]).map(move |x| {
                        let at = |i: usize| {
                            let row = (2 * z + i / 2) * rows + 2 * y + i % 2;
                            channel[row * cols + 2 * x] + channel[row * cols + 2 * x + 1]
                        };
                        (at(0) + at(1) + at(2) + at(3)) / 8.0
                    })
                })
            })
        })
        .collect();
    Map::new(map.channels, size, values)
}

/// Twice as many voxels in every direction, each block of 2 × 2 × 2 made from
/// one voxel (a transposed convolution). `weight` is by input, output, slice,
/// row and column.
pub fn double(map: &Map, outputs: usize, weight: &[f32], bias: &[f32]) -> Map {
    let inputs = map.channels;
    assert_eq!(weight.len(), inputs * outputs * 8);
    // As a convolution of 1 that gives the 8 voxels as 8 channels.
    let mut turned = vec![0.0f32; weight.len()];
    for (i, of) in weight.chunks_exact(outputs * 8).enumerate() {
        for (o, w) in of.iter().enumerate() {
            turned[o * inputs + i] = *w;
        }
    }
    let flat = conv(
        &[map],
        &Conv {
            outputs: outputs * 8,
            inputs,
            kernel: 1,
            weight: turned,
            bias: bias.iter().flat_map(|b| [*b; 8]).collect(),
        },
        1,
    );
    let from = map.voxels();
    let size = map.size.map(|n| 2 * n);
    let [_, rows, cols] = map.size;
    let mut values = vec![0.0f32; outputs * from * 8];
    values
        .par_chunks_exact_mut(from * 8)
        .zip(flat.values.par_chunks_exact(from * 8))
        .for_each(|(out, eight)| {
            for (i, row) in out.chunks_exact_mut(2 * cols).enumerate() {
                let (z, y) = (i / (2 * rows), i % (2 * rows));
                let corner = (z % 2) * 4 + (y % 2) * 2;
                let at = (z / 2 * rows + y / 2) * cols;
                let left = &eight[corner * from + at..][..cols];
                let right = &eight[(corner + 1) * from + at..][..cols];
                for (o, (l, r)) in row
                    .as_chunks_mut::<2>()
                    .0
                    .iter_mut()
                    .zip(left.iter().zip(right))
                {
                    *o = [*l, *r];
                }
            }
        });
    Map::new(outputs, size, values)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Numbers with no pattern to them, between -1 and 1.
    fn numbers(n: usize, seed: u32) -> Vec<f32> {
        let mut x = seed.wrapping_mul(2_654_435_761) | 1;
        (0..n)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                (f64::from(x) / f64::from(u32::MAX) * 2.0 - 1.0) as f32
            })
            .collect()
    }

    /// The convolution by its definition.
    fn plain(map: &Map, c: &Conv, stride: usize) -> Vec<f32> {
        let to = map.size.map(|n| n.div_ceil(stride));
        let (k, reach) = (c.kernel, (c.kernel / 2) as isize);
        let mut out = Vec::new();
        for o in 0..c.outputs {
            for i in 0..to.iter().product::<usize>() {
                let at = [i / (to[1] * to[2]), i / to[2] % to[1], i % to[2]];
                let mut sum = 0.0f64;
                for n in 0..c.inputs {
                    for p in 0..k.pow(3) {
                        let step = [p / k / k, p / k % k, p % k];
                        let from: Vec<isize> = (0..3)
                            .map(|d| (at[d] * stride + step[d]) as isize - reach)
                            .collect();
                        if (0..3).all(|d| (0..map.size[d] as isize).contains(&from[d])) {
                            let v = (from[0] * map.size[1] as isize + from[1])
                                * map.size[2] as isize
                                + from[2];
                            let w = c.weight[(o * c.inputs + n) * k.pow(3) + p];
                            let v = map.values[n * map.voxels() + v as usize];
                            sum += f64::from(w) * f64::from(v);
                        }
                    }
                }
                out.push(sum as f32 + c.bias.get(o).copied().unwrap_or(0.0));
            }
        }
        out
    }

    #[test]
    fn convolves_as_the_definition_says() {
        for (size, inputs, outputs) in [
            ([6, 7, 9], 3, 5),
            ([13, 8, 37], 2, 9),
            ([3, 1, 2], 1, 8),
            ([9, 70, 19], 2, 3),
        ] {
            let voxels: usize = size.iter().product();
            let map = Map::new(inputs, size, numbers(inputs * voxels, 1));
            for (kernel, stride) in [(3, 1), (3, 2), (1, 1)] {
                let c = Conv {
                    outputs,
                    inputs,
                    kernel,
                    weight: numbers(outputs * inputs * kernel.pow(3), 2),
                    bias: if kernel == 1 {
                        vec![]
                    } else {
                        numbers(outputs, 3)
                    },
                };
                let want = plain(&map, &c, stride);
                let mut got = vec![conv(&[&map], &c, stride)];
                if (kernel, stride) == (3, 1) {
                    let channels: Vec<&[f32]> = map.values.chunks_exact(voxels).collect();
                    got.push(winograd(&channels, size, &c, &TWO));
                    got.push(winograd(&channels, size, &c, &FOUR));
                }
                for got in got {
                    assert_eq!(got.size, size.map(|n| n.div_ceil(stride)));
                    for (a, b) in got.values.iter().zip(&want) {
                        assert!(
                            (a - b).abs() < 2e-4,
                            "{a} for {b}, {size:?} {kernel} {stride}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn two_maps_are_taken_as_one() {
        let size = [4, 6, 8];
        let all = Map::new(5, size, numbers(5 * 192, 4));
        let a = Map::new(2, size, all.values[..2 * 192].to_vec());
        let b = Map::new(3, size, all.values[2 * 192..].to_vec());
        let c = Conv {
            outputs: 4,
            inputs: 5,
            kernel: 3,
            weight: numbers(4 * 5 * 27, 5),
            bias: numbers(4, 6),
        };
        assert_eq!(conv(&[&a, &b], &c, 1), conv(&[&all], &c, 1));
    }

    #[test]
    fn normalises_each_channel() {
        let mut map = Map::new(2, [1, 2, 2], vec![1.0, 2.0, 3.0, 4.0, 5.0, 5.0, 5.0, 5.0]);
        normalise(&mut map, &[2.0, 1.0], &[1.0, -1.0], true);
        let s = 2.0 / (1.25f32 + 1e-5).sqrt();
        let want = [
            (1.0 - 1.5 * s) * 0.01,
            1.0 - 0.5 * s,
            1.0 + 0.5 * s,
            1.0 + 1.5 * s,
        ];
        for (a, b) in map.values.iter().zip(want.iter().chain(&[-0.01; 4])) {
            assert!((a - b).abs() < 1e-5, "{a} for {b}");
        }
    }

    #[test]
    fn halves_and_doubles() {
        let map = Map::new(1, [2, 2, 4], (0..16).map(|v| v as f32).collect());
        assert_eq!(halve(&map).values, [6.5, 8.5]);
        let one = Map::new(2, [1, 1, 1], vec![2.0, 3.0]);
        let weight: Vec<f32> = (0..16).map(|v| v as f32).collect();
        let got = double(&one, 1, &weight, &[1.0]);
        assert_eq!(got.size, [2, 2, 2]);
        let want: Vec<f32> = (0..8).map(|v| (2 * v + 3 * (v + 8) + 1) as f32).collect();
        assert_eq!(got.values, want);
    }
}
