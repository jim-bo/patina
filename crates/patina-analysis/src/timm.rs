//! Pathology networks published as PyTorch files with the parameter names of
//! the timm library: UNI2-h and CONCH v1.5 (Mahmood lab), which describe
//! whole tiles for [`crate::embed`]. Built from the files as their authors
//! publish them, which each person downloads with their own access: the
//! licence (CC BY-NC-ND 4.0) lets nobody pass them on.
//!
//! Both are the vision transformer of [`crate::dinov2`]. UNI2-h describes a
//! tile by its class token. CONCH v1.5 asks one learned question of every
//! token (attentional pooling, as in CoCa) and gives the answer.
//!
//! `examples/embed_tiles.rs` gives the numbers for tiles in a file, to
//! compare with PyTorch.

use std::path::Path;
use std::sync::{Arc, Mutex};

use candle_core::pickle::PthTensors;
use candle_core::{D, DType, Tensor};
use candle_nn::{Linear, Module, ops};

use crate::ModelCard;
use crate::dinov2::{
    BATCH, Block, HEAD_DIM, Loaded, MEAN, Mlp, SD, Transformer, resize_positions, tokens,
};

/// The `kind` of these models' cards.
pub const KIND: &str = "timm";
/// Attention heads of CONCH's last step.
const POOL_HEADS: usize = 8;
/// PyTorch's own, which CONCH's last step uses.
const POOL_EPS: f32 = 1e-5;

type Result<T> = std::result::Result<T, String>;
type Norm = (Tensor, Tensor);

fn e(err: candle_core::Error) -> String {
    err.to_string()
}

/// One question asked of all tokens, whose answer describes the tile.
struct Pool {
    /// The question, `(1, heads, 1, dim / heads)`: the same for every tile.
    query: Tensor,
    norm: Norm,
    key_value: Linear,
    out: Linear,
    last: Norm,
}

impl Pool {
    fn forward(&self, x: &Tensor) -> candle_core::Result<Tensor> {
        let (n, tokens, _) = x.dims3()?;
        let x = ops::layer_norm(x, &self.norm.0, &self.norm.1, POOL_EPS)?;
        let both = self.key_value.forward(&x)?.chunk(2, D::Minus1)?;
        let width = both[0].dim(D::Minus1)?;
        let split = |t: &Tensor| {
            t.reshape((n, tokens, POOL_HEADS, width / POOL_HEADS))?
                .transpose(1, 2)?
                .contiguous()
        };
        let (k, v) = (split(&both[0])?, split(&both[1])?);
        let (_, heads, one, each) = self.query.dims4()?;
        let q = self
            .query
            .broadcast_as((n, heads, one, each))?
            .contiguous()?;
        let a = (q.matmul(&k.t()?.contiguous()?)? / (each as f64).sqrt())?;
        let y = ops::softmax(&a, D::Minus1)?.matmul(&v)?;
        let y = y.transpose(1, 2)?.reshape((n, 1, width))?;
        ops::layer_norm(&self.out.forward(&y)?, &self.last.0, &self.last.1, POOL_EPS)
    }
}

/// CONCH's places as its features are made in practice. Its file has a place
/// for each of 28 x 28 patches, but the loader in common use builds the
/// network for 14 x 14, so the places are averaged two by two and then
/// stretched back. Slide-level models learn from features made that way, so
/// Patina's have to be too. With the places as published, 12 tiles came out
/// up to 1.5% different (as one minus the cosine).
fn halved(place: &Tensor, grid: usize, dim: usize) -> candle_core::Result<Tensor> {
    let v: Vec<f32> = place.flatten_all()?.to_vec1()?;
    let (class, v) = v.split_at(dim);
    let half = grid / 2;
    let mut small = vec![0f32; half * half * dim];
    for (i, small) in small.chunks_exact_mut(dim).enumerate() {
        let (y, x) = (2 * (i / half), 2 * (i % half));
        for old in [y * grid + x, (y + 1) * grid + x] {
            let pair = v[old * dim..][..2 * dim].split_at(dim);
            for ((s, a), b) in small.iter_mut().zip(pair.0).zip(pair.1) {
                *s += (a + b) / 4.0;
            }
        }
    }
    // The loader asks for a tenth of a patch more than there is.
    let scale = half as f64 / (grid as f64 + 0.1);
    let mut all = class.to_vec();
    all.extend(resize_positions(&small, half, grid, scale, dim));
    Tensor::from_vec(all, (1, grid * grid + 1, dim), place.device())
}

