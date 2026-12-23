//! Tissue or empty glass, by a small built-in model.
//!
//! The model is Conflux's `cx-tissue-seg` (Apache-2.0, see
//! `models/NOTICE-TISSUE.md`): a U-Net on a MobileNetV3 encoder that reads
//! the slide at [`MODEL_UM`] µm per pixel. It was trained on 194 TCGA images
//! that people outlined, so it knows fat, mucin and other tissue as pale as
//! glass, which no colour limit can. How well it does here is in
//! `docs/slide-qc-evidence.md`.
//!
//! Windows are laid and blended as in the authors' `conflux-segmentation`.

use std::ops::Range;
use std::sync::OnceLock;

use rten::Model;
use rten_tensor::NdTensor;
use rten_tensor::prelude::*;

/// The pixel size the model reads, µm.
pub const MODEL_UM: f64 = 40.0;
/// Model pixels per side of a window, and between two windows.
const WINDOW: usize = 512;
const STRIDE: usize = 448;

static WEIGHTS: &[u8] = include_bytes!("../models/tissue-conflux.onnx");

fn model() -> Result<&'static Model, String> {
    static MODEL: OnceLock<Result<Model, String>> = OnceLock::new();
    MODEL
        .get_or_init(|| Model::load_static_slice(WEIGHTS).map_err(|e| format!("tissue model: {e}")))
        .as_ref()
        .map_err(Clone::clone)
}

/// How likely each pixel is tissue, 0 to 1. `pixels` is an RGB image
/// `width` wide whose pixels are `um` µm.
pub fn likelihood(pixels: &[[u8; 3]], width: usize, um: f64) -> Result<Vec<f32>, String> {
    let height = pixels.len().checked_div(width).unwrap_or(0);
    if height == 0 {
        return Ok(Vec::new());
    }
    let model = model()?;
    let to = |n: usize| ((n as f64 * um / MODEL_UM).round() as usize).max(1);
    let (w, h) = (to(width), to(height));
    let small = resize(pixels, width, height, w, h);
    let (across, down) = (windows(w), windows(h));
    let mut sum = vec![0f32; w * h];
    let mut weight = vec![0f32; w * h];
    for &y0 in &down {
        for &x0 in &across {
            // White around the slide, as the model was trained.
            let mut x = NdTensor::<f32, 4>::full([1, 3, WINDOW, WINDOW], 1.0);
            for y in inside(y0, h) {
                for px in inside(x0, w) {
                    let p = small[at(y0, y) * w + at(x0, px)];
                    for (c, v) in p.iter().enumerate() {
                        x[[0, c, y, px]] = v / 255.0;
                    }
                }
            }
            let out: NdTensor<f32, 4> = model
                .run_one(x.view().into(), None)
                .map_err(|e| format!("tissue model: {e}"))?
                .try_into()
                .map_err(|_| "tissue model: unexpected answer".to_owned())?;
            for y in inside(y0, h) {
                for px in inside(x0, w) {
                    let i = at(y0, y) * w + at(x0, px);
                    let k = near_middle(y) * near_middle(px);
                    sum[i] += k / (1.0 + (-out[[0, 0, y, px]]).exp());
                    weight[i] += k;
                }
            }
        }
    }
    for (s, k) in sum.iter_mut().zip(&weight) {
        *s /= k;
    }
    Ok(enlarge(&sum, w, h, width, height))
}

/// Where windows start along a side of `n` pixels. The first may start
/// before the image, so that the image sits in the middle.
fn windows(n: usize) -> Vec<i64> {
    let count = 1 + n.saturating_sub(WINDOW).div_ceil(STRIDE);
    let first = -(((WINDOW + (count - 1) * STRIDE - n) / 2) as i64);
    (0..count).map(|i| first + (i * STRIDE) as i64).collect()
}

/// The part of the window starting at `start` that lies in an image of `n`.
fn inside(start: i64, n: usize) -> Range<usize> {
    let from = (-start).max(0) as usize;
    let to = (n as i64 - start).clamp(0, WINDOW as i64) as usize;
    from..to
}

/// Window pixel `i` as an image pixel; only for pixels [`inside`] it.
fn at(start: i64, i: usize) -> usize {
    (start + i as i64) as usize
}

/// How much a window counts at pixel `i`: less towards its edge.
fn near_middle(i: usize) -> f32 {
    let d = (i as f32 - (WINDOW / 2) as f32) / (WINDOW / 4) as f32;
    (-0.5 * d * d).exp()
}

