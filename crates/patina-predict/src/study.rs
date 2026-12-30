//! A study as a file: which patients, which slides and what to predict.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use patina_core::metadata_csv::{self, Csv};

use crate::train::Learning;

/// What a study's `study.toml` says.
#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Recipe {
    pub name: String,
    /// What is asked, and of whom.
    #[serde(default)]
    pub about: String,
    /// The table of patients, beside the recipe: a row for each, named in
    /// the column `patient`.
    pub patients: String,
    /// The table of slides, beside the recipe: `slide`, `patient` and
    /// `embedding`, a file named from the table's folder.
    pub slides: String,
    /// The column of patients that says which hospital each comes from.
    #[serde(default)]
    pub hospital: Option<String>,
    pub outcome: Outcome,
    #[serde(default)]
    pub test: Option<Test>,
    #[serde(default)]
    pub split: Split,
    /// Columns of patients, such as age and sex, that a second baseline
    /// predicts the outcome from.
    #[serde(default)]
    pub clinical: Vec<String>,
    /// Which network made the embeddings, where their files don't say.
    #[serde(default)]
    pub encoder: Option<String>,
    /// Whether that network has learned from these slides itself.
    #[serde(default)]
    pub encoder_saw_slides: Option<bool>,
    /// The cut-off is the highest one that finds this share of the positive
    /// training patients.
    #[serde(default = "sensitivity")]
    pub sensitivity: f64,
    /// Known patients of the test set who set the cut-off there.
    #[serde(default)]
    pub local: Option<Local>,
    #[serde(default)]
    pub learning: Learning,
}

/// A cut-off of the test set's own. Another laboratory's stain and scanner
/// move all scores, so a few of its known patients say where the cut-off
/// belongs. They are drawn by chance and take no part in the test.
#[derive(Debug, Clone, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct Local {
    /// How many patients with the outcome.
    pub positive: usize,
}

fn sensitivity() -> f64 {
    0.9
}

/// What to predict: a column of patients, and which of its values count as
/// what. Patients with any other value are left out.
#[derive(Debug, Clone, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct Outcome {
    pub column: String,
    pub positive: Vec<String>,
    pub negative: Vec<String>,
}

/// The patients kept back for the test: those with one of `values` in
/// `column`, such as the name of a cohort or some hospitals.
#[derive(Debug, Clone, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct Test {
    pub column: String,
    pub values: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Split {
    pub folds: usize,
    /// Another number divides units of the same size another way. A few
    /// hospitals of different sizes may still end up where they were.
    pub seed: u64,
}

impl Default for Split {
    fn default() -> Self {
        Self { folds: 5, seed: 1 }
    }
}

impl Recipe {
    pub fn parse(text: &str) -> Result<Recipe, String> {
        let recipe: Recipe = toml::from_str(text).map_err(|e| e.to_string())?;
        let o = &recipe.outcome;
        if o.positive.is_empty() || o.negative.is_empty() {
            return Err("outcome: name at least one positive and one negative value".into());
        }
        if let Some(v) = o.positive.iter().find(|v| o.negative.contains(v)) {
            return Err(format!("outcome: \"{v}\" is both positive and negative"));
        }
        if recipe.split.folds < 2 {
            return Err("split: folds has to be 2 or more".into());
        }
        if recipe.test.as_ref().is_some_and(|t| t.values.is_empty()) {
            return Err("test: name at least one value".into());
        }
        if !(recipe.sensitivity > 0.0 && recipe.sensitivity <= 1.0) {
            return Err("sensitivity: a number above 0, up to 1".into());
        }
        if let Some(l) = &recipe.local {
            if recipe.test.is_none() {
                return Err("local: there is no test set to set a cut-off for".into());
            }
            let Some(fewest) = crate::local::fewest(recipe.sensitivity) else {
                return Err("local: no number of patients can promise a sensitivity of 1".into());
            };
            if l.positive < fewest {
                return Err(format!(
                    "local: to find {:.0}% of positive patients takes at least {fewest} known ones",
                    recipe.sensitivity * 100.0
                ));
            }
        }
        // The outcome would predict itself.
        if recipe.clinical.contains(&o.column) {
            return Err(format!("clinical: {} is the outcome", o.column));
        }
        recipe.learning.check()?;
        Ok(recipe)
    }
}

/// A patient who can take part: with an outcome and at least one slide.
#[derive(Debug, Clone, PartialEq)]
pub struct Patient {
    pub name: String,
    pub positive: bool,
    /// Where they were treated, if the study names hospitals.
    pub hospital: Option<String>,
    /// Kept back for the test.
    pub test: bool,
    /// Their slides: name and embedding file.
    pub slides: Vec<(String, PathBuf)>,
    /// Their values of the study's clinical columns.
    pub clinical: Vec<String>,
}