/// A network, ready to run.
pub struct Timm {
    id: String,
    /// Side of the tiles it is given, pixels. They are shrunk to what the
    /// network reads.
    given: usize,
    net: Transformer,
    pool: Option<Pool>,
}

impl Timm {
    pub fn load_card(card: &ModelCard) -> Result<Self> {
        Self::load(&card.name, &card.weights_path(), card.tile_size)
    }

    /// Load the file its authors publish. `given` is the side of the tiles
    /// it will describe, in pixels.
    pub fn load(id: &str, path: &Path, given: usize) -> Result<Self> {
        let dev = crate::device::device();
        let bad = |why: &str| format!("{}: {why}", path.display());
        let file = PthTensors::new(path, None).map_err(|err| bad(&err.to_string()))?;
        let has = |name: &str| file.tensor_infos().contains_key(name);
        let get = |name: &str| -> Result<Tensor> {
            let t = file.get(name).map_err(e)?;
            t.ok_or_else(|| bad(&format!("no {name}: another network's file")))?
                .to_dtype(DType::F32)
                .and_then(|t| t.to_device(&dev))
                .map_err(e)
        };
        let norm = |p: &str| -> Result<Norm> {
            Ok((get(&format!("{p}.weight"))?, get(&format!("{p}.bias"))?))
        };
        let linear = |p: &str| norm(p).map(|(w, b)| Linear::new(w, Some(b)));
        let trunk = if has("trunk.cls_token") { "trunk." } else { "" };
        let class_token = get(&format!("{trunk}cls_token"))?;
        let dim = class_token.dim(2).map_err(e)?;

        let mut blocks = Vec::new();
        for i in 0.. {
            let p = format!("{trunk}blocks.{i}");
            if !has(&format!("{p}.norm1.weight")) {
                break;
            }
            // One matrix makes the query, the key and the value.
            let (w, b) = norm(&format!("{p}.attn.qkv"))?;
            if w.dims() != [3 * dim, dim] {
                return Err(bad("attention of another shape"));
            }
            let third = |k: usize| {
                let w = w.narrow(0, k * dim, dim).and_then(|t| t.contiguous());
                let b = b.narrow(0, k * dim, dim).and_then(|t| t.contiguous());
                Ok::<_, String>(Linear::new(w.map_err(e)?, Some(b.map_err(e)?)))
            };
            let (first, last) = (
                linear(&format!("{p}.mlp.fc1"))?,
                linear(&format!("{p}.mlp.fc2"))?,
            );
            // A gated layer hands on half of what the first one makes.
            let made = first.weight().dim(0).map_err(e)?;
            let taken = last.weight().dim(1).map_err(e)?;
            blocks.push(Block {
                norm1: norm(&format!("{p}.norm1"))?,
                query: third(0)?,
                key: third(1)?,
                value: third(2)?,
                out: linear(&format!("{p}.attn.proj"))?,
                scale1: get(&format!("{p}.ls1.gamma"))?,
                norm2: norm(&format!("{p}.norm2"))?,
                mlp: if made == 2 * taken {
                    Mlp::Gated(first, last)
                } else {
                    Mlp::Plain(first, last)
                },
                scale2: get(&format!("{p}.ls2.gamma"))?,
            });
        }
        let patch_w = get(&format!("{trunk}patch_embed.proj.weight"))?;
        let (_, depth, patch, _) = patch_w.dims4().map_err(e)?;
        if blocks.is_empty() || depth != 3 || dim % HEAD_DIM != 0 {
            return Err(bad("another network's file"));
        }

        // A square of patches has a place each, and the class token may.
        let place = get(&format!("{trunk}pos_embed"))?;
        let n = place.dim(1).map_err(e)?;
        let grid = n.isqrt();
        let position = match n - grid * grid {
            0 => {
                let none = Tensor::zeros((1, 1, dim), DType::F32, &dev).map_err(e)?;
                Tensor::cat(&[&none, &place], 1).map_err(e)?
            }
            1 if has("attn_pool_contrast.query") => halved(&place, grid, dim).map_err(e)?,
            1 => place,
            _ => return Err(bad("its tiles are not square")),
        };
        let registers = format!("{trunk}reg_token");
        let net = Transformer {
            dim,
            side: grid * patch,
            patch,
            patch_w,
            patch_b: get(&format!("{trunk}patch_embed.proj.bias"))?
                .reshape((1, dim, 1, 1))
                .map_err(e)?,
            class_token,
            registers: has(&registers).then(|| get(&registers)).transpose()?,
            position,
            blocks,
            norm: norm(&format!("{trunk}norm"))?,
        };

        let pool = "attn_pool_contrast";
        let pool = has(&format!("{pool}.query")).then(|| {
            let plain =
                |p: &str| Ok::<_, String>(Linear::new(get(&format!("{pool}.{p}.weight"))?, None));
            let asked = get(&format!("{pool}.query"))?;
            let (w, b) = norm(&format!("{pool}.ln_q"))?;
            let asked = ops::layer_norm(&asked, &w, &b, POOL_EPS).map_err(e)?;
            let asked = plain("to_q")?.forward(&asked).map_err(e)?;
            let each = asked.dim(1).map_err(e)? / POOL_HEADS;
            Ok::<_, String>(Pool {
                query: asked.reshape((1, POOL_HEADS, 1, each)).map_err(e)?,
                norm: norm(&format!("{pool}.ln_k"))?,
                key_value: plain("to_kv")?,
                out: plain("to_out")?,
                last: norm("ln_contrast")?,
            })
        });
        Ok(Self {
            id: id.to_owned(),
            given,
            net,
            pool: pool.transpose()?,
        })
    }
}

