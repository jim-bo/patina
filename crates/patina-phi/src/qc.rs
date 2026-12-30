//! Slide QC on the overview: where the tissue is, how much there is, and
//! whether it is in focus, evenly stained and free of pen, after HistoQC
//! (Janowczyk et al. 2019), which measures the same things on a low-power
//! image and leaves the limits to each lab.
//!
//! It reads the same overview the PHI check's ink pass reads (no larger
//! than [`images::OVERVIEW_MAX`] on its longer side), averages it to about
//! [`WORK_UM`] µm per pixel and then:
//!
//! - **tissue**: what a small model that reads the slide at 40 µm per pixel
//!   calls tissue ([`tissue`]), pale tissue such as fat included. Pieces
//!   smaller than [`Options::min_part_mm2`] are not measured; they are kept
//!   as *ignored* outlines, so a person sees what was left out. Holes stay
//!   holes. The area is in mm² from the slide's pixel size.
//! - **stained tissue**: the tissue's pixels that are coloured (the spread
//!   of R, G, B at least [`MIN_SPREAD`]) or darker than [`MAX_GREY`], and not
//!   marker ink. Colour, brightness, contrast and focus are judged on these:
//!   pale fat has none to judge.
//! - **blur, folds and pen**: outlined by a small model that reads
//!   the tissue at about 2 µm per pixel ([`artefacts`]). Each is a share of
//!   the tissue; *usable* tissue is what none of them covers. Out-of-focus
//!   areas too slight to show at 2 µm are not found.
//! - on a slide with no pixels that fine, only **blur** is measured: the
//!   share of tissue blocks whose Laplacian (on the overview, before
//!   averaging) varies less than [`SHARP_VARIANCE`], which finds badly
//!   smeared areas.
//! - **brightness** and **contrast**: mean and spread of grey over the
//!   stained tissue; **stain**: its mean colour.
//! - **pen marks**: marker-ink marks bigger than a speck ([`ink`]).
//!
//! [`record`] keeps the numbers as pairs under the source `qc`
//! ([`patina_core::workflow::QC_KEYS`]) and the outlines as annotations
//! (`Tissue`, `Ignored` and one class per artefact), replacing those of an
//! earlier run.
//!
//! A multiplex slide has rules of its own, for which see [`multiplex_qc`];
//! its report comes back in [`QcReport::multiplex`] and is kept the same way.

use std::path::Path;

use geo::{Area, MapCoords, Simplify};
use patina_core::TileSource;
use patina_core::project::{ProjectId, ProjectStore, SlideId};
use patina_core::workflow::QC_SOURCE;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::artefacts::{self, Kind};
use crate::images::{self, Rgb};
use crate::ink;
use crate::multiplex_qc;
use crate::tissue;

/// The QC rules' version, kept with the results.
pub const RULES: &str = "2026-12-24: tissue by model at 40 µm, also under pen and with its edge strips; blur, folds and pen by model at 2 µm";
/// Working pixel size, µm.
pub const WORK_UM: f64 = 8.0;
/// A pixel whose largest and smallest of R, G, B differ by this much is
/// stained.
pub const MIN_SPREAD: u8 = 18;
/// Grey below this counts as stained even without colour.
pub const MAX_GREY: u8 = 205;
/// Grey below this is the slide's edge or a label, not tissue.
pub const MIN_GREY: u8 = 25;
/// Tissue pieces smaller than this (mm²) are ignored unless the options say
/// otherwise: about 0.15 mm across, which suits biopsies.
pub const MIN_PART_MM2: f64 = 0.02;
/// A minimum that suits large resections, about 0.5 mm across.
pub const MIN_PART_RESECTION_MM2: f64 = 0.25;
/// Ignored pieces smaller than this (mm²) are specks: not outlined either.
pub const SPECK_MM2: f64 = 0.002;
/// Holes smaller than this (mm²) are closed in the outlines, which would
/// have thousands in lung. The area never counts them.
pub const MIN_HOLE_MM2: f64 = 0.01;
/// A stained piece up to this size (mm²) is tissue when it is mostly
/// coloured and the model finds it at least this likely anywhere on it.
/// Chosen on 65 of the tissue model's training images.
pub const LOOSE_MM2: f64 = 1.0;
pub const LOOSE_LIKELIHOOD: f32 = 0.05;
/// A piece under [`MIN_PART_MM2`] this close (µm) to larger tissue is a strip
/// of its edge that the outline cut off, not a loose piece. Chosen on the
/// benchmark's `tune` slides and 40 of the tissue model's training images.
const EDGE_STRIP_UM: f64 = 60.0;
/// Solid ink smaller than this (mm²) is not looked under: a short thin stroke.
const PEN_STROKE_MM2: f64 = 0.05;
/// How far a stroke's soft edge reaches, µm.
const PEN_EDGE_UM: f64 = 24.0;
/// Variance of the Laplacian below which a block is blurred.
pub const SHARP_VARIANCE: f64 = 25.0;
/// Annotation class of the tissue outline.
pub const TISSUE_CLASS: &str = "Tissue";
const TISSUE_COLOR: [u8; 3] = [63, 185, 80];
/// Annotation class of the pieces too small to count.
pub const IGNORED_CLASS: &str = "Ignored";
const IGNORED_COLOR: [u8; 3] = [139, 148, 158];

/// A polygon: its outer ring, then its holes.
pub type Rings = Vec<Vec<[f64; 2]>>;

/// What a lab can set.
#[derive(Debug, Clone, PartialEq)]
pub struct Options {
    /// Tissue pieces smaller than this (mm²) are ignored (H&E slides).
    pub min_part_mm2: f64,
    /// What to look for on a multiplex slide, and how strictly; `None`
    /// refuses such slides.
    pub multiplex: Option<patina_core::multiplex_qc::Settings>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            min_part_mm2: MIN_PART_MM2,
            multiplex: None,
        }
    }
}

impl Options {
    /// From a command's or a run's `min_part_mm2`; the default when there is
    /// none.
    pub fn from_value(v: &Value) -> Result<Self, String> {
        let n = match v {
            Value::Null => return Ok(Self::default()),
            Value::Number(n) => n.as_f64(),
            Value::String(s) => s.trim().parse().ok(),
            _ => None,
        };
        match n {
            Some(n) if (0.0..=100.0).contains(&n) => Ok(Self {
                min_part_mm2: n,
                ..Self::default()
            }),
            _ => Err(format!(
                "min_part_mm2 is an area in mm² from 0 to 100, not {v}"
            )),
        }
    }

