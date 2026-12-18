//! Phase 7, Compare, in the real app: panes, links, landmarks, automatic
//! registration, the registered overlay and the lens, all driven through
//! commands as an agent would (MCP calls the same registry). Uses the demo
//! slide and a copy of it moved by a known transform, so it needs no files.
//! See `tests/ui.rs` for how the harness and snapshots work.

mod common;

use egui_kittest::{Harness, SnapshotOptions};
use patina_app::{Source, StartOptions, ViewerApp};
use patina_core::SyntheticSource;
use patina_core::Vec2;
use patina_core::transform::{apply, invert};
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

/// A project with the demo slide (open in pane 0) and its moved copy
/// (pane 1). Returns their slide ids.
fn two_panes(h: &mut Harness<'_, ViewerApp>, dir: &std::path::Path) -> (String, String) {
    let path = dir.join("compare.patina");
    run(
        h,
        "project.new",
        json!({"path": path.to_string_lossy(), "name": "Compare"}),
    );
    run(
        h,
        "project.add-slides",
        json!({"paths": ["patina:demo", "patina:demo-moved"]}),
    );
    let list = run(h, "project.list-slides", json!({}));
    let ids: Vec<(String, String)> = list["slides"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| {
            (
                s["id"].as_str().unwrap().to_owned(),
                s["uri"].as_str().unwrap_or_default().to_owned(),
            )
        })
        .collect();
    let fixed = ids
        .iter()
        .find(|(_, u)| u == "patina:demo")
        .unwrap()
        .0
        .clone();
    let moving = ids
        .iter()
        .find(|(_, u)| u == "patina:demo-moved")
        .unwrap()
        .0
        .clone();
    run(h, "project.open-slide", json!({"slide": fixed}));
    run(h, "compare.layout", json!({"rows": 1, "cols": 2}));
    run(h, "compare.open", json!({"pane": 1, "slide": moving}));
    settle(h);
    (fixed, moving)
}

fn pane(state: &Value, k: usize) -> Value {
    state["panes"][k].clone()
}

fn centre(state: &Value, k: usize) -> Vec2 {
    let c = &pane(state, k)["center"];
    Vec2::new(c[0].as_f64().unwrap(), c[1].as_f64().unwrap())
}

#[test]
fn panes_link_physically_and_by_screen() {
    let dir = temp_dir("compare-link");
    let mut h = harness(StartOptions::default());
    settle(&mut h);
    two_panes(&mut h, &dir);
    let s = run(&mut h, "compare.state", json!({}));
    assert_eq!(s["layout"], json!([1, 2]));
    assert_eq!(pane(&s, 1)["name"], "Synthetic slide (moved)");

    run(
        &mut h,
        "compare.link",
        json!({"mode": "physical", "cursor": true}),
    );
    let s = run(
        &mut h,
        "compare.view",
        json!({"pane": 0, "center_px": [40000.0, 30000.0], "zoom": 0.05}),
    );
    let (c0, c1) = (centre(&s, 0), centre(&s, 1));
    assert!(
        (c0.x - c1.x).abs() < 1e-6 && (c0.y - c1.y).abs() < 1e-6,
        "{s}"
    );
    assert!((pane(&s, 1)["zoom"].as_f64().unwrap() - 0.05).abs() < 1e-9);

    // Offset: nudge pane 1 by 100 µm (400 px at 0.25 µm/px) and move pane 0.
    run(&mut h, "compare.link", json!({"mode": "offset"}));
    run(&mut h, "compare.nudge", json!({"pane": 1, "dx_um": 100.0}));
    let s = run(
        &mut h,
        "compare.view",
        json!({"pane": 0, "center_px": [50000.0, 30000.0]}),
    );
    assert!((centre(&s, 1).x - (50000.0 - 400.0)).abs() < 1e-6, "{s}");
    settle(&mut h);
    snapshot(&mut h, "compare_two_panes");
}

