//! How a slide's cells are arranged: how near cells of one class lie to
//! those of another, which classes are found side by side more often than
//! chance would put them there, and how many cells there are in bands on
//! either side of an outline's border.
//!
//! Distances are between the centroids of cells, in µm. "Chance" is the same
//! cells with their classes dealt out anew: where the tissue lies stays as
//! it is, and only who is whose neighbour changes. The mean and the spread
//! over every way of dealing them out have a closed form (join counts, as in
//! Cliff and Ord, *Spatial Processes*, 1981), so nothing is drawn at random.
//!
//! Everything here is plain Rust with no threads, so it also builds for the
//! browser. The manual page is `docs/spatial.md`.

use std::collections::BTreeMap;

use geo::{Area, BooleanOps, MultiPolygon};
use rstar::primitives::{GeomWithData, Line};
use rstar::{PointDistance, RTree};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::annotation::Annotation;
use crate::detection::Detections;
use crate::phi_triage::csv_cell;
use crate::slide_cells::{areas, found_by, searched};

/// The class that slide QC outlines the tissue with.
const TISSUE: &str = "Tissue";
/// What cells without a class are called in results.
pub const UNCLASSIFIED: &str = "Unclassified";

/// What to measure.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields, default)]
pub struct Settings {
    /// Measure from cells of this class, such as `Immune cells`…
    pub from: String,
    /// …to the nearest cell of this one, such as `Tumor`. May be the same
    /// class: a cell is not its own neighbour.
    pub to: String,
    /// Cells this near, in µm, are neighbours.
    pub radius_um: f64,
    /// Only the cells inside the outlines of this annotation class.
    pub within: String,
    /// Count cells in bands along the border of the outlines of this
    /// annotation class. Empty: no bands.
    pub border: String,
    /// How wide each band is, in µm.
    pub band_um: f64,
    /// How many bands there are on each side.
    pub bands: usize,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            from: String::new(),
            to: String::new(),
            radius_um: 30.0,
            within: String::new(),
            border: String::new(),
            band_um: 50.0,
            bands: 4,
        }
    }
}

impl Settings {
    /// Why these can't be used, if they can't.
    pub fn check(&self) -> Result<(), String> {
        if self.from.is_empty() != self.to.is_empty() {
            return Err("name two classes of cells: measure from one to the other".into());
        }
        if !(1.0..=500.0).contains(&self.radius_um) {
            return Err("radius_um: use 1 to 500 µm".into());
        }
        if !(1.0..=2000.0).contains(&self.band_um) {
            return Err("band_um: use 1 to 2000 µm".into());
        }
        if !(1..=20).contains(&self.bands) {
            return Err("bands: use 1 to 20 on each side".into());
        }
        Ok(())
    }
}

/// From the cells of one class to those of another.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Pair {
    pub from_cells: usize,
    pub to_cells: usize,
    /// Distance to the nearest, in µm: the 25th, 50th and 75th percentile
    /// and the mean.
    pub quartiles: [f64; 3],
    pub mean: f64,
    /// The percent of `from` cells with one within the radius.
    pub percent_within: f64,
    /// How many there are within the radius, on average.
    pub mean_count: f64,
}

/// How often two classes are neighbours.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Contact {
    pub a: String,
    pub b: String,
    /// Pairs of cells within the radius of each other.
    pub pairs: u64,
    /// How many there would be by chance.
    pub expected: f64,
    /// `pairs / expected`: 2 is twice as often as chance. None where chance
    /// gives none.
    pub ratio: Option<f64>,
    /// How many standard deviations `pairs` lies from `expected`.
    pub z: Option<f64>,
}

/// The cells between two distances from a border.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Band {
    /// Distances from the border in µm; negative is inside the outline.
    pub from_um: f64,
    pub to_um: f64,
    pub cells: usize,
    pub classes: BTreeMap<String, usize>,
    /// The tissue in the band that was searched for cells. None where that
    /// is not known.
    pub area_mm2: Option<f64>,
}

impl Band {
    pub fn count(&self, class: &str) -> usize {
        self.classes.get(class).copied().unwrap_or(0)
    }

    pub fn density(&self, class: &str) -> Option<f64> {
        let area = self.area_mm2.filter(|a| *a > 0.0)?;
        Some(self.count(class) as f64 / area)
    }

    /// `0 to 50 µm outside`.
    pub fn name(&self) -> String {
        if self.to_um <= 0.0 {
            format!("{} to {} µm inside", self.to_um.abs(), self.from_um.abs())
        } else {
            format!("{} to {} µm outside", self.from_um, self.to_um)
        }
    }
}