    /// From an object of settings: `min_part_mm2`, and for multiplex slides
    /// those of [`patina_core::multiplex_qc::SETTINGS`], unless `multiplex`
    /// is false.
    pub fn from_params(v: &Value) -> Result<Self, String> {
        let multiplex =
            (v["multiplex"] != false).then(|| patina_core::multiplex_qc::Settings::from_value(v));
        Ok(Self {
            multiplex: multiplex.transpose()?,
            ..Self::from_value(&v["min_part_mm2"])?
        })
    }

    /// As [`Options::from_params`] reads them.
    pub fn to_params(&self) -> Value {
        let mut v = match &self.multiplex {
            Some(m) => m.to_value(),
            None => json!({ "multiplex": false }),
        };
        v["min_part_mm2"] = json!(self.min_part_mm2);
        v
    }
}

/// One outlined patch of blur, fold or pen.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Artefact {
    pub kind: Kind,
    pub area_mm2: f64,
    pub outline: Rings,
}

/// What slide QC measured.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct QcReport {
    pub tissue_mm2: f64,
    /// Tissue over the whole slide.
    pub tissue_share: f64,
    /// Share of the tissue that is blurred.
    pub blur: f64,
    /// Mean grey of the tissue, 0 to 255.
    pub brightness: f64,
    /// Standard deviation of grey over the tissue.
    pub contrast: f64,
    /// Mean colour of the tissue, `#rrggbb`.
    pub stain: String,
    pub pen_marks: usize,
    /// Shares of the tissue under a fold or pen.
    #[serde(default)]
    pub fold: f64,
    #[serde(default)]
    pub pen: f64,
    /// Tissue that none of blur, folds and pen covers.
    #[serde(default)]
    pub usable_mm2: f64,
    /// Why blur, folds and pen were not outlined, when they were
    /// not. `fold` and `pen` then say nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_outlined: Option<String>,
    /// Pieces smaller than this were ignored, and their total area.
    #[serde(default)]
    pub min_part_mm2: f64,
    #[serde(default)]
    pub ignored_mm2: f64,
    /// Tissue outlines, in the measured image's pixels (level 0 after
    /// [`check_source`]).
    #[serde(default)]
    pub tissue: Vec<Rings>,
    /// Outlines of the ignored pieces, specks left out.
    #[serde(default)]
    pub ignored: Vec<Rings>,
    #[serde(default)]
    pub artefacts: Vec<Artefact>,
    /// The slide states no pixel size: pieces were judged as if it had
    /// [`ink::ASSUMED_MPP`], and the areas in mm² say nothing
    /// ([`QcReport::mm2`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub no_pixel_size: bool,
    /// What was found on a multiplex slide. Of the rest only the tissue and
    /// the shares of usable, out-of-focus and folded areas are then filled in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub multiplex: Option<Box<multiplex_qc::Report>>,
}

impl QcReport {
    /// One of the report's areas; `None` when the slide states no pixel
    /// size to work it out from.
    pub fn mm2(&self, area: f64) -> Option<f64> {
        (!self.no_pixel_size).then_some(area)
    }

    /// The tissue and how much of it is usable, in words.
    pub fn tissue_text(&self) -> String {
        tissue_text(self.mm2(self.tissue_mm2), self.mm2(self.usable_mm2))
    }
}

/// [`QcReport::tissue_text`] of a reply's two areas.
pub fn tissue_text(tissue_mm2: Option<f64>, usable_mm2: Option<f64>) -> String {
    match (tissue_mm2, usable_mm2) {
        (Some(t), Some(u)) => format!("{t:.1} mm² of tissue, {u:.1} mm² of it usable"),
        _ => "Tissue outlined, but its area is not known: the slide states no pixel size".into(),
    }
}

/// The connected parts of a mask, as lists of pixel indices.
pub(crate) fn parts(mask: &[bool], width: usize) -> Vec<Vec<usize>> {
    let height = mask.len().checked_div(width).unwrap_or(0);
    let mut seen = vec![false; mask.len()];
    let mut out = Vec::new();
    for start in 0..mask.len() {
        if !mask[start] || seen[start] {
            continue;
        }
        let mut part = vec![start];
        seen[start] = true;
        let mut i = 0;
        while i < part.len() {
            let p = part[i];
            i += 1;
            let (x, y) = (p % width, p / width);
            let mut push = |q: usize| {
                if mask[q] && !seen[q] {
                    seen[q] = true;
                    part.push(q);
                }
            };
            if x > 0 {
                push(p - 1);
            }
            if x + 1 < width {
                push(p + 1);
            }
            if y > 0 {
                push(p - width);
            }
            if y + 1 < height {
                push(p + width);
            }
        }
        out.push(part);
    }
    out
}

/// A mask's outlines with their holes, one polygon per piece, with a mask
/// pixel `scale` units wide. Holes under `min_hole` mask pixels are closed.
pub(crate) fn outlines(
    mask: &[bool],
    width: usize,
    height: usize,
    scale: f64,
    min_hole: f64,
) -> Vec<Rings> {
    let ring = |l: &geo::LineString<f64>| l.0.iter().map(|c| [c.x, c.y]).collect::<Vec<_>>();
    patina_core::wand::mask_to_polygons(mask, width, height)
        .simplify(1.0)
        .map_coords(|c| geo::Coord {
            x: c.x * scale,
            y: c.y * scale,
        })
        .0
        .iter()
        .filter(|p| p.unsigned_area() > 0.0)
        .map(|p| {
            let holes = p.interiors().iter().filter(|h| {
                h.0.len() > 3
                    && geo::Polygon::new((*h).clone(), vec![]).unsigned_area()
                        >= min_hole * scale * scale
            });
            std::iter::once(p.exterior())
                .chain(holes)
                .map(ring)
                .collect()
        })
        .collect()
}

/// The tissue of the measured image: one flag per work pixel.
struct Tissue {
    mask: Vec<bool>,
    /// The part of `mask` that is stained.
    stained: Vec<bool>,
    width: usize,
    /// Image pixels per work pixel.
    k: usize,
}

fn grey(p: &[u8]) -> f64 {
    0.299 * f64::from(p[0]) + 0.587 * f64::from(p[1]) + 0.114 * f64::from(p[2])
}

/// The difference between the largest and the smallest of R, G and B.
fn spread(p: [u8; 3]) -> u8 {
    p[0].max(p[1]).max(p[2]) - p[0].min(p[1]).min(p[2])
}

