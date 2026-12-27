//! The slide library: one store for every slide, projects as collections
//! of them, and project files imported, exported and upgraded.

use std::path::PathBuf;

use patina_core::project::{
    DisplaySettings, NewSlide, ProjectStore, Scope, SlideFilter, SlideQuery,
};
use patina_core::{DisplayAdjust, PatinaError};
use patina_project::{LIBRARY_ID, LocalStore};
use pollster::block_on;
use serde_json::json;

fn temp_dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "patina-library-{name}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn add(store: &LocalStore, p: &str, uri: &str) -> String {
    block_on(store.add_slide(
        &p.to_owned(),
        NewSlide {
            uri: uri.into(),
            ..Default::default()
        },
    ))
    .unwrap()
}

fn lib() -> String {
    LIBRARY_ID.to_owned()
}

fn scope(s: Scope) -> SlideQuery {
    SlideQuery {
        filter: SlideFilter {
            scope: s,
            ..Default::default()
        },
        ..Default::default()
    }
}

fn feature(class: &str) -> serde_json::Value {
    json!({"type": "FeatureCollection", "features": [{
        "type": "Feature",
        "geometry": {"type": "Point", "coordinates": [1.0, 2.0]},
        "properties": {"classification": {"name": class, "color": [255, 0, 0]}}
    }]})
}

#[test]
fn one_slide_many_projects() {
    let store = LocalStore::library_in_memory("tester").unwrap();
    let lung = store.create_project("Lung", "").unwrap().id;
    let tma = store.create_project("TMA", "").unwrap().id;
    let a = add(&store, &lung, "/data/a.svs");
    let b = add(&store, &lung, "/data/b.svs");
    // The same file in a second project is the same slide.
    assert_eq!(add(&store, &tma, "/data/a.svs"), a);
    let lone = add(&store, LIBRARY_ID, "/data/lone.svs");

    // Tags and metadata belong to the slide, so every project sees them.
    block_on(store.tag_slides(&lung, std::slice::from_ref(&a), &["review".into()], &[])).unwrap();
    block_on(store.set_metadata(
        &lung,
        std::slice::from_ref(&a),
        "user",
        &[("Age".into(), "61".into())],
    ))
    .unwrap();
    let in_tma = block_on(store.get_slide(&tma, &a)).unwrap();
    assert_eq!(in_tma.tags, vec!["review"]);
    assert_eq!(in_tma.value("Age"), Some("61"));
    // A project only reaches its own slides.
    assert!(block_on(store.get_slide(&tma, &b)).is_err());
    assert!(matches!(
        block_on(store.tag_slides(&tma, std::slice::from_ref(&b), &["x".into()], &[])),
        Err(PatinaError::NotFound(_))
    ));
    assert_eq!(block_on(store.list_tags(&tma)).unwrap()[0].slide_count, 1);

    // The library is every slide; its "datasets" are the projects, and
    // its Unsorted is slides in no project.
    let all = block_on(store.query_slides(&lib(), &SlideQuery::default())).unwrap();
    assert_eq!(all.len(), 3);
    let groups = block_on(store.list_datasets(&lib())).unwrap();
    let names: Vec<(&str, usize)> = groups
        .iter()
        .map(|d| (d.name.as_str(), d.slide_count))
        .collect();
    assert_eq!(names, vec![("Lung", 2), ("TMA", 1)]);
    let loose = block_on(store.query_slides(&lib(), &scope(Scope::Unsorted))).unwrap();
    assert_eq!(loose.iter().map(|s| &s.id).collect::<Vec<_>>(), vec![&lone]);
    let in_lung =
        block_on(store.query_slides(&lib(), &scope(Scope::Dataset(lung.clone())))).unwrap();
    assert_eq!(in_lung.len(), 2);

    // Linking in the library puts slides into a project; unlinking takes
    // them out again, and out of its datasets.
    assert_eq!(
        block_on(store.link_slides(&lib(), &tma, std::slice::from_ref(&lone))).unwrap(),
        1
    );
    assert!(block_on(store.get_slide(&tma, &lone)).is_ok());
    let ds = block_on(store.create_dataset(&tma, "Cores", "")).unwrap();
    block_on(store.link_slides(&tma, &ds.id, std::slice::from_ref(&lone))).unwrap();
    block_on(store.unlink_slides(&lib(), &tma, std::slice::from_ref(&lone))).unwrap();
    assert!(block_on(store.get_slide(&tma, &lone)).is_err());
    assert_eq!(
        block_on(store.list_datasets(&tma)).unwrap()[0].slide_count,
        0
    );

    // Removing from a project keeps the slide in the library.
    block_on(store.remove_slides(&tma, std::slice::from_ref(&a))).unwrap();
    assert!(block_on(store.get_slide(&lib(), &a)).is_ok());
    assert!(block_on(store.get_slide(&lung, &a)).is_ok());
    // Deleting a project keeps its slides too.
    block_on(store.delete_dataset(&lib(), &lung)).unwrap();
    assert_eq!(store.projects().unwrap().len(), 1);
    assert_eq!(block_on(store.list_slides(&lib())).unwrap().len(), 3);
    let trash = block_on(store.list_trash(&lib())).unwrap();
    assert!(
        trash
            .iter()
            .any(|t| t.kind == "project" && t.name == "Lung")
    );
    // Removing from the library removes the record.
    block_on(store.remove_slides(&lib(), std::slice::from_ref(&b))).unwrap();
    assert_eq!(block_on(store.list_slides(&lib())).unwrap().len(), 2);

    // Projects list with the library first.
    let ps = block_on(store.list_projects()).unwrap();
    assert_eq!(ps[0].id, LIBRARY_ID);
    assert_eq!(ps[1].name, "TMA");
    assert!(block_on(store.update_project(&lib(), Some("x".into()), None)).is_err());
}

