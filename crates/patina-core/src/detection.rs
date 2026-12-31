//! Detections: the many small objects an analysis finds, such as nuclei
//! and cells, each with a row of measurements.
//!
//! QuPath keeps detections apart from annotations because there can be a
//! million of them on one slide. Patina does the same: [`Detections`] holds
//! compact outlines (`f32` level-0 pixels), a measurement table with one
//! column per measurement, and a grid index so the viewer can find the ones
//! on screen without scanning them all. They are not part of the annotation
//! undo history; an analysis run replaces the detections inside its region
//! as one step, and running again or "Clear detections" undoes it.
//!
//! A detection is a *cell* when it has a cell outline as well as a nucleus
//! outline (as QuPath's cell objects), otherwise a plain detection. Both
//! export to QuPath-compatible GeoJSON (`objectType` `cell` or `detection`,
//! with `nucleusGeometry` and a `measurements` object) and to CSV with
//! QuPath's column layout.

use std::collections::{BTreeMap, HashMap};
use std::io::{self, Read, Write};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::annotation::{PathClass, UNCLASSIFIED_COLOR};

/// A closed outline in level-0 slide pixels. The last point is not repeated.
pub type Ring = Vec<[f32; 2]>;

/// One detected object.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Detection {
    /// Unique within its [`Detections`].
    pub id: u64,
    /// The nucleus (or the whole object for plain detections).
    pub nucleus: Ring,
    /// The cell boundary; empty for plain detections.
    pub cell: Ring,
    /// Name of a [`PathClass`].
    pub class: Option<String>,
    /// Id of the annotation the object was detected inside.
    pub parent: Option<String>,
}

impl Detection {
    pub fn is_cell(&self) -> bool {
        self.cell.len() >= 3
    }

    /// The outer outline: the cell if there is one, else the nucleus.
    pub fn outline(&self) -> &Ring {
        if self.is_cell() {
            &self.cell
        } else {
            &self.nucleus
        }
    }

    /// QuPath's object type name.
    pub fn object_type(&self) -> &'static str {
        if self.is_cell() { "cell" } else { "detection" }
    }
}

/// Area of a ring (shoelace), in square pixels.
pub fn ring_area(r: &[[f32; 2]]) -> f64 {
    let n = r.len();
    if n < 3 {
        return 0.0;
    }
    let mut a = 0.0f64;
    for i in 0..n {
        let [x0, y0] = r[i];
        let [x1, y1] = r[(i + 1) % n];
        a += f64::from(x0) * f64::from(y1) - f64::from(x1) * f64::from(y0);
    }
    (a / 2.0).abs()
}

/// Perimeter of a ring, in pixels.
pub fn ring_perimeter(r: &[[f32; 2]]) -> f64 {
    let n = r.len();
    if n < 2 {
        return 0.0;
    }
    (0..n)
        .map(|i| {
            let [x0, y0] = r[i];
            let [x1, y1] = r[(i + 1) % n];
            f64::from(x1 - x0).hypot(f64::from(y1 - y0))
        })
        .sum()
}

/// Area-weighted centroid of a ring; the vertex mean for degenerate rings.
pub fn ring_centroid(r: &[[f32; 2]]) -> [f64; 2] {
    let n = r.len();
    if n == 0 {
        return [0.0, 0.0];
    }
    let (mut cx, mut cy, mut a) = (0.0f64, 0.0f64, 0.0f64);
    let [ox, oy] = [f64::from(r[0][0]), f64::from(r[0][1])];
    for i in 0..n {
        let (x0, y0) = (f64::from(r[i][0]) - ox, f64::from(r[i][1]) - oy);
        let j = (i + 1) % n;
        let (x1, y1) = (f64::from(r[j][0]) - ox, f64::from(r[j][1]) - oy);
        let c = x0 * y1 - x1 * y0;
        a += c;
        cx += (x0 + x1) * c;
        cy += (y0 + y1) * c;
    }
    if a.abs() < 1e-9 {
        let sx: f64 = r.iter().map(|p| f64::from(p[0])).sum();
        let sy: f64 = r.iter().map(|p| f64::from(p[1])).sum();
        return [sx / n as f64, sy / n as f64];
    }
    [ox + cx / (3.0 * a), oy + cy / (3.0 * a)]
}

/// Whether `p` is inside the ring (even-odd rule).
pub fn ring_contains(r: &[[f32; 2]], p: [f32; 2]) -> bool {
    let n = r.len();
    let mut inside = false;
    let mut j = n.wrapping_sub(1);
    for i in 0..n {
        let (a, b) = (r[i], r[j]);
        if (a[1] > p[1]) != (b[1] > p[1])
            && p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0]
        {
            inside = !inside;
        }
        j = i;
    }
    inside
}

fn ring_bounds(r: &[[f32; 2]]) -> [f32; 4] {
    let mut b = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
    for p in r {
        b[0] = b[0].min(p[0]);
        b[1] = b[1].min(p[1]);
        b[2] = b[2].max(p[0]);
        b[3] = b[3].max(p[1]);
    }
    b
}

/// Summary statistics of one measurement column, ignoring missing values.
#[derive(Debug, Clone, PartialEq)]
pub struct ColumnSummary {
    pub name: String,
    pub count: usize,
    pub mean: f64,
    pub std: f64,
    pub min: f64,
    pub max: f64,
}

/// The most bytes of stored detections a server gives out for one slide:
/// under the gigabyte its windows read in one answer.
pub const MOST_SENT: u64 = 999_000_000;

/// Edge of the square cells of the spatial index, in level-0 pixels.
const GRID: f32 = 512.0;

/// The detections of one slide, with their measurement table.
#[derive(Debug, Clone, Default)]
pub struct Detections {
    items: Vec<Detection>,
    centroids: Vec<[f32; 2]>,
    bounds: Vec<[f32; 4]>,
    columns: Vec<String>,
    /// Row-major, `items.len() * columns.len()`; NaN where missing.
    values: Vec<f32>,
    grid: HashMap<(i32, i32), Vec<u32>>,
    /// Largest distance from a centroid to its outline's bounding box.
    reach: f32,
    next_id: u64,
    generation: u64,
    /// The selected detection's index, if any.
    selected: Option<usize>,
    /// How the detections were made (model, parameters, time), as recorded
    /// by the analysis that made them.
    pub runs: Vec<Value>,
    /// Multiplex marker thresholds and phenotype rules last applied to
    /// these detections, saved with them.
    pub gating: Option<crate::multiplex::Gating>,
    /// Saved populations and the record of embeddings (Explore).
    pub explore: crate::explore::ExploreData,
    /// Gene counts of the cells (see [`crate::genes`]). A project keeps
    /// them beside the set, not in it.
    pub(crate) genes: Option<std::sync::Arc<crate::genes::Genes>>,
    /// The cell selection that the slide, the table and the plots share.
    /// Not saved, so changing it does not change the generation.
    cells: crate::explore::CellSet,
    /// Bumped whenever the cell selection changes, so plots redraw.
    cells_rev: u64,
    /// Non-empty class names seen on these detections, kept in stable order
    /// while the slide stays open so classes without an explicit colour keep
    /// distinct, unchanging colours.
    seen_classes: Vec<String>,
}

/// One "classify by one measurement" that still decides the class of some
/// cells: what was measured, the cut-off and how many cells it classified
/// ([`Detections::classified`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ThresholdRule {
    pub measurement: String,
    /// At or above it a cell is `above`, otherwise `below`.
    pub threshold: f32,
    pub above: Option<String>,
    pub below: Option<String>,
    /// The last cell there was: cells found later were not classified.
    up_to: u64,
    /// How many cells it classified `[above, below]`, by the catalog layer
    /// they came with ("" for the slide's other cells).
    pub cells: BTreeMap<String, [usize; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time: Option<String>,
}

impl ThresholdRule {
    /// In words, for the cells of one layer: "Nucleus: Area µm² at or above
    /// 40: 149 Positive; below: 12 Negative". None when it classified none
    /// of them.
    pub fn text(&self, layer: &str) -> Option<String> {
        Some(self.words(*self.cells.get(layer)?))
    }

    /// The same for every cell of the slide, and by whom and when.
    pub fn text_for_all(&self) -> String {
        let sum = |k: usize| self.cells.values().map(|n| n[k]).sum();
        self.words([sum(0), sum(1)]) + &self.signature()
    }

    /// " (by ann on 2026-12-28)", or nothing when no one is recorded.
    pub fn signature(&self) -> String {
        let Some(by) = &self.author else {
            return String::new();
        };
        match self.time.as_deref().and_then(|t| t.get(..10)) {
            Some(day) => format!(" (by {by} on {day})"),
            None => format!(" (by {by})"),
        }
    }

    fn words(&self, [high, low]: [usize; 2]) -> String {
        let name = |c: &Option<String>| c.as_deref().unwrap_or("unclassified").to_owned();
        format!(
            "{} at or above {}: {high} {}; below: {low} {}",
            self.measurement.replace("^2", "²"),
            self.threshold,
            name(&self.above),
            name(&self.below),
        )
    }
}

/// The gates, phenotypes, populations and classes of a slide's detections
/// at one time ([`Detections::marks`]).
#[derive(Debug, Clone, PartialEq)]
pub struct Marks {
    /// The last cell. Ids go up and are used once, so with the number of
    /// cells it says which cells these are.
    last_id: Option<u64>,
    pub gating: Option<crate::multiplex::Gating>,
    pub populations: Vec<crate::explore::Population>,
    pub color_by: Option<crate::genes::ColorBy>,
    /// The measurements the classes came from.
    classified: Vec<ThresholdRule>,
    /// The classes there are, and which one each cell has.
    classes: (Vec<Option<String>>, Vec<u32>),
}

impl Marks {
    /// Whether both are of the same cells, so one can take the other's
    /// place.
    pub fn same_cells(&self, other: &Self) -> bool {
        self.last_id == other.last_id && self.classes.1.len() == other.classes.1.len()
    }
}

impl Detections {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Whether these are tiles, such as a model's scores, and not cells.
    pub fn are_tiles(&self) -> bool {
        self.explore.tiles && !self.is_empty()
    }

    /// Add what another set holds. Only tiles added to tiles, or to an empty
    /// slide, stay tiles.
    pub fn append_set(&mut self, set: &Detections) {
        let tiles = set.are_tiles() && (self.is_empty() || self.are_tiles());
        let rows = (0..set.len()).map(|i| (set.items[i].clone(), set.row(i).to_vec()));
        self.append(set.columns(), rows.collect());
        self.explore.tiles |= tiles;
    }

