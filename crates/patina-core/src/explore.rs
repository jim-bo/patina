//! Explore: the cell table as data to look at, rather than objects to draw.
//!
//! The pieces of Phase 8 that do not need a screen:
//!
//! - [`CellSet`]: a bitmap over detection rows. The app keeps one for the
//!   cell selection that every view (slide, table, plots) reads and writes.
//! - [`CellQuery`]: how a set is made (a measurement range, a class, a shape
//!   on the slide, a lasso on a plot, a population, or a combination), so a
//!   person, a script and an agent describe a brush the same way.
//! - [`Population`]: a named, saved set with the query that made it.
//! - [`summarize`], [`histogram`], [`class_means`]: statistics of a set,
//!   which is what a *scope* (slide, view, lens, annotation, selection) is.
//! - [`density_map`]: counts or percent positive per area, smoothed.
//! - [`pca`] and [`umap`]: embeddings, written back as measurement columns
//!   so they are saved, exported and plotted like any other.
//!
//! Everything here is plain Rust with no threads, so it also builds for the
//! browser.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::detection::Detections;

// ---- cell sets ----

/// A set of detection rows, as a bitmap. Rows past [`CellSet::len`] are not
/// in the set, so a set made before detections were added still works.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CellSet {
    bits: Vec<u64>,
    len: usize,
    count: usize,
}

/// How a new set combines with the current one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SetOp {
    /// Replace it.
    #[default]
    Set,
    /// Union.
    Add,
    /// Difference.
    Remove,
    /// Intersection.
    Intersect,
}

impl SetOp {
    pub fn parse(s: &str) -> Result<SetOp, String> {
        match s {
            "set" | "replace" => Ok(SetOp::Set),
            "add" | "union" => Ok(SetOp::Add),
            "remove" | "subtract" | "difference" => Ok(SetOp::Remove),
            "intersect" | "and" => Ok(SetOp::Intersect),
            _ => Err(format!(
                "unknown op {s:?}: use set, add, remove or intersect"
            )),
        }
    }
}

impl CellSet {
    /// An empty set over `len` rows.
    pub fn new(len: usize) -> Self {
        CellSet {
            bits: vec![0; len.div_ceil(64)],
            len,
            count: 0,
        }
    }

    /// Every row.
    pub fn full(len: usize) -> Self {
        let mut s = CellSet::new(len);
        s.bits.fill(u64::MAX);
        s.trim();
        s.count = len;
        s
    }

    pub fn from_indices(len: usize, rows: impl IntoIterator<Item = usize>) -> Self {
        let mut s = CellSet::new(len);
        for i in rows {
            s.insert(i);
        }
        s
    }

    /// The rows for which `f` is true.
    pub fn from_fn(len: usize, mut f: impl FnMut(usize) -> bool) -> Self {
        let mut s = CellSet::new(len);
        for i in 0..len {
            if f(i) {
                s.bits[i / 64] |= 1 << (i % 64);
                s.count += 1;
            }
        }
        s
    }

    fn trim(&mut self) {
        let r = self.len % 64;
        if r != 0
            && let Some(last) = self.bits.last_mut()
        {
            *last &= (1u64 << r) - 1;
        }
    }

    /// Rows the set ranges over.
    pub fn len(&self) -> usize {
        self.len
    }

    /// Rows in the set.
    pub fn count(&self) -> usize {
        self.count
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    pub fn contains(&self, i: usize) -> bool {
        i < self.len && self.bits[i / 64] & (1 << (i % 64)) != 0
    }

    pub fn insert(&mut self, i: usize) {
        if i >= self.len {
            self.resize(i + 1);
        }
        let (w, b) = (i / 64, 1u64 << (i % 64));
        if self.bits[w] & b == 0 {
            self.bits[w] |= b;
            self.count += 1;
        }
    }

    pub fn remove(&mut self, i: usize) {
        if i < self.len {
            let (w, b) = (i / 64, 1u64 << (i % 64));
            if self.bits[w] & b != 0 {
                self.bits[w] &= !b;
                self.count -= 1;
            }
        }
    }

    /// Range over `len` rows, dropping rows past it.
    pub fn resize(&mut self, len: usize) {
        self.bits.resize(len.div_ceil(64), 0);
        self.len = len;
        self.trim();
        self.recount();
    }

    fn recount(&mut self) {
        self.count = self.bits.iter().map(|w| w.count_ones() as usize).sum();
    }

    /// The rows in the set, in order.
    pub fn iter(&self) -> impl Iterator<Item = usize> + '_ {
        self.bits.iter().enumerate().flat_map(|(k, &w)| {
            let mut w = w;
            std::iter::from_fn(move || {
                if w == 0 {
                    return None;
                }
                let t = w.trailing_zeros() as usize;
                w &= w - 1;
                Some(k * 64 + t)
            })
        })
    }

    /// Combine `other` into this set.
    pub fn apply(&mut self, other: &CellSet, op: SetOp) {
        let len = self.len.max(other.len);
        if op == SetOp::Set {
            *self = other.clone();
            self.resize(len);
            return;
        }
        self.resize(len);
        for (k, w) in self.bits.iter_mut().enumerate() {
            let o = other.bits.get(k).copied().unwrap_or(0);
            *w = match op {
                SetOp::Set => o,
                SetOp::Add => *w | o,
                SetOp::Remove => *w & !o,
                SetOp::Intersect => *w & o,
            };
        }
        self.recount();
    }

    /// Every row not in the set.
    pub fn complement(&self) -> CellSet {
        let mut s = self.clone();
        for w in &mut s.bits {
            *w = !*w;
        }
        s.trim();
        s.recount();
        s
    }
}

// ---- queries ----

/// A description of a set of cells. Every brush in the app (a lasso on a
/// plot, a range on a histogram, a shape on the slide, a click on a heatmap
/// row) becomes one of these and goes through the `selection.set` command.
///
/// As JSON it is tagged by `kind`, for example
/// `{"kind": "range", "column": "Cell: CD8 mean", "min": 0.3}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum CellQuery {
    /// Every cell.
    All,
    /// Cells by detection id.
    Ids { ids: Vec<u64> },
    /// Cells whose measurement lies in `[min, max]` (either may be absent).
    Range {
        column: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max: Option<f64>,
    },
    /// Cells of a class; `""` is unclassified.
    Class { class: String },
    /// Cells whose centroid lies in a polygon in level-0 slide pixels.
    Polygon { points: Vec<[f64; 2]> },
    /// Cells whose centroid lies in a rectangle `[x0, y0, x1, y1]` of
    /// level-0 slide pixels.
    Rect { rect: [f64; 4] },
    /// Cells whose centroid lies in a circle of level-0 slide pixels.
    Circle { center: [f64; 2], radius: f64 },
    /// A lasso on a scatter plot: cells whose (`x`, `y`) measurements lie in
    /// the polygon, in measurement units.
    Lasso {
        x: String,
        y: String,
        points: Vec<[f64; 2]>,
    },
    /// The cells of a saved population.
    Population { name: String },
    /// Cells in every one of the queries.
    And { of: Vec<CellQuery> },
    /// Cells in any of the queries.
    Or { of: Vec<CellQuery> },
    /// Cells not in the query.
    Not { of: Box<CellQuery> },
}

impl CellQuery {
    /// The cells of `d` this query picks. `populations` resolves
    /// [`CellQuery::Population`].
    pub fn eval(&self, d: &Detections, populations: &[Population]) -> Result<CellSet, String> {
        let n = d.len();
        Ok(match self {
            CellQuery::All => CellSet::full(n),
            CellQuery::Ids { ids } => ids_to_set(d, ids),
            CellQuery::Range { column, min, max } => {
                let c = column_of(d, column)?;
                let (lo, hi) = (
                    min.unwrap_or(f64::NEG_INFINITY),
                    max.unwrap_or(f64::INFINITY),
                );
                CellSet::from_fn(n, |i| {
                    let v = f64::from(d.value(i, c));
                    v.is_finite() && v >= lo && v <= hi
                })
            }
            CellQuery::Class { class } => {
                let items = d.items();
                CellSet::from_fn(n, |i| items[i].class.as_deref().unwrap_or("") == class)
            }
            CellQuery::Polygon { points } => {
                if points.len() < 3 {
                    return Err("a polygon needs at least 3 points".into());
                }
                let b = bounds_of(points);
                let rows = d.in_rect([b[0] as f32, b[1] as f32, b[2] as f32, b[3] as f32]);
                CellSet::from_indices(
                    n,
                    rows.into_iter().filter(|&i| {
                        let c = d.centroid(i);
                        point_in_polygon([f64::from(c[0]), f64::from(c[1])], points)
                    }),
                )
            }
            CellQuery::Rect { rect } => {
                let r = [
                    rect[0].min(rect[2]),
                    rect[1].min(rect[3]),
                    rect[0].max(rect[2]),
                    rect[1].max(rect[3]),
                ];
                let rows = d.in_rect([r[0] as f32, r[1] as f32, r[2] as f32, r[3] as f32]);
                CellSet::from_indices(
                    n,
                    rows.into_iter().filter(|&i| {
                        let c = d.centroid(i);
                        let (x, y) = (f64::from(c[0]), f64::from(c[1]));
                        x >= r[0] && x <= r[2] && y >= r[1] && y <= r[3]
                    }),
                )
            }
            CellQuery::Circle { center, radius } => {
                let r = radius.abs();
                let rows = d.in_rect([
                    (center[0] - r) as f32,
                    (center[1] - r) as f32,
                    (center[0] + r) as f32,
                    (center[1] + r) as f32,
                ]);
                CellSet::from_indices(
                    n,
                    rows.into_iter().filter(|&i| {
                        let c = d.centroid(i);
                        let (dx, dy) = (f64::from(c[0]) - center[0], f64::from(c[1]) - center[1]);
                        dx * dx + dy * dy <= r * r
                    }),
                )
            }
            CellQuery::Lasso { x, y, points } => {
                if points.len() < 3 {
                    return Err("a lasso needs at least 3 points".into());
                }
                let (cx, cy) = (column_of(d, x)?, column_of(d, y)?);
                let b = bounds_of(points);
                CellSet::from_fn(n, |i| {
                    let p = [f64::from(d.value(i, cx)), f64::from(d.value(i, cy))];
                    p[0] >= b[0]
                        && p[0] <= b[2]
                        && p[1] >= b[1]
                        && p[1] <= b[3]
                        && point_in_polygon(p, points)
                })
            }
            CellQuery::Population { name } => {
                let p = populations
                    .iter()
                    .find(|p| &p.name == name)
                    .ok_or_else(|| format!("no population named {name:?}"))?;
                ids_to_set(d, &p.ids)
            }
            CellQuery::And { of } => {
                let mut s = CellSet::full(n);
                for q in of {
                    s.apply(&q.eval(d, populations)?, SetOp::Intersect);
                }
                s
            }
            CellQuery::Or { of } => {
                let mut s = CellSet::new(n);
                for q in of {
                    s.apply(&q.eval(d, populations)?, SetOp::Add);
                }
                s
            }
            CellQuery::Not { of } => of.eval(d, populations)?.complement(),
        })
    }

