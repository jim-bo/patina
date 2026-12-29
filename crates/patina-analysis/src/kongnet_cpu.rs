//! The convolution of each channel by itself, on the processor.

use candle_core::{Result, Tensor};
use pulp::Arch;
use rayon::prelude::*;

use crate::mult::{HIGH, WIDE, multiply, packed_at, packed_len};

/// Each channel of `x` with its own 3 x 3 weights. With a stride of 2 the
/// extra row and column of padding go last, as TensorFlow has it.
pub fn each_channel(x: &Tensor, weight: &Tensor, stride: usize) -> Result<Tensor> {
    let (n, channels, h, w) = x.dims4()?;
    let (oh, ow) = (h / stride, w / stride);
    let before = usize::from(stride == 1);
    let values: Vec<f32> = x.flatten_all()?.to_vec1()?;
    let weights: Vec<f32> = weight.flatten_all()?.to_vec1()?;
    let mut out = vec![0f32; n * channels * oh * ow];
    out.par_chunks_mut(oh * ow)
        .zip(values.par_chunks(h * w))
        .enumerate()
        .for_each(|(i, (out, map))| {
            let k = &weights[i % channels * 9..][..9];
            // A row and a column of nothing around the map.
            let wide = w + 2;
            let mut padded = vec![0f32; wide * (h + 2)];
            for (y, row) in map.chunks_exact(w).enumerate() {
                padded[(y + before) * wide + before..][..w].copy_from_slice(row);
            }
            for (y, out) in out.chunks_exact_mut(ow).enumerate() {
                for (j, k) in k.as_chunks::<3>().0.iter().enumerate() {
                    let row = &padded[(y * stride + j) * wide..][..wide];
                    if stride == 1 {
                        let near = row.windows(3);
                        for (o, v) in out.iter_mut().zip(near) {
                            *o += v[0] * k[0] + v[1] * k[1] + v[2] * k[2];
                        }
                    } else {
                        let near = row.windows(3).step_by(2);
                        for (o, v) in out.iter_mut().zip(near) {
                            *o += v[0] * k[0] + v[1] * k[1] + v[2] * k[2];
                        }
                    }
                }
            }
        });
    Tensor::from_vec(out, (n, channels, oh, ow), x.device())
}

/// Side of the squares [`conv3`] works out at once, and of the squares of
/// the map each needs.
const OUT: usize = 4;
const IN: usize = OUT + 2;
/// How many numbers say what a square holds.
const POINTS: usize = IN * IN;

/// One number for each of [`WIDE`] squares, which are worked on together.
type Row = [f32; WIDE];

/// The weights of a 3 x 3 convolution that keeps the map's size, in the form
/// Winograd's method takes, which needs a quarter of the multiplications
/// (Lavin and Gray 2016, <https://arxiv.org/abs/1509.09308>, F(4 x 4, 3 x 3)).
pub struct Weights {
    taken: usize,
    made: usize,
    /// For each point, as [`multiply`] reads them.
    packed: Vec<f32>,
}

impl Weights {
    pub fn new(weight: &Tensor) -> Result<Self> {
        const G: [[f64; 3]; IN] = [
            [1.0 / 4.0, 0.0, 0.0],
            [-1.0 / 6.0, -1.0 / 6.0, -1.0 / 6.0],
            [-1.0 / 6.0, 1.0 / 6.0, -1.0 / 6.0],
            [1.0 / 24.0, 1.0 / 12.0, 1.0 / 6.0],
            [1.0 / 24.0, -1.0 / 12.0, 1.0 / 6.0],
            [0.0, 0.0, 1.0],
        ];
        let (made, taken, _, _) = weight.dims4()?;
        let values: Vec<f32> = weight.flatten_all()?.to_vec1()?;
        let each = packed_len(made, taken);
        let mut packed = vec![0f32; POINTS * each];
        packed
            .par_chunks_mut(each)
            .enumerate()
            .for_each(|(p, packed)| {
                for (at, k) in values.as_chunks::<9>().0.iter().enumerate() {
                    let (row, column) = (G[p / IN], G[p % IN]);
                    let parts = k.iter().enumerate();
                    let sum: f64 = parts
                        .map(|(i, k)| row[i / 3] * column[i % 3] * f64::from(*k))
                        .sum();
                    packed[packed_at(at / taken, at % taken, taken)] = sum as f32;
                }
            });
        Ok(Self {
            taken,
            made,
            packed,
        })
    }
}