/// What was measured, and how.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Spatial {
    pub settings: Settings,
    /// Cells looked at.
    pub cells: usize,
    /// The cells of each class.
    pub classes: BTreeMap<String, usize>,
    pub pair: Option<Pair>,
    /// Every two classes, each once.
    pub contacts: Vec<Contact>,
    /// From the deepest inside to the farthest outside.
    pub bands: Vec<Band>,
    /// The cells of each class inside the outlines that the bands follow, at
    /// any depth. Few of the class that the outlines are meant to hold says
    /// that they miss some of it.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub inside: BTreeMap<String, usize>,
    /// What a reader should know about these numbers.
    pub notes: Vec<String>,
    /// The measurements of each cell that belong to this result.
    pub columns: Vec<String>,
    pub microns_per_pixel: f64,
    /// What found the cells, and whether a person checked them.
    pub found_by: String,
    pub checked: String,
    /// The gates and rules that gave the cells their classes, in words.
    /// Empty where a model or a person did.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub classes_from: Vec<String>,
    /// The version of Patina.
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created: Option<String>,
    /// Tells whether the cells and outlines are still what was measured.
    pub of: String,
}

/// A result with the distances of each cell.
pub struct Measured {
    pub result: Spatial,
    /// The names in `result.columns`, with a value for each cell of the
    /// slide: NaN for one that was not looked at.
    pub values: Vec<Vec<f32>>,
}

/// An area that can say quickly whether a point is in it, and how far a
/// point lies from its edge.
struct Place {
    edges: Vec<[f64; 4]>,
    near: RTree<Line<[f64; 2]>>,
    /// The edges that cross each strip of the area.
    strips: Vec<Vec<u32>>,
    y0: f64,
    height: f64,
}

impl Place {
    fn new(area: &MultiPolygon<f64>) -> Self {
        let rings = area
            .iter()
            .flat_map(|p| std::iter::once(p.exterior()).chain(p.interiors()));
        let edges: Vec<[f64; 4]> = rings
            .flat_map(geo::LineString::lines)
            .map(|l| [l.start.x, l.start.y, l.end.x, l.end.y])
            .collect();
        let ys = || edges.iter().flat_map(|e| [e[1], e[3]]);
        let (y0, y1) = (
            ys().fold(f64::INFINITY, f64::min),
            ys().fold(f64::NEG_INFINITY, f64::max),
        );
        let n = edges.len().clamp(1, 4096);
        let height = ((y1 - y0) / n as f64).max(1e-9);
        let mut strips = vec![Vec::new(); n];
        for (i, e) in edges.iter().enumerate() {
            let at = |y: f64| (((y - y0) / height) as usize).min(n - 1);
            for s in &mut strips[at(e[1].min(e[3]))..=at(e[1].max(e[3]))] {
                s.push(i as u32);
            }
        }
        let near = edges
            .iter()
            .map(|e| Line::new([e[0], e[1]], [e[2], e[3]]))
            .collect();
        Self {
            near: RTree::bulk_load(near),
            edges,
            strips,
            y0,
            height,
        }
    }

    /// How far `p` lies from the edge, on either side of it.
    fn to_edge(&self, p: [f64; 2]) -> f64 {
        let e = self.near.nearest_neighbor(p);
        e.map_or(f64::INFINITY, |e| e.distance_2(&p).sqrt())
    }

    fn contains(&self, [x, y]: [f64; 2]) -> bool {
        let strip = (y - self.y0) / self.height;
        // The last strip holds the lowest edge too.
        if self.edges.is_empty() || strip < 0.0 || strip > self.strips.len() as f64 {
            return false;
        }
        let strip = (strip as usize).min(self.strips.len() - 1);
        let crossed = self.strips[strip].iter().filter(|i| {
            let [x0, y0, x1, y1] = self.edges[**i as usize];
            (y0 > y) != (y1 > y) && x < (x1 - x0) * (y - y0) / (y1 - y0) + x0
        });
        crossed.count() % 2 == 1
    }
}

/// Points in square bins as wide as a radius, so that all those within it
/// lie in a bin or in one of the eight around it.
struct Grid {
    across: usize,
    /// Where each bin starts in `order`, and the end.
    starts: Vec<u32>,
    /// The points, bin after bin.
    order: Vec<u32>,
}

