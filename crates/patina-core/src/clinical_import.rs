//! Importing a table of patients or samples: from a file, or as a study
//! published it.
//!
//! [`plan`] works out what an import would do before anything is stored:
//! which column names the patient, how many of the project's patients are in
//! the table, which columns may identify a person, and which shared field
//! each column could give. [`Plan::table`] then makes the [`Table`].
//!
//! For a study in the catalog, `catalog/clinical/<name>.toml` ([`Published`])
//! says where its table is, on what terms, and what its columns mean.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

use crate::clinical::{
    self, Column, Level, Origin, Reach, Read, Row, SCHEMA, Table, catalog_of, plain, same,
};
use crate::metadata_csv::Csv;
use crate::project::Slide;
use crate::setup::CASE_KEY;

/// A mapping suggested from the names of the columns is only offered when at
/// least this share of a column's stated values fits.
const FITS_ENOUGH: f64 = 0.5;
/// How many published values that do not fit are shown for a column.
const SHOW: usize = 5;

/// Text from a file: UTF-8, or else Latin-1, which older exports still use.
pub fn text_of(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_owned(),
        Err(_) => bytes.iter().map(|&b| char::from(b)).collect(),
    }
}

/// Read a delimited table. cBioPortal's clinical files begin with lines that
/// describe the columns, marked `#`; they are passed over.
pub fn parse(text: &str) -> Result<Csv, String> {
    let mut rest = text.trim_start_matches('\u{feff}');
    while rest.starts_with('#') {
        rest = rest.split_once('\n').map_or("", |(_, r)| r);
    }
    let csv = crate::metadata_csv::parse(rest)?;
    let mut seen = HashSet::new();
    match csv
        .headers
        .iter()
        .find(|h| !h.is_empty() && !seen.insert(*h))
    {
        Some(h) => Err(format!("two columns are named {h}")),
        None => Ok(csv),
    }
}

/// A column that may identify a person, and why it was taken for one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Identifying {
    pub column: String,
    /// `a name`, `a date`, `a record number` and so on.
    pub kind: String,
    /// Whether it is imported all the same.
    pub kept: bool,
}

/// How a column's values come out in its shared field.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Fit {
    #[serde(flatten)]
    pub column: Column,
    pub label: String,
    /// Rows whose value can be compared, is not stated, and is stated but
    /// does not fit.
    pub fits: usize,
    pub missing: usize,
    pub unfit: usize,
    /// Published values that do not fit, the most frequent first.
    pub unfit_values: Vec<String>,
}

/// What an import asks for.
#[derive(Debug, Clone, Default)]
pub struct Wish {
    /// The columns that name the patient and the sample; found if not given.
    pub patient: Option<String>,
    pub sample: Option<String>,
    /// How the shared fields are filled. `None`: none are, and the plan
    /// suggests some.
    pub columns: Option<Vec<Column>>,
    /// Columns that may identify a person, to import all the same.
    pub keep: Vec<String>,
    pub reach: Reach,
    /// What a published table has already been checked for.
    pub published: bool,
}

/// What an import would do.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Plan {
    pub level: Level,
    pub patient_column: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sample_column: Option<String>,
    pub rows: usize,
    /// Patients in the table, those of them with slides in the project, and
    /// the project's patients that the table does not have.
    pub patients: usize,
    pub matched: usize,
    pub without_row: Vec<String>,
    /// Slides the table could be about that name no case.
    pub slides_without_case: usize,
    /// Patients are plain numbers, which another study may use too.
    pub plain_numbers: bool,
    pub identifying: Vec<Identifying>,
    /// Every column that would be stored.
    pub headers: Vec<String>,
    /// The shared fields as asked for.
    pub columns: Vec<Fit>,
    /// Shared fields that other columns could give, for a person to check.
    pub suggested: Vec<Fit>,
}

fn position(csv: &Csv, name: &str) -> Result<usize, String> {
    let at = |ok: &dyn Fn(&str) -> bool| csv.headers.iter().position(|h| ok(h));
    at(&|h| h == name)
        .or_else(|| at(&|h| h.eq_ignore_ascii_case(name)))
        .ok_or_else(|| format!("no column named {name}"))
}