impl crate::embed::TileEncoder for Timm {
    fn id(&self) -> &str {
        &self.id
    }

    fn tile(&self) -> usize {
        self.given
    }

    fn dim(&self) -> usize {
        match &self.pool {
            Some(p) => p.last.0.elem_count(),
            None => self.net.dim,
        }
    }

    fn encode(&self, pixels: &[f32], tiles: usize) -> Result<Vec<f32>> {
        let (given, side) = (self.given, self.net.side);
        let mut out = Vec::with_capacity(tiles * self.dim());
        for batch in pixels.chunks(BATCH * given * given * 3) {
            let n = batch.len() / (given * given * 3);
            let mut x = Vec::with_capacity(n * side * side * 3);
            for tile in batch.chunks_exact(given * given * 3) {
                let small = shrink(tile, given, side);
                for c in 0..3 {
                    let plane = small.iter().skip(c).step_by(3);
                    x.extend(plane.map(|v| (f32::from(*v) / 255.0 - MEAN[c]) / SD[c]));
                }
            }
            let _turn = crate::device::turn();
            let all = self.net.forward(x, n).map_err(e)?;
            let one = match &self.pool {
                Some(p) => p.forward(&all).map_err(e)?,
                None => all,
            };
            out.extend(tokens(&one, 0, 1)?);
        }
        Ok(out)
    }
}

