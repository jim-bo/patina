//! Multiplex phenotyping: marker positivity, gating and phenotypes.
//!
//! QuPath's multiplex workflow is a single-measurement classifier per
//! marker (`Cell: CD8 mean` above a threshold is CD8 positive), chained
//! into a composite classifier that gives each cell a derived class such as
//! `CD3: CD8`. Patina keeps the same two steps and adds what QuPath leaves
//! to scripts:
//!
//! * [`MarkerGate`]: one threshold per marker on one measurement. Every
//!   cell is positive, negative or missing (no value) for every marker, and
//!   a reader can override single cells.
//! * [`Phenotype`]: named rules over the markers (`Cytotoxic T` = `CD3+
//!   CD8+`), arranged as a hierarchy (`T cell` > `Cytotoxic T`). A cell
//!   takes the most specific phenotype whose rule and whose ancestors'
//!   rules all hold. Without phenotypes, cells get QuPath's composite class
//!   (`CD3: CD8`, or `Negative`).
//! * [`Gating`]: the whole set, saved with the detections and as a JSON
//!   file, so a gating can be applied to other slides and two readers'
//!   gatings can be compared cell by cell ([`compare`]).
//!
//! Positivity exports ([`positivity_csv`]) carry the stable object ids,
//! one `Positive: <marker>` column per marker and the phenotype, so reader
//! studies can compute agreement with any tool, and [`compare`] computes
//! Cohen's kappa per marker and for the phenotype directly.

use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::analysis::Region;
use crate::detection::{Detections, csv_field, fmt_num, uuid_for};

/// The class for cells no phenotype fits, unless the gating names another.
pub const OTHER: &str = "Other";
/// The composite class of a cell positive for no marker.
pub const NEGATIVE: &str = "Negative";
/// Prefix of the positivity columns in exports.
pub const POSITIVE_PREFIX: &str = "Positive: ";

/// A threshold on one measurement that calls one marker positive.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MarkerGate {
    /// Marker name, such as `CD8`; usually the channel name.
    pub marker: String,
    /// The measurement compared with the threshold, such as
    /// `Cell: CD8 mean`.
    pub measurement: String,
    /// At or above this value the cell is positive (QuPath's rule).
    pub threshold: f32,
}

/// A named cell type defined by marker positivity.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Phenotype {
    pub name: String,
    /// Display colour; a stable colour from the name when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<[u8; 3]>,
    /// Markers that must be positive.
    #[serde(default)]
    pub positive: Vec<String>,
    /// Markers that must be negative.
    #[serde(default)]
    pub negative: Vec<String>,
    /// A broader phenotype this one refines; its rule must hold too.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
}

/// A reader's call on one cell and marker, overriding the threshold.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Override {
    /// Detection id.
    pub id: u64,
    pub marker: String,
    pub positive: bool,
}

/// Marker thresholds, phenotype rules and per-cell overrides.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Gating {
    #[serde(default)]
    pub markers: Vec<MarkerGate>,
    #[serde(default)]
    pub phenotypes: Vec<Phenotype>,
    /// Class for cells no phenotype fits; [`OTHER`] when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub overrides: Vec<Override>,
    /// Who last changed it and when, for reader studies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated: Option<String>,
}

/// Positive, negative or no value, per cell and marker.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Call {
    Negative,
    Positive,
    Missing,
}

impl Call {
    pub fn as_bool(self) -> Option<bool> {
        match self {
            Call::Positive => Some(true),
            Call::Negative => Some(false),
            Call::Missing => None,
        }
    }
}

/// Every cell's call for every marker, row-major (`cells * markers`).
#[derive(Debug, Clone, PartialEq)]
pub struct Positivity {
    pub markers: Vec<String>,
    calls: Vec<Call>,
}

impl Positivity {
    pub fn cells(&self) -> usize {
        self.calls
            .len()
            .checked_div(self.markers.len())
            .unwrap_or(0)
    }

    pub fn get(&self, cell: usize, marker: usize) -> Call {
        self.calls[cell * self.markers.len() + marker]
    }

    pub fn row(&self, cell: usize) -> &[Call] {
        let m = self.markers.len();
        &self.calls[cell * m..(cell + 1) * m]
    }

    /// How many cells are positive for marker `m`, and how many have a
    /// value at all.
    pub fn count(&self, m: usize) -> (usize, usize) {
        let mut pos = 0;
        let mut known = 0;
        for i in 0..self.cells() {
            match self.get(i, m) {
                Call::Positive => {
                    pos += 1;
                    known += 1;
                }
                Call::Negative => known += 1,
                Call::Missing => {}
            }
        }
        (pos, known)
    }
}

impl Gating {
    pub fn fallback(&self) -> &str {
        self.fallback.as_deref().unwrap_or(OTHER)
    }

    pub fn marker_index(&self, marker: &str) -> Option<usize> {
        self.markers.iter().position(|g| g.marker == marker)
    }

    /// Set a marker's gate, adding it when new.
    pub fn set_gate(&mut self, gate: MarkerGate) {
        match self.markers.iter_mut().find(|g| g.marker == gate.marker) {
            Some(g) => *g = gate,
            None => self.markers.push(gate),
        }
    }

