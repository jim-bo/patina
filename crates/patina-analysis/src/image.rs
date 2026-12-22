//! Reading slide regions as float images at any resolution.

use patina_core::{PatinaError, Tile, TileData, TileFormat, TileKey, TileSource};
use pollster::block_on;

/// A float image, channels interleaved (row-major, `height * width *
/// channels` values).
#[derive(Debug, Clone, PartialEq)]
pub struct Image {
    pub width: usize,
    pub height: usize,
    pub channels: usize,
    pub data: Vec<f32>,
}

impl Image {
    pub fn new(width: usize, height: usize, channels: usize, fill: f32) -> Self {
        Self {
            width,
            height,
            channels,
            data: vec![fill; width * height * channels],
        }
    }

    #[inline]
    pub fn get(&self, x: usize, y: usize, c: usize) -> f32 {
        self.data[(y * self.width + x) * self.channels + c]
    }

    /// Keep only these channels, in this order.
    pub fn select(&self, channels: &[usize]) -> Image {
        let mut out = Image::new(self.width, self.height, channels.len(), 0.0);
        for i in 0..self.width * self.height {
            for (j, &c) in channels.iter().enumerate() {
                out.data[i * channels.len() + j] = self.data[i * self.channels + c];
            }
        }
        out
    }
}

/// Which channels a read returns.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Bands<'a> {
    /// R, G, B for brightfield; every channel for multichannel slides.
    All,
    /// These channels of a multichannel slide.
    Some(&'a [u32]),
}

/// Read a `width` x `height` image whose top-left corner is level-0 pixel
/// (`x0`, `y0`) and whose pixels each cover `downsample` level-0 pixels.
///
/// Reads the most detailed pyramid level that is not finer than needed and
/// resamples it bilinearly, as QuPath's `RegionRequest` does. Pixels
/// outside the slide are `fill`.
#[allow(clippy::too_many_arguments)]
pub fn read_region(
    source: &dyn TileSource,
    x0: f64,
    y0: f64,
    width: usize,
    height: usize,
    downsample: f64,
    bands: Bands<'_>,
    fill: f32,
) -> Result<Image, PatinaError> {
    let level = source.info().best_level_for_downsample(downsample);
    read_region_from(
        source, level, x0, y0, width, height, downsample, bands, fill,
    )
}

