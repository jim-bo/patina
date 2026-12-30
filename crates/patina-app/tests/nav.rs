//! Getting around with the rail: Home over an open slide, Projects, Work,
//! back and forward. See `tests/ui.rs` for how the harness and snapshots
//! work.

use crate::common;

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

/// Slice 2: what is made from a project's slides is found inside the
/// project, on its tabs.
#[test]
fn project_tabs_hold_results_figures_workflows_and_details() {
    let dir = temp_dir("tabs");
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
    let slides = run(&mut h, "project.list-slides", json!({}));
    let slide = slides["slides"][0]["id"].as_str().unwrap().to_owned();
    run(
        &mut h,
        "project.set-metadata",
        json!({ "slides": [slide], "pairs": {"Tissue mm2": "12.3456789", "Blur %": "4"}, "source": "qc" }),
    );
    run(
        &mut h,
        "project.set-metadata",
        json!({ "slides": [slide], "pairs": {"Stain": "H&E"} }),
    );
    settle(&mut h);
    let w = run(&mut h, "go.where", json!({}));
    assert_eq!(w["tab"], "slides");
    assert_eq!(w["tabs"].as_array().unwrap().len(), 8);

    // Results: what QC wrote, not what a person typed.
    h.get_by_label("Results").click();
    settle(&mut h);
    assert_eq!(run(&mut h, "go.where", json!({}))["tab"], "results");
    h.get_by_label("Tissue mm2");
    h.get_by_label("12.3457");
    assert!(
        h.query_by_label("Stain").is_none(),
        "typed metadata is not a result"
    );
    snapshot(&mut h, "project_tab_results");

    // Figures: none yet; one made from the project's slide shows up.
    h.get_by_label("Figures").click();
    settle(&mut h);
    h.get_by_label("No figures use this project's slides yet.");
    // A figure started in the project belongs to it before it has panels.
    run(&mut h, "figure.new", json!({ "name": "Draft figure" }));
    run(&mut h, "figure.mode", json!({ "close": true }));
    run(&mut h, "go.projects", json!({ "tab": "figures" }));
    settle(&mut h);
    h.get_by_label("Draft figure");
    run(&mut h, "project.open-slide", json!({ "slide": slide }));
    settle(&mut h);
    run(&mut h, "figure.new", json!({ "name": "Tonsil overview" }));
    run(&mut h, "figure.add", json!({}));
    run(&mut h, "figure.mode", json!({ "close": true }));
    settle(&mut h);
    run(&mut h, "go.projects", json!({}));
    settle(&mut h);
    assert_eq!(run(&mut h, "go.where", json!({}))["tab"], "figures");
    h.get_by_label("Tonsil overview");
    h.get_by_label("Draft figure");
    assert_eq!(h.query_all_by_label("Open").count(), 2);

    // Studies live on a server project.
    h.get_by_label("Studies").click();
    settle(&mut h);
    h.get_by_label("Reader studies run on a server project.");

    // Workflows: the progress, in the tab rather than a window. (The
    // Workflows menu shares the tab's name, so go there by command.)
    run(&mut h, "go.projects", json!({ "tab": "workflows" }));
    settle(&mut h);
    assert!(
        h.query_by_label("Workflow progress: Tonsil cohort")
            .is_none()
    );
    h.get_by_label_contains("No workflow set up yet");
    // It names the button that sets one up, and Details has it.
    h.get_by_label_contains("Set up workflow");

    // Details: what the right panel shows with nothing selected.
    run(&mut h, "go.projects", json!({ "tab": "details" }));
    settle(&mut h);
    h.get_by_label("Add folder of slides…");
    h.get_by_label("Set up workflow…");
    assert!(
        h.state_mut()
            .invoke("go.projects", &json!({ "tab": "nope" }), Source::Agent)
            .is_err()
    );
    std::fs::remove_dir_all(dir).ok();
}

