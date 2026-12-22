//! Viewport maths: which part of the slide is on screen, at which level, and
//! which tiles cover it. Pure functions, no GUI types, so it is unit-tested
//! here and shared by the desktop and future browser builds.

use serde::{Deserialize, Serialize};

use crate::{SlideInfo, TileKey};

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct Vec2 {
    pub x: f64,
    pub y: f64,
}

impl Vec2 {
    pub const fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }
}

/// An axis-aligned rectangle, `min` inclusive and `max` exclusive.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct Rect {
    pub min: Vec2,
    pub max: Vec2,
}

impl Rect {
    pub const fn from_min_max(min: Vec2, max: Vec2) -> Self {
        Self { min, max }
    }

    pub fn from_min_size(min: Vec2, w: f64, h: f64) -> Self {
        Self {
            min,
            max: Vec2::new(min.x + w, min.y + h),
        }
    }

    pub fn width(&self) -> f64 {
        self.max.x - self.min.x
    }

    pub fn height(&self) -> f64 {
        self.max.y - self.min.y
    }

    /// The part left when `[left, top, right, bottom]` is taken off the
    /// edges. Never inside out: what is taken off is cut back so at least a
    /// fifth of each side stays.
    pub fn inset(&self, by: [f64; 4]) -> Self {
        let keep = |lo: f64, hi: f64, a: f64, b: f64| {
            let (a, b) = (a.max(0.0), b.max(0.0));
            let room = (hi - lo).max(0.0) * 0.8;
            let k = if a + b > room { room / (a + b) } else { 1.0 };
            (lo + a * k, hi - b * k)
        };
        let (x0, x1) = keep(self.min.x, self.max.x, by[0], by[2]);
        let (y0, y1) = keep(self.min.y, self.max.y, by[1], by[3]);
        Self::from_min_max(Vec2::new(x0, y0), Vec2::new(x1, y1))
    }

    pub fn center(&self) -> Vec2 {
        Vec2::new(
            (self.min.x + self.max.x) / 2.0,
            (self.min.y + self.max.y) / 2.0,
        )
    }
}

/// A tile that is at least partly on screen, with where to draw it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VisibleTile {
    pub key: TileKey,
    /// Where the tile lands on screen, in the same units as the screen rect.
    pub screen_rect: Rect,
}

/// What part of the slide is shown and how large.
///
/// Positions on the slide are in level-0 pixels. `zoom` is screen units per
/// level-0 pixel: 1.0 shows the slide at full resolution on a 1x display.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Viewport {
    /// The slide position at the centre of the screen.
    pub center: Vec2,
    /// Screen units per level-0 pixel.
    pub zoom: f64,
}

/// The most magnified view allowed, in screen units per level-0 pixel.
pub const MAX_ZOOM: f64 = 32.0;

impl Viewport {
    /// Show the whole slide inside `screen` with a small margin.
    pub fn fit(info: &SlideInfo, screen: Rect) -> Self {
        let (w, h) = (info.width().max(1) as f64, info.height().max(1) as f64);
        let zoom = (screen.width() / w).min(screen.height() / h) * 0.95;
        Self {
            center: Vec2::new(w / 2.0, h / 2.0),
            zoom: zoom.max(f64::MIN_POSITIVE),
        }
    }

    /// Show the whole slide inside `clear`, the part of `screen` that
    /// nothing covers (cards float over the rest).
    pub fn fit_clear(info: &SlideInfo, screen: Rect, clear: Rect) -> Self {
        let mut v = Self::fit(info, clear);
        v.look_at(v.center, screen, clear);
        v
    }

    /// Bring slide point `p` to the middle of `clear`, a part of `screen`.
    pub fn look_at(&mut self, p: Vec2, screen: Rect, clear: Rect) {
        let (a, b) = (screen.center(), clear.center());
        self.center = Vec2::new(p.x - (b.x - a.x) / self.zoom, p.y - (b.y - a.y) / self.zoom);
    }

    /// The slide region (level-0 pixels) under `part` of `screen`.
    pub fn slide_rect_under(&self, part: Rect, screen: Rect) -> Rect {
        Rect::from_min_max(
            self.screen_to_slide(part.min, screen),
            self.screen_to_slide(part.max, screen),
        )
    }

    /// The smallest zoom allowed: a quarter of the fit zoom.
    pub fn min_zoom(info: &SlideInfo, screen: Rect) -> f64 {
        Self::fit(info, screen).zoom / 4.0
    }

