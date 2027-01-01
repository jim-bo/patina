//! One picture of an alignment, for a person to judge it by.
//!
//! On the left the whole tissue: large, the nuclei of both slides on top of
//! each other, and small, each slide alone. On the right four places up
//! close, one to a column: the fixed slide, the other slide as the
//! alignment lays it there, and the nuclei of both. Nuclei are magenta on
//! the fixed slide and green on the other, so they are white where they
//! agree.
//!
//! The places are chosen by rule, not for looks (see [`choose`]): the one
//! that is furthest off comes first, then one where the slides could not be
//! matched at all.

use std::sync::Arc;

use patina_types::{CachedSource, PatinaError, TileSource, Transform, Vec2};

use crate::preprocess::{Modality, Prepared};
use crate::validate::{self, Check, read_raw};
use crate::{Checkable, Options, features, prepare_pair};

/// Side of a small panel and the gap between panels, pixels.
pub const CELL: usize = 220;
pub const GAP: usize = 4;
/// Close-ups in a picture.
pub const PLACES: usize = 4;
/// Room above the panels for the caller's captions.
pub const HEADER: usize = 24;
/// Size of a picture: two columns of whole slides, then one to a place.
pub const WIDTH: usize = (2 + PLACES) * CELL + (1 + PLACES) * GAP;
pub const HEIGHT: usize = HEADER + 3 * CELL + 2 * GAP;

/// Width of a close-up in microns, when the slides are sharp enough.
const CLOSE_UM: f64 = 160.0;

/// Tiles kept of each slide while its picture is drawn.
const CACHE_BYTES: usize = 256 << 20;

const BACKGROUND: [u8; 3] = [24, 26, 30];
const FRAME: [u8; 3] = [255, 210, 80];

/// Within this many microns the alignment is right to the cell, and within
/// the second to a few cells: what a verified alignment's trust says.
pub const CLOSE: f64 = 5.0;
pub const NEAR: f64 = 30.0;

/// The places checked, by the colour of their dots.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counts {
    /// Blue: within [`CLOSE`], or a match on slides with no pixel size,
    /// where how far off it is can't be told in microns.
    pub close: usize,
    /// Yellow: within [`NEAR`].
    pub near: usize,
    /// Red: further off.
    pub far: usize,
    /// A ring: no match was found.
    pub unmatched: usize,
}

impl Counts {
    /// Count a place that is `error` off, and say the colour of its dot.
    fn add(&mut self, error: Option<f64>, in_um: bool) -> [u8; 3] {
        let (n, colour) = match error {
            None => (&mut self.unmatched, [230, 230, 230]),
            Some(e) if !in_um || e <= CLOSE => (&mut self.close, [80, 200, 255]),
            Some(e) if e <= NEAR => (&mut self.near, [255, 210, 80]),
            Some(_) => (&mut self.far, [255, 90, 70]),
        };
        *n += 1;
        colour
    }

    pub fn checked(&self) -> usize {
        self.matched() + self.unmatched
    }

    /// Where a match was found, however far off.
    pub fn matched(&self) -> usize {
        self.close + self.near + self.far
    }
}

/// A place shown up close.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Place {
    /// Its centre on the fixed slide, level-0 pixels.
    pub at: [f64; 2],
    /// How far off the alignment is there; none where nothing matched.
    pub check: Option<Check>,
    /// Its box on the large panel: left, top, right, bottom.
    pub frame: [usize; 4],
}

/// A finished picture, RGB, row by row.
#[derive(Debug, Clone)]
pub struct Picture {
    pub width: usize,
    pub height: usize,
    pub rgb: Vec<u8>,
    /// What the close-ups show, left to right.
    pub places: Vec<Place>,
    /// The places checked.
    pub counts: Counts,
    /// Width of a close-up, and whether it (and the errors) are in microns
    /// or in the fixed slide's pixels.
    pub close_up: f64,
    pub in_um: bool,
}

impl Picture {
    /// Top left corner of the panel in `column` (0 to 5) and `row` (0 to 2).
    pub fn corner(column: usize, row: usize) -> (usize, usize) {
        (column * (CELL + GAP), HEADER + row * (CELL + GAP))
    }

