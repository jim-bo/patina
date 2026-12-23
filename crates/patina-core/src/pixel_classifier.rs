//! Pixel classifiers: QuPath's idea of a classifier trained on a person's
//! example annotations (tumour here, stroma there) that labels every pixel
//! of a slide at one resolution, and whose result is an annotation layer.
//!
//! Brightfield (RGB) slides. Each pixel's features are the haematoxylin,
//! eosin and total optical density after colour deconvolution (Ruifrok and
//! Johnston 2001), each smoothed at three scales, with the gradient and a
//! difference of Gaussians at each scale: 27 numbers. A small random
//! forest (Breiman 2001) learns the classes from pixels inside the
//! examples. Glass is left unlabelled. Pure Rust and deterministic, so a
//! classifier trained on one machine gives the same layer on another.
//!
//! A classifier can instead learn from what a pretrained image network
//! ([`Encoder`]) sees in each small square of the slide ([`Head`]): slower,
//! and it needs the network's weights, but it carries over far better to
//! slides it was not taught on.
//!
//! Example areas an agent drafted ([`is_draft`]) are not learnt from until
//! a person approves them ([`approve_drafts`]), and a slide held out for
//! checking ([`held_out`]) is never learnt from; [`Score`] says how well a
//! classifier's map agrees with the areas people drew there.

use std::collections::BTreeMap;

use geo::MultiPolygon;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Smoothing scales, in pixels of the classifier's resolution.
pub const SCALES: [f32; 3] = [1.0, 2.0, 4.0];
/// Three stains times three scales times (smoothed, gradient, DoG).
pub const N_FEATURES: usize = 27;
/// Pixels with no class: glass, and anything outside the image.
pub const NONE: u8 = 255;
/// Most example pixels kept per class.
pub const MAX_PER_CLASS: usize = 4000;
/// Tiles are classified this many pixels square, with a margin so the
/// smoothing sees past their edges.
const TILE: usize = 512;
const MARGIN: usize = 24;

/// Ruifrok and Johnston's H&E stain vectors (optical density per RGB).
const HAEMATOXYLIN: [f32; 3] = [0.650, 0.704, 0.286];
const EOSIN: [f32; 3] = [0.072, 0.990, 0.105];

/// A class the classifier labels, with its display colour.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClassInfo {
    pub name: String,
    #[serde(default)]
    pub color: String,
}

/// An RGB image at the classifier's resolution.
pub struct Rgb<'a> {
    pub width: usize,
    pub height: usize,
    pub pixels: &'a [u8],
}

/// A trained pixel classifier, kept as JSON.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PixelClassifier {
    pub name: String,
    pub classes: Vec<ClassInfo>,
    /// The resolution it reads slides at.
    pub um_per_px: f64,
    #[serde(default)]
    pub forest: Forest,
    /// Set when it learnt from a pretrained network; the forest is empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<Head>,
    /// Example areas nobody had approved were learnt from.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub from_drafts: bool,
    /// Its agreement with people's areas on slides held out for that.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held_out: Option<Score>,
    /// Example pixels per class it learnt from.
    #[serde(default)]
    pub trained_on: BTreeMap<String, usize>,
    /// Share of held-back example pixels it labels right.
    #[serde(default)]
    pub accuracy: f64,
    #[serde(default)]
    pub created_at: String,
}

// ---------------------------------------------------------------- features

/// The stain densities of a tile: haematoxylin, eosin, total.
fn stains(img: &Rgb) -> [Vec<f32>; 3] {
    // Invert the stain matrix [H; E; H x E].
    let r = cross(HAEMATOXYLIN, EOSIN);
    let m = [norm(HAEMATOXYLIN), norm(EOSIN), norm(r)];
    let inv = invert(m);
    let n = img.width * img.height;
    let mut out = [vec![0f32; n], vec![0f32; n], vec![0f32; n]];
    for i in 0..n {
        let p = &img.pixels[i * 3..i * 3 + 3];
        let od = [
            -((f32::from(p[0]) + 1.0) / 256.0).log10(),
            -((f32::from(p[1]) + 1.0) / 256.0).log10(),
            -((f32::from(p[2]) + 1.0) / 256.0).log10(),
        ];
        // od = c * m, so c = od * inv.
        for (s, o) in out.iter_mut().take(2).enumerate() {
            o[i] = od[0] * inv[0][s] + od[1] * inv[1][s] + od[2] * inv[2][s];
        }
        out[2][i] = od[0] + od[1] + od[2];
    }
    out
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn norm(v: [f32; 3]) -> [f32; 3] {
    let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt().max(1e-6);
    [v[0] / l, v[1] / l, v[2] / l]
}

fn invert(m: [[f32; 3]; 3]) -> [[f32; 3]; 3] {
    let det = m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
        - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
        + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0]);
    let d = if det.abs() < 1e-9 { 1e-9 } else { det };
    let mut o = [[0f32; 3]; 3];
    for (i, row) in o.iter_mut().enumerate() {
        for (j, v) in row.iter_mut().enumerate() {
            let (a, b) = ((j + 1) % 3, (j + 2) % 3);
            let (c, e) = ((i + 1) % 3, (i + 2) % 3);
            *v = (m[a][c] * m[b][e] - m[a][e] * m[b][c]) / d;
        }
    }
    o
}

/// Separable Gaussian blur, repeating the edge pixels.
fn blur(v: &[f32], w: usize, h: usize, sigma: f32) -> Vec<f32> {
    let r = (3.0 * sigma).ceil() as isize;
    let k: Vec<f32> = (-r..=r)
        .map(|i| (-((i * i) as f32) / (2.0 * sigma * sigma)).exp())
        .collect();
    let s: f32 = k.iter().sum();
    let k: Vec<f32> = k.iter().map(|x| x / s).collect();
    let clamp = |i: isize, n: usize| i.clamp(0, n as isize - 1) as usize;
    let mut tmp = vec![0f32; v.len()];
    for y in 0..h {
        for x in 0..w {
            let mut acc = 0.0;
            for (j, kv) in k.iter().enumerate() {
                acc += kv * v[y * w + clamp(x as isize + j as isize - r, w)];
            }
            tmp[y * w + x] = acc;
        }
    }
    let mut out = vec![0f32; v.len()];
    for y in 0..h {
        for x in 0..w {
            let mut acc = 0.0;
            for (j, kv) in k.iter().enumerate() {
                acc += kv * tmp[clamp(y as isize + j as isize - r, h) * w + x];
            }
            out[y * w + x] = acc;
        }
    }
    out
}

