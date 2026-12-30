//! `patina predict`: run a study from the command line.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use patina_analysis::embed::{About, about};

use crate::lock::Locked;
use crate::split::FEWEST;
use crate::study::{Patient, Patients, Recipe, many, read};
use crate::{local, report, run};

const USAGE: &str = "Usage: patina predict check STUDY.toml
       patina predict split STUDY.toml --out DIR
       patina predict train STUDY.toml --out DIR [--again]
       patina predict test  STUDY.toml --out DIR

A study that predicts an outcome, such as a tumour's mutation, from the
embeddings of each patient's slides.

  check       read the study and say how many patients have the outcome, who
              is left out, and how the outcome is spread over the hospitals
  split       divide the patients into a test set and folds for training,
              with every patient and hospital whole on one side, and lock it
              in DIR/split.json. A study that has changed since is refused
  train       teach a model for each fold, score every training patient with
              a model that has not seen them, and write DIR/report.html and
              DIR/scores.csv. Takes minutes to hours. --again trains anew
  test        try the trained models on the test set. Every time is counted
              and shown in the report

Models run on the processor, or on the GPU that PATINA_DEVICE names in a
build that has one.

For research use only. See docs/slide-prediction.md.";

/// Run `patina predict` with its arguments (after `predict`); returns the
/// exit code.
pub fn main(args: Vec<String>) -> i32 {
    let mut words: Vec<&str> = args.iter().map(String::as_str).collect();
    let all = words.len();
    if words.first() == Some(&"train") {
        words.retain(|w| *w != "--again");
    }
    let again = words.len() < all;
    let done = match words[..] {
        ["check", at] => check(Path::new(at)),
        [what @ ("split" | "train" | "test"), at, "--out", to]
        | [what @ ("split" | "train" | "test"), "--out", to, at] => {
            let (at, to) = (Path::new(at), PathBuf::from(to));
            match what {
                "split" => split(at, &to),
                "train" => train(at, &to, again),
                _ => test(at, &to),
            }
        }
        ["--help" | "-h" | "help"] => {
            println!("{USAGE}");
            return 0;
        }
        _ => Err(USAGE.to_owned()),
    };
    match done {
        Ok(text) => {
            print!("{text}");
            0
        }
        Err(e) => {
            eprintln!("{e}");
            2
        }
    }
}

fn check(at: &Path) -> Result<String, String> {
    let (recipe, patients) = read(at)?;
    let (mut out, files) = (
        described(&recipe, &patients),
        Embeddings::of(&patients.all, recipe.encoder.as_deref()),
    );
    out += &files.text();
    // The same questions the lock asks, so that nobody is surprised by it.
    out += &match files.fit().and_then(|_| Locked::new(&recipe, &patients)) {
        Ok(locked) => folds(&locked) + "Ready to split.\n",
        Err(e) => format!("Not ready to split: {e}.\n"),
    };
    Ok(out)
}

fn split(at: &Path, to: &Path) -> Result<String, String> {
    let (recipe, patients) = read(at)?;
    Embeddings::of(&patients.all, recipe.encoder.as_deref()).fit()?;
    let (locked, new) = Locked::new(&recipe, &patients)?.keep(to)?;
    let said = match new {
        true => format!("Locked in {}.\n", to.join(crate::lock::FILE).display()),
        false => format!(
            "Locked already, on {}. Nothing has changed.\n",
            locked.locked
        ),
    };
    Ok(described(&recipe, &patients) + &folds(&locked) + &said)
}

fn train(at: &Path, to: &Path, again: bool) -> Result<String, String> {
    let (recipe, patients) = read(at)?;
    let files = Embeddings::of(&patients.all, recipe.encoder.as_deref());
    let made = files.fit()?;
    let (locked, _) = Locked::new(&recipe, &patients)?.keep(to)?;
    let say = &mut |said| eprintln!("{said}");
    let done = run::train(&recipe, &patients, &locked, made, to, again, say)?;
    let out = report::summary("Training patients", &done.scores) + &report::caution(&done);
    Ok(out + &write(&recipe, &patients, to)?)
}

