//! nnU-Net's two networks: a plain U-Net and one with residual blocks in its
//! encoder. Which of the two, and its size, follow from the weights' names
//! and shapes.
//!
//! The network is run without its last layer, which turns the features of a
//! voxel into a score for each structure: the features are what blocks of a
//! scan are joined by ([`crate::engine`]).

use std::collections::HashMap;

use crate::ops::{Conv, Map, add_leaky, conv, double, halve, normalise};

/// Weights by the name PyTorch gives them: their shape and values.
pub type Weights = HashMap<String, (Vec<usize>, Vec<f32>)>;

/// A convolution with its normalisation, and whether values below 0 are
/// shrunk after it.
#[derive(Debug, Clone)]
pub struct Layer {
    /// Its place among the network's layers.
    pub index: usize,
    pub conv: Conv,
    pub weight: Vec<f32>,
    pub bias: Vec<f32>,
    pub leaky: bool,
}

enum Block {
    /// One after another; the first takes the stage's stride.
    Plain(Vec<Layer>),
    /// Two layers, and a way around them. The way around has a layer only
    /// where the number of channels changes.
    Residual(Box<[Layer; 2]>, Option<Layer>),
}

/// The way up from one stage to the one above: a transposed convolution that
/// doubles the map, then layers.
#[derive(Debug, Clone)]
pub struct Up {
    /// Its place among the network's ways up.
    pub index: usize,
    pub inputs: usize,
    pub outputs: usize,
    pub weight: Vec<f32>,
    pub bias: Vec<f32>,
    layers: Vec<Layer>,
}

/// What does the arithmetic of a network: the processor or a graphics card.
pub trait Machine {
    /// Where it keeps a map.
    type Map;
    /// The convolution of `maps`, laid one after another by channel,
    /// normalised, with `beside` added to it, and then values below 0 shrunk
    /// where there is something beside it or the layer says so.
    fn layer(
        &self,
        maps: &[&Self::Map],
        layer: &Layer,
        stride: usize,
        beside: Option<&Self::Map>,
    ) -> Self::Map;
    /// The mean of every 2 × 2 × 2 voxels.
    fn halve(&self, map: &Self::Map) -> Self::Map;
    fn double(&self, map: &Self::Map, up: &Up) -> Self::Map;
}

/// The computer's own processor.
#[derive(Debug, Clone, Copy)]
pub struct Processor;

impl Machine for Processor {
    type Map = Map;

    fn layer(&self, maps: &[&Map], layer: &Layer, stride: usize, beside: Option<&Map>) -> Map {
        let mut out = conv(maps, &layer.conv, stride);
        normalise(&mut out, &layer.weight, &layer.bias, layer.leaky);
        if let Some(beside) = beside {
            add_leaky(&mut out, beside);
        }
        out
    }

    fn halve(&self, map: &Map) -> Map {
        halve(map)
    }

    fn double(&self, map: &Map, up: &Up) -> Map {
        double(map, up.outputs, &up.weight, &up.bias)
    }
}

/// A network, ready to run.
pub struct Net {
    stem: Vec<Layer>,
    stages: Vec<Vec<Block>>,
    ups: Vec<Up>,
    /// Scores from features.
    pub head: Conv,
}

struct Reader(Weights, usize);

impl Reader {
    fn has(&self, name: &str) -> bool {
        self.0.contains_key(name)
    }

    fn take(&mut self, name: &str) -> Result<(Vec<usize>, Vec<f32>), String> {
        self.0
            .remove(name)
            .ok_or_else(|| format!("the weights have no {name}"))
    }

    fn conv(&mut self, name: &str) -> Result<Conv, String> {
        let (shape, weight) = self.take(&format!("{name}.weight"))?;
        let bias = self
            .take(&format!("{name}.bias"))
            .map(|b| b.1)
            .unwrap_or_default();
        match shape[..] {
            [outputs, inputs, k, k1, k2]
                if (k == 1 || k == 3)
                    && k1 == k
                    && k2 == k
                    && (bias.is_empty() || bias.len() == outputs) =>
            {
                Ok(Conv {
                    outputs,
                    inputs,
                    kernel: k,
                    weight,
                    bias,
                })
            }
            _ => Err(format!("{name} is {shape:?}, which Patina can't run yet")),
        }
    }

    fn layer(&mut self, name: &str, leaky: bool) -> Result<Layer, String> {
        let conv = self.conv(&format!("{name}.conv"))?;
        let weight = self.take(&format!("{name}.norm.weight"))?.1;
        let bias = self.take(&format!("{name}.norm.bias"))?.1;
        if weight.len() != conv.outputs || bias.len() != conv.outputs {
            return Err(format!("{name}'s normalisation doesn't fit it"));
        }
        self.1 += 1;
        Ok(Layer {
            index: self.1 - 1,
            conv,
            weight,
            bias,
            leaky,
        })
    }

