//! A study as a file: which patients, which scans and how to group them.

use std::collections::BTreeMap;
use std::path::Path;

use patina_core::metadata_csv::{self, Csv};
use patina_radiomics::Settings;
use patina_stats::survival::Followed;

use crate::cells::{Expression, marker_scores, shares};
use crate::measure::Case;
use crate::study::{
    Difference, Grouping, Network, Scale, Table, Tried, VOLUME, by_volume, category, correct,
    number, tried,
};

/// What a study's `study.toml` says.
#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Recipe {
    pub name: String,
    /// What is studied, and in whom.
    pub about: String,
    /// The table of patients, beside the recipe. Its columns `patient`,
    /// `scan` and `outline` say what to measure, `days` and `died` (0 or 1)
    /// how long each was followed. `structure` may name the outline to take.
    pub patients: String,
    /// Columns of that table to compare between the groups.
    #[serde(default)]
    pub compare: Vec<String>,
    /// Gene expression, as a file beside the recipe or an https address: a
    /// gene in each row, a patient in each column, `.gz` or not. Patients
    /// without it are left out.
    #[serde(default)]
    pub expression: Option<String>,
    #[serde(default)]
    pub grouping: Grouping,
    /// Where the data and the method are from, for the report.
    #[serde(default)]
    pub sources: Vec<String>,
    /// What a reader of the report has to know.
    #[serde(default)]
    pub notes: Vec<String>,
}

impl Recipe {
    pub fn parse(text: &str) -> Result<Recipe, String> {
        toml::from_str(text).map_err(|e| e.to_string())
    }
}

/// The study's patients.
#[derive(Debug, Clone, PartialEq)]
pub struct Patients {
    pub cases: Vec<Case>,
    pub followed: Vec<Followed>,
    /// The columns to compare, by name, a value for each patient.
    pub clinical: BTreeMap<String, Vec<String>>,
}

impl Patients {
    pub fn parse(text: &str, recipe: &Recipe) -> Result<Patients, String> {
        let csv = metadata_csv::parse(text)?;
        let need = |name: &str| {
            column(&csv, name).ok_or_else(|| format!("the table of patients has no column {name}"))
        };
        let (patient, scan, outline) = (need("patient")?, need("scan")?, need("outline")?);
        let (days, died) = (need("days")?, need("died")?);
        let structure = column(&csv, "structure").unwrap_or_default();
        let mut out = Patients {
            cases: Vec::new(),
            followed: Vec::new(),
            clinical: BTreeMap::new(),
        };
        for (i, name) in patient.iter().enumerate() {
            if patient[..i].contains(name) {
                return Err(format!("{name} is in the table twice"));
            }
            let time: f64 = days[i]
                .parse()
                .ok()
                .filter(|d: &f64| d.is_finite() && *d >= 0.0)
                .ok_or_else(|| format!("{name}: \"{}\" is not a number of days", days[i]))?;
            let died = match died[i].as_str() {
                "0" => false,
                "1" => true,
                other => return Err(format!("{name}: died is \"{other}\", not 0 or 1")),
            };
            out.followed.push((time, died));
            out.cases.push(Case {
                patient: name.clone(),
                scan: scan[i].clone(),
                outline: outline[i].clone(),
                structure: structure.get(i).cloned().unwrap_or_default(),
            });
        }
        for name in &recipe.compare {
            out.clinical.insert(name.clone(), need(name)?);
        }
        Ok(out)
    }

    /// Only the patients at `keep`.
    pub fn of(&self, keep: &[usize]) -> Patients {
        let clinical = self.clinical.iter().map(|(name, v)| {
            let v = keep.iter().map(|p| v[*p].clone()).collect();
            (name.clone(), v)
        });
        Patients {
            cases: keep.iter().map(|p| self.cases[*p].clone()).collect(),
            followed: keep.iter().map(|p| self.followed[*p]).collect(),
            clinical: clinical.collect(),
        }
    }
}

fn column(csv: &Csv, name: &str) -> Option<Vec<String>> {
    let i = csv.headers.iter().position(|h| h == name)?;
    let value = |r: &Vec<String>| r.get(i).map_or(String::new(), |v| v.trim().to_owned());
    Some(csv.rows.iter().map(value).collect())
}

