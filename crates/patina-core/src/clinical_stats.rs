//! Simple statistics of a project's patients: which fit some filters, how
//! many have each value of the shared fields, and how long they lived.
//!
//! A finer choice counts under the one it is a part of: stage IIIA under
//! III. A patient whose samples have different values counts under each, but
//! only the slides of the samples that fit are among those shown. No value is ever filled in: who has none stated is counted apart.

use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

use patina_stats::survival::{Followed, kaplan_meier, log_rank};
use serde::{Deserialize, Serialize};

use crate::clinical::{
    self, Choice, Field, Kind, Level, Origin, Patient, Row, Table, Value, case_of, fields, same,
};
use crate::clinical_import;
use crate::measured::{self, Measures};
use crate::project::{Slide, SlideId};
use crate::terms;

/// The fields survival is worked out from.
const TIME: &str = "survival-days";
const STATUS: &str = "vital-status";
const DEAD: &str = "dead";

/// The most bars of a chart, and curves of a survival plot.
const BARS: usize = 14;
const CURVES: usize = 5;
/// Compare the patients who fit with all others.
pub const GROUP: &str = "group";

/// What a patient's study is asked by, like a shared field: the catalog
/// dataset their images come from. No table gives it.
pub const STUDY: &str = "study";
/// The study of images that come from no public one.
const OWN: &str = "own";

/// A shared field, the study, or a number that Patina measured. Such a
/// number's unit is known only with its values ([`known`]).
pub fn field(id: &str) -> Option<Cow<'static, Field>> {
    static ONE: OnceLock<Field> = OnceLock::new();
    if measured::is_measured(id) {
        return Some(Cow::Owned(measured::unnamed(id)));
    }
    if id != STUDY {
        return clinical::field(id).map(Cow::Borrowed);
    }
    Some(Cow::Borrowed(ONE.get_or_init(|| Field {
        id: STUDY.into(),
        label: "Study".into(),
        kind: Kind::Text,
        about: "The public study the images come from".into(),
        choices: vec![Choice {
            id: OWN.into(),
            label: "Not from a public study".into(),
            ..Choice::default()
        }],
        ..Field::default()
    })))
}

/// The field, with a measured number's own name and unit.
fn known(id: &str, people: &[&Patient]) -> Option<Cow<'static, Field>> {
    let mut all = people.iter().flat_map(|p| &p.measured);
    match all.find(|m| m.field == id) {
        Some(m) => Some(Cow::Owned(m.as_field())),
        None => field(id),
    }
}

/// What a patient's value of one field has to be. Everything given is an
/// alternative: a value in `any`, a number in the range, or none stated.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct Filter {
    /// A shared field's id.
    pub field: String,
    /// Values, by the field's own ids. Stage III takes IIIA too.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub any: Vec<String>,
    /// From this number, and below `to`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<f64>,
    /// Patients with no value that can be compared.
    #[serde(default)]
    pub missing: bool,
}

/// Whom to look at.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct Who {
    /// All must hold.
    pub filters: Vec<Filter>,
    /// Part of a patient's name.
    pub text: String,
}

/// The shared terms of a field that takes a study's own words. "Upper lobe,
/// lung" is charted as lung.
fn shared(f: &Field, value: &str) -> Vec<String> {
    let kind = match f.id.as_str() {
        "site" | "sample-site" => terms::Kind::Organ,
        "diagnosis" => terms::Kind::Diagnosis,
        _ => return Vec::new(),
    };
    let mut found = terms::known(kind, value);
    // Tables write "Leiomyosarcoma, NOS" with and without the comma.
    if found.is_empty()
        && kind == terms::Kind::Diagnosis
        && let Some(v) = value.strip_suffix(" NOS")
    {
        found.push(format!("{}, NOS", v.trim_end_matches(',')));
    }
    found
        .into_iter()
        .map(|t| {
            let mut c = t.chars();
            let first = c.next().map(|c| c.to_uppercase().collect::<String>());
            first.unwrap_or_default() + c.as_str()
        })
        .collect()
}

/// What a value is charted under: the whole it is a part of. A place that is
/// in two organs is under both.
fn tops(f: &Field, value: &str) -> Vec<String> {
    let found = shared(f, value);
    if found.is_empty() {
        return line(f, value)
            .last()
            .map(|v| (*v).to_owned())
            .into_iter()
            .collect();
    }
    found
}

/// The choices from `id` up to the one it is a part of last.
fn line<'a>(f: &'a Field, id: &'a str) -> Vec<&'a str> {
    let mut out = vec![id];
    while let Some(c) = f.choices.iter().find(|c| c.id == *out[out.len() - 1])
        && !c.within.is_empty()
        && !out.contains(&c.within.as_str())
    {
        out.push(&c.within);
    }
    out
}

/// A patient's comparable values of a field, their own before their
/// samples'.
pub(crate) fn values<'a>(p: &'a Patient, id: &str) -> Vec<&'a str> {
    if id == STUDY {
        return vec![if p.study.is_empty() { OWN } else { &p.study }];
    }
    if measured::is_measured(id) {
        let all = p.measured.iter().filter(|m| m.field == id);
        return all.map(|m| m.value.as_str()).collect();
    }
    let of = |all: &'a [Value]| {
        all.iter()
            .filter(|v| v.field == id)
            .filter_map(|v| v.value.as_deref())
    };
    let mut out: Vec<&str> = of(&p.values).collect();
    if out.is_empty() {
        out = p.samples.iter().flat_map(|s| of(&s.values)).collect();
        out.sort_unstable();
        out.dedup();
    }
    out
}

fn number(p: &Patient, id: &str) -> Option<f64> {
    values(p, id).first()?.parse().ok()
}

fn numbers(p: &Patient, id: &str) -> Vec<f64> {
    let all = values(p, id).into_iter();
    all.filter_map(|v| v.parse().ok()).collect()
}

/// The patient's number, unless they have several that differ.
fn one_number(p: &Patient, id: &str) -> Option<f64> {
    let all = numbers(p, id);
    let first = *all.first()?;
    all.iter().all(|n| *n == first).then_some(first)
}

impl Filter {
    fn passes(&self, p: &Patient) -> bool {
        self.takes(&values(p, &self.field))
    }

    /// Whether any of these values of the field fits.
    fn takes(&self, has: &[&str]) -> bool {
        let Some(f) = field(&self.field) else {
            return false;
        };
        if has.is_empty() {
            return self.missing;
        }
        let ranged = self.from.is_some() || self.to.is_some();
        has.iter().any(|v| {
            line(&f, v)
                .into_iter()
                .map(str::to_owned)
                .chain(shared(&f, v))
                .any(|id| self.any.iter().any(|a| a.eq_ignore_ascii_case(&id)))
                || ranged
                    && v.parse::<f64>().is_ok_and(|n| {
                        self.from.is_none_or(|a| n >= a) && self.to.is_none_or(|b| n < b)
                    })
        })
    }
}

impl Who {
    /// Whether every filter is on a shared field.
    pub fn check(&self) -> Result<(), String> {
        match self.filters.iter().find(|f| field(&f.field).is_none()) {
            Some(f) => Err(format!("there is no shared field {}", f.field)),
            None => Ok(()),
        }
    }

