//! Patient and sample data: the tables studies publish about their
//! patients, kept with a project and joined to its slides and scans.
//!
//! A [`Table`] is stored as it was published, every column and value. What
//! makes studies comparable is a second layer: a [`Column`] says which
//! shared field (`catalog/lists/fields.toml`, [`fields`]) a published column
//! gives and what its values mean. The comparable value is worked out when
//! it is read, so the published one is never lost and a mapping can be put
//! right later. A value that does not fit the field stays visible as
//! published and is left out of searches.
//!
//! [`patients`] joins the tables to the slides by the slide's case
//! ([`crate::setup::CASE_KEY`]). A patient number alone is not enough,
//! because plain numbers repeat between studies: a published table reaches
//! only its own study's slides ([`Reach`]).
//!
//! Reading files and planning an import is in [`crate::clinical_import`].
//! The format is described in `docs/reference/clinical.md`.

use std::collections::{BTreeMap, HashMap};
use std::sync::OnceLock;

use regex_lite::Regex;
use serde::{Deserialize, Serialize};

use crate::measured::Measurement;
use crate::project::{KvCondition, Op, Slide, SlideId};
use crate::scans::is_scan;
use crate::setup::CASE_KEY;

/// The version of the field list and mapping files this crate reads.
pub const SCHEMA: u32 = 1;
/// The key-value key that names the sample a slide was made from, where the
/// slide's name does not begin with it.
pub const SAMPLE_KEY: &str = "Sample";

const FIELDS: &str = include_str!("../../../catalog/lists/fields.toml");

/// Words that say a value is missing, in any table.
const MISSING: &[&str] = &[
    "na",
    "n a",
    "nan",
    "null",
    "none",
    "not available",
    "not applicable",
    "not reported",
    "not stated",
    "not specified",
    "unknown",
    "missing",
];

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Number,
    Choice,
    #[default]
    Text,
}

/// One value a shared field can have.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Choice {
    pub id: String,
    pub label: String,
    /// Its NCI Thesaurus code.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub code: String,
    /// The choice it is a part of: IIIA is within III.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub within: String,
    /// Other spellings, as [`plain`] writes them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub also: Vec<String>,
}

/// A field that can be compared between studies.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Field {
    /// Fixed for good; stored tables point to it.
    pub id: String,
    pub label: String,
    pub kind: Kind,
    pub about: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub unit: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub code: String,
    /// The value that wins where several columns of one table give the
    /// field, such as one for each exon.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub any: String,
    /// Names a column with this field often has, as [`plain`] writes them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub columns: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<Choice>,
}

impl Field {
    fn choice(&self, id: &str) -> Option<&Choice> {
        self.choices.iter().find(|c| c.id == id)
    }

    /// The choice a published value names, by its id, label or another
    /// spelling.
    fn named(&self, value: &str) -> Option<&Choice> {
        let v = plain(value);
        self.choices
            .iter()
            .find(|c| plain(&c.id) == v || plain(&c.label) == v || c.also.contains(&v))
    }

    /// How a comparable value is shown.
    pub fn shown(&self, value: &str) -> String {
        match self.choice(value) {
            Some(c) => c.label.clone(),
            None if self.unit.is_empty() => value.to_owned(),
            None => format!("{value} {}", self.unit),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FieldFile {
    schema: u32,
    fields: Vec<Field>,
}

/// The shared fields, in the order they are shown.
pub fn fields() -> &'static [Field] {
    static ALL: OnceLock<Vec<Field>> = OnceLock::new();
    ALL.get_or_init(|| {
        let f: FieldFile = toml::from_str(FIELDS).expect("the field list, which a test reads");
        assert_eq!(f.schema, SCHEMA, "the field list's version");
        f.fields
    })
}

pub fn field(id: &str) -> Option<&'static Field> {
    fields().iter().find(|f| f.id == id)
}

/// Small letters, with everything but letters and digits as one space.
pub fn plain(s: &str) -> String {
    s.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect::<Vec<_>>()
        .join(" ")
}

/// Which shared field a published column gives, and what its values mean.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct Column {
    /// The column's name, exactly as published.
    pub source: String,
    /// The id of the shared field.
    pub field: String,
    /// What has to be known to compare the value: `pathologic`,
    /// `at diagnosis`, the grading system.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub detail: String,
    /// Published values and what they mean: a choice's id, or empty for "not
    /// stated". `*` is every value not named.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub values: BTreeMap<String, String>,
    /// What to multiply a number by to get the field's unit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale: Option<f64>,
}

/// What a published value comes to in its shared field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Read {
    Fits {
        value: String,
        detail: String,
    },
    Missing,
    /// It says something, but nothing that can be compared.
    Unfit,
}