impl Grid {
    fn new(at: &[[f64; 2]], radius: f64) -> Self {
        let of = |k: usize| at.iter().map(move |p| p[k]);
        let lo = [0, 1].map(|k| of(k).fold(f64::INFINITY, f64::min));
        let hi = [0, 1].map(|k| of(k).fold(f64::NEG_INFINITY, f64::max));
        // Wider bins where cells lie far apart, or there would be more bins
        // than cells.
        let area = (hi[0] - lo[0]).max(1.0) * (hi[1] - lo[1]).max(1.0);
        let wide = radius.max((area / at.len() as f64).sqrt());
        let count = [0, 1].map(|k| ((hi[k] - lo[k]) / wide) as usize + 1);
        let bin = |p: &[f64; 2]| {
            let [x, y] = [0, 1].map(|k| ((p[k] - lo[k]) / wide) as usize);
            y * count[0] + x
        };
        let mut starts = vec![0u32; count[0] * count[1] + 1];
        for p in at {
            starts[bin(p) + 1] += 1;
        }
        for i in 1..starts.len() {
            starts[i] += starts[i - 1];
        }
        let mut next = starts.clone();
        let mut order = vec![0u32; at.len()];
        for (i, p) in at.iter().enumerate() {
            let n = &mut next[bin(p)];
            order[*n as usize] = i as u32;
            *n += 1;
        }
        Self {
            across: count[0],
            starts,
            order,
        }
    }

    fn bin(&self, i: usize) -> &[u32] {
        &self.order[self.starts[i] as usize..self.starts[i + 1] as usize]
    }

    /// Call `f` once for each two points at most `radius` apart.
    fn each_pair(&self, at: &[[f64; 2]], radius: f64, mut f: impl FnMut(usize, usize)) {
        let (w, bins) = (self.across, self.starts.len() - 1);
        let near = radius * radius;
        for b in 0..bins {
            let (x, below) = (b % w, b + w < bins);
            // The bins that come after this one, each two bins once.
            let mut others = [None; 4];
            others[0] = (x + 1 < w).then_some(b + 1);
            if below {
                others[1] = (x > 0).then(|| b + w - 1);
                others[2] = Some(b + w);
                others[3] = (x + 1 < w).then(|| b + w + 1);
            }
            let mine = self.bin(b);
            for (n, &i) in mine.iter().enumerate() {
                let p = at[i as usize];
                let rest = others.iter().flatten().flat_map(|&o| self.bin(o));
                for &j in mine[n + 1..].iter().chain(rest) {
                    let q = at[j as usize];
                    let [dx, dy] = [p[0] - q[0], p[1] - q[1]];
                    if dx * dx + dy * dy <= near {
                        f(i as usize, j as usize);
                    }
                }
            }
        }
    }
}

type Cell = GeomWithData<[f64; 2], u32>;

fn quantile(sorted: &[f64], q: f64) -> f64 {
    let at = q * (sorted.len() - 1) as f64;
    let (lo, hi) = (at.floor() as usize, at.ceil() as usize);
    sorted[lo] + (sorted[hi] - sorted[lo]) * (at - lo as f64)
}

/// Pairs of neighbours by class, and what chance would give.
///
/// `degrees` has how many neighbours each cell has.
fn contacts(names: &[String], sizes: &[usize], found: &[u64], degrees: &[u32]) -> Vec<Contact> {
    let n = degrees.len() as f64;
    let edges = degrees.iter().map(|d| f64::from(*d)).sum::<f64>() / 2.0;
    // Ordered pairs of edges that share a cell, and that share none.
    let sharing: f64 = degrees
        .iter()
        .map(|d| f64::from(*d) * (f64::from(*d) - 1.0))
        .sum();
    let apart = edges * (edges - 1.0) - sharing;
    // k · (k − 1) · …, `of` factors.
    let falling = |k: f64, of: i32| (0..of).map(|i| k - f64::from(i)).product::<f64>();
    let share = |ways: f64, of: i32| {
        let all = falling(n, of);
        if all > 0.0 { ways / all } else { 0.0 }
    };
    let mut out = Vec::new();
    for i in 0..names.len() {
        for j in i..names.len() {
            let (a, b) = (sizes[i] as f64, sizes[j] as f64);
            let pairs = found[i * names.len() + j];
            // The chance that one pair of neighbours is of these classes,
            // that two that share a cell are, and that two that don't are.
            let [one, chain, two] = if i == j {
                [
                    share(falling(a, 2), 2),
                    share(falling(a, 3), 3),
                    share(falling(a, 4), 4),
                ]
            } else {
                [
                    share(2.0 * a * b, 2),
                    share(a * b * (a + b - 2.0), 3),
                    share(4.0 * falling(a, 2) * falling(b, 2), 4),
                ]
            };
            let expected = edges * one;
            let variance = expected + sharing * chain + apart * two - expected * expected;
            // Rounding leaves a little where there is no spread at all.
            let spread = variance > 1e-9 * expected.mul_add(expected, 1.0);
            out.push(Contact {
                a: names[i].clone(),
                b: names[j].clone(),
                pairs,
                expected,
                ratio: (expected > 0.0).then_some(pairs as f64 / expected),
                z: spread.then(|| (pairs as f64 - expected) / variance.sqrt()),
            });
        }
    }
    out
}