/// Each stain smoothed at each scale and at twice the largest, for the
/// features of every pixel of a tile.
struct Maps {
    width: usize,
    height: usize,
    /// [stain][scale]; the last scale is 2 x the largest, for its DoG.
    smooth: Vec<Vec<Vec<f32>>>,
}

impl Maps {
    fn of(img: &Rgb) -> Self {
        let (w, h) = (img.width, img.height);
        let smooth = stains(img)
            .iter()
            .map(|s| {
                let mut v: Vec<Vec<f32>> = SCALES.iter().map(|&sg| blur(s, w, h, sg)).collect();
                v.push(blur(s, w, h, SCALES[SCALES.len() - 1] * 2.0));
                v
            })
            .collect();
        Maps {
            width: w,
            height: h,
            smooth,
        }
    }

    fn at(&self, x: usize, y: usize, out: &mut [f32; N_FEATURES]) {
        let (w, h) = (self.width, self.height);
        let i = y * w + x;
        let (xl, xr) = (x.saturating_sub(1), (x + 1).min(w - 1));
        let (yu, yd) = (y.saturating_sub(1), (y + 1).min(h - 1));
        let mut f = 0;
        for st in &self.smooth {
            for s in 0..SCALES.len() {
                let g = &st[s];
                let gx = g[y * w + xr] - g[y * w + xl];
                let gy = g[yd * w + x] - g[yu * w + x];
                out[f] = g[i];
                out[f + 1] = (gx * gx + gy * gy).sqrt();
                out[f + 2] = g[i] - st[s + 1][i];
                f += 3;
            }
        }
    }
}

/// Glass: bright and grey.
fn is_glass(p: &[u8]) -> bool {
    let (mx, mn) = (p[0].max(p[1]).max(p[2]), p[0].min(p[1]).min(p[2]));
    let grey = (u32::from(p[0]) + u32::from(p[1]) + u32::from(p[2])) / 3;
    grey > 215 && mx - mn < 18
}

/// Visit every pixel's features, tile by tile: `f(x, y, features)`.
fn each_pixel(
    img: &Rgb,
    want: &dyn Fn(usize, usize) -> bool,
    f: &mut dyn FnMut(usize, usize, &[f32; N_FEATURES]),
) {
    let mut feats = [0f32; N_FEATURES];
    for ty in (0..img.height).step_by(TILE) {
        for tx in (0..img.width).step_by(TILE) {
            let (x1, y1) = ((tx + TILE).min(img.width), (ty + TILE).min(img.height));
            if !(ty..y1).any(|y| (tx..x1).any(|x| want(x, y))) {
                continue;
            }
            let (px0, py0) = (tx.saturating_sub(MARGIN), ty.saturating_sub(MARGIN));
            let (px1, py1) = ((x1 + MARGIN).min(img.width), (y1 + MARGIN).min(img.height));
            let (pw, ph) = (px1 - px0, py1 - py0);
            let mut pixels = Vec::with_capacity(pw * ph * 3);
            for y in py0..py1 {
                pixels.extend_from_slice(
                    &img.pixels[(y * img.width + px0) * 3..(y * img.width + px1) * 3],
                );
            }
            let maps = Maps::of(&Rgb {
                width: pw,
                height: ph,
                pixels: &pixels,
            });
            for y in ty..y1 {
                for x in tx..x1 {
                    if want(x, y) {
                        maps.at(x - px0, y - py0, &mut feats);
                        f(x, y, &feats);
                    }
                }
            }
        }
    }
}

// ----------------------------------------------------------- random forest

/// A small random forest.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Forest {
    pub n_classes: usize,
    pub trees: Vec<Tree>,
}

/// One tree; node 0 is the root. A leaf has `left == 0`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Tree {
    pub nodes: Vec<Node>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Node {
    #[serde(rename = "f")]
    pub feature: u16,
    #[serde(rename = "t")]
    pub threshold: f32,
    #[serde(rename = "l")]
    pub left: u32,
    #[serde(rename = "r")]
    pub right: u32,
    /// The leaf's class.
    #[serde(rename = "c")]
    pub class: u8,
}

/// The forest's settings.
pub const TREES: usize = 24;
pub const MAX_DEPTH: usize = 12;
const MIN_SPLIT: usize = 4;
const THRESHOLDS: usize = 12;

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        // xorshift64*
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

fn gini(counts: &[usize], n: usize) -> f64 {
    if n == 0 {
        return 0.0;
    }
    1.0 - counts
        .iter()
        .map(|&c| (c as f64 / n as f64).powi(2))
        .sum::<f64>()
}

fn majority(counts: &[usize]) -> u8 {
    counts
        .iter()
        .enumerate()
        .max_by_key(|(i, c)| (**c, std::cmp::Reverse(*i)))
        .map_or(0, |(i, _)| i as u8)
}

impl Forest {
    /// Train on rows of `x` (each [`N_FEATURES`] long) with classes `y`.
    pub fn train(x: &[[f32; N_FEATURES]], y: &[u8], n_classes: usize, seed: u64) -> Self {
        let mut rng = Rng(seed | 1);
        let mtry = (N_FEATURES as f64).sqrt().ceil() as usize;
        let trees = (0..TREES)
            .map(|_| {
                // A bootstrap sample.
                let rows: Vec<usize> = (0..x.len()).map(|_| rng.below(x.len())).collect();
                let mut nodes = Vec::new();
                grow(&mut nodes, x, y, rows, n_classes, 0, mtry, &mut rng);
                Tree { nodes }
            })
            .collect();
        Forest { n_classes, trees }
    }

    pub fn predict(&self, f: &[f32; N_FEATURES]) -> u8 {
        let mut votes = [0u16; 32];
        for t in &self.trees {
            let mut i = 0usize;
            loop {
                let n = &t.nodes[i];
                if n.left == 0 {
                    votes[usize::from(n.class).min(31)] += 1;
                    break;
                }
                i = if f[usize::from(n.feature)] <= n.threshold {
                    n.left as usize
                } else {
                    n.right as usize
                };
            }
        }
        let k = self.n_classes.min(32);
        (0..k)
            .max_by_key(|&c| (votes[c], std::cmp::Reverse(c)))
            .unwrap_or(0) as u8
    }
}

