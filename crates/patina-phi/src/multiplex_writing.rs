//! Made-up marker writing drawn on a real multichannel image, to test the
//! ink pass on slides nobody wrote on (no public multiplex slide with
//! writing is known).
//!
//! Ink is on the glass, so it goes into **every** channel in the same place:
//!
//! - It blocks light. Excitation and emission both cross it, so a channel
//!   keeps the square of the ink's transmission at that wavelength.
//! - Some inks also glow, by wavelength.
//! - It is out of focus. A 0.75 NA lens focused on the tissue sees a mark on
//!   the far side of a 0.17 mm coverslip through a cone about 0.1 mm in
//!   radius, and one on the back of a 1 mm slide through about 0.6 mm.
//!
//! The transmission and glow values are plausible, not measured: nobody has
//! published them for marker on tissue slides that we could find. Real
//! writing on slides without patients should replace this when there is some.

use ab_glyph::{Font, FontArc, ScaleFont, point};

use crate::images::Planes;

/// The wavelengths (nm) the ink tables are given at.
const NM: [f32; 5] = [450.0, 520.0, 565.0, 670.0, 770.0];

/// A marker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Marker {
    Black,
    Blue,
    Green,
    Red,
    /// Pale ink that glows in every channel.
    Glowing,
}

impl Marker {
    pub const ALL: [Self; 5] = [
        Self::Black,
        Self::Blue,
        Self::Green,
        Self::Red,
        Self::Glowing,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Black => "black",
            Self::Blue => "blue",
            Self::Green => "green",
            Self::Red => "red",
            Self::Glowing => "glowing",
        }
    }

    /// Lowest and highest one-way transmission at each of [`NM`].
    fn transmission(self) -> [(f32, f32); 5] {
        match self {
            Self::Black => [
                (0.05, 0.4),
                (0.05, 0.4),
                (0.05, 0.4),
                (0.1, 0.5),
                (0.2, 0.7),
            ],
            Self::Blue => [(0.5, 0.8), (0.3, 0.6), (0.1, 0.35), (0.1, 0.35), (0.4, 0.8)],
            Self::Green => [(0.2, 0.5), (0.4, 0.75), (0.2, 0.5), (0.1, 0.35), (0.4, 0.8)],
            Self::Red => [
                (0.2, 0.5),
                (0.1, 0.35),
                (0.3, 0.6),
                (0.75, 0.9),
                (0.85, 0.95),
            ],
            Self::Glowing => [(0.7, 0.95); 5],
        }
    }

    /// Lowest and highest glow at each of [`NM`], as a share of the
    /// channel's typical tissue signal.
    fn glow(self) -> [(f32, f32); 5] {
        match self {
            Self::Black => [(0.0, 0.03); 5],
            Self::Blue => [(0.0, 0.1), (0.0, 0.05), (0.0, 0.05), (0.0, 0.3), (0.0, 0.1)],
            Self::Green => [(0.0, 0.1), (0.0, 0.3), (0.0, 0.1), (0.0, 0.1), (0.0, 0.05)],
            Self::Red => [(0.0, 0.05), (0.0, 0.1), (0.2, 1.5), (0.1, 0.8), (0.0, 0.1)],
            Self::Glowing => [(0.6, 3.0); 5],
        }
    }
}

/// Where the mark is, which sets how far out of focus it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    /// On the coverslip or the tissue: blurred by 0.02 to 0.12 mm.
    Front,
    /// On the back of the slide: blurred by 0.3 to 0.6 mm.
    Back,
}

/// What to draw.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    /// A made-up name, number or date.
    Writing,
    /// A loop round something.
    Ring,
}

/// A mark that was drawn.
#[derive(Debug, Clone)]
pub struct Drawn {
    /// What was written; empty for a ring.
    pub text: String,
    /// `[left, top, right, bottom]` in the image's pixels.
    pub bbox: [f32; 4],
    /// Letter height, mm; 0 for a ring.
    pub letter_mm: f64,
    /// Share of the mark over tissue.
    pub on_tissue: f32,
    /// One-way transmission and glow of each channel.
    pub channels: Vec<(f32, f32)>,
    /// Ink at each pixel, 0 to 1, after the blur.
    pub ink: Vec<f32>,
}

/// A small deterministic random number generator.
#[derive(Debug, Clone)]
pub struct Random(pub u64);

impl Random {
    fn next(&mut self) -> u32 {
        // SplitMix64: good for any seed, including small ones.
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) >> 32) as u32
    }
    /// A whole number under `n`.
    pub fn below(&mut self, n: usize) -> usize {
        self.next() as usize % n.max(1)
    }
    fn between(&mut self, (lo, hi): (f32, f32)) -> f32 {
        lo + (hi - lo) * (self.next() as f32 / u32::MAX as f32)
    }
}