/// An FNV-1a hash of the places and classes of the cells and of the outlines
/// that were used.
fn fingerprint(d: &Detections, drawn: &[Annotation], s: &Settings) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut add = |x: u64| {
        h ^= x;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    };
    let text = |t: &str| {
        t.bytes().fold(7u64, |a, b| {
            a.wrapping_mul(31).wrapping_add(u64::from(b) + 1)
        })
    };
    for (i, cell) in d.items().iter().enumerate() {
        let c = d.centroid(i);
        add((u64::from(c[0].to_bits()) << 32) | u64::from(c[1].to_bits()));
        add(cell.class.as_deref().map_or(0, text));
    }
    let used = |c: &str| {
        !c.is_empty() && (c == s.within || c == s.border || (c == TISSUE && !s.border.is_empty()))
    };
    for a in drawn.iter().filter(|a| a.shape.is_area()) {
        let class = a.class.as_deref().unwrap_or_default();
        let Some(mp) = a.shape.to_multi_polygon().filter(|_| used(class)) else {
            continue;
        };
        add(text(class));
        for c in geo::CoordsIter::coords_iter(&mp) {
            add(c.x.to_bits());
            add(c.y.to_bits());
        }
    }
    format!("{h:016x}")
}

impl Spatial {
    /// How much of each of `classes` lies inside the outlines that the bands
    /// follow, in words. None without bands, or where only some of the
    /// slide's cells were looked at.
    pub fn inside_text(&self, classes: &[String]) -> Option<String> {
        if self.bands.is_empty() || !self.settings.within.is_empty() {
            return None;
        }
        let share = |c: &String| {
            let all = self.classes.get(c).filter(|n| **n > 0)?;
            let n = self.inside.get(c).copied().unwrap_or(0);
            Some(format!("{:.0}% of the {c}", 100.0 * n as f64 / *all as f64))
        };
        let shares: Vec<String> = classes.iter().filter_map(share).collect();
        (!shares.is_empty()).then(|| {
            format!(
                "Inside the outlines of {}, at any depth: {}.",
                self.settings.border,
                shares.join(", ")
            )
        })
    }

    /// Whether the cells, their classes and the outlines are still those
    /// that were measured.
    pub fn is_current(&self, d: &Detections, drawn: &[Annotation]) -> bool {
        self.of == fingerprint(d, drawn, &self.settings)
    }

    pub fn contact(&self, a: &str, b: &str) -> Option<&Contact> {
        self.contacts
            .iter()
            .find(|c| (c.a == a && c.b == b) || (c.a == b && c.b == a))
    }

    /// How it was measured, a name and a value each.
    pub fn method(&self) -> Vec<(String, String)> {
        let s = &self.settings;
        let mut out = vec![
            ("Program".into(), format!("Patina {}", self.version)),
            ("Cells found by".into(), self.found_by.clone()),
            ("Cells checked by a person".into(), self.checked.clone()),
            ("Cells measured".into(), self.cells.to_string()),
            (
                "Pixel size (µm)".into(),
                format!("{}", self.microns_per_pixel),
            ),
            (
                "Neighbours".into(),
                format!("cells with centroids at most {} µm apart", s.radius_um),
            ),
            (
                "Chance".into(),
                "the same cells with their classes dealt out anew (closed form)".into(),
            ),
        ];
        let mut say = |k: &str, v: String| out.push((k.into(), v));
        if !s.within.is_empty() {
            say("Only cells in outlines of", s.within.clone());
        }
        if !s.border.is_empty() {
            say("Bands along the border of", s.border.clone());
        }
        for rule in &self.classes_from {
            say("Classes from", rule.clone());
        }
        if let Some(a) = &self.author {
            say("Measured by", a.clone());
        }
        if let Some(t) = &self.created {
            say("Measured on", t.clone());
        }
        for n in &self.notes {
            say("Note", n.clone());
        }
        out
    }

