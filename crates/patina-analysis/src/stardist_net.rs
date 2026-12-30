//! The StarDist 2D network, built natively from the Keras weights file
//! (`stardist_weights.h5`) its authors publish in the BioImage Model Zoo,
//! and run on the CPU with candle.
//!
//! The network is the `StarDist2D` U-Net of the `stardist` package: convolutions
//! and max pooling down to the model's grid, a CSBDeep U-Net (named layers
//! `down_level_*`, `middle_*`, `up_level_*`), a `features` convolution and
//! two 1 x 1 heads, `prob` (sigmoid) and `dist` (linear). The layers and
//! their sizes are read from the file, so any model with this layout loads.

use std::path::Path;

use candle_core::Tensor;
use hdf5_reader::Hdf5File;

use crate::image::Image;
use crate::net::{Network, Output};

type Result<T> = std::result::Result<T, String>;

fn e(err: candle_core::Error) -> String {
    err.to_string()
}

/// A convolution with 'same' padding and an activation.
struct Conv {
    w: Tensor,
    b: Tensor,
    pad: usize,
}

#[derive(Clone, Copy)]
enum Act {
    Relu,
    Sigmoid,
    Linear,
}

impl Conv {
    fn forward(&self, x: &Tensor, act: Act) -> Result<Tensor> {
        let y = x
            .conv2d(&self.w, self.pad, 1, 1, 1)
            .and_then(|y| y.broadcast_add(&self.b.reshape((1, (), 1, 1))?))
            .map_err(e)?;
        match act {
            Act::Relu => y.relu(),
            Act::Sigmoid => candle_nn::ops::sigmoid(&y),
            Act::Linear => Ok(y),
        }
        .map_err(e)
    }
}

/// The StarDist network.
pub struct StarDistNet {
    /// Convolutions before each max pooling down to the grid.
    pre: Vec<Vec<Conv>>,
    down: Vec<Vec<Conv>>,
    middle: Vec<Conv>,
    /// Up levels from the deepest.
    up: Vec<Vec<Conv>>,
    features: Option<Conv>,
    prob: Conv,
    dist: Conv,
    outputs: Vec<String>,
}

fn layer(f: &Hdf5File, path: &Path, name: &str) -> Result<Conv> {
    let read = |what: &str| -> Result<(Vec<f32>, Vec<usize>)> {
        let ds = f
            .dataset(&format!("{name}/{name}/{what}:0"))
            .map_err(|err| format!("{}: layer {name}: {err}", path.display()))?;
        let shape: Vec<usize> = ds.shape().iter().map(|&d| d as usize).collect();
        let mut v = vec![0f32; shape.iter().product()];
        ds.read_into(&mut v)
            .map_err(|err| format!("{}: layer {name}: {err}", path.display()))?;
        Ok((v, shape))
    };
    let (k, ks) = read("kernel")?;
    let (b, _) = read("bias")?;
    let [kh, kw, cin, cout] = ks[..] else {
        return Err(format!(
            "{}: layer {name} is not a 2D convolution",
            path.display()
        ));
    };
    // Keras (kh, kw, in, out) -> (out, in, kh, kw).
    let w = Tensor::from_vec(k, (kh, kw, cin, cout), &crate::device::device())
        .and_then(|t| t.permute((3, 2, 0, 1)))
        .and_then(|t| t.contiguous())
        .map_err(e)?;
    let b = Tensor::from_vec(b, cout, &crate::device::device()).map_err(e)?;
    Ok(Conv { w, b, pad: kh / 2 })
}

/// Numbered layer names with this prefix, by number.
fn numbered(names: &[String], prefix: &str) -> Vec<String> {
    let mut v: Vec<(u32, String)> = names
        .iter()
        .filter_map(|n| {
            n.strip_prefix(prefix)
                .and_then(|r| r.parse::<u32>().ok())
                .map(|k| (k, n.clone()))
        })
        .collect();
    v.sort();
    v.into_iter().map(|(_, n)| n).collect()
}

