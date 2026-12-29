//! KongNet (Lv et al., Medical Image Analysis 2026), a network that finds
//! nuclei on H&E and says what type of cell each belongs to, built natively
//! from the PyTorch file its authors publish and run with candle.
//!
//! An EfficientNetV2-L encoder is shared by one decoder for each type of
//! cell. For every pixel, a decoder says how likely it is to be in a nucleus
//! of its type, on such a nucleus's edge, and at its centre. It follows
//! `KongNet.forward` in <https://github.com/Jiaqi-Lv/KongNet_Inference_Main>
//! and `tf_efficientnetv2_l` in timm.
//!
//! A batch normalisation after a convolution is a scale and a shift for each
//! channel once training is over, so both are folded into the convolution.

use std::path::Path;

use candle_core::pickle::PthTensors;
use candle_core::{D, DType, Device, Tensor};
use candle_nn::ops;
use patina_core::analysis::CANCELLED;
use rayon::prelude::*;

use crate::cellpose::taper_mask;
use crate::image::Image;
use crate::kongnet_cpu;
use crate::net::{Network, Output};

/// Side of the tiles the network learnt from, and is given.
pub const TILE: usize = 256;
/// Maps of each decoder: in a nucleus, on its edge, at its centre.
pub const MAPS: usize = 3;
/// Tiles beside each other share at least this many pixels.
const SHARED: usize = 32;
/// Tiles a graphics card is given together.
const AT_ONCE: usize = 9;

/// What timm and PyTorch add to a variance before its root is taken.
const ENCODER_EPS: f64 = 1e-3;
const DECODER_EPS: f64 = 1e-5;

const MEAN: [f32; 3] = [0.485, 0.456, 0.406];
const SD: [f32; 3] = [0.229, 0.224, 0.225];

type Result<T> = std::result::Result<T, String>;
type Out = candle_core::Result<Tensor>;

fn e(err: candle_core::Error) -> String {
    err.to_string()
}

enum Weight {
    /// `(out, in, side, side)`.
    Plain(Tensor),
    /// On the processor: 1 x 1, and 3 x 3 that keeps the size.
    Mix(kongnet_cpu::Mix),
    Turned(kongnet_cpu::Weights),
}

/// A convolution of 1 x 1 or 3 x 3 whose map keeps its size, or is halved.
struct Conv {
    weight: Weight,
    /// Channels in and out.
    channels: [usize; 2],
    /// `(1, channels, 1, 1)`.
    bias: Tensor,
    side: usize,
    stride: usize,
    /// Each channel by itself.
    alone: bool,
}

impl Conv {
    fn forward(&self, x: &Tensor) -> Out {
        let y = match &self.weight {
            Weight::Mix(w) => kongnet_cpu::conv1(x, w)?,
            Weight::Turned(w) => kongnet_cpu::conv3(x, w)?,
            Weight::Plain(w) if self.alone => self.each_channel(x, w)?,
            // TensorFlow's padding: the extra row and column go last.
            Weight::Plain(w) if self.stride == 2 => x
                .pad_with_zeros(2, 0, 1)?
                .pad_with_zeros(3, 0, 1)?
                .conv2d(w, 0, 2, 1, 1)?,
            Weight::Plain(w) => x.conv2d(w, self.side / 2, 1, 1, 1)?,
        };
        y.broadcast_add(&self.bias)
    }

    /// The map moved nine ways, each times its weight. candle would run each
    /// channel as a convolution of its own, and there are over a thousand.
    fn each_channel(&self, x: &Tensor, weight: &Tensor) -> Out {
        if x.device().is_cpu() {
            return kongnet_cpu::each_channel(x, weight, self.stride);
        }
        let (_, channels, h, w) = x.dims4()?;
        let before = usize::from(self.stride == 1);
        let x = x
            .pad_with_zeros(2, before, 1)?
            .pad_with_zeros(3, before, 1)?;
        let mut sum: Option<Tensor> = None;
        for i in 0..9 {
            let (dy, dx) = (i / 3, i % 3);
            let moved = if self.stride == 1 {
                x.narrow(2, dy, h)?.narrow(3, dx, w)?
            } else {
                let every = |n: usize, d: usize| {
                    Tensor::from_iter((0..n / 2).map(|k| (2 * k + d) as u32), x.device())
                };
                x.index_select(&every(h, dy)?, 2)?
                    .index_select(&every(w, dx)?, 3)?
            };
            let weight = weight
                .narrow(2, dy, 1)?
                .narrow(3, dx, 1)?
                .reshape((1, channels, 1, 1))?;
            let part = moved.broadcast_mul(&weight)?;
            sum = Some(match sum {
                Some(s) => (s + part)?,
                None => part,
            });
        }
        sum.ok_or_else(|| candle_core::Error::Msg("no weights".into()))
    }
}

