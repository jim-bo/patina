//! The cells of a project's slides in numbers, one row for each slide, so
//! that they stand beside what else is known about the patients
//! ([`crate::measured`]): how many cells there are, the share of each class,
//! and how many there are for each mm².
//!
//! A density needs an area. It is the area of the outlines the cells are
//! counted in, and only where the cells were looked for in all of it. A
//! detection over a whole slide has looked at bare glass too, so without
//! outlines there is no density.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use geo::{Area, BooleanOps, MultiPolygon, Rect};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::analysis::Region;
use crate::annotation::{Annotation, difference, union_all};
use crate::clinical::{CountedCells, Measured, Origin, Row, Table, case_of};
use crate::detection::Detections;
use crate::multiplex::{RegionCounts, region_counts};
use crate::project::Slide;
use crate::spatial::groups::{self, Mixes, Model};
use crate::spatial::{self, Settings, Spatial};

const SLIDE: &str = "Slide";
const BY: &str = "Cells found by";
const CHECKED: &str = "Cells checked by a person";
const AREA: &str = "Area counted";
const CELLS: &str = "Cells counted";
const ALL: &str = "All cells";
const SHARE: &str = ": share of cells";
const DENSITY: &str = ": density";
const PER_MM2: &str = "per mm²";

/// Farther than any slide reaches, in its pixels.
const EVERYWHERE: f64 = 1e8;

/// Slides named in a report.
const NAMED: usize = 50;

/// How much of the outlined area may lie outside what was searched, for
/// edges drawn a pixel apart.
const MISSED: f64 = 0.01;

/// The cells of one slide.
#[derive(Debug, Clone, PartialEq)]
pub struct Counted {
    /// What found them.
    pub by: String,
    /// Whether a person checked them: "no", or "not stated" for cells that
    /// came with a dataset or a file.
    pub checked: &'static str,
    pub counts: RegionCounts,
    /// Why there is no density.
    pub no_density: Option<&'static str>,
}

/// A slide that gave no numbers, or none for each mm², and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Left {
    pub slide: String,
    pub name: String,
    pub why: String,
}

const NO_CASE: &str = "it has no case, so its cells can't join a patient";
const NO_CELLS: &str = "no cells have been detected on it";

/// Give the rows that were measured on slides to the patients the slides are
/// of now. A slide's case can have been set, changed or removed since, and
/// the numbers are the slide's. Those of a slide without a case are left
/// out, until it has one again.
///
/// It says too which slides' cells have been saved again since they were
/// counted ([`CountedCells::changed`]).
pub fn follow_cases(tables: &mut [Table], slides: &[Slide]) {
    let on_slides = |t: &&mut Table| t.measured.as_ref().is_some_and(|m| m.scan_column == SLIDE);
    let mut cases: Option<HashMap<&str, Option<&str>>> = None;
    let mut now: Option<HashMap<&str, Option<&str>>> = None;
    for t in tables.iter_mut().filter(on_slides) {
        if let Some(c) = t.measured.as_mut().and_then(|m| m.counted.as_mut()) {
            let now = now.get_or_insert_with(|| {
                let all = slides.iter();
                all.map(|s| (&*s.id, s.cells.as_deref())).collect()
            });
            let is_old = |(s, then): &(&String, &String)| {
                let now = now.get(s.as_str());
                now.is_some_and(|n| *n != Some(then.as_str()))
            };
            let old = c.cells.iter().filter(is_old);
            c.changed = old.map(|(s, _)| s.clone()).collect();
        }
        let Some(at) = t.headers.iter().position(|h| h == SLIDE) else {
            continue;
        };
        let cases =
            cases.get_or_insert_with(|| slides.iter().map(|s| (&*s.id, case_of(s))).collect());
        t.rows.retain_mut(|r| match cases.get(r.values[at].trim()) {
            Some(Some(case)) => {
                (*case).clone_into(&mut r.patient);
                true
            }
            Some(None) => false,
            None => true,
        });
    }
}

pub(crate) fn areas<'a>(all: impl Iterator<Item = &'a Annotation>) -> MultiPolygon<f64> {
    let areas: Vec<MultiPolygon<f64>> = all
        .filter(|a| a.shape.is_area())
        .filter_map(|a| a.shape.to_multi_polygon())
        .collect();
    union_all(&areas)
}

/// Where the runs that left these cells looked for them, as far as they say,
/// and whether every run kept to an outline that is still there.
pub(crate) fn searched(runs: &[Value], drawn: &[Annotation]) -> (MultiPolygon<f64>, bool) {
    let mut out = Vec::new();
    let mut outlined = !runs.is_empty();
    for r in runs {
        let parent = r["parent"].as_str();
        let within = parent.and_then(|id| drawn.iter().find(|a| a.id == id && a.shape.is_area()));
        let bounds = box_of(r);
        if let Some(a) = within {
            let now = a.shape.to_multi_polygon();
            // It may have been moved or made larger since the run.
            out.extend(match (now, &bounds) {
                (Some(now), Some(b)) => Some(now.intersection(b)),
                (now, _) => now,
            });
            continue;
        }
        outlined = false;
        if parent.is_none() {
            out.extend(bounds);
        }
    }
    (union_all(&out), outlined)
}

/// The box a run looked in, or that its outline fitted in.
fn box_of(run: &Value) -> Option<MultiPolygon<f64>> {
    let [x0, y0, x1, y1]: [f64; 4] = serde_json::from_value(run["region"].clone()).ok()?;
    Some(MultiPolygon::from(
        Rect::new((x0, y0), (x1, y1)).to_polygon(),
    ))
}

/// How much of an outline the cells on the slide were looked for in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Looked {
    All,
    /// This share of it, more than 0 and less than 1.
    Part(f64),
    Nowhere,
    /// Perhaps not in all of it: an outline that was searched has been
    /// deleted since, and only the box around it is known.
    Unsure,
}

/// How much of the outline `area`, on a slide of `size` pixels, was looked in
/// for cells. `None` where that isn't known: cells that came from elsewhere,
/// or a run that doesn't say where it looked.
pub fn looked_in(
    dets: &Detections,
    drawn: &[Annotation],
    area: &Annotation,
    size: [f64; 2],
) -> Option<Looked> {
    if !area.shape.is_area() || !says_where(dets) {
        return None;
    }
    let slide = Rect::new((0.0, 0.0), (size[0], size[1])).to_polygon();
    let area = area.shape.to_multi_polygon()?;
    let area = area.intersection(&MultiPolygon::from(slide));
    let whole = area.unsigned_area();
    if whole <= 0.0 {
        return None;
    }
    let missed = |by: &MultiPolygon<f64>| difference(&area, by).unsigned_area() / whole;
    let (known, _) = searched(&dets.runs, drawn);
    let left = missed(&known);
    if left <= MISSED {
        return Some(Looked::All);
    }
    // The outlines that are gone reached no farther than their boxes.
    let gone = |r: &&Value| {
        let parent = r["parent"].as_str();
        parent.is_some_and(|id| !drawn.iter().any(|a| a.id == id && a.shape.is_area()))
    };
    let mut most: Vec<_> = dets.runs.iter().filter(gone).filter_map(box_of).collect();
    most.push(known);
    if (missed(&union_all(&most)) - left).abs() > MISSED {
        return Some(Looked::Unsure);
    }
    Some(match 1.0 - left {
        share if share <= MISSED => Looked::Nowhere,
        share => Looked::Part(share),
    })
}

/// Where on a slide of `size` pixels the cells were looked for, when that is
/// known and isn't all of it.
pub fn searched_part(
    dets: &Detections,
    drawn: &[Annotation],
    size: [f64; 2],
) -> Option<MultiPolygon<f64>> {
    if dets.is_empty() || !says_where(dets) {
        return None;
    }
    // Of an outline deleted since, only the box around it is known.
    let gone = |r: &Value| {
        let parent = r["parent"].as_str();
        parent.is_some_and(|id| !drawn.iter().any(|a| a.id == id && a.shape.is_area()))
    };
    if dets.runs.iter().any(gone) {
        return None;
    }
    let slide = MultiPolygon::from(Rect::new((0.0, 0.0), (size[0], size[1])).to_polygon());
    let known = searched(&dets.runs, drawn).0.intersection(&slide);
    let left = difference(&slide, &known).unsigned_area();
    let some = known.unsigned_area() > 0.0 && left > MISSED * slide.unsigned_area();
    some.then_some(known)
}