    /// Whether the patient fits, leaving out the filters on `but`: a chart
    /// shows what else could be chosen in it.
    fn fits(&self, p: &Patient, but: &str) -> bool {
        let text = self.text.trim();
        (text.is_empty() || p.id.to_lowercase().contains(&text.to_lowercase()))
            && self.filters.iter().all(|f| f.field == but || f.passes(p))
    }

    /// The slides to show of a patient who fits. Where a field is stated for
    /// the samples and not for the patient, a slide goes by its own sample:
    /// a biopsy graded normal is not shown for the patient's other biopsy
    /// with dysplasia.
    pub fn slides<'a>(&self, p: &'a Patient) -> Vec<&'a SlideId> {
        let stated = |v: &'a Value, field: &str| {
            let fits = v.field == field;
            v.value.as_deref().filter(|_| fits)
        };
        let by_sample: Vec<&Filter> = self
            .filters
            .iter()
            .filter(|f| {
                let has = |all: &'a [Value]| all.iter().any(|v| stated(v, &f.field).is_some());
                !has(&p.values) && p.samples.iter().any(|s| has(&s.values))
            })
            .collect();
        let fits = |slide: &SlideId| {
            by_sample.iter().all(|f| {
                let own: Vec<&str> = p
                    .samples
                    .iter()
                    .filter(|s| s.slides.contains(slide))
                    .flat_map(|s| s.values.iter().filter_map(|v| stated(v, &f.field)))
                    .collect();
                f.takes(&own)
            })
        };
        p.slides.iter().filter(|s| fits(s)).collect()
    }

    pub fn everyone(&self) -> bool {
        self.filters.is_empty() && self.text.trim().is_empty()
    }

    pub fn on(&self, field: &str) -> Option<&Filter> {
        self.filters.iter().find(|f| f.field == field)
    }

    /// Show everyone again as far as this field is concerned.
    pub fn drop_filter(&mut self, field: &str) {
        self.filters.retain(|f| f.field != field);
    }

    fn change(&mut self, field: &str, change: impl FnOnce(&mut Filter)) {
        let at = self.filters.iter().position(|f| f.field == field);
        let mut f = at.map_or_else(
            || Filter {
                field: field.to_owned(),
                ..Filter::default()
            },
            |i| self.filters.remove(i),
        );
        change(&mut f);
        if !(f.any.is_empty() && f.from.is_none() && f.to.is_none() && !f.missing) {
            self.filters.insert(at.unwrap_or(self.filters.len()), f);
        }
    }

    /// Show patients with this value too, or no longer.
    pub fn toggle(&mut self, field: &str, value: &str) {
        self.change(field, |f| {
            let n = f.any.len();
            f.any.retain(|v| v != value);
            if f.any.len() == n {
                f.any.push(value.to_owned());
            }
        });
    }

    pub fn toggle_missing(&mut self, field: &str) {
        self.change(field, |f| f.missing = !f.missing);
    }

    /// A bar of a histogram: choose it, stretch the range to it or, inside
    /// the range, choose it alone. Chosen alone, it is let go.
    pub fn toggle_bin(&mut self, field: &str, from: f64, to: f64) {
        self.change(field, |f| {
            (f.from, f.to) = match (f.from, f.to) {
                (Some(a), Some(b)) if a == from && b == to => (None, None),
                (Some(a), Some(b)) if from < a || to > b => (Some(a.min(from)), Some(b.max(to))),
                _ => (Some(from), Some(to)),
            };
        });
    }
}

/// How many patients: all of the project's, and those who fit.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "openapi", schema(as = PatientCount))]
pub struct Count {
    pub all: usize,
    pub fit: usize,
}

impl Count {
    fn of<'a>(people: impl Iterator<Item = (&'a Patient, bool)>) -> Count {
        people.fold(Count::default(), |c, (_, fit)| Count {
            all: c.all + 1,
            fit: c.fit + usize::from(fit),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Bar {
    /// What a filter's `any` takes.
    pub value: String,
    pub label: String,
    #[serde(flatten)]
    pub count: Count,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Bin {
    pub from: f64,
    /// Up to here, not included.
    pub to: f64,
    #[serde(flatten)]
    pub count: Count,
}

/// One shared field's chart: `bars` of a choice or text, or `bins` of a
/// number.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Chart {
    pub field: String,
    pub label: String,
    pub about: String,
    pub unit: String,
    pub bars: Vec<Bar>,
    pub bins: Vec<Bin>,
    /// Text values too rare for a bar of their own.
    pub more: usize,
    pub missing: Count,
    /// What has to be known to compare the values, when it is not the same
    /// for all: pathologic or clinical, the grading system.
    pub details: Vec<String>,
    /// For a measured number: what measured it, on how much, and how many
    /// outlines a person checked.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub note: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Curve {
    pub label: String,
    /// The value of the field it is split by, where that is one.
    pub value: String,
    pub patients: usize,
    pub deaths: usize,
    /// Days, and the share alive from then on. Starts at 0 and ends at the
    /// longest follow-up.
    pub steps: Vec<(f64, f64)>,
    /// The day each patient died, and how long each of the others was
    /// followed.
    pub died: Vec<f64>,
    pub censored: Vec<f64>,
}

/// Kaplan-Meier curves of the patients who fit.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Survival {
    pub by: String,
    pub curves: Vec<Curve>,
    /// The log-rank test, over every group with a curve.
    pub p: Option<f64>,
    /// Patients without a follow-up time or a vital status, and those
    /// without a value to be compared by (or in one of too many groups).
    pub unknown: usize,
    pub no_group: usize,
    /// The fields it can be split by.
    pub choices: Vec<(String, String)>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Summary {
    pub patients: Count,
    pub slides: Count,
    pub scans: Count,
    /// The names that several patients of a project have. Each of them
    /// counts, though they may be one person.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub namesakes: Vec<Namesakes>,
    /// The patients of the tables that have no image, and so are in none of
    /// these numbers.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub imageless: Option<Imageless>,
    /// The fields anyone has a value for.
    pub charts: Vec<Chart>,
    /// `None` where nobody has a follow-up time.
    pub survival: Option<Survival>,
    /// The patients with a number in both of the fields asked for.
    pub points: Vec<Point>,
}

/// Patients of a project who have the same name, each from another study.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Namesakes {
    pub id: String,
    /// Their studies, one for each patient; empty for no study.
    pub studies: Vec<String>,
}

/// The names that several of these patients have, each from another study.
pub fn namesakes<'a>(people: impl IntoIterator<Item = &'a Patient>) -> Vec<Namesakes> {
    let mut out: BTreeMap<String, Namesakes> = BTreeMap::new();
    for p in people.into_iter().filter(|p| !p.namesakes.is_empty()) {
        let all = out.entry(same(&p.id)).or_insert_with(|| Namesakes {
            id: p.id.clone(),
            studies: Vec::new(),
        });
        if !all.studies.contains(&p.study) {
            all.studies.push(p.study.clone());
        }
    }
    let mut out: Vec<Namesakes> = out.into_values().filter(|n| n.studies.len() > 1).collect();
    for n in &mut out {
        // Images of no study last, as people say it.
        n.studies
            .sort_by(|a, b| (a.is_empty(), a).cmp(&(b.is_empty(), b)));
    }
    out.sort_by(|a, b| natural(&a.id, &b.id));
    out
}

/// What a study is called in a sentence about where a patient comes from.
pub fn study_said(study: &str) -> &str {
    if study.is_empty() {
        "no public study"
    } else {
        study
    }
}

/// The patients that tables name and no image is of.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Imageless {
    /// How many there are. With a name searched for, how many of them have it.
    pub count: usize,
    /// The first of them, by name.
    pub patients: Vec<String>,
    /// The tables they are in.
    pub tables: Vec<String>,
}

