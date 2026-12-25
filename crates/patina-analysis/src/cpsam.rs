//! The Cellpose-SAM network (`cpsam`), built natively from the PyTorch
//! weights file its authors publish, and run with candle.
//!
//! The network is the image encoder of Segment Anything (ViT-L: 24
//! transformer blocks of width 1024, 16 heads, decomposed relative position
//! embeddings) with 8 x 8 pixel patches on 256 x 256 tiles, global attention
//! in every block, and a 1 x 1 readout to 3 x 8 x 8 values per patch: Y
//! flow, X flow and cell probability per pixel. It follows `CPSAM.forward`
//! in `cellpose/vit.py` (Cellpose 4) and `ImageEncoderViT` in
//! `segment_anything`.

use std::path::Path;

use candle_core::pickle::PthTensors;
use candle_core::{D, DType, Device, Module, Tensor};
use candle_nn::{Linear, ops};
use rayon::prelude::*;

use crate::image::Image;
use crate::net::{Network, Output};

/// Tile side the network takes.
pub const TILE: usize = 256;
/// Patch side.
const PATCH: usize = 8;
/// Tokens per tile side.
const GRID: usize = TILE / PATCH;
const HEADS: usize = 16;
const EPS: f64 = 1e-6;

type Result<T> = std::result::Result<T, String>;

/// Set to 1 to run the network on a GPU all the same, to find out whether it
/// is right there.
const TRY_GPU: &str = "PATINA_TRY_CELLPOSE_SAM_ON_GPU";

/// On an NVIDIA GPU this network found 1 cell where the processor found 251,
/// without an error (issue 544). Until a GPU gives the processor's
/// cells, refuse rather than answer wrongly.
fn may_run(on_processor: bool, trying: bool) -> Result<()> {
    if on_processor || trying {
        return Ok(());
    }
    Err(
        "Cellpose-SAM finds the wrong cells on a GPU, so it only runs on the processor \
         for now: use --device cpu (or PATINA_DEVICE=cpu)"
            .into(),
    )
}

fn e(err: candle_core::Error) -> String {
    err.to_string()
}

struct Block {
    norm1: (Tensor, Tensor),
    qkv: Linear,
    proj: Linear,
    /// Relative position embeddings, resized to `2 * GRID - 1` rows and
    /// gathered to (query, key, head_dim) for height and width.
    rel_h: Tensor,
    rel_w: Tensor,
    norm2: (Tensor, Tensor),
    lin1: Linear,
    lin2: Linear,
}

/// The Cellpose-SAM network.
pub struct CpSam {
    patch_w: Tensor,
    patch_b: Tensor,
    pos_embed: Tensor,
    blocks: Vec<Block>,
    neck0: Tensor,
    neck1: (Tensor, Tensor),
    neck2: Tensor,
    neck3: (Tensor, Tensor),
    out_w: Tensor,
    out_b: Tensor,
    outputs: Vec<String>,
}

/// `F.interpolate(mode="linear", align_corners=False)` of the rows of `t`
/// (rows x cols) to `n` rows.
fn resize_rows(t: &[f32], rows: usize, cols: usize, n: usize) -> Vec<f32> {
    if rows == n {
        return t.to_vec();
    }
    let scale = rows as f64 / n as f64;
    let mut out = vec![0.0f32; n * cols];
    for i in 0..n {
        let src = ((i as f64 + 0.5) * scale - 0.5).max(0.0);
        let i0 = (src.floor() as usize).min(rows - 1);
        let i1 = (i0 + 1).min(rows - 1);
        let l1 = (src - i0 as f64) as f32;
        let l0 = 1.0 - l1;
        for c in 0..cols {
            out[i * cols + c] = l0 * t[i0 * cols + c] + l1 * t[i1 * cols + c];
        }
    }
    out
}