#[allow(clippy::too_many_arguments)]
fn grow(
    nodes: &mut Vec<Node>,
    x: &[[f32; N_FEATURES]],
    y: &[u8],
    rows: Vec<usize>,
    k: usize,
    depth: usize,
    mtry: usize,
    rng: &mut Rng,
) -> u32 {
    let mut counts = vec![0usize; k];
    for &r in &rows {
        counts[usize::from(y[r])] += 1;
    }
    let me = nodes.len() as u32;
    nodes.push(Node {
        feature: 0,
        threshold: 0.0,
        left: 0,
        right: 0,
        class: majority(&counts),
    });
    let pure = counts.iter().filter(|&&c| c > 0).count() <= 1;
    if pure || depth >= MAX_DEPTH || rows.len() < MIN_SPLIT {
        return me;
    }
    let parent = gini(&counts, rows.len());
    let mut best: Option<(f64, usize, f32)> = None;
    for _ in 0..mtry {
        let feat = rng.below(N_FEATURES);
        for _ in 0..THRESHOLDS {
            let t = x[rows[rng.below(rows.len())]][feat];
            let mut lc = vec![0usize; k];
            let mut ln = 0;
            for &r in &rows {
                if x[r][feat] <= t {
                    lc[usize::from(y[r])] += 1;
                    ln += 1;
                }
            }
            let rn = rows.len() - ln;
            if ln == 0 || rn == 0 {
                continue;
            }
            let rc: Vec<usize> = counts.iter().zip(&lc).map(|(a, b)| a - b).collect();
            let g = (ln as f64 * gini(&lc, ln) + rn as f64 * gini(&rc, rn)) / rows.len() as f64;
            if best.is_none_or(|(b, _, _)| g < b) {
                best = Some((g, feat, t));
            }
        }
    }
    let Some((g, feat, t)) = best else {
        return me;
    };
    if g >= parent - 1e-9 {
        return me;
    }
    let (l, r): (Vec<usize>, Vec<usize>) = rows.into_iter().partition(|&r| x[r][feat] <= t);
    let left = grow(nodes, x, y, l, k, depth + 1, mtry, rng);
    let right = grow(nodes, x, y, r, k, depth + 1, mtry, rng);
    let n = &mut nodes[me as usize];
    n.feature = feat as u16;
    n.threshold = t;
    n.left = left;
    n.right = right;
    me
}

// ------------------------------------------------------- pretrained networks

/// What a network sees: `dim` numbers for each square cell of an image,
/// row by row. Cells that were not asked for are zeros.
pub struct Embedding {
    pub cols: usize,
    pub rows: usize,
    pub dim: usize,
    pub data: Vec<f32>,
}

/// A pretrained image network that describes each `cell` x `cell` pixel
/// square of an image in numbers a classifier can learn from.
pub trait Encoder: Send + Sync {
    /// Its model's name, kept with each classifier that uses it.
    fn id(&self) -> &str;
    /// Cell side, pixels.
    fn cell(&self) -> usize;
    /// Describe the cells `want(col, row)` asks for.
    fn embed(
        &self,
        img: &Rgb,
        want: &(dyn Fn(usize, usize) -> bool + Sync),
    ) -> Result<Embedding, String>;
}

/// Classes learnt from an [`Encoder`]'s numbers by multinomial logistic
/// regression.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Head {
    /// The encoder's model name.
    pub encoder: String,
    pub cell: usize,
    pub mean: Vec<f32>,
    pub sd: Vec<f32>,
    /// One row per class: a weight per number, then the bias.
    pub weights: Vec<Vec<f32>>,
}

/// Strength of the pull of the weights towards zero, per example. Chosen
/// on slides from hospitals other than the ones the docs' scores are from.
const RIDGE: f64 = 1000.0;
const HEAD_STEPS: usize = 300;

impl Head {
    /// Learn from rows of `x` with classes `y`; each class weighs the same
    /// however many examples it has.
    fn train(encoder: &dyn Encoder, x: &[Vec<f32>], y: &[u8], k: usize) -> Self {
        let (n, dim) = (x.len().max(1), x.first().map_or(0, Vec::len));
        let mut mean = vec![0f64; dim];
        let mut sd = vec![0f64; dim];
        for r in x {
            for (m, v) in mean.iter_mut().zip(r) {
                *m += f64::from(*v) / n as f64;
            }
        }
        for r in x {
            for ((s, m), v) in sd.iter_mut().zip(&mean).zip(r) {
                *s += (f64::from(*v) - m).powi(2) / n as f64;
            }
        }
        let mean: Vec<f32> = mean.iter().map(|v| *v as f32).collect();
        let sd: Vec<f32> = sd.iter().map(|v| v.sqrt().max(1e-6) as f32).collect();
        let z: Vec<Vec<f32>> = x
            .iter()
            .map(|r| {
                r.iter()
                    .zip(&mean)
                    .zip(&sd)
                    .map(|((v, m), s)| (v - m) / s)
                    .collect()
            })
            .collect();
        let mut count = vec![0usize; k];
        for c in y {
            count[usize::from(*c)] += 1;
        }
        let share: Vec<f32> = count
            .iter()
            .map(|c| 1.0 / (k * (*c).max(1)) as f32)
            .collect();
        let ridge = (RIDGE / n as f64) as f32;
        // The gradient's steepness (half the largest eigenvalue of the
        // examples' covariance, with the bias) sets a step that always
        // converges; momentum after Nesterov.
        let mut v = vec![1f32; dim + 1];
        let mut top = 1f32;
        for _ in 0..30 {
            let mut u = vec![0f32; dim + 1];
            for (r, c) in z.iter().zip(y) {
                let d = (dot(r, &v[..dim]) + v[dim]) * share[usize::from(*c)];
                axpy(&mut u[..dim], d, r);
                u[dim] += d;
            }
            top = dot(&u, &u).sqrt().max(1e-12);
            v = u.iter().map(|x| x / top).collect();
        }
        let step = 1.0 / (0.5 * top * 1.05 + ridge);
        let mut w = vec![vec![0f32; dim + 1]; k];
        let mut ahead = w.clone();
        let mut p = vec![0f32; k];
        for it in 0..HEAD_STEPS {
            let mut g = vec![vec![0f32; dim + 1]; k];
            for (r, c) in z.iter().zip(y) {
                softmax(&ahead, r, &mut p);
                for (j, gj) in g.iter_mut().enumerate() {
                    let d =
                        (p[j] - f32::from(u8::from(usize::from(*c) == j))) * share[usize::from(*c)];
                    axpy(&mut gj[..dim], d, r);
                    gj[dim] += d;
                }
            }
            let m = it as f32 / (it as f32 + 3.0);
            for j in 0..k {
                for i in 0..=dim {
                    let pull = if i < dim { ridge * ahead[j][i] } else { 0.0 };
                    let new = ahead[j][i] - step * (g[j][i] + pull);
                    ahead[j][i] = new + m * (new - w[j][i]);
                    w[j][i] = new;
                }
            }
        }
        Head {
            encoder: encoder.id().to_owned(),
            cell: encoder.cell(),
            mean,
            sd,
            weights: w,
        }
    }