    /// A short description for lists and logs.
    pub fn describe(&self) -> String {
        match self {
            CellQuery::All => "all cells".into(),
            CellQuery::Ids { ids } => format!("{} picked cells", ids.len()),
            CellQuery::Range { column, min, max } => match (min, max) {
                (Some(a), Some(b)) => format!("{a:.3} ≤ {column} ≤ {b:.3}"),
                (Some(a), None) => format!("{column} ≥ {a:.3}"),
                (None, Some(b)) => format!("{column} ≤ {b:.3}"),
                (None, None) => format!("{column} known"),
            },
            CellQuery::Class { class } if class.is_empty() => "unclassified".into(),
            CellQuery::Class { class } => format!("class {class}"),
            CellQuery::Polygon { .. } => "drawn region".into(),
            CellQuery::Rect { .. } => "rectangle".into(),
            CellQuery::Circle { .. } => "circle".into(),
            CellQuery::Lasso { x, y, .. } => format!("lasso on {x} × {y}"),
            CellQuery::Population { name } => format!("population {name}"),
            CellQuery::And { of } => join(of, " and "),
            CellQuery::Or { of } => join(of, " or "),
            CellQuery::Not { of } => format!("not ({})", of.describe()),
        }
    }
}

fn join(of: &[CellQuery], sep: &str) -> String {
    of.iter()
        .map(|q| format!("({})", q.describe()))
        .collect::<Vec<_>>()
        .join(sep)
}

fn ids_to_set(d: &Detections, ids: &[u64]) -> CellSet {
    let mut sorted: Vec<u64> = ids.to_vec();
    sorted.sort_unstable();
    CellSet::from_fn(d.len(), |i| sorted.binary_search(&d.items()[i].id).is_ok())
}

fn column_of(d: &Detections, name: &str) -> Result<usize, String> {
    d.column_index(name)
        .ok_or_else(|| format!("no measurement named {name:?}"))
}

fn bounds_of(points: &[[f64; 2]]) -> [f64; 4] {
    let mut b = [
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    ];
    for p in points {
        b[0] = b[0].min(p[0]);
        b[1] = b[1].min(p[1]);
        b[2] = b[2].max(p[0]);
        b[3] = b[3].max(p[1]);
    }
    b
}

/// Even-odd point in polygon; the polygon need not be closed.
pub fn point_in_polygon(p: [f64; 2], poly: &[[f64; 2]]) -> bool {
    if !(p[0].is_finite() && p[1].is_finite()) {
        return false;
    }
    let mut inside = false;
    let n = poly.len();
    let mut j = n - 1;
    for i in 0..n {
        let (a, b) = (poly[i], poly[j]);
        if (a[1] > p[1]) != (b[1] > p[1])
            && p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0]
        {
            inside = !inside;
        }
        j = i;
    }
    inside
}

// ---- populations and saved state ----

/// A named set of cells, saved with the detections. It keeps the cells'
/// ids, so it survives detections being added elsewhere on the slide, and
/// the query that made it, so people can see how it was made.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Population {
    pub name: String,
    pub color: [u8; 3],
    /// Detection ids, sorted.
    pub ids: Vec<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<CellQuery>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created: Option<String>,
}

impl Population {
    pub fn from_set(name: String, color: [u8; 3], d: &Detections, set: &CellSet) -> Self {
        let mut ids: Vec<u64> = set.iter().map(|i| d.items()[i].id).collect();
        ids.sort_unstable();
        Population {
            name,
            color,
            ids,
            query: None,
            author: None,
            created: None,
        }
    }
}

/// How an embedding's columns were made, kept so it can be reproduced.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EmbeddingInfo {
    /// The measurement columns holding the coordinates.
    pub columns: Vec<String>,
    /// `umap`, `pca` or `import`.
    pub method: String,
    /// Columns it was computed from.
    #[serde(default)]
    pub inputs: Vec<String>,
    /// Method parameters, including the seed and sample size.
    #[serde(default)]
    pub params: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created: Option<String>,
}

/// Explore data saved with the detections.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ExploreData {
    /// What a person called this set of cells, if they did. Read it through
    /// [`crate::cell_sets::name_of`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default)]
    pub populations: Vec<Population>,
    #[serde(default)]
    pub embeddings: Vec<EmbeddingInfo>,
    /// The measurement the cells are coloured by, if not by class.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color_by: Option<crate::genes::ColorBy>,
    /// The measurements the cells were classified by. Read it through
    /// [`Detections::classified`], which counts the cells as they are now.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) classified: Vec<crate::detection::ThresholdRule>,
    /// How the cells are arranged, as last measured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spatial: Option<crate::spatial::Spatial>,
    /// The cells in groups by who their neighbours are.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub groups: Option<crate::spatial::groups::Groups>,
    /// Every detection is a tile, such as a model's scores, not a cell.
    /// Read it through [`Detections::are_tiles`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) tiles: bool,
}

impl ExploreData {
    pub fn is_empty(&self) -> bool {
        self.name.is_none()
            && self.populations.is_empty()
            && self.embeddings.is_empty()
            && self.color_by.is_none()
            && self.classified.is_empty()
            && self.spatial.is_none()
            && self.groups.is_none()
            && !self.tiles
    }

    pub fn population(&self, name: &str) -> Option<&Population> {
        self.populations.iter().find(|p| p.name == name)
    }

    /// Add or replace a population by name.
    pub fn put_population(&mut self, p: Population) {
        match self.populations.iter_mut().find(|q| q.name == p.name) {
            Some(q) => *q = p,
            None => self.populations.push(p),
        }
    }

    /// Add or replace the record of an embedding with the same columns.
    pub fn put_embedding(&mut self, e: EmbeddingInfo) {
        match self.embeddings.iter_mut().find(|q| q.columns == e.columns) {
            Some(q) => *q = e,
            None => self.embeddings.push(e),
        }
    }
}

// ---- statistics ----

/// Statistics of one measurement over a set of cells.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ColumnStats {
    pub column: String,
    /// Cells with a value.
    pub count: usize,
    pub mean: f64,
    pub std: f64,
    pub min: f64,
    pub q05: f64,
    pub q25: f64,
    pub median: f64,
    pub q75: f64,
    pub q95: f64,
    pub max: f64,
}

/// Quantile `q` of sorted values, linearly interpolated.
fn quantile(sorted: &[f64], q: f64) -> f64 {
    if sorted.is_empty() {
        return f64::NAN;
    }
    let pos = q * (sorted.len() - 1) as f64;
    let (lo, hi) = (pos.floor() as usize, pos.ceil() as usize);
    let t = pos - lo as f64;
    sorted[lo] * (1.0 - t) + sorted[hi] * t
}

/// Statistics of column `c` over `set`.
pub fn column_stats(d: &Detections, set: &CellSet, c: usize) -> ColumnStats {
    let mut v: Vec<f64> = set
        .iter()
        .filter(|&i| i < d.len())
        .map(|i| f64::from(d.value(i, c)))
        .filter(|v| v.is_finite())
        .collect();
    v.sort_unstable_by(f64::total_cmp);
    let n = v.len();
    let mean = if n > 0 {
        v.iter().sum::<f64>() / n as f64
    } else {
        f64::NAN
    };
    let std = if n > 1 {
        (v.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / (n - 1) as f64).sqrt()
    } else {
        0.0
    };
    ColumnStats {
        column: d.columns()[c].clone(),
        count: n,
        mean,
        std,
        min: v.first().copied().unwrap_or(f64::NAN),
        q05: quantile(&v, 0.05),
        q25: quantile(&v, 0.25),
        median: quantile(&v, 0.5),
        q75: quantile(&v, 0.75),
        q95: quantile(&v, 0.95),
        max: v.last().copied().unwrap_or(f64::NAN),
    }
}

/// Cell counts per class over `set`; `""` is unclassified.
pub fn class_counts(d: &Detections, set: &CellSet) -> BTreeMap<String, usize> {
    let mut out = BTreeMap::new();
    for i in set.iter().filter(|&i| i < d.len()) {
        *out.entry(d.items()[i].class.clone().unwrap_or_default())
            .or_insert(0) += 1;
    }
    out
}