/// A tensor saved as a strided view (such as `pos_embed[:, ::2, ::2]`),
/// which candle's reader refuses: read its storage and gather.
fn read_strided(
    path: &Path,
    info: &candle_core::pickle::TensorInfo,
    dev: &Device,
) -> Result<Tensor> {
    use std::io::Read;
    if info.dtype != DType::F32 {
        return Err(format!(
            "{}: strided {} is not f32",
            path.display(),
            info.name
        ));
    }
    let file = std::fs::File::open(path).map_err(|err| err.to_string())?;
    let mut zip =
        zip::ZipArchive::new(std::io::BufReader::new(file)).map_err(|err| err.to_string())?;
    let mut entry = zip.by_name(&info.path).map_err(|err| err.to_string())?;
    let mut bytes = Vec::new();
    entry
        .read_to_end(&mut bytes)
        .map_err(|err| err.to_string())?;
    let storage: Vec<f32> = bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| f32::from_le_bytes(*b))
        .collect();
    let dims = info.layout.dims().to_vec();
    let strides = info.layout.stride().to_vec();
    let count: usize = dims.iter().product();
    let mut out = Vec::with_capacity(count);
    let mut idx = vec![0usize; dims.len()];
    for _ in 0..count {
        let off = info.layout.start_offset()
            + idx.iter().zip(&strides).map(|(i, s)| i * s).sum::<usize>();
        out.push(
            *storage
                .get(off)
                .ok_or_else(|| format!("{}: {} out of range", path.display(), info.name))?,
        );
        for d in (0..dims.len()).rev() {
            idx[d] += 1;
            if idx[d] < dims[d] {
                break;
            }
            idx[d] = 0;
        }
    }
    Tensor::from_vec(out, dims, dev).map_err(e)
}

/// `get_rel_pos(GRID, GRID, rel_pos)`: (query, key, head_dim).
fn rel_pos(t: &Tensor) -> Result<Tensor> {
    let (rows, cols) = t.dims2().map_err(e)?;
    let v: Vec<f32> = t.flatten_all().and_then(|t| t.to_vec1()).map_err(e)?;
    let n = 2 * GRID - 1;
    let r = resize_rows(&v, rows, cols, n);
    let mut out = Vec::with_capacity(GRID * GRID * cols);
    for q in 0..GRID {
        for k in 0..GRID {
            let idx = q + GRID - 1 - k;
            out.extend_from_slice(&r[idx * cols..(idx + 1) * cols]);
        }
    }
    Tensor::from_vec(out, (GRID, GRID, cols), t.device()).map_err(e)
}

/// LayerNorm over channels of an NCHW tensor (`LayerNorm2d`).
fn layer_norm_2d(x: &Tensor, (w, b): &(Tensor, Tensor)) -> Result<Tensor> {
    let x = x.permute((0, 2, 3, 1)).map_err(e)?;
    let x = ops::layer_norm(&x.contiguous().map_err(e)?, w, b, EPS as f32).map_err(e)?;
    x.permute((0, 3, 1, 2))
        .and_then(|t| t.contiguous())
        .map_err(e)
}

/// What every head adds up, `q`, `k` and `v` being (heads, tokens, numbers a
/// head) and `relative` the position tables for rows and columns, each
/// (`GRID`, numbers a head, `GRID`).
///
/// For the processor: one head per task. The heads' matrices are small, so
/// running them side by side keeps every core busy.
fn heads_side_by_side(
    q: &Tensor,
    k: &Tensor,
    v: &Tensor,
    (rh_t, rw_t): (&Tensor, &Tensor),
) -> Result<Tensor> {
    let (heads, n, hd) = q.dims3().map_err(e)?;
    let scale = 1.0 / (hd as f64).sqrt();
    let head = |i: usize| -> candle_core::Result<Tensor> {
        let (q, k, v) = (q.get(i)?, k.get(i)?, v.get(i)?);
        let attn = (&q * scale)?.matmul(&k.t()?)?;
        // Decomposed relative positions (with the unscaled q):
        // rel_h[h, w, kh] = q[h, w, :] . Rh[h, kh, :]
        // rel_w[h, w, kw] = q[h, w, :] . Rw[w, kw, :]
        let rq = q.reshape((GRID, GRID, hd))?;
        let rel_h = rq.matmul(rh_t)?;
        let rel_w = rq.transpose(0, 1)?.contiguous()?.matmul(rw_t)?;
        let attn = attn
            .reshape((GRID, GRID, GRID, GRID))?
            .broadcast_add(&rel_h.unsqueeze(3)?)?
            .broadcast_add(&rel_w.transpose(0, 1)?.unsqueeze(2)?)?
            .reshape((n, n))?;
        ops::softmax_last_dim(&attn)?.matmul(&v)
    };
    let out: candle_core::Result<Vec<Tensor>> = (0..heads).into_par_iter().map(head).collect();
    out.and_then(|heads| Tensor::stack(&heads, 0)).map_err(e)
}