/// Whether every run says where it looked, and all the cells came from one.
fn says_where(dets: &Detections) -> bool {
    let says = |r: &Value| r["catalogLayer"].is_null() && box_of(r).is_some();
    let ours = || crate::analysis::runs_behind(dets, |_| true);
    !dets.runs.is_empty() && dets.runs.iter().all(says) && ours().iter().all(|(r, _)| r.is_some())
}

fn region(area: &MultiPolygon<f64>) -> Option<Region> {
    use geo::BoundingRect;
    let b = area.bounding_rect()?;
    let rings = area
        .iter()
        .flat_map(|p| std::iter::once(p.exterior()).chain(p.interiors()))
        .map(|r| r.0.iter().map(|c| [c.x as f32, c.y as f32]).collect())
        .collect();
    Some(Region {
        bounds: [b.min().x, b.min().y, b.max().x, b.max().y],
        rings,
        parent: None,
    })
}

pub(crate) fn found_by(runs: &[Value]) -> (String, &'static str) {
    let names: BTreeSet<&str> = runs
        .iter()
        .filter_map(|r| r["model"].as_str().or_else(|| r["detector"].as_str()))
        .collect();
    let ours = !runs.is_empty() && runs.iter().all(|r| r["catalogLayer"].is_null());
    let by = match names.is_empty() {
        true => "not stated".to_owned(),
        false => names.into_iter().collect::<Vec<_>>().join(" + "),
    };
    (by, if ours { "no" } else { "not stated" })
}

/// The part of an area that is on a slide of `size` pixels. Without a size
/// only what lies before its first pixel is known to be off it.
fn on_slide(area: &MultiPolygon<f64>, size: Option<[f64; 2]>) -> MultiPolygon<f64> {
    let [w, h] = size.unwrap_or([EVERYWHERE; 2]);
    area.intersection(&MultiPolygon::from(
        Rect::new((0.0, 0.0), (w, h)).to_polygon(),
    ))
}

/// A run in an outline that reaches past the slide's edge has looked only at
/// the part on it.
fn keep_on_slide(runs: &mut [Value], [w, h]: [f64; 2]) {
    for r in runs {
        let box_of: Option<[f64; 4]> = serde_json::from_value(r["region"].clone()).ok();
        if let Some([x0, y0, x1, y1]) = box_of {
            let kept = [x0.max(0.0), y0.max(0.0), x1.min(w), y1.min(h)];
            r["region"] = serde_json::json!(kept);
        }
    }
}

/// Count a slide's cells: inside the outlines of the class `within`, or all
/// of them where it is empty. An outline counts as far as the slide of
/// `size` pixels reaches.
pub fn count(
    dets: &Detections,
    drawn: &[Annotation],
    within: &str,
    microns_per_pixel: Option<f64>,
    size: Option<[f64; 2]>,
) -> Result<Counted, String> {
    if dets.is_empty() {
        return Err(NO_CELLS.into());
    }
    let marks = dets.gating.as_ref().filter(|g| !g.markers.is_empty());
    let marks = marks.map(|g| g.positivity(dets)).transpose()?;
    let (looked, outlined) = searched(&dets.runs, drawn);
    let looked = on_slide(&looked, size);
    let mut no_density = None;
    let area = if within.is_empty() {
        if !outlined {
            no_density = Some("the cells were not searched for inside outlines alone");
        }
        outlined.then_some(looked)
    } else {
        let of_class = |a: &&Annotation| a.class.as_deref() == Some(within);
        let area = on_slide(&areas(drawn.iter().filter(of_class)), size);
        let all = area.unsigned_area();
        if all <= 0.0 {
            return Err(format!("nothing on it is outlined as {within}"));
        }
        if difference(&area, &looked).unsigned_area() > all * MISSED {
            no_density = Some("the cells may not have been searched for in all of the outlines");
        }
        Some(area)
    };
    let size = area.as_ref().map(|a| a.unsigned_area());
    let place = match &area {
        Some(a) => region(a).ok_or("the outlines enclose no area")?,
        None => Region::rect(-EVERYWHERE, -EVERYWHERE, EVERYWHERE, EVERYWHERE),
    };
    if size.is_some() && microns_per_pixel.is_none() {
        no_density = Some("its pixel size is not known");
    }
    if dets.runs.iter().any(|r| r["rejected"] == true) {
        no_density = Some("the makers of its cells marked them as not acceptable");
    }
    let place = [(String::new(), None, place, size)];
    let mut counts = region_counts(dets, marks.as_ref(), &place, microns_per_pixel);
    let counts = counts.pop().ok_or("nothing was counted")?;
    let (by, checked) = found_by(&dets.runs);
    Ok(Counted {
        by,
        checked,
        counts,
        no_density,
    })
}

/// The id and name of the table that cells counted `within` go in.
pub fn table_name(within: &str) -> (String, String) {
    if within.is_empty() {
        return ("cells".into(), "Cells on slides".into());
    }
    let mut id = String::from("cells-in-");
    for c in within.chars() {
        // No two classes share a table.
        match c.is_ascii_alphanumeric() {
            true => id.push(c),
            false => id.push_str(&format!("_{:x}", u32::from(c))),
        }
    }
    (id, format!("Cells in outlines of {within}"))
}

fn number(n: f64) -> String {
    format!("{n}")
}

/// A row by its columns.
type Line = (String, BTreeMap<String, String>);

fn line(patient: &str, slide: &str, c: &Counted) -> Line {
    let mut v = BTreeMap::new();
    let mut put = |k: String, to: String| {
        v.insert(k, to);
    };
    put(SLIDE.into(), slide.to_owned());
    put(BY.into(), c.by.clone());
    put(CHECKED.into(), c.checked.into());
    put(CELLS.into(), c.counts.cells.to_string());
    let metric = c.counts.area.filter(|_| c.counts.area_unit == "µm^2");
    let mm2 = metric.map(|a| a / 1e6);
    if let Some(a) = mm2 {
        put(AREA.into(), number(a));
    }
    let mm2 = mm2.filter(|_| c.no_density.is_none());
    if let Some(a) = mm2 {
        put(format!("{ALL}{DENSITY}"), number(c.counts.cells as f64 / a));
    }
    let classes = c.counts.classes.iter().filter(|(k, _)| !k.is_empty());
    let classes = classes.map(|(k, n)| (k.clone(), *n));
    let marks = c.counts.positive.iter();
    let marks = marks.map(|(k, n)| (format!("{k} positive"), *n));
    for (name, n) in classes.chain(marks) {
        if c.counts.cells > 0 {
            let share = 100.0 * n as f64 / c.counts.cells as f64;
            put(format!("{name}{SHARE}"), number(share));
        }
        if let Some(a) = mm2 {
            put(format!("{name}{DENSITY}"), number(n as f64 / a));
        }
    }
    (patient.to_owned(), v)
}

/// The id and name of the table that distances measured this way go in.
pub fn distances_name(s: &Settings) -> (String, String) {
    let text = serde_json::to_string(s).unwrap_or_default();
    let hash = Detections::fingerprint(text.as_bytes());
    let mut name = match (s.from.is_empty(), s.border.is_empty()) {
        (false, true) => format!("{} to the nearest {}, {} µm", s.from, s.to, s.radius_um),
        (false, false) => format!(
            "{} to the nearest {}, {} µm, and along the border of {}, {} µm bands",
            s.from, s.to, s.radius_um, s.border, s.band_um
        ),
        (true, _) => format!(
            "Cells along the border of {}, {} µm bands",
            s.border, s.band_um
        ),
    };
    if !s.within.is_empty() {
        name.push_str(&format!(", in outlines of {}", s.within));
    }
    (format!("distances-{hash}"), name)
}

