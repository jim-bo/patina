//! Marker ink on a multichannel slide.
//!
//! Ink sits on the glass, not in the tissue, so it changes every channel in
//! the same place: it blocks light on its way in and out, and some inks also
//! glow. A stain shows in its own channels only. This pass looks for places
//! where most channels are darker (or most are brighter) than their
//! surroundings together, leaves out bare glass (holes and gaps in the
//! tissue are dark in every channel too, but no darker than the glass round
//! the section), and sorts what is left by shape: strokes of an even width
//! in a row are writing, a long stroke is a pen mark. The classes are those
//! of ink on stained slides (see [`crate::ink`]).

use crate::images::Planes;
use crate::ink::{
    ASSUMED_MPP, InkClass, InkMark, Part, RING_MIN_MM, dilate, gap, holes, label, measure,
};

/// The pass's version, recorded in the report's engines.
pub const RULES: &str = "2026-12-22: strokes shared by the channels";

/// Pixel size the pass works at: fine enough for a 0.2 mm stroke, coarse
/// enough that single cells blur into the tissue.
pub const WORK_UM: f64 = 20.0;
/// Side of the square whose tissue a pixel is compared with, mm.
const AROUND_MM: f64 = 3.0;
/// Natural-log change that counts as darker or brighter in one channel.
const STEP: f32 = 0.25;
/// Share of the channels that must change together.
const SHARE: f32 = 0.75;
/// Natural-log change of the middle channel for a pixel to be ink.
const MIDDLE: f32 = 0.35;
/// Red ink lets far-red light through, so it darkens only the channels at
/// shorter wavelengths: this share is enough for writing, not for a pen mark.
const SOME: f32 = 0.5;
/// ... but at least this many, or all but one on a slide with fewer: half of
/// six channels are often dark together by chance.
const SOME_AT_LEAST: f32 = 8.0;
/// Glass reaching this far (mm) from any tissue is open glass, wider than any
/// stroke, not ink that happens to be as dark.
const OPEN_MM: f64 = 0.85;
/// Rounds of a cyclic scan do not line up at the frame's edge: this much of
/// it is left out, mm.
const RIM_MM: f64 = 0.3;
/// Glass varies less than this (natural log) over 0.1 mm.
const EVEN_GLASS: f32 = 0.015;
/// Islands smaller than this in the glass are dust.
const DUST_MM2: f64 = 0.5;
/// Marker strokes, mm: wider than a fine tip's because of the blur.
const STROKE_MM: (f64, f64) = (0.12, 1.5);
/// A stroke's widest places over its middle width. Gaps and folds in
/// tissue swell and taper; a pen tip does not.
const EVEN: f64 = 2.2;
/// Letters and digits, longest side, mm.
const LETTER_MM: (f64, f64) = (0.8, 9.0);
/// Joined-up writing, length of the line, mm.
const WORD_MM: (f64, f64) = (4.0, 40.0);
/// Least length of line in a row of letters, and in joined-up writing, mm.
const ROW_LINE_MM: f64 = 8.0;
/// See [`ROW_LINE_MM`].
const WORD_LINE_MM: f64 = 12.0;
/// A mark with more of its ink than this at the level of bare glass is a
/// crack or a lumen. Ink matches the glass in a few channels by chance, not
/// all over.
const GAP_SHARE: f64 = 0.75;
/// A stroke on its own is a pen mark from this length, mm.
const PEN_MM: f64 = 5.0;
/// Pixels each piece of a stroke is grown by to join it to the next.
const JOIN: usize = 2;
/// Most boxes kept per class.
const MAX_MARKS: usize = 64;

/// What the pass sees at each pixel, for the evaluation.
#[derive(Debug)]
pub struct Seen {
    pub width: usize,
    pub height: usize,
    /// Micrometres per pixel, and image pixels per pixel here.
    pub um: f64,
    pub shrink: u32,
    pub dark: Vec<bool>,
    pub bright: Vec<bool>,
    /// Darker in at least half of the channels.
    pub some: Vec<bool>,
    pub glass: Vec<bool>,
}

/// Marker ink on a multichannel overview whose pixels are `um_per_px`
/// micrometres, classed and boxed like [`crate::ink::ink_marks`].
pub fn ink_marks(img: &Planes, um_per_px: f64) -> Vec<InkMark> {
    look(img, um_per_px).map_or_else(Vec::new, |s| marks(&s))
}