fn test(at: &Path, to: &Path) -> Result<String, String> {
    let (recipe, patients) = read(at)?;
    let files = Embeddings::of(&patients.all, recipe.encoder.as_deref());
    let made = files.fit()?;
    if Locked::open(to)?.is_none() {
        return Err("this study has not been trained yet".into());
    }
    Locked::new(&recipe, &patients)?.keep(to)?;
    let look = run::test(&recipe, &patients, made, to)?;
    let mut out = report::summary("Test set", &look.scores) + &report::at_the_cut_off(&look);
    let times = run::opened(to)?.len();
    if times > 1 {
        out += &format!("Note: the test set has now been opened {times} times.\n");
    }
    Ok(out + &write(&recipe, &patients, to)?)
}

/// The report and the table of scores, from what is in `to`.
fn write(recipe: &Recipe, patients: &Patients, to: &Path) -> Result<String, String> {
    let trained = run::trained(to)?.ok_or("this study has not been trained yet")?;
    let looks = run::opened(to)?;
    let look = looks.last().filter(|l| l.times_trained == trained.times);
    let put = |name: &str, text: String| {
        let at = to.join(name);
        std::fs::write(&at, text).map_err(|e| format!("{}: {e}", at.display()))
    };
    put("scores.csv", report::table(&trained, look))?;
    put(
        "report.html",
        report::page(recipe, patients, &trained, &looks),
    )?;
    Ok(format!(
        "Written to {}.\n",
        to.join("report.html").display()
    ))
}

/// Who takes part, who doesn't, and what a reader should know.
fn described(recipe: &Recipe, patients: &Patients) -> String {
    let mut out = format!("{}\n", recipe.name);
    let side = |test: bool| patients.all.iter().filter(move |p| p.test == test);
    let count = |what: &str, test: bool| {
        let (positive, negative) = Patients::count(side(test));
        let slides: usize = side(test).map(|p| p.slides.len()).sum();
        format!(
            "{what}: {}, {positive} positive and {negative} negative, {}\n",
            many(positive + negative, "patient"),
            many(slides, "slide")
        )
    };
    out += &count("Training", false);
    if recipe.test.is_some() {
        out += &count("Test", true);
        let (positive, negative) = Patients::count(side(true));
        if let Some(l) = &recipe.local {
            let names: Vec<&str> = (side(true).filter(|p| p.positive))
                .map(|p| p.name.as_str())
                .collect();
            out += &match local::draw(&names, l.positive, recipe.split.seed) {
                Ok(known) => format!(
                    "Of these, {} positive, drawn by chance, set the cut-off and are not tested\n",
                    known.len()
                ),
                Err(e) => format!("Can't be tested: {e}\n"),
            };
        }
        if positive.min(negative) < FEWEST {
            out += &format!(
                "Note: fewer than {FEWEST} patients on one side of the test set. \
                 Its result will say little.\n"
            );
        }
    } else {
        out += "Note: no test set. A result on the training patients alone is often too good.\n";
    }
    let left = &patients.left_out;
    for (value, n) in &left.outcomes {
        out += &match value.as_str() {
            "" => format!("Left out: {} without an outcome\n", many(*n, "patient")),
            v => format!("Left out: {} with \"{v}\"\n", many(*n, "patient")),
        };
    }
    if !left.without_slides.is_empty() {
        let n = many(left.without_slides.len(), "patient");
        out += &format!("Left out: {n} without a slide\n");
    }
    if left.unknown_patients > 0 {
        let n = many(left.unknown_patients, "slide");
        out += &format!("Left out: {n} of patients who are not in the table\n");
    }
    if recipe.hospital.is_none() {
        out += "Note: no hospitals named. A model can tell hospitals apart by their stain and \
                scanner, so the result may be too good.\n";
        return out;
    }
    let mut hospitals: BTreeMap<&str, Vec<&Patient>> = BTreeMap::new();
    for p in &patients.all {
        let mine = hospitals.entry(p.hospital.as_deref().unwrap_or_default());
        mine.or_default().push(p);
    }
    out += &format!("{}:\n", many(hospitals.len(), "hospital"));
    for (name, mine) in hospitals {
        let (positive, _) = Patients::count(mine.iter().copied());
        out += &format!(
            "  {name}: {}, {positive} positive\n",
            many(mine.len(), "patient")
        );
    }
    out
}