fn is_stained(p: [u8; 3]) -> bool {
    let g = grey(&p);
    (spread(p) >= MIN_SPREAD || g < f64::from(MAX_GREY))
        && g >= f64::from(MIN_GREY)
        && !ink::is_ink(p)
}

/// The slide's black edge and missing tiles: dark, colourless pieces that
/// reach the image's border or are pure black. A black pen stroke is neither.
fn black_edge(work: &[[u8; 3]], width: usize) -> Vec<bool> {
    let dark: Vec<bool> = work
        .iter()
        .map(|&c| grey(&c) < f64::from(MIN_GREY) && spread(c) < MIN_SPREAD)
        .collect();
    let mut out = vec![false; work.len()];
    for part in parts(&dark, width) {
        let border = |&i: &usize| {
            let x = i % width;
            x == 0 || x + 1 == width || i < width || i + width >= work.len()
        };
        let pure = part.iter().filter(|&&i| work[i].iter().all(|&v| v <= 8));
        if part.iter().any(border) || pure.count() * 2 >= part.len() {
            for i in part {
                out[i] = true;
            }
        }
    }
    out
}

/// Pen strokes, with their soft edges and what shows through them.
fn pen_strokes(work: &[[u8; 3]], width: usize, um: f64) -> Vec<bool> {
    let height = work.len() / width;
    let ink: Vec<bool> = work.iter().map(|&c| ink::is_pen(c)).collect();
    // As `ink::ink_marks`: stain that happens to be ink-coloured is scattered.
    let not: Vec<bool> = ink.iter().map(|i| !i).collect();
    let mut solid: Vec<bool> = ink::dilate(&not, width, height, 1)
        .iter()
        .map(|n| !n)
        .collect();
    let least = (PEN_STROKE_MM2 / (um / 1000.0).powi(2)) as usize;
    for part in parts(&solid, width) {
        if part.len() < least {
            for i in part {
                solid[i] = false;
            }
        }
    }
    let r = (PEN_EDGE_UM / um).ceil() as usize + 1;
    ink::dilate(&solid, width, height, r)
}

/// The ways [`see_through`] looks out from under a stroke, as steps in x and
/// y; it looks the opposite ways too.
const LOOK: [(isize, isize); 8] = [
    (1, 0),
    (2, 1),
    (1, 1),
    (1, 2),
    (0, 1),
    (-1, 2),
    (-1, 1),
    (-2, 1),
];

/// Pen hides what is under it, so there a pixel is tissue when most of the 16
/// ways out from under the pen end on tissue. A stroke across tissue is filled
/// in, one across the tissue's edge gets one clean edge, and a ring drawn close
/// round the tissue stays outside.
fn see_through(mask: &mut [bool], pen: &[bool], width: usize) {
    let height = mask.len() / width;
    let mut votes = vec![0u8; mask.len()];
    let mut end = vec![false; mask.len()];
    for (dx, dy) in LOOK {
        for sign in [1, -1] {
            let (dx, dy) = (dx * sign, dy * sign);
            // Each pixel passes on what the next one that way found, so that
            // one has to come first.
            let backwards = dy > 0 || (dy == 0 && dx > 0);
            for k in 0..mask.len() {
                let i = if backwards { mask.len() - 1 - k } else { k };
                end[i] = if pen[i] {
                    let x = (i % width).checked_add_signed(dx).filter(|&x| x < width);
                    let y = (i / width).checked_add_signed(dy).filter(|&y| y < height);
                    matches!((x, y), (Some(x), Some(y)) if end[y * width + x])
                } else {
                    mask[i]
                };
                votes[i] += u8::from(end[i]);
            }
        }
    }
    for (i, votes) in votes.into_iter().enumerate() {
        if pen[i] {
            mask[i] = usize::from(votes) > LOOK.len();
        }
    }
}

/// Join the strips along the tissue's edge to it. The model's line runs a
/// little inside the edge, and stain beyond it comes in as pieces of its own
/// (issue 345). Each pixel of such a piece is filled in up to the nearest
/// larger tissue, unless that is further than [`EDGE_STRIP_UM`] or the gap is
/// the slide's black edge. Specks stay as they are.
fn join_edge_strips(mask: &mut [bool], black: &[bool], width: usize, um: f64) {
    let height = mask.len() / width;
    let px = |mm2: f64| (mm2 / (um / 1000.0).powi(2)).ceil() as usize;
    let (speck, least) = (px(SPECK_MM2), px(MIN_PART_MM2));
    let (large, small): (Vec<_>, Vec<_>) = parts(mask, width)
        .into_iter()
        .filter(|p| p.len() >= speck)
        .partition(|p| p.len() >= least);
    let mut tissue = vec![false; mask.len()];
    for i in large.into_iter().flatten() {
        tissue[i] = true;
    }
    // From one pixel's middle to another's; two pixels bridge a gap of one.
    let reach = (EDGE_STRIP_UM / um).max(2.0);
    let r = reach as usize;
    for i in small.into_iter().flatten() {
        let (x, y) = (i % width, i / width);
        let mut nearest = None;
        for ty in y.saturating_sub(r)..=(y + r).min(height - 1) {
            for tx in x.saturating_sub(r)..=(x + r).min(width - 1) {
                let d = tx.abs_diff(x).pow(2) + ty.abs_diff(y).pow(2);
                if tissue[ty * width + tx]
                    && d as f64 <= reach * reach
                    && nearest.is_none_or(|(n, _, _)| d < n)
                {
                    nearest = Some((d, tx, ty));
                }
            }
        }
        let Some((_, tx, ty)) = nearest else { continue };
        let (mut x, mut y) = (x, y);
        while (x, y) != (tx, ty) {
            if tx.abs_diff(x) > ty.abs_diff(y) {
                x = if tx > x { x + 1 } else { x - 1 };
            } else {
                y = if ty > y { y + 1 } else { y - 1 };
            }
            let at = y * width + x;
            if black[at] {
                break;
            }
            mask[at] = true;
        }
    }
}