/// Features already measured, kept between runs as `features.csv`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Kept {
    pub names: Vec<String>,
    /// By patient: what was measured on, slices skipped, and the features.
    pub rows: BTreeMap<String, (String, usize, Vec<f64>)>,
}

/// What a row of [`Kept`] was measured on.
pub fn measured_on(case: &Case) -> String {
    [&case.scan, &case.outline, &case.structure]
        .map(String::as_str)
        .join(" ")
        .trim()
        .to_owned()
}

impl Kept {
    /// Read `text` if it holds the features `names`, in that order, which
    /// is so only if the same version measured them.
    pub fn parse(text: &str, names: &[String]) -> Option<Kept> {
        let csv = metadata_csv::parse(text).ok()?;
        if csv.headers.get(3..)? != names {
            return None;
        }
        let mut out = Kept {
            names: names.to_vec(),
            rows: BTreeMap::new(),
        };
        for row in csv.rows {
            let values: Result<Vec<f64>, _> = row.get(3..)?.iter().map(|v| v.parse()).collect();
            let row_is = (row[1].clone(), row[2].parse().ok()?, values.ok()?);
            out.rows.insert(row[0].clone(), row_is);
        }
        Some(out)
    }

    pub fn text(&self) -> String {
        let head = ["patient", "measured_on", "slices_skipped"].map(str::to_owned);
        let mut out = line(head.iter().chain(&self.names).map(String::as_str));
        for (patient, (on, skipped, values)) in &self.rows {
            let mut row = vec![patient.clone(), on.clone(), skipped.to_string()];
            row.extend(values.iter().map(f64::to_string));
            out += &line(row.iter().map(String::as_str));
        }
        out
    }
}

/// A line of CSV.
pub fn line<'a>(cells: impl Iterator<Item = &'a str>) -> String {
    let quoted: Vec<String> = cells
        .map(|c| match c.contains([',', '"', '\n']) {
            true => format!("\"{}\"", c.replace('"', "\"\"")),
            false => c.to_owned(),
        })
        .collect();
    quoted.join(",") + "\n"
}

/// The names of the features `settings` measure, by measuring a small ball.
pub fn feature_names(settings: &Settings) -> Vec<String> {
    let size = [9, 9, 9];
    let at = |i: usize| [i % 9, i / 9 % 9, i / 81].map(|c| c as f64 - 4.0);
    let far = |i: usize| at(i).iter().map(|c| c * c).sum::<f64>();
    let values = (0..729)
        .map(|i| (at(i)[0] * 20.0 + far(i)) as f32)
        .collect();
    let inside = (0..729).map(|i| far(i) <= 14.0).collect();
    let spacing = [settings.voxel_mm; 3];
    let ball = patina_radiomics::Region::new(size, spacing, values, inside);
    let measured = ball.and_then(|b| patina_radiomics::features(&b, settings));
    measured
        .map(|f| f.into_iter().map(|f| f.0).collect())
        .unwrap_or_default()
}

/// What a study found.
#[derive(Debug, Clone)]
pub struct Findings {
    pub patients: Patients,
    /// 0 for the low-risk and 1 for the high-risk group.
    pub groups: Vec<usize>,
    /// The features that made the groups.
    pub features: Vec<String>,
    /// The study's own grouping first, then others to hold it against.
    pub tried: Vec<Tried>,
    pub clinical: Vec<Difference>,
    /// Mean features of the tumour, first of all its volume.
    pub tumour: Vec<Difference>,
    pub marker_scores: Vec<Difference>,
    pub shares: Vec<Difference>,
}

const MEAN: &str = "intensity_mean";

