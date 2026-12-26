use std::f64::consts::PI;

use crate::Region;

type Point = [f64; 3];

fn sub(a: Point, b: Point) -> Point {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn cross(a: Point, b: Point) -> Point {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn dot(a: Point, b: Point) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// The corners of a cube: bit 0 is x, bit 1 y, bit 2 z.
fn corner(c: usize) -> [usize; 3] {
    [c & 1, c >> 1 & 1, c >> 2 & 1]
}

/// The surface through a cube whose corners `inside` (a bit each) are in the
/// region: polygons of edges, each edge as its two corners. This is what the
/// lookup table of marching cubes holds, worked out instead of typed in.
fn polygons(inside: u8) -> Vec<Vec<(usize, usize)>> {
    let is = |c: usize| inside >> c & 1 == 1;
    // Each face's corners, anticlockwise seen from outside the cube.
    const FACES: [[usize; 4]; 6] = [
        [0, 4, 6, 2],
        [1, 3, 7, 5],
        [0, 1, 5, 4],
        [2, 6, 7, 3],
        [0, 2, 3, 1],
        [4, 5, 7, 6],
    ];
    let edge = |a: usize, b: usize| (a.min(b), a.max(b));
    // On each face the surface cuts off each run of inside corners. Two inside
    // corners across from each other are kept apart, on both cubes that
    // share the face, so the surface has no holes.
    let mut next = std::collections::BTreeMap::new();
    for f in FACES {
        for i in 0..4 {
            if is(f[i]) && !is(f[(i + 1) % 4]) {
                let mut j = i;
                while is(f[(j + 3) % 4]) {
                    j = (j + 3) % 4;
                }
                let leaves = edge(f[i], f[(i + 1) % 4]);
                let enters = edge(f[j], f[(j + 3) % 4]);
                next.insert(leaves, enters);
            }
        }
    }
    let mut out = Vec::new();
    while let Some((&start, _)) = next.iter().next() {
        let mut loop_ = Vec::new();
        let mut at = start;
        while let Some(to) = next.remove(&at) {
            loop_.push(at);
            at = to;
        }
        out.push(loop_);
    }
    out
}

/// Area, volume and corners of the surface around the region, halfway
/// between the voxels inside and those outside.
fn mesh(r: &Region) -> (f64, f64, Vec<Point>) {
    let table: Vec<_> = (0..=255u8).map(polygons).collect();
    let [w, h, d] = r.size;
    let is = |p: [usize; 3]| {
        // One voxel of outside all around: 0 is that border.
        p.iter().zip(&r.size).all(|(v, n)| *v >= 1 && v <= n)
            && r.inside[r.at([p[0] - 1, p[1] - 1, p[2] - 1])]
    };
    let (mut area, mut volume) = (0.0, 0.0);
    let mut points = Vec::new();
    for z in 0..=d {
        for y in 0..=h {
            for x in 0..=w {
                let mut bits = 0u8;
                for c in 0..8 {
                    let o = corner(c);
                    bits |= u8::from(is([x + o[0], y + o[1], z + o[2]])) << c;
                }
                for polygon in &table[usize::from(bits)] {
                    let at: Vec<Point> = polygon
                        .iter()
                        .map(|&(a, b)| {
                            let (a, b) = (corner(a), corner(b));
                            std::array::from_fn(|i| {
                                let cell = [x, y, z][i] as f64;
                                (cell + 0.5 * (a[i] + b[i]) as f64) * r.spacing[i]
                            })
                        })
                        .collect();
                    // Its corners need not lie in one plane, so how it is cut
                    // into triangles matters. As in the usual tables, a cube
                    // and its opposite are cut alike: around the smaller part,
                    // from the corner that encloses most of it. This gives
                    // IBSI's reference values.
                    let cut = |first: usize| {
                        let p = |i: usize| at[(first + i) % at.len()];
                        let (mut area, mut volume) = (0.0, 0.0);
                        for i in 1..at.len() - 1 {
                            let n = cross(sub(p(i + 1), p(0)), sub(p(i), p(0)));
                            area += 0.5 * dot(n, n).sqrt();
                            volume += dot(p(0), n) / 6.0;
                        }
                        (area, volume)
                    };
                    let sign = if bits.count_ones() > 4 { -1.0 } else { 1.0 };
                    let cuts = (0..at.len()).map(cut);
                    let most = cuts.max_by(|a, b| (sign * a.1).total_cmp(&(sign * b.1)));
                    if let Some((a, v)) = most {
                        area += a;
                        volume += v;
                    }
                    points.extend(at);
                }
            }
        }
    }
    (area, volume, points)
}

/// The longest distance between two of `points`.
fn diameter(mut points: Vec<Point>) -> f64 {
    // Only the ends of each line of points can be the furthest apart: keep
    // those, along each axis in turn.
    for axis in 0..3 {
        let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
        let mut ends = std::collections::HashMap::<(u64, u64), [Point; 2]>::new();
        for p in points {
            ends.entry((p[u].to_bits(), p[v].to_bits()))
                .and_modify(|[low, high]| {
                    if p[axis] < low[axis] {
                        *low = p;
                    }
                    if p[axis] > high[axis] {
                        *high = p;
                    }
                })
                .or_insert([p, p]);
        }
        points = ends.into_values().flatten().collect();
    }
    let mut most = 0.0f64;
    for (i, a) in points.iter().enumerate() {
        for b in &points[i + 1..] {
            let s = sub(*a, *b);
            most = most.max(dot(s, s));
        }
    }
    most.sqrt()
}

/// The eigenvalues of a symmetric matrix, largest first (Jacobi's method).
fn eigenvalues(mut m: [[f64; 3]; 3]) -> [f64; 3] {
    for _ in 0..50 {
        let (p, q) = [(0, 1), (0, 2), (1, 2)]
            .into_iter()
            .max_by(|a, b| m[a.0][a.1].abs().total_cmp(&m[b.0][b.1].abs()))
            .unwrap_or((0, 1));
        if m[p][q].abs() < 1e-12 * (m[0][0] + m[1][1] + m[2][2]).abs() {
            break;
        }
        let theta = 0.5 * (2.0 * m[p][q]).atan2(m[q][q] - m[p][p]);
        let (s, c) = theta.sin_cos();
        for row in &mut m {
            let (a, b) = (row[p], row[q]);
            row[p] = c * a - s * b;
            row[q] = s * a + c * b;
        }
        let (a, b) = (m[p], m[q]);
        for k in 0..3 {
            m[p][k] = c * a[k] - s * b[k];
            m[q][k] = s * a[k] + c * b[k];
        }
    }
    let mut e = [m[0][0], m[1][1], m[2][2]].map(|v| v.max(0.0));
    e.sort_by(|a, b| b.total_cmp(a));
    e
}

/// Features of the outline's shape, in mm.
pub fn shape(r: &Region) -> Vec<(&'static str, f64)> {
    let (area, volume, points) = mesh(r);
    let voxel: f64 = r.spacing.iter().product();
    let n = r.count() as f64;
    let mut centre = [0.0; 3];
    let place = |p: [usize; 3]| -> Point { std::array::from_fn(|a| p[a] as f64 * r.spacing[a]) };
    for p in r.places() {
        let p = place(p);
        (0..3).for_each(|a| centre[a] += p[a] / n);
    }
    let mut spread = [[0.0; 3]; 3];
    for p in r.places() {
        let p = sub(place(p), centre);
        for a in 0..3 {
            for b in 0..3 {
                // Over n − 1, as IBSI's reference values are.
                spread[a][b] += p[a] * p[b] / (n - 1.0).max(1.0);
            }
        }
    }
    let [major, minor, least] = eigenvalues(spread).map(|v| 4.0 * v.sqrt());
    let round = (36.0 * PI * volume * volume).cbrt();
    vec![
        ("volume", n * voxel),
        ("mesh_volume", volume),
        ("surface_area", area),
        ("surface_to_volume", area / volume),
        ("compactness_1", volume / (PI.sqrt() * area.powf(1.5))),
        ("compactness_2", 36.0 * PI * volume * volume / area.powi(3)),
        ("spherical_disproportion", area / round),
        ("sphericity", round / area),
        ("maximum_diameter", diameter(points)),
        ("major_axis", major),
        ("minor_axis", minor),
        ("least_axis", least),
        ("elongation", minor / major),
        ("flatness", least / major),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ball(r: f64) -> Region {
        let n = (2.0 * r) as usize + 5;
        let c = (n / 2) as f64;
        let inside: Vec<bool> = (0..n * n * n)
            .map(|i| {
                let p = [i % n, i / n % n, i / n / n].map(|v| v as f64 - c);
                dot(p, p) <= r * r
            })
            .collect();
        Region::new([n; 3], [1.0; 3], vec![0.0; n * n * n], inside).unwrap()
    }

    #[test]
    fn a_ball_is_round() {
        let f = shape(&ball(15.0));
        let get = |n: &str| f.iter().find(|x| x.0 == n).unwrap().1;
        let v = 4.0 / 3.0 * PI * 15f64.powi(3);
        assert!((get("volume") / v - 1.0).abs() < 0.01);
        assert!((get("mesh_volume") / v - 1.0).abs() < 0.02);
        assert!(get("sphericity") > 0.88 && get("sphericity") < 1.0);
        assert!((get("maximum_diameter") - 31.0).abs() < 0.5);
        assert!((get("elongation") - 1.0).abs() < 1e-6);
    }

    #[test]
    fn every_surface_is_closed() {
        // Every way eight voxels can be filled: a closed surface has the
        // same volume wherever it is measured from.
        for bits in 1..=255u8 {
            let inside: Vec<bool> = (0..8).map(|c| bits >> c & 1 == 1).collect();
            let r = Region::new([2; 3], [1.0; 3], vec![0.0; 8], inside).unwrap();
            let (area, volume, points) = mesh(&r);
            assert!(area > 0.0 && volume > 0.0, "{bits:08b}");
            let far = Region::new(
                [3, 2, 2],
                [1.0; 3],
                vec![0.0; 12],
                (0..12)
                    .map(|i| i % 3 > 0 && r.inside[i % 3 - 1 + i / 3 * 2])
                    .collect(),
            )
            .unwrap();
            let moved = mesh(&far);
            assert!((moved.1 - volume).abs() < 1e-9, "{bits:08b}");
            assert_eq!(moved.2.len(), points.len());
        }
    }
}