/// The same for a GPU: all heads in one go, sent from one thread.
fn heads_together(
    q: &Tensor,
    k: &Tensor,
    v: &Tensor,
    (rh_t, rw_t): (&Tensor, &Tensor),
) -> candle_core::Result<Tensor> {
    let (heads, n, hd) = q.dims3()?;
    let scale = 1.0 / (hd as f64).sqrt();
    let attn = (q * scale)?.matmul(&k.t()?)?;
    let rq = q.reshape((heads, GRID, GRID, hd))?;
    // The row (or column) goes first, so that each has its own table.
    let rel_h = rq
        .permute((1, 0, 2, 3))?
        .reshape((GRID, heads * GRID, hd))?
        .matmul(rh_t)?
        .reshape((GRID, heads, GRID, GRID))?
        .permute((1, 0, 2, 3))?;
    let rel_w = rq
        .permute((2, 0, 1, 3))?
        .reshape((GRID, heads * GRID, hd))?
        .matmul(rw_t)?
        .reshape((GRID, heads, GRID, GRID))?
        .permute((1, 2, 0, 3))?;
    let attn = attn
        .reshape((heads, GRID, GRID, GRID, GRID))?
        .broadcast_add(&rel_h.unsqueeze(4)?)?
        .broadcast_add(&rel_w.unsqueeze(3)?)?
        .reshape((heads, n, n))?;
    ops::softmax_last_dim(&attn)?.matmul(v)
}

impl CpSam {
    /// Load the weights file (`cpsam`, a PyTorch state dict).
    pub fn load(path: &Path) -> Result<Self> {
        let dev = crate::device::device();
        let trying = std::env::var(TRY_GPU).is_ok_and(|v| v == "1");
        may_run(dev.is_cpu(), trying)?;
        Self::load_on(path, &dev)
    }