impl Column {
    /// Read one published value.
    pub fn read(&self, published: &str) -> Read {
        let v = published.trim();
        let Some(f) = field(&self.field) else {
            return Read::Unfit;
        };
        let named = self
            .values
            .iter()
            .find(|(k, _)| k.trim().eq_ignore_ascii_case(v));
        // A dash is some tables' "not done": what it means is the mapping's
        // to say.
        let says = v.chars().any(char::is_alphanumeric);
        let missing = v.is_empty() || says && MISSING.contains(&plain(v).as_str());
        let rest = || self.values.get_key_value("*").filter(|_| says && !missing);
        if let Some((_, to)) = named.or_else(rest) {
            return match f.kind {
                _ if to.is_empty() => Read::Missing,
                Kind::Choice if f.choice(to).is_none() => Read::Unfit,
                _ => self.fits(to.clone()),
            };
        }
        if named.is_none() && missing {
            return Read::Missing;
        }
        match f.kind {
            Kind::Text => self.fits(v.to_owned()),
            Kind::Number => {
                let n = v.parse::<f64>().ok().filter(|n| n.is_finite());
                let n = n.map(|n| n * self.scale.unwrap_or(1.0));
                match n {
                    Some(n) if n >= f.min.unwrap_or(f64::MIN) && n <= f.max.unwrap_or(f64::MAX) => {
                        self.fits(number(n))
                    }
                    _ => Read::Unfit,
                }
            }
            Kind::Choice => match f.named(v) {
                Some(c) => self.fits(c.id.clone()),
                None => self.staged(f, v),
            },
        }
    }

    fn fits(&self, value: String) -> Read {
        Read::Fits {
            value,
            detail: self.detail.clone(),
        }
    }

    /// The spellings of TNM categories and stage groups: `ypT3a (2)` is T3
    /// after treatment, `Stage IB1` is within IB.
    fn staged(&self, f: &Field, v: &str) -> Read {
        static TNM: OnceLock<Regex> = OnceLock::new();
        static STAGE: OnceLock<Regex> = OnceLock::new();
        if matches!(&*f.id, "t" | "n" | "m") {
            let re = TNM.get_or_init(|| {
                Regex::new(
                    r"(?i)^(y?)([cp]?)([tnm])(is|x|[0-4])(?:mi|[a-e]?[1-3]?(?:&[a-e])?)\s*(?:\([^)]*\))?\.?$",
                )
                .expect("a pattern that parses")
            });
            if let Some(m) = re.captures(v)
                && m[3].eq_ignore_ascii_case(&f.id)
                && let Some(c) = f.named(&format!("{}{}", &m[3], &m[4]))
            {
                let basis = match &*m[2].to_lowercase() {
                    "p" => "pathologic",
                    "c" => "clinical",
                    _ => &self.detail,
                };
                let after = if m[1].is_empty() {
                    ""
                } else {
                    "after treatment"
                };
                let both = [basis, after].into_iter().filter(|s| !s.is_empty());
                return Read::Fits {
                    value: c.id.clone(),
                    detail: both.collect::<Vec<_>>().join(", "),
                };
            }
        } else if f.id == "stage" {
            let re = STAGE.get_or_init(|| {
                Regex::new(r"(?i)^(?:stage\s*)?(0|iv|i{1,3}|[1-4])([a-c]?)[1-3]?$")
                    .expect("a pattern that parses")
            });
            if let Some(m) = re.captures(v)
                && let Some(c) = f
                    .named(&format!("{}{}", &m[1], &m[2]))
                    .or_else(|| f.named(&m[1]))
            {
                return self.fits(c.id.clone());
            }
        }
        Read::Unfit
    }
}

/// A number to two decimals, without trailing zeros.
fn number(n: f64) -> String {
    let r = (n * 100.0).round() / 100.0;
    // Not "-0".
    format!("{}", if r == 0.0 { 0.0 } else { r })
}

/// What a table's rows are about.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "lowercase")]
pub enum Level {
    #[default]
    Patient,
    Sample,
}

/// Which slides a table is about. Without a dataset, every slide.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Reach {
    /// Slides loaded from these catalog datasets.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub catalog: Vec<String>,
}

impl Reach {
    pub fn covers(&self, slide: &Slide) -> bool {
        self.catalog.is_empty()
            || catalog_of(slide).is_some_and(|c| self.catalog.iter().any(|x| x == c))
    }
}

/// The catalog dataset a slide was loaded from.
pub fn catalog_of(slide: &Slide) -> Option<&str> {
    slide
        .metadata
        .iter()
        .find_map(|kv| kv.source.strip_prefix("catalog:"))
}

/// Where a table comes from and on what terms.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Origin {
    /// The file or service it was read from.
    pub from: String,
    /// The publisher's page about it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub page: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub licence: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub citation: String,
}

