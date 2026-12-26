//! DINOv2, Meta's general image network, as the pretrained network a tissue
//! classifier learns from ([`patina_core::pixel_classifier::Encoder`]).
//! Built natively from the `model.safetensors` file Meta publishes and run
//! with candle, on the CPU or the GPU chosen in [`crate::device`].
//!
//! A vision transformer with 14 x 14 pixel patches. The slide is read in
//! 224 x 224 pixel tiles, and each patch's output (384 numbers in the small
//! model) describes that patch in the light of its whole tile. It follows
//! `Dinov2Model` in Hugging Face's transformers; `examples/embed_image.rs`
//! compares the two. Networks with register tokens
//! (`Dinov2WithRegistersModel`) and with the gated layers of the largest size
//! are read too, such as those `training/train_openmidnight.py` makes, and so
//! are networks with other patches and for the channels of fluorescence slides.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError, Weak};

use candle_core::{D, DType, Tensor};
use candle_nn::{Linear, Module, ops};
use patina_core::pixel_classifier::{Embedding, Encoder, Rgb};

use crate::ModelCard;
use crate::fluorescence::Fluorescence;

/// Tile side, pixels.
pub const TILE: usize = 224;
const EPS: f32 = 1e-6;
/// Tiles run at once.
pub(crate) const BATCH: usize = 8;
/// Width of each attention head, the same in every size of the model.
pub(crate) const HEAD_DIM: usize = 64;
/// The mean and spread of the photographs it was trained on.
pub(crate) const MEAN: [f32; 3] = [0.485, 0.456, 0.406];
pub(crate) const SD: [f32; 3] = [0.229, 0.224, 0.225];

type Result<T> = std::result::Result<T, String>;

fn e(err: candle_core::Error) -> String {
    err.to_string()
}

/// The part of a block that works on each token by itself.
pub(crate) enum Mlp {
    /// One hidden layer.
    Plain(Linear, Linear),
    /// The hidden layer in two halves, one of which lets the other through
    /// (SwiGLU): the largest size.
    Gated(Linear, Linear),
}

impl Mlp {
    fn forward(&self, x: &Tensor) -> candle_core::Result<Tensor> {
        match self {
            Self::Plain(first, last) => last.forward(&first.forward(x)?.gelu_erf()?),
            Self::Gated(first, last) => {
                let halves = first.forward(x)?.chunk(2, D::Minus1)?;
                last.forward(&(halves[0].silu()? * &halves[1])?)
            }
        }
    }
}

pub(crate) struct Block {
    pub norm1: (Tensor, Tensor),
    pub query: Linear,
    pub key: Linear,
    pub value: Linear,
    pub out: Linear,
    pub scale1: Tensor,
    pub norm2: (Tensor, Tensor),
    pub mlp: Mlp,
    pub scale2: Tensor,
}

/// The vision transformer itself, which networks from elsewhere share
/// ([`crate::timm`]).
pub(crate) struct Transformer {
    pub dim: usize,
    /// Tile side, pixels.
    pub side: usize,
    /// Patch side, pixels: 14 in Meta's.
    pub patch: usize,
    pub patch_w: Tensor,
    /// `(1, dim, 1, 1)`.
    pub patch_b: Tensor,
    pub class_token: Tensor,
    /// Tokens of no place in the tile, between the class token and the
    /// patches: `(1, registers, dim)`.
    pub registers: Option<Tensor>,
    /// The class token's, then the patches': `(1, 1 + patches, dim)`.
    pub position: Tensor,
    pub blocks: Vec<Block>,
    pub norm: (Tensor, Tensor),
}

/// The network, ready to run.
pub struct Dinov2 {
    id: String,
    net: Transformer,
    /// Mean and spread of what goes in, where 1 is the brightest.
    spread: Vec<[f32; 2]>,
    /// What goes in, when it isn't red, green and blue.
    fluorescence: Option<Fluorescence>,
}