/// Work out what importing `csv` into a project with `slides` would do.
pub fn plan(csv: &Csv, slides: &[Slide], wish: &Wish) -> Result<Plan, String> {
    let reached: Vec<&Slide> = slides.iter().filter(|s| wish.reach.covers(s)).collect();
    let mut cases: BTreeMap<String, &str> = BTreeMap::new();
    let mut slides_without_case = 0;
    for s in &reached {
        match s.value(CASE_KEY).map(str::trim).filter(|c| !c.is_empty()) {
            Some(c) => {
                cases.entry(same(c)).or_insert(c);
            }
            None => slides_without_case += 1,
        }
    }
    let patient = match &wish.patient {
        Some(c) => position(csv, c)?,
        None => {
            // The column with the most of the project's cases; the first
            // of several.
            let hits = |i: usize| {
                let named: HashSet<String> = csv.rows.iter().map(|r| same(&r[i])).collect();
                named.iter().filter(|n| cases.contains_key(*n)).count()
            };
            let mut best = (0, 0);
            for i in 0..csv.headers.len() {
                let n = hits(i);
                if n > best.1 {
                    best = (i, n);
                }
            }
            if best.1 == 0 {
                return Err(if cases.is_empty() {
                    "the project's slides name no case, so there is nothing to match patients to. Set the key Case on them first"
                        .into()
                } else {
                    "no column of the table names a case of this project".into()
                });
            }
            best.0
        }
    };
    let sample = match &wish.sample {
        Some(c) => Some(position(csv, c)?),
        None => csv.headers.iter().enumerate().position(|(i, h)| {
            i != patient && matches!(&*plain(h), "sample id" | "sample" | "sample identifier")
        }),
    };
    let names = [Some(patient), sample];
    let others: Vec<usize> = (0..csv.headers.len())
        .filter(|i| !names.contains(&Some(*i)) && !csv.headers[*i].is_empty())
        .filter(|&i| csv.rows.iter().any(|r| !r[i].is_empty()))
        .collect();

    let mut identifying = Vec::new();
    if !wish.published {
        for &i in &others {
            if let Some(kind) = identifies(csv, i) {
                identifying.push(Identifying {
                    column: csv.headers[i].clone(),
                    kind: kind.to_owned(),
                    kept: wish.keep.contains(&csv.headers[i]),
                });
            }
        }
    }
    let left_out = |i: usize| {
        let h = &csv.headers[i];
        identifying.iter().any(|x| !x.kept && x.column == *h)
    };
    let kept: Vec<usize> = others.into_iter().filter(|&i| !left_out(i)).collect();
    let headers: Vec<String> = kept.iter().map(|&i| csv.headers[i].clone()).collect();

    let asked = wish.columns.clone().unwrap_or_default();
    clinical::check_columns(&asked, &headers)?;
    let columns = asked
        .iter()
        .map(|c| fit(csv, c))
        .collect::<Result<_, _>>()?;
    let used: BTreeSet<&str> = asked.iter().map(|c| c.field.as_str()).collect();
    let suggested = kept
        .iter()
        .filter_map(|&i| suggest(csv, i))
        .filter(|f| !used.contains(f.column.field.as_str()))
        .collect();

    let mut ids: HashMap<String, &str> = HashMap::new();
    for r in &csv.rows {
        if !r[patient].is_empty() {
            ids.entry(same(&r[patient])).or_insert(&r[patient]);
        }
    }
    let digits = |s: &&str| s.chars().all(|c| c.is_ascii_digit());
    Ok(Plan {
        level: if sample.is_some() {
            Level::Sample
        } else {
            Level::Patient
        },
        patient_column: csv.headers[patient].clone(),
        sample_column: sample.map(|i| csv.headers[i].clone()),
        rows: csv.rows.len(),
        patients: ids.len(),
        matched: cases.keys().filter(|c| ids.contains_key(*c)).count(),
        without_row: cases
            .iter()
            .filter(|(c, _)| !ids.contains_key(*c))
            .map(|(_, c)| (*c).to_owned())
            .collect(),
        slides_without_case,
        plain_numbers: !ids.is_empty() && ids.values().all(digits),
        identifying,
        headers,
        columns,
        suggested,
    })
}

