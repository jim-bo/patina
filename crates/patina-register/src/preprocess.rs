//! Turning a slide into the single-channel image that registration aligns.
//!
//! Follows VALIS's defaults (`registration.py` and `preprocessing.py` in
//! VALIS 1.2.0):
//!
//! * **Brightfield** (`preprocessing.OD`): mean optical density over R, G
//!   and B, clipped at its 95th percentile and rescaled to 0..1. Stained
//!   tissue is bright, glass is dark.
//! * **Fluorescence** (`preprocessing.ChannelGetter` with `channel="dapi"`
//!   and `adaptive_eq=True`): the nuclear channel, rescaled and passed
//!   through contrast-limited adaptive histogram equalisation (CLAHE).
//! * **Normalisation** (`norm_method="img_stats"`, after Khan et al. 2014):
//!   every image's 1st, 5th, 95th and 99th percentiles and mean are mapped
//!   onto those of all the images pooled, so H&E and DAPI look alike.
//!   VALIS interpolates the mapping with an Akima spline; this uses a
//!   monotone piecewise-linear map through the same knots.

use patina_types::image::{Bands, read_region};
use patina_types::{Channels, PatinaError, TileSource};

use crate::gray::Gray;

/// Which kind of image a slide is, for processing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Modality {
    Brightfield,
    /// Fluorescence, with the channel used for registration.
    Fluorescence {
        channel: u32,
    },
}

/// A slide read and processed for registration.
#[derive(Debug, Clone)]
pub struct Prepared {
    /// Processed image, values 0..1, tissue bright.
    pub image: Gray,
    /// Tissue (foreground) mask, same size as `image`.
    pub mask: Vec<bool>,
    /// Level-0 pixels per processed pixel.
    pub downsample: f64,
    pub modality: Modality,
}

/// The channel VALIS would pick: the nuclear stain (DAPI, Hoechst...) by
/// name, preferring the earliest cycle, else channel 0. The same rule as
/// cell detection ([`patina_types::markers::nuclear_channel`]).
pub fn nuclear_channel(channels: &Channels) -> u32 {
    match channels {
        Channels::Multi { channels, .. } => {
            let names: Vec<String> = channels.iter().map(|c| c.name.clone()).collect();
            patina_types::markers::nuclear_channel(&names) as u32
        }
        _ => 0,
    }
}

/// Guess the modality from the slide's channels.
pub fn modality(source: &dyn TileSource) -> Modality {
    let ch = &source.info().channels;
    if ch.is_rgb() {
        Modality::Brightfield
    } else {
        Modality::Fluorescence {
            channel: nuclear_channel(ch),
        }
    }
}

/// Read the whole slide at `downsample` (level-0 pixels per output pixel)
/// and process it.
pub fn prepare(
    source: &dyn TileSource,
    downsample: f64,
    modality: Modality,
) -> Result<Prepared, PatinaError> {
    let info = source.info();
    let w = ((info.width() as f64 / downsample).round() as usize).max(1);
    let h = ((info.height() as f64 / downsample).round() as usize).max(1);
    let image = match modality {
        Modality::Brightfield => {
            let rgb = read_region(source, 0.0, 0.0, w, h, downsample, Bands::All, 255.0)?;
            brightfield_slide(&rgb.data, rgb.channels, w, h)
        }
        Modality::Fluorescence { channel } => {
            let ch = [channel];
            let img = read_region(source, 0.0, 0.0, w, h, downsample, Bands::Some(&ch), 0.0)?;
            fluorescence_image(Gray {
                width: w,
                height: h,
                data: img.data,
            })
        }
    };
    let mask = tissue_mask(&image);
    Ok(Prepared {
        image,
        mask,
        downsample,
        modality,
    })
}

/// Every channel at or below this (of 255) is fill, not tissue.
const NO_DATA: f32 = 6.0;