/// Patients named of those without an image.
const IMAGELESS: usize = 50;

/// The patients of one project's tables that none of its images is of, where
/// `text` is part of their name (empty for all of them). A name that an
/// image of another study has counts as having one: it may be that patient.
pub fn imageless(tables: &[Table], images: &[Slide], text: &str) -> Option<Imageless> {
    let cases: BTreeSet<String> = images.iter().filter_map(case_of).map(same).collect();
    let text = same(text);
    let mut all: BTreeMap<String, &str> = BTreeMap::new();
    let mut named: Vec<String> = Vec::new();
    // What was measured is of an image by itself.
    for t in tables.iter().filter(|t| t.measured.is_none()) {
        let before = named.len();
        for r in &t.rows {
            let id = same(&r.patient);
            if id.is_empty() || !id.contains(&text) || cases.contains(&id) {
                continue;
            }
            if named.len() == before {
                named.push(t.name.clone());
            }
            all.entry(id).or_insert(r.patient.trim());
        }
    }
    let mut patients: Vec<String> = all.into_values().map(str::to_owned).collect();
    patients.sort_by(|a, b| natural(a, b));
    let count = patients.len();
    patients.truncate(IMAGELESS);
    (count > 0).then_some(Imageless {
        count,
        patients,
        tables: named,
    })
}

impl Imageless {
    /// With those of another project.
    pub fn and(mut self, other: Self) -> Self {
        self.count += other.count;
        self.patients.extend(other.patients);
        self.patients.sort_by(|a, b| natural(a, b));
        self.patients.truncate(IMAGELESS);
        for t in other.tables {
            if !self.tables.contains(&t) {
                self.tables.push(t);
            }
        }
        self
    }

    /// What to say of them. `searched`: a part of a name was asked for.
    pub fn said(&self, searched: bool) -> String {
        let list = |all: &[String], n: usize| {
            let first: Vec<&str> = all.iter().take(5).map(String::as_str).collect();
            match n - first.len() {
                0 => first.join(", "),
                more => format!("{} and {more} more", first.join(", ")),
            }
        };
        let (who, have, are) = match self.count {
            1 => ("1 patient".to_owned(), "has", "is"),
            n => (format!("{n} patients"), "have", "are"),
        };
        format!(
            "{who}{} in {} {have} no slide or scan here and {are} not counted: {}.",
            if searched { " with such a name" } else { "" },
            list(&self.tables, self.tables.len()),
            list(&self.patients, self.count),
        )
    }
}

/// What to say of the patients who share a name, or nothing.
pub fn namesakes_said(all: &[Namesakes]) -> Option<String> {
    let one = |s: &String| format!("one from {}", study_said(s));
    let who = match all {
        [] => return None,
        [n] => format!(
            "{} patients here are named {}: {}. They may be the same person.",
            n.studies.len(),
            n.id,
            n.studies.iter().map(one).collect::<Vec<_>>().join(", ")
        ),
        _ => {
            let names: Vec<&str> = all.iter().take(3).map(|n| n.id.as_str()).collect();
            let more = match all.len() - names.len() {
                0 => String::new(),
                n => format!(" and {n} more"),
            };
            format!(
                "{} names here are each used by more than one patient, from different studies: {}{more}. They may be the same people.",
                all.len(),
                names.join(", ")
            )
        }
    };
    Some(format!(
        "{who} Patina can't tell, so it counts each as a patient. The images of one name are together where images are listed by patient."
    ))
}

/// A patient by two numbers.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Point {
    pub id: String,
    pub study: String,
    /// In a search across projects, the first the patient is in.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub project: String,
    /// The scan or slide a measured number is of. A patient with several has
    /// a point for each.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub image: String,
    pub x: f64,
    pub y: f64,
    pub fit: bool,
}

/// What to work out besides the charts.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct Ask {
    /// Split survival by this shared field, or `group`: the patients who fit
    /// against all others. One curve when left out.
    pub by: String,
    /// Two number fields: also list each patient's values of both.
    pub x: String,
    pub y: String,
    /// Measured numbers to chart as well.
    #[serde(flatten)]
    pub measures: Measures,
}

impl Ask {
    pub fn check(&self) -> Result<(), String> {
        for id in [&self.by, &self.x, &self.y] {
            if !id.is_empty() && id != GROUP && field(id).is_none() {
                return Err(format!("there is no shared field {id}"));
            }
        }
        Ok(())
    }
}

/// Whether the values are worth a chart, with their numbers.
fn chart(f: &Field, people: &[&Patient], who: &Who) -> Option<Chart> {
    let fit: Vec<bool> = people.iter().map(|p| who.fits(p, &f.id)).collect();
    let with = || people.iter().copied().zip(fit.iter().copied());
    let missing = Count::of(with().filter(|(p, _)| values(p, &f.id).is_empty()));
    if missing.all == people.len() {
        return None;
    }
    let mut out = Chart {
        field: f.id.clone(),
        label: f.label.clone(),
        about: f.about.clone(),
        unit: f.unit.clone(),
        bars: Vec::new(),
        bins: Vec::new(),
        more: 0,
        missing,
        details: Vec::new(),
        note: String::new(),
    };
    if f.kind == Kind::Number {
        let numbers: Vec<(Vec<f64>, bool)> =
            with().map(|(p, fit)| (numbers(p, &f.id), fit)).collect();
        out.bins = bins(&numbers);
        if measured::is_measured(&f.id) {
            out.note = measured::note(people, &f.id);
        }
    } else {
        let mut by: BTreeMap<String, Count> = BTreeMap::new();
        for (p, fit) in with() {
            let all = values(p, &f.id).into_iter();
            let mut tops: Vec<String> = all.flat_map(|v| tops(f, v)).collect();
            tops.sort_unstable();
            tops.dedup();
            for v in tops {
                let c = by.entry(v).or_default();
                c.all += 1;
                c.fit += usize::from(fit);
            }
        }
        out.bars = by
            .into_iter()
            .map(|(value, count)| Bar {
                label: f.shown(&value),
                value,
                count,
            })
            .collect();
        // Choices keep the order of the field list, text the most frequent
        // first.
        match f.kind {
            Kind::Choice => out.bars.sort_by_key(|b| rank(f, &b.value)),
            _ => out.bars.sort_by_key(|b| std::cmp::Reverse(b.count.all)),
        }
        out.more = out.bars.len().saturating_sub(BARS);
        out.bars.truncate(BARS);
    }
    let mut details: BTreeMap<&str, usize> = BTreeMap::new();
    for p in people {
        let all = p
            .values
            .iter()
            .chain(p.samples.iter().flat_map(|s| &s.values));
        for v in all.filter(|v| v.field == f.id && v.value.is_some()) {
            *details.entry(v.detail.as_str()).or_default() += 1;
        }
    }
    if details.len() > 1 {
        out.details = details
            .into_iter()
            .map(|(d, n)| format!("{}: {n}", if d.is_empty() { "not stated" } else { d }))
            .collect();
    }
    Some(out)
}

fn rank(f: &Field, value: &str) -> usize {
    f.choices
        .iter()
        .position(|c| c.id == value)
        .unwrap_or(usize::MAX)
}