    pub fn items(&self) -> &[Detection] {
        &self.items
    }

    pub fn get(&self, i: usize) -> Option<&Detection> {
        self.items.get(i)
    }

    /// Index of the detection with this id.
    pub fn index_of(&self, id: u64) -> Option<usize> {
        self.items.iter().position(|d| d.id == id)
    }

    pub fn columns(&self) -> &[String] {
        &self.columns
    }

    pub fn column_index(&self, name: &str) -> Option<usize> {
        self.columns.iter().position(|c| c == name)
    }

    /// Measurement `col` of detection `i`; NaN when missing.
    pub fn value(&self, i: usize, col: usize) -> f32 {
        self.values
            .get(i * self.columns.len() + col)
            .copied()
            .unwrap_or(f32::NAN)
    }

    /// Every measurement of detection `i`, in column order.
    pub fn row(&self, i: usize) -> &[f32] {
        let n = self.columns.len();
        &self.values[i * n..(i + 1) * n]
    }

    pub fn centroid(&self, i: usize) -> [f32; 2] {
        self.centroids[i]
    }

    /// Bounding box `[x0, y0, x1, y1]` of detection `i`'s outline.
    pub fn bounds(&self, i: usize) -> [f32; 4] {
        self.bounds[i]
    }

    /// Bumped on every saved change, so views know when to save.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Non-empty class names seen on these detections, in a stable order
    /// while the slide stays open.
    pub fn seen_classes(&self) -> &[String] {
        &self.seen_classes
    }

    fn remember_class(&mut self, class: Option<&str>) {
        if let Some(c) = class.filter(|c| !c.is_empty())
            && !self.seen_classes.iter().any(|s| s == c)
        {
            self.seen_classes.push(c.to_owned());
        }
    }

    /// Put the classes `before` names first, in that order, so that a set
    /// read again (or swapped in by Undo or a cell-set switch) gives each
    /// class the colour it already had while the slide stays open.
    pub fn keep_class_order(&mut self, before: &[String]) {
        let new = std::mem::replace(&mut self.seen_classes, before.to_vec());
        for c in new {
            self.remember_class(Some(&c));
        }
    }

    pub fn selected(&self) -> Option<usize> {
        self.selected
    }

    /// Select detection `i`. Selection is not saved, so it does not change
    /// the generation.
    pub fn select(&mut self, i: Option<usize>) {
        self.selected = i.filter(|&i| i < self.items.len());
    }

    /// The cell selection shared by every view.
    pub fn cell_selection(&self) -> &crate::explore::CellSet {
        &self.cells
    }

    /// Changes whenever the cell selection does.
    pub fn cell_selection_rev(&self) -> u64 {
        self.cells_rev
    }

    /// Replace the cell selection.
    pub fn set_cell_selection(&mut self, mut set: crate::explore::CellSet) {
        set.resize(self.items.len());
        self.cells = set;
        self.cells_rev += 1;
    }

    /// Add detections with their measurements. `columns` names the values
    /// in each row; unknown names become new columns, and existing columns
    /// a row does not have are NaN. Detections get fresh ids.
    pub fn append(&mut self, columns: &[String], rows: Vec<(Detection, Vec<f32>)>) {
        self.append_each(columns, rows);
    }

    /// [`Self::append`] for rows that are made as they are taken, so that
    /// millions of them are never held twice.
    pub fn append_each(
        &mut self,
        columns: &[String],
        rows: impl IntoIterator<Item = (Detection, Vec<f32>)>,
    ) {
        let map: Vec<usize> = columns
            .iter()
            .map(|c| match self.column_index(c) {
                Some(i) => i,
                None => {
                    self.add_column(c);
                    self.columns.len() - 1
                }
            })
            .collect();
        let n = self.columns.len();
        let before = self.seen_classes.len();
        let rows = rows.into_iter();
        self.reserve(rows.size_hint().0);
        self.explore.tiles = false;
        for (mut d, vals) in rows {
            d.id = self.next_id;
            self.next_id += 1;
            let start = self.values.len();
            self.values.resize(start + n, f32::NAN);
            for (v, &c) in vals.iter().zip(&map) {
                self.values[start + c] = *v;
            }
            self.push_geometry(d);
        }
        self.seen_classes[before..].sort();
        self.generation += 1;
    }

    /// Make room for `more` detections at once. Growing bit by bit holds
    /// the old and the new copy together, which is a gigabyte with millions
    /// of nuclei.
    pub fn reserve(&mut self, more: usize) {
        self.items.reserve(more);
        self.centroids.reserve(more);
        self.bounds.reserve(more);
        self.values.reserve(more * self.columns.len());
    }

    /// Set measurement values of existing detections: `rows` gives a
    /// detection index and its values for `columns`. Unknown column names
    /// become new columns; values not given are left as they were.
    pub fn set_values(&mut self, columns: &[String], rows: &[(usize, Vec<f32>)]) {
        let map: Vec<usize> = columns
            .iter()
            .map(|c| match self.column_index(c) {
                Some(i) => i,
                None => {
                    self.add_column(c);
                    self.columns.len() - 1
                }
            })
            .collect();
        let n = self.columns.len();
        for (i, vals) in rows {
            if *i >= self.items.len() {
                continue;
            }
            for (v, &c) in vals.iter().zip(&map) {
                self.values[i * n + c] = *v;
            }
        }
        self.generation += 1;
    }

    /// Set the class of many detections at once: `classes[i]` for
    /// detection `i`.
    pub fn set_classes(&mut self, classes: Vec<Option<String>>) {
        let before = self.seen_classes.len();
        for (d, c) in self.items.iter_mut().zip(classes) {
            d.class = c;
            if let Some(name) = d.class.as_deref().filter(|s| !s.is_empty())
                && !self.seen_classes.iter().any(|s| s == name)
            {
                self.seen_classes.push(name.to_owned());
            }
        }
        self.seen_classes[before..].sort();
        self.generation += 1;
    }

    /// What people and agents say about the detections, for undo.
    pub fn marks(&self) -> Marks {
        let mut index: HashMap<Option<&str>, u32> = HashMap::new();
        let mut names = Vec::new();
        let of = self
            .items
            .iter()
            .map(|d| {
                *index.entry(d.class.as_deref()).or_insert_with(|| {
                    names.push(d.class.clone());
                    (names.len() - 1) as u32
                })
            })
            .collect();
        Marks {
            last_id: self.items.last().map(|d| d.id),
            gating: self.gating.clone(),
            populations: self.explore.populations.clone(),
            color_by: self.explore.color_by.clone(),
            classified: self.explore.classified.clone(),
            classes: (names, of),
        }
    }

    /// Go back to `marks`, taken when these were the detections. False,
    /// with nothing changed, when cells were added or removed since.
    pub fn set_marks(&mut self, marks: &Marks) -> bool {
        let (names, of) = &marks.classes;
        if marks.last_id != self.items.last().map(|d| d.id) || of.len() != self.items.len() {
            return false;
        }
        let before = self.seen_classes.len();
        for (d, c) in self.items.iter_mut().zip(of) {
            let c = &names[*c as usize];
            if &d.class != c {
                d.class.clone_from(c);
            }
        }
        for name in names {
            self.remember_class(name.as_deref());
        }
        self.seen_classes[before..].sort();
        self.gating.clone_from(&marks.gating);
        self.explore.populations.clone_from(&marks.populations);
        self.explore.color_by.clone_from(&marks.color_by);
        self.explore.classified.clone_from(&marks.classified);
        self.generation += 1;
        true
    }

    /// Record that something about the detections changed, so views save
    /// them.
    pub fn touch(&mut self) {
        self.generation += 1;
    }

    /// Make the generation greater than `other`, for detections that
    /// replace others (loaded from a store), so views redraw.
    pub fn bump_generation_past(&mut self, other: u64) {
        self.generation = self.generation.max(other + 1);
    }

    fn add_column(&mut self, name: &str) {
        let old = self.columns.len();
        self.columns.push(name.to_owned());
        let mut values = Vec::with_capacity(self.items.len() * (old + 1));
        for i in 0..self.items.len() {
            values.extend_from_slice(&self.values[i * old..(i + 1) * old]);
            values.push(f32::NAN);
        }
        self.values = values;
    }

    fn push_geometry(&mut self, d: Detection) {
        self.remember_class(d.class.as_deref());
        let c = ring_centroid(&d.nucleus);
        let c = [c[0] as f32, c[1] as f32];
        let b = ring_bounds(d.outline());
        let i = self.items.len() as u32;
        self.reach = self
            .reach
            .max((c[0] - b[0]).abs())
            .max((b[2] - c[0]).abs())
            .max((c[1] - b[1]).abs())
            .max((b[3] - c[1]).abs());
        self.grid.entry(cell_of(c)).or_default().push(i);
        self.centroids.push(c);
        self.bounds.push(b);
        self.items.push(d);
    }

    fn rebuild_index(&mut self) {
        self.grid.clear();
        self.reach = 0.0;
        let items = std::mem::take(&mut self.items);
        self.centroids.clear();
        self.bounds.clear();
        for d in items {
            self.push_geometry(d);
        }
    }

    /// Remove the detections for which `f` returns true, given the
    /// detection and its centroid. Returns how many were removed.
    pub fn remove_where(&mut self, mut f: impl FnMut(&Detection, [f32; 2]) -> bool) -> usize {
        let n = self.columns.len();
        let before = self.items.len();
        let mut keep_items = Vec::with_capacity(before);
        let mut keep_values = Vec::with_capacity(self.values.len());
        for (i, d) in std::mem::take(&mut self.items).into_iter().enumerate() {
            if !f(&d, self.centroids[i]) {
                keep_values.extend_from_slice(&self.values[i * n..(i + 1) * n]);
                keep_items.push(d);
            }
        }
        let removed = before - keep_items.len();
        self.items = keep_items;
        self.values = keep_values;
        self.selected = None;
        self.cells = crate::explore::CellSet::new(self.items.len());
        self.cells_rev += 1;
        self.rebuild_index();
        if removed > 0 {
            self.generation += 1;
        }
        removed
    }

