//! The [`TileSource`] trait: where slide pixels come from.

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use std::sync::Arc;

use crate::{CacheStats, ChannelStats, Channels, MaybeSendSync, PatinaError, PixelType, Result};

/// One level of a slide's resolution pyramid.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct LevelInfo {
    /// Width of this level in its own pixels.
    pub width: u64,
    /// Height of this level in its own pixels.
    pub height: u64,
    /// How much smaller this level is than level 0 (1.0 for level 0).
    pub downsample: f64,
}

/// What a viewer needs to know about a slide before it asks for tiles.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SlideInfo {
    /// A short display name, usually the file name.
    pub name: String,
    /// Pyramid levels, from full resolution (index 0) downwards.
    pub levels: Vec<LevelInfo>,
    /// Edge length in pixels of the square tile grid used by [`TileSource::tile`].
    /// Edge tiles may be smaller.
    pub tile_size: u32,
    /// Microns per pixel at level 0, when the scanner recorded it.
    pub microns_per_pixel: Option<f64>,
    /// Scanner vendor, when known.
    pub vendor: Option<String>,
    /// Names of associated images, such as `label`, `macro` and `thumbnail`.
    pub associated: Vec<String>,
    /// RGB brightfield, or N intensity channels with their pixel type and
    /// names. Older JSON without this field reads as RGB.
    #[serde(default)]
    pub channels: Channels,
}

impl SlideInfo {
    /// Width of level 0.
    pub fn width(&self) -> u64 {
        self.levels.first().map_or(0, |l| l.width)
    }

    /// Height of level 0.
    pub fn height(&self) -> u64 {
        self.levels.first().map_or(0, |l| l.height)
    }

    /// Number of tile columns and rows at `level`.
    pub fn tile_grid(&self, level: u32) -> Option<(u64, u64)> {
        let l = self.levels.get(level as usize)?;
        let ts = u64::from(self.tile_size.max(1));
        Some((l.width.div_ceil(ts), l.height.div_ceil(ts)))
    }

    /// The level to draw when each screen pixel covers `downsample` level-0
    /// pixels: the most detailed level that is not finer than needed.
    /// Same rule as OpenSlide's `get_best_level_for_downsample`.
    pub fn best_level_for_downsample(&self, downsample: f64) -> u32 {
        let mut best = 0;
        for (i, l) in self.levels.iter().enumerate() {
            // Small tolerance so a level at exactly the target wins.
            if l.downsample <= downsample * 1.0001 {
                best = i as u32;
            }
        }
        best
    }

    /// Index of the smallest level.
    pub fn coarsest_level(&self) -> u32 {
        self.levels.len().saturating_sub(1) as u32
    }

    /// Check that a tile key is inside the grid.
    pub fn check_key(&self, key: TileKey) -> Result<()> {
        match self.tile_grid(key.level) {
            Some((cols, rows)) if key.col < cols && key.row < rows => Ok(()),
            _ => Err(PatinaError::TileOutOfRange {
                level: key.level,
                col: key.col,
                row: key.row,
            }),
        }
    }

    /// The region of `level`, in that level's pixels, that a tile covers:
    /// `(x, y, width, height)`. Edge tiles are clipped to the level.
    pub fn tile_bounds(&self, key: TileKey) -> Option<(u64, u64, u32, u32)> {
        let l = self.levels.get(key.level as usize)?;
        let ts = u64::from(self.tile_size);
        let x = key.col * ts;
        let y = key.row * ts;
        if x >= l.width || y >= l.height {
            return None;
        }
        let w = (l.width - x).min(ts) as u32;
        let h = (l.height - y).min(ts) as u32;
        Some((x, y, w, h))
    }
}

/// Address of one tile in a slide's regular grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct TileKey {
    pub level: u32,
    pub col: u64,
    pub row: u64,
}

impl TileKey {
    pub const fn new(level: u32, col: u64, row: u64) -> Self {
        Self { level, col, row }
    }
}

/// How a tile's encoded bytes are compressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TileFormat {
    Jpeg,
    Png,
}

/// Tile pixels, either decoded or still encoded.
///
/// Sources may hand back encoded bytes so a server can pass them through
/// without re-encoding and a cache can hold the smaller form. The viewer
/// decodes them on a worker thread.
#[derive(Debug, Clone, PartialEq)]
pub enum TileData {
    /// 8-bit RGBA, row-major, `width * height * 4` bytes.
    Rgba8(Vec<u8>),
    /// A complete encoded image.
    Encoded { format: TileFormat, bytes: Vec<u8> },
    /// Separate intensity planes for multichannel slides. `planes[i]` holds
    /// channel `channels[i]`: `width * height` samples of `pixel_type`,
    /// little-endian, row-major.
    Channels {
        pixel_type: PixelType,
        channels: Vec<u32>,
        planes: Vec<Vec<u8>>,
    },
}

/// One tile as returned by a [`TileSource`].
#[derive(Debug, Clone, PartialEq)]
pub struct Tile {
    pub width: u32,
    pub height: u32,
    pub data: TileData,
}