    /// `convs.0`, `convs.1` and so on.
    fn layers(&mut self, name: &str) -> Result<Vec<Layer>, String> {
        let mut out = Vec::new();
        while self.has(&format!("{name}.convs.{}.conv.weight", out.len())) {
            out.push(self.layer(&format!("{name}.convs.{}", out.len()), true)?);
        }
        if out.is_empty() {
            return Err(format!("the weights have no {name}"));
        }
        Ok(out)
    }
}

impl Net {
    /// Build the network that `weights` are of.
    pub fn new(weights: Weights) -> Result<Self, String> {
        let mut r = Reader(weights, 0);
        let stem = if r.has("encoder.stem.convs.0.conv.weight") {
            r.layers("encoder.stem")?
        } else {
            Vec::new()
        };
        let mut stages = Vec::new();
        loop {
            let stage = format!("encoder.stages.{}", stages.len());
            let mut blocks = Vec::new();
            if r.has(&format!("{stage}.0.convs.0.conv.weight")) {
                blocks.push(Block::Plain(r.layers(&format!("{stage}.0"))?));
            }
            while r.has(&format!(
                "{stage}.blocks.{}.conv1.conv.weight",
                blocks.len()
            )) {
                let b = format!("{stage}.blocks.{}", blocks.len());
                // The way around is a mean where the stage halves the map,
                // then a layer where the channels change.
                let around = ["0", "1"]
                    .iter()
                    .map(|i| format!("{b}.skip.{i}"))
                    .find(|n| r.has(&format!("{n}.conv.weight")));
                blocks.push(Block::Residual(
                    Box::new([
                        r.layer(&format!("{b}.conv1"), true)?,
                        r.layer(&format!("{b}.conv2"), false)?,
                    ]),
                    around.map(|n| r.layer(&n, false)).transpose()?,
                ));
            }
            if blocks.is_empty() {
                break;
            }
            stages.push(blocks);
        }
        let mut ups = Vec::new();
        while r.has(&format!("decoder.transpconvs.{}.weight", ups.len())) {
            let name = format!("decoder.transpconvs.{}", ups.len());
            let (shape, weight) = r.take(&format!("{name}.weight"))?;
            let [inputs, outputs, 2, 2, 2] = shape[..] else {
                return Err(format!("{name} is {shape:?}, which Patina can't run yet"));
            };
            ups.push(Up {
                index: ups.len(),
                inputs,
                outputs,
                weight,
                bias: r.take(&format!("{name}.bias"))?.1,
                layers: r.layers(&format!("decoder.stages.{}", ups.len()))?,
            });
        }
        if ups.is_empty() || ups.len() + 1 != stages.len() {
            return Err("the weights are not those of a U-Net Patina knows".into());
        }
        let head = r.conv(&format!("decoder.seg_layers.{}", ups.len() - 1))?;
        if head.kernel != 1 || head.bias.is_empty() {
            return Err("the network's last layer is not one Patina knows".into());
        }
        Ok(Self {
            stem,
            stages,
            ups,
            head,
        })
    }

    /// What a map's sides have to be a multiple of.
    pub fn multiple(&self) -> usize {
        1 << self.ups.len()
    }

    /// Every layer with a convolution, in the order of its index.
    pub fn layers(&self) -> Vec<&Layer> {
        let of_stage = self.stages.iter().flatten().flat_map(|b| match b {
            Block::Plain(l) => l.iter().collect::<Vec<_>>(),
            Block::Residual(l, around) => l.iter().chain(around).collect(),
        });
        let of_ups = self.ups.iter().flat_map(|u| &u.layers);
        self.stem.iter().chain(of_stage).chain(of_ups).collect()
    }

    /// For each of [`Net::layers`], how often the map has been halved by the
    /// time it leaves the layer, and the layer's stride.
    pub fn strides(&self) -> Vec<(usize, usize)> {
        let mut out = vec![(0, 1); self.stem.len()];
        for (s, stage) in self.stages.iter().enumerate() {
            for (b, block) in stage.iter().enumerate() {
                let first = if s > 0 && b == 0 { 2 } else { 1 };
                let n = match block {
                    Block::Plain(l) => l.len(),
                    Block::Residual(l, around) => l.len() + usize::from(around.is_some()),
                };
                out.push((s, first));
                out.extend(std::iter::repeat_n((s, 1), n - 1));
            }
        }
        for (u, up) in self.ups.iter().enumerate() {
            let s = self.ups.len() - 1 - u;
            out.extend(std::iter::repeat_n((s, 1), up.layers.len()));
        }
        out
    }