/// Which work pixels are tissue: what the model calls tissue, also under pen
/// ([`see_through`]), without the slide's black edge, and small loose pieces
/// that it only half sees. At 40 µm a piece of 0.1 mm² is a few pixels across,
/// and the model found 23 of 53 such pieces on its own training images; with
/// these, 35. Strips along the edge belong to it ([`join_edge_strips`]).
fn find_tissue(work: &[[u8; 3]], stained: &[bool], width: usize, um: f64) -> Vec<bool> {
    let p = tissue::likelihood(work, width, um).expect("the built-in tissue model runs");
    let edge = black_edge(work, width);
    let mut mask: Vec<bool> = p
        .iter()
        .zip(&edge)
        .map(|(&p, edge)| p >= 0.5 && !edge)
        .collect();
    let most = (LOOSE_MM2 / (um / 1000.0).powi(2)) as usize;
    for part in parts(stained, width) {
        let coloured = part.iter().filter(|&&i| spread(work[i]) >= MIN_SPREAD);
        if part.len() <= most
            && part.iter().any(|&i| p[i] >= LOOSE_LIKELIHOOD)
            && coloured.count() * 2 >= part.len()
        {
            for i in part {
                mask[i] = true;
            }
        }
    }
    see_through(&mut mask, &pen_strokes(work, width, um), width);
    for (m, e) in mask.iter_mut().zip(&edge) {
        *m &= !e;
    }
    join_edge_strips(&mut mask, &edge, width, um);
    mask
}

/// Measure an RGB image whose pixels are `um_per_px` µm: everything the
/// overview shows. Blur is the overview's.
pub fn measure(img: &Rgb, um_per_px: f64, options: &Options) -> QcReport {
    measure_tissue(img, um_per_px, options).0
}

fn measure_tissue(img: &Rgb, um_per_px: f64, options: &Options) -> (QcReport, Tissue) {
    let um = if um_per_px.is_finite() && um_per_px > 0.0 {
        um_per_px
    } else {
        ink::ASSUMED_MPP * 16.0
    };
    let (w, h) = (img.width as usize, img.height as usize);
    let k = ((WORK_UM / um).round() as usize).max(1);
    let (ww, wh) = (w.div_ceil(k), h.div_ceil(k));
    let work_um = um * k as f64;
    // Average into work pixels.
    let mut sum = vec![[0u32; 4]; ww * wh];
    for y in 0..h {
        for x in 0..w {
            let p = &img.pixels[(y * w + x) * 3..(y * w + x) * 3 + 3];
            let c = &mut sum[(y / k) * ww + x / k];
            c[0] += u32::from(p[0]);
            c[1] += u32::from(p[1]);
            c[2] += u32::from(p[2]);
            c[3] += 1;
        }
    }
    let work: Vec<[u8; 3]> = sum
        .iter()
        .map(|c| {
            let n = c[3].max(1);
            [(c[0] / n) as u8, (c[1] / n) as u8, (c[2] / n) as u8]
        })
        .collect();
    let mut stained: Vec<bool> = work.iter().map(|&p| is_stained(p)).collect();
    let mut mask = find_tissue(&work, &stained, ww, work_um);
    // Set pieces under the minimum aside.
    let px_mm2 = (work_um / 1000.0).powi(2);
    let min_px = (options.min_part_mm2 / px_mm2).ceil() as usize;
    let speck_px = (SPECK_MM2 / px_mm2).ceil() as usize;
    let mut small = vec![false; mask.len()];
    let mut ignored_px = 0;
    for part in parts(&mask, ww) {
        if part.len() < min_px {
            let shown = part.len() >= speck_px;
            if shown {
                ignored_px += part.len();
            }
            for p in part {
                mask[p] = false;
                small[p] = shown;
            }
        }
    }
    let n = mask.iter().filter(|&&m| m).count();
    for (s, m) in stained.iter_mut().zip(&mask) {
        *s &= *m;
    }
    let n_stained = stained.iter().filter(|&&m| m).count();
    // Grey and colour over the stained tissue.
    let (mut gs, mut gs2, mut rgb) = (0.0, 0.0, [0.0f64; 3]);
    for (p, _) in work.iter().zip(&stained).filter(|(_, m)| **m) {
        let g = grey(p);
        gs += g;
        gs2 += g * g;
        for c in 0..3 {
            rgb[c] += f64::from(p[c]);
        }
    }
    let nf = n_stained.max(1) as f64;
    let mean = gs / nf;
    let contrast = (gs2 / nf - mean * mean).max(0.0).sqrt();
    let stain = format!(
        "#{:02x}{:02x}{:02x}",
        (rgb[0] / nf) as u8,
        (rgb[1] / nf) as u8,
        (rgb[2] / nf) as u8
    );
    // Blur: Laplacian variance per block of 4 × 4 work pixels that is
    // mostly stained tissue, on the image as read.
    let g: Vec<f64> = img
        .pixels
        .as_chunks::<3>()
        .0
        .iter()
        .map(|p| grey(p))
        .collect();
    let block = 4 * k;
    let (mut blocks, mut blurred) = (0usize, 0usize);
    for by in (1..h.saturating_sub(1)).step_by(block) {
        for bx in (1..w.saturating_sub(1)).step_by(block) {
            let (x1, y1) = ((bx + block).min(w - 1), (by + block).min(h - 1));
            let (mut t, mut all) = (0, 0);
            for y in (by..y1).step_by(k) {
                for x in (bx..x1).step_by(k) {
                    all += 1;
                    if stained[(y / k) * ww + x / k] {
                        t += 1;
                    }
                }
            }
            if all == 0 || t * 2 < all {
                continue;
            }
            let (mut s, mut s2, mut m) = (0.0, 0.0, 0.0);
            for y in by..y1 {
                for x in bx..x1 {
                    let i = y * w + x;
                    let l = g[i - 1] + g[i + 1] + g[i - w] + g[i + w] - 4.0 * g[i];
                    s += l;
                    s2 += l * l;
                    m += 1.0;
                }
            }
            let var = s2 / m - (s / m).powi(2);
            blocks += 1;
            if var < SHARP_VARIANCE {
                blurred += 1;
            }
        }
    }
    let pen_marks = strokes(&ink::ink_marks(img, um));
    let min_hole = MIN_HOLE_MM2 / px_mm2;
    let tissue = outlines(&mask, ww, wh, k as f64, min_hole);
    let ignored = outlines(&small, ww, wh, k as f64, min_hole);
    let blur = if blocks == 0 {
        0.0
    } else {
        blurred as f64 / blocks as f64
    };
    let tissue_mm2 = n as f64 * px_mm2;
    let report = QcReport {
        tissue_mm2,
        tissue_share: n as f64 / (ww * wh).max(1) as f64,
        blur,
        brightness: mean,
        contrast,
        stain,
        pen_marks,
        usable_mm2: tissue_mm2 * (1.0 - blur),
        min_part_mm2: options.min_part_mm2,
        ignored_mm2: ignored_px as f64 * px_mm2,
        tissue,
        ignored,
        ..Default::default()
    };
    let tissue = Tissue {
        mask,
        stained,
        width: ww,
        k,
    };
    (report, tissue)
}

