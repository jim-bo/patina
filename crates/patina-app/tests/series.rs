//! The radiology slice viewer: open a CT series from DICOM files, move
//! through slices with the mouse wheel, set the window by dragging and by
//! preset, and close it. See `tests/ui.rs` for how the harness and
//! snapshots work.

mod common;

use egui::{Modifiers, Pos2, Vec2};
use egui_kittest::{Harness, SnapshotOptions};
use patina_app::{Source, StartOptions, ViewerApp};
use patina_radiology::testing::{Phantom, write_phantom};
use serde_json::{Value, json};

const SIZE: Vec2 = egui::vec2(1024.0, 640.0);

fn harness() -> Harness<'static, ViewerApp> {
    Harness::builder()
        .with_size(SIZE)
        .with_pixels_per_point(1.0)
        .wgpu_setup(common::shared_gpu())
        .build_eframe(|cc| ViewerApp::new(cc, StartOptions::default()))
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

fn run(h: &mut Harness<'_, ViewerApp>, id: &str, args: Value) -> Value {
    h.state_mut()
        .invoke(id, &args, Source::Agent)
        .unwrap_or_else(|e| panic!("{id}: {e}"))
}

fn series(h: &Harness<'_, ViewerApp>) -> Value {
    h.state().state_json()["series"].clone()
}

fn button(pos: Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    }
}

#[test]
fn ct_series_scrolls_and_windows() {
    let dir = tempfile::tempdir().unwrap();
    let p = Phantom {
        slices: 24,
        size: 128,
        ..Phantom::default()
    };
    write_phantom(dir.path(), &p).unwrap();

    let mut h = harness();
    settle(&mut h);
    let s = run(
        &mut h,
        "series.open",
        json!({ "path": dir.path().to_string_lossy() }),
    );
    assert_eq!(s["modality"], "CT");
    assert_eq!(s["slices"], 24);
    assert_eq!(s["slice"], 12, "opens on the middle slice");
    assert_eq!(s["preset"], "Soft tissue", "the file's window is a preset");
    settle(&mut h);
    assert_eq!(series(&h)["loaded"], 24);
    assert_eq!(
        run(&mut h, "go.where", json!({}))["place"],
        "viewer",
        "a series counts as open in the Viewer"
    );
    if cfg!(target_os = "linux") && std::env::var_os("PATINA_SKIP_SNAPSHOTS").is_none() {
        let opts = SnapshotOptions::new()
            .threshold(2.0)
            .max_failed_pixels((SIZE.x * SIZE.y * 0.002) as usize);
        h.snapshot_options("series_ct_phantom", &opts);
    }

    // Keys move through slices with the pointer anywhere.
    h.key_press(egui::Key::ArrowDown);
    h.run_steps(2);
    assert_eq!(series(&h)["slice"], 13);
    h.key_press(egui::Key::End);
    h.run_steps(2);
    assert_eq!(series(&h)["slice"], 23);
    run(&mut h, "series.slice", json!({ "index": 12 }));

    // The wheel moves through slices: down (content moves up) is forward.
    let centre = Pos2::new(SIZE.x * 0.55, SIZE.y * 0.55);
    h.event(egui::Event::PointerMoved(centre));
    for _ in 0..3 {
        h.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -40.0),
            phase: egui::TouchPhase::Move,
            modifiers: Modifiers::NONE,
            source: egui::MouseWheelSource::Wheel,
        });
        h.run_steps(10);
    }
    let k = series(&h)["slice"].as_i64().unwrap();
    assert!(k > 12, "wheel moved forward, now on {k}");

    // A left drag sets window/level: right widens, down raises the level.
    let before = series(&h)["window"].clone();
    h.event(button(centre, true));
    h.step();
    for i in 1..=10 {
        h.event(egui::Event::PointerMoved(
            centre + egui::vec2(6.0 * i as f32, 4.0 * i as f32),
        ));
        h.step();
    }
    h.event(button(centre + egui::vec2(60.0, 40.0), false));
    h.run_steps(2);
    let after = series(&h)["window"].clone();
    assert!(
        after["width"].as_f64() > before["width"].as_f64(),
        "{before} -> {after}"
    );
    assert!(after["center"].as_f64() > before["center"].as_f64());
    assert!(
        series(&h)["preset"].is_null(),
        "a dragged window is no preset"
    );

    let s = run(&mut h, "series.window", json!({ "preset": "Bone" }));
    assert_eq!(s["window"], json!({"width": 2500.0, "center": 480.0}));
    let v = run(&mut h, "series.probe", json!({"x": 0, "y": 0}));
    assert_eq!(v["value"], json!(-1000.0), "air is -1000 HU");

    let s = run(&mut h, "series.close", json!({}));
    assert!(s["series"].is_null());
    h.run_steps(2);
    assert!(series(&h).is_null());
    assert!(
        h.state_mut()
            .invoke("series.state", &json!({}), Source::Agent)
            .is_err(),
        "nothing open"
    );
}

#[test]
fn opening_a_folder_target_picks_the_slice_viewer() {
    let dir = tempfile::tempdir().unwrap();
    write_phantom(dir.path(), &Phantom::default()).unwrap();
    let mut h = harness();
    settle(&mut h);
    // file.open-folder and drops end in the same open path.
    h.state_mut().automate(patina_app::AutomationCmd::Open(
        dir.path().to_string_lossy().into_owned(),
    ));
    settle(&mut h);
    let s = series(&h);
    assert_eq!(s["slices"], 12, "{}", h.state().state_json());
    assert!(h.state().state_json()["slide"].is_null());
}
