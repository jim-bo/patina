//! Text on the figure raster, in the sans-serif face egui ships (Ubuntu
//! Light). SVG export writes the same text as `<text>` in Arial/Helvetica,
//! which layout programs and journals expect; widths are measured here so
//! boxes behind text fit both closely enough.

use std::sync::OnceLock;

use ab_glyph::{Font, FontRef, PxScale, ScaleFont, point};

fn font() -> &'static FontRef<'static> {
    static FONT: OnceLock<FontRef<'static>> = OnceLock::new();
    FONT.get_or_init(|| {
        FontRef::try_from_slice(epaint_default_fonts::UBUNTU_LIGHT).expect("bundled font parses")
    })
}

/// The ab_glyph scale for an em of `em_px` pixels.
fn scale(em_px: f32) -> PxScale {
    let f = font();
    let upem = f.units_per_em().unwrap_or(1000.0);
    PxScale::from(em_px * f.height_unscaled() / upem)
}

/// Metrics of a line of text at an em size, pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Metrics {
    pub width: f32,
    /// Baseline to the top of capitals and ascenders.
    pub ascent: f32,
    /// Baseline to the bottom of descenders (positive).
    pub descent: f32,
}

/// Measure `text` at `em_px`.
pub fn measure(text: &str, em_px: f32) -> Metrics {
    let f = font().as_scaled(scale(em_px));
    let mut w = 0.0;
    let mut prev = None;
    for c in text.chars() {
        let id = f.glyph_id(c);
        if let Some(p) = prev {
            w += f.kern(p, id);
        }
        w += f.h_advance(id);
        prev = Some(id);
    }
    Metrics {
        width: w,
        ascent: f.ascent(),
        descent: -f.descent(),
    }
}

/// Coverage of `text` with its baseline at (`x`, `y`): calls `put(px, py,
/// coverage)` for every touched pixel. `bold` draws the outline twice, a
/// little apart, for panel letters.
pub fn rasterize(
    text: &str,
    x: f32,
    y: f32,
    em_px: f32,
    bold: bool,
    mut put: impl FnMut(i32, i32, f32),
) {
    let sc = scale(em_px);
    let f = font();
    let sf = f.as_scaled(sc);
    let offsets: &[f32] = if bold { &[0.0, 0.06] } else { &[0.0] };
    for &dx in offsets {
        let mut pen = x + dx * em_px;
        let mut prev = None;
        for c in text.chars() {
            let id = sf.glyph_id(c);
            if let Some(p) = prev {
                pen += sf.kern(p, id);
            }
            let g = id.with_scale_and_position(sc, point(pen, y));
            pen += sf.h_advance(id);
            prev = Some(id);
            if let Some(og) = f.outline_glyph(g) {
                let b = og.px_bounds();
                og.draw(|gx, gy, cov| {
                    put(b.min.x as i32 + gx as i32, b.min.y as i32 + gy as i32, cov);
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wider_text_measures_wider_and_scales() {
        let a = measure("10 µm", 20.0);
        let b = measure("100 µm", 20.0);
        assert!(b.width > a.width);
        let c = measure("100 µm", 40.0);
        assert!((c.width / b.width - 2.0).abs() < 0.05);
        assert!(a.ascent > 0.0 && a.descent > 0.0);
    }

    #[test]
    fn text_covers_pixels_near_its_baseline() {
        let mut hit = Vec::new();
        rasterize("a", 10.0, 30.0, 20.0, false, |x, y, c| {
            if c > 0.5 {
                hit.push((x, y));
            }
        });
        assert!(!hit.is_empty());
        assert!(
            hit.iter()
                .all(|&(x, y)| (8..30).contains(&x) && (10..=31).contains(&y))
        );
    }
}