impl Plan {
    /// What a person should know before the table is stored.
    pub fn warnings(&self, reach: &Reach, slides: &[Slide]) -> Vec<String> {
        let mut out = Vec::new();
        let studies: BTreeSet<_> = slides.iter().map(catalog_of).collect();
        if self.plain_numbers && reach.catalog.is_empty() && studies.len() > 1 {
            out.push("Patients are plain numbers here, and the project has slides of more than one study, which may use the same numbers for other people. Name the study this table is about.".into());
        }
        if self.matched == 0 {
            out.push("No patient of this project is in the table.".into());
        }
        if self.slides_without_case > 0 {
            out.push(format!(
                "Slides that name no case, and so get no patient data: {}.",
                self.slides_without_case
            ));
        }
        let left: Vec<String> = self
            .identifying
            .iter()
            .filter(|i| !i.kept)
            .map(|i| format!("{} (looks like {})", i.column, i.kind))
            .collect();
        if !left.is_empty() {
            out.push(format!(
                "Left out, as they may identify a person: {}.",
                left.join(", ")
            ));
        }
        out
    }

    /// The table to store. Rows that name no patient (or, in a table of
    /// samples, no sample) are left out.
    pub fn table(&self, csv: &Csv, id: &str, name: &str, reach: Reach, origin: Origin) -> Table {
        let at = |n: &str| csv.headers.iter().position(|h| h == n);
        let patient = at(&self.patient_column).unwrap_or(0);
        let sample = self.sample_column.as_deref().and_then(at);
        let kept: Vec<usize> = self.headers.iter().filter_map(|h| at(h)).collect();
        let rows = csv
            .rows
            .iter()
            .map(|r| Row {
                patient: r[patient].clone(),
                sample: sample.map(|i| r[i].clone()).unwrap_or_default(),
                values: kept.iter().map(|&i| r[i].clone()).collect(),
            })
            .filter(|r| !r.patient.is_empty() && (sample.is_none() || !r.sample.is_empty()))
            .collect();
        Table {
            id: id.to_owned(),
            name: name.to_owned(),
            level: self.level,
            reach,
            origin,
            headers: self.headers.clone(),
            rows,
            columns: self.columns.iter().map(|f| f.column.clone()).collect(),
            ..Table::default()
        }
    }
}

/// How a column's values come out in its shared field.
fn fit(csv: &Csv, c: &Column) -> Result<Fit, String> {
    let i = position(csv, &c.source)?;
    let (mut fits, mut missing) = (0, 0);
    let mut unfit: BTreeMap<&str, usize> = BTreeMap::new();
    for r in &csv.rows {
        match c.read(&r[i]) {
            Read::Fits { .. } => fits += 1,
            Read::Missing => missing += 1,
            Read::Unfit => *unfit.entry(r[i].trim()).or_default() += 1,
        }
    }
    let mut most: Vec<(&str, usize)> = unfit.iter().map(|(v, n)| (*v, *n)).collect();
    most.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    Ok(Fit {
        label: clinical::field(&c.field)
            .map(|f| f.label.clone())
            .unwrap_or_default(),
        column: c.clone(),
        fits,
        missing,
        unfit: unfit.values().sum(),
        unfit_values: most
            .iter()
            .take(SHOW)
            .map(|(v, _)| (*v).to_owned())
            .collect(),
    })
}

/// The shared field a column's name points to, if its values agree.
fn suggest(csv: &Csv, i: usize) -> Option<Fit> {
    let source = &csv.headers[i];
    let name = plain(source);
    let mut c = Column {
        source: source.clone(),
        ..Column::default()
    };
    // cBioPortal gives survival in months.
    if matches!(&*name, "os months" | "overall survival months") {
        c.field = "survival-days".into();
        c.scale = Some(30.4375);
    } else {
        let f = clinical::fields()
            .iter()
            .find(|f| f.columns.contains(&name))?;
        c.field = f.id.clone();
    }
    let words: Vec<&str> = name.split(' ').collect();
    let has = |w: &str| words.contains(&w);
    let detail = match &*c.field {
        "stage" | "t" | "n" | "m" if has("pathologic") || has("path") => "pathologic",
        "t" if has("pt") => "pathologic",
        "n" if has("pn") => "pathologic",
        "m" if has("pm") => "pathologic",
        "stage" | "t" | "n" | "m" if has("clinical") => "clinical",
        "t" if has("ct") => "clinical",
        "n" if has("cn") => "clinical",
        "m" if has("cm") => "clinical",
        "age" if has("diagnosis") => "at diagnosis",
        "age" if has("surgery") => "at surgery",
        "grade" if has("nottingham") => "Nottingham",
        _ => "",
    };
    c.detail = detail.to_owned();
    let f = fit(csv, &c).ok()?;
    let stated = f.fits + f.unfit;
    (stated > 0 && f.fits as f64 >= FITS_ENOUGH * stated as f64).then_some(f)
}

