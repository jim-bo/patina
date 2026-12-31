//! Marker ink on a slide overview, sorted by whether it could carry
//! something a person wrote.
//!
//! The pass finds solid marker-coloured ink, splits it into parts, measures
//! each part in millimetres (from the slide's pixel size, not as a fraction
//! of the overview) and sorts what it finds into three classes:
//!
//! - **speck**: too small to write in (shorter than [`SPECK_MAX_MM`] or
//!   with less than [`MIN_INK_MM2`] of ink). Kept in the report only.
//! - **pen mark**: a stroke, dot, loop or ring: circling, arrows, edge
//!   lines. Worth one low-cost look per slide.
//! - **possible writing**: marks the size of letters or digits
//!   ([`CHAR_MIN_MM`] to [`CHAR_MAX_MM`]) with several parts in a row, a
//!   single part with far more stroke than its size (joined-up writing),
//!   light text knocked out of a dark patch (a label or sticker), a band of
//!   any marker colour that crosses as many strokes as letters would (see
//!   [`written_lines`]), or a letter-sized mark cut off by the edge of the
//!   scan. These get a closer look, and OCR when a reader is loaded.
//!
//! The thresholds and how they were chosen are in `docs/phi.md` ("Ink on
//! the slide"); the evaluation on TCGA slides is in `crates/patina-phi/eval`.

use crate::images::Rgb;

/// The ink rules' version, recorded in the report's engines.
pub const RULES: &str = "2026-12-30: eosin beside glass is not a worn red line without ink on it";

/// Overview pixels finer than this are averaged to about this size before
/// classifying, so stained nuclei blur into the tissue around them.
pub const WORK_UM: f64 = 4.0;
/// Level-0 pixel size assumed when a slide records none: 40x scanners'
/// 0.25 µm. A slide scanned coarser then reads as smaller marks (fewer
/// questions), never larger.
pub const ASSUMED_MPP: f64 = 0.25;
/// Marks whose longest side is shorter than this are specks: the smallest
/// legible marker digits measured on TCGA slides are about 1.5 mm tall.
pub const SPECK_MAX_MM: f64 = 1.0;
/// Marks with less ink than this (a 0.1 × 0.1 mm smear) are specks.
pub const MIN_INK_MM2: f64 = 0.01;
/// Letters and digits written in marker on a slide: about 1 to 5 mm tall
/// (up to 8 mm for a capital or a sprawling digit).
pub const CHAR_MIN_MM: f64 = 1.0;
/// See [`CHAR_MIN_MM`].
pub const CHAR_MAX_MM: f64 = 8.0;
/// A loop or arc at least this long is a ring round tissue, not a letter.
pub const RING_MIN_MM: f64 = 5.0;
/// Red ink counts only as a thin line at least this long (measured along
/// the line): a ring or arc.
pub const RED_MIN_MM: f64 = 6.0;
/// Eosin passes for red ink pixel by pixel, in flecks that growing joins into
/// long lines: the muscle in the wall of an artery makes a ring. A grown line
/// is ink when ink covers at least this share of it, ...
const RED_SOLID: f64 = 0.15;
/// ... or this share of it is a deeper red than eosin, ...
const RED_DEEP: f64 = 0.03;
/// ... or this share of it is clear glass: a worn line beside the tissue. How
/// the three were chosen is in `eval/ink-red.md`.
const RED_GLASS: f64 = 0.35;
/// A worn line still has this share of ink, bright or deep, on it: the one
/// found on real slides has 5%. Eosin along the splits of a nerve or a muscle,
/// where the glass shows through, had 0.7% (`eval/ink-red.md`).
const RED_WORN: f64 = 0.01;
/// Scarlet lines from this length count when at least [`RED_GLASS_ROUND`] of
/// what lies round them is clear glass.
const RED_GLASS_MM: f64 = 2.5;
const RED_GLASS_ROUND: f64 = 0.7;
/// Pen-mark parts closer than this are boxed together.
pub const PEN_MERGE_MM: f64 = 1.5;
/// A letter or digit fills at least this much of its box (a 0.2 mm stroke
/// in a 3 mm box covers about 13%); sparser parts are pieces of long thin
/// lines such as a ring.
const MIN_CHAR_FILL: f64 = 0.08;
/// A joined-up word: longer than one letter, no longer than a line of
/// writing across a slide's label end.
pub const WORD_MIN_MM: f64 = 4.0;
/// See [`WORD_MIN_MM`].
pub const WORD_MAX_MM: f64 = 40.0;
/// Outline length over twice the long side: 1 for a straight stroke,
/// about 2 for cursive or a cross, π for a circle.
const WORD_COMPLEXITY: f64 = 1.8;
/// Ink over box area for a word: measured 0.15-0.2 on TCGA handwriting;
/// rings and arcs 0.03-0.10.
const WORD_MIN_FILL: f64 = 0.12;
/// Straight marks narrower than this are scratches or edges, not marker.
const MIN_STROKE_MM: f64 = 0.2;
/// Marker strokes are about 0.2-0.5 mm wide (fine to broad tip); writing
/// with strokes wider than this is a blot or a smear over tissue.
pub const MAX_STROKE_MM: f64 = 1.2;
/// Strokes broken by less than this are joined before splitting into parts.
const CLOSE_MM: f64 = 0.25;
/// Most boxes kept per class (specks: in the report only).
const MAX_MARKS: usize = 64;

/// What a mark could carry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum InkClass {
    /// Too small to write in.
    Speck,
    /// A stroke, dot, loop or ring.
    PenMark,
    /// Letter- or digit-sized marks that could be writing.
    Writing,
}

impl InkClass {
    /// `speck`, `pen-mark` or `writing`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Speck => "speck",
            Self::PenMark => "pen-mark",
            Self::Writing => "writing",
        }
    }
}

/// One mark: its class, its box in the given image's pixels
/// (`[left, top, right, bottom]`) and its size.
#[derive(Debug, Clone, PartialEq)]
pub struct InkMark {
    pub class: InkClass,
    pub bbox: [f32; 4],
    /// Box width and height in mm.
    pub size_mm: [f64; 2],
    /// Ink in the mark, mm².
    pub ink_mm2: f64,
    /// Separate parts boxed together.
    pub parts: usize,
    /// A loop or long arc: a ring drawn round something.
    pub ring: bool,
}