    /// Each class's probability for one cell's numbers.
    fn predict(&self, x: &[f32], p: &mut [f32]) {
        let z: Vec<f32> = x
            .iter()
            .zip(&self.mean)
            .zip(&self.sd)
            .map(|((v, m), s)| (v - m) / s)
            .collect();
        softmax(&self.weights, &z, p);
    }

    /// Label every pixel that is not glass: the cells' probabilities,
    /// blended between cell centres so outlines are not stepped.
    fn classify(&self, img: &Rgb, enc: &dyn Encoder, glass: &[bool]) -> Result<Vec<u8>, String> {
        let k = self.weights.len();
        let (w, h, cell) = (img.width, img.height, self.cell);
        let tissue = tissue_cells(w, h, cell, glass);
        let cols = w.div_ceil(cell);
        let e = enc.embed(img, &|c, r| tissue[r * cols + c] > 0)?;
        if e.dim != self.mean.len() || e.cols != cols {
            return Err(format!(
                "{} gives {} numbers a cell, the classifier learnt from {}",
                enc.id(),
                e.dim,
                self.mean.len()
            ));
        }
        let mut prob = vec![0f32; e.cols * e.rows * k];
        for (i, x) in e.data.chunks_exact(e.dim.max(1)).enumerate() {
            if tissue[i] > 0 {
                self.predict(x, &mut prob[i * k..(i + 1) * k]);
            }
        }
        // Cells of pure glass are zeros, so they do not vote.
        let near = |i: usize, n: usize| {
            let f = (i as f32 + 0.5) / cell as f32 - 0.5;
            let a = f.floor().max(0.0) as usize;
            let b = (a + 1).min(n - 1);
            (a.min(n - 1), b, (f - a as f32).clamp(0.0, 1.0))
        };
        let mut out = vec![NONE; w * h];
        let mut p = vec![0f32; k];
        for y in 0..h {
            let (r0, r1, fy) = near(y, e.rows);
            for x in 0..w {
                if glass[y * w + x] {
                    continue;
                }
                let (c0, c1, fx) = near(x, cols);
                p.fill(0.0);
                for (r, c, a) in [
                    (r0, c0, (1.0 - fy) * (1.0 - fx)),
                    (r0, c1, (1.0 - fy) * fx),
                    (r1, c0, fy * (1.0 - fx)),
                    (r1, c1, fy * fx),
                ] {
                    let i = (r * cols + c) * k;
                    axpy(&mut p, a, &prob[i..i + k]);
                }
                out[y * w + x] = (0..k)
                    .max_by(|&a, &b| p[a].total_cmp(&p[b]).then(b.cmp(&a)))
                    .unwrap_or(0) as u8;
            }
        }
        Ok(out)
    }
}

fn dot(a: &[f32], b: &[f32]) -> f32 {
    // Eight running sums, so the compiler can use wide registers.
    let mut s = [0f32; 8];
    let (ca, cb) = (a.as_chunks::<8>(), b.as_chunks::<8>());
    for (x, y) in ca.0.iter().zip(cb.0) {
        for i in 0..8 {
            s[i] += x[i] * y[i];
        }
    }
    s.iter().sum::<f32>() + ca.1.iter().zip(cb.1).map(|(x, y)| x * y).sum::<f32>()
}

fn axpy(y: &mut [f32], a: f32, x: &[f32]) {
    for (y, x) in y.iter_mut().zip(x) {
        *y += a * x;
    }
}

fn softmax(w: &[Vec<f32>], x: &[f32], p: &mut [f32]) {
    let mut top = f32::MIN;
    for (p, w) in p.iter_mut().zip(w) {
        *p = dot(&w[..x.len()], x) + w[x.len()];
        top = top.max(*p);
    }
    let mut s = 0.0;
    for p in p.iter_mut() {
        *p = (*p - top).exp();
        s += *p;
    }
    for p in p.iter_mut() {
        *p /= s;
    }
}

/// How many pixels of each cell are not glass.
fn tissue_cells(w: usize, h: usize, cell: usize, glass: &[bool]) -> Vec<u32> {
    let cols = w.div_ceil(cell);
    let mut out = vec![0u32; cols * h.div_ceil(cell)];
    for y in 0..h {
        for x in 0..w {
            out[y / cell * cols + x / cell] += u32::from(!glass[y * w + x]);
        }
    }
    out
}

// ---------------------------------------------------- drafts and held-out slides

/// The feature property of an example an agent drafted and no person has
/// approved: `{"by": who}`.
pub const DRAFT: &str = "draft";

pub fn is_draft(f: &Value) -> bool {
    !f["properties"][DRAFT].is_null()
}

/// Mark every draft in a feature list as approved by `who` (who drafted it
/// stays with it as `approved.drafted_by`). Returns how many there were.
pub fn approve_drafts(features: &mut [Value], who: &str, at: &str) -> usize {
    let mut n = 0;
    for f in features {
        if let Some(p) = f["properties"].as_object_mut()
            && let Some(d) = p.remove(DRAFT)
        {
            p.insert(
                "approved".into(),
                json!({ "by": who, "at": at, "drafted_by": d["by"] }),
            );
            n += 1;
        }
    }
    n
}

/// The slide pair that keeps a slide out of training: `Classifier use` =
/// `held out`, under any source.
pub const KEY_USE: &str = "Classifier use";
pub const HELD_OUT: &str = "held out";

pub fn held_out(slide: &crate::Slide) -> bool {
    slide
        .metadata
        .iter()
        .any(|kv| kv.key.eq_ignore_ascii_case(KEY_USE) && kv.value.eq_ignore_ascii_case(HELD_OUT))
}

/// How a classifier did on one class: `dice` weighs what it missed and
/// what it wrongly added together, 1 being perfect agreement.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ClassScore {
    pub dice: f64,
    /// Of the area it called this class, the share people did too.
    pub precision: f64,
    /// Of the area people called this class, the share it found.
    pub recall: f64,
}