/// Words in a column's name that say it identifies a person.
const PERSONAL: &[(&str, &str)] = &[
    ("name", "a name"),
    ("surname", "a name"),
    ("firstname", "a name"),
    ("lastname", "a name"),
    ("mrn", "a record number"),
    ("medical record", "a record number"),
    ("hospital number", "a record number"),
    ("nhs number", "a record number"),
    ("accession", "an accession number"),
    ("ssn", "a social security number"),
    ("social security", "a social security number"),
    ("birth date", "a date"),
    ("birthdate", "a date"),
    ("date of birth", "a date"),
    ("dob", "a date"),
    ("date", "a date"),
    ("address", "an address"),
    ("street", "an address"),
    ("zip", "an address"),
    ("zipcode", "an address"),
    ("postcode", "an address"),
    ("postal code", "an address"),
    ("phone", "a phone number"),
    ("telephone", "a phone number"),
    ("email", "an e-mail address"),
    ("e mail", "an e-mail address"),
];

/// Whether a column may identify a person: its name says so, or one in ten
/// of its values looks it.
fn identifies(csv: &Csv, i: usize) -> Option<&'static str> {
    let name = format!(" {} ", plain(&csv.headers[i]));
    if let Some((_, kind)) = PERSONAL
        .iter()
        .find(|(w, _)| name.contains(&format!(" {w} ")))
    {
        return Some(kind);
    }
    let mut kinds: BTreeMap<&'static str, usize> = BTreeMap::new();
    let mut stated = 0;
    for r in csv.rows.iter().filter(|r| !r[i].is_empty()) {
        stated += 1;
        if let Some(k) = crate::personal::looks_like(&r[i]) {
            *kinds.entry(k).or_default() += 1;
        }
    }
    let (kind, n) = kinds.into_iter().max_by_key(|(_, n)| *n)?;
    (n * 10 >= stated).then_some(kind)
}

// ---- tables that studies in the catalog publish ----

/// How a published table is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Format {
    Csv,
    Xlsx,
    Parquet,
    /// The Genomic Data Commons' service, asked about the project's patients.
    Gdc,
    /// NCI's General Commons, asked about the project's patients in one of
    /// its studies.
    GeneralCommons,
}

/// A table a catalog study publishes: one file of `catalog/clinical/`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Published {
    pub schema: u32,
    /// Fixed for good: a stored table has it as its id.
    pub id: String,
    pub name: String,
    /// The catalog datasets whose patients it has.
    pub datasets: Vec<String>,
    pub format: Format,
    /// With `parts`, `{part}` stands for each of them.
    pub url: String,
    /// A table the publisher keeps in several files with the same columns,
    /// one for each centre: what tells their addresses apart.
    #[serde(default)]
    pub parts: Vec<String>,
    /// The file in `catalog/clinical/copies/` with Patina's own copy, for a
    /// table that can't be read from its publisher as it is. `url` then says
    /// where it was copied from.
    #[serde(default)]
    pub copy: String,
    /// The study's number in the General Commons.
    #[serde(default)]
    pub study: String,
    pub page: String,
    pub licence: String,
    /// Where the licence of the table itself was read, and when.
    pub licence_seen: String,
    pub citation: String,
    #[serde(default)]
    pub level: Level,
    /// The sheet, the row that names the columns and the first row of values,
    /// counted from 1, of a spreadsheet.
    #[serde(default)]
    pub sheet: String,
    #[serde(default)]
    pub header_row: usize,
    #[serde(default)]
    pub first_row: usize,
    /// The columns that name the patient and the sample.
    pub patient: String,
    #[serde(default)]
    pub sample: Option<String>,
    /// What to write before the patient's number to get the case.
    #[serde(default)]
    pub before: String,
    /// Things to know about the table, shown with it.
    #[serde(default)]
    pub notes: Vec<String>,
    #[serde(default)]
    pub columns: Vec<Column>,
}

