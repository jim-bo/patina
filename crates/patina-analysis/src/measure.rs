//! Cell boundaries from nuclei, and per-object measurements: shape, and
//! intensity per channel and compartment (nucleus, cytoplasm, cell).
//!
//! Measurement names follow QuPath's cell detection so tables line up:
//! `Nucleus: Area µm^2`, `Cell: Circularity`, `Nucleus: Hematoxylin OD
//! mean`, `Cytoplasm: CD8 mean` and so on.

use patina_core::detection::{ring_area, ring_centroid, ring_perimeter};
use patina_core::stain::Stain;

use crate::image::Image;

/// A polygon in tile pixel coordinates, `[x, y]`, pixel centres at whole
/// numbers.
pub type Poly = Vec<[f32; 2]>;

// ---- cell expansion ----

/// Cell outlines grown from nuclei, as QuPath's cell expansion: each
/// nucleus grows outwards by `distance` pixels along its rays from the
/// centroid, and neighbouring cells are split where they meet, along a
/// line placed between the two nuclei in proportion to their sizes (an
/// approximation of QuPath's distance-limited Voronoi split).
pub fn expand_cells(nuclei: &[Poly], distance: f32) -> Vec<Poly> {
    let n = nuclei.len();
    let cents: Vec<[f32; 2]> = nuclei
        .iter()
        .map(|p| {
            let c = ring_centroid(p);
            [c[0] as f32, c[1] as f32]
        })
        .collect();
    let radii: Vec<f32> = nuclei
        .iter()
        .zip(&cents)
        .map(|(p, c)| {
            p.iter()
                .map(|v| (v[0] - c[0]).hypot(v[1] - c[1]))
                .fold(0.0, f32::max)
        })
        .collect();
    let size: Vec<f32> = nuclei
        .iter()
        .map(|p| ((ring_area(p) / std::f64::consts::PI).sqrt() as f32).max(0.5))
        .collect();
    // Grid of centroids for neighbour search.
    let reach = radii.iter().copied().fold(0.0, f32::max) * 2.0 + 2.0 * distance + 1.0;
    let key = |c: [f32; 2]| ((c[0] / reach).floor() as i32, (c[1] / reach).floor() as i32);
    let mut grid: std::collections::HashMap<(i32, i32), Vec<usize>> = Default::default();
    for (i, c) in cents.iter().enumerate() {
        grid.entry(key(*c)).or_default().push(i);
    }
    (0..n)
        .map(|i| {
            if distance <= 0.0 {
                return nuclei[i].clone();
            }
            let c = cents[i];
            let mut cell: Poly = nuclei[i]
                .iter()
                .map(|v| {
                    let (dx, dy) = (v[0] - c[0], v[1] - c[1]);
                    let len = dx.hypot(dy);
                    if len < 1e-6 {
                        *v
                    } else {
                        let k = (len + distance) / len;
                        [c[0] + dx * k, c[1] + dy * k]
                    }
                })
                .collect();
            let (gx, gy) = key(c);
            for dy in -1..=1 {
                for dx in -1..=1 {
                    let Some(list) = grid.get(&(gx + dx, gy + dy)) else {
                        continue;
                    };
                    for &j in list {
                        if j == i {
                            continue;
                        }
                        let o = cents[j];
                        let d = [o[0] - c[0], o[1] - c[1]];
                        let dist = d[0].hypot(d[1]);
                        if dist < 1e-6 || dist > radii[i] + radii[j] + 2.0 * distance {
                            continue;
                        }
                        let t = size[i] / (size[i] + size[j]);
                        let m = [c[0] + d[0] * t, c[1] + d[1] * t];
                        cell = clip_half_plane(&cell, m, d);
                        if cell.len() < 3 {
                            break;
                        }
                    }
                }
            }
            if cell.len() < 3 {
                nuclei[i].clone()
            } else {
                cell
            }
        })
        .collect()
}

/// Keep the part of `poly` where `(p - m) · normal <= 0`
/// (Sutherland-Hodgman against one half-plane).
fn clip_half_plane(poly: &[[f32; 2]], m: [f32; 2], normal: [f32; 2]) -> Poly {
    let side = |p: [f32; 2]| (p[0] - m[0]) * normal[0] + (p[1] - m[1]) * normal[1];
    let mut out = Vec::with_capacity(poly.len() + 2);
    let n = poly.len();
    for i in 0..n {
        let a = poly[i];
        let b = poly[(i + 1) % n];
        let (sa, sb) = (side(a), side(b));
        if sa <= 0.0 {
            out.push(a);
        }
        if (sa <= 0.0) != (sb <= 0.0) {
            let t = sa / (sa - sb);
            out.push([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]);
        }
    }
    out
}