    /// Follow channels that were renamed since the gates were set (a
    /// dataset's mapping put clean names on, or was taken off): each marker
    /// name that is no channel's now becomes the name of the channel it
    /// means ([`crate::mapping::channel_for`]). Gates themselves stay. True
    /// when something changed.
    pub fn follow_names(&mut self, channels: &[crate::ChannelInfo]) -> bool {
        let new = |old: &str| -> Option<String> {
            let i = crate::mapping::channel_for(old, channels)?;
            (channels[i].name != old).then(|| channels[i].name.clone())
        };
        let taken: Vec<String> = self.markers.iter().map(|g| g.marker.clone()).collect();
        let mut names = std::collections::BTreeMap::new();
        for old in &taken {
            // Two gates never end up under one name.
            if let Some(n) = new(old)
                && !taken.contains(&n)
                && !names.values().any(|x| *x == n)
            {
                names.insert(old.clone(), n);
            }
        }
        if names.is_empty() {
            return false;
        }
        let rename = |m: &mut String| {
            if let Some(n) = names.get(m) {
                m.clone_from(n);
            }
        };
        self.markers.iter_mut().for_each(|g| rename(&mut g.marker));
        self.overrides
            .iter_mut()
            .for_each(|o| rename(&mut o.marker));
        for p in &mut self.phenotypes {
            p.positive
                .iter_mut()
                .chain(&mut p.negative)
                .for_each(rename);
        }
        true
    }

    /// Set or replace a phenotype by name.
    pub fn set_phenotype(&mut self, p: Phenotype) {
        match self.phenotypes.iter_mut().find(|q| q.name == p.name) {
            Some(q) => *q = p,
            None => self.phenotypes.push(p),
        }
    }

    /// Set (or with `None` remove) a reader's call on one cell.
    pub fn set_override(&mut self, id: u64, marker: &str, positive: Option<bool>) {
        self.overrides
            .retain(|o| !(o.id == id && o.marker == marker));
        if let Some(p) = positive {
            self.overrides.push(Override {
                id,
                marker: marker.to_owned(),
                positive: p,
            });
        }
    }

    /// Problems that stop the gating from being applied: unknown markers in
    /// rules, unknown or circular parents, duplicate names.
    pub fn validate(&self) -> Result<(), String> {
        let mut seen = std::collections::HashSet::new();
        for g in &self.markers {
            if g.marker.trim().is_empty() {
                return Err("a marker gate has no marker name".into());
            }
            if !seen.insert(g.marker.as_str()) {
                return Err(format!("marker {:?} is gated twice", g.marker));
            }
            if !g.threshold.is_finite() {
                return Err(format!("marker {:?} has no threshold", g.marker));
            }
        }
        let mut names = std::collections::HashSet::new();
        for p in &self.phenotypes {
            if p.name.trim().is_empty() {
                return Err("a phenotype has no name".into());
            }
            if !names.insert(p.name.as_str()) {
                return Err(format!("phenotype {:?} is defined twice", p.name));
            }
            for m in p.positive.iter().chain(&p.negative) {
                if self.marker_index(m).is_none() {
                    return Err(format!(
                        "phenotype {:?} uses marker {m:?}, which has no gate",
                        p.name
                    ));
                }
            }
        }
        for p in &self.phenotypes {
            let mut at = p;
            let mut depth = 0;
            while let Some(parent) = &at.parent {
                at = self
                    .phenotypes
                    .iter()
                    .find(|q| &q.name == parent)
                    .ok_or_else(|| {
                        format!("phenotype {:?} has unknown parent {parent:?}", p.name)
                    })?;
                depth += 1;
                if depth > self.phenotypes.len() {
                    return Err(format!("phenotype {:?} is its own ancestor", p.name));
                }
            }
        }
        Ok(())
    }

    /// Every cell's call for every gated marker.
    pub fn positivity(&self, dets: &Detections) -> Result<Positivity, String> {
        let cols: Vec<usize> = self
            .markers
            .iter()
            .map(|g| {
                dets.column_index(&g.measurement).ok_or_else(|| {
                    format!(
                        "marker {:?}: no measurement named {:?}",
                        g.marker, g.measurement
                    )
                })
            })
            .collect::<Result<_, _>>()?;
        let m = self.markers.len();
        let mut calls = Vec::with_capacity(dets.len() * m);
        for i in 0..dets.len() {
            for (g, &c) in self.markers.iter().zip(&cols) {
                let v = dets.value(i, c);
                calls.push(if v.is_nan() {
                    Call::Missing
                } else if v >= g.threshold {
                    Call::Positive
                } else {
                    Call::Negative
                });
            }
        }
        if !self.overrides.is_empty() {
            let index: HashMap<u64, usize> = dets
                .items()
                .iter()
                .enumerate()
                .map(|(i, d)| (d.id, i))
                .collect();
            for o in &self.overrides {
                if let (Some(&i), Some(k)) = (index.get(&o.id), self.marker_index(&o.marker)) {
                    calls[i * m + k] = if o.positive {
                        Call::Positive
                    } else {
                        Call::Negative
                    };
                }
            }
        }
        Ok(Positivity {
            markers: self.markers.iter().map(|g| g.marker.clone()).collect(),
            calls,
        })
    }

    fn rule_holds(&self, p: &Phenotype, row: &[Call]) -> bool {
        let is = |m: &String, want: Call| {
            self.marker_index(m)
                .is_some_and(|k| row.get(k).copied() == Some(want))
        };
        p.positive.iter().all(|m| is(m, Call::Positive))
            && p.negative.iter().all(|m| is(m, Call::Negative))
    }