/// Sort what [`look`] saw into marks.
pub fn marks(seen: &Seen) -> Vec<InkMark> {
    let mut out = Vec::new();
    for (mask, writing_only) in [
        (&seen.dark, false),
        (&seen.bright, false),
        (&seen.some, true),
    ] {
        for m in sort(mask, seen) {
            if m.class == InkClass::Writing || !writing_only {
                merge_in(&mut out, m, seen.um / 1000.0 / f64::from(seen.shrink));
            }
        }
    }
    out.sort_by_key(|m| std::cmp::Reverse(m.class));
    out
}

/// Whether two boxes are about the same mark: most of the smaller lies in
/// the other, and one box round both is not much bigger.
fn overlap(a: [f32; 4], b: [f32; 4]) -> bool {
    let area = |x: [f32; 4]| (x[2] - x[0]).max(0.0) * (x[3] - x[1]).max(0.0);
    let both = area([
        a[0].max(b[0]),
        a[1].max(b[1]),
        a[2].min(b[2]),
        a[3].min(b[3]),
    ]);
    let round = area([
        a[0].min(b[0]),
        a[1].min(b[1]),
        a[2].max(b[2]),
        a[3].max(b[3]),
    ]);
    both > 0.5 * area(a).min(area(b)) && round < 1.6 * area(a).max(area(b))
}

fn join(a: &mut InkMark, b: &InkMark, px_mm: f64) {
    let (x, y) = (a.bbox, b.bbox);
    a.bbox = [
        x[0].min(y[0]),
        x[1].min(y[1]),
        x[2].max(y[2]),
        x[3].max(y[3]),
    ];
    a.size_mm = [
        f64::from(a.bbox[2] - a.bbox[0]) * px_mm,
        f64::from(a.bbox[3] - a.bbox[1]) * px_mm,
    ];
    a.ink_mm2 = a.ink_mm2.max(b.ink_mm2);
    a.parts = a.parts.max(b.parts);
}

/// A connected piece of ink.
struct Piece {
    part: Part,
    /// Stroke width, mm.
    stroke: f64,
    /// Length along the stroke, mm.
    length: f64,
    centre: (f64, f64),
    /// Longest side of the box, mm.
    long: f64,
}

fn sort(mask: &[bool], seen: &Seen) -> Vec<InkMark> {
    let (w, h) = (seen.width, seen.height);
    let px_mm = seen.um / 1000.0;
    let mask = smooth(mask, w, h);
    let mut out = Vec::new();
    // Joined, broken strokes come together; apart, letters stay letters.
    for join in [0, JOIN] {
        for m in sort_joined(&mask, seen, join) {
            merge_in(&mut out, m, px_mm / f64::from(seen.shrink));
        }
    }
    out
}

/// Adds a mark, or widens the one of its class that it lies over.
fn merge_in(out: &mut Vec<InkMark>, m: InkMark, px_mm: f64) {
    match out
        .iter_mut()
        .find(|o| o.class == m.class && overlap(o.bbox, m.bbox))
    {
        Some(o) => join(o, &m, px_mm),
        None => out.push(m),
    }
}