/// A classifier's map against the areas people drew, over held-out slides.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Score {
    pub slides: usize,
    pub classes: BTreeMap<String, ClassScore>,
    /// Share of the labelled pixels it labels as people did.
    pub accuracy: f64,
    /// Pixels by people's class (row) and its class (column), in the
    /// classifier's class order.
    pub pixels: Vec<Vec<u64>>,
}

impl Score {
    /// From one [`PixelClassifier::tally`] per slide.
    pub fn of(classes: &[ClassInfo], tallies: &[Vec<Vec<u64>>]) -> Self {
        let k = classes.len();
        let mut m = vec![vec![0u64; k]; k];
        for t in tallies {
            for (a, b) in m.iter_mut().flatten().zip(t.iter().flatten()) {
                *a += b;
            }
        }
        let share = |a: u64, b: u64| if b == 0 { 0.0 } else { a as f64 / b as f64 };
        let out = classes
            .iter()
            .enumerate()
            .filter_map(|(i, c)| {
                let truth: u64 = m[i].iter().sum();
                let called: u64 = m.iter().map(|r| r[i]).sum();
                // A class nobody drew on these slides has no score.
                (truth > 0).then(|| {
                    let s = ClassScore {
                        dice: share(2 * m[i][i], truth + called),
                        precision: share(m[i][i], called),
                        recall: share(m[i][i], truth),
                    };
                    (c.name.clone(), s)
                })
            })
            .collect();
        let right = (0..k).map(|i| m[i][i]).sum();
        Score {
            slides: tallies.len(),
            classes: out,
            accuracy: share(right, m.iter().flatten().sum()),
            pixels: m,
        }
    }
}

// ------------------------------------------------------------- the classifier

/// Most example cells kept per class and image, for a pretrained network.
pub const MAX_CELLS: usize = 400;

fn check_classes(classes: &[ClassInfo]) -> Result<(), String> {
    match classes.len() {
        0 | 1 => Err("a pixel classifier needs at least two classes".into()),
        2..=32 => Ok(()),
        _ => Err("a pixel classifier takes at most 32 classes".into()),
    }
}

fn share_right(right: usize, of: usize) -> f64 {
    if of == 0 {
        1.0
    } else {
        right as f64 / of as f64
    }
}

fn glass_of(img: &Rgb) -> Vec<bool> {
    img.pixels
        .as_chunks::<3>()
        .0
        .iter()
        .map(|p| is_glass(p))
        .collect()
}

/// A person's examples on one image: the image and, per class index,
/// the regions they drew in its pixels.
pub struct Examples<'a> {
    pub image: Rgb<'a>,
    pub regions: Vec<(usize, MultiPolygon<f64>)>,
}

impl PixelClassifier {
    /// Learn `classes` from the pixels inside the examples. At most
    /// [`MAX_PER_CLASS`] pixels per class are kept, spread evenly; one in
    /// five is held back to measure the accuracy. Every class needs
    /// examples.
    pub fn train(
        name: &str,
        classes: Vec<ClassInfo>,
        um_per_px: f64,
        examples: &[Examples],
    ) -> Result<Self, String> {
        check_classes(&classes)?;
        // Count each class's example pixels first, to thin them evenly.
        let mut total = vec![0usize; classes.len()];
        for ex in examples {
            for (c, region) in &ex.regions {
                total[*c] += inside(&ex.image, region).len();
            }
        }
        if let Some(c) = total.iter().position(|&n| n == 0) {
            return Err(format!(
                "draw some {} first: the classifier learns each class from annotations of it",
                classes[c].name
            ));
        }
        let mut xs = Vec::new();
        let mut ys = Vec::new();
        for ex in examples {
            let mut want: BTreeMap<(usize, usize), u8> = BTreeMap::new();
            let mut seen = vec![0usize; classes.len()];
            for (c, region) in &ex.regions {
                let step = total[*c].div_ceil(MAX_PER_CLASS).max(1);
                for p in inside(&ex.image, region) {
                    if seen[*c].is_multiple_of(step) {
                        want.insert(p, *c as u8);
                    }
                    seen[*c] += 1;
                }
            }
            each_pixel(
                &ex.image,
                &|x, y| want.contains_key(&(x, y)),
                &mut |x, y, f| {
                    xs.push(*f);
                    ys.push(want[&(x, y)]);
                },
            );
        }
        // Hold back one in five to measure.
        let (mut tx, mut ty, mut vx, mut vy) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        for (i, (x, y)) in xs.iter().zip(&ys).enumerate() {
            if i % 5 == 4 {
                vx.push(*x);
                vy.push(*y);
            } else {
                tx.push(*x);
                ty.push(*y);
            }
        }
        let forest = Forest::train(&tx, &ty, classes.len(), 0x05ee_d0f9_a71a);
        let right = vx
            .iter()
            .zip(&vy)
            .filter(|(x, y)| forest.predict(x) == **y)
            .count();
        let accuracy = share_right(right, vx.len());
        Ok(Self::new(
            name, classes, um_per_px, forest, None, &ys, accuracy,
        ))
    }