    pub fn screen_to_slide(&self, p: Vec2, screen: Rect) -> Vec2 {
        let c = screen.center();
        Vec2::new(
            self.center.x + (p.x - c.x) / self.zoom,
            self.center.y + (p.y - c.y) / self.zoom,
        )
    }

    pub fn slide_to_screen(&self, p: Vec2, screen: Rect) -> Vec2 {
        let c = screen.center();
        Vec2::new(
            c.x + (p.x - self.center.x) * self.zoom,
            c.y + (p.y - self.center.y) * self.zoom,
        )
    }

    /// The slide region (level-0 pixels) under `screen`.
    pub fn visible_slide_rect(&self, screen: Rect) -> Rect {
        Rect::from_min_max(
            self.screen_to_slide(screen.min, screen),
            self.screen_to_slide(screen.max, screen),
        )
    }

    /// Move the view by a screen-space drag of `delta`.
    pub fn pan_by_screen(&mut self, delta: Vec2) {
        self.center.x -= delta.x / self.zoom;
        self.center.y -= delta.y / self.zoom;
    }

    /// Multiply the zoom by `factor`, keeping the slide point under `anchor`
    /// (a screen position) still. The zoom stays within
    /// [`Viewport::min_zoom`] and [`MAX_ZOOM`].
    pub fn zoom_at(&mut self, anchor: Vec2, factor: f64, info: &SlideInfo, screen: Rect) {
        let before = self.screen_to_slide(anchor, screen);
        let min = Self::min_zoom(info, screen);
        self.zoom = (self.zoom * factor).clamp(min, MAX_ZOOM.max(min));
        let after = self.screen_to_slide(anchor, screen);
        self.center.x += before.x - after.x;
        self.center.y += before.y - after.y;
    }

    /// Keep at least part of the slide on screen.
    pub fn clamp_to_slide(&mut self, info: &SlideInfo) {
        self.center.x = self.center.x.clamp(0.0, info.width() as f64);
        self.center.y = self.center.y.clamp(0.0, info.height() as f64);
    }

    /// [`Viewport::clamp_to_slide`] for a canvas partly covered: the middle
    /// of `clear` stays over the slide, so a narrow slide can sit beside
    /// the cards rather than under them.
    pub fn clamp_clear(&mut self, info: &SlideInfo, screen: Rect, clear: Rect) {
        let p = self.screen_to_slide(clear.center(), screen);
        let q = Vec2::new(
            p.x.clamp(0.0, info.width() as f64),
            p.y.clamp(0.0, info.height() as f64),
        );
        // Left untouched when already inside: rounding would make a view
        // that has not moved look moved.
        if q != p {
            self.look_at(q, screen, clear);
        }
    }

    /// Level-0 pixels per device pixel. `pixels_per_point` is the display
    /// scale (2.0 on a Retina screen) when the screen rect is in points.
    pub fn downsample(&self, pixels_per_point: f64) -> f64 {
        1.0 / (self.zoom * pixels_per_point.max(f64::MIN_POSITIVE))
    }

    /// The pyramid level to draw at this zoom.
    pub fn level(&self, info: &SlideInfo, pixels_per_point: f64) -> u32 {
        info.best_level_for_downsample(self.downsample(pixels_per_point))
    }

    /// Tiles of `level` that intersect `screen`, nearest the centre first.
    pub fn visible_tiles(&self, info: &SlideInfo, level: u32, screen: Rect) -> Vec<VisibleTile> {
        self.tiles_with_margin(info, level, screen, 0)
    }

    /// Tiles worth loading before they are needed: the ring `margin` tiles
    /// beyond the screen at `level`, then the visible tiles one level
    /// coarser (what a zoom-out shows first). Visible tiles at `level` are
    /// not included.
    pub fn prefetch_tiles(
        &self,
        info: &SlideInfo,
        level: u32,
        screen: Rect,
        margin: u64,
    ) -> Vec<TileKey> {
        let visible: std::collections::HashSet<TileKey> = self
            .visible_tiles(info, level, screen)
            .iter()
            .map(|t| t.key)
            .collect();
        let mut out: Vec<TileKey> = self
            .tiles_with_margin(info, level, screen, margin)
            .into_iter()
            .map(|t| t.key)
            .filter(|k| !visible.contains(k))
            .collect();
        if level < info.coarsest_level() {
            out.extend(
                self.visible_tiles(info, level + 1, screen)
                    .into_iter()
                    .map(|t| t.key),
            );
        }
        out
    }