fn folds(locked: &Locked) -> String {
    let mut out = String::new();
    for f in 1..=locked.split.folds {
        let mine = || locked.patients.iter().filter(|p| p.fold == Some(f));
        let positive = mine().filter(|p| p.positive).count();
        let n = many(mine().count(), "patient");
        out += &format!("Fold {f}: {n}, {positive} positive\n");
    }
    out
}

/// The embedding files of a study's slides.
struct Embeddings {
    found: Vec<(String, About)>,
    failed: Vec<String>,
}

impl Embeddings {
    /// `encoder` is what the study says made them, for files that don't say.
    fn of(patients: &[Patient], encoder: Option<&str>) -> Embeddings {
        let (mut found, mut failed) = (Vec::new(), Vec::new());
        for (slide, file) in patients.iter().flat_map(|p| &p.slides) {
            match about(file) {
                Ok(a) if a.tiles == 0 => failed.push(format!("{slide}: no tiles")),
                Ok(mut a) => {
                    a.encoder = a.encoder.or_else(|| encoder.map(str::to_owned));
                    found.push((slide.clone(), a));
                }
                Err(e) => failed.push(format!("{slide}: {e}")),
            }
        }
        Embeddings { found, failed }
    }

    /// Whether a model can learn from them together.
    pub fn fit(&self) -> Result<&About, String> {
        if let Some(first) = self.failed.first() {
            let n = many(self.failed.len(), "embedding");
            return Err(format!("{n} can't be used, the first of {first}"));
        }
        let Some((slide, one)) = self.found.first() else {
            return Err("no patient can take part".into());
        };
        let differs = |a: &About| {
            let known =
                |a: &Option<String>, b: &Option<String>| a.is_some() && b.is_some() && a != b;
            let size = one.pixel_size_um.zip(a.pixel_size_um);
            a.dim != one.dim
                || known(&a.encoder, &one.encoder)
                || size.is_some_and(|(x, y)| (x - y).abs() > 0.01 * x)
        };
        match self.found.iter().find(|(_, a)| differs(a)) {
            Some((other, a)) => Err(format!(
                "the embeddings were not all made the same way: {slide} by {}, and {other} by {}",
                made(one),
                made(a)
            )),
            None => Ok(one),
        }
    }

    fn text(&self) -> String {
        let tiles: usize = self.found.iter().map(|f| f.1.tiles).sum();
        let mut out = format!("Embeddings: {} slides, {tiles} tiles", self.found.len());
        if let Some((_, a)) = self.found.first() {
            out += &format!(", {}", made(a));
        }
        out += "\n";
        for f in &self.failed {
            out += &format!("Can't be used: {f}\n");
        }
        out
    }
}

fn made(a: &About) -> String {
    let encoder = a
        .encoder
        .as_deref()
        .unwrap_or("an encoder it does not name");
    let size = a
        .pixel_size_um
        .map_or(String::new(), |s| format!(" at {s} µm per pixel"));
    format!("{encoder}, {} numbers per tile{size}", a.dim)
}

#[cfg(test)]
mod tests {
    use patina_analysis::embed::Embedded;

    use super::*;

