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

use std::collections::BTreeMap;

use geo::{Contains, Coord, MultiPolygon, Point};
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
    pub forest: Forest,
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
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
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

// ------------------------------------------------------------- the classifier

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
        if classes.len() < 2 {
            return Err("a pixel classifier needs at least two classes".into());
        }
        if classes.len() > 32 {
            return Err("a pixel classifier takes at most 32 classes".into());
        }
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
        let accuracy = if vx.is_empty() {
            1.0
        } else {
            right as f64 / vx.len() as f64
        };
        let mut trained_on = BTreeMap::new();
        for y in &ys {
            *trained_on
                .entry(classes[usize::from(*y)].name.clone())
                .or_insert(0) += 1;
        }
        Ok(PixelClassifier {
            name: name.trim().to_owned(),
            classes,
            um_per_px,
            forest,
            trained_on,
            accuracy,
            created_at: crate::time::now_rfc3339().unwrap_or_default(),
        })
    }

    /// Each pixel's class index, or [`NONE`] for glass.
    pub fn classify(&self, img: &Rgb) -> Vec<u8> {
        let mut out = vec![NONE; img.width * img.height];
        let glass: Vec<bool> = img
            .pixels
            .as_chunks::<3>()
            .0
            .iter()
            .map(|p| is_glass(p))
            .collect();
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

/// The non-glass pixels of `img` inside `region` (in its pixels).
fn inside(img: &Rgb, region: &MultiPolygon<f64>) -> Vec<(usize, usize)> {
    let Some(b) = geo::BoundingRect::bounding_rect(region) else {
        return Vec::new();
    };
    let x0 = b.min().x.floor().max(0.0) as usize;
    let y0 = b.min().y.floor().max(0.0) as usize;
    let x1 = (b.max().x.ceil().max(0.0) as usize).min(img.width);
    let y1 = (b.max().y.ceil().max(0.0) as usize).min(img.height);
    let mut out = Vec::new();
    for y in y0..y1 {
        for x in x0..x1 {
            let i = (y * img.width + x) * 3;
            if is_glass(&img.pixels[i..i + 3]) {
                continue;
            }
            let c = Point::from(Coord {
                x: x as f64 + 0.5,
                y: y as f64 + 0.5,
            });
            if region.contains(&c) {
                out.push((x, y));
            }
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
