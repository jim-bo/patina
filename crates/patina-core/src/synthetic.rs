//! A generated slide, so the viewer, tests and a future browser demo can run
//! without a slide file.

use async_trait::async_trait;

use crate::{
    ChannelInfo, Channels, LevelInfo, PatinaError, PixelType, Result, SlideInfo, Tile, TileData,
    TileKey, TileSource,
};

/// A procedurally drawn slide: H&E-like RGB, or a 16-bit multiplexed
/// fluorescence image with one channel per marker.
///
/// Every pixel is computed from its level-0 position, so all levels show the
/// same picture and zooming looks continuous.
pub struct SyntheticSource {
    info: SlideInfo,
    /// Level-0 pixel `p` shows the picture at `warp(p)`: a known
    /// misalignment, for testing registration.
    warp: Option<crate::transform::Affine>,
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
                channels: Channels::Rgb,
            },
            warp: None,
        }
    }

    /// Marker names of the multiplex demo, in channel order.
    pub const MARKERS: [(&'static str, f64); 8] = [
        ("DAPI", 461.0),
        ("CD3", 520.0),
        ("CD8", 570.0),
        ("CD20", 620.0),
        ("PanCK", 670.0),
        ("CD68", 780.0),
        ("Ki67", 720.0),
        ("SMA", 750.0),
    ];

    /// A 16-bit multiplexed fluorescence slide with the first `n` of
    /// [`SyntheticSource::MARKERS`] (up to 8; more channels repeat them with
    /// a suffix), for testing multichannel paths without a file.
    pub fn multiplex(width: u64, height: u64, tile_size: u32, n: usize) -> Self {
        let mut s = Self::new(width, height, tile_size);
        s.info.name = format!("Synthetic multiplex ({n} channels)");
        s.info.channels = Channels::Multi {
            pixel_type: PixelType::U16,
            channels: (0..n)
                .map(|i| {
                    let (name, nm) = Self::MARKERS[i % Self::MARKERS.len()];
                    ChannelInfo {
                        name: if i < Self::MARKERS.len() {
                            name.to_owned()
                        } else {
                            format!("{name}-{}", i / Self::MARKERS.len() + 1)
                        },
                        emission_nm: Some(nm),
                        ..Default::default()
                    }
                })
                .collect(),
        };
        s
    }

    /// The multiplex demo: 60,000 x 40,000 pixels, 6 channels.
    pub fn demo_multiplex() -> Self {
        Self::multiplex(60_000, 40_000, 512, 6)
    }

    /// Render some channels of a multiplex tile as little-endian u16 planes.
    pub fn render_channels(&self, key: TileKey, channels: &[u32]) -> Result<Tile> {
        let n = self.info.channels.count() as u32;
        if self.info.channels.is_rgb() {
            return Err(PatinaError::Unsupported(
                "RGB slide has no channel planes".into(),
            ));
        }
        if let Some(c) = channels.iter().find(|c| **c >= n) {
            return Err(PatinaError::NotFound(format!("channel {c}")));
        }
        self.info.check_key(key)?;
        let (x0, y0, w, h) = self.bounds(key)?;
        let ds = self.info.levels[key.level as usize].downsample;
        let mut planes = vec![Vec::with_capacity(w as usize * h as usize * 2); channels.len()];
        for j in 0..h {
            for i in 0..w {
                let gx = (x0 + u64::from(i)) as f64 * ds;
                let gy = (y0 + u64::from(j)) as f64 * ds;
                let (gx, gy) = self.position(gx, gy);
                for (plane, &c) in planes.iter_mut().zip(channels) {
                    plane.extend_from_slice(&marker(gx, gy, ds, c).to_le_bytes());
                }
            }
        }
        Ok(Tile {
            width: w,
            height: h,
            data: TileData::Channels {
                pixel_type: PixelType::U16,
                channels: channels.to_vec(),
                planes,
            },
        })
    }

    fn bounds(&self, key: TileKey) -> Result<(u64, u64, u32, u32)> {
        self.info
            .tile_bounds(key)
            .ok_or(PatinaError::TileOutOfRange {
                level: key.level,
                col: key.col,
                row: key.row,
            })
    }

    /// The default demo slide: 120,000 x 80,000 pixels, 512-pixel tiles.
    pub fn demo() -> Self {
        Self::new(120_000, 80_000, 512)
    }

    /// How [`SyntheticSource::demo_moved`] is misaligned: its level-0
    /// pixel `p` shows the demo slide's `apply(DEMO_MOVED, p)`, so this is
    /// also the true registration from it (moving) onto the demo (fixed).
    pub const DEMO_MOVED: crate::transform::Affine = [
        0.996_194_698_091_745_5,
        -0.087_155_742_747_658_17,
        6_000.0,
        0.087_155_742_747_658_17,
        0.996_194_698_091_745_5,
        -3_000.0,
    ];

    /// The demo slide rotated by 5 degrees and shifted, as if scanned again
    /// from a neighbouring section: a pair for trying registration and
    /// synced panes without slide files.
    pub fn demo_moved() -> Self {
        let mut s = Self::demo();
        s.info.name = "Synthetic slide (moved)".to_owned();
        s.warp = Some(Self::DEMO_MOVED);
        s
    }

    fn position(&self, gx: f64, gy: f64) -> (f64, f64) {
        match &self.warp {
            Some(m) => (m[0] * gx + m[1] * gy + m[2], m[3] * gx + m[4] * gy + m[5]),
            None => (gx, gy),
        }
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
                let (gx, gy) = self.position(gx, gy);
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

/// 16-bit intensity of marker channel `c` at level-0 position (`x`, `y`).
/// Cells sit on the same jittered grid as the RGB demo's nuclei; channel 0 is
/// a nuclear stain, the others mark a hashed subset of cells, some on the
/// membrane and some in the cytoplasm.
fn marker(x: f64, y: f64, ds: f64, c: u32) -> u16 {
    let tissue = (x / 9000.0).sin() * (y / 7000.0).cos() + ((x + 2.0 * y) / 23000.0).sin() * 0.8;
    let background =
        600.0 + 200.0 * f64::from(hash(x as i64 / 7, y as i64 / 7 + i64::from(c)) & 0xff) / 255.0;
    if tissue <= 0.25 {
        return background as u16;
    }
    let cell = 60.0;
    let (cx, cy) = ((x / cell).floor() as i64, (y / cell).floor() as i64);
    let hsh = hash(cx, cy);
    if hsh.is_multiple_of(3) {
        return (background * 1.5) as u16;
    }
    let ox = (cx as f64 + 0.25 + 0.5 * f64::from(hsh & 0xff) / 255.0) * cell;
    let oy = (cy as f64 + 0.25 + 0.5 * f64::from((hsh >> 8) & 0xff) / 255.0) * cell;
    let r = 9.0 + f64::from((hsh >> 16) & 0x7);
    let d = ((x - ox).powi(2) + (y - oy).powi(2)).sqrt();
    let soft = |edge: f64| ((edge) / ds.max(1.0)).clamp(0.0, 1.0);
    let v = if c == 0 {
        if ds > 4.0 { 0.3 } else { soft(r - d) }
    } else {
        // Each marker is on in about a quarter of cells.
        let on = hash(cx + i64::from(c) * 7919, cy - i64::from(c) * 104_729).is_multiple_of(4);
        if !on {
            0.0
        } else if ds > 4.0 {
            0.2
        } else if c % 2 == 1 {
            // Membrane: a ring just outside the nucleus.
            soft(2.5 - (d - r - 4.0).abs())
        } else {
            // Cytoplasm: a disc around the nucleus.
            soft(r + 7.0 - d) * 0.8
        }
    };
    (background * 1.5 + v * 40_000.0).min(65_535.0) as u16
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl TileSource for SyntheticSource {
    fn info(&self) -> &SlideInfo {
        &self.info
    }

    async fn tile(&self, key: TileKey) -> Result<Tile> {
        if self.info.channels.is_rgb() {
            self.render(key)
        } else {
            let all: Vec<u32> = (0..self.info.channels.count() as u32).collect();
            self.render_channels(key, &all)
        }
    }

    async fn tile_channels(&self, key: TileKey, channels: &[u32]) -> Result<Tile> {
        if self.info.channels.is_rgb() {
            self.render(key)
        } else {
            self.render_channels(key, channels)
        }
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
    fn multiplex_reads_only_requested_channels() {
        let s = SyntheticSource::multiplex(2000, 2000, 256, 10);
        assert_eq!(s.info().channels.count(), 10);
        let t = pollster::block_on(s.tile_channels(TileKey::new(0, 1, 1), &[0, 4])).unwrap();
        let TileData::Channels {
            pixel_type,
            channels,
            planes,
        } = &t.data
        else {
            panic!("expected planes");
        };
        assert_eq!(
            (*pixel_type, channels.as_slice()),
            (PixelType::U16, &[0u32, 4][..])
        );
        assert_eq!(planes.len(), 2);
        assert_eq!(planes[0].len(), 256 * 256 * 2);
        // Nuclei make channel 0 vary.
        assert!(planes[0].chunks(2).any(|p| p != &planes[0][..2]));
        assert!(pollster::block_on(s.tile_channels(TileKey::new(0, 0, 0), &[10])).is_err());
    }

    #[test]
    fn edge_tiles_are_clipped() {
        let s = SyntheticSource::new(1000, 700, 512);
        let t = pollster::block_on(s.tile(TileKey::new(0, 1, 1))).unwrap();
        assert_eq!((t.width, t.height), (488, 188));
        assert!(pollster::block_on(s.tile(TileKey::new(0, 2, 0))).is_err());
    }
}