fn sort_joined(mask: &[bool], seen: &Seen, join: usize) -> Vec<InkMark> {
    let (w, h, k) = (seen.width, seen.height, seen.shrink as f32);
    let px_mm = seen.um / 1000.0;
    // Ink over uneven tissue comes out broken: join pieces a little apart.
    let (labels, n) = label(&dilate(mask, w, h, join), w, h);
    let depth = depths(mask, w, h, 0.0);
    let mut ridges: Vec<Vec<f32>> = vec![Vec::new(); n + 1];
    for y in 1..h.saturating_sub(1) {
        for x in 1..w - 1 {
            let i = y * w + x;
            let d = depth[i];
            if d > 0.0
                && [
                    i - w - 1,
                    i - w,
                    i - w + 1,
                    i - 1,
                    i + 1,
                    i + w - 1,
                    i + w,
                    i + w + 1,
                ]
                .iter()
                .all(|j| depth[*j] <= d)
            {
                ridges[labels[i] as usize].push(d);
            }
        }
    }
    let mut letters: Vec<Piece> = Vec::new();
    let mut lines: Vec<Piece> = Vec::new();
    for mut part in measure(&labels, n, mask, w, h) {
        let ridge = &mut ridges[part.id as usize];
        if ridge.is_empty() {
            continue;
        }
        ridge.sort_unstable_by(f32::total_cmp);
        let at = |q: usize| f64::from(ridge[(ridge.len() - 1) * q / 100]) * 2.0 * px_mm;
        let (stroke, widest) = (at(50), at(90));
        let length = part.n as f64 * px_mm * px_mm / stroke;
        let (pw, ph) = part.size_px();
        let long = pw.max(ph) as f64 * px_mm;
        if !(STROKE_MM.0..=STROKE_MM.1).contains(&stroke)
            || widest > EVEN * stroke
            || length < 2.5 * stroke
            || long < LETTER_MM.0
        {
            continue;
        }
        // The outline of the scan, not a mark on it.
        if pw * 10 >= w * 9 && ph * 10 >= h * 9 {
            continue;
        }
        holes(&mut part, &labels, w, h, px_mm * px_mm);
        part.ring = long >= RING_MIN_MM && part.biggest_hole * 4 >= pw * ph;
        let mut at_glass = 0;
        for y in part.y0..=part.y1 {
            for i in y * w + part.x0..=y * w + part.x1 {
                at_glass += usize::from(labels[i] == part.id && mask[i] && seen.glass[i]);
            }
        }
        if at_glass as f64 > GAP_SHARE * part.n as f64 {
            continue;
        }
        let p = Piece {
            stroke,
            length,
            centre: (
                (part.x0 + part.x1) as f64 / 2.0,
                (part.y0 + part.y1) as f64 / 2.0,
            ),
            long,
            part,
        };
        if long <= LETTER_MM.1 {
            letters.push(p);
        } else {
            lines.push(p);
        }
    }
    let mut out = Vec::new();
    let mut add = |class, pieces: &[&Piece]| {
        let b = pieces.iter().fold([usize::MAX, usize::MAX, 0, 0], |b, p| {
            [
                b[0].min(p.part.x0),
                b[1].min(p.part.y0),
                b[2].max(p.part.x1 + 1),
                b[3].max(p.part.y1 + 1),
            ]
        });
        out.push(InkMark {
            class,
            bbox: b.map(|v| v as f32 * k),
            size_mm: [(b[2] - b[0]) as f64 * px_mm, (b[3] - b[1]) as f64 * px_mm],
            ink_mm2: pieces.iter().map(|p| p.part.n).sum::<usize>() as f64 * px_mm * px_mm,
            parts: pieces.len(),
            ring: class == InkClass::PenMark && pieces.iter().any(|p| p.long >= RING_MIN_MM),
        });
    };
    let (rows, alone) = rows(&letters, px_mm);
    for row in rows.iter().take(MAX_MARKS) {
        let pieces: Vec<&Piece> = row.iter().map(|i| &letters[*i]).collect();
        if pieces.iter().map(|p| p.length).sum::<f64>() >= ROW_LINE_MM {
            add(InkClass::Writing, &pieces);
        }
    }
    let mut pens: Vec<&Piece> = alone
        .iter()
        .map(|i| &letters[*i])
        .chain(&lines)
        .filter(|p| p.length >= PEN_MM)
        .collect();
    pens.sort_by(|a, b| b.length.total_cmp(&a.length));
    for p in pens.into_iter().take(MAX_MARKS) {
        // One long piece that winds back and forth: joined-up writing.
        let (along, across) = span(&p.part, &labels, mask, w);
        let (along, across) = (along * px_mm, across * px_mm);
        let wordy = !p.part.ring
            && p.length >= (1.8 * along).max(WORD_LINE_MM)
            && (WORD_MM.0..=WORD_MM.1).contains(&along)
            && across <= LETTER_MM.1;
        add(
            if wordy {
                InkClass::Writing
            } else {
                InkClass::PenMark
            },
            &[p],
        );
    }
    out
}

/// A piece's length along the direction it runs in, and its width across,
/// in pixels.
fn span(p: &Part, labels: &[u32], mask: &[bool], w: usize) -> (f64, f64) {
    let at: Vec<(f64, f64)> = (p.y0..=p.y1)
        .flat_map(|y| (p.x0..=p.x1).map(move |x| (x, y)))
        .filter(|(x, y)| labels[y * w + x] == p.id && mask[y * w + x])
        .map(|(x, y)| (x as f64, y as f64))
        .collect();
    let n = at.len() as f64;
    let (mx, my) = at.iter().fold((0.0, 0.0), |(a, b), (x, y)| (a + x, b + y));
    let (mx, my) = (mx / n, my / n);
    let (mut xx, mut xy, mut yy) = (0.0, 0.0, 0.0);
    for (x, y) in &at {
        let (dx, dy) = (x - mx, y - my);
        xx += dx * dx;
        xy += dx * dy;
        yy += dy * dy;
    }
    let (sin, cos) = (0.5 * (2.0 * xy).atan2(xx - yy)).sin_cos();
    let extent = |ux: f64, uy: f64| {
        let (lo, hi) = at.iter().fold((f64::MAX, f64::MIN), |(lo, hi), (x, y)| {
            let v = x * ux + y * uy;
            (lo.min(v), hi.max(v))
        });
        hi - lo + 1.0
    };
    (extent(cos, sin), extent(-sin, cos))
}