/// The numbers of one slide, each with its column and unit.
fn numbers_of(
    r: &Spatial,
    known: &BTreeSet<(&str, &str)>,
) -> Vec<(String, &'static str, Option<f64>)> {
    let s = &r.settings;
    let mut out = vec![(CELLS.to_owned(), "", Some(r.cells as f64))];
    // A class that this slide lacks is none of its cells where the same
    // model gave it to another one's. Otherwise nobody looked for it.
    let looked_for = |c: &str| known.contains(&(r.found_by.as_str(), c));
    if !s.from.is_empty() {
        let (from, to, um) = (&s.from, &s.to, s.radius_um);
        let p = r.pair.as_ref();
        let n = |c: &String| {
            let n = r.classes.get(c).copied().unwrap_or(0) as f64;
            looked_for(c).then_some(n)
        };
        out.push((format!("Cells of {from}"), "", n(from)));
        if to != from {
            out.push((format!("Cells of {to}"), "", n(to)));
        }
        out.push((
            format!("{from} to the nearest {to}: median distance"),
            "µm",
            p.map(|p| p.quartiles[1]),
        ));
        out.push((
            format!("{from} with {to} within {um} µm"),
            "%",
            p.map(|p| p.percent_within),
        ));
        out.push((
            format!("{to} within {um} µm of {from}: mean number"),
            "",
            p.map(|p| p.mean_count),
        ));
        out.push((
            format!("{from} beside {to}: times chance"),
            "×",
            r.contact(from, to).and_then(|c| c.ratio),
        ));
        if s.curve_um > 0.0 {
            // What papers call the area under G-cross, over its width, so
            // that it does not depend on the unit of distance.
            let g = r.curves.as_ref().map(spatial::Curves::mean_g);
            let upto = s.curve_um;
            out.push((
                format!("{from} with {to} near: mean of G-cross up to {upto} µm"),
                "%",
                g.map(|g| g[0]),
            ));
            out.push((
                format!("{from} with {to} near: the same by chance"),
                "%",
                g.map(|g| g[1]),
            ));
        }
    }
    let mut shown = vec![&s.from, &s.to];
    shown.dedup();
    let all: Vec<&String> = r.classes.keys().collect();
    let shown = if s.from.is_empty() { all } else { shown };
    for b in &r.bands {
        for c in &shown {
            let (at, border) = (b.name(), &s.border);
            out.push((
                format!("{c}, {at} the border of {border}: density"),
                PER_MM2,
                b.density(c).filter(|_| looked_for(c)),
            ));
        }
    }
    out
}

/// The numbers of one slide.
#[derive(Debug, Clone, PartialEq)]
pub struct Numbered {
    pub patient: String,
    /// The slide's id.
    pub slide: String,
    pub found_by: String,
    pub checked: String,
    pub values: Vec<Entry>,
}

/// One value in a row of measured numbers.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub column: String,
    /// The unit, empty for a number without one. `None` where it is text.
    pub unit: Option<String>,
    pub value: String,
}

fn entry((column, unit, value): (String, &'static str, Option<f64>)) -> Entry {
    Entry {
        column,
        unit: Some(unit.into()),
        value: value.map(number).unwrap_or_default(),
    }
}

/// The table of what an outside method said about slides, as in [`table`]:
/// `asked` are the slides it was asked about, by id.
pub fn method_table(
    old: Option<&Table>,
    asked: &BTreeSet<String>,
    numbers: Vec<Numbered>,
    named: (String, String),
    (method, version): (&str, &str),
) -> Table {
    let from = "Given by an outside method that was run in Patina, as the method wrote them";
    let heads = ["Numbers by", "Checked by a person"];
    let mut t = joined(old, asked, numbers, named, heads, from);
    if let Some(m) = &mut t.measured {
        (m.by, m.version) = (method.into(), version.into());
    }
    t
}

/// A table of measured numbers, with the slides that were measured now
/// beside those it has of other slides. As in [`table`].
fn joined(
    old: Option<&Table>,
    asked: &BTreeSet<String>,
    measured: Vec<Numbered>,
    (id, name): (String, String),
    [by, checked]: [&str; 2],
    from: &str,
) -> Table {
    let mut headers = [SLIDE, by, checked].map(str::to_owned).to_vec();
    let mut units: BTreeMap<String, String> = BTreeMap::new();
    let mut lines: Vec<Line> = Vec::new();
    if let Some(t) = old {
        headers.clone_from(&t.headers);
        if let Some(m) = &t.measured {
            units.clone_from(&m.units);
        }
        for r in &t.rows {
            let v = t.headers.iter().cloned().zip(r.values.iter().cloned());
            let v: BTreeMap<String, String> = v.collect();
            if v.get(SLIDE).is_some_and(|s| !asked.contains(s)) {
                lines.push((r.patient.clone(), v));
            }
        }
    }
    for m in measured {
        let mut v = BTreeMap::from([
            (SLIDE.to_owned(), m.slide),
            (by.to_owned(), m.found_by),
            (checked.to_owned(), m.checked),
        ]);
        for e in m.values {
            if !headers.contains(&e.column) {
                headers.push(e.column.clone());
            }
            if let Some(unit) = e.unit {
                units.insert(e.column.clone(), unit);
            }
            v.insert(e.column, e.value);
        }
        lines.push((m.patient, v));
    }
    lines.sort_by(|a, b| (&a.0, &a.1[SLIDE]).cmp(&(&b.0, &b.1[SLIDE])));
    let rows = lines.into_iter().map(|(patient, mut v)| Row {
        patient,
        sample: String::new(),
        values: headers
            .iter()
            .map(|h| v.remove(h).unwrap_or_default())
            .collect(),
    });
    Table {
        id,
        name,
        origin: Origin {
            from: from.into(),
            ..Origin::default()
        },
        rows: rows.collect(),
        headers,
        measured: Some(Measured {
            by: "Patina".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            scan_column: SLIDE.into(),
            outlines_column: by.into(),
            checked_column: checked.into(),
            units,
            ..Measured::default()
        }),
        ..Table::default()
    }
}

/// The table of distances.
fn distances_table(
    old: Option<&Table>,
    s: &Settings,
    asked: &BTreeSet<String>,
    measured: &[(String, String, Spatial)],
) -> Table {
    let known: BTreeSet<(&str, &str)> = measured
        .iter()
        .flat_map(|(_, _, r)| r.classes.keys().map(|c| (r.found_by.as_str(), c.as_str())))
        .collect();
    let numbered = measured.iter().map(|(patient, slide, r)| Numbered {
        patient: patient.clone(),
        slide: slide.clone(),
        found_by: r.found_by.clone(),
        checked: r.checked.clone(),
        values: numbers_of(r, &known).into_iter().map(entry).collect(),
    });
    let from = "Measured by Patina on the project's slides, between the centres of cells";
    joined(
        old,
        asked,
        numbered.collect(),
        distances_name(s),
        [BY, CHECKED],
        from,
    )
}

/// The id and name of the table that cells grouped this way go in.
pub fn groups_name(s: &groups::Settings) -> (String, String) {
    let s = &s.settled();
    let text = serde_json::to_string(s).unwrap_or_default();
    let hash = Detections::fingerprint(text.as_bytes());
    let (near, n) = match &s.like {
        Some(m) => (m.near, m.centres.len()),
        None => (s.near, s.groups),
    };
    let mut name = format!("Neighbourhoods: {n} groups by the {near} nearest cells");
    if !s.within.is_empty() {
        name.push_str(&format!(", in outlines of {}", s.within));
    }
    if let Some(m) = s.like.as_ref().filter(|m| !m.learned_on.is_empty()) {
        name.push_str(&format!(", as learned on {}", m.learned_on));
    }
    (format!("neighbourhoods-{hash}"), name)
}

/// A slide's cells, to be put in groups once every slide was looked at.
#[derive(Debug, Clone)]
struct Around {
    patient: String,
    name: String,
    slide: String,
    found_by: String,
    checked: &'static str,
    classless: f64,
    mixes: Mixes,
}

/// The table of the share of cells in each group. Groups that are learned
/// on the slides change with them, so a table of those starts anew.
fn groups_table(
    had: &[Table],
    s: &groups::Settings,
    asked: &BTreeSet<String>,
    around: &[Around],
) -> Result<(Table, Model), String> {
    let named = groups_name(s);
    let (model, old) = match &s.like {
        Some(m) => (m.clone(), had.iter().find(|t| t.id == named.0)),
        None => {
            let all: Vec<&Mixes> = around.iter().map(|a| &a.mixes).collect();
            let mut m = groups::fit(&all, s)?;
            let n = all.len();
            m.learned_on = match n {
                1 => "1 slide".into(),
                _ => format!("{n} slides together"),
            };
            (m, None)
        }
    };
    let numbered = around.iter().map(|a| {
        let mut values = vec![(CELLS.to_owned(), "", Some(a.mixes.cells as f64))];
        let shares = groups::shares(&a.mixes, &model);
        values.extend(shares.into_iter().enumerate().map(|(g, share)| {
            let name = format!("Group {} ({}){SHARE}", g + 1, model.name(g));
            (name, "%", Some(share))
        }));
        Numbered {
            patient: a.patient.clone(),
            slide: a.slide.clone(),
            found_by: a.found_by.clone(),
            checked: a.checked.into(),
            values: values.into_iter().map(entry).collect(),
        }
    });
    let from = "Measured by Patina on the project's slides: cells in groups by the classes of the cells nearest to them. The percent beside a class is its share among those";
    let mut t = joined(old, asked, numbered.collect(), named, [BY, CHECKED], from);
    if let Some(m) = &mut t.measured {
        m.groups = Some(serde_json::to_value(&model).map_err(|e| e.to_string())?);
    }
    Ok((t, model))
}

/// The table with the slides that were counted now, beside those it has of
/// other slides. `asked` are the slides it was asked about: one that gave
/// nothing now loses its earlier row.
pub fn table(
    old: Option<&Table>,
    within: &str,
    asked: &BTreeSet<&str>,
    counted: &[(&str, &str, Counted)],
) -> Table {
    let mut lines: Vec<Line> = Vec::new();
    for r in old.iter().flat_map(|t| t.rows.iter().map(move |r| (t, r))) {
        let (t, r) = r;
        let v: BTreeMap<String, String> = t
            .headers
            .iter()
            .cloned()
            .zip(r.values.iter().cloned())
            .filter(|(_, v)| !v.is_empty())
            .collect();
        if v.get(SLIDE).is_some_and(|s| !asked.contains(s.as_str())) {
            lines.push((r.patient.clone(), v));
        }
    }
    lines.extend(counted.iter().map(|(p, s, c)| line(p, s, c)));
    lines.sort_by(|a, b| (&a.0, &a.1[SLIDE]).cmp(&(&b.0, &b.1[SLIDE])));

    // A class that one slide has and another lacks is none of its cells,
    // where the same model looked at both and gave this one classes too.
    // Otherwise nobody looked for it, and its place stays empty.
    let mut named: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (_, v) in &lines {
        let names = v.keys().filter_map(|k| k.strip_suffix(SHARE));
        let by = named.entry(v[BY].clone()).or_default();
        by.extend(names.map(str::to_owned));
    }
    for (_, v) in &mut lines {
        if !v.keys().any(|k| k.ends_with(SHARE)) {
            continue;
        }
        let dense = v.contains_key(&format!("{ALL}{DENSITY}"));
        for name in &named[&v[BY]] {
            v.entry(format!("{name}{SHARE}")).or_insert("0".into());
            if dense {
                v.entry(format!("{name}{DENSITY}")).or_insert("0".into());
            }
        }
    }

    let first = [SLIDE, BY, CHECKED, CELLS, AREA].map(str::to_owned);
    let dense = format!("{ALL}{DENSITY}");
    let has = |h: &String| lines.iter().any(|(_, v)| v.contains_key(h));
    let mut headers: Vec<String> = first.into_iter().chain([dense]).collect();
    let names: BTreeSet<&String> = named.values().flatten().collect();
    for n in names {
        headers.extend([format!("{n}{SHARE}"), format!("{n}{DENSITY}")]);
    }
    headers.retain(|h| [SLIDE, BY, CHECKED, CELLS].contains(&h.as_str()) || has(h));
    let unit = |h: &String| match h.as_str() {
        SLIDE | BY | CHECKED => None,
        CELLS => Some(""),
        AREA => Some("mm²"),
        h if h.ends_with(SHARE) => Some("%"),
        _ => Some(PER_MM2),
    };
    let units = headers.iter();
    let units = units.filter_map(|h| Some((h.clone(), unit(h)?.to_owned())));
    let units = units.collect();
    let rows = lines.into_iter().map(|(patient, mut v)| Row {
        patient,
        sample: String::new(),
        values: headers
            .iter()
            .map(|h| v.remove(h).unwrap_or_default())
            .collect(),
    });
    let rows = rows.collect();
    let (id, name) = table_name(within);
    Table {
        id,
        name,
        origin: Origin {
            from: "Counted by Patina on the project's slides".into(),
            ..Origin::default()
        },
        rows,
        headers,
        measured: Some(Measured {
            by: "Patina".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            scan_column: SLIDE.into(),
            outlines_column: BY.into(),
            checked_column: CHECKED.into(),
            units,
            ..Measured::default()
        }),
        ..Table::default()
    }
}

/// What was done, for people and agents alike.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Report {
    /// The table the numbers are in, where there are any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub table: Option<String>,
    pub name: String,
    /// Slides counted.
    pub slides: usize,
    /// Slides that gave no numbers: the first of them, and how many.
    pub left_out: Vec<Left>,
    pub left_out_count: usize,
    /// Slides counted without cells for each mm², likewise.
    pub no_density: Vec<Left>,
    pub no_density_count: usize,
    /// The groups that the cells were put in, to find them on a slide.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub groups: Option<Model>,
    /// The share of each of them on each slide.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compared: Option<Compared>,
}