/// The weights of a 1 x 1 convolution, as [`multiply`] reads them.
pub struct Mix {
    taken: usize,
    made: usize,
    packed: Vec<f32>,
}

impl Mix {
    /// From `(out, in, 1, 1)`.
    pub fn new(weight: &Tensor) -> Result<Self> {
        let (made, taken, _, _) = weight.dims4()?;
        let values: Vec<f32> = weight.flatten_all()?.to_vec1()?;
        let mut packed = vec![0f32; packed_len(made, taken)];
        for (at, k) in values.iter().enumerate() {
            packed[packed_at(at / taken, at % taken, taken)] = *k;
        }
        Ok(Self {
            taken,
            made,
            packed,
        })
    }
}

/// Places one task of [`conv1`] works out.
const PLACES: usize = 4 * WIDE;

/// A 1 x 1 convolution.
pub fn conv1(x: &Tensor, mix: &Mix) -> Result<Tensor> {
    let (n, taken, h, w) = x.dims4()?;
    let (made, places) = (mix.made, h * w);
    if taken != mix.taken {
        candle_core::bail!("{taken} channels for weights of {}", mix.taken);
    }
    let high = made.next_multiple_of(HIGH);
    let arch = Arch::new();
    let values: Vec<f32> = x.flatten_all()?.to_vec1()?;
    let mut out = vec![0f32; n * made * places];
    let tasks = parts(&mut out, made, places, PLACES);
    let bands = tasks.len() / n;
    tasks.into_par_iter().enumerate().for_each_init(
        || (vec![], vec![]),
        |(inner, product), (task, mut out)| {
            let map = &values[task / bands * taken * places..][..taken * places];
            let (from, many) = (task % bands * PLACES, out[0].len());
            let blocks = many.div_ceil(WIDE);
            inner.resize(blocks * taken * WIDE, 0f32);
            product.resize(blocks * high * WIDE, 0f32);
            for (c, plane) in map.chunks_exact(places).enumerate() {
                for (b, part) in plane[from..from + many].chunks(WIDE).enumerate() {
                    inner[(b * taken + c) * WIDE..][..part.len()].copy_from_slice(part);
                }
            }
            multiply(arch, &mix.packed, inner, taken, product);
            for (c, out) in out.iter_mut().enumerate() {
                for (b, part) in out.chunks_mut(WIDE).enumerate() {
                    part.copy_from_slice(&product[(b * high + c) * WIDE..][..part.len()]);
                }
            }
        },
    );
    Tensor::from_vec(out, (n, made, h, w), x.device())
}

/// Split maps of `channels` channels of `places` each into tasks of `run`
/// places: each gets its part of every channel of one map.
fn parts(out: &mut [f32], channels: usize, places: usize, run: usize) -> Vec<Vec<&mut [f32]>> {
    let mut tasks: Vec<Vec<&mut [f32]>> = Vec::new();
    for map in out.chunks_exact_mut(channels * places) {
        let first = tasks.len();
        for channel in map.chunks_exact_mut(places) {
            for (i, part) in channel.chunks_mut(run).enumerate() {
                if tasks.len() == first + i {
                    tasks.push(Vec::with_capacity(channels));
                }
                tasks[first + i].push(part);
            }
        }
    }
    tasks
}

#[inline(always)]
fn each(f: impl Fn(usize) -> f32) -> Row {
    std::array::from_fn(f)
}

