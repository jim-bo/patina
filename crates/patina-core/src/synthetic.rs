//! A generated slide, so the viewer, tests and a future browser demo can run
//! without a slide file.

use async_trait::async_trait;

use crate::{LevelInfo, PatinaError, Result, SlideInfo, Tile, TileKey, TileSource};

/// A procedurally drawn slide with H&E-like colours.
///
/// Every pixel is computed from its level-0 position, so all levels show the
/// same picture and zooming looks continuous.
pub struct SyntheticSource {
    info: SlideInfo,
}

impl SyntheticSource {
    /// A slide `width` x `height` pixels at level 0, with levels every 4x
    /// down to about one tile.
    pub fn new(width: u64, height: u64, tile_size: u32) -> Self {
        let mut levels = Vec::new();
        let mut ds = 1.0f64;
        loop {
            let w = ((width as f64) / ds).ceil() as u64;
            let h = ((height as f64) / ds).ceil() as u64;
            levels.push(LevelInfo {
                width: w,
                height: h,
                downsample: ds,
            });
            if w <= u64::from(tile_size) && h <= u64::from(tile_size) {
                break;
            }
            ds *= 4.0;
        }
        Self {
            info: SlideInfo {
                name: "Synthetic slide".to_owned(),
                levels,
                tile_size,
                microns_per_pixel: Some(0.25),
                vendor: Some("patina-synthetic".to_owned()),
                associated: Vec::new(),
            },
        }
    }

    /// The default demo slide: 120,000 x 80,000 pixels, 512-pixel tiles.
    pub fn demo() -> Self {
        Self::new(120_000, 80_000, 512)
    }

    /// Render a tile synchronously.
    pub fn render(&self, key: TileKey) -> Result<Tile> {
        self.info.check_key(key)?;
        let (x0, y0, w, h) = self
            .info
            .tile_bounds(key)
            .ok_or(PatinaError::TileOutOfRange {
                level: key.level,
                col: key.col,
                row: key.row,
            })?;
        let ds = self.info.levels[key.level as usize].downsample;
        let mut px = Vec::with_capacity(w as usize * h as usize * 4);
        for j in 0..h {
            for i in 0..w {
                let gx = (x0 + u64::from(i)) as f64 * ds;
                let gy = (y0 + u64::from(j)) as f64 * ds;
                px.extend_from_slice(&pixel(gx, gy, ds));
            }
        }
        Ok(Tile::rgba(w, h, px))
    }
}

fn hash(a: i64, b: i64) -> u32 {
    let mut x = (a as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (b as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F);
    x ^= x >> 31;
    x = x.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    (x >> 32) as u32
}

/// Colour at level-0 position (`x`, `y`), drawn for a pixel covering `ds`
/// level-0 pixels.
fn pixel(x: f64, y: f64, ds: f64) -> [u8; 4] {
    // Large tissue blobs.
    let t = (x / 9000.0).sin() * (y / 7000.0).cos() + ((x + 2.0 * y) / 23000.0).sin() * 0.8;
    let mut c = [244.0f64, 242.0, 246.0];
    if t > 0.25 {
        // Eosin-pink stroma, darker towards the middle of a blob.
        let k = ((t - 0.25) * 1.5).min(1.0);
        c = [240.0 - 40.0 * k, 190.0 - 70.0 * k, 215.0 - 35.0 * k];
        // Haematoxylin-purple nuclei on a jittered 60-pixel grid. Fade them
        // when zoomed far out so coarse levels average sensibly.
        let cell = 60.0;
        let (cx, cy) = ((x / cell).floor() as i64, (y / cell).floor() as i64);
        let hsh = hash(cx, cy);
        if !hsh.is_multiple_of(3) {
            let ox = (cx as f64 + 0.25 + 0.5 * f64::from(hsh & 0xff) / 255.0) * cell;
            let oy = (cy as f64 + 0.25 + 0.5 * f64::from((hsh >> 8) & 0xff) / 255.0) * cell;
            let r = 9.0 + f64::from((hsh >> 16) & 0x7);
            let d = ((x - ox).powi(2) + (y - oy).powi(2)).sqrt();
            let cover = if ds <= 4.0 {
                ((r - d) / ds.max(1.0)).clamp(0.0, 1.0)
            } else {
                // About a quarter of each cell is nucleus.
                0.25
            };
            let n = [95.0, 60.0, 150.0];
            for i in 0..3 {
                c[i] = c[i] * (1.0 - cover) + n[i] * cover;
            }
        }
    }
    // A faint 10,000-pixel grid so panning is easy to follow.
    let line = 10_000.0;
    let width = (2.0 * ds).max(4.0);
    if x % line < width || y % line < width {
        c = [c[0] * 0.8, c[1] * 0.8, c[2] * 0.85];
    }
    [c[0] as u8, c[1] as u8, c[2] as u8, 255]
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl TileSource for SyntheticSource {
    fn info(&self) -> &SlideInfo {
        &self.info
    }

    async fn tile(&self, key: TileKey) -> Result<Tile> {
        self.render(key)
    }

    async fn associated(&self, name: &str) -> Result<Tile> {
        Err(PatinaError::NotFound(format!("associated image {name}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pyramid_ends_at_one_tile() {
        let s = SyntheticSource::new(10_000, 6_000, 256);
        let info = s.info();
        assert_eq!(info.levels[0].width, 10_000);
        let last = info.levels.last().unwrap();
        assert!(last.width <= 256 && last.height <= 256);
        assert_eq!(info.tile_grid(0), Some((40, 24)));
    }

    #[test]
    fn edge_tiles_are_clipped() {
        let s = SyntheticSource::new(1000, 700, 512);
        let t = pollster::block_on(s.tile(TileKey::new(0, 1, 1))).unwrap();
        assert_eq!((t.width, t.height), (488, 188));
        assert!(pollster::block_on(s.tile(TileKey::new(0, 2, 0))).is_err());
    }
}
