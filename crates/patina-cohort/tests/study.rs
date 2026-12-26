//! A study from its files to its report, on made-up patients.

use std::path::Path;

use patina_cohort::recipe::{Kept, Patients, Recipe, feature_names, read, study};
use patina_cohort::report::{Counts, page};
use patina_cohort::study::{Scale, Table, by_risk, category, short};
use patina_radiomics::Settings;

const RECIPE: &str = r#"
name = "Made <up>"
about = "Forty patients"
patients = "patients.csv"
compare = ["age", "stage"]
[grouping]
features = ["texture", "contrast"]
"#;

/// Forty patients: the even ones have high texture and contrast, die early
/// and have a late stage. Volume says nothing.
fn made() -> (Recipe, Patients, Table) {
    let recipe = Recipe::parse(RECIPE).unwrap();
    let mut csv = "patient,scan,outline,days,died,age,stage\n".to_owned();
    let mut table = Table {
        names: ["shape_volume", "texture", "contrast"]
            .map(String::from)
            .to_vec(),
        values: vec![Vec::new(); 3],
    };
    for p in 0..40 {
        let ill = p % 2 == 0;
        let wobble = f64::from(p * 7 % 10) / 10.0;
        let days = if ill { 200 + 10 * p } else { 1500 + p };
        let died = u8::from(ill || p % 5 == 0);
        let stage = if ill { "IV" } else { "I" };
        csv += &format!("P{p},ct,seg,{days},{died},{},{stage}\n", 60 + p % 7);
        table.values[0].push(f64::from(1000 + p * 13 % 40));
        table.values[1].push(wobble + if ill { 5.0 } else { 0.0 });
        table.values[2].push(1.0 - wobble + if ill { 4.0 } else { 0.0 });
    }
    let patients = Patients::parse(&csv, &recipe).unwrap();
    (recipe, patients, table)
}

#[test]
fn groups_that_are_there_are_found_and_reported() {
    let (recipe, patients, table) = made();
    let found = study(&recipe, patients, &table, None).unwrap();
    let planted: Vec<usize> = (0..40).map(|p| usize::from(p % 2 == 0)).collect();
    assert_eq!(found.groups, planted);
    assert!(found.tried[0].p.unwrap() < 1e-6);
    let by_volume = found.tried.last().unwrap();
    assert!(by_volume.p.unwrap() > 0.05, "{by_volume:?}");
    let stage = &found.clinical[1];
    assert_eq!(
        (stage.low.as_str(), stage.high.as_str()),
        ("I 20, IV 0", "I 0, IV 20")
    );
    assert!(stage.q.unwrap() >= stage.p.unwrap());

    let counts = Counts {
        failed: vec![("P99".into(), "no <scan>".into())],
        ..Counts::default()
    };
    let html = page(&recipe, &counts, &found);
    assert!(html.contains("Made &lt;up&gt;") && html.contains("P99 left out: no &lt;scan&gt;."));
    assert!(!html.contains("<up>") && !html.contains("NaN"));
}

#[test]
fn a_table_that_cannot_be_right_is_refused() {
    let recipe = Recipe::parse(RECIPE).unwrap();
    let head = "patient,scan,outline,days,died,age,stage\n";
    for (rows, says) in [
        ("A,s,o,5,0,1,I\nA,s,o,5,0,1,I\n", "A is in the table twice"),
        ("A,s,o,-3,0,1,I\n", "not a number of days"),
        ("A,s,o,3,yes,1,I\n", "not 0 or 1"),
    ] {
        let e = Patients::parse(&format!("{head}{rows}"), &recipe).unwrap_err();
        assert!(e.contains(says), "{e}");
    }
    let e = Patients::parse("patient,scan\nA,s\n", &recipe).unwrap_err();
    assert!(e.contains("no column outline"), "{e}");
    let (recipe, patients, mut table) = made();
    table.names[1] = "other".into();
    let e = study(&recipe, patients, &table, None).unwrap_err();
    assert!(e.contains("no feature is called texture"), "{e}");
}

#[test]
fn features_are_kept_only_for_the_same_set() {
    let names = ["a", "b"].map(String::from).to_vec();
    let mut kept = Kept {
        names: names.clone(),
        ..Kept::default()
    };
    let row = ("ct, one seg".to_owned(), 2, vec![0.1 + 0.2, -1e-9]);
    kept.rows.insert("P1".into(), row);
    assert_eq!(Kept::parse(&kept.text(), &names), Some(kept.clone()));
    assert_eq!(Kept::parse(&kept.text(), &names[..1]), None);
}

#[test]
fn risk_is_deaths_over_time_followed() {
    // One death in each, but group 0 was followed for less time.
    let followed = [(10.0, true), (10.0, false), (500.0, true), (500.0, false)];
    assert_eq!(by_risk(&[0, 0, 1, 1], &followed), [1, 1, 0, 0]);
}

#[test]
fn numbers_read_well() {
    assert_eq!(
        [0.012_345, 12.345, 12_345.6, 0.0].map(short),
        ["0.0123", "12.3", "12346", "0.00"]
    );
    let unknown = category("grade", &["", "G1"], &[0, 1]);
    assert_eq!(unknown.low, "G1 0");
}

/// The studies that come with Patina.
#[test]
fn the_lung_study_is_whole() {
    let at = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../cohorts/lung-ct-immune/study.toml");
    let (recipe, patients) = read(&at).unwrap();
    assert_eq!(patients.cases.len(), 144);
    assert_eq!(patients.followed.iter().filter(|f| f.1).count(), 51);
    assert!(patients.cases.iter().all(|c| c.scan.starts_with("idc:")));
    assert_eq!(recipe.grouping.scale, Scale::OnlyNegative);
    let known = feature_names(&Settings::lung_ct());
    assert_eq!(recipe.grouping.features.len(), 50);
    for f in &recipe.grouping.features {
        assert!(known.contains(f), "{f}");
    }
}