    fn put(&mut self, x: usize, y: usize, c: [u8; 3]) {
        if x < self.width && y < self.height {
            self.rgb[(y * self.width + x) * 3..][..3].copy_from_slice(&c);
        }
    }

    /// Draw a square panel of `side` pixels.
    fn panel(&mut self, (x0, y0): (usize, usize), side: usize, at: &dyn Fn(usize) -> [u8; 3]) {
        for y in 0..side {
            for x in 0..side {
                self.put(x0 + x, y0 + y, at(y * side + x));
            }
        }
    }

    /// A frame two pixels wide just inside (`x0`, `y0`) to (`x1`, `y1`).
    fn frame(&mut self, [x0, y0, x1, y1]: [usize; 4], c: [u8; 3]) {
        for y in y0..y1 {
            for x in x0..x1 {
                if x < x0 + 2 || y < y0 + 2 || x + 2 >= x1 || y + 2 >= y1 {
                    self.put(x, y, c);
                }
            }
        }
    }

    /// A dot, or a ring where nothing matched, with a dark rim.
    fn dot(&mut self, (cx, cy): (f64, f64), c: [u8; 3], ring: bool) {
        for y in 0..11 {
            for x in 0..11 {
                let (dx, dy) = (f64::from(x) - 5.0, f64::from(y) - 5.0);
                let (px, py) = (cx + dx, cy + dy);
                if px < 0.0 || py < 0.0 {
                    continue;
                }
                let r = dx.hypot(dy);
                let colour = match r {
                    r if r <= 2.0 && ring => continue,
                    r if r <= 3.6 => c,
                    r if r <= 4.8 => [0; 3],
                    _ => continue,
                };
                self.put(px as usize, py as usize, colour);
            }
        }
    }
}

/// The close-ups to show of the places that were checked: the matched one
/// that is furthest off, then the unmatched one furthest from it, then
/// whichever is furthest from those shown. After the first, the
/// places with the most tissue around them (`full`, in fifths) are
/// preferred: there is more to see.
fn choose(points: &[Vec2], found: &[Option<Check>], full: &[u8]) -> Vec<usize> {
    let mut chosen: Vec<usize> = Vec::new();
    let error = |i: &usize| found[*i].map(|c| c.error.max(c.resolution));
    let worst = (0..points.len())
        .filter(|i| found[*i].is_some())
        .max_by(|a, b| error(a).partial_cmp(&error(b)).expect("errors are numbers"));
    chosen.extend(worst);
    let far = |chosen: &[usize], among: &dyn Fn(usize) -> bool| {
        let from = |i: usize| {
            chosen
                .iter()
                .map(|c| (points[i].x - points[*c].x).hypot(points[i].y - points[*c].y))
                .fold(f64::INFINITY, f64::min)
        };
        (0..points.len())
            .filter(|i| !chosen.contains(i) && among(*i))
            .max_by(|a, b| {
                let key = |i: usize| (full[i], from(i));
                let (a, b) = (key(*a), key(*b));
                a.0.cmp(&b.0).then(a.1.total_cmp(&b.1))
            })
    };
    let unmatched = far(&chosen, &|i| found[i].is_none());
    chosen.extend(unmatched);
    while chosen.len() < PLACES {
        let Some(i) = far(&chosen, &|_| true) else {
            break;
        };
        chosen.push(i);
    }
    chosen
}