    fn load_on(path: &Path, dev: &Device) -> Result<Self> {
        let pth =
            PthTensors::new(path, None).map_err(|err| format!("{}: {err}", path.display()))?;
        let get = |name: &str| -> Result<Tensor> {
            let info = pth.tensor_infos().get(name).ok_or_else(|| {
                format!(
                    "{}: no tensor {name}; not a Cellpose-SAM file?",
                    path.display()
                )
            })?;
            let t = if info.layout.is_contiguous() {
                pth.get(name).map_err(e)?.expect("listed")
            } else {
                read_strided(path, info, dev)?
            };
            t.to_dtype(DType::F32)
                .and_then(|t| t.to_device(dev))
                .map_err(e)
        };
        let norm = |p: &str| -> Result<(Tensor, Tensor)> {
            Ok((get(&format!("{p}.weight"))?, get(&format!("{p}.bias"))?))
        };
        let linear = |p: &str| -> Result<Linear> {
            Ok(Linear::new(
                get(&format!("{p}.weight"))?,
                Some(get(&format!("{p}.bias"))?),
            ))
        };
        let mut blocks = Vec::new();
        for i in 0.. {
            let p = format!("encoder.blocks.{i}");
            if !pth
                .tensor_infos()
                .contains_key(&format!("{p}.norm1.weight"))
            {
                break;
            }
            blocks.push(Block {
                norm1: norm(&format!("{p}.norm1"))?,
                qkv: linear(&format!("{p}.attn.qkv"))?,
                proj: linear(&format!("{p}.attn.proj"))?,
                rel_h: rel_pos(&get(&format!("{p}.attn.rel_pos_h"))?)?,
                rel_w: rel_pos(&get(&format!("{p}.attn.rel_pos_w"))?)?,
                norm2: norm(&format!("{p}.norm2"))?,
                lin1: linear(&format!("{p}.mlp.lin1"))?,
                lin2: linear(&format!("{p}.mlp.lin2"))?,
            });
        }
        if blocks.is_empty() {
            return Err(format!(
                "{}: no transformer blocks; not a Cellpose-SAM file?",
                path.display()
            ));
        }
        let pos_embed = get("encoder.pos_embed")?;
        if pos_embed.dims() != [1, GRID, GRID, 1024] {
            return Err(format!(
                "{}: position embeddings are {:?}, expected [1, {GRID}, {GRID}, 1024]",
                path.display(),
                pos_embed.dims()
            ));
        }
        Ok(Self {
            patch_w: get("encoder.patch_embed.proj.weight")?,
            patch_b: get("encoder.patch_embed.proj.bias")?,
            pos_embed,
            blocks,
            neck0: get("encoder.neck.0.weight")?,
            neck1: norm("encoder.neck.1")?,
            neck2: get("encoder.neck.2.weight")?,
            neck3: norm("encoder.neck.3")?,
            out_w: get("out.weight")?,
            out_b: get("out.bias")?,
            outputs: vec!["flows".into()],
        })
    }

    /// Run on a batch of tiles, NCHW with 1 to 3 channels, 256 x 256.
    /// Returns N x 3 x 256 x 256: Y flow, X flow, cell probability.
    pub fn forward(&self, x: &Tensor) -> Result<Tensor> {
        self.forward_as(x, !x.device().is_cpu())
    }

    /// `together`: all attention heads in one go, or side by side.
    fn forward_as(&self, x: &Tensor, together: bool) -> Result<Tensor> {
        let (b, c, h, w) = x.dims4().map_err(e)?;
        if h != TILE || w != TILE || c == 0 || c > 3 {
            return Err(format!(
                "Cellpose-SAM takes 1 to 3 channels of {TILE} x {TILE}; got {c} x {h} x {w}"
            ));
        }
        // Patch embedding with the first c input channels' weights.
        let pw = self
            .patch_w
            .narrow(1, 0, c)
            .map_err(e)?
            .contiguous()
            .map_err(e)?;
        let x = x.conv2d(&pw, 0, PATCH, 1, 1).map_err(e)?;
        let x = x
            .broadcast_add(&self.patch_b.reshape((1, (), 1, 1)).map_err(e)?)
            .map_err(e)?;
        let mut x = x
            .permute((0, 2, 3, 1))
            .and_then(|t| t.broadcast_add(&self.pos_embed))
            .map_err(e)?;
        for blk in &self.blocks {
            x = self.block(blk, &x, b, together)?;
        }
        // Neck.
        let x = x
            .permute((0, 3, 1, 2))
            .and_then(|t| t.contiguous())
            .map_err(e)?;
        let x = x.conv2d(&self.neck0, 0, 1, 1, 1).map_err(e)?;
        let x = layer_norm_2d(&x, &self.neck1)?;
        let x = x.conv2d(&self.neck2, 1, 1, 1, 1).map_err(e)?;
        let x = layer_norm_2d(&x, &self.neck3)?;
        // Readout: 3 x 8 x 8 values per token, then back to pixels (the
        // fixed identity transposed convolution W2 is a pixel shuffle).
        let x = x.conv2d(&self.out_w, 0, 1, 1, 1).map_err(e)?;
        let x = x
            .broadcast_add(&self.out_b.reshape((1, (), 1, 1)).map_err(e)?)
            .map_err(e)?;
        // (b, 3*8*8, G, G) -> (b, 3, 8, 8, G, G) -> (b, 3, G, 8, G, 8)
        x.reshape((b, 3, PATCH, PATCH, GRID, GRID))
            .and_then(|t| t.permute((0, 1, 4, 2, 5, 3)))
            .and_then(|t| t.reshape((b, 3, TILE, TILE)))
            .map_err(e)
    }