/// Marker ink on an overview whose pixels are `um_per_px` micrometres,
/// classed and boxed. Writing comes first, then pen marks, then specks.
pub fn ink_marks(img: &Rgb, um_per_px: f64) -> Vec<InkMark> {
    let um_in = if um_per_px.is_finite() && um_per_px > 0.0 {
        um_per_px
    } else {
        ASSUMED_MPP * 16.0
    };
    // Average down to about WORK_UM per pixel when the overview is finer.
    let k = ((WORK_UM / um_in).floor() as u32).max(1);
    let small;
    let img = if k > 1 {
        small = shrink(img, k);
        &small
    } else {
        img
    };
    let um = um_in * f64::from(k);
    let (w, h) = (img.width as usize, img.height as usize);
    if w < 3 || h < 3 {
        return Vec::new();
    }
    let px_mm = um / 1000.0;
    let mm2 = px_mm * px_mm;
    let r = ((CLOSE_MM * 1000.0 / um).round() as usize).max(1);
    let mut pens: Vec<Part> = Vec::new();
    // Red: only long thin lines (rings and arcs round tissue) count.
    {
        let solid = solid_mask(img, is_red_ink);
        let closed = dilate(&solid, w, h, r);
        let (labels, n_labels) = label(&closed, w, h);
        for mut p in measure(&labels, n_labels, &solid, w, h) {
            let (pw, ph) = p.size_px();
            // Length along the line: half its outline.
            let length_mm = p.closed_perimeter as f64 / 2.0 * px_mm;
            if p.n == 0 || length_mm < RED_MIN_MM || !p.ring_like {
                continue;
            }
            if scanner_band(&p, w, h, pw.min(ph) as f64 * px_mm) || is_red_stain(&p, &labels, img) {
                continue;
            }
            p.ring = pw.max(ph) as f64 * px_mm >= RING_MIN_MM;
            pens.push(p);
        }
    }
    pens.extend(red_on_glass(img, um));
    let solid = solid_mask(img, is_ink);
    let closed = dilate(&solid, w, h, r);
    let (labels, n_labels) = label(&closed, w, h);
    let parts = measure(&labels, n_labels, &solid, w, h);

    let mut specks: Vec<Part> = Vec::new();
    let mut writing: Vec<Vec<Part>> = Vec::new();
    let mut chars: Vec<Part> = Vec::new();
    for mut p in parts {
        if p.n == 0 {
            continue;
        }
        let (pw, ph) = p.size_px();
        let long = pw.max(ph) as f64 * px_mm;
        let short = pw.min(ph) as f64 * px_mm;
        let ink_mm2 = p.n as f64 * mm2;
        if scanner_band(&p, w, h, short) {
            continue;
        }
        // Ink scattered thinly over the grown part is dots of stain that
        // the growing joined up, not a stroke: a 0.2 mm stroke covers about
        // a quarter of its grown part, a dotted line a few hundredths, and
        // stain scatter under 1%. Marks narrower than a marker stroke are
        // scratches, fibres or the coverslip's edge.
        let scattered = (p.n as f64) < 0.01 * p.closed_n as f64;
        if long < SPECK_MAX_MM || ink_mm2 < MIN_INK_MM2 || short < MIN_STROKE_MM || scattered {
            specks.push(p);
            continue;
        }
        holes(&mut p, &labels, w, h, mm2);
        let area = (pw * ph) as f64;
        let fill = p.n as f64 / area;
        // Stroke length over size: about 1 for a line, π for a loop, more
        // for joined-up writing. Measured on the grown outline, so texture
        // inside a broad stroke over tissue does not count as stroke.
        let (cw, ch) = (p.cx1 + 1 - p.cx0, p.cy1 + 1 - p.cy0);
        let complexity = (p.closed_perimeter as f64 / 2.0) / cw.max(ch) as f64;
        // Stroke width: area over half the outline, less the growth.
        let stroke_mm = ((2.0 * p.closed_n as f64 / p.closed_perimeter.max(1) as f64)
            - 2.0 * r as f64)
            .max(0.0)
            * px_mm;
        let is_loop = p.biggest_hole as f64 >= 0.25 * area && fill <= 0.35;
        p.ring = is_loop && long >= RING_MIN_MM;
        if fill >= 0.6 && long >= 3.0 && p.text_holes >= 2 {
            // Light marks knocked out of a dark patch: printed text on a
            // label or sticker over the glass.
            writing.push(vec![p]);
        } else if !is_loop
            && (CHAR_MIN_MM..=CHAR_MAX_MM).contains(&short)
            && (WORD_MIN_MM..=WORD_MAX_MM).contains(&long)
            && complexity >= WORD_COMPLEXITY
            && (WORD_MIN_FILL..0.5).contains(&fill)
            && stroke_mm <= MAX_STROKE_MM
            && (p.biggest_hole as f64) < 0.05 * area
            && !two_colours(&p, &labels, &solid, img, w)
        {
            // One part bigger than a letter that winds back and forth and
            // covers its box densely: joined-up words. A ring or arc covers
            // its box thinly or encloses much of it, a dot or blot covers it
            // solidly, and a word is written with one pen. When it is no
            // bigger than a letter it joins the letters round it.
            if long <= CHAR_MAX_MM {
                p.fill = fill;
                p.wordy = true;
                chars.push(p);
            } else {
                writing.push(vec![p]);
            }
        } else if (CHAR_MIN_MM..=CHAR_MAX_MM).contains(&long) && fill >= MIN_CHAR_FILL {
            p.fill = fill;
            chars.push(p);
        } else {
            pens.push(p);
        }
    }
    // Letter-sized parts in a row, or with a word among them, are writing;
    // on their own, pen marks.
    for group in groups(chars, px_mm) {
        if is_text_row(&group) || group.iter().any(|p| p.wordy) {
            writing.push(group);
        } else {
            pens.extend(group);
        }
    }
    let lines = written_lines(img, um);
    // A pen mark inside a line of writing is part of it.
    pens.retain(|p| !lines.iter().any(|l| covers(l, p)));
    writing.push(lines);
    let mut out: Vec<InkMark> = Vec::new();
    let merge_px = PEN_MERGE_MM / px_mm;
    for (class, boxes) in [
        (
            InkClass::Writing,
            merge(writing.into_iter().flatten().collect(), 2.0 * merge_px),
        ),
        (InkClass::PenMark, merge(pens, merge_px)),
        (
            InkClass::Speck,
            specks.into_iter().map(|p| vec![p]).collect(),
        ),
    ] {
        for parts in boxes.into_iter().take(MAX_MARKS) {
            let (x0, y0, x1, y1) = parts
                .iter()
                .fold((usize::MAX, usize::MAX, 0, 0), |(a, b, c, d), p| {
                    (a.min(p.x0), b.min(p.y0), c.max(p.x1), d.max(p.y1))
                });
            let s = k as f32;
            out.push(InkMark {
                class,
                bbox: [
                    x0 as f32 * s,
                    y0 as f32 * s,
                    ((x1 + 1) as f32 * s).min(w as f32 * s),
                    ((y1 + 1) as f32 * s).min(h as f32 * s),
                ],
                size_mm: [(x1 + 1 - x0) as f64 * px_mm, (y1 + 1 - y0) as f64 * px_mm],
                ink_mm2: parts.iter().map(|p| p.n).sum::<usize>() as f64 * mm2,
                parts: parts.len(),
                ring: parts.iter().any(|p| p.ring)
                    || (class == InkClass::PenMark
                        && (x1 + 1 - x0).max(y1 + 1 - y0) as f64 * px_mm >= 2.0 * RING_MIN_MM
                        && parts.iter().any(|p| p.ring_like)),
            });
        }
    }
    out
}

/// Whether a pixel looks like marker ink rather than stained tissue,
/// glass or missing data:
///
/// - black: value below 0.22 and not strongly coloured;
/// - dull dark marker (blue-grey, grey): value below 0.50, saturation
///   below 0.25 (stained tissue that dark is saturated purple or brown);
/// - green or blue: hue 70–220° with saturation at least 0.30. Hematoxylin
///   sits at about 220–300°, eosin at 300–360°, DAB brown at 20–40°.
///
/// Pure black (no channel above 8) is a missing tile, not ink. Red marker
/// is left out: blood and eosin share its hue, so it is told by shape (see
/// [`is_red_ink`] and [`written_lines`]).
pub fn is_ink(p: [u8; 3]) -> bool {
    ink_colour(p).is_some()
}

/// Marker colours told apart, so a mark drawn with two pens is not taken
/// for one word.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Colour {
    Dark,
    Green,
    Blue,
}

