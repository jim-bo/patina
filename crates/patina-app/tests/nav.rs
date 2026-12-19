//! Getting around with the rail: Home over an open slide, Projects, Work,
//! back and forward. See `tests/ui.rs` for how the harness and snapshots
//! work.

mod common;

use egui_kittest::kittest::Queryable;
use egui_kittest::{Harness, SnapshotOptions};
use patina_app::{Source, StartOptions, ViewerApp};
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

fn place(h: &mut Harness<'_, ViewerApp>) -> String {
    run(h, "go.where", json!({}))["place"]
        .as_str()
        .unwrap()
        .to_owned()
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

/// The bug this slice fixes: with a slide open there was no way back to
/// the start screen. Home now shows over the slide, which stays open.
#[test]
fn home_shows_over_an_open_slide_and_back_returns() {
    let mut h = harness(StartOptions::default());
    settle(&mut h);
    assert_eq!(place(&mut h), "home");
    // No slide yet: the Viewer cannot be gone to.
    assert!(
        h.state_mut()
            .invoke("go.viewer", &json!({}), Source::Agent)
            .is_err()
    );
    run(&mut h, "file.demo", json!({}));
    settle(&mut h);
    assert_eq!(place(&mut h), "viewer");

    h.get_by_label("Home").click();
    settle(&mut h);
    assert_eq!(place(&mut h), "home");
    assert_ne!(
        h.state().state_json()["slide"],
        Value::Null,
        "slide stays open"
    );
    h.get_by_label("Try the demo slide");
    snapshot(&mut h, "nav_home_over_slide");
    h.get_by_label("Continue with Synthetic slide").click();
    settle(&mut h);
    assert_eq!(place(&mut h), "viewer");
    run(&mut h, "go.home", json!({}));
    settle(&mut h);

    // Back to the slide with the rail, then Home again with Back.
    h.get_by_label("Viewer").click();
    settle(&mut h);
    assert_eq!(place(&mut h), "viewer");
    h.get_by_label("Back").click();
    settle(&mut h);
    assert_eq!(place(&mut h), "home");
    let w = run(&mut h, "go.where", json!({}));
    assert_eq!(w["forward"], true);
    run(&mut h, "go.forward", json!({}));
    settle(&mut h);
    assert_eq!(place(&mut h), "viewer");
}

#[test]
fn rail_moves_between_projects_work_and_the_slide() {
    let dir = temp_dir("nav");
    let mut h = harness(StartOptions {
        config_dir: Some(dir.clone()),
        ..Default::default()
    });
    settle(&mut h);
    run(&mut h, "project.new", json!({ "name": "Tonsil cohort" }));
    run(
        &mut h,
        "project.add-slides",
        json!({ "paths": ["patina:demo"] }),
    );
    settle(&mut h);
    assert_eq!(place(&mut h), "projects");
    let slides = run(&mut h, "project.list-slides", json!({}));
    let slide = slides["slides"][0]["id"].as_str().unwrap().to_owned();
    run(&mut h, "project.open-slide", json!({ "slide": slide }));
    settle(&mut h);
    assert_eq!(place(&mut h), "viewer");
    // The breadcrumb leads back to the project.
    h.get_by_label("Tonsil cohort").click();
    settle(&mut h);
    assert_eq!(place(&mut h), "projects");

    h.get_by_label("Work").click();
    settle(&mut h);
    assert_eq!(place(&mut h), "work");
    h.get_by_label("My work");
    snapshot(&mut h, "nav_work");

    // Opening a slide from anywhere leaves Work for the Viewer.
    run(&mut h, "go.projects", json!({}));
    settle(&mut h);
    assert_eq!(place(&mut h), "projects");
    run(&mut h, "go.viewer", json!({}));
    settle(&mut h);
    assert_eq!(place(&mut h), "viewer");
    run(&mut h, "go.work", json!({}));
    settle(&mut h);
    run(&mut h, "project.open-slide", json!({ "slide": slide }));
    settle(&mut h);
    assert_eq!(place(&mut h), "viewer");
    std::fs::remove_dir_all(dir).ok();
}