/// Letter-sized pieces that stand in a row, in any direction: three or more
/// with like strokes, close together, centred on one line. Returns the rows
/// and the pieces left over.
fn rows(letters: &[Piece], px_mm: f64) -> (Vec<Vec<usize>>, Vec<usize>) {
    let mut left: Vec<usize> = (0..letters.len()).collect();
    let mut out = Vec::new();
    loop {
        let mut best: Vec<usize> = Vec::new();
        for (n, &i) in left.iter().enumerate() {
            for &j in &left[n + 1..] {
                let (a, b) = (&letters[i], &letters[j]);
                let size = a.long.min(b.long) / px_mm;
                if !alike(a, b) || gap(&a.part, &b.part) > size {
                    continue;
                }
                let (dx, dy) = (b.centre.0 - a.centre.0, b.centre.1 - a.centre.1);
                let len = dx.hypot(dy);
                if len < 1.0 {
                    continue;
                }
                let (ux, uy) = (dx / len, dy / len);
                let mut on: Vec<(f64, usize)> = left
                    .iter()
                    .filter(|&&q| {
                        let p = &letters[q];
                        let off = (p.centre.0 - a.centre.0) * uy - (p.centre.1 - a.centre.1) * ux;
                        off.abs() <= 0.5 * size && alike(a, p) && alike(b, p)
                    })
                    .map(|&q| {
                        let p = &letters[q];
                        (
                            (p.centre.0 - a.centre.0) * ux + (p.centre.1 - a.centre.1) * uy,
                            q,
                        )
                    })
                    .collect();
                on.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
                // The unbroken run round the pair.
                let mut run: Vec<usize> = Vec::new();
                for (_, q) in on {
                    if let Some(&last) = run.last()
                        && gap(&letters[last].part, &letters[q].part) > 1.3 * size
                    {
                        if run.contains(&i) {
                            break;
                        }
                        run.clear();
                    }
                    run.push(q);
                }
                if run.len() > best.len() {
                    best = run;
                }
            }
        }
        if best.len() < 3 {
            return (out, left);
        }
        left.retain(|q| !best.contains(q));
        out.push(best);
    }
}

/// Whether two pieces could be letters of one hand.
fn alike(a: &Piece, b: &Piece) -> bool {
    let near = |x: f64, y: f64, times: f64| x.max(y) <= times * x.min(y);
    near(a.stroke, b.stroke, 2.0) && near(a.long, b.long, 2.5)
}

/// A pixel is kept, or filled, when most of the 5 by 5 pixels round it are
/// set: strokes lose their speckle and single cells go.
fn smooth(mask: &[bool], w: usize, h: usize) -> Vec<bool> {
    let mut out = vec![false; w * h];
    for y in 2..h.saturating_sub(2) {
        for x in 2..w - 2 {
            let n: usize = (y - 2..=y + 2)
                .map(|yy| {
                    mask[yy * w + x - 2..=yy * w + x + 2]
                        .iter()
                        .filter(|v| **v)
                        .count()
                })
                .sum();
            out[y * w + x] = n >= 13;
        }
    }
    out
}

/// Distance from each set pixel to the nearest one that is not, in pixels
/// (chamfer 3-4). `outside` is the distance beyond the image's edge: 0 when
/// it counts as not set.
fn depths(mask: &[bool], w: usize, h: usize, outside: f32) -> Vec<f32> {
    let mut d: Vec<f32> = mask.iter().map(|m| if *m { 1e6 } else { 0.0 }).collect();
    let near = |d: &mut [f32], x: usize, y: usize, steps: [(i64, i64); 4]| {
        let i = y * w + x;
        if d[i] <= 0.0 {
            return;
        }
        for (dx, dy) in steps {
            let (nx, ny) = (x as i64 + dx, y as i64 + dy);
            let step = if dx != 0 && dy != 0 { 4.0 / 3.0 } else { 1.0 };
            let from = if nx < 0 || ny < 0 || nx >= w as i64 || ny >= h as i64 {
                outside
            } else {
                d[ny as usize * w + nx as usize]
            };
            d[i] = d[i].min(from + step);
        }
    };
    for y in 0..h {
        for x in 0..w {
            near(&mut d, x, y, [(-1, 0), (-1, -1), (0, -1), (1, -1)]);
        }
    }
    for y in (0..h).rev() {
        for x in (0..w).rev() {
            near(&mut d, x, y, [(1, 0), (1, 1), (0, 1), (-1, 1)]);
        }
    }
    // The edge pixel is half a pixel deep.
    d.iter_mut().for_each(|v| *v = (*v - 0.5).max(0.0));
    d
}