/// How a table's numbers were measured, where a program did it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Measured {
    /// The program, and its version.
    pub by: String,
    pub version: String,
    /// The column that names the scan a row was measured on. A patient with
    /// several scans has a row for each.
    pub scan_column: String,
    /// The column that says who or what drew the outline, and the one that
    /// says whether a person checked it ("yes", "no" or "not stated").
    pub outlines_column: String,
    pub checked_column: String,
    /// The unit of each measured column. Empty where the number has none.
    pub units: BTreeMap<String, String>,
    /// The groups of cells that the columns count, for finding the same ones
    /// on a slide ([`crate::spatial::groups::Model`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(value_type = Option<Object>))]
    pub groups: Option<serde_json::Value>,
    /// Where cells were counted: which ones, and how.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub counted: Option<CountedCells>,
}

/// The cells that a table's numbers were counted from.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CountedCells {
    /// What was asked for (`within`, `distances` or `groups`), to count them
    /// again the same way.
    #[cfg_attr(feature = "openapi", schema(value_type = Object))]
    pub ask: serde_json::Value,
    /// Each slide's cells as they were then ([`Slide::cells`]).
    pub cells: BTreeMap<String, String>,
    /// The slides whose cells have changed since. Worked out whenever the
    /// table is read, so what is stored here means nothing.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changed: Vec<String>,
}

impl Measured {
    /// Whether the cells on this slide have changed since they were counted.
    pub fn is_old(&self, slide: &str) -> bool {
        let c = self.counted.as_ref();
        c.is_some_and(|c| c.changed.iter().any(|s| s == slide))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Row {
    pub patient: String,
    /// Empty in a table of patients.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub sample: String,
    /// One for each of the table's headers.
    pub values: Vec<String>,
}

/// A table of patients or samples in a project.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Table {
    /// The same table imported again has the same id and replaces it.
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub level: Level,
    #[serde(default)]
    pub reach: Reach,
    #[serde(default)]
    pub origin: Origin,
    /// The published columns, without those that name the patient and sample.
    pub headers: Vec<String>,
    pub rows: Vec<Row>,
    /// The columns that give a shared field. A copy: a newer mapping in a
    /// newer Patina changes nothing until the table is imported again.
    #[serde(default)]
    pub columns: Vec<Column>,
    /// Set on a table of measurements.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub measured: Option<Measured>,
    #[serde(default)]
    pub created_by: String,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
}

impl Table {
    /// Whether it can be stored: ids there, rows as wide as the header,
    /// columns that exist and shared fields that are known.
    pub fn check(&self) -> Result<(), String> {
        if self.id.trim().is_empty() || self.name.trim().is_empty() {
            return Err("the table needs an id and a name".into());
        }
        for r in &self.rows {
            if r.patient.trim().is_empty() {
                return Err("a row names no patient".into());
            }
            if self.level == Level::Sample && r.sample.trim().is_empty() {
                return Err(format!("a row of patient {} names no sample", r.patient));
            }
            if r.values.len() != self.headers.len() {
                return Err(format!(
                    "the row of {} has {} values for {} columns",
                    r.patient,
                    r.values.len(),
                    self.headers.len()
                ));
            }
        }
        check_columns(&self.columns, &self.headers)
    }

    /// The table as a store keeps it: who added it and when stays from the
    /// one it replaces.
    pub fn stored(&self, replaces: Option<&Table>, by: &str, now: &str) -> Table {
        let mut t = self.clone();
        (t.created_by, t.created_at) = match replaces {
            Some(old) => (old.created_by.clone(), old.created_at.clone()),
            None => (by.to_owned(), now.to_owned()),
        };
        t.updated_at = now.to_owned();
        t
    }

    /// The shared values of a row, at most one for each field.
    fn shared(&self, row: &Row) -> Vec<Value> {
        let mut out: Vec<Value> = Vec::new();
        for c in &self.columns {
            let Some(f) = field(&c.field) else { continue };
            let Some(i) = self.headers.iter().position(|h| *h == c.source) else {
                continue;
            };
            let published = row.values[i].trim();
            let (value, detail) = match c.read(published) {
                Read::Fits { value, detail } => (Some(value), detail),
                Read::Unfit => (None, String::new()),
                Read::Missing => continue,
            };
            let new = Value {
                field: f.id.clone(),
                label: f.label.clone(),
                shown: value.as_deref().map(|v| f.shown(v)),
                value,
                detail,
                published: published.to_owned(),
                column: c.source.clone(),
                table: self.id.clone(),
                differs: Vec::new(),
            };
            match out.iter_mut().find(|v| v.field == new.field) {
                None => out.push(new),
                Some(old) => {
                    let wins = !f.any.is_empty() && new.value.as_deref() == Some(&f.any);
                    if old.value.is_none() && new.value.is_some()
                        || wins && old.value.as_deref() != Some(&f.any)
                    {
                        *old = new;
                    }
                }
            }
        }
        out
    }
}

/// Whether `columns` can be used with a table that has `headers`.
pub fn check_columns(columns: &[Column], headers: &[String]) -> Result<(), String> {
    for c in columns {
        if !headers.contains(&c.source) {
            return Err(format!("the table has no column {}", c.source));
        }
        let f = field(&c.field)
            .ok_or_else(|| format!("{}: there is no shared field {}", c.source, c.field))?;
        if let Some(to) = c
            .values
            .values()
            .find(|to| f.kind == Kind::Choice && !to.is_empty() && f.choice(to).is_none())
        {
            return Err(format!("{}: {} has no value {to}", c.source, f.label));
        }
    }
    Ok(())
}

/// A shared field's value for a patient or sample.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Value {
    pub field: String,
    pub label: String,
    /// The comparable value. `None`: what was published does not fit.
    pub value: Option<String>,
    /// The comparable value as people read it.
    pub shown: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub detail: String,
    /// The table's own words, and where they are.
    pub published: String,
    pub column: String,
    pub table: String,
    /// What other tables say instead.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub differs: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Sample {
    pub id: String,
    #[cfg_attr(feature = "openapi", schema(value_type = Vec<String>))]
    pub slides: Vec<SlideId>,
    pub values: Vec<Value>,
}