/// [`read_region`] from a pyramid level the caller chose.
#[allow(clippy::too_many_arguments)]
pub fn read_region_from(
    source: &dyn TileSource,
    level: u32,
    x0: f64,
    y0: f64,
    width: usize,
    height: usize,
    downsample: f64,
    bands: Bands<'_>,
    fill: f32,
) -> Result<Image, PatinaError> {
    let info = source.info();
    let lv = &info.levels[level as usize];
    let scale = downsample / lv.downsample;
    // The level-pixel box the output covers, padded by one pixel for
    // bilinear sampling.
    let lx0 = (x0 / lv.downsample).floor() as i64 - 1;
    let ly0 = (y0 / lv.downsample).floor() as i64 - 1;
    let lx1 = ((x0 / lv.downsample) + width as f64 * scale).ceil() as i64 + 1;
    let ly1 = ((y0 / lv.downsample) + height as f64 * scale).ceil() as i64 + 1;
    let (bw, bh) = ((lx1 - lx0).max(1) as usize, (ly1 - ly0).max(1) as usize);
    let channels = match bands {
        Bands::All => {
            if info.channels.is_rgb() {
                3
            } else {
                info.channels.count()
            }
        }
        Bands::Some(c) => c.len(),
    };
    let mut buf = Image::new(bw, bh, channels, fill);
    let ts = i64::from(info.tile_size.max(1));
    let (cols, rows) = info.tile_grid(level).unwrap_or((0, 0));
    let c0 = lx0.max(0) / ts;
    let r0 = ly0.max(0) / ts;
    let c1 = ((lx1 - 1).max(0) / ts).min(cols as i64 - 1);
    let r1 = ((ly1 - 1).max(0) / ts).min(rows as i64 - 1);
    for row in r0..=r1 {
        for col in c0..=c1 {
            if col < 0 || row < 0 {
                continue;
            }
            let key = TileKey::new(level, col as u64, row as u64);
            let tile = match bands {
                Bands::Some(c) if !info.channels.is_rgb() => {
                    block_on(source.tile_channels(key, c))?
                }
                _ if !info.channels.is_rgb() => {
                    let all: Vec<u32> = (0..info.channels.count() as u32).collect();
                    block_on(source.tile_channels(key, &all))?
                }
                _ => block_on(source.tile(key))?,
            };
            blit(&tile, col * ts - lx0, row * ts - ly0, &mut buf)?;
        }
    }
    // Resample: output pixel centre (ox + 0.5) maps to level position
    // x0/lds + (ox + 0.5) * scale, and level pixel centres sit at i + 0.5.
    let mut out = Image::new(width, height, channels, fill);
    let same_grid = (scale - 1.0).abs() < 1e-6
        && ((x0 / lv.downsample).fract()).abs() < 1e-6
        && ((y0 / lv.downsample).fract()).abs() < 1e-6;
    let ox = x0 / lv.downsample - lx0 as f64;
    let oy = y0 / lv.downsample - ly0 as f64;
    for y in 0..height {
        let sy = oy + (y as f64 + 0.5) * scale - 0.5;
        for x in 0..width {
            let sx = ox + (x as f64 + 0.5) * scale - 0.5;
            let o = (y * width + x) * channels;
            if same_grid {
                let (ix, iy) = (sx.round() as usize, sy.round() as usize);
                let i = (iy * bw + ix) * channels;
                out.data[o..o + channels].copy_from_slice(&buf.data[i..i + channels]);
                continue;
            }
            let (fx, fy) = (sx.floor(), sy.floor());
            let (tx, ty) = ((sx - fx) as f32, (sy - fy) as f32);
            let ix = (fx as i64).clamp(0, bw as i64 - 1) as usize;
            let iy = (fy as i64).clamp(0, bh as i64 - 1) as usize;
            let ix1 = (ix + 1).min(bw - 1);
            let iy1 = (iy + 1).min(bh - 1);
            for c in 0..channels {
                let a = buf.data[(iy * bw + ix) * channels + c];
                let b = buf.data[(iy * bw + ix1) * channels + c];
                let d = buf.data[(iy1 * bw + ix) * channels + c];
                let e = buf.data[(iy1 * bw + ix1) * channels + c];
                let top = a + (b - a) * tx;
                let bot = d + (e - d) * tx;
                out.data[o + c] = top + (bot - top) * ty;
            }
        }
    }
    Ok(out)
}

/// Copy a tile into `buf` with its top-left corner at (`dx`, `dy`).
fn blit(tile: &Tile, dx: i64, dy: i64, buf: &mut Image) -> Result<(), PatinaError> {
    let (w, h) = (tile.width as usize, tile.height as usize);
    let n = buf.channels;
    let mut put = |x: usize, y: usize, vals: &mut dyn Iterator<Item = f32>| {
        let (bx, by) = (dx + x as i64, dy + y as i64);
        if bx < 0 || by < 0 || bx >= buf.width as i64 || by >= buf.height as i64 {
            return;
        }
        let o = (by as usize * buf.width + bx as usize) * n;
        for (c, v) in vals.take(n).enumerate() {
            buf.data[o + c] = v;
        }
    };
    match &tile.data {
        TileData::Rgba8(px) => {
            for y in 0..h {
                for x in 0..w {
                    let i = (y * w + x) * 4;
                    put(x, y, &mut px[i..i + 3].iter().map(|&v| f32::from(v)));
                }
            }
        }
        TileData::Encoded { format, bytes } => {
            let fmt = match format {
                TileFormat::Jpeg => image::ImageFormat::Jpeg,
                TileFormat::Png => image::ImageFormat::Png,
            };
            let img = image::load_from_memory_with_format(bytes, fmt)
                .map_err(|e| PatinaError::Backend(format!("decode {format:?} tile: {e}")))?
                .into_rgb8();
            let (iw, ih) = (img.width() as usize, img.height() as usize);
            let raw = img.into_raw();
            for y in 0..ih.min(h.max(ih)) {
                for x in 0..iw {
                    let i = (y * iw + x) * 3;
                    put(x, y, &mut raw[i..i + 3].iter().map(|&v| f32::from(v)));
                }
            }
        }
        TileData::Channels {
            pixel_type, planes, ..
        } => {
            for y in 0..h {
                for x in 0..w {
                    let i = y * w + x;
                    put(
                        x,
                        y,
                        &mut planes.iter().map(|p| {
                            if p.len() >= (i + 1) * pixel_type.bytes() {
                                pixel_type.sample(p, i)
                            } else {
                                0.0
                            }
                        }),
                    );
                }
            }
        }
    }
    Ok(())
}