    /// Take away the columns no detection has a value in, except `keep`.
    pub fn drop_empty_columns(&mut self, keep: &[String]) {
        let n = self.columns.len();
        let mut used: Vec<bool> = self.columns.iter().map(|c| keep.contains(c)).collect();
        for row in self.values.chunks_exact(n.max(1)) {
            for (u, v) in used.iter_mut().zip(row) {
                *u |= !v.is_nan();
            }
        }
        if used.iter().all(|u| *u) {
            return;
        }
        let mut at = used.iter().cycle();
        self.values.retain(|_| *at.next().expect("a column"));
        let mut at = used.iter();
        self.columns.retain(|_| *at.next().expect("a column"));
        // The cells such a rule classified went with their measurements.
        let columns = &self.columns;
        self.explore
            .classified
            .retain(|r| columns.contains(&r.measurement));
        self.generation += 1;
    }

    /// Take away these columns and what is in them.
    pub fn drop_columns(&mut self, names: &[String]) {
        let keep: Vec<bool> = self.columns.iter().map(|c| !names.contains(c)).collect();
        if keep.iter().all(|k| *k) {
            return;
        }
        let mut at = keep.iter().cycle();
        self.values.retain(|_| *at.next().expect("a column"));
        self.columns.retain(|c| !names.contains(c));
        self.generation += 1;
    }

    /// Remove everything, keeping no columns.
    pub fn clear(&mut self) {
        let next = self.next_id;
        let g = self.generation + 1;
        let rev = self.cells_rev + 1;
        *self = Self::default();
        self.next_id = next;
        self.generation = g;
        self.cells_rev = rev;
    }

    /// Put `other` in the place of these, and give these back. Views see it
    /// as a change of the cells and of the selection.
    pub fn exchange(&mut self, mut other: Self) -> Self {
        other.bump_generation_past(self.generation);
        other.cells_rev = other.cells_rev.max(self.cells_rev) + 1;
        // Ids stay unique, whichever of the two made the last.
        other.next_id = other.next_id.max(self.next_id);
        other.keep_class_order(&self.seen_classes);
        std::mem::replace(self, other)
    }

    /// Indices of detections whose outline may touch the rectangle
    /// `[x0, y0, x1, y1]`, in level-0 pixels.
    pub fn in_rect(&self, r: [f32; 4]) -> Vec<usize> {
        let pad = self.reach;
        let (a, b) = (
            cell_of([r[0] - pad, r[1] - pad]),
            cell_of([r[2] + pad, r[3] + pad]),
        );
        let mut out = Vec::new();
        // Very large queries: scanning everything is cheaper.
        if i64::from(b.0 - a.0 + 1) * i64::from(b.1 - a.1 + 1) > self.grid.len() as i64 {
            for (i, bb) in self.bounds.iter().enumerate() {
                if overlaps(bb, &r) {
                    out.push(i);
                }
            }
            return out;
        }
        for gy in a.1..=b.1 {
            for gx in a.0..=b.0 {
                if let Some(list) = self.grid.get(&(gx, gy)) {
                    for &i in list {
                        if overlaps(&self.bounds[i as usize], &r) {
                            out.push(i as usize);
                        }
                    }
                }
            }
        }
        out.sort_unstable();
        out
    }

    /// Whether more than `limit` detections may touch the rectangle, as
    /// [`Detections::in_rect`] would count them, without listing them:
    /// whole grid cells inside the rectangle count at once, so this is
    /// cheap for a zoomed-out view where listing would touch every cell.
    pub fn more_in_rect_than(&self, r: [f32; 4], limit: usize) -> bool {
        if self.items.len() <= limit {
            return false;
        }
        let pad = self.reach;
        let (a, b) = (
            cell_of([r[0] - pad, r[1] - pad]),
            cell_of([r[2] + pad, r[3] + pad]),
        );
        let mut n = 0usize;
        let mut add = |(gx, gy): (i32, i32), list: &Vec<u32>| {
            // A grid cell well inside the rectangle: all of it counts.
            let inside = gx as f32 * GRID - pad >= r[0]
                && (gx + 1) as f32 * GRID + pad <= r[2]
                && gy as f32 * GRID - pad >= r[1]
                && (gy + 1) as f32 * GRID + pad <= r[3];
            n += if inside {
                list.len()
            } else {
                list.iter()
                    .filter(|&&i| overlaps(&self.bounds[i as usize], &r))
                    .count()
            };
            n > limit
        };
        if i64::from(b.0 - a.0 + 1) * i64::from(b.1 - a.1 + 1) > self.grid.len() as i64 {
            for (&k, list) in &self.grid {
                if k.0 >= a.0 && k.0 <= b.0 && k.1 >= a.1 && k.1 <= b.1 && add(k, list) {
                    return true;
                }
            }
            return false;
        }
        for gy in a.1..=b.1 {
            for gx in a.0..=b.0 {
                if let Some(list) = self.grid.get(&(gx, gy))
                    && add((gx, gy), list)
                {
                    return true;
                }
            }
        }
        false
    }

    /// The detection whose outline contains `p`; the smallest when several
    /// do.
    pub fn hit_test(&self, p: [f32; 2]) -> Option<usize> {
        self.in_rect([p[0], p[1], p[0], p[1]])
            .into_iter()
            .filter(|&i| ring_contains(self.items[i].outline(), p))
            .min_by(|&a, &b| {
                let s = |i: usize| {
                    let b = self.bounds[i];
                    (b[2] - b[0]) * (b[3] - b[1])
                };
                s(a).total_cmp(&s(b))
            })
    }

    /// Statistics of every column.
    pub fn summary(&self) -> Vec<ColumnSummary> {
        let n = self.columns.len();
        (0..n)
            .map(|c| {
                let (mut count, mut sum, mut sq) = (0usize, 0.0f64, 0.0f64);
                let (mut min, mut max) = (f64::INFINITY, f64::NEG_INFINITY);
                for i in 0..self.items.len() {
                    let v = f64::from(self.values[i * n + c]);
                    if v.is_finite() {
                        count += 1;
                        sum += v;
                        sq += v * v;
                        min = min.min(v);
                        max = max.max(v);
                    }
                }
                let mean = if count > 0 {
                    sum / count as f64
                } else {
                    f64::NAN
                };
                let var = if count > 1 {
                    ((sq - sum * sum / count as f64) / (count - 1) as f64).max(0.0)
                } else {
                    0.0
                };
                ColumnSummary {
                    name: self.columns[c].clone(),
                    count,
                    mean,
                    std: var.sqrt(),
                    min: if count > 0 { min } else { f64::NAN },
                    max: if count > 0 { max } else { f64::NAN },
                }
            })
            .collect()
    }

    /// How many detections have each class; unclassified ones count under
    /// the empty string.
    pub fn class_counts(&self) -> BTreeMap<String, usize> {
        let mut m = BTreeMap::new();
        for d in &self.items {
            *m.entry(d.class.clone().unwrap_or_default()).or_insert(0) += 1;
        }
        m
    }

    /// How many cells would lose a class by [`Self::classify_threshold`] with
    /// the same arguments: one that a person, a model or a dataset gave them,
    /// or another measurement. A second threshold on the same measurement
    /// only moves the cut-off, so those are not counted.
    pub fn classes_replaced(
        &self,
        column: &str,
        threshold: f32,
        above: Option<&str>,
        below: Option<&str>,
    ) -> usize {
        let Some(c) = self.column_index(column) else {
            return 0;
        };
        let rules = &self.explore.classified;
        let columns = self.columns_of(rules);
        let lost = |&(i, d): &(usize, &Detection)| {
            let (v, had) = (self.value(i, c), d.class.as_deref().unwrap_or_default());
            let new = if v >= threshold { above } else { below };
            if v.is_nan() || had.is_empty() || Some(had) == new {
                return false;
            }
            let by = columns.as_ref().and_then(|k| self.rule_of(i, rules, k));
            by.is_none_or(|(k, _)| rules[k].measurement != column)
        };
        self.items.iter().enumerate().filter(lost).count()
    }

    /// The columns that `rules` go by, if there are any and all are here.
    fn columns_of(&self, rules: &[ThresholdRule]) -> Option<Vec<usize>> {
        let all: Option<Vec<usize>> = rules
            .iter()
            .map(|r| self.column_index(&r.measurement))
            .collect();
        all.filter(|c| !c.is_empty())
    }

    /// Which of `rules` still decides the class of cell `i`, and whether it is
    /// at or above that threshold.
    fn rule_of(
        &self,
        i: usize,
        rules: &[ThresholdRule],
        columns: &[usize],
    ) -> Option<(usize, bool)> {
        let d = &self.items[i];
        let k = rules
            .iter()
            .zip(columns)
            .rposition(|(r, &c)| d.id <= r.up_to && !self.value(i, c).is_nan())?;
        let r = &rules[k];
        let high = self.value(i, columns[k]) >= r.threshold;
        (d.class == *(if high { &r.above } else { &r.below })).then_some((k, high))
    }

    /// Classify every detection by one measurement, as QuPath's single
    /// measurement classifier: `above` when the value is at least
    /// `threshold`, otherwise `below`. Detections with no value keep their
    /// class. Returns how many got `above`, and how many `below`.
    pub fn classify_threshold(
        &mut self,
        column: &str,
        threshold: f32,
        above: Option<&str>,
        below: Option<&str>,
    ) -> Result<[usize; 2], String> {
        let c = self
            .column_index(column)
            .ok_or_else(|| format!("no measurement named {column:?}"))?;
        let n = self.columns.len();
        let mut count = [0, 0];
        for (i, d) in self.items.iter_mut().enumerate() {
            let v = self.values[i * n + c];
            if v.is_nan() {
                continue;
            }
            if v >= threshold {
                d.class = above.map(str::to_owned);
                count[0] += 1;
            } else {
                d.class = below.map(str::to_owned);
                count[1] += 1;
            }
        }
        let before = self.seen_classes.len();
        if count[0] > 0 {
            self.remember_class(above);
        }
        if count[1] > 0 {
            self.remember_class(below);
        }
        self.seen_classes[before..].sort();
        self.explore.classified.push(ThresholdRule {
            measurement: column.to_owned(),
            threshold,
            above: above.map(str::to_owned),
            below: below.map(str::to_owned),
            up_to: self.items.iter().map(|d| d.id).max().unwrap_or(0),
            cells: BTreeMap::new(),
            author: None,
            time: None,
        });
        // Rules this one leaves no cells to are over.
        self.explore.classified = self.classified();
        self.generation += 1;
        Ok(count)
    }

    /// Who classified last ([`Self::classify_threshold`]), and when.
    pub fn sign_classification(&mut self, author: String, time: Option<String>) {
        if let Some(r) = self.explore.classified.last_mut() {
            r.author = Some(author);
            r.time = time;
        }
    }