    /// The class of a cell with these calls: the most specific phenotype
    /// that fits, the fallback when none does, or the composite class when
    /// there are no phenotypes.
    pub fn class_of(&self, row: &[Call]) -> String {
        if self.phenotypes.is_empty() {
            return self.composite_class(row);
        }
        let mut parent: Option<&str> = None;
        let mut found: Option<&str> = None;
        loop {
            let next = self
                .phenotypes
                .iter()
                .filter(|p| p.parent.as_deref() == parent)
                .find(|p| self.rule_holds(p, row));
            match next {
                Some(p) => {
                    found = Some(&p.name);
                    parent = Some(&p.name);
                }
                None => break,
            }
        }
        found.unwrap_or(self.fallback()).to_owned()
    }

    /// QuPath's derived class: the positive markers in gate order, joined
    /// with `": "`, or [`NEGATIVE`].
    pub fn composite_class(&self, row: &[Call]) -> String {
        let pos: Vec<&str> = self
            .markers
            .iter()
            .zip(row)
            .filter(|(_, c)| **c == Call::Positive)
            .map(|(g, _)| g.marker.as_str())
            .collect();
        if pos.is_empty() {
            NEGATIVE.to_owned()
        } else {
            pos.join(": ")
        }
    }

    /// Every cell's class.
    pub fn classes(&self, dets: &Detections) -> Result<(Positivity, Vec<String>), String> {
        self.validate()?;
        let pos = self.positivity(dets)?;
        let classes = (0..pos.cells())
            .map(|i| self.class_of(pos.row(i)))
            .collect();
        Ok((pos, classes))
    }

    /// Classify every detection and keep this gating with them. Returns
    /// how many cells got each class.
    pub fn apply(&self, dets: &mut Detections) -> Result<BTreeMap<String, usize>, String> {
        let (_, classes) = self.classes(dets)?;
        let mut counts = BTreeMap::new();
        for c in &classes {
            *counts.entry(c.clone()).or_insert(0) += 1;
        }
        dets.set_classes(classes.into_iter().map(Some).collect());
        dets.explore.classified.clear();
        dets.gating = Some(self.clone());
        Ok(counts)
    }

    /// The colour of a phenotype, when it has one.
    pub fn color_of(&self, name: &str) -> Option<[u8; 3]> {
        self.phenotypes
            .iter()
            .find(|p| p.name == name)
            .and_then(|p| p.color)
    }

    /// The gating as a JSON value with a format tag, for files.
    pub fn to_json(&self) -> Value {
        let mut v = serde_json::to_value(self).unwrap_or(Value::Null);
        if let Some(o) = v.as_object_mut() {
            o.insert("format".into(), json!("patina-gating"));
            o.insert("version".into(), json!(1));
        }
        v
    }

    pub fn from_json(v: &Value) -> Result<Gating, String> {
        serde_json::from_value(v.clone()).map_err(|e| format!("not a gating: {e}"))
    }
}

// ---- thresholds ----

/// How to pick a threshold automatically from a marker's values.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum AutoMethod {
    /// Otsu's method on the values.
    Otsu,
    /// Otsu's method on `ln(1 + v)`, better for the long right tail of most
    /// marker intensities.
    OtsuLog,
    /// This percentile (0 to 100) of the values.
    Percentile(f64),
}

impl AutoMethod {
    pub fn parse(s: &str) -> Result<AutoMethod, String> {
        match s {
            "otsu" => Ok(AutoMethod::Otsu),
            "otsu-log" | "otsu_log" => Ok(AutoMethod::OtsuLog),
            _ => s
                .strip_prefix("percentile:")
                .and_then(|p| p.parse::<f64>().ok())
                .filter(|p| (0.0..=100.0).contains(p))
                .map(AutoMethod::Percentile)
                .ok_or_else(|| {
                    format!("unknown method {s:?}; use otsu, otsu-log or percentile:<0-100>")
                }),
        }
    }
}

/// A threshold for `values` (NaN ignored); `None` with fewer than two
/// distinct values.
pub fn auto_threshold(values: &[f32], method: AutoMethod) -> Option<f32> {
    let mut v: Vec<f64> = values
        .iter()
        .filter(|x| x.is_finite())
        .map(|&x| f64::from(x))
        .collect();
    if v.len() < 2 {
        return None;
    }
    v.sort_by(f64::total_cmp);
    if let AutoMethod::Percentile(p) = method {
        let k = ((p / 100.0) * (v.len() - 1) as f64).round() as usize;
        return Some(v[k.min(v.len() - 1)] as f32);
    }
    let log = method == AutoMethod::OtsuLog;
    let f = |x: f64| if log { x.max(0.0).ln_1p() } else { x };
    let inv = |y: f64| if log { y.exp_m1() } else { y };
    // On log scale, ln(1 + v) stretches the gap between a small tail of
    // out-of-frame zero/near-zero cells and a positive camera dark offset
    // across several log units, which can outweigh the real background vs
    // positive split. Clamp the lower bound at the 2nd percentile for large
    // distributions (falling back to min if that collapses the range), while
    // leaving genuinely zero-inflated channels (where p2 == 0) untouched.
    let lo_idx = if log && v.len() >= 100 {
        ((0.02 * (v.len() - 1) as f64).round() as usize).min(v.len() - 1)
    } else {
        0
    };
    let mut lo = f(v[lo_idx]);
    let hi = f(v[v.len() - 1]);
    if hi <= lo {
        lo = f(v[0]);
        if hi <= lo {
            return None;
        }
    }
    const BINS: usize = 256;
    let mut hist = [0f64; BINS];
    for &x in &v {
        let fx = f(x).clamp(lo, hi);
        let b = (((fx - lo) / (hi - lo)) * BINS as f64) as usize;
        hist[b.min(BINS - 1)] += 1.0;
    }
    let total = v.len() as f64;
    let sum_all: f64 = hist.iter().enumerate().map(|(i, h)| i as f64 * h).sum();
    let (mut w0, mut sum0, mut best, mut best_k) = (0.0, 0.0, -1.0, 0usize);
    for (k, h) in hist.iter().enumerate().take(BINS - 1) {
        w0 += h;
        sum0 += k as f64 * h;
        let w1 = total - w0;
        if w0 == 0.0 || w1 == 0.0 {
            continue;
        }
        let (m0, m1) = (sum0 / w0, (sum_all - sum0) / w1);
        let between = w0 * w1 * (m0 - m1) * (m0 - m1);
        if between > best {
            best = between;
            best_k = k;
        }
    }
    // The threshold sits at the top edge of the last bin of the low class.
    Some(inv(lo + (best_k + 1) as f64 / BINS as f64 * (hi - lo)) as f32)
}