    /// The method and every number as one table (CSV).
    ///
    /// `current` is what [`Spatial::is_current`] says: numbers that no longer
    /// describe the cells say so in the file too.
    pub fn csv(&self, current: bool) -> String {
        let mut out = String::from("Kind,Name,Class,Other class,Value,Unit\n");
        let mut row = |cells: [&str; 6]| {
            let cells: Vec<String> = cells
                .iter()
                // A number is none of the formulas that csv_cell looks for.
                .map(|c| match c.parse::<f64>() {
                    Ok(_) => (*c).to_owned(),
                    Err(_) => csv_cell(c),
                })
                .collect();
            out.push_str(&cells.join(","));
            out.push('\n');
        };
        for (k, v) in self.method() {
            row(["Method", &k, "", "", &v, ""]);
        }
        if !current {
            let why = "the cells, their classes or the outlines have changed since";
            row(["Method", "Out of date", "", "", why, ""]);
        }
        let s = &self.settings;
        if let Some(p) = &self.pair {
            let mut say = |name: &str, v: f64, unit: &str| {
                row(["Distance", name, &s.from, &s.to, &v.to_string(), unit]);
            };
            say("Cells measured from", p.from_cells as f64, "");
            say("Cells measured to", p.to_cells as f64, "");
            say("Median distance to the nearest", p.quartiles[1], "µm");
            say("25th percentile of the distance", p.quartiles[0], "µm");
            say("75th percentile of the distance", p.quartiles[2], "µm");
            say("Mean distance to the nearest", p.mean, "µm");
            say("With one within the radius", p.percent_within, "%");
            say("Mean number within the radius", p.mean_count, "");
        }
        for c in &self.contacts {
            let mut say = |name: &str, v: Option<f64>| {
                let v = v.map(|v| v.to_string()).unwrap_or_default();
                row(["Neighbours", name, &c.a, &c.b, &v, ""]);
            };
            say("Pairs", Some(c.pairs as f64));
            say("Pairs by chance", Some(c.expected));
            say("Times chance", c.ratio);
            say(
                "Standard deviations from chance (no test of significance)",
                c.z,
            );
        }
        for (class, n) in &self.inside {
            let n = n.to_string();
            row(["Band", "All of the inside", class, "", &n, "cells"]);
        }
        for b in &self.bands {
            let name = b.name();
            let mut say = |class: &str, v: Option<f64>, unit: &str| {
                let v = v.map(|v| v.to_string()).unwrap_or_default();
                row(["Band", &name, class, "", &v, unit]);
            };
            say("", b.area_mm2, "mm² of tissue");
            for class in self.classes.keys() {
                say(class, Some(b.count(class) as f64), "cells");
                say(class, b.density(class), "per mm²");
            }
        }
        out
    }
}

/// The column of each cell's distance to the nearest cell of a class.
fn nearest_column(to: &str) -> String {
    format!("Distance to nearest {to} µm")
}

/// The column of each cell's distance to a border.
fn border_column(class: &str) -> String {
    format!("Distance to {class} border µm")
}