/// The `stats.summary` result: counts, class counts, and statistics of
/// `columns` over `set`, optionally per class.
pub fn summarize(d: &Detections, set: &CellSet, columns: &[usize], by_class: bool) -> Value {
    let stats: Vec<ColumnStats> = columns.iter().map(|&c| column_stats(d, set, c)).collect();
    let classes = class_counts(d, set);
    let mut out = json!({
        "cells": set.count(),
        "total": d.len(),
        "classes": classes,
        "columns": stats,
    });
    if by_class {
        let mut groups = serde_json::Map::new();
        for class in classes.keys() {
            let mut sub = CellSet::from_fn(d.len(), |i| {
                d.items()[i].class.as_deref().unwrap_or("") == class
            });
            sub.apply(set, SetOp::Intersect);
            let s: Vec<ColumnStats> = columns.iter().map(|&c| column_stats(d, &sub, c)).collect();
            groups.insert(class.clone(), json!(s));
        }
        out["by_class"] = Value::Object(groups);
    }
    out
}

/// A histogram of one measurement, with the selected cells counted apart so
/// a plot can draw them over the whole.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Histogram {
    pub column: String,
    pub min: f64,
    pub max: f64,
    /// Cells per bin, over the scope.
    pub counts: Vec<u32>,
    /// Of those, cells in the highlight set.
    pub highlighted: Vec<u32>,
}

/// Histogram of column `c` over `scope` with `bins` bins between the
/// scope's 0.5 and 99.5 percentiles (outliers fall in the end bins), or
/// over `range` when given.
pub fn histogram(
    d: &Detections,
    scope: &CellSet,
    highlight: Option<&CellSet>,
    c: usize,
    bins: usize,
    range: Option<(f64, f64)>,
) -> Histogram {
    let bins = bins.clamp(2, 1000);
    let (lo, hi) = range.unwrap_or_else(|| robust_range(d, scope, c));
    let w = (hi - lo) / bins as f64;
    let mut counts = vec![0u32; bins];
    let mut hl = vec![0u32; bins];
    for i in scope.iter().filter(|&i| i < d.len()) {
        let v = f64::from(d.value(i, c));
        if !v.is_finite() {
            continue;
        }
        let b = if w > 0.0 {
            (((v - lo) / w).floor().max(0.0) as usize).min(bins - 1)
        } else {
            0
        };
        counts[b] += 1;
        if highlight.is_some_and(|h| h.contains(i)) {
            hl[b] += 1;
        }
    }
    Histogram {
        column: d.columns()[c].clone(),
        min: lo,
        max: hi,
        counts,
        highlighted: hl,
    }
}

/// The 0.5 to 99.5 percentile range of column `c` over `set`, widened when
/// all values are equal.
pub fn robust_range(d: &Detections, set: &CellSet, c: usize) -> (f64, f64) {
    // A strided sample is plenty for percentiles and keeps plots fast on a
    // million cells.
    let step = (set.count() / 50_000).max(1);
    let mut v: Vec<f64> = set
        .iter()
        .filter(|&i| i < d.len())
        .step_by(step)
        .map(|i| f64::from(d.value(i, c)))
        .filter(|v| v.is_finite())
        .collect();
    if v.is_empty() {
        return (0.0, 1.0);
    }
    v.sort_unstable_by(f64::total_cmp);
    let (lo, hi) = (quantile(&v, 0.005), quantile(&v, 0.995));
    if hi > lo {
        (lo, hi)
    } else {
        (lo - 0.5, lo + 0.5)
    }
}

/// Mean of each column per class over `set`, and the same as z-scores
/// across classes, for a class by marker heatmap.
pub fn class_means(d: &Detections, set: &CellSet, columns: &[usize]) -> Value {
    let classes: Vec<String> = class_counts(d, set).into_keys().collect();
    let k = columns.len();
    let mut sums = vec![vec![0.0f64; k]; classes.len()];
    let mut ns = vec![vec![0usize; k]; classes.len()];
    let index: BTreeMap<&str, usize> = classes
        .iter()
        .enumerate()
        .map(|(i, c)| (c.as_str(), i))
        .collect();
    for i in set.iter().filter(|&i| i < d.len()) {
        let ci = index[d.items()[i].class.as_deref().unwrap_or("")];
        for (j, &c) in columns.iter().enumerate() {
            let v = f64::from(d.value(i, c));
            if v.is_finite() {
                sums[ci][j] += v;
                ns[ci][j] += 1;
            }
        }
    }
    let means: Vec<Vec<f64>> = sums
        .iter()
        .zip(&ns)
        .map(|(s, n)| {
            s.iter()
                .zip(n)
                .map(|(s, &n)| if n > 0 { s / n as f64 } else { f64::NAN })
                .collect()
        })
        .collect();
    // z-score each column across the class means.
    let mut z = means.clone();
    for j in 0..k {
        let col: Vec<f64> = means
            .iter()
            .map(|r| r[j])
            .filter(|v| v.is_finite())
            .collect();
        let m = col.iter().sum::<f64>() / col.len().max(1) as f64;
        let sd =
            (col.iter().map(|v| (v - m).powi(2)).sum::<f64>() / col.len().max(1) as f64).sqrt();
        for r in &mut z {
            r[j] = if sd > 0.0 { (r[j] - m) / sd } else { 0.0 };
        }
    }
    json!({
        "classes": classes,
        "columns": columns.iter().map(|&c| d.columns()[c].clone()).collect::<Vec<_>>(),
        "means": means,
        "z": z,
    })
}

/// Bin the (`x`, `y`) measurements of `scope` into a `w` by `h` grid over
/// `xr` by `yr`, for drawing a scatter of many cells as density. Row 0 is
/// the top (largest `y`). Returns the counts of all cells and of the
/// highlighted ones.
#[allow(clippy::too_many_arguments)]
pub fn bin2d(
    d: &Detections,
    scope: &CellSet,
    highlight: Option<&CellSet>,
    x: usize,
    y: usize,
    xr: (f64, f64),
    yr: (f64, f64),
    w: usize,
    h: usize,
) -> (Vec<u32>, Vec<u32>) {
    let mut all = vec![0u32; w * h];
    let mut hl = vec![0u32; w * h];
    let (sx, sy) = (w as f64 / (xr.1 - xr.0), h as f64 / (yr.1 - yr.0));
    for i in scope.iter().filter(|&i| i < d.len()) {
        let (vx, vy) = (f64::from(d.value(i, x)), f64::from(d.value(i, y)));
        if !(vx.is_finite() && vy.is_finite()) {
            continue;
        }
        let bx = ((vx - xr.0) * sx).floor();
        let by = ((yr.1 - vy) * sy).floor();
        if bx < 0.0 || by < 0.0 || bx >= w as f64 || by >= h as f64 {
            continue;
        }
        let k = by as usize * w + bx as usize;
        all[k] += 1;
        if highlight.is_some_and(|s| s.contains(i)) {
            hl[k] += 1;
        }
    }
    (all, hl)
}

// ---- density maps ----

/// What a density map shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum DensityMeasure {
    /// Cells per mm² (per million px² when the pixel size is unknown).
    #[default]
    Count,
    /// Percent of the cells that are also in the positive set.
    PercentPositive,
}

/// A raster over the slide, in level-0 pixels: value `values[r * w + c]`
/// covers the square at `(origin + c * pixel, origin + r * pixel)`. NaN where
/// there are too few cells to say (percent positive).
#[derive(Debug, Clone, PartialEq, Serialize, Default)]
pub struct DensityMap {
    pub origin: [f64; 2],
    /// Edge of one raster pixel, in level-0 pixels.
    pub pixel: f64,
    pub width: usize,
    pub height: usize,
    #[serde(skip)]
    pub values: Vec<f32>,
    pub measure: DensityMeasure,
    /// Largest finite value.
    pub max: f32,
    /// Units of the values.
    pub units: String,
}

impl DensityMap {
    pub fn value_at(&self, x: f64, y: f64) -> f32 {
        let c = ((x - self.origin[0]) / self.pixel).floor();
        let r = ((y - self.origin[1]) / self.pixel).floor();
        if c < 0.0 || r < 0.0 || c >= self.width as f64 || r >= self.height as f64 {
            return f32::NAN;
        }
        self.values[r as usize * self.width + c as usize]
    }

    /// The raster cell with the largest value, as a level-0 point (a
    /// hotspot).
    pub fn peak(&self) -> Option<[f64; 2]> {
        let (k, _) = self
            .values
            .iter()
            .enumerate()
            .filter(|(_, v)| v.is_finite())
            .max_by(|a, b| a.1.total_cmp(b.1))?;
        let (r, c) = (k / self.width, k % self.width);
        Some([
            self.origin[0] + (c as f64 + 0.5) * self.pixel,
            self.origin[1] + (r as f64 + 0.5) * self.pixel,
        ])
    }
}