/// Those who can't take part, and why.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LeftOut {
    /// Values of the outcome that are neither positive nor negative, with
    /// their number of patients. An empty one means none was given.
    pub outcomes: BTreeMap<String, usize>,
    /// Patients with an outcome and no slide.
    pub without_slides: Vec<String>,
    /// Slides of patients who are not in the table.
    pub unknown_patients: usize,
}

/// The patients of a study, by name.
#[derive(Debug, Clone, PartialEq)]
pub struct Patients {
    pub all: Vec<Patient>,
    pub left_out: LeftOut,
}

impl Patients {
    /// Read the two tables. `folder` is where the slides' embeddings are
    /// named from.
    pub fn parse(
        recipe: &Recipe,
        patients: &str,
        slides: &str,
        folder: &Path,
    ) -> Result<Patients, String> {
        let (mut left_out, mut slides) = (LeftOut::default(), read_slides(slides, folder)?);
        let table = Named::new("patients", patients)?;
        let names = table.column("patient")?;
        let outcome = table.column(&recipe.outcome.column)?;
        let hospital = recipe.hospital.as_deref().map(|h| table.column(h));
        let hospital = hospital.transpose()?;
        let clinical: Vec<Vec<String>> = (recipe.clinical.iter())
            .map(|c| table.column(c))
            .collect::<Result<_, _>>()?;
        let test = recipe.test.as_ref();
        let test = test.map(|t| Ok::<_, String>((t, table.column(&t.column)?)));
        let test = test.transpose()?;
        if let Some((t, column)) = &test
            && let Some(v) = t.values.iter().find(|v| !column.contains(v))
        {
            return Err(format!("test: no patient has \"{v}\" as {}", t.column));
        }
        let mut seen = BTreeSet::new();
        let mut all = Vec::new();
        for (i, name) in names.iter().enumerate() {
            if name.is_empty() {
                return Err(format!("patients: row {} names no patient", i + 2));
            }
            if !seen.insert(name) {
                return Err(format!("patients: {name} is in the table twice"));
            }
            let slides = slides.remove(name);
            let positive = recipe.outcome.positive.contains(&outcome[i]);
            if !positive && !recipe.outcome.negative.contains(&outcome[i]) {
                *left_out.outcomes.entry(outcome[i].clone()).or_default() += 1;
                continue;
            }
            let Some(slides) = slides else {
                left_out.without_slides.push(name.clone());
                continue;
            };
            let hospital = hospital.as_ref().map(|h| h[i].clone());
            if hospital.as_deref() == Some("") {
                return Err(format!("patients: {name} has no hospital"));
            }
            all.push(Patient {
                name: name.clone(),
                positive,
                hospital,
                test: test.as_ref().is_some_and(|(t, c)| t.values.contains(&c[i])),
                slides,
                clinical: clinical.iter().map(|c| c[i].clone()).collect(),
            });
        }
        left_out.unknown_patients = slides.values().map(Vec::len).sum();
        left_out.without_slides.sort();
        all.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(Patients { all, left_out })
    }

    /// How many of `these` are positive, and how many negative.
    pub fn count<'a>(these: impl IntoIterator<Item = &'a Patient>) -> (usize, usize) {
        let mut n = (0, 0);
        for p in these {
            *if p.positive { &mut n.0 } else { &mut n.1 } += 1;
        }
        n
    }
}

/// Every patient's slides.
fn read_slides(
    text: &str,
    folder: &Path,
) -> Result<BTreeMap<String, Vec<(String, PathBuf)>>, String> {
    let table = Named::new("slides", text)?;
    let (slide, patient) = (table.column("slide")?, table.column("patient")?);
    let embedding = table.column("embedding")?;
    let (mut names, mut files) = (BTreeSet::new(), BTreeSet::new());
    let mut out: BTreeMap<String, Vec<_>> = BTreeMap::new();
    for ((slide, patient), file) in slide.iter().zip(&patient).zip(&embedding) {
        if slide.is_empty() {
            return Err("slides: a row names no slide".into());
        }
        if patient.is_empty() {
            return Err(format!(
                "slides: {slide} names no patient, so it can't be kept on one side"
            ));
        }
        if file.is_empty() {
            return Err(format!("slides: {slide} names no embedding"));
        }
        if !names.insert(slide) {
            return Err(format!("slides: {slide} is in the table twice"));
        }
        // The same picture under two patients could be on both sides.
        if !files.insert(file) {
            return Err(format!("slides: {file} is the embedding of two slides"));
        }
        let mine = out.entry(patient.clone()).or_default();
        mine.push((slide.clone(), folder.join(file)));
    }
    for mine in out.values_mut() {
        mine.sort();
    }
    Ok(out)
}

