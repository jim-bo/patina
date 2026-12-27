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
struct Layer {
    conv: Conv,
    weight: Vec<f32>,
    bias: Vec<f32>,
    leaky: bool,
}

enum Block {
    /// One after another; the first takes the stage's stride.
    Plain(Vec<Layer>),
    /// Two layers, and a way around them. The way around has a layer only
    /// where the number of channels changes.
    Residual(Box<[Layer; 2]>, Option<Layer>),
}

struct Up {
    outputs: usize,
    weight: Vec<f32>,
    bias: Vec<f32>,
    layers: Vec<Layer>,
}

/// A network, ready to run.
pub struct Net {
    stem: Vec<Layer>,
    stages: Vec<Vec<Block>>,
    ups: Vec<Up>,
    /// Scores from features.
    pub head: Conv,
}

struct Reader(Weights);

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
        Ok(Layer {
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
        let mut r = Reader(weights);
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
            let [_, outputs, 2, 2, 2] = shape[..] else {
                return Err(format!("{name} is {shape:?}, which Patina can't run yet"));
            };
            ups.push(Up {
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

    /// Features for each voxel of a one-channel map. `stop` is asked between
    /// layers, and gives None when it says so.
    pub fn features(&self, map: Map, stop: &(dyn Fn() -> bool + Sync)) -> Option<Map> {
        let run = |maps: &[&Map], layer: &Layer, stride: usize| -> Option<Map> {
            if stop() {
                return None;
            }
            let mut out = conv(maps, &layer.conv, stride);
            normalise(&mut out, &layer.weight, &layer.bias, layer.leaky);
            Some(out)
        };
        let mut x = map;
        for layer in &self.stem {
            x = run(&[&x], layer, 1)?;
        }
        let mut kept = Vec::new();
        for (s, stage) in self.stages.iter().enumerate() {
            for (b, block) in stage.iter().enumerate() {
                let stride = if s > 0 && b == 0 { 2 } else { 1 };
                match block {
                    Block::Plain(layers) => {
                        for (i, layer) in layers.iter().enumerate() {
                            let next = run(&[&x], layer, if i == 0 { stride } else { 1 })?;
                            // The map above is needed again on the way up.
                            let was = std::mem::replace(&mut x, next);
                            if s > 0 && i == 0 {
                                kept.push(was);
                            }
                        }
                    }
                    Block::Residual(layers, around) => {
                        let one = run(&[&x], &layers[0], stride)?;
                        let mut out = run(&[&one], &layers[1], 1)?;
                        drop(one);
                        let half = (stride == 2).then(|| halve(&x));
                        let from = half.as_ref().unwrap_or(&x);
                        match around {
                            Some(layer) => add_leaky(&mut out, &run(&[from], layer, 1)?),
                            None => add_leaky(&mut out, from),
                        }
                        let was = std::mem::replace(&mut x, out);
                        if s > 0 && b == 0 {
                            kept.push(was);
                        }
                    }
                }
            }
        }
        for up in &self.ups {
            let mut out = double(&x, up.outputs, &up.weight, &up.bias);
            let mut beside = kept.pop();
            for layer in &up.layers {
                out = match beside.take() {
                    Some(b) => run(&[&out, &b], layer, 1)?,
                    None => run(&[&out], layer, 1)?,
                };
            }
            x = out;
        }
        Some(x)
    }
}