/// How many separate marks were drawn. One stroke can be boxed twice, as
/// writing where it winds and as a pen mark, so marks whose boxes overlap
/// count once. A ring is drawn round something, so its box says nothing about
/// the marks inside it.
fn strokes(marks: &[ink::InkMark]) -> usize {
    let mut groups: Vec<Vec<[f32; 4]>> = Vec::new();
    let mut rings = 0;
    for m in marks.iter().filter(|m| m.class != ink::InkClass::Speck) {
        if m.ring {
            rings += 1;
            continue;
        }
        let meets = |g: &Vec<[f32; 4]>| {
            g.iter().any(|b| {
                b[0] < m.bbox[2] && m.bbox[0] < b[2] && b[1] < m.bbox[3] && m.bbox[1] < b[3]
            })
        };
        let (near, rest): (Vec<_>, Vec<_>) = groups.into_iter().partition(meets);
        groups = rest;
        let mut joined = near.concat();
        joined.push(m.bbox);
        groups.push(joined);
    }
    rings + groups.len()
}

/// QC of a slide; outlines in level-0 pixels. An error when part of the
/// overview can't be read: it would pass for glass. `progress` hears the
/// share done, on a multiplex slide, and may say to stop.
pub fn check_source(
    src: &dyn TileSource,
    options: &Options,
    progress: &(dyn Fn(f32) -> bool + Sync),
) -> Result<QcReport, String> {
    let Some((img, down, unread)) = images::overview(src) else {
        let Some(settings) = &options.multiplex else {
            return Err(
                "this slide QC reads H&E slides; use Multiplex slide QC for a multiplex slide"
                    .into(),
            );
        };
        return multiplex_qc::check(src, settings, progress).map(of_multiplex);
    };
    unread.none()?;
    let stated = src.info().microns_per_pixel;
    let mpp = stated.unwrap_or(ink::ASSUMED_MPP);
    let (mut r, t) = measure_tissue(&img, mpp * down, options);
    r.no_pixel_size = stated.is_none();
    for p in r
        .tissue
        .iter_mut()
        .chain(&mut r.ignored)
        .flatten()
        .flatten()
    {
        *p = [p[0] * down, p[1] * down];
    }
    let side = t.k as f64 * down;
    let on = |mask: &[bool], x: f64, y: f64| {
        let (x, y) = ((x / side) as usize, (y / side) as usize);
        x < t.width && mask.get(y * t.width + x) == Some(&true)
    };
    let is_tissue = |x: f64, y: f64| on(&t.mask, x, y);
    let is_stained = |x: f64, y: f64| on(&t.stained, x, y);
    match artefacts::find(src, &is_tissue) {
        Ok(maps) => add_artefacts(&mut r, maps, &is_tissue, &is_stained, mpp),
        Err(e) => r.not_outlined = Some(e),
    }
    Ok(r)
}

/// The parts of a multiplex slide's report that every slide's has.
fn of_multiplex(m: multiplex_qc::Report) -> QcReport {
    let s = &m.summary;
    let of = |k: &str| s.faults.get(k).copied().unwrap_or(0) as f64 / s.areas.max(1) as f64;
    QcReport {
        tissue_mm2: s.tissue_mm2,
        usable_mm2: s.tissue_mm2 * (1.0 - s.flagged as f64 / s.areas.max(1) as f64),
        blur: of("blur"),
        fold: of("fold"),
        tissue: m.tissue.clone(),
        multiplex: Some(Box::new(m)),
        ..QcReport::default()
    }
}

/// Put what the model found into the report: outlines, and shares of the
/// tissue, which it is judged on.
fn add_artefacts(
    r: &mut QcReport,
    mut maps: artefacts::Maps,
    is_tissue: &dyn Fn(f64, f64) -> bool,
    is_stained: &dyn Fn(f64, f64) -> bool,
    mpp: f64,
) {
    let (w, h, cell) = (maps.width, maps.height, maps.cell);
    let grid = |of: &dyn Fn(f64, f64) -> bool| -> Vec<bool> {
        (0..w * h)
            .map(|i| of(((i % w) as f64 + 0.5) * cell, ((i / w) as f64 + 0.5) * cell))
            .collect()
    };
    let tissue = grid(is_tissue);
    let total = tissue.iter().filter(|t| **t).count().max(1) as f64;
    let cell_mm2 = (cell * mpp / 1000.0).powi(2);
    // Glass and pale fat have no focus to judge.
    for (m, t) in maps.masks[0].iter_mut().zip(&grid(is_stained)) {
        *m &= *t;
    }
    let share = |hit: &dyn Fn(usize) -> bool| {
        (0..w * h).filter(|&i| tissue[i] && hit(i)).count() as f64 / total
    };
    r.blur = share(&|i| maps.masks[0][i]);
    r.fold = share(&|i| maps.masks[1][i]);
    r.pen = share(&|i| maps.masks[3][i]);
    r.usable_mm2 = r.tissue_mm2 * (1.0 - share(&|i| maps.masks.iter().any(|m| m[i])));
    for (kind, mask) in Kind::ALL.iter().zip(&maps.masks) {
        for outline in outlines(mask, w, h, cell, MIN_HOLE_MM2 / cell_mm2) {
            let area = |ring: &Vec<[f64; 2]>| {
                geo::Polygon::new(
                    ring.iter().map(|p| (p[0], p[1])).collect::<Vec<_>>().into(),
                    vec![],
                )
                .unsigned_area()
            };
            let px: f64 = area(&outline[0]) - outline[1..].iter().map(area).sum::<f64>();
            let area_mm2 = px * (mpp / 1000.0).powi(2);
            // Slivers left where glass was cut away.
            if area_mm2 >= SPECK_MM2 {
                r.artefacts.push(Artefact {
                    kind: *kind,
                    area_mm2,
                    outline,
                });
            }
        }
    }
}

/// QC of a slide file.
pub fn check_path(path: &Path, options: &Options) -> Result<QcReport, String> {
    check_path_with(path, options, &|_| true)
}