    fn block(&self, blk: &Block, x: &Tensor, b: usize, together: bool) -> Result<Tensor> {
        let dim = x.dim(D::Minus1).map_err(e)?;
        let hd = dim / HEADS;
        let n = GRID * GRID;
        let shortcut = x;
        let x = ops::layer_norm(
            &x.contiguous().map_err(e)?,
            &blk.norm1.0,
            &blk.norm1.1,
            EPS as f32,
        )
        .map_err(e)?;
        // qkv: (b, n, 3, heads, hd) -> (3, b*heads, n, hd)
        let qkv = blk
            .qkv
            .forward(&x.reshape((b, n, dim)).map_err(e)?)
            .and_then(|t| t.reshape((b, n, 3, HEADS, hd)))
            .and_then(|t| t.permute((2, 0, 3, 1, 4)))
            .and_then(|t| t.reshape((3, b * HEADS, n, hd)))
            .map_err(e)?;
        let q = qkv.get(0).and_then(|t| t.contiguous()).map_err(e)?;
        let k = qkv.get(1).and_then(|t| t.contiguous()).map_err(e)?;
        let v = qkv.get(2).and_then(|t| t.contiguous()).map_err(e)?;
        let rh_t = blk
            .rel_h
            .transpose(1, 2)
            .and_then(|t| t.contiguous())
            .map_err(e)?;
        let rw_t = blk
            .rel_w
            .transpose(1, 2)
            .and_then(|t| t.contiguous())
            .map_err(e)?;
        let relative = (&rh_t, &rw_t);
        let attn = if together {
            heads_together(&q, &k, &v, relative).map_err(e)?
        } else {
            heads_side_by_side(&q, &k, &v, relative)?
        };
        let y = attn
            .reshape((b, HEADS, GRID, GRID, hd))
            .and_then(|t| t.permute((0, 2, 3, 1, 4)))
            .and_then(|t| t.reshape((b, n, dim)))
            .and_then(|t| blk.proj.forward(&t))
            .and_then(|t| t.reshape((b, GRID, GRID, dim)))
            .map_err(e)?;
        let x = (shortcut + y).map_err(e)?;
        let h = ops::layer_norm(
            &x.contiguous().map_err(e)?,
            &blk.norm2.0,
            &blk.norm2.1,
            EPS as f32,
        )
        .and_then(|t| t.reshape((b, n, dim)))
        .and_then(|t| blk.lin1.forward(&t))
        .and_then(|t| t.gelu_erf())
        .and_then(|t| blk.lin2.forward(&t))
        .and_then(|t| t.reshape((b, GRID, GRID, dim)))
        .map_err(e)?;
        (x + h).map_err(e)
    }
}

impl Network for CpSam {
    /// One 256 x 256 tile, channels last (1 to 3 channels), to Y flow, X
    /// flow and cell probability, channels last.
    fn run(&self, input: &Image) -> Result<Vec<Output>> {
        let (h, w, c) = (input.height, input.width, input.channels);
        let x = Tensor::from_slice(&input.data, (1, h, w, c), self.pos_embed.device())
            .and_then(|t| t.permute((0, 3, 1, 2)))
            .and_then(|t| t.contiguous())
            .map_err(e)?;
        let y = self.forward(&x)?;
        let v: Vec<f32> = y
            .get(0)
            .and_then(|t| t.permute((1, 2, 0)))
            .and_then(|t| t.flatten_all())
            .and_then(|t| t.to_vec1())
            .map_err(e)?;
        Ok(vec![(v, vec![1, TILE, TILE, 3])])
    }