/// Measure a slide's cells. The outlines are the slide's annotations.
pub fn measure(
    d: &Detections,
    drawn: &[Annotation],
    microns_per_pixel: Option<f64>,
    s: &Settings,
) -> Result<Measured, String> {
    s.check()?;
    if d.is_empty() {
        return Err("no cells have been detected on it".into());
    }
    let mpp = microns_per_pixel
        .filter(|m| *m > 0.0)
        .ok_or("its pixel size is not known, so distances can't be measured")?;
    let mut notes: Vec<String> = Vec::new();
    let of_class = |c: &str| -> Result<MultiPolygon<f64>, String> {
        let area = areas(drawn.iter().filter(|a| a.class.as_deref() == Some(c)));
        if area.unsigned_area() <= 0.0 {
            return Err(format!("nothing on it is outlined as {c}"));
        }
        Ok(area)
    };
    let within = (!s.within.is_empty())
        .then(|| of_class(&s.within))
        .transpose()?;
    let border = (!s.border.is_empty())
        .then(|| of_class(&s.border))
        .transpose()?;

    // ---- the cells ----
    let place = within.as_ref().map(Place::new);
    let px = |i: usize| d.centroid(i).map(f64::from);
    let rows: Vec<usize> = (0..d.len())
        .filter(|&i| place.as_ref().is_none_or(|p| p.contains(px(i))))
        .collect();
    if rows.is_empty() {
        return Err(format!("no cells lie in its outlines of {}", s.within));
    }
    let at: Vec<[f64; 2]> = rows.iter().map(|&i| px(i).map(|v| v * mpp)).collect();
    let mut classes: BTreeMap<String, usize> = BTreeMap::new();
    let name = |i: usize| {
        let class = d.items()[i].class.as_deref().unwrap_or_default();
        if class.is_empty() {
            UNCLASSIFIED
        } else {
            class
        }
    };
    for &i in &rows {
        match classes.get_mut(name(i)) {
            Some(n) => *n += 1,
            None => _ = classes.insert(name(i).to_owned(), 1),
        }
    }
    let names: Vec<String> = classes.keys().cloned().collect();
    let sizes: Vec<usize> = classes.values().copied().collect();
    let index: BTreeMap<&str, usize> = names
        .iter()
        .enumerate()
        .map(|(k, n)| (n.as_str(), k))
        .collect();
    let class: Vec<usize> = rows.iter().map(|&i| index[name(i)]).collect();

    // ---- who is whose neighbour ----
    let k = names.len();
    let mut found = vec![0u64; k * k];
    let mut degrees = vec![0u32; rows.len()];
    let grid = Grid::new(&at, s.radius_um);
    grid.each_pair(&at, s.radius_um, |i, j| {
        degrees[i] += 1;
        degrees[j] += 1;
        let (a, b) = (class[i].min(class[j]), class[i].max(class[j]));
        found[a * k + b] += 1;
    });
    let contacts = contacts(&names, &sizes, &found, &degrees);

    // ---- from one class to the other ----
    let mut columns = Vec::new();
    let mut values = Vec::new();
    let mut pair = None;
    if !s.from.is_empty() {
        let (from, to) = (index.get(s.from.as_str()), index.get(s.to.as_str()));
        for (name, at) in [(&s.from, from), (&s.to, to)] {
            if at.is_none() {
                notes.push(format!("There are no cells of the class {name} here."));
            }
        }
        if let (Some(&from), Some(&to)) = (from, to) {
            let cells = (0..rows.len()).filter(|&k| class[k] == to);
            let tree = RTree::bulk_load(cells.map(|k| Cell::new(at[k], k as u32)).collect());
            let mut each = vec![f32::NAN; d.len()];
            let mut dist = Vec::with_capacity(sizes[from]);
            // Neighbours one after the other, which the tree answers faster.
            for &i in &grid.order {
                let (i, p) = (i as usize, &at[i as usize]);
                let nearest = if class[i] == to {
                    let mut by_distance = tree.nearest_neighbor_iter(*p);
                    by_distance.find(|o| o.data as usize != i)
                } else {
                    tree.nearest_neighbor(*p)
                };
                let Some(o) = nearest else { continue };
                let far = o.distance_2(p).sqrt();
                each[rows[i]] = far as f32;
                if class[i] == from {
                    dist.push(far);
                }
            }
            if dist.is_empty() {
                notes.push(format!("There is only one cell of the class {}.", s.to));
            } else {
                dist.sort_by(f64::total_cmp);
                let n = dist.len() as f64;
                let close = dist.partition_point(|x| *x <= s.radius_um);
                let (a, b) = (from.min(to), from.max(to));
                let ends = if from == to { 2.0 } else { 1.0 };
                pair = Some(Pair {
                    from_cells: sizes[from],
                    to_cells: sizes[to],
                    quartiles: [0.25, 0.5, 0.75].map(|q| quantile(&dist, q)),
                    mean: dist.iter().sum::<f64>() / n,
                    percent_within: 100.0 * close as f64 / n,
                    mean_count: ends * found[a * k + b] as f64 / sizes[from] as f64,
                });
                columns.push(nearest_column(&s.to));
                values.push(each);
            }
        }
    }

    // ---- bands along a border ----
    let mut bands = Vec::new();
    let mut within_border: BTreeMap<String, usize> = BTreeMap::new();
    if let Some(border) = &border {
        let (looked, _) = searched(&d.runs, drawn);
        let rejected = d.runs.iter().any(|r| r["rejected"] == true);
        let tissue = areas(
            drawn
                .iter()
                .filter(|a| a.class.as_deref() == Some(TISSUE) && s.border != TISSUE),
        );
        let tissue = (tissue.unsigned_area() > 0.0).then(|| Place::new(&tissue));
        let inside = Place::new(border);
        let mut area = None;
        if rejected {
            notes.push(
                "No density: the makers of these cells marked them as not acceptable.".into(),
            );
        } else if looked.unsigned_area() <= 0.0 {
            notes.push("No density: it is not known where cells were searched for.".into());
        } else {
            let looked = match &within {
                Some(w) => looked.intersection(w),
                None => looked,
            };
            if tissue.is_none() {
                notes.push("No density outside the border: the tissue is not outlined, so a band could hold bare glass. Outline it with the class Tissue, by hand or with slide QC.".into());
            }
            let px = band_areas(
                &inside,
                &Place::new(&looked),
                tissue.as_ref(),
                s.band_um / mpp,
                s.bands,
            );
            area = Some(px);
        }
        let n = s.bands;
        bands = (0..2 * n)
            .map(|b| Band {
                from_um: (b as f64 - n as f64) * s.band_um,
                to_um: (b as f64 + 1.0 - n as f64) * s.band_um,
                cells: 0,
                classes: BTreeMap::new(),
                area_mm2: area
                    .as_ref()
                    .filter(|_| b < n || tissue.is_some())
                    .map(|a| a[b] * mpp * mpp / 1e6),
            })
            .collect();
        let mut each = vec![f32::NAN; d.len()];
        for &k in &grid.order {
            let (k, i) = (k as usize, rows[k as usize]);
            let p = px(i);
            let far = inside.to_edge(p) * mpp;
            let is_in = inside.contains(p);
            each[i] = if is_in { -far as f32 } else { far as f32 };
            if is_in {
                *within_border.entry(names[class[k]].clone()).or_default() += 1;
            }
            // Outside, cells count only where the area does too.
            if !is_in && tissue.as_ref().is_some_and(|t| !t.contains(p)) {
                continue;
            }
            if let Some(b) = band_at(far / s.band_um, is_in, n) {
                bands[b].cells += 1;
                *bands[b].classes.entry(names[class[k]].clone()).or_default() += 1;
            }
        }
        if within.is_some() {
            // Nobody looked there: that is not the same as none.
            bands.retain(|b| b.cells > 0 || b.area_mm2.is_some_and(|a| a > 0.0));
        }
        columns.push(border_column(&s.border));
        values.push(each);
    }

    let mut models: Vec<&str> = d.runs.iter().filter_map(|r| r["model"].as_str()).collect();
    models.sort_unstable();
    models.dedup();
    if models.len() > 1 {
        notes.push("The cells come from more than one model, so the same cell may be there twice, a few µm from itself.".into());
    }
    let (found_by, checked) = found_by(&d.runs);
    Ok(Measured {
        result: Spatial {
            settings: s.clone(),
            cells: rows.len(),
            classes,
            pair,
            contacts,
            bands,
            inside: within_border,
            notes,
            columns,
            microns_per_pixel: mpp,
            found_by,
            checked: checked.into(),
            classes_from: classes_from(d),
            version: env!("CARGO_PKG_VERSION").into(),
            author: None,
            created: None,
            of: fingerprint(d, drawn, s),
        },
        values,
    })
}