/// Draw `transform` (moving → fixed). Reads both slides, which takes about
/// as long as the check in [`crate::register`].
pub fn picture(
    fixed: Arc<dyn TileSource>,
    moving: Arc<dyn TileSource>,
    transform: &Transform,
) -> Result<Picture, PatinaError> {
    // The same tiles are read several times over.
    let kept = |s| CachedSource::new(s, CACHE_BYTES);
    let (fixed, moving) = (kept(fixed), kept(moving));
    let (fixed, moving): (&dyn TileSource, &dyn TileSource) = (&fixed, &moving);
    let opts = Options::default();
    let (f, m) = prepare_pair(fixed, moving, opts.rigid_dim, &opts)?;
    let modalities = (f.modality, m.modality);
    let kf = features::detect(&f.image, Some(&f.mask), features::DetectOptions::default());
    let c = Checkable::new(fixed, moving, &f, &kf);
    let found = validate::shifts(
        fixed, moving, transform, &c.inside, &c.points, modalities, &c.vopts,
    )?;
    let check_at = |p: &Vec2| found.iter().map(|s| s.check).find(|k| k.at == [p.x, p.y]);
    let checks: Vec<Option<Check>> = c.points.iter().map(check_at).collect();

    let mpp = |s: &dyn TileSource| s.info().microns_per_pixel.filter(|u| *u > 0.0);
    let (fu, mu, in_um) = match (mpp(fixed), mpp(moving)) {
        (Some(f), Some(m)) => (f, m, true),
        _ => (1.0, 1.0, false),
    };
    // Never finer than the coarser slide has pixels for.
    let um = (CLOSE_UM / CELL as f64).max(fu).max(mu);

    let mut out = Picture {
        width: WIDTH,
        height: HEIGHT,
        rgb: BACKGROUND.repeat(WIDTH * HEIGHT),
        places: Vec::new(),
        counts: Counts::default(),
        close_up: um * CELL as f64,
        in_um,
    };

    // The whole tissue, in a square around it. Read once: a slide without
    // smaller copies of itself has to be decoded whole for this.
    let (centre, side) = tissue_square(&f.mask, f.image.width, f.downsample);
    let big = 2 * CELL + GAP;
    let (big_ds, small_ds) = (side / big as f64, side / CELL as f64);
    let draw = Draw {
        fixed,
        moving,
        transform,
        modalities,
        ratio: fu / mu,
    };
    let whole = [
        draw.read(false, centre, big, big_ds)?,
        draw.read(true, centre, big, big_ds)?,
    ];
    let limits = [
        whole[0].limits(|i, j| on_mask(&f, Some(at(centre, big, big_ds, i, j)))),
        whole[1].limits(|i, j| on_mask(&m, transform.inverse(at(centre, big, big_ds, i, j)))),
    ];
    out.both(Picture::corner(0, 0), &whole, &limits);
    for (k, seen) in whole.iter().enumerate() {
        out.alone(Picture::corner(k, 2), &seen.halved(), limits[k]);
    }
    let on = |(x0, y0): (usize, usize), side: usize, ds: f64, p: Vec2| {
        (
            x0 as f64 + side as f64 / 2.0 + (p.x - centre.x) / ds,
            y0 as f64 + side as f64 / 2.0 + (p.y - centre.y) / ds,
        )
    };
    for (p, k) in c.points.iter().zip(&checks) {
        // No closer than the check could tell there, as its close-up says.
        let colour = out.counts.add(k.map(|k| k.error.max(k.resolution)), in_um);
        out.dot(
            on(Picture::corner(0, 2), CELL, small_ds, *p),
            colour,
            k.is_none(),
        );
    }

    let ds = um / fu;
    let full: Vec<u8> = c
        .points
        .iter()
        .map(|p| (c.inside.share(*p, CELL as f64 * ds) * 5.0).min(4.0) as u8)
        .collect();
    for (n, i) in choose(&c.points, &checks, &full).into_iter().enumerate() {
        let p = c.points[i];
        let seen = [
            draw.read(false, p, CELL, ds)?,
            draw.read(true, p, CELL, ds)?,
        ];
        for (k, s) in seen.iter().enumerate() {
            out.alone(Picture::corner(2 + n, k), s, limits[k]);
        }
        out.both(Picture::corner(2 + n, 2), &seen, &limits);
        // Where it is on the large panel, large enough to see.
        let (x, y) = on(Picture::corner(0, 0), big, big_ds, p);
        let half = (CELL as f64 * ds / big_ds / 2.0).max(8.0);
        let clamp = |v: f64, lo: usize| v.clamp(lo as f64, (lo + big) as f64) as usize;
        let frame = [
            clamp(x - half, 0),
            clamp(y - half, HEADER),
            clamp(x + half, 0),
            clamp(y + half, HEADER),
        ];
        out.frame(frame, FRAME);
        out.places.push(Place {
            at: [p.x, p.y],
            check: checks[i],
            frame,
        });
    }
    Ok(out)
}