/// A square RGB tile made `to` pixels a side. Each new pixel is an average of
/// the old ones around it, weighted by how near they are, across and then
/// down. In whole numbers, as Pillow does it: these networks were trained
/// behind its resize, and a difference in rounding shows in their numbers.
fn shrink(tile: &[f32], from: usize, to: usize) -> Vec<u8> {
    const ONE: f64 = (1 << 22) as f64;
    let tile: Vec<u8> = tile.iter().map(|v| (v + 0.5) as u8).collect();
    if from == to {
        return tile;
    }
    let step = from as f64 / to as f64;
    let reach = step.max(1.0);
    let near: Vec<(usize, Vec<i64>)> = (0..to)
        .map(|i| {
            let at = (i as f64 + 0.5) * step;
            let first = (at - reach + 0.5).max(0.0) as usize;
            let end = ((at + reach + 0.5) as usize).min(from);
            let w: Vec<f64> = (first..end)
                .map(|j| (1.0 - ((j as f64 + 0.5 - at) / reach).abs()).max(0.0))
                .collect();
            let sum: f64 = w.iter().sum();
            let whole = |w: f64| (w / sum * ONE + 0.5) as i64;
            (first, w.into_iter().map(whole).collect())
        })
        .collect();
    // The average of every `gap`-th of `old`.
    let mean = |old: &[u8], gap: usize, w: &[i64]| {
        let sum: i64 = old
            .iter()
            .step_by(gap)
            .zip(w)
            .map(|(v, w)| i64::from(*v) * w)
            .sum();
        ((sum + (1 << 21)) >> 22).clamp(0, 255) as u8
    };
    let mut across = vec![0u8; from * to * 3];
    for (line, new) in tile.chunks_exact(from * 3).zip(across.chunks_mut(to * 3)) {
        for ((first, w), px) in near.iter().zip(new.as_chunks_mut::<3>().0) {
            for (c, px) in px.iter_mut().enumerate() {
                *px = mean(&line[first * 3 + c..], 3, w);
            }
        }
    }
    let mut out = vec![0u8; to * to * 3];
    for ((first, w), new) in near.iter().zip(out.chunks_mut(to * 3)) {
        for (x, px) in new.iter_mut().enumerate() {
            *px = mean(&across[first * to * 3 + x..], to * 3, w);
        }
    }
    out
}

/// The network of a card, loaded once and shared while anything uses it.
pub fn open(card: &ModelCard) -> Result<Arc<Timm>> {
    static LOADED: Loaded<Timm> = Mutex::new(Vec::new());
    crate::dinov2::shared(&LOADED, card.weights_path(), || Timm::load_card(card))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::embed::TileEncoder;

    /// Tiny made-up networks, with the parameter names of UNI2-h's and CONCH
    /// v1.5's files, and what PyTorch and timm make of a tile with them.
    #[test]
    fn describes_tiles_as_pytorch_does() {
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
        let tile: Vec<f32> = (0..20 * 20 * 3)
            .map(|i| (127.5 + 127.0 * (f64::from(i) * 0.37).sin()).floor() as f32)
            .collect();
        for (file, dim, want) in [
            ("tiny-uni2.bin", 64, [0.0, 0.231694, 0.395297, 0.239157]),
            ("tiny-conch.bin", 16, [0.0, 0.119051, -0.091688, 0.491601]),
        ] {
            let net = Timm::load("tiny", &fixtures.join(file), 20).unwrap();
            assert_eq!((net.tile(), net.dim()), (20, dim));
            let two = net.encode(&[tile.clone(), tile.clone()].concat(), 2);
            let two = two.unwrap();
            assert_eq!(two.len(), 2 * dim);
            for (a, b) in two.iter().zip(want).chain(two[dim..].iter().zip(want)) {
                assert!((a - b).abs() < 1e-5, "{file}: {:?}", &two[..4]);
            }
        }
    }

    #[test]
    fn another_file_is_refused() {
        let file = std::env::temp_dir().join(format!("patina-timm-{}", std::process::id()));
        std::fs::write(&file, b"not a network").unwrap();
        assert!(Timm::load("other", &file, 256).is_err());
        std::fs::remove_file(&file).unwrap();
    }

    #[test]
    fn each_kind_of_card_opens_its_own_network() {
        let dir = std::env::temp_dir().join(format!("patina-encoders-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
        std::fs::copy(fixtures.join("tiny-uni2.bin"), dir.join("tiny.bin")).unwrap();
        let card = r#"{"name": "tiny", "title": "Tiny", "kind": "timm", "file": "tiny.bin",
            "format": "pytorch", "input": "rgb", "channels_in": 3, "tile_size": 20}"#;
        std::fs::write(dir.join("tiny.json"), card).unwrap();
        let dirs = [dir.clone()];
        let net = crate::embed::open("tiny", &dirs).unwrap();
        assert_eq!((net.id(), net.tile(), net.dim()), ("tiny", 20, 64));
        assert!(crate::embed::open("other", &dirs).is_err());
        // A tissue classifier can't learn from it.
        assert!(crate::dinov2::installed(&dirs).is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