    pub fn ups(&self) -> &[Up] {
        &self.ups
    }

    /// Features for each voxel of a one-channel map, worked out by `on`.
    /// `stop` is asked between layers, and gives None when it says so.
    pub fn features<M: Machine>(
        &self,
        on: &M,
        map: M::Map,
        stop: &dyn Fn() -> bool,
    ) -> Option<M::Map> {
        let run = |maps: &[&M::Map], layer: &Layer, stride: usize, beside: Option<&M::Map>| {
            (!stop()).then(|| on.layer(maps, layer, stride, beside))
        };
        let mut x = map;
        for layer in &self.stem {
            x = run(&[&x], layer, 1, None)?;
        }
        let mut kept = Vec::new();
        for (s, stage) in self.stages.iter().enumerate() {
            for (b, block) in stage.iter().enumerate() {
                let stride = if s > 0 && b == 0 { 2 } else { 1 };
                match block {
                    Block::Plain(layers) => {
                        for (i, layer) in layers.iter().enumerate() {
                            let next = run(&[&x], layer, if i == 0 { stride } else { 1 }, None)?;
                            // The map above is needed again on the way up.
                            let was = std::mem::replace(&mut x, next);
                            if s > 0 && i == 0 {
                                kept.push(was);
                            }
                        }
                    }
                    Block::Residual(layers, around) => {
                        let one = run(&[&x], &layers[0], stride, None)?;
                        let half = (stride == 2).then(|| on.halve(&x));
                        let from = half.as_ref().unwrap_or(&x);
                        let out = match around {
                            Some(layer) => {
                                let around = run(&[from], layer, 1, None)?;
                                run(&[&one], &layers[1], 1, Some(&around))?
                            }
                            None => run(&[&one], &layers[1], 1, Some(from))?,
                        };
                        let was = std::mem::replace(&mut x, out);
                        if s > 0 && b == 0 {
                            kept.push(was);
                        }
                    }
                }
            }
        }
        for up in &self.ups {
            let mut out = on.double(&x, up);
            let mut beside = kept.pop();
            for layer in &up.layers {
                out = match beside.take() {
                    Some(b) => run(&[&out, &b], layer, 1, None)?,
                    None => run(&[&out], layer, 1, None)?,
                };
            }
            x = out;
        }
        Some(x)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Numbers that repeat for nobody: a fixed stream from `seed`.
    pub fn numbers(n: usize, mut seed: u32) -> Vec<f32> {
        (0..n)
            .map(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (seed >> 8) as f32 / (1 << 24) as f32 - 0.5
            })
            .collect()
    }

    /// A small network of each kind, with weights from [`numbers`].
    pub fn both() -> [Net; 2] {
        let plain: &[(&str, [usize; 3])] = &[
            ("encoder.stages.0.0.convs.0", [8, 1, 3]),
            ("encoder.stages.1.0.convs.0", [9, 8, 3]),
            ("encoder.stages.1.0.convs.1", [9, 9, 3]),
        ];
        let residual: &[(&str, [usize; 3])] = &[
            ("encoder.stem.convs.0", [8, 1, 3]),
            ("encoder.stages.0.blocks.0.conv1", [8, 8, 3]),
            ("encoder.stages.0.blocks.0.conv2", [8, 8, 3]),
            ("encoder.stages.1.blocks.0.conv1", [9, 8, 3]),
            ("encoder.stages.1.blocks.0.conv2", [9, 9, 3]),
            ("encoder.stages.1.blocks.0.skip.1", [9, 8, 1]),
        ];
        [plain, residual].map(|encoder| {
            let mut weights = Weights::new();
            let mut put = |name: String, shape: &[usize]| {
                let n = shape.iter().product();
                let seed = weights.len() as u32 + 1;
                weights.insert(name, (shape.to_vec(), numbers(n, seed)));
            };
            let up = ("decoder.stages.0.convs.0", [8, 16, 3]);
            for (name, [outputs, inputs, k]) in encoder.iter().copied().chain([up]) {
                put(format!("{name}.conv.weight"), &[outputs, inputs, k, k, k]);
                put(format!("{name}.conv.bias"), &[outputs]);
                put(format!("{name}.norm.weight"), &[outputs]);
                put(format!("{name}.norm.bias"), &[outputs]);
            }
            put("decoder.transpconvs.0.weight".into(), &[9, 8, 2, 2, 2]);
            put("decoder.transpconvs.0.bias".into(), &[8]);
            put("decoder.seg_layers.0.weight".into(), &[4, 8, 1, 1, 1]);
            put("decoder.seg_layers.0.bias".into(), &[4]);
            Net::new(weights).unwrap()
        })
    }
}