/// Weights of the four neighbours of a point `t` past the second of them,
/// as PyTorch's bicubic resize (a = -0.75).
fn cubic(t: f64) -> [f64; 4] {
    const A: f64 = -0.75;
    let near = |x: f64| ((A + 2.0) * x - (A + 3.0)) * x * x + 1.0;
    let far = |x: f64| ((A * x - 5.0 * A) * x + 8.0 * A) * x - 4.0 * A;
    [far(1.0 + t), near(t), near(1.0 - t), far(2.0 - t)]
}

/// Position embeddings for a square of `from` patches a side, resized to
/// `to` a side, `scale` old ones apart:
/// `F.interpolate(mode="bicubic", align_corners=False)`.
pub(crate) fn resize_positions(
    v: &[f32],
    from: usize,
    to: usize,
    scale: f64,
    dim: usize,
) -> Vec<f32> {
    let taps: Vec<([usize; 4], [f64; 4])> = (0..to)
        .map(|i| {
            let at = (i as f64 + 0.5) * scale - 0.5;
            let base = at.floor();
            let i = std::array::from_fn(|j| {
                (base as isize + j as isize - 1).clamp(0, from as isize - 1) as usize
            });
            (i, cubic(at - base))
        })
        .collect();
    let mut out = vec![0f32; to * to * dim];
    for (y, (ys, wy)) in taps.iter().enumerate() {
        for (x, (xs, wx)) in taps.iter().enumerate() {
            let o = &mut out[(y * to + x) * dim..][..dim];
            for (yy, a) in ys.iter().zip(wy) {
                for (xx, b) in xs.iter().zip(wx) {
                    let w = (a * b) as f32;
                    for (o, v) in o.iter_mut().zip(&v[(yy * from + xx) * dim..][..dim]) {
                        *o += w * v;
                    }
                }
            }
        }
    }
    out
}