/// VALIS's `OD.process_image`: mean optical density, clipped at the 95th
/// percentile, rescaled to 0..1. Pure black is what scanners and warped
/// exports fill missing area with, not stain: it counts as glass.
pub fn od_image(rgb: &[f32], channels: usize, w: usize, h: usize) -> Gray {
    let eps = f32::EPSILON;
    let mut g = Gray::from_fn(w, h, |x, y| {
        let i = (y * w + x) * channels;
        let n = channels.clamp(1, 3);
        if rgb[i..i + n].iter().all(|v| *v <= NO_DATA) {
            return 0.0;
        }
        let s: f32 = (0..n)
            .map(|c| -((rgb[i + c] / 255.0).clamp(0.0, 1.0) + eps).log10())
            .sum();
        s / n as f32
    });
    let hi = g.percentile(95.0, None);
    g.rescale(0.0, hi);
    g
}

/// Whole-slide brightfield OD image: like [`od_image`], but first masks out
/// dark achromatic slide artefacts (scanner borders touching the image edge,
/// black scan stripes, and dark neutral fiducials or ink) so they cannot
/// saturate the 95th-percentile rescale or swallow pale tissue in Otsu's
/// threshold, and subtracts the slide's glass white-point baseline.
pub fn brightfield_slide(rgb: &[f32], channels: usize, w: usize, h: usize) -> Gray {
    let n_px = w * h;
    let n = channels.clamp(1, 3);
    if n_px == 0 {
        return Gray::new(w, h, 0.0);
    }

    let mut nodata = vec![false; n_px];
    let mut bdr_cand = vec![false; n_px];
    let mut dark_neut = vec![false; n_px];
    let check_chroma = n >= 3;

    for idx in 0..n_px {
        let base = idx * channels;
        let slice = &rgb[base..base + n];
        if slice.iter().all(|v| *v <= NO_DATA) {
            nodata[idx] = true;
            bdr_cand[idx] = true;
            continue;
        }
        if check_chroma {
            let (r, g, b) = (slice[0], slice[1], slice[2]);
            let mean = (r + g + b) / 3.0;
            let chroma = r.max(g).max(b) - r.min(g).min(b);
            if (mean < 185.0 && chroma < 22.0) || (mean < 212.0 && chroma < 12.0) {
                bdr_cand[idx] = true;
            }
            let dark_neutral = mean < 85.0 && chroma < 25.0;
            // Vivid royal-blue or pure-green felt-tip pen marks on glass.
            let blue_pen = b - r > 60.0 && b - g > 40.0 && r < 90.0;
            let green_pen = g - r > 30.0 && g - b > 30.0;
            if dark_neutral || blue_pen || green_pen {
                dark_neut[idx] = true;
            }
        }
    }

    // Flood-fill 8-connected neutral dark/grey components touching the 2-pixel
    // slide frame. Only mask a component if it is under 25% of the slide so a
    // genuinely greyscale tissue mass reaching the edge is never discarded.
    let mut bdr_mask = vec![false; n_px];
    if check_chroma && w >= 4 && h >= 4 {
        let mut visited = vec![false; n_px];
        let mut stack = Vec::new();
        let mut comp = Vec::new();
        let max_comp = n_px / 4;
        for y in 0..h {
            for x in 0..w {
                if x >= 2 && x + 2 < w && y >= 2 && y + 2 < h {
                    continue;
                }
                let start = y * w + x;
                if !bdr_cand[start] || visited[start] {
                    continue;
                }
                visited[start] = true;
                stack.clear();
                comp.clear();
                stack.push((x, y));
                while let Some((cx, cy)) = stack.pop() {
                    let ci = cy * w + cx;
                    comp.push(ci);
                    let x0 = cx.saturating_sub(1);
                    let x1 = (cx + 1).min(w - 1);
                    let y0 = cy.saturating_sub(1);
                    let y1 = (cy + 1).min(h - 1);
                    for ny in y0..=y1 {
                        for nx in x0..=x1 {
                            let ni = ny * w + nx;
                            if bdr_cand[ni] && !visited[ni] {
                                visited[ni] = true;
                                stack.push((nx, ny));
                            }
                        }
                    }
                }
                if comp.len() <= max_comp {
                    for &ci in &comp {
                        bdr_mask[ci] = true;
                    }
                }
            }
        }
    }

    // Dilate border artefact mask by 2 px (suppressing anti-aliased rims along
    // scanner frames) and interior dark-neutral mask by 1 px.
    let bdr_dil = dilate_mask(&bdr_mask, w, h, 2);
    let dn_dil = dilate_mask(&dark_neut, w, h, 1);

    let mut artefact = vec![false; n_px];
    let mut valid_count = 0usize;
    for i in 0..n_px {
        artefact[i] = nodata[i] || bdr_dil[i] || dn_dil[i];
        if !artefact[i] {
            valid_count += 1;
        }
    }
    // Safety guard: if an unusual slide has >50% flagged as dark neutral, fall
    // back to NO_DATA only.
    if valid_count * 2 < n_px {
        artefact.copy_from_slice(&nodata);
    }

    let eps = f32::EPSILON;
    let mut g = Gray::from_fn(w, h, |x, y| {
        let idx = y * w + x;
        if artefact[idx] {
            return 0.0;
        }
        let i = idx * channels;
        let s: f32 = (0..n)
            .map(|c| -((rgb[i + c] / 255.0).clamp(0.0, 1.0) + eps).log10())
            .sum();
        s / n as f32
    });

    let valid: Vec<bool> = artefact.iter().map(|a| !*a).collect();
    // Estimate glass white-point OD when at least 5% of valid pixels are bright
    // blank glass (OD < 0.08, i.e. mean RGB >= ~212).
    let p5 = g.percentile(5.0, Some(&valid));
    let lo = if p5 < 0.08 { p5 } else { 0.0 };
    let hi = g.percentile(95.0, Some(&valid));
    g.rescale(lo, hi);
    for (v, &a) in g.data.iter_mut().zip(&artefact) {
        if a {
            *v = 0.0;
        }
    }
    g
}

