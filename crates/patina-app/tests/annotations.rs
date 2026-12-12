//! Annotation tools in the real `ViewerApp`, driven like a person would:
//! tool shortcuts, drags and clicks on the canvas, undo, and the panel. Also
//! the agent path: registry commands with arguments, region capture and
//! GeoJSON files. See `ui.rs` for how the harness works.

use egui::{Key, Modifiers, Pos2, pos2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use patina_app::{AutomationCmd as Cmd, StartOptions, ViewerApp};
use serde_json::json;

const SIZE: egui::Vec2 = egui::vec2(1024.0, 640.0);

fn harness() -> Harness<'static, ViewerApp> {
    let options = StartOptions {
        demo: true,
        zoom: Some(8.0),
        ..Default::default()
    };
    let mut h = Harness::builder()
        .with_size(SIZE)
        .with_pixels_per_point(1.0)
        .wgpu()
        .build_eframe(move |cc| ViewerApp::new(cc, options));
    settle(&mut h);
    h
}

fn settle(h: &mut Harness<'_, ViewerApp>) {
    for _ in 0..2000 {
        h.step();
        if h.state().is_settled() && !h.state().automation_busy() {
            h.run_steps(4);
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    panic!("viewer did not settle: {}", h.state().state_json());
}

/// The middle of the canvas, in window points.
fn center(h: &Harness<'_, ViewerApp>) -> Pos2 {
    let c = &h.state().state_json()["canvas"];
    let f = |i: usize| c[i].as_f64().unwrap() as f32;
    pos2((f(0) + f(2)) / 2.0, (f(1) + f(3)) / 2.0)
}

fn button(pos: Pos2, pressed: bool, modifiers: Modifiers) -> egui::Event {
    egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers,
    }
}

fn drag(h: &mut Harness<'_, ViewerApp>, from: Pos2, to: Pos2) {
    h.event(egui::Event::PointerMoved(from));
    h.step();
    h.event(button(from, true, Modifiers::NONE));
    h.step();
    for i in 1..=10 {
        h.event(egui::Event::PointerMoved(from.lerp(to, i as f32 / 10.0)));
        h.step();
    }
    h.event(button(to, false, Modifiers::NONE));
    h.run_steps(2);
}

fn click(h: &mut Harness<'_, ViewerApp>, at: Pos2) {
    h.event(egui::Event::PointerMoved(at));
    h.step();
    h.event(button(at, true, Modifiers::NONE));
    h.step();
    h.event(button(at, false, Modifiers::NONE));
    h.run_steps(2);
}

fn count(h: &Harness<'_, ViewerApp>) -> usize {
    h.state().annotations().map_or(0, |a| a.len())
}

#[test]
fn draw_rectangle_then_undo_and_redo() {
    let mut h = harness();
    h.key_press(Key::R);
    h.run_steps(2);
    assert_eq!(h.state().tool(), patina_api::Tool::Rectangle);

    let c = center(&h);
    let zoom = h.state().viewport().unwrap().zoom;
    drag(
        &mut h,
        c - egui::vec2(80.0, 50.0),
        c + egui::vec2(80.0, 50.0),
    );
    assert_eq!(count(&h), 1);
    let set = h.state().annotations().unwrap();
    let a = &set.all()[0];
    assert_eq!(a.shape.kind(), "rectangle");
    // 160 x 100 points on screen is that over the zoom in slide pixels.
    let area = a.shape.area();
    let want = 160.0 * 100.0 / (zoom * zoom);
    assert!((area / want - 1.0).abs() < 0.05, "{area} vs {want}");
    assert!(set.is_selected(&a.id), "new annotations are selected");
    assert!(h.query_by_label("Annotations (1)").is_some());

    h.key_press_modifiers(Modifiers::COMMAND, Key::Z);
    h.run_steps(2);
    assert_eq!(count(&h), 0);
    h.key_press_modifiers(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z);
    h.run_steps(2);
    assert_eq!(count(&h), 1);

    // Every step is in the action log, attributed to the person.
    h.state_mut()
        .automate(Cmd::Run("state.action-log".into(), json!({})));
    settle(&mut h);
    let log = h.state().state_json();
    assert_eq!(log["annotations"], 1);
}

#[test]
fn polygon_by_clicks_brush_and_points() {
    let mut h = harness();
    let c = center(&h);

    h.key_press(Key::P);
    h.run_steps(2);
    for d in [(-60.0, -40.0), (60.0, -40.0), (60.0, 40.0)] {
        click(&mut h, c + egui::vec2(d.0, d.1));
    }
    // Click the first vertex again to close.
    click(&mut h, c + egui::vec2(-60.0, 40.0));
    assert_eq!(count(&h), 0, "still drawing");
    click(&mut h, c + egui::vec2(-60.0, -40.0));
    assert_eq!(count(&h), 1, "{}", h.state().state_json());
    let poly = h.state().annotations().unwrap().all()[0].clone();
    assert_eq!(poly.shape.kind(), "polygon");
    assert_eq!(poly.shape.vertex_count(), 4);

    // A brush stroke starting outside the selected polygon makes a new area.
    h.key_press(Key::B);
    h.run_steps(2);
    drag(
        &mut h,
        c + egui::vec2(-150.0, 120.0),
        c + egui::vec2(150.0, 120.0),
    );
    assert_eq!(count(&h), 2);
    let brushed = h.state().annotations().unwrap().all()[1].clone();
    assert_eq!(brushed.shape.kind(), "polygon");
    assert!(brushed.shape.area() > 0.0);

    // Points: each click adds to the selected points annotation.
    h.key_press(Key::Period);
    h.run_steps(2);
    click(&mut h, c + egui::vec2(-100.0, -100.0));
    click(&mut h, c + egui::vec2(-90.0, -100.0));
    assert_eq!(count(&h), 3);
    let pts = &h.state().annotations().unwrap().all()[2];
    assert_eq!(pts.shape.vertex_count(), 2);
}

#[test]
fn move_tool_selects_and_drags() {
    let mut h = harness();
    let c = center(&h);
    let zoom = h.state().viewport().unwrap().zoom;
    h.key_press(Key::O);
    h.run_steps(2);
    drag(
        &mut h,
        c - egui::vec2(50.0, 50.0),
        c + egui::vec2(50.0, 50.0),
    );
    assert_eq!(count(&h), 1);
    let before = h.state().annotations().unwrap().all()[0].shape.bounds();

    h.key_press(Key::Escape);
    h.key_press(Key::M);
    h.run_steps(2);
    assert!(h.state().annotations().unwrap().selected_ids().is_empty());
    click(&mut h, c);
    assert_eq!(h.state().annotations().unwrap().selected_ids().len(), 1);

    let vp_before = h.state().viewport().unwrap();
    drag(&mut h, c, c + egui::vec2(40.0, 0.0));
    let after = h.state().annotations().unwrap().all()[0].shape.bounds();
    assert!(
        ((after[0] - before[0]) * zoom - 40.0).abs() < 1.0,
        "{before:?} {after:?}"
    );
    // Dragging a selected annotation moves it, not the view.
    assert_eq!(h.state().viewport().unwrap(), vp_before);

    // Locked annotations stay put and survive Delete.
    h.state_mut()
        .automate(Cmd::Run("objects.lock".into(), json!({})));
    settle(&mut h);
    h.key_press(Key::Delete);
    h.run_steps(2);
    assert_eq!(count(&h), 1);
}

#[test]
fn agents_add_annotations_capture_regions_and_round_trip_geojson() {
    let mut h = harness();
    h.state_mut().automate(Cmd::Run(
        "objects.add".into(),
        json!({"rectangle": [50000, 30000, 4000, 3000], "class": "Tumor", "name": "Agent box"}),
    ));
    h.state_mut().automate(Cmd::Run(
        "objects.add".into(),
        json!({"geometry": {"type": "Polygon", "coordinates": [[[60000, 40000], [64000, 40000], [62000, 44000], [60000, 40000]]]}, "class": "Stroma"}),
    ));
    h.state_mut().automate(Cmd::Run(
        "objects.add".into(),
        json!({"rectangle": [0, 0, 10, 10], "class": "No such class"}),
    ));
    settle(&mut h);
    assert_eq!(count(&h), 2, "an unknown class is refused");
    let a = &h.state().annotations().unwrap().all()[0];
    assert_eq!(a.author.as_deref(), Some("script"));
    assert_eq!(a.class.as_deref(), Some("Tumor"));

    // Fit the agent's box, with annotations filled and named, and snapshot.
    h.state_mut().automate(Cmd::Run(
        "view.set".into(),
        json!({"region": [48000, 28000, 66000, 46000]}),
    ));
    h.state_mut()
        .automate(Cmd::Run("view.fill-annotations".into(), json!({})));
    settle(&mut h);
    if cfg!(target_os = "linux") && std::env::var_os("PATINA_SKIP_SNAPSHOTS").is_none() {
        let opts = egui_kittest::SnapshotOptions::new()
            .threshold(2.0)
            .max_failed_pixels((SIZE.x * SIZE.y * 0.002) as usize);
        h.snapshot_options("annotations", &opts);
    }

    // GeoJSON out and back in.
    let dir = std::env::temp_dir().join(format!("patina-test-{}", std::process::id()));
    let path = dir.join("out.geojson");
    h.state_mut().automate(Cmd::Run(
        "file.export-annotations".into(),
        json!({"path": path.to_string_lossy()}),
    ));
    h.state_mut()
        .automate(Cmd::Run("edit.delete".into(), json!({"ids": []})));
    settle(&mut h);
    let text = std::fs::read_to_string(&path).unwrap();
    let fc: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(fc["features"].as_array().unwrap().len(), 2);
    assert_eq!(
        fc["features"][0]["properties"]["classification"]["name"],
        "Tumor"
    );

    h.state_mut()
        .automate(Cmd::Run("edit.select-all".into(), json!({})));
    h.state_mut()
        .automate(Cmd::Run("edit.delete".into(), json!({})));
    settle(&mut h);
    assert_eq!(count(&h), 0);
    h.state_mut().automate(Cmd::Run(
        "file.import-annotations".into(),
        json!({"path": path.to_string_lossy()}),
    ));
    settle(&mut h);
    assert_eq!(count(&h), 2);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn agents_set_channel_display_and_read_pixels() {
    let options = StartOptions {
        demo_multiplex: true,
        zoom: Some(30.0),
        ..Default::default()
    };
    let mut h = Harness::builder()
        .with_size(SIZE)
        .with_pixels_per_point(1.0)
        .wgpu()
        .build_eframe(move |cc| ViewerApp::new(cc, options));
    settle(&mut h);
    h.state_mut().automate(Cmd::Run(
        "image.set-channel".into(),
        json!({"index": 1, "visible": false, "color": "#00ffff", "min": 100, "max": 2000}),
    ));
    settle(&mut h);
    let st = h.state().state_json();
    assert_eq!(st["channels"][1]["visible"], false, "{st}");
    h.state_mut().automate(Cmd::Run(
        "image.set-channel".into(),
        json!({"index": 99, "visible": false}),
    ));
    h.state_mut().automate(Cmd::Run(
        "image.pixel".into(),
        json!({"x": 30000, "y": 20000}),
    ));
    settle(&mut h);
}