fn mean_of_map(x: &Tensor) -> Out {
    x.flatten_from(2)?
        .mean_keepdim(D::Minus1)?
        .unsqueeze(D::Minus1)
}

/// Scales each channel by what the whole map holds.
struct Squeeze {
    reduce: Conv,
    expand: Conv,
}

/// A block of the encoder.
struct Block {
    /// Convolutions, each followed by SiLU except the last of a block that
    /// has more than one.
    convs: Vec<Conv>,
    /// After the second convolution.
    squeeze: Option<Squeeze>,
    /// What came in is added to what comes out.
    skip: bool,
}

impl Block {
    fn forward(&self, x: &Tensor) -> Out {
        let mut y = x.clone();
        for (i, conv) in self.convs.iter().enumerate() {
            y = conv.forward(&y)?;
            if i == 0 || i + 1 < self.convs.len() {
                y = ops::silu(&y)?;
            }
            if let (1, Some(s)) = (i, &self.squeeze) {
                let all = ops::silu(&s.reduce.forward(&mean_of_map(&y)?)?)?;
                let scale = ops::sigmoid(&s.expand.forward(&all)?)?;
                y = y.broadcast_mul(&scale)?;
            }
        }
        if self.skip { y + x } else { Ok(y) }
    }
}

/// "Squeeze and excitation" over channels and over places, added.
struct Attention {
    reduce: Conv,
    expand: Conv,
    place: Conv,
}

impl Attention {
    fn forward(&self, x: &Tensor) -> Out {
        let all = self.reduce.forward(&mean_of_map(x)?)?.relu()?;
        let channels = ops::sigmoid(&self.expand.forward(&all)?)?;
        let places = ops::sigmoid(&self.place.forward(x)?)?;
        x.broadcast_mul(&channels.broadcast_add(&places)?)
    }
}

/// One step of a decoder, which doubles the map's side.
struct Up {
    widen: Conv,
    smooth: Conv,
    joined: Attention,
    convs: [Conv; 2],
    last: Attention,
}

impl Up {
    fn forward(&self, x: &Tensor, skip: Option<&Tensor>) -> Out {
        let act = |c: &Conv, x: &Tensor| ops::silu(&c.forward(x)?);
        let mut x = act(&self.smooth, &ops::pixel_shuffle(&act(&self.widen, x)?, 2)?)?;
        if let Some(skip) = skip {
            x = self.joined.forward(&Tensor::cat(&[&x, skip], 1)?)?;
        }
        self.last
            .forward(&act(&self.convs[1], &act(&self.convs[0], &x)?)?)
    }
}

struct Decoder {
    center: Attention,
    ups: Vec<Up>,
    head: Conv,
}

/// The network, without the decoders nobody asked for.
pub struct KongNet {
    outputs: Vec<String>,
    stem: Conv,
    stages: Vec<Vec<Block>>,
    decoders: Vec<Decoder>,
    device: Device,
}

/// The file's tensors, by name.
struct Weights<'a> {
    file: PthTensors,
    path: &'a Path,
    device: Device,
}