fn patients() -> patina_core::clinical::Table {
    serde_json::from_value(serde_json::json!({
        "id": "file:a", "name": "a", "headers": ["Age"],
        "rows": [{ "patient": "P1", "values": ["61"] }],
        "columns": [{ "source": "Age", "field": "age" }],
    }))
    .unwrap()
}

fn scans() -> patina_core::scans::ScanSet {
    serde_json::from_value(serde_json::json!({
        "catalog": "demo-ct", "title": "Demo",
        "scans": [{ "key": "idc:40db0070-9773-413a-8d7e-c91c37c0006b", "case": "P1", "name": "Chest", "modality": "CT" }],
    }))
    .unwrap()
}

#[test]
fn export_and_import_round_trip() {
    let dir = temp_dir("roundtrip");
    let slides = dir.join("study");
    std::fs::create_dir_all(&slides).unwrap();
    let inside = slides.join("case-1.svs").to_string_lossy().into_owned();
    let lib1 = LocalStore::open_library(dir.join("one/library.db"), "tester").unwrap();
    let p = lib1.create_project("Study", "Cases").unwrap().id;
    let s = add(&lib1, &p, &inside);
    let ds = block_on(lib1.create_dataset(&p, "Training", "")).unwrap();
    block_on(lib1.link_slides(&p, &ds.id, std::slice::from_ref(&s))).unwrap();
    block_on(lib1.tag_slides(&p, std::slice::from_ref(&s), &["tumour".into()], &[])).unwrap();
    block_on(lib1.save_annotations(&p, &s, feature("Tumor"), 0)).unwrap();
    let display = DisplaySettings {
        adjust: DisplayAdjust {
            brightness: 0.25,
            ..DisplayAdjust::IDENTITY
        },
        channels: Vec::new(),
        views: Vec::new(),
    };
    block_on(lib1.save_display(&p, std::slice::from_ref(&s), Some(&display))).unwrap();
    block_on(lib1.set_thumbnail(&p, &s, b"png")).unwrap();
    let clinical = block_on(lib1.save_clinical(&p, &patients())).unwrap();
    assert_eq!(clinical.created_by, "tester");
    assert!(block_on(lib1.save_clinical(&lib(), &patients())).is_err());
    let ct = block_on(lib1.save_scans(&p, &scans())).unwrap();

    // Export next to the slides: the path is stored relative to the file.
    let file = slides.join("study.patina");
    let r = lib1.export_project(&p, &file).unwrap();
    assert_eq!((r.slides, r.datasets), (1, 1));
    assert!(lib1.export_project(&p, &file).is_err(), "never overwrites");
    let opened = LocalStore::open(&file, "tester").unwrap();
    assert_eq!(opened.id(), p);
    let got = block_on(opened.get_slide(&p, &s)).unwrap();
    assert_eq!(got.uri, inside);
    // Windows will not move a folder holding an open file.
    drop(opened);

    // Move the folder; another library imports it from its new place.
    let moved = dir.join("moved");
    std::fs::rename(&slides, &moved).unwrap();
    let lib2 = LocalStore::open_library(dir.join("two/library.db"), "other").unwrap();
    let rep = lib2.import_file(&moved.join("study.patina"), true).unwrap();
    assert_eq!(rep.projects, vec![p.clone()]);
    assert_eq!(rep.slides_added, 1);
    let all = block_on(lib2.query_slides(&p, &SlideQuery::default())).unwrap();
    assert_eq!(all.len(), 1);
    let slide = &all[0];
    assert_eq!(slide.uri, moved.join("case-1.svs").to_string_lossy());
    assert_eq!(slide.tags, vec!["tumour"]);
    assert_eq!(slide.annotation_counts.get("Tumor"), Some(&1));
    assert_eq!(slide.datasets.len(), 1);
    assert_eq!(block_on(lib2.list_clinical(&p)).unwrap(), [clinical]);
    assert_eq!(block_on(lib2.list_scans(&p)).unwrap(), [ct]);
    assert_eq!(
        block_on(lib2.load_display(&p, &slide.id))
            .unwrap()
            .unwrap()
            .adjust
            .brightness,
        0.25
    );
    assert_eq!(
        block_on(lib2.thumbnail(&p, &slide.id)).unwrap().as_deref(),
        Some(&b"png"[..])
    );
    let info = &block_on(lib2.list_projects()).unwrap()[1];
    assert_eq!(
        (info.name.as_str(), info.description.as_str()),
        ("Study", "Cases")
    );
    assert_eq!(info.details.created_by, "tester");

    // Importing again finds the project already there.
    let again = lib2.import_file(&moved.join("study.patina"), true).unwrap();
    assert_eq!(again.already, vec![p.clone()]);
    assert_eq!(block_on(lib2.list_slides(&lib())).unwrap().len(), 1);
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn importing_merges_slides_the_library_has() {
    let dir = temp_dir("merge");
    let lib1 = LocalStore::library_in_memory("me").unwrap();
    let mine = add(&lib1, LIBRARY_ID, "/data/shared.svs");
    block_on(lib1.save_annotations(&lib(), &mine, feature("Stroma"), 0)).unwrap();
    block_on(lib1.set_metadata(
        &lib(),
        std::slice::from_ref(&mine),
        "user",
        &[("Site".into(), "lung".into())],
    ))
    .unwrap();

    // Someone else's project with the same file, other annotations and a
    // different value for the same key.
    let file = dir.join("theirs.patina");
    let theirs = LocalStore::create(&file, "Theirs", "them").unwrap();
    let tp = theirs.id().to_owned();
    let t = add(&theirs, &tp, "/data/shared.svs");
    add(&theirs, &tp, "/data/new.svs");
    block_on(theirs.save_annotations(&tp, &t, feature("Tumor"), 0)).unwrap();
    block_on(theirs.set_metadata(
        &tp,
        std::slice::from_ref(&t),
        "user",
        &[
            ("Site".into(), "colon".into()),
            ("Grade".into(), "2".into()),
        ],
    ))
    .unwrap();
    drop(theirs);

    let rep = lib1.import_file(&file, true).unwrap();
    assert_eq!(
        (
            rep.slides_added,
            rep.slides_merged,
            rep.annotation_conflicts
        ),
        (1, 1, 1)
    );
    let s = block_on(lib1.get_slide(&tp, &mine)).unwrap();
    // The library's own value and annotations stay; new keys are added.
    assert_eq!(s.value("Site"), Some("lung"));
    assert_eq!(s.value("Grade"), Some("2"));
    assert_eq!(s.annotation_counts.get("Stroma"), Some(&1));
    let trash = block_on(lib1.list_trash(&lib())).unwrap();
    assert!(trash.iter().any(|t| t.kind == "annotations"));
    std::fs::remove_dir_all(dir).ok();
}

/// A version 1 project file, as Patina wrote them before the library.
fn write_v1(path: &std::path::Path) {
    let c = rusqlite::Connection::open(path).unwrap();
    c.execute_batch(include_str!("schema_v1.sql")).unwrap();
    c.execute_batch(
        "INSERT INTO project VALUES (1, 'aaaaaaaa-0000-4000-8000-000000000001', 'Old study', '', 1, 'me', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z');
         INSERT INTO slide (id, name, created_by, created_at, updated_at) VALUES (1, 'a.svs', 'me', 't', 't'), (2, 'b.svs', 'me', 't', 't');
         INSERT INTO slide_file (slide_id, path, is_relative, created_by, created_at, updated_at) VALUES (1, 'slides/a.svs', 1, 'me', 't', 't'), (2, '/elsewhere/b.svs', 0, 'me', 't', 't');
         INSERT INTO dataset (id, name, created_by, created_at, updated_at) VALUES (1, 'Training', 'me', 't', 't');
         INSERT INTO dataset_slide VALUES (1, 1, 'me', 't', 't');
         INSERT INTO tag (id, name, created_by, created_at, updated_at) VALUES (1, 'review', 'me', 't', 't');
         INSERT INTO slide_tag VALUES (2, 1, 'me', 't', 't');
         INSERT INTO trash (kind, name, payload, deleted_by, deleted_at) VALUES ('tag', 'old', '{}', 'me', 't');",
    )
    .unwrap();
}

#[test]
fn version_1_files_import_untouched_and_upgrade_when_opened() {
    let dir = temp_dir("v1");
    let file = dir.join("old.patina");
    write_v1(&file);
    let before = std::fs::read(&file).unwrap();

    let library = LocalStore::library_in_memory("me").unwrap();
    let rep = library.import_file(&file, true).unwrap();
    assert_eq!(rep.slides_added, 2);
    assert_eq!(
        std::fs::read(&file).unwrap(),
        before,
        "import never changes the file"
    );
    let p = rep.projects[0].clone();
    let slides = block_on(library.query_slides(&p, &SlideQuery::default())).unwrap();
    let uris: Vec<&str> = slides.iter().map(|s| s.uri.as_str()).collect();
    let a = dir.join("slides/a.svs").to_string_lossy().into_owned();
    assert_eq!(uris, vec![a.as_str(), "/elsewhere/b.svs"]);
    assert_eq!(slides[0].datasets.len(), 1);
    assert_eq!(slides[1].tags, vec!["review"]);
    assert_eq!(block_on(library.list_trash(&p)).unwrap().len(), 1);

    // Scratch-style import: the slides, in no project.
    let library2 = LocalStore::library_in_memory("me").unwrap();
    let rep = library2.import_file(&file, false).unwrap();
    assert!(rep.projects.is_empty());
    assert_eq!(block_on(library2.list_slides(&lib())).unwrap().len(), 2);
    assert!(library2.projects().unwrap().is_empty());

    // Opening the file itself upgrades it in place and keeps everything.
    let store = LocalStore::open(&file, "me").unwrap();
    assert!(!store.is_library());
    let p1 = store.id().to_owned();
    assert_eq!(p1, "aaaaaaaa-0000-4000-8000-000000000001");
    assert_eq!(block_on(store.list_slides(&p1)).unwrap().len(), 2);
    assert_eq!(
        block_on(store.list_datasets(&p1)).unwrap()[0].slide_count,
        1
    );
    let s = add(&store, &p1, "/elsewhere/c.svs");
    assert!(block_on(store.get_slide(&p1, &s)).is_ok());
    drop(store);
    let reopened = LocalStore::open(&file, "me").unwrap();
    assert_eq!(block_on(reopened.list_slides(&p1)).unwrap().len(), 3);
    // A library refuses to be opened as a project file and vice versa.
    assert!(LocalStore::open_library(&file, "me").is_err());
    let libfile = dir.join("library.db");
    LocalStore::open_library(&libfile, "me").unwrap();
    assert!(library.import_file(&libfile, true).is_err());
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn workflow_runs_are_kept_per_project_and_survive_reopening() {
    let dir = temp_dir("workflow-runs");
    let path = dir.join("library.sqlite");
    let store = LocalStore::open_library(&path, "ann").unwrap();
    let p = store.create_project("Lung", "").unwrap().id;
    let mut w = patina_core::work::Workflow::phi(&p);
    w.id = "wf-1".into();
    w.name = "Slide QC".into();
    w.template = "slide-qc".into();
    store.save_workflow_run(&w).unwrap();
    w.name = "QC of the lung slides".into();
    store.save_workflow_run(&w).unwrap();
    assert!(store.workflow_runs(Some("other")).unwrap().is_empty());
    drop(store);
    let store = LocalStore::open_library(&path, "ann").unwrap();
    let runs = store.workflow_runs(Some(&p)).unwrap();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].name, "QC of the lung slides");
    assert_eq!(store.workflow_runs(None).unwrap().len(), 1);
    assert!(store.delete_workflow_run("wf-1").unwrap());
    assert!(!store.delete_workflow_run("wf-1").unwrap());
    assert!(store.workflow_runs(None).unwrap().is_empty());
}

