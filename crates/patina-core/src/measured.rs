//! What Patina measured on a project's scans and slides ([`Table::measured`]),
//! beside what is known about the patients: which numbers there are, those of
//! each patient, and a table of patients to save.
//!
//! A measured number is asked by an id like a shared field
//! (`measured:<table>/<column>`) and is a number everywhere one is: a chart,
//! a filter, a plot. There can be thousands, so only those asked for are read.
//! A patient with two scans has two numbers. They stay apart: none is picked,
//! and no mean is taken.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::clinical::{self, Field, Kind, Patient, Table};
use crate::clinical_stats::{Who, values};
use crate::phi_triage::csv_cell;

const PREFIX: &str = "measured:";
/// The column that tells the series of one scan from each other.
const SERIES: &str = "Series";
/// Shown first, because they are the ones most often wanted.
const FIRST: [(&str, &str); 4] = [
    ("shape_volume", "Volume"),
    ("shape_maximum_diameter", "Longest diameter"),
    ("intensity_mean", "Mean attenuation"),
    ("intensity_std", "Standard deviation of attenuation"),
];

pub fn is_measured(field: &str) -> bool {
    field.starts_with(PREFIX)
}

/// What a measured column is asked by.
pub fn field_id(table: &str, column: &str) -> String {
    format!("{PREFIX}{table}/{column}")
}

/// A measured column's name in words: `shape_surface_area` is "Shape surface
/// area".
fn said(column: &str) -> String {
    if let Some((_, label)) = FIRST.iter().find(|f| f.0 == column) {
        return (*label).to_owned();
    }
    // Words already, with a class of cells in them that keeps its name.
    if column.contains(' ') {
        return column.to_owned();
    }
    let mut words = column.replace('_', " ");
    if let Some(first) = words.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    words
}

/// What a table of measurements is about: "Liver on CT".
fn subject(table: &Table) -> &str {
    table.name.strip_suffix(": features").unwrap_or(&table.name)
}

/// The measured numbers to read.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct Measures {
    /// Their ids, `measured:<table>/<column>`.
    pub measured: Vec<String>,
    /// Only numbers from outlines that a person checked.
    pub checked: bool,
}

/// One measured column.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Number {
    /// What to ask for it by.
    pub field: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub unit: String,
}

/// A table of measurements, and the numbers in it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Numbers {
    pub table: String,
    pub name: String,
    pub numbers: Vec<Number>,
}

/// The measured numbers that can be asked for. The same table in several
/// projects is named once.
pub fn numbers<'a>(tables: impl IntoIterator<Item = &'a Table>) -> Vec<Numbers> {
    let mut out: Vec<Numbers> = Vec::new();
    for t in tables {
        let Some(m) = &t.measured else { continue };
        let i = out.iter().position(|n| n.table == t.id).unwrap_or_else(|| {
            out.push(Numbers {
                table: t.id.clone(),
                name: subject(t).to_owned(),
                numbers: Vec::new(),
            });
            out.len() - 1
        });
        let mut new: Vec<&String> = t
            .headers
            .iter()
            .filter(|h| m.units.contains_key(*h))
            .collect();
        new.sort_by_key(|h| FIRST.iter().position(|f| f.0 == **h).unwrap_or(FIRST.len()));
        for h in new {
            let field = field_id(&t.id, h);
            if !out[i].numbers.iter().any(|n| n.field == field) {
                out[i].numbers.push(Number {
                    field,
                    label: said(h),
                    unit: m.units[h].clone(),
                });
            }
        }
    }
    out
}

/// Whether a person checked what was measured.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum Checked {
    Yes,
    No,
    #[default]
    NotStated,
}

/// One number, measured on one of a patient's scans or slides.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Measurement {
    pub field: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub unit: String,
    pub value: String,
    pub shown: String,
    /// The scan or slide, as in the patient's `scans` or `slides`.
    pub image: String,
    /// What it is called.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub image_name: String,
    /// Which series of the scan.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub series: String,
    /// What was measured, as its table is called: "Liver on CT".
    pub about: String,
    /// Who or what drew the outline or found the cells, and which of the two,
    /// in the table's words: "Outlined by".
    pub outlined_by: String,
    pub outlined: String,
    pub checked: Checked,
    /// What was checked or not, likewise: "Cells checked by a person".
    pub checks: String,
    /// The program that measured, with its version.
    pub by: String,
    /// The slide's cells have been saved again since they were counted.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub changed: bool,
}