/// A table whose columns are asked for by name.
struct Named {
    what: &'static str,
    csv: Csv,
}

impl Named {
    fn new(what: &'static str, text: &str) -> Result<Named, String> {
        let csv = metadata_csv::parse(text).map_err(|e| format!("{what}: {e}"))?;
        Ok(Named { what, csv })
    }

    fn column(&self, name: &str) -> Result<Vec<String>, String> {
        let i = self.csv.headers.iter().position(|h| h.trim() == name);
        let i = i.ok_or_else(|| format!("{}: the table has no column {name}", self.what))?;
        let value = |r: &Vec<String>| r.get(i).map_or(String::new(), |v| v.trim().to_owned());
        Ok(self.csv.rows.iter().map(value).collect())
    }
}

/// "1 patient", "2 patients".
pub fn many(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

/// Read a study and its tables.
pub fn read(at: &Path) -> Result<(Recipe, Patients), String> {
    let text =
        |at: &Path| std::fs::read_to_string(at).map_err(|e| format!("{}: {e}", at.display()));
    let recipe = Recipe::parse(&text(at)?).map_err(|e| format!("{}: {e}", at.display()))?;
    let slides = at.with_file_name(&recipe.slides);
    let folder = slides.parent().unwrap_or(Path::new("")).to_owned();
    let patients = text(&at.with_file_name(&recipe.patients))?;
    let patients = Patients::parse(&recipe, &patients, &text(&slides)?, &folder)?;
    Ok((recipe, patients))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub const STUDY: &str = r#"
        name = "MSI"
        patients = "patients.csv"
        slides = "slides.csv"
        hospital = "site"
        [outcome]
        column = "msi"
        positive = ["MSI-H"]
        negative = ["MSS"]
        [test]
        column = "cohort"
        values = ["second"]
    "#;

    fn parsed(patients: &str, slides: &str) -> Result<Patients, String> {
        Patients::parse(&Recipe::parse(STUDY)?, patients, slides, Path::new("in"))
    }

    const SLIDES: &str = "slide,patient,embedding\nb2,B,b2.h5\na,A,a.h5\nb1,B,b1.h5\nx,X,x.h5\n";

    #[test]
    fn patients_are_read_with_their_slides_and_the_rest_is_counted() {
        let table = "patient,msi,site,cohort\nB,MSS,h1,first\nA,MSI-H,h2,second\n\
                     C,MSS,h1,first\nD,,h1,first\nE,MSI-L,h1,first\n";
        let p = parsed(table, SLIDES).unwrap();
        let names: Vec<_> = p.all.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["A", "B"]);
        assert!(p.all[0].positive && p.all[0].test && !p.all[1].positive && !p.all[1].test);
        let b = |n: &str| (n.to_owned(), Path::new("in").join(format!("{n}.h5")));
        assert_eq!(p.all[1].slides, [b("b1"), b("b2")]);
        assert_eq!(p.left_out.without_slides, ["C"]);
        assert_eq!(p.left_out.unknown_patients, 1);
        let other = [(String::new(), 1), ("MSI-L".to_owned(), 1)];
        assert_eq!(p.left_out.outcomes, BTreeMap::from(other));
    }

    #[test]
    fn what_could_put_a_patient_on_two_sides_is_refused() {
        let one = "patient,msi,site,cohort\nA,MSS,h1,second\n";
        let slides = |rows: &str| format!("slide,patient,embedding\n{rows}");
        let refused = |patients: &str, slides: &str| parsed(patients, slides).unwrap_err();
        assert!(refused(one, &slides("a,,a.h5\n")).contains("names no patient"));
        assert!(refused(one, &slides("a,A,a.h5\na,B,b.h5\n")).contains("twice"));
        assert!(refused(one, &slides("a,A,a.h5\nb,B,a.h5\n")).contains("two slides"));
        let twice = format!("{one}A,MSI-H,h2,first\n");
        assert!(refused(&twice, SLIDES).contains("twice"));
        let nowhere = "patient,msi,site,cohort\nA,MSS,,second\n";
        assert!(refused(nowhere, SLIDES).contains("no hospital"));
    }

    #[test]
    fn a_study_that_says_too_little_is_refused() {
        let refused = |from: &str, to: &str| Recipe::parse(&STUDY.replace(from, to)).unwrap_err();
        assert!(refused("\"MSS\"", "\"MSI-H\"").contains("both"));
        assert!(refused("[\"MSS\"]", "[]").contains("negative"));
        assert!(refused("\"second\"", "").contains("test"));
        assert!(refused("name", "nmae").contains("nmae"));
        let one = "patient,msi,site,cohort\nA,MSS,h1,first\n";
        assert!(parsed(one, SLIDES).unwrap_err().contains("no patient has"));
    }
}