/// A patient with slides or scans in the project.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Patient {
    pub id: String,
    /// The catalog dataset, or empty for slides that come from none.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub study: String,
    /// The studies of the project's other patients with this name, empty for
    /// no study. Nothing says whether they are the same person, so each
    /// counts.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub namesakes: Vec<String>,
    /// Every slide, also those of `samples`.
    #[cfg_attr(feature = "openapi", schema(value_type = Vec<String>))]
    pub slides: Vec<SlideId>,
    /// The keys of the patient's scans.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scans: Vec<String>,
    /// What the slides and scans are called, by their ids and keys.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub names: BTreeMap<String, String>,
    pub values: Vec<Value>,
    /// The samples that have slides.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub samples: Vec<Sample>,
    /// What Patina measured on the scans and slides, as far as it was asked
    /// for ([`crate::measured::attach`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub measured: Vec<Measurement>,
    /// How many measurements were left out of `measured`, by field, because
    /// only those that a person checked were asked for.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub unchecked: BTreeMap<String, usize>,
    /// In a search across projects ([`across`]): those the patient is in,
    /// first the one that `slides` and `scans` are of.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub projects: Vec<Place>,
}

/// A project a patient is in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Place {
    pub id: String,
    pub name: String,
}

/// A patient's or sample's name, as compared.
pub fn same(id: &str) -> String {
    id.trim().to_lowercase()
}

/// The patient a slide or scan is of, where it says so.
pub fn case_of(image: &Slide) -> Option<&str> {
    let case = image.value(CASE_KEY).map(str::trim);
    case.filter(|c| !c.is_empty())
}

/// Studies that share their patients: the same TCGA patient can be in a
/// slide set and in a set of scans.
fn study_of(slide: &Slide) -> &str {
    match catalog_of(slide) {
        Some(c) if c.starts_with("tcga-") => "tcga",
        c => c.unwrap_or(""),
    }
}

/// Whether the slide was made from this sample: it says so, or its name
/// begins with the sample's.
fn from_sample(slide: &Slide, sample: &str) -> bool {
    // A scan is of the patient, not of a sample.
    if is_scan(slide) {
        return false;
    }
    if let Some(s) = slide.value(SAMPLE_KEY) {
        return same(s) == sample;
    }
    same(&slide.name)
        .strip_prefix(sample)
        .is_some_and(|rest| !rest.starts_with(char::is_alphanumeric))
}

/// Add what `table` says to `into`. The first table to give a field is
/// believed, and the others' different values are named.
fn merge(into: &mut Vec<Value>, new: Vec<Value>) {
    for v in new {
        match into.iter_mut().find(|x| x.field == v.field) {
            None => into.push(v),
            Some(old) if old.value.is_none() && v.value.is_some() => *old = v,
            Some(old) => {
                if let Some(shown) = v.shown.filter(|_| v.value != old.value) {
                    old.differs.push(shown);
                }
            }
        }
    }
}