/// The groups that a project's slides were put in, from its tables.
pub fn models(tables: &[Table]) -> Vec<Model> {
    let all = tables
        .iter()
        .filter_map(|t| t.measured.as_ref()?.groups.clone());
    all.filter_map(|m| serde_json::from_value(m).ok()).collect()
}

/// The same groups on several slides.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Compared {
    /// What is most common around the cells of each group, and its colour.
    pub groups: Vec<(String, [u8; 3])>,
    /// The first of the slides.
    pub slides: Vec<Shares>,
    /// What makes the slides hard to compare.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caution: Option<String>,
}

/// One slide's cells in groups.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Shares {
    pub slide: String,
    pub name: String,
    pub patient: String,
    pub cells: usize,
    /// The percent of them in each group.
    pub percent: Vec<f64>,
    /// The percent that have no class.
    pub no_class: f64,
}

impl Compared {
    fn of(around: &[Around], model: &Model) -> Self {
        let groups = groups::COLORS.iter().take(model.centres.len());
        let groups = groups.enumerate().map(|(g, c)| (model.name(g), *c));
        let slides = around.iter().map(|a| Shares {
            slide: a.slide.clone(),
            name: a.name.clone(),
            patient: a.patient.clone(),
            cells: a.mixes.cells,
            percent: groups::shares(&a.mixes, model),
            no_class: a.classless,
        });
        let mut slides: Vec<Shares> = slides.collect();
        let by = |a: &&Shares, b: &&Shares| a.no_class.total_cmp(&b.no_class);
        let ends = slides.iter().min_by(by).zip(slides.iter().max_by(by));
        let far = ends.filter(|(a, b)| b.no_class - a.no_class >= groups::MANY_UNKNOWN);
        let caution = far.map(|(a, b)| {
            format!(
                "The slides differ in how many cells have no class: {:.0}% on {}, {:.0}% on {}. Where there are more, the other groups come out smaller than they are.",
                a.no_class, a.name, b.no_class, b.name
            )
        });
        slides.truncate(NAMED);
        Self {
            groups: groups.collect(),
            slides,
            caution,
        }
    }
}

/// What to put into the patient data.
#[derive(Debug, Clone, PartialEq)]
pub enum What {
    /// How many cells there are, of the class of outline named or, where it
    /// is empty, everywhere.
    Counts(String),
    /// How near they lie to each other or to a border.
    Distances(Settings),
    /// The share in each group by neighbourhood.
    Groups(groups::Settings),
}

impl Default for What {
    fn default() -> Self {
        Self::Counts(String::new())
    }
}

impl What {
    /// From what was asked: at most one of them, or a count.
    pub fn of(
        within: &str,
        distances: Option<Settings>,
        groups: Option<groups::Settings>,
    ) -> Result<Self, String> {
        let one = match (distances, groups) {
            (None, None) => return Ok(Self::Counts(within.trim().to_owned())),
            (Some(_), Some(_)) => {
                return Err("ask for distances or for groups, not for both at once".into());
            }
            (Some(d), None) => {
                d.check()?;
                if d.from.is_empty() && d.border.is_empty() {
                    return Err("name two classes of cells, a border, or both".into());
                }
                Self::Distances(d)
            }
            (None, Some(g)) => {
                g.check()?;
                Self::Groups(g)
            }
        };
        if !within.trim().is_empty() {
            return Err("give within with the distances or groups, not beside them".into());
        }
        Ok(one)
    }