/// A histogram of `values` over `bins` equal bins from the smallest to the
/// largest finite value, on `ln(1 + v)` when `log`. Returns the bin edges
/// (in value units, `bins + 1` of them) and counts.
pub fn histogram(values: &[f32], bins: usize, log: bool) -> (Vec<f64>, Vec<u32>) {
    let f = |x: f64| if log { x.max(0.0).ln_1p() } else { x };
    let inv = |y: f64| if log { y.exp_m1() } else { y };
    let fin: Vec<f64> = values
        .iter()
        .filter(|x| x.is_finite())
        .map(|&x| f(f64::from(x)))
        .collect();
    let bins = bins.max(1);
    if fin.is_empty() {
        return (vec![0.0; bins + 1], vec![0; bins]);
    }
    let lo = fin.iter().copied().fold(f64::INFINITY, f64::min);
    let mut hi = fin.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    if hi <= lo {
        hi = lo + 1.0;
    }
    let mut counts = vec![0u32; bins];
    for x in fin {
        let b = (((x - lo) / (hi - lo)) * bins as f64) as usize;
        counts[b.min(bins - 1)] += 1;
    }
    let edges = (0..=bins)
        .map(|i| inv(lo + (hi - lo) * i as f64 / bins as f64))
        .collect();
    (edges, counts)
}

// ---- counts per region ----

/// Cell counts and densities inside one region.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RegionCounts {
    pub name: String,
    /// Annotation id, when the region is an annotation.
    pub id: Option<String>,
    /// Area in µm² (px² when the pixel size is unknown); `None` for the
    /// whole slide.
    pub area: Option<f64>,
    pub area_unit: &'static str,
    pub cells: usize,
    /// Cells per class (phenotype).
    pub classes: BTreeMap<String, usize>,
    /// Positive cells per marker.
    pub positive: BTreeMap<String, usize>,
    /// Cells per mm² for each class, when the area is known in µm.
    pub density_per_mm2: BTreeMap<String, f64>,
}

/// Count cells (by centroid) in each region, by class and by positive
/// marker. `regions` pairs a name and optional annotation id with a region
/// and its area in slide pixels² (`None` for no area, such as the whole
/// slide).
pub fn region_counts(
    dets: &Detections,
    positivity: Option<&Positivity>,
    regions: &[(String, Option<String>, Region, Option<f64>)],
    microns_per_pixel: Option<f64>,
) -> Vec<RegionCounts> {
    regions
        .iter()
        .map(|(name, id, region, area_px)| {
            let b = region.bounds;
            let mut classes = BTreeMap::new();
            let mut positive: BTreeMap<String, usize> = BTreeMap::new();
            if let Some(p) = positivity {
                for m in &p.markers {
                    positive.insert(m.clone(), 0);
                }
            }
            let mut cells = 0;
            for i in dets.in_rect([b[0] as f32, b[1] as f32, b[2] as f32, b[3] as f32]) {
                let c = dets.centroid(i);
                if !region.contains([f64::from(c[0]), f64::from(c[1])]) {
                    continue;
                }
                cells += 1;
                let class = dets.items()[i].class.clone().unwrap_or_default();
                *classes.entry(class).or_insert(0) += 1;
                if let Some(p) = positivity {
                    for (k, m) in p.markers.iter().enumerate() {
                        if p.get(i, k) == Call::Positive {
                            *positive.get_mut(m).expect("marker") += 1;
                        }
                    }
                }
            }
            let (area, unit) = match (area_px, microns_per_pixel) {
                (Some(a), Some(m)) => (Some(a * m * m), "µm^2"),
                (Some(a), None) => (Some(*a), "px^2"),
                (None, Some(_)) => (None, "µm^2"),
                (None, None) => (None, "px^2"),
            };
            let mut density_per_mm2 = BTreeMap::new();
            if let (Some(a), "µm^2") = (area, unit)
                && a > 0.0
            {
                let mm2 = a / 1e6;
                density_per_mm2.insert("All cells".to_owned(), cells as f64 / mm2);
                for (k, n) in &classes {
                    density_per_mm2.insert(k.clone(), *n as f64 / mm2);
                }
            }
            RegionCounts {
                name: name.clone(),
                id: id.clone(),
                area,
                area_unit: unit,
                cells,
                classes,
                positive,
                density_per_mm2,
            }
        })
        .collect()
}