impl Dinov2 {
    /// Load `model.safetensors` as Meta publishes it. `id` is the model's
    /// name, which classifiers that learn from it keep.
    pub fn load(id: &str, path: &Path) -> Result<Self> {
        let dev = crate::device::device();
        let tensors = candle_core::safetensors::load(path, &dev)
            .map_err(|err| format!("{}: {err}", path.display()))?;
        let get = |name: &str| -> Result<Tensor> {
            tensors
                .get(name)
                .ok_or_else(|| format!("{}: no {name}: not a DINOv2 file", path.display()))?
                .to_dtype(DType::F32)
                .map_err(e)
        };
        let norm =
            |p: &str| Ok::<_, String>((get(&format!("{p}.weight"))?, get(&format!("{p}.bias"))?));
        let linear = |p: &str| {
            let (w, b) = norm(p)?;
            Ok::<_, String>(Linear::new(w, Some(b)))
        };
        let mut blocks = Vec::new();
        for i in 0.. {
            let p = format!("encoder.layer.{i}");
            if !tensors.contains_key(&format!("{p}.norm1.weight")) {
                break;
            }
            blocks.push(Block {
                norm1: norm(&format!("{p}.norm1"))?,
                query: linear(&format!("{p}.attention.attention.query"))?,
                key: linear(&format!("{p}.attention.attention.key"))?,
                value: linear(&format!("{p}.attention.attention.value"))?,
                out: linear(&format!("{p}.attention.output.dense"))?,
                scale1: get(&format!("{p}.layer_scale1.lambda1"))?,
                norm2: norm(&format!("{p}.norm2"))?,
                mlp: if tensors.contains_key(&format!("{p}.mlp.weights_in.weight")) {
                    Mlp::Gated(
                        linear(&format!("{p}.mlp.weights_in"))?,
                        linear(&format!("{p}.mlp.weights_out"))?,
                    )
                } else {
                    Mlp::Plain(
                        linear(&format!("{p}.mlp.fc1"))?,
                        linear(&format!("{p}.mlp.fc2"))?,
                    )
                },
                scale2: get(&format!("{p}.layer_scale2.lambda1"))?,
            });
        }
        if blocks.is_empty() {
            return Err(format!("{}: not a DINOv2 file", path.display()));
        }
        // The class token's position, then a square of patches'.
        let pos = get("embeddings.position_embeddings")?;
        let (_, n, dim) = pos.dims3().map_err(e)?;
        let from = ((n - 1) as f64).sqrt().round() as usize;
        if from * from + 1 != n || dim % HEAD_DIM != 0 {
            return Err(format!("{}: not a DINOv2 file", path.display()));
        }
        let v: Vec<f32> = pos.flatten_all().and_then(|t| t.to_vec1()).map_err(e)?;
        let mut position = v[..dim].to_vec();
        let patch_w = get("embeddings.patch_embeddings.projection.weight")?;
        let (_, depth, patch, _) = patch_w.dims4().map_err(e)?;
        if patch == 0 || !TILE.is_multiple_of(patch) {
            return Err(format!("{}: patches of {patch} pixels", path.display()));
        }
        let grid = TILE / patch;
        position.extend(resize_positions(
            &v[dim..],
            from,
            grid,
            from as f64 / grid as f64,
            dim,
        ));
        let registers = "embeddings.register_tokens";
        let registers = tensors
            .contains_key(registers)
            .then(|| get(registers))
            .transpose()?;
        let net = Transformer {
            dim,
            side: TILE,
            patch,
            patch_w,
            patch_b: get("embeddings.patch_embeddings.projection.bias")?
                .reshape((1, dim, 1, 1))
                .map_err(e)?,
            class_token: get("embeddings.cls_token")?,
            registers,
            position: Tensor::from_vec(position, (1, grid * grid + 1, dim), &dev).map_err(e)?,
            blocks,
            norm: norm("layernorm")?,
        };
        Ok(Self {
            id: id.to_owned(),
            net,
            spread: match depth {
                3 => MEAN.iter().zip(SD).map(|(m, s)| [*m, s]).collect(),
                _ => Vec::new(),
            },
            fluorescence: None,
        })
    }

    /// The network of a model card, which says what goes into those for
    /// fluorescence slides.
    pub fn load_card(card: &ModelCard) -> Result<Self> {
        let path = card.weights_path();
        let mut net = Self::load(&card.name, &path)?;
        if let Some(f) = &card.fluorescence {
            f.check()?;
            net.spread = card.spread.iter().map(|x| x.map(|v| v as f32)).collect();
            if net.spread.len() != f.channels.len()
                || net.spread.iter().any(|x| x[1].is_nan() || x[1] <= 0.0)
            {
                return Err(format!("{}: a mean and spread for each channel", card.name));
            }
            net.fluorescence = Some(f.clone());
        }
        let depth = net.net.patch_w.dim(1).map_err(e)?;
        if depth != net.spread.len() {
            let (has, says) = (depth, net.spread.len());
            return Err(format!("{}: reads {has} channels, not {says}", card.name));
        }
        Ok(net)
    }
}

impl Transformer {
    /// Patches per tile side.
    pub fn grid(&self) -> usize {
        self.side / self.patch
    }