fn dilate_mask(mask: &[bool], w: usize, h: usize, radius: usize) -> Vec<bool> {
    if radius == 0 || !mask.iter().any(|&v| v) {
        return mask.to_vec();
    }
    let mut tmp = vec![false; w * h];
    for y in 0..h {
        let row = y * w;
        for x in 0..w {
            if mask[row + x] {
                let x0 = x.saturating_sub(radius);
                let x1 = (x + radius).min(w - 1);
                for nx in x0..=x1 {
                    tmp[row + nx] = true;
                }
            }
        }
    }
    let mut out = vec![false; w * h];
    for y in 0..h {
        for x in 0..w {
            if tmp[y * w + x] {
                let y0 = y.saturating_sub(radius);
                let y1 = (y + radius).min(h - 1);
                for ny in y0..=y1 {
                    out[ny * w + x] = true;
                }
            }
        }
    }
    out
}

/// VALIS's `ChannelGetter` with adaptive equalisation: rescale between
/// robust limits, then CLAHE.
pub fn fluorescence_image(mut g: Gray) -> Gray {
    let lo = g.percentile(0.5, None);
    let hi = g.percentile(99.9, None);
    g.rescale(lo, hi);
    clahe(&g, 8, 0.01)
}

/// Contrast-limited adaptive histogram equalisation (Zuiderveld 1994), as
/// `skimage.exposure.equalize_adapthist`: `tiles` x `tiles` contextual
/// regions, `clip` as a fraction of each region's pixels, 256 bins,
/// bilinear interpolation between region mappings.
pub fn clahe(g: &Gray, tiles: usize, clip: f32) -> Gray {
    const BINS: usize = 256;
    let (w, h) = (g.width, g.height);
    let tiles = tiles.max(1);
    let tw = w.div_ceil(tiles).max(1);
    let th = h.div_ceil(tiles).max(1);
    let (nx, ny) = (w.div_ceil(tw), h.div_ceil(th));
    let bin = |v: f32| ((v.clamp(0.0, 1.0) * (BINS - 1) as f32).round()) as usize;
    let mut maps = vec![[0f32; BINS]; nx * ny];
    for ty in 0..ny {
        for tx in 0..nx {
            let mut hist = [0f32; BINS];
            let (x0, y0) = (tx * tw, ty * th);
            let (x1, y1) = ((x0 + tw).min(w), (y0 + th).min(h));
            let n = ((x1 - x0) * (y1 - y0)) as f32;
            for y in y0..y1 {
                for x in x0..x1 {
                    hist[bin(g.get(x, y))] += 1.0;
                }
            }
            // Clip and spread the excess evenly.
            let limit = (clip * n).max(1.0);
            let mut excess = 0.0;
            for v in &mut hist {
                if *v > limit {
                    excess += *v - limit;
                    *v = limit;
                }
            }
            let add = excess / BINS as f32;
            let mut acc = 0.0;
            let map = &mut maps[ty * nx + tx];
            for (b, v) in hist.iter().enumerate() {
                acc += v + add;
                map[b] = acc / n.max(1.0);
            }
        }
    }
    Gray::from_fn(w, h, |x, y| {
        let b = bin(g.get(x, y));
        // Position among region centres.
        let fx = ((x as f32 + 0.5) / tw as f32 - 0.5).clamp(0.0, (nx - 1) as f32);
        let fy = ((y as f32 + 0.5) / th as f32 - 0.5).clamp(0.0, (ny - 1) as f32);
        let (x0, y0) = (fx.floor() as usize, fy.floor() as usize);
        let (x1, y1) = ((x0 + 1).min(nx - 1), (y0 + 1).min(ny - 1));
        let (u, v) = (fx - x0 as f32, fy - y0 as f32);
        let m = |tx: usize, ty: usize| maps[ty * nx + tx][b];
        let top = m(x0, y0) * (1.0 - u) + m(x1, y0) * u;
        let bot = m(x0, y1) * (1.0 - u) + m(x1, y1) * u;
        top * (1.0 - v) + bot * v
    })
}

