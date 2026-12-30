//! Whole studies on made-up slides: one with something to find, and the same
//! one with the outcomes dealt out at random.

use std::path::{Path, PathBuf};

use patina_analysis::embed::Embedded;
use patina_predict::cli::main;
use patina_predict::report::area;
use patina_predict::run::{opened, trained};
use patina_stats::Rng;

const STUDY: &str = r#"
name = "Planted <signal>"
patients = "patients.csv"
slides = "slides.csv"
hospital = "site"
clinical = ["age", "side"]
encoder_saw_slides = false
[outcome]
column = "mutated"
positive = ["yes"]
negative = ["no"]
[test]
column = "cohort"
values = ["second"]
[learning]
rate = 0.01
rounds = 10
hidden = 24
"#;

/// 100 training patients of 10 hospitals and 60 of another cohort. Each
/// hospital's tiles are shifted its own way, as stains and scanners do. In 3
/// of a positive patient's 30 tiles, one number is high.
fn study(dir: &Path, honest: bool) -> PathBuf {
    let mut rng = Rng::new(7);
    let mut bell = || {
        let mut one = || (rng.next_u64() >> 11) as f32 / (1u64 << 53) as f32;
        (0..12).map(|_| one()).sum::<f32>() - 6.0
    };
    let mut patients = "patient,mutated,site,cohort,age,side\n".to_owned();
    let mut slides = "slide,patient,embedding\n".to_owned();
    let shifts: Vec<Vec<f32>> = (0..12).map(|_| (0..8).map(|_| bell()).collect()).collect();
    let mut said: Vec<bool> = (0..160).map(|i| i % 3 == 0).collect();
    if !honest {
        Rng::new(5).shuffle(&mut said);
    }
    for i in 0..160 {
        let (positive, test) = (i % 3 == 0, i >= 100);
        let site = if test { 10 + i % 2 } else { i % 10 };
        let mut features: Vec<f32> = Vec::new();
        for tile in 0..30 {
            let mut one: Vec<f32> = shifts[site].iter().map(|s| 0.3 * s + bell()).collect();
            if positive && tile % 10 == 0 {
                one[2] += 5.0;
            }
            features.extend(one);
        }
        let cohort = if test { "second" } else { "first" };
        let mutated = if said[i] { "yes" } else { "no" };
        let side = ["left", "right", ""][i % 7 % 3];
        patients += &format!(
            "P{i},{mutated},h{site},{cohort},{},{side}\n",
            50 + i * 7 % 30
        );
        slides += &format!("s{i},P{i},s{i}.h5\n");
        let slide = Embedded {
            encoder: "uni2-h".into(),
            dim: 8,
            features,
            coords: (0..30).map(|t| [t * 224, 0]).collect(),
            tile: 224,
            tile_level0: 224.0,
            pixel_size_um: 0.5,
            slide_size: [6720, 224],
        };
        let at = dir.join(format!("s{i}.h5"));
        slide.save(&at, "s", "public").unwrap();
    }
    std::fs::write(dir.join("patients.csv"), patients).unwrap();
    std::fs::write(dir.join("slides.csv"), slides).unwrap();
    std::fs::write(dir.join("study.toml"), STUDY).unwrap();
    dir.join("study.toml")
}

fn run(what: &str, at: &Path, out: &Path, more: &[&str]) -> i32 {
    let (at, out) = (at.to_str().unwrap(), out.to_str().unwrap());
    let words = [&[what, at, "--out", out], more].concat();
    main(words.into_iter().map(str::to_owned).collect())
}