/// At most a dozen bins with round edges, of each patient's numbers. Someone
/// with several counts once in each bin they are in.
fn bins(numbers: &[(Vec<f64>, bool)]) -> Vec<Bin> {
    let all = || numbers.iter().flat_map(|n| &n.0).copied();
    let low = all().fold(f64::INFINITY, f64::min);
    let high = all().fold(f64::NEG_INFINITY, f64::max);
    if !(low.is_finite() && high.is_finite()) {
        return Vec::new();
    }
    let rough = ((high - low) / 10.0).max(1e-9);
    let ten = 10f64.powf(rough.log10().floor());
    let mut step = [1.0, 2.0, 5.0, 10.0]
        .into_iter()
        .map(|k| k * ten)
        .find(|s| *s >= rough)
        .unwrap_or(ten * 10.0);
    if high == low {
        step = 1.0;
    }
    let first = (low / step).floor();
    let n = ((high / step).floor() - first) as usize + 1;
    let mut out: Vec<Bin> = (0..n)
        .map(|i| Bin {
            from: (first + i as f64) * step,
            to: (first + i as f64 + 1.0) * step,
            count: Count::default(),
        })
        .collect();
    for (values, fit) in numbers {
        let at = |v: &f64| (((v / step).floor() - first).max(0.0) as usize).min(n - 1);
        let mut in_bins: Vec<usize> = values.iter().map(at).collect();
        in_bins.sort_unstable();
        in_bins.dedup();
        for i in in_bins {
            let c = &mut out[i].count;
            c.all += 1;
            c.fit += usize::from(*fit);
        }
    }
    out
}

fn followed(p: &Patient) -> Option<Followed> {
    let time = number(p, TIME).filter(|t| *t >= 0.0)?;
    let status = values(p, STATUS);
    Some((time, *status.first()? == DEAD))
}

fn curve((label, value): (String, String), people: &[Followed]) -> Curve {
    let mut steps = vec![(0.0, 1.0)];
    steps.extend(kaplan_meier(people).iter().map(|s| (s.time, s.alive)));
    let last = people.iter().map(|p| p.0).fold(0.0, f64::max);
    if let Some(&(t, alive)) = steps.last()
        && last > t
    {
        steps.push((last, alive));
    }
    let days = |dead: bool| {
        let mut all: Vec<f64> = people.iter().filter(|p| p.1 == dead).map(|p| p.0).collect();
        all.sort_by(f64::total_cmp);
        all
    };
    let (died, censored) = (days(true), days(false));
    Curve {
        label,
        value,
        patients: people.len(),
        deaths: died.len(),
        steps,
        died,
        censored,
    }
}

fn survival(people: &[&Patient], who: &Who, by: &str, charts: &[Chart]) -> Option<Survival> {
    if !people.iter().any(|p| followed(p).is_some()) {
        return None;
    }
    let mut out = Survival {
        by: by.to_owned(),
        choices: charts
            .iter()
            .filter(|c| ![TIME, STATUS].contains(&c.field.as_str()))
            .filter(|c| c.bars.len() > 1 || c.bins.len() > 1)
            .map(|c| (c.field.clone(), c.label.clone()))
            .collect(),
        ..Survival::default()
    };
    let fits: Vec<&Patient> = people.iter().copied().filter(|p| who.fits(p, "")).collect();
    // Label and value of each, and who is in it.
    let mut groups: Vec<((String, String), Vec<&Patient>)> = Vec::new();
    let plain = |label: &str| (label.to_owned(), String::new());
    match known(by, people) {
        _ if by == GROUP => {
            let rest = people.iter().copied().filter(|p| !who.fits(p, ""));
            groups.push((plain("These patients"), fits.clone()));
            groups.push((plain("Everyone else"), rest.collect()));
        }
        Some(f) if f.kind == Kind::Number => {
            let mut all: Vec<f64> = fits.iter().filter_map(|p| one_number(p, by)).collect();
            all.sort_by(f64::total_cmp);
            if !all.is_empty() {
                let middle = (all[(all.len() - 1) / 2] + all[all.len() / 2]) / 2.0;
                let shown = f.shown(&if measured::is_measured(by) {
                    measured::short(middle)
                } else {
                    ((middle * 10.0).round() / 10.0).to_string()
                });
                let half = |over: bool| {
                    let of =
                        |p: &&&Patient| one_number(p, by).is_some_and(|n| (n > middle) == over);
                    fits.iter().filter(of).copied().collect()
                };
                groups.push((plain(&format!("{shown} or less")), half(false)));
                groups.push((plain(&format!("Over {shown}")), half(true)));
            }
        }
        Some(f) => {
            let bars = charts.iter().find(|c| c.field == by);
            for b in bars.map_or(&[][..], |c| &c.bars) {
                // Someone with several values is in no one group.
                let only = |p: &&&Patient| {
                    let v = values(p, by);
                    v.len() == 1 && tops(&f, v[0]) == [b.value.as_str()]
                };
                groups.push((
                    (b.label.clone(), b.value.clone()),
                    fits.iter().filter(only).copied().collect(),
                ));
            }
            groups.retain(|g| g.1.iter().any(|p| followed(p).is_some()));
            if groups.len() > CURVES {
                groups.sort_by_key(|g| std::cmp::Reverse(g.1.len()));
                groups.truncate(CURVES);
            }
        }
        None => groups.push((
            plain(if who.everyone() {
                "All patients"
            } else {
                "These patients"
            }),
            fits.clone(),
        )),
    }
    let asked = if by == GROUP {
        people.len()
    } else {
        fits.len()
    };
    let grouped: usize = groups.iter().map(|g| g.1.len()).sum();
    out.no_group = asked - grouped;
    let known: Vec<((String, String), Vec<Followed>)> = groups
        .into_iter()
        .map(|(l, g)| (l, g.iter().filter_map(|p| followed(p)).collect()))
        .collect();
    out.unknown = grouped - known.iter().map(|g| g.1.len()).sum::<usize>();
    let known: Vec<((String, String), Vec<Followed>)> =
        known.into_iter().filter(|g| !g.1.is_empty()).collect();
    out.p = log_rank(&known.iter().map(|g| g.1.clone()).collect::<Vec<_>>());
    out.curves = known.into_iter().map(|(l, g)| curve(l, &g)).collect();
    Some(out)
}

/// Charts of the study, when there are several, and of every shared field
/// that anyone has a value for, survival, and what else was asked.
pub fn summary(people: &[Patient], who: &Who, ask: &Ask) -> Summary {
    let people: Vec<&Patient> = people.iter().collect();
    let study = field(STUDY).filter(|_| people.windows(2).any(|p| p[0].study != p[1].study));
    let asked = ask.measures.measured.iter();
    let asked = asked.filter(|id| measured::is_measured(id));
    let mut out = Summary {
        patients: Count::of(people.iter().map(|p| (*p, who.fits(p, "")))),
        slides: Count::default(),
        scans: Count::default(),
        namesakes: namesakes(people.iter().copied().filter(|p| who.fits(p, ""))),
        imageless: None,
        charts: study
            .into_iter()
            .chain(asked.filter_map(|id| known(id, &people)))
            .chain(fields().iter().map(Cow::Borrowed))
            .filter_map(|f| chart(&f, &people, who))
            .collect(),
        survival: None,
        points: Vec::new(),
    };
    for p in &people {
        let fit = who.fits(p, "");
        out.slides.all += p.slides.len();
        out.scans.all += p.scans.len();
        if fit {
            out.slides.fit += who.slides(p).len();
            out.scans.fit += p.scans.len();
        }
    }
    out.survival = survival(&people, who, &ask.by, &out.charts);
    if !ask.x.is_empty() && !ask.y.is_empty() {
        for p in &people {
            for (image, x, y) in measured::pairs(p, &ask.x, &ask.y) {
                out.points.push(Point {
                    x,
                    y,
                    id: p.id.clone(),
                    study: p.study.clone(),
                    project: p.projects.first().map(|x| x.id.clone()).unwrap_or_default(),
                    image,
                    fit: who.fits(p, ""),
                });
            }
        }
    }
    out
}