/// The patients of several projects as one list. A public study's patient is
/// one person however many projects have them, and what each project's tables
/// say is put together. Patients of no public study are joined only when they
/// have a slide in common, because two projects can use the same name for two
/// people.
///
/// `shared`: the projects are in one library, where a slide in several is one
/// slide. Without it nothing says which slides are the same, so a patient's
/// images are those of the project with the most.
pub fn across(projects: Vec<(Place, Vec<Patient>)>, shared: bool) -> Vec<Patient> {
    let mut out: Vec<Vec<Patient>> = Vec::new();
    let mut at: HashMap<(String, String), usize> = HashMap::new();
    for (place, people) in projects {
        for mut p in people {
            p.projects = vec![place.clone()];
            let keys: Vec<(String, String)> = if !p.study.is_empty() {
                vec![(p.study.clone(), same(&p.id))]
            } else if shared {
                let of = |s: &SlideId| (format!("slide:{s}"), same(&p.id));
                p.slides.iter().map(of).collect()
            } else {
                Vec::new()
            };
            let i = match keys.iter().find_map(|k| at.get(k).copied()) {
                Some(i) => {
                    out[i].push(p);
                    i
                }
                None => {
                    out.push(vec![p]);
                    out.len() - 1
                }
            };
            for k in keys {
                at.entry(k).or_insert(i);
            }
        }
    }
    let joined = out.into_iter().filter_map(|mut copies| {
        copies.sort_by_key(|p| std::cmp::Reverse(p.slides.len() + p.scans.len()));
        copies
            .into_iter()
            .reduce(|one, other| join(one, other, shared))
    });
    joined.collect()
}

/// Add what another project says of the same patient.
fn join(mut one: Patient, other: Patient, shared: bool) -> Patient {
    let add = |into: &mut Vec<String>, new: Vec<String>| {
        for x in new {
            if shared && !into.contains(&x) {
                into.push(x);
            }
        }
    };
    for s in other.namesakes {
        if !one.namesakes.contains(&s) {
            one.namesakes.push(s);
        }
    }
    add(&mut one.slides, other.slides);
    add(&mut one.scans, other.scans);
    if shared {
        one.names.extend(other.names);
    }
    merge(&mut one.values, other.values);
    for s in other.samples {
        let i = match one.samples.iter().position(|x| same(&x.id) == same(&s.id)) {
            Some(i) => i,
            None => {
                one.samples.push(Sample {
                    id: s.id,
                    slides: Vec::new(),
                    values: Vec::new(),
                });
                one.samples.len() - 1
            }
        };
        add(&mut one.samples[i].slides, s.slides);
        merge(&mut one.samples[i].values, s.values);
    }
    for m in other.measured {
        if !one.measured.contains(&m) {
            one.measured.push(m);
        }
    }
    one.projects.extend(other.projects);
    one
}

/// The patients of these slides and scans ([`crate::scans::as_images`]),
/// with what the tables say about them. Images with no case are left out.
pub fn patients(tables: &[Table], slides: &[Slide]) -> Vec<Patient> {
    let mut out: Vec<Patient> = Vec::new();
    let mut members: Vec<Vec<&Slide>> = Vec::new();
    let mut at: HashMap<(&str, String), usize> = HashMap::new();
    for s in slides {
        let Some(case) = case_of(s) else {
            continue;
        };
        let i = *at.entry((study_of(s), same(case))).or_insert_with(|| {
            out.push(Patient {
                id: case.to_owned(),
                study: study_of(s).to_owned(),
                namesakes: Vec::new(),
                slides: Vec::new(),
                scans: Vec::new(),
                names: BTreeMap::new(),
                values: Vec::new(),
                samples: Vec::new(),
                measured: Vec::new(),
                unchecked: BTreeMap::new(),
                projects: Vec::new(),
            });
            members.push(Vec::new());
            out.len() - 1
        });
        if is_scan(s) {
            out[i].scans.push(s.id.clone());
        } else {
            out[i].slides.push(s.id.clone());
        }
        if !s.name.trim().is_empty() {
            out[i].names.insert(s.id.clone(), s.name.clone());
        }
        members[i].push(s);
    }
    let mut named: HashMap<String, Vec<usize>> = HashMap::new();
    for (i, p) in out.iter().enumerate() {
        named.entry(same(&p.id)).or_default().push(i);
    }
    for all in named.values().filter(|all| all.len() > 1) {
        for &i in all {
            let others = all.iter().filter(|&&j| j != i);
            out[i].namesakes = others.map(|&j| out[j].study.clone()).collect();
        }
    }
    for t in tables {
        let mut rows: HashMap<String, Vec<&Row>> = HashMap::new();
        for r in &t.rows {
            rows.entry(same(&r.patient)).or_default().push(r);
        }
        for (p, slides) in out.iter_mut().zip(&members) {
            let Some(rows) = rows.get(&same(&p.id)) else {
                continue;
            };
            let reached: Vec<&&Slide> = slides.iter().filter(|s| t.reach.covers(s)).collect();
            if reached.is_empty() {
                continue;
            }
            for r in rows {
                if t.level == Level::Patient {
                    merge(&mut p.values, t.shared(r));
                    continue;
                }
                let id = same(&r.sample);
                let made: Vec<SlideId> = reached
                    .iter()
                    .filter(|s| from_sample(s, &id))
                    .map(|s| s.id.clone())
                    .collect();
                if made.is_empty() {
                    continue;
                }
                let sample = match p.samples.iter_mut().position(|s| same(&s.id) == id) {
                    Some(i) => &mut p.samples[i],
                    None => {
                        p.samples.push(Sample {
                            id: r.sample.clone(),
                            slides: Vec::new(),
                            values: Vec::new(),
                        });
                        p.samples.last_mut().expect("just added")
                    }
                };
                for s in made {
                    if !sample.slides.contains(&s) {
                        sample.slides.push(s);
                    }
                }
                merge(&mut sample.values, t.shared(r));
            }
        }
    }
    out
}