/// A density map of `cells` over a slide of `size` level-0 pixels, smoothed
/// with a Gaussian of `radius` level-0 pixels (its sigma). With
/// [`DensityMeasure::PercentPositive`], the percent of `cells` also in
/// `positive`. `mpp` (microns per pixel) turns counts into cells per mm².
pub fn density_map(
    d: &Detections,
    cells: &CellSet,
    positive: Option<&CellSet>,
    size: [f64; 2],
    radius: f64,
    measure: DensityMeasure,
    mpp: Option<f64>,
) -> Result<DensityMap, String> {
    if !(radius.is_finite() && radius > 0.0) {
        return Err("radius must be positive".into());
    }
    if measure == DensityMeasure::PercentPositive && positive.is_none() {
        return Err("percent positive needs a positive set".into());
    }
    // Two raster pixels per sigma, at most 1024 along the long side.
    let pixel = (radius / 2.0).max(size[0].max(size[1]) / 1024.0).max(1.0);
    let (w, h) = (
        (size[0] / pixel).ceil().max(1.0) as usize,
        (size[1] / pixel).ceil().max(1.0) as usize,
    );
    let mut all = vec![0f32; w * h];
    let mut pos = vec![0f32; w * h];
    for i in cells.iter().filter(|&i| i < d.len()) {
        let c = d.centroid(i);
        let (cx, cy) = (
            (f64::from(c[0]) / pixel).floor(),
            (f64::from(c[1]) / pixel).floor(),
        );
        if cx < 0.0 || cy < 0.0 || cx >= w as f64 || cy >= h as f64 {
            continue;
        }
        let k = cy as usize * w + cx as usize;
        all[k] += 1.0;
        if positive.is_some_and(|p| p.contains(i)) {
            pos[k] += 1.0;
        }
    }
    let sigma = radius / pixel;
    blur(&mut all, w, h, sigma);
    let (values, units) = match measure {
        DensityMeasure::Count => {
            // Smoothed count per raster pixel -> per area.
            let (scale, units) = match mpp.filter(|m| *m > 0.0) {
                Some(m) => {
                    let mm2 = (pixel * m / 1000.0).powi(2);
                    (1.0 / mm2, "cells/mm²")
                }
                None => (1e6 / (pixel * pixel), "cells/Mpx²"),
            };
            (
                all.iter().map(|v| v * scale as f32).collect::<Vec<_>>(),
                units,
            )
        }
        DensityMeasure::PercentPositive => {
            blur(&mut pos, w, h, sigma);
            // Below a fraction of a cell under the kernel, the ratio is
            // noise: leave it blank.
            let floor = 0.05 * (1.0 / (std::f64::consts::TAU * sigma * sigma)) as f32;
            (
                all.iter()
                    .zip(&pos)
                    .map(|(a, p)| {
                        if *a > floor {
                            (100.0 * p / a).clamp(0.0, 100.0)
                        } else {
                            f32::NAN
                        }
                    })
                    .collect(),
                "%",
            )
        }
    };
    let max = values
        .iter()
        .copied()
        .filter(|v| v.is_finite())
        .fold(0.0f32, f32::max);
    Ok(DensityMap {
        origin: [0.0, 0.0],
        pixel,
        width: w,
        height: h,
        values,
        measure,
        max,
        units: units.into(),
    })
}

/// Separable Gaussian blur in place; the kernel sums to 1, so totals are
/// kept (except at the edges).
fn blur(v: &mut [f32], w: usize, h: usize, sigma: f64) {
    if sigma < 0.3 {
        return;
    }
    let r = (3.0 * sigma).ceil() as isize;
    let k: Vec<f32> = (-r..=r)
        .map(|i| (-(i * i) as f64 / (2.0 * sigma * sigma)).exp() as f32)
        .collect();
    let s: f32 = k.iter().sum();
    let k: Vec<f32> = k.iter().map(|x| x / s).collect();
    let mut tmp = vec![0f32; v.len()];
    for y in 0..h {
        for x in 0..w {
            let mut acc = 0.0;
            for (j, kv) in k.iter().enumerate() {
                let xx = x as isize + j as isize - r;
                if xx >= 0 && (xx as usize) < w {
                    acc += kv * v[y * w + xx as usize];
                }
            }
            tmp[y * w + x] = acc;
        }
    }
    for y in 0..h {
        for x in 0..w {
            let mut acc = 0.0;
            for (j, kv) in k.iter().enumerate() {
                let yy = y as isize + j as isize - r;
                if yy >= 0 && (yy as usize) < h {
                    acc += kv * tmp[yy as usize * w + x];
                }
            }
            v[y * w + x] = acc;
        }
    }
}

// ---- embeddings ----

/// A small deterministic random number generator (SplitMix64), so
/// embeddings are the same for the same seed on every platform.
#[derive(Debug, Clone)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Rng(seed ^ 0x5DEE_CE66_D1CE_4E5B)
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform in `0..n`.
    pub fn below(&mut self, n: usize) -> usize {
        (self.next_u64() % n.max(1) as u64) as usize
    }

    /// Uniform in `[0, 1)`.
    pub fn unit(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }
}

/// A dense row-major matrix of `n` rows by `p` columns.
#[derive(Debug, Clone)]
pub struct Matrix {
    pub n: usize,
    pub p: usize,
    pub data: Vec<f32>,
}

impl Matrix {
    pub fn row(&self, i: usize) -> &[f32] {
        &self.data[i * self.p..(i + 1) * self.p]
    }
}

/// The `rows` of columns `cols` of `d`, each column standardised (z-score);
/// missing values become 0, the column mean.
pub fn standardized(d: &Detections, rows: &[usize], cols: &[usize]) -> Matrix {
    let p = cols.len();
    let mut data = vec![0f32; rows.len() * p];
    for (j, &c) in cols.iter().enumerate() {
        let (mut n, mut s, mut sq) = (0usize, 0f64, 0f64);
        for &i in rows {
            let v = f64::from(d.value(i, c));
            if v.is_finite() {
                n += 1;
                s += v;
                sq += v * v;
            }
        }
        let m = if n > 0 { s / n as f64 } else { 0.0 };
        let sd = if n > 1 {
            ((sq / n as f64 - m * m).max(0.0)).sqrt()
        } else {
            0.0
        };
        for (r, &i) in rows.iter().enumerate() {
            let v = f64::from(d.value(i, c));
            data[r * p + j] = if v.is_finite() && sd > 0.0 {
                ((v - m) / sd) as f32
            } else {
                0.0
            };
        }
    }
    Matrix {
        n: rows.len(),
        p,
        data,
    }
}

/// Principal components of `x`: the top `k` unit eigenvectors of its
/// covariance (rows of the result, `k` by `p`) and their variances. The
/// covariance comes from at most 100,000 rows.
pub fn principal_axes(x: &Matrix, k: usize) -> (Vec<Vec<f64>>, Vec<f64>) {
    let p = x.p;
    let k = k.min(p);
    let step = (x.n / 100_000).max(1);
    let rows: Vec<usize> = (0..x.n).step_by(step).collect();
    let mut mean = vec![0f64; p];
    for &i in &rows {
        for (m, v) in mean.iter_mut().zip(x.row(i)) {
            *m += f64::from(*v);
        }
    }
    for m in &mut mean {
        *m /= rows.len().max(1) as f64;
    }
    let mut cov = vec![0f64; p * p];
    for &i in &rows {
        let r = x.row(i);
        for a in 0..p {
            let da = f64::from(r[a]) - mean[a];
            for b in a..p {
                cov[a * p + b] += da * (f64::from(r[b]) - mean[b]);
            }
        }
    }
    let denom = (rows.len().max(2) - 1) as f64;
    for a in 0..p {
        for b in a..p {
            cov[a * p + b] /= denom;
            cov[b * p + a] = cov[a * p + b];
        }
    }
    let (vals, vecs) = jacobi_eigen(cov, p);
    let mut order: Vec<usize> = (0..p).collect();
    order.sort_by(|&a, &b| vals[b].total_cmp(&vals[a]));
    let axes: Vec<Vec<f64>> = order[..k]
        .iter()
        .map(|&j| {
            // Fix the sign so results do not flip between runs: the largest
            // loading is positive.
            let v: Vec<f64> = (0..p).map(|i| vecs[i * p + j]).collect();
            let big = v
                .iter()
                .copied()
                .fold(0.0f64, |a, b| if b.abs() > a.abs() { b } else { a });
            if big < 0.0 {
                v.iter().map(|x| -x).collect()
            } else {
                v
            }
        })
        .collect();
    let var = order[..k].iter().map(|&j| vals[j].max(0.0)).collect();
    (axes, var)
}

/// Eigenvalues and eigenvectors (columns of the second, row-major `p` by
/// `p`) of a symmetric matrix, by cyclic Jacobi rotations.
fn jacobi_eigen(mut a: Vec<f64>, p: usize) -> (Vec<f64>, Vec<f64>) {
    let mut v = vec![0f64; p * p];
    for i in 0..p {
        v[i * p + i] = 1.0;
    }
    for _sweep in 0..100 {
        let off: f64 = (0..p)
            .flat_map(|i| (0..p).filter(move |&j| j != i).map(move |j| (i, j)))
            .map(|(i, j)| a[i * p + j].powi(2))
            .sum();
        if off < 1e-18 {
            break;
        }
        for i in 0..p {
            for j in i + 1..p {
                let aij = a[i * p + j];
                if aij.abs() < 1e-300 {
                    continue;
                }
                let theta = (a[j * p + j] - a[i * p + i]) / (2.0 * aij);
                let t = theta.signum() / (theta.abs() + (theta * theta + 1.0).sqrt());
                let t = if theta == 0.0 { 1.0 } else { t };
                let c = 1.0 / (t * t + 1.0).sqrt();
                let s = t * c;
                for k in 0..p {
                    let (aki, akj) = (a[k * p + i], a[k * p + j]);
                    a[k * p + i] = c * aki - s * akj;
                    a[k * p + j] = s * aki + c * akj;
                }
                for k in 0..p {
                    let (aik, ajk) = (a[i * p + k], a[j * p + k]);
                    a[i * p + k] = c * aik - s * ajk;
                    a[j * p + k] = s * aik + c * ajk;
                }
                for k in 0..p {
                    let (vki, vkj) = (v[k * p + i], v[k * p + j]);
                    v[k * p + i] = c * vki - s * vkj;
                    v[k * p + j] = s * vki + c * vkj;
                }
            }
        }
    }
    ((0..p).map(|i| a[i * p + i]).collect(), v)
}