    /// A study on disk: 60 patients of 10 hospitals and a test set of 20,
    /// with an embedding each.
    fn study(dir: &Path) -> PathBuf {
        let mut patients = "patient,msi,site,cohort\n".to_owned();
        let mut slides = "slide,patient,embedding\n".to_owned();
        for i in 0..80 {
            let msi = if i % 3 == 0 { "MSI-H" } else { "MSS" };
            let (site, cohort) = match i < 60 {
                true => (format!("h{}", i % 10), "first"),
                false => ("t".to_owned(), "second"),
            };
            patients += &format!("P{i},{msi},{site},{cohort}\n");
            slides += &format!("s{i},P{i},s{i}.h5\n");
            embedding("DINOv2", 2)
                .save(&dir.join(format!("s{i}.h5")), "s", "public")
                .unwrap();
        }
        std::fs::write(dir.join("patients.csv"), patients).unwrap();
        std::fs::write(dir.join("slides.csv"), slides).unwrap();
        let at = dir.join("study.toml");
        std::fs::write(&at, crate::study::tests::STUDY).unwrap();
        at
    }

    fn embedding(encoder: &str, dim: usize) -> Embedded {
        Embedded {
            encoder: encoder.into(),
            dim,
            features: vec![0.5; dim * 3],
            coords: vec![[0, 0], [448, 0], [0, 448]],
            tile: 224,
            tile_level0: 448.0,
            pixel_size_um: 0.5,
            slide_size: [896, 896],
        }
    }

    #[test]
    fn a_study_is_checked_and_locked_from_files() {
        let dir = tempfile::tempdir().unwrap();
        let (at, out) = (study(dir.path()), dir.path().join("out"));
        let said = check(&at).unwrap();
        for line in [
            "Training: 60 patients, 20 positive and 40 negative, 60 slides",
            "Test: 20 patients, 7 positive and 13 negative, 20 slides",
            "Note: fewer than 10 patients on one side of the test set.",
            "11 hospitals:",
            "Embeddings: 80 slides, 240 tiles, DINOv2, 2 numbers per tile at 0.5 µm per pixel",
            "Ready to split.",
        ] {
            assert!(said.contains(line), "{line:?} is not in:\n{said}");
        }
        assert!(!out.exists());
        assert!(split(&at, &out).unwrap().contains("Locked in"));
        assert!(split(&at, &out).unwrap().contains("Nothing has changed"));
        let table = dir.path().join("patients.csv");
        let changed = std::fs::read_to_string(&table).unwrap();
        std::fs::write(&table, changed.replace("P0,MSI-H", "P0,MSS")).unwrap();
        assert!(split(&at, &out).unwrap_err().contains("has changed since"));
    }

    #[test]
    fn embeddings_that_do_not_belong_together_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let (at, out) = (study(dir.path()), dir.path().join("out"));
        let one = dir.path().join("s5.h5");
        embedding("UNI2-h", 2).save(&one, "s", "public").unwrap();
        assert!(split(&at, &out).unwrap_err().contains("same way"));
        std::fs::remove_file(&one).unwrap();
        assert!(
            split(&at, &out)
                .unwrap_err()
                .contains("1 embedding can't be used")
        );
        assert!(check(&at).unwrap().contains("Can't be used: s5"));
        assert!(!out.exists());
    }

    #[test]
    fn the_study_names_the_encoder_where_the_files_do_not() {
        let dir = tempfile::tempdir().unwrap();
        let at = study(dir.path());
        for file in std::fs::read_dir(dir.path()).unwrap() {
            let file = file.unwrap().path();
            if file.extension().is_some_and(|e| e == "h5") {
                // The attribute under another name.
                let mut bytes = std::fs::read(&file).unwrap();
                let place = |b: &[u8]| b.windows(8).position(|w| w == b"encoder\0");
                while let Some(i) = place(&bytes) {
                    bytes[i] = b'E';
                }
                std::fs::write(&file, bytes).unwrap();
            }
        }
        assert!(check(&at).unwrap().contains("does not name"));
        let text = std::fs::read_to_string(&at).unwrap();
        std::fs::write(&at, format!("encoder = \"uni2-h\"\n{text}")).unwrap();
        let said = check(&at).unwrap();
        assert!(said.contains(", uni2-h, 2 numbers"), "{said}");
    }
}