/// Group the patients and compare the groups. `features` and `rna` hold the
/// same patients as `patients`, in the same order.
pub fn study(
    recipe: &Recipe,
    patients: Patients,
    features: &Table,
    rna: Option<(&Expression, Option<&Expression>)>,
) -> Result<Findings, String> {
    let how = &recipe.grouping;
    let followed = &patients.followed;
    let own = Network::new(features, how)?;
    let (main, part) = match how.features.is_empty() {
        true => (own.clone(), how.part),
        false => (Network::named(features, how)?, 1),
    };
    let few = || "these patients can't be put in groups by those features".to_owned();
    let (first, tight) = main.group(part, 2, how.scale).ok_or_else(few)?;
    let first = tried("This study".into(), &first, Some(tight), followed, None);
    let groups = first.groups.clone();
    let larger = first.sizes[1];
    let mut all = vec![first];
    let mut hold = |what: String, found: Option<(Vec<usize>, f64)>| {
        if let Some((g, s)) = found {
            all.push(tried(what, &g, Some(s), followed, Some(&groups)));
        }
    };
    for k in [3, 4] {
        hold(
            format!("The same features, {k} groups"),
            main.group(part, k, how.scale),
        );
    }
    if how.scale == Scale::OnlyNegative {
        let same = main.group(part, 2, Scale::All);
        hold("The same features, each scaled 0 to 1".into(), same);
    }
    let names: Vec<String> = main.names(part).iter().map(|n| (*n).to_owned()).collect();
    let lead = main.widest(part, how.scale);
    if let Some(lead) = &lead {
        let only = Grouping {
            features: vec![lead.clone()],
            ..how.clone()
        };
        let only = Network::named(features, &only)?;
        hold(format!("Only {lead}"), only.group(1, 2, how.scale));
    }
    for part in 1..=2 {
        if !how.features.is_empty() || part != how.part {
            let nth = ["Largest", "Second largest"][part - 1];
            let what = format!(
                "{nth} part of this network, {} features",
                own.names(part).len()
            );
            hold(what, own.group(part, 2, how.scale));
        }
    }
    let volume = features.column(VOLUME).unwrap_or_default();
    let split = by_volume(volume, larger);
    let what = format!("The {larger} largest tumours");
    all.push(tried(what, &split, None, followed, Some(&groups)));

    let mut clinical = Vec::new();
    for name in &recipe.compare {
        let values = &patients.clinical[name];
        let numbers: Vec<Option<f64>> = values.iter().map(|v| v.parse().ok()).collect();
        let is_number = values
            .iter()
            .zip(&numbers)
            .all(|(v, n)| v.is_empty() || n.is_some());
        clinical.push(match is_number {
            true => number(name, &numbers, &groups),
            false => {
                let values: Vec<&str> = values.iter().map(String::as_str).collect();
                category(name, &values, &groups)
            }
        });
    }
    correct(&mut clinical);
    let mut tumour = Table::default();
    let lead = lead.filter(|n| n != VOLUME && n != MEAN);
    for name in [Some(VOLUME), Some(MEAN), lead.as_deref()] {
        if let Some((name, v)) = name.and_then(|n| Some((n, features.column(n)?))) {
            tumour.values.push(v.to_vec());
            tumour.names.push(name.to_owned());
        }
    }
    let (marker_scores, shares) = match rna {
        None => (Vec::new(), Vec::new()),
        Some((rna, signature)) => (
            differences(&marker_scores(rna), &groups),
            match signature {
                Some(s) => differences(&shares(rna, s)?, &groups),
                None => Vec::new(),
            },
        ),
    };
    let mut tumour = differences(&tumour, &groups);
    for row in &mut tumour {
        match row.what.as_str() {
            VOLUME => row.what = "Tumour volume, mm³".to_owned(),
            MEAN => row.what = "Mean attenuation, HU".to_owned(),
            _ => {}
        }
    }
    Ok(Findings {
        tumour,
        patients,
        groups,
        features: names,
        tried: all,
        clinical,
        marker_scores,
        shares,
    })
}

fn differences(table: &Table, groups: &[usize]) -> Vec<Difference> {
    let each = table.names.iter().zip(&table.values).map(|(name, v)| {
        let v: Vec<Option<f64>> = v
            .iter()
            .map(|x| Some(*x).filter(|x| x.is_finite()))
            .collect();
        number(name, &v, groups)
    });
    let mut all: Vec<Difference> = each.collect();
    correct(&mut all);
    all
}

/// The recipe at `path` and its table of patients.
pub fn read(path: &Path) -> Result<(Recipe, Patients), String> {
    let text = |p: &Path| std::fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()));
    let recipe = Recipe::parse(&text(path)?).map_err(|e| format!("{}: {e}", path.display()))?;
    let table = path.with_file_name(&recipe.patients);
    let patients = Patients::parse(&text(&table)?, &recipe);
    let patients = patients.map_err(|e| format!("{}: {e}", table.display()))?;
    Ok((recipe, patients))
}
