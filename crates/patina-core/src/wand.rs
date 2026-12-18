//! The wand: grow a region of similar colour from a seed pixel, inside a
//! circle, and turn it into polygons.
//!
//! The behaviour follows QuPath's wand tool (described in
//! `docs/reference/qupath/annotations.md`), not its code: the image is
//! smoothed a little, the seed colour is taken from around the click, and the
//! region takes every pixel connected to the seed whose colour is within a
//! tolerance of it. The tolerance adapts to the patch: `sensitivity` times
//! the spread of colours inside the circle, so the wand snaps to edges in
//! pale and in dark tissue alike. Lower sensitivity makes tighter regions.

use geo::{BooleanOps, Coord, MultiPolygon, Polygon, Rect};

/// QuPath's default wand sensitivity.
pub const DEFAULT_SENSITIVITY: f64 = 2.0;

/// Smallest tolerance, in RGB units, so a flat patch still fills.
const MIN_TOLERANCE: f64 = 6.0;

/// An RGB image patch, row-major, 3 bytes a pixel.
#[derive(Debug, Clone)]
pub struct Patch {
    pub width: usize,
    pub height: usize,
    pub rgb: Vec<u8>,
}

impl Patch {
    pub fn new(width: usize, height: usize, rgb: Vec<u8>) -> Self {
        assert_eq!(rgb.len(), width * height * 3, "patch size");
        Self { width, height, rgb }
    }

    fn px(&self, x: usize, y: usize) -> [f64; 3] {
        let i = (y * self.width + x) * 3;
        [
            f64::from(self.rgb[i]),
            f64::from(self.rgb[i + 1]),
            f64::from(self.rgb[i + 2]),
        ]
    }

    /// A 3 x 3 box blur, edges clamped. Takes the speckle out of JPEG tiles
    /// and nuclei texture so the region boundary follows real edges.
    fn smoothed(&self) -> Vec<[f64; 3]> {
        let (w, h) = (self.width, self.height);
        let mut out = vec![[0.0; 3]; w * h];
        for y in 0..h {
            for x in 0..w {
                let mut acc = [0.0; 3];
                let mut n: f64 = 0.0;
                for yy in y.saturating_sub(1)..=(y + 1).min(h - 1) {
                    for xx in x.saturating_sub(1)..=(x + 1).min(w - 1) {
                        let p = self.px(xx, yy);
                        for k in 0..3 {
                            acc[k] += p[k];
                        }
                        n += 1.0;
                    }
                }
                out[y * w + x] = acc.map(|v| v / n);
            }
        }
        out
    }
}

fn dist(a: [f64; 3], b: [f64; 3]) -> f64 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

/// The wand region as a mask over `patch`: pixels connected to `seed`
/// (4-connected), inside the circle of `radius` pixels around the seed,
/// whose smoothed colour is within the adaptive tolerance of the seed's.
/// Empty if the seed is outside the patch.
pub fn mask(patch: &Patch, seed: (usize, usize), radius: f64, sensitivity: f64) -> Vec<bool> {
    let (w, h) = (patch.width, patch.height);
    let mut out = vec![false; w * h];
    if seed.0 >= w || seed.1 >= h || w == 0 || h == 0 {
        return out;
    }
    let img = patch.smoothed();
    let r2 = radius.max(0.5).powi(2);
    let inside = |x: usize, y: usize| {
        let (dx, dy) = (x as f64 - seed.0 as f64, y as f64 - seed.1 as f64);
        dx * dx + dy * dy <= r2
    };
    let target = img[seed.1 * w + seed.0];

    // Spread of colours in the circle: the RMS distance from their mean.
    let mut mean = [0.0; 3];
    let mut n: f64 = 0.0;
    for y in 0..h {
        for x in 0..w {
            if inside(x, y) {
                let p = img[y * w + x];
                for k in 0..3 {
                    mean[k] += p[k];
                }
                n += 1.0;
            }
        }
    }
    let mean = mean.map(|v| v / n.max(1.0));
    let mut var = 0.0;
    for y in 0..h {
        for x in 0..w {
            if inside(x, y) {
                var += dist(img[y * w + x], mean).powi(2);
            }
        }
    }
    let spread = (var / n.max(1.0)).sqrt();
    let tol = (sensitivity * spread).max(MIN_TOLERANCE);

    let mut stack = vec![seed];
    out[seed.1 * w + seed.0] = true;
    while let Some((x, y)) = stack.pop() {
        let mut visit = |nx: usize, ny: usize| {
            let i = ny * w + nx;
            if !out[i] && inside(nx, ny) && dist(img[i], target) <= tol {
                out[i] = true;
                stack.push((nx, ny));
            }
        };
        if x > 0 {
            visit(x - 1, y);
        }
        if x + 1 < w {
            visit(x + 1, y);
        }
        if y > 0 {
            visit(x, y - 1);
        }
        if y + 1 < h {
            visit(x, y + 1);
        }
    }
    // Nuclei inside a tissue region differ in colour from it and came back
    // as holes, ~25 to a region (N66). Holes up to 2% of the circle are
    // filled; larger ones (a lumen, a gap in the tissue) stay.
    fill_small_holes(&mut out, w, h, std::f64::consts::PI * r2 * 0.02);
    out
}

