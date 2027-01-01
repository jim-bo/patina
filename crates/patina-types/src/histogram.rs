//! Per-channel intensity statistics and display-range presets.
//!
//! The viewer builds one [`ChannelStats`] per channel from a low-resolution
//! pyramid level (about one megapixel, as QuPath does), so the histogram,
//! **Auto** and **Min/Max** are instant even on very large slides.

use serde::{Deserialize, Serialize};

use crate::channels::{ChannelDisplay, Channels, PixelType};
use crate::error::{PatinaError, Result};
use crate::source::{SlideInfo, TileData, TileKey, TileSource};

/// Number of histogram bins.
pub const BINS: usize = 256;

/// Pixels the statistics level should stay under.
pub const STATS_PIXELS: u64 = 1 << 20;

/// Default saturation for [`RangePreset::Auto`]: 0.1% of pixels at the
/// bright end, QuPath's default, and at the dark end where
/// [`ChannelStats::background`] finds no background.
pub const AUTO_SATURATION: f64 = 0.001;

/// Intensity statistics of one channel.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ChannelStats {
    /// Smallest and largest sample.
    pub min: f32,
    pub max: f32,
    pub mean: f64,
    pub std_dev: f64,
    /// Samples counted.
    pub count: u64,
    /// Lower edge of the first bin and upper edge of the last; equal to
    /// `min..max` except for 8-bit data, which always spans `0..=255`.
    pub hist_lo: f32,
    pub hist_hi: f32,
    /// [`BINS`] counts spread evenly over `hist_lo..hist_hi`.
    pub bins: Vec<u64>,
    /// The image has no dark, empty background: its most common value is
    /// part of the picture, as in electron microscopy.
    #[serde(skip)]
    pub no_background: bool,
    /// Share of the slide that is tissue, by its nuclear stain; 1 when it
    /// isn't known.
    #[serde(default = "whole")]
    pub tissue: f32,
}

fn whole() -> f32 {
    1.0
}

/// A slide with at least this share of tissue counts as full of it.
const FULL_OF_TISSUE: f64 = 0.5;
/// The most that Auto widens a channel's range where there is little tissue.
const DIMMEST: f32 = 2.0;
/// A pixel is tissue when its nuclear stain is this far from the background
/// to the channel's bright end.
const TISSUE_LEVEL: f32 = 0.05;

impl ChannelStats {
    /// Statistics of `samples`, which may be read in any order.
    pub fn from_samples(pixel_type: PixelType, samples: &[f32]) -> Self {
        let finite = || samples.iter().copied().filter(|v| v.is_finite());
        let (mut min, mut max) = (f32::INFINITY, f32::NEG_INFINITY);
        let (mut sum, mut sum2, mut count) = (0f64, 0f64, 0u64);
        for v in finite() {
            min = min.min(v);
            max = max.max(v);
            sum += f64::from(v);
            sum2 += f64::from(v) * f64::from(v);
            count += 1;
        }
        if count == 0 {
            (min, max) = (0.0, 0.0);
        }
        let mean = if count > 0 { sum / count as f64 } else { 0.0 };
        let var = if count > 0 {
            (sum2 / count as f64 - mean * mean).max(0.0)
        } else {
            0.0
        };
        let (hist_lo, hist_hi) = match pixel_type {
            PixelType::U8 => (0.0, 256.0),
            _ if max > min => (min, max),
            _ => (min, min + 1.0),
        };
        let mut bins = vec![0u64; BINS];
        let scale = BINS as f64 / f64::from(hist_hi - hist_lo);
        for v in finite() {
            let b = (f64::from(v - hist_lo) * scale) as usize;
            bins[b.min(BINS - 1)] += 1;
        }
        Self {
            min,
            max,
            mean,
            std_dev: var.sqrt(),
            count,
            hist_lo,
            hist_hi,
            bins,
            no_background: false,
            tissue: 1.0,
        }
    }

    /// The share of pixels that [`RangePreset::Auto`] saturates at the
    /// bright end: [`AUTO_SATURATION`], less where tissue is a small part of
    /// the slide. Of all the pixels it would be most of the cells that a
    /// marker stains there, as solid blocks. Falling a little faster than the
    /// tissue does makes up for the coarse level that the statistics come
    /// from, where a cell is dimmer than close up (chosen by eye on two
    /// IMMUcan slides with 6% tissue).
    fn saturated(&self) -> f64 {
        let full = (f64::from(self.tissue) / FULL_OF_TISSUE).clamp(0.0, 1.0);
        AUTO_SATURATION * full.powf(1.5).max(0.02)
    }