/// Foreground mask: Otsu threshold of the blurred image, as a rough tissue
/// detector. Falls back to everything when the threshold finds almost
/// nothing.
pub fn tissue_mask(g: &Gray) -> Vec<bool> {
    let b = g.blur(2.0);
    let t = otsu(&b.data);
    let mask: Vec<bool> = b.data.iter().map(|v| *v > t).collect();
    let frac = mask.iter().filter(|m| **m).count() as f64 / mask.len().max(1) as f64;
    if frac < 0.01 {
        vec![true; mask.len()]
    } else {
        mask
    }
}

/// Otsu's threshold for values in 0..1.
pub fn otsu(data: &[f32]) -> f32 {
    const BINS: usize = 256;
    let mut hist = [0f64; BINS];
    for v in data {
        hist[((v.clamp(0.0, 1.0)) * (BINS - 1) as f32) as usize] += 1.0;
    }
    let total: f64 = hist.iter().sum();
    let sum_all: f64 = hist.iter().enumerate().map(|(i, h)| i as f64 * h).sum();
    let (mut wb, mut sb, mut best, mut best_t) = (0.0, 0.0, -1.0, 0usize);
    for (i, h) in hist.iter().enumerate() {
        wb += h;
        if wb == 0.0 {
            continue;
        }
        let wf = total - wb;
        if wf == 0.0 {
            break;
        }
        sb += i as f64 * h;
        let mb = sb / wb;
        let mf = (sum_all - sb) / wf;
        let between = wb * wf * (mb - mf) * (mb - mf);
        if between > best {
            best = between;
            best_t = i;
        }
    }
    (best_t as f32 + 0.5) / (BINS - 1) as f32
}