/// Which source pixels make each of `to` pixels, and how much of each.
fn shares(from: usize, to: usize) -> Vec<Vec<(usize, f32)>> {
    let step = from as f64 / to as f64;
    (0..to)
        .map(|i| {
            let (a, b) = (i as f64 * step, (i + 1) as f64 * step);
            (a as usize..(b.ceil() as usize).min(from))
                .map(|s| {
                    let part = b.min((s + 1) as f64) - a.max(s as f64);
                    (s, (part / step) as f32)
                })
                .collect()
        })
        .collect()
}

/// The image averaged onto `w` by `h` pixels.
fn resize(pixels: &[[u8; 3]], width: usize, height: usize, w: usize, h: usize) -> Vec<[f32; 3]> {
    let (xs, ys) = (shares(width, w), shares(height, h));
    let mut out = vec![[0f32; 3]; w * h];
    let mut line = vec![[0f32; 3]; w];
    for (row, ys) in out.chunks_exact_mut(w).zip(&ys) {
        for &(sy, ky) in ys {
            let src = &pixels[sy * width..(sy + 1) * width];
            for (o, xs) in line.iter_mut().zip(&xs) {
                *o = [0.0; 3];
                for &(sx, kx) in xs {
                    for c in 0..3 {
                        o[c] += kx * f32::from(src[sx][c]);
                    }
                }
            }
            for (o, l) in row.iter_mut().zip(&line) {
                for c in 0..3 {
                    o[c] += ky * l[c];
                }
            }
        }
    }
    out
}

/// `v` (`w` by `h`) blended onto `width` by `height` pixels.
fn enlarge(v: &[f32], w: usize, h: usize, width: usize, height: usize) -> Vec<f32> {
    let spots = |from: usize, to: usize| -> Vec<(usize, usize, f32)> {
        (0..to)
            .map(|i| {
                let p = (i as f64 + 0.5) * from as f64 / to as f64 - 0.5;
                let p = p.clamp(0.0, (from - 1) as f64);
                let a = p as usize;
                (a, (a + 1).min(from - 1), (p - a as f64) as f32)
            })
            .collect()
    };
    let (xs, ys) = (spots(w, width), spots(h, height));
    let mut out = Vec::with_capacity(width * height);
    for &(y0, y1, ky) in &ys {
        for &(x0, x1, kx) in &xs {
            let row = |y: usize| v[y * w + x0] * (1.0 - kx) + v[y * w + x1] * kx;
            out.push(row(y0) * (1.0 - ky) + row(y1) * ky);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_cover_the_image_from_its_middle() {
        assert_eq!(windows(512), [0]);
        assert_eq!(windows(100), [-206]);
        assert_eq!(windows(513), [-223, 225]);
        for n in [1, 511, 700, 960, 961, 2048] {
            let ws = windows(n);
            assert!(ws[0] <= 0 && ws.last().unwrap() + WINDOW as i64 >= n as i64);
            let seen: usize = ws.iter().map(|&s| inside(s, n).len()).sum();
            assert!(seen >= n, "{n}: {seen}");
        }
    }

    #[test]
    fn averaging_keeps_the_mean_and_enlarging_a_flat_field_changes_nothing() {
        let px: Vec<[u8; 3]> = (0..70).map(|i| [i, 2 * i, 200]).collect();
        let s = resize(&px, 10, 7, 3, 2);
        let mean = |f: &dyn Fn(usize) -> f32, n: usize| (0..n).map(f).sum::<f32>() / n as f32;
        assert!((mean(&|i| s[i][0], 6) - 34.5).abs() < 1e-3);
        assert!((mean(&|i| s[i][2], 6) - 200.0).abs() < 1e-3);
        assert!(
            enlarge(&[0.25; 6], 3, 2, 10, 7)
                .iter()
                .all(|v| (v - 0.25).abs() < 1e-6)
        );
    }

    #[test]
    fn bare_glass_is_not_tissue() {
        let p = likelihood(&vec![[244; 3]; 300 * 200], 300, 16.0).unwrap();
        assert_eq!(p.len(), 300 * 200);
        assert!(p.iter().all(|&p| p < 0.5));
        assert!(likelihood(&[], 0, 16.0).unwrap().is_empty());
    }
}
