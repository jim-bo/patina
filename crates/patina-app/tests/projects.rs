//! Projects in the real app: the browser, commands as agents run them, and
//! annotations and display settings that survive closing and reopening.
//! See `tests/ui.rs` for how the harness and snapshots work.

use crate::common;

use egui::accesskit::Role;
use egui_kittest::kittest::{By, NodeT, Queryable};
use egui_kittest::{Harness, SnapshotOptions};
use patina_app::{AutomationCmd as Cmd, Source, StartOptions, ViewerApp};
use serde_json::{Value, json};

const SIZE: egui::Vec2 = egui::vec2(1024.0, 640.0);

fn harness(options: StartOptions) -> Harness<'static, ViewerApp> {
    Harness::builder()
        .with_size(SIZE)
        .with_pixels_per_point(1.0)
        .wgpu_setup(common::shared_gpu())
        .build_eframe(move |cc| ViewerApp::new(cc, options))
}

fn settle(h: &mut Harness<'_, ViewerApp>) {
    for _ in 0..4000 {
        h.step();
        if h.state().is_settled() && !h.state().automation_busy() {
            h.run_steps(4);
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    panic!("viewer did not settle: {}", h.state().state_json());
}

fn snapshot(h: &mut Harness<'_, ViewerApp>, name: &str) {
    if cfg!(target_os = "linux") && std::env::var_os("PATINA_SKIP_SNAPSHOTS").is_none() {
        mask_dates(h);
        let opts = SnapshotOptions::new()
            .threshold(2.0)
            .max_failed_pixels((SIZE.x * SIZE.y * 0.002) as usize);
        h.snapshot_options(name, &opts);
    } else {
        let _ = h.render();
    }
}

/// Cover "2026-12-27 by agent": it holds the day the test runs.
fn mask_dates(h: &mut Harness<'_, ViewerApp>) {
    let dated = |text: Option<String>| {
        text.is_some_and(|t| {
            t.split_once(" by ").is_some_and(|(day, _)| {
                day.len() == 10 && day.chars().all(|c| c == '-' || c.is_ascii_digit())
            })
        })
    };
    let rects: Vec<_> = h
        .query_all(By::new().predicate(move |n| dated(n.label()) || dated(n.value())))
        .map(|n| n.rect())
        .collect();
    for rect in rects {
        h.mask(rect);
    }
}

fn run(h: &mut Harness<'_, ViewerApp>, id: &str, args: Value) -> Value {
    h.state_mut()
        .invoke(id, &args, Source::Agent)
        .unwrap_or_else(|e| panic!("{id}: {e}"))
}

fn temp_dir(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!(
        "patina-app-{name}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// A project with two demo slides, a dataset, tags and metadata.
fn sample_project(h: &mut Harness<'_, ViewerApp>, path: &str) {
    run(
        h,
        "project.new",
        json!({ "path": path, "name": "Lung study" }),
    );
    run(
        h,
        "project.add-slides",
        json!({ "paths": ["patina:demo"], "dataset": "H&E", "tags": ["review"] }),
    );
    run(
        h,
        "project.add-slides",
        json!({ "paths": ["patina:demo-multiplex"] }),
    );
    run(h, "project.create-dataset", json!({ "name": "Training" }));
    let slides = run(
        h,
        "project.list-slides",
        json!({ "filter": { "tags": ["review"] } }),
    );
    let he = slides["slides"][0]["id"].as_str().unwrap().to_owned();
    run(
        h,
        "project.set-metadata",
        json!({ "slides": [he], "pairs": { "Patient": "P-07", "Age": 64 } }),
    );
}

#[test]
fn browser_shows_datasets_tags_and_thumbnails() {
    let dir = temp_dir("browser");
    let path = dir.join("lung.patina").to_string_lossy().into_owned();
    let mut h = harness(StartOptions::default());
    settle(&mut h);
    sample_project(&mut h, &path);
    settle(&mut h);

    let st = h.state().state_json();
    assert_eq!(st["project"]["slides"], 2, "{st}");
    assert_eq!(st["project"]["browser"], true);
    assert!(h.query_by_label("H&E (1)").is_some());
    assert!(h.query_by_label("Unsorted (1)").is_some());
    assert!(h.query_by_label("review (1)").is_some());
    snapshot(&mut h, "project_browser");

    // Click a slide card: its details show on the right.
    h.get_by_label("Demo slide").click();
    settle(&mut h);
    assert!(h.query_by_label("P-07").is_some());
    assert_eq!(
        h.state().state_json()["project"]["selected"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    snapshot(&mut h, "project_details");

    // Filter by a numeric key: only the slide with Age > 60 is shown.
    run(
        &mut h,
        "project.filter",
        json!({ "filter": { "metadata": [{ "key": "Age", "op": ">", "value": "60" }] } }),
    );
    settle(&mut h);
    assert_eq!(h.state().state_json()["project"]["shown"], 1);
    run(&mut h, "project.filter", json!({}));
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn annotations_and_display_settings_survive_reopening() {
    let dir = temp_dir("reopen");
    let path = dir.join("p.patina").to_string_lossy().into_owned();
    let mut h = harness(StartOptions::default());
    settle(&mut h);
    sample_project(&mut h, &path);
    let slides = run(
        &mut h,
        "project.list-slides",
        json!({ "filter": { "name": "demo slide" } }),
    );
    assert_eq!(slides["count"], 1);
    let id = slides["slides"][0]["id"].as_str().unwrap().to_owned();

    run(&mut h, "project.open-slide", json!({ "slide": id }));
    settle(&mut h);
    run(
        &mut h,
        "objects.add",
        json!({ "rectangle": [1000, 1000, 5000, 4000], "class": "Tumor" }),
    );
    h.state_mut().automate(Cmd::Adjust(0.1, 1.2, 1.0));
    settle(&mut h);
    run(&mut h, "project.copy-display", json!({}));
    run(&mut h, "project.close", json!({}));
    settle(&mut h);
    assert_eq!(h.state().state_json()["slide"], Value::Null);

    // Reopen in a fresh app, as after a restart.
    let mut h = harness(StartOptions {
        project: Some(path.clone()),
        ..Default::default()
    });
    settle(&mut h);
    let s = run(&mut h, "project.slide", json!({ "slide": id }));
    assert_eq!(s["annotation_counts"]["Tumor"], 1, "{s}");
    assert_eq!(s["reader"], "synthetic");
    run(&mut h, "project.open-slide", json!({ "slide": id }));
    settle(&mut h);
    let st = h.state().state_json();
    assert_eq!(st["annotations"], 1, "{st}");
    let adjust = st["adjust"].as_array().unwrap();
    assert!((adjust[0].as_f64().unwrap() - 0.1).abs() < 1e-6, "{st}");

    // Deleting the dataset leaves both slides in the project.
    run(
        &mut h,
        "project.delete-dataset",
        json!({ "dataset": "H&E" }),
    );
    let info = run(&mut h, "project.info", json!({}));
    assert_eq!(info["slides"], 2);
    assert_eq!(info["unsorted"], 2);
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn project_commands_are_listed_for_agents() {
    let h = harness(StartOptions::default());
    let ids: Vec<String> = h
        .state()
        .registry_snapshot()
        .iter()
        .filter_map(|c| c["id"].as_str().map(str::to_owned))
        .collect();
    for id in [
        "project.new",
        "project.add-slides",
        "project.list-slides",
        "project.tag",
        "project.set-metadata",
        "project.import-csv",
        "project.import-qupath",
        "project.paste-display",
    ] {
        assert!(ids.iter().any(|x| x == id), "{id} missing");
    }
}

/// Issue 701: the slices of a CT in the folder were added as slides.
#[test]
fn a_folder_with_scans_adds_only_its_slides() {
    use patina_radiology::testing::{Phantom, write_phantom};
    let tmp = tempfile::tempdir().unwrap();
    let mixed = tmp.path().join("study");
    let ct = Phantom {
        slices: 3,
        size: 16,
        ..Phantom::default()
    };
    write_phantom(&mixed.join("ct"), &ct).unwrap();
    tiny_zarr(&mixed);
    let mut h = harness(StartOptions {
        config_dir: Some(tmp.path().join("config")),
        ..Default::default()
    });
    run(&mut h, "project.new", json!({ "name": "Study" }));
    let added = run(&mut h, "project.add-folder", json!({ "path": mixed }));
    assert_eq!(added["added"], 1, "{added}");
    assert_eq!(added["scan_files_left_out"], 3, "{added}");
    let notice = h.state().notice().unwrap_or_default().to_owned();
    assert!(notice.contains("3 scan files were left out"), "{notice}");
    // Nothing but scans: say so, not only that there are no slides.
    let only = json!({ "path": mixed.join("ct") });
    let state = h.state_mut();
    let e = state.invoke("project.add-folder", &only, Source::Agent);
    let e = e.unwrap_err();
    assert!(e.contains("3 scan files were left out"), "{e}");
}

/// A 64 x 48 single-channel OME-Zarr folder: a slide file on disk without
/// needing a fixture.
fn tiny_zarr(dir: &std::path::Path) -> String {
    let root = dir.join("lone.ome.zarr");
    let write = |rel: &str, bytes: &[u8]| {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, bytes).unwrap();
    };
    write(".zgroup", br#"{"zarr_format": 2}"#);
    let attrs = json!({ "multiscales": [{
        "version": "0.4",
        "axes": [{"name": "c", "type": "channel"}, {"name": "y", "type": "space"}, {"name": "x", "type": "space"}],
        "datasets": [{"path": "0", "coordinateTransformations": [{"type": "scale", "scale": [1.0, 0.5, 0.5]}]}]
    }]});
    write(".zattrs", attrs.to_string().as_bytes());
    let zarray = json!({
        "zarr_format": 2, "shape": [1, 48, 64], "chunks": [1, 48, 64],
        "dtype": "|u1", "compressor": null, "fill_value": 0,
        "order": "C", "filters": null, "dimension_separator": "/"
    });
    write("0/.zarray", zarray.to_string().as_bytes());
    let pixels: Vec<u8> = (0..48 * 64).map(|i| (i % 251) as u8).collect();
    write("0/0/0/0", &pixels);
    root.to_string_lossy().into_owned()
}

#[test]
fn lone_slides_go_into_the_library_and_projects_live_there() {
    let dir = temp_dir("library");
    let config = dir.join("config");
    let slide = tiny_zarr(&dir);
    let options = StartOptions {
        config_dir: Some(config.clone()),
        target: Some(slide.clone()),
        ..Default::default()
    };

    let mut h = harness(options.clone());
    settle(&mut h);
    let st = h.state().state_json();
    assert_eq!(st["project"]["library"], true, "{st}");
    assert_eq!(st["slide"], "lone.ome.zarr", "{st}");
    assert!(config.join("library.db").exists());
    let info = run(&mut h, "project.info", json!({}));
    assert_eq!(info["name"], "Library", "{info}");
    run(
        &mut h,
        "objects.add",
        json!({ "rectangle": [4, 4, 20, 20], "class": "Tumor" }),
    );

    // A new project lives in the library; adding the same file gives the
    // same slide, with its annotation.
    let created = run(&mut h, "project.new", json!({ "name": "Study" }));
    assert_eq!(created["library"], true, "{created}");
    // N19: a dataset naming a missing slide is not made at all.
    let e = h
        .state_mut()
        .invoke(
            "project.create-dataset",
            &json!({ "name": "Half made", "slides": ["no-such-slide"] }),
            Source::Agent,
        )
        .unwrap_err();
    assert!(e.contains("no-such-slide"), "{e}");
    let info = run(&mut h, "project.info", json!({}));
    assert!(!info.to_string().contains("Half made"), "{info}");

    // N18: an agent adds a folder by naming it (no picker), into a dataset.
    let e = h
        .state_mut()
        .invoke("project.add-folder", &json!({}), Source::Agent)
        .unwrap_err();
    assert!(e.contains("path is required"), "{e}");
    let added = run(
        &mut h,
        "project.add-folder",
        json!({ "path": dir, "dataset": "Batch 1" }),
    );
    assert_eq!(added["added"], 1, "{added}");
    // N22: the slide brings the annotation drawn while browsing it, and
    // says so.
    assert_eq!(added["came_with"][0]["annotations"], 1, "{added}");
    assert_eq!(added["came_with"][0]["from"], json!(["Library"]), "{added}");
    let notice = h.state().notice().unwrap_or_default().to_owned();
    assert!(
        notice.contains("comes with 1 annotation from Library"),
        "{notice}"
    );
    // Adding it again by path is the same slide.
    let added = run(&mut h, "project.add-slides", json!({ "paths": [dir] }));
    assert_eq!(added["added"], 0, "{added}");
    assert_eq!(added["existing"], 1, "{added}");
    assert!(
        added.get("came_with").is_none(),
        "already in the project: {added}"
    );
    let listed = run(&mut h, "project.list-slides", json!({}));
    assert_eq!(listed["slides"][0]["id"], "1", "{listed}");
    assert_eq!(
        listed["slides"][0]["annotation_counts"]["Tumor"], 1,
        "{listed}"
    );

    // It can be written to a file to share, and is listed first.
    let file = dir.join("study.patina");
    let out = run(&mut h, "project.export", json!({ "path": file }));
    assert_eq!(out["slides"], 1, "{out}");
    assert!(file.exists());
    let recent = run(&mut h, "project.recent", json!({}));
    assert_eq!(recent[0]["name"], "Study", "{recent}");

    // The library view lists the project where datasets go.
    run(&mut h, "library.open", json!({}));
    let info = run(&mut h, "project.info", json!({}));
    assert_eq!(info["datasets"][0]["name"], "Study", "{info}");

    // In a second project the slide names the project it came from.
    run(&mut h, "project.new", json!({ "name": "Second look" }));
    let added = run(&mut h, "project.add-slides", json!({ "paths": [dir] }));
    assert_eq!(added["came_with"][0]["from"], json!(["Study"]), "{added}");

    // A restart with the same slide finds its annotation again, and the
    // project is still there, to open by name.
    let mut h = harness(options);
    settle(&mut h);
    let st = h.state().state_json();
    assert_eq!(st["annotations"], 1, "{st}");
    let opened = run(&mut h, "project.open", json!({ "path": "study" }));
    assert_eq!(opened["slides"], 1, "{opened}");
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn a_new_library_takes_in_older_projects() {
    let dir = temp_dir("migrate");
    let slide = tiny_zarr(&dir);
    // What Patina kept before the library: a scratch project and a list of
    // recent project files.
    let scratch =
        patina_project::LocalStore::create(dir.join("scratch.patina"), "Scratch", "me").unwrap();
    let sp = scratch.id().to_owned();
    pollster::block_on(patina_core::ProjectStore::add_slide(
        &scratch,
        &sp,
        patina_core::NewSlide {
            uri: slide.clone(),
            ..Default::default()
        },
    ))
    .unwrap();
    drop(scratch);
    let study = dir.join("study.patina");
    let old = patina_project::LocalStore::create(&study, "Old study", "me").unwrap();
    let op = old.id().to_owned();
    pollster::block_on(patina_core::ProjectStore::add_slide(
        &old,
        &op,
        patina_core::NewSlide {
            uri: slide.clone(),
            ..Default::default()
        },
    ))
    .unwrap();
    drop(old);
    let before = std::fs::read(&study).unwrap();
    std::fs::write(
        dir.join("recent-projects.json"),
        serde_json::to_string(&[study.to_string_lossy(), "/gone/missing.patina".into()]).unwrap(),
    )
    .unwrap();

    let mut h = harness(StartOptions {
        config_dir: Some(dir.clone()),
        ..Default::default()
    });
    settle(&mut h);
    let recent = run(&mut h, "project.recent", json!({}));
    assert_eq!(recent.as_array().unwrap().len(), 1, "{recent}");
    assert_eq!(recent[0]["name"], "Old study", "{recent}");
    assert_eq!(recent[0]["slides"], 1, "{recent}");
    assert_eq!(
        std::fs::read(&study).unwrap(),
        before,
        "the old file is not changed"
    );
    // One slide in all: the scratch slide and the project's are the same file.
    run(&mut h, "library.open", json!({}));
    let all = run(&mut h, "project.list-slides", json!({}));
    assert_eq!(all["count"], 1, "{all}");
    // Opening the old file again opens the imported project.
    let opened = run(&mut h, "project.open", json!({ "path": study }));
    assert_eq!(opened["id"], op, "{opened}");
    assert_eq!(opened["imported"]["already"][0], op, "{opened}");
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn start_screen_lists_library_projects() {
    let dir = temp_dir("start");
    let lib = patina_project::LocalStore::open_library(dir.join("library.db"), "me").unwrap();
    lib.create_project("Lung study", "").unwrap();
    lib.create_project("Breast TMA", "").unwrap();
    drop(lib);
    let mut h = harness(StartOptions {
        config_dir: Some(dir.clone()),
        ..Default::default()
    });
    settle(&mut h);
    assert_eq!(h.state().state_json()["slide"], Value::Null);
    h.get_by_label("Try the demo slide");
    h.get_by_label("Slide library");
    h.get_by_label("Lung study");
    snapshot(&mut h, "start_screen");
    let recent = run(&mut h, "project.recent", json!({}));
    assert_eq!(recent.as_array().unwrap().len(), 2);
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn library_browser_shows_every_slide_and_its_projects() {
    let dir = temp_dir("library-browser");
    let mut h = harness(StartOptions {
        config_dir: Some(dir.clone()),
        ..Default::default()
    });
    settle(&mut h);
    run(&mut h, "project.new", json!({ "name": "Lung study" }));
    run(
        &mut h,
        "project.add-slides",
        json!({ "paths": ["patina:demo"], "tags": ["review"] }),
    );
    run(&mut h, "project.new", json!({ "name": "Multiplex panel" }));
    run(
        &mut h,
        "project.add-slides",
        json!({ "paths": ["patina:demo", "patina:demo-multiplex"] }),
    );
    run(&mut h, "library.open", json!({}));
    settle(&mut h);
    let st = h.state().state_json();
    assert_eq!(st["project"]["slides"], 2, "{st}");
    assert_eq!(st["project"]["datasets"], 2, "{st}");
    h.get_by_label("Not in a project (0)");
    // The demo slide is one record in both projects.
    let s = run(
        &mut h,
        "project.list-slides",
        json!({ "filter": { "tags": ["review"] } }),
    );
    assert_eq!(
        s["slides"][0]["datasets"].as_array().unwrap().len(),
        2,
        "{s}"
    );
    snapshot(&mut h, "library_browser");
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn create_dataset_reports_the_slides_it_was_given() {
    let dir = temp_dir("dataset-count");
    let path = dir.join("count.patina").to_string_lossy().into_owned();
    let mut h = harness(StartOptions::default());
    settle(&mut h);
    run(
        &mut h,
        "project.new",
        json!({ "path": path, "name": "Count" }),
    );
    run(
        &mut h,
        "project.add-slides",
        json!({ "paths": ["patina:demo", "patina:demo-multiplex"] }),
    );
    let ids: Vec<String> = run(&mut h, "project.list-slides", json!({}))["slides"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["id"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(ids.len(), 2);

    let d = run(
        &mut h,
        "project.create-dataset",
        json!({ "name": "Both", "slides": ids }),
    );
    assert_eq!(d["slide_count"], 2, "{d}");

    let empty = run(&mut h, "project.create-dataset", json!({ "name": "Empty" }));
    assert_eq!(empty["slide_count"], 0, "{empty}");
}

/// N43: a very long slide path (an s3:// URL, a TCGA barcode) is cut to
/// fit; the details panel keeps to its share of the window.
/// #470: nothing on the page breaks over two lines or runs out of its field
/// on a laptop.
#[test]
fn the_page_fits_a_laptop() {
    let mut h = Harness::builder()
        .with_size(egui::vec2(1280.0, 800.0))
        .with_pixels_per_point(1.0)
        .wgpu_setup(common::shared_gpu())
        .build_eframe(|cc| ViewerApp::new(cc, StartOptions::default()));
    let dir = temp_dir("laptop");
    let path = dir.join("study.patina").to_string_lossy().into_owned();
    let slides = ["patina:demo", "patina:demo-multiplex"];
    run(
        &mut h,
        "project.new",
        json!({ "path": path, "name": "Study" }),
    );
    run(&mut h, "project.add-slides", json!({ "paths": slides }));
    run(
        &mut h,
        "project.select",
        json!({ "slides": ["Demo multiplex"] }),
    );
    settle(&mut h);
    let count = h.get_by_label("2 of 2").rect();
    assert!(count.height() < 24.0, "the count is {count}");
    let one = h.get_by_role_and_label(Role::TextInput, "Name").rect();
    let field = h.get_by_role_and_label(Role::MultilineTextInput, "Channels");
    // Selected before its file was read, and filled in all the same.
    assert!(field.value().is_some_and(|v| v.starts_with("DAPI, CD3")));
    let names = field.rect();
    assert!(names.height() > 1.5 * one.height(), "{names} beside {one}");
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn long_paths_do_not_widen_the_details_panel() {
    let dir = temp_dir("long-path");
    let path = dir.join("long.patina").to_string_lossy().into_owned();
    let mut h = harness(StartOptions::default());
    settle(&mut h);
    run(
        &mut h,
        "project.new",
        json!({ "path": path, "name": "Long" }),
    );
    run(
        &mut h,
        "project.add-slides",
        json!({ "paths": ["patina:demo"] }),
    );
    let long = format!(
        "s3://tcga-2-open/{}/",
        "TCGA-V4-A9EE-01Z-00-DX1.".repeat(12)
    );
    run(
        &mut h,
        "project.relink",
        json!({ "from": "patina:", "to": long }),
    );
    run(
        &mut h,
        "project.set-metadata",
        json!({ "slides": ["1"], "pairs": { "Source": long } }),
    );
    run(
        &mut h,
        "project.update-slide",
        json!({ "slide": "1", "name": "TCGA-V4-A9EE-01Z-00-DX1.".repeat(6) }),
    );
    settle(&mut h);
    run(&mut h, "project.select", json!({ "slides": ["1"] }));
    settle(&mut h);
    let heading = h.get_by_label("Slide").rect();
    assert!(
        heading.min.x > SIZE.x * 0.6,
        "the details panel starts at {} of {}",
        heading.min.x,
        SIZE.x
    );
    std::fs::remove_dir_all(dir).ok();
}

/// UNDO-1: every change to a project goes back, and forward again, in turn.
#[test]
fn project_changes_can_be_undone_and_redone() {
    let dir = temp_dir("undo");
    let mut h = harness(StartOptions {
        config_dir: Some(dir.clone()),
        ..Default::default()
    });
    settle(&mut h);
    run(&mut h, "project.new", json!({ "name": "Lung study" }));
    let paths = json!({ "paths": ["patina:demo", "patina:demo-multiplex"] });
    run(&mut h, "project.add-slides", paths);
    for name in ["A", "B"] {
        run(&mut h, "project.create-dataset", json!({ "name": name }));
    }
    settle(&mut h);

    // What the project holds, without ids and times: what comes back from
    // the trash may have another id.
    let now = |h: &mut Harness<'_, ViewerApp>| {
        let sets = run(h, "project.datasets", json!({}));
        let sets = sets.as_array().unwrap().clone();
        let name = |id: &Value| {
            let d = sets.iter().find(|d| &d["id"] == id).unwrap();
            d["name"].as_str().unwrap().to_owned()
        };
        let slides = run(h, "project.list-slides", json!({}));
        let mut slides: Vec<Value> = slides["slides"].as_array().unwrap().clone();
        for s in &mut slides {
            let id = s["id"].clone();
            let mut of: Vec<_> = s["datasets"].as_array().unwrap().iter().map(name).collect();
            of.sort();
            let display = run(h, "project.slide", json!({ "slide": id }))["display"].clone();
            let values = s["metadata"].as_array_mut().unwrap();
            values.sort_by_key(ToString::to_string);
            *s = json!([s["name"], s["tags"], s["metadata"], of, display]);
        }
        slides.sort_by_key(|s| s[0].to_string());
        let tags = run(h, "project.tags", json!({}));
        let tags: Vec<_> = tags
            .as_array()
            .unwrap()
            .iter()
            .map(|t| json!([t["name"], t["colour"], t["slide_count"]]))
            .collect();
        let sets: Vec<_> = sets.iter().map(|d| d["name"].clone()).collect();
        json!({ "slides": slides, "tags": tags, "datasets": sets })
    };

    let both = json!(["Demo slide", "Demo multiplex"]);
    let steps = [
        (
            "project.tag",
            json!({ "slides": ["Demo slide"], "add": ["Old"] }),
        ),
        // One of the two has it already, and must keep it.
        (
            "project.tag",
            json!({ "slides": both, "add": ["Old", "New"] }),
        ),
        (
            "project.update-tag",
            json!({ "tag": "New", "name": "Newer", "colour": "ff0000" }),
        ),
        (
            "project.link",
            json!({ "slides": ["Demo slide"], "dataset": "A" }),
        ),
        ("project.move", json!({ "slides": both, "dataset": "B" })),
        (
            "project.unlink",
            json!({ "slides": ["Demo multiplex"], "dataset": "B" }),
        ),
        (
            "project.update-dataset",
            json!({ "dataset": "B", "name": "C" }),
        ),
        (
            "project.set-metadata",
            json!({ "slides": ["Demo slide"], "pairs": { "stain": "H&E" } }),
        ),
        (
            "project.set-metadata",
            json!({ "slides": both, "pairs": { "stain": "IF", "site": "Lung" } }),
        ),
        (
            "project.remove-metadata",
            json!({ "slides": ["Demo slide"], "keys": ["stain"] }),
        ),
        (
            "project.update-slide",
            json!({ "slide": "Demo slide", "name": "Case 1" }),
        ),
        ("project.delete-dataset", json!({ "dataset": "C" })),
        ("project.delete-tag", json!({ "tag": "Old" })),
        ("project.remove-slides", json!({ "slides": ["Case 1"] })),
    ];
    let mut seen = vec![now(&mut h)];
    for (id, args) in &steps {
        run(&mut h, id, args.clone());
        seen.push(now(&mut h));
        let n = seen.len();
        assert_ne!(seen[n - 1], seen[n - 2], "{id} changed nothing");
    }
    // Twice, as what redo does must be undone as well.
    for _ in 0..2 {
        for (k, (id, _)) in steps.iter().enumerate().rev() {
            let r = run(&mut h, "edit.undo", json!({}));
            assert!(r["undone"].is_string(), "{id}: {r}");
            assert_eq!(now(&mut h), seen[k], "undo {id}");
        }
        for (k, (id, _)) in steps.iter().enumerate() {
            let r = run(&mut h, "edit.redo", json!({}));
            assert!(r["redone"].is_string(), "{id}: {r}");
            assert_eq!(now(&mut h), seen[k + 1], "redo {id}");
        }
    }
    std::fs::remove_dir_all(dir).ok();
}

/// #1032: a folder that isn't there is said to be missing, not added.
#[test]
fn a_folder_that_is_not_there_is_not_a_slide() {
    let dir = temp_dir("no-folder");
    let mut h = harness(StartOptions {
        config_dir: Some(dir.clone()),
        ..Default::default()
    });
    settle(&mut h);
    run(&mut h, "project.new", json!({ "name": "Lung study" }));
    let gone = dir.join("no such folder").to_string_lossy().into_owned();
    let paths = json!({ "paths": ["patina:demo", gone] });
    let e = h
        .state_mut()
        .invoke("project.add-slides", &paths, Source::User)
        .unwrap_err();
    assert!(e.contains("no file or folder") && e.contains(&gone), "{e}");
    let slides = run(&mut h, "project.list-slides", json!({}));
    assert_eq!(slides["count"], 0, "{slides}");
    std::fs::remove_dir_all(dir).ok();
}

/// #1039: a long list of columns leaves Cancel and Import whole below it.
#[test]
fn the_patient_data_window_shows_its_buttons_whole() {
    for size in [egui::vec2(1440.0, 900.0), egui::vec2(720.0, 480.0)] {
        let dir = temp_dir("clinical-buttons");
        let options = StartOptions {
            config_dir: Some(dir.clone()),
            ..Default::default()
        };
        let mut h = Harness::builder()
            .with_size(size)
            .with_pixels_per_point(1.0)
            .wgpu_setup(common::shared_gpu())
            .build_eframe(move |cc| ViewerApp::new(cc, options));
        settle(&mut h);
        run(&mut h, "project.new", json!({ "name": "Lung study" }));
        run(
            &mut h,
            "project.add-slides",
            json!({ "paths": ["patina:demo"] }),
        );
        let pairs = json!({ "slides": ["Demo slide"], "pairs": { "Case": "P1" } });
        run(&mut h, "project.set-metadata", pairs);
        // Each of these columns gets a line of its own.
        let days: String = (0..60).map(|i| format!(",Seen on {i}")).collect();
        let file = dir.join("clinical.csv");
        let row = ",2020-01-02".repeat(60);
        std::fs::write(&file, format!("id,Sex{days}\nP1,F{row}\n")).unwrap();
        h.state_mut().preview_patients(&file);
        settle(&mut h);
        if let Some(out) = std::env::var_os("PATINA_SCREENSHOT_DIR") {
            let name = format!("patient-window-{}.png", size.x);
            let out = std::path::Path::new(&out).join(name);
            h.render().unwrap().save(out).unwrap();
        }
        let window = h
            .get_by_role_and_label(Role::Window, "Import patient data")
            .rect();
        for name in ["Cancel", "Import"] {
            let b = h.get_by_role_and_label(Role::Button, name).rect();
            assert!(
                window.shrink(2.0).contains_rect(b) && b.max.y <= size.y,
                "{name} at {b:?} is cut off by {window:?} in {size:?}"
            );
        }
        std::fs::remove_dir_all(dir).ok();
    }
}

/// Patient data from a file: what it would add is told first, a column that
/// may identify a person stays out, and every change can be undone.
#[test]
fn patient_data_is_imported_mapped_and_undone() {
    let dir = temp_dir("clinical");
    let mut h = harness(StartOptions {
        config_dir: Some(dir.clone()),
        ..Default::default()
    });
    settle(&mut h);
    run(&mut h, "project.new", json!({ "name": "Lung study" }));
    let paths = json!({ "paths": ["patina:demo", "patina:demo-multiplex"] });
    run(&mut h, "project.add-slides", paths);
    for (slide, case) in [("Demo slide", "P1"), ("Demo multiplex", "P2")] {
        run(
            &mut h,
            "project.set-metadata",
            json!({ "slides": [slide], "pairs": { "Case": case } }),
        );
    }
    let file = dir.join("clinical.csv");
    let write = |age: u8| {
        let text = format!(
            "id,Sex,Age,pStage,Seen on\nP1,F,{age},IIIA,2020-01-02\nP2,M,48,I,2020-01-03\nP3,M,70,II,2020-01-04\n"
        );
        std::fs::write(&file, text).unwrap();
    };
    write(61);
    let mut args = json!({ "path": file, "dry_run": true });
    let plan = run(&mut h, "clinical.import", args.clone());
    assert_eq!(
        (&plan["matched"], &plan["patients"]),
        (&json!(2), &json!(3))
    );
    assert_eq!(plan["headers"], json!(["Sex", "Age", "pStage"]));
    assert_eq!(plan["identifying"][0]["column"], "Seen on");
    assert_eq!(run(&mut h, "clinical.tables", json!({})), json!([]));
    // An agent that looks at the project is told that it has none.
    let info = run(&mut h, "project.info", json!({}));
    let next = info["patient_data_missing"][0]["next"].as_str().unwrap();
    assert!(next.contains("clinical_import"), "{info}");
    let mut refused = |args: &Value, why: &str| {
        let e = h
            .state_mut()
            .invoke("clinical.import", args, Source::Agent)
            .unwrap_err();
        assert!(e.contains(why), "{e}");
    };
    refused(&json!({}), "path is required");
    refused(
        &json!({ "path": file, "keep": ["Seen on"] }),
        "only a person",
    );

    let columns = json!([
        { "source": "Age", "field": "age" },
        { "source": "pStage", "field": "stage", "detail": "pathologic" },
    ]);
    args["dry_run"] = json!(false);
    args["columns"] = columns.clone();
    run(&mut h, "clinical.import", args);
    let info = run(&mut h, "project.info", json!({}));
    assert!(info["patient_data_missing"].is_null(), "{info}");
    let late = json!({ "where": [{ "key": "stage", "op": "=", "value": "III" }] });
    let found = run(&mut h, "clinical.patients", late.clone());
    assert_eq!(
        (&found["found"], &found["patients"]),
        (&json!(1), &json!(2))
    );
    let of = &found["shown"][0];
    assert_eq!(
        (&of["id"], of["slides"].as_array().unwrap().len()),
        (&json!("P1"), 1)
    );

    // The file again, corrected: the mapping stays.
    write(62);
    run(&mut h, "clinical.import", json!({ "path": file }));
    let t = run(&mut h, "clinical.tables", json!({}));
    assert_eq!(
        (t.as_array().unwrap().len(), &t[0]["columns"]),
        (1, &columns)
    );
    let age = |h: &mut Harness<'_, ViewerApp>| {
        let found = run(h, "clinical.patients", late.clone());
        found["shown"][0]["values"][0]["value"].clone()
    };
    assert_eq!(age(&mut h), "62");
    run(&mut h, "edit.undo", json!({}));
    assert_eq!(age(&mut h), "61");
    run(&mut h, "edit.redo", json!({}));
    assert_eq!(age(&mut h), "62");

    let id = json!("file:clinical.csv");
    run(
        &mut h,
        "clinical.map",
        json!({ "table": id, "columns": [] }),
    );
    assert_eq!(run(&mut h, "clinical.patients", late.clone())["found"], 0);
    run(&mut h, "edit.undo", json!({}));
    run(&mut h, "clinical.remove", json!({ "table": id }));
    assert_eq!(run(&mut h, "clinical.tables", json!({})), json!([]));
    run(&mut h, "edit.undo", json!({}));
    assert_eq!(age(&mut h), "62");
    std::fs::remove_dir_all(dir).ok();
}

/// The dialog says what a file would add, and imports what stays ticked.
#[test]
fn a_person_chooses_what_patient_data_is_compared() {
    let dir = temp_dir("clinical-dialog");
    let mut h = harness(StartOptions {
        config_dir: Some(dir.clone()),
        ..Default::default()
    });
    settle(&mut h);
    run(&mut h, "project.new", json!({ "name": "Lung study" }));
    run(
        &mut h,
        "project.add-slides",
        json!({ "paths": ["patina:demo"] }),
    );
    let case = json!({ "slides": ["Demo slide"], "pairs": { "Case": "P1" } });
    run(&mut h, "project.set-metadata", case);
    settle(&mut h);
    let file = dir.join("clinical.tsv");
    let text = "PATIENT_ID\tSEX\tAGE\tGRADE\tSeen on\tFollowed\nP1\tFemale\t61\tG2\t2020-01-02\t100\nP2\tMale\t48\twell to moderate\t2020-01-03\t200\nP3\tMale\t70\tG1\t2020-01-03\t300\n";
    std::fs::write(&file, text).unwrap();
    h.state_mut().preview_patients(&file);
    h.run_steps(4);
    h.get_by_label_contains("in the table: 1 of 1. The table has 3.");
    h.get_by_label_contains("Seen on (looks like a date)");
    h.get_by_label_contains("of the rows: well to moderate");
    if let Some(out) = std::env::var_os("PATINA_SHOW") {
        h.render().unwrap().save(out).unwrap();
    }
    // A column no one could guess is matched by hand.
    for (list, item) in [
        ("Another column", "Followed"),
        ("The field it is", "Survival or follow-up time"),
    ] {
        h.get_by_role_and_label(Role::ComboBox, list).click();
        h.run_steps(3);
        h.get_by_label(item).scroll_to_me();
        h.run_steps(20);
        h.get_by_label(item).click();
        h.run_steps(3);
    }
    h.get_by_label("Match").click();
    h.run_steps(4);
    h.get_by_label_contains("Survival or follow-up time from Followed");
    h.get_by_label_contains("Sex from SEX").click();
    h.run_steps(2);
    h.get_by_role_and_label(Role::Button, "Import").click();
    settle(&mut h);
    let t = run(&mut h, "clinical.tables", json!({}));
    let fields: Vec<_> = t[0]["columns"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| &c["field"])
        .collect();
    assert_eq!(fields, ["survival-days", "age", "grade"]);
    assert_eq!(t[0]["headers"], json!(["SEX", "AGE", "GRADE", "Followed"]));
    assert!(h.query_by_label("Import").is_none(), "the dialog is closed");
    std::fs::remove_dir_all(dir).ok();
}

/// A project of made-up patients: every slide has a case, and a table says
/// what is known about them.
fn with_patients(dir: &std::path::Path) -> Harness<'static, ViewerApp> {
    let mut h = harness(StartOptions {
        config_dir: Some(dir.to_path_buf()),
        ..Default::default()
    });
    settle(&mut h);
    run(&mut h, "project.new", json!({ "name": "Lung study" }));
    let n = 24;
    let slides: Vec<_> = (0..n)
        .map(|i| json!({ "path": format!("patina:synthetic?size={}x512", 512 + 2 * i), "name": format!("P{i} H&E"), "case": format!("P{i}") }))
        .collect();
    run(
        &mut h,
        "project.register-slides",
        json!({ "slides": slides }),
    );
    let mut table = "id,Sex,Age,Stage,Vital status,Overall survival days,BMI,Ward\n".to_owned();
    for i in 0..n {
        let stage = ["Stage I", "Stage II", "Stage IIIA", ""][i % 4];
        let dead = if i % 3 == 0 { "Dead" } else { "Alive" };
        let sex = if i % 2 == 0 { "F" } else { "M" };
        table += &format!(
            "P{i},{sex},{},{stage},{dead},{},{},B2\n",
            40 + (i * 7) % 40,
            200 + (i * 311) % 2400,
            20 + (i * 5) % 13
        );
    }
    let file = dir.join("follow-up.csv");
    std::fs::write(&file, table).unwrap();
    let plan = run(
        &mut h,
        "clinical.import",
        json!({ "path": file, "dry_run": true }),
    );
    let columns: Vec<_> = plan["suggested"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| json!({ "source": c["source"], "field": c["field"] }))
        .collect();
    assert!(columns.len() >= 5, "{plan}");
    run(
        &mut h,
        "clinical.import",
        json!({ "path": file, "columns": columns }),
    );
    settle(&mut h);
    h
}

/// One name in a public study and in slides of one's own (#1071): both count,
/// and the Summary tab, the list and the patient's page say so.
#[test]
fn patients_who_share_a_name_are_said_to() {
    let dir = temp_dir("namesakes");
    let mut h = with_patients(&dir);
    run(&mut h, "go.projects", json!({ "tab": "summary" }));
    settle(&mut h);
    assert!(
        h.query_by_label_contains("patients here are named")
            .is_none()
    );
    run(
        &mut h,
        "project.register-slides",
        json!({ "slides": [{ "path": "patina:synthetic?size=900x512", "name": "Another", "case": "P3" }] }),
    );
    let all = run(&mut h, "project.list-slides", json!({}));
    let mut all = all["slides"].as_array().unwrap().iter();
    let id = &all.find(|s| s["name"] == "Another").unwrap()["id"];
    run(
        &mut h,
        "project.set-metadata",
        json!({ "slides": [id], "source": "catalog:demo", "pairs": { "dataset": "demo" } }),
    );
    settle(&mut h);
    h.get_by_label("25 patients");
    let said = "2 patients here are named P3: one from demo, one from no public study";
    h.get_by_label_contains(said);
    run(&mut h, "go.projects", json!({ "tab": "patients" }));
    settle(&mut h);
    h.get_by_label_contains(said);
    h.get_by_label("No public study");
    let its = h.get_all_by_label("P3").next().unwrap().rect().center();
    h.hover_at(its);
    h.drag_at(its);
    h.drop_at(its);
    settle(&mut h);
    h.get_by_label_contains("The project has another patient with this name, from");
}

/// The Summary tab's charts filter each other, the Patients tab and the
/// Slides tab; a patient has a page.
#[test]
fn one_filter_goes_across_the_patient_tabs_and_the_slides() {
    let dir = temp_dir("patient-tabs");
    let mut h = with_patients(&dir);
    run(&mut h, "go.projects", json!({ "tab": "summary" }));
    settle(&mut h);
    h.get_by_label("24 patients");
    h.get_by_label_contains("All patients, ");
    h.get_by_role_and_label(Role::ComboBox, "Compare by")
        .click();
    h.run_steps(3);
    h.get_by_role_and_label(Role::Button, "Stage group").click();
    settle(&mut h);
    h.get_by_label_contains("Log-rank p");
    snapshot(&mut h, "patients_summary");
    h.get_by_label("Stage III: 6 patients").click();
    settle(&mut h);
    h.get_by_label("6 of 24 patients");
    h.get_by_label("Stage I: 6 of 6 patients");

    run(&mut h, "go.projects", json!({ "tab": "patients" }));
    settle(&mut h);
    h.get_by_label("P2");
    assert!(h.query_by_label("P1").is_none());
    snapshot(&mut h, "patients_list");
    run(&mut h, "go.projects", json!({ "tab": "slides" }));
    settle(&mut h);
    h.get_by_label("6 of 24");
    h.get_by_label("6 of 24 patients");

    run(&mut h, "go.projects", json!({ "tab": "patients" }));
    settle(&mut h);
    h.get_by_label("P10").click();
    settle(&mut h);
    h.get_by_label("1 slide");
    h.get_by_label("Stage IIIA");
    h.get_by_label("3 of 6 that fit");
    snapshot(&mut h, "patients_one");
    h.get_by_label("All patients").click();
    settle(&mut h);
    h.get_by_label("Show all patients").click();
    settle(&mut h);
    h.get_by_label("24 patients");

    // Removed from the screen, and back with undo.
    run(&mut h, "go.projects", json!({ "tab": "summary" }));
    settle(&mut h);
    run(
        &mut h,
        "clinical.remove",
        json!({ "table": "file:follow-up.csv" }),
    );
    settle(&mut h);
    h.get_by_label("No patient data yet");
    run(&mut h, "edit.undo", json!({}));
    settle(&mut h);
    h.get_by_label("24 patients");
    std::fs::remove_dir_all(dir).ok();
}

/// Issue 1031: "Treatment before surgery or sampling: No" at the top doesn't
/// stand alone where a table lists what the patient was given.
#[test]
fn a_patients_page_points_to_their_treatments() {
    let dir = temp_dir("patient-treatments");
    let mut h = with_patients(&dir);
    for (name, table, columns) in [
        (
            "diagnoses.csv",
            "id,Prior treatment\nP0,no\nP1,no\n",
            json!([{ "source": "Prior treatment", "field": "prior-treatment" }]),
        ),
        (
            "treatments.csv",
            "id,Treatment type,Agents\nP0,Chemotherapy,Oxaliplatin\nP1,Not Reported,\n",
            json!([]),
        ),
    ] {
        let file = dir.join(name);
        std::fs::write(&file, table).unwrap();
        run(
            &mut h,
            "clinical.import",
            json!({ "path": file, "columns": columns }),
        );
    }
    run(&mut h, "go.projects", json!({ "tab": "patients" }));
    settle(&mut h);
    h.get_by_label("P0").click();
    settle(&mut h);
    h.get_by_label("Treatment before surgery or sampling");
    h.get_by_label_contains(patina_core::clinical_stats::PRIOR_TREATMENT_NO);
    assert!(h.query_by_label("Oxaliplatin").is_none());
    snapshot(&mut h, "patients_treatments");
    h.get_by_label("Listed in treatments.csv").click();
    settle(&mut h);
    h.get_by_label("Oxaliplatin");
    // A table that names no treatment is none.
    h.get_by_label("Next").scroll_to_me();
    settle(&mut h);
    h.get_by_label("Next").click();
    settle(&mut h);
    h.get_by_label_contains(patina_core::clinical_stats::PRIOR_TREATMENT_NO);
    assert!(h.query_by_label_contains("Listed in").is_none());
    std::fs::remove_dir_all(dir).ok();
}

/// Issue 1037: what has no patient is in no count, which is said, with a way
/// to those images.
#[test]
fn images_of_no_patient_are_counted_and_shown() {
    let dir = temp_dir("patient-none");
    let mut h = with_patients(&dir);
    run(&mut h, "go.projects", json!({ "tab": "summary" }));
    settle(&mut h);
    assert!(h.query_by_label_contains("not counted here").is_none());
    run(
        &mut h,
        "project.register-slides",
        json!({ "slides": [
            { "path": "patina:synthetic?size=4096x512", "name": "Loose 1" },
            { "path": "patina:synthetic?size=4098x512", "name": "Loose 2" },
        ] }),
    );
    settle(&mut h);
    let said = "2 slides have no patient and are not counted here.";
    h.get_by_label(said);
    h.get_by_label("Stage III: 6 patients").click();
    run(&mut h, "go.projects", json!({ "tab": "patients" }));
    settle(&mut h);
    h.get_by_label(said);
    h.get_by_label("Show the slides").click();
    settle(&mut h);
    // The filter that was on would hide them.
    h.get_by_label("2 of 26");
    h.get_by_label("Without a patient (2)");
    h.get_by_label("All slides (26)").click();
    settle(&mut h);
    h.get_by_label("26 of 26");
    std::fs::remove_dir_all(dir).ok();
}

/// An agent gets the numbers a person sees.
#[test]
fn an_agent_counts_patients_as_the_summary_does() {
    let dir = temp_dir("patient-summary-command");
    let mut h = with_patients(&dir);
    let late = json!([{ "field": "stage", "any": ["III"] }]);
    let sum = run(
        &mut h,
        "clinical.summary",
        json!({ "filters": late, "by": "group" }),
    );
    assert_eq!(sum["patients"], json!({ "all": 24, "fit": 6 }));
    let curves = sum["survival"]["curves"].as_array().unwrap();
    assert_eq!(
        (&curves[0]["patients"], &curves[1]["patients"]),
        (&json!(6), &json!(18))
    );
    let found = run(
        &mut h,
        "clinical.patients",
        json!({ "filters": late, "sort": "age", "down": true }),
    );
    assert_eq!(found["found"], 6);
    let e = h
        .state_mut()
        .invoke(
            "clinical.summary",
            &json!({ "filters": [{ "field": "shoe-size" }] }),
            Source::Agent,
        )
        .unwrap_err();
    assert!(e.contains("shoe-size"), "{e}");
    std::fs::remove_dir_all(dir).ok();
}

/// The slide library shows the patients of all its projects together: one
/// who has a slide in two of them is one patient, and the same name in
/// another project is somebody else.
#[test]
fn the_library_shows_the_patients_of_every_project() {
    let dir = temp_dir("patient-library");
    let mut h = with_patients(&dir);
    run(&mut h, "project.new", json!({ "name": "Second look" }));
    // P0's slide of the first project, and another person called P1.
    run(
        &mut h,
        "project.register-slides",
        json!({ "slides": [
            { "path": "patina:synthetic?size=512x512", "name": "P0 H&E", "case": "P0" },
            { "path": "patina:synthetic?size=2048x512", "name": "P1 H&E", "case": "P1" },
        ] }),
    );
    let file = dir.join("ages.csv");
    std::fs::write(&file, "id,Grade,Age\nP0,G2,40\nP1,G3,77\n").unwrap();
    run(
        &mut h,
        "clinical.import",
        json!({ "path": file, "columns": [{ "source": "Age", "field": "age" }] }),
    );
    let one = run(&mut h, "clinical.patients", json!({}));
    assert_eq!(one["patients"], 2, "{one}");
    let all = run(&mut h, "clinical.patients", json!({ "all": true }));
    assert_eq!(all["patients"], 25, "{all}");
    assert_eq!(all["projects"].as_array().unwrap().len(), 2, "{all}");

    run(&mut h, "library.open", json!({}));
    run(&mut h, "go.projects", json!({ "tab": "summary" }));
    settle(&mut h);
    h.get_by_label("25 patients");
    h.get_by_label_contains("The patients of 2 projects with patient data.");
    run(&mut h, "go.projects", json!({ "tab": "patients" }));
    settle(&mut h);
    h.get_by_label_contains("Lung study, Second look");
    let search = "Find a patient by name";
    h.get_by_role_and_label(Role::TextInput, search).focus();
    h.run_steps(2);
    h.get_by_role_and_label(Role::TextInput, search)
        .type_text("P1");
    settle(&mut h);
    // P1 twice, and P10 to P19.
    h.get_by_label("12 of 25 patients");
    snapshot(&mut h, "patients_library");
    // Each P1's page has their own table's words.
    h.query_all_by_label("P1").last().unwrap().click();
    settle(&mut h);
    h.get_by_label("In Second look");
    h.get_by_label("ages.csv (2 values)");
    assert!(h.query_by_label_contains("follow-up.csv").is_none());
    // The same patients' slides.
    run(&mut h, "go.projects", json!({ "tab": "slides" }));
    settle(&mut h);
    h.get_by_label("12 of 25");
    std::fs::remove_dir_all(dir).ok();
}

/// What Patina measured on the slides stands beside the patients' own
/// numbers: as a chart, in the plot, as a column and in the saved table. Two
/// slides of one patient stay two numbers.
#[test]
fn cells_on_slides_are_counted_into_the_patient_data() {
    use patina_core::detection::{Detection, Detections};
    use patina_core::project::{ProjectStore, SlideQuery, SlideUpdate};
    let dir = temp_dir("patient-cells");
    let mut h = with_patients(&dir);
    let store = patina_project::LocalStore::open_library(dir.join("library.db"), "me").unwrap();
    let infos = pollster::block_on(store.list_projects()).unwrap();
    let lung = infos.iter().find(|p| p.name == "Lung study").unwrap();
    let slides = pollster::block_on(store.query_slides(&lung.id, &SlideQuery::default())).unwrap();
    // Cells on all but one slide, a tumour outlined on all but two of them.
    for (i, s) in slides.iter().enumerate().skip(1) {
        let size = SlideUpdate {
            pixel_size: Some(Some([1.0, 1.0])),
            ..SlideUpdate::default()
        };
        pollster::block_on(store.update_slide(&lung.id, &s.id, size)).unwrap();
        let mut cells = Detections::new();
        let at = |k: usize| (100.0 + 20.0 * k as f32, 100.0);
        let rows = (0..4 + i).map(|k| {
            let (x, y) = at(k);
            let class = if k % 2 == 0 { "Tumor" } else { "Immune cells" };
            let d = Detection {
                nucleus: vec![[x - 4.0, y - 4.0], [x + 4.0, y - 4.0], [x, y + 4.0]],
                class: Some(class.into()),
                ..Detection::default()
            };
            (d, vec![])
        });
        cells.append(&[], rows.collect());
        cells
            .runs
            .push(json!({ "model": "A model", "region": [0.0, 0.0, 512.0, 512.0] }));
        let p = &lung.id;
        pollster::block_on(store.save_detections(p, &s.id, Some(cells.encode()))).unwrap();
        if i > 2 {
            let ring = [[0, 0], [500, 0], [500, 500], [0, 500], [0, 0]];
            let outline = json!({ "type": "FeatureCollection", "features": [{
                "type": "Feature", "id": format!("tumour-{i}"),
                "geometry": { "type": "Polygon", "coordinates": [ring] },
                "properties": { "objectType": "annotation", "classification": { "name": "Tumor" } },
            }] });
            pollster::block_on(store.save_annotations(p, &s.id, outline, 0)).unwrap();
        }
    }
    let n = slides.len();

    // An agent.
    let r = run(&mut h, "clinical.count-cells", json!({ "within": "Tumor" }));
    assert_eq!(r["slides"], n - 3, "{r}");
    assert_eq!(r["left_out_count"], 3, "{r}");
    let why = r["left_out"].to_string();
    assert!(
        why.contains("no cells") && why.contains("outlined as Tumor"),
        "{why}"
    );
    assert_eq!(r["no_density_count"], 0, "{r}");
    let t = run(&mut h, "clinical.tables", json!({}));
    let units = &t.as_array().unwrap().last().unwrap()["measured"]["units"];
    assert_eq!(units["All cells: density"], "per mm²", "{t}");
    run(&mut h, "edit.undo", json!({}));
    let t = run(&mut h, "clinical.tables", json!({}));
    assert!(!t.to_string().contains("cells-in-Tumor"), "undone: {t}");

    // A person.
    run(&mut h, "go.projects", json!({ "tab": "summary" }));
    settle(&mut h);
    h.get_by_label_contains("Where the values come from")
        .scroll_to_me();
    settle(&mut h);
    h.get_by_label_contains("Where the values come from")
        .click();
    settle(&mut h);
    h.get_by_role_and_label(Role::Button, "Count cells on slides…")
        .scroll_to_me();
    settle(&mut h);
    h.get_by_role_and_label(Role::Button, "Count cells on slides…")
        .click();
    settle(&mut h);
    h.get_by_role_and_label(Role::ComboBox, "Which cells")
        .click();
    h.run_steps(3);
    h.get_by_role_and_label(Role::Button, "Only those in outlines of Tumor")
        .click();
    h.run_steps(3);
    h.get_by_role_and_label(Role::Button, "Count").click();
    let done = format!("Counted the cells of {} slides.", n - 3);
    for _ in 0..200 {
        h.run_steps(1);
        if h.query_by_label(&done).is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    h.get_by_label(&done);
    settle(&mut h);
    snapshot(&mut h, "patients_count_cells");
    h.get_by_role_and_label(Role::Button, "Close").click();
    settle(&mut h);
    let t = run(&mut h, "clinical.tables", json!({}));
    assert!(t.to_string().contains("cells-in-Tumor"), "{t}");
}

#[test]
fn measured_numbers_are_charted_plotted_and_saved() {
    use patina_core::clinical::{Measured, Row, Table};
    use patina_core::project::{ProjectStore, SlideQuery};
    const CHECKED: &str = "Outline checked by a person";
    let dir = temp_dir("patient-measured");
    let mut h = with_patients(&dir);
    run(
        &mut h,
        "project.register-slides",
        json!({ "slides": [{ "path": "patina:synthetic?size=4096x512", "name": "P0 second", "case": "P0" }] }),
    );
    let store = patina_project::LocalStore::open_library(dir.join("library.db"), "me").unwrap();
    let infos = pollster::block_on(store.list_projects()).unwrap();
    let lung = infos.iter().find(|p| p.name == "Lung study").unwrap();
    let slides = pollster::block_on(store.query_slides(&lung.id, &SlideQuery::default())).unwrap();
    let row = |(i, s): (usize, &patina_core::project::Slide)| Row {
        patient: s.value("Case").unwrap().into(),
        sample: String::new(),
        values: vec![
            s.id.to_string(),
            "A model".into(),
            if i % 2 == 0 { "yes" } else { "no" }.into(),
            format!("{}", 900 + (i * 733) % 4000),
        ],
    };
    let table = Table {
        id: "cells".into(),
        name: "Tumour on H&E".into(),
        headers: ["Slide", "Outlined by", CHECKED, "Cell density"]
            .map(String::from)
            .to_vec(),
        // Not the last three.
        rows: slides.iter().enumerate().skip(3).map(row).collect(),
        measured: Some(Measured {
            by: "Patina".into(),
            version: "1.0".into(),
            scan_column: "Slide".into(),
            outlines_column: "Outlined by".into(),
            groups: None,
            counted: None,
            checked_column: CHECKED.into(),
            units: [("Cell density".to_owned(), "per mm²".to_owned())].into(),
        }),
        ..Table::default()
    };
    pollster::block_on(store.save_clinical(&lung.id, &table)).unwrap();

    run(&mut h, "go.projects", json!({ "tab": "summary" }));
    settle(&mut h);
    // Age is the only number, so there is nothing to set it against.
    assert!(h.query_by_label("Patient by patient").is_none());
    h.get_by_role_and_label(Role::ComboBox, "Add a measurement")
        .click();
    h.run_steps(3);
    h.get_by_role_and_label(Role::Button, "Cell density, per mm²")
        .click();
    settle(&mut h);
    h.get_by_label_contains("Measured by Patina 1.0 on 22 slides.");
    h.get_by_label_contains("Cell density, Tumour on H&E, per mm² against");
    snapshot(&mut h, "patients_measured");
    h.get_by_label_contains("Cell density, Tumour on H&E, per mm² against")
        .scroll_to_me();
    settle(&mut h);
    snapshot(&mut h, "patients_plot");
    // Somewhere in the plot there is a dot, and it opens its patient.
    let plot = h
        .get_by_label_contains("Cell density, Tumour on H&E, per mm² against")
        .rect();
    let spots = (0..12).flat_map(|y| (0..30).map(move |x| (x, y)));
    for (x, y) in spots {
        let at = plot.min + egui::vec2(50.0 + 20.0 * x as f32, 10.0 + 20.0 * y as f32);
        h.hover_at(at);
        h.run_steps(1);
        let said = |i| h.query_by_label_contains(&format!("P{i}: ")).is_some();
        if (0..24).any(said) {
            h.drag_at(at);
            h.run_steps(1);
            h.drop_at(at);
            break;
        }
    }
    settle(&mut h);
    h.get_by_label("Previous");
    h.get_by_label("Measured");
    // Issue 965: the slide it was measured on goes by its name, and opens.
    h.get_by_label("Tumour on H&E (4 values)").click();
    settle(&mut h);
    let link = h.get_by_role(Role::Link);
    let link = NodeT::accesskit_node(&link).label().unwrap();
    assert!(slides.iter().any(|s| s.name == link), "{link}");
    h.get_by_label("All patients").click();
    settle(&mut h);

    run(&mut h, "go.projects", json!({ "tab": "patients" }));
    settle(&mut h);
    h.get_by_label("Cell density, Tumour on H&E (per mm²)");
    // Issue 1038: what nobody checked was measured all the same.
    assert!(h.query_by_label("not checked").is_none());
    h.get_by_role_and_label(Role::CheckBox, "Only what a person checked")
        .click();
    settle(&mut h);
    assert!(h.query_all_by_label("not checked").count() > 5);
    h.get_by_label_contains("“Not checked” was measured, but no person checked it");
    h.get_by_label("Stop showing Cell density, Tumour on H&E")
        .click();
    settle(&mut h);
    assert!(h.query_by_label_contains("Cell density").is_none());

    // The same as a file, for an agent that says where.
    let density = "measured:cells/Cell density";
    let file = dir.join("patients.csv");
    let saved = run(
        &mut h,
        "clinical.export",
        json!({ "path": file, "measured": [density], "sort": density, "down": true }),
    );
    assert_eq!(saved["patients"], 24, "{saved}");
    let text = std::fs::read_to_string(&file).unwrap();
    let head = text.lines().next().unwrap();
    assert!(
        head.contains("\"Cell density, Tumour on H&E (per mm²)\""),
        "{head}"
    );
    assert!(head.starts_with("\u{feff}Patient,"), "{head}");
    let sum = run(
        &mut h,
        "clinical.summary",
        json!({ "measured": [density], "x": "age", "y": density, "checked": true }),
    );
    assert_eq!(sum["points"].as_array().unwrap().len(), 11, "{sum}");
    std::fs::remove_dir_all(dir).ok();
}