/// The patients who fit, sorted by a field or, without one, by name. Those
/// without a value come last either way.
pub fn find(people: Vec<Patient>, who: &Who, sort: &str, down: bool) -> Vec<Patient> {
    let mut out: Vec<Patient> = people.into_iter().filter(|p| who.fits(p, "")).collect();
    let turn = |o: Ordering| if down { o.reverse() } else { o };
    let Some(f) = field(sort) else {
        out.sort_by(|a, b| turn(natural(&a.id, &b.id)));
        return out;
    };
    out.sort_by(|a, b| {
        // Of several numbers, the one that puts the patient first.
        let first = |p: &Patient| {
            let mut all = values(p, sort);
            if f.kind == Kind::Number {
                let n = |v: &str| v.parse::<f64>().unwrap_or(f64::INFINITY);
                all.sort_by(|a, b| turn(n(a).total_cmp(&n(b))));
            }
            all.first().map(|v| (*v).to_owned())
        };
        let o = match (first(a), first(b)) {
            (None, None) => Ordering::Equal,
            (None, _) => Ordering::Greater,
            (_, None) => Ordering::Less,
            (Some(x), Some(y)) => turn(match f.kind {
                Kind::Number => {
                    let n = |s: &str| s.parse().unwrap_or(f64::INFINITY);
                    n(&x).total_cmp(&n(&y))
                }
                Kind::Choice => rank(&f, &x).cmp(&rank(&f, &y)),
                Kind::Text => x.to_lowercase().cmp(&y.to_lowercase()),
            }),
        };
        o.then_with(|| natural(&a.id, &b.id))
    });
    out
}

/// For each of these patients, the ids of the slides that fit ([`Who::slides`]).
pub fn fitting(shown: &[&Patient], who: &Who) -> serde_json::Value {
    shown
        .iter()
        .map(|p| serde_json::json!(who.slides(p)))
        .collect()
}

/// Names in the order people expect: P2 before P10.
fn natural(a: &str, b: &str) -> Ordering {
    let parts = |s: &str| {
        let mut out: Vec<(String, u128)> = vec![(String::new(), 0)];
        let mut digits = false;
        for c in s.to_lowercase().chars() {
            match c.to_digit(10) {
                Some(d) => {
                    let n = &mut out.last_mut().expect("never empty").1;
                    *n = n.saturating_mul(10).saturating_add(d.into());
                    digits = true;
                }
                None => {
                    if digits {
                        out.push((String::new(), 0));
                        digits = false;
                    }
                    out.last_mut().expect("never empty").0.push(c);
                }
            }
        }
        out
    };
    parts(a).cmp(&parts(b)).then_with(|| a.cmp(b))
}

/// The shared field for treatment before surgery or sampling.
pub const PRIOR_TREATMENT: &str = "prior-treatment";
/// What a "no" there leaves open, to say beside it.
pub const PRIOR_TREATMENT_NO: &str = "Says nothing about later treatment";

/// Whether these rows say that the patient was treated: a column about
/// treatment, by its name or its table's, has a value that isn't a kind of
/// "no" or "not known".
fn treated(t: &Table, rows: &[&Row]) -> bool {
    const ABOUT: [&str; 7] = [
        "treatment",
        "therap",
        "chemo",
        "radiation",
        "drug",
        "regimen",
        "agents",
    ];
    const NOTHING: [&str; 17] = [
        "",
        "no",
        "n",
        "none",
        "never",
        "false",
        "0",
        "-",
        "na",
        "nan",
        "null",
        "unknown",
        "not reported",
        "not applicable",
        "not available",
        "not evaluated",
        "untreated",
    ];
    let about = |s: &str| {
        let s = s.to_lowercase();
        ABOUT.iter().any(|w| s.contains(w))
    };
    let says = |i: usize| {
        rows.iter().any(|r| {
            let v = r.values[i].to_lowercase();
            let v = v.trim_matches(|c: char| !c.is_alphanumeric());
            !NOTHING.contains(&v) && !v.starts_with("not ") && v != "n/a"
        })
    };
    let prior = |h: &str| {
        let mapped = t
            .columns
            .iter()
            .any(|c| c.source == h && c.field == PRIOR_TREATMENT);
        let h = h.to_lowercase();
        // Nor what is given for another disease.
        const OTHER: [&str; 6] = [
            "prior",
            "neoadjuvant",
            "reflux",
            "diabetes",
            "risk",
            "haart",
        ];
        mapped || OTHER.iter().any(|w| h.contains(w))
    };
    t.headers
        .iter()
        .enumerate()
        .any(|(i, h)| about(h) && !prior(h) && says(i))
}

/// What a table says about a patient or a sample, as it was published.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Published {
    pub table: String,
    pub origin: Origin,
    /// What to know before trusting the table, where Patina knows it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
    /// Empty in a table of patients.
    pub sample: String,
    /// Measured by Patina on the scan or slide that `values` names, not
    /// published by anyone.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub measured: bool,
    /// Counted from cells that have been saved again since.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub changed: bool,
    /// Names a treatment the patient had, or says that they had one, apart
    /// from what the shared field for treatment before surgery or sampling
    /// already says.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub treatments: bool,
    /// The scan or slide it was measured on, by its key or id, and the
    /// column of `values` that gives its name.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub image: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub image_column: String,
    /// Column and value, without the empty ones. Of several rows, those that
    /// are the same in all.
    pub values: Vec<(String, String)>,
    /// Where the table has several rows, such as one for each test: the
    /// columns in which they differ, and each row's values for those.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub columns: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rows: Vec<Vec<String>>,
}

impl Published {
    fn of(t: &Table, sample: &str, rows: &[&Row], patient: &Patient) -> Published {
        let mut out = Published {
            table: t.name.clone(),
            origin: t.origin.clone(),
            notes: clinical_import::published()
                .iter()
                .find(|p| p.id == t.id && p.name == t.name)
                .map(|p| p.notes.clone())
                .unwrap_or_default(),
            sample: sample.to_owned(),
            measured: t.measured.is_some(),
            changed: false,
            treatments: t.measured.is_none() && treated(t, rows),
            image: String::new(),
            image_column: String::new(),
            values: Vec::new(),
            columns: Vec::new(),
            rows: Vec::new(),
        };
        let mut differ = Vec::new();
        let units = t.measured.as_ref().map(|m| &m.units);
        for (i, h) in t.headers.iter().enumerate() {
            let unit = units.and_then(|u| u.get(h)).filter(|u| !u.is_empty());
            let h = unit.map_or_else(|| h.clone(), |u| format!("{h} ({u})"));
            let first = &rows[0].values[i];
            if rows.iter().any(|r| r.values[i] != *first) {
                differ.push(i);
                out.columns.push(h);
            } else if t.measured.as_ref().is_some_and(|m| m.scan_column == h) {
                // The table keeps the id, because a name can change.
                let name = patient.name_of(first.trim()).to_owned();
                out.image = first.trim().to_owned();
                out.image_column.clone_from(&h);
                out.values.push((h, name));
            } else if !first.trim().is_empty() {
                out.values.push((h, first.clone()));
            }
        }
        let m = t.measured.as_ref();
        out.changed = m.is_some_and(|m| m.is_old(&out.image));
        // Rows without any difference are still that many rows.
        if rows.len() > 1 {
            let of = |r: &&Row| differ.iter().map(|&i| r.values[i].clone()).collect();
            out.rows = rows.iter().map(of).collect();
        }
        out
    }
}