    fn outputs(&self) -> &[String] {
        &self.outputs
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resize_matches_torch_linear() {
        // F.interpolate(torch.tensor([[[0., 1., 2., 3.]]]), size=6,
        // mode="linear"): src = (i + 0.5) * 4/6 - 0.5, clamped to the ends.
        let r = resize_rows(&[0.0, 1.0, 2.0, 3.0], 4, 1, 6);
        let want = [0.0, 0.5, 1.166_666_7, 1.833_333_4, 2.5, 3.0];
        for (a, b) in r.iter().zip(want) {
            assert!((a - b).abs() < 1e-5, "{r:?}");
        }
    }

    #[test]
    fn heads_together_or_side_by_side_are_the_same() {
        let (heads, hd) = (2, 4);
        let random = |dims: &[usize]| Tensor::randn(0f32, 1.0, dims, &Device::Cpu).unwrap();
        let [q, k, v] = [(); 3].map(|()| random(&[heads, GRID * GRID, hd]));
        let (rh, rw) = (random(&[GRID, hd, GRID]), random(&[GRID, hd, GRID]));
        let a = heads_side_by_side(&q, &k, &v, (&rh, &rw)).unwrap();
        let b = heads_together(&q, &k, &v, (&rh, &rw)).unwrap();
        let apart = (a - b).unwrap().abs().unwrap().max_all().unwrap();
        let apart = apart.to_scalar::<f32>().unwrap();
        assert!(apart < 1e-5, "{apart}");
    }

    #[test]
    fn a_gpu_is_refused_until_it_is_right() {
        assert!(may_run(true, false).is_ok());
        assert!(may_run(false, true).is_ok());
        assert!(may_run(false, false).unwrap_err().contains("--device cpu"));
    }

    /// Needs a GPU and the weights: `PATINA_TEST_CPSAM=.../cellpose-sam.pt
    /// PATINA_DEVICE=cuda cargo test --release --features cuda -- --ignored
    /// --nocapture gpu_and_processor`.
    #[test]
    #[ignore]
    fn gpu_and_processor_agree() {
        let path = std::env::var("PATINA_TEST_CPSAM").expect("PATINA_TEST_CPSAM");
        let gpu = crate::device::open(&std::env::var("PATINA_DEVICE").unwrap()).unwrap();
        // Dark discs on a light ground, with some grain.
        let pixel = |i: usize| {
            let (c, y, x) = (i / (TILE * TILE), i / TILE % TILE, i % TILE);
            let nucleus = ((y % 36) as f32 - 18.0).hypot((x % 36) as f32 - 18.0) < 10.0;
            let colour = if nucleus {
                [0.4, 0.2, 0.5]
            } else {
                [0.9, 0.7, 0.85]
            };
            colour[c] + ((x * 7919 + y * 104_729) % 97) as f32 / 970.0
        };
        let tile: Vec<f32> = (0..3 * TILE * TILE).map(pixel).collect();
        let run = |dev: &Device, together: &[bool]| -> Vec<Tensor> {
            let net = CpSam::load_on(Path::new(&path), dev).unwrap();
            let x = Tensor::from_slice(&tile, (1, 3, TILE, TILE), dev).unwrap();
            let out = together.iter().map(|&t| net.forward_as(&x, t).unwrap());
            out.map(|t| t.to_device(&Device::Cpu).unwrap()).collect()
        };
        let right = &run(&Device::Cpu, &[false])[0];
        let apart = |t: &Tensor| {
            let largest = (t - right).unwrap().abs().unwrap().max_all().unwrap();
            largest.to_scalar::<f32>().unwrap()
        };
        let got: Vec<f32> = run(&gpu, &[true, true, false, false])
            .iter()
            .map(apart)
            .collect();
        println!("largest difference, heads together (twice) and side by side (twice): {got:?}");
        assert!(got[0] < 0.01 && got[1] < 0.01, "{got:?}");
    }
}