/// The marker colour of a pixel, if it looks like ink (see [`is_ink`]).
fn ink_colour(p: [u8; 3]) -> Option<Colour> {
    let (r, g, b) = (f32::from(p[0]), f32::from(p[1]), f32::from(p[2]));
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    // Black with no channel above 8 is a missing tile, not ink.
    if max <= 8.0 {
        return None;
    }
    let v = max / 255.0;
    let s = (max - min) / max;
    let d = max - min;
    let h = if d <= 0.0 {
        0.0
    } else if max == r {
        60.0 * ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    // Melanin, haemosiderin and DAB are dark brown: hue 0-45°. Black
    // marker can look warm too, but it is darker than any pigment.
    let brown = h < 45.0 && s >= 0.12 && v >= 0.14;
    if v < 0.28 && s < 0.45 && !brown {
        return Some(Colour::Dark);
    }
    if v < 0.50 && s < 0.25 && !brown && (s < 0.12 || (150.0..=300.0).contains(&h)) {
        return Some(Colour::Dark);
    }
    if v < 0.15 {
        return None;
    }
    // Green and blue-green: nothing in H&E. Even pale marker counts.
    if (70.0..220.0).contains(&h) && s >= 0.20 {
        return Some(Colour::Green);
    }
    // Blue: hematoxylin reaches 220-250° too, but never this saturated.
    ((220.0..=250.0).contains(&h) && s >= 0.55).then_some(Colour::Blue)
}

/// Bright pinkish red, as red marker over glass looks. Blood and dense
/// eosin can look the same, so red only counts as a long thin line (see
/// [`RED_MIN_MM`]).
pub fn is_red_ink(p: [u8; 3]) -> bool {
    let (r, g, b) = (f32::from(p[0]), f32::from(p[1]), f32::from(p[2]));
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    if max < 191.0 || max != r {
        return false;
    }
    let s = (max - min) / max;
    // Red marker is a pinkish red (hue about 340-350°); blood is
    // scarlet (352-360°) and eosin paler.
    if g >= b {
        return false;
    }
    let h = 360.0 - 60.0 * (b - g) / (max - min);
    s >= 0.55 && (325.0..=351.0).contains(&h)
}

/// The image averaged over `k` by `k` blocks.
fn shrink(img: &Rgb, k: u32) -> Rgb {
    let (w, h) = (img.width / k, img.height / k);
    let mut pixels = vec![0u8; (w * h * 3) as usize];
    let kk = k * k;
    for y in 0..h {
        for x in 0..w {
            let mut sum = [0u32; 3];
            for yy in y * k..(y + 1) * k {
                let row = (yy * img.width * 3) as usize;
                for xx in x * k..(x + 1) * k {
                    let i = row + (xx * 3) as usize;
                    for c in 0..3 {
                        sum[c] += u32::from(img.pixels[i + c]);
                    }
                }
            }
            let o = ((y * w + x) * 3) as usize;
            for c in 0..3 {
                pixels[o + c] = (sum[c] / kk) as u8;
            }
        }
    }
    Rgb {
        width: w,
        height: h,
        pixels,
    }
}

/// Pixels that pass `test` along with their eight neighbours. A marker
/// lays down strokes several pixels wide; stained tissue that happens to
/// be marker-coloured comes out as single scattered pixels.
fn solid_mask(img: &Rgb, test: fn([u8; 3]) -> bool) -> Vec<bool> {
    let (w, h) = (img.width as usize, img.height as usize);
    let ink: Vec<bool> = img
        .pixels
        .as_chunks::<3>()
        .0
        .iter()
        .map(|p| test(*p))
        .collect();
    let mut solid = vec![false; w * h];
    for y in 1..h - 1 {
        for x in 1..w - 1 {
            solid[y * w + x] = (y - 1..=y + 1).all(|yy| (x - 1..=x + 1).all(|xx| ink[yy * w + xx]));
        }
    }
    solid
}

/// A mask grown by `r` pixels (a square of side `2r + 1`).
pub(crate) fn dilate(mask: &[bool], w: usize, h: usize, r: usize) -> Vec<bool> {
    let pass = |src: &[bool], len: usize, lines: usize, at: &dyn Fn(usize, usize) -> usize| {
        let mut out = vec![false; src.len()];
        for line in 0..lines {
            let mut count = 0usize;
            // Window [i - r, i + r]: add i + r, drop i - r - 1.
            for i in 0..len.min(r) {
                count += usize::from(src[at(line, i)]);
            }
            for i in 0..len {
                if i + r < len {
                    count += usize::from(src[at(line, i + r)]);
                }
                if i > r {
                    count -= usize::from(src[at(line, i - r - 1)]);
                }
                out[at(line, i)] = count > 0;
            }
        }
        out
    };
    let rows = pass(mask, w, h, &|y, x| y * w + x);
    pass(&rows, h, w, &|x, y| y * w + x)
}

/// Connected parts (8-connected) of a mask: a label per pixel (0 for none)
/// and the number of parts.
pub(crate) fn label(mask: &[bool], w: usize, h: usize) -> (Vec<u32>, usize) {
    let mut labels = vec![0u32; w * h];
    let mut n = 0u32;
    let mut stack = Vec::new();
    for start in 0..w * h {
        if !mask[start] || labels[start] != 0 {
            continue;
        }
        n += 1;
        labels[start] = n;
        stack.push(start);
        while let Some(i) = stack.pop() {
            let (x, y) = (i % w, i / w);
            for ny in y.saturating_sub(1)..=(y + 1).min(h - 1) {
                for nx in x.saturating_sub(1)..=(x + 1).min(w - 1) {
                    let j = ny * w + nx;
                    if mask[j] && labels[j] == 0 {
                        labels[j] = n;
                        stack.push(j);
                    }
                }
            }
        }
    }
    (labels, n as usize)
}

/// One connected part of the ink.
#[derive(Debug, Clone, Default)]
pub(crate) struct Part {
    pub(crate) id: u32,
    /// Solid ink pixels (before closing).
    pub(crate) n: usize,
    /// Box of the solid ink, inclusive.
    pub(crate) x0: usize,
    pub(crate) y0: usize,
    pub(crate) x1: usize,
    pub(crate) y1: usize,
    /// Box of the closed part, inclusive.
    pub(crate) cx0: usize,
    pub(crate) cy0: usize,
    pub(crate) cx1: usize,
    pub(crate) cy1: usize,
    /// Solid pixels with a 4-neighbour that is not solid.
    pub(crate) perimeter: usize,
    /// Closed (grown) pixels, and those with a 4-neighbour outside: the
    /// outline of the stroke without the texture inside it.
    pub(crate) closed_n: usize,
    pub(crate) closed_perimeter: usize,
    /// Largest enclosed background region, pixels.
    pub(crate) biggest_hole: usize,
    /// Enclosed regions the size of a printed character's counter or more.
    pub(crate) text_holes: usize,
    pub(crate) fill: f64,
    pub(crate) ring: bool,
    /// Thin and long: a stroke that may be part of a ring.
    pub(crate) ring_like: bool,
    /// Shaped like a joined-up word on its own.
    pub(crate) wordy: bool,
}

impl Part {
    pub(crate) fn size_px(&self) -> (usize, usize) {
        (self.x1 + 1 - self.x0, self.y1 + 1 - self.y0)
    }
}

pub(crate) fn measure(labels: &[u32], n: usize, solid: &[bool], w: usize, h: usize) -> Vec<Part> {
    let mut parts: Vec<Part> = (0..=n)
        .map(|i| Part {
            id: i as u32,
            x0: usize::MAX,
            y0: usize::MAX,
            cx0: usize::MAX,
            cy0: usize::MAX,
            ..Part::default()
        })
        .collect();
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            let l = labels[i] as usize;
            if l == 0 {
                continue;
            }
            let p = &mut parts[l];
            p.cx0 = p.cx0.min(x);
            p.cy0 = p.cy0.min(y);
            p.cx1 = p.cx1.max(x);
            p.cy1 = p.cy1.max(y);
            p.closed_n += 1;
            let outline = x == 0
                || y == 0
                || x + 1 == w
                || y + 1 == h
                || labels[i - 1] as usize != l
                || labels[i + 1] as usize != l
                || labels[i - w] as usize != l
                || labels[i + w] as usize != l;
            p.closed_perimeter += usize::from(outline);
            if solid[i] {
                p.n += 1;
                p.x0 = p.x0.min(x);
                p.y0 = p.y0.min(y);
                p.x1 = p.x1.max(x);
                p.y1 = p.y1.max(y);
                let edge = x == 0
                    || y == 0
                    || x + 1 == w
                    || y + 1 == h
                    || !solid[i - 1]
                    || !solid[i + 1]
                    || !solid[i - w]
                    || !solid[i + w];
                p.perimeter += usize::from(edge);
            }
        }
    }
    parts.remove(0);
    for p in &mut parts {
        let (pw, ph) = (
            p.x1.wrapping_add(1).wrapping_sub(p.x0),
            p.y1.wrapping_add(1).wrapping_sub(p.y0),
        );
        if p.n > 0 {
            p.ring_like = (p.n as f64) / ((pw * ph) as f64) < 0.35;
        }
    }
    parts
}

/// Enclosed background inside a part: everything in its box that the
/// outside cannot reach without crossing the part.
pub(crate) fn holes(p: &mut Part, labels: &[u32], w: usize, h: usize, mm2: f64) {
    let (x0, y0) = (p.cx0.saturating_sub(1), p.cy0.saturating_sub(1));
    let (x1, y1) = ((p.cx1 + 1).min(w - 1), (p.cy1 + 1).min(h - 1));
    let (bw, bh) = (x1 + 1 - x0, y1 + 1 - y0);
    let mine = |bx: usize, by: usize| labels[(y0 + by) * w + x0 + bx] == p.id;
    // 0 unseen, 1 outside, 2 hole (counted).
    let mut seen = vec![0u8; bw * bh];
    let mut stack = Vec::new();
    for by in 0..bh {
        for bx in 0..bw {
            if (bx == 0 || by == 0 || bx + 1 == bw || by + 1 == bh) && !mine(bx, by) {
                seen[by * bw + bx] = 1;
                stack.push((bx, by));
            }
        }
    }
    let fill = |stack: &mut Vec<(usize, usize)>, seen: &mut [u8], mark: u8| -> usize {
        let mut n = 0;
        while let Some((bx, by)) = stack.pop() {
            n += 1;
            for (dx, dy) in [(-1i64, 0i64), (1, 0), (0, -1), (0, 1)] {
                let (nx, ny) = (bx as i64 + dx, by as i64 + dy);
                if nx < 0 || ny < 0 || nx as usize >= bw || ny as usize >= bh {
                    continue;
                }
                let (nx, ny) = (nx as usize, ny as usize);
                if seen[ny * bw + nx] == 0 && !mine(nx, ny) {
                    seen[ny * bw + nx] = mark;
                    stack.push((nx, ny));
                }
            }
        }
        n
    };
    fill(&mut stack, &mut seen, 1);
    let min_text_hole = (0.03 / mm2).max(2.0) as usize;
    for by in 0..bh {
        for bx in 0..bw {
            if seen[by * bw + bx] == 0 && !mine(bx, by) {
                seen[by * bw + bx] = 2;
                stack.push((bx, by));
                let n = fill(&mut stack, &mut seen, 2);
                p.biggest_hole = p.biggest_hole.max(n);
                if n >= min_text_hole {
                    p.text_holes += 1;
                }
            }
        }
    }
}