    /// The measurements the cells' classes came from, oldest first, each
    /// with the cells it still decides: a cell belongs to the last rule that
    /// had a value for it, unless its class was changed since. A set without
    /// its measurements ([`Self::encode_compact_outlines`]) says what was
    /// counted when it was saved.
    pub fn classified(&self) -> Vec<ThresholdRule> {
        let mut rules = self.explore.classified.clone();
        let Some(columns) = self.columns_of(&rules) else {
            return rules;
        };
        for r in &mut rules {
            r.cells.clear();
        }
        let layers: std::collections::HashSet<&str> = self
            .runs
            .iter()
            .filter_map(|r| r["catalogLayer"].as_str())
            .collect();
        for (i, d) in self.items.iter().enumerate() {
            let Some((k, high)) = self.rule_of(i, &rules, &columns) else {
                continue;
            };
            let r = &mut rules[k];
            let layer = d.parent.as_deref().filter(|p| layers.contains(p));
            let layer = layer.unwrap_or_default();
            if !r.cells.contains_key(layer) {
                r.cells.insert(layer.to_owned(), [0, 0]);
            }
            if let Some(n) = r.cells.get_mut(layer) {
                n[usize::from(!high)] += 1;
            }
        }
        rules.retain(|r| !r.cells.is_empty());
        rules
    }

    // ---- export ----

    /// The measurement table as CSV with QuPath's leading columns: Image,
    /// Object ID, Object type, Classification, Parent, then centroids in µm
    /// (or px when the pixel size is unknown) and every measurement.
    pub fn to_csv(&self, image: &str, microns_per_pixel: Option<f64>) -> String {
        let mut out = String::new();
        let (cx, cy, scale) = match microns_per_pixel {
            Some(m) => ("Centroid X µm", "Centroid Y µm", m),
            None => ("Centroid X px", "Centroid Y px", 1.0),
        };
        let mut head = vec![
            "Image",
            "Object ID",
            "Object type",
            "Classification",
            "Parent",
            cx,
            cy,
        ]
        .into_iter()
        .map(csv_field)
        .collect::<Vec<_>>();
        head.extend(self.columns.iter().map(|c| csv_field(c)));
        out.push_str(&head.join(","));
        out.push('\n');
        for (i, d) in self.items.iter().enumerate() {
            let c = self.centroids[i];
            let mut row = vec![
                csv_field(image),
                csv_field(&uuid_for(d.id)),
                csv_field(if d.is_cell() { "Cell" } else { "Detection" }),
                csv_field(d.class.as_deref().unwrap_or("")),
                csv_field(d.parent.as_deref().unwrap_or("")),
                fmt_num(f64::from(c[0]) * scale),
                fmt_num(f64::from(c[1]) * scale),
            ];
            row.extend(self.row(i).iter().map(|v| fmt_num(f64::from(*v))));
            out.push_str(&row.join(","));
            out.push('\n');
        }
        out
    }

    /// QuPath-compatible GeoJSON `FeatureCollection` of the detections.
    pub fn to_geojson(&self, classes: &[PathClass]) -> Value {
        let features: Vec<Value> = (0..self.items.len())
            .map(|i| self.feature(i, classes))
            .collect();
        json!({ "type": "FeatureCollection", "features": features })
    }

    fn feature(&self, i: usize, classes: &[PathClass]) -> Value {
        let d = &self.items[i];
        let mut props = Map::new();
        let kind = if self.are_tiles() {
            "tile"
        } else {
            d.object_type()
        };
        props.insert("objectType".into(), kind.into());
        if let Some(c) = &d.class {
            let color = classes
                .iter()
                .find(|k| &k.name == c)
                .map(|k| k.color)
                .or_else(|| PathClass::cell_type_color(c))
                .unwrap_or(UNCLASSIFIED_COLOR);
            props.insert(
                "classification".into(),
                crate::geojson::class_json(c, color),
            );
        }
        if let Some(p) = &d.parent {
            props.insert("parent".into(), p.clone().into());
        }
        let mut m = Map::new();
        for (c, v) in self.columns.iter().zip(self.row(i)) {
            if v.is_finite() {
                m.insert(c.clone(), json!(round4(f64::from(*v))));
            }
        }
        props.insert("measurements".into(), Value::Object(m));
        let mut f = json!({
            "type": "Feature",
            "id": uuid_for(d.id),
            "geometry": polygon_json(d.outline()),
            "properties": props,
        });
        if d.is_cell() {
            f["nucleusGeometry"] = polygon_json(&d.nucleus);
        }
        f
    }

    /// Detections from GeoJSON written by Patina or QuPath: features whose
    /// `objectType` is `cell` or `detection` (others are skipped). Returns
    /// the detections and the classes they name.
    pub fn from_geojson(v: &Value) -> (Detections, Vec<PathClass>) {
        let features: &[Value] = match v["type"].as_str() {
            Some("FeatureCollection") => v["features"].as_array().map_or(&[], Vec::as_slice),
            _ => v.as_array().map_or(&[], Vec::as_slice),
        };
        let mut columns: Vec<String> = Vec::new();
        let mut rows = Vec::new();
        let mut classes: Vec<PathClass> = Vec::new();
        let mut tiles = true;
        for f in features {
            let props = &f["properties"];
            let kind = props["objectType"].as_str().unwrap_or("");
            if kind != "cell" && kind != "detection" && kind != "tile" {
                continue;
            }
            let Some(outer) = ring_from_geometry(&f["geometry"]) else {
                continue;
            };
            tiles &= kind == "tile";
            let mut d = Detection::default();
            match ring_from_geometry(&f["nucleusGeometry"]) {
                Some(n) => {
                    d.nucleus = n;
                    d.cell = outer;
                }
                None => d.nucleus = outer,
            }
            let class = &props["classification"];
            if let Some(name) = crate::geojson::class_name(class) {
                let name = name.as_str();
                d.class = Some(name.to_owned());
                if !classes.iter().any(|c| c.name == name) {
                    let color = class["color"]
                        .as_array()
                        .filter(|a| a.len() == 3)
                        .map(|a| {
                            let c = |i: usize| a[i].as_u64().unwrap_or(0).min(255) as u8;
                            [c(0), c(1), c(2)]
                        })
                        .unwrap_or(UNCLASSIFIED_COLOR);
                    classes.push(PathClass::new(name, color));
                }
            }
            d.parent = props["parent"].as_str().map(str::to_owned);
            let mut vals = vec![f32::NAN; columns.len()];
            // QuPath 0.4+ writes an object; older versions a list of
            // {name, value}.
            let mut put = |name: &str, v: f64| {
                let c = match columns.iter().position(|c| c == name) {
                    Some(c) => c,
                    None => {
                        columns.push(name.to_owned());
                        vals.push(f32::NAN);
                        columns.len() - 1
                    }
                };
                vals[c] = v as f32;
            };
            match &props["measurements"] {
                Value::Object(m) => {
                    for (k, v) in m {
                        if let Some(x) = v.as_f64() {
                            put(k, x);
                        }
                    }
                }
                Value::Array(a) => {
                    for e in a {
                        if let (Some(k), Some(x)) = (e["name"].as_str(), e["value"].as_f64()) {
                            put(k, x);
                        }
                    }
                }
                _ => {}
            }
            rows.push((d, vals));
        }
        let mut out = Detections::new();
        out.append(&columns, rows);
        out.explore.tiles = tiles && !out.is_empty();
        (out, classes)
    }

    // ---- binary storage ----

    /// A compact binary form for project storage (a few hundred bytes per
    /// cell, against a few kilobytes as GeoJSON).
    pub fn encode(&self) -> Vec<u8> {
        let mut w = Vec::with_capacity(self.encoded_len());
        self.encode_into(&mut w).expect("a Vec takes any write");
        w
    }

    /// Write what [`Self::encode`] gives to `out`, a detection at a time, so
    /// that millions of them need no second copy in memory.
    pub fn encode_into(&self, out: &mut dyn Write) -> io::Result<()> {
        let mut w = Vec::new();
        w.extend_from_slice(MAGIC);
        put_u32(&mut w, 3);
        put_u32(&mut w, self.columns.len() as u32);
        for c in &self.columns {
            put_str(&mut w, Some(c));
        }
        put_u32(&mut w, self.items.len() as u32);
        for (i, d) in self.items.iter().enumerate() {
            w.extend_from_slice(&d.id.to_le_bytes());
            put_str(&mut w, d.class.as_deref());
            put_str(&mut w, d.parent.as_deref());
            put_ring(&mut w, &d.nucleus);
            put_ring(&mut w, &d.cell);
            for v in self.row(i) {
                w.extend_from_slice(&v.to_le_bytes());
            }
            if w.len() >= 1 << 16 {
                out.write_all(&w)?;
                w.clear();
            }
        }
        // Version 2 added the multiplex gating, 3 populations and
        // embeddings.
        self.put_tail(&mut w);
        out.write_all(&w)
    }

    /// How many bytes [`Self::encode`] gives, without making them.
    pub fn encoded_len(&self) -> usize {
        let text = |s: Option<&str>| 4 + s.map_or(0, str::len);
        let mut tail = Vec::new();
        self.put_tail(&mut tail);
        let columns: usize = self.columns.iter().map(|c| text(Some(c))).sum();
        let items: usize = self
            .items
            .iter()
            .map(|d| {
                8 + text(d.class.as_deref())
                    + text(d.parent.as_deref())
                    + 8
                    + 8 * (d.nucleus.len() + d.cell.len())
            })
            .sum();
        16 + columns + items + 4 * self.values.len() + tail.len()
    }

    /// The same set in the compact form (version 4), for sending: the
    /// fields are stored column by column with each number's bytes
    /// grouped, so gzip shrinks it far more (ORION's 443,514 cells: 73 MB
    /// gzipped as [`Self::encode`] writes it, about 50 MB like this).
    /// Lossless; [`Self::decode`] reads both. Saved sets keep the older
    /// form, which earlier versions of the app can read.
    pub fn encode_compact(&self) -> Vec<u8> {
        self.encode_compact_parts(true, None)
    }

    /// The compact form without measurements: outlines, classes, runs,
    /// gating and Explore data. A viewer can draw it at once and fetch
    /// [`Detections::encode_values`] only when it needs the numbers.
    pub fn encode_compact_outlines(&self) -> Vec<u8> {
        self.encode_compact_parts(false, None)
    }