    /// Numbers for `n` tiles, NCHW and normalised: `(n, tokens, dim)`, the
    /// class token first, then the registers, then the patches.
    pub fn forward(&self, x: Vec<f32>, n: usize) -> candle_core::Result<Tensor> {
        let dev = self.patch_w.device();
        let depth = x.len() / (n * self.side * self.side);
        let x = Tensor::from_vec(x, (n, depth, self.side, self.side), dev)?;
        let x = x
            .conv2d(&self.patch_w, 0, self.patch, 1, 1)?
            .broadcast_add(&self.patch_b)?
            .flatten_from(2)?
            .transpose(1, 2)?;
        let class = self.class_token.broadcast_as((n, 1, self.dim))?;
        let mut x = Tensor::cat(&[&class, &x], 1)?.broadcast_add(&self.position)?;
        // Registers have no place, so they come in after the positions.
        if let Some(r) = &self.registers {
            let own = r.broadcast_as((n, r.dim(1)?, self.dim))?;
            let patches = x.narrow(1, 1, self.grid() * self.grid())?;
            x = Tensor::cat(&[&x.narrow(1, 0, 1)?, &own, &patches], 1)?;
        }
        let heads = self.dim / HEAD_DIM;
        let tokens = x.dim(1)?;
        for b in &self.blocks {
            let y = ops::layer_norm(&x, &b.norm1.0, &b.norm1.1, EPS)?;
            let split = |l: &Linear| {
                l.forward(&y)?
                    .reshape((n, tokens, heads, HEAD_DIM))?
                    .transpose(1, 2)?
                    .contiguous()
            };
            let (q, k, v) = (split(&b.query)?, split(&b.key)?, split(&b.value)?);
            let a = (q.matmul(&k.t()?)? / (HEAD_DIM as f64).sqrt())?;
            let y = ops::softmax(&a, D::Minus1)?
                .matmul(&v)?
                .transpose(1, 2)?
                .reshape((n, tokens, self.dim))?;
            x = (x + b.out.forward(&y)?.broadcast_mul(&b.scale1)?)?;
            let y = ops::layer_norm(&x, &b.norm2.0, &b.norm2.1, EPS)?;
            let y = b.mlp.forward(&y)?;
            x = (x + y.broadcast_mul(&b.scale2)?)?;
        }
        ops::layer_norm(&x, &self.norm.0, &self.norm.1, EPS)
    }
}

/// Some of the tokens, as numbers.
pub(crate) fn tokens(x: &Tensor, from: usize, n: usize) -> Result<Vec<f32>> {
    let v = x.narrow(1, from, n).and_then(|t| t.flatten_all());
    v.and_then(|t| t.to_vec1()).map_err(e)
}

/// A tile is described by the class token, as Meta's own examples do.
impl crate::embed::TileEncoder for Dinov2 {
    fn id(&self) -> &str {
        &self.id
    }

    fn tile(&self) -> usize {
        TILE
    }

    fn dim(&self) -> usize {
        self.net.dim
    }

    fn fluorescence(&self) -> Option<&Fluorescence> {
        self.fluorescence.as_ref()
    }

    fn encode(&self, pixels: &[f32], tiles: usize) -> Result<Vec<f32>> {
        let (side, depth) = (TILE * TILE, self.spread.len());
        let mut out = Vec::with_capacity(tiles * self.net.dim);
        for batch in pixels.chunks(BATCH * side * depth) {
            let n = batch.len() / (side * depth);
            let mut x = vec![0f32; batch.len()];
            for (t, tile) in batch.chunks_exact(side * depth).enumerate() {
                for (i, v) in tile.iter().enumerate() {
                    let ch = i % depth;
                    let [mean, sd] = self.spread[ch];
                    x[(t * depth + ch) * side + i / depth] = (v / 255.0 - mean) / sd;
                }
            }
            let _turn = crate::device::turn();
            let described = self.net.forward(x, n).map_err(e)?;
            out.extend(tokens(&described, 0, 1)?);
        }
        Ok(out)
    }
}

impl Encoder for Dinov2 {
    fn id(&self) -> &str {
        &self.id
    }

    fn cell(&self) -> usize {
        self.net.patch
    }