/// Whether a part was drawn in two marker colours: a second colour makes
/// up at least a fifth of its ink.
fn two_colours(p: &Part, labels: &[u32], solid: &[bool], img: &Rgb, w: usize) -> bool {
    let mut counts = [0usize; 3];
    let px = img.pixels.as_chunks::<3>().0;
    for y in p.y0..=p.y1 {
        for x in p.x0..=p.x1 {
            let i = y * w + x;
            if solid[i] && labels[i] == p.id {
                match ink_colour(px[i]) {
                    Some(Colour::Dark) => counts[0] += 1,
                    Some(Colour::Green) => counts[1] += 1,
                    Some(Colour::Blue) => counts[2] += 1,
                    None => {}
                }
            }
        }
    }
    counts.sort_unstable();
    counts[1] * 5 >= p.n
}

/// Whether `line`'s box holds the middle of `p`'s.
fn covers(line: &Part, p: &Part) -> bool {
    let (x, y) = (p.x0.midpoint(p.x1), p.y0.midpoint(p.y1));
    (line.x0..=line.x1).contains(&x) && (line.y0..=line.y1).contains(&y)
}

/// A marker looked for by [`written_lines`]: how its pixels look and how
/// narrow its strokes may be.
struct LinePen {
    is_ink: fn([u8; 3]) -> bool,
    /// Narrower strokes are stain texture, not this pen.
    min_stroke_mm: f64,
    /// Worn grey ink looks like out-of-focus dirt and pale tissue: only
    /// solid strokes with clear glass between them count.
    faint: bool,
}

/// The pens, one colour at a time so that a ring in one colour does not
/// swallow writing in another. Printed label text is dark and thin; blood
/// breaks up into finer red pieces than red marker.
const LINE_PENS: [LinePen; 4] = [
    LinePen {
        is_ink: is_dark_line,
        min_stroke_mm: 0.08,
        faint: false,
    },
    LinePen {
        is_ink: is_colour_line,
        min_stroke_mm: 0.12,
        faint: false,
    },
    LinePen {
        is_ink: is_red_line,
        min_stroke_mm: 0.3,
        faint: false,
    },
    LinePen {
        is_ink: is_faint_line,
        min_stroke_mm: 0.3,
        faint: true,
    },
];
/// Marks closer than this belong to one line of writing.
const LINE_JOIN_MM: f64 = 0.8;
/// Strokes in a line of writing are no wider than this (a broad marker
/// pressed flat).
const LINE_MAX_STROKE_MM: f64 = 1.6;
/// A mark cut off by the edge of the scan counts as part of a letter from
/// this length: the crosses some scanners print at the edge are about 2 mm.
const CUT_MIN_MM: f64 = 2.15;
/// Longer marks into the edge are lines and arcs round tissue.
const CUT_MAX_MM: f64 = 7.0;

/// Lines of writing found by their strokes: for each marker colour, marks
/// close together in a band as tall as one or two lines of letters, where
/// lines drawn along the band cross many strokes of a pen's width. Unlike
/// the part shapes in [`ink_marks`], this holds when letters touch, when
/// tissue shows through the ink and when the marker is red or worn. A
/// letter-sized mark cut off by the edge of the scan counts too: the rest
/// of the word may be on the glass.
fn written_lines(img: &Rgb, um: f64) -> Vec<Part> {
    let (w, h) = (img.width as usize, img.height as usize);
    let px_mm = um / 1000.0;
    let px = |mm: f64| ((mm / px_mm).round() as usize).max(1);
    let mut out: Vec<Part> = Vec::new();
    for pen in &LINE_PENS {
        let mut mask = smooth_mask(img, pen.is_ink);
        if pen.faint {
            // The rim of stained tissue blurs to grey: keep only grey wider
            // than that.
            let r = px(0.12);
            let not: Vec<bool> = mask.iter().map(|m| !m).collect();
            let core: Vec<bool> = dilate(&not, w, h, r).iter().map(|m| !m).collect();
            mask = dilate(&core, w, h, r);
        }
        let grown = dilate(&mask, w, h, px(LINE_JOIN_MM / 2.0));
        let (labels, n) = label(&grown, w, h);
        for mut p in measure(&labels, n, &mask, w, h) {
            if p.n == 0 {
                continue;
            }
            let written = is_written_line(&p, &mask, &labels, w, px_mm, pen.min_stroke_mm)
                && (!pen.faint || on_glass(&p, img, &mask));
            if !written && (pen.faint || !is_cut_letter(&p, w, h, px_mm)) {
                continue;
            }
            // Drawn round something: a ring, whatever its outline crosses.
            let (pw, ph) = p.size_px();
            if pw.max(ph) as f64 * px_mm >= RING_MIN_MM {
                holes(&mut p, &labels, w, h, px_mm * px_mm);
                if p.biggest_hole * 4 >= pw * ph {
                    continue;
                }
            }
            out.push(p);
        }
    }
    out
}

/// Whether a long red line is flecks of stained tissue rather than marker
/// (see [`RED_SOLID`]).
fn is_red_stain(p: &Part, labels: &[u32], img: &Rgb) -> bool {
    let w = img.width as usize;
    let px = img.pixels.as_chunks::<3>().0;
    let (mut deep, mut glass) = (0usize, 0usize);
    for y in p.cy0..=p.cy1 {
        for i in y * w + p.cx0..=y * w + p.cx1 {
            if labels[i] == p.id {
                deep += usize::from(is_red_line(px[i]));
                glass += usize::from(is_glass(px[i]));
            }
        }
    }
    let share = |n: usize| n as f64 / p.closed_n as f64;
    let worn = share(glass) >= RED_GLASS && share(p.n) + share(deep) >= RED_WORN;
    share(p.n) < RED_SOLID && share(deep) < RED_DEEP && !worn
}

/// Lines of bright red marker with clear glass round them: worn lines too,
/// and scarlet, which [`is_red_ink`] leaves out because blood looks the same.
/// Blood and red tissue seldom lie loose on the glass.
fn red_on_glass(img: &Rgb, um: f64) -> Vec<Part> {
    let (w, h) = (img.width as usize, img.height as usize);
    let px = img.pixels.as_chunks::<3>().0;
    let px_mm = um / 1000.0;
    let reach = |mm: f64, least: usize| ((mm / px_mm).round() as usize).max(least);
    let mask = smooth_mask(img, |p| is_red_line(p) && hsv(p).2 >= 0.6);
    let r = reach(CLOSE_MM, 1);
    let grown = dilate(&mask, w, h, r);
    let (labels, n) = label(&grown, w, h);
    let (near, far) = (reach(0.12, 2), reach(0.35, 4));
    let mut out = measure(&labels, n, &mask, w, h);
    out.retain(|p| {
        if p.n == 0 {
            return false;
        }
        let (pw, ph) = p.size_px();
        // Loose pieces of dark red muscle are wider than a pen's stroke.
        let stroke = 2.0 * p.closed_n as f64 / p.closed_perimeter.max(1) as f64 - 2.0 * r as f64;
        if (pw.max(ph) as f64) * px_mm < RED_GLASS_MM || stroke * px_mm > MAX_STROKE_MM {
            return false;
        }
        // Its own box, with room round it for the glass.
        let (x0, y0) = (p.x0.saturating_sub(far), p.y0.saturating_sub(far));
        let (bw, bh) = ((p.x1 + far + 1).min(w) - x0, (p.y1 + far + 1).min(h) - y0);
        let own: Vec<bool> = (0..bw * bh)
            .map(|i| {
                let j = (y0 + i / bw) * w + x0 + i % bw;
                mask[j] && labels[j] == p.id
            })
            .collect();
        let (inner, outer) = (dilate(&own, bw, bh, near), dilate(&own, bw, bh, far));
        let (mut clear, mut all) = (0usize, 0usize);
        for i in (0..bw * bh).filter(|&i| outer[i] && !inner[i]) {
            all += 1;
            clear += usize::from(is_glass(px[(y0 + i / bw) * w + x0 + i % bw]));
        }
        clear as f64 >= RED_GLASS_ROUND * all.max(1) as f64
    });
    out
}

