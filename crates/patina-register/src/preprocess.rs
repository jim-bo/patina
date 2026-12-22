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

use patina_analysis::image::{Bands, read_region};
use patina_core::{Channels, PatinaError, TileSource};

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
/// cell detection ([`patina_core::markers::nuclear_channel`]).
pub fn nuclear_channel(channels: &Channels) -> u32 {
    match channels {
        Channels::Multi { channels, .. } => {
            let names: Vec<String> = channels.iter().map(|c| c.name.clone()).collect();
            patina_core::markers::nuclear_channel(&names) as u32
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
            od_image(&rgb.data, rgb.channels, w, h)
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
}