/// Reads both slides in the fixed slide's frame.
struct Draw<'a> {
    fixed: &'a dyn TileSource,
    moving: &'a dyn TileSource,
    transform: &'a Transform,
    modalities: (Modality, Modality),
    /// Moving level-0 pixels to a fixed one.
    ratio: f64,
}

/// The place on the fixed slide of (i, j) on a panel of `side` pixels, `ds`
/// level-0 pixels each, around `centre`.
fn at(centre: Vec2, side: usize, ds: f64, i: f64, j: f64) -> Vec2 {
    let half = side as f64 / 2.0;
    Vec2::new(centre.x + (i - half) * ds, centre.y + (j - half) * ds)
}

impl Draw<'_> {
    fn read(&self, moving: bool, c: Vec2, side: usize, ds: f64) -> Result<Seen, PatinaError> {
        let on_fixed = |i: f64, j: f64| Some(at(c, side, ds, i, j));
        let on_moving = |i: f64, j: f64| self.transform.inverse(at(c, side, ds, i, j));
        let raw = if moving {
            let ds = ds * self.ratio;
            read_raw(self.moving, self.modalities.1, side, &on_moving, ds)?
        } else {
            read_raw(self.fixed, self.modalities.0, side, &on_fixed, ds)?
        };
        // Beyond the slide there is nothing to see.
        let (data, n) = raw.unwrap_or_else(|| (vec![0.0; side * side], 1));
        Ok(Seen { side, data, n })
    }
}

/// A square piece of a slide: `n` values to a pixel.
struct Seen {
    side: usize,
    data: Vec<f32>,
    n: usize,
}

/// Stain values that say how to draw a slide, over the whole of it: up close
/// alone, empty glass would be stretched into noise.
#[derive(Debug, Clone, Copy)]
struct Limits {
    glass: f32,
    /// What much of the tissue has at least.
    usual: f32,
    strong: f32,
}

impl Seen {
    fn pixel(&self, i: usize) -> &[f32] {
        &self.data[i * self.n..][..self.n]
    }

    /// `tissue` says where there is some, in panel pixels.
    fn limits(&self, tissue: impl Fn(f64, f64) -> bool) -> Limits {
        let side = self.side;
        let centre = |i: usize| ((i % side) as f64 + 0.5, (i / side) as f64 + 0.5);
        let sorted = |mut v: Vec<f32>| {
            v.sort_by(f32::total_cmp);
            move |q: f64| {
                v.get((v.len().saturating_sub(1) as f64 * q) as usize)
                    .copied()
            }
        };
        let all = sorted((0..side * side).map(|i| stain(self.pixel(i))).collect());
        let some = sorted(
            (0..side * side)
                .filter(|i| tissue(centre(*i).0, centre(*i).1))
                .map(|i| stain(self.pixel(i)))
                .collect(),
        );
        Limits {
            glass: all(0.01).unwrap_or(0.0),
            usual: some(0.2).unwrap_or(0.0),
            strong: some(0.98).or_else(|| all(1.0)).unwrap_or(1.0),
        }
    }

    /// At half the size.
    fn halved(&self) -> Self {
        let (side, n) = (CELL, self.n);
        let data = (0..side * side * n)
            .map(|k| {
                let (i, band) = (k / n, k % n);
                let (x, y) = (i % side * 2, i / side * 2);
                let v = |dx, dy| self.pixel((y + dy) * self.side + x + dx)[band];
                (v(0, 0) + v(1, 0) + v(0, 1) + v(1, 1)) / 4.0
            })
            .collect();
        Self { side, data, n }
    }
}

impl Picture {
    /// One slide as it looks: colour, or its nuclear channel in grey.
    fn alone(&mut self, corner: (usize, usize), s: &Seen, l: Limits) {
        self.panel(corner, s.side, &|i| match s.pixel(i) {
            [r, g, b] => [*r, *g, *b].map(|v| v.clamp(0.0, 255.0) as u8),
            v => [level(v[0], l.glass, l.strong); 3],
        });
    }