/// VALIS's `collect_img_stats`: the 1st, 5th, 95th and 99th percentiles
/// and the mean of the masked pixels, in 0..255 units, sorted.
pub fn img_stats(images: &[(&Gray, &[bool])]) -> [f64; 5] {
    let mut hist = [0f64; 256];
    let (mut n, mut total) = (0.0f64, 0.0f64);
    for (g, m) in images {
        for (v, k) in g.data.iter().zip(m.iter()) {
            if *k {
                let b = (v.clamp(0.0, 1.0) * 255.0) as usize;
                hist[b] += 1.0;
                n += 1.0;
                total += f64::from(*v) * 255.0;
            }
        }
    }
    let mut cdf = [0f64; 256];
    let mut acc = 0.0;
    for (i, h) in hist.iter().enumerate() {
        acc += h;
        cdf[i] = acc / n.max(1.0);
    }
    let q = |p: f64| cdf.iter().filter(|c| **c <= p).count() as f64;
    let mut s = [q(0.01), q(0.05), q(0.95), q(0.99), total / n.max(1.0)];
    s.sort_by(f64::total_cmp);
    s
}

/// VALIS's `norm_img_stats`: map the image so its statistics match
/// `target` (from [`img_stats`]).
pub fn norm_img_stats(g: &Gray, mask: &[bool], target: &[f64; 5]) -> Gray {
    let src = img_stats(&[(g, mask)]);
    let mut xs = vec![0.0];
    let mut ys = vec![0.0];
    for (i, (s, t)) in src.iter().zip(target).enumerate() {
        // Keep the knots strictly increasing.
        let eps = 1e-6 * (i + 1) as f64;
        xs.push(s + eps);
        ys.push(*t + eps);
    }
    for k in [300.0, 350.0, 400.0, 450.0] {
        xs.push(k);
        ys.push(k);
    }
    let mut pairs: Vec<(f64, f64)> = xs.into_iter().zip(ys).collect();
    pairs.sort_by(|a, b| a.0.total_cmp(&b.0));
    // Monotone in y as well, so the mapping never inverts contrast.
    for i in 1..pairs.len() {
        if pairs[i].1 < pairs[i - 1].1 {
            pairs[i].1 = pairs[i - 1].1;
        }
    }
    let map = |v: f64| -> f64 {
        let i = pairs
            .partition_point(|p| p.0 <= v)
            .clamp(1, pairs.len() - 1);
        let (a, b) = (pairs[i - 1], pairs[i]);
        let t = ((v - a.0) / (b.0 - a.0).max(1e-9)).clamp(0.0, 1.0);
        a.1 + t * (b.1 - a.1)
    };
    let mut out = g.clone();
    for v in &mut out.data {
        *v = (map(f64::from(*v) * 255.0) / 255.0).clamp(0.0, 1.0) as f32;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn otsu_splits_two_levels() {
        let mut d = vec![0.2f32; 500];
        d.extend(vec![0.8f32; 500]);
        let t = otsu(&d);
        assert!(t > 0.2 && t < 0.8, "{t}");
    }

    #[test]
    fn norm_maps_stats_onto_target() {
        let a = Gray::from_fn(64, 64, |x, _| x as f32 / 63.0);
        let b = Gray::from_fn(64, 64, |x, _| 0.2 + 0.3 * x as f32 / 63.0);
        let m = vec![true; 64 * 64];
        let target = img_stats(&[(&a, &m)]);
        let nb = norm_img_stats(&b, &m, &target);
        let got = img_stats(&[(&nb, &m)]);
        for (g, t) in got.iter().zip(&target) {
            assert!((g - t).abs() < 4.0, "{got:?} vs {target:?}");
        }
    }

    #[test]
    fn od_makes_white_dark_and_stain_bright() {
        let rgb = [255.0, 255.0, 255.0, 120.0, 60.0, 160.0];
        let g = od_image(&rgb, 3, 2, 1);
        assert!(g.data[0] < 0.01 && g.data[1] > 0.9);
    }

    #[test]
    fn brightfield_slide_ignores_dark_scanner_border_and_keeps_pale_tissue() {
        let (w, h) = (120, 80);
        // Slightly off-white scanner glass (236, 236, 236).
        let mut rgb = vec![236.0f32; w * h * 3];
        // Dark grey scanner border bar on left and right edges (~7% of slide),
        // above NO_DATA=6 so naive od_image would saturate on it.
        for y in 0..h {
            for x in 0..4 {
                for bx in [x, w - 1 - x] {
                    let i = (y * w + bx) * 3;
                    rgb[i] = 18.0;
                    rgb[i + 1] = 20.0;
                    rgb[i + 2] = 19.0;
                }
            }
        }
        // Pale IHC tissue disc in the middle (~16% of slide).
        let mut tissue_px = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let dx = x as f32 - 60.0;
                let dy = y as f32 - 40.0;
                if dx * dx + dy * dy <= 20.0 * 20.0 {
                    let i = (y * w + x) * 3;
                    rgb[i] = 212.0;
                    rgb[i + 1] = 210.0;
                    rgb[i + 2] = 218.0;
                    tissue_px.push(y * w + x);
                }
            }
        }
        // Naive od_image gets swamped by the dark border.
        let naive_mask = tissue_mask(&od_image(&rgb, 3, w, h));
        let naive_tissue_hit = tissue_px.iter().filter(|&&i| naive_mask[i]).count();
        assert!(
            naive_tissue_hit * 10 < tissue_px.len(),
            "expected naive od_image to miss pale tissue ({naive_tissue_hit}/{})",
            tissue_px.len()
        );

        // brightfield_slide masks the dark border and recovers the pale tissue.
        let clean = brightfield_slide(&rgb, 3, w, h);
        let mask = tissue_mask(&clean);
        let tissue_hit = tissue_px.iter().filter(|&&i| mask[i]).count();
        let border_hit = (0..h)
            .flat_map(|y| [y * w, y * w + 1, y * w + w - 2, y * w + w - 1])
            .filter(|&i| mask[i])
            .count();
        assert!(
            tissue_hit * 10 >= tissue_px.len() * 8,
            "expected brightfield_slide to recover pale tissue ({tissue_hit}/{})",
            tissue_px.len()
        );
        assert_eq!(border_hit, 0, "dark scanner border should not be in mask");
    }

    #[test]
    fn brightfield_slide_suppresses_fiducials_and_blue_pen_while_keeping_stain() {
        let (w, h) = (100, 80);
        let mut rgb = vec![240.0f32; w * h * 3];
        // Black fiducial '+' in upper-left glass.
        for d in 10..20 {
            for &(x, y) in &[(d, 15), (15, d)] {
                let i = (y * w + x) * 3;
                rgb[i] = 22.0;
                rgb[i + 1] = 24.0;
                rgb[i + 2] = 23.0;
            }
        }
        // Royal-blue felt-tip pen mark in lower-left glass.
        for y in 55..65 {
            for x in 10..25 {
                let i = (y * w + x) * 3;
                rgb[i] = 30.0;
                rgb[i + 1] = 80.0;
                rgb[i + 2] = 180.0;
            }
        }
        // Real brown DAB tissue patch in the centre-right.
        for y in 25..55 {
            for x in 50..80 {
                let i = (y * w + x) * 3;
                rgb[i] = 165.0;
                rgb[i + 1] = 130.0;
                rgb[i + 2] = 105.0;
            }
        }
        let g = brightfield_slide(&rgb, 3, w, h);
        assert_eq!(g.get(15, 15), 0.0, "dark fiducial should be zeroed");
        assert_eq!(g.get(15, 60), 0.0, "blue pen mark should be zeroed");
        assert!(g.get(65, 40) > 0.8, "DAB tissue should stay bright");
    }

    #[test]
    fn brightfield_slide_guard_preserves_monochrome_tissue_at_edge() {
        let (w, h) = (80, 60);
        // Entire slide is mid-grey monochrome tissue touching every edge.
        let mut rgb = vec![140.0f32; w * h * 3];
        // Add a brighter region so OD has non-zero range.
        for y in 15..45 {
            for x in 20..60 {
                let i = (y * w + x) * 3;
                rgb[i] = 110.0;
                rgb[i + 1] = 110.0;
                rgb[i + 2] = 110.0;
            }
        }
        let g = brightfield_slide(&rgb, 3, w, h);
        assert!(
            g.get(40, 30) > 0.8,
            "monochrome tissue touching border must not be wiped out"
        );
    }
}
