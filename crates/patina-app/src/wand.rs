//! Pixels for the wand: read the displayed colours around a point from the
//! slide, at the pyramid level being viewed, and grow the region there.
//!
//! Multichannel slides are composited with the current channel colours and
//! ranges first, so the wand follows what is on screen, as QuPath's does.
//! Tiles read during one stroke are kept, so dragging the wand does not
//! read the same tile every frame.

use std::collections::HashMap;

use geo::MultiPolygon;
use patina_core::annotation::Pt;
use patina_core::wand::{self, Patch};
use patina_core::{ChannelDisplay, TileData, TileKey, TileSource, composite};

use crate::readout::read_raw;

/// Largest patch side in level pixels. Bigger brushes read a coarser level.
const MAX_PATCH: f64 = 256.0;

/// Decoded RGB tiles for the stroke under way.
#[derive(Default)]
pub struct WandReader {
    tiles: HashMap<TileKey, Option<(u32, u32, Vec<u8>)>>,
}

impl WandReader {
    /// Forget tiles kept for a stroke; call when the stroke ends or the
    /// display changes.
    pub fn clear(&mut self) {
        self.tiles.clear();
    }

    fn tile_rgb(
        &mut self,
        source: &dyn TileSource,
        displays: &[ChannelDisplay],
        key: TileKey,
    ) -> Option<&(u32, u32, Vec<u8>)> {
        self.tiles
            .entry(key)
            .or_insert_with(|| {
                let t = read_raw(source, key).ok()?;
                let rgba = match &t.data {
                    TileData::Rgba8(px) => px.clone(),
                    TileData::Channels {
                        pixel_type,
                        channels,
                        planes,
                    } => composite(
                        *pixel_type,
                        channels,
                        planes,
                        t.width as usize * t.height as usize,
                        displays,
                    ),
                    TileData::Encoded { .. } => return None,
                };
                let rgb = rgba
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .flat_map(|p| [p[0], p[1], p[2]])
                    .collect();
                Some((t.width, t.height, rgb))
            })
            .as_ref()
    }

    /// The wand region around level-0 point `seed` within `radius` level-0
    /// pixels, read at the level nearest `downsample` (or a coarser one if
    /// the circle would need too many pixels).
    pub fn region(
        &mut self,
        source: &dyn TileSource,
        displays: &[ChannelDisplay],
        downsample: f64,
        seed: Pt,
        radius: f64,
        sensitivity: f64,
    ) -> Option<MultiPolygon<f64>> {
        let info = source.info().clone();
        let want = downsample.max(2.0 * radius / MAX_PATCH).max(1.0);
        let level = info.best_level_for_downsample(want);
        let lv = info.levels.get(level as usize)?;
        let ds = lv.downsample;
        // The square around the circle, in level pixels, clipped to the slide.
        let x0 = (((seed[0] - radius) / ds).floor().max(0.0)) as u64;
        let y0 = (((seed[1] - radius) / ds).floor().max(0.0)) as u64;
        let x1 = (((seed[0] + radius) / ds).ceil() as u64 + 1).min(lv.width);
        let y1 = (((seed[1] + radius) / ds).ceil() as u64 + 1).min(lv.height);
        if x1 <= x0 || y1 <= y0 {
            return None;
        }
        let (w, h) = ((x1 - x0) as usize, (y1 - y0) as usize);
        let mut rgb = vec![0u8; w * h * 3];
        let ts = u64::from(info.tile_size);
        for ty in y0 / ts..=(y1 - 1) / ts {
            for tx in x0 / ts..=(x1 - 1) / ts {
                let key = TileKey::new(level, tx, ty);
                let Some((tw, th, px)) = self.tile_rgb(source, displays, key) else {
                    continue;
                };
                let (tx0, ty0) = (tx * ts, ty * ts);
                for y in y0.max(ty0)..y1.min(ty0 + u64::from(*th)) {
                    let sx0 = x0.max(tx0);
                    let sx1 = x1.min(tx0 + u64::from(*tw));
                    if sx1 <= sx0 {
                        continue;
                    }
                    let src = (((y - ty0) * u64::from(*tw) + (sx0 - tx0)) * 3) as usize;
                    let dst = (((y - y0) * (w as u64) + (sx0 - x0)) * 3) as usize;
                    let n = ((sx1 - sx0) * 3) as usize;
                    rgb[dst..dst + n].copy_from_slice(&px[src..src + n]);
                }
            }
        }
        let patch = Patch::new(w, h, rgb);
        let origin = [x0 as f64 * ds, y0 as f64 * ds];
        let mp = wand::region(&patch, origin, ds, seed, radius, sensitivity);
        (!mp.0.is_empty()).then_some(mp)
    }
}