#[test]
fn landmarks_auto_registration_overlay_and_lens() {
    let dir = temp_dir("compare-reg");
    let mut h = harness(StartOptions::default());
    settle(&mut h);
    let (fixed, moving) = two_panes(&mut h, &dir);
    let m = SyntheticSource::DEMO_MOVED;

    // Three exact landmark pairs give the true affine with zero residuals.
    let mut last = Value::Null;
    for p in [
        [10_000.0, 12_000.0],
        [90_000.0, 20_000.0],
        [50_000.0, 70_000.0],
        [100_000.0, 60_000.0],
    ] {
        let q = apply(&m, Vec2::new(p[0], p[1]));
        last = run(
            &mut h,
            "registration.add-landmark",
            json!({"fixed_px": [q.x, q.y], "moving_px": p}),
        );
    }
    assert_eq!(last["model"], "affine");
    assert!(last["error_um"].as_f64().unwrap() < 1e-3, "{last}");
    let regs = run(&mut h, "registration.list", json!({}));
    assert_eq!(regs.as_array().unwrap().len(), 1);
    assert_eq!(regs[0]["fixed"], fixed.as_str());
    assert_eq!(regs[0]["moving"], moving.as_str());

    // Automatic registration in the background.
    let started = run(&mut h, "registration.run", json!({"method": "similarity"}));
    assert_eq!(started["state"], "running");
    settle(&mut h);
    let status = run(&mut h, "registration.status", json!({}));
    assert_eq!(status["state"], "done", "{status}");
    // Checked at near-cell resolution; the true error is about 5 µm.
    assert!(status["error_um"].as_f64().unwrap() < 15.0, "{status}");
    let auto_id = status["registration"].as_str().unwrap().to_owned();
    // It found the true transform to within a few pixels of the overview.
    let regs = run(&mut h, "registration.list", json!({}));
    let auto = regs
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == auto_id.as_str())
        .unwrap();
    assert_eq!(auto["method"], "similarity");

    // Registered link: pane 1 shows the point that maps onto pane 0's.
    run(&mut h, "compare.link", json!({"mode": "registered"}));
    let s = run(
        &mut h,
        "compare.view",
        json!({"pane": 0, "center_px": [60_000.0, 40_000.0], "zoom": 0.1}),
    );
    let want = apply(&invert(&m).unwrap(), Vec2::new(60_000.0, 40_000.0));
    let got = centre(&s, 1);
    assert!(
        (got.x - want.x).hypot(got.y - want.y) < 400.0,
        "{s} vs {want:?}"
    );

    // Overlay the moved slide on pane 0, with the lens pinned in view.
    let s = run(
        &mut h,
        "compare.overlay",
        json!({"slide": moving, "registration": auto_id, "opacity": 0.4}),
    );
    assert_eq!(s["overlay"]["kind"], "affine");
    let s = run(
        &mut h,
        "compare.lens",
        json!({"mode": "split", "at": [60_700.0, 40_900.0], "radius": 110}),
    );
    assert_eq!(s["lens"]["mode"], "split");
    settle(&mut h);
    let state = h.state().state_json();
    assert_eq!(
        state["compare"]["overlay"]["opacity"].as_f64().unwrap(),
        0.4f32 as f64
    );
    snapshot(&mut h, "compare_overlay_lens");

    // Export and re-import.
    let out = dir.join("reg.json");
    run(
        &mut h,
        "registration.export",
        json!({"registration": auto_id, "path": out.to_string_lossy()}),
    );
    let imp = run(
        &mut h,
        "registration.import",
        json!({"path": out.to_string_lossy()}),
    );
    assert_eq!(imp["kind"], "affine");
    run(
        &mut h,
        "registration.delete",
        json!({"registration": imp["registration"]}),
    );
    assert_eq!(
        run(&mut h, "registration.list", json!({}))
            .as_array()
            .unwrap()
            .len(),
        2
    );
}

/// N33: side panels fold away while there is more than one pane, and the
/// ones folded come back with one pane.
#[test]
fn side_panels_make_room_for_panes() {
    let dir = temp_dir("compare-room");
    let mut h = harness(StartOptions::default());
    settle(&mut h);
    two_panes(&mut h, &dir);
    let hidden =
        |h: &mut Harness<'_, ViewerApp>| h.state().state_json()["hidden_layers"].to_string();
    // The person opens the slide panel beside two panes: theirs to do.
    if hidden(&mut h).contains("SlidePanel") {
        run(&mut h, "view.slide-panel", json!({}));
    }
    assert!(!hidden(&mut h).contains("SlidePanel"));
    // Back to one pane, then two again: the layout folds it.
    run(&mut h, "compare.layout", json!({"rows": 1, "cols": 1}));
    run(&mut h, "compare.layout", json!({"rows": 1, "cols": 2}));
    assert!(hidden(&mut h).contains("SlidePanel"), "{}", hidden(&mut h));
    run(&mut h, "compare.layout", json!({"rows": 1, "cols": 1}));
    assert!(!hidden(&mut h).contains("SlidePanel"), "{}", hidden(&mut h));
}