/// What decided the classes, as far as Patina did.
fn classes_from(d: &Detections) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    if let Some(g) = &d.gating {
        let gates = g.markers.iter();
        out.extend(gates.map(|m| {
            let (marker, by, at) = (&m.marker, &m.measurement, m.threshold);
            format!("{marker} positive: {by} at or above {at}")
        }));
        out.extend(g.phenotypes.iter().map(|p| {
            let with = p.positive.iter().map(|m| format!("{m} positive"));
            let all = with.chain(p.negative.iter().map(|m| format!("{m} negative")));
            let all = all.chain(p.parent.iter().map(|parent| format!("a kind of {parent}")));
            format!("{}: {}", p.name, all.collect::<Vec<_>>().join(", "))
        }));
    }
    out.extend(d.classified().iter().map(|r| r.text_for_all()));
    out
}

/// Which of the `n` bands on each side a point is in, `far` band widths from
/// the border. The first is the deepest inside.
fn band_at(far: f64, inside: bool, n: usize) -> Option<usize> {
    let step = far as usize;
    (step < n).then(|| if inside { n - 1 - step } else { n + step })
}

/// The area of each band that lies in `looked` and, outside the border, in
/// `tissue`; in pixels.
///
/// The bands are cut into squares, and those that an edge runs through into
/// smaller ones, down to a sixteenth of a band. That asks the same of every
/// square's centre as of every cell, and holds for outlines of any shape.
fn band_areas(
    border: &Place,
    looked: &Place,
    tissue: Option<&Place>,
    width: f64,
    n: usize,
) -> Vec<f64> {
    let mut out = vec![0.0; 2 * n];
    let reach = width * n as f64;
    let all = border.near.root().envelope();
    let (lo, hi) = (all.lower(), all.upper());
    let half = (hi[0] - lo[0]).max(hi[1] - lo[1]) / 2.0 + reach;
    let mut squares = vec![([0, 1].map(|k| f64::midpoint(lo[k], hi[k])), half)];
    let mut chance = crate::explore::Rng::new(1);
    while let Some((mut at, half)) = squares.pop() {
        let corner = half * std::f64::consts::SQRT_2;
        let mut far = border.to_edge(at);
        if far - corner >= reach {
            continue;
        }
        let one_band =
            far > corner && ((far - corner) / width) as usize == ((far + corner) / width) as usize;
        let whole = |p: &Place| p.to_edge(at) > corner;
        let uniform = one_band && whole(looked) && tissue.is_none_or(whole);
        if half * 32.0 > width && !uniform {
            let h = half / 2.0;
            for [x, y] in [[-h, -h], [h, -h], [-h, h], [h, h]] {
                squares.push(([at[0] + x, at[1] + y], h));
            }
            continue;
        }
        if !uniform {
            // An edge crosses it. All of it counts where one point lies: not
            // always the middle, or a straight edge along the squares would
            // be off by the same bit everywhere.
            for x in &mut at {
                *x += half * (2.0 * chance.unit() - 1.0);
            }
            far = border.to_edge(at);
        }
        let inside = border.contains(at);
        let Some(b) = band_at(far / width, inside, n) else {
            continue;
        };
        if looked.contains(at) && (inside || tissue.is_none_or(|t| t.contains(at))) {
            out[b] += 4.0 * half * half;
        }
    }
    out
}