/// One direction of the map's transform.
#[inline(always)]
fn into([a, b, c, d, e, f]: [&Row; IN]) -> [Row; IN] {
    [
        each(|i| 4.0 * a[i] - 5.0 * c[i] + e[i]),
        each(|i| (d[i] - 4.0 * b[i]) + (e[i] - 4.0 * c[i])),
        each(|i| (4.0 * b[i] - d[i]) + (e[i] - 4.0 * c[i])),
        each(|i| 2.0 * (d[i] - b[i]) + (e[i] - c[i])),
        each(|i| 2.0 * (b[i] - d[i]) + (e[i] - c[i])),
        each(|i| 4.0 * b[i] - 5.0 * d[i] + f[i]),
    ]
}

/// And of the way back.
#[inline(always)]
fn back([a, b, c, d, e, f]: [&Row; IN]) -> [Row; OUT] {
    [
        each(|i| a[i] + (b[i] + c[i]) + (d[i] + e[i])),
        each(|i| (b[i] - c[i]) + 2.0 * (d[i] - e[i])),
        each(|i| (b[i] + c[i]) + 4.0 * (d[i] + e[i])),
        each(|i| (b[i] - c[i]) + 8.0 * (d[i] - e[i]) + f[i]),
    ]
}

/// A 3 x 3 convolution that keeps the map's size.
pub fn conv3(x: &Tensor, weights: &Weights) -> Result<Tensor> {
    let (n, taken, h, w) = x.dims4()?;
    let made = weights.made;
    if taken != weights.taken {
        candle_core::bail!("{taken} channels for weights of {}", weights.taken);
    }
    let high = made.next_multiple_of(HIGH);
    let each = packed_len(made, taken);
    let arch = Arch::new();
    let values: Vec<f32> = x.flatten_all()?.to_vec1()?;
    // Rows of squares done together: enough to fill the product's width.
    let across = w.div_ceil(OUT);
    let together = WIDE.div_ceil(across);
    let mut out = vec![0f32; n * made * h * w];

    let tasks = parts(&mut out, made, h * w, together * OUT * w);
    let bands = tasks.len() / n;
    tasks.into_par_iter().enumerate().for_each_init(
        || (vec![], vec![]),
        |(inner, product), (task, mut out)| {
            let map = &values[task / bands * taken * h * w..][..taken * h * w];
            let top = task % bands * together;
            let lines = out[0].len().div_ceil(OUT * w);
            let squares = lines * across;
            for first in (0..squares).step_by(WIDE) {
                let many = WIDE.min(squares - first);
                let place = |lane: usize| {
                    let s = first + lane;
                    (s / across, s % across)
                };
                inner.resize(POINTS * taken * WIDE, 0f32);
                product.resize(POINTS * high * WIDE, 0f32);
                arch.dispatch(
                    #[inline(always)]
                    || {
                        for (c, plane) in map.chunks_exact(h * w).enumerate() {
                            let mut d = [[[0f32; WIDE]; IN]; IN];
                            for lane in 0..many {
                                let (line, sx) = place(lane);
                                for (j, d) in d.iter_mut().enumerate() {
                                    // Nothing before the map or after it.
                                    let y = ((top + line) * OUT + j).wrapping_sub(1);
                                    if y >= h {
                                        continue;
                                    }
                                    let row = &plane[y * w..][..w];
                                    for (i, d) in d.iter_mut().enumerate() {
                                        let x = (sx * OUT + i).wrapping_sub(1);
                                        d[lane] = row.get(x).copied().unwrap_or(0.0);
                                    }
                                }
                            }
                            let rows = d.each_ref().map(|d| into(d.each_ref()));
                            #[allow(clippy::needless_range_loop)]
                            for i in 0..IN {
                                let column = into(std::array::from_fn(|j| &rows[j][i]));
                                for (j, v) in column.iter().enumerate() {
                                    let at = ((j * IN + i) * taken + c) * WIDE;
                                    inner[at..][..WIDE].copy_from_slice(v);
                                }
                            }
                        }
                    },
                );
                for p in 0..POINTS {
                    multiply(
                        arch,
                        &weights.packed[p * each..][..each],
                        &inner[p * taken * WIDE..][..taken * WIDE],
                        taken,
                        &mut product[p * high * WIDE..][..high * WIDE],
                    );
                }
                let rows_of = product.as_chunks::<WIDE>().0;
                arch.dispatch(
                    #[inline(always)]
                    || {
                        for (c, out) in out.iter_mut().enumerate() {
                            let rows: [[Row; OUT]; IN] = std::array::from_fn(|j| {
                                back(std::array::from_fn(|i| &rows_of[(j * IN + i) * high + c]))
                            });
                            #[allow(clippy::needless_range_loop)]
                            for i in 0..OUT {
                                let column = back(std::array::from_fn(|j| &rows[j][i]));
                                for (lane, (line, sx)) in (0..many).map(place).enumerate() {
                                    let x = sx * OUT + i;
                                    if x >= w {
                                        continue;
                                    }
                                    for (j, v) in column.iter().enumerate() {
                                        if let Some(o) = out.get_mut((line * OUT + j) * w + x) {
                                            *o = v[lane];
                                        }
                                    }
                                }
                            }
                        }
                    },
                );
            }
        },
    );
    Tensor::from_vec(out, (n, made, h, w), x.device())
}