/// The scan or slide and the series that a row of the saved table is of.
type On<'a> = Option<(&'a str, &'a str)>;
/// What a column says in a row.
type Cell<'a> = &'a dyn Fn(&Patient, On<'_>) -> String;

impl Measurement {
    pub(crate) fn as_field(&self) -> Field {
        Field {
            id: self.field.clone(),
            label: self.label.clone(),
            unit: self.unit.clone(),
            ..unnamed(&self.field)
        }
    }

    /// What tells one image from another.
    fn on(&self) -> (&str, &str) {
        (&self.image, &self.series)
    }
}

/// A measured number nobody has a value of.
pub(crate) fn unnamed(id: &str) -> Field {
    Field {
        id: id.to_owned(),
        label: id.rsplit('/').next().map(said).unwrap_or_default(),
        kind: Kind::Number,
        ..Field::default()
    }
}

/// A number as people read it: four digits, or as many as stand before the
/// point.
pub fn short(n: f64) -> String {
    if n == 0.0 || !n.is_finite() {
        return if n == 0.0 { "0".into() } else { String::new() };
    }
    let before = n.abs().log10().floor() as i32;
    let digits = usize::try_from(3 - before).unwrap_or(0).min(12);
    let text = format!("{n:.digits$}");
    if text.contains('.') {
        text.trim_end_matches('0').trim_end_matches('.').to_owned()
    } else {
        text
    }
}

/// Whether a row can be of this patient: a measured one names the scan or
/// slide, which has to be theirs.
pub(crate) fn is_of(t: &Table, row: &clinical::Row, p: &Patient) -> bool {
    let Some(m) = &t.measured else { return true };
    let at = t.headers.iter().position(|h| *h == m.scan_column);
    let on = at.map_or("", |i| row.values[i].trim());
    p.scans.iter().any(|s| s == on) || p.slides.iter().any(|s| s == on)
}

/// Give the patients the measured numbers that `measures`, the filters of
/// `who` and `also` ask for. A number belongs to a patient by its scan or
/// slide and their name both: numbers alone repeat between studies.
pub fn attach<'a>(
    people: &mut [Patient],
    tables: impl IntoIterator<Item = &'a Table>,
    measures: &Measures,
    who: &Who,
    also: &[&str],
) {
    let mut wanted: Vec<&str> = Vec::new();
    let asked = measures.measured.iter().map(String::as_str);
    let filters = who.filters.iter().map(|f| f.field.as_str());
    for id in asked.chain(filters).chain(also.iter().copied()) {
        if is_measured(id) && !wanted.contains(&id) {
            wanted.push(id);
        }
    }
    if wanted.is_empty() {
        return;
    }
    for t in tables {
        let Some(m) = &t.measured else { continue };
        let columns: Vec<(usize, String)> = t
            .headers
            .iter()
            .enumerate()
            .filter(|(_, h)| m.units.contains_key(*h))
            .map(|(i, h)| (i, field_id(&t.id, h)))
            .filter(|(_, id)| wanted.contains(&id.as_str()))
            .collect();
        if columns.is_empty() {
            continue;
        }
        let at = |name: &str| t.headers.iter().position(|h| h == name);
        let (image, series) = (at(&m.scan_column), at(SERIES));
        let (outlined, checked) = (at(&m.outlines_column), at(&m.checked_column));
        let mut rows: BTreeMap<String, Vec<&clinical::Row>> = BTreeMap::new();
        for r in &t.rows {
            rows.entry(clinical::same(&r.patient)).or_default().push(r);
        }
        for p in people.iter_mut() {
            for r in rows.get(&clinical::same(&p.id)).into_iter().flatten() {
                let text = |i: Option<usize>| i.map_or("", |i| r.values[i].trim());
                let on = text(image);
                if !is_of(t, r, p) {
                    continue;
                }
                let checked = match text(checked) {
                    "yes" => Checked::Yes,
                    "no" => Checked::No,
                    _ => Checked::NotStated,
                };
                for (i, field) in &columns {
                    let value = r.values[*i].trim();
                    let Some(n) = value.parse::<f64>().ok().filter(|n| n.is_finite()) else {
                        continue;
                    };
                    if measures.checked && checked != Checked::Yes {
                        *p.unchecked.entry(field.clone()).or_default() += 1;
                        continue;
                    }
                    let unit = m.units[&t.headers[*i]].clone();
                    let new = Measurement {
                        field: field.clone(),
                        label: format!("{}, {}", said(&t.headers[*i]), subject(t)),
                        value: value.to_owned(),
                        shown: format!("{} {unit}", short(n)).trim_end().to_owned(),
                        unit,
                        image: on.to_owned(),
                        image_name: p.name_of(on).to_owned(),
                        series: text(series).to_owned(),
                        about: subject(t).to_owned(),
                        outlined_by: text(outlined).to_owned(),
                        outlined: m.outlines_column.clone(),
                        checked,
                        checks: m.checked_column.clone(),
                        by: format!("{} {}", m.by, m.version).trim_end().to_owned(),
                        changed: m.is_old(on),
                    };
                    if !p.measured.contains(&new) {
                        p.measured.push(new);
                    }
                }
            }
        }
    }
}