/// Keep `m` with the cells, in the place of what was measured before.
pub fn keep(d: &mut Detections, m: Measured) {
    remove(d);
    let rows: Vec<(usize, Vec<f32>)> = (0..d.len())
        .map(|i| (i, m.values.iter().map(|v| v[i]).collect()))
        .collect();
    d.set_values(&m.result.columns, &rows);
    d.explore.spatial = Some(m.result);
    d.touch();
}

/// Take the result and its measurements away. False where there is none.
pub fn remove(d: &mut Detections) -> bool {
    let Some(old) = d.explore.spatial.take() else {
        return false;
    };
    d.drop_columns(&old.columns);
    d.touch();
    true
}

pub fn schema() -> Value {
    json!({
        "from": {"type": "string", "description": "A class of cells, exactly as on the slide, such as Immune cells. Give it with to"},
        "to": {"type": "string", "description": "Measure to the nearest cell of this class, such as Tumor. May be the same class"},
        "radius_um": {"type": "number", "description": "Cells whose centroids are at most this far apart are neighbours, in µm (default 30)"},
        "within": {"type": "string", "description": "Only the cells inside outlines of this annotation class. Cells outside are not looked at, not even as neighbours"},
        "border": {"type": "string", "description": "Also count cells in bands on both sides of the border of the outlines of this annotation class, such as Tumor"},
        "band_um": {"type": "number", "description": "Width of a band in µm (default 50)"},
        "bands": {"type": "integer", "description": "Bands on each side (default 4)"}
    })
}

/// A result as people and agents read it.
pub fn describe(r: &Spatial, current: bool) -> Value {
    let mut v = json!(r);
    v["current"] = json!(current);
    let s = &r.settings;
    let mut asked = vec![s.from.clone(), s.to.clone()];
    asked.dedup();
    v["inside_text"] = json!(r.inside_text(&asked));
    v["bands"] = r
        .bands
        .iter()
        .map(|b| {
            let mut v = json!(b);
            v["name"] = json!(b.name());
            v["density_per_mm2"] = r
                .classes
                .keys()
                .filter_map(|c| Some((c.clone(), json!(b.density(c)?))))
                .collect::<serde_json::Map<_, _>>()
                .into();
            v
        })
        .collect();
    if let Some(o) = v.as_object_mut() {
        o.remove("of");
    }
    v
}
