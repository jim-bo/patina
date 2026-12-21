//! Raw pixel values under the cursor, per channel, as in OMERO.iviewer's
//! intensity readout.

use patina_core::{Tile, TileData, TileKey, TileSource};

use crate::decode::decode;
use crate::loader::block_on;

/// What the status bar shows for the pixel under the cursor.
#[derive(Debug, Clone, PartialEq)]
pub struct Readout {
    /// Level-0 pixel position.
    pub x: u64,
    pub y: u64,
    /// The pyramid level the values were read from.
    pub level: u32,
    /// One value per channel; R, G, B for RGB slides. `None` while the tile
    /// is loading.
    pub values: Option<Vec<f32>>,
}

/// The tile holding level-0 pixel (`x`, `y`) at `level`, and the pixel's
/// column and row inside it. `None` outside the slide.
pub fn locate(source: &dyn TileSource, level: u32, x: f64, y: f64) -> Option<(TileKey, u32, u32)> {
    let info = source.info();
    let lv = info.levels.get(level as usize)?;
    if x < 0.0 || y < 0.0 {
        return None;
    }
    let (lx, ly) = ((x / lv.downsample) as u64, (y / lv.downsample) as u64);
    if lx >= lv.width || ly >= lv.height {
        return None;
    }
    let ts = u64::from(info.tile_size);
    let key = TileKey::new(level, lx / ts, ly / ts);
    Some((key, (lx % ts) as u32, (ly % ts) as u32))
}

/// Read a tile with every channel, decoding JPEG and PNG tiles to RGBA.
pub fn read_raw(source: &dyn TileSource, key: TileKey) -> Result<Tile, String> {
    block_on(read_raw_async(source, key))
}

/// [`read_raw`] as a future: in the browser its read is a `fetch`, so the
/// page keeps drawing while a full-resolution tile (megabytes for a
/// multiplex image) comes in.
pub async fn read_raw_async(source: &dyn TileSource, key: TileKey) -> Result<Tile, String> {
    let info = source.info();
    let tile = if info.channels.is_rgb() {
        source.tile(key).await
    } else {
        let all: Vec<u32> = (0..info.channels.count() as u32).collect();
        source.tile_channels(key, &all).await
    }
    .map_err(|e| e.to_string())?;
    Ok(match tile.data {
        TileData::Encoded { .. } => {
            let d = decode(tile, false, &[])?;
            Tile::rgba(
                d.width,
                d.height,
                d.mips.into_iter().next().unwrap_or_default(),
            )
        }
        _ => tile,
    })
}

/// The values of pixel (`col`, `row`) of a tile from [`read_raw`].
pub fn sample(tile: &Tile, col: u32, row: u32) -> Option<Vec<f32>> {
    if col >= tile.width || row >= tile.height {
        return None;
    }
    let i = row as usize * tile.width as usize + col as usize;
    match &tile.data {
        TileData::Rgba8(px) => px
            .get(i * 4..i * 4 + 3)
            .map(|p| p.iter().map(|&v| f32::from(v)).collect()),
        TileData::Channels {
            pixel_type, planes, ..
        } => planes
            .iter()
            .map(|p| (p.len() >= (i + 1) * pixel_type.bytes()).then(|| pixel_type.sample(p, i)))
            .collect(),
        TileData::Encoded { .. } => None,
    }
}

/// Values at level-0 pixel (`x`, `y`) read from `level`, blocking.
pub fn pixel_values(
    source: &dyn TileSource,
    level: u32,
    x: f64,
    y: f64,
) -> Result<Vec<f32>, String> {
    let (key, col, row) =
        locate(source, level, x, y).ok_or_else(|| format!("({x}, {y}) is outside the slide"))?;
    let tile = read_raw(source, key)?;
    sample(&tile, col, row).ok_or_else(|| "tile is smaller than expected".to_owned())
}

/// Format a value: whole numbers for integer data, three significant
/// decimals for float.
pub fn format_value(v: f32) -> String {
    if v.fract() == 0.0 && v.abs() < 1e9 {
        format!("{v:.0}")
    } else {
        format!("{v:.3}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use patina_core::SyntheticSource;

    #[test]
    fn reads_every_channel_at_a_pixel() {
        let s = SyntheticSource::multiplex(4000, 3000, 256, 3);
        let v = pixel_values(&s, 0, 1234.0, 567.0).unwrap();
        assert_eq!(v.len(), 3);
        // Matches the tile the viewer would read.
        let (key, c, r) = locate(&s, 0, 1234.0, 567.0).unwrap();
        assert_eq!((key, c, r), (TileKey::new(0, 4, 2), 1234 - 1024, 567 - 512));
        assert!(v.iter().all(|x| *x >= 600.0));
        assert!(pixel_values(&s, 0, 5000.0, 1.0).is_err());
    }

    #[test]
    fn rgb_gives_three_values() {
        let s = SyntheticSource::demo();
        let v = pixel_values(&s, 2, 50_000.0, 40_000.0).unwrap();
        assert_eq!(v.len(), 3);
        assert_eq!(format_value(12.0), "12");
        assert_eq!(format_value(0.5), "0.500");
    }
}