// ---- shape ----

/// Shape measurements of one outline: area, perimeter, circularity
/// (4πA/P², 1 for a circle), maximum and minimum caliper (Feret)
/// diameters and solidity (area over convex hull area). Lengths are
/// multiplied by `scale` (µm per pixel, or 1).
pub fn shape(poly: &[[f32; 2]], scale: f64) -> [f64; 6] {
    let area = ring_area(poly);
    let perim = ring_perimeter(poly);
    let circ = if perim > 0.0 {
        (4.0 * std::f64::consts::PI * area / (perim * perim)).min(1.0)
    } else {
        0.0
    };
    let hull = convex_hull(poly);
    let hull_area = ring_area(&hull);
    let solidity = if hull_area > 0.0 {
        (area / hull_area).min(1.0)
    } else {
        0.0
    };
    let (max_cal, min_cal) = calipers(&hull);
    [
        area * scale * scale,
        perim * scale,
        circ,
        max_cal * scale,
        min_cal * scale,
        solidity,
    ]
}

/// Names of the values [`shape`] returns, after `Nucleus: ` or `Cell: `.
pub fn shape_names(unit: &str) -> [String; 6] {
    [
        format!("Area {unit}^2"),
        format!("Perimeter {unit}"),
        "Circularity".to_owned(),
        format!("Max caliper {unit}"),
        format!("Min caliper {unit}"),
        "Solidity".to_owned(),
    ]
}

fn convex_hull(p: &[[f32; 2]]) -> Poly {
    let mut pts: Vec<[f32; 2]> = p.to_vec();
    pts.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])));
    pts.dedup();
    if pts.len() < 3 {
        return pts;
    }
    let cross = |o: [f32; 2], a: [f32; 2], b: [f32; 2]| {
        f64::from(a[0] - o[0]) * f64::from(b[1] - o[1])
            - f64::from(a[1] - o[1]) * f64::from(b[0] - o[0])
    };
    let mut lower: Vec<[f32; 2]> = Vec::new();
    for &q in &pts {
        while lower.len() >= 2 && cross(lower[lower.len() - 2], lower[lower.len() - 1], q) <= 0.0 {
            lower.pop();
        }
        lower.push(q);
    }
    let mut upper: Vec<[f32; 2]> = Vec::new();
    for &q in pts.iter().rev() {
        while upper.len() >= 2 && cross(upper[upper.len() - 2], upper[upper.len() - 1], q) <= 0.0 {
            upper.pop();
        }
        upper.push(q);
    }
    lower.pop();
    upper.pop();
    lower.extend(upper);
    lower
}

/// Maximum and minimum caliper widths of a convex polygon.
fn calipers(hull: &[[f32; 2]]) -> (f64, f64) {
    let n = hull.len();
    if n < 2 {
        return (0.0, 0.0);
    }
    let mut max = 0.0f64;
    for i in 0..n {
        for j in i + 1..n {
            let d = f64::from(hull[i][0] - hull[j][0]).hypot(f64::from(hull[i][1] - hull[j][1]));
            max = max.max(d);
        }
    }
    if n < 3 {
        return (max, 0.0);
    }
    // The minimum width is attained with one side flush to a hull edge.
    let mut min = f64::INFINITY;
    for i in 0..n {
        let a = hull[i];
        let b = hull[(i + 1) % n];
        let (ex, ey) = (f64::from(b[0] - a[0]), f64::from(b[1] - a[1]));
        let len = ex.hypot(ey);
        if len < 1e-9 {
            continue;
        }
        let w = hull
            .iter()
            .map(|p| ((f64::from(p[0] - a[0])) * ey - (f64::from(p[1] - a[1])) * ex).abs() / len)
            .fold(0.0, f64::max);
        min = min.min(w);
    }
    (max, if min.is_finite() { min } else { 0.0 })
}

// ---- intensity ----