    /// The nuclei of both slides.
    fn both(&mut self, corner: (usize, usize), s: &[Seen; 2], l: &[Limits; 2]) {
        self.panel(corner, s[0].side, &|i| {
            let [m, g] = [0, 1].map(|k| level(stain(s[k].pixel(i)), l[k].usual, l[k].strong));
            [m, g, m]
        });
    }
}

/// Whether there is tissue at a level-0 position of a slide.
fn on_mask(p: &Prepared, at: Option<Vec2>) -> bool {
    at.is_some_and(|q| {
        let (x, y) = (q.x / p.downsample, q.y / p.downsample);
        x >= 0.0
            && y >= 0.0
            && (x as usize) < p.image.width
            && (y as usize) < p.image.height
            && p.mask[y as usize * p.image.width + x as usize]
    })
}

/// How much nuclear stain a pixel shows: optical density in colour, where
/// red light is what haematoxylin takes most of and eosin least, else the
/// channel's value.
fn stain(pixel: &[f32]) -> f32 {
    match pixel {
        [r, _, _] => -((r.max(0.0) + 1.0) / 256.0).log10(),
        _ => pixel[0],
    }
}

fn level(v: f32, black: f32, white: f32) -> u8 {
    ((v - black) / (white - black).max(1e-6) * 255.0).clamp(0.0, 255.0) as u8
}

/// The centre and side (level-0 pixels) of a square around the tissue, with
/// a little room.
fn tissue_square(mask: &[bool], width: usize, ds: f64) -> (Vec2, f64) {
    let (mut x0, mut y0, mut x1, mut y1) = (usize::MAX, usize::MAX, 0, 0);
    for (i, _) in mask.iter().enumerate().filter(|(_, m)| **m) {
        let (x, y) = (i % width, i / width);
        (x0, y0) = (x0.min(x), y0.min(y));
        (x1, y1) = (x1.max(x + 1), y1.max(y + 1));
    }
    if x1 == 0 {
        (x0, y0, x1, y1) = (0, 0, width, mask.len() / width);
    }
    let centre = Vec2::new((x0 + x1) as f64 / 2.0 * ds, (y0 + y1) as f64 / 2.0 * ds);
    (centre, (x1 - x0).max(y1 - y0) as f64 * ds * 1.06)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #983: a place 95 µm off counted as one that matched, in blue.
    #[test]
    fn places_are_counted_by_the_colour_of_their_dot() {
        let places = [
            Some(1.0),
            Some(5.0),
            Some(12.0),
            Some(95.0),
            Some(395.0),
            None,
        ];
        let mut n = Counts::default();
        let colours = places.map(|e| n.add(e, true));
        assert_eq!((n.close, n.near, n.far, n.unmatched), (2, 1, 2, 1));
        assert_eq!((n.checked(), n.matched()), (6, 5));
        assert_eq!(colours[0], colours[1]);
        assert_eq!(colours[3], colours[4]);
        assert!(colours[1] != colours[2] && colours[2] != colours[3]);
        // With no pixel size there is no telling near from far.
        let mut n = Counts::default();
        for e in places {
            n.add(e, false);
        }
        assert_eq!((n.close, n.unmatched), (5, 1));
    }

    #[test]
    fn close_ups_start_with_the_worst_and_an_unmatched_place() {
        let points: Vec<Vec2> = (0..10).map(|i| Vec2::new(f64::from(i), 0.0)).collect();
        let mut found: Vec<Option<Check>> = (0..10)
            .map(|i| {
                Some(Check {
                    at: [f64::from(i), 0.0],
                    error: if i == 3 { 40.0 } else { 1.0 },
                    score: 0.5,
                    resolution: 0.5,
                })
            })
            .collect();
        found[0] = None;
        found[4] = None;
        let mut full = [4; 10];
        assert_eq!(choose(&points, &found, &full), [3, 0, 9, 6]);
        // The edge of the tissue only when there is nothing better, or it is
        // the worst place.
        (full[0], full[3], full[9]) = (1, 1, 1);
        assert_eq!(choose(&points, &found, &full), [3, 4, 8, 6]);
        // Nothing matched: still four places to look at.
        assert_eq!(choose(&points, &[None; 10], &full).len(), PLACES);
        assert!(choose(&[], &[], &[]).is_empty());
    }
}