/// Slide lists show each slide's agent notes in numbers, and filter on
/// what waits for a person.
#[test]
fn slides_carry_their_notes_counts() {
    use patina_core::notes::{Author, Kind, Op, Post};
    let store = LocalStore::library_in_memory("tester").unwrap();
    let p = store.create_project("Nodes", "").unwrap().id;
    let a = add(&store, &p, "/data/a.svs");
    let _b = add(&store, &p, "/data/b.svs");
    let agent = Author {
        name: "Claude Code".into(),
        by_person: false,
        user: "tester".into(),
        source: "mcp".into(),
    };
    for (text, kind) in [("Tumour here", Kind::Finding), ("Tumour?", Kind::Question)] {
        block_on(store.apply_notes(
            &p,
            &a,
            &Op::Post(Post {
                text: text.into(),
                kind: Some(kind),
                ..Default::default()
            }),
            &agent,
            None,
        ))
        .unwrap();
    }
    let s = block_on(store.get_slide(&p, &a)).unwrap();
    assert_eq!(
        (s.notes.findings, s.notes.proposed, s.notes.questions),
        (1, 1, 1)
    );
    let mut q = scope(Scope::All);
    q.filter.notes_to_review = true;
    let found = block_on(store.query_slides(&p, &q)).unwrap();
    assert_eq!(
        found.iter().map(|s| s.id.clone()).collect::<Vec<_>>(),
        vec![a]
    );
}