    /// Learn `classes` from what `encoder` sees in the examples' cells. At
    /// most [`MAX_CELLS`] cells per class and image are kept, spread
    /// evenly; one in five is held back to measure the accuracy.
    pub fn train_with(
        name: &str,
        classes: Vec<ClassInfo>,
        um_per_px: f64,
        examples: &[Examples],
        encoder: &dyn Encoder,
    ) -> Result<Self, String> {
        check_classes(&classes)?;
        let (k, cell) = (classes.len(), encoder.cell());
        let (mut xs, mut ys): (Vec<Vec<f32>>, Vec<u8>) = Default::default();
        for ex in examples {
            let (cols, rows) = (
                ex.image.width.div_ceil(cell),
                ex.image.height.div_ceil(cell),
            );
            let mut votes = vec![0u32; cols * rows * k];
            for (c, region) in &ex.regions {
                for (x, y) in inside(&ex.image, region) {
                    votes[(y / cell * cols + x / cell) * k + c] += 1;
                }
            }
            // A cell is an example when half of it is of one class.
            let half = (cell * cell).div_ceil(2) as u32;
            let mut of: Vec<Vec<usize>> = vec![Vec::new(); k];
            for (i, v) in votes.chunks_exact(k).enumerate() {
                if let Some(c) = v.iter().position(|n| *n >= half) {
                    of[c].push(i);
                }
            }
            let mut want: BTreeMap<usize, u8> = BTreeMap::new();
            for (c, cells) in of.iter().enumerate() {
                let n = cells.len().min(MAX_CELLS);
                want.extend((0..n).map(|j| (cells[j * cells.len() / n], c as u8)));
            }
            if want.is_empty() {
                continue;
            }
            let e = encoder.embed(&ex.image, &|c, r| want.contains_key(&(r * cols + c)))?;
            for (i, c) in want {
                xs.push(e.data[i * e.dim..(i + 1) * e.dim].to_vec());
                ys.push(c);
            }
        }
        for (i, c) in classes.iter().enumerate() {
            if !ys.contains(&(i as u8)) {
                return Err(format!(
                    "draw some {} first: the classifier learns each class from annotations of it, at least {:.0} µm across",
                    c.name,
                    cell as f64 * um_per_px
                ));
            }
        }
        let held = |i: usize| i % 5 == 4;
        let pick = |back: bool| -> (Vec<Vec<f32>>, Vec<u8>) {
            (0..xs.len())
                .filter(|i| held(*i) == back)
                .map(|i| (xs[i].clone(), ys[i]))
                .unzip()
        };
        let ((tx, ty), (vx, vy)) = (pick(false), pick(true));
        let head = Head::train(encoder, &tx, &ty, k);
        let mut p = vec![0f32; k];
        let right = vx
            .iter()
            .zip(&vy)
            .filter(|(x, y)| {
                head.predict(x, &mut p);
                p.iter().all(|q| *q <= p[usize::from(**y)])
            })
            .count();
        let accuracy = share_right(right, vx.len());
        Ok(Self::new(
            name,
            classes,
            um_per_px,
            Forest::default(),
            Some(head),
            &ys,
            accuracy,
        ))
    }

    fn new(
        name: &str,
        classes: Vec<ClassInfo>,
        um_per_px: f64,
        forest: Forest,
        head: Option<Head>,
        ys: &[u8],
        accuracy: f64,
    ) -> Self {
        let mut trained_on = BTreeMap::new();
        for y in ys {
            *trained_on
                .entry(classes[usize::from(*y)].name.clone())
                .or_insert(0) += 1;
        }
        PixelClassifier {
            name: name.trim().to_owned(),
            classes,
            um_per_px,
            forest,
            head,
            from_drafts: false,
            held_out: None,
            trained_on,
            accuracy,
            created_at: crate::time::now_rfc3339().unwrap_or_default(),
        }
    }

    /// The name of the pretrained network it needs, if any.
    pub fn encoder(&self) -> Option<&str> {
        self.head.as_ref().map(|h| h.encoder.as_str())
    }

    /// Each pixel's class index, or [`NONE`] for glass, with the network
    /// it learnt from ([`PixelClassifier::encoder`]) if it did from one.
    pub fn classify_with(&self, img: &Rgb, enc: Option<&dyn Encoder>) -> Result<Vec<u8>, String> {
        let Some(head) = &self.head else {
            return Ok(self.classify(img));
        };
        let enc = enc
            .filter(|e| e.id() == head.encoder)
            .ok_or_else(|| format!("{} needs the model {}", self.name, head.encoder))?;
        head.classify(img, enc, &glass_of(img))
    }

    /// Pixels by people's class (row) and this classifier's (column), where
    /// `map` has a class and `reference` areas say what is there. Where
    /// areas of two classes overlap, the later one counts.
    pub fn tally(
        &self,
        map: &[u8],
        img: &Rgb,
        reference: &[(usize, MultiPolygon<f64>)],
    ) -> Vec<Vec<u64>> {
        let k = self.classes.len();
        let mut truth = vec![NONE; map.len()];
        for (c, region) in reference {
            for (x, y) in inside(img, region) {
                truth[y * img.width + x] = *c as u8;
            }
        }
        let mut out = vec![vec![0u64; k]; k];
        for (t, m) in truth.iter().zip(map) {
            if usize::from(*t) < k && usize::from(*m) < k {
                out[usize::from(*t)][usize::from(*m)] += 1;
            }
        }
        out
    }

    /// Each pixel's class index, or [`NONE`] for glass, for a classifier
    /// that learnt from colour and texture.
    pub fn classify(&self, img: &Rgb) -> Vec<u8> {
        let mut out = vec![NONE; img.width * img.height];
        let glass = glass_of(img);
        each_pixel(img, &|x, y| !glass[y * img.width + x], &mut |x, y, f| {
            out[y * img.width + x] = self.forest.predict(f);
        });
        out
    }

    /// Each class's area in mm², from a map at this classifier's
    /// resolution.
    pub fn areas(&self, map: &[u8]) -> BTreeMap<String, f64> {
        let px_mm2 = (self.um_per_px / 1000.0).powi(2);
        let mut n = vec![0usize; self.classes.len()];
        for &c in map {
            if usize::from(c) < n.len() {
                n[usize::from(c)] += 1;
            }
        }
        self.classes
            .iter()
            .zip(n)
            .map(|(c, k)| (c.name.clone(), k as f64 * px_mm2))
            .collect()
    }

    /// The map as annotations, one per class, in level-0 pixels (`scale`
    /// level-0 pixels to a map pixel). Parts smaller than `min_area_um2`
    /// are dropped. Each carries `pixelClassifier` with this classifier's
    /// name, so running it again replaces them.
    pub fn features(
        &self,
        map: &[u8],
        width: usize,
        height: usize,
        scale: f64,
        min_area_um2: f64,
    ) -> Vec<Value> {
        let min_px = min_area_um2 / (self.um_per_px * self.um_per_px);
        let mut out = Vec::new();
        for (ci, class) in self.classes.iter().enumerate() {
            let mask: Vec<bool> = map.iter().map(|&c| usize::from(c) == ci).collect();
            if !mask.iter().any(|&m| m) {
                continue;
            }
            let polys = crate::wand::mask_to_polygons(&mask, width, height);
            let kept: Vec<geo::Polygon<f64>> = polys
                .0
                .into_iter()
                .filter(|p| geo::Area::unsigned_area(p) >= min_px)
                .map(|p| {
                    use geo::Simplify;
                    p.simplify(0.75)
                })
                .collect();
            if kept.is_empty() {
                continue;
            }
            let coords: Vec<Value> = kept
                .iter()
                .map(|p| {
                    let ring = |r: &geo::LineString<f64>| -> Value {
                        json!(
                            r.0.iter()
                                .map(|c| [c.x * scale, c.y * scale])
                                .collect::<Vec<_>>()
                        )
                    };
                    let mut rings = vec![ring(p.exterior())];
                    rings.extend(p.interiors().iter().map(ring));
                    json!(rings)
                })
                .collect();
            out.push(json!({
                "type": "Feature",
                "id": format!("px-{}-{}", slug(&self.name), slug(&class.name)),
                "geometry": { "type": "MultiPolygon", "coordinates": coords },
                "properties": {
                    "objectType": "annotation",
                    "name": class.name,
                    "classification": { "name": class.name, "color": rgb_of(&class.color) },
                    "pixelClassifier": self.name,
                },
            }));
        }
        out
    }
}

