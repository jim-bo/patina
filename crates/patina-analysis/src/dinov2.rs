//! DINOv2, Meta's general image network, as the pretrained network a tissue
//! classifier learns from ([`patina_core::pixel_classifier::Encoder`]).
//! Built natively from the `model.safetensors` file Meta publishes and run
//! with candle, on the CPU or the GPU chosen in [`crate::device`].
//!
//! A vision transformer with 14 x 14 pixel patches. The slide is read in
//! 224 x 224 pixel tiles, and each patch's output (384 numbers in the small
//! model) describes that patch in the light of its whole tile. It follows
//! `Dinov2Model` in Hugging Face's transformers; `examples/embed_image.rs`
//! compares the two.

use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError, Weak};

use candle_core::{D, DType, Tensor};
use candle_nn::{Linear, Module, ops};
use patina_core::pixel_classifier::{Embedding, Encoder, Rgb};

use crate::ModelCard;

/// Tile side, pixels.
pub const TILE: usize = 224;
/// Patch side, pixels.
pub const PATCH: usize = 14;
/// Patches per tile side.
const GRID: usize = TILE / PATCH;
const EPS: f32 = 1e-6;
/// Tiles run at once.
const BATCH: usize = 8;
/// Width of each attention head, the same in every size of the model.
const HEAD_DIM: usize = 64;
/// The mean and spread of the photographs it was trained on.
const MEAN: [f32; 3] = [0.485, 0.456, 0.406];
const SD: [f32; 3] = [0.229, 0.224, 0.225];

type Result<T> = std::result::Result<T, String>;

fn e(err: candle_core::Error) -> String {
    err.to_string()
}

struct Block {
    norm1: (Tensor, Tensor),
    query: Linear,
    key: Linear,
    value: Linear,
    out: Linear,
    scale1: Tensor,
    norm2: (Tensor, Tensor),
    fc1: Linear,
    fc2: Linear,
    scale2: Tensor,
}

/// The network, ready to run.
pub struct Dinov2 {
    id: String,
    dim: usize,
    patch_w: Tensor,
    patch_b: Tensor,
    class_token: Tensor,
    position: Tensor,
    blocks: Vec<Block>,
    norm: (Tensor, Tensor),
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
/// `to` a side: `F.interpolate(mode="bicubic", align_corners=False)`.
fn resize_positions(v: &[f32], from: usize, to: usize, dim: usize) -> Vec<f32> {
    let scale = from as f64 / to as f64;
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
                fc1: linear(&format!("{p}.mlp.fc1"))?,
                fc2: linear(&format!("{p}.mlp.fc2"))?,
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
        position.extend(resize_positions(&v[dim..], from, GRID, dim));
        Ok(Self {
            id: id.to_owned(),
            dim,
            patch_w: get("embeddings.patch_embeddings.projection.weight")?,
            patch_b: get("embeddings.patch_embeddings.projection.bias")?
                .reshape((1, dim, 1, 1))
                .map_err(e)?,
            class_token: get("embeddings.cls_token")?,
            position: Tensor::from_vec(position, (1, GRID * GRID + 1, dim), &dev).map_err(e)?,
            blocks,
            norm: norm("layernorm")?,
        })
    }

    /// Numbers for `n` tiles, NCHW and normalised: `(n, tokens, dim)`, the
    /// class token first, then the patches.
    fn forward(&self, x: Vec<f32>, n: usize) -> candle_core::Result<Tensor> {
        let dev = self.patch_w.device();
        let x = Tensor::from_vec(x, (n, 3, TILE, TILE), dev)?;
        let x = x
            .conv2d(&self.patch_w, 0, PATCH, 1, 1)?
            .broadcast_add(&self.patch_b)?
            .flatten_from(2)?
            .transpose(1, 2)?;
        let class = self.class_token.broadcast_as((n, 1, self.dim))?;
        let mut x = Tensor::cat(&[&class, &x], 1)?.broadcast_add(&self.position)?;
        let heads = self.dim / HEAD_DIM;
        let tokens = GRID * GRID + 1;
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
            let y = b.fc2.forward(&b.fc1.forward(&y)?.gelu_erf()?)?;
            x = (x + y.broadcast_mul(&b.scale2)?)?;
        }
        ops::layer_norm(&x, &self.norm.0, &self.norm.1, EPS)
    }
}