/// The wavelength each channel is seen at, guessed from its name and place:
/// a nuclear stain starts a cycle, and the channels after it go up in
/// wavelength. A slide with one nuclear stain is taken as a spectral scan
/// from 450 to 770 nm.
pub fn wavelengths(names: &[String]) -> Vec<f32> {
    let nuclear = |n: &String| {
        let n = n.to_lowercase();
        n.starts_with("dna") || n.starts_with("dapi") || n.starts_with("hoechst")
    };
    let cycles = names.iter().filter(|n| nuclear(n)).count();
    let mut at = 0;
    names
        .iter()
        .enumerate()
        .map(|(i, n)| {
            if cycles < 2 {
                return 450.0 + 320.0 * i as f32 / names.len().max(2) as f32;
            }
            at = if nuclear(n) {
                0
            } else {
                (at + 1).min(NM.len() - 1)
            };
            NM[at]
        })
        .collect()
}

fn at_wavelength(table: &[f32; 5], nm: f32) -> f32 {
    let i = NM.iter().rposition(|n| *n <= nm).unwrap_or(0).min(3);
    let t = ((nm - NM[i]) / (NM[i + 1] - NM[i])).clamp(0.0, 1.0);
    table[i] + (table[i + 1] - table[i]) * t
}

/// Draw one mark on every channel of `img`, whose pixels are `um`
/// micrometres. `dark` is the camera's level without light (0 when the
/// background was taken off). Returns `None` when nothing fits.
#[allow(clippy::too_many_arguments)]
pub fn draw(
    img: &mut Planes,
    um: f64,
    wavelengths: &[f32],
    dark: f32,
    font: &FontArc,
    marker: Marker,
    side: Side,
    shape: Shape,
    rng: &mut Random,
) -> Option<Drawn> {
    let (w, h) = (img.width as usize, img.height as usize);
    let px_mm = (um / 1000.0) as f32;
    let (iw, ih) = (w as f32 * px_mm, h as f32 * px_mm);
    let (text, letter_mm, mark, mw, mh) = match shape {
        Shape::Writing => {
            // Marker letters are about 1.5 to 5 mm tall. Shorter text, then
            // smaller letters, until it fits.
            let mut letter = rng.between((1.5, 5.0));
            let mut text = words(rng);
            let turn = rng.between((-14.0, 14.0)) + if rng.below(3) == 0 { 90.0 } else { 0.0 };
            loop {
                let (m, mw, mh) = lettering(font, &text, letter / px_mm, turn);
                if (mw as f32) < 0.95 * w as f32 && (mh as f32) < 0.95 * h as f32 {
                    break (text, f64::from(letter), m, mw, mh);
                }
                if text.chars().count() > 6 {
                    text = text.chars().take(text.chars().count() - 2).collect();
                } else if letter > 1.5 {
                    letter = (letter * 0.85).max(1.5);
                } else {
                    return None;
                }
            }
        }
        Shape::Ring => {
            let r = rng.between((2.5, 6.0)).min(0.36 * iw.min(ih));
            let (m, mw, mh) = ring(r / px_mm, rng.between((0.3, 0.9)) / px_mm, rng);
            (String::new(), 0.0, m, mw, mh)
        }
    };
    if mw >= w || mh >= h {
        return None;
    }
    // Where the tissue is: brighter than the image's darker part in most
    // channels. The mark goes where it covers the most tissue out of a few
    // random places.
    let tissue = tissue(img);
    let ink_total: f32 = mark.iter().sum();
    let mut best = (-1.0f32, 0, 0);
    for _ in 0..40 {
        let (x0, y0) = (rng.below(w - mw), rng.below(h - mh));
        let mut on = 0.0;
        for y in (0..mh).step_by(3) {
            for x in (0..mw).step_by(3) {
                if tissue[(y0 + y) * w + x0 + x] {
                    on += mark[y * mw + x];
                }
            }
        }
        let on = (on * 9.0 / ink_total.max(1.0)).min(1.0);
        if on > best.0 {
            best = (on, x0, y0);
        }
        if on > 0.85 {
            break;
        }
    }
    let (on_tissue, x0, y0) = best;
    let mut ink = vec![0f32; w * h];
    for y in 0..mh {
        ink[(y0 + y) * w + x0..][..mw].copy_from_slice(&mark[y * mw..][..mw]);
    }
    let blur_mm = rng.between(match side {
        Side::Front => (0.02, 0.12),
        Side::Back => (0.3, 0.6),
    });
    let ink = disc_blur(&ink, w, h, blur_mm / px_mm);
    let density = rng.between((0.8, 1.0));
    let pick = |t: [(f32, f32); 5], rng: &mut Random| t.map(|r| rng.between(r));
    let (pass, glow) = (pick(marker.transmission(), rng), pick(marker.glow(), rng));
    let mut channels = Vec::with_capacity(img.planes.len());
    for (plane, nm) in img.planes.iter_mut().zip(wavelengths) {
        let t = at_wavelength(&pass, *nm);
        let g = at_wavelength(&glow, *nm);
        channels.push((t, g));
        let mut some: Vec<f32> = plane
            .iter()
            .zip(&tissue)
            .step_by(7)
            .filter(|(v, on)| **on && v.is_finite())
            .map(|(v, _)| v - dark)
            .collect();
        some.sort_unstable_by(f32::total_cmp);
        let level = some.get(some.len() / 2).copied().unwrap_or(0.0).max(1.0);
        for (v, m) in plane.iter_mut().zip(&ink) {
            // Nothing was scanned there.
            if *m <= 0.0 || v.is_nan() || *v <= 0.0 {
                continue;
            }
            let m = m * density;
            let one_way = 1.0 - m + m * t;
            let signal = (*v - dark).max(0.0) * one_way * one_way + m * g * level;
            *v = (dark.min(*v) + signal).max(1.0);
        }
    }
    let r = (blur_mm / px_mm * 0.5) as usize;
    Some(Drawn {
        text,
        bbox: [
            x0.saturating_sub(r) as f32,
            y0.saturating_sub(r) as f32,
            (x0 + mw + r).min(w) as f32,
            (y0 + mh + r).min(h) as f32,
        ],
        letter_mm,
        on_tissue,
        channels,
        ink,
    })
}

