//! Which parts of a slide have something on them. Most of a slide is glass,
//! or dark, and a detector on a whole one need not look there.
//!
//! It would rather look in vain than miss tissue: pen marks, dust and the
//! slide's edge count as something.

use patina_core::TileSource;

use crate::image::{Bands, Image, percentiles, read_region};

/// Pixels of the overview across one square, at the least, and across the
/// longer side of all of them, at the most.
const ACROSS: f64 = 8.0;
const MOST: f64 = 4096.0;

/// The pixels to read from a pyramid's level at most. A slide without an
/// overview would have to be read whole.
const MOST_READ: f64 = 150e6;

/// The part of a square that has to be tissue.
const ENOUGH: f64 = 0.02;

/// Brightfield: how much colour stained tissue has (the difference of its
/// channels, of 255), or how dark it is without any. Grey that is lighter is
/// glass: scanners paint some of it white, so it need not be the lightest.
const COLOUR: f32 = 12.0;
const DARK: f32 = 150.0;

/// Fluorescence: how far above the dark a nuclear signal is, as a part of
/// the way to the brightest.
const ABOVE_DARK: f32 = 0.03;

/// For each of the `n[0]` by `n[1]` squares of `step` level-0 pixels from
/// `at` on, row by row, whether it has something on it.
pub fn something(
    source: &dyn TileSource,
    at: [f64; 2],
    step: f64,
    n: [usize; 2],
    bands: Bands<'_>,
    fill: f32,
) -> Result<Vec<bool>, String> {
    let info = source.info();
    let longer = n[0].max(n[1]) as f64;
    // A whole number of pixels to a square, so that each is its own.
    let across = (1024.0 / longer).ceil().clamp(ACROSS, 64.0);
    let across = across.min((MOST / longer).floor()).max(1.0);
    let ds = step / across;
    let level = info.best_level_for_downsample(ds);
    let lv = &info.levels[level as usize];
    if lv.width as f64 * lv.height as f64 > MOST_READ {
        return Err(
            "this slide has no small overview, so it can't be told where its tissue is".into(),
        );
    }
    let (w, h) = (n[0] * across as usize, n[1] * across as usize);
    let img = read_region(source, at[0], at[1], w, h, ds, bands, fill);
    let img = img.map_err(|e| e.to_string())?;
    // Not what is off the slide, which would pass for the dark or the glass.
    let on = |i: usize, at: f64, size: u64| {
        let v = at + (i as f64 + 0.5) * ds;
        v >= 0.0 && v < size as f64
    };
    let inside: Vec<bool> = (0..w * h)
        .map(|i| on(i % w, at[0], info.width()) && on(i / w, at[1], info.height()))
        .collect();
    let mut tissue = if info.channels.is_rgb() {
        stained(&img)
    } else {
        bright(&img, &inside)
    };
    tissue.iter_mut().zip(&inside).for_each(|(t, i)| *t &= i);
    let across = across as usize;
    // With a pixel more all around, for a nucleus on the edge of a square
    // that is mostly on the next one.
    let count = |k: usize| {
        let (x, y) = ((k % n[0]) * across, (k / n[0]) * across);
        let xs = x.saturating_sub(1)..(x + across + 1).min(w);
        let ys = y.saturating_sub(1)..(y + across + 1).min(h);
        ys.map(|y| xs.clone().filter(|x| tissue[y * w + x]).count())
            .sum::<usize>()
    };
    let enough = ((across * across) as f64 * ENOUGH).ceil() as usize;
    Ok((0..n[0] * n[1]).map(|k| count(k) >= enough).collect())
}

/// Pixels with a colour, or dark. Black is no tissue: it is what scanners put
/// where they did not look.
fn stained(img: &Image) -> Vec<bool> {
    let is = |p: &[f32]| {
        let (lo, hi) = (p[0].min(p[1]).min(p[2]), p[0].max(p[1]).max(p[2]));
        hi > 8.0 && (hi - lo > COLOUR || (p[0] + p[1] + p[2]) / 3.0 < DARK)
    };
    img.data.chunks_exact(img.channels).map(is).collect()
}

/// Pixels brighter than the dark.
fn bright(img: &Image, inside: &[bool]) -> Vec<bool> {
    let one: Vec<f32> = img.data.iter().step_by(img.channels).copied().collect();
    let on = one.iter().zip(inside).filter(|(_, i)| **i);
    let on: Vec<f32> = on.map(|(v, _)| *v).collect();
    let (dark, most) = percentiles(&on, 5.0, 99.8);
    let above = dark + (most - dark) * ABOVE_DARK;
    one.iter().map(|&v| v > above).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grey_glass_is_empty_and_pale_tissue_is_not() {
        let seen = |p: [f32; 3]| {
            let mut img = Image::new(1, 1, 3, 0.0);
            img.data = p.to_vec();
            stained(&img)[0]
        };
        // White paint, glass under it, a slide with a cast, and no picture.
        for glass in [[255.0; 3], [214.0; 3], [243.0, 238.0, 246.0], [0.0; 3]] {
            assert!(!seen(glass), "{glass:?}");
        }
        for tissue in [[238.0, 218.0, 232.0], [120.0, 80.0, 150.0], [60.0; 3]] {
            assert!(seen(tissue), "{tissue:?}");
        }
    }
}