/// One slide is looked up on its own, still only within its project, and
/// the short list names the same slides as the full one.
#[test]
fn a_slide_is_found_only_in_its_project() {
    let store = LocalStore::library_in_memory("tester").unwrap();
    let p = store.create_project("Nodes", "").unwrap().id;
    let q = store.create_project("Biopsies", "").unwrap().id;
    let a = add(&store, &p, "/data/a.svs");
    let b = add(&store, &p, "/data/b.svs");
    let c = add(&store, &q, "/data/c.svs");
    assert_eq!(block_on(store.get_slide(&p, &a)).unwrap().id, a);
    assert!(matches!(
        block_on(store.get_slide(&p, &c)),
        Err(PatinaError::NotFound(_))
    ));
    assert!(block_on(store.load_annotations(&p, &b)).is_ok());
    assert!(matches!(
        block_on(store.load_annotations(&q, &b)),
        Err(PatinaError::NotFound(_))
    ));
    assert_eq!(block_on(store.get_slide(&lib(), &c)).unwrap().id, c);

    let short = block_on(store.list_slides(&p)).unwrap();
    let full = block_on(store.query_slides(&p, &scope(Scope::All))).unwrap();
    assert_eq!(short, full.iter().map(|s| s.as_ref()).collect::<Vec<_>>());
    assert_eq!(short[1].uri, "/data/b.svs");
    assert_eq!(block_on(store.list_slides(&lib())).unwrap().len(), 3);
}