/// Every file in `catalog/clinical/` (a test checks none is missing).
const PUBLISHED: &[(&str, &str)] = &[
    (
        "duke-breast-cancer-mri.toml",
        include_str!("../../../catalog/clinical/duke-breast-cancer-mri.toml"),
    ),
    (
        "htan-bronchial-grades.toml",
        include_str!("../../../catalog/clinical/htan-bronchial-grades.toml"),
    ),
    (
        "htan-bronchial-patients.toml",
        include_str!("../../../catalog/clinical/htan-bronchial-patients.toml"),
    ),
    (
        "htan-commons-duke.toml",
        include_str!("../../../catalog/clinical/htan-commons-duke.toml"),
    ),
    (
        "htan-commons-image-study.toml",
        include_str!("../../../catalog/clinical/htan-commons-image-study.toml"),
    ),
    (
        "htan-commons-images.toml",
        include_str!("../../../catalog/clinical/htan-commons-images.toml"),
    ),
    (
        "htan-commons-ohsu.toml",
        include_str!("../../../catalog/clinical/htan-commons-ohsu.toml"),
    ),
    (
        "htan-commons-visium.toml",
        include_str!("../../../catalog/clinical/htan-commons-visium.toml"),
    ),
    (
        "htan-diagnoses.toml",
        include_str!("../../../catalog/clinical/htan-diagnoses.toml"),
    ),
    (
        "htan-exposures.toml",
        include_str!("../../../catalog/clinical/htan-exposures.toml"),
    ),
    (
        "htan-family-history.toml",
        include_str!("../../../catalog/clinical/htan-family-history.toml"),
    ),
    (
        "htan-follow-up.toml",
        include_str!("../../../catalog/clinical/htan-follow-up.toml"),
    ),
    (
        "htan-molecular-tests.toml",
        include_str!("../../../catalog/clinical/htan-molecular-tests.toml"),
    ),
    (
        "htan-patients.toml",
        include_str!("../../../catalog/clinical/htan-patients.toml"),
    ),
    (
        "htan-portal-patients.toml",
        include_str!("../../../catalog/clinical/htan-portal-patients.toml"),
    ),
    (
        "htan-portal-slides.toml",
        include_str!("../../../catalog/clinical/htan-portal-slides.toml"),
    ),
    (
        "htan-therapies.toml",
        include_str!("../../../catalog/clinical/htan-therapies.toml"),
    ),
    (
        "htan-vanderbilt-polyps-discovery.toml",
        include_str!("../../../catalog/clinical/htan-vanderbilt-polyps-discovery.toml"),
    ),
    (
        "htan-vanderbilt-polyps-validation.toml",
        include_str!("../../../catalog/clinical/htan-vanderbilt-polyps-validation.toml"),
    ),
    (
        "nsclc-radiomics.toml",
        include_str!("../../../catalog/clinical/nsclc-radiomics.toml"),
    ),
    (
        "surgen-sr1482.toml",
        include_str!("../../../catalog/clinical/surgen-sr1482.toml"),
    ),
    (
        "surgen-sr386.toml",
        include_str!("../../../catalog/clinical/surgen-sr386.toml"),
    ),
    (
        "tcga-patients.toml",
        include_str!("../../../catalog/clinical/tcga-patients.toml"),
    ),
    (
        "tcga-samples.toml",
        include_str!("../../../catalog/clinical/tcga-samples.toml"),
    ),
];

/// The tables Patina knows where to get.
pub fn published() -> &'static [Published] {
    static ALL: OnceLock<Vec<Published>> = OnceLock::new();
    ALL.get_or_init(|| {
        PUBLISHED
            .iter()
            .map(|(name, text)| {
                let p: Published = toml::from_str(text)
                    .unwrap_or_else(|e| panic!("catalog/clinical/{name}, which a test reads: {e}"));
                assert_eq!(p.schema, SCHEMA, "{name}: its version");
                p
            })
            .collect()
    })
}

/// The published tables about patients of these slides.
pub fn published_for(slides: &[Slide]) -> Vec<&'static Published> {
    let there: BTreeSet<&str> = slides.iter().filter_map(catalog_of).collect();
    published()
        .iter()
        .filter(|p| p.datasets.iter().any(|d| there.contains(d.as_str())))
        .collect()
}