impl Tile {
    /// A decoded RGBA tile. Panics in debug builds if the buffer has the
    /// wrong length.
    pub fn rgba(width: u32, height: u32, pixels: Vec<u8>) -> Self {
        debug_assert_eq!(pixels.len(), width as usize * height as usize * 4);
        Self {
            width,
            height,
            data: TileData::Rgba8(pixels),
        }
    }
}

/// A source of slide tiles.
///
/// Implementations: a local file through wsi-rs (`patina-slide`), and later
/// an HTTP client for the Patina server and an OME-Zarr reader. The viewer,
/// tile cache and analysis code only ever see this trait.
///
/// The methods are async so a remote source fits without changing callers.
/// A local source may simply do its blocking work inside the future; the
/// desktop app always polls these futures on worker threads.
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
pub trait TileSource: MaybeSendSync {
    /// Slide dimensions, levels and metadata. Cheap; called often.
    fn info(&self) -> &SlideInfo;

    /// Read one tile of the regular grid described by [`SlideInfo::tile_size`].
    async fn tile(&self, key: TileKey) -> Result<Tile>;

    /// Read only some channels of a tile. Multiplexed slides can have 60 or
    /// more channels, and a viewer shows a few at a time, so sources that
    /// store channels separately should override this. The default reads the
    /// whole tile and keeps the requested planes; RGB tiles come back whole.
    async fn tile_channels(&self, key: TileKey, channels: &[u32]) -> Result<Tile> {
        let mut tile = self.tile(key).await?;
        if let TileData::Channels {
            channels: have,
            planes,
            ..
        } = &mut tile.data
        {
            let mut kept_c = Vec::new();
            let mut kept_p = Vec::new();
            for want in channels {
                let i = have
                    .iter()
                    .position(|c| c == want)
                    .ok_or_else(|| PatinaError::NotFound(format!("channel {want}")))?;
                kept_c.push(*want);
                kept_p.push(std::mem::take(&mut planes[i]));
            }
            *have = kept_c;
            *planes = kept_p;
        }
        Ok(tile)
    }

    /// Read an associated image such as `label` or `macro`.
    async fn associated(&self, name: &str) -> Result<Tile>;

    /// Statistics of the tile cache in front of this source, if it has one.
    fn cache_stats(&self) -> Option<CacheStats> {
        None
    }

    /// Where an encoded RGB tile can be fetched over HTTP, for sources that
    /// live on a server. The browser build fetches these asynchronously
    /// (and lets the browser cache them) instead of polling [`Self::tile`].
    /// For multichannel slides the URL asks for `channels` only, as
    /// [`Self::tile_channels`] would; RGB slides ignore them.
    fn tile_url(&self, _key: TileKey, _channels: &[u32]) -> Option<String> {
        None
    }

    /// Channel statistics worked out ahead of time, such as a server's
    /// `/stats` answer, so a viewer need not read a whole pyramid level of
    /// raw pixels to set its ranges. `None` (the default) means
    /// [`crate::channel_stats`] reads them from the tiles.
    async fn precomputed_stats(&self) -> Option<Vec<ChannelStats>> {
        None
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl<T: TileSource + ?Sized> TileSource for Arc<T> {
    fn info(&self) -> &SlideInfo {
        (**self).info()
    }

    async fn tile(&self, key: TileKey) -> Result<Tile> {
        (**self).tile(key).await
    }

    async fn tile_channels(&self, key: TileKey, channels: &[u32]) -> Result<Tile> {
        (**self).tile_channels(key, channels).await
    }

    async fn associated(&self, name: &str) -> Result<Tile> {
        (**self).associated(name).await
    }

    fn cache_stats(&self) -> Option<CacheStats> {
        (**self).cache_stats()
    }

    fn tile_url(&self, key: TileKey, channels: &[u32]) -> Option<String> {
        (**self).tile_url(key, channels)
    }

    async fn precomputed_stats(&self) -> Option<Vec<ChannelStats>> {
        (**self).precomputed_stats().await
    }
}

/// Another source's tiles with different details, such as the channel
/// names and pixel size a project records for a slide. Analysis runs on
/// this, so measurement names match the names the viewer shows.
pub struct WithInfo {
    inner: Arc<dyn TileSource>,
    info: SlideInfo,
}

impl WithInfo {
    pub fn new(inner: Arc<dyn TileSource>, info: SlideInfo) -> Self {
        Self { inner, info }
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl TileSource for WithInfo {
    fn info(&self) -> &SlideInfo {
        &self.info
    }

    async fn tile(&self, key: TileKey) -> Result<Tile> {
        self.inner.tile(key).await
    }

    async fn tile_channels(&self, key: TileKey, channels: &[u32]) -> Result<Tile> {
        self.inner.tile_channels(key, channels).await
    }

    async fn associated(&self, name: &str) -> Result<Tile> {
        self.inner.associated(name).await
    }

    fn cache_stats(&self) -> Option<CacheStats> {
        self.inner.cache_stats()
    }

    fn tile_url(&self, key: TileKey, channels: &[u32]) -> Option<String> {
        self.inner.tile_url(key, channels)
    }

    async fn precomputed_stats(&self) -> Option<Vec<ChannelStats>> {
        self.inner.precomputed_stats().await
    }
}