/// Percentiles `lo` and `hi` (0 to 100) of every value of `data`, as
/// numpy's `percentile` with linear interpolation.
pub fn percentiles(data: &[f32], lo: f64, hi: f64) -> (f32, f32) {
    let mut v: Vec<f32> = data.iter().copied().filter(|x| x.is_finite()).collect();
    if v.is_empty() {
        return (0.0, 1.0);
    }
    let pick = |v: &mut Vec<f32>, q: f64| -> f32 {
        let pos = q / 100.0 * (v.len() - 1) as f64;
        let i = pos.floor() as usize;
        let frac = (pos - i as f64) as f32;
        let (_, a, rest) = v.select_nth_unstable_by(i, f32::total_cmp);
        let a = *a;
        if frac == 0.0 || rest.is_empty() {
            return a;
        }
        let b = rest.iter().copied().fold(f32::INFINITY, f32::min);
        a + (b - a) * frac
    };
    let a = pick(&mut v, lo);
    let b = pick(&mut v, hi);
    (a, b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use patina_core::SyntheticSource;

    #[test]
    fn reads_at_level_and_resamples() {
        let s = SyntheticSource::multiplex(4000, 3000, 256, 3);
        let full = read_region(&s, 1000.0, 500.0, 64, 48, 1.0, Bands::All, 0.0).unwrap();
        assert_eq!((full.width, full.height, full.channels), (64, 48, 3));
        // Same values as the pixel readout at level 0.
        let tile = pollster::block_on(s.tile_channels(TileKey::new(0, 3, 1), &[0, 1, 2])).unwrap();
        if let TileData::Channels {
            pixel_type, planes, ..
        } = &tile.data
        {
            let i = (500 - 256) * 256 + (1000 - 768);
            assert_eq!(full.get(0, 0, 1), pixel_type.sample(&planes[1], i));
        }
        let one = read_region(&s, 1000.0, 500.0, 16, 12, 4.0, Bands::Some(&[2]), 0.0).unwrap();
        assert_eq!(one.channels, 1);
        // Off the slide is filled.
        let off = read_region(&s, 3990.0, 0.0, 20, 4, 1.0, Bands::All, -1.0).unwrap();
        assert_eq!(off.get(19, 0, 0), -1.0);
        assert_ne!(off.get(0, 0, 0), -1.0);
    }

    #[test]
    fn rgb_reads_three_bands() {
        let s = SyntheticSource::demo();
        let im = read_region(&s, 10_000.0, 10_000.0, 32, 32, 2.0, Bands::All, 255.0).unwrap();
        assert_eq!(im.channels, 3);
    }

    #[test]
    fn percentiles_match_numpy() {
        let v: Vec<f32> = (0..=100).map(|i| i as f32).collect();
        assert_eq!(percentiles(&v, 1.0, 99.8), (1.0, 99.8));
        let v = [3.0, 1.0, 2.0, 4.0];
        let (a, b) = percentiles(&v, 50.0, 100.0);
        assert_eq!((a, b), (2.5, 4.0));
    }
}