/// Whether a value passes a condition on its field. Numbers compare as
/// numbers, and a search for Stage III finds IIIA. Text is compared without
/// case.
fn passes(v: &Value, c: &KvCondition) -> bool {
    let (Some(f), Some(value)) = (field(&v.field), &v.value) else {
        return false;
    };
    let is = || match f.named(&c.value).or_else(|| f.choice(&c.value)) {
        Some(want) => *value == want.id || f.choice(value).is_some_and(|x| x.within == want.id),
        None => match (value.parse::<f64>(), c.value.trim().parse::<f64>()) {
            (Ok(a), Ok(b)) => a == b,
            _ => value.eq_ignore_ascii_case(c.value.trim()),
        },
    };
    let order = |ok: fn(std::cmp::Ordering) -> bool| {
        let n = |s: &str| s.trim().parse::<f64>().ok();
        f.kind == Kind::Number
            && matches!((n(value), n(&c.value)), (Some(a), Some(b)) if a.partial_cmp(&b).is_some_and(ok))
    };
    match c.op {
        Op::Eq => is(),
        Op::Ne => !is(),
        Op::Lt => order(|o| o.is_lt()),
        Op::Le => order(|o| o.is_le()),
        Op::Gt => order(|o| o.is_gt()),
        Op::Ge => order(|o| o.is_ge()),
        Op::Contains => {
            let want = c.value.to_lowercase();
            value.to_lowercase().contains(&want)
                || v.shown
                    .as_deref()
                    .is_some_and(|s| s.to_lowercase().contains(&want))
        }
        Op::Exists => true,
    }
}

impl Patient {
    /// What one of the slides or scans is called: its id or key where it has
    /// no name.
    pub fn name_of<'a>(&'a self, image: &'a str) -> &'a str {
        self.names.get(image).map_or(image, String::as_str)
    }

    /// Whether the patient, or one of the samples, passes every condition.
    /// A field nobody stated passes none, `!=` included: not stated is not
    /// "no".
    pub fn matches(&self, conditions: &[KvCondition]) -> bool {
        conditions.iter().all(|c| {
            self.values
                .iter()
                .chain(self.samples.iter().flat_map(|s| &s.values))
                .any(|v| v.field == c.key && passes(v, c))
        })
    }
}