const FIRST: [&str; 10] = [
    "Marlow",
    "Odette",
    "Quillon",
    "Tamsin",
    "Barnaby",
    "Ilse",
    "Corwin",
    "Perpetua",
    "Jory",
    "Wilhelmina",
];
const LAST: [&str; 10] = [
    "Vandersloot",
    "Pemberwick",
    "Trellis",
    "Ashgrove",
    "Mirabeau",
    "Fenwright",
    "Dunmore",
    "Okafor",
    "Li",
    "Strand",
];

/// Something a person might write on a slide, all made up.
fn words(rng: &mut Random) -> String {
    let (first, last) = (FIRST[rng.below(10)], LAST[rng.below(10)]);
    match rng.below(5) {
        0 => format!("{first} {last}"),
        1 => format!("{last}, {}", &first[..1]),
        2 => format!("S{}-{}", 31 + rng.below(40), 1000 + rng.below(90_000)),
        3 => format!(
            "{}/{}/{}",
            1 + rng.below(12),
            1 + rng.below(28),
            31 + rng.below(49)
        ),
        _ => format!("MRN {}", 100_000 + rng.below(900_000)),
    }
}

/// Text with capitals `cap_px` tall, turned by `degrees`: the ink (0 to 1),
/// its width and its height.
fn lettering(font: &FontArc, text: &str, cap_px: f32, degrees: f32) -> (Vec<f32>, usize, usize) {
    // Size the font by the real height of a capital.
    let probe = font
        .glyph_id('H')
        .with_scale_and_position(1000.0, point(0.0, 0.0));
    let tall = font
        .outline_glyph(probe)
        .map_or(700.0, |g| g.px_bounds().height());
    let scale = cap_px / tall * 1000.0;
    let scaled = font.as_scaled(scale);
    let (mut x, mut last) = (0.0f32, None);
    let mut glyphs = Vec::new();
    for c in text.chars() {
        let id = font.glyph_id(c);
        if let Some(l) = last {
            x += scaled.kern(l, id);
        }
        if let Some(g) = font.outline_glyph(id.with_scale_and_position(scale, point(x, 0.0))) {
            glyphs.push(g);
        }
        x += scaled.h_advance(id);
        last = Some(id);
    }
    let bounds = glyphs.iter().map(|g| g.px_bounds()).fold(
        [f32::MAX, f32::MAX, f32::MIN, f32::MIN],
        |[l, t, r, b], q| {
            [
                l.min(q.min.x),
                t.min(q.min.y),
                r.max(q.max.x),
                b.max(q.max.y),
            ]
        },
    );
    let [l, t, r, b] = bounds;
    let (fw, fh) = (
        (r - l).max(1.0).ceil() as usize + 2,
        (b - t).max(1.0).ceil() as usize + 2,
    );
    let mut flat = vec![0f32; fw * fh];
    for g in &glyphs {
        let q = g.px_bounds();
        let (ox, oy) = ((q.min.x - l) as usize, (q.min.y - t) as usize);
        g.draw(|gx, gy, v| {
            let (px, py) = (ox + gx as usize, oy + gy as usize);
            if px < fw && py < fh {
                let o = &mut flat[py * fw + px];
                *o = o.max(v);
            }
        });
    }
    let (sin, cos) = degrees.to_radians().sin_cos();
    let (fx, fy) = (fw as f32, fh as f32);
    let tw = (fx * cos.abs() + fy * sin.abs()).ceil() as usize;
    let th = (fx * sin.abs() + fy * cos.abs()).ceil() as usize;
    let mut out = vec![0f32; tw * th];
    for y in 0..th {
        for x in 0..tw {
            let (dx, dy) = (x as f32 - tw as f32 / 2.0, y as f32 - th as f32 / 2.0);
            let sx = dx * cos + dy * sin + fx / 2.0;
            let sy = dy * cos - dx * sin + fy / 2.0;
            if sx >= 0.0 && sy >= 0.0 && (sx as usize) < fw && (sy as usize) < fh {
                out[y * tw + x] = flat[sy as usize * fw + sx as usize];
            }
        }
    }
    (out, tw, th)
}