    /// The tile of `level` that contains the centre of `key`, for finding
    /// a coarser stand-in while `key` loads.
    pub fn parent_at(info: &SlideInfo, key: TileKey, level: u32) -> Option<TileKey> {
        let from = info.levels.get(key.level as usize)?;
        let to = info.levels.get(level as usize)?;
        let ts = f64::from(info.tile_size);
        let cx = (key.col as f64 + 0.5) * ts * from.downsample;
        let cy = (key.row as f64 + 0.5) * ts * from.downsample;
        let span = ts * to.downsample;
        let k = TileKey::new(level, (cx / span) as u64, (cy / span) as u64);
        info.check_key(k).ok().map(|()| k)
    }

    fn tiles_with_margin(
        &self,
        info: &SlideInfo,
        level: u32,
        screen: Rect,
        margin: u64,
    ) -> Vec<VisibleTile> {
        let Some(l) = info.levels.get(level as usize) else {
            return Vec::new();
        };
        let Some((cols, rows)) = info.tile_grid(level) else {
            return Vec::new();
        };
        let ds = l.downsample;
        let ts = f64::from(info.tile_size);
        let vis = self.visible_slide_rect(screen);
        // Level-0 extent of one tile at this level.
        let span = ts * ds;
        let c0 = ((vis.min.x / span).floor().max(0.0) as u64).saturating_sub(margin);
        let r0 = ((vis.min.y / span).floor().max(0.0) as u64).saturating_sub(margin);
        // Saturating: a zero-sized or squeezed canvas (side panels wider
        // than a phone's window) gives a vast visible rect, and `as u64`
        // then saturates to u64::MAX.
        let c1 = ((vis.max.x / span).ceil().max(0.0) as u64)
            .saturating_add(margin)
            .min(cols);
        let r1 = ((vis.max.y / span).ceil().max(0.0) as u64)
            .saturating_add(margin)
            .min(rows);
        let mut out = Vec::new();
        for row in r0..r1 {
            for col in c0..c1 {
                let key = TileKey::new(level, col, row);
                let Some((x, y, w, h)) = info.tile_bounds(key) else {
                    continue;
                };
                let min = self.slide_to_screen(Vec2::new(x as f64 * ds, y as f64 * ds), screen);
                let max = self.slide_to_screen(
                    Vec2::new(
                        (x + u64::from(w)) as f64 * ds,
                        (y + u64::from(h)) as f64 * ds,
                    ),
                    screen,
                );
                out.push(VisibleTile {
                    key,
                    screen_rect: Rect::from_min_max(min, max),
                });
            }
        }
        let c = screen.center();
        out.sort_by(|a, b| {
            let da = dist2(a.screen_rect.center(), c);
            let db = dist2(b.screen_rect.center(), c);
            da.total_cmp(&db)
        });
        out
    }
}

