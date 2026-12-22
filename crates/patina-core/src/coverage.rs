//! How much of a slide has been looked at, from the regions viewed.
//!
//! Each [`View`] is a level-0 rectangle and the zoom it was seen at, as
//! level-0 pixels per image pixel. [`covered`] says what fraction of an
//! area lies inside views at a zoom or finer, counting overlaps once.

/// One region viewed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct View {
    /// x, y, width, height in level-0 pixels.
    pub rect: [f64; 4],
    /// Level-0 pixels per pixel of the image that was seen.
    pub downsample: f64,
}

/// The slide with its middle cut out: a frame `band` level-0 pixels wide
/// along all four edges, as rectangles that do not overlap.
pub fn edge_band(width: f64, height: f64, band: f64) -> Vec<[f64; 4]> {
    let b = band.min(width / 2.0).min(height / 2.0).max(0.0);
    vec![
        [0.0, 0.0, width, b],
        [0.0, height - b, width, b],
        [0.0, b, b, height - 2.0 * b],
        [width - b, b, b, height - 2.0 * b],
    ]
}

/// The fraction (0 to 1) of `areas`, which must not overlap one another,
/// inside views seen at `downsample` or finer.
pub fn covered(views: &[View], areas: &[[f64; 4]], downsample: f64) -> f64 {
    let rects: Vec<[f64; 4]> = views
        .iter()
        // A little slack, so "4 µm per pixel" includes 4.0004.
        .filter(|v| v.downsample <= downsample * 1.001)
        .map(|v| v.rect)
        .collect();
    let total: f64 = areas.iter().map(|a| a[2] * a[3]).sum();
    if total <= 0.0 {
        return 0.0;
    }
    let seen: f64 = areas.iter().map(|a| union_area(&rects, *a)).sum();
    (seen / total).clamp(0.0, 1.0)
}

/// A slide as a grid of cells, each with the finest zoom (smallest
/// downsample) its centre was seen at: row by row, `None` where nobody
/// looked. The long edge has `long` cells. Returns (columns, rows, cells).
pub fn finest_grid(
    views: &[View],
    width: f64,
    height: f64,
    long: usize,
) -> (usize, usize, Vec<Option<f64>>) {
    let cell = (width.max(height) / long.max(1) as f64).max(1.0);
    let n = |len: f64| ((len / cell).ceil() as usize).max(1);
    let (cols, rows) = (n(width), n(height));
    let mut out = vec![None; cols * rows];
    // The cells whose centre lies in [from, from + len).
    let span = |from: f64, len: f64, most: usize| {
        let i = |x: f64| (((x / cell) - 0.5).ceil().max(0.0) as usize).min(most);
        i(from)..i(from + len)
    };
    for v in views {
        let [x, y, w, h] = v.rect;
        for row in span(y, h, rows) {
            for col in span(x, w, cols) {
                let c: &mut Option<f64> = &mut out[row * cols + col];
                *c = Some(c.map_or(v.downsample, |d| d.min(v.downsample)));
            }
        }
    }
    (cols, rows, out)
}

/// The area of the union of `rects` inside `clip`.
fn union_area(rects: &[[f64; 4]], clip: [f64; 4]) -> f64 {
    // Clipped to corners; empty ones dropped.
    let r: Vec<[f64; 4]> = rects
        .iter()
        .map(|r| {
            [
                r[0].max(clip[0]),
                r[1].max(clip[1]),
                (r[0] + r[2]).min(clip[0] + clip[2]),
                (r[1] + r[3]).min(clip[1] + clip[3]),
            ]
        })
        .filter(|r| r[2] > r[0] && r[3] > r[1])
        .collect();
    // Sweep over the strips between consecutive x edges; in each, merge
    // the y intervals of the rectangles that span it.
    let mut xs: Vec<f64> = r.iter().flat_map(|r| [r[0], r[2]]).collect();
    xs.sort_by(f64::total_cmp);
    xs.dedup();
    let mut by_y = r;
    by_y.sort_by(|a, b| a[1].total_cmp(&b[1]));
    let mut area = 0.0;
    for w in xs.windows(2) {
        let mut end = f64::NEG_INFINITY;
        let mut len = 0.0;
        for r in by_y.iter().filter(|r| r[0] <= w[0] && r[2] >= w[1]) {
            if r[3] > end {
                len += r[3] - r[1].max(end);
                end = r[3];
            }
        }
        area += len * (w[1] - w[0]);
    }
    area
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(rect: [f64; 4], downsample: f64) -> View {
        View { rect, downsample }
    }

    #[test]
    fn the_grid_keeps_the_finest_zoom_and_shows_gaps() {
        let views = [
            v([0.0, 0.0, 200.0, 100.0], 8.0),
            v([0.0, 0.0, 100.0, 100.0], 2.0),
            v([50.0, 0.0, 100.0, 50.0], 4.0),
        ];
        let (cols, rows, g) = finest_grid(&views, 400.0, 100.0, 8);
        assert_eq!((cols, rows), (8, 2));
        let some = |x: &[f64]| x.iter().map(|d| Some(*d)).collect::<Vec<_>>();
        assert_eq!(g[..4], some(&[2.0, 2.0, 4.0, 8.0]));
        assert_eq!(g[4..8], [None; 4]);
        assert_eq!(g[8..12], some(&[2.0, 2.0, 8.0, 8.0]));
        // A view past the edge is cut off, not wrapped.
        let (_, _, g) = finest_grid(&[v([350.0, 50.0, 500.0, 500.0], 1.0)], 400.0, 100.0, 8);
        assert_eq!(g.iter().flatten().count(), 1);
        assert_eq!(g[15], Some(1.0));
    }

    #[test]
    fn overlaps_count_once_and_coarse_views_do_not() {
        let whole = [[0.0, 0.0, 100.0, 100.0]];
        let views = [
            v([0.0, 0.0, 100.0, 100.0], 16.0),
            v([0.0, 0.0, 60.0, 100.0], 4.0),
            v([40.0, 0.0, 40.0, 50.0], 2.0),
            v([90.0, 90.0, 50.0, 50.0], 4.0),
        ];
        assert_eq!(covered(&views, &whole, 16.0), 1.0);
        // 60x100, 20x50 beyond it, and a 10x10 corner inside the slide.
        assert!((covered(&views, &whole, 4.0) - 0.71).abs() < 1e-9);
        assert!((covered(&views, &whole, 2.0) - 0.20).abs() < 1e-9);
        assert_eq!(covered(&[], &whole, 4.0), 0.0);
    }

    #[test]
    fn the_edge_is_a_frame() {
        let edge = edge_band(100.0, 80.0, 10.0);
        let area: f64 = edge.iter().map(|a| a[2] * a[3]).sum();
        assert_eq!(area, 100.0 * 80.0 - 80.0 * 60.0);
        // The middle alone covers none of it; the top strip its share.
        assert_eq!(
            covered(&[v([10.0, 10.0, 80.0, 60.0], 1.0)], &edge, 1.0),
            0.0
        );
        let top = covered(&[v([0.0, 0.0, 100.0, 10.0], 1.0)], &edge, 1.0);
        assert!((top - 1000.0 / 3200.0).abs() < 1e-9);
        // A band wider than the slide is the whole slide.
        let all = edge_band(100.0, 80.0, 500.0);
        assert_eq!(all.iter().map(|a| a[2] * a[3]).sum::<f64>(), 8000.0);
    }
}