/// Hue in degrees, saturation and value (0 to 1).
fn hsv(p: [u8; 3]) -> (f32, f32, f32) {
    let (r, g, b) = (f32::from(p[0]), f32::from(p[1]), f32::from(p[2]));
    let max = r.max(g).max(b);
    let d = max - r.min(g).min(b);
    let h = if d <= 0.0 {
        0.0
    } else if max == r {
        60.0 * ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    (h, if max > 0.0 { d / max } else { 0.0 }, max / 255.0)
}

/// Dark ink, also over tissue or a coloured label, where it takes on their
/// hue: nothing stained is this dark over a whole stroke. Pure black is a
/// missing tile.
fn is_dark_line(p: [u8; 3]) -> bool {
    let (_, _, v) = hsv(p);
    v > 8.0 / 255.0 && (v < 0.21 || ink_colour(p) == Some(Colour::Dark))
}

/// Green, blue or dark marker, on glass or over tissue.
pub(crate) fn is_pen(p: [u8; 3]) -> bool {
    is_ink(p) || is_dark_line(p)
}

fn is_colour_line(p: [u8; 3]) -> bool {
    matches!(ink_colour(p), Some(Colour::Green | Colour::Blue))
}

/// Red ink on glass or over tissue. Blood passes too; its shape does not.
fn is_red_line(p: [u8; 3]) -> bool {
    let (h, s, v) = hsv(p);
    s >= 0.72 && v >= 0.45 && !(6.0..335.0).contains(&h)
}

/// Worn or thinned black ink: a colourless grey.
fn is_faint_line(p: [u8; 3]) -> bool {
    let (_, s, v) = hsv(p);
    s < 0.12 && (0.40..0.82).contains(&v)
}

/// Pixels where most of the three by three round them pass `test`.
fn smooth_mask(img: &Rgb, test: fn([u8; 3]) -> bool) -> Vec<bool> {
    let (w, h) = (img.width as usize, img.height as usize);
    let px = img.pixels.as_chunks::<3>().0;
    let ink: Vec<u8> = px.iter().map(|p| u8::from(test(*p))).collect();
    let mut out = vec![false; w * h];
    for y in 1..h - 1 {
        for x in 1..w - 1 {
            let n: u8 = (y - 1..=y + 1)
                .map(|yy| ink[yy * w + x - 1] + ink[yy * w + x] + ink[yy * w + x + 1])
                .sum();
            out[y * w + x] = n >= 5;
        }
    }
    out
}

/// Whether nine lines drawn along a mark cross as many strokes, of a pen's
/// width, as writing would give. A ring or an arc is crossed once or twice.
fn is_written_line(
    p: &Part,
    mask: &[bool],
    labels: &[u32],
    w: usize,
    px_mm: f64,
    min_stroke_mm: f64,
) -> bool {
    let (pw, ph) = p.size_px();
    let across = pw >= ph;
    let (long, short) = (pw.max(ph), pw.min(ph));
    let (long_mm, short_mm) = (long as f64 * px_mm, short as f64 * px_mm);
    let fill = p.n as f64 / (pw * ph) as f64;
    if !(3.0..=60.0).contains(&long_mm)
        || !(0.8..=12.0).contains(&short_mm)
        || !(0.10..0.55).contains(&fill)
    {
        return false;
    }
    let mut crossed = [0usize; 9];
    let mut strokes: Vec<usize> = Vec::new();
    for (q, count) in crossed.iter_mut().enumerate() {
        let off = short * (q + 1) / 10;
        let mut run = 0usize;
        for t in 0..=long {
            let on = t < long && {
                let i = if across {
                    (p.y0 + off) * w + p.x0 + t
                } else {
                    (p.y0 + t) * w + p.x0 + off
                };
                mask[i] && labels[i] == p.id
            };
            if on {
                run += 1;
            } else if run > 0 {
                *count += 1;
                strokes.push(run);
                run = 0;
            }
        }
    }
    if strokes.is_empty() {
        return false;
    }
    crossed.sort_unstable();
    strokes.sort_unstable();
    let stroke_mm = strokes[strokes.len() / 2] as f64 * px_mm;
    // Several letters: four strokes on most lines, or many on a third of
    // them (two rows of text with a gap between).
    let row = crossed[4] >= 4 || (crossed[4] >= 3 && crossed[6] >= 6);
    // Two or three big characters.
    let few = long_mm <= 9.0 && crossed[6] >= 4 && stroke_mm >= 0.3 && fill >= 0.2;
    // Strokes per letter height: writing gives about two.
    let density = crossed[4] as f64 * short_mm / long_mm;
    (row || few) && (min_stroke_mm..=LINE_MAX_STROKE_MM).contains(&stroke_mm) && density >= 0.8
}

/// Bright and colourless: clear glass.
fn is_glass(p: [u8; 3]) -> bool {
    let (_, s, v) = hsv(p);
    s < 0.12 && v > 0.82
}

/// Whether most of the box between a mark's strokes is clear glass.
fn on_glass(p: &Part, img: &Rgb, mask: &[bool]) -> bool {
    let w = img.width as usize;
    let px = img.pixels.as_chunks::<3>().0;
    let (mut clear, mut all) = (0usize, 0usize);
    for y in p.y0..=p.y1 {
        for i in y * w + p.x0..=y * w + p.x1 {
            if !mask[i] {
                all += 1;
                clear += usize::from(is_glass(px[i]));
            }
        }
    }
    clear * 10 >= all * 6
}

/// A letter-sized mark with a pen's stroke that runs into the edge of the
/// scan. Usually the end of a word on the part of the glass that was not
/// scanned, sometimes the end of an arrow or a ring.
fn is_cut_letter(p: &Part, w: usize, h: usize, px_mm: f64) -> bool {
    let near = (0.15 / px_mm).ceil() as usize;
    let cut = p.x0 <= near || p.y0 <= near || p.x1 + near + 1 >= w || p.y1 + near + 1 >= h;
    let (pw, ph) = p.size_px();
    let (long, short) = (pw.max(ph) as f64 * px_mm, pw.min(ph) as f64 * px_mm);
    let fill = p.n as f64 / (pw * ph) as f64;
    let stroke = 2.0 * p.n as f64 / p.perimeter.max(1) as f64 * px_mm;
    cut && (CUT_MIN_MM..=CUT_MAX_MM).contains(&long)
        && (0.8..=7.0).contains(&short)
        && (0.12..0.65).contains(&fill)
        && (0.22..=1.4).contains(&stroke)
}

/// A thin dark band along the image edge: the scanner's view of the slide's
/// edge or the stage, not a mark on the glass.
fn scanner_band(p: &Part, w: usize, h: usize, short_mm: f64) -> bool {
    if short_mm >= 1.5 {
        return false;
    }
    let (pw, ph) = p.size_px();
    let horizontal = (p.y0 <= 2 || p.y1 + 3 >= h) && pw * 10 >= w * 4;
    let vertical = (p.x0 <= 2 || p.x1 + 3 >= w) && ph * 10 >= h * 4;
    horizontal || vertical
}

/// Gap between two parts' boxes, pixels (0 when they overlap).
pub(crate) fn gap(a: &Part, b: &Part) -> f64 {
    let dx = (a.x0.max(b.x0) as f64 - a.x1.min(b.x1) as f64 - 1.0).max(0.0);
    let dy = (a.y0.max(b.y0) as f64 - a.y1.min(b.y1) as f64 - 1.0).max(0.0);
    dx.hypot(dy)
}

/// Letter-sized parts grouped by nearness: parts of similar size closer
/// than three quarters of the larger one's size.
fn groups(parts: Vec<Part>, _px_mm: f64) -> Vec<Vec<Part>> {
    let n = parts.len();
    let mut root: Vec<usize> = (0..n).collect();
    fn find(root: &mut [usize], mut i: usize) -> usize {
        while root[i] != i {
            root[i] = root[root[i]];
            i = root[i];
        }
        i
    }
    let size = |p: &Part| {
        let (w, h) = p.size_px();
        w.max(h) as f64
    };
    for i in 0..n {
        for j in i + 1..n {
            let (a, b) = (&parts[i], &parts[j]);
            let (sa, sb) = (size(a), size(b));
            if sa.max(sb) > 3.0 * sa.min(sb) {
                continue;
            }
            if gap(a, b) <= 0.75 * sa.max(sb) {
                let (ri, rj) = (find(&mut root, i), find(&mut root, j));
                root[ri] = rj;
            }
        }
    }
    let mut out: Vec<Vec<Part>> = Vec::new();
    let mut index: Vec<Option<usize>> = vec![None; n];
    for (i, p) in parts.into_iter().enumerate() {
        let r = find(&mut root, i);
        match index[r] {
            Some(g) => out[g].push(p),
            None => {
                index[r] = Some(out.len());
                out.push(vec![p]);
            }
        }
    }
    out
}

/// Three or more letter-sized parts in a line, mostly strokes rather than
/// filled dots.
fn is_text_row(group: &[Part]) -> bool {
    if group.len() < 3 {
        return false;
    }
    let strokes = group.iter().filter(|p| p.fill < 0.6).count();
    if strokes * 2 < group.len() {
        return false;
    }
    let mut sizes: Vec<f64> = group
        .iter()
        .map(|p| {
            let (w, h) = p.size_px();
            w.max(h) as f64
        })
        .collect();
    sizes.sort_by(f64::total_cmp);
    let median = sizes[sizes.len() / 2];
    let (x0, y0, x1, y1) = group
        .iter()
        .fold((usize::MAX, usize::MAX, 0, 0), |(a, b, c, d), p| {
            (a.min(p.x0), b.min(p.y0), c.max(p.x1), d.max(p.y1))
        });
    let (gw, gh) = ((x1 + 1 - x0) as f64, (y1 + 1 - y0) as f64);
    // One line of text: much longer than tall, and no taller than about
    // two characters.
    gw.max(gh) >= 1.8 * median && gw.min(gh) <= 2.2 * median
}

/// Parts whose boxes come within `gap_px` of each other, boxed together.
fn merge(parts: Vec<Part>, gap_px: f64) -> Vec<Vec<Part>> {
    let n = parts.len();
    let mut root: Vec<usize> = (0..n).collect();
    fn find(root: &mut [usize], mut i: usize) -> usize {
        while root[i] != i {
            root[i] = root[root[i]];
            i = root[i];
        }
        i
    }
    for i in 0..n {
        for j in i + 1..n {
            if gap(&parts[i], &parts[j]) <= gap_px {
                let (ri, rj) = (find(&mut root, i), find(&mut root, j));
                root[ri] = rj;
            }
        }
    }
    let mut out: Vec<Vec<Part>> = Vec::new();
    let mut index: Vec<Option<usize>> = vec![None; n];
    for (i, p) in parts.into_iter().enumerate() {
        let r = find(&mut root, i);
        match index[r] {
            Some(g) => out[g].push(p),
            None => {
                index[r] = Some(out.len());
                out.push(vec![p]);
            }
        }
    }
    // Biggest first, so the cap drops the smallest.
    out.sort_by_key(|g| std::cmp::Reverse(g.iter().map(|p| p.n).sum::<usize>()));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Overview pixel size for the test images: a 40x scan's overview at
    /// 1/128 (0.25 µm × 128).
    const UM: f64 = 32.0;

    /// Millimetres to test-image pixels.
    fn mm(v: f32) -> f32 {
        v * 1000.0 / UM as f32
    }

    /// A tiny deterministic random number generator for the test images.
    struct Lcg(u64);
    impl Lcg {
        fn next(&mut self) -> u32 {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (self.0 >> 33) as u32
        }
        /// A number in `0..n`.
        fn below(&mut self, n: u32) -> u32 {
            self.next() % n
        }
    }

    /// Bare glass with a little scanner noise, `w` by `h` mm.
    fn glass(w: f32, h: f32, rng: &mut Lcg) -> Rgb {
        let (w, h) = (mm(w) as u32, mm(h) as u32);
        let mut pixels = Vec::with_capacity((w * h * 3) as usize);
        for _ in 0..w * h {
            let n = rng.below(9) as u8;
            pixels.extend_from_slice(&[232 + n, 230 + n, 238 + n]);
        }
        Rgb {
            width: w,
            height: h,
            pixels,
        }
    }

    fn set(img: &mut Rgb, x: i64, y: i64, c: [u8; 3]) {
        if x < 0 || y < 0 || x >= i64::from(img.width) || y >= i64::from(img.height) {
            return;
        }
        let i = ((y as u32 * img.width + x as u32) * 3) as usize;
        img.pixels[i..i + 3].copy_from_slice(&c);
    }

    /// Half way between a pixel and `c`: a stroke's soft edge.
    fn blend(img: &mut Rgb, x: i64, y: i64, c: [u8; 3]) {
        if x < 0 || y < 0 || x >= i64::from(img.width) || y >= i64::from(img.height) {
            return;
        }
        let i = ((y as u32 * img.width + x as u32) * 3) as usize;
        for k in 0..3 {
            img.pixels[i + k] = ((u16::from(img.pixels[i + k]) + u16::from(c[k])) / 2) as u8;
        }
    }

    /// A marker stroke through `points` (mm), `width` mm wide, with a soft
    /// edge and some noise in the ink.
    fn stroke(img: &mut Rgb, points: &[(f32, f32)], width: f32, c: [u8; 3], rng: &mut Lcg) {
        let r = mm(width) / 2.0;
        for seg in points.windows(2) {
            let ((x0, y0), (x1, y1)) = ((mm(seg[0].0), mm(seg[0].1)), (mm(seg[1].0), mm(seg[1].1)));
            let steps = ((x1 - x0).hypot(y1 - y0) * 2.0).ceil().max(1.0) as usize;
            for s in 0..=steps {
                let t = s as f32 / steps as f32;
                let (cx, cy) = (x0 + (x1 - x0) * t, y0 + (y1 - y0) * t);
                let reach = (r + 1.0).ceil() as i64;
                for dy in -reach..=reach {
                    for dx in -reach..=reach {
                        let (x, y) = (cx.round() as i64 + dx, cy.round() as i64 + dy);
                        let d = (x as f32 - cx).hypot(y as f32 - cy);
                        if d <= r {
                            let n = rng.below(21) as i16 - 10;
                            let px = c.map(|v| (i16::from(v) + n).clamp(0, 255) as u8);
                            set(img, x, y, px);
                        } else if d <= r + 1.0 {
                            blend(img, x, y, c);
                        }
                    }
                }
            }
        }
    }

    /// A filled dot `d` mm across.
    fn dot(img: &mut Rgb, cx: f32, cy: f32, d: f32, c: [u8; 3], rng: &mut Lcg) {
        stroke(img, &[(cx, cy), (cx, cy)], d, c, rng);
    }

    /// Points round an ellipse (mm): a pen ring round something.
    fn ring(cx: f32, cy: f32, rx: f32, ry: f32) -> Vec<(f32, f32)> {
        (0..=96)
            .map(|i| {
                let a = i as f32 / 96.0 * std::f32::consts::TAU;
                (cx + rx * a.cos(), cy + ry * a.sin())
            })
            .collect()
    }

    /// Lightly stained tissue over a box (mm): pale blue with texture, and
    /// `speckle` of its pixels (per thousand) in a stronger colour
    /// `strong`, in clumps of up to two by two pixels.
    fn tissue(img: &mut Rgb, bbox: [f32; 4], speckle: u32, strong: [u8; 3], rng: &mut Lcg) {
        let b = bbox.map(|v| mm(v) as i64);
        for y in b[1]..b[3] {
            for x in b[0]..b[2] {
                let n = rng.below(30) as u8;
                set(img, x, y, [190 + n / 2, 200 + n / 2, 222 + n / 3]);
            }
        }
        for y in b[1]..b[3] {
            for x in b[0]..b[2] {
                if rng.below(1000) < speckle {
                    let (cw, ch) = (1 + rng.below(2) as i64, 1 + rng.below(2) as i64);
                    for yy in y..y + ch {
                        for xx in x..x + cw {
                            set(img, xx, yy, strong);
                        }
                    }
                }
            }
        }
    }

    /// Hand-drawn digits and capitals as strokes in a box one unit tall
    /// and 0.6 wide.
    fn glyph(c: char) -> Vec<Vec<(f32, f32)>> {
        let oval = |cx: f32, cy: f32, rx: f32, ry: f32| {
            (0..=24)
                .map(|i| {
                    let a = i as f32 / 24.0 * std::f32::consts::TAU;
                    (cx + rx * a.cos(), cy + ry * a.sin())
                })
                .collect::<Vec<_>>()
        };
        match c {
            '0' => vec![oval(0.3, 0.5, 0.28, 0.5)],
            '1' => vec![vec![(0.1, 0.2), (0.35, 0.0), (0.35, 1.0)]],
            '2' => vec![vec![
                (0.02, 0.2),
                (0.3, 0.0),
                (0.56, 0.2),
                (0.02, 1.0),
                (0.6, 1.0),
            ]],
            '3' => vec![vec![
                (0.0, 0.1),
                (0.5, 0.0),
                (0.25, 0.45),
                (0.6, 0.7),
                (0.3, 1.0),
                (0.0, 0.9),
            ]],
            '4' => vec![vec![(0.45, 1.0), (0.45, 0.0), (0.0, 0.7), (0.6, 0.7)]],
            '5' => vec![vec![
                (0.6, 0.0),
                (0.1, 0.0),
                (0.05, 0.45),
                (0.5, 0.4),
                (0.6, 0.72),
                (0.4, 1.0),
                (0.0, 0.95),
            ]],
            '7' => vec![vec![(0.0, 0.0), (0.6, 0.0), (0.2, 1.0)]],
            '8' => vec![oval(0.3, 0.25, 0.22, 0.25), oval(0.3, 0.74, 0.28, 0.26)],
            'J' => vec![
                vec![(0.1, 0.0), (0.6, 0.0)],
                vec![(0.4, 0.0), (0.4, 0.85), (0.25, 1.0), (0.0, 0.85)],
            ],
            'R' => vec![vec![
                (0.05, 1.0),
                (0.05, 0.0),
                (0.45, 0.02),
                (0.55, 0.25),
                (0.4, 0.48),
                (0.05, 0.5),
                (0.6, 1.0),
            ]],
            'L' => vec![vec![(0.05, 0.0), (0.05, 1.0), (0.6, 1.0)]],
            _ => Vec::new(),
        }
    }

    /// `text` in marker, `height` mm tall, starting at (x, y) mm, strokes
    /// `width` mm wide.
    fn write(img: &mut Rgb, text: &str, x: f32, y: f32, height: f32, width: f32, rng: &mut Lcg) {
        let ink = [25, 25, 35];
        for (i, c) in text.chars().enumerate() {
            let x0 = x + i as f32 * 0.95 * height;
            for line in glyph(c) {
                let pts: Vec<(f32, f32)> = line
                    .iter()
                    .map(|&(gx, gy)| (x0 + gx * height, y + gy * height))
                    .collect();
                stroke(img, &pts, width, ink, rng);
            }
        }
    }

    fn of(marks: &[InkMark], class: InkClass) -> Vec<&InkMark> {
        marks.iter().filter(|m| m.class == class).collect()
    }

    /// No marks that would put a question on the review sheet.
    fn no_questions(marks: &[InkMark]) -> bool {
        marks.iter().all(|m| m.class == InkClass::Speck)
    }

    const BLUE: [u8; 3] = [40, 70, 170];
    const GREEN: [u8; 3] = [30, 130, 70];
    const BLACK: [u8; 3] = [25, 25, 30];

    #[test]
    fn ring_round_tissue_is_a_pen_mark() {
        let mut rng = Lcg(1);
        let mut img = glass(40.0, 25.0, &mut rng);
        stroke(&mut img, &ring(20.0, 12.5, 8.0, 6.0), 0.5, BLUE, &mut rng);
        let marks = ink_marks(&img, UM);
        let pens = of(&marks, InkClass::PenMark);
        assert_eq!(pens.len(), 1, "{marks:?}");
        assert!(pens[0].ring, "{marks:?}");
        assert!(pens[0].size_mm[0] > 16.0, "{marks:?}");
        assert!(of(&marks, InkClass::Writing).is_empty(), "{marks:?}");
    }

    #[test]
    fn ring_bigger_than_a_third_of_the_overview_is_found() {
        // The old pass dropped any part over a third of the overview.
        let mut rng = Lcg(2);
        let mut img = glass(24.0, 20.0, &mut rng);
        stroke(&mut img, &ring(12.0, 10.0, 10.5, 8.5), 0.6, GREEN, &mut rng);
        let marks = ink_marks(&img, UM);
        let pens = of(&marks, InkClass::PenMark);
        assert_eq!(pens.len(), 1, "{marks:?}");
        assert!(pens[0].ring && pens[0].size_mm[0] > 20.0, "{marks:?}");
    }

    #[test]
    fn red_ring_on_glass_is_a_pen_mark_but_blood_is_not() {
        let mut rng = Lcg(3);
        let mut img = glass(40.0, 25.0, &mut rng);
        stroke(
            &mut img,
            &ring(20.0, 12.5, 9.0, 7.0),
            0.6,
            [215, 65, 105],
            &mut rng,
        );
        // A scarlet pool of blood beside it.
        dot(&mut img, 4.0, 4.0, 2.5, [215, 60, 65], &mut rng);
        let marks = ink_marks(&img, UM);
        assert_eq!(marks.len(), 1, "{marks:?}");
        assert!(
            marks[0].class == InkClass::PenMark && marks[0].ring,
            "{marks:?}"
        );
    }

    /// Eosin-pink tissue along `points`, `width` mm wide, with a denser
    /// fleck every 0.4 mm, as the muscle of an artery's wall has.
    fn muscle(img: &mut Rgb, points: &[(f32, f32)], width: f32, rng: &mut Lcg) {
        stroke(img, points, width, [222, 125, 165], rng);
        let mut last = points[0];
        for &(x, y) in points {
            if (x - last.0).hypot(y - last.1) >= 0.4 {
                dot(img, x, y, 0.12, [212, 88, 130], &mut Lcg(1));
                last = (x, y);
            }
        }
    }

    #[test]
    fn ring_of_artery_is_not_a_pen_mark_but_a_worn_red_ring_is() {
        // Issue 306: two GTEx tibial arteries, 4 to 7 mm across.
        let wall: Vec<(f32, f32)> = ring(0.0, 0.0, 1.0, 1.0)
            .windows(2)
            .flat_map(|p| (0..5u8).map(move |i| (p[0], p[1], f32::from(i) / 5.0)))
            .map(|(a, b, t)| (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t))
            .map(|(x, y)| (15.0 + 3.0 * x, 10.0 + 2.2 * y))
            .collect();
        let mut rng = Lcg(31);
        let mut img = glass(30.0, 20.0, &mut rng);
        muscle(&mut img, &wall, 0.8, &mut rng);
        let marks = ink_marks(&img, UM);
        assert!(no_questions(&marks), "{marks:?}");
        // The same flecks with glass between them: red marker, worn off.
        let mut img = glass(30.0, 20.0, &mut rng);
        let mut last = wall[0];
        for &(x, y) in &wall {
            if (x - last.0).hypot(y - last.1) >= 0.3 {
                dot(&mut img, x, y, 0.16, [212, 88, 130], &mut Lcg(1));
                last = (x, y);
            }
        }
        let marks = ink_marks(&img, UM);
        assert_eq!(of(&marks, InkClass::PenMark).len(), 1, "{marks:?}");
    }

    #[test]
    fn scarlet_line_on_glass_is_a_pen_mark_but_loose_red_tissue_is_not() {
        let scarlet = [222, 28, 34];
        assert!(!is_red_ink(scarlet));
        let mut rng = Lcg(32);
        let mut img = glass(40.0, 25.0, &mut rng);
        let arc: Vec<_> = ring(20.0, 14.0, 12.0, 9.0)[50..75].to_vec();
        stroke(&mut img, &arc, 0.5, scarlet, &mut rng);
        let marks = ink_marks(&img, UM);
        assert_eq!(of(&marks, InkClass::PenMark).len(), 1, "{marks:?}");
        // A piece of dark red muscle, and scarlet inside pink tissue.
        let mut img = glass(40.0, 25.0, &mut rng);
        stroke(&mut img, &[(6.0, 6.0), (11.0, 9.0)], 4.0, scarlet, &mut rng);
        let pink = [225, 150, 185];
        stroke(&mut img, &[(24.0, 14.0), (32.0, 14.0)], 6.0, pink, &mut rng);
        stroke(
            &mut img,
            &[(24.0, 14.0), (32.0, 14.0)],
            0.5,
            scarlet,
            &mut rng,
        );
        let marks = ink_marks(&img, UM);
        assert!(no_questions(&marks), "{marks:?}");
    }

    #[test]
    fn marker_ring_over_stained_tissue_is_found() {
        let mut rng = Lcg(4);
        let mut img = glass(30.0, 25.0, &mut rng);
        tissue(&mut img, [3.0, 3.0, 27.0, 22.0], 40, GREEN, &mut rng);
        stroke(
            &mut img,
            &ring(15.0, 12.5, 9.0, 7.0),
            0.5,
            [30, 50, 160],
            &mut rng,
        );
        let marks = ink_marks(&img, UM);
        let pens = of(&marks, InkClass::PenMark);
        assert_eq!(pens.len(), 1, "{marks:?}");
        assert!(pens[0].ring, "{marks:?}");
        assert!(of(&marks, InkClass::Writing).is_empty(), "{marks:?}");
    }

    #[test]
    fn green_margin_dye_on_tissue_asks_nothing() {
        // Tissue with green marking dye speckled along its edge (OS-2.ndpi
        // had 12 boxes): close together, but never solid.
        let mut rng = Lcg(5);
        let mut img = glass(30.0, 20.0, &mut rng);
        tissue(&mut img, [3.0, 3.0, 27.0, 17.0], 0, [0, 0, 0], &mut rng);
        for band in [
            [3.0, 2.6, 27.0, 3.4],
            [2.6, 3.0, 3.4, 17.0],
            [26.6, 3.0, 27.4, 17.0],
        ] {
            tissue(&mut img, band, 40, GREEN, &mut rng);
        }
        let marks = ink_marks(&img, UM);
        assert!(no_questions(&marks), "{marks:?}");
    }

    #[test]
    fn hematoxylin_rich_tissue_asks_nothing() {
        let mut rng = Lcg(6);
        let mut img = glass(30.0, 20.0, &mut rng);
        tissue(
            &mut img,
            [3.0, 3.0, 27.0, 17.0],
            60,
            [70, 95, 160],
            &mut rng,
        );
        let marks = ink_marks(&img, UM);
        assert!(no_questions(&marks), "{marks:?}");
    }

    #[test]
    fn dots_are_pen_marks_and_tiny_dots_are_specks() {
        let mut rng = Lcg(7);
        let mut img = glass(30.0, 20.0, &mut rng);
        dot(&mut img, 8.0, 10.0, 2.0, BLACK, &mut rng);
        dot(&mut img, 22.0, 10.0, 0.6, BLACK, &mut rng);
        let marks = ink_marks(&img, UM);
        assert_eq!(of(&marks, InkClass::PenMark).len(), 1, "{marks:?}");
        assert_eq!(of(&marks, InkClass::Speck).len(), 1, "{marks:?}");
        assert!(of(&marks, InkClass::Writing).is_empty(), "{marks:?}");
    }

    #[test]
    fn arrow_and_edge_line_are_pen_marks() {
        let mut rng = Lcg(8);
        let mut img = glass(40.0, 25.0, &mut rng);
        // An arrow 10 mm long pointing at the tissue.
        stroke(&mut img, &[(5.0, 5.0), (15.0, 12.0)], 0.4, BLUE, &mut rng);
        stroke(
            &mut img,
            &[(12.0, 12.4), (15.0, 12.0), (14.2, 9.2)],
            0.4,
            BLUE,
            &mut rng,
        );
        // A line along the tissue's edge.
        stroke(&mut img, &[(25.0, 4.0), (27.0, 21.0)], 0.4, GREEN, &mut rng);
        let marks = ink_marks(&img, UM);
        assert_eq!(of(&marks, InkClass::PenMark).len(), 2, "{marks:?}");
        assert!(of(&marks, InkClass::Writing).is_empty(), "{marks:?}");
    }

    #[test]
    fn handwritten_digits_are_possible_writing() {
        let mut rng = Lcg(9);
        let mut img = glass(40.0, 25.0, &mut rng);
        // An accession-like number, 3 mm tall in a 0.4 mm marker.
        write(&mut img, "1508", 5.0, 5.0, 3.0, 0.4, &mut rng);
        let marks = ink_marks(&img, UM);
        let words = of(&marks, InkClass::Writing);
        assert_eq!(words.len(), 1, "{marks:?}");
        assert!(words[0].parts >= 4, "{marks:?}");
        assert!(of(&marks, InkClass::PenMark).is_empty(), "{marks:?}");
    }

    #[test]
    fn handwritten_initials_are_possible_writing() {
        let mut rng = Lcg(10);
        let mut img = glass(30.0, 20.0, &mut rng);
        write(&mut img, "JRL", 8.0, 8.0, 4.0, 0.5, &mut rng);
        let marks = ink_marks(&img, UM);
        assert_eq!(of(&marks, InkClass::Writing).len(), 1, "{marks:?}");
    }

    #[test]
    fn joined_up_word_is_possible_writing() {
        let mut rng = Lcg(11);
        let mut img = glass(30.0, 20.0, &mut rng);
        // Cursive "mmmmm": one stroke winding up and down, 3 mm tall.
        let pts: Vec<(f32, f32)> = (0..=10)
            .map(|i| (5.0 + i as f32, if i % 2 == 0 { 11.0 } else { 8.0 }))
            .collect();
        stroke(&mut img, &pts, 0.3, BLUE, &mut rng);
        let marks = ink_marks(&img, UM);
        assert_eq!(of(&marks, InkClass::Writing).len(), 1, "{marks:?}");
    }

    #[test]
    fn writing_too_small_or_too_big_is_not_writing() {
        let mut rng = Lcg(12);
        let mut img = glass(60.0, 40.0, &mut rng);
        // Digits 0.6 mm tall: smaller than anyone writes with a marker.
        write(&mut img, "1508", 3.0, 3.0, 0.6, 0.2, &mut rng);
        // Digits 20 mm tall: strokes round tissue, not a label.
        write(&mut img, "70", 15.0, 12.0, 20.0, 0.6, &mut rng);
        let marks = ink_marks(&img, UM);
        assert!(of(&marks, InkClass::Writing).is_empty(), "{marks:?}");
    }

    #[test]
    fn thresholds_scale_with_pixel_size() {
        // The same ring and digits read the same at 16 µm per pixel (the
        // image drawn twice as large).
        let mut rng = Lcg(13);
        let mut img = glass(40.0, 25.0, &mut rng);
        stroke(&mut img, &ring(25.0, 12.5, 8.0, 6.0), 0.5, BLUE, &mut rng);
        write(&mut img, "1508", 2.0, 18.0, 3.0, 0.4, &mut rng);
        let at = |um: f64| {
            let mut m: Vec<InkClass> = ink_marks(&img, um).iter().map(|m| m.class).collect();
            m.sort();
            m
        };
        assert_eq!(at(UM), vec![InkClass::PenMark, InkClass::Writing]);
        // Read as a 64 µm overview, everything is twice the size: the
        // digits are still letter-sized and the ring still a ring.
        let m = ink_marks(&img, 2.0 * UM);
        assert_eq!(
            at(2.0 * UM),
            vec![InkClass::PenMark, InkClass::Writing],
            "{m:?}"
        );
    }

    /// `text` like [`write`], in ink that lets light through: each pixel is
    /// multiplied by the ink's colour, as marker over tissue is.
    fn write_over(img: &mut Rgb, text: &str, at: (f32, f32), height: f32, ink: [f32; 3]) {
        let mut drawn = Rgb {
            width: img.width,
            height: img.height,
            pixels: vec![255; img.pixels.len()],
        };
        write(&mut drawn, text, at.0, at.1, height, 0.5, &mut Lcg(99));
        for (p, d) in img
            .pixels
            .as_chunks_mut::<3>()
            .0
            .iter_mut()
            .zip(drawn.pixels.as_chunks::<3>().0)
        {
            if d[0] < 128 {
                for (v, t) in p.iter_mut().zip(ink) {
                    *v = (f32::from(*v) * t) as u8;
                }
            }
        }
    }

    #[test]
    fn red_dark_and_faint_writing_is_possible_writing() {
        for (ink, over_tissue) in [
            ([0.88, 0.10, 0.14], true),
            ([0.88, 0.10, 0.14], false),
            ([0.14, 0.14, 0.17], true),
            ([0.72, 0.72, 0.75], false),
        ] {
            let mut rng = Lcg(21);
            let mut img = glass(36.0, 24.0, &mut rng);
            if over_tissue {
                tissue(&mut img, [2.0, 2.0, 34.0, 22.0], 0, [0, 0, 0], &mut rng);
            }
            write_over(&mut img, "247358", (6.0, 9.0), 3.0, ink);
            let marks = ink_marks(&img, UM);
            let writing = of(&marks, InkClass::Writing);
            assert!(!writing.is_empty(), "{ink:?} {over_tissue}: {marks:?}");
            assert!(writing[0].size_mm[0] > 10.0, "{ink:?}: {marks:?}");
        }
    }

    #[test]
    fn letter_cut_off_by_the_scan_edge_is_possible_writing() {
        let mut rng = Lcg(22);
        let mut img = glass(30.0, 20.0, &mut rng);
        write(&mut img, "2", 28.6, 8.0, 4.0, 0.5, &mut rng);
        let marks = ink_marks(&img, UM);
        assert_eq!(of(&marks, InkClass::Writing).len(), 1, "{marks:?}");
        // The same mark away from the edge stays a pen mark.
        let mut img = glass(30.0, 20.0, &mut rng);
        write(&mut img, "2", 14.0, 8.0, 4.0, 0.5, &mut rng);
        let marks = ink_marks(&img, UM);
        assert!(of(&marks, InkClass::Writing).is_empty(), "{marks:?}");
    }

    #[test]
    fn blood_grey_dirt_and_rings_are_not_writing() {
        let mut rng = Lcg(23);
        let mut img = glass(40.0, 30.0, &mut rng);
        for i in 0..5u8 {
            let x = 4.0 + 6.0 * f32::from(i);
            dot(&mut img, x, 5.0, 1.8, [205, 25, 30], &mut rng);
            dot(&mut img, x, 11.0, 1.6, [160, 160, 162], &mut rng);
        }
        stroke(
            &mut img,
            &ring(20.0, 21.0, 9.0, 6.0),
            0.6,
            [205, 25, 35],
            &mut rng,
        );
        let marks = ink_marks(&img, UM);
        assert!(of(&marks, InkClass::Writing).is_empty(), "{marks:?}");
    }

    #[test]
    fn missing_tiles_and_scanner_edges_are_ignored() {
        let mut rng = Lcg(14);
        let mut img = glass(30.0, 20.0, &mut rng);
        // A missing tile: pure black.
        let t = mm(4.0) as i64;
        for y in 0..t {
            for x in 0..t {
                set(&mut img, x + t, y + t, [0, 0, 0]);
            }
        }
        // A thin dark band along the bottom edge.
        stroke(
            &mut img,
            &[(0.0, 19.9), (30.0, 19.9)],
            0.15,
            BLACK,
            &mut rng,
        );
        let marks = ink_marks(&img, UM);
        assert!(no_questions(&marks), "{marks:?}");
    }
}
