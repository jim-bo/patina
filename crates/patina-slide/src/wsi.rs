//! [`TileSource`] backed by wsi-rs.

use std::path::Path;

use async_trait::async_trait;
use patina_types::{LevelInfo, PatinaError, Result, SlideInfo, Tile, TileKey, TileSource};
use wsi_rs::{CacheConfig, Slide, SlideOpenOptions, TileViewRequest, WsiError};

use crate::share::{Pool, Share};

/// Display-grid tile size. wsi-rs re-tiles to any grid, whatever the file
/// stores, so the viewer always sees square 512-pixel tiles.
pub const TILE_SIZE: u32 = 512;

/// Decoded tiles wsi-rs keeps for a slide. It keeps half as much again of
/// tiles as shown, and as much of what its readers unpack.
const TILE_CACHE_BYTES: usize = 64 << 20;
/// For all open slides together. wsi-rs takes its limit when a slide is
/// opened, so the first ones keep more than the later ones.
static POOL: Pool = Pool::new(512 << 20, 8 << 20);

/// A slide file opened with wsi-rs. Reads the first scene and series.
pub struct WsiSlide {
    slide: Slide,
    info: SlideInfo,
    /// Gaps in the scan come as zeros and are shown as glass; see
    /// [`glass_in_gaps`].
    gaps: bool,
    _share: Option<Share>,
}

fn backend(e: WsiError) -> PatinaError {
    PatinaError::Backend(e.to_string())
}

impl WsiSlide {
    pub fn open(path: &Path) -> Result<Self> {
        let share = POOL.join();
        let bytes = share.bytes().min(TILE_CACHE_BYTES) as u64;
        let cache = CacheConfig::deterministic()
            .with_shared_tile_bytes(bytes)
            .with_display_tile_bytes(bytes / 2);
        let options = SlideOpenOptions::default().with_cache_config(cache);
        let slide = Slide::open_with_options(path, options).map_err(backend)?;
        Self::from_slide(path, slide, Some(share))
    }

    /// Open with wsi-rs's tile caches turned off, so every read decodes
    /// from the file. For benchmarks; the viewer wants [`Self::open`].
    pub fn open_uncached(path: &Path) -> Result<Self> {
        let cache = CacheConfig::deterministic()
            .with_shared_tile_bytes(0)
            .with_display_tile_bytes(0);
        let options = SlideOpenOptions::default().with_cache_config(cache);
        Self::from_slide(
            path,
            Slide::open_with_options(path, options).map_err(backend)?,
            None,
        )
    }

    fn from_slide(path: &Path, slide: Slide, share: Option<Share>) -> Result<Self> {
        let ds = slide.dataset();
        let series = ds
            .scenes
            .first()
            .and_then(|s| s.series.first())
            .ok_or_else(|| PatinaError::Unsupported("slide has no image series".into()))?;
        let levels: Vec<LevelInfo> = series
            .levels
            .iter()
            .map(|l| LevelInfo {
                width: l.dimensions.0,
                height: l.dimensions.1,
                downsample: l.downsample,
            })
            .collect();
        if levels.is_empty() {
            return Err(PatinaError::Unsupported(
                "slide has no pyramid levels".into(),
            ));
        }
        let mpp = ds
            .properties
            .get("openslide.mpp-x")
            .and_then(|v| v.trim().parse::<f64>().ok())
            .filter(|v| v.is_finite() && *v > 0.0)
            .filter(|&v| crate::tiff::fits_glass(v, levels[0].width));
        let vendor = ds.properties.get("openslide.vendor").map(str::to_owned);
        let mut associated: Vec<String> = ds.associated_images.keys().cloned().collect();
        associated.sort();
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());
        let info = SlideInfo {
            name,
            levels,
            tile_size: TILE_SIZE,
            microns_per_pixel: mpp,
            vendor,
            associated,
            // wsi-rs hands back display RGB. Reading OME-TIFF channels as
            // separate planes is part of the multiplex phase.
            channels: patina_types::Channels::Rgb,
        };
        let mut this = Self {
            slide,
            info,
            gaps: false,
            _share: share,
        };
        // A slide on black glass keeps its black.
        this.gaps = this.info.vendor.as_deref() == Some("zeiss") && this.is_bright();
        Ok(this)
    }

    /// Whether the smallest level is mostly light, its gaps left out.
    fn is_bright(&self) -> bool {
        let level = self.info.levels.len() as u32 - 1;
        let Ok(tile) = self.read_tile(TileKey::new(level, 0, 0)) else {
            return false;
        };
        let patina_types::TileData::Rgba8(px) = &tile.data else {
            return false;
        };
        let (mut light, mut all) = (0usize, 0usize);
        for p in px.as_chunks::<4>().0.iter().filter(|p| !is_gap(p)) {
            all += 1;
            light += usize::from(p[..3].iter().all(|&v| v > 100));
        }
        light * 2 > all
    }

    /// Read a tile synchronously. The async trait method calls this.
    pub fn read_tile(&self, key: TileKey) -> Result<Tile> {
        self.info.check_key(key)?;
        let (_, _, w, h) = self
            .info
            .tile_bounds(key)
            .ok_or(PatinaError::TileOutOfRange {
                level: key.level,
                col: key.col,
                row: key.row,
            })?;
        let req = TileViewRequest::new(
            0usize,
            0usize,
            key.level,
            key.col as i64,
            key.row as i64,
            TILE_SIZE,
            TILE_SIZE,
        );
        let rgba = self
            .slide
            .read_display_tile(&req)
            .map_err(backend)?
            .into_rgba()
            .map_err(backend)?;
        let (tw, th) = rgba.dimensions();
        let mut raw = rgba.into_raw();
        if self.gaps {
            glass_in_gaps(&mut raw);
        }
        if (tw, th) == (w, h) {
            return Ok(Tile::rgba(w, h, raw));
        }
        // Edge tiles may come back padded to the full grid size; crop them to
        // the part inside the level.
        let (cw, ch) = (w.min(tw), h.min(th));
        let mut out = Vec::with_capacity(cw as usize * ch as usize * 4);
        for row in 0..ch as usize {
            let start = row * tw as usize * 4;
            out.extend_from_slice(&raw[start..start + cw as usize * 4]);
        }
        Ok(Tile::rgba(cw, ch, out))
    }
}