/// Some of the tokens, as numbers.
fn tokens(x: &Tensor, from: usize, n: usize) -> Result<Vec<f32>> {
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
        self.dim
    }

    fn encode(&self, pixels: &[f32], tiles: usize) -> Result<Vec<f32>> {
        let side = TILE * TILE;
        let mut out = Vec::with_capacity(tiles * self.dim);
        for batch in pixels.chunks(BATCH * side * 3) {
            let n = batch.len() / (side * 3);
            let mut x = vec![0f32; batch.len()];
            for (t, tile) in batch.chunks_exact(side * 3).enumerate() {
                for (i, v) in tile.iter().enumerate() {
                    let ch = i % 3;
                    x[(t * 3 + ch) * side + i / 3] = (v / 255.0 - MEAN[ch]) / SD[ch];
                }
            }
            let _turn = crate::device::turn();
            let described = self.forward(x, n).map_err(e)?;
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
        PATCH
    }

    fn embed(&self, img: &Rgb, want: &(dyn Fn(usize, usize) -> bool + Sync)) -> Result<Embedding> {
        let (cols, rows) = (img.width.div_ceil(PATCH), img.height.div_ceil(PATCH));
        let mut data = vec![0f32; cols * rows * self.dim];
        let mut tiles = Vec::new();
        for ty in (0..rows).step_by(GRID) {
            for tx in (0..cols).step_by(GRID) {
                let any = (ty..(ty + GRID).min(rows))
                    .any(|r| (tx..(tx + GRID).min(cols)).any(|c| want(c, r)));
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
                    for y in 0..TILE.min(img.height - ty * PATCH) {
                        for px in 0..TILE.min(img.width - tx * PATCH) {
                            let i = ((ty * PATCH + y) * img.width + tx * PATCH + px) * 3 + ch;
                            plane[y * TILE + px] =
                                (f32::from(img.pixels[i]) / 255.0 - MEAN[ch]) / SD[ch];
                        }
                    }
                }
            }
            let _turn = crate::device::turn();
            let out = self.forward(x, batch.len()).map_err(e)?;
            let out = tokens(&out, 1, GRID * GRID)?;
            for ((tx, ty), v) in batch.iter().zip(out.chunks_exact(GRID * GRID * self.dim)) {
                for r in 0..GRID.min(rows - ty) {
                    let n = GRID.min(cols - tx) * self.dim;
                    data[((ty + r) * cols + tx) * self.dim..][..n]
                        .copy_from_slice(&v[r * GRID * self.dim..][..n]);
                }
            }
        }
        Ok(Embedding {
            cols,
            rows,
            dim: self.dim,
            data,
        })
    }
}

/// The model cards of networks a tissue classifier can learn from, among
/// the models in `dirs`.
pub fn installed(dirs: &[std::path::PathBuf]) -> Vec<ModelCard> {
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
pub fn open(id: &str, dirs: &[std::path::PathBuf]) -> Result<Arc<Dinov2>> {
    static LOADED: Mutex<Vec<(std::path::PathBuf, Weak<Dinov2>)>> = Mutex::new(Vec::new());
    let card = installed(dirs)
        .into_iter()
        .find(|c| c.name == id)
        .ok_or_else(|| format!("the model {id} is not installed (Analyze > Download models…)"))?;
    let path = card.weights_path();
    let mut loaded = LOADED.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(m) = loaded
        .iter()
        .find(|(p, _)| *p == path)
        .and_then(|(_, m)| m.upgrade())
    {
        return Ok(m);
    }
    let m = Arc::new(Dinov2::load(id, &path)?);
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
        let r = resize_positions(&v, 4, 2, 1);
        for (a, b) in r.iter().zip([2.03125, 4.21875, 10.78125, 12.96875]) {
            assert!((a - b).abs() < 1e-4, "{r:?}");
        }
        // The same size changes nothing.
        assert_eq!(resize_positions(&v, 4, 4, 1), v);
    }
}