/// Put the newest entry called `name` back, from where `p` is.
fn put_back(store: &LocalStore, p: &String, name: &str) -> patina_core::Restored {
    let trash = block_on(store.list_trash(p)).unwrap();
    let e = trash.iter().rfind(|e| e.name == name).unwrap();
    block_on(store.restore(p, &e.id)).unwrap()
}

#[test]
fn the_library_puts_back_what_was_removed() {
    let store = LocalStore::library_in_memory("me").unwrap();
    let lung = store.create_project("Lung", "2026").unwrap().id;
    let tma = store.create_project("TMA", "").unwrap().id;
    let a = add(&store, &lung, "/data/a.svs");
    let b = add(&store, &lung, "/data/b.svs");
    let one = std::slice::from_ref(&a);
    block_on(store.link_slides(&lib(), &tma, one)).unwrap();
    let ds = block_on(store.create_dataset(&lung, "Batch 1", "")).unwrap();
    block_on(store.link_slides(&lung, &ds.id, one)).unwrap();
    block_on(store.save_annotations(&lung, &a, feature("Tumor"), 0)).unwrap();
    let was = block_on(store.get_slide(&lung, &a)).unwrap();

    // Out of one project: it comes back to it, and into its dataset.
    block_on(store.remove_slides(&lung, one)).unwrap();
    let back = put_back(&store, &lung, "a.svs");
    assert!(back.left_out.is_empty(), "{back:?}");
    assert_eq!(
        block_on(store.get_slide(&lung, &a)).unwrap().datasets,
        std::slice::from_ref(&ds.id)
    );

    // Out of the library: back into every project and dataset.
    block_on(store.remove_slides(&lib(), one)).unwrap();
    assert!(block_on(store.get_slide(&tma, &a)).is_err());
    // One project does not see what the library's trash has.
    let e = block_on(store.list_trash(&lib())).unwrap().pop().unwrap();
    assert!(block_on(store.restore(&lung, &e.id)).is_err());
    let back = put_back(&store, &lib(), "a.svs");
    assert!(back.left_out.is_empty(), "{back:?}");
    assert_eq!(block_on(store.get_slide(&lung, &a)).unwrap(), was);
    assert!(block_on(store.get_slide(&tma, &a)).is_ok());

    // A whole project, one of whose slides has gone.
    let clinical = block_on(store.save_clinical(&lung, &patients())).unwrap();
    let ct = block_on(store.save_scans(&lung, &scans())).unwrap();
    block_on(store.delete_dataset(&lib(), &lung)).unwrap();
    block_on(store.remove_slides(&lib(), std::slice::from_ref(&b))).unwrap();
    let c = add(&store, &tma, "/data/c.svs");
    let back = put_back(&store, &lib(), "Lung");
    assert_eq!((&*back.kind, &back.id), ("project", &lung));
    assert_eq!(back.left_out, ["1 of its 2 slides is not here any more."]);
    let info = block_on(store.project_info(&lung)).unwrap().unwrap();
    assert_eq!((&*info.name, &*info.description), ("Lung", "2026"));
    let slides = block_on(store.query_slides(&lung, &SlideQuery::default())).unwrap();
    assert_eq!(slides.len(), 1);
    assert_eq!(slides[0].annotation_counts.get("Tumor"), Some(&1));
    assert_eq!(slides[0].datasets, [ds.id]);
    assert_eq!(block_on(store.list_clinical(&lung)).unwrap(), [clinical]);
    assert_eq!(block_on(store.list_scans(&lung)).unwrap(), [ct]);
    assert!(block_on(store.get_slide(&lung, &c)).is_err());
}