/// Find where the channels change together.
pub fn look(img: &Planes, um_per_px: f64) -> Option<Seen> {
    let um = if um_per_px.is_finite() && um_per_px > 0.0 {
        um_per_px
    } else {
        ASSUMED_MPP * 16.0
    };
    let k = ((WORK_UM * 1.1 / um).floor() as u32).max(1);
    let um = um * f64::from(k);
    let small;
    let img = if k > 1 {
        small = img.shrink(k);
        &small
    } else {
        img
    };
    let (w, h) = (img.width as usize, img.height as usize);
    let n = img.planes.len();
    if n < 2 || w < 8 || h < 8 {
        return None;
    }
    // Compare logarithms: ink takes away a share of the light.
    let logs: Vec<Vec<f32>> = img
        .planes
        .iter()
        .map(|p| {
            let logs: Vec<f32> = p
                .iter()
                .map(|v| if *v > 0.5 { v.ln() } else { f32::NAN })
                .collect();
            soften(&logs, w, h)
        })
        .collect();
    let (joint, mode, glass) = glass_levels(&logs, w);
    let block = ((AROUND_MM / 15.0 * 1000.0 / um).round() as usize).max(1);
    let bw = w.div_ceil(block);
    // Compare with the tissue nearby, not with the glass beside it.
    let on_tissue: Vec<bool> = joint.iter().map(|j| *j > mode + STEP).collect();
    // Light scatters from tissue onto the glass beside it, so the section's
    // edge is part of the way up to the tissue's own level.
    let mut levels: Vec<f32> = joint.iter().copied().filter(|j| *j > mode + STEP).collect();
    let edge = mode + (0.35 * (median(&mut levels) - mode)).max(STEP);
    let section: Vec<bool> = joint.iter().map(|j| *j > edge).collect();
    let open = open_glass(&section, w, h, um / 1000.0);
    // Parts of the frame that were never scanned are filled with the camera's
    // dark level: darker than glass, and wider than any stroke.
    let lit: Vec<bool> = joint.iter().map(|j| *j > mode - STEP).collect();
    let unlit = open_glass(&lit, w, h, um / 1000.0);
    let scanned: Vec<bool> = joint
        .iter()
        .zip(&unlit)
        .map(|(j, u)| j.is_finite() && !u)
        .collect();
    let inside = depths(&scanned, w, h, 0.0);
    let around: Vec<Vec<f32>> = logs
        .iter()
        .map(|p| surroundings(p, &on_tissue, w, h, block))
        .collect();
    // Glowing ink on a faint section is most of what looks like tissue round
    // it, so brighter also means brighter than the section as a whole.
    let whole: Vec<f32> = logs
        .iter()
        .map(|p| {
            let mut v: Vec<f32> = p
                .iter()
                .zip(&on_tissue)
                .filter(|(v, t)| **t && v.is_finite())
                .map(|(v, _)| *v)
                .collect();
            median(&mut v)
        })
        .collect();
    let mut seen = Seen {
        width: w,
        height: h,
        um,
        shrink: k,
        dark: vec![false; w * h],
        bright: vec![false; w * h],
        some: vec![false; w * h],
        glass: vec![false; w * h],
    };
    let rim = RIM_MM * 1000.0 / um;
    let share = |v: &[f32], test: &dyn Fn(f32) -> bool| {
        v.iter().filter(|v| test(**v)).count() as f32 >= SHARE * v.len() as f32
    };
    let (mut from_glass, mut change, mut rise) = (Vec::new(), Vec::new(), Vec::new());
    for i in 0..w * h {
        // Missing in some channels: the edge of a scan.
        if f64::from(inside[i]) < rim {
            continue;
        }
        let b = i / w / block * bw + i % w / block;
        from_glass.clear();
        change.clear();
        rise.clear();
        for c in 0..n {
            let (v, g, t) = (logs[c][i], glass[c], around[c][b]);
            if !v.is_finite() || !g.is_finite() {
                continue;
            }
            from_glass.push(v - g);
            if t.is_finite() {
                change.push(v - t);
                rise.push(v - t.min(whole[c]));
            }
        }
        if from_glass.is_empty() {
            continue;
        }
        let below = share(&from_glass, &|v| v < -STEP);
        let above = share(&from_glass, &|v| v > STEP);
        let level = median(&mut from_glass);
        seen.glass[i] = level.abs() < STEP;
        if below && level < -MIDDLE {
            // Darker than bare glass: only something on top does that.
            seen.dark[i] = true;
            seen.some[i] = true;
        } else if change.is_empty() {
            seen.bright[i] = above && level > MIDDLE;
        } else if !open[i] {
            let down = share(&change, &|v| v < -STEP);
            let some = change.iter().filter(|v| **v < -STEP).count() as f32;
            let n = change.len() as f32;
            seen.some[i] = some >= (SOME * n).max(SOME_AT_LEAST.min(n - 1.0));
            let up = share(&rise, &|v| v > STEP);
            let middle = median(&mut change);
            seen.dark[i] = down && middle < -MIDDLE;
            seen.bright[i] = up && median(&mut rise) > MIDDLE;
        }
    }
    Some(seen)
}