/// Region counts as CSV: one row per region and class, with count,
/// fraction of the region's cells and density, then one row per region and
/// positive marker.
pub fn region_counts_csv(image: &str, counts: &[RegionCounts]) -> String {
    let mut out = String::from(
        "Image,Region,Region ID,Area,Area unit,Kind,Name,Count,Fraction of cells,Density per mm^2\n",
    );
    for r in counts {
        let mut line = |kind: &str, name: &str, n: usize, density: Option<f64>| {
            let frac = if r.cells > 0 {
                n as f64 / r.cells as f64
            } else {
                f64::NAN
            };
            let row = [
                csv_field(image),
                csv_field(&r.name),
                csv_field(r.id.as_deref().unwrap_or("")),
                r.area.map(fmt_num).unwrap_or_default(),
                r.area_unit.to_owned(),
                kind.to_owned(),
                csv_field(name),
                n.to_string(),
                fmt_num(frac),
                density.map(fmt_num).unwrap_or_default(),
            ];
            out.push_str(&row.join(","));
            out.push('\n');
        };
        line(
            "all",
            "All cells",
            r.cells,
            r.density_per_mm2.get("All cells").copied(),
        );
        for (k, n) in &r.classes {
            line("class", k, *n, r.density_per_mm2.get(k).copied());
        }
        for (m, n) in &r.positive {
            let d = r.area.filter(|a| *a > 0.0 && r.area_unit == "µm^2");
            line("positive", m, *n, d.map(|a| *n as f64 / (a / 1e6)));
        }
    }
    out
}

// ---- export and comparison ----

/// One row per cell: Image, Object ID, Parent, centroid, Class, then
/// `Positive: <marker>` (1, 0, or empty when the cell has no value) and the
/// measurement each marker was gated on.
pub fn positivity_csv(
    dets: &Detections,
    gating: &Gating,
    image: &str,
    microns_per_pixel: Option<f64>,
) -> Result<String, String> {
    let (pos, classes) = gating.classes(dets)?;
    let (cx, cy, scale) = match microns_per_pixel {
        Some(m) => ("Centroid X µm", "Centroid Y µm", m),
        None => ("Centroid X px", "Centroid Y px", 1.0),
    };
    let mut head: Vec<String> = ["Image", "Object ID", "Parent", cx, cy, "Class"]
        .iter()
        .map(|s| csv_field(s))
        .collect();
    head.extend(
        gating
            .markers
            .iter()
            .map(|g| csv_field(&format!("{POSITIVE_PREFIX}{}", g.marker))),
    );
    let cols: Vec<usize> = gating
        .markers
        .iter()
        .filter_map(|g| dets.column_index(&g.measurement))
        .collect();
    head.extend(gating.markers.iter().map(|g| csv_field(&g.measurement)));
    let mut out = head.join(",");
    out.push('\n');
    for (i, d) in dets.items().iter().enumerate() {
        let c = dets.centroid(i);
        let mut row = vec![
            csv_field(image),
            uuid_for(d.id),
            csv_field(d.parent.as_deref().unwrap_or("")),
            fmt_num(f64::from(c[0]) * scale),
            fmt_num(f64::from(c[1]) * scale),
            csv_field(&classes[i]),
        ];
        row.extend(pos.row(i).iter().map(|c| match c {
            Call::Positive => "1".to_owned(),
            Call::Negative => "0".to_owned(),
            Call::Missing => String::new(),
        }));
        row.extend(cols.iter().map(|&c| fmt_num(f64::from(dets.value(i, c)))));
        out.push_str(&row.join(","));
        out.push('\n');
    }
    Ok(out)
}

/// One cell's calls (in marker order) and class.
pub type CellCalls = (Vec<Option<bool>>, Option<String>);

/// One reader's (or one gating's) calls: per object id, per-marker calls
/// and a class.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Calls {
    pub markers: Vec<String>,
    /// Object id (as exported) → (calls in `markers` order, class).
    pub cells: BTreeMap<String, CellCalls>,
}

impl Calls {
    /// The calls a gating makes on these detections.
    pub fn from_gating(dets: &Detections, gating: &Gating) -> Result<Calls, String> {
        let (pos, classes) = gating.classes(dets)?;
        let cells = dets
            .items()
            .iter()
            .enumerate()
            .map(|(i, d)| {
                (
                    uuid_for(d.id),
                    (
                        pos.row(i).iter().map(|c| c.as_bool()).collect(),
                        Some(classes[i].clone()),
                    ),
                )
            })
            .collect();
        Ok(Calls {
            markers: pos.markers,
            cells,
        })
    }

    /// Read a [`positivity_csv`] export (or any CSV with an `Object ID`
    /// column, `Positive: <marker>` columns and optionally `Class`).
    pub fn from_csv(text: &str) -> Result<Calls, String> {
        let mut rows = parse_csv(text).into_iter();
        let head = rows.next().ok_or("the CSV is empty")?;
        let id = head
            .iter()
            .position(|h| h == "Object ID")
            .ok_or("the CSV has no \"Object ID\" column")?;
        let class = head.iter().position(|h| h == "Class");
        let marker_cols: Vec<(usize, String)> = head
            .iter()
            .enumerate()
            .filter_map(|(i, h)| h.strip_prefix(POSITIVE_PREFIX).map(|m| (i, m.to_owned())))
            .collect();
        if marker_cols.is_empty() && class.is_none() {
            return Err("the CSV has no \"Positive: <marker>\" or \"Class\" columns".into());
        }
        let mut cells = BTreeMap::new();
        for r in rows {
            let Some(oid) = r.get(id).filter(|s| !s.is_empty()) else {
                continue;
            };
            let calls = marker_cols
                .iter()
                .map(|(i, _)| match r.get(*i).map(|s| s.trim()) {
                    Some("1" | "true" | "TRUE" | "Positive" | "+") => Some(true),
                    Some("0" | "false" | "FALSE" | "Negative" | "-") => Some(false),
                    _ => None,
                })
                .collect();
            let c = class.and_then(|c| r.get(c)).cloned();
            cells.insert(oid.clone(), (calls, c));
        }
        Ok(Calls {
            markers: marker_cols.into_iter().map(|(_, m)| m).collect(),
            cells,
        })
    }
}