/// Project `x` (centred on its column means) onto `axes`.
pub fn project(x: &Matrix, axes: &[Vec<f64>]) -> Matrix {
    let p = x.p;
    let mut mean = vec![0f64; p];
    for i in 0..x.n {
        for (m, v) in mean.iter_mut().zip(x.row(i)) {
            *m += f64::from(*v);
        }
    }
    for m in &mut mean {
        *m /= x.n.max(1) as f64;
    }
    let k = axes.len();
    let mut data = vec![0f32; x.n * k];
    for i in 0..x.n {
        let r = x.row(i);
        for (j, ax) in axes.iter().enumerate() {
            let mut s = 0.0;
            for c in 0..p {
                s += (f64::from(r[c]) - mean[c]) * ax[c];
            }
            data[i * k + j] = s as f32;
        }
    }
    Matrix { n: x.n, p: k, data }
}

/// PCA of `x` to `k` dimensions, with the fraction of variance each
/// component explains.
pub fn pca(x: &Matrix, k: usize) -> (Matrix, Vec<f64>) {
    let (axes, var) = principal_axes(x, k);
    let total: f64 = {
        // Total variance is the trace of the covariance: the sum of the
        // per-column variances.
        let mut t = 0.0;
        for c in 0..x.p {
            let (mut s, mut sq) = (0.0f64, 0.0f64);
            for i in 0..x.n {
                let v = f64::from(x.data[i * x.p + c]);
                s += v;
                sq += v * v;
            }
            let n = x.n.max(2) as f64;
            t += (sq - s * s / n) / (n - 1.0);
        }
        t
    };
    let explained = var.iter().map(|v| v / total.max(1e-12)).collect();
    (project(x, &axes), explained)
}

// ---- k nearest neighbours ----

/// A static k-d tree over the rows of a matrix, for nearest-neighbour
/// queries in a few dimensions.
struct KdTree<'a> {
    x: &'a Matrix,
    /// Row ids, arranged so each node's rows are a contiguous range.
    idx: Vec<u32>,
    nodes: Vec<KdNode>,
}

struct KdNode {
    lo: u32,
    hi: u32,
    dim: u16,
    split: f32,
    left: u32,
    right: u32,
}

const LEAF: usize = 16;
const NONE: u32 = u32::MAX;

impl<'a> KdTree<'a> {
    fn new(x: &'a Matrix) -> Self {
        let mut t = KdTree {
            x,
            idx: (0..x.n as u32).collect(),
            nodes: Vec::new(),
        };
        if x.n > 0 {
            t.build(0, x.n);
        }
        t
    }

    fn build(&mut self, lo: usize, hi: usize) -> u32 {
        let id = self.nodes.len() as u32;
        self.nodes.push(KdNode {
            lo: lo as u32,
            hi: hi as u32,
            dim: 0,
            split: 0.0,
            left: NONE,
            right: NONE,
        });
        if hi - lo <= LEAF {
            return id;
        }
        // Split on the widest dimension at the median.
        let p = self.x.p;
        let mut best = (0usize, -1.0f32);
        for dim in 0..p {
            let (mut mn, mut mx) = (f32::INFINITY, f32::NEG_INFINITY);
            for &r in &self.idx[lo..hi] {
                let v = self.x.data[r as usize * p + dim];
                mn = mn.min(v);
                mx = mx.max(v);
            }
            if mx - mn > best.1 {
                best = (dim, mx - mn);
            }
        }
        let dim = best.0;
        let mid = (lo + hi) / 2;
        let x = self.x;
        self.idx[lo..hi].select_nth_unstable_by(mid - lo, |a, b| {
            x.data[*a as usize * p + dim].total_cmp(&x.data[*b as usize * p + dim])
        });
        let split = x.data[self.idx[mid] as usize * p + dim];
        let left = self.build(lo, mid);
        let right = self.build(mid, hi);
        let n = &mut self.nodes[id as usize];
        n.dim = dim as u16;
        n.split = split;
        n.left = left;
        n.right = right;
        id
    }

    /// The `k` nearest rows to `q` (excluding row `skip`), as (squared
    /// distance, row), nearest first.
    fn knn(&self, q: &[f32], k: usize, skip: Option<usize>) -> Vec<(f32, u32)> {
        let mut heap: Vec<(f32, u32)> = Vec::with_capacity(k + 1);
        if !self.nodes.is_empty() {
            self.search(0, q, k, skip, &mut heap);
        }
        heap.sort_by(|a, b| a.0.total_cmp(&b.0));
        heap
    }

    fn search(
        &self,
        node: u32,
        q: &[f32],
        k: usize,
        skip: Option<usize>,
        heap: &mut Vec<(f32, u32)>,
    ) {
        let n = &self.nodes[node as usize];
        if n.left == NONE {
            let p = self.x.p;
            for &r in &self.idx[n.lo as usize..n.hi as usize] {
                if Some(r as usize) == skip {
                    continue;
                }
                let row = &self.x.data[r as usize * p..(r as usize + 1) * p];
                let d: f32 = row.iter().zip(q).map(|(a, b)| (a - b) * (a - b)).sum();
                if heap.len() < k {
                    heap.push((d, r));
                    if heap.len() == k {
                        heap.sort_by(|a, b| b.0.total_cmp(&a.0));
                    }
                } else if d < heap[0].0 {
                    // heap[0] is the farthest; keep the list sorted
                    // farthest first.
                    heap[0] = (d, r);
                    let mut j = 0;
                    while j + 1 < heap.len() && heap[j].0 < heap[j + 1].0 {
                        heap.swap(j, j + 1);
                        j += 1;
                    }
                }
            }
            return;
        }
        let diff = q[n.dim as usize] - n.split;
        let (near, far) = if diff < 0.0 {
            (n.left, n.right)
        } else {
            (n.right, n.left)
        };
        self.search(near, q, k, skip, heap);
        if heap.len() < k || diff * diff < heap[0].0 {
            self.search(far, q, k, skip, heap);
        }
    }
}

// ---- UMAP ----

/// UMAP parameters. Defaults follow umap-learn's.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UmapParams {
    pub n_neighbors: usize,
    pub min_dist: f64,
    pub spread: f64,
    /// Optimisation epochs; 0 picks 500 for small sets and 200 for large.
    pub n_epochs: usize,
    pub learning_rate: f64,
    pub negative_sample_rate: usize,
    pub seed: u64,
    /// Fit on at most this many cells; the rest are placed among their
    /// nearest fitted neighbours.
    pub sample: usize,
    /// Reduce the input to this many principal components first (the
    /// neighbour search works on them).
    pub pca_dims: usize,
}

impl Default for UmapParams {
    fn default() -> Self {
        UmapParams {
            n_neighbors: 15,
            min_dist: 0.1,
            spread: 1.0,
            n_epochs: 0,
            learning_rate: 1.0,
            negative_sample_rate: 5,
            seed: 42,
            sample: 20_000,
            pca_dims: 10,
        }
    }
}

/// Fit `a` and `b` of UMAP's output kernel `1 / (1 + a d^(2b))` to the
/// curve set by `min_dist` and `spread`, as umap-learn's `find_ab_params`
/// does, by least squares.
pub fn find_ab(min_dist: f64, spread: f64) -> (f64, f64) {
    let xs: Vec<f64> = (1..300).map(|i| i as f64 * spread * 3.0 / 300.0).collect();
    let ys: Vec<f64> = xs
        .iter()
        .map(|&x| {
            if x < min_dist {
                1.0
            } else {
                (-(x - min_dist) / spread).exp()
            }
        })
        .collect();
    let err = |a: f64, b: f64| -> f64 {
        xs.iter()
            .zip(&ys)
            .map(|(&x, &y)| (1.0 / (1.0 + a * x.powf(2.0 * b)) - y).powi(2))
            .sum()
    };
    // Coarse grid, then refine around the best point.
    let mut best = (1.0, 1.0, f64::INFINITY);
    for ia in 0..60 {
        let a = 0.1 * (1.08f64).powi(ia);
        for ib in 0..60 {
            let b = 0.3 + ib as f64 * 0.03;
            let e = err(a, b);
            if e < best.2 {
                best = (a, b, e);
            }
        }
    }
    let (mut a, mut b, mut e) = best;
    let (mut da, mut db) = (a * 0.05, 0.015);
    for _ in 0..60 {
        let mut moved = false;
        for (na, nb) in [(a + da, b), (a - da, b), (a, b + db), (a, b - db)] {
            if na > 0.0 && nb > 0.0 {
                let ne = err(na, nb);
                if ne < e {
                    (a, b, e) = (na, nb, ne);
                    moved = true;
                }
            }
        }
        if !moved {
            da /= 2.0;
            db /= 2.0;
        }
    }
    (a, b)
}