fn median(v: &mut [f32]) -> f32 {
    if v.is_empty() {
        return f32::NAN;
    }
    let m = v.len() / 2;
    *v.select_nth_unstable_by(m, f32::total_cmp).1
}

/// Averaged over 3 by 3 pixels, narrower than any stroke. Missing pixels
/// and the image's edge stay as they are.
fn soften(p: &[f32], w: usize, h: usize) -> Vec<f32> {
    let mut out = p.to_vec();
    for y in 1..h - 1 {
        for x in 1..w - 1 {
            let mut sum = 0.0;
            for yy in y - 1..=y + 1 {
                sum += p[yy * w + x - 1] + p[yy * w + x] + p[yy * w + x + 1];
            }
            if sum.is_finite() {
                out[y * w + x] = sum / 9.0;
            }
        }
    }
    out
}

/// Glass that reaches [`OPEN_MM`] from any tissue, out to the tissue: round
/// the section and in large holes. Specks of dust are not tissue.
fn open_glass(section: &[bool], w: usize, h: usize, px_mm: f64) -> Vec<bool> {
    let section = smooth(section, w, h);
    let (labels, n) = label(&section, w, h);
    let mut sizes = vec![0usize; n + 1];
    for l in &labels {
        sizes[*l as usize] += 1;
    }
    let least = (DUST_MM2 / (px_mm * px_mm)) as usize;
    let glass: Vec<bool> = labels
        .iter()
        .map(|l| *l == 0 || sizes[*l as usize] < least)
        .collect();
    let reach = OPEN_MM / px_mm;
    // Glass goes on beyond the image's edge.
    let near: Vec<bool> = depths(&glass, w, h, 1e6)
        .iter()
        .map(|d| f64::from(*d) < reach)
        .collect();
    depths(&near, w, h, 1e6)
        .iter()
        .zip(&glass)
        .map(|(d, g)| *g && f64::from(*d) <= reach + 3.0)
        .collect()
}