/// Pixels `(x, y)` whose centres are inside `poly`, clipped to the image.
pub fn rasterize(poly: &[[f32; 2]], width: usize, height: usize) -> Vec<(usize, usize)> {
    let n = poly.len();
    let mut out = Vec::new();
    if n < 3 {
        return out;
    }
    let (mut y0, mut y1) = (f32::MAX, f32::MIN);
    for p in poly {
        y0 = y0.min(p[1]);
        y1 = y1.max(p[1]);
    }
    let ys = (y0.ceil().max(0.0)) as usize;
    let ye = (y1.floor().min(height as f32 - 1.0)).max(-1.0);
    if ye < 0.0 {
        return out;
    }
    let mut xs = Vec::new();
    for y in ys..=ye as usize {
        let fy = y as f32;
        xs.clear();
        for i in 0..n {
            let a = poly[i];
            let b = poly[(i + 1) % n];
            if (a[1] <= fy) != (b[1] <= fy) {
                xs.push(a[0] + (fy - a[1]) / (b[1] - a[1]) * (b[0] - a[0]));
            }
        }
        xs.sort_by(f32::total_cmp);
        for pair in xs.chunks(2) {
            if let [l, r] = pair {
                let xa = l.ceil().max(0.0) as i64;
                let xb = (r.floor() as i64).min(width as i64 - 1);
                for x in xa..=xb {
                    out.push((x as usize, y));
                }
            }
        }
    }
    out
}

/// Mean, standard deviation, minimum and maximum of each channel over
/// `pixels`. NaN when there are no pixels.
pub fn channel_stats(img: &Image, pixels: &[(usize, usize)]) -> Vec<[f32; 4]> {
    let c = img.channels;
    let mut sum = vec![0.0f64; c];
    let mut sq = vec![0.0f64; c];
    let mut lo = vec![f32::INFINITY; c];
    let mut hi = vec![f32::NEG_INFINITY; c];
    for &(x, y) in pixels {
        let o = (y * img.width + x) * c;
        for k in 0..c {
            let v = img.data[o + k];
            sum[k] += f64::from(v);
            sq[k] += f64::from(v) * f64::from(v);
            lo[k] = lo[k].min(v);
            hi[k] = hi[k].max(v);
        }
    }
    let n = pixels.len() as f64;
    (0..c)
        .map(|k| {
            if pixels.is_empty() {
                return [f32::NAN; 4];
            }
            let mean = sum[k] / n;
            let var = (sq[k] / n - mean * mean).max(0.0);
            [mean as f32, var.sqrt() as f32, lo[k], hi[k]]
        })
        .collect()
}

/// The inverse of the stain matrix whose rows are the two stains and their
/// normalised cross product, as QuPath's colour deconvolution builds it.
pub fn stain_inverse(stains: [[f64; 3]; 2]) -> [[f64; 3]; 3] {
    let norm = |v: [f64; 3]| {
        let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
        [v[0] / l, v[1] / l, v[2] / l]
    };
    let a = norm(stains[0]);
    let b = norm(stains[1]);
    let c = norm([
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]);
    let m = [a, b, c];
    let det = m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
        - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
        + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0]);
    let inv = |r: usize, c: usize| {
        let (r1, r2) = ((r + 1) % 3, (r + 2) % 3);
        let (c1, c2) = ((c + 1) % 3, (c + 2) % 3);
        (m[r1][c1] * m[r2][c2] - m[r1][c2] * m[r2][c1]) / det
    };
    // Inverse = adjugate / det; adjugate is the cofactor matrix transposed.
    let mut out = [[0.0; 3]; 3];
    for (r, row) in out.iter_mut().enumerate() {
        for (c, v) in row.iter_mut().enumerate() {
            *v = inv(c, r);
        }
    }
    out
}

/// Hematoxylin and eosin optical densities of an RGB image (0 to 255
/// values), as a two-channel image.
pub fn deconvolve_he(rgb: &Image) -> Image {
    deconvolve(rgb, Stain::He)
}