/// Slice 3: one switcher for what the Viewer does, one panel per mode,
/// and a drawer of the project's slides for Compare.
#[test]
fn viewer_modes_switch_and_compare_fills_from_the_drawer() {
    let dir = temp_dir("modes");
    let mut h = harness(StartOptions {
        config_dir: Some(dir.clone()),
        ..Default::default()
    });
    settle(&mut h);
    run(&mut h, "project.new", json!({ "name": "Tonsil cohort" }));
    run(
        &mut h,
        "project.add-slides",
        json!({ "paths": ["patina:demo", "patina:demo-multiplex"] }),
    );
    settle(&mut h);
    let slides = run(&mut h, "project.list-slides", json!({}));
    let first = slides["slides"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == "Demo slide")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    run(&mut h, "project.open-slide", json!({ "slide": first }));
    settle(&mut h);
    let mode = |h: &mut Harness<'_, ViewerApp>| run(h, "go.where", json!({}))["mode"].clone();
    assert_eq!(mode(&mut h), "slide");

    // Compare: two panes, the drawer lists the project's slides. (The
    // Compare menu comes first in the menu bar; the switcher's is last.)
    h.get_all_by_label("Compare").last().unwrap().click();
    settle(&mut h);
    assert_eq!(mode(&mut h), "compare");
    h.get_by_label_contains("Click to open in the next empty pane");
    h.get_by_label("Demo multiplex").click();
    settle(&mut h);
    let c = run(&mut h, "compare.state", json!({}));
    assert!(
        c["panes"][1]["slide"].is_string(),
        "pane 1 shows the dragged-in slide: {c}"
    );
    snapshot(&mut h, "viewer_mode_compare");

    // Cells: back to one pane, with its own card.
    h.get_by_label("Cells").click();
    settle(&mut h);
    assert_eq!(mode(&mut h), "explore");
    let c = run(&mut h, "compare.state", json!({}));
    assert_eq!(
        c["rows"].as_u64().unwrap_or(1) * c["cols"].as_u64().unwrap_or(1),
        1
    );
    assert!(h.query_by_label_contains("Drag onto a pane").is_none());

    // Figure mode, then back to the slide: the figure window closes.
    run(&mut h, "view.mode", json!({ "mode": "figure" }));
    settle(&mut h);
    assert_eq!(mode(&mut h), "figure");
    run(&mut h, "view.mode", json!({ "mode": "slide" }));
    settle(&mut h);
    assert_eq!(mode(&mut h), "slide");
    assert!(
        h.state_mut()
            .invoke("view.mode", &json!({ "mode": "nope" }), Source::Agent)
            .is_err()
    );
    std::fs::remove_dir_all(dir).ok();
}

/// Slice 4: ⌘K finds a command by what it does, menu item or not.
#[test]
fn command_search_finds_and_runs_a_command() {
    let mut h = harness(StartOptions::default());
    settle(&mut h);
    run(&mut h, "file.demo", json!({}));
    settle(&mut h);
    let before = run(&mut h, "compare.state", json!({}))["panes"][0]["zoom"].as_f64();
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::K);
    settle(&mut h);
    let field = || {
        egui_kittest::kittest::By::new()
            .label("Find anything")
            .role(egui::accesskit::Role::TextInput)
    };
    h.get(field()).type_text("zoom in");
    settle(&mut h);
    h.get_by_label("Zoom in");
    snapshot(&mut h, "command_search");
    h.key_press(egui::Key::Enter);
    settle(&mut h);
    assert!(
        h.query(field()).is_none(),
        "the search closes after running"
    );
    let after = run(&mut h, "compare.state", json!({}))["panes"][0]["zoom"].as_f64();
    assert_ne!(before, after, "zoomed in");
}

/// Slice 5: Help beside whatever is shown, from the bundled manual.
#[test]
fn help_panel_follows_the_place_and_mode() {
    let mut h = harness(StartOptions::default());
    settle(&mut h);
    // The rail's Help (the Help menu comes first).
    h.get_all_by_label("Help").last().unwrap().click();
    settle(&mut h);
    h.get_by_label("Open in the manual");
    // Home: the Getting around page.
    h.get_by_label_contains("A rail down the left of the window");
    run(&mut h, "file.demo", json!({}));
    settle(&mut h);
    run(&mut h, "view.mode", json!({ "mode": "compare" }));
    settle(&mut h);
    h.get_by_label("Comparing slides");
    snapshot(&mut h, "help_compare");
    h.key_press(egui::Key::F1);
    settle(&mut h);
    assert!(
        h.query_by_label("Open in the manual").is_none(),
        "F1 closes it"
    );
}
