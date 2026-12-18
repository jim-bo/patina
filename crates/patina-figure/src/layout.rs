//! Placing panels on the page.
//!
//! Panels fill rows of [`Figure::columns`]. Every panel in a row has the
//! same height and the row fills the page width, so panels keep their
//! aspect ratio and the gutters stay even. A last row with fewer panels is
//! no taller than the row above it, so a lone panel does not blow up to the
//! full width.

use serde::Serialize;

use crate::Figure;

/// Millimetres per inch.
pub const MM_PER_INCH: f64 = 25.4;

/// Millimetres to pixels at `dpi`.
pub fn px(mm: f64, dpi: f64) -> f64 {
    mm / MM_PER_INCH * dpi
}

/// Points to millimetres.
pub fn pt_to_mm(pt: f64) -> f64 {
    pt / 72.0 * MM_PER_INCH
}

/// Where one panel goes, in millimetres from the top-left of the page.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Placed {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Placed {
    /// The same box in whole pixels at `dpi`: x, y, width, height. Edges
    /// are rounded, so neighbouring panels share no pixels and leave no gaps
    /// beyond the gutter.
    pub fn pixels(&self, dpi: f64) -> [u32; 4] {
        let x0 = px(self.x, dpi).round();
        let y0 = px(self.y, dpi).round();
        let x1 = px(self.x + self.w, dpi).round();
        let y1 = px(self.y + self.h, dpi).round();
        [
            x0 as u32,
            y0 as u32,
            (x1 - x0).max(1.0) as u32,
            (y1 - y0).max(1.0) as u32,
        ]
    }
}

/// The page and its panels.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Layout {
    pub width_mm: f64,
    pub height_mm: f64,
    /// In panel order.
    pub panels: Vec<Placed>,
}

impl Layout {
    /// Page size in pixels at `dpi`.
    pub fn size_px(&self, dpi: f64) -> (u32, u32) {
        (
            px(self.width_mm, dpi).round().max(1.0) as u32,
            px(self.height_mm, dpi).round().max(1.0) as u32,
        )
    }
}

/// Lay out `fig`'s panels.
pub fn layout(fig: &Figure) -> Layout {
    let w = fig.width_mm.max(10.0);
    let g = fig.gutter_mm.max(0.0);
    let cols = fig.columns.max(1) as usize;
    let mut placed = Vec::with_capacity(fig.panels.len());
    let mut y = 0.0;
    let mut prev_h: Option<f64> = None;
    for row in fig.panels.chunks(cols) {
        let n = row.len() as f64;
        let aspects: f64 = row.iter().map(|p| p.aspect()).sum();
        let mut h = (w - (n - 1.0) * g) / aspects;
        if row.len() < cols
            && let Some(ph) = prev_h
        {
            h = h.min(ph);
        }
        let mut x = 0.0;
        for p in row {
            let pw = h * p.aspect();
            placed.push(Placed { x, y, w: pw, h });
            x += pw + g;
        }
        // Centre a short row.
        let used = x - g;
        if used < w - 1e-6 {
            let shift = (w - used) / 2.0;
            let k = placed.len() - row.len();
            for p in &mut placed[k..] {
                p.x += shift;
            }
        }
        y += h + g;
        prev_h = Some(h);
    }
    let height = if placed.is_empty() { w * 0.25 } else { y - g };
    Layout {
        width_mm: w,
        height_mm: height,
        panels: placed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Display, Panel, SlideRef};
    use patina_core::DisplayAdjust;

    fn panel(w: f64, h: f64) -> Panel {
        Panel::new(
            "p".into(),
            SlideRef::default(),
            [0.0, 0.0, w, h],
            Display::Rgb {
                adjust: DisplayAdjust::IDENTITY,
            },
        )
    }

    #[test]
    fn rows_fill_the_width_with_one_height() {
        let mut f = crate::Figure::new("F");
        f.width_mm = 100.0;
        f.gutter_mm = 2.0;
        f.columns = 2;
        f.panels = vec![panel(200.0, 100.0), panel(100.0, 100.0)];
        let l = layout(&f);
        let (a, b) = (l.panels[0], l.panels[1]);
        assert!((a.h - b.h).abs() < 1e-9);
        assert!((a.w / a.h - 2.0).abs() < 1e-9);
        assert!((b.w / b.h - 1.0).abs() < 1e-9);
        assert!((b.x + b.w - 100.0).abs() < 1e-9, "fills the width");
        assert!((b.x - (a.x + a.w) - 2.0).abs() < 1e-9, "even gutter");
        assert!((l.height_mm - a.h).abs() < 1e-9);
    }

    #[test]
    fn a_short_last_row_is_no_taller_and_centred() {
        let mut f = crate::Figure::new("F");
        f.width_mm = 100.0;
        f.gutter_mm = 0.0;
        f.columns = 2;
        f.panels = vec![panel(10.0, 10.0), panel(10.0, 10.0), panel(10.0, 10.0)];
        let l = layout(&f);
        assert!((l.panels[2].h - 50.0).abs() < 1e-9);
        assert!((l.panels[2].x - 25.0).abs() < 1e-9);
        assert!((l.panels[2].y - 50.0).abs() < 1e-9);
        assert!((l.height_mm - 100.0).abs() < 1e-9);
    }

    #[test]
    fn pixel_boxes_tile_without_overlap() {
        let mut f = crate::Figure::new("F");
        f.width_mm = 89.0;
        f.gutter_mm = 0.0;
        f.columns = 3;
        f.panels = vec![panel(1.0, 1.0), panel(1.0, 1.0), panel(1.0, 1.0)];
        let l = layout(&f);
        let p: Vec<[u32; 4]> = l.panels.iter().map(|p| p.pixels(300.0)).collect();
        assert_eq!(p[0][0] + p[0][2], p[1][0]);
        assert_eq!(p[1][0] + p[1][2], p[2][0]);
        assert_eq!(p[2][0] + p[2][2], l.size_px(300.0).0);
        // 89 mm at 300 dpi.
        assert_eq!(l.size_px(300.0).0, 1051);
    }
}