    /// [`Self::encode_compact_outlines`] with every corner moved to the
    /// nearest of `steps` places in a pixel. Not lossless, but the digits
    /// that nobody can see are most of what gzip can't shrink.
    pub fn encode_outlines_in_steps(&self, steps: f32) -> Vec<u8> {
        self.encode_compact_parts(false, Some(steps))
    }

    fn encode_compact_parts(&self, with_values: bool, steps: Option<f32>) -> Vec<u8> {
        let place = |v: f32| steps.map_or(v, |s| (v * s).round() / s);
        let n = self.items.len();
        let columns: &[String] = if with_values { &self.columns } else { &[] };
        let mut w = Vec::with_capacity(16 + n * 220);
        w.extend_from_slice(MAGIC);
        put_u32(&mut w, 4);
        put_u32(&mut w, columns.len() as u32);
        for c in columns {
            put_str(&mut w, Some(c));
        }
        put_u32(&mut w, n as u32);
        put_section(&mut w, &shuffle(&self.id_steps(), 8));
        // Classes and parents: a table of names, then an index each.
        let class: fn(&Detection) -> Option<String> = |d| d.class.clone();
        let parent: fn(&Detection) -> Option<String> = |d| d.parent.clone();
        for name in [class, parent] {
            let mut table: Vec<String> = Vec::new();
            let mut index: HashMap<String, u32> = HashMap::new();
            let mut idx = Vec::with_capacity(n * 4);
            for d in &self.items {
                let i = match name(d) {
                    None => u32::MAX,
                    Some(v) => *index.entry(v.clone()).or_insert_with(|| {
                        table.push(v);
                        table.len() as u32 - 1
                    }),
                };
                idx.extend_from_slice(&i.to_le_bytes());
            }
            put_u32(&mut w, table.len() as u32);
            for t in &table {
                put_str(&mut w, Some(t));
            }
            put_section(&mut w, &shuffle(&idx, 4));
        }
        // Outlines: point counts, then every x, then every y.
        let nucleus: fn(&Detection) -> &Ring = |d| &d.nucleus;
        let cell: fn(&Detection) -> &Ring = |d| &d.cell;
        for ring in [nucleus, cell] {
            let counts: Vec<u8> = self
                .items
                .iter()
                .flat_map(|d| (ring(d).len() as u32).to_le_bytes())
                .collect();
            put_section(&mut w, &shuffle(&counts, 4));
            for axis in 0..2 {
                let v: Vec<u8> = self
                    .items
                    .iter()
                    .flat_map(|d| ring(d).iter().map(move |p| place(p[axis])))
                    .flat_map(f32::to_le_bytes)
                    .collect();
                put_section(&mut w, &shuffle(&v, 4));
            }
        }
        // Measurements, a column at a time.
        if with_values {
            put_section(&mut w, &shuffle(&self.values_by_column(), 4));
        } else {
            put_section(&mut w, &[]);
        }
        self.put_tail(&mut w);
        w
    }

    /// Ids, as steps from the one before (1 for most sets), little-endian.
    fn id_steps(&self) -> Vec<u8> {
        let mut prev = 0u64;
        self.items
            .iter()
            .flat_map(|d| {
                let step = d.id.wrapping_sub(prev);
                prev = d.id;
                step.to_le_bytes()
            })
            .collect()
    }

    /// Every value, a column at a time, little-endian.
    fn values_by_column(&self) -> Vec<u8> {
        let (n, ncol) = (self.items.len(), self.columns.len());
        let mut v = Vec::with_capacity(n * ncol * 4);
        for c in 0..ncol {
            for i in 0..n {
                v.extend_from_slice(&self.values[i * ncol + c].to_le_bytes());
            }
        }
        v
    }

    /// The measurements alone, keyed by detection id: what
    /// [`Detections::attach_values`] adds to a set read from
    /// [`Detections::encode_compact_outlines`].
    pub fn encode_values(&self) -> Vec<u8> {
        let n = self.items.len();
        let mut w = Vec::with_capacity(16 + n * (8 + 4 * self.columns.len()));
        w.extend_from_slice(VALUES_MAGIC);
        put_u32(&mut w, 1);
        put_u32(&mut w, self.columns.len() as u32);
        for c in &self.columns {
            put_str(&mut w, Some(c));
        }
        put_u32(&mut w, n as u32);
        put_section(&mut w, &shuffle(&self.id_steps(), 8));
        put_section(&mut w, &shuffle(&self.values_by_column(), 4));
        w
    }

    /// Add measurements made by [`Detections::encode_values`]. Rows are
    /// matched by id, so detections removed since are skipped; columns
    /// this set already has are overwritten. Returns how many detections
    /// got values. Bumps the generation, so views redraw.
    pub fn attach_values(&mut self, bytes: &[u8]) -> Result<usize, String> {
        let mut r = Reader { b: bytes, at: 0 };
        if r.take(4)? != VALUES_MAGIC {
            return Err("not a Patina measurement set".into());
        }
        let version = r.u32()?;
        if version != 1 {
            return Err(format!(
                "measurement set version {version} is newer than this app"
            ));
        }
        let ncol = r.u32()? as usize;
        if ncol > bytes.len() {
            return Err("bad column count".into());
        }
        let columns: Vec<String> = (0..ncol)
            .map(|_| r.string().map(Option::unwrap_or_default))
            .collect::<Result<_, _>>()?;
        let n = r.u32()? as usize;
        if n > bytes.len() {
            return Err("bad detection count".into());
        }
        let steps = unshuffle(r.section()?, 8, n)?;
        let cells_x_cols = n.checked_mul(ncol).ok_or("bad detection count")?;
        let col_major = le_f32s(&unshuffle(r.section()?, 4, cells_x_cols)?);
        let at: HashMap<u64, usize> = self
            .items
            .iter()
            .enumerate()
            .map(|(i, d)| (d.id, i))
            .collect();
        let mut id = 0u64;
        let rows: Vec<Option<usize>> = steps
            .as_chunks::<8>()
            .0
            .iter()
            .map(|step| {
                id = id.wrapping_add(u64::from_le_bytes(*step));
                at.get(&id).copied()
            })
            .collect();
        let map: Vec<usize> = columns
            .iter()
            .map(|c| match self.column_index(c) {
                Some(i) => i,
                None => {
                    self.add_column(c);
                    self.columns.len() - 1
                }
            })
            .collect();
        let width = self.columns.len();
        for (c, &to) in map.iter().enumerate() {
            for (j, row) in rows.iter().enumerate() {
                if let Some(i) = row {
                    self.values[i * width + to] = col_major[c * n + j];
                }
            }
        }
        self.generation += 1;
        Ok(rows.iter().flatten().count())
    }

    /// Runs, gating and Explore data, as JSON: the end of every version.
    /// What has no fixed fields is written by name, because the browser's
    /// build orders those itself and the server's keeps them as they came:
    /// the same set has to have the same bytes in both.
    fn put_tail(&self, w: &mut Vec<u8>) {
        let runs = serde_json::to_string(&by_name(&self.runs.clone().into())).unwrap_or_default();
        put_str(w, Some(&runs));
        let gating = self
            .gating
            .as_ref()
            .and_then(|g| serde_json::to_string(g).ok());
        put_str(w, gating.as_deref());
        let mut explore = self.explore.clone();
        // Counted now: a set read without its measurements can't count.
        explore.classified = self.classified();
        for e in &mut explore.embeddings {
            e.params = by_name(&e.params);
        }
        let explore = (!explore.is_empty())
            .then(|| serde_json::to_string(&explore).ok())
            .flatten();
        put_str(w, explore.as_deref());
    }

