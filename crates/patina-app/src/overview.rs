//! The thumbnail map and the label and macro images.

use patina_core::{ChannelDisplay, SlideInfo, TileKey, TileSource};

use crate::decode::{Decoded, decode};
use crate::loader::{block_on, read_async};

/// Longest edge of the overview image, in pixels.
pub const OVERVIEW_PX: u32 = 320;

/// Most tiles read to build the overview.
const MAX_TILES: u64 = 64;

/// The level to build the overview from: the coarsest level that is still
/// at least `px` on its long edge, or failing that the finest level
/// cheap enough to read whole.
fn overview_level(info: &SlideInfo, px: u32) -> Option<u32> {
    let cheap = |l: u32| info.tile_grid(l).is_some_and(|(c, r)| c * r <= MAX_TILES);
    let big_enough = |l: u32| {
        let lv = &info.levels[l as usize];
        lv.width.max(lv.height) >= u64::from(px)
    };
    let levels = (0..info.levels.len() as u32).rev();
    let mut best = None;
    for l in levels {
        if !cheap(l) {
            break;
        }
        best = Some(l);
        if big_enough(l) {
            break;
        }
    }
    best
}

/// Read a whole level (or the `thumbnail` image) and shrink it to the
/// overview size.
pub fn build_overview(
    source: &dyn TileSource,
    displays: &[ChannelDisplay],
) -> Result<Decoded, String> {
    block_on(build_overview_async(source, displays))
}

/// [`build_overview`] as a future: in the browser its reads are `fetch`es,
/// so the page keeps drawing while they are out.
pub async fn build_overview_async(
    source: &dyn TileSource,
    displays: &[ChannelDisplay],
) -> Result<Decoded, String> {
    build_overview_at(source, displays, OVERVIEW_PX).await
}

/// An overview at most `px` on its long edge.
pub async fn build_overview_at(
    source: &dyn TileSource,
    displays: &[ChannelDisplay],
    px: u32,
) -> Result<Decoded, String> {
    let info = source.info();
    let Some(level) = overview_level(info, px) else {
        if info.associated.iter().any(|a| a == "thumbnail") {
            return associated_async(source, "thumbnail")
                .await
                .map(|d| shrink(d, px));
        }
        return Err("slide too large for an overview and has no thumbnail".into());
    };
    let lv = &info.levels[level as usize];
    let (w, h) = (lv.width as u32, lv.height as u32);
    let mut canvas = image::RgbaImage::from_pixel(w, h, image::Rgba([255, 255, 255, 255]));
    let (cols, rows) = info.tile_grid(level).ok_or("bad level")?;
    let ts = info.tile_size;
    for row in 0..rows {
        for col in 0..cols {
            let key = TileKey::new(level, col, row);
            let mut d = decode(read_async(source, key, displays).await?, false, displays)?;
            d.mips.truncate(1);
            let img = image::RgbaImage::from_raw(d.width, d.height, d.mips.swap_remove_first())
                .ok_or("bad tile buffer")?;
            image::imageops::replace(
                &mut canvas,
                &img,
                i64::from(col as u32 * ts),
                i64::from(row as u32 * ts),
            );
        }
    }
    Ok(shrink(
        Decoded {
            width: w,
            height: h,
            mips: vec![canvas.into_raw()],
        },
        px,
    ))
}

trait SwapRemoveFirst {
    fn swap_remove_first(self) -> Vec<u8>;
}

impl SwapRemoveFirst for Vec<Vec<u8>> {
    fn swap_remove_first(mut self) -> Vec<u8> {
        self.swap_remove(0)
    }
}

/// Read an associated image such as `label` or `macro`.
pub async fn associated_async(source: &dyn TileSource, name: &str) -> Result<Decoded, String> {
    let tile = source.associated(name).await.map_err(|e| e.to_string())?;
    decode(tile, false, &[])
}

/// Scale down so the long edge is at most `max` pixels.
pub fn shrink(d: Decoded, max: u32) -> Decoded {
    if d.width.max(d.height) <= max {
        return d;
    }
    let s = f64::from(max) / f64::from(d.width.max(d.height));
    let (nw, nh) = (
        ((f64::from(d.width) * s).round() as u32).max(1),
        ((f64::from(d.height) * s).round() as u32).max(1),
    );
    let (w, h) = (d.width, d.height);
    let img = image::RgbaImage::from_raw(w, h, d.mips.swap_remove_first()).expect("rgba size");
    let small = image::imageops::thumbnail(&img, nw, nh);
    Decoded {
        width: nw,
        height: nh,
        mips: vec![small.into_raw()],
    }
}

/// An egui texture from decoded pixels.
pub fn texture(ctx: &egui::Context, name: &str, d: &Decoded) -> egui::TextureHandle {
    let img =
        egui::ColorImage::from_rgba_unmultiplied([d.width as usize, d.height as usize], d.pixels());
    ctx.load_texture(name, img, egui::TextureOptions::LINEAR)
}

#[cfg(test)]
mod tests {
    use super::*;
    use patina_core::SyntheticSource;

    #[test]
    fn overview_fits_and_is_not_blank() {
        let s = SyntheticSource::new(20_000, 12_000, 512);
        let d = build_overview(&s, &[]).unwrap();
        assert_eq!(d.width.max(d.height), OVERVIEW_PX);
        let px = d.pixels();
        assert!(px.chunks(4).any(|p| p != &px[..4]));
        // Aspect ratio kept.
        let ar = f64::from(d.width) / f64::from(d.height);
        assert!((ar - 20_000.0 / 12_000.0).abs() < 0.02);
    }
}