/// Each channel's level over bare glass: the most common value among the
/// darker, even places, all channels taken together.
/// Also returns the joint brightness (NaN where channels are missing) and
/// its value over glass.
fn glass_levels(logs: &[Vec<f32>], w: usize) -> (Vec<f32>, f32, Vec<f32>) {
    let n = logs[0].len();
    let mut scratch = Vec::new();
    let middles: Vec<f32> = logs
        .iter()
        .map(|p| {
            scratch.clear();
            scratch.extend(p.iter().copied().filter(|v| v.is_finite()));
            median(&mut scratch)
        })
        .collect();
    let mut joint: Vec<f32> = Vec::with_capacity(n);
    let mut all = Vec::with_capacity(logs.len());
    for i in 0..n {
        all.clear();
        all.extend(
            logs.iter()
                .zip(&middles)
                .map(|(p, m)| p[i] - m)
                .filter(|v| v.is_finite()),
        );
        joint.push(if all.len() * 10 < logs.len() * 9 {
            f32::NAN
        } else {
            median(&mut all)
        });
    }
    let mut sorted: Vec<f32> = joint.iter().copied().filter(|v| v.is_finite()).collect();
    if sorted.is_empty() {
        return (joint, f32::NAN, vec![f32::NAN; logs.len()]);
    }
    sorted.sort_unstable_by(f32::total_cmp);
    let half = sorted[sorted.len() / 2];
    // Glass is even and tissue is not: on a slide full of tissue the most
    // common dark value is tissue, but not among the even places.
    let mut even: Vec<f32> = Vec::new();
    for y in 2..(n / w).saturating_sub(2) {
        for x in 2..w - 2 {
            let v = joint[y * w + x];
            if v <= half && spread(&joint, w, x, y) < EVEN_GLASS {
                even.push(v);
            }
        }
    }
    even.sort_unstable_by(f32::total_cmp);
    let mode = if even.len() * 100 >= sorted.len() {
        peak(&even)
    } else {
        // No glass to speak of: take the darkest places.
        sorted[sorted.len() / 50]
    };
    let glass = logs
        .iter()
        .map(|p| {
            scratch.clear();
            scratch.extend(
                p.iter()
                    .zip(&joint)
                    .filter(|(v, j)| v.is_finite() && (**j - mode).abs() < 0.1)
                    .map(|(v, _)| *v),
            );
            median(&mut scratch)
        })
        .collect();
    (joint, mode, glass)
}

/// Standard deviation of the 5 by 5 values round a pixel; NaN when any is.
fn spread(v: &[f32], w: usize, x: usize, y: usize) -> f32 {
    let (mut sum, mut squares) = (0.0, 0.0);
    for yy in y - 2..=y + 2 {
        for v in &v[yy * w + x - 2..=yy * w + x + 2] {
            sum += v;
            squares += v * v;
        }
    }
    (squares / 25.0 - (sum / 25.0).powi(2)).max(0.0).sqrt()
}

/// The most crowded 0.1-wide stretch of sorted values: its middle.
fn peak(sorted: &[f32]) -> f32 {
    let (mut best, mut at, mut lo) = (0, sorted[0], 0);
    for hi in 0..sorted.len() {
        while sorted[hi] - sorted[lo] > 0.1 {
            lo += 1;
        }
        if hi - lo >= best {
            best = hi - lo;
            at = sorted[(hi + lo) / 2];
        }
    }
    at
}