    /// Read version 4 after its column names and count.
    fn decode_compact(
        r: &mut Reader<'_>,
        columns: Vec<String>,
        n: usize,
    ) -> Result<Detections, String> {
        let ncol = columns.len();
        let ids = unshuffle(r.section()?, 8, n)?;
        let mut names: Vec<Vec<Option<String>>> = Vec::with_capacity(2);
        for _ in 0..2 {
            let t = r.u32()? as usize;
            if t > n {
                return Err("bad name table".into());
            }
            let table: Vec<String> = (0..t)
                .map(|_| r.string().map(Option::unwrap_or_default))
                .collect::<Result<_, _>>()?;
            let idx = unshuffle(r.section()?, 4, n)?;
            names.push(
                le_u32s(&idx)
                    .map(|i| {
                        (i != u32::MAX)
                            .then(|| table.get(i as usize).cloned())
                            .flatten()
                    })
                    .collect(),
            );
        }
        let mut rings: Vec<Vec<Ring>> = Vec::with_capacity(2);
        for _ in 0..2 {
            let counts: Vec<usize> = le_u32s(&unshuffle(r.section()?, 4, n)?)
                .map(|k| k as usize)
                .collect();
            let total = counts
                .iter()
                .try_fold(0usize, |a, k| a.checked_add(*k))
                .ok_or("bad outline lengths")?;
            let read = |r: &mut Reader<'_>| -> Result<Vec<f32>, String> {
                Ok(le_f32s(&unshuffle(r.section()?, 4, total)?))
            };
            let (xs, ys) = (read(r)?, read(r)?);
            let mut at = 0;
            rings.push(
                counts
                    .iter()
                    .map(|&k| {
                        let ring = (at..at + k).map(|j| [xs[j], ys[j]]).collect();
                        at += k;
                        ring
                    })
                    .collect(),
            );
        }
        let cells_x_cols = n.checked_mul(ncol).ok_or("bad detection count")?;
        let cols = unshuffle(r.section()?, 4, cells_x_cols)?;
        let col_major = le_f32s(&cols);
        let mut out = Detections::new();
        out.columns = columns;
        out.values = vec![0.0; cells_x_cols];
        for c in 0..ncol {
            for i in 0..n {
                out.values[i * ncol + c] = col_major[c * n + i];
            }
        }
        let (mut parents, mut classes) = (names.pop().expect("2"), names.pop().expect("2"));
        let (mut cells, mut nuclei) = (rings.pop().expect("2"), rings.pop().expect("2"));
        let mut id = 0u64;
        for (i, step) in ids.as_chunks::<8>().0.iter().enumerate() {
            id = id.wrapping_add(u64::from_le_bytes(*step));
            out.next_id = out.next_id.max(id + 1);
            out.push_geometry(Detection {
                id,
                class: classes[i].take(),
                parent: parents[i].take(),
                nucleus: std::mem::take(&mut nuclei[i]),
                cell: std::mem::take(&mut cells[i]),
            });
        }
        Ok(out)
    }

    /// A short fingerprint of an encoded set (FNV-1a, hex), the same on
    /// every build, so a window can tell its own save from someone else's.
    pub fn fingerprint(bytes: &[u8]) -> String {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for b in bytes {
            h ^= u64::from(*b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        format!("{h:016x}")
    }

    /// Read what [`Detections::encode`] or [`Detections::encode_compact`]
    /// wrote.
    pub fn decode(bytes: &[u8]) -> Result<Detections, String> {
        if bytes.get(..4) != Some(MAGIC) || bytes.get(4..8) != Some(&4u32.to_le_bytes()) {
            return Self::decode_from(bytes, bytes.len());
        }
        let mut r = Reader { b: bytes, at: 8 };
        let ncol = r.u32()? as usize;
        let columns: Vec<String> = (0..ncol)
            .map(|_| r.string().map(Option::unwrap_or_default))
            .collect::<Result<_, _>>()?;
        let n = r.u32()? as usize;
        if n > bytes.len() {
            return Err("bad detection count".into());
        }
        let mut out = Self::decode_compact(&mut r, columns, n)?;
        out.take_tail(4, || r.string())?;
        Ok(out)
    }

    /// Read a stored set of `len` bytes as it comes, so that millions of
    /// detections need no second copy in memory.
    pub fn decode_from(from: impl Read, len: usize) -> Result<Detections, String> {
        let mut r = Stream { from, left: len };
        if &r.array::<4>()? != MAGIC {
            return Err("not a Patina detection set".into());
        }
        let version = r.u32()?;
        if version == 4 {
            // Its columns are apart, so it is read whole.
            let mut all = [&MAGIC[..], &4u32.to_le_bytes()].concat();
            all.extend(r.bytes(r.left)?);
            return Self::decode(&all);
        }
        if version == 0 || version > 4 {
            return Err(format!(
                "detection set version {version} is newer than this app"
            ));
        }
        let ncol = r.u32()? as usize;
        let columns: Vec<String> = (0..ncol)
            .map(|_| r.string().map(Option::unwrap_or_default))
            .collect::<Result<_, _>>()?;
        let n = r.u32()? as usize;
        // An id, two names and two outlines take 24 bytes at the least.
        if n > r.left / 24 {
            return Err("bad detection count".into());
        }
        let mut out = Detections::new();
        out.columns = columns;
        out.reserve(n);
        for _ in 0..n {
            let id = u64::from_le_bytes(r.array()?);
            let d = Detection {
                id,
                class: r.string()?,
                parent: r.string()?,
                nucleus: r.ring()?,
                cell: r.ring()?,
            };
            for _ in 0..ncol {
                out.values.push(f32::from_le_bytes(r.array()?));
            }
            out.next_id = out.next_id.max(id + 1);
            out.push_geometry(d);
        }
        out.take_tail(version, || r.string())?;
        Ok(out)
    }

    /// Read what [`Self::put_tail`] wrote, a string at a time.
    fn take_tail(
        &mut self,
        version: u32,
        mut next: impl FnMut() -> Result<Option<String>, String>,
    ) -> Result<(), String> {
        if let Some(runs) = next()? {
            self.runs = serde_json::from_str(&runs).unwrap_or_default();
        }
        if version >= 2
            && let Some(g) = next()?
        {
            self.gating = serde_json::from_str(&g).ok();
        }
        if version >= 3
            && let Some(e) = next()?
        {
            self.explore = serde_json::from_str(&e).unwrap_or_default();
        }
        self.seen_classes.sort();
        self.generation = 1;
        Ok(())
    }
}

fn overlaps(b: &[f32; 4], r: &[f32; 4]) -> bool {
    b[0] <= r[2] && b[2] >= r[0] && b[1] <= r[3] && b[3] >= r[1]
}

fn cell_of(p: [f32; 2]) -> (i32, i32) {
    ((p[0] / GRID).floor() as i32, (p[1] / GRID).floor() as i32)
}

/// A UUID-shaped id for detection `id`, stable for the same id.
pub fn uuid_for(id: u64) -> String {
    format!("d0000000-0000-4000-8000-{:012x}", id & 0xffff_ffff_ffff)
}

fn round4(v: f64) -> f64 {
    if v.abs() >= 1e6 {
        v.round()
    } else {
        (v * 1e4).round() / 1e4
    }
}

pub(crate) fn fmt_num(v: f64) -> String {
    if v.is_finite() {
        let r = round4(v);
        if r.fract() == 0.0 && r.abs() < 1e15 {
            format!("{r:.0}")
        } else {
            format!("{r}")
        }
    } else {
        String::new()
    }
}

pub(crate) fn csv_field(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_owned()
    }
}

fn polygon_json(r: &Ring) -> Value {
    let mut ring: Vec<Value> = r
        .iter()
        .map(|p| json!([round2(p[0]), round2(p[1])]))
        .collect();
    if let Some(first) = ring.first().cloned() {
        ring.push(first);
    }
    json!({ "type": "Polygon", "coordinates": [ring] })
}

fn round2(v: f32) -> f64 {
    (f64::from(v) * 100.0).round() / 100.0
}

fn ring_from_geometry(g: &Value) -> Option<Ring> {
    let coords = match g["type"].as_str()? {
        "Polygon" => g["coordinates"].get(0)?,
        "MultiPolygon" => g["coordinates"].get(0)?.get(0)?,
        _ => return None,
    };
    let mut r: Ring = coords
        .as_array()?
        .iter()
        .filter_map(|p| Some([p.get(0)?.as_f64()? as f32, p.get(1)?.as_f64()? as f32]))
        .collect();
    if r.len() > 1 && r.first() == r.last() {
        r.pop();
    }
    (r.len() >= 3).then_some(r)
}

const MAGIC: &[u8; 4] = b"PDET";
const VALUES_MAGIC: &[u8; 4] = b"PDVM";

fn put_u32(w: &mut Vec<u8>, v: u32) {
    w.extend_from_slice(&v.to_le_bytes());
}

/// `v` with the fields of every object in the order of their names.
fn by_name(v: &serde_json::Value) -> serde_json::Value {
    use serde_json::Value;
    match v {
        Value::Array(all) => all.iter().map(by_name).collect(),
        Value::Object(o) => {
            let sorted: std::collections::BTreeMap<_, _> = o.iter().collect();
            let sorted = sorted.into_iter().map(|(k, v)| (k.clone(), by_name(v)));
            Value::Object(sorted.collect())
        }
        other => other.clone(),
    }
}

fn put_str(w: &mut Vec<u8>, s: Option<&str>) {
    match s {
        None => put_u32(w, u32::MAX),
        Some(s) => {
            put_u32(w, s.len() as u32);
            w.extend_from_slice(s.as_bytes());
        }
    }
}

fn put_ring(w: &mut Vec<u8>, r: &Ring) {
    put_u32(w, r.len() as u32);
    for p in r {
        w.extend_from_slice(&p[0].to_le_bytes());
        w.extend_from_slice(&p[1].to_le_bytes());
    }
}

fn le_u32s(b: &[u8]) -> impl Iterator<Item = u32> + '_ {
    b.as_chunks::<4>().0.iter().map(|c| u32::from_le_bytes(*c))
}

fn le_f32s(b: &[u8]) -> Vec<f32> {
    b.as_chunks::<4>()
        .0
        .iter()
        .map(|c| f32::from_le_bytes(*c))
        .collect()
}

/// A length-prefixed block of bytes.
fn put_section(w: &mut Vec<u8>, bytes: &[u8]) {
    put_u32(w, bytes.len() as u32);
    w.extend_from_slice(bytes);
}

/// Group the bytes of `size`-byte numbers: every first byte, then every
/// second, and so on. Neighbouring numbers share their high bytes, so
/// grouped they compress well.
fn shuffle(bytes: &[u8], size: usize) -> Vec<u8> {
    let n = bytes.len() / size;
    let mut out = vec![0; n * size];
    for (i, v) in bytes.chunks_exact(size).enumerate() {
        for (b, x) in v.iter().enumerate() {
            out[b * n + i] = *x;
        }
    }
    out
}

/// Undo [`shuffle`] for `n` numbers of `size` bytes.
fn unshuffle(bytes: &[u8], size: usize, n: usize) -> Result<Vec<u8>, String> {
    if Some(bytes.len()) != n.checked_mul(size) {
        return Err("detection set section has the wrong length".into());
    }
    let mut out = vec![0; n * size];
    for i in 0..n {
        for b in 0..size {
            out[i * size + b] = bytes[b * n + i];
        }
    }
    Ok(out)
}

struct Reader<'a> {
    b: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        let end = self.at.checked_add(n).ok_or("bad length")?;
        let s = self
            .b
            .get(self.at..end)
            .ok_or("detection set is cut short")?;
        self.at = end;
        Ok(s)
    }

    fn u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_le_bytes(
            self.take(4)?.try_into().map_err(|_| "short")?,
        ))
    }

    fn string(&mut self) -> Result<Option<String>, String> {
        let n = self.u32()?;
        if n == u32::MAX {
            return Ok(None);
        }
        let s = self.take(n as usize)?;
        Ok(Some(String::from_utf8_lossy(s).into_owned()))
    }

    fn section(&mut self) -> Result<&'a [u8], String> {
        let n = self.u32()? as usize;
        self.take(n)
    }
}

/// Reads a stored set from anything that can be read; `left` is how many
/// bytes are still to come, so that a damaged length asks for no memory.
struct Stream<R> {
    from: R,
    left: usize,
}

impl<R: Read> Stream<R> {
    fn fill(&mut self, to: &mut [u8]) -> Result<(), String> {
        self.left = (self.left.checked_sub(to.len())).ok_or("detection set is cut short")?;
        self.from.read_exact(to).map_err(|e| match e.kind() {
            io::ErrorKind::UnexpectedEof => "detection set is cut short".to_owned(),
            _ => e.to_string(),
        })
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], String> {
        let mut a = [0; N];
        self.fill(&mut a)?;
        Ok(a)
    }