    /// The share of `samples`, a nuclear stain with these statistics, that is
    /// tissue; 1 when the channel has no dark background to tell it from.
    fn tissue_share(&self, samples: &[f32]) -> f32 {
        let Some(dark) = self.background() else {
            return 1.0;
        };
        let bright = self.percentile(1.0 - AUTO_SATURATION);
        // The background fills its bin of the histogram, not only the edge.
        let bin = (self.hist_hi - self.hist_lo) / BINS as f32;
        let level = dark + (TISSUE_LEVEL * (bright - dark)).max(bin);
        let n = samples.iter().filter(|v| **v > level).count();
        n as f32 / samples.len().max(1) as f32
    }

    /// The intensity below which fraction `q` (0..=1) of samples fall,
    /// interpolated within a bin.
    pub fn percentile(&self, q: f64) -> f32 {
        if self.count == 0 {
            return self.min;
        }
        let target = q.clamp(0.0, 1.0) * self.count as f64;
        let width = f64::from(self.hist_hi - self.hist_lo) / BINS as f64;
        let mut seen = 0f64;
        for (i, &n) in self.bins.iter().enumerate() {
            let next = seen + n as f64;
            if next >= target && n > 0 {
                let frac = (target - seen) / n as f64;
                let v = f64::from(self.hist_lo) + (i as f64 + frac) * width;
                return (v as f32).clamp(self.min, self.max);
            }
            seen = next;
        }
        self.max
    }

    /// The channel's background level: the lower edge of its most common
    /// bin, so signal just above the background still shows. `None` when
    /// the most common value is in the brighter half of the channel's
    /// range (from its darkest 2%, past any zero-filled edge), where it is signal (a dense stain), not background.
    ///
    /// Cameras add a pedestal (about 200 counts on ORION slides) that is
    /// most of the range of a dim channel, and a slide's zero-filled edge
    /// can hold the darkest 0.1% on its own, so a percentile alone shows
    /// the empty glass as a bright haze.
    pub fn background(&self) -> Option<f32> {
        if self.no_background {
            return None;
        }
        let (i, _) = self
            .bins
            .iter()
            .enumerate()
            .rev()
            .max_by_key(|(_, n)| **n)
            .filter(|(_, n)| **n > 0)?;
        let width = f64::from(self.hist_hi - self.hist_lo) / BINS as f64;
        let level = (f64::from(self.hist_lo) + i as f64 * width) as f32;
        let (dark, hi) = (
            self.percentile(0.02),
            self.percentile(1.0 - AUTO_SATURATION),
        );
        (level < (dark + hi) / 2.0).then(|| level.max(self.percentile(AUTO_SATURATION)))
    }
}

/// Ways to set a channel's display range in one step, after QuPath's Auto
/// and Reset and OMERO.iviewer's Min/Max and Full Range buttons.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum RangePreset {
    /// Black at the channel's background level, and the brightest 0.1% of
    /// pixels saturated; fewer where tissue is a small part of the slide.
    Auto,
    /// The channel's smallest to largest value.
    MinMax,
    /// The whole range of the pixel type, such as 0 to 65535 for 16-bit.
    Full,
}

impl RangePreset {
    pub const ALL: [RangePreset; 3] = [RangePreset::Auto, RangePreset::MinMax, RangePreset::Full];

    pub fn label(self) -> &'static str {
        match self {
            RangePreset::Auto => "Auto",
            RangePreset::MinMax => "Min/Max",
            RangePreset::Full => "Full range",
        }
    }

    /// The `(min, max)` this preset gives. Auto and Min/Max need statistics;
    /// without them they fall back to the full range.
    pub fn range(self, pixel_type: PixelType, stats: Option<&ChannelStats>) -> (f32, f32) {
        let full = (0.0, pixel_type.max_value() as f32);
        let (lo, hi) = match (self, stats) {
            (RangePreset::Full, _) | (_, None) => full,
            (RangePreset::MinMax, Some(s)) => (s.min, s.max),
            (RangePreset::Auto, Some(s)) => {
                let lo = s
                    .background()
                    .unwrap_or_else(|| s.percentile(AUTO_SATURATION));
                let usual = s.percentile(1.0 - AUTO_SATURATION);
                let hi = s.percentile(1.0 - s.saturated());
                // A few specks of debris are far brighter than any cell, and
                // would leave the cells black.
                (lo, hi.min(lo + DIMMEST * (usual - lo)))
            }
        };
        // An empty window would divide by zero and hide the channel.
        if hi > lo { (lo, hi) } else { (lo, lo + 1.0) }
    }
}