    fn embed(&self, img: &Rgb, want: &(dyn Fn(usize, usize) -> bool + Sync)) -> Result<Embedding> {
        if self.fluorescence.is_some() {
            return Err(format!("{} reads fluorescence slides", self.id));
        }
        let (patch, grid) = (self.net.patch, self.net.grid());
        let (cols, rows) = (img.width.div_ceil(patch), img.height.div_ceil(patch));
        let mut data = vec![0f32; cols * rows * self.net.dim];
        let mut tiles = Vec::new();
        for ty in (0..rows).step_by(grid) {
            for tx in (0..cols).step_by(grid) {
                let any = (ty..(ty + grid).min(rows))
                    .any(|r| (tx..(tx + grid).min(cols)).any(|c| want(c, r)));
                if any {
                    tiles.push((tx, ty));
                }
            }
        }
        for batch in tiles.chunks(BATCH) {
            // Past the image's edge is glass.
            let side = TILE * TILE;
            let mut x = vec![0f32; batch.len() * 3 * side];
            for (t, (tx, ty)) in batch.iter().enumerate() {
                for ch in 0..3 {
                    let plane = &mut x[(t * 3 + ch) * side..][..side];
                    plane.fill((244.0 / 255.0 - MEAN[ch]) / SD[ch]);
                    for y in 0..TILE.min(img.height - ty * patch) {
                        for px in 0..TILE.min(img.width - tx * patch) {
                            let i = ((ty * patch + y) * img.width + tx * patch + px) * 3 + ch;
                            plane[y * TILE + px] =
                                (f32::from(img.pixels[i]) / 255.0 - MEAN[ch]) / SD[ch];
                        }
                    }
                }
            }
            let _turn = crate::device::turn();
            let out = self.net.forward(x, batch.len()).map_err(e)?;
            let first = out.dim(1).map_err(e)? - grid * grid;
            let out = tokens(&out, first, grid * grid)?;
            for ((tx, ty), v) in batch
                .iter()
                .zip(out.chunks_exact(grid * grid * self.net.dim))
            {
                for r in 0..grid.min(rows - ty) {
                    let n = grid.min(cols - tx) * self.net.dim;
                    data[((ty + r) * cols + tx) * self.net.dim..][..n]
                        .copy_from_slice(&v[r * grid * self.net.dim..][..n]);
                }
            }
        }
        Ok(Embedding {
            cols,
            rows,
            dim: self.net.dim,
            data,
        })
    }
}

/// The model cards of networks a tissue classifier can learn from, among
/// the models in `dirs`.
pub fn installed(dirs: &[PathBuf]) -> Vec<ModelCard> {
    crate::find_models(dirs)
        .into_iter()
        .filter(|c| c.kind == KIND)
        .collect()
}

/// The `kind` of these models' cards.
pub const KIND: &str = "dinov2";
/// The one the catalogue offers.
pub const SMALL: &str = "dinov2-small";

/// The network named `id` from the models in `dirs`, loaded once and shared
/// while anything uses it.
pub fn open(id: &str, dirs: &[PathBuf]) -> Result<Arc<Dinov2>> {
    static LOADED: Loaded<Dinov2> = Mutex::new(Vec::new());
    let card = installed(dirs)
        .into_iter()
        .find(|c| c.name == id)
        .ok_or_else(|| format!("the model {id} is not installed (Analyze > Download models…)"))?;
    shared(&LOADED, card.weights_path(), || Dinov2::load_card(&card))
}

/// Networks in use, by their weights file.
pub(crate) type Loaded<T> = Mutex<Vec<(PathBuf, Weak<T>)>>;