impl Weights<'_> {
    fn bad(&self, why: impl std::fmt::Display) -> String {
        format!("{}: {why}", self.path.display())
    }

    fn has(&self, name: &str) -> bool {
        self.file.tensor_infos().contains_key(name)
    }

    fn get(&self, name: &str) -> Result<Tensor> {
        let t = self.file.get(name).map_err(e)?;
        t.ok_or_else(|| self.bad(format!("no {name}: another network's file")))?
            .to_dtype(DType::F32)
            .map_err(e)
    }

    fn conv(&self, name: &str, norm: Option<(&str, f64)>, stride: usize) -> Result<Conv> {
        let mut weight = self.get(&format!("{name}.weight"))?;
        let (out, each, side, _) = weight.dims4().map_err(e)?;
        let bias = match norm {
            None => self.get(&format!("{name}.bias"))?,
            Some((norm, eps)) => {
                let part = |p: &str| self.get(&format!("{norm}.{p}"));
                let (scale, shift) = (part("weight")?, part("bias")?);
                let (mean, var) = (part("running_mean")?, part("running_var")?);
                (|| {
                    let scale = (scale / (var + eps)?.sqrt()?)?;
                    weight = weight.broadcast_mul(&scale.reshape((out, 1, 1, 1))?)?;
                    shift - (mean * scale)?
                })()
                .map_err(e)?
            }
        };
        let bias = bias.reshape((1, out, 1, 1)).map_err(e)?;
        let alone = side == 3 && each == 1;
        let cpu = self.device.is_cpu();
        let weight = if cpu && side == 1 {
            kongnet_cpu::Mix::new(&weight).map(Weight::Mix)
        } else if cpu && stride == 1 && !alone {
            kongnet_cpu::Weights::new(&weight).map(Weight::Turned)
        } else {
            weight.to_device(&self.device).map(Weight::Plain)
        };
        Ok(Conv {
            weight: weight.map_err(e)?,
            channels: [each, out],
            bias: bias.to_device(&self.device).map_err(e)?,
            side,
            stride,
            alone,
        })
    }

    fn attention(&self, name: &str) -> Result<Attention> {
        let conv = |p: &str| self.conv(&format!("{name}.attention.{p}"), None, 1);
        Ok(Attention {
            reduce: conv("cSE.1")?,
            expand: conv("cSE.3")?,
            place: conv("sSE.0")?,
        })
    }

    fn block(&self, name: &str, stride: usize) -> Result<Block> {
        let has = |p: &str| self.has(&format!("{name}.{p}.weight"));
        let conv = |p: &str, norm: &str, stride: usize| {
            let norm = format!("{name}.{norm}");
            self.conv(&format!("{name}.{p}"), Some((&norm, ENCODER_EPS)), stride)
        };
        let (convs, squeeze) = if has("conv") {
            (vec![conv("conv", "bn1", stride)?], None)
        } else if has("conv_exp") {
            let both = vec![
                conv("conv_exp", "bn1", stride)?,
                conv("conv_pwl", "bn2", 1)?,
            ];
            (both, None)
        } else {
            let all = vec![
                conv("conv_pw", "bn1", 1)?,
                conv("conv_dw", "bn2", stride)?,
                conv("conv_pwl", "bn3", 1)?,
            ];
            let squeeze = Squeeze {
                reduce: self.conv(&format!("{name}.se.conv_reduce"), None, 1)?,
                expand: self.conv(&format!("{name}.se.conv_expand"), None, 1)?,
            };
            (all, Some(squeeze))
        };
        let (first, last) = (&convs[0], &convs[convs.len() - 1]);
        Ok(Block {
            skip: stride == 1 && first.channels[0] == last.channels[1],
            convs,
            squeeze,
        })
    }

    fn decoder(&self, i: usize) -> Result<Decoder> {
        let mut ups = Vec::new();
        for k in 0.. {
            let name = format!("decoders.{i}.blocks.{k}");
            if !self.has(&format!("{name}.conv1.0.weight")) {
                break;
            }
            let conv = |p: &str| {
                let p = format!("{name}.{p}");
                self.conv(&format!("{p}.0"), Some((&format!("{p}.1"), DECODER_EPS)), 1)
            };
            ups.push(Up {
                widen: conv("up.conv1")?,
                smooth: conv("up.conv2")?,
                joined: self.attention(&format!("{name}.attention1"))?,
                convs: [conv("conv1")?, conv("conv2")?],
                last: self.attention(&format!("{name}.attention2"))?,
            });
        }
        Ok(Decoder {
            center: self.attention(&format!("decoders.{i}.center.attention"))?,
            ups,
            head: self.conv(&format!("heads.{i}.0"), None, 1)?,
        })
    }
}

/// How far each stage of EfficientNetV2 shrinks its map.
const STRIDES: [usize; 7] = [1, 2, 2, 2, 1, 2, 1];
/// The stages whose maps the decoders are given.
const KEPT: [usize; 5] = [0, 1, 2, 4, 6];