#[async_trait]
impl TileSource for WsiSlide {
    fn info(&self) -> &SlideInfo {
        &self.info
    }

    async fn tile(&self, key: TileKey) -> Result<Tile> {
        self.read_tile(key)
    }

    async fn associated(&self, name: &str) -> Result<Tile> {
        let img = self.slide.read_associated(name).map_err(backend)?;
        // Zeiss keeps a CZI's label and macro in 16 bits per colour, of
        // which the camera fills 12 or 14.
        let img = if let wsi_rs::CpuTileData::U16(v) = img.data() {
            let brightest = v.iter().copied().max().unwrap_or(0);
            let whole = wsi_rs::DisplayWindow::new(0.0, f64::from(white(brightest)));
            let whole = whole.map_err(backend)?;
            img.to_rgba_windowed(&whole).map_err(backend)?
        } else {
            img.into_rgba().map_err(backend)?
        };
        let (w, h) = img.dimensions();
        Ok(Tile::rgba(w, h, img.into_raw()))
    }
}

/// A pixel the scan has nothing for: wsi-rs gives zeros. A camera's black is
/// never quite that.
fn is_gap(p: &[u8; 4]) -> bool {
    p[..3] == [0, 0, 0]
}

/// A Zeiss scanner leaves out glass without tissue. Show it white, not as
/// black shapes that look like pen or a fold (RGBA pixels).
fn glass_in_gaps(rgba: &mut [u8]) {
    for p in rgba.as_chunks_mut::<4>().0 {
        if is_gap(p) {
            *p = [255; 4];
        }
    }
}

/// The value shown as white for a picture whose brightest value is this: the
/// top of the smallest whole number of bits that holds it.
fn white(brightest: u16) -> u32 {
    (u32::from(brightest.max(255)) + 1).next_power_of_two() - 1
}

#[cfg(test)]
mod tests {
    #[test]
    fn gaps_in_a_scan_are_glass_and_dark_pixels_stay() {
        let mut px = [0, 0, 0, 255, 1, 0, 0, 255, 200, 180, 190, 255];
        super::glass_in_gaps(&mut px);
        assert_eq!(px, [255, 255, 255, 255, 1, 0, 0, 255, 200, 180, 190, 255]);
    }

    #[test]
    fn white_is_the_top_of_the_cameras_range() {
        assert_eq!(super::white(3600), 4095);
        assert_eq!(super::white(9000), 16383);
        assert_eq!(super::white(u16::MAX), 65535);
        assert_eq!(super::white(0), 255);
    }
}