/// The network in `path`, loaded once and shared while anything uses it.
pub(crate) fn shared<T>(
    loaded: &Loaded<T>,
    path: PathBuf,
    load: impl FnOnce() -> Result<T>,
) -> Result<Arc<T>> {
    let mut loaded = loaded.lock().unwrap_or_else(PoisonError::into_inner);
    let there = loaded.iter().find(|(p, _)| *p == path);
    if let Some(m) = there.and_then(|(_, m)| m.upgrade()) {
        return Ok(m);
    }
    let m = Arc::new(load()?);
    loaded.retain(|(_, m)| m.strong_count() > 0);
    loaded.push((path, Arc::downgrade(&m)));
    Ok(m)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions_resize_as_pytorch_does() {
        // F.interpolate(arange(16).view(1, 1, 4, 4), size=(2, 2),
        // mode="bicubic", align_corners=False)
        let v: Vec<f32> = (0..16).map(|x| x as f32).collect();
        let r = resize_positions(&v, 4, 2, 2.0, 1);
        for (a, b) in r.iter().zip([2.03125, 4.21875, 10.78125, 12.96875]) {
            assert!((a - b).abs() < 1e-4, "{r:?}");
        }
        // The same size changes nothing.
        assert_eq!(resize_positions(&v, 4, 4, 1.0, 1), v);
    }

    /// A made-up network of one block with registers and a gated layer, and
    /// what Hugging Face's `Dinov2WithRegistersModel` makes of a tile with it.
    #[test]
    fn registers_and_gated_layers_work_as_in_transformers() {
        const DIM: usize = 64;
        let wave =
            |n: usize, f: f64| -> Vec<f64> { (0..n).map(|i| (i as f64 * f).sin()).collect() };
        let mut weights = std::collections::HashMap::new();
        let mut add = |name: &str, shape: &[usize]| {
            let v = wave(shape.iter().product(), 0.1 + name.len() as f64 / 100.0);
            let v: Vec<f32> = v.iter().map(|v| (0.3 * v) as f32).collect();
            let t = Tensor::from_vec(v, shape, &candle_core::Device::Cpu).unwrap();
            weights.insert(name.to_owned(), t);
        };
        add("embeddings.cls_token", &[1, 1, DIM]);
        add("embeddings.register_tokens", &[1, 2, DIM]);
        add("embeddings.position_embeddings", &[1, 257, DIM]);
        let patches = "embeddings.patch_embeddings.projection";
        add(&format!("{patches}.weight"), &[DIM, 3, 14, 14]);
        add(&format!("{patches}.bias"), &[DIM]);
        add("layernorm.weight", &[DIM]);
        add("layernorm.bias", &[DIM]);
        for (part, shape) in [
            ("norm1", vec![DIM]),
            ("norm2", vec![DIM]),
            ("attention.attention.query", vec![DIM, DIM]),
            ("attention.attention.key", vec![DIM, DIM]),
            ("attention.attention.value", vec![DIM, DIM]),
            ("attention.output.dense", vec![DIM, DIM]),
            ("mlp.weights_in", vec![352, DIM]),
            ("mlp.weights_out", vec![DIM, 176]),
        ] {
            add(&format!("encoder.layer.0.{part}.weight"), &shape);
            add(&format!("encoder.layer.0.{part}.bias"), &shape[..1]);
        }
        add("encoder.layer.0.layer_scale1.lambda1", &[DIM]);
        add("encoder.layer.0.layer_scale2.lambda1", &[DIM]);
        let file = std::env::temp_dir().join(format!("patina-gated-{}", std::process::id()));
        candle_core::safetensors::save(&weights, &file).unwrap();
        let net = Dinov2::load("gated", &file);
        std::fs::remove_file(&file).unwrap();
        let tile = wave(3 * TILE * TILE, 0.37)
            .iter()
            .map(|v| *v as f32)
            .collect();
        let out = net.unwrap().net.forward(tile, 1).unwrap();
        assert_eq!(out.dims3().unwrap(), (1, 259, DIM));
        for (token, [a, b]) in [
            (0, [0.04619, 0.46605]),
            (1, [0.0251, 0.43161]),
            (3, [0.11281, 0.12092]),
            (258, [-0.00955, 0.28892]),
        ] {
            let v = tokens(&out, token, 1).unwrap();
            assert!(
                (v[1] - a).abs() < 1e-4 && (v[2] - b).abs() < 1e-4,
                "{token}: {:?}",
                &v[..3]
            );
        }
    }
}