/// [`check_path`], telling `progress` the share done; it may say to stop.
pub fn check_path_with(
    path: &Path,
    options: &Options,
    progress: &(dyn Fn(f32) -> bool + Sync),
) -> Result<QcReport, String> {
    let src = patina_slide::open(path).map_err(|e| e.to_string())?;
    check_source(src.as_ref(), options, progress)
}

/// [`check_path_with`], for a slide of a project: a multiplex one is checked
/// under the channel names and the pixel size that people gave it there.
pub fn check_slide(
    slide: &patina_core::Slide,
    options: &Options,
    progress: &(dyn Fn(f32) -> bool + Sync),
) -> Result<QcReport, String> {
    let src = patina_slide::open(Path::new(&slide.uri)).map_err(|e| e.to_string())?;
    if src.info().channels.is_rgb() {
        return check_source(src.as_ref(), options, progress);
    }
    let info = slide.apply_to(src.info());
    check_source(&patina_core::WithInfo::new(src, info), options, progress)
}

/// A pair's value when a slide has no pixels fine enough to measure it.
pub const NOT_MEASURED: &str = "not measured";
/// What an area's pair says on a slide that states no pixel size. A gate on
/// it does not pass, so a person sees the slide.
pub const NO_PIXEL_SIZE: &str = "no pixel size";

/// A number as the pairs give it.
pub fn round(v: f64, places: i32) -> String {
    let f = 10f64.powi(places);
    format!("{}", (v * f).round() / f)
}

/// The pairs QC keeps (source `qc`). What was not measured says so, so an
/// earlier run's number does not stay.
pub fn pairs(r: &QcReport) -> Vec<(String, String)> {
    if let Some(m) = &r.multiplex {
        return multiplex_pairs(r, m);
    }
    let share = |v: f64| match &r.not_outlined {
        None => round(v, 3),
        Some(_) => NOT_MEASURED.to_owned(),
    };
    let area = |v: f64, places: i32| {
        r.mm2(v)
            .map_or_else(|| NO_PIXEL_SIZE.to_owned(), |v| round(v, places))
    };
    vec![
        ("QC tissue mm2".into(), area(r.tissue_mm2, 2)),
        ("QC blur".into(), round(r.blur, 3)),
        ("QC brightness".into(), round(r.brightness, 1)),
        ("QC contrast".into(), round(r.contrast, 1)),
        ("QC pen marks".into(), r.pen_marks.to_string()),
        ("QC fold".into(), share(r.fold)),
        ("QC pen".into(), share(r.pen)),
        ("QC usable mm2".into(), area(r.usable_mm2, 2)),
        ("QC ignored mm2".into(), area(r.ignored_mm2, 3)),
        ("QC smallest piece mm2".into(), round(r.min_part_mm2, 4)),
        ("QC stain".into(), r.stain.clone()),
        ("QC rules".into(), RULES.into()),
    ]
}

/// The pair that says which settings a multiplex slide was checked with.
pub const KEY_MADE_WITH: &str = "QC settings";

/// The same of a multiplex slide: shares are of the areas looked at.
fn multiplex_pairs(r: &QcReport, m: &multiplex_qc::Report) -> Vec<(String, String)> {
    let s = &m.summary;
    let share = |n: usize| round(n as f64 / s.areas.max(1) as f64, 3);
    let mut out = vec![
        ("QC tissue mm2".into(), round(r.tissue_mm2, 2)),
        ("QC usable mm2".into(), round(r.usable_mm2, 2)),
        ("QC areas".into(), s.areas.to_string()),
        ("QC flagged".into(), share(s.flagged)),
    ];
    for f in &patina_core::multiplex_qc::FAULTS {
        // What this run did not look for says so: an earlier run's number
        // would stay.
        let v = if m.settings.faults.contains_key(f.key) && !s.not_checked.contains_key(f.key) {
            share(s.faults.get(f.key).copied().unwrap_or(0))
        } else {
            NOT_MEASURED.to_owned()
        };
        out.push((format!("QC {}", f.name.to_lowercase()), v));
    }
    for (marker, n) in &s.usable {
        out.push((format!("QC usable: {marker}"), share(*n)));
    }
    out.push((KEY_MADE_WITH.into(), s.made_with.clone()));
    out.push(("QC rules".into(), patina_core::multiplex_qc::RULES.into()));
    out
}

fn feature(id: String, class: &str, color: [u8; 3], outline: &Rings) -> Value {
    json!({
        "type": "Feature",
        "id": id,
        "geometry": { "type": "Polygon", "coordinates": outline },
        "properties": {
            "objectType": "annotation",
            "classification": { "name": class, "color": color },
            "qc": true,
        },
    })
}

/// The tissue, the ignored pieces and the artefacts as annotations.
pub fn features(r: &QcReport) -> Vec<Value> {
    let tissue = r
        .tissue
        .iter()
        .enumerate()
        .map(|(i, o)| feature(format!("qc-tissue-{i}"), TISSUE_CLASS, TISSUE_COLOR, o));
    let ignored = r
        .ignored
        .iter()
        .enumerate()
        .map(|(i, o)| feature(format!("qc-ignored-{i}"), IGNORED_CLASS, IGNORED_COLOR, o));
    let artefacts = r.artefacts.iter().enumerate().map(|(i, a)| {
        let (class, color) = a.kind.class();
        feature(
            format!("qc-{}-{i}", a.kind.as_str()),
            class,
            color,
            &a.outline,
        )
    });
    let multiplex = r.multiplex.iter().flat_map(|m| &m.faults).enumerate();
    let multiplex = multiplex.filter_map(|(i, (key, marker, outline))| {
        let f = patina_core::multiplex_qc::fault(key)?;
        let mut v = feature(format!("qc-{key}-{i}"), f.name, f.color, outline);
        if let Some(m) = marker {
            v["properties"]["name"] = json!(m);
        }
        Some(v)
    });
    tissue
        .chain(ignored)
        .chain(artefacts)
        .chain(multiplex)
        .collect()
}

/// True for an outline an earlier QC run added.
pub fn is_qc_feature(f: &Value) -> bool {
    f["properties"]["qc"].as_bool() == Some(true)
}

/// What [`record`] changed on the slide's annotations.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Recorded {
    /// Annotations from an earlier QC run, taken away.
    pub removed: usize,
    /// Annotations added, one per outline.
    pub added: usize,
}