/// Everything the tables say about a patient, in their own words. The rows a
/// table has for the same patient or sample are together, but each scan or
/// slide that was measured stands by itself.
pub fn published(tables: &[Table], patient: &Patient) -> Vec<Published> {
    let study = patient.study.as_str();
    let reaches = |t: &Table| {
        t.reach.catalog.is_empty()
            || t.reach
                .catalog
                .iter()
                .any(|c| c == study || (study == "tcga" && c.starts_with("tcga-")))
    };
    let mut out = Vec::new();
    for t in tables.iter().filter(|t| reaches(t)) {
        let mut groups: Vec<(&str, Vec<&Row>)> = Vec::new();
        for r in t
            .rows
            .iter()
            .filter(|r| same(&r.patient) == same(&patient.id))
            .filter(|r| measured::is_of(t, r, patient))
        {
            let sample = if t.level == Level::Sample {
                r.sample.as_str()
            } else {
                ""
            };
            let with = groups
                .iter_mut()
                .find(|(s, _)| t.measured.is_none() && same(s) == same(sample));
            match with {
                Some((_, rows)) => rows.push(r),
                None => groups.push((sample, vec![r])),
            }
        }
        out.extend(
            groups
                .iter()
                .map(|(s, rows)| Published::of(t, s, rows, patient)),
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clinical::{Column, Place, Sample};

    fn person(id: &str, values: &[(&str, &str)]) -> Patient {
        Patient {
            id: id.into(),
            study: String::new(),
            namesakes: Vec::new(),
            slides: vec![id.into()],
            scans: Vec::new(),
            names: Default::default(),
            values: values
                .iter()
                .map(|(f, v)| Value {
                    field: (*f).into(),
                    label: String::new(),
                    value: Some((*v).into()),
                    shown: None,
                    detail: String::new(),
                    published: (*v).into(),
                    column: String::new(),
                    table: String::new(),
                    differs: Vec::new(),
                })
                .collect(),
            samples: Vec::new(),
            measured: Vec::new(),
            unchecked: Default::default(),
            projects: Vec::new(),
        }
    }

    #[test]
    fn patients_without_an_image_are_named() {
        let table = |name: &str, ids: &[&str]| {
            let row = |id: &&str| Row {
                patient: (*id).into(),
                sample: String::new(),
                values: Vec::new(),
            };
            Table {
                name: name.into(),
                rows: ids.iter().map(row).collect(),
                ..Table::default()
            }
        };
        let mut image = Slide::default();
        image.metadata.push(crate::project::KeyValue {
            source: "user".into(),
            key: "Case".into(),
            value: "p1".into(),
        });
        let images = [image];
        let tables = [
            table("outcomes", &["P1", "P10", "P2"]),
            table("more", &["P2"]),
        ];
        let all = imageless(&tables, &images, "").unwrap();
        assert_eq!(
            (all.count, &*all.patients),
            (2, &["P2".into(), "P10".into()][..])
        );
        assert_eq!(
            all.said(false),
            "2 patients in outcomes, more have no slide or scan here and are not counted: P2, P10."
        );
        // #1153: a search says so of the one that it is for.
        let one = imageless(&tables, &images, " p10").unwrap();
        assert_eq!((one.count, &*one.tables), (1, &["outcomes".into()][..]));
        assert!(one.said(true).contains("with such a name"));
        assert_eq!(imageless(&tables, &images, "P1").unwrap().count, 1);
        assert_eq!(imageless(&tables[..1], &images, "x"), None);
        let many = table("many", &["a", "b", "c", "d", "e", "f", "g"]);
        let said = imageless(&[many], &images, "").unwrap().said(false);
        assert!(said.ends_with(": a, b, c, d, e and 2 more."), "{said}");
    }

    #[test]
    fn patients_who_share_a_name_are_said() {
        let of = |id: &str, study: &str, other: &[&str]| Patient {
            study: study.into(),
            namesakes: other.iter().map(|s| (*s).into()).collect(),
            ..person(id, &[])
        };
        let mut all = vec![
            of("P2", "", &["one"]),
            of("P1", "", &[]),
            of("p2", "one", &[""]),
        ];
        let count = |all: &[Patient]| summary(all, &Who::default(), &Ask::default()).namesakes;
        let n = count(&all);
        assert_eq!(n.len(), 1, "{n:?}");
        assert_eq!(n[0].studies, ["one", ""]);
        let said = namesakes_said(&n).unwrap();
        assert!(
            said.starts_with(
                "2 patients here are named P2: one from one, one from no public study. They may be"
            ),
            "{said}"
        );
        // With one of the studies chosen, nobody is counted twice.
        let mut who = Who::default();
        who.toggle(STUDY, "one");
        assert_eq!(summary(&all, &who, &Ask::default()).namesakes, []);
        all.extend([of("P10", "", &["one"]), of("P10", "one", &[""])]);
        let said = namesakes_said(&count(&all)).unwrap();
        assert!(said.starts_with("2 names here"), "{said}");
        assert!(said.contains("studies: P2, P10. They"), "{said}");
        assert_eq!(namesakes_said(&count(&all[1..2])), None);
    }

    fn people() -> Vec<Patient> {
        let p = |id, age, stage, days, status| {
            person(
                id,
                &[
                    ("age", age),
                    ("stage", stage),
                    (TIME, days),
                    (STATUS, status),
                ],
            )
        };
        vec![
            p("P10", "61", "IIIA", "100", "dead"),
            p("P2", "48", "I", "900", "alive"),
            p("P1", "70", "III", "200", "dead"),
            p("P3", "55", "I", "800", "dead"),
            person("P4", &[("age", "39")]),
        ]
    }

    fn stage(any: &[&str], missing: bool) -> Who {
        Who {
            filters: vec![Filter {
                field: "stage".into(),
                any: any.iter().map(|s| (*s).into()).collect(),
                missing,
                ..Filter::default()
            }],
            ..Who::default()
        }
    }

    #[test]
    fn a_public_studys_patient_is_counted_once_across_projects() {
        let from = |study: &str, mut p: Patient, slides: &[&str]| {
            p.study = study.into();
            p.slides = slides.iter().map(|s| (*s).into()).collect();
            p
        };
        let place = |id: &str| Place {
            id: id.into(),
            name: id.to_uppercase(),
        };
        let two = vec![
            (
                place("a"),
                vec![
                    from("orion-crc", person("P1", &[("stage", "I")]), &["1"]),
                    from("", person("P1", &[("stage", "II")]), &["2"]),
                ],
            ),
            (
                place("b"),
                vec![
                    from(
                        "orion-crc",
                        person("p1", &[("stage", "III"), ("age", "61")]),
                        &["3", "4"],
                    ),
                    from("", person("P1", &[]), &["5"]),
                    from("", person("P1", &[("age", "40")]), &["2", "6"]),
                ],
            ),
        ];
        // In one library, one slide in both makes them one person.
        let same = clinical::across(two.clone(), true);
        let slides: Vec<usize> = same.iter().map(|p| p.slides.len()).collect();
        assert_eq!(slides, [3, 2, 1]);
        assert_eq!(values(&same[1], "stage"), ["II"]);
        assert_eq!(values(&same[1], "age"), ["40"]);
        let all = clinical::across(two, false);
        // The public P1 once, and those that may be different people.
        assert_eq!(all.len(), 4);
        let one = all.iter().find(|p| !p.study.is_empty()).unwrap();
        let at: Vec<&str> = one.projects.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(at, ["b", "a"]);
        assert_eq!(one.slides.len(), 2);
        assert_eq!(values(one, "age"), ["61"]);
        assert_eq!(values(one, "stage"), ["III"]);

        let s = summary(&all, &Who::default(), &Ask::default());
        assert_eq!((s.patients.all, s.slides.all), (4, 6));
        let study = &s.charts[0];
        assert_eq!(study.field, STUDY);
        let bars: Vec<_> = study
            .bars
            .iter()
            .map(|b| (b.label.as_str(), b.count.all))
            .collect();
        assert_eq!(bars, [("Not from a public study", 3), ("orion-crc", 1)]);
        let mut who = Who::default();
        who.toggle(STUDY, "orion-crc");
        who.check().unwrap();
        assert_eq!(find(all, &who, STUDY, false).len(), 1);
        // One study needs no chart of studies.
        let s = summary(&people(), &Who::default(), &Ask::default());
        assert!(s.charts.iter().all(|c| c.field != STUDY));
    }

    #[test]
    fn bars_roll_up_and_keep_what_else_could_be_chosen() {
        let ask = Ask {
            x: "age".into(),
            y: TIME.into(),
            ..Ask::default()
        };
        let s = summary(&people(), &stage(&["III"], false), &ask);
        assert_eq!(s.points.len(), 4);
        assert_eq!((s.points[0].x, s.points[0].fit), (61.0, true));
        assert_eq!(s.patients, Count { all: 5, fit: 2 });
        let of = |f: &str| s.charts.iter().find(|c| c.field == f).unwrap();
        let bars: Vec<_> = of("stage")
            .bars
            .iter()
            .map(|b| (b.value.as_str(), b.count.all, b.count.fit))
            .collect();
        assert_eq!(bars, [("I", 2, 2), ("III", 2, 2)]);
        assert_eq!(of("stage").missing, Count { all: 1, fit: 1 });
        let ages = &of("age").bins;
        assert_eq!(ages.iter().map(|b| b.count.all).sum::<usize>(), 5);
        assert_eq!(ages.iter().map(|b| b.count.fit).sum::<usize>(), 2);
        assert!(s.charts.iter().all(|c| c.field != "sex"));
    }

    #[test]
    fn a_samples_value_chooses_only_its_own_slides() {
        let mut p = person("P1", &[("sex", "female")]);
        p.slides = ["a", "a2", "b", "c", "d"].map(SlideId::from).to_vec();
        let sample = |id: &str, slides: &[&str], values: &[(&str, &str)]| Sample {
            id: id.into(),
            slides: slides.iter().map(|s| (*s).into()).collect(),
            values: person("", values).values,
        };
        p.samples = vec![
            sample("A", &["a", "a2"], &[("diagnosis", "normal")]),
            sample("B", &["b"], &[("diagnosis", "moderate dysplasia")]),
            sample("C", &["c"], &[]),
        ];
        let mut who = Who::default();
        let shown = |who: &Who, p: &Patient| who.slides(p).into_iter().cloned().collect::<Vec<_>>();
        assert_eq!(shown(&who, &p).len(), 5, "no filter");
        who.toggle("diagnosis", "Moderate dysplasia");
        assert_eq!(shown(&who, &p), ["b"]);
        let sum = summary(std::slice::from_ref(&p), &who, &Ask::default());
        assert_eq!(
            (sum.patients.fit, sum.slides.all, sum.slides.fit),
            (1, 5, 1)
        );
        // What is stated for the patient holds for every slide.
        who.toggle("sex", "female");
        assert_eq!(shown(&who, &p), ["b"]);
        who.toggle("diagnosis", "Moderate dysplasia");
        assert_eq!(shown(&who, &p).len(), 5);
        // Slides whose sample says nothing.
        who.toggle("diagnosis", "Normal");
        who.toggle_missing("diagnosis");
        assert_eq!(shown(&who, &p), ["a", "a2", "c", "d"]);
    }

    #[test]
    fn not_stated_is_chosen_only_when_asked_for() {
        let n = |w: &Who| find(people(), w, "", false).len();
        assert_eq!(n(&stage(&["I"], false)), 2);
        assert_eq!(n(&stage(&["I"], true)), 3);
        let mut w = Who::default();
        w.filters.push(Filter {
            field: "age".into(),
            from: Some(48.0),
            to: Some(61.0),
            ..Filter::default()
        });
        assert_eq!(n(&w), 2);
        w.filters[0].field = "shoe-size".into();
        assert!(w.check().is_err());
    }

    #[test]
    fn survival_is_split_and_says_who_is_left_out() {
        let of = |who: &Who, by: &str| {
            let ask = Ask {
                by: by.into(),
                ..Ask::default()
            };
            summary(&people(), who, &ask).survival.unwrap()
        };
        let all = of(&Who::default(), "");
        assert_eq!((all.curves.len(), all.unknown, all.p), (1, 1, None));
        // 4 followed: 100, 200 and 800 died, 900 alive.
        let steps = &all.curves[0].steps;
        assert_eq!(steps[1], (100.0, 0.75));
        assert_eq!(*steps.last().unwrap(), (900.0, 0.25));
        let by = of(&Who::default(), "stage");
        let labels: Vec<_> = by.curves.iter().map(|c| c.patients).collect();
        assert_eq!((labels, by.no_group), (vec![2, 2], 1));
        assert!(by.p.is_some());
        let group = of(&stage(&["III"], false), GROUP);
        assert_eq!(group.curves[0].patients, 2);
        assert_eq!(group.curves[1].patients, 2);
        assert_eq!(group.unknown, 1);
        assert_eq!(of(&Who::default(), "age").curves.len(), 2);
    }

    #[test]
    fn patients_sort_as_people_expect() {
        let ids = |sort: &str, down: bool| -> Vec<String> {
            let all = find(people(), &Who::default(), sort, down);
            all.into_iter().map(|p| p.id).collect()
        };
        assert_eq!(ids("", false), ["P1", "P2", "P3", "P4", "P10"]);
        assert_eq!(ids("age", true)[0], "P1");
        assert_eq!(ids("stage", false).last().unwrap(), "P4");
        assert_eq!(ids("stage", true).last().unwrap(), "P4");
    }

    #[test]
    fn a_table_of_treatments_is_known_from_one_that_names_none() {
        let says = |headers: &[&str], rows: &[&[&str]]| {
            let t = Table {
                id: "t".into(),
                name: "HTAN: treatments".into(),
                headers: headers.iter().map(|h| (*h).to_owned()).collect(),
                rows: rows
                    .iter()
                    .map(|r| Row {
                        patient: "P1".into(),
                        sample: String::new(),
                        values: r.iter().map(|v| (*v).to_owned()).collect(),
                    })
                    .collect(),
                columns: vec![Column {
                    source: "Prior_Treatment".into(),
                    field: PRIOR_TREATMENT.into(),
                    ..Column::default()
                }],
                ..Table::default()
            };
            published(&[t], &person("P1", &[]))[0].treatments
        };
        let names = ["Treatment_Type", "Therapeutic_Agents"];
        assert!(says(&names, &[&["Chemotherapy", "Oxaliplatin"]]));
        assert!(says(&names, &[&["", ""], &["", "Bevacizumab"]]));
        // As some studies publish it: a row, and nothing in it.
        assert!(!says(&names, &[&["Not Reported,", ""]]));
        assert!(!says(&["radiation_therapy"], &[&["NO"]]));
        assert!(says(&["radiation_therapy"], &[&["YES"]]));
        // What the shared field says already, and what is no treatment.
        assert!(!says(&["Prior_Treatment"], &[&["yes"]]));
        assert!(!says(&["Diabetes_Treatment_Type"], &[&["Insulin"]]));
        assert!(!says(&["Stage"], &[&["III"]]));
    }

    #[test]
    fn a_filter_is_changed_one_bar_at_a_time() {
        let mut who = Who::default();
        who.toggle("stage", "I");
        who.toggle("sex", "male");
        who.toggle("stage", "III");
        assert_eq!(who.on("stage").unwrap().any, ["I", "III"]);
        assert_eq!(who.filters[0].field, "stage", "it keeps its place");
        who.toggle("stage", "I");
        who.toggle("stage", "III");
        assert!(who.on("stage").is_none());
        who.toggle_missing("sex");
        who.drop_filter("sex");
        assert!(who.everyone());

        let range = |w: &Who| w.on("age").map(|f| (f.from.unwrap(), f.to.unwrap()));
        who.toggle_bin("age", 40.0, 50.0);
        who.toggle_bin("age", 60.0, 70.0);
        assert_eq!(range(&who), Some((40.0, 70.0)));
        who.toggle_bin("age", 50.0, 60.0);
        assert_eq!(range(&who), Some((50.0, 60.0)));
        who.toggle_bin("age", 50.0, 60.0);
        assert_eq!(range(&who), None);
    }

    #[test]
    fn a_tables_rows_for_one_patient_are_together() {
        let row = |sample: &str, values: &[&str]| Row {
            patient: "P1".into(),
            sample: sample.into(),
            values: values.iter().map(|v| (*v).to_owned()).collect(),
        };
        let table = |level, rows| Table {
            name: "Tests".into(),
            level,
            headers: vec!["Method".into(), "Gene".into(), "Result".into()],
            rows,
            ..Table::default()
        };
        let p = Patient {
            study: String::new(),
            ..person("P1", &[])
        };
        let rows = vec![
            row("", &["Sequencing", "KRAS", "positive"]),
            row("", &["Sequencing", "NRAS", ""]),
        ];
        let got = published(&[table(Level::Patient, rows)], &p);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].values, [("Method".into(), "Sequencing".into())]);
        assert_eq!(got[0].columns, ["Gene", "Result"]);
        assert_eq!(got[0].rows, [["KRAS", "positive"], ["NRAS", ""]]);

        // One row is as it was, and rows that say the same are counted.
        let one = published(
            &[table(Level::Patient, vec![row("", &["IHC", "", "3+"])])],
            &p,
        );
        assert_eq!(one[0].values.len(), 2);
        assert!(one[0].columns.is_empty() && one[0].rows.is_empty());
        let twice = vec![row("", &["IHC", "", "3+"]); 2];
        let twice = published(&[table(Level::Patient, twice)], &p);
        assert_eq!((twice.len(), twice[0].rows.len()), (1, 2));

        // A measured number is nothing without its unit.
        let measured = crate::clinical::Measured {
            units: [("Result".to_owned(), "mm²".to_owned())].into(),
            ..Default::default()
        };
        let sized = Table {
            measured: Some(measured),
            ..table(Level::Patient, vec![row("", &["", "", "3"])])
        };
        let sized = Published::of(&sized, "", &[&sized.rows[0]], &p);
        assert_eq!(sized.values, [("Result (mm²)".into(), "3".into())]);

        // Issue 965: a person knows a slide by its name, not by its id.
        let on = Table {
            measured: Some(crate::clinical::Measured {
                scan_column: "Method".into(),
                ..Default::default()
            }),
            ..table(Level::Patient, vec![row("", &["2", "", "3"])])
        };
        let named = Patient {
            slides: vec!["2".into()],
            names: [("2".to_owned(), "CRC-02.svs".to_owned())].into(),
            ..person("P1", &[])
        };
        let shown = published(std::slice::from_ref(&on), &named).remove(0);
        assert_eq!(shown.values[0], ("Method".into(), "CRC-02.svs".into()));
        assert_eq!((&*shown.image, &*shown.image_column), ("2", "Method"));
        assert_eq!(on.rows[0].values[0], "2", "the table keeps the id");

        // Samples stay apart, and so does each measured scan.
        let rows = vec![row("A", &["IHC", "", ""]), row("B", &["IHC", "", ""])];
        let got = published(&[table(Level::Sample, rows)], &p);
        assert_eq!(
            got.iter().map(|t| &*t.sample).collect::<Vec<_>>(),
            ["A", "B"]
        );
    }

    #[test]
    fn studies_words_for_a_site_and_a_diagnosis_are_charted_together() {
        let all = [
            person(
                "a",
                &[
                    ("site", "Upper lobe, lung"),
                    ("diagnosis", "Adenocarcinoma, NOS"),
                ],
            ),
            person(
                "b",
                &[("site", "Lung, NOS"), ("diagnosis", "Adenocarcinoma NOS")],
            ),
            person(
                "c",
                &[
                    ("site", "Rectosigmoid junction"),
                    ("diagnosis", "Leiomyosarcoma NOS"),
                ],
            ),
            person(
                "d",
                &[
                    ("site", "A new place"),
                    ("diagnosis", "Leiomyosarcoma, NOS"),
                ],
            ),
        ];
        let people: Vec<&Patient> = all.iter().collect();
        let bars = |id: &str| -> Vec<(String, usize)> {
            let c = chart(&field(id).unwrap(), &people, &Who::default()).unwrap();
            let mut b: Vec<_> = c.bars.into_iter().map(|b| (b.value, b.count.all)).collect();
            b.sort();
            b
        };
        let want = [("A new place", 1), ("Colon", 1), ("Lung", 2), ("Rectum", 1)];
        assert_eq!(bars("site"), want.map(|(v, n)| (v.to_owned(), n)));
        let want = [("Adenocarcinoma, NOS", 2), ("Leiomyosarcoma, NOS", 2)];
        assert_eq!(bars("diagnosis"), want.map(|(v, n)| (v.to_owned(), n)));
        // By the shared term or by the study's own words.
        let fit = |v: &str| {
            let f = Filter {
                field: "site".into(),
                any: vec![v.into()],
                ..Filter::default()
            };
            people.iter().filter(|p| f.passes(p)).count()
        };
        assert_eq!((fit("lung"), fit("Lung, NOS"), fit("Rectum")), (2, 1, 1));
    }
}