/// Set the unset parts of `mask` that do not touch its edge and hold at
/// most `max` pixels.
fn fill_small_holes(mask: &mut [bool], w: usize, h: usize, max: f64) {
    let mut seen = vec![false; w * h];
    for start in 0..w * h {
        if mask[start] || seen[start] {
            continue;
        }
        let mut part = vec![start];
        let mut edge = false;
        seen[start] = true;
        let mut k = 0;
        while k < part.len() {
            let i = part[k];
            k += 1;
            let (x, y) = (i % w, i / w);
            edge |= x == 0 || y == 0 || x + 1 == w || y + 1 == h;
            let mut go = |j: usize| {
                if !mask[j] && !seen[j] {
                    seen[j] = true;
                    part.push(j);
                }
            };
            if x > 0 {
                go(i - 1);
            }
            if x + 1 < w {
                go(i + 1);
            }
            if y > 0 {
                go(i - w);
            }
            if y + 1 < h {
                go(i + w);
            }
        }
        if !edge && part.len() as f64 <= max {
            for i in part {
                mask[i] = true;
            }
        }
    }
}

/// A mask as polygons in pixel units (pixel `(x, y)` covers the unit square
/// at `x, y`). Runs of set pixels become rectangles, rows with the same runs
/// are merged, and the rectangles are unioned pairwise.
pub fn mask_to_polygons(mask: &[bool], width: usize, height: usize) -> MultiPolygon<f64> {
    // Open rectangles keyed by their run: (x0, x1) -> y0.
    let mut open: Vec<(usize, usize, usize)> = Vec::new();
    let mut rects: Vec<MultiPolygon<f64>> = Vec::new();
    let close = |x0: usize, x1: usize, y0: usize, y1: usize| {
        MultiPolygon::new(vec![Polygon::from(Rect::new(
            Coord {
                x: x0 as f64,
                y: y0 as f64,
            },
            Coord {
                x: x1 as f64,
                y: y1 as f64,
            },
        ))])
    };
    for y in 0..=height {
        let mut runs = Vec::new();
        if y < height {
            let row = &mask[y * width..(y + 1) * width];
            let mut x = 0;
            while x < width {
                if row[x] {
                    let s = x;
                    while x < width && row[x] {
                        x += 1;
                    }
                    runs.push((s, x));
                } else {
                    x += 1;
                }
            }
        }
        let mut next = Vec::new();
        for &(x0, x1, y0) in &open {
            if runs.contains(&(x0, x1)) {
                next.push((x0, x1, y0));
            } else {
                rects.push(close(x0, x1, y0, y));
            }
        }
        for &(x0, x1) in &runs {
            if !open.iter().any(|&(a, b, _)| (a, b) == (x0, x1)) {
                next.push((x0, x1, y));
            }
        }
        open = next;
    }
    // Pairwise union keeps each step small.
    while rects.len() > 1 {
        let mut merged = Vec::with_capacity(rects.len().div_ceil(2));
        let mut it = rects.into_iter();
        while let Some(a) = it.next() {
            match it.next() {
                Some(b) => merged.push(a.union(&b)),
                None => merged.push(a),
            }
        }
        rects = merged;
    }
    rects.pop().unwrap_or_else(|| MultiPolygon::new(Vec::new()))
}