    /// What to ask for to get the same again.
    fn ask(&self) -> Value {
        match self {
            Self::Counts(within) => serde_json::json!({ "within": within }),
            Self::Distances(s) => serde_json::json!({ "distances": s }),
            Self::Groups(s) => serde_json::json!({ "groups": s }),
        }
    }

    /// What a table was counted by, and the slides to look at to bring it up
    /// to date: those that changed, or all of them where the slides are
    /// grouped together. `None` while nothing changed.
    pub fn again(c: &CountedCells) -> Option<(Self, Vec<String>)> {
        if c.changed.is_empty() {
            return None;
        }
        let part = |k: &str| c.ask.get(k).cloned().filter(|v| !v.is_null());
        let within = c.ask["within"].as_str().unwrap_or_default();
        let distances = part("distances").and_then(|v| serde_json::from_value(v).ok());
        let groups = part("groups").and_then(|v| serde_json::from_value(v).ok());
        let what = Self::of(within, distances, groups).ok()?;
        let together = matches!(&what, Self::Groups(s) if s.like.is_none());
        let slides = match together {
            true => c.cells.keys().cloned().collect(),
            false => c.changed.clone(),
        };
        Some((what, slides))
    }

    /// The id and name of the table that it goes in.
    pub fn table_name(&self) -> (String, String) {
        match self {
            Self::Counts(within) => table_name(within),
            Self::Distances(s) => distances_name(s),
            Self::Groups(s) => groups_name(s),
        }
    }
}

/// What is on a slide.
pub struct OnSlide {
    pub cells: Detections,
    pub drawn: Vec<Annotation>,
    pub microns_per_pixel: Option<f64>,
    /// Its width and height in pixels, if known.
    pub size: Option<[f64; 2]>,
}

/// The size of a slide, for [`OnSlide`].
pub fn size_of(info: &crate::SlideInfo) -> Option<[f64; 2]> {
    let full = info.levels.first()?;
    Some([full.width as f64, full.height as f64])
}

/// A slide's pixel size as its record has it.
pub fn pixel_size(s: &Slide) -> Option<f64> {
    s.pixel_size.map(|[x, y]| (x + y) / 2.0)
}

/// Look at slide after slide, then make the table of `what`. `read` gives
/// what is on a slide; `step` is called after each and stops the work
/// with an error.
pub fn run<R, S>(slides: &[Slide], what: &What, mut read: R, mut step: S) -> Result<Work, String>
where
    R: FnMut(&Slide) -> Result<OnSlide, String>,
    S: FnMut(&Slide) -> Result<(), String>,
{
    let mut out = Work {
        what: what.clone(),
        report: Report {
            name: what.table_name().1,
            ..Report::default()
        },
        ..Work::default()
    };
    for s in slides {
        let left = |why: &str| Left {
            slide: s.id.clone(),
            name: s.name.clone(),
            why: why.to_owned(),
        };
        // Both reasons at once: a case alone would not bring the slide in.
        let ready = match (case_of(s), read(s)) {
            (Some(p), on) => on.map(|on| (p, on)),
            (None, Ok(on)) if on.cells.is_empty() => Err(format!(
                "{NO_CELLS}, and it has no case to join a patient by"
            )),
            (None, _) => Err(NO_CASE.into()),
        };
        let one = ready.and_then(|(p, mut on)| {
            if let Some(size) = on.size {
                keep_on_slide(&mut on.cells.runs, size);
            }
            let mpp = on.microns_per_pixel;
            Ok(match what {
                What::Counts(within) => (
                    p,
                    Numbers::Counted(Box::new(count(&on.cells, &on.drawn, within, mpp, on.size)?)),
                ),
                What::Groups(g) => {
                    let mixes = groups::mixes(&on.cells, &on.drawn, g)?;
                    let classless = mixes.classless(&on.cells);
                    let (found_by, checked) = found_by(&on.cells.runs);
                    let around = Around {
                        patient: p.to_owned(),
                        name: s.name.clone(),
                        slide: s.id.clone(),
                        found_by,
                        checked,
                        classless,
                        mixes: mixes.counts_only(),
                    };
                    (p, Numbers::Groups(Box::new(around)))
                }
                What::Distances(d) => {
                    let r = spatial::measure(&on.cells, &on.drawn, mpp, d)?.result;
                    if r.pair.is_none() && r.bands.is_empty() {
                        return Err(r.notes.join(" "));
                    }
                    (p, Numbers::Distances(Box::new(r)))
                }
            })
        });
        match one {
            Ok((_, Numbers::Groups(a))) => out.around.push(*a),
            Ok((p, Numbers::Distances(r))) => {
                if !r.bands.is_empty() && r.bands.iter().any(|b| b.area_mm2.is_none()) {
                    out.report.no_density.push(left(&r.notes.join(" ")));
                }
                out.measured.push((p.to_owned(), s.id.clone(), *r));
            }
            Ok((p, Numbers::Counted(c))) => {
                if let Some(why) = c.no_density {
                    out.report.no_density.push(left(why));
                }
                out.counted.push((p.to_owned(), s.id.clone(), *c));
            }
            Err(why) => out.report.left_out.push(left(&why)),
        }
        out.asked.insert(s.id.clone());
        if let Some(cells) = &s.cells {
            out.cells.insert(s.id.clone(), cells.clone());
        }
        step(s)?;
    }
    out.report.slides = out.counted.len() + out.measured.len() + out.around.len();
    Ok(out)
}

/// What one slide gave.
enum Numbers {
    Counted(Box<Counted>),
    Distances(Box<Spatial>),
    Groups(Box<Around>),
}

/// Slides counted and not stored yet.
#[derive(Debug, Clone, Default)]
pub struct Work {
    what: What,
    asked: BTreeSet<String>,
    /// The cells of each, as they were when it was asked ([`Slide::cells`]).
    cells: BTreeMap<String, String>,
    counted: Vec<(String, String, Counted)>,
    measured: Vec<(String, String, Spatial)>,
    around: Vec<Around>,
    pub report: Report,
}

impl Work {
    /// The table to store in place of the one in `had`, and what to report.
    /// No slide counted is an error that says why.
    pub fn table(mut self, had: &[Table]) -> Result<(Table, Report), String> {
        if self.report.slides == 0 {
            let mut why: BTreeMap<&str, usize> = BTreeMap::new();
            for l in &self.report.left_out {
                *why.entry(&l.why).or_default() += 1;
            }
            let why: Vec<String> = why.iter().map(|(w, n)| format!("{w} ({n})")).collect();
            return Err(match why.is_empty() {
                true => "no slides were named".into(),
                false => format!("no slide could be counted: {}", why.join("; ")),
            });
        }
        let mut t = match &self.what {
            What::Counts(within) => self.counts_table(within, had),
            What::Distances(s) => {
                let id = distances_name(s).0;
                let old = had.iter().find(|t| t.id == id);
                distances_table(old, s, &self.asked, &self.measured)
            }
            What::Groups(s) => {
                let (t, model) = groups_table(had, s, &self.asked, &self.around)?;
                self.report.compared = Some(Compared::of(&self.around, &model));
                self.report.groups = Some(model);
                t
            }
        };
        self.report.table = Some(t.id.clone());
        let at = t.headers.iter().position(|h| h == SLIDE);
        let here: BTreeSet<&str> = at
            .into_iter()
            .flat_map(|i| t.rows.iter().map(move |r| r.values[i].as_str()))
            .collect();
        let old = had.iter().find(|o| o.id == t.id);
        let old = old.and_then(|o| o.measured.as_ref()?.counted.as_ref());
        let old = old.iter().flat_map(|c| &c.cells);
        let cells = old
            .filter(|(s, _)| !self.asked.contains(*s))
            .chain(&self.cells)
            .filter(|(s, _)| here.contains(s.as_str()))
            .map(|(s, c)| (s.clone(), c.clone()))
            .collect();
        if let Some(m) = &mut t.measured {
            m.counted = Some(CountedCells {
                ask: self.what.ask(),
                cells,
                changed: Vec::new(),
            });
        }
        for (list, n) in [
            (&mut self.report.left_out, &mut self.report.left_out_count),
            (
                &mut self.report.no_density,
                &mut self.report.no_density_count,
            ),
        ] {
            *n = list.len();
            list.truncate(NAMED);
        }
        Ok((t, self.report))
    }