impl KongNet {
    /// Load the file its authors publish, with the decoders in `heads`.
    pub fn load(path: &Path, heads: &[usize]) -> Result<Self> {
        Self::load_on(path, heads, crate::device::device())
    }

    pub fn load_on(path: &Path, heads: &[usize], device: Device) -> Result<Self> {
        let bad = |err: candle_core::Error| format!("{}: {err}", path.display());
        let w = Weights {
            // Beside the weights is the state of their training, which is
            // twice as large and stays on the disk.
            file: PthTensors::new(path, Some("model")).map_err(bad)?,
            path,
            device: device.clone(),
        };
        let encoder = "encoder.model";
        let norm = format!("{encoder}.bn1");
        let stem = w.conv(
            &format!("{encoder}.conv_stem"),
            Some((&norm, ENCODER_EPS)),
            2,
        )?;
        let mut stages = Vec::new();
        for (s, stride) in STRIDES.into_iter().enumerate() {
            let mut blocks = Vec::new();
            for b in 0.. {
                let name = format!("{encoder}.blocks.{s}.{b}");
                if !w.has(&format!("{name}.bn1.weight")) {
                    break;
                }
                blocks.push(w.block(&name, if b == 0 { stride } else { 1 })?);
            }
            if blocks.is_empty() {
                return Err(w.bad("another network's file"));
            }
            stages.push(blocks);
        }
        let decoders = heads.iter().map(|&i| w.decoder(i)).collect::<Result<_>>()?;
        Ok(Self {
            outputs: vec!["maps".into()],
            stem,
            stages,
            decoders,
            device,
        })
    }

    /// The maps of each decoder, `(tiles, decoders * MAPS, TILE, TILE)`,
    /// from 0 to 1, for `tiles` square RGB tiles, 0 to 255, channels last.
    pub fn run(&self, pixels: &[f32], tiles: usize) -> Result<Vec<f32>> {
        if pixels.len() != tiles * TILE * TILE * 3 {
            return Err(format!("{tiles} tiles of {TILE} pixels expected"));
        }
        if tiles > 1 && self.device.is_cpu() {
            // Side by side, each small enough for the processor's cache.
            let one = pixels.par_chunks_exact(TILE * TILE * 3);
            let maps: Vec<Vec<f32>> = one.map(|t| self.run(t, 1)).collect::<Result<_>>()?;
            return Ok(maps.concat());
        }
        let mut x = Vec::with_capacity(pixels.len());
        for tile in pixels.as_chunks::<{ TILE * TILE * 3 }>().0 {
            for c in 0..3 {
                let plane = tile.iter().skip(c).step_by(3);
                x.extend(plane.map(|v| (v / 255.0 - MEAN[c]) / SD[c]));
            }
        }
        let _turn = crate::device::turn();
        self.forward(x, tiles)
            .and_then(|y| y.flatten_all()?.to_vec1())
            .map_err(e)
    }

    fn forward(&self, x: Vec<f32>, tiles: usize) -> Out {
        let x = Tensor::from_vec(x, (tiles, 3, TILE, TILE), &self.device)?;
        let mut x = ops::silu(&self.stem.forward(&x)?)?;
        let mut kept = Vec::new();
        for (s, blocks) in self.stages.iter().enumerate() {
            for b in blocks {
                x = b.forward(&x)?;
            }
            if KEPT.contains(&s) {
                kept.push(x.clone());
            }
        }
        let mut maps = Vec::new();
        for d in &self.decoders {
            let mut skips = kept.iter().rev().skip(1);
            let mut y = d.center.forward(&x)?;
            for up in &d.ups {
                y = up.forward(&y, skips.next())?;
            }
            maps.push(ops::sigmoid(&d.head.forward(&y)?)?);
        }
        Tensor::cat(&maps, 1)
    }
}

/// Where tiles start along a side, to cover it evenly.
fn starts(side: usize) -> Vec<usize> {
    let far = side - TILE;
    let steps = far.div_ceil(TILE - SHARED);
    (0..=steps).map(|i| far * i / steps.max(1)).collect()
}

/// Tiles put back together, one map after the other. Where tiles overlap, a
/// pixel is their mean, and counts for less near a tile's edge.
struct Stitched {
    width: usize,
    height: usize,
    sum: Vec<f32>,
    weight: Vec<f32>,
    taper: Vec<f32>,
}