#[test]
fn a_project_files_trash_moves_with_it() {
    let dir = temp_dir("trash");
    let file = dir.join("p.patina");
    let theirs = LocalStore::create(&file, "Theirs", "them").unwrap();
    let p = theirs.id().to_owned();
    add(&theirs, &p, "/data/first.svs");
    let a = add(&theirs, &p, "/data/a.svs");
    let one = std::slice::from_ref(&a);
    block_on(theirs.save_detections(&p, &a, Some(vec![7; 9]))).unwrap();
    block_on(theirs.tag_slides(&p, one, &["Rescan".into()], &[])).unwrap();
    block_on(theirs.delete_tag(&p, "Rescan")).unwrap();
    block_on(theirs.remove_slides(&p, one)).unwrap();
    drop(theirs);

    // Here, other slides have those ids.
    let lib1 = LocalStore::library_in_memory("me").unwrap();
    for n in ["x", "y", "z"] {
        add(&lib1, LIBRARY_ID, &format!("/data/{n}.svs"));
    }
    lib1.import_file(&file, true).unwrap();
    let back = put_back(&lib1, &p, "a.svs");
    assert_eq!(
        block_on(lib1.load_detections(&p, &back.id)).unwrap(),
        Some(vec![7; 9])
    );
    let tag = put_back(&lib1, &p, "Rescan");
    assert!(tag.left_out.is_empty(), "{tag:?}");
    let tagged = block_on(lib1.get_slide(&p, &back.id)).unwrap();
    assert_eq!(tagged.tags, ["Rescan"]);
    let y = block_on(lib1.query_slides(&lib(), &SlideQuery::default())).unwrap();
    assert_eq!(y.iter().filter(|s| !s.tags.is_empty()).count(), 1);
    std::fs::remove_dir_all(dir).ok();
}
