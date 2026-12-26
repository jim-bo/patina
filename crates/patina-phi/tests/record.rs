//! Keeping a check's result with the slide in a project.

use patina_core::NewSlide;
use patina_core::project::ProjectStore;
use patina_phi::record::{self, CANDIDATE_CLASS, REVIEW_TAG};
use patina_phi::{Counts, Finding, Fingerprint, Region, Report, Severity, Status};
use patina_project::LocalStore;
use pollster::block_on;

fn report(status: Status, regions: Vec<Region>) -> Report {
    Report {
        schema: patina_phi::REPORT_SCHEMA,
        status,
        checked_at: "2026-12-13T00:00:00Z".into(),
        format: "tiff".into(),
        rules_version: "test".into(),
        engines: Default::default(),
        file: Fingerprint::default(),
        counts: Counts::default(),
        findings: if status == Status::Flagged {
            vec![Finding {
                location: "image/overview/text[0]".into(),
                kind: "slide-writing".into(),
                severity: Severity::High,
                excerpt: Some("J**n".into()),
                rule: None,
                repeats: 1,
            }]
        } else {
            Vec::new()
        },
        regions,
        specks: Vec::new(),
    }
}

fn writing() -> Region {
    Region {
        image: "slide".into(),
        kind: "text".into(),
        bbox: [100.0, 200.0, 400.0, 260.0],
        excerpt: "J**n".into(),
    }
}

#[test]
fn flagged_slides_get_pairs_the_review_tag_and_candidate_boxes() {
    let store = LocalStore::library_in_memory("tester").unwrap();
    let p = patina_project::LIBRARY_ID.to_owned();
    let id = block_on(store.add_slide(
        &p,
        NewSlide {
            name: "a.svs".into(),
            uri: "/data/a.svs".into(),
            ..Default::default()
        },
    ))
    .unwrap();

    let r = report(Status::Flagged, vec![writing()]);
    let done = block_on(record::record(&store, &p, &id, &r)).unwrap();
    assert!(done.flagged);
    assert_eq!(done.candidates, 1);

    let slide = block_on(store.get_slide(&p, &id)).unwrap();
    assert_eq!(record::status(&slide), Some("flagged"));
    assert!(slide.tags.iter().any(|t| t == REVIEW_TAG));
    assert_eq!(record::stored_report(&slide).unwrap(), r);

    let anns = block_on(store.load_annotations(&p, &id)).unwrap();
    let feats = anns.features["features"].as_array().unwrap();
    assert_eq!(feats.len(), 1);
    let (a, class) = patina_core::geojson::from_feature(&feats[0]).unwrap();
    assert_eq!(class.unwrap().name, CANDIDATE_CLASS);
    assert!(matches!(
        a.shape,
        patina_core::Shape::Rectangle { x, y, w, h } if (x, y, w, h) == (100.0, 200.0, 300.0, 60.0)
    ));

    // A reviewer reclassifies the box; checking again keeps theirs and
    // replaces only the check's own candidates.
    let mut kept = feats[0].clone();
    kept["properties"]["classification"]["name"] = "Redact".into();
    let mut again = feats[0].clone();
    again["id"] = "phi-old".into();
    block_on(store.save_annotations(
        &p,
        &id,
        serde_json::json!({"type": "FeatureCollection", "features": [kept, again]}),
        anns.revision,
    ))
    .unwrap();
    let clean = report(Status::NoFindings, Vec::new());
    let done = block_on(record::record(&store, &p, &id, &clean)).unwrap();
    assert!(!done.flagged && done.annotations_changed);
    let feats = block_on(store.load_annotations(&p, &id)).unwrap().features["features"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(feats.len(), 1);
    assert_eq!(
        feats[0]["properties"]["classification"]["name"].as_str(),
        Some("Redact")
    );
    let slide = block_on(store.get_slide(&p, &id)).unwrap();
    assert_eq!(record::status(&slide), Some("no_findings"));
    // A clean check leaves the tag: a person may have added it.
    assert!(slide.tags.iter().any(|t| t == REVIEW_TAG));
}

/// N23: QC adds Tissue annotations, and now says how many it added and
/// how many from an earlier run it replaced.
#[test]
fn qc_says_what_it_did_to_the_annotations() {
    use patina_phi::qc::{QcReport, Recorded, record};
    let store = LocalStore::library_in_memory("tester").unwrap();
    let p = patina_project::LIBRARY_ID.to_owned();
    let id = block_on(store.add_slide(
        &p,
        NewSlide {
            name: "a.svs".into(),
            uri: "/data/a.svs".into(),
            ..Default::default()
        },
    ))
    .unwrap();
    let square = |x: f64| vec![vec![[x, 0.0], [x + 50.0, 0.0], [x + 50.0, 50.0], [x, 50.0]]];
    let mut r = QcReport {
        tissue: vec![square(0.0), square(100.0), square(200.0)],
        stain: "#d096be".into(),
        ..Default::default()
    };
    let first = block_on(record(&store, &p, &id, &r)).unwrap();
    assert_eq!(
        first,
        Recorded {
            removed: 0,
            added: 3
        }
    );
    r.tissue.pop();
    let again = block_on(record(&store, &p, &id, &r)).unwrap();
    assert_eq!(
        again,
        Recorded {
            removed: 3,
            added: 2
        }
    );
}

/// #586: with no pixel size stated there is no area in mm² to give, and a
/// gate on the area does not pass, so the slide goes to a person.
#[test]
fn qc_gives_no_area_without_a_pixel_size() {
    use patina_core::workflow::Condition;
    use patina_phi::qc::{Options, check_path, pairs};
    let dir = tempfile::tempdir().unwrap();
    let area = |mpp: f64| {
        let path = dir.path().join(format!("{mpp}.svs"));
        patina_phi::synth::tissue_slide(&path, 2048, 900.0, true, mpp).unwrap();
        let r = check_path(&path, &Options::default()).unwrap();
        assert_eq!(r.tissue.len(), 1, "{r:?}");
        let of = |key: &str| pairs(&r).into_iter().find(|(k, _)| k == key).unwrap().1;
        assert_eq!(
            of("QC tissue mm2").parse::<f64>().is_ok(),
            of("QC usable mm2").parse::<f64>().is_ok()
        );
        (of("QC tissue mm2"), r.tissue_text())
    };
    let gate = Condition::parse("metrics.tissue_mm2 >= settings.min").unwrap();
    let passes = |tissue: String| {
        gate.eval(&|r| {
            Some(match r {
                "settings.min" => serde_json::json!(0.0),
                _ => serde_json::json!(tissue),
            })
        })
    };
    let (known, says) = area(1.0);
    assert!(says.contains("mm² of tissue") && passes(known), "{says}");
    let (unknown, says) = area(0.0);
    assert_eq!(unknown, "no pixel size");
    assert!(!says.contains("mm²") && !passes(unknown), "{says}");
}