impl Stitched {
    fn new(width: usize, height: usize) -> Self {
        Self {
            width,
            height,
            sum: Vec::new(),
            weight: vec![0.0; width * height],
            taper: taper_mask(TILE, TILE),
        }
    }

    fn add(&mut self, maps: &[f32], [x0, y0]: [usize; 2]) {
        let n = self.width * self.height;
        self.sum.resize(maps.len() / (TILE * TILE) * n, 0.0);
        for y in 0..TILE {
            let at = (y0 + y) * self.width + x0;
            let taper = &self.taper[y * TILE..][..TILE];
            for (w, t) in self.weight[at..].iter_mut().zip(taper) {
                *w += t;
            }
            for (m, map) in maps.as_chunks::<{ TILE * TILE }>().0.iter().enumerate() {
                let to = self.sum[m * n + at..].iter_mut();
                for ((v, new), t) in to.zip(&map[y * TILE..][..TILE]).zip(taper) {
                    *v += new * t;
                }
            }
        }
    }

    fn finish(mut self) -> Vec<f32> {
        for map in self.sum.chunks_exact_mut(self.weight.len()) {
            for (v, w) in map.iter_mut().zip(&self.weight) {
                *v /= w;
            }
        }
        self.sum
    }
}

/// On an image of any size from a tile up: one output, `(decoders * MAPS,
/// height, width)`.
impl Network for KongNet {
    fn run(&self, input: &Image) -> Result<Vec<Output>> {
        self.run_until(input, &|| false)
    }

    fn run_until(&self, input: &Image, stop: &(dyn Fn() -> bool + Sync)) -> Result<Vec<Output>> {
        let (w, h) = (input.width, input.height);
        if w < TILE || h < TILE || input.channels != 3 {
            return Err(format!("an RGB image of at least {TILE} x {TILE} expected"));
        }
        let places: Vec<[usize; 2]> = starts(h)
            .into_iter()
            .flat_map(|y| starts(w).into_iter().map(move |x| [x, y]))
            .collect();
        let tile = |[x, y]: [usize; 2]| {
            (y..y + TILE).flat_map(move |y| input.data[(y * w + x) * 3..][..TILE * 3].iter())
        };
        let maps = if self.device.is_cpu() {
            let one = |p: &[usize; 2]| {
                if stop() {
                    return Err(CANCELLED.into());
                }
                KongNet::run(self, &tile(*p).copied().collect::<Vec<f32>>(), 1)
            };
            places.par_iter().map(one).collect::<Result<Vec<_>>>()?
        } else {
            let mut maps = Vec::new();
            for places in places.chunks(AT_ONCE) {
                if stop() {
                    return Err(CANCELLED.into());
                }
                let pixels: Vec<f32> = places.iter().flat_map(|p| tile(*p).copied()).collect();
                let all = KongNet::run(self, &pixels, places.len())?;
                maps.extend(all.chunks(all.len() / places.len()).map(<[f32]>::to_vec));
            }
            maps
        };
        let mut whole = Stitched::new(w, h);
        for (maps, place) in maps.iter().zip(places) {
            whole.add(maps, place);
        }
        Ok(vec![(
            whole.finish(),
            vec![self.decoders.len() * MAPS, h, w],
        )])
    }

    fn outputs(&self) -> &[String] {
        &self.outputs
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiles_cover_the_image_and_fit_together() {
        assert_eq!(starts(256), [0]);
        assert_eq!(starts(704), [0, 224, 448]);
        assert_eq!(starts(300), [0, 44]);
        // Each tile knows its part of a picture: together they are it.
        let (w, h) = (700, 300);
        let picture = |x: usize, y: usize| (x * 7 + y * 3) as f32;
        let mut whole = Stitched::new(w, h);
        for y0 in starts(h) {
            for x0 in starts(w) {
                let tile = (0..TILE * TILE).map(|i| picture(x0 + i % TILE, y0 + i / TILE));
                let mut maps: Vec<f32> = tile.collect();
                maps.extend(vec![1.0; TILE * TILE]);
                whole.add(&maps, [x0, y0]);
            }
        }
        let got = whole.finish();
        assert_eq!(got.len(), 2 * w * h);
        for i in 0..w * h {
            assert!((got[i] - picture(i % w, i / w)).abs() < 0.01, "{i}");
            assert!((got[w * h + i] - 1.0).abs() < 1e-5);
        }
    }
}