#[cfg(test)]
mod tests {
    use super::*;
    use candle_core::Device;

    fn made_up(dims: (usize, usize, usize, usize), k: f64) -> Tensor {
        let n = dims.0 * dims.1 * dims.2 * dims.3;
        let v = (0..n).map(|i| (i as f64 * k).sin() as f32);
        Tensor::from_iter(v, &Device::Cpu)
            .and_then(|t| t.reshape(dims))
            .unwrap()
    }

    fn apart(a: &Tensor, b: &Tensor) -> f32 {
        assert_eq!(a.dims(), b.dims());
        let d = (a - b).unwrap().abs().unwrap();
        d.flatten_all().unwrap().max(0).unwrap().to_vec0().unwrap()
    }

    #[test]
    fn a_convolution_done_the_short_way_is_the_same() {
        // Sides that are and are not whole squares, and more than one map.
        for (h, w) in [(8, 8), (9, 14), (3, 40)] {
            let x = made_up((2, 5, h, w), 0.7);
            let k = made_up((7, 5, 3, 3), 1.3);
            let short = conv3(&x, &Weights::new(&k).unwrap()).unwrap();
            assert!(apart(&short, &x.conv2d(&k, 1, 1, 1, 1).unwrap()) < 1e-4);
        }
    }

    #[test]
    fn mixing_channels_is_a_convolution_of_one_pixel() {
        let (x, k) = (made_up((2, 5, 9, 31), 0.7), made_up((11, 5, 1, 1), 1.3));
        let short = conv1(&x, &Mix::new(&k).unwrap()).unwrap();
        assert!(apart(&short, &x.conv2d(&k, 0, 1, 1, 1).unwrap()) < 1e-5);
    }

    #[test]
    fn channels_by_themselves_are_as_in_groups() {
        let (x, k) = (made_up((2, 6, 10, 12), 0.7), made_up((6, 1, 3, 3), 1.3));
        let one = each_channel(&x, &k, 1).unwrap();
        assert!(apart(&one, &x.conv2d(&k, 1, 1, 1, 6).unwrap()) < 1e-5);
        let two = each_channel(&x, &k, 2).unwrap();
        let padded = x.pad_with_zeros(2, 0, 1).unwrap();
        let padded = padded.pad_with_zeros(3, 0, 1).unwrap();
        assert!(apart(&two, &padded.conv2d(&k, 0, 2, 1, 6).unwrap()) < 1e-5);
    }
}