/// Agreement between two readers on one marker or on the class.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Agreement {
    pub name: String,
    /// Cells both readers called.
    pub cells: usize,
    /// Fraction of those cells called the same.
    pub agreement: f64,
    /// Cohen's kappa; `None` when chance agreement is 1 (both readers gave
    /// every cell the same single call).
    pub kappa: Option<f64>,
    /// Positive fraction for each reader (markers only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub positive_a: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub positive_b: Option<f64>,
    /// The 2 × 2 table (markers) as `[[both neg, a neg b pos], [a pos b
    /// neg, both pos]]`, or the class confusion counts.
    pub table: Value,
}

/// Cohen's kappa from paired labels.
pub fn cohen_kappa<T: Ord + Clone>(pairs: &[(T, T)]) -> (f64, Option<f64>) {
    let n = pairs.len() as f64;
    if pairs.is_empty() {
        return (f64::NAN, None);
    }
    let agree = pairs.iter().filter(|(a, b)| a == b).count() as f64 / n;
    let mut ma: BTreeMap<T, f64> = BTreeMap::new();
    let mut mb: BTreeMap<T, f64> = BTreeMap::new();
    for (a, b) in pairs {
        *ma.entry(a.clone()).or_insert(0.0) += 1.0;
        *mb.entry(b.clone()).or_insert(0.0) += 1.0;
    }
    let pe: f64 = ma
        .iter()
        .map(|(k, ca)| ca / n * mb.get(k).copied().unwrap_or(0.0) / n)
        .sum();
    let kappa = if (1.0 - pe).abs() < 1e-12 {
        None
    } else {
        Some((agree - pe) / (1.0 - pe))
    };
    (agree, kappa)
}

/// Compare two readers cell by cell: per marker both called, and the class.
/// Cells are matched by object id; markers by name.
pub fn compare(a: &Calls, b: &Calls) -> Value {
    let shared: Vec<String> = a
        .markers
        .iter()
        .filter(|m| b.markers.contains(m))
        .cloned()
        .collect();
    let both: Vec<(&String, &CellCalls)> = a
        .cells
        .iter()
        .filter(|(id, _)| b.cells.contains_key(*id))
        .collect();
    let mut markers = Vec::new();
    for m in &shared {
        let ia = a.markers.iter().position(|x| x == m).expect("marker");
        let ib = b.markers.iter().position(|x| x == m).expect("marker");
        let pairs: Vec<(bool, bool)> = both
            .iter()
            .filter_map(|(id, (ca, _))| {
                let cb = &b.cells[*id].0;
                Some((
                    ca.get(ia).copied().flatten()?,
                    cb.get(ib).copied().flatten()?,
                ))
            })
            .collect();
        let (agree, kappa) = cohen_kappa(&pairs);
        let mut t = [[0usize; 2]; 2];
        for (x, y) in &pairs {
            t[usize::from(*x)][usize::from(*y)] += 1;
        }
        let n = pairs.len().max(1) as f64;
        markers.push(Agreement {
            name: m.clone(),
            cells: pairs.len(),
            agreement: agree,
            kappa,
            positive_a: Some((t[1][0] + t[1][1]) as f64 / n),
            positive_b: Some((t[0][1] + t[1][1]) as f64 / n),
            table: json!(t),
        });
    }
    let class_pairs: Vec<(String, String)> = both
        .iter()
        .filter_map(|(id, (_, ka))| Some((ka.clone()?, b.cells[*id].1.clone()?)))
        .collect();
    let class = (!class_pairs.is_empty()).then(|| {
        let (agree, kappa) = cohen_kappa(&class_pairs);
        let mut table: BTreeMap<String, BTreeMap<String, usize>> = BTreeMap::new();
        for (x, y) in &class_pairs {
            *table
                .entry(x.clone())
                .or_default()
                .entry(y.clone())
                .or_insert(0) += 1;
        }
        Agreement {
            name: "Class".into(),
            cells: class_pairs.len(),
            agreement: agree,
            kappa,
            positive_a: None,
            positive_b: None,
            table: json!(table),
        }
    });
    let finite = |v: f64| if v.is_finite() { json!(v) } else { Value::Null };
    let kappas: Vec<f64> = markers.iter().filter_map(|m| m.kappa).collect();
    json!({
        "cells_a": a.cells.len(),
        "cells_b": b.cells.len(),
        "cells_matched": both.len(),
        "markers": markers,
        "markers_only_in_a": a.markers.iter().filter(|m| !b.markers.contains(m)).collect::<Vec<_>>(),
        "markers_only_in_b": b.markers.iter().filter(|m| !a.markers.contains(m)).collect::<Vec<_>>(),
        "mean_marker_kappa": finite(if kappas.is_empty() { f64::NAN } else { kappas.iter().sum::<f64>() / kappas.len() as f64 }),
        "class": class,
    })
}

