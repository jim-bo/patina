//! Projects in the real app: the browser, commands as agents run them, and
//! annotations and display settings that survive closing and reopening.
//! See `tests/ui.rs` for how the harness and snapshots work.

use egui_kittest::kittest::Queryable;
use egui_kittest::{Harness, SnapshotOptions};
use patina_app::{AutomationCmd as Cmd, Source, StartOptions, ViewerApp};
use serde_json::{Value, json};

const SIZE: egui::Vec2 = egui::vec2(1024.0, 640.0);

fn harness(options: StartOptions) -> Harness<'static, ViewerApp> {
    Harness::builder()
        .with_size(SIZE)
        .with_pixels_per_point(1.0)
        .wgpu()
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