    fn counts_table(&self, within: &str, had: &[Table]) -> Table {
        let id = table_name(within).0;
        let asked = self.asked.iter().map(String::as_str).collect();
        let refs: Vec<(&str, &str, Counted)> = self
            .counted
            .iter()
            .map(|(p, s, c)| (p.as_str(), s.as_str(), c.clone()))
            .collect();
        table(had.iter().find(|t| t.id == id), within, &asked, &refs)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::annotation::Shape;
    use crate::detection::Detection;

    /// Cells at these places, with a class each.
    fn cells(at: &[(f32, f32, &str)], run: Value) -> Detections {
        let mut d = Detections::new();
        let rows = at.iter().map(|(x, y, class)| {
            let nucleus = vec![[x - 1.0, y - 1.0], [x + 1.0, y - 1.0], [*x, y + 1.0]];
            let class = (!class.is_empty()).then(|| (*class).to_owned());
            let cell = Detection {
                nucleus,
                class,
                ..Detection::default()
            };
            (cell, Vec::new())
        });
        d.append(&[], rows.collect());
        d.runs.push(run);
        d
    }

    fn outline(id: &str, class: &str, [x0, y0, x1, y1]: [f64; 4]) -> Annotation {
        let mut a = Annotation::new(id.into(), Shape::rect_from_corners([x0, y0], [x1, y1]));
        a.class = Some(class.into());
        a
    }

    fn whole() -> Value {
        json!({ "model": "Net", "region": [0.0, 0.0, 4000.0, 4000.0], "parent": null })
    }

    #[test]
    fn counts_in_overlapping_outlines_once() {
        // Two outlines of 1000 by 1000 px that share half: 1.5 mm² at 1 µm.
        let drawn = [
            outline("a", "Tumor", [0.0, 0.0, 1000.0, 1000.0]),
            outline("b", "Tumor", [500.0, 0.0, 1500.0, 1000.0]),
            outline("c", "Stroma", [2000.0, 0.0, 3000.0, 1000.0]),
        ];
        let at = [
            (100.0, 100.0, "Tumor"),
            (700.0, 100.0, "Tumor"),
            (1400.0, 100.0, "Immune cells"),
            (2500.0, 100.0, "Immune cells"),
        ];
        let c = count(&cells(&at, whole()), &drawn, "Tumor", Some(1.0), None).unwrap();
        assert_eq!((c.counts.cells, c.no_density), (3, None));
        assert!((c.counts.area.unwrap() - 1.5e6).abs() < 1.0);
        assert_eq!((c.by.as_str(), c.checked), ("Net", "no"));
        let err = count(&cells(&at, whole()), &drawn, "Necrosis", Some(1.0), None).unwrap_err();
        assert!(err.contains("Necrosis"), "{err}");
    }

    #[test]
    fn a_hole_is_a_hole_whichever_way_it_runs() {
        let ring = |[a, b]: [f64; 2]| vec![[a, a], [b, a], [b, b], [a, b], [a, a]];
        let mut hole = ring([400.0, 600.0]);
        for _ in 0..2 {
            let f = json!({ "type": "FeatureCollection", "features": [{
                "type": "Feature", "id": "a",
                "geometry": { "type": "Polygon", "coordinates": [ring([0.0, 1000.0]), hole] },
                "properties": { "objectType": "annotation", "classification": { "name": "Tumor" } },
            }] });
            let drawn = crate::geojson::parse(&f).unwrap().0;
            let at = [(100.0, 100.0, ""), (500.0, 500.0, "")];
            let c = count(&cells(&at, whole()), &drawn, "Tumor", Some(1.0), None).unwrap();
            assert_eq!((c.counts.cells, c.counts.area), (1, Some(960_000.0)));
            hole.reverse();
        }
    }

    /// #926: beyond it nobody looked, so its edge is drawn.
    #[test]
    fn the_part_that_was_searched_is_known_only_when_every_run_says() {
        let size = [4000.0, 1000.0];
        let run = |region: [f64; 4], parent: Option<&str>| json!({ "model": "Net", "region": region, "parent": parent });
        let part = |runs: &[Value], drawn: &[Annotation]| {
            let mut d = cells(&[(100.0, 100.0, "")], runs[0].clone());
            d.runs = runs.to_vec();
            searched_part(&d, drawn, size).map(|p| p.unsigned_area())
        };
        let a = run([0.0, 0.0, 500.0, 1000.0], None);
        let b = run([400.0, 0.0, 1000.0, 1000.0], None);
        assert_eq!(part(&[a.clone(), b], &[]), Some(1_000_000.0));
        assert_eq!(part(&[run([0.0, 0.0, 4000.0, 1000.0], None)], &[]), None);
        // An outline that is gone, and cells that came from elsewhere.
        assert_eq!(
            part(
                &[a.clone(), run([600.0, 0.0, 900.0, 900.0], Some("x"))],
                &[]
            ),
            None
        );
        assert_eq!(part(&[json!({ "catalogLayer": "nuclei" })], &[]), None);
    }

    #[test]
    fn says_how_much_of_an_outline_was_looked_in() {
        let here = outline("b", "", [0.0, 0.0, 1000.0, 1000.0]);
        let run = |region: [f64; 4], parent: Option<&str>| json!({ "model": "Net", "region": region, "parent": parent });
        let looked = |runs: &[Value], drawn: &[Annotation]| {
            let mut d = cells(&[(100.0, 100.0, "")], runs[0].clone());
            d.runs = runs.to_vec();
            looked_in(&d, drawn, &here, [4000.0, 4000.0])
        };
        let half = run([0.0, 0.0, 500.0, 1000.0], None);
        assert_eq!(looked(&[whole()], &[]), Some(Looked::All));
        assert_eq!(
            looked(std::slice::from_ref(&half), &[]),
            Some(Looked::Part(0.5))
        );
        let other = run([500.0, 0.0, 1000.0, 1000.0], None);
        assert_eq!(looked(&[half.clone(), other], &[]), Some(Looked::All));
        let far = run([2000.0, 0.0, 3000.0, 1000.0], None);
        let mut d = cells(&[(2100.0, 100.0, "")], far);
        assert_eq!(
            looked_in(&d, &[], &here, [4000.0, 4000.0]),
            Some(Looked::Nowhere)
        );
        // What lies off the slide holds no tissue.
        d.runs = vec![run([0.0, 0.0, 500.0, 1000.0], None)];
        d.remove_where(|_, _| true);
        assert_eq!(
            looked_in(&d, &[], &here, [500.0, 1000.0]),
            Some(Looked::All)
        );
        // The outline itself was searched, and made larger afterwards.
        let of = run([0.0, 0.0, 500.0, 1000.0], Some("b"));
        assert_eq!(
            looked(&[of], std::slice::from_ref(&here)),
            Some(Looked::Part(0.5))
        );
        // In one that has been deleted, only its box is known.
        let gone = run([0.0, 0.0, 1000.0, 1000.0], Some("gone"));
        assert_eq!(looked(&[gone], &[]), Some(Looked::Unsure));
        // Nobody knows where these were looked for.
        let mut published = whole();
        published["catalogLayer"] = json!("x/cells");
        assert_eq!(looked(&[published], &[]), None);
        assert_eq!(looked(&[json!({ "model": "Net" })], &[]), None);
        let mut imported = whole();
        imported["ids"] = json!([]);
        assert_eq!(looked(&[imported], &[]), None);
    }

    #[test]
    fn an_outline_counts_as_far_as_the_slide_reaches() {
        let at = [(100.0, 100.0, "Tumor"), (200.0, 300.0, "Tumor")];
        let density = |x: [f64; 4], run: &Value, within: &str| {
            let drawn = vec![outline("a", "Tumor", x)];
            let slide = Slide {
                id: "s".into(),
                ..Slide::default()
            };
            let slide = with_case(slide, "P1");
            let read = |_: &Slide| {
                Ok(OnSlide {
                    cells: cells(&at, run.clone()),
                    drawn: drawn.clone(),
                    microns_per_pixel: Some(1.0),
                    size: Some([4000.0, 4000.0]),
                })
            };
            let what = What::Counts(within.into());
            let work = run_all(&[slide], &what, read);
            get(&work.0, "s", "All cells: density").to_owned()
        };
        // #1157: half of it is off the slide.
        let (over, on) = ([-1000.0, 0.0, 1000.0, 1000.0], [0.0, 0.0, 1000.0, 1000.0]);
        assert_eq!(density(on, &whole(), "Tumor"), "2");
        assert_eq!(density(over, &whole(), "Tumor"), "2");
        // The same where only the outline was searched.
        let inside = json!({ "model": "Net", "region": over, "parent": "a" });
        for within in ["", "Tumor"] {
            assert_eq!(density(over, &inside, within), "2");
        }
    }

    #[test]
    fn a_count_says_that_the_cells_have_changed_since() {
        let slide = |id: &str, cells: Option<&str>| {
            let s = Slide {
                id: id.into(),
                cells: cells.map(str::to_owned),
                ..Slide::default()
            };
            with_case(s, "P1")
        };
        let read = |_: &Slide| {
            Ok(OnSlide {
                cells: cells(&[(1.0, 1.0, "Tumor")], whole()),
                drawn: Vec::new(),
                microns_per_pixel: Some(1.0),
                size: None,
            })
        };
        let changed = |t: &Table, slides: &[Slide]| {
            let mut all = [t.clone()];
            follow_cases(&mut all, slides);
            all[0].measured.clone().unwrap().counted.unwrap()
        };
        let what = What::default();
        let first = [slide("a", Some("1")), slide("b", Some("1"))];
        let (t, _) = run_all(&first, &what, read);
        assert_eq!(What::again(&changed(&t, &first)), None);
        // #1152: one has other cells now, and another none any more.
        let now = [slide("a", Some("2")), slide("b", Some("1"))];
        let old = changed(&t, &now);
        assert_eq!(old.changed, ["a"]);
        assert_eq!(What::again(&old), Some((what.clone(), vec!["a".into()])));
        assert_eq!(changed(&t, &[slide("b", None)]).changed, ["b"]);
        // Counted again, it says so no longer, and the other one is kept.
        let work = run(&now[..1], &what, read, |_| Ok(())).unwrap();
        let (t, _) = work.table(&[t]).unwrap();
        assert_eq!(t.rows.len(), 2);
        assert!(changed(&t, &now).changed.is_empty());
        let old = changed(&t, &[slide("b", Some("3"))]);
        assert_eq!(old.changed, ["b"]);
        // Groups that are learned on the slides together are learned anew.
        let of = groups::Settings::default();
        let mut old = old;
        old.ask = What::Groups(of).ask();
        assert_eq!(What::again(&old).unwrap().1, ["a", "b"]);
    }

    #[test]
    fn no_density_without_a_known_searched_area() {
        let drawn = [outline("a", "Tumor", [0.0, 0.0, 1000.0, 1000.0])];
        let at = [(100.0, 100.0, ""), (2000.0, 100.0, "")];
        // The whole slide has glass on it.
        let c = count(&cells(&at, whole()), &drawn, "", Some(1.0), None).unwrap();
        assert_eq!((c.counts.cells, c.counts.area), (2, None));
        assert!(c.no_density.is_some());
        // Half of the outline was searched.
        let half = json!({ "model": "Net", "region": [0.0, 0.0, 500.0, 1000.0] });
        let c = count(&cells(&at, half), &drawn, "Tumor", Some(1.0), None).unwrap();
        assert!(c.no_density.unwrap().contains("searched"));
        // Searched in the outline alone, which gives the area by itself.
        let run = json!({ "model": "Net", "region": [0.0, 0.0, 1000.0, 1000.0], "parent": "a" });
        let c = count(&cells(&at[..1], run), &drawn, "", Some(1.0), None).unwrap();
        assert_eq!((c.counts.cells, c.no_density), (1, None));
        // A published layer says nothing of where it looked, nor who checked.
        let run = json!({ "model": "Published", "catalogLayer": "x/cells" });
        let c = count(&cells(&at, run), &drawn, "Tumor", Some(1.0), None).unwrap();
        assert!(c.no_density.is_some());
        assert_eq!(c.checked, "not stated");
        // One that does say where it looked, and one its makers rejected.
        let mut run = json!({ "model": "Published", "catalogLayer": "x/cells", "region": [0, 0, 4000, 4000] });
        let c = count(&cells(&at, run.clone()), &drawn, "Tumor", Some(1.0), None).unwrap();
        assert_eq!((c.no_density, c.checked), (None, "not stated"));
        let c = count(&cells(&at, run.clone()), &drawn, "", Some(1.0), None).unwrap();
        assert!(c.no_density.is_some());
        run["rejected"] = json!(true);
        let c = count(&cells(&at, run), &drawn, "Tumor", Some(1.0), None).unwrap();
        assert!(c.no_density.unwrap().contains("not acceptable"));
        let c = count(&cells(&at, whole()), &drawn, "Tumor", None, None).unwrap();
        assert!(c.no_density.unwrap().contains("pixel size"));
        assert!(count(&Detections::new(), &drawn, "", None, None).is_err());
    }

    fn with_case(mut s: Slide, case: &str) -> Slide {
        s.metadata.push(crate::project::KeyValue {
            source: "user".into(),
            key: "Case".into(),
            value: case.into(),
        });
        s
    }

    fn run_all(
        slides: &[Slide],
        what: &What,
        read: impl FnMut(&Slide) -> Result<OnSlide, String>,
    ) -> (Table, Report) {
        let work = run(slides, what, read, |_| Ok(())).unwrap();
        work.table(&[]).unwrap()
    }

    fn get<'a>(t: &'a Table, slide: &str, column: &str) -> &'a str {
        let at = |c: &str| t.headers.iter().position(|h| h == c);
        let r = t.rows.iter().find(|r| r.values[0] == slide).unwrap();
        at(column).map_or("no column", |i| &r.values[i])
    }

    #[test]
    fn a_class_nobody_looked_for_is_not_zero() {
        let drawn = [outline("a", "Tumor", [0.0, 0.0, 1000.0, 1000.0])];
        let on = |at: &[(f32, f32, &str)], model: &str| {
            let mut run = whole();
            run["model"] = model.into();
            count(&cells(at, run), &drawn, "Tumor", Some(1.0), None).unwrap()
        };
        let both = [(1.0, 1.0, "T cell"), (2.0, 2.0, "B cell")];
        let counted = [
            ("P1", "s1", on(&both, "Net")),
            ("P1", "s2", on(&both[..1], "Net")),
            ("P2", "s3", on(&[(1.0, 1.0, "")], "Net")),
            ("P2", "s4", on(&[(1.0, 1.0, "Plasma cell")], "Other")),
        ];
        let asked: BTreeSet<&str> = ["s1", "s2", "s3", "s4"].into();
        let t = table(None, "Tumor", &asked, &counted);
        t.check().unwrap();
        assert_eq!(get(&t, "s1", "B cell: share of cells"), "50");
        assert_eq!(get(&t, "s1", "B cell: density"), "1");
        assert_eq!(get(&t, "s2", "B cell: share of cells"), "0");
        assert_eq!(get(&t, "s2", "B cell: density"), "0");
        assert_eq!(get(&t, "s3", "B cell: share of cells"), "");
        assert_eq!(get(&t, "s4", "B cell: share of cells"), "");
        assert_eq!(
            t.measured.as_ref().unwrap().units["All cells: density"],
            "per mm²"
        );

        // Counting one slide again leaves the others, and one that has
        // nothing any more loses its row.
        let asked: BTreeSet<&str> = ["s1", "s4"].into();
        let again = [("P1", "s1", on(&both[..1], "Net"))];
        let t = table(Some(&t), "Tumor", &asked, &again);
        assert_eq!(t.rows.len(), 3);
        assert_eq!(get(&t, "s1", "T cell: share of cells"), "100");
        assert!(t.rows.iter().all(|r| r.values[0] != "s4"));
    }

    #[test]
    fn distances_go_into_a_table_of_their_own() {
        let drawn = [outline("a", "Tumor", [0.0, 0.0, 1000.0, 1000.0])];
        let on = |at: &[(f32, f32, &str)], model: &str| {
            let mut run = whole();
            run["model"] = model.into();
            let s = Settings {
                from: "Immune cells".into(),
                to: "Tumor".into(),
                border: "Tumor".into(),
                bands: 1,
                ..Settings::default()
            };
            let r = spatial::measure(&cells(at, run), &drawn, Some(1.0), &s).unwrap();
            (s, r.result)
        };
        let near = [(980.0, 500.0, "Tumor"), (990.0, 500.0, "Immune cells")];
        let (s, one) = on(&near, "Net");
        let measured = [
            ("P1".to_owned(), "s1".to_owned(), one),
            ("P2".into(), "s2".into(), on(&near[..1], "Net").1),
            ("P3".into(), "s3".into(), on(&near[..1], "Other").1),
        ];
        let asked = ["s1", "s2", "s3"].map(str::to_owned).into();
        let t = distances_table(None, &s, &asked, &measured);
        t.check().unwrap();
        let median = "Immune cells to the nearest Tumor: median distance";
        assert_eq!(get(&t, "s1", median), "10");
        assert_eq!(t.measured.as_ref().unwrap().units[median], "µm");
        let density = "Immune cells, 0 to 50 µm inside the border of Tumor: density";
        let inside: f64 = get(&t, "s1", density).parse().unwrap();
        // One cell in a ring of 1000² - 900² µm².
        assert!((inside - 1.0 / 0.19).abs() < 0.01, "{inside}");
        // None there, by a model that finds them elsewhere, and by one that
        // may not know them.
        assert_eq!(get(&t, "s2", "Cells of Immune cells"), "0");
        assert_eq!((get(&t, "s2", median), get(&t, "s2", density)), ("", "0"));
        assert_eq!(get(&t, "s3", "Cells of Immune cells"), "");
        assert_eq!(get(&t, "s3", density), "");

        // One slide again leaves the others; other settings, another table.
        let again = distances_table(Some(&t), &s, &["s1".to_owned()].into(), &measured[..1]);
        assert_eq!(again.rows.len(), 3);
        let wider = Settings {
            radius_um: 60.0,
            ..s.clone()
        };
        assert_ne!(distances_name(&wider).0, t.id);
        assert_ne!(t.id, table_name("Tumor").0);
    }

    #[test]
    fn groups_are_learned_on_all_slides_or_found_again() {
        let on = |slide: &str, classes: [&str; 2]| {
            // Two fields far apart, one of each class.
            let at: Vec<(f32, f32, &str)> = (0..200)
                .map(|i| {
                    let far = if i < 100 { 0.0 } else { 5000.0 };
                    let (x, y) = ((i % 10) as f32 * 9.0, (i % 100 / 10) as f32 * 9.0);
                    (x + far, y, classes[i / 100])
                })
                .collect();
            let s = groups::Settings::default();
            Around {
                patient: format!("P{slide}"),
                name: format!("Slide {slide}"),
                slide: slide.into(),
                found_by: "Net".into(),
                checked: "no",
                classless: if slide == "s1" { 4.0 } else { 19.0 },
                mixes: groups::mixes(&cells(&at, whole()), &[], &s)
                    .unwrap()
                    .counts_only(),
            }
        };
        let s = groups::Settings {
            groups: 2,
            ..groups::Settings::default()
        };
        let around = [on("s1", ["Tumor", "Stroma"]), on("s2", ["Tumor", "Tumor"])];
        let asked = ["s1", "s2"].map(str::to_owned).into();
        let (t, model) = groups_table(&[], &s, &asked, &around).unwrap();
        t.check().unwrap();
        assert_eq!(model.learned_on, "2 slides together");
        let (tumour, stroma) = (
            "Group 1 (Tumor 100%): share of cells",
            "Group 2 (Stroma 100%): share of cells",
        );
        assert_eq!(
            (get(&t, "s1", tumour), get(&t, "s2", tumour)),
            ("50", "100")
        );
        assert_eq!((get(&t, "s1", stroma), get(&t, "s2", stroma)), ("50", "0"));
        let side_by_side = Compared::of(&around, &model);
        let percent = side_by_side.slides.iter().map(|s| s.percent.clone());
        assert_eq!(percent.collect::<Vec<_>>(), [[50.0, 50.0], [100.0, 0.0]]);
        assert_eq!(side_by_side.groups[1].0, "Stroma 100%");
        let caution = side_by_side.caution.unwrap();
        assert!(
            caution.contains("4% on Slide s1, 19% on Slide s2"),
            "{caution}"
        );
        assert_eq!(Compared::of(&around[..1], &model).caution, None);
        let m = t.measured.as_ref().unwrap();
        assert_eq!(m.units[tumour], "%");
        let kept: Model = serde_json::from_value(m.groups.clone().unwrap()).unwrap();
        assert_eq!(kept, model);
        // Learned anew, the groups are others: no row of the old ones stays.
        let one = ["s1".to_owned()].into();
        let had = [t];
        let (t, _) = groups_table(&had, &s, &one, &around[..1]).unwrap();
        assert_eq!((t.rows.len(), &t.id), (1, &had[0].id));
        // Found again, they are the same, so the other slides stay.
        let like = groups::Settings {
            like: Some(model),
            ..s
        };
        let (t, _) = groups_table(&[], &like, &asked, &around).unwrap();
        let (t, _) = groups_table(&[t], &like, &one, &around[..1]).unwrap();
        assert_eq!(t.rows.len(), 2);
        assert!(
            t.name.ends_with("as learned on 2 slides together"),
            "{}",
            t.name
        );
        assert!(What::of("Tumor", None, Some(like.clone())).is_err());
        assert!(What::of("", Some(Settings::default()), Some(like)).is_err());
    }

    #[test]
    fn a_slide_says_all_that_keeps_it_out() {
        let slide = |id: &str, case: &str| {
            let mut s = Slide {
                id: id.into(),
                name: id.into(),
                ..Slide::default()
            };
            if !case.is_empty() {
                s.metadata.push(crate::project::KeyValue {
                    source: "user".into(),
                    key: "Case".into(),
                    value: case.into(),
                });
            }
            s
        };
        let slides = [
            slide("neither", ""),
            slide("no-case", ""),
            slide("no-cells", "P1"),
            slide("fine", "P2"),
        ];
        let read = |s: &Slide| {
            let none = s.id == "neither" || s.id == "no-cells";
            Ok(OnSlide {
                cells: match none {
                    true => Detections::new(),
                    false => cells(&[(1.0, 1.0, "Tumor")], whole()),
                },
                drawn: Vec::new(),
                microns_per_pixel: Some(1.0),
                size: None,
            })
        };
        let work = run(&slides, &What::default(), read, |_| Ok(())).unwrap();
        let (t, report) = work.table(&[]).unwrap();
        let why = |id: &str| {
            let l = report.left_out.iter().find(|l| l.slide == id);
            l.unwrap().why.clone()
        };
        // #1127
        assert!(why("neither").contains("no cells have been detected"));
        assert!(why("neither").contains("no case"));
        assert!(!why("no-case").contains("no cells"));
        assert!(!why("no-cells").contains("no case"));

        // #1126: the numbers go with the slide.
        let at = |slides: &[Slide]| {
            let mut all = [t.clone()];
            follow_cases(&mut all, slides);
            let of = all[0].rows.iter().map(|r| r.patient.clone());
            of.collect::<Vec<_>>()
        };
        assert_eq!(at(&slides), ["P2"]);
        assert_eq!(at(&[slide("fine", "P3")]), ["P3"]);
        assert!(at(&[slide("fine", "")]).is_empty());
        let mut people = crate::clinical::patients(&[], &[slide("fine", "P3")]);
        let mut all = [t];
        follow_cases(&mut all, &[slide("fine", "P3")]);
        let cells = crate::measured::Measures {
            measured: vec![crate::measured::field_id("cells", CELLS)],
            checked: false,
        };
        let who = crate::clinical_stats::Who::default();
        crate::measured::attach(&mut people, &all, &cells, &who, &[]);
        assert_eq!(people[0].measured[0].value, "1");
    }

    #[test]
    fn classes_never_share_a_table() {
        assert_ne!(table_name("Tumor*").0, table_name("Tumor").0);
        assert_ne!(table_name("CD3+").0, table_name("CD3-").0);
    }
}