impl ChannelDisplay {
    /// Set the display range from a preset.
    pub fn apply_preset(
        &mut self,
        preset: RangePreset,
        pixel_type: PixelType,
        stats: Option<&ChannelStats>,
    ) {
        (self.min, self.max) = preset.range(pixel_type, stats);
    }
}

/// The pyramid level to build statistics from: the finest level with at
/// most [`STATS_PIXELS`] pixels, or the coarsest level if none is that small.
pub fn stats_level(info: &SlideInfo) -> u32 {
    (0..info.levels.len() as u32)
        .find(|&l| {
            let lv = &info.levels[l as usize];
            lv.width * lv.height <= STATS_PIXELS
        })
        .unwrap_or_else(|| info.coarsest_level())
}

/// Channels read per pass when building statistics, to bound memory on
/// 60-channel images.
const STATS_BATCH: usize = 8;

/// Statistics for every channel of a multichannel slide, read from
/// [`stats_level`]. Errors for RGB slides.
pub async fn channel_stats(source: &dyn TileSource) -> Result<Vec<ChannelStats>> {
    let info = source.info();
    let Channels::Multi {
        pixel_type,
        channels,
    } = &info.channels
    else {
        return Err(PatinaError::Unsupported(
            "RGB slides have no channel statistics".into(),
        ));
    };
    let pixel_type = *pixel_type;
    let n = info.channels.count() as u32;
    // A server can send them; reading a level of raw pixels for every
    // channel is tens of MB on a large multiplex image.
    if let Some(stats) = source.precomputed_stats().await
        && stats.len() == n as usize
    {
        return Ok(stats);
    }
    let level = stats_level(info);
    let (cols, rows) = info
        .tile_grid(level)
        .ok_or_else(|| PatinaError::NotFound(format!("level {level}")))?;
    let names: Vec<String> = channels.iter().map(|c| c.name.clone()).collect();
    let nuclear = crate::markers::named_nuclear_channel(&names);
    let mut tissue = 1.0;
    let mut out: Vec<ChannelStats> = Vec::with_capacity(n as usize);
    let all: Vec<u32> = (0..n).collect();
    for batch in all.chunks(STATS_BATCH) {
        let mut samples = vec![Vec::<f32>::new(); batch.len()];
        for row in 0..rows {
            for col in 0..cols {
                let tile = source
                    .tile_channels(TileKey::new(level, col, row), batch)
                    .await?;
                let TileData::Channels { planes, .. } = tile.data else {
                    return Err(PatinaError::Unsupported(
                        "multichannel slide returned an RGB tile".into(),
                    ));
                };
                let px = tile.width as usize * tile.height as usize;
                for (dst, plane) in samples.iter_mut().zip(&planes) {
                    let k = px.min(plane.len() / pixel_type.bytes());
                    dst.extend((0..k).map(|i| pixel_type.sample(plane, i)));
                }
            }
        }
        out.extend(
            samples
                .iter()
                .map(|s| ChannelStats::from_samples(pixel_type, s)),
        );
        if let Some(k) = batch.iter().position(|&c| Some(c as usize) == nuclear) {
            tissue = out[batch[k] as usize].tissue_share(&samples[k]);
        }
    }
    out.iter_mut().for_each(|s| s.tissue = tissue);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stats_of_a_ramp() {
        let samples: Vec<f32> = (0..1000).map(|i| i as f32).collect();
        let s = ChannelStats::from_samples(PixelType::U16, &samples);
        assert_eq!((s.min, s.max, s.count), (0.0, 999.0, 1000));
        assert!((s.mean - 499.5).abs() < 1e-9);
        assert!((s.std_dev - 288.675).abs() < 0.01);
        assert_eq!(s.bins.iter().sum::<u64>(), 1000);
        assert!((s.percentile(0.5) - 499.5).abs() < 4.0);
        assert_eq!(s.percentile(0.0), 0.0);
        assert_eq!(s.percentile(1.0), 999.0);
    }

    #[test]
    fn eight_bit_bins_are_whole_values() {
        let s = ChannelStats::from_samples(PixelType::U8, &[0.0, 10.0, 10.0, 255.0]);
        assert_eq!(s.bins[10], 2);
        assert_eq!(s.bins[255], 1);
        assert_eq!((s.hist_lo, s.hist_hi), (0.0, 256.0));
    }

    #[test]
    fn presets() {
        // 10,000 background pixels at 100..200 and 5 bright outliers.
        let mut samples: Vec<f32> = (0..10_000).map(|i| 100.0 + (i % 100) as f32).collect();
        samples.extend([60_000.0; 5]);
        let s = ChannelStats::from_samples(PixelType::U16, &samples);
        let t = PixelType::U16;
        assert_eq!(RangePreset::Full.range(t, Some(&s)), (0.0, 65_535.0));
        assert_eq!(RangePreset::MinMax.range(t, Some(&s)), (100.0, 60_000.0));
        let (lo, hi) = RangePreset::Auto.range(t, Some(&s));
        // Auto ignores the 0.05% of outliers, to within one bin.
        assert!(lo < 100.0 + 240.0, "{lo}");
        assert!(hi < 100.0 + 240.0, "{hi}");
        // Without statistics everything falls back to the full range.
        assert_eq!(RangePreset::Auto.range(t, None), (0.0, 65_535.0));
        // A flat channel still gets a usable window.
        let flat = ChannelStats::from_samples(t, &[7.0; 10]);
        assert_eq!(RangePreset::MinMax.range(t, Some(&flat)), (7.0, 8.0));
    }

    #[test]
    fn auto_puts_black_at_the_background() {
        let t = PixelType::U16;
        // A dim channel as on an ORION slide: a zero-filled edge, a camera
        // pedestal near 200, faint cells 30 above it and a few bright ones.
        let mut px = vec![1.0; 300];
        px.extend((0..90_000).map(|i| 190.0 + (i % 21) as f32));
        px.extend([230.0; 3_000]);
        px.extend([600.0; 700]);
        px.extend([1446.0; 5]);
        let s = ChannelStats::from_samples(t, &px);
        let (lo, hi) = RangePreset::Auto.range(t, Some(&s));
        assert!((180.0..=210.0).contains(&lo), "{lo}");
        assert!((590.0..=610.0).contains(&hi), "{hi}");
        // Faint cells stand out more than with black at the dark 0.1%.
        let show = |v: f32, lo: f32| (v - lo) / (hi - lo);
        let was = s.percentile(AUTO_SATURATION);
        assert!(was < 10.0, "{was}");
        assert!(show(230.0, lo) - show(200.0, lo) > show(230.0, was) - show(200.0, was));
        assert!(show(230.0, lo) > 0.05);
        // As dim as FOXP3 there, where the pedestal is most of the range.
        let mut px = vec![1.0; 300];
        px.extend((0..90_000).map(|i| 190.0 + (i % 21) as f32));
        px.extend([284.0; 700]);
        let s = ChannelStats::from_samples(t, &px);
        assert!(RangePreset::Auto.range(t, Some(&s)).0 > 180.0);
        // Electron microscopy: the darker half is the dense parts of cells.
        let mut s = s;
        s.no_background = true;
        assert!(RangePreset::Auto.range(t, Some(&s)).0 < 10.0);
        // Mostly bright signal is not taken for background.
        let mut px: Vec<f32> = (0..1_000).map(|i| i as f32).collect();
        px.extend([900.0; 5_000]);
        let s = ChannelStats::from_samples(t, &px);
        assert_eq!(s.background(), None);
        assert!(RangePreset::Auto.range(t, Some(&s)).0 < 10.0);
    }

    #[test]
    fn auto_goes_by_the_tissue_and_not_the_glass() {
        let t = PixelType::U16;
        // A slide of 200,000 pixels, `tissue` of them stained: cells of a
        // marker from 500 to 1500 on a tenth of the tissue.
        let slide = |tissue: usize| {
            let on = |v: f32, n: usize| (0..200_000).map(move |i| if i < n { v } else { 20.0 });
            let dapi: Vec<f32> = on(300.0, tissue).collect();
            let marker: Vec<f32> = on(0.0, tissue / 10)
                .enumerate()
                .map(|(i, v)| {
                    if v > 0.0 {
                        v
                    } else {
                        500.0 + (i % 1000) as f32
                    }
                })
                .collect();
            let share = ChannelStats::from_samples(t, &dapi).tissue_share(&dapi);
            let mut s = ChannelStats::from_samples(t, &marker);
            let before = RangePreset::Auto.range(t, Some(&s));
            s.tissue = share;
            (share, before, RangePreset::Auto.range(t, Some(&s)))
        };
        // Tissue on 2% of the slide: half of the cells were white.
        let (share, before, now) = slide(4_000);
        assert!((share - 0.02).abs() < 0.001, "{share}");
        assert!(before.1 < 1_300.0, "{before:?}");
        assert!(now.1 > before.1 && now.0 == before.0, "{before:?} {now:?}");
        // Debris that is brighter than any cell doesn't leave them black.
        let mut px = vec![20.0; 100_000];
        px.extend((0..1_000).map(|i| 30.0 + (i % 40) as f32));
        px.extend([5_000.0; 60]);
        let mut s = ChannelStats::from_samples(t, &px);
        let before = RangePreset::Auto.range(t, Some(&s));
        s.tissue = 0.01;
        let now = RangePreset::Auto.range(t, Some(&s));
        assert!(
            now.1 <= before.0 + 2.01 * (before.1 - before.0),
            "{before:?} {now:?}"
        );
        // Full of tissue, it is as it was.
        let (share, before, now) = slide(120_000);
        assert_eq!((share, before), (1.0, now));
        let (share, before, now) = slide(99_000);
        assert!(share < 0.5 && (now.1 - before.1).abs() < 10.0, "{share}");
        // Statistics of an older server say nothing about tissue.
        let mut old = serde_json::to_value(ChannelStats::from_samples(t, &[1.0, 2.0])).unwrap();
        old.as_object_mut().unwrap().remove("tissue");
        assert_eq!(
            serde_json::from_value::<ChannelStats>(old).unwrap().tissue,
            1.0
        );
    }

    #[test]
    fn stats_from_the_multiplex_demo() {
        let s = crate::SyntheticSource::multiplex(4000, 3000, 256, 3);
        let stats = pollster::block_on(channel_stats(&s)).unwrap();
        assert_eq!(stats.len(), 3);
        for c in &stats {
            // Background sits at 600-800 and cells go far above it.
            assert!(c.min >= 600.0 && c.max > 5000.0, "{c:?}");
            assert!(c.count > 1000);
        }
        assert!(pollster::block_on(channel_stats(&crate::SyntheticSource::demo())).is_err());
    }

    #[test]
    fn precomputed_stats_are_used_when_they_fit() {
        struct Sent(crate::SyntheticSource, Vec<ChannelStats>);
        #[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
        #[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
        impl crate::TileSource for Sent {
            fn info(&self) -> &crate::SlideInfo {
                crate::TileSource::info(&self.0)
            }
            async fn tile(&self, _: crate::TileKey) -> crate::Result<crate::Tile> {
                panic!("read no tiles")
            }
            async fn associated(&self, _: &str) -> crate::Result<crate::Tile> {
                panic!("read no images")
            }
            async fn precomputed_stats(&self) -> Option<Vec<ChannelStats>> {
                Some(self.1.clone())
            }
        }
        let s = crate::SyntheticSource::demo_multiplex();
        let real = pollster::block_on(channel_stats(&s)).unwrap();
        let sent = Sent(crate::SyntheticSource::demo_multiplex(), real.clone());
        assert_eq!(pollster::block_on(channel_stats(&sent)).unwrap(), real);
    }

    #[test]
    fn stats_level_is_about_a_megapixel() {
        let s = crate::SyntheticSource::demo_multiplex();
        let info = crate::TileSource::info(&s);
        let l = stats_level(info);
        let lv = &info.levels[l as usize];
        assert!(lv.width * lv.height <= STATS_PIXELS);
        let finer = &info.levels[l as usize - 1];
        assert!(finer.width * finer.height > STATS_PIXELS);
    }
}