/// A small CSV reader: commas, double quotes, `""` escapes, CRLF.
pub fn parse_csv(text: &str) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = text.trim_start_matches('\u{feff}').chars().peekable();
    while let Some(ch) = chars.next() {
        if quoted {
            match ch {
                '"' if chars.peek() == Some(&'"') => {
                    chars.next();
                    field.push('"');
                }
                '"' => quoted = false,
                _ => field.push(ch),
            }
            continue;
        }
        match ch {
            '"' => quoted = true,
            ',' => row.push(std::mem::take(&mut field)),
            '\r' => {}
            '\n' => {
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
            }
            _ => field.push(ch),
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows.retain(|r| !(r.len() == 1 && r[0].is_empty()));
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detection::Detection;

    fn square(x: f32, y: f32) -> Vec<[f32; 2]> {
        vec![[x, y], [x + 4.0, y], [x + 4.0, y + 4.0], [x, y + 4.0]]
    }

    /// Six cells in a row with CD3 and CD8 values.
    fn cells() -> Detections {
        let cols = vec!["Cell: CD3 mean".to_owned(), "Cell: CD8 mean".to_owned()];
        let vals = [
            [10.0, 1.0],
            [12.0, 9.0],
            [1.0, 1.0],
            [11.0, 2.0],
            [0.5, 8.0],
            [f32::NAN, 1.0],
        ];
        let mut d = Detections::new();
        d.append(
            &cols,
            vals.iter()
                .enumerate()
                .map(|(i, v)| {
                    (
                        Detection {
                            nucleus: square(i as f32 * 10.0, 0.0),
                            ..Default::default()
                        },
                        v.to_vec(),
                    )
                })
                .collect(),
        );
        d
    }

    fn gating() -> Gating {
        Gating {
            markers: vec![
                MarkerGate {
                    marker: "CD3".into(),
                    measurement: "Cell: CD3 mean".into(),
                    threshold: 5.0,
                },
                MarkerGate {
                    marker: "CD8".into(),
                    measurement: "Cell: CD8 mean".into(),
                    threshold: 5.0,
                },
            ],
            ..Default::default()
        }
    }

    #[test]
    fn composite_classes_follow_qupath() {
        let mut d = cells();
        let counts = gating().apply(&mut d).unwrap();
        let classes: Vec<_> = d.items().iter().map(|x| x.class.clone().unwrap()).collect();
        assert_eq!(
            classes,
            ["CD3", "CD3: CD8", "Negative", "CD3", "CD8", "Negative"]
        );
        assert_eq!(counts["CD3"], 2);
        assert!(d.gating.is_some());
        let p = gating().positivity(&d).unwrap();
        assert_eq!(p.get(5, 0), Call::Missing);
        assert_eq!(p.count(0), (3, 5));
    }

    #[test]
    fn phenotype_hierarchy_picks_the_most_specific() {
        let mut g = gating();
        g.phenotypes = vec![
            Phenotype {
                name: "T cell".into(),
                positive: vec!["CD3".into()],
                ..Default::default()
            },
            Phenotype {
                name: "Cytotoxic T".into(),
                positive: vec!["CD8".into()],
                parent: Some("T cell".into()),
                ..Default::default()
            },
            Phenotype {
                name: "Helper-like T".into(),
                negative: vec!["CD8".into()],
                parent: Some("T cell".into()),
                ..Default::default()
            },
        ];
        let mut d = cells();
        g.apply(&mut d).unwrap();
        let classes: Vec<_> = d.items().iter().map(|x| x.class.clone().unwrap()).collect();
        // CD8+ CD3- is not a T cell, so falls back to Other.
        assert_eq!(
            classes,
            [
                "Helper-like T",
                "Cytotoxic T",
                "Other",
                "Helper-like T",
                "Other",
                "Other"
            ]
        );
    }

    #[test]
    fn overrides_win_and_validation_catches_mistakes() {
        let mut g = gating();
        let d = cells();
        let id = d.items()[2].id;
        g.set_override(id, "CD3", Some(true));
        assert_eq!(g.positivity(&d).unwrap().get(2, 0), Call::Positive);
        g.set_override(id, "CD3", None);
        assert_eq!(g.positivity(&d).unwrap().get(2, 0), Call::Negative);

        g.phenotypes.push(Phenotype {
            name: "B".into(),
            positive: vec!["CD20".into()],
            ..Default::default()
        });
        assert!(g.validate().unwrap_err().contains("CD20"));
        g.phenotypes = vec![
            Phenotype {
                name: "a".into(),
                parent: Some("b".into()),
                ..Default::default()
            },
            Phenotype {
                name: "b".into(),
                parent: Some("a".into()),
                ..Default::default()
            },
        ];
        assert!(g.validate().unwrap_err().contains("ancestor"));
        let mut bad = gating();
        bad.markers[1].measurement = "nope".into();
        assert!(bad.positivity(&d).unwrap_err().contains("nope"));
    }

    #[test]
    fn otsu_splits_two_populations() {
        let mut v: Vec<f32> = (0..500).map(|i| 10.0 + (i % 7) as f32).collect();
        v.extend((0..200).map(|i| 200.0 + (i % 11) as f32));
        for m in [AutoMethod::Otsu, AutoMethod::OtsuLog] {
            let t = auto_threshold(&v, m).unwrap();
            assert!(t > 16.0 && t < 200.0, "{m:?}: {t}");
        }
        assert_eq!(
            auto_threshold(&v, AutoMethod::Percentile(100.0)).unwrap(),
            210.0
        );
        assert!(auto_threshold(&[1.0], AutoMethod::Otsu).is_none());
        assert_eq!(
            AutoMethod::parse("percentile:95").unwrap(),
            AutoMethod::Percentile(95.0)
        );
        assert!(AutoMethod::parse("magic").is_err());
        let (edges, counts) = histogram(&v, 10, false);
        assert_eq!(edges.len(), 11);
        assert_eq!(counts.iter().sum::<u32>(), 700);
    }

    #[test]
    fn otsu_log_ignores_left_tail_zero_spike() {
        // 1% out-of-frame zero/near-zero cells, 93% camera-offset background,
        // and 6% bright positive cells (as seen on Orion multiplex channels).
        let mut v: Vec<f32> = (0..10).map(|i| (i % 4) as f32).collect();
        v.extend((0..930).map(|i| 220.0 + (i % 80) as f32));
        v.extend((0..60).map(|i| 900.0 + (i % 1100) as f32));
        let t = auto_threshold(&v, AutoMethod::OtsuLog).unwrap();
        assert!(
            t > 300.0 && t < 900.0,
            "OtsuLog should split background from positives, not zeros from background: got {t}"
        );
    }

    #[test]
    fn otsu_log_still_splits_legitimate_zero_background() {
        // Genuinely zero-inflated channel (70% zeros, 30% positives) must still split.
        let mut v = vec![0.0f32; 700];
        v.extend((0..300).map(|i| 50.0 + (i % 100) as f32));
        let t = auto_threshold(&v, AutoMethod::OtsuLog).unwrap();
        assert!(t > 0.0 && t < 50.0, "got {t}");

        // Small arrays (<100) are not percentile-clamped.
        let small = [0.0f32, 0.0, 0.0, 100.0, 110.0, 120.0];
        let ts = auto_threshold(&small, AutoMethod::OtsuLog).unwrap();
        assert!(ts > 0.0 && ts < 100.0, "got {ts}");
    }

    #[test]
    fn counts_per_region_with_density() {
        let mut d = cells();
        let g = gating();
        g.apply(&mut d).unwrap();
        let p = g.positivity(&d).unwrap();
        // The first three cells (centroids at x = 2, 12, 22).
        let r = Region::rect(0.0, 0.0, 30.0, 10.0);
        let out = region_counts(
            &d,
            Some(&p),
            &[("left".into(), Some("a1".into()), r, Some(300.0))],
            Some(0.5),
        );
        assert_eq!(out[0].cells, 3);
        assert_eq!(out[0].classes["CD3"], 1);
        assert_eq!(out[0].positive["CD3"], 2);
        assert_eq!(out[0].area, Some(75.0));
        let dens = out[0].density_per_mm2["All cells"];
        assert!((dens - 3.0 / 75e-6).abs() < 1e-6);
        let csv = region_counts_csv("img", &out);
        assert!(csv.contains("img,left,a1,75,µm^2,class,CD3: CD8,1,"));
    }

    #[test]
    fn export_round_trips_and_compares() {
        let mut d = cells();
        let a = gating();
        a.apply(&mut d).unwrap();
        let csv = positivity_csv(&d, &a, "slide 1", None).unwrap();
        let head = csv.lines().next().unwrap();
        assert!(head.starts_with(
            "Image,Object ID,Parent,Centroid X px,Centroid Y px,Class,Positive: CD3,Positive: CD8"
        ));
        let ca = Calls::from_csv(&csv).unwrap();
        assert_eq!(ca, Calls::from_gating(&d, &a).unwrap());
        assert_eq!(ca.cells.len(), 6);

        // Reader B is stricter on CD8.
        let mut b = gating();
        b.markers[1].threshold = 8.5;
        let cb = Calls::from_gating(&d, &b).unwrap();
        let r = compare(&ca, &cb);
        assert_eq!(r["cells_matched"], 6);
        let cd3 = &r["markers"][0];
        assert_eq!(cd3["name"], "CD3");
        assert_eq!(cd3["kappa"], 1.0);
        assert_eq!(cd3["cells"], 5);
        let cd8 = &r["markers"][1];
        assert_eq!(cd8["table"], json!([[4, 0], [1, 1]]));
        let k = cd8["kappa"].as_f64().unwrap();
        // po = 5/6, pe = (4/6)(5/6) + (2/6)(1/6) = 22/36 → κ = (30-22)/(36-22).
        assert!((k - 8.0 / 14.0).abs() < 1e-9, "{k}");
        assert_eq!(r["class"]["cells"], 6);
    }

    #[test]
    fn kappa_edge_cases_and_csv_quotes() {
        assert_eq!(cohen_kappa(&[(true, true), (true, true)]), (1.0, None));
        let rows = parse_csv("a,\"b,c\",\"d\"\"e\"\r\n1,2,3\n");
        assert_eq!(rows, vec![vec!["a", "b,c", "d\"e"], vec!["1", "2", "3"]]);
        assert!(Calls::from_csv("x,y\n1,2\n").is_err());
    }

    #[test]
    fn gating_survives_json_and_detection_storage() {
        let mut d = cells();
        let mut g = gating();
        g.phenotypes.push(Phenotype {
            name: "T".into(),
            color: Some([1, 2, 3]),
            positive: vec!["CD3".into()],
            ..Default::default()
        });
        g.apply(&mut d).unwrap();
        let back = Detections::decode(&d.encode()).unwrap();
        assert_eq!(back.gating.as_ref(), Some(&g));
        let j = g.to_json();
        assert_eq!(j["format"], "patina-gating");
        assert_eq!(Gating::from_json(&j).unwrap(), g);
        assert_eq!(g.color_of("T"), Some([1, 2, 3]));
    }
}