impl Published {
    /// The addresses of the table's files, in order.
    pub fn urls(&self) -> Vec<String> {
        if self.parts.is_empty() {
            return vec![self.url.clone()];
        }
        let of = |p: &String| self.url.replace("{part}", p);
        self.parts.iter().map(of).collect()
    }

    pub fn reach(&self) -> Reach {
        Reach {
            catalog: self.datasets.clone(),
        }
    }

    /// The cases of `slides` the table could have.
    pub fn cases(&self, slides: &[Slide]) -> Vec<String> {
        let reach = self.reach();
        let mut out: Vec<String> = slides
            .iter()
            .filter(|s| reach.covers(s))
            .filter_map(|s| s.value(CASE_KEY))
            .map(|c| c.trim().to_owned())
            .collect();
        out.sort();
        out.dedup();
        out
    }

    /// Plan the import of the table as fetched, and make it.
    pub fn read(&self, mut csv: Csv, slides: &[Slide]) -> Result<(Plan, Table), String> {
        if !self.before.is_empty() {
            let i = position(&csv, &self.patient)?;
            for r in &mut csv.rows {
                if !r[i].is_empty() {
                    r[i] = format!("{}{}", self.before, r[i]);
                }
            }
        }
        // A column with nothing in it is not stored. The two commons leave such
        // columns out by themselves; a file without one has changed.
        let mut columns = self.columns.clone();
        if !matches!(self.format, Format::Gdc | Format::GeneralCommons)
            && let Some(c) = columns.iter().find(|c| !csv.headers.contains(&c.source))
        {
            return Err(format!(
                "{} has no column {} any more: the publisher changed it",
                if self.copy.is_empty() {
                    &self.url
                } else {
                    &self.copy
                },
                c.source
            ));
        }
        columns.retain(|c| {
            csv.headers
                .iter()
                .position(|h| *h == c.source)
                .is_some_and(|i| csv.rows.iter().any(|r| !r[i].is_empty()))
        });
        let wish = Wish {
            patient: Some(self.patient.clone()),
            sample: self.sample.clone(),
            columns: Some(columns),
            keep: Vec::new(),
            reach: self.reach(),
            published: true,
        };
        let plan = plan(&csv, slides, &wish)?;
        let origin = Origin {
            from: self.url.clone(),
            page: self.page.clone(),
            licence: self.licence.clone(),
            citation: self.citation.clone(),
        };
        let table = plan.table(&csv, &self.id, &self.name, self.reach(), origin);
        Ok((plan, table))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::KeyValue;

    fn slides(cases: &[&str]) -> Vec<Slide> {
        let one = |(i, c): (usize, &&str)| Slide {
            id: i.to_string(),
            name: format!("slide {i}"),
            metadata: vec![KeyValue {
                source: "user".into(),
                key: CASE_KEY.into(),
                value: (*c).into(),
            }],
            ..Slide::default()
        };
        cases.iter().enumerate().map(one).collect()
    }

    const CBIO: &str = "#Patient Identifier\tSex\tDiagnosis Age\tStage\tStatus\tMonths\n\
        #a\tb\tc\td\te\tf\n\
        #STRING\tSTRING\tNUMBER\tSTRING\tSTRING\tNUMBER\n\
        #1\t1\t1\t1\t1\t1\n\
        PATIENT_ID\tSEX\tAGE\tAJCC_PATHOLOGIC_TUMOR_STAGE\tOS_STATUS\tOS_MONTHS\n\
        P-1\tFemale\t61\tSTAGE IIIA\t1:DECEASED\t10\n\
        P-2\tMale\t48\tSTAGE X\t0:LIVING\t20.5\n\
        P-9\tMale\t\tSTAGE I\t0:LIVING\t1\n";

    #[test]
    fn a_cbioportal_file_is_matched_and_its_fields_suggested() {
        let csv = parse(CBIO).unwrap();
        let s = slides(&["p-1", "P-2", "P-3"]);
        let p = plan(&csv, &s, &Wish::default()).unwrap();
        assert_eq!(p.patient_column, "PATIENT_ID");
        assert_eq!((p.patients, p.matched), (3, 2));
        assert_eq!(p.without_row, ["P-3"]);
        assert!(p.columns.is_empty(), "nothing is mapped without a person");
        let got: Vec<_> = p
            .suggested
            .iter()
            .map(|f| {
                (
                    &*f.column.field,
                    &*f.column.detail,
                    f.fits,
                    f.missing,
                    f.unfit,
                )
            })
            .collect();
        assert_eq!(
            got,
            [
                ("sex", "", 3, 0, 0),
                ("age", "", 2, 1, 0),
                ("stage", "pathologic", 2, 0, 1),
                ("vital-status", "", 3, 0, 0),
                ("survival-days", "", 3, 0, 0),
            ]
        );
        assert_eq!(p.suggested[2].unfit_values, ["STAGE X"]);

        let wish = Wish {
            columns: Some(p.suggested.iter().map(|f| f.column.clone()).collect()),
            ..Wish::default()
        };
        let p = plan(&csv, &s, &wish).unwrap();
        assert!(p.suggested.is_empty());
        let t = p.table(&csv, "x", "x", Reach::default(), Origin::default());
        t.check().unwrap();
        // The patient without a slide is kept: a slide may follow.
        assert_eq!(t.rows.len(), 3);
        let who = clinical::patients(&[t], &s);
        let days = who[0].values.iter().find(|v| v.field == "survival-days");
        assert_eq!(days.unwrap().value.as_deref(), Some("304.38"));
        assert_eq!(days.unwrap().published, "10");
    }

    #[test]
    fn columns_that_may_identify_a_person_stay_out() {
        let csv = parse(
            "id,Patient Name,Date of birth,note,visit,Age\n\
             P1,Doe,1960-01-02,fine,2024-03-05,64\nP2,Roe,1950-01-02,fine,2024-03-06,74\n",
        )
        .unwrap();
        let s = slides(&["P1", "P2"]);
        let p = plan(&csv, &s, &Wish::default()).unwrap();
        assert_eq!(p.headers, ["note", "Age"]);
        let kinds: Vec<_> = p.identifying.iter().map(|i| &*i.kind).collect();
        assert_eq!(kinds, ["a name", "a date", "a date"]);
        let t = p.table(&csv, "x", "x", Reach::default(), Origin::default());
        assert!(!serde_json::to_string(&t).unwrap().contains("Doe"));
        let wish = Wish {
            keep: vec!["visit".into()],
            ..Wish::default()
        };
        let p = plan(&csv, &s, &wish).unwrap();
        assert_eq!(p.headers, ["note", "visit", "Age"]);
    }

    #[test]
    fn an_import_that_matches_nothing_says_why() {
        let csv = parse("id,age\n1,2\n").unwrap();
        let e = plan(&csv, &slides(&["P1"]), &Wish::default()).unwrap_err();
        assert!(e.contains("no column"), "{e}");
        let e = plan(&csv, &slides(&[""]), &Wish::default()).unwrap_err();
        assert!(e.contains("name no case"), "{e}");
        assert!(
            plan(&csv, &slides(&["1"]), &Wish::default())
                .unwrap()
                .plain_numbers
        );
        assert!(parse("id,age,age\n1,2,3\n").is_err());
    }

    #[test]
    fn every_published_table_is_listed_and_sound() {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../catalog/clinical");
        let mut files: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|f| f.unwrap().file_name().into_string().unwrap())
            .filter(|f| f != "copies")
            .collect();
        files.sort();
        let listed: Vec<&str> = PUBLISHED.iter().map(|(n, _)| *n).collect();
        assert_eq!(files, listed);
        for (p, (file, _)) in published().iter().zip(PUBLISHED) {
            assert_eq!(format!("{}.toml", p.id), *file);
            assert!(
                !p.licence.is_empty() && !p.licence_seen.is_empty(),
                "{file}"
            );
            assert!(p.url.starts_with("https://") && p.page.starts_with("https://"));
            assert!(p.copy.is_empty() || p.format == Format::Csv, "{file}");
            assert_eq!(p.url.contains("{part}"), !p.parts.is_empty(), "{file}");
            assert_eq!(p.sample.is_some(), p.level == Level::Sample, "{file}");
            let sources: Vec<String> = p.columns.iter().map(|c| c.source.clone()).collect();
            clinical::check_columns(&p.columns, &sources).unwrap_or_else(|e| panic!("{file}: {e}"));
        }
    }
}
