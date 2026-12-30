//! Cell detection in the app: the Analyze menu, a background run with
//! progress, the overlay and measurement table, export and import, and
//! detections saved with a project. Uses the tiny fixed-weight model from
//! `crates/patina-analysis/tests/fixtures`, so no real weights are needed.

use crate::common;

use egui_kittest::kittest::Queryable;
use egui_kittest::{Harness, SnapshotOptions};
use patina_app::{AutomationCmd as Cmd, Source, StartOptions, ViewerApp};
use serde_json::{Value, json};

const SIZE: egui::Vec2 = egui::vec2(1024.0, 640.0);

fn models() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../patina-analysis/tests/fixtures")
}

fn harness(options: StartOptions) -> Harness<'static, ViewerApp> {
    let options = StartOptions {
        models: vec![models()],
        ..options
    };
    Harness::builder()
        .with_size(SIZE)
        .with_pixels_per_point(1.0)
        .wgpu_setup(common::shared_gpu())
        .build_eframe(move |cc| ViewerApp::new(cc, options))
}

fn settle(h: &mut Harness<'_, ViewerApp>) {
    for _ in 0..6000 {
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
        let opts = SnapshotOptions::new()
            .threshold(2.0)
            .max_failed_pixels((SIZE.x * SIZE.y * 0.002) as usize);
        h.snapshot_options(name, &opts);
    } else {
        let _ = h.render();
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

/// A 4000 x 3000 pixel rectangle of the multiplex demo (1000 x 750 at the
/// tiny model's 1 µm pixels).
const RECT: [f64; 4] = [20_000.0, 15_000.0, 4_000.0, 3_000.0];

fn detect(h: &mut Harness<'_, ViewerApp>) -> Value {
    let started = run(
        h,
        "analysis.detect",
        json!({ "detector": "tiny-stardist", "rect": RECT }),
    );
    assert_eq!(started["state"], "running", "{started}");
    settle(h);
    let status = run(h, "analysis.status", json!({}));
    assert_eq!(status["state"], "done", "{status}");
    run(h, "detections.summary", json!({}))
}

#[test]
fn detects_cells_and_shows_the_table() {
    let mut h = harness(StartOptions {
        demo_multiplex: true,
        ..Default::default()
    });
    settle(&mut h);

    let list = run(&mut h, "analysis.detectors", json!({}));
    let tiny = list["detectors"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["id"] == "tiny-stardist")
        .unwrap_or_else(|| panic!("{list}"));
    assert_eq!(tiny["available"], true, "{tiny}");

    // The Analyze menu opens the dialog.
    h.get_by_label("Analyze").click();
    h.run_steps(2);
    h.get_by_label_contains("Detect cells…").click();
    h.run_steps(3);
    assert!(
        h.query_all_by_label("Detect cells").count() == 2,
        "the dialog's title and its main button"
    );
    assert!(h.query_by_label("Cancel").is_some());
    h.get_by_label("Cancel").click();
    h.run_steps(2);
    assert!(h.query_all_by_label("Detect cells").count() == 0);

    let summary = detect(&mut h);
    let n = summary["count"].as_u64().unwrap();
    assert!(n > 0, "{summary}");
    assert_eq!(summary["cells"], n, "cells grown around every nucleus");
    assert_eq!(summary["runs"][0]["detector"], "tiny-stardist");
    assert_eq!(summary["runs"][0]["channel"], "DAPI");
    let names: Vec<&str> = summary["measurements"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"Nucleus: Area µm^2"), "{names:?}");
    assert!(names.contains(&"Cell: CD8 mean"), "{names:?}");

    // Every detection's centroid is inside the rectangle.
    let table = run(&mut h, "detections.table", json!({ "limit": 1000 }));
    for r in table["rows"].as_array().unwrap() {
        let (x, y) = (
            r["centroid"][0].as_f64().unwrap(),
            r["centroid"][1].as_f64().unwrap(),
        );
        assert!((RECT[0]..RECT[0] + RECT[2]).contains(&x), "{r}");
        assert!((RECT[1]..RECT[1] + RECT[3]).contains(&y), "{r}");
    }
    assert_eq!(table["total"], n);

    // Running again replaces what is in the region instead of adding.
    let again = detect(&mut h);
    assert_eq!(again["count"], n);

    // The table and overlay are visible; centre on the first cell.
    let st = h.state().state_json();
    assert_eq!(st["detections"], n, "{st}");
    // The table's heading gives the count.
    let label = format!("{n} detections");
    assert!(h.query_by_label(&label).is_some(), "{label}");
    assert!(h.query_by_label("Export CSV…").is_some());
    run(
        &mut h,
        "detections.select",
        json!({ "index": 0, "center": true }),
    );
    h.state_mut().automate(Cmd::ZoomNative);
    settle(&mut h);
    // The layer list: one card for the run, whose legend holds only what is
    // on the slide; untyped cells say so and offer the gating panel.
    assert!(h.query_by_label("Unclassified").is_some());
    assert!(h.query_by_label("Classify cells by markers…").is_some());
    assert!(
        h.query_by_label("Necrosis").is_none(),
        "empty drawing classes stay in the toolbar picker"
    );
    // How many steps the run took depends on the machine: a quick one still
    // has its message up ("155 objects in 3.2 s"), over the cells.
    let saying = |h: &Harness<'_, ViewerApp>| h.query_all_by_label_contains(" objects in ").count();
    for _ in 0..200 {
        if saying(&h) == 0 {
            break;
        }
        h.step();
    }
    assert_eq!(saying(&h), 0, "the run's message goes by itself");
    snapshot(&mut h, "detections");
    let rec = run(&mut h, "layers.describe", json!({ "id": "detections" }));
    assert_eq!(rec["made_by"], "Cell detection in Patina", "{rec}");
    assert_eq!(rec["count"], n);
    assert!(
        rec["method"].as_str().unwrap().contains("tiny-stardist"),
        "{rec}"
    );
    assert!(
        rec["measurements"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m == "Nucleus: Area µm^2"),
        "{rec}"
    );

    // Classify, export, clear and import back.
    let c = run(
        &mut h,
        "detections.classify",
        json!({ "measurement": "Nucleus: Area µm^2", "threshold": 0.0 }),
    );
    assert_eq!(c["Positive"], n);
    h.run_steps(3);
    assert!(
        h.query_all_by_label("Positive").count() >= 1,
        "the legend follows the classes"
    );
    assert!(h.query_by_label("Unclassified").is_none());
    // #754: the record says what they were classified by.
    let rec = run(&mut h, "layers.describe", json!({ "id": "detections" }));
    let by = rec["classified_by"].as_str().unwrap_or_default();
    let want = format!("Nucleus: Area µm² at or above 0: {n} Positive; below: 0 Negative (by ");
    assert!(by.starts_with(&want), "{rec}");
    let beside_the_counts = format!("Classified by {want}");
    assert!(h.query_by_label_contains(&beside_the_counts).is_some());
    let s = run(&mut h, "detections.summary", json!({}));
    assert_eq!(s["classified_by"][0]["cells"][""], json!([n, 0]), "{s}");
    run(&mut h, "edit.undo", json!({}));
    let rec = run(&mut h, "layers.describe", json!({ "id": "detections" }));
    assert!(rec["classified_by"].is_null(), "{rec}");
    h.run_steps(2);
    assert!(h.query_by_label_contains(&beside_the_counts).is_none());
    run(&mut h, "edit.redo", json!({}));
    let dir = temp_dir("detections");
    let csv = dir.join("cells.csv");
    let geo = dir.join("cells.geojson");
    run(
        &mut h,
        "detections.export-csv",
        json!({ "path": csv.to_str().unwrap() }),
    );
    let text = std::fs::read_to_string(&csv).unwrap();
    assert_eq!(text.lines().count() as u64, n + 1);
    assert!(text.starts_with("Image,Object ID,Object type,Classification"));
    run(
        &mut h,
        "detections.export-geojson",
        json!({ "path": geo.to_str().unwrap() }),
    );
    run(&mut h, "detections.clear", json!({}));
    assert_eq!(run(&mut h, "detections.summary", json!({}))["count"], 0);
    run(
        &mut h,
        "detections.import-geojson",
        json!({ "path": geo.to_str().unwrap() }),
    );
    let back = run(&mut h, "detections.summary", json!({}));
    assert_eq!(back["count"], n);
    assert_eq!(back["classes"]["Positive"], n, "{back}");
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn cancelling_keeps_the_detections_as_they_were() {
    let mut h = harness(StartOptions {
        demo_multiplex: true,
        ..Default::default()
    });
    settle(&mut h);
    run(
        &mut h,
        "analysis.detect",
        json!({ "detector": "tiny-stardist", "whole_slide": true }),
    );
    let status = run(&mut h, "analysis.status", json!({}));
    assert_eq!(status["state"], "running");
    run(&mut h, "analysis.cancel", json!({}));
    settle(&mut h);
    let status = run(&mut h, "analysis.status", json!({}));
    assert_eq!(status["state"], "cancelled", "{status}");
    assert_eq!(run(&mut h, "detections.summary", json!({}))["count"], 0);
}

#[test]
fn detections_are_saved_with_the_project() {
    let dir = temp_dir("analysis-project");
    let mut h = harness(StartOptions {
        config_dir: Some(dir.join("config")),
        ..Default::default()
    });
    settle(&mut h);
    // The project lives in the slide library in the settings folder.
    run(&mut h, "project.new", json!({ "name": "Cells" }));
    run(
        &mut h,
        "project.add-slides",
        json!({ "paths": ["patina:demo-multiplex"] }),
    );
    let slides = run(&mut h, "project.list-slides", json!({}));
    let id = slides["slides"][0]["id"].as_str().unwrap().to_owned();
    run(&mut h, "project.open-slide", json!({ "slide": id }));
    settle(&mut h);
    let n = detect(&mut h)["count"].as_u64().unwrap();
    assert!(n > 0);
    run(&mut h, "project.close", json!({}));
    settle(&mut h);

    let mut h = harness(StartOptions {
        project: Some("Cells".into()),
        config_dir: Some(dir.join("config")),
        ..Default::default()
    });
    settle(&mut h);
    run(&mut h, "project.open-slide", json!({ "slide": id }));
    settle(&mut h);
    let back = run(&mut h, "detections.summary", json!({}));
    assert_eq!(back["count"], n, "{back}");
    assert_eq!(back["runs"][0]["detector"], "tiny-stardist");
    std::fs::remove_dir_all(dir).ok();
}

/// The example extension, compiled in with `--features ext-example`,
/// adds a detector and a command through the same registry.
#[cfg(feature = "ext-example")]
#[test]
fn the_example_extension_adds_a_detector_and_a_command() {
    let mut h = harness(StartOptions {
        demo_multiplex: true,
        ..Default::default()
    });
    settle(&mut h);
    let list = run(&mut h, "analysis.detectors", json!({}));
    assert!(
        list["detectors"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["id"] == "example.threshold-nuclei"),
        "{list}"
    );
    let started = run(
        &mut h,
        "analysis.detect",
        json!({ "detector": "example.threshold-nuclei", "rect": RECT }),
    );
    assert_eq!(started["state"], "running", "{started}");
    settle(&mut h);
    let status = run(&mut h, "analysis.status", json!({}));
    assert_eq!(status["state"], "done", "{status}");
    let counts = run(&mut h, "example.class-counts", json!({}));
    assert!(counts["total"].as_u64().unwrap() > 0, "{counts}");
}

/// A folder laid out like the models release: the tiny model and its
/// manifest.
fn model_source(dir: &std::path::Path) -> std::path::PathBuf {
    use patina_analysis::fetch::{FileEntry, Manifest, Offer, sha256_file};
    let src = dir.join("mirror");
    std::fs::create_dir_all(&src).unwrap();
    let mut files = Vec::new();
    for f in ["tiny-stardist.json", "tiny-stardist.onnx"] {
        std::fs::copy(models().join(f), src.join(f)).unwrap();
        files.push(FileEntry {
            name: f.into(),
            url: None,
            size: std::fs::metadata(src.join(f)).unwrap().len(),
            sha256: sha256_file(&src.join(f)).unwrap(),
        });
    }
    let m = Manifest {
        version: 1,
        models: vec![Offer {
            name: "tiny-stardist".into(),
            title: "Tiny test model".into(),
            licence: "CC0-1.0".into(),
            training_data_licence: String::new(),
            files,
            card: None,
            gated: None,
        }],
    };
    std::fs::write(src.join("models.json"), serde_json::to_string(&m).unwrap()).unwrap();
    src
}

#[test]
fn models_download_into_the_chosen_data_folder() {
    let dir = temp_dir("download");
    let src = model_source(&dir);
    let data = dir.join("my data");
    // No --models here: the model must come from the download.
    let options = StartOptions {
        config_dir: Some(dir.join("config")),
        ..Default::default()
    };
    let mut h = Harness::builder()
        .with_size(SIZE)
        .with_pixels_per_point(1.0)
        .wgpu_setup(common::shared_gpu())
        .build_eframe(move |cc| ViewerApp::new(cc, options));
    settle(&mut h);

    let f = run(
        &mut h,
        "settings.data-folder",
        json!({ "path": data.to_str().unwrap() }),
    );
    assert_eq!(f["from"], "settings", "{f}");
    assert!(
        f["models"]
            .as_str()
            .unwrap()
            .starts_with(data.to_str().unwrap())
    );
    // The choice is saved in the settings.
    let saved = std::fs::read_to_string(dir.join("config/settings.json")).unwrap();
    assert!(saved.contains("my data"), "{saved}");

    let offer = run(
        &mut h,
        "analysis.list-models",
        json!({ "source": src.to_str().unwrap() }),
    );
    assert_eq!(offer["models"][0]["name"], "tiny-stardist");
    assert_eq!(offer["models"][0]["installed"], false);

    let started = run(
        &mut h,
        "analysis.download-models",
        json!({ "source": src.to_str().unwrap() }),
    );
    assert_eq!(started["state"], "running", "{started}");
    settle(&mut h);
    let status = run(&mut h, "analysis.download-status", json!({}));
    assert_eq!(status["state"], "done", "{status}");
    assert!(data.join("models/tiny-stardist.onnx").is_file());
    let list = run(&mut h, "analysis.detectors", json!({}));
    assert!(
        list["detectors"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["id"] == "tiny-stardist"),
        "{list}"
    );

    // The dialog opens from the Analyze menu.
    h.get_by_label("Analyze").click();
    h.run_steps(2);
    h.get_by_label_contains("Download models").click();
    h.run_steps(3);
    assert!(h.query_by_label("Download").is_some());

    run(&mut h, "settings.data-folder", json!({ "reset": true }));
    std::fs::remove_dir_all(dir).ok();
}

/// Issue #836: "Classify cells by markers…" and Analyze > Gating panel only
/// apply to multiplex slides with marker channels, not brightfield slides.
#[test]
fn gating_offer_and_menu_are_off_on_brightfield_slides() {
    use egui_kittest::kittest::NodeT;

    let dir = temp_dir("brightfield-gating");
    let geo = dir.join("measured-cells.geojson");
    std::fs::write(
        &geo,
        serde_json::to_string(&json!({
            "type": "FeatureCollection",
            "features": [{
                "type": "Feature",
                "geometry": {
                    "type": "Polygon",
                    "coordinates": [[[100.0, 100.0], [112.0, 100.0], [112.0, 112.0], [100.0, 112.0], [100.0, 100.0]]]
                },
                "properties": {
                    "objectType": "cell",
                    "measurements": { "Nucleus: Area µm^2": 32.0 }
                }
            }]
        }))
        .unwrap(),
    )
    .unwrap();

    // 1. Brightfield demo slide with unclassified, measured cells.
    let mut h = harness(StartOptions {
        demo: true,
        ..Default::default()
    });
    settle(&mut h);
    run(
        &mut h,
        "detections.import-geojson",
        json!({ "path": geo.to_str().unwrap() }),
    );
    run(&mut h, "view.mode", json!({ "mode": "cells" }));
    h.run_steps(4);

    assert!(
        h.query_by_label("Classify cells by markers…").is_none(),
        "brightfield Cells card should not offer marker gating"
    );
    assert!(h.query_by_label("Select and plot").is_some());

    // Analyze > Gating panel is disabled with a reason and invoking it fails
    // without silently ticking GatingPanel.
    let err = h
        .state_mut()
        .invoke("multiplex.panel", &json!({}), Source::Agent)
        .unwrap_err();
    assert!(
        err.contains("multiplex") && err.contains("brightfield"),
        "{err}"
    );
    assert!(
        h.state().state_json()["hidden_layers"]
            .to_string()
            .contains("GatingPanel")
    );
    h.get_by_label("Analyze").click();
    h.run_steps(2);
    let menu_item = h.get_by_label_contains("Gating panel");
    assert!(
        menu_item.accesskit_node().is_disabled(),
        "Analyze > Gating panel should be disabled on a brightfield slide"
    );

    // 2. Multiplex slide: the offer appears and opens the gating panel.
    run(&mut h, "file.demo-multiplex", json!({}));
    settle(&mut h);
    run(
        &mut h,
        "detections.import-geojson",
        json!({ "path": geo.to_str().unwrap() }),
    );
    run(&mut h, "view.mode", json!({ "mode": "cells" }));
    h.run_steps(4);
    h.get_by_label("Classify cells by markers…").click();
    h.run_steps(4);
    assert!(
        !h.state().state_json()["hidden_layers"]
            .to_string()
            .contains("GatingPanel")
    );
    assert!(h.query_by_label("Markers and gates").is_some());

    std::fs::remove_dir_all(dir).ok();
}

/// Issue #896: classes without an explicit colour each get a distinct colour
/// in `detections.summary` (which drives the Look card legend) and on the
/// slide, while cells without a class stay grey.
#[test]
fn unnamed_cell_classes_get_distinct_colours_in_legend_and_slide() {
    let dir = temp_dir("class-colours");
    let geo = dir.join("lung-cells.geojson");
    let four = [
        "Epithelial cells",
        "Macrophages",
        "Endothelial cells",
        "Unclassified cells",
    ];
    let cell = |x: f64, class: Option<&str>| {
        let mut props = json!({ "objectType": "cell" });
        if let Some(name) = class {
            props["classification"] = json!({ "name": name });
        }
        json!({
            "type": "Feature",
            "geometry": {
                "type": "Polygon",
                "coordinates": [[[x, 100.0], [x + 10.0, 100.0], [x + 10.0, 110.0], [x, 110.0], [x, 100.0]]]
            },
            "properties": props
        })
    };
    let features: Vec<Value> = four
        .iter()
        .enumerate()
        .map(|(i, &c)| cell(100.0 + i as f64 * 20.0, Some(c)))
        .chain([cell(200.0, None)])
        .collect();
    std::fs::write(
        &geo,
        serde_json::to_string(&json!({ "type": "FeatureCollection", "features": features }))
            .unwrap(),
    )
    .unwrap();

    let mut h = harness(StartOptions {
        demo_multiplex: true,
        ..Default::default()
    });
    settle(&mut h);
    run(
        &mut h,
        "detections.import-geojson",
        json!({ "path": geo.to_str().unwrap() }),
    );
    h.run_steps(3);

    let summary = run(&mut h, "detections.summary", json!({}));
    assert_eq!(summary["count"], 5, "{summary}");
    let colors = summary["colors"].as_object().unwrap();
    // Cells without a class must be neutral grey (#a8aab2), never green.
    assert_eq!(colors[""], "#a8aab2", "{summary}");
    // Every one of the four unnamed classes gets its own distinct, non-grey colour.
    let mut seen = std::collections::HashSet::new();
    for name in four {
        let hex = colors[name]
            .as_str()
            .unwrap_or_else(|| panic!("missing colour for {name}: {summary}"));
        assert!(hex.starts_with('#') && hex.len() == 7, "{name}: {hex}");
        assert_ne!(hex, "#a8aab2", "{name} should not be untyped grey");
        assert!(
            seen.insert(hex.to_owned()),
            "duplicate colour {hex} among {colors:?}"
        );
    }

    // Colours stay unchanged while the slide is open (including after toggling
    // a class off and back on).
    run(
        &mut h,
        "detections.show-class",
        json!({ "class": "Macrophages", "shown": false }),
    );
    let after = run(&mut h, "detections.summary", json!({}));
    assert_eq!(after["colors"], summary["colors"]);

    std::fs::remove_dir_all(dir).ok();
}