/// UMAP of the rows of `x` into 2 dimensions (McInnes, Healy and Melville
/// 2018), written from the paper and umap-learn's defaults:
///
/// 1. Reduce to `pca_dims` principal components; this is also the
///    initialisation (umap-learn's default is spectral).
/// 2. Fit on a random sample of at most `sample` rows: exact k nearest
///    neighbours by k-d tree, the fuzzy simplicial set (per-point `rho` and
///    `sigma`, symmetrised by fuzzy union), and stochastic gradient descent
///    with negative sampling.
/// 3. Place every other row at the membership-weighted mean of its nearest
///    fitted neighbours, without further optimisation.
///
/// Single-threaded and deterministic for a given seed.
pub fn umap(x: &Matrix, params: &UmapParams) -> Result<Matrix, String> {
    let n = x.n;
    let k = params.n_neighbors.max(2);
    if n < k + 2 {
        return Err(format!(
            "UMAP needs more than {} cells; there are {n}",
            k + 1
        ));
    }
    // 1. PCA reduction.
    let dims = params.pca_dims.clamp(2, x.p.max(2)).min(x.p);
    let (red, _) = if x.p > dims {
        pca(x, dims)
    } else {
        (x.clone(), Vec::new())
    };
    let mut rng = Rng::new(params.seed);

    // 2. Sample.
    let m = params.sample.clamp(k + 2, n);
    let sample: Vec<usize> = if m >= n {
        (0..n).collect()
    } else {
        // Partial Fisher-Yates.
        let mut all: Vec<usize> = (0..n).collect();
        for i in 0..m {
            let j = i + rng.below(n - i);
            all.swap(i, j);
        }
        let mut s = all[..m].to_vec();
        s.sort_unstable();
        s
    };
    let sx = Matrix {
        n: m,
        p: red.p,
        data: sample.iter().flat_map(|&i| red.row(i).to_vec()).collect(),
    };
    let tree = KdTree::new(&sx);
    let mut knn_idx = vec![0u32; m * k];
    let mut knn_dist = vec![0f32; m * k];
    for i in 0..m {
        let nb = tree.knn(sx.row(i), k, Some(i));
        for (j, (d2, r)) in nb.into_iter().enumerate() {
            knn_idx[i * k + j] = r;
            knn_dist[i * k + j] = d2.sqrt();
        }
    }

    // Fuzzy simplicial set.
    let target = (k as f64).log2();
    let mut graph: BTreeMap<(u32, u32), f64> = BTreeMap::new();
    for i in 0..m {
        let d = &knn_dist[i * k..(i + 1) * k];
        let rho = f64::from(d.iter().copied().find(|v| *v > 0.0).unwrap_or(0.0));
        let sigma = smooth_sigma(d, rho, target);
        for j in 0..k {
            let w = (-(f64::from(d[j]) - rho).max(0.0) / sigma).exp();
            let a = i as u32;
            let b = knn_idx[i * k + j];
            if a == b {
                continue;
            }
            let key = (a.min(b), a.max(b));
            let e = graph.entry(key).or_insert(0.0);
            // Fuzzy union: a + b - a b.
            *e = *e + w - *e * w;
        }
    }
    let edges: Vec<(u32, u32, f64)> = graph.into_iter().map(|((a, b), w)| (a, b, w)).collect();
    if edges.is_empty() {
        return Err("UMAP found no neighbours".into());
    }

    // Initialisation: the first two principal components, scaled to 10.
    let mut y = vec![0f32; m * 2];
    {
        let (init, _) = pca(&sx, 2);
        let mut ext = 0.0f32;
        for v in &init.data {
            ext = ext.max(v.abs());
        }
        let s = if ext > 0.0 { 10.0 / ext } else { 1.0 };
        for i in 0..m {
            y[i * 2] = init.data[i * init.p] * s + (rng.unit() as f32 - 0.5) * 1e-4;
            y[i * 2 + 1] = if init.p > 1 {
                init.data[i * init.p + 1] * s
            } else {
                0.0
            } + (rng.unit() as f32 - 0.5) * 1e-4;
        }
    }

    // SGD.
    let (a, b) = find_ab(params.min_dist, params.spread);
    let epochs = if params.n_epochs > 0 {
        params.n_epochs
    } else if m <= 10_000 {
        500
    } else {
        200
    };
    let wmax = edges.iter().map(|e| e.2).fold(0.0, f64::max);
    // Edges with weight below wmax / epochs would never be sampled.
    let eps: Vec<f64> = edges
        .iter()
        .map(|e| {
            let r = e.2 / wmax * epochs as f64;
            if r > 0.0 { epochs as f64 / r } else { -1.0 }
        })
        .collect();
    let neg_rate = params.negative_sample_rate.max(1) as f64;
    let eps_neg: Vec<f64> = eps.iter().map(|e| e / neg_rate).collect();
    let mut next = eps.clone();
    let mut next_neg = eps_neg.clone();
    let clip = |v: f64| v.clamp(-4.0, 4.0);
    for epoch in 0..epochs {
        let now = epoch as f64;
        let alpha = params.learning_rate * (1.0 - now / epochs as f64);
        for (e, &(i, j, _)) in edges.iter().enumerate() {
            if eps[e] <= 0.0 || next[e] > now {
                continue;
            }
            let n_neg = ((now - next_neg[e]) / eps_neg[e]).max(0.0) as usize;
            // The graph lists each undirected edge once; umap-learn's
            // symmetric matrix holds it in both directions.
            for (from, to) in [(i as usize, j as usize), (j as usize, i as usize)] {
                let (dx, dy) = (
                    f64::from(y[from * 2] - y[to * 2]),
                    f64::from(y[from * 2 + 1] - y[to * 2 + 1]),
                );
                let d2 = dx * dx + dy * dy;
                if d2 > 0.0 {
                    let g = -2.0 * a * b * d2.powf(b - 1.0) / (a * d2.powf(b) + 1.0);
                    let (gx, gy) = (clip(g * dx) * alpha, clip(g * dy) * alpha);
                    y[from * 2] += gx as f32;
                    y[from * 2 + 1] += gy as f32;
                    y[to * 2] -= gx as f32;
                    y[to * 2 + 1] -= gy as f32;
                }
                for _ in 0..n_neg {
                    let o = rng.below(m);
                    if o == from {
                        continue;
                    }
                    let (dx, dy) = (
                        f64::from(y[from * 2] - y[o * 2]),
                        f64::from(y[from * 2 + 1] - y[o * 2 + 1]),
                    );
                    let d2 = dx * dx + dy * dy;
                    let (gx, gy) = if d2 > 0.0 {
                        let g = 2.0 * b / ((0.001 + d2) * (a * d2.powf(b) + 1.0));
                        (clip(g * dx), clip(g * dy))
                    } else {
                        (4.0, 4.0)
                    };
                    y[from * 2] += (gx * alpha) as f32;
                    y[from * 2 + 1] += (gy * alpha) as f32;
                }
            }
            next[e] += eps[e];
            next_neg[e] += n_neg as f64 * eps_neg[e];
        }
    }

    // 3. Place everything.
    let mut out = vec![f32::NAN; n * 2];
    for (s, &i) in sample.iter().enumerate() {
        out[i * 2] = y[s * 2];
        out[i * 2 + 1] = y[s * 2 + 1];
    }
    if m < n {
        let mut in_sample = vec![false; n];
        for &i in &sample {
            in_sample[i] = true;
        }
        for i in (0..n).filter(|&i| !in_sample[i]) {
            let nb = tree.knn(red.row(i), k, None);
            let d: Vec<f32> = nb.iter().map(|(d2, _)| d2.sqrt()).collect();
            let rho = f64::from(d.iter().copied().find(|v| *v > 0.0).unwrap_or(0.0));
            let sigma = smooth_sigma(&d, rho, target);
            let (mut sx_, mut sy_, mut sw) = (0f64, 0f64, 0f64);
            for (j, (_, r)) in nb.iter().enumerate() {
                let w = (-(f64::from(d[j]) - rho).max(0.0) / sigma).exp();
                sx_ += w * f64::from(y[*r as usize * 2]);
                sy_ += w * f64::from(y[*r as usize * 2 + 1]);
                sw += w;
            }
            if sw > 0.0 {
                out[i * 2] = (sx_ / sw) as f32;
                out[i * 2 + 1] = (sy_ / sw) as f32;
            }
        }
    }
    Ok(Matrix { n, p: 2, data: out })
}

/// The `sigma` for which the memberships of a point's neighbours sum to
/// `target` (log2 k), by bisection, as umap-learn's `smooth_knn_dist`.
fn smooth_sigma(d: &[f32], rho: f64, target: f64) -> f64 {
    let (mut lo, mut hi, mut mid) = (0.0f64, f64::INFINITY, 1.0f64);
    for _ in 0..64 {
        let s: f64 = d
            .iter()
            .map(|&v| (-(f64::from(v) - rho).max(0.0) / mid).exp())
            .sum();
        if (s - target).abs() < 1e-5 {
            break;
        }
        if s > target {
            hi = mid;
            mid = (lo + hi) / 2.0;
        } else {
            lo = mid;
            mid = if hi.is_infinite() {
                mid * 2.0
            } else {
                (lo + hi) / 2.0
            };
        }
    }
    let mean: f64 = d.iter().map(|&v| f64::from(v)).sum::<f64>() / d.len().max(1) as f64;
    // umap-learn's floor: never smaller than a thousandth of the mean
    // distance.
    mid.max(1e-3 * mean).max(1e-12)
}

/// An embedding to compute, possibly on a worker thread: the input
/// matrix and what to do with the result.
#[derive(Debug, Clone)]
pub struct EmbeddingJob {
    /// `umap` or `pca`.
    pub method: String,
    pub x: Matrix,
    pub umap: UmapParams,
    /// Detection ids, one per row of `x`, so the result lands on the right
    /// cells even if detections change meanwhile.
    pub ids: Vec<u64>,
    pub inputs: Vec<String>,
    /// Open a scatter of the result.
    pub plot: bool,
}

impl EmbeddingJob {
    /// The output column names.
    pub fn columns(&self) -> [&'static str; 2] {
        if self.method == "pca" {
            ["PC 1", "PC 2"]
        } else {
            ["UMAP 1", "UMAP 2"]
        }
    }