fn dist2(a: Vec2, b: Vec2) -> f64 {
    (a.x - b.x).powi(2) + (a.y - b.y).powi(2)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{LevelInfo, SlideInfo};

    fn info() -> SlideInfo {
        SlideInfo {
            name: "t".into(),
            levels: vec![
                LevelInfo {
                    width: 4096,
                    height: 2048,
                    downsample: 1.0,
                },
                LevelInfo {
                    width: 1024,
                    height: 512,
                    downsample: 4.0,
                },
                LevelInfo {
                    width: 256,
                    height: 128,
                    downsample: 16.0,
                },
            ],
            tile_size: 256,
            microns_per_pixel: None,
            vendor: None,
            associated: vec![],
            channels: Default::default(),
        }
    }

    fn screen() -> Rect {
        Rect::from_min_size(Vec2::new(0.0, 0.0), 800.0, 600.0)
    }

    #[test]
    fn fit_shows_whole_slide() {
        let v = Viewport::fit(&info(), screen());
        let r = v.visible_slide_rect(screen());
        assert!(r.min.x <= 0.0 && r.max.x >= 4096.0);
        assert!(r.min.y <= 0.0 && r.max.y >= 2048.0);
        // 4096 px across 800 px needs about 5x downsample: level 1 (4x).
        assert_eq!(v.level(&info(), 1.0), 1);
    }

    #[test]
    fn fit_clear_centres_in_the_uncovered_part() {
        let clear = screen().inset([300.0, 0.0, 0.0, 100.0]);
        assert_eq!(
            clear,
            Rect::from_min_size(Vec2::new(300.0, 0.0), 500.0, 500.0)
        );
        let v = Viewport::fit_clear(&info(), screen(), clear);
        let mid = v.slide_to_screen(Vec2::new(2048.0, 1024.0), screen());
        assert!((mid.x - 550.0).abs() < 1e-6 && (mid.y - 250.0).abs() < 1e-6);
        let r = v.slide_rect_under(clear, screen());
        assert!(r.min.x <= 0.0 && r.max.x >= 4096.0);
        // Nothing covered: the plain fit.
        let all = Viewport::fit_clear(&info(), screen(), screen());
        assert_eq!(all, Viewport::fit(&info(), screen()));
        // Covering everything still leaves a part to fit into.
        assert!(screen().inset([900.0, 0.0, 900.0, 0.0]).width() > 100.0);
    }

    #[test]
    fn a_squeezed_canvas_does_not_overflow() {
        // Side panels wider than a phone's window leave the canvas a
        // sliver; the zoom that fits a slide into it is then tiny and the
        // visible rect vast (the panic the layout run found).
        let i = info();
        let mut v = Viewport::fit(&i, screen());
        v.zoom = 1e-300;
        let _ = v.visible_tiles(&i, 0, screen());
        let _ = v.prefetch_tiles(&i, 0, screen(), 1);
    }

    #[test]
    fn zoom_keeps_anchor_still() {
        let i = info();
        let mut v = Viewport::fit(&i, screen());
        let anchor = Vec2::new(123.0, 456.0);
        let before = v.screen_to_slide(anchor, screen());
        v.zoom_at(anchor, 3.0, &i, screen());
        let after = v.screen_to_slide(anchor, screen());
        assert!((before.x - after.x).abs() < 1e-9 && (before.y - after.y).abs() < 1e-9);
    }

    #[test]
    fn level_follows_zoom() {
        let i = info();
        let mut v = Viewport::fit(&i, screen());
        v.zoom = 1.0;
        assert_eq!(v.level(&i, 1.0), 0);
        v.zoom = 0.25;
        assert_eq!(v.level(&i, 1.0), 1);
        // On a 2x display the same zoom needs twice the detail.
        assert_eq!(v.level(&i, 2.0), 0);
    }

    #[test]
    fn visible_tiles_cover_screen_and_stay_in_grid() {
        let i = info();
        let v = Viewport {
            center: Vec2::new(2100.0, 1100.0),
            zoom: 1.0,
        };
        let tiles = v.visible_tiles(&i, 0, screen());
        // 800x600 at 1:1 spans at most 5x4 tiles of 256.
        assert!(!tiles.is_empty() && tiles.len() <= 20);
        for t in &tiles {
            assert!(t.key.col < 16 && t.key.row < 8);
        }
        // The first tile is the one under the centre.
        assert_eq!(tiles[0].key, TileKey::new(0, 8, 4));
    }

    #[test]
    fn prefetch_is_a_ring_plus_the_next_level() {
        let i = info();
        let v = Viewport {
            center: Vec2::new(2100.0, 1100.0),
            zoom: 1.0,
        };
        let visible: Vec<TileKey> = v
            .visible_tiles(&i, 0, screen())
            .iter()
            .map(|t| t.key)
            .collect();
        let pre = v.prefetch_tiles(&i, 0, screen(), 1);
        assert!(pre.iter().all(|k| !visible.contains(k)));
        let ring: Vec<_> = pre.iter().filter(|k| k.level == 0).collect();
        let coarser: Vec<_> = pre.iter().filter(|k| k.level == 1).collect();
        assert!(!ring.is_empty() && !coarser.is_empty());
        // The ring sits right outside the visible block.
        let (vc0, vc1) = (
            visible.iter().map(|k| k.col).min().unwrap(),
            visible.iter().map(|k| k.col).max().unwrap(),
        );
        assert!(ring.iter().all(|k| k.col + 1 >= vc0 && k.col <= vc1 + 1));
    }

    #[test]
    fn parent_tile_contains_child_centre() {
        let i = info();
        // Level 0 tile (9, 5) covers x 2304..2560; level 1 tiles span 1024.
        assert_eq!(
            Viewport::parent_at(&i, TileKey::new(0, 9, 5), 1),
            Some(TileKey::new(1, 2, 1))
        );
        assert_eq!(
            Viewport::parent_at(&i, TileKey::new(0, 9, 5), 2),
            Some(TileKey::new(2, 0, 0))
        );
    }
}