/// Whether every condition is on a shared field, with the first that is not.
pub fn check_conditions(conditions: &[KvCondition]) -> Result<(), String> {
    match conditions.iter().find(|c| field(&c.key).is_none()) {
        Some(c) => Err(format!(
            "there is no shared field {}; the fields are {}",
            c.key,
            fields()
                .iter()
                .map(|f| f.id.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::KeyValue;

    fn col(source: &str, field: &str, detail: &str, values: &[(&str, &str)]) -> Column {
        Column {
            source: source.into(),
            field: field.into(),
            detail: detail.into(),
            values: values
                .iter()
                .map(|(a, b)| ((*a).into(), (*b).into()))
                .collect(),
            scale: None,
        }
    }

    fn fits(value: &str, detail: &str) -> Read {
        Read::Fits {
            value: value.into(),
            detail: detail.into(),
        }
    }

    fn slide(id: &str, name: &str, catalog: &str, case: &str) -> Slide {
        let kv = |k: &str, v: &str| KeyValue {
            source: if catalog.is_empty() {
                "user".into()
            } else {
                format!("catalog:{catalog}")
            },
            key: k.into(),
            value: v.into(),
        };
        Slide {
            id: id.into(),
            name: name.into(),
            metadata: vec![kv(CASE_KEY, case)],
            ..Slide::default()
        }
    }

    fn table(id: &str, level: Level, headers: &[&str], rows: &[(&str, &str, &[&str])]) -> Table {
        Table {
            id: id.into(),
            name: id.into(),
            level,
            headers: headers.iter().map(|h| (*h).into()).collect(),
            rows: rows
                .iter()
                .map(|(p, s, v)| Row {
                    patient: (*p).into(),
                    sample: (*s).into(),
                    values: v.iter().map(|v| (*v).into()).collect(),
                })
                .collect(),
            ..Table::default()
        }
    }

    fn cond(key: &str, op: Op, value: &str) -> KvCondition {
        KvCondition {
            key: key.into(),
            op,
            value: value.into(),
        }
    }

    #[test]
    fn the_field_list_is_sound() {
        let mut ids = std::collections::BTreeSet::new();
        let mut names = std::collections::BTreeSet::new();
        for f in fields() {
            assert!(ids.insert(&f.id), "{} is there twice", f.id);
            assert_eq!(f.kind == Kind::Choice, !f.choices.is_empty(), "{}", f.id);
            assert!(f.any.is_empty() || f.choice(&f.any).is_some(), "{}", f.id);
            for c in &f.columns {
                assert_eq!(*c, plain(c), "{}: {c}", f.id);
                assert!(names.insert(c), "{c} names two fields");
            }
            let mut spelled = std::collections::BTreeMap::new();
            for c in &f.choices {
                assert!(c.within.is_empty() || f.choice(&c.within).is_some());
                let all = [plain(&c.id), plain(&c.label)];
                for s in all.iter().chain(&c.also) {
                    assert_eq!(*s, plain(s), "{}: {s}", f.id);
                    let had = spelled.insert(s.clone(), &c.id);
                    assert!(
                        had.is_none_or(|h| *h == c.id),
                        "{}: {s} is two values",
                        f.id
                    );
                }
            }
        }
    }

    #[test]
    fn stages_are_read_with_their_basis() {
        let t = col("T", "t", "clinical", &[]);
        assert_eq!(t.read("T2a1"), fits("T2", "clinical"));
        assert_eq!(t.read("pT4a&b"), fits("T4", "pathologic"));
        assert_eq!(t.read("ypT3"), fits("T3", "pathologic, after treatment"));
        assert_eq!(t.read("PT4a(2)"), fits("T4", "pathologic"));
        assert_eq!(t.read("Tis"), fits("Tis", "clinical"));
        // Two tumors, no number, another category and a code: not guessed.
        for v in ["pT2, pT1", "pT", "N1", "5"] {
            assert_eq!(t.read(v), Read::Unfit, "{v}");
        }
        let n = col("N", "n", "pathologic", &[]);
        assert_eq!(n.read("N0 (i-)"), fits("N0", "pathologic"));
        assert_eq!(n.read("N1mi"), fits("N1", "pathologic"));
        let m = col("M", "m", "", &[]);
        assert_eq!(m.read("cM0 (i+)"), fits("M0", "clinical"));
        assert_eq!(m.read("cM1?"), Read::Unfit);
        let s = col("S", "stage", "", &[]);
        assert_eq!(s.read("Stage IIIC1"), fits("IIIC", ""));
        assert_eq!(s.read("3C"), fits("IIIC", ""));
        assert_eq!(s.read("IIIb"), fits("IIIB", ""));
        assert_eq!(s.read("Stage X"), Read::Unfit);
        assert_eq!(s.read("Unknown"), Read::Missing);
    }

    #[test]
    fn codes_mean_what_the_mapping_says() {
        // Duke writes MX as -1, which must not be read as 1.
        let m = col("M", "m", "", &[("-1", "MX"), ("0", "M0"), ("1", "M1")]);
        assert_eq!(m.read("-1"), fits("MX", ""));
        assert_eq!(m.read("1"), fits("M1", ""));
        assert_eq!(m.read("3"), Read::Unfit);
        // A dash is not "no" and not "missing" until the mapping says so.
        let c = col("chemo", "prior-treatment", "", &[]);
        assert_eq!(c.read("-"), Read::Unfit);
        let c = col("chemo", "prior-treatment", "", &[("-", "")]);
        assert_eq!(c.read("-"), Read::Missing);
        // Any mutation is a mutation, but a failed test is not.
        let k = col(
            "KRAS",
            "kras",
            "",
            &[("Failed", ""), ("*", "mutated"), ("WT", "wild-type")],
        );
        assert_eq!(k.read("c.35G>A p.(Gly12Asp)"), fits("mutated", ""));
        assert_eq!(k.read("wt"), fits("wild-type", ""));
        assert_eq!(k.read("Failed"), Read::Missing);
        assert_eq!(k.read(""), Read::Missing);
    }

    #[test]
    fn numbers_are_scaled_and_held_to_their_range() {
        let mut a = col("born", "age", "at diagnosis", &[]);
        a.scale = Some(-1.0 / 365.25);
        assert_eq!(a.read("-15209"), fits("41.64", "at diagnosis"));
        assert_eq!(a.read("15209"), Read::Unfit);
        assert_eq!(a.read("NaN"), Read::Missing);
        assert_eq!(a.read("Alive"), Read::Unfit);
    }

    #[test]
    fn a_number_that_two_studies_use_is_two_patients() {
        let slides = [slide("1", "a", "one", "001"), slide("2", "b", "two", "001")];
        let mut t = table("t", Level::Patient, &["Sex"], &[("001", "", &["F"])]);
        t.columns = vec![col("Sex", "sex", "", &[])];
        t.reach.catalog = vec!["one".into()];
        let all = patients(&[t], &slides);
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].values[0].value.as_deref(), Some("female"));
        assert!(all[1].values.is_empty(), "{all:?}");
    }

    /// #1071: they are kept apart, and each says that the other is there.
    #[test]
    fn patients_who_share_a_name_know_of_each_other() {
        let slides = [
            slide("1", "a", "one", "P1"),
            slide("2", "b", "", " p1"),
            slide("3", "c", "", "P2"),
        ];
        let all = patients(&[], &slides);
        assert_eq!(all.len(), 3);
        assert_eq!(all[0].namesakes, [""]);
        assert_eq!(all[1].namesakes, ["one"]);
        assert!(all[2].namesakes.is_empty());
        // Only within a project: two projects can use a name for two people.
        let at = |id: &str| Place {
            id: id.into(),
            name: id.into(),
        };
        let two = |i: usize| patients(&[], &slides[i..=i]);
        let across = across(vec![(at("a"), two(0)), (at("b"), two(1))], false);
        assert_eq!(across.len(), 2);
        assert!(across.iter().all(|p| p.namesakes.is_empty()), "{across:?}");
    }

    #[test]
    fn a_normal_sample_does_not_get_the_tumors_grade() {
        let slides = [
            slide("1", "TCGA-3Z-A93Z-01A-01-TSA", "tcga-kirc", "TCGA-3Z-A93Z"),
            slide("2", "TCGA-3Z-A93Z-11A-01-TSA", "tcga-kirc", "TCGA-3Z-A93Z"),
            slide("3", "CT series", "tcga-rad-path", "TCGA-3Z-A93Z"),
        ];
        let mut t = table(
            "s",
            Level::Sample,
            &["type"],
            &[
                ("TCGA-3Z-A93Z", "TCGA-3Z-A93Z-01A", &["Primary Tumor"]),
                ("TCGA-3Z-A93Z", "TCGA-3Z-A93Z-11A", &["Solid Tissue Normal"]),
                ("TCGA-3Z-A93Z", "TCGA-3Z-A93Z-10A", &["Blood"]),
            ],
        );
        t.columns = vec![col("type", "sample-type", "", &[])];
        let all = patients(&[t], &slides);
        // One patient over both studies, and no sample without a slide.
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].slides.len(), 3);
        let s = &all[0].samples;
        assert_eq!(s.len(), 2, "{s:?}");
        assert_eq!(s[1].slides, ["2"]);
        assert_eq!(s[1].values[0].value.as_deref(), Some("normal"));
        assert!(all[0].matches(&[cond("sample-type", Op::Eq, "normal")]));
    }

    #[test]
    fn tables_that_disagree_say_so_and_exons_do_not() {
        let slides = [slide("1", "a", "", "P1")];
        let mut a = table(
            "a",
            Level::Patient,
            &["ex2", "ex3"],
            &[("p1", "", &["WT", "Q61L"])],
        );
        a.columns = ["ex2", "ex3"]
            .map(|c| col(c, "kras", "", &[("WT", "wild-type"), ("*", "mutated")]))
            .into();
        let mut b = table("b", Level::Patient, &["KRAS"], &[("P1", "", &["WT"])]);
        b.columns = vec![col("KRAS", "kras", "", &[])];
        let one = patients(std::slice::from_ref(&a), &slides);
        assert_eq!(one[0].values[0].published, "Q61L");
        assert!(one[0].values[0].differs.is_empty());
        let both = patients(&[a, b], &slides);
        assert_eq!(both[0].values[0].value.as_deref(), Some("mutated"));
        assert_eq!(both[0].values[0].differs, ["No mutation found"]);
    }

    #[test]
    fn a_search_compares_the_shared_values() {
        let slides = [slide("1", "a", "", "P1"), slide("2", "b", "", "P2")];
        let mut t = table(
            "t",
            Level::Patient,
            &["stage", "age"],
            &[
                ("P1", "", &["Stage IIIA", "61"]),
                ("P2", "", &["Stage X", "9"]),
            ],
        );
        t.columns = vec![col("stage", "stage", "", &[]), col("age", "age", "", &[])];
        let all = patients(&[t], &slides);
        let found = |c: KvCondition| {
            let hits = all.iter().filter(|p| p.matches(std::slice::from_ref(&c)));
            hits.map(|p| p.id.as_str()).collect::<Vec<_>>()
        };
        assert_eq!(found(cond("stage", Op::Eq, "III")), ["P1"]);
        assert_eq!(found(cond("stage", Op::Eq, "stage iii")), ["P1"]);
        assert_eq!(found(cond("stage", Op::Eq, "IIIB")), [""; 0]);
        // P2's stage does not fit: it is neither III nor "not III".
        assert_eq!(found(cond("stage", Op::Ne, "II")), ["P1"]);
        assert_eq!(all[1].values[0].published, "Stage X");
        // 9 is less than 60, though not as text.
        assert_eq!(found(cond("age", Op::Lt, "60")), ["P2"]);
        assert!(check_conditions(&[cond("shoe size", Op::Eq, "1")]).is_err());
    }
}