    /// Compute it: the 2D coordinates and the parameters to record.
    pub fn run(&self) -> Result<(Matrix, Value), String> {
        match self.method.as_str() {
            "pca" => {
                let (y, explained) = pca(&self.x, 2);
                Ok((y, json!({"explained_variance": explained})))
            }
            "umap" => Ok((umap(&self.x, &self.umap)?, json!(self.umap))),
            o => Err(format!("method {o:?}: use umap or pca")),
        }
    }
}

// ---- plots and views (view state, not saved) ----

/// What a plot in the Explore panel shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PlotKind {
    Histogram,
    Scatter,
    Heatmap,
}

impl PlotKind {
    pub fn parse(s: &str) -> Result<PlotKind, String> {
        match s {
            "histogram" | "hist" => Ok(PlotKind::Histogram),
            "scatter" => Ok(PlotKind::Scatter),
            "heatmap" => Ok(PlotKind::Heatmap),
            _ => Err(format!(
                "unknown plot kind {s:?}: use histogram, scatter or heatmap"
            )),
        }
    }
}

/// One plot in the Explore panel.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlotSpec {
    pub id: u32,
    pub kind: PlotKind,
    /// Histogram: the measurement. Scatter: the horizontal axis.
    #[serde(default)]
    pub x: Option<String>,
    /// Scatter: the vertical axis.
    #[serde(default)]
    pub y: Option<String>,
    /// Heatmap: the measurements (columns); empty means every mean.
    #[serde(default)]
    pub columns: Vec<String>,
    /// Log scale on the counts (histogram) or density (scatter).
    #[serde(default)]
    pub log: bool,
}

/// A density map layer on the slide.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DensityLayer {
    pub id: u32,
    pub name: String,
    /// The cells counted.
    pub cells: CellQuery,
    /// For percent positive: the positive cells.
    pub positive: Option<CellQuery>,
    pub radius_um: f64,
    pub measure: DensityMeasure,
    pub opacity: f32,
    pub visible: bool,
    #[serde(skip)]
    pub map: DensityMap,
}

/// Explore view state for one open slide: the plots and density layers.
/// The selection itself lives in [`Detections`], so commands and every view
/// share it.
#[derive(Debug, Clone, Default)]
pub struct ExploreState {
    pub plots: Vec<PlotSpec>,
    pub densities: Vec<DensityLayer>,
    next_id: u32,
    /// Bumped on every change, so the UI rebuilds cached drawings.
    pub generation: u64,
}

impl ExploreState {
    pub fn next_id(&mut self) -> u32 {
        self.next_id += 1;
        self.generation += 1;
        self.next_id
    }