/// Keep `r` with `slide`: the pairs, and the outlines in place of an earlier
/// run's.
pub async fn record(
    store: &dyn ProjectStore,
    project: &ProjectId,
    slide: &SlideId,
    r: &QcReport,
) -> patina_core::Result<Recorded> {
    let ids = std::slice::from_ref(slide);
    store
        .set_metadata(project, ids, QC_SOURCE, &pairs(r))
        .await?;
    let saved = store.load_annotations(project, slide).await?;
    let mut all = saved.features["features"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let before = all.len();
    all.retain(|f| !is_qc_feature(f));
    let removed = before - all.len();
    let ours = features(r);
    let added = ours.len();
    all.extend(ours);
    store
        .save_annotations(
            project,
            slide,
            json!({ "type": "FeatureCollection", "features": all }),
            saved.revision,
        )
        .await?;
    Ok(Recorded { removed, added })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_stroke_counts_once() {
        let mark = |class, bbox, ring| ink::InkMark {
            class,
            bbox,
            size_mm: [1.0, 1.0],
            ink_mm2: 1.0,
            parts: 1,
            ring,
        };
        use ink::InkClass::{PenMark, Speck, Writing};
        // A stroke boxed as writing where it winds, and as a pen mark.
        let stroke = [
            mark(Writing, [40.0, 10.0, 90.0, 60.0], false),
            mark(PenMark, [0.0, 0.0, 200.0, 100.0], false),
        ];
        assert_eq!(strokes(&stroke), 1);
        // Another stroke elsewhere is another mark, and a speck is none.
        let mut two = stroke.to_vec();
        two.push(mark(PenMark, [300.0, 0.0, 320.0, 100.0], false));
        two.push(mark(Speck, [500.0, 0.0, 502.0, 2.0], false));
        assert_eq!(strokes(&two), 2);
        // Two marks that a third one joins are one.
        two.push(mark(PenMark, [190.0, 50.0, 310.0, 60.0], false));
        assert_eq!(strokes(&two), 1);
        // A dot inside a ring is a mark of its own.
        let ring = [
            mark(PenMark, [0.0, 0.0, 200.0, 200.0], true),
            mark(PenMark, [90.0, 90.0, 110.0, 110.0], false),
        ];
        assert_eq!(strokes(&ring), 2);
    }

    /// White glass with a pink disc of `r` pixels; `sharp` adds nuclei.
    fn slide(w: u32, h: u32, r: f64, sharp: bool) -> Rgb {
        let mut pixels = Vec::with_capacity((w * h * 3) as usize);
        let (cx, cy) = (f64::from(w) / 2.0, f64::from(h) / 2.0);
        for y in 0..h {
            for x in 0..w {
                let d = ((f64::from(x) - cx).powi(2) + (f64::from(y) - cy).powi(2)).sqrt();
                let p = if d > r {
                    [244, 244, 246]
                } else if sharp && (x * 7 + y * 13) % 5 == 0 {
                    [70, 40, 120]
                } else {
                    [222, 150, 190]
                };
                pixels.extend_from_slice(&p);
            }
        }
        Rgb {
            width: w,
            height: h,
            pixels,
        }
    }

    #[test]
    fn finds_and_measures_the_tissue() {
        // 8 µm pixels: a disc of radius 250 px has a 2 mm radius, π (2 mm)² ≈ 12.6 mm².
        let r = measure(&slide(800, 600, 250.0, true), 8.0, &Options::default());
        let want = std::f64::consts::PI * 2.0f64.powi(2);
        assert!((r.tissue_mm2 - want).abs() < 0.3, "{r:?}");
        assert!(r.blur < 0.1, "sharp tissue is not blurred: {}", r.blur);
        assert!(r.brightness < 200.0);
        assert_eq!(r.pen_marks, 0);
        assert_eq!(r.tissue.len(), 1);
        // A smooth disc has no texture: all blurred.
        let s = measure(&slide(800, 600, 250.0, false), 8.0, &Options::default());
        assert!(s.blur > 0.9, "{}", s.blur);
        // Bare glass.
        let g = measure(&slide(400, 300, 0.0, false), 8.0, &Options::default());
        assert_eq!(g.tissue_mm2, 0.0);
        assert!(g.tissue.is_empty());
        // Coarser pixels average down to the same area.
        let c = measure(&slide(200, 150, 62.5, true), 32.0, &Options::default());
        assert!((c.tissue_mm2 - want).abs() < 0.6, "{c:?}");
        let p = pairs(&r);
        assert_eq!(p[0].0, "QC tissue mm2");
        assert_eq!(
            features(&r)[0]["properties"]["classification"]["name"],
            TISSUE_CLASS
        );
    }

    #[test]
    fn pale_tissue_counts_but_its_colour_is_not_averaged() {
        // Lipid-rich tissue too pale for the colour limits, inside stained tissue.
        let mut img = slide(800, 600, 250.0, true);
        let pale = [234, 224, 232];
        assert!(!is_stained(pale));
        for y in 270..330usize {
            for x in 370..430 {
                let i = (y * 800 + x) * 3;
                img.pixels[i..i + 3].copy_from_slice(&pale);
            }
        }
        let whole = measure(&slide(800, 600, 250.0, true), 8.0, &Options::default());
        let r = measure(&img, 8.0, &Options::default());
        assert_eq!(r.tissue[0].len(), 1, "no hole over the pale tissue");
        assert!((r.tissue_mm2 - whole.tissue_mm2).abs() < 0.05, "{r:?}");
        assert!((r.brightness - whole.brightness).abs() < 1.0);
    }

    #[test]
    fn small_pieces_are_ignored_but_shown_and_holes_stay_open() {
        // 8 µm pixels: a ring of tissue round a 1 mm hole, and a loose piece
        // of 40 x 40 pixels (0.1 mm²).
        let mut img = slide(800, 600, 250.0, true);
        let mut paint = |x0: u32, y0: u32, n: u32, p: [u8; 3]| {
            for y in y0..y0 + n {
                for x in x0..x0 + n {
                    let i = ((y * 800 + x) * 3) as usize;
                    img.pixels[i..i + 3].copy_from_slice(&p);
                }
            }
        };
        paint(340, 240, 120, [244, 244, 246]);
        paint(20, 20, 40, [222, 150, 190]);
        let r = measure(&img, 8.0, &Options::default());
        assert_eq!((r.tissue.len(), r.ignored.len()), (2, 0), "{r:?}");
        assert!(r.tissue.iter().any(|p| p.len() == 2), "the hole is kept");
        let o = Options::from_value(&json!(MIN_PART_RESECTION_MM2)).unwrap();
        let big = measure(&img, 8.0, &o);
        assert_eq!((big.tissue.len(), big.ignored.len()), (1, 1));
        assert!((big.ignored_mm2 - 0.1024).abs() < 1e-6, "{big:?}");
        assert!((r.tissue_mm2 - big.tissue_mm2 - 0.1024).abs() < 1e-6);
        let f = features(&big);
        assert_eq!(f[1]["properties"]["classification"]["name"], IGNORED_CLASS);
        assert_eq!(f[0]["geometry"]["coordinates"].as_array().unwrap().len(), 2);
        assert!(Options::from_value(&json!("a lot")).is_err());
        assert!(Options::from_value(&json!(-1)).is_err());
    }

    #[test]
    fn a_strip_along_the_edge_is_part_of_the_tissue() {
        // Issue 345: a thin strip of stain just outside the tissue was
        // outlined as a piece too small to measure. 8 µm pixels.
        let mut img = slide(800, 600, 250.0, true);
        for y in 300..340usize {
            for x in 656..658 {
                let i = (y * 800 + x) * 3;
                img.pixels[i..i + 3].copy_from_slice(&[222, 150, 190]);
            }
        }
        let r = measure(&img, 8.0, &Options::default());
        assert_eq!((r.tissue.len(), r.ignored.len()), (1, 0), "{r:?}");
    }

    #[test]
    fn only_strips_near_the_tissue_join_it() {
        // 10 µm pixels, 100 wide: tissue 0.4 mm wide on the left, and strips
        // of 3 x 10 pixels (0.003 mm²) beside it.
        let strip = |x0: usize, y0: usize, n: usize| -> Vec<usize> {
            (y0..y0 + n)
                .flat_map(|y| (x0..x0 + 3).map(move |x| y * 100 + x))
                .collect()
        };
        let (near, far) = (strip(44, 10, 10), strip(60, 10, 10));
        let (behind_black, speck) = (strip(44, 40, 10), strip(44, 70, 2));
        let mut mask: Vec<bool> = (0..100 * 100).map(|i| i % 100 < 40).collect();
        for &i in near.iter().chain(&far).chain(&behind_black).chain(&speck) {
            mask[i] = true;
        }
        let black: Vec<bool> = (0..100 * 100)
            .map(|i| i % 100 == 42 && (30..60).contains(&(i / 100)))
            .collect();
        join_edge_strips(&mut mask, &black, 100, 10.0);
        let parts = parts(&mask, 100);
        let whole = |strip: &[usize]| parts.iter().find(|p| p.contains(&strip[0])).unwrap();
        assert!(whole(&near).len() > 4000, "joined");
        assert_eq!(whole(&far).len(), far.len(), "too far away");
        assert!(whole(&behind_black).len() < 100, "black lies between");
        assert_eq!(whole(&speck).len(), speck.len(), "a speck");
        let filled = mask.iter().filter(|&&m| m).count();
        assert!(
            filled <= 4000 + 30 * 3 + 6 + 2 * 40,
            "only the gaps: {filled}"
        );
    }

    #[test]
    fn pen_does_not_break_up_the_tissue_outline() {
        // Issue 307: the darkest parts of a stroke were left out as if they
        // were the slide's black edge. 8 µm pixels, strokes 0.8 mm wide with
        // darker and lighter streaks, as fibres show through marker.
        let clean = slide(800, 600, 250.0, true);
        let whole = measure(&clean, 8.0, &Options::default());
        for ink in [[8, 14, 90], [16, 16, 20]] {
            // Inside the tissue, across its edge, and on glass only.
            for (x0, x1, pieces) in [(250, 550, 1), (20, 300, 1), (10, 110, 1)] {
                let mut img = clean.clone();
                for y in 250..350usize {
                    for x in x0..x1 {
                        let i = (y * 800 + x) * 3;
                        let light = if (x + y / 3) % 23 < 9 { 2 } else { 1 };
                        img.pixels[i..i + 3].copy_from_slice(&ink.map(|v: u8| v * light));
                    }
                }
                let r = measure(&img, 8.0, &Options::default());
                assert_eq!(r.tissue.len(), pieces, "{ink:?} {x0}: {r:?}");
                assert_eq!(r.tissue[0].len(), 1, "no hole under the pen: {ink:?} {x0}");
                assert!(r.ignored.is_empty(), "{ink:?} {x0}");
                let off = (r.tissue_mm2 - whole.tissue_mm2).abs();
                assert!(off < 0.35, "{ink:?} {x0}: {off} mm² off");
            }
        }
    }

    #[test]
    fn a_thick_ring_drawn_tight_round_the_tissue_is_not_tissue() {
        let clean = slide(800, 600, 200.0, true);
        let whole = measure(&clean, 8.0, &Options::default());
        let mut img = clean.clone();
        for y in 0..600usize {
            for x in 0..800usize {
                let r = (x as f64 - 400.0).hypot(y as f64 - 300.0);
                if (200.0..270.0).contains(&r) {
                    img.pixels[(y * 800 + x) * 3..(y * 800 + x) * 3 + 3]
                        .copy_from_slice(&[10, 20, 110]);
                }
            }
        }
        let r = measure(&img, 8.0, &Options::default());
        assert_eq!(r.tissue.len(), 1, "{r:?}");
        let off = (r.tissue_mm2 - whole.tissue_mm2).abs();
        assert!(off < 0.35, "{off} mm² off");
    }

    #[test]
    fn the_slides_black_edge_and_missing_tiles_are_not_tissue() {
        let mut img = slide(800, 600, 250.0, true);
        for y in 0..600usize {
            for x in 0..800usize {
                // A dark band through the tissue's lower part to the border,
                // and a missing tile inside the tissue.
                let p = if y >= 500 {
                    [18, 18, 18]
                } else if (350..450).contains(&x) && (200..300).contains(&y) {
                    [0, 0, 0]
                } else {
                    continue;
                };
                img.pixels[(y * 800 + x) * 3..(y * 800 + x) * 3 + 3].copy_from_slice(&p);
            }
        }
        let r = measure(&img, 8.0, &Options::default());
        assert_eq!(r.tissue.len(), 1, "{r:?}");
        assert_eq!(r.tissue[0].len(), 2, "the missing tile is a hole");
        assert!(r.tissue[0][0].iter().all(|p| p[1] <= 500.0));
    }
}