/// The median tissue level within 7 blocks of each block (a block is its
/// own median), so a stroke does not count as its own surroundings. NaN
/// where less than a tenth of that is tissue.
fn surroundings(p: &[f32], tissue: &[bool], w: usize, h: usize, block: usize) -> Vec<f32> {
    let (bw, bh) = (w.div_ceil(block), h.div_ceil(block));
    let mut v = Vec::new();
    let mut small = Vec::with_capacity(bw * bh);
    for by in 0..bh {
        for bx in 0..bw {
            v.clear();
            let mut all = 0;
            for y in by * block..((by + 1) * block).min(h) {
                let row = y * w + bx * block..y * w + ((bx + 1) * block).min(w);
                all += row.len();
                v.extend(
                    row.filter(|i| tissue[*i])
                        .map(|i| p[i])
                        .filter(|v| v.is_finite()),
                );
            }
            small.push(if v.len() * 3 < all {
                f32::NAN
            } else {
                median(&mut v)
            });
        }
    }
    let mut out = Vec::with_capacity(bw * bh);
    for by in 0..bh {
        for bx in 0..bw {
            v.clear();
            let mut all = 0;
            for y in by.saturating_sub(7)..(by + 8).min(bh) {
                let row = &small[y * bw + bx.saturating_sub(7)..y * bw + (bx + 8).min(bw)];
                all += row.len();
                v.extend(row.iter().copied().filter(|v| v.is_finite()));
            }
            out.push(if v.len() * 10 < all {
                f32::NAN
            } else {
                median(&mut v)
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const UM: f64 = 20.0;
    const W: usize = 900;
    const H: usize = 600;

    /// A slide with this many channels, an 18 by 12 mm frame: tissue with its own pattern
    /// in each channel, glass round it, and a tear through it.
    fn slide_of(channels: usize) -> Planes {
        let mut seed = 7u32;
        let mut noise = move || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 16) as f32 / 65_536.0
        };
        let planes = (0..channels)
            .map(|c| {
                let mut p = vec![0f32; W * H];
                for y in 0..H {
                    for x in 0..W {
                        let tissue = (60..840).contains(&x)
                            && (60..540).contains(&y)
                            && !(500..506).contains(&(x + y / 9));
                        let wave = ((x * (c + 3)) as f32 / 90.0).sin()
                            * ((y * (c + 2)) as f32 / 70.0).cos();
                        p[y * W + x] = if tissue {
                            900.0 + 250.0 * wave + 300.0 * noise()
                        } else {
                            400.0 + 10.0 * noise()
                        };
                    }
                }
                p
            })
            .collect();
        Planes {
            width: W as u32,
            height: H as u32,
            planes,
        }
    }

    fn slide() -> Planes {
        slide_of(8)
    }

    /// Four letters, 3 mm tall in a 0.4 mm stroke ("HEHE"), over tissue, as
    /// a list of pixels.
    fn letters() -> Vec<usize> {
        let mut at = Vec::new();
        let mut bar = |x0: usize, y0: usize, w: usize, h: usize| {
            for y in y0..y0 + h {
                at.extend((x0..x0 + w).map(|x| y * W + x));
            }
        };
        for n in 0..4 {
            let x = 120 + n * 130;
            bar(x, 200, 20, 150);
            if n % 2 == 0 {
                bar(x + 70, 200, 20, 150);
                bar(x, 265, 90, 20);
            } else {
                for y in [200, 265, 330] {
                    bar(x, y, 80, 20);
                }
            }
        }
        at
    }

    fn change(img: &mut Planes, channels: std::ops::Range<usize>, by: impl Fn(usize, f32) -> f32) {
        for c in channels {
            for i in letters() {
                img.planes[c][i] = by(c, img.planes[c][i]);
            }
        }
    }

    fn writing(img: &Planes) -> Vec<InkMark> {
        ink_marks(img, UM)
            .into_iter()
            .filter(|m| m.class == InkClass::Writing)
            .collect()
    }

    fn assert_found(marks: &[InkMark]) {
        assert_eq!(marks.len(), 1, "{marks:?}");
        let b = marks[0].bbox;
        assert!(b[0] < 150.0 && b[2] > 560.0, "{b:?}");
        assert!(b[1] > 180.0 && b[3] < 370.0, "{b:?}");
    }

    #[test]
    fn a_clean_slide_has_no_ink() {
        assert_eq!(ink_marks(&slide(), UM), Vec::new());
    }

    #[test]
    fn dark_ink_in_every_channel_is_writing() {
        let mut img = slide();
        // A different share gets through at each wavelength.
        change(&mut img, 0..8, |c, v| v * (0.15 + 0.05 * c as f32));
        assert_found(&writing(&img));
    }

    #[test]
    fn glowing_ink_in_every_channel_is_writing() {
        let mut img = slide();
        change(&mut img, 0..8, |_, v| v + 1500.0);
        assert_found(&writing(&img));
    }

    #[test]
    fn ink_that_lets_far_red_through_is_writing() {
        let mut img = slide_of(16);
        change(&mut img, 0..9, |_, v| v * 0.3);
        assert_found(&writing(&img));
    }

    #[test]
    fn a_stain_with_the_same_shape_is_not_ink() {
        // Bright in two channels, dark in one: biology, not the glass.
        let mut img = slide();
        change(&mut img, 0..2, |_, v| v * 3.0);
        change(&mut img, 2..3, |_, v| v * 0.3);
        assert_eq!(ink_marks(&img, UM), Vec::new());
    }

    #[test]
    fn half_of_a_small_panel_is_not_enough() {
        let mut img = slide_of(6);
        let clean = img.clone();
        change(&mut img, 0..3, |_, v| v * 0.3);
        assert_eq!(ink_marks(&img, UM), Vec::new());
        let mut img = clean;
        change(&mut img, 0..5, |_, v| v * 0.3);
        assert_found(&writing(&img));
    }

    #[test]
    fn unread_pixels_and_small_images_are_not_ink() {
        let mut img = slide();
        change(&mut img, 0..8, |_, _| f32::NAN);
        assert_eq!(ink_marks(&img, UM), Vec::new());
        let tiny = Planes {
            width: 4,
            height: 4,
            planes: vec![vec![1.0; 16]; 3],
        };
        assert_eq!(ink_marks(&tiny, UM), Vec::new());
        let blank = Planes {
            width: 64,
            height: 64,
            planes: vec![vec![0.0; 64 * 64]; 3],
        };
        assert_eq!(ink_marks(&blank, UM), Vec::new());
    }
}