/// `#rrggbb` as `[r, g, b]`, as QuPath writes class colours.
fn rgb_of(hex: &str) -> Value {
    let h = hex.trim_start_matches('#');
    let c = |i: usize| {
        h.get(i..i + 2)
            .and_then(|x| u8::from_str_radix(x, 16).ok())
            .unwrap_or(200)
    };
    json!([c(0), c(2), c(4)])
}

fn slug(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect()
}

/// True for an annotation a pixel classifier made (`name`, or any).
pub fn is_classifier_feature(f: &Value, name: Option<&str>) -> bool {
    match f["properties"]["pixelClassifier"].as_str() {
        Some(n) => name.is_none_or(|w| w == n),
        None => false,
    }
}

/// The non-glass pixels of `img` whose centres are inside `region` (in its
/// pixels), row by row. Each part is filled on its own, so parts that
/// overlap count once.
fn inside(img: &Rgb, region: &MultiPolygon<f64>) -> Vec<(usize, usize)> {
    let Some(b) = geo::BoundingRect::bounding_rect(region) else {
        return Vec::new();
    };
    let y0 = b.min().y.floor().max(0.0) as usize;
    let y1 = (b.max().y.ceil().max(0.0) as usize).min(img.height);
    // Where each part's outline crosses each row's centre line.
    let rows = y1.saturating_sub(y0);
    let mut spans: Vec<Vec<(f64, f64)>> = vec![Vec::new(); rows];
    for part in region {
        let mut cross: Vec<Vec<f64>> = vec![Vec::new(); rows];
        for ring in std::iter::once(part.exterior()).chain(part.interiors()) {
            for l in ring.lines() {
                let (a, b) = if l.start.y <= l.end.y {
                    (l.start, l.end)
                } else {
                    (l.end, l.start)
                };
                // Rows whose centre is in [a.y, b.y).
                let first = ((a.y - 0.5).ceil().max(y0 as f64)) as usize;
                let last = ((b.y - 0.5).ceil().clamp(y0 as f64, y1 as f64)) as usize;
                for y in first..last {
                    let t = (y as f64 + 0.5 - a.y) / (b.y - a.y);
                    cross[y - y0].push(a.x + t * (b.x - a.x));
                }
            }
        }
        for (row, mut c) in cross.into_iter().enumerate() {
            c.sort_by(f64::total_cmp);
            spans[row].extend(c.as_chunks::<2>().0.iter().map(|p| (p[0], p[1])));
        }
    }
    let mut out = Vec::new();
    for (row, mut spans) in spans.into_iter().enumerate() {
        let y = y0 + row;
        spans.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut next = 0usize;
        for (a, b) in spans {
            let from = ((a - 0.5).ceil().max(0.0) as usize).max(next);
            let to = ((b - 0.5).ceil().max(0.0) as usize).min(img.width);
            for x in from..to {
                let i = (y * img.width + x) * 3;
                if !is_glass(&img.pixels[i..i + 3]) {
                    out.push((x, y));
                }
            }
            next = next.max(to);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use geo::{Rect, coord};

    /// Left half "tumour" (dense purple nuclei), right half "stroma"
    /// (pale pink with sparse fibres), a strip of glass at the top.
    fn tissue(w: usize, h: usize) -> Vec<u8> {
        let mut px = Vec::with_capacity(w * h * 3);
        for y in 0..h {
            for x in 0..w {
                let p = if y < 16 {
                    [245, 245, 247]
                } else if x < w / 2 {
                    if (x / 3 + y / 3) % 2 == 0 {
                        [80, 50, 140]
                    } else {
                        [160, 110, 180]
                    }
                } else if (x + 2 * y) % 11 == 0 {
                    [200, 90, 150]
                } else {
                    [235, 170, 200]
                };
                px.extend_from_slice(&p);
            }
        }
        px
    }

    fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> MultiPolygon<f64> {
        MultiPolygon(vec![
            Rect::new(coord! { x: x0, y: y0 }, coord! { x: x1, y: y1 }).to_polygon(),
        ])
    }

    fn two_classes() -> Vec<ClassInfo> {
        [("Tumor", "#c83232"), ("Stroma", "#96c896")]
            .map(|(name, color)| ClassInfo {
                name: name.into(),
                color: color.into(),
            })
            .to_vec()
    }

    /// Stands in for a pretrained network: each cell's mean colour.
    struct Mean;

    impl Encoder for Mean {
        fn id(&self) -> &str {
            "mean"
        }

        fn cell(&self) -> usize {
            10
        }

        fn embed(
            &self,
            img: &Rgb,
            want: &(dyn Fn(usize, usize) -> bool + Sync),
        ) -> Result<Embedding, String> {
            let (cols, rows) = (img.width.div_ceil(10), img.height.div_ceil(10));
            let mut data = vec![0f32; cols * rows * 3];
            for r in 0..rows {
                for c in 0..cols {
                    if !want(c, r) {
                        continue;
                    }
                    let mut n = 0f32;
                    let o = &mut data[(r * cols + c) * 3..][..3];
                    for y in r * 10..((r + 1) * 10).min(img.height) {
                        for x in c * 10..((c + 1) * 10).min(img.width) {
                            n += 1.0;
                            for (o, v) in o.iter_mut().zip(&img.pixels[(y * img.width + x) * 3..]) {
                                *o += f32::from(*v);
                            }
                        }
                    }
                    o.iter_mut().for_each(|o| *o /= n);
                }
            }
            Ok(Embedding {
                cols,
                rows,
                dim: 3,
                data,
            })
        }
    }

    #[test]
    fn learns_from_a_pretrained_network_and_scores_against_people() {
        let (w, h) = (200, 140);
        let px = tissue(w, h);
        let img = || Rgb {
            width: w,
            height: h,
            pixels: &px,
        };
        let ex = Examples {
            image: img(),
            regions: vec![
                (0, rect(10.0, 40.0, 60.0, 90.0)),
                (1, rect(130.0, 60.0, 190.0, 120.0)),
            ],
        };
        let c = PixelClassifier::train_with("tissue", two_classes(), 2.0, &[ex], &Mean).unwrap();
        assert_eq!(c.encoder(), Some("mean"));
        assert_eq!(c.trained_on["Tumor"], 25);
        assert!(c.accuracy > 0.99);
        // It needs the network it learnt from.
        assert!(c.classify_with(&img(), None).unwrap_err().contains("mean"));
        let map = c.classify_with(&img(), Some(&Mean)).unwrap();
        assert!(map[..16 * w].iter().all(|&m| m == NONE));
        // What people drew: tumour on the left but for a strip they called
        // stroma, which the classifier gets wrong.
        let truth = [
            (0, rect(0.0, 0.0, 100.0, 140.0)),
            (1, rect(100.0, 0.0, 200.0, 140.0)),
            (1, rect(0.0, 40.0, 20.0, 60.0)),
        ];
        let s = Score::of(&c.classes, &[c.tally(&map, &img(), &truth)]);
        assert_eq!(s.slides, 1);
        // Glass is not scored; the strip is 400 of 24,800 pixels.
        assert_eq!(s.pixels.iter().flatten().sum::<u64>(), 200 * 124);
        // Cells half on the glass may go either way.
        assert_eq!(s.pixels[1][0], 400);
        assert!(s.pixels[0][1] < 600, "{s:?}");
        let right = (s.pixels[0][0] + s.pixels[1][1]) as f64;
        assert!((s.accuracy - right / 24800.0).abs() < 1e-9);
        let t = &s.classes["Tumor"];
        assert!((t.recall - s.pixels[0][0] as f64 / 12000.0).abs() < 1e-9);
        assert!(t.precision > t.recall && t.dice > t.recall && t.dice < t.precision);
        // Kept as JSON and read back the same.
        let j = serde_json::to_string(&c).unwrap();
        assert_eq!(serde_json::from_str::<PixelClassifier>(&j).unwrap(), c);
    }

    #[test]
    fn drafts_wait_for_a_person_and_held_out_slides_are_marked() {
        let mut f = vec![
            json!({"properties": {"draft": {"by": "agent"}}}),
            json!({"properties": {}}),
        ];
        assert!(is_draft(&f[0]) && !is_draft(&f[1]));
        assert_eq!(approve_drafts(&mut f, "ann", "now"), 1);
        assert!(!is_draft(&f[0]));
        assert_eq!(f[0]["properties"]["approved"]["by"], "ann");
        assert_eq!(f[0]["properties"]["approved"]["drafted_by"], "agent");
        assert!(f[1]["properties"]["approved"].is_null());
    }

    #[test]
    fn learns_two_tissues_from_small_examples_and_labels_the_rest() {
        let (w, h) = (200, 140);
        let px = tissue(w, h);
        let img = Rgb {
            width: w,
            height: h,
            pixels: &px,
        };
        let classes = vec![
            ClassInfo {
                name: "Tumor".into(),
                color: "#c83232".into(),
            },
            ClassInfo {
                name: "Stroma".into(),
                color: "#96c896".into(),
            },
        ];
        let ex = Examples {
            image: Rgb {
                width: w,
                height: h,
                pixels: &px,
            },
            regions: vec![
                (0, rect(20.0, 40.0, 50.0, 70.0)),
                (1, rect(150.0, 90.0, 180.0, 120.0)),
            ],
        };
        let c = PixelClassifier::train("tissue", classes.clone(), 4.0, &[ex]).unwrap();
        assert!(c.accuracy > 0.95, "{}", c.accuracy);
        let map = c.classify(&img);
        // Glass is unlabelled; most of each half is its class.
        assert!(map[..16 * w].iter().all(|&m| m == NONE));
        let share = |x0: usize, x1: usize, class: u8| {
            let mut n = 0;
            let mut k = 0;
            for y in 20..h {
                for x in x0..x1 {
                    k += 1;
                    n += usize::from(map[y * w + x] == class);
                }
            }
            n as f64 / k as f64
        };
        assert!(share(10, 90, 0) > 0.9, "{}", share(10, 90, 0));
        assert!(share(110, 190, 1) > 0.9, "{}", share(110, 190, 1));
        let areas = c.areas(&map);
        // 4 µm pixels: about 100 x 124 px of each, 0.2 mm².
        assert!((areas["Tumor"] - 0.2).abs() < 0.04, "{areas:?}");
        let f = c.features(&map, w, h, 2.0, 400.0);
        assert_eq!(f.len(), 2);
        assert_eq!(f[0]["properties"]["classification"]["name"], "Tumor");
        assert!(is_classifier_feature(&f[0], Some("tissue")));
        // The viewer reads them back as annotations.
        let (anns, cls) =
            crate::geojson::parse(&json!({"type": "FeatureCollection", "features": f})).unwrap();
        assert_eq!(anns.len(), 2);
        assert_eq!(cls[0].color, [0xc8, 0x32, 0x32]);
        // Deterministic, and it round-trips as JSON.
        let again = PixelClassifier::train(
            "tissue",
            classes.clone(),
            4.0,
            &[Examples {
                image: Rgb {
                    width: w,
                    height: h,
                    pixels: &px,
                },
                regions: vec![
                    (0, rect(20.0, 40.0, 50.0, 70.0)),
                    (1, rect(150.0, 90.0, 180.0, 120.0)),
                ],
            }],
        )
        .unwrap();
        assert_eq!(again.forest, c.forest);
        let back: PixelClassifier =
            serde_json::from_str(&serde_json::to_string(&c).unwrap()).unwrap();
        assert_eq!(back.classify(&img), map);
        // A class with no examples is refused.
        let e = PixelClassifier::train(
            "t",
            classes,
            4.0,
            &[Examples {
                image: Rgb {
                    width: w,
                    height: h,
                    pixels: &px,
                },
                regions: vec![(0, rect(20.0, 40.0, 50.0, 70.0))],
            }],
        )
        .unwrap_err();
        assert!(e.contains("Stroma"), "{e}");
    }
}