/// An uneven loop of radius about `r` drawn with a stroke `width` wide.
fn ring(r: f32, width: f32, rng: &mut Random) -> (Vec<f32>, usize, usize) {
    let half = width / 2.0;
    let side = (2.0 * (r * 1.1 + half) + 4.0) as usize;
    let mut out = vec![0f32; side * side];
    let (squash, a, b) = (
        rng.between((0.7, 1.0)),
        rng.between((0.0, 6.0)),
        rng.between((0.0, 6.0)),
    );
    let mid = side as f32 / 2.0;
    let steps = (r * 7.0) as usize;
    for i in 0..=steps {
        let q = i as f32 / steps as f32 * 6.4;
        let rr = r * (0.95 + 0.05 * (3.0 * q + a).sin());
        let (cx, cy) = (
            mid + rr * q.cos(),
            mid + rr * squash * (1.0 + 0.04 * (2.0 * q + b).sin()) * q.sin(),
        );
        for y in (cy - half).max(0.0) as usize..=((cy + half) as usize).min(side - 1) {
            for x in (cx - half).max(0.0) as usize..=((cx + half) as usize).min(side - 1) {
                if (x as f32 - cx).hypot(y as f32 - cy) <= half {
                    out[y * side + x] = 1.0;
                }
            }
        }
    }
    (out, side, side)
}

/// Pixels over tissue: well above the darker part in most channels.
fn tissue(img: &Planes) -> Vec<bool> {
    let mut votes = vec![0u16; img.planes[0].len()];
    for p in &img.planes {
        let mut some: Vec<f32> = p.iter().step_by(11).copied().filter(|v| *v > 0.0).collect();
        some.sort_unstable_by(f32::total_cmp);
        let Some(low) = some.get(some.len() / 10) else {
            continue;
        };
        for (n, v) in votes.iter_mut().zip(p) {
            *n += u16::from(*v > low * 1.25);
        }
    }
    let need = (img.planes.len() / 2) as u16;
    votes.iter().map(|n| *n > need).collect()
}

/// Average over a disc of radius `r` pixels.
fn disc_blur(src: &[f32], w: usize, h: usize, r: f32) -> Vec<f32> {
    if r < 0.5 {
        return src.to_vec();
    }
    // Running sums along each row, then one stretch per row of the disc.
    let mut sums = vec![0f64; (w + 1) * h];
    for y in 0..h {
        for x in 0..w {
            sums[y * (w + 1) + x + 1] = sums[y * (w + 1) + x] + f64::from(src[y * w + x]);
        }
    }
    let reach = r.floor() as i64;
    let rows: Vec<(i64, i64)> = (-reach..=reach)
        .map(|dy| (dy, (r * r - (dy * dy) as f32).sqrt() as i64))
        .collect();
    let area: i64 = rows.iter().map(|(_, half)| 2 * half + 1).sum();
    let mut out = vec![0f32; w * h];
    for y in 0..h {
        for x in 0..w {
            let mut s = 0.0;
            for (dy, half) in &rows {
                let yy = y as i64 + dy;
                if yy < 0 || yy >= h as i64 {
                    continue;
                }
                let base = yy as usize * (w + 1);
                let lo = (x as i64 - half).max(0) as usize;
                let hi = ((x as i64 + half + 1) as usize).min(w);
                s += sums[base + hi] - sums[base + lo];
            }
            out[y * w + x] = (s / area as f64) as f32;
        }
    }
    out
}