    fn u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_le_bytes(self.array()?))
    }

    fn bytes(&mut self, n: usize) -> Result<Vec<u8>, String> {
        if n > self.left {
            return Err("detection set is cut short".into());
        }
        let mut b = vec![0; n];
        self.fill(&mut b)?;
        Ok(b)
    }

    fn string(&mut self) -> Result<Option<String>, String> {
        let n = self.u32()?;
        if n == u32::MAX {
            return Ok(None);
        }
        let b = self.bytes(n as usize)?;
        Ok(Some(String::from_utf8(b).unwrap_or_else(|e| {
            String::from_utf8_lossy(e.as_bytes()).into_owned()
        })))
    }

    fn ring(&mut self) -> Result<Ring, String> {
        let n = self.u32()? as usize;
        if n > self.left / 8 {
            return Err("bad outline length".into());
        }
        let mut ring = Ring::with_capacity(n);
        for _ in 0..n {
            let p: [u8; 8] = self.array()?;
            let [a, b, c, d, e, f, g, h] = p;
            ring.push([
                f32::from_le_bytes([a, b, c, d]),
                f32::from_le_bytes([e, f, g, h]),
            ]);
        }
        Ok(ring)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square(x: f32, y: f32, s: f32) -> Ring {
        vec![[x, y], [x + s, y], [x + s, y + s], [x, y + s]]
    }

    /// `more_in_rect_than` agrees with counting `in_rect`, for views from
    /// a few cells to the whole slide.
    #[test]
    fn counting_in_a_rectangle_matches_listing() {
        let mut d = Detections::new();
        let mut rows = Vec::new();
        let mut seed = 7u32;
        let mut next = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) as f32 / (1u32 << 24) as f32
        };
        for _ in 0..5000 {
            let (x, y) = (next() * 20_000.0, next() * 15_000.0);
            rows.push((
                Detection {
                    nucleus: square(x, y, 12.0),
                    ..Default::default()
                },
                Vec::new(),
            ));
        }
        d.append(&[], rows);
        for r in [
            [0.0, 0.0, 20_000.0, 15_000.0],
            [-500.0, -500.0, 30_000.0, 30_000.0],
            [1000.0, 2000.0, 5000.0, 4000.0],
            [7000.3, 7000.7, 7600.1, 7300.9],
            [100.0, 100.0, 140.0, 140.0],
        ] {
            let n = d.in_rect(r).len();
            for limit in [0, n.saturating_sub(1), n, n + 1, 10_000] {
                assert_eq!(d.more_in_rect_than(r, limit), n > limit, "{r:?} {limit}");
            }
        }
    }

    fn sample() -> Detections {
        let mut d = Detections::new();
        let cols = vec!["Area µm^2".to_owned(), "DAPI mean".to_owned()];
        d.append(
            &cols,
            vec![
                (
                    Detection {
                        nucleus: square(10.0, 10.0, 10.0),
                        cell: square(5.0, 5.0, 20.0),
                        ..Default::default()
                    },
                    vec![25.0, 100.0],
                ),
                (
                    Detection {
                        nucleus: square(2000.0, 2000.0, 8.0),
                        class: Some("Tumor".into()),
                        parent: Some("abc".into()),
                        ..Default::default()
                    },
                    vec![16.0, f32::NAN],
                ),
            ],
        );
        d
    }

    #[test]
    fn geometry_helpers() {
        let s = square(0.0, 0.0, 10.0);
        assert_eq!(ring_area(&s), 100.0);
        assert_eq!(ring_perimeter(&s), 40.0);
        assert_eq!(ring_centroid(&s), [5.0, 5.0]);
        assert!(ring_contains(&s, [5.0, 5.0]));
        assert!(!ring_contains(&s, [15.0, 5.0]));
    }

    #[test]
    fn columns_grow_and_rows_keep_values() {
        let mut d = sample();
        assert_eq!(d.len(), 2);
        assert_eq!(d.value(0, 1), 100.0);
        assert!(d.value(1, 1).is_nan());
        d.append(
            &["Perimeter".to_owned()],
            vec![(
                Detection {
                    nucleus: square(0.0, 0.0, 4.0),
                    ..Default::default()
                },
                vec![16.0],
            )],
        );
        assert_eq!(d.columns().len(), 3);
        assert!(d.value(0, 2).is_nan());
        assert_eq!(d.value(0, 0), 25.0);
        assert_eq!(d.value(2, 2), 16.0);
        assert!(d.value(2, 0).is_nan());
        let ids: Vec<u64> = d.items().iter().map(|x| x.id).collect();
        assert_eq!(ids, [0, 1, 2]);
    }

    #[test]
    fn spatial_queries() {
        let d = sample();
        assert_eq!(d.in_rect([0.0, 0.0, 100.0, 100.0]), vec![0]);
        assert_eq!(d.in_rect([1990.0, 1990.0, 2001.0, 2001.0]), vec![1]);
        assert_eq!(d.hit_test([6.0, 6.0]), Some(0));
        assert_eq!(d.hit_test([2004.0, 2004.0]), Some(1));
        assert_eq!(d.hit_test([500.0, 500.0]), None);
        assert_eq!(d.in_rect([-1e9, -1e9, 1e9, 1e9]), vec![0, 1]);
    }

    #[test]
    fn remove_and_classify() {
        let mut d = sample();
        assert_eq!(
            d.classify_threshold("DAPI mean", 50.0, Some("Pos"), Some("Neg"))
                .unwrap(),
            [1, 0],
            "the cell without a value is in neither"
        );
        assert_eq!(d.items()[0].class.as_deref(), Some("Pos"));
        // No value: keeps its class.
        assert_eq!(d.items()[1].class.as_deref(), Some("Tumor"));
        assert!(d.classify_threshold("nope", 1.0, None, None).is_err());
        let counts = d.class_counts();
        assert_eq!(counts["Pos"], 1);
        assert_eq!(d.remove_where(|_, c| c[0] > 1000.0), 1);
        assert_eq!(d.len(), 1);
        assert_eq!(d.hit_test([2004.0, 2004.0]), None);
        assert_eq!(d.row(0), &[25.0, 100.0]);
    }

    #[test]
    fn summary_ignores_missing() {
        let s = sample().summary();
        assert_eq!(s[0].count, 2);
        assert_eq!(s[0].mean, 20.5);
        assert_eq!(s[1].count, 1);
        assert_eq!(s[1].std, 0.0);
    }

    #[test]
    fn csv_has_qupath_columns() {
        let csv = sample().to_csv("slide, 1.svs", Some(0.5));
        let mut lines = csv.lines();
        assert_eq!(
            lines.next().unwrap(),
            "Image,Object ID,Object type,Classification,Parent,Centroid X µm,Centroid Y µm,Area µm^2,DAPI mean"
        );
        assert_eq!(
            lines.next().unwrap(),
            "\"slide, 1.svs\",d0000000-0000-4000-8000-000000000000,Cell,,,7.5,7.5,25,100"
        );
        assert!(lines.next().unwrap().ends_with(",Tumor,abc,1002,1002,16,"));
    }

    #[test]
    fn geojson_round_trip() {
        let d = sample();
        let v = d.to_geojson(&[PathClass::new("Tumor", [200, 0, 0])]);
        let f = &v["features"][0];
        assert_eq!(f["properties"]["objectType"], "cell");
        assert_eq!(f["properties"]["measurements"]["DAPI mean"], 100.0);
        assert_eq!(f["geometry"]["coordinates"][0].as_array().unwrap().len(), 5);
        assert!(f["nucleusGeometry"].is_object());
        assert_eq!(v["features"][1]["properties"]["objectType"], "detection");
        assert_eq!(
            v["features"][1]["properties"]["classification"]["color"],
            json!([200, 0, 0])
        );
        let (back, classes) = Detections::from_geojson(&v);
        assert_eq!(back.len(), 2);
        assert_eq!(back.items()[0].nucleus, d.items()[0].nucleus);
        assert_eq!(back.items()[0].cell, d.items()[0].cell);
        assert_eq!(back.items()[1].class.as_deref(), Some("Tumor"));
        assert_eq!(classes[0].color, [200, 0, 0]);
        let c = back.column_index("DAPI mean").unwrap();
        assert_eq!(back.value(0, c), 100.0);
    }

    /// Issue 674: a model's tiles were called cells everywhere.
    #[test]
    fn tiles_stay_tiles() {
        let square = |kind: &str| {
            json!({"type": "Feature", "geometry": {"type": "Polygon", "coordinates": [[[0,0],[4,0],[4,4],[0,4],[0,0]]]},
                   "properties": {"objectType": kind, "measurements": {"Score": 0.5}}})
        };
        let read = |kinds: &[&str]| {
            let features: Vec<Value> = kinds.iter().map(|k| square(k)).collect();
            Detections::from_geojson(&json!({"type": "FeatureCollection", "features": features})).0
        };
        let mut d = read(&["tile", "tile"]);
        assert!(d.are_tiles());
        // Through either form it is kept or sent in, and out as GeoJSON.
        assert!(Detections::decode(&d.encode()).unwrap().are_tiles());
        assert!(Detections::decode(&d.encode_compact()).unwrap().are_tiles());
        let out = d.to_geojson(&[]);
        assert_eq!(out["features"][0]["properties"]["objectType"], "tile");
        // With cells among them they are not tiles.
        assert!(!read(&["tile", "cell"]).are_tiles());
        assert!(!read(&["detection"]).are_tiles());
        assert!(!read(&[]).are_tiles());
        let mut on = Detections::new();
        on.append_set(&d);
        on.append_set(&d);
        assert!(on.are_tiles() && on.len() == 4);
        on.append_set(&read(&["cell"]));
        assert!(!on.are_tiles() && on.len() == 5);
        d.append(&[], vec![(Detection::default(), vec![])]);
        assert!(!d.are_tiles());
    }

    #[test]
    fn qupath_measurement_lists_are_read() {
        let v = json!({"type": "FeatureCollection", "features": [
            {"type": "Feature", "geometry": {"type": "Polygon", "coordinates": [[[0,0],[4,0],[4,4],[0,0]]]},
             "properties": {"objectType": "detection", "measurements": [{"name": "Area", "value": 8}],
                            "classification": {"names": ["Tumor", "Positive"], "color": [200, 0, 0]}}},
            {"type": "Feature", "geometry": {"type": "Polygon", "coordinates": [[[0,0],[4,0],[4,4],[0,0]]]},
             "properties": {"objectType": "annotation"}}
        ]});
        let (d, classes) = Detections::from_geojson(&v);
        assert_eq!(d.len(), 1);
        assert_eq!(d.value(0, 0), 8.0);
        // A derived class (N57) keeps both parts, and goes back out as parts.
        assert_eq!(d.items()[0].class.as_deref(), Some("Tumor: Positive"));
        let out = d.to_geojson(&classes);
        assert_eq!(
            out["features"][0]["properties"]["classification"]["names"],
            json!(["Tumor", "Positive"])
        );
    }

    #[test]
    fn compact_form_holds_the_same_set() {
        let mut d = sample();
        d.runs.push(json!({"model": "test"}));
        // Ids that are not in steps of one, and a third detection.
        d.append(
            &[],
            vec![(
                Detection {
                    id: 900,
                    nucleus: square(50.0, 60.0, 3.0),
                    class: Some("Tumor".into()),
                    ..Default::default()
                },
                vec![],
            )],
        );
        let compact = d.encode_compact();
        let back = Detections::decode(&compact).unwrap();
        assert_eq!(back.items(), d.items());
        assert_eq!(back.columns(), d.columns());
        assert_eq!(back.runs, d.runs);
        // Every value, NaN included, and the saved form, byte for byte.
        assert_eq!(back.encode(), d.encode());
        assert!(Detections::decode(&compact[..compact.len() - 3]).is_err());
        assert!(Detections::decode(&compact[..40]).is_err());
        assert!(Detections::decode_compact(&mut Reader { b: &[], at: 0 }, vec![], 1).is_err());
        let empty = Detections::new();
        assert_eq!(
            Detections::decode(&empty.encode_compact()).unwrap().len(),
            0
        );
    }

    #[test]
    fn outlines_first_then_measurements() {
        let mut d = sample();
        d.runs.push(json!({"model": "test"}));
        assert!(!d.columns().is_empty());
        let outlines = Detections::decode(&d.encode_compact_outlines()).unwrap();
        assert_eq!(outlines.items(), d.items());
        assert!(outlines.columns().is_empty());
        assert_eq!(outlines.runs, d.runs);
        let values = d.encode_values();
        // Whole: the same set as the full form, byte for byte.
        let mut whole = outlines.clone();
        let g = whole.generation();
        assert_eq!(whole.attach_values(&values).unwrap(), d.len());
        assert!(whole.generation() > g);
        assert_eq!(whole.encode(), d.encode());
        // A detection removed before the values came, and a column made
        // here meanwhile: the rest still line up by id.
        let mut part = outlines.clone();
        let gone = part.items()[0].id;
        part.remove_where(|x, _| x.id == gone);
        part.set_values(&["Here".into()], &[(0, vec![7.0])]);
        assert_eq!(part.attach_values(&values).unwrap(), d.len() - 1);
        let k = part.column_index(d.columns()[0].as_str()).unwrap();
        let src = d.index_of(part.items()[0].id).unwrap();
        assert_eq!(part.value(0, k).to_bits(), d.value(src, 0).to_bits());
        assert_eq!(part.value(0, part.column_index("Here").unwrap()), 7.0);
        // Not a measurement set, or cut short.
        assert!(part.attach_values(&d.encode()).is_err());
        assert!(part.attach_values(&values[..values.len() - 2]).is_err());
    }

    #[test]
    fn binary_round_trip() {
        let mut d = sample();
        d.runs.push(json!({"model": "test"}));
        let bytes = d.encode();
        let back = Detections::decode(&bytes).unwrap();
        assert_eq!(back.items(), d.items());
        assert_eq!(back.columns(), d.columns());
        assert_eq!(back.value(0, 1), 100.0);
        assert!(back.value(1, 1).is_nan());
        assert_eq!(back.runs, d.runs);
        assert!(Detections::decode(&bytes[..bytes.len() - 3]).is_err());
        assert!(Detections::decode(b"nope").is_err());
        // The length is known without encoding, and a damaged count or a
        // stream that ends early is an error, not a request for memory.
        assert_eq!(d.encoded_len(), bytes.len());
        assert!(Detections::decode_from(&bytes[..50], bytes.len()).is_err());
        let mut damaged = Detections::new().encode();
        damaged[12..16].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(Detections::decode(&damaged).is_err());
        // New detections after a reload get fresh ids.
        let mut back = back;
        back.append(
            &[],
            vec![(
                Detection {
                    nucleus: square(0.0, 0.0, 2.0),
                    ..Default::default()
                },
                vec![],
            )],
        );
        assert_eq!(back.items()[2].id, 2);
    }

    /// #754: which measurement and cut-off gave the cells their classes, and
    /// how many cells each decided, also in a set read without the numbers.
    #[test]
    fn a_classification_is_recorded_with_its_cells() {
        let mut d = Detections::new();
        let cell = Detection {
            nucleus: square(0.0, 0.0, 2.0),
            ..Default::default()
        };
        let cols = ["DAB".to_owned(), "Area µm^2".to_owned()];
        // Two cells have no stain measurement: they keep the first rule's.
        let rows = [[0.5, 50.0], [0.1, 50.0], [f32::NAN, 50.0], [f32::NAN, 10.0]];
        d.append(
            &cols,
            rows.iter().map(|r| (cell.clone(), r.to_vec())).collect(),
        );
        let (pos, neg) = (Some("Positive"), Some("Negative"));
        d.classify_threshold("Area µm^2", 40.0, pos, neg).unwrap();
        // #1120: another cut-off moves cells; another measurement takes
        // the classes away.
        assert_eq!(d.classes_replaced("Area µm^2", 1e9, pos, neg), 0);
        assert!(d.classes_replaced("DAB", 1e9, Some("DAB+"), Some("DAB-")) > 0);
        let before = d.marks();
        d.classify_threshold("DAB", 0.2, pos, neg).unwrap();
        d.sign_classification("ann".into(), None);
        let says = |d: &Detections| -> Vec<String> {
            d.classified().iter().filter_map(|r| r.text("")).collect()
        };
        let both = [
            "Area µm² at or above 40: 1 Positive; below: 1 Negative",
            "DAB at or above 0.2: 1 Positive; below: 1 Negative",
        ];
        assert_eq!(says(&d), both);
        assert_eq!(d.classified()[1].author.as_deref(), Some("ann"));
        for bytes in [d.encode(), d.encode_compact(), d.encode_compact_outlines()] {
            assert_eq!(says(&Detections::decode(&bytes).unwrap()), both);
        }
        // Cells found later, and those given another class, are not its.
        let mut more = d.clone();
        let positive = Detection {
            class: Some("Positive".into()),
            ..cell
        };
        more.append(&cols, vec![(positive, vec![0.9, 50.0])]);
        assert_eq!(says(&more), both);
        let mut classes: Vec<_> = d.items().iter().map(|c| c.class.clone()).collect();
        classes[0] = Some("Tumor".into());
        more = d.clone();
        more.set_classes(classes);
        assert_eq!(
            says(&more)[1],
            "DAB at or above 0.2: 0 Positive; below: 1 Negative"
        );
        // A rule with no cells left is gone, and undo brings it back.
        more = d.clone();
        more.classify_threshold("Area µm^2", 20.0, pos, neg)
            .unwrap();
        assert_eq!(
            says(&more),
            ["Area µm² at or above 20: 3 Positive; below: 1 Negative"]
        );
        assert!(d.set_marks(&before));
        assert_eq!(
            says(&d),
            ["Area µm² at or above 40: 3 Positive; below: 1 Negative"]
        );
    }

    /// #449: what was cleared comes back whole, and views see both changes.
    #[test]
    fn cleared_cells_come_back_with_their_measurements() {
        let mut d = sample();
        let (csv, marks) = (d.to_csv("a", None), d.marks());
        let (generation, rev) = (d.generation(), d.cell_selection_rev());
        let before = d.exchange(Detections::new());
        assert!(d.is_empty());
        assert!(d.generation() > generation && d.cell_selection_rev() > rev);
        let (generation, rev) = (d.generation(), d.cell_selection_rev());
        let left = d.exchange(before);
        assert!(left.is_empty());
        assert_eq!(d.to_csv("a", None), csv);
        assert!(d.marks() == marks);
        assert!(d.generation() > generation && d.cell_selection_rev() > rev);
        // Cells found meanwhile and taken off again change nothing (#450).
        let before = d.clone();
        d.append(&[], vec![(Detection::default(), vec![])]);
        assert!(!d.marks().same_cells(&marks));
        let more = d.exchange(before);
        assert!(d.marks() == marks && d.set_marks(&marks));
        assert!(!more.marks().same_cells(&marks));
    }

    #[test]
    fn seen_classes_are_deterministic_and_stable() {
        let cell = |class: Option<&str>| {
            (
                Detection {
                    class: class.map(str::to_owned),
                    nucleus: vec![[0.0, 0.0], [2.0, 0.0], [2.0, 2.0]],
                    ..Default::default()
                },
                vec![],
            )
        };
        let mut d = Detections::new();
        d.append(
            &[],
            vec![
                cell(Some("Macrophages")),
                cell(None),
                cell(Some("")),
                cell(Some("Epithelial cells")),
            ],
        );
        // Initial batch is sorted alphabetically, ignoring empty/untyped.
        assert_eq!(d.seen_classes(), ["Epithelial cells", "Macrophages"]);

        // Later additions append after existing classes without shifting them.
        d.append(&[], vec![cell(Some("B cells")), cell(Some("A cells"))]);
        assert_eq!(
            d.seen_classes(),
            ["Epithelial cells", "Macrophages", "A cells", "B cells"]
        );

        // Removing cells keeps previously seen classes in place.
        d.remove_where(|x, _| x.class.as_deref() == Some("Epithelial cells"));
        assert_eq!(
            d.seen_classes(),
            ["Epithelial cells", "Macrophages", "A cells", "B cells"]
        );

        // Binary round-trip produces a deterministic sorted list of live classes.
        let mut decoded = Detections::decode(&d.encode()).unwrap();
        assert_eq!(
            decoded.seen_classes(),
            ["A cells", "B cells", "Macrophages"]
        );

        // keep_class_order puts earlier classes first and appends new ones.
        decoded.append(&[], vec![cell(Some("C cells"))]);
        decoded.keep_class_order(d.seen_classes());
        assert_eq!(
            decoded.seen_classes(),
            [
                "Epithelial cells",
                "Macrophages",
                "A cells",
                "B cells",
                "C cells"
            ]
        );

        // Exchanging a set (Undo/Redo, Clear, cell-set switch) keeps the open
        // slide's class order intact.
        let mut replacement = Detections::new();
        replacement.append(&[], vec![cell(Some("0 cells")), cell(Some("Macrophages"))]);
        let _prev = d.exchange(replacement);
        assert_eq!(
            d.seen_classes(),
            [
                "Epithelial cells",
                "Macrophages",
                "A cells",
                "B cells",
                "0 cells"
            ]
        );

        // Clearing resets the list.
        d.clear();
        assert!(d.seen_classes().is_empty());
    }
}
