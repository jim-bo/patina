//! The local project store against the Phase 3 gate.

use std::path::PathBuf;
use std::time::Instant;

use patina_core::metadata_csv;
use patina_core::project::{
    DisplaySettings, KvCondition, NewSlide, Op, ProjectStore, Scope, SlideFilter, SlideQuery,
    SlideUpdate,
};
use patina_core::{ChannelDisplay, DisplayAdjust, PatinaError};
use patina_project::{LocalStore, qupath};
use pollster::block_on;

fn temp_dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "patina-project-{name}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn add(store: &LocalStore, p: &String, name: &str) -> String {
    block_on(store.add_slide(
        p,
        NewSlide {
            name: name.into(),
            uri: format!("/data/{name}.svs"),
            ..Default::default()
        },
    ))
    .unwrap()
}

#[test]
fn gate_100_slides_csv_tag_and_filter_fast() {
    let dir = temp_dir("gate");
    let store = LocalStore::create(dir.join("gate.patina"), "Gate", "tester").unwrap();
    let p = store.id().to_owned();
    let ids: Vec<String> = (0..100)
        .map(|i| add(&store, &p, &format!("case-{i:03}")))
        .collect();

    let mut csv = String::from("file,age,grade,site\n");
    for i in 0..100 {
        csv += &format!(
            "case-{i:03}.svs,{},{},{}\n",
            30 + i % 50,
            i % 3 + 1,
            ["lung", "colon"][i % 2]
        );
    }
    let started = Instant::now();
    let plan = block_on(metadata_csv::import(
        &store,
        &p,
        "clinical.csv",
        &csv,
        None,
        false,
    ))
    .unwrap();
    assert_eq!(plan.matched.len(), 100);
    assert!(plan.unmatched_rows.is_empty());

    block_on(store.tag_slides(&p, &ids[..20], &["review".into()], &[])).unwrap();

    let query = SlideQuery {
        filter: SlideFilter {
            tags: vec!["review".into()],
            metadata: vec![KvCondition {
                key: "age".into(),
                op: Op::Gt,
                value: "40".into(),
            }],
            ..Default::default()
        },
        sort_by: Some("age".into()),
        descending: true,
    };
    let hits = block_on(store.query_slides(&p, &query)).unwrap();
    let elapsed = started.elapsed();
    eprintln!("gate: import + tag + filter took {elapsed:?}");
    // Slides 0-19 have ages 30-49; 11-19 are over 40.
    assert_eq!(hits.len(), 9);
    assert_eq!(hits[0].value("age"), Some("49"));
    assert!(
        elapsed.as_millis() < 200,
        "import + tag + filter took {elapsed:?}"
    );

    // Numeric, not text, comparison: "9" < "10".
    let small = block_on(store.query_slides(
        &p,
        &SlideQuery {
            filter: SlideFilter {
                metadata: vec![KvCondition {
                    key: "grade".into(),
                    op: Op::Le,
                    value: "1".into(),
                }],
                ..Default::default()
            },
            ..Default::default()
        },
    ))
    .unwrap();
    assert_eq!(small.len(), 34);

    // Re-import replaces the earlier import's pairs, not the person's.
    block_on(store.set_metadata(&p, &ids[..1], "user", &[("age".into(), "99".into())])).unwrap();
    block_on(metadata_csv::import(
        &store,
        &p,
        "clinical.csv",
        "file,stage\ncase-000.svs,II\n",
        None,
        false,
    ))
    .unwrap();
    let s = block_on(store.get_slide(&p, &ids[0])).unwrap();
    assert_eq!(s.value("age"), Some("99"));
    assert_eq!(s.value("stage"), Some("II"));
    assert_eq!(s.value("grade"), None);
    let s1 = block_on(store.get_slide(&p, &ids[1])).unwrap();
    assert!(s1.metadata.is_empty());
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn deleting_a_dataset_keeps_every_slide() {
    let dir = temp_dir("datasets");
    let slide_file = dir.join("original.svs");
    std::fs::write(&slide_file, b"not really a slide").unwrap();
    let store = LocalStore::create(dir.join("p.patina"), "P", "tester").unwrap();
    let p = store.id().to_owned();
    let a = block_on(store.add_slide(
        &p,
        NewSlide {
            uri: slide_file.to_string_lossy().into_owned(),
            ..Default::default()
        },
    ))
    .unwrap();
    let b = add(&store, &p, "b");
    let tumour = block_on(store.create_dataset(&p, "Tumour", "")).unwrap();
    let train = block_on(store.create_dataset(&p, "Training", "")).unwrap();
    assert_eq!(
        block_on(store.link_slides(&p, &tumour.id, &[a.clone(), b.clone()])).unwrap(),
        2
    );
    assert_eq!(
        block_on(store.link_slides(&p, &train.id, std::slice::from_ref(&a))).unwrap(),
        1
    );
    // Linking twice is a no-op.
    assert_eq!(
        block_on(store.link_slides(&p, &train.id, std::slice::from_ref(&a))).unwrap(),
        0
    );

    block_on(store.delete_dataset(&p, &tumour.id)).unwrap();
    let all = block_on(store.query_slides(&p, &SlideQuery::default())).unwrap();
    assert_eq!(all.len(), 2);
    let unsorted = block_on(store.query_slides(
        &p,
        &SlideQuery {
            filter: SlideFilter {
                scope: Scope::Unsorted,
                ..Default::default()
            },
            ..Default::default()
        },
    ))
    .unwrap();
    assert_eq!(unsorted.len(), 1);
    assert_eq!(unsorted[0].id, b);
    assert_eq!(
        block_on(store.get_slide(&p, &a)).unwrap().datasets,
        std::slice::from_ref(&train.id)
    );
    assert!(slide_file.exists());
    // Removing a slide never touches the file either, and keeps a copy of
    // its annotations in the trash.
    block_on(store.save_annotations(
        &p,
        &a,
        serde_json::json!({"type": "FeatureCollection", "features": [{"type": "Feature",
            "geometry": {"type": "Point", "coordinates": [1, 2]},
            "properties": {"classification": {"name": "Tumor", "color": [200, 0, 0]}}}]}),
        0,
    ))
    .unwrap();
    assert_eq!(
        block_on(store.remove_slides(&p, std::slice::from_ref(&a))).unwrap(),
        1
    );
    assert!(slide_file.exists());
    let trash = block_on(store.list_trash(&p)).unwrap();
    assert_eq!(trash.len(), 2);
    assert_eq!(trash[1].kind, "slide");
    assert_eq!(
        trash[1].payload["annotations"]["features"]["features"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn everything_survives_closing_and_reopening() {
    let dir = temp_dir("reopen");
    let path = dir.join("p.patina");
    let (p, id) = {
        let store = LocalStore::create(&path, "Reopen", "tester").unwrap();
        let p = store.id().to_owned();
        let inside = dir.join("slides/one.svs").to_string_lossy().into_owned();
        let id = block_on(store.add_slide(
            &p,
            NewSlide {
                uri: inside,
                pixel_size: Some([0.5, 0.5]),
                channel_names: vec!["DAPI".into(), "CD8".into()],
                ..Default::default()
            },
        ))
        .unwrap();
        block_on(store.tag_slides(&p, std::slice::from_ref(&id), &["done".into()], &[])).unwrap();
        block_on(store.update_slide(
            &p,
            &id,
            SlideUpdate {
                description: Some("first".into()),
                pixel_size: Some(Some([0.25, 0.25])),
                ..Default::default()
            },
        ))
        .unwrap();
        let settings = DisplaySettings {
            adjust: DisplayAdjust {
                brightness: 0.1,
                ..DisplayAdjust::IDENTITY
            },
            channels: vec![
                ChannelDisplay {
                    color: [0, 0, 255],
                    min: 0.0,
                    max: 1000.0,
                    gamma: 1.0,
                    visible: true,
                };
                2
            ],
            views: vec![patina_core::ChannelView {
                name: "Immune 1".into(),
                channels: vec![patina_core::ViewChannel {
                    marker: "CD3e".into(),
                    color: [0, 0, 255],
                }],
                source: "https://example.test/story".into(),
                ..Default::default()
            }],
        };
        block_on(store.save_display(&p, std::slice::from_ref(&id), Some(&settings))).unwrap();
        block_on(store.save_annotations(
            &p,
            &id,
            serde_json::json!({"type": "FeatureCollection", "features": []}),
            0,
        ))
        .unwrap();
        (p, id)
    };
    // Move the project and its slides folder together.
    let moved = temp_dir("reopen-moved");
    std::fs::rename(&path, moved.join("p.patina")).unwrap();
    let store = LocalStore::open(moved.join("p.patina"), "tester").unwrap();
    assert_eq!(store.id(), p);
    let s = block_on(store.get_slide(&p, &id)).unwrap();
    assert_eq!(s.uri, moved.join("slides/one.svs").to_string_lossy());
    assert_eq!(s.name, "one.svs");
    assert_eq!(s.description, "first");
    assert_eq!(s.pixel_size, Some([0.25, 0.25]));
    assert!(s.pixel_size_overridden);
    assert_eq!(s.channel_names, ["DAPI", "CD8"]);
    assert_eq!(s.tags, ["done"]);
    assert_eq!(s.details.created_by, "tester");
    assert!(!s.details.created_at.is_empty());
    let d = block_on(store.load_display(&p, &id)).unwrap().unwrap();
    assert_eq!(d.adjust.brightness, 0.1);
    assert_eq!(d.views[0].name, "Immune 1");
    assert_eq!(
        block_on(store.load_annotations(&p, &id)).unwrap().revision,
        1
    );
    // A stale save is a conflict.
    let err = block_on(store.save_annotations(&p, &id, serde_json::json!({}), 0)).unwrap_err();
    assert!(matches!(
        err,
        PatinaError::Conflict {
            expected: 0,
            actual: 1
        }
    ));
    // Reset the pixel size to the file's value.
    let s = block_on(store.update_slide(
        &p,
        &id,
        SlideUpdate {
            pixel_size: Some(None),
            ..Default::default()
        },
    ))
    .unwrap();
    assert_eq!(s.pixel_size, Some([0.5, 0.5]));
    assert!(!s.pixel_size_overridden);
    std::fs::remove_dir_all(dir).ok();
    std::fs::remove_dir_all(moved).ok();
}

#[test]
fn relinks_moved_files_by_prefix() {
    let store = LocalStore::in_memory("R", "tester").unwrap();
    let p = store.id().to_owned();
    let a = add(&store, &p, "a");
    add(&store, &p, "b");
    block_on(store.add_slide(
        &p,
        NewSlide {
            uri: "/elsewhere/c.svs".into(),
            ..Default::default()
        },
    ))
    .unwrap();
    assert_eq!(
        block_on(store.relink(&p, "/data/", "/mnt/nas/")).unwrap(),
        2
    );
    assert_eq!(
        block_on(store.get_slide(&p, &a)).unwrap().uri,
        "/mnt/nas/a.svs"
    );
}

#[test]
fn tags_are_project_wide_and_case_insensitive() {
    let store = LocalStore::in_memory("T", "tester").unwrap();
    let p = store.id().to_owned();
    let a = add(&store, &p, "a");
    let b = add(&store, &p, "b");
    block_on(store.tag_slides(&p, &[a.clone(), b.clone()], &["Tumour".into()], &[])).unwrap();
    block_on(store.tag_slides(
        &p,
        std::slice::from_ref(&b),
        &["tumour".into(), "QC".into()],
        &[],
    ))
    .unwrap();
    let tags = block_on(store.list_tags(&p)).unwrap();
    assert_eq!(tags.len(), 2);
    assert_eq!(tags[0].name, "QC");
    assert_eq!(tags[1].slide_count, 2);
    block_on(store.tag_slides(&p, std::slice::from_ref(&a), &[], &["TUMOUR".into()])).unwrap();
    assert!(block_on(store.get_slide(&p, &a)).unwrap().tags.is_empty());
    block_on(store.update_tag(&p, "QC", None, None, Some(Some("ff8800".into())))).unwrap();
    block_on(store.delete_tag(&p, "qc")).unwrap();
    assert_eq!(block_on(store.get_slide(&p, &b)).unwrap().tags, ["Tumour"]);
    assert!(block_on(store.delete_tag(&p, "nope")).is_err());
}

#[test]
fn imports_a_qupath_project() {
    let dir = temp_dir("qupath");
    let qp = dir.join("My QuPath project");
    std::fs::create_dir_all(qp.join("images")).unwrap();
    std::fs::write(qp.join("images/a b.svs"), b"x").unwrap();
    // Saved by QuPath at another location; the image was inside it.
    let qpproj = r#"{
      "version": "0.5.1",
      "createTimestamp": 1700000000000,
      "modifyTimestamp": 1700000000000,
      "uri": "file:/Users/someone/My%20QuPath%20project/project.qpproj",
      "lastID": 2,
      "images": [
        {
          "serverBuilder": {
            "builderType": "uri",
            "providerClassName": "qupath.lib.images.servers.openslide.OpenslideServerBuilder",
            "uri": "file:/Users/someone/My%20QuPath%20project/images/a%20b.svs",
            "args": []
          },
          "entryID": 1,
          "randomizedName": "1f0c4c55-0b8f-4d43-9b8a-1f2f7bfe0a11",
          "imageName": "a b.svs",
          "description": "first case",
          "metadata": {"Patient": "P-01", "Age": "64"},
          "tags": ["Tumour"]
        },
        {
          "serverBuilder": {
            "builderType": "rotated",
            "rotation": "ROTATE_180",
            "builder": {
              "builderType": "uri",
              "providerClassName": "qupath.lib.images.servers.bioformats.BioFormatsServerBuilder",
              "uri": "file:/nowhere/multi.czi",
              "args": ["--series", "1"]
            }
          },
          "entryID": 2,
          "imageName": "multi.czi - Scene #2",
          "metadata": {"Patient": "P-02"}
        }
      ]
    }"#;
    std::fs::write(qp.join("project.qpproj"), qpproj).unwrap();

    let store = LocalStore::in_memory("Imported", "tester").unwrap();
    let p = store.id().to_owned();
    let report = block_on(qupath::import(&store, &p, &qp)).unwrap();
    assert_eq!(report.project_name, "My QuPath project");
    assert_eq!(report.added, 2);
    assert_eq!(report.missing, ["multi.czi - Scene #2"]);

    let slides = block_on(store.query_slides(&p, &SlideQuery::default())).unwrap();
    assert_eq!(slides[0].name, "a b.svs");
    assert_eq!(slides[0].uri, qp.join("images/a b.svs").to_string_lossy());
    assert_eq!(slides[0].description, "first case");
    assert_eq!(slides[0].value("Age"), Some("64"));
    assert_eq!(slides[0].metadata[0].source, "import:qupath");
    assert_eq!(slides[0].tags, ["Tumour"]);
    assert_eq!(slides[1].series, Some(1));
    assert_eq!(slides[1].uri, "/nowhere/multi.czi");
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn detections_survive_reopening_and_go_with_their_slide() {
    use patina_core::{Detection, Detections};
    let dir = temp_dir("detections");
    let path = dir.join("p.patina");
    let mut d = Detections::new();
    d.append(
        &["Area".to_owned()],
        vec![(
            Detection {
                nucleus: vec![[0.0, 0.0], [4.0, 0.0], [4.0, 4.0]],
                ..Default::default()
            },
            vec![8.0],
        )],
    );
    let (p, id) = {
        let store = LocalStore::create(&path, "Det", "tester").unwrap();
        let p = store.id().to_owned();
        let id = add(&store, &p, "one");
        assert_eq!(block_on(store.load_detections(&p, &id)).unwrap(), None);
        block_on(store.save_detections(&p, &id, Some(d.encode()))).unwrap();
        (p, id)
    };
    let store = LocalStore::open(&path, "tester").unwrap();
    let bytes = block_on(store.load_detections(&p, &id)).unwrap().unwrap();
    let back = Detections::decode(&bytes).unwrap();
    assert_eq!(back.items(), d.items());
    block_on(store.save_detections(&p, &id, None)).unwrap();
    assert_eq!(block_on(store.load_detections(&p, &id)).unwrap(), None);
}

#[test]
fn registrations_round_trip_revise_and_follow_slide_deletion() {
    use patina_core::CheckPoints;
    use patina_core::Transform;
    use patina_core::project::RegistrationRecord;
    use patina_core::transform::{PointPair, similarity};

    let dir = temp_dir("registration");
    let path = dir.join("reg.patina");
    let store = LocalStore::create(&path, "Reg", "tester").unwrap();
    let p = store.id().to_owned();
    let he = add(&store, &p, "he");
    let cd8 = add(&store, &p, "cd8");
    let rec = RegistrationRecord {
        id: String::new(),
        fixed: he.clone(),
        moving: cd8.clone(),
        transform: Transform::affine(similarity(1.0, 0.1, 5.0, 6.0)),
        method: "landmarks".into(),
        landmarks: vec![PointPair {
            moving: [1.0, 2.0],
            fixed: [3.0, 4.0],
        }],
        error_um: Some(1.5),
        error_p90_um: None,
        details: serde_json::json!({"note": "test"}),
        revision: 0,
        created_by: String::new(),
        created_at: String::new(),
        updated_at: String::new(),
    };
    let saved = block_on(store.save_registration(&p, &rec)).unwrap();
    assert!(!saved.id.is_empty());
    assert_eq!(saved.revision, 1);
    assert_eq!(saved.created_by, "tester");

    let mut edit = saved.clone();
    edit.method = "affine".into();
    let again = block_on(store.save_registration(&p, &edit)).unwrap();
    assert_eq!((again.id.as_str(), again.revision), (saved.id.as_str(), 2));

    // Survives reopening the file.
    drop(store);
    let store = LocalStore::open(&path, "tester").unwrap();
    let all = block_on(store.list_registrations(&p)).unwrap();
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].transform, rec.transform);
    assert_eq!(all[0].landmarks, rec.landmarks);
    assert_eq!(all[0].method, "affine");

    // Check points belong to the pair, one set whichever way round.
    let check = |fixed: &str, moving: &str, n: usize| CheckPoints {
        fixed: fixed.into(),
        moving: moving.into(),
        points: vec![rec.landmarks[0]; n],
    };
    for (c, sets) in [
        (check(&he, &cd8, 2), 1),
        (check(&cd8, &he, 3), 1),
        (check(&he, &cd8, 0), 0),
        (check(&he, &cd8, 1), 1),
    ] {
        block_on(store.save_check_points(&p, &c)).unwrap();
        let all = block_on(store.list_check_points(&p)).unwrap();
        assert_eq!(all.len(), sets);
        assert!(all.first().is_none_or(|a| *a == c));
    }
    assert!(block_on(store.save_check_points(&p, &check(&he, "999", 1))).is_err());

    // Removing a slide removes its registrations and check points.
    block_on(store.remove_slides(&p, std::slice::from_ref(&cd8))).unwrap();
    assert!(block_on(store.list_registrations(&p)).unwrap().is_empty());
    assert!(block_on(store.list_check_points(&p)).unwrap().is_empty());
}

#[test]
fn phi_status_follows_the_rules_and_the_check() {
    let store = LocalStore::in_memory("PHI", "tester").unwrap();
    let p = store.id().to_owned();
    let a = add(&store, &p, "a");
    let b = add(&store, &p, "b");
    let state = |id: &str| {
        block_on(store.phi_states(&p))
            .unwrap()
            .into_iter()
            .find(|s| s.slide == id)
            .unwrap()
    };
    assert_eq!(state(&a).phi, "unknown");
    // A person (or agent) may tighten; nobody may clear by hand.
    assert_eq!(
        block_on(store.set_phi(&p, std::slice::from_ref(&a), "flagged", "name on label")).unwrap(),
        1
    );
    assert_eq!(state(&a).phi, "flagged");
    assert_eq!(state(&a).set_by.as_deref(), Some("tester"));
    assert!(matches!(
        block_on(store.set_phi(&p, std::slice::from_ref(&a), "deidentified", "")),
        Err(PatinaError::Forbidden(_))
    ));
    assert!(block_on(store.set_phi(&p, std::slice::from_ref(&a), "no_findings", "")).is_err());
    // The check sets flagged or no_findings, keeping a person's contains_phi.
    block_on(store.record_phi_check(&p, &b, false)).unwrap();
    assert_eq!(state(&b).phi, "no_findings");
    assert_eq!(state(&b).set_by.as_deref(), Some("phi-check"));
    block_on(store.set_phi(&p, std::slice::from_ref(&b), "contains_phi", "")).unwrap();
    block_on(store.record_phi_check(&p, &b, false)).unwrap();
    assert_eq!(state(&b).phi, "contains_phi");
}

#[test]
fn register_adds_cases_datasets_and_tags_and_is_safe_to_retry() {
    use patina_core::setup::{CASE_KEY, RegisterEntry, RegisterRequest, register};
    let store = LocalStore::in_memory("Study", "tester").unwrap();
    let p = store.id().to_owned();
    let entry = |path: &str, case: &str| RegisterEntry {
        path: path.into(),
        case: Some(case.into()),
        ..Default::default()
    };
    let req = RegisterRequest {
        slides: vec![
            entry("/data/c1-a.svs", "C1"),
            entry("/data/c1-b.svs", "C1"),
            entry("/data/broken.svs", "C2"),
        ],
        dataset: Some("Cohort".into()),
        tags: vec!["needs-review".into()],
        source: None,
        phi_check: None,
    };
    let open = |e: RegisterEntry| async move {
        if e.path.contains("broken") {
            Err("cannot open".to_owned())
        } else {
            Ok(NewSlide::default())
        }
    };
    let r = block_on(register(&store, &p, &req, open)).unwrap();
    assert_eq!((r.added, r.existing, r.failed), (2, 0, 1));
    assert!(r.dataset_created);
    assert_eq!(r.dataset.as_ref().unwrap().slide_count, 2);
    let slides = block_on(store.query_slides(&p, &SlideQuery::default())).unwrap();
    let one = slides.iter().find(|s| s.name == "c1-a.svs").unwrap();
    assert!(
        one.metadata
            .iter()
            .any(|kv| kv.key == CASE_KEY && kv.value == "C1")
    );
    assert!(one.tags.iter().any(|t| t == "needs-review"));
    // Again: nothing added twice, the dataset is found by name.
    let r = block_on(register(&store, &p, &req, open)).unwrap();
    assert_eq!((r.added, r.existing, r.failed), (0, 2, 1));
    assert!(!r.dataset_created);
}

/// Slides registered from a public dataset's catalog are marked
/// public_source unless a PHI check is asked for; files that are not URLs
/// never are, and a status already set is kept.
#[test]
fn catalog_slides_start_public_source() {
    use patina_core::setup::{RegisterEntry, RegisterRequest, register};
    let store = LocalStore::in_memory("Public", "tester").unwrap();
    let p = store.id().to_owned();
    let entry = |path: &str| RegisterEntry {
        path: path.into(),
        ..Default::default()
    };
    let open = |_e: RegisterEntry| async move { Ok(NewSlide::default()) };
    let mut req = RegisterRequest {
        slides: vec![
            entry("s3://tcga-2-open/a/TCGA-1.svs"),
            entry("/data/local.svs"),
        ],
        source: Some("catalog:tcga-uvm".into()),
        ..Default::default()
    };
    let r = block_on(register(&store, &p, &req, open)).unwrap();
    assert!(r.slides[0].public_source);
    assert!(!r.slides[1].public_source, "a local file is not public");
    let phi = |store: &LocalStore| {
        let mut v: Vec<(String, String)> = block_on(store.phi_states(&p))
            .unwrap()
            .into_iter()
            .map(|s| (s.name, s.phi))
            .collect();
        v.sort();
        v
    };
    assert_eq!(
        phi(&store),
        vec![
            ("TCGA-1.svs".to_owned(), "public_source".to_owned()),
            ("local.svs".to_owned(), "unknown".to_owned()),
        ]
    );
    // Asked to check: left unknown for the check.
    req.slides = vec![entry("s3://tcga-2-open/b/TCGA-2.svs")];
    req.phi_check = Some(true);
    let r = block_on(register(&store, &p, &req, open)).unwrap();
    assert!(!r.slides[0].public_source);
    assert!(phi(&store).contains(&("TCGA-2.svs".to_owned(), "unknown".to_owned())));
    // Nobody sets it by hand.
    let id = r.slides[0].id.clone().unwrap();
    assert!(block_on(store.set_phi(&p, &[id], "public_source", "")).is_err());
}

#[test]
fn prediction_layers_roundtrip_and_survive_reopen() {
    use patina_core::prediction::{
        ColorMap, PredictionData, PredictionDisplay, PredictionLayer, PredictionMap,
        PredictionProvenance, PredictionTile, ScoredPoint, ScoredPoints,
    };

    let dir = temp_dir("predictions");
    let path = dir.join("preds.patina");
    let store = LocalStore::create(&path, "Preds", "tester").unwrap();
    let p = store.id().to_owned();
    let s = add(&store, &p, "s1");

    let map_layer = PredictionLayer {
        id: "tumour-map".into(),
        name: "Tumour map".into(),
        provenance: PredictionProvenance {
            method: "conch".into(),
            version: "1.0".into(),
            reviewed: false,
            run: Default::default(),
            ..Default::default()
        },
        display: PredictionDisplay {
            colormap: ColorMap::Viridis,
            opacity: 0.6,
            ..Default::default()
        },
        data: PredictionData::Map(PredictionMap {
            channels: vec!["Tumour".into()],
            tiles: vec![PredictionTile {
                x: 0.0,
                y: 0.0,
                w: 256.0,
                h: 256.0,
            }],
            values: vec![0.85],
            class_colors: Default::default(),
        }),
    };
    let pts_layer = PredictionLayer {
        id: "mitoses".into(),
        name: "Mitoses".into(),
        provenance: PredictionProvenance::default(),
        display: PredictionDisplay::default(),
        data: PredictionData::Points(ScoredPoints {
            points: vec![ScoredPoint {
                x: 50.0,
                y: 75.0,
                score: 0.91,
                class: "Mitosis".into(),
                radius: 14.0,
            }],
            class_colors: Default::default(),
        }),
    };

    block_on(store.save_prediction(&p, &s, "tumour-map", Some(map_layer.encode()))).unwrap();
    block_on(store.save_prediction(&p, &s, "mitoses", Some(pts_layer.encode()))).unwrap();

    // Survives reopening the SQLite project file.
    drop(store);
    let store = LocalStore::open(&path, "tester").unwrap();
    let list = block_on(store.list_predictions(&p, &s)).unwrap();
    assert_eq!(list, [pts_layer.summary(), map_layer.summary()]);
    let nonsense = Some(b"not a layer".to_vec());
    assert!(block_on(store.save_prediction(&p, &s, "mitoses", nonsense)).is_err());

    let raw = block_on(store.load_prediction(&p, &s, "tumour-map"))
        .unwrap()
        .expect("saved bytes");
    let decoded = PredictionLayer::decode(&raw).unwrap();
    assert_eq!(decoded.name, "Tumour map");

    // Deleting one layer leaves the other intact.
    block_on(store.save_prediction(&p, &s, "mitoses", None)).unwrap();
    let list = block_on(store.list_predictions(&p, &s)).unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].id, "tumour-map");

    // It went to the trash, and comes back from there as it was.
    let trash = block_on(store.list_trash(&p)).unwrap();
    assert_eq!(trash.len(), 1);
    assert_eq!(trash[0].kind, "prediction");
    assert!(
        trash[0].name.starts_with("Mitoses on "),
        "{}",
        trash[0].name
    );
    let back = block_on(store.restore(&p, &trash[0].id)).unwrap();
    assert_eq!((back.kind.as_str(), &back.id), ("prediction", &s));
    let list = block_on(store.list_predictions(&p, &s)).unwrap();
    assert_eq!(list, [pts_layer.summary(), map_layer.summary()]);
    let raw = block_on(store.load_prediction(&p, &s, "mitoses")).unwrap();
    assert_eq!(raw, Some(pts_layer.encode()));
    assert!(block_on(store.list_trash(&p)).unwrap().is_empty());

    // Undo saves it again: the trash lets go of it. Another in its place
    // stays, and the one in the trash waits.
    let save = |layer: &PredictionLayer| {
        block_on(store.save_prediction(&p, &s, "mitoses", Some(layer.encode()))).unwrap();
    };
    let remove = || block_on(store.save_prediction(&p, &s, "mitoses", None)).unwrap();
    remove();
    save(&pts_layer);
    assert!(block_on(store.list_trash(&p)).unwrap().is_empty());
    remove();
    let mut other = pts_layer.clone();
    other.name = "Another".into();
    save(&other);
    let trash = block_on(store.list_trash(&p)).unwrap();
    let e = block_on(store.restore(&p, &trash[0].id)).unwrap_err();
    assert!(e.to_string().contains("Another"), "{e}");
    remove();
    for e in block_on(store.list_trash(&p)).unwrap() {
        if e.name.starts_with("Another") {
            continue;
        }
        block_on(store.restore(&p, &e.id)).unwrap();
    }
    remove();

    // A removed slide takes its layers along, and brings them back.
    block_on(store.remove_slides(&p, std::slice::from_ref(&s))).unwrap();
    assert!(block_on(store.load_prediction(&p, &s, "tumour-map")).is_err());
    let trash = block_on(store.list_trash(&p)).unwrap();
    let slide = trash.iter().find(|e| e.kind == "slide").unwrap();
    block_on(store.restore(&p, &slide.id)).unwrap();
    let back = block_on(store.list_slides(&p)).unwrap();
    let list = block_on(store.list_predictions(&p, &back[0].id)).unwrap();
    assert_eq!(list, [map_layer.summary()]);
    let raw = block_on(store.load_prediction(&p, &back[0].id, "tumour-map")).unwrap();
    assert_eq!(raw, Some(map_layer.encode()));
}