/// What a list has to say beside a patient's numbers of one field: how many
/// of them nobody checked, how many such were left out, and how many are of
/// cells that have changed since. `cell` in the browser's
/// `patients.svelte.js` has the same words.
pub fn remarks(p: &Patient, field: &str) -> Vec<String> {
    let all: Vec<&Measurement> = p.measured.iter().filter(|m| m.field == field).collect();
    let count = |is: &dyn Fn(&Measurement) -> bool| all.iter().filter(|m| is(m)).count();
    let say = |n: usize, what: &str| match (n, all.len()) {
        (0, _) => None,
        (n, of) if n == of => Some(what.to_owned()),
        (n, of) => Some(format!("{n} of {of} {what}")),
    };
    let left = p.unchecked.get(field).copied().unwrap_or(0);
    [
        say(count(&|m| m.checked == Checked::No), "not checked"),
        say(
            count(&|m| m.checked == Checked::NotStated),
            "not stated if checked",
        ),
        match (left, all.len()) {
            (0, _) => None,
            (_, 0) => Some("not checked".into()),
            (n, _) => Some(format!("{n} more not checked")),
        },
        say(count(&|m| m.changed), "counted before cells changed"),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// Where a chart's numbers come from, in words.
pub(crate) fn note(people: &[&Patient], field: &str) -> String {
    let all: Vec<&Measurement> = people
        .iter()
        .flat_map(|p| &p.measured)
        .filter(|m| m.field == field)
        .collect();
    let of_scans = |p: &&Patient| {
        let its = p.measured.iter().filter(|m| m.field == field);
        its.filter(|m| p.scans.contains(&m.image)).count()
    };
    let scans: usize = people.iter().map(of_scans).sum();
    let what = match all.len() - scans {
        0 => "scan",
        n if n == all.len() => "slide",
        _ => "image",
    };
    let s = if all.len() == 1 { "" } else { "s" };
    let mut by: Vec<&str> = all.iter().map(|m| m.by.as_str()).collect();
    by.sort_unstable();
    by.dedup();
    let checks = all.first().map_or("", |m| &m.checks);
    let count = |c: Checked| all.iter().filter(|m| m.checked == c).count();
    let mut out = format!(
        "Measured by {} on {} {what}{s}. {checks}: {} of {}",
        by.join(" and "),
        all.len(),
        count(Checked::Yes),
        all.len()
    );
    let unknown = count(Checked::NotStated);
    if unknown > 0 {
        out.push_str(&format!("; not stated for {unknown}"));
    }
    out.push('.');
    let old = all.iter().filter(|m| m.changed).count();
    if old > 0 {
        out.push_str(&format!(
            " {old} {} counted before the cells on the slide last changed.",
            if old == 1 { "was" } else { "were" }
        ));
    }
    let several = people
        .iter()
        .filter(|p| p.measured.iter().filter(|m| m.field == field).count() > 1)
        .count();
    if several > 0 {
        out.push_str(&format!(
            " {several} patient{} more than one, and count{} under each value.",
            if several == 1 { " has" } else { "s have" },
            if several == 1 { "s" } else { "" },
        ));
    }
    out
}

/// A patient's values of two numbers, with the image they were measured on
/// (empty for what is not measured). Two measured numbers go together when
/// they are of the same image, or when the patient has one of each.
pub(crate) fn pairs(p: &Patient, x: &str, y: &str) -> Vec<(String, f64, f64)> {
    let of = |id: &str| -> Vec<(On, f64)> {
        if is_measured(id) {
            let all = p.measured.iter().filter(|m| m.field == id);
            all.filter_map(|m| Some((Some(m.on()), m.value.parse().ok()?)))
                .collect()
        } else {
            let one = values(p, id).first().and_then(|v| v.parse().ok());
            one.map(|n| (None, n)).into_iter().collect()
        }
    };
    let (xs, ys) = (of(x), of(y));
    let one_each = xs.len() == 1 && ys.len() == 1;
    let mut out = Vec::new();
    for (on_x, a) in &xs {
        for (on_y, b) in &ys {
            let together = match (on_x, on_y) {
                (Some(a), Some(b)) => a == b || one_each,
                _ => true,
            };
            if together {
                let image = on_x.or(*on_y).map_or("", |on| on.0);
                out.push((image.to_owned(), *a, *b));
            }
        }
    }
    out
}

/// The patients as a table (CSV): a column for each shared field that anyone
/// has a value for and for each measured number, and a row for each patient,
/// or for each scan or slide that was measured.
pub fn csv(people: &[Patient], measures: &Measures) -> String {
    let mut head: Vec<String> = Vec::new();
    let mut rows: Vec<Vec<String>> = Vec::new();
    // Whose row it is, and of which image.
    let mut of: Vec<(&Patient, On)> = Vec::new();
    for p in people {
        let mut on: Vec<(&str, &str)> = p
            .measured
            .iter()
            .filter(|m| measures.measured.contains(&m.field))
            .map(Measurement::on)
            .collect();
        on.sort_unstable();
        on.dedup();
        if on.is_empty() {
            of.push((p, None));
        }
        of.extend(on.into_iter().map(|on| (p, Some(on))));
    }
    rows.resize(of.len(), Vec::new());
    let mut column = |name: String, cell: Cell<'_>| {
        let cells: Vec<String> = of.iter().map(|(p, on)| cell(p, *on)).collect();
        if cells.iter().all(String::is_empty) {
            return;
        }
        head.push(csv_cell(&name));
        for (row, cell) in rows.iter_mut().zip(cells) {
            // A number is none of the formulas that csv_cell looks for.
            row.push(match cell.parse::<f64>() {
                Ok(_) => cell,
                Err(_) => csv_cell(&cell),
            });
        }
    };
    column("Patient".into(), &|p, _| p.id.clone());
    column("Study".into(), &|p, _| p.study.clone());
    column("Projects".into(), &|p, _| {
        let names: Vec<&str> = p.projects.iter().map(|x| x.name.as_str()).collect();
        names.join("; ")
    });
    column("Slides".into(), &|p, _| p.slides.len().to_string());
    column("Scans".into(), &|p, _| p.scans.len().to_string());
    for f in clinical::fields() {
        let name = match f.unit.as_str() {
            "" => f.label.clone(),
            unit => format!("{} ({unit})", f.label),
        };
        let said = |p: &Patient, get: &dyn Fn(&clinical::Value) -> Option<String>| {
            let own: Vec<_> = p.values.iter().filter(|v| v.field == f.id).collect();
            let has = own.iter().any(|v| v.value.is_some());
            let samples = p.samples.iter().flat_map(|s| &s.values);
            let theirs: Vec<_> = samples.filter(|v| v.field == f.id).collect();
            let from = if has || theirs.is_empty() {
                own
            } else {
                theirs
            };
            let mut all: Vec<String> = from
                .into_iter()
                .filter_map(get)
                .filter(|s| !s.is_empty())
                .collect();
            all.sort_unstable();
            all.dedup();
            all.join("; ")
        };
        column(name, &|p, _| {
            said(p, &|v| {
                let value = v.value.as_deref()?;
                Some(match f.kind {
                    Kind::Number => value.to_owned(),
                    _ => f.shown(value),
                })
            })
        });
        column(format!("{}: how stated", f.label), &|p, _| {
            said(p, &|v| v.value.as_ref().map(|_| v.detail.clone()))
        });
        column(
            format!("{}: published, not comparable", f.label),
            &|p, _| said(p, &|v| v.value.is_none().then(|| v.published.clone())),
        );
    }
    let sample = |id: &String| {
        let mut all = people.iter().flat_map(|p| &p.measured);
        all.find(|m| m.field == *id)
    };
    let asked: Vec<&Measurement> = measures.measured.iter().filter_map(sample).collect();
    column("Scan or slide measured".into(), &|p, on| {
        let mut all = p.measured.iter();
        let its = all.find(|m| Some(m.on()) == on);
        its.map(|m| m.image_name.clone()).unwrap_or_default()
    });
    // Names repeat and change: this one tells two images apart.
    column(
        "Scan or slide measured: id in the project".into(),
        &|_, on| on.map_or("", |on| on.0).to_owned(),
    );
    column("Series measured".into(), &|_, on| {
        on.map_or("", |on| on.1).to_owned()
    });
    let its = |p: &Patient, on: On, id: &str| {
        let mut all = p.measured.iter();
        all.find(|m| m.field == id && Some(m.on()) == on).cloned()
    };
    for (i, m) in asked.iter().enumerate() {
        let name = match m.unit.as_str() {
            "" => m.label.clone(),
            unit => format!("{} ({unit})", m.label),
        };
        column(name, &|p, on| {
            its(p, on, &m.field).map(|m| m.value).unwrap_or_default()
        });
        // Once for each table, after its last number.
        let table = |m: &Measurement| m.field.split('/').next().map(str::to_owned);
        if asked[i + 1..].iter().any(|n| table(n) == table(m)) {
            continue;
        }
        let ids: Vec<&str> = asked
            .iter()
            .filter(|n| table(n) == table(m))
            .map(|n| n.field.as_str())
            .collect();
        let any = |p: &Patient, on: On| ids.iter().find_map(|id| its(p, on, id));
        let (about, lower) = (&m.about, |s: &str| s.to_lowercase());
        column(format!("{about}: {}", lower(&m.outlined)), &|p, on| {
            any(p, on).map(|m| m.outlined_by).unwrap_or_default()
        });
        column(format!("{about}: {}", lower(&m.checks)), &|p, on| {
            let said = any(p, on).map(|m| match m.checked {
                Checked::Yes => "yes",
                Checked::No => "no",
                Checked::NotStated => "not stated",
            });
            said.unwrap_or_default().to_owned()
        });
        // What was left out for that was measured all the same.
        column(format!("{about}: measured but not checked"), &|p, _| {
            let left = ids.iter().filter_map(|id| p.unchecked.get(*id)).max();
            left.map(usize::to_string).unwrap_or_default()
        });
        // #1152
        column(format!("{about}: cells changed since"), &|p, on| {
            let old = any(p, on).filter(|m| m.changed);
            old.map_or("", |_| "yes").to_owned()
        });
        column(format!("{about}: measured by"), &|p, on| {
            any(p, on).map(|m| m.by).unwrap_or_default()
        });
    }
    let mut out = head.join(",");
    out.push('\n');
    for r in rows {
        out.push_str(&r.join(","));
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clinical::{Measured, Place, Row, Value};
    use crate::clinical_stats::{Ask, Filter, find, summary};

    fn table(rows: &[(&str, &str, &str, &str, &str)]) -> Table {
        Table {
            id: "features-ct-liver".into(),
            name: "Liver on CT: features".into(),
            headers: [
                "Scan",
                "Series",
                "Outlined by",
                "Outline checked by a person",
                "intensity_mean",
                "shape_volume",
            ]
            .map(String::from)
            .to_vec(),
            rows: rows
                .iter()
                .map(|(patient, scan, checked, mean, volume)| Row {
                    patient: (*patient).into(),
                    sample: String::new(),
                    values: [*scan, "1.2", "A model", checked, mean, volume]
                        .map(String::from)
                        .to_vec(),
                })
                .collect(),
            measured: Some(Measured {
                by: "Patina".into(),
                version: "1.0".into(),
                scan_column: "Scan".into(),
                outlines_column: "Outlined by".into(),
                groups: None,
                counted: None,
                checked_column: "Outline checked by a person".into(),
                units: [("shape_volume", "mm³"), ("intensity_mean", "HU")]
                    .map(|(a, b)| (a.to_owned(), b.to_owned()))
                    .into(),
            }),
            ..Table::default()
        }
    }

    fn person(id: &str, scans: &[&str], age: &str) -> Patient {
        let value = (!age.is_empty()).then(|| Value {
            field: "age".into(),
            label: "Age".into(),
            value: Some(age.into()),
            shown: None,
            detail: "at diagnosis".into(),
            published: age.into(),
            column: "age".into(),
            table: "t".into(),
            differs: Vec::new(),
        });
        Patient {
            namesakes: Vec::new(),
            id: id.into(),
            study: String::new(),
            slides: Vec::new(),
            scans: scans.iter().map(|s| (*s).into()).collect(),
            names: scans
                .iter()
                .filter(|s| **s != "study:3")
                .map(|s| ((*s).into(), s.replace("study:", "Abdomen CT ")))
                .collect(),
            values: value.into_iter().collect(),
            samples: Vec::new(),
            measured: Vec::new(),
            unchecked: BTreeMap::new(),
            projects: Vec::<Place>::new(),
        }
    }

    const VOLUME: &str = "measured:features-ct-liver/shape_volume";
    const MEAN: &str = "measured:features-ct-liver/intensity_mean";

    /// P1 has two scans, P2 one that a person checked, P3 none measured.
    fn people(measures: &Measures) -> Vec<Patient> {
        let t = table(&[
            ("P1", "study:1", "no", "-101.25", "1500000.5"),
            ("p1", "study:2", "no", "55", "1200000"),
            ("P2", "study:3", "yes", "60", "900000"),
            // Another study's patient of the same name.
            ("P3", "study:9", "yes", "60", "1"),
        ]);
        let mut all = vec![
            person("P1", &["study:1", "study:2"], "61"),
            person("P2", &["study:3"], "48"),
            person("P3", &["study:4"], "70"),
        ];
        attach(&mut all, [&t], measures, &Who::default(), &[]);
        all
    }

    fn both(checked: bool) -> Measures {
        Measures {
            measured: vec![VOLUME.into(), MEAN.into()],
            checked,
        }
    }

    #[test]
    fn the_numbers_there_are_have_names_and_units() {
        let n = numbers([&table(&[]), &table(&[])]);
        assert_eq!(n.len(), 1);
        assert_eq!(n[0].name, "Liver on CT");
        let said: Vec<_> = n[0]
            .numbers
            .iter()
            .map(|n| (n.field.as_str(), n.label.as_str(), n.unit.as_str()))
            .collect();
        assert_eq!(
            said,
            [(VOLUME, "Volume", "mm³"), (MEAN, "Mean attenuation", "HU")]
        );
        assert_eq!(said_of("glcm_joint_entropy"), "Glcm joint entropy");
    }

    fn said_of(column: &str) -> String {
        said(column)
    }

    #[test]
    fn a_patients_scans_stay_apart() {
        let all = people(&both(false));
        assert_eq!(all[0].measured.len(), 4);
        assert!(all[2].measured.is_empty(), "the scan is not P3's");
        let ask = Ask {
            by: VOLUME.into(),
            x: "age".into(),
            y: VOLUME.into(),
            measures: both(false),
        };
        let s = summary(&all, &Who::default(), &ask);
        let c = s.charts.iter().find(|c| c.field == VOLUME).unwrap();
        assert_eq!(
            (c.label.as_str(), c.unit.as_str()),
            ("Volume, Liver on CT", "mm³")
        );
        // Under each of their two volumes, P1 is counted.
        assert_eq!(c.bins.iter().map(|b| b.count.all).sum::<usize>(), 3);
        assert_eq!(c.missing.all, 1);
        assert_eq!(
            c.note,
            "Measured by Patina 1.0 on 3 scans. Outline checked by a person: 1 of 3. 1 patient has more than one, and counts under each value."
        );
        let dots: Vec<_> = s
            .points
            .iter()
            .map(|p| (p.image.as_str(), p.x, p.y))
            .collect();
        assert_eq!(
            dots,
            [
                ("study:1", 61.0, 1_500_000.5),
                ("study:2", 61.0, 1_200_000.0),
                ("study:3", 48.0, 900_000.0)
            ]
        );
        // Two measured numbers go together by scan.
        let ask = Ask {
            x: MEAN.into(),
            y: VOLUME.into(),
            ..ask
        };
        assert_eq!(summary(&all, &Who::default(), &ask).points.len(), 3);
    }

    #[test]
    fn a_filter_and_the_order_take_measured_numbers() {
        let who = Who {
            filters: vec![Filter {
                field: VOLUME.into(),
                from: Some(1e6),
                ..Filter::default()
            }],
            ..Who::default()
        };
        assert!(who.check().is_ok());
        let ids = |all: Vec<Patient>| all.into_iter().map(|p| p.id).collect::<Vec<_>>();
        assert_eq!(ids(find(people(&both(false)), &who, "", false)), ["P1"]);
        let everyone = Who::default();
        let sorted = |down| ids(find(people(&both(false)), &everyone, VOLUME, down));
        assert_eq!(sorted(false), ["P2", "P1", "P3"]);
        assert_eq!(sorted(true), ["P1", "P2", "P3"]);
    }

    #[test]
    fn only_checked_outlines_when_asked() {
        let all = people(&both(true));
        assert!(all[0].measured.is_empty());
        assert_eq!(all[1].measured.len(), 2);
        // What was left out is known: it was measured.
        assert_eq!(all[0].unchecked[VOLUME], 2);
        assert!(all[1].unchecked.is_empty() && all[2].unchecked.is_empty());
        assert!(people(&both(false))[0].unchecked.is_empty());
    }

    #[test]
    fn the_table_has_a_row_for_each_scan() {
        let mut all = people(&both(false));
        all[1].id = "=P2".into();
        let text = csv(&all, &both(false));
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(
            lines,
            [
                "Patient,Slides,Scans,Age (years),Age: how stated,Scan or slide measured,Scan or slide measured: id in the project,Series measured,\"Volume, Liver on CT (mm³)\",\"Mean attenuation, Liver on CT (HU)\",Liver on CT: outlined by,Liver on CT: outline checked by a person,Liver on CT: measured by",
                "P1,0,2,61,at diagnosis,Abdomen CT 1,study:1,1.2,1500000.5,-101.25,A model,no,Patina 1.0",
                "P1,0,2,61,at diagnosis,Abdomen CT 2,study:2,1.2,1200000,55,A model,no,Patina 1.0",
                "'=P2,0,1,48,at diagnosis,study:3,study:3,1.2,900000,60,A model,yes,Patina 1.0",
                "P3,0,1,70,at diagnosis,,,,,,,,",
            ]
        );
        assert_eq!(csv(&all, &Measures::default()).lines().count(), 4);
        // With only what a person checked, the table says what that left out.
        let text = csv(&people(&both(true)), &both(true));
        let rows: Vec<Vec<&str>> = text.lines().map(|l| l.split(',').collect()).collect();
        let at = |r: &Vec<&str>| r[r.len() - 2].to_owned();
        assert_eq!(at(&rows[0]), "Liver on CT: measured but not checked");
        assert_eq!([at(&rows[1]), at(&rows[2]), at(&rows[3])], ["2", "", ""]);
    }

    #[test]
    fn numbers_are_short_but_never_nothing() {
        let said = [1_512_340.7, 61.0, 0.001_234_6, -101.25, 0.0].map(short);
        assert_eq!(said, ["1512341", "61", "0.001235", "-101.2", "0"]);
    }
}