    pub fn json(&self) -> Value {
        json!({
            "plots": self.plots,
            "densities": self.densities.iter().map(|l| {
                let mut v = json!(l);
                v["map"] = json!({
                    "width": l.map.width, "height": l.map.height, "pixel": l.map.pixel,
                    "max": l.map.max, "units": l.map.units, "peak": l.map.peak(),
                });
                v
            }).collect::<Vec<_>>(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detection::Detection;

    /// Cells on a grid; column "a" = x, "b" = y, "c" = 1 for the left half.
    fn grid(n: usize) -> Detections {
        let mut d = Detections::new();
        let cols = vec!["a".to_string(), "b".to_string(), "c".to_string()];
        let mut rows = Vec::new();
        for gy in 0..n {
            for gx in 0..n {
                let (x, y) = (gx as f32 * 20.0 + 10.0, gy as f32 * 20.0 + 10.0);
                let ring = vec![
                    [x - 4.0, y - 4.0],
                    [x + 4.0, y - 4.0],
                    [x + 4.0, y + 4.0],
                    [x - 4.0, y + 4.0],
                ];
                let class = if gx < n / 2 { Some("L".into()) } else { None };
                rows.push((
                    Detection {
                        nucleus: ring,
                        class,
                        ..Default::default()
                    },
                    vec![x, y, if gx < n / 2 { 1.0 } else { 0.0 }],
                ));
            }
        }
        d.append(&cols, rows);
        d
    }

    #[test]
    fn cell_sets_combine() {
        let mut a = CellSet::from_indices(130, [1, 5, 64, 129]);
        assert_eq!(a.count(), 4);
        assert!(a.contains(129) && !a.contains(128) && !a.contains(500));
        let b = CellSet::from_indices(130, [5, 6, 129]);
        let mut u = a.clone();
        u.apply(&b, SetOp::Add);
        assert_eq!(u.iter().collect::<Vec<_>>(), vec![1, 5, 6, 64, 129]);
        let mut i = a.clone();
        i.apply(&b, SetOp::Intersect);
        assert_eq!(i.iter().collect::<Vec<_>>(), vec![5, 129]);
        a.apply(&b, SetOp::Remove);
        assert_eq!(a.iter().collect::<Vec<_>>(), vec![1, 64]);
        assert_eq!(a.complement().count(), 128);
        assert_eq!(CellSet::full(130).count(), 130);
        assert_eq!(CellSet::full(130).complement().count(), 0);
        let mut g = CellSet::new(3);
        g.insert(70);
        assert_eq!((g.len(), g.count()), (71, 1));
    }

    #[test]
    fn queries_pick_the_right_cells() {
        let d = grid(10);
        let none: &[Population] = &[];
        let q = CellQuery::Range {
            column: "a".into(),
            min: Some(50.0),
            max: Some(90.0),
        };
        assert_eq!(q.eval(&d, none).unwrap().count(), 3 * 10);
        let q = CellQuery::Class { class: "L".into() };
        assert_eq!(q.eval(&d, none).unwrap().count(), 50);
        let q = CellQuery::Class { class: "".into() };
        assert_eq!(q.eval(&d, none).unwrap().count(), 50);
        let q = CellQuery::Rect {
            rect: [0.0, 0.0, 41.0, 41.0],
        };
        assert_eq!(q.eval(&d, none).unwrap().count(), 4);
        let q = CellQuery::Circle {
            center: [10.0, 10.0],
            radius: 21.0,
        };
        assert_eq!(q.eval(&d, none).unwrap().count(), 3);
        // Triangle over the top-left corner.
        let q = CellQuery::Polygon {
            points: vec![[0.0, 0.0], [65.0, 0.0], [0.0, 65.0]],
        };
        assert_eq!(q.eval(&d, none).unwrap().count(), 6);
        // A lasso in measurement space is the same as in slide space here.
        let q = CellQuery::Lasso {
            x: "a".into(),
            y: "b".into(),
            points: vec![[0.0, 0.0], [65.0, 0.0], [0.0, 65.0]],
        };
        assert_eq!(q.eval(&d, none).unwrap().count(), 6);
        let q = CellQuery::And {
            of: vec![
                CellQuery::Class { class: "L".into() },
                CellQuery::Range {
                    column: "b".into(),
                    min: None,
                    max: Some(30.0),
                },
            ],
        };
        assert_eq!(q.eval(&d, none).unwrap().count(), 10);
        let q = CellQuery::Not {
            of: Box::new(CellQuery::Class { class: "L".into() }),
        };
        assert_eq!(q.eval(&d, none).unwrap().count(), 50);
        let pop = Population::from_set(
            "p".into(),
            [1, 2, 3],
            &d,
            &CellSet::from_indices(100, [3, 4]),
        );
        let q = CellQuery::Population { name: "p".into() };
        assert_eq!(q.eval(&d, &[pop]).unwrap().count(), 2);
        assert!(q.eval(&d, none).is_err());
        assert!(
            CellQuery::Range {
                column: "zz".into(),
                min: None,
                max: None
            }
            .eval(&d, none)
            .is_err()
        );
        // JSON form.
        let q: CellQuery =
            serde_json::from_value(json!({"kind": "range", "column": "a", "min": 100})).unwrap();
        assert_eq!(q.eval(&d, none).unwrap().count(), 50);
    }

    #[test]
    fn statistics_of_a_scope() {
        let d = grid(10);
        let all = CellSet::full(d.len());
        let s = column_stats(&d, &all, 0);
        assert_eq!(s.count, 100);
        assert!((s.mean - 100.0).abs() < 1e-9);
        assert!((s.median - 100.0).abs() < 1e-9);
        assert_eq!((s.min, s.max), (10.0, 190.0));
        let v = summarize(&d, &all, &[2], true);
        assert_eq!(v["cells"], 100);
        assert_eq!(v["classes"]["L"], 50);
        assert_eq!(v["by_class"]["L"][0]["mean"], 1.0);
        assert_eq!(v["by_class"][""][0]["mean"], 0.0);
        let left = CellQuery::Class { class: "L".into() }
            .eval(&d, &[])
            .unwrap();
        let h = histogram(&d, &all, Some(&left), 0, 10, Some((0.0, 200.0)));
        assert_eq!(h.counts, vec![10; 10]);
        assert_eq!(h.highlighted, vec![10, 10, 10, 10, 10, 0, 0, 0, 0, 0]);
        let m = class_means(&d, &all, &[2]);
        assert_eq!(m["classes"], json!(["", "L"]));
        assert_eq!(m["means"], json!([[0.0], [1.0]]));
        assert_eq!(m["z"], json!([[-1.0], [1.0]]));
        let (b, hl) = bin2d(
            &d,
            &all,
            Some(&left),
            0,
            1,
            (0.0, 200.0),
            (0.0, 200.0),
            2,
            2,
        );
        assert_eq!(b, vec![25, 25, 25, 25]);
        assert_eq!(hl, vec![25, 0, 25, 0]);
    }

    #[test]
    fn density_maps_count_and_percent() {
        let d = grid(20); // 400 cells on 400 x 400 px, one per 20 x 20.
        let all = CellSet::full(d.len());
        let m = density_map(
            &d,
            &all,
            None,
            [400.0, 400.0],
            40.0,
            DensityMeasure::Count,
            Some(0.5),
        )
        .unwrap();
        // One cell per 10 x 10 um = 10,000 cells/mm²; check the middle,
        // away from the edges.
        let v = m.value_at(200.0, 200.0);
        assert!((v - 10_000.0).abs() / 10_000.0 < 0.1, "{v}");
        let left = CellQuery::Class { class: "L".into() }
            .eval(&d, &[])
            .unwrap();
        let p = density_map(
            &d,
            &all,
            Some(&left),
            [400.0, 400.0],
            20.0,
            DensityMeasure::PercentPositive,
            None,
        )
        .unwrap();
        assert!(p.value_at(50.0, 200.0) > 95.0);
        assert!(p.value_at(350.0, 200.0) < 5.0);
        assert!(p.peak().unwrap()[0] < 200.0);
    }

    /// Two clusters far apart in 5 dimensions.
    fn clusters(n: usize) -> (Detections, Vec<bool>) {
        let mut d = Detections::new();
        let cols: Vec<String> = (0..5).map(|i| format!("m{i}")).collect();
        let mut rng = Rng::new(7);
        let mut rows = Vec::new();
        let mut truth = Vec::new();
        for i in 0..n {
            let a = i % 2 == 0;
            let v: Vec<f32> = (0..5)
                .map(|j| {
                    let c = if a == (j % 2 == 0) { 5.0 } else { 0.0 };
                    c + rng.unit() as f32
                })
                .collect();
            let x = (i % 50) as f32 * 10.0;
            let y = (i / 50) as f32 * 10.0;
            rows.push((
                Detection {
                    nucleus: vec![[x, y], [x + 2.0, y], [x + 2.0, y + 2.0]],
                    ..Default::default()
                },
                v,
            ));
            truth.push(a);
        }
        d.append(&cols, rows);
        (d, truth)
    }

    #[test]
    fn pca_finds_the_main_axis() {
        let (d, truth) = clusters(400);
        let rows: Vec<usize> = (0..d.len()).collect();
        let x = standardized(&d, &rows, &[0, 1, 2, 3, 4]);
        let (y, explained) = pca(&x, 2);
        assert!(explained[0] > 0.8, "{explained:?}");
        // PC1 separates the clusters.
        let side0 = y.data[0] > 0.0;
        for (i, &a) in truth.iter().enumerate() {
            assert_eq!(y.data[i * 2] > 0.0, side0 == (a == truth[0]), "row {i}");
        }
    }

    #[test]
    fn umap_separates_clusters_and_is_deterministic() {
        let (d, truth) = clusters(600);
        let rows: Vec<usize> = (0..d.len()).collect();
        let x = standardized(&d, &rows, &[0, 1, 2, 3, 4]);
        let p = UmapParams {
            n_epochs: 100,
            sample: 400,
            ..Default::default()
        };
        let y = umap(&x, &p).unwrap();
        assert!(y.data.iter().all(|v| v.is_finite()));
        // Cluster centres are far apart compared with the spread inside.
        let centre = |want: bool| {
            let pts: Vec<(f32, f32)> = (0..y.n)
                .filter(|&i| truth[i] == want)
                .map(|i| (y.data[i * 2], y.data[i * 2 + 1]))
                .collect();
            let n = pts.len() as f32;
            let c = (
                pts.iter().map(|p| p.0).sum::<f32>() / n,
                pts.iter().map(|p| p.1).sum::<f32>() / n,
            );
            let spread = (pts
                .iter()
                .map(|p| (p.0 - c.0).powi(2) + (p.1 - c.1).powi(2))
                .sum::<f32>()
                / n)
                .sqrt();
            (c, spread)
        };
        let (c0, s0) = centre(false);
        let (c1, s1) = centre(true);
        let gap = ((c0.0 - c1.0).powi(2) + (c0.1 - c1.1).powi(2)).sqrt();
        assert!(gap > 2.0 * (s0 + s1), "gap {gap}, spreads {s0} {s1}");
        let y2 = umap(&x, &p).unwrap();
        assert_eq!(y.data, y2.data);
    }

    #[test]
    fn ab_matches_umap_learn() {
        // umap-learn: min_dist 0.1, spread 1 -> a 1.577, b 0.895.
        let (a, b) = find_ab(0.1, 1.0);
        assert!((a - 1.577).abs() < 0.05, "{a}");
        assert!((b - 0.895).abs() < 0.02, "{b}");
    }

    #[test]
    fn kd_tree_matches_brute_force() {
        let mut rng = Rng::new(3);
        let x = Matrix {
            n: 500,
            p: 4,
            data: (0..2000).map(|_| rng.unit() as f32).collect(),
        };
        let t = KdTree::new(&x);
        for q in [0usize, 17, 250, 499] {
            let got: Vec<u32> = t.knn(x.row(q), 7, Some(q)).iter().map(|p| p.1).collect();
            let mut all: Vec<(f32, u32)> = (0..500)
                .filter(|&i| i != q)
                .map(|i| {
                    let d: f32 = x
                        .row(i)
                        .iter()
                        .zip(x.row(q))
                        .map(|(a, b)| (a - b) * (a - b))
                        .sum();
                    (d, i as u32)
                })
                .collect();
            all.sort_by(|a, b| a.0.total_cmp(&b.0));
            let want: Vec<u32> = all[..7].iter().map(|p| p.1).collect();
            assert_eq!(got, want);
        }
    }

    #[test]
    fn populations_and_embeddings_are_saved_with_the_detections() {
        let mut d = grid(4);
        let set = CellSet::from_indices(d.len(), [1, 2]);
        let mut p = Population::from_set("two".into(), [9, 8, 7], &d, &set);
        p.query = Some(CellQuery::Ids { ids: p.ids.clone() });
        d.explore.put_population(p);
        d.explore.put_embedding(EmbeddingInfo {
            columns: vec!["UMAP 1".into(), "UMAP 2".into()],
            method: "umap".into(),
            inputs: vec!["a".into()],
            params: json!({"seed": 1}),
            created: None,
        });
        d.set_cell_selection(set.clone());
        let back = Detections::decode(&d.encode()).unwrap();
        assert_eq!(back.explore, d.explore);
        // The selection is not saved.
        assert!(back.cell_selection().is_empty());
        let q = CellQuery::Population { name: "two".into() };
        assert_eq!(q.eval(&back, &back.explore.populations).unwrap(), set);
    }

    /// The Phase 8 gate on a million cells: a scatter lasso and a lens
    /// scope. Run with `cargo test -p patina-core --release -- --ignored
    /// million --nocapture`.
    #[test]
    #[ignore = "speed check; run in release"]
    fn million_cells_lasso_and_lens_scope_speed() {
        let n = 1000;
        let mut d = Detections::new();
        let cols = vec!["x".to_string(), "y".to_string()];
        let mut rng = Rng::new(1);
        let rows: Vec<_> = (0..n * n)
            .map(|k| {
                let (x, y) = ((k % n) as f32 * 20.0, (k / n) as f32 * 20.0);
                (
                    Detection {
                        nucleus: vec![[x, y], [x + 6.0, y], [x + 6.0, y + 6.0], [x, y + 6.0]],
                        ..Default::default()
                    },
                    vec![rng.unit() as f32, rng.unit() as f32],
                )
            })
            .collect();
        d.append(&cols, rows);
        let lasso = CellQuery::Lasso {
            x: "x".into(),
            y: "y".into(),
            points: (0..64)
                .map(|i| {
                    let t = i as f64 / 64.0 * std::f64::consts::TAU;
                    [0.5 + 0.3 * t.cos(), 0.5 + 0.3 * t.sin()]
                })
                .collect(),
        };
        let t = std::time::Instant::now();
        let set = lasso.eval(&d, &[]).unwrap();
        d.set_cell_selection(set);
        let lasso_ms = t.elapsed().as_secs_f64() * 1000.0;
        let lens = CellQuery::Circle {
            center: [10_000.0, 10_000.0],
            radius: 1_000.0,
        };
        let t = std::time::Instant::now();
        let s = lens.eval(&d, &[]).unwrap();
        let v = summarize(&d, &s, &[0, 1], false);
        let lens_ms = t.elapsed().as_secs_f64() * 1000.0;
        eprintln!(
            "1M cells: lasso {lasso_ms:.1} ms ({} selected), lens scope + summary {lens_ms:.1} ms ({} cells)",
            d.cell_selection().count(),
            v["cells"]
        );
        assert!(lasso_ms < 1000.0 && lens_ms < 1000.0);
    }

    /// UMAP time on 200,000 cells with 12 measurements (fit on 20,000).
    #[test]
    #[ignore = "speed check; run in release"]
    fn umap_speed_on_200k_cells() {
        let mut rng = Rng::new(5);
        let (n, p) = (200_000, 12);
        let data: Vec<f32> = (0..n * p)
            .map(|k| {
                let cluster = (k / p) % 4;
                let j = k % p;
                (if j % 4 == cluster { 4.0 } else { 0.0 }) + rng.unit() as f32
            })
            .collect();
        let x = Matrix { n, p, data };
        let t = std::time::Instant::now();
        let y = umap(&x, &UmapParams::default()).unwrap();
        eprintln!(
            "UMAP of {n} cells x {p}: {:.1} s",
            t.elapsed().as_secs_f64()
        );
        assert!(y.data.iter().all(|v| v.is_finite()));
    }
}
