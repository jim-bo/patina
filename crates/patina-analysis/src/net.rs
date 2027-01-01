//! Running an ONNX network on image tiles.

use std::path::Path;

use tract_onnx::prelude::*;

use crate::image::Image;

/// One output tensor: its values (row-major) and shape.
pub type Output = (Vec<f32>, Vec<usize>);

/// A network that maps one `size` x `size` image to named outputs.
pub trait Network: Send + Sync {
    /// Run on one tile (channels last). Returns each output's values and
    /// shape, in the order of [`Network::outputs`].
    fn run(&self, input: &Image) -> Result<Vec<Output>, String>;
    /// [`Network::run`] for one that takes a while: gives up when `stop` says
    /// so.
    fn run_until(
        &self,
        input: &Image,
        _stop: &(dyn Fn() -> bool + Sync),
    ) -> Result<Vec<Output>, String> {
        self.run(input)
    }
    /// For a network that takes tiles of any size, what their sides have to be
    /// a multiple of. `None` for one that takes only the model's size.
    fn size_step(&self) -> Option<usize> {
        None
    }
    /// Output names.
    fn outputs(&self) -> &[String];
}

/// An ONNX model run by tract, a pure-Rust inference engine, with a fixed
/// input size so it can be optimised once.
pub struct TractNetwork {
    plan: std::sync::Arc<TypedRunnableModel>,
    outputs: Vec<String>,
    size: usize,
    channels: usize,
}

impl TractNetwork {
    /// Load `path` for `size` x `size` x `channels` input (batch 1, NHWC).
    pub fn load(path: &Path, size: usize, channels: usize) -> Result<Self, String> {
        let err = |e: TractError| format!("{}: {e:#}", path.display());
        let model = tract_onnx::onnx()
            .model_for_path(path)
            .map_err(err)?
            .with_input_fact(0, f32::fact([1, size, size, channels]).into())
            .map_err(err)?;
        let outputs: Vec<String> = model
            .output_outlets()
            .map_err(err)?
            .iter()
            .map(|o| {
                model
                    .outlet_label(*o)
                    .map_or_else(|| model.node(o.node).name.clone(), str::to_owned)
            })
            .collect();
        let plan = model
            .into_optimized()
            .map_err(err)?
            .into_runnable()
            .map_err(err)?;
        Ok(Self {
            plan,
            outputs,
            size,
            channels,
        })
    }
}

impl Network for TractNetwork {
    fn run(&self, input: &Image) -> Result<Vec<Output>, String> {
        if input.width != self.size || input.height != self.size || input.channels != self.channels
        {
            return Err(format!(
                "network wants {0}x{0}x{1} input, got {2}x{3}x{4}",
                self.size, self.channels, input.width, input.height, input.channels
            ));
        }
        let t = Tensor::from_shape(&[1, self.size, self.size, self.channels], &input.data)
            .map_err(|e| e.to_string())?;
        let out = self
            .plan
            .run(tvec!(t.into()))
            .map_err(|e| format!("{e:#}"))?;
        out.iter()
            .map(|t| {
                let shape = t.shape().to_vec();
                let v = t
                    .try_as_plain_ram()
                    .and_then(|p| p.as_slice::<f32>().map(<[f32]>::to_vec))
                    .map_err(|e| e.to_string())?;
                Ok((v, shape))
            })
            .collect()
    }

    fn outputs(&self) -> &[String] {
        &self.outputs
    }
}