/// The wand region in slide coordinates. `patch` was read at a level with
/// `downsample`, its top-left pixel at level-0 position `origin`; `seed` is
/// the click in level-0 pixels and `radius` the circle in level-0 pixels.
pub fn region(
    patch: &Patch,
    origin: [f64; 2],
    downsample: f64,
    seed: [f64; 2],
    radius: f64,
    sensitivity: f64,
) -> MultiPolygon<f64> {
    use geo::{MapCoords, Simplify};
    let sx = ((seed[0] - origin[0]) / downsample).floor();
    let sy = ((seed[1] - origin[1]) / downsample).floor();
    if sx < 0.0 || sy < 0.0 {
        return MultiPolygon::new(Vec::new());
    }
    let m = mask(
        patch,
        (sx as usize, sy as usize),
        radius / downsample,
        sensitivity,
    );
    // Staircase edges, smoothed by a simplify of about half a pixel.
    let px = mask_to_polygons(&m, patch.width, patch.height).simplify(0.75);
    px.map_coords(|c| Coord {
        x: origin[0] + c.x * downsample,
        y: origin[1] + c.y * downsample,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use geo::Area;

    /// A pink patch with a purple disc of radius `r` at (`cx`, `cy`).
    fn disc(w: usize, h: usize, cx: f64, cy: f64, r: f64) -> Patch {
        let mut rgb = Vec::with_capacity(w * h * 3);
        for y in 0..h {
            for x in 0..w {
                let d = ((x as f64 + 0.5 - cx).powi(2) + (y as f64 + 0.5 - cy).powi(2)).sqrt();
                rgb.extend(if d <= r {
                    [95, 60, 150]
                } else {
                    [220, 150, 200]
                });
            }
        }
        Patch::new(w, h, rgb)
    }

    /// N66: nuclei in a tissue region came back as holes in it. Small
    /// holes are filled; a big one stays.
    #[test]
    fn nuclei_inside_do_not_leave_holes() {
        let (w, h) = (120usize, 120usize);
        let mut rgb = Vec::with_capacity(w * h * 3);
        for y in 0..h {
            for x in 0..w {
                let (fx, fy) = (x as f64 + 0.5, y as f64 + 0.5);
                let nucleus = ((fx % 20.0) - 10.0).hypot((fy % 20.0) - 10.0) <= 3.0;
                let lumen = (fx - 60.0).hypot(fy - 60.0) <= 15.0;
                rgb.extend(if lumen {
                    [250, 250, 250]
                } else if nucleus {
                    [60, 30, 110]
                } else {
                    [220, 150, 200]
                });
            }
        }
        let p = Patch::new(w, h, rgb);
        let m = mask(&p, (35, 30), 55.0, DEFAULT_SENSITIVITY);
        let polys = mask_to_polygons(&m, w, h);
        let holes: usize = polys.0.iter().map(|p| p.interiors().len()).sum();
        assert_eq!(holes, 1, "only the lumen stays a hole");
    }

    #[test]
    fn grows_over_the_disc_and_stops_at_its_edge() {
        let p = disc(80, 80, 40.0, 40.0, 12.0);
        let m = mask(&p, (40, 40), 35.0, DEFAULT_SENSITIVITY);
        let n = m.iter().filter(|&&b| b).count() as f64;
        let want = std::f64::consts::PI * 144.0;
        assert!((n / want - 1.0).abs() < 0.15, "{n} vs {want}");
    }

    #[test]
    fn stays_inside_the_circle_on_a_flat_patch() {
        let p = Patch::new(50, 50, vec![200; 50 * 50 * 3]);
        let m = mask(&p, (25, 25), 10.0, DEFAULT_SENSITIVITY);
        let n = m.iter().filter(|&&b| b).count() as f64;
        assert!(
            (n / (std::f64::consts::PI * 100.0) - 1.0).abs() < 0.1,
            "{n}"
        );
    }

    #[test]
    fn mask_polygons_keep_area_and_holes() {
        // A 6 x 6 square with a 2 x 2 hole.
        let (w, h) = (8, 8);
        let mut m = vec![false; w * h];
        for y in 1..7 {
            for x in 1..7 {
                m[y * w + x] = !((3..5).contains(&x) && (3..5).contains(&y));
            }
        }
        let mp = mask_to_polygons(&m, w, h);
        assert_eq!(mp.0.len(), 1);
        assert_eq!(mp.0[0].interiors().len(), 1);
        assert!((mp.unsigned_area() - 32.0).abs() < 1e-9);
    }

    #[test]
    fn region_maps_to_slide_coordinates() {
        // The disc is at patch (40, 40); the patch starts at (1000, 2000)
        // and was read at downsample 4.
        let p = disc(80, 80, 40.0, 40.0, 12.0);
        let mp = region(&p, [1000.0, 2000.0], 4.0, [1160.0, 2160.0], 140.0, 2.0);
        let want = std::f64::consts::PI * 48.0 * 48.0;
        assert!((mp.unsigned_area() / want - 1.0).abs() < 0.15);
        use geo::BoundingRect;
        let b = mp.bounding_rect().unwrap();
        assert!((b.min().x - 1112.0).abs() < 8.0, "{b:?}");
    }
}