#[test]
fn a_planted_signal_is_found_and_every_look_is_counted() {
    let dir = tempfile::tempdir().unwrap();
    let (at, out) = (study(dir.path(), true), dir.path().join("out"));
    let page = || std::fs::read_to_string(out.join("report.html")).unwrap();
    assert_eq!(
        run("test", &at, &out, &[]),
        2,
        "tested before it was trained"
    );
    assert_eq!(run("train", &at, &out, &[]), 0);
    assert!(page().contains("has not been opened"));
    let first = trained(&out).unwrap().unwrap();
    assert_eq!(first.scores.len(), 100);
    let of = |scores: &[_]| area(scores, |s| Some(s.attention)).unwrap();
    assert!(of(&first.scores).value > 0.9, "{:?}", of(&first.scores));

    // Another sensitivity moves the cut-off and keeps the models, until the
    // test set has been opened.
    let model = out.join("models-1/fold-1.safetensors");
    let made = std::fs::metadata(&model).unwrap().modified().unwrap();
    let asks =
        |share: &str| std::fs::write(&at, format!("sensitivity = {share}\n{STUDY}")).unwrap();
    asks("0.6");
    assert_eq!(run("train", &at, &out, &[]), 0);
    let moved = trained(&out).unwrap().unwrap();
    assert_eq!((moved.times, &moved.scores), (1, &first.scores));
    assert!(moved.cut_off > first.cut_off);
    assert_eq!(std::fs::metadata(&model).unwrap().modified().unwrap(), made);
    asks("0.9");
    assert_eq!(run("train", &at, &out, &[]), 0);

    assert_eq!(run("test", &at, &out, &[]), 0);
    asks("0.6");
    assert_eq!(run("train", &at, &out, &[]), 2);
    asks("0.9");
    let look = &opened(&out).unwrap()[0];
    assert_eq!(look.scores.len(), 60);
    let (net, clinical) = (
        of(&look.scores),
        area(&look.scores, |s| s.clinical).unwrap(),
    );
    let average = area(&look.scores, |s| Some(s.average)).unwrap();
    assert!(
        net.value > 0.9 && net.value > average.value,
        "{net:?} {average:?}"
    );
    assert!(net.interval.unwrap().0 > 0.5);
    assert!(clinical.interval.unwrap().0 < 0.5, "{clinical:?}");
    let said = page();
    for text in [
        "Planted &lt;signal&gt;",
        "On the test set",
        "opened once",
        "CC BY-NC-ND",
        "has not learned from these slides",
    ] {
        assert!(said.contains(text), "{text} is not in the report");
    }
    let table = std::fs::read_to_string(out.join("scores.csv")).unwrap();
    assert_eq!(table.lines().count(), 161);

    // The same models give the same scores, and the look is counted.
    assert_eq!(run("test", &at, &out, &[]), 0);
    let looks = opened(&out).unwrap();
    assert_eq!(looks.len(), 2);
    assert_eq!(looks[0].scores, looks[1].scores);
    assert!(page().contains("opened 2 times"));

    // A training that was stopped goes on with the folds that are missing,
    // and comes to the same scores.
    let models = out.join("models-1");
    let kept = |n: usize| models.join(format!("fold-{n}.json"));
    let when = |n| std::fs::metadata(kept(n)).unwrap().modified().unwrap();
    let before = when(1);
    std::fs::remove_file(out.join("training.json")).unwrap();
    std::fs::remove_file(kept(5)).unwrap();
    assert_eq!(run("train", &at, &out, &[]), 0);
    let resumed = trained(&out).unwrap().unwrap();
    assert_eq!((resumed.times, &resumed.scores), (1, &first.scores));
    assert_eq!(when(1), before);

    // Training anew has to be asked for, is counted, and gives the same.
    assert_eq!(run("train", &at, &out, &[]), 2);
    assert_eq!(run("train", &at, &out, &["--again"]), 0);
    let second = trained(&out).unwrap().unwrap();
    assert_eq!((second.times, &second.scores), (2, &first.scores));
    assert!(page().contains("Trained 2 times") && page().contains("has not been opened for this"));

    // Known patients of the test set set its cut-off and are not tested.
    let plain = std::fs::read_to_string(&at).unwrap();
    let known =
        |n: usize| std::fs::write(&at, format!("{plain}[local]\npositive = {n}\n")).unwrap();
    for too_few_or_all in [8, 20] {
        known(too_few_or_all);
        assert_eq!(run("test", &at, &out, &[]), 2);
    }
    assert_eq!(opened(&out).unwrap().len(), 2);
    known(10);
    assert_eq!(run("test", &at, &out, &[]), 0);
    let looks = opened(&out).unwrap();
    assert_eq!((looks[2].known.len(), looks[2].scores.len()), (10, 50));
    assert!(looks[2].known.iter().all(|s| s.positive));
    assert!(page().contains("10 known positive patients") && page().contains("opened 3 times"));
    let table = std::fs::read_to_string(out.join("scores.csv")).unwrap();
    assert_eq!(table.matches(",known,").count(), 10);
    std::fs::write(&at, plain).unwrap();

    // An outcome changed after the lock.
    let table = dir.path().join("patients.csv");
    let text = std::fs::read_to_string(&table).unwrap();
    std::fs::write(&table, text.replace("P0,yes", "P0,no")).unwrap();
    assert_eq!(run("test", &at, &out, &[]), 2);
    assert_eq!(opened(&out).unwrap().len(), 3);
}

#[test]
fn nothing_is_found_when_outcomes_are_dealt_at_random() {
    let dir = tempfile::tempdir().unwrap();
    let (at, out) = (study(dir.path(), false), dir.path().join("out"));
    assert_eq!(run("train", &at, &out, &[]), 0);
    assert_eq!(run("test", &at, &out, &[]), 0);
    let (train, look) = (trained(&out).unwrap().unwrap(), opened(&out).unwrap());
    // Over 20 ways to deal them out, the mean was 0.50 on the training
    // patients and 0.52 on the test set, the standard deviation 0.07 on both.
    // This allows three of those.
    for scores in [&train.scores, &look[0].scores] {
        let found = area(scores, |s| Some(s.attention)).unwrap().value;
        assert!((found - 0.5).abs() < 0.21, "{found}");
    }
}