impl StarDistNet {
    /// Load `stardist_weights.h5`. `grid` is the model's grid (from its
    /// configuration), which sets how many pooling steps come before the
    /// U-Net.
    pub fn load(path: &Path, grid: [usize; 2]) -> Result<Self> {
        let f = Hdf5File::open(path).map_err(|err| format!("{}: {err}", path.display()))?;
        let (names, _) = f
            .root_group()
            .and_then(|g| g.member_names())
            .map_err(|err| format!("{}: {err}", path.display()))?;
        let l = |n: &str| layer(&f, path, n);
        // Levels: down_level_{d}_no_{i}, up_level_{d}_no_{i}.
        let levels = |prefix: &str| -> Result<Vec<Vec<Conv>>> {
            let mut out = Vec::new();
            for d in 0.. {
                let convs = numbered(&names, &format!("{prefix}_level_{d}_no_"));
                if convs.is_empty() {
                    break;
                }
                out.push(convs.iter().map(|n| l(n)).collect::<Result<Vec<_>>>()?);
            }
            Ok(out)
        };
        let down = levels("down")?;
        let mut up = levels("up")?;
        up.reverse();
        if down.is_empty() || down.len() != up.len() {
            return Err(format!(
                "{}: not a StarDist U-Net ({} down and {} up levels)",
                path.display(),
                down.len(),
                up.len()
            ));
        }
        let middle = numbered(&names, "middle_")
            .iter()
            .map(|n| l(n))
            .collect::<Result<Vec<_>>>()?;
        // Convolutions before the U-Net: conv2d_* in order, an equal share
        // before each pooling step.
        let pre_names = numbered(&names, "conv2d_");
        let steps = grid
            .iter()
            .map(|g| g.trailing_zeros() as usize)
            .max()
            .unwrap_or(0);
        let mut pre = Vec::new();
        if steps > 0 {
            if !pre_names.len().is_multiple_of(steps) {
                return Err(format!(
                    "{}: {} convolutions for {steps} pooling steps",
                    path.display(),
                    pre_names.len()
                ));
            }
            for chunk in pre_names.chunks(pre_names.len() / steps) {
                pre.push(chunk.iter().map(|n| l(n)).collect::<Result<Vec<_>>>()?);
            }
        }
        let features = if names.iter().any(|n| n == "features") {
            Some(l("features")?)
        } else {
            None
        };
        Ok(Self {
            pre,
            down,
            middle,
            up,
            features,
            prob: l("prob")?,
            dist: l("dist")?,
            outputs: vec!["prob".into(), "dist".into()],
        })
    }

    /// Run on NCHW input (sides divisible by the grid times 2^depth).
    /// Returns prob (N x 1 x h x w) and dist (N x rays x h x w) at grid
    /// resolution.
    pub fn forward(&self, x: &Tensor) -> Result<(Tensor, Tensor)> {
        let mut x = x.clone();
        for step in &self.pre {
            for c in step {
                x = c.forward(&x, Act::Relu)?;
            }
            x = x.max_pool2d(2).map_err(e)?;
        }
        let mut skips = Vec::new();
        for level in &self.down {
            for c in level {
                x = c.forward(&x, Act::Relu)?;
            }
            skips.push(x.clone());
            x = x.max_pool2d(2).map_err(e)?;
        }
        for c in &self.middle {
            x = c.forward(&x, Act::Relu)?;
        }
        for (k, level) in self.up.iter().enumerate() {
            let skip = &skips[skips.len() - 1 - k];
            let (_, _, h, w) = skip.dims4().map_err(e)?;
            x = x
                .upsample_nearest2d(h, w)
                .and_then(|u| Tensor::cat(&[&u, skip], 1))
                .map_err(e)?;
            for c in level {
                x = c.forward(&x, Act::Relu)?;
            }
        }
        if let Some(f) = &self.features {
            x = f.forward(&x, Act::Relu)?;
        }
        Ok((
            self.prob.forward(&x, Act::Sigmoid)?,
            self.dist.forward(&x, Act::Linear)?,
        ))
    }
}

impl Network for StarDistNet {
    /// One tile, channels last, to `prob` (grid h x w) and `dist` (grid h
    /// x w x rays), channels last as StarDist's Keras outputs.
    fn run(&self, input: &Image) -> Result<Vec<Output>> {
        let (h, w, c) = (input.height, input.width, input.channels);
        let _turn = crate::device::turn();
        let x = Tensor::from_slice(&input.data, (1, h, w, c), &crate::device::device())
            .and_then(|t| t.permute((0, 3, 1, 2)))
            .and_then(|t| t.contiguous())
            .map_err(e)?;
        let (prob, dist) = self.forward(&x)?;
        let hwc = |t: &Tensor| -> Result<Output> {
            let (_, c, h, w) = t.dims4().map_err(e)?;
            let v = t
                .get(0)
                .and_then(|t| t.permute((1, 2, 0)))
                .and_then(|t| t.flatten_all())
                .and_then(|t| t.to_vec1())
                .map_err(e)?;
            Ok((v, vec![1, h, w, c]))
        };
        Ok(vec![hwc(&prob)?, hwc(&dist)?])
    }

    fn size_step(&self) -> Option<usize> {
        // Each max pooling halves the image.
        Some(1 << (self.pre.len() + self.down.len()))
    }

    fn outputs(&self) -> &[String] {
        &self.outputs
    }
}