/// The optical densities of the two stains of an RGB image (0 to 255
/// values), as a two-channel image, with the residual left out.
pub fn deconvolve(rgb: &Image, stain: Stain) -> Image {
    let inv = stain_inverse(stain.vectors());
    let mut out = Image::new(rgb.width, rgb.height, 2, 0.0);
    let od = |v: f32| -> f64 { -((f64::from(v).clamp(1.0, 255.0)) / 255.0).log10() };
    for i in 0..rgb.width * rgb.height {
        let o = [
            od(rgb.data[i * 3]),
            od(rgb.data[i * 3 + 1]),
            od(rgb.data[i * 3 + 2]),
        ];
        for s in 0..2 {
            out.data[i * 2 + s] = (o[0] * inv[0][s] + o[1] * inv[1][s] + o[2] * inv[2][s]) as f32;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn circle(cx: f32, cy: f32, r: f32, n: usize) -> Poly {
        (0..n)
            .map(|k| {
                let a = 2.0 * std::f32::consts::PI * k as f32 / n as f32;
                [cx + r * a.cos(), cy + r * a.sin()]
            })
            .collect()
    }

    #[test]
    fn shape_of_a_square_and_a_circle() {
        let sq = vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]];
        let s = shape(&sq, 0.5);
        assert_eq!(s[0], 25.0);
        assert_eq!(s[1], 20.0);
        assert!((s[2] - std::f64::consts::PI / 4.0).abs() < 1e-9);
        assert!((s[3] - 50f64.sqrt()).abs() < 1e-6);
        assert!((s[4] - 5.0).abs() < 1e-6);
        assert_eq!(s[5], 1.0);
        let c = shape(&circle(0.0, 0.0, 10.0, 64), 1.0);
        assert!(c[2] > 0.99);
        let l = vec![
            [0.0, 0.0],
            [10.0, 0.0],
            [10.0, 10.0],
            [5.0, 2.0],
            [0.0, 10.0],
        ];
        assert!(shape(&l, 1.0)[5] < 0.7);
    }

    #[test]
    fn rasterize_counts_pixel_centres() {
        let sq = vec![[-0.5, -0.5], [9.5, -0.5], [9.5, 9.5], [-0.5, 9.5]];
        assert_eq!(rasterize(&sq, 100, 100).len(), 100);
        assert_eq!(rasterize(&sq, 5, 5).len(), 25);
        let c = rasterize(&circle(50.0, 50.0, 10.0, 64), 100, 100);
        assert!((c.len() as f64 - 314.0).abs() < 12.0);
    }

    #[test]
    fn cells_grow_and_split_between_neighbours() {
        let a = circle(0.0, 0.0, 5.0, 32);
        let b = circle(14.0, 0.0, 5.0, 32);
        let cells = expand_cells(&[a.clone(), b], 5.0);
        // Grown, but no part of cell 0 crosses the midline at x = 7.
        assert!(ring_area(&cells[0]) > ring_area(&a) * 2.0);
        assert!(cells[0].iter().all(|p| p[0] <= 7.0 + 1e-4));
        assert!(cells[1].iter().all(|p| p[0] >= 7.0 - 1e-4));
        // A lone nucleus grows evenly.
        let lone = expand_cells(std::slice::from_ref(&a), 5.0);
        assert!((ring_area(&lone[0]) - ring_area(&circle(0.0, 0.0, 10.0, 32))).abs() < 1.0);
        assert_eq!(expand_cells(std::slice::from_ref(&a), 0.0)[0], a);
    }

    #[test]
    fn stats_and_deconvolution() {
        let mut img = Image::new(2, 1, 3, 0.0);
        img.data = vec![255.0, 255.0, 255.0, 60.0, 40.0, 150.0];
        let he = deconvolve_he(&img);
        // White is zero stain; a purple pixel is mostly hematoxylin.
        assert!(he.data[0].abs() < 1e-6 && he.data[1].abs() < 1e-6);
        assert!(he.data[2] > 0.5 && he.data[2] > he.data[3]);
        let st = channel_stats(&img, &[(0, 0), (1, 0)]);
        assert_eq!(st[0], [157.5, 97.5, 60.0, 255.0]);
        assert!(channel_stats(&img, &[])[0][0].is_nan());
    }

    /// Issue 683: DAB was measured as eosin.
    #[test]
    fn brown_is_dab_and_blue_is_not() {
        let mut img = Image::new(2, 1, 3, 0.0);
        // Optical densities of 0.5 along each vector.
        let of = |v: [f64; 3]| v.map(|x| (255.0 * 10f64.powf(-0.5 * x)) as f32);
        let [blue, brown] = Stain::HDab.vectors().map(of);
        img.data = [blue, brown].concat();
        let d = deconvolve(&img, Stain::HDab);
        for (got, want) in d.data.iter().zip([0.5, 0.0, 0.0, 0.5]) {
            assert!((got - want).abs() < 0.01, "{:?}", d.data);
        }
    }

    #[test]
    fn stain_inverse_inverts() {
        let inv = stain_inverse(Stain::He.vectors());
        // Pure hematoxylin OD maps to (1, 0, 0) stain.
        let h = Stain::He.vectors()[0];
        let l = (h[0] * h[0] + h[1] * h[1] + h[2] * h[2]).sqrt();
        let h = [h[0] / l, h[1] / l, h[2] / l];
        let s: Vec<f64> = (0..3)
            .map(|c| h[0] * inv[0][c] + h[1] * inv[1][c] + h[2] * inv[2][c])
            .collect();
        assert!((s[0] - 1.0).abs() < 1e-9 && s[1].abs() < 1e-9 && s[2].abs() < 1e-9);
    }
}
