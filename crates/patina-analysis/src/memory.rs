//! A slide held in memory: one image, one level. For tests, the parity
//! check against Python and running detection on plain image files.

use async_trait::async_trait;
use patina_core::{
    ChannelInfo, Channels, LevelInfo, PatinaError, PixelType, SlideInfo, Tile, TileData, TileKey,
    TileSource,
};

/// One image as a single-level slide with 256-pixel tiles.
pub struct MemorySource {
    info: SlideInfo,
    /// RGB: 3 bytes per pixel. Channels: one `f32` plane per channel.
    rgb: Vec<u8>,
    planes: Vec<Vec<f32>>,
}

const TILE: u32 = 256;

impl MemorySource {
    /// An 8-bit RGB image, 3 bytes per pixel.
    pub fn rgb(width: u32, height: u32, rgb: Vec<u8>, microns_per_pixel: Option<f64>) -> Self {
        assert_eq!(rgb.len(), width as usize * height as usize * 3);
        Self {
            info: info(width, height, microns_per_pixel, Channels::Rgb),
            rgb,
            planes: Vec::new(),
        }
    }

    /// Float channels, one plane of `width * height` values each.
    pub fn channels(
        width: u32,
        height: u32,
        planes: Vec<(String, Vec<f32>)>,
        microns_per_pixel: Option<f64>,
    ) -> Self {
        let channels = Channels::Multi {
            pixel_type: PixelType::F32,
            channels: planes
                .iter()
                .map(|(n, _)| ChannelInfo {
                    name: n.clone(),
                    emission_nm: None,
                    excitation_nm: None,
                    color: None,
                })
                .collect(),
        };
        Self {
            info: info(width, height, microns_per_pixel, channels),
            rgb: Vec::new(),
            planes: planes.into_iter().map(|(_, p)| p).collect(),
        }
    }

    /// Read an image file (PNG, JPEG) as RGB.
    pub fn open_rgb(
        path: &std::path::Path,
        microns_per_pixel: Option<f64>,
    ) -> Result<Self, String> {
        let img = image::open(path)
            .map_err(|e| format!("{}: {e}", path.display()))?
            .into_rgb8();
        let (w, h) = (img.width(), img.height());
        Ok(Self::rgb(w, h, img.into_raw(), microns_per_pixel))
    }
}

fn info(width: u32, height: u32, mpp: Option<f64>, channels: Channels) -> SlideInfo {
    SlideInfo {
        name: "memory".into(),
        levels: vec![LevelInfo {
            width: u64::from(width),
            height: u64::from(height),
            downsample: 1.0,
        }],
        tile_size: TILE,
        microns_per_pixel: mpp,
        vendor: None,
        associated: Vec::new(),
        channels,
    }
}

#[async_trait]
impl TileSource for MemorySource {
    fn info(&self) -> &SlideInfo {
        &self.info
    }

    async fn tile(&self, key: TileKey) -> patina_core::Result<Tile> {
        let all: Vec<u32> = (0..self.planes.len() as u32).collect();
        self.tile_channels(key, &all).await
    }

    async fn tile_channels(&self, key: TileKey, channels: &[u32]) -> patina_core::Result<Tile> {
        self.info.check_key(key)?;
        let (x, y, w, h) = self
            .info
            .tile_bounds(key)
            .ok_or(PatinaError::TileOutOfRange {
                level: key.level,
                col: key.col,
                row: key.row,
            })?;
        let iw = self.info.width() as usize;
        let (x, y, w, h) = (x as usize, y as usize, w as usize, h as usize);
        if self.info.channels.is_rgb() {
            let mut px = Vec::with_capacity(w * h * 4);
            for r in y..y + h {
                for c in x..x + w {
                    let i = (r * iw + c) * 3;
                    px.extend_from_slice(&self.rgb[i..i + 3]);
                    px.push(255);
                }
            }
            return Ok(Tile::rgba(w as u32, h as u32, px));
        }
        let mut planes = Vec::new();
        for &ch in channels {
            let src = self
                .planes
                .get(ch as usize)
                .ok_or_else(|| PatinaError::NotFound(format!("channel {ch}")))?;
            let mut p = Vec::with_capacity(w * h * 4);
            for r in y..y + h {
                for c in x..x + w {
                    p.extend_from_slice(&src[r * iw + c].to_le_bytes());
                }
            }
            planes.push(p);
        }
        Ok(Tile {
            width: w as u32,
            height: h as u32,
            data: TileData::Channels {
                pixel_type: PixelType::F32,
                channels: channels.to_vec(),
                planes,
            },
        })
    }

    async fn associated(&self, name: &str) -> patina_core::Result<Tile> {
        Err(PatinaError::NotFound(name.to_owned()))
    }
}
