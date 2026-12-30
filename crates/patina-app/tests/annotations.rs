//! Annotation tools in the real `ViewerApp`, driven like a person would:
//! tool shortcuts, drags and clicks on the canvas, undo, and the panel. Also
//! the agent path: registry commands with arguments, region capture and
//! GeoJSON files. See `ui.rs` for how the harness works.

use crate::common;

use egui::{Key, Modifiers, Pos2, pos2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use patina_app::{AutomationCmd as Cmd, Source, StartOptions, ViewerApp};
use serde_json::{Value, json};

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
        .wgpu_setup(common::shared_gpu())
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
    assert!(h.query_by_label("My annotations").is_some());
    h.run_steps(3); // the card learns its size first
    assert!(
        h.query_by_label("Close selection").is_some(),
        "the selection's actions show"
    );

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
fn enter_finishes_a_polygon_and_escape_closes_dialogs() {
    let mut h = harness();
    let c = center(&h);
    h.key_press(Key::P);
    h.run_steps(2);
    for d in [(-60.0, -40.0), (60.0, -40.0), (60.0, 40.0), (0.0, 80.0)] {
        click(&mut h, c + egui::vec2(d.0, d.1));
    }
    // Backspace takes back the last vertex, Enter closes the polygon; the
    // Enter shortcut (properties) does not also fire.
    h.key_press(Key::Backspace);
    h.run_steps(2);
    assert_eq!(count(&h), 0, "Backspace must not delete anything");
    h.key_press(Key::Enter);
    h.run_steps(2);
    assert_eq!(count(&h), 1, "{}", h.state().state_json());
    let poly = h.state().annotations().unwrap().all()[0].clone();
    assert_eq!(poly.shape.vertex_count(), 3);
    assert!(h.query_by_label("Annotation properties").is_none());

    // Now Enter edits the new (selected) polygon's properties, and Escape
    // closes the dialog without dropping the polygon or the selection.
    h.key_press(Key::Enter);
    h.run_steps(2);
    assert!(h.query_by_label("Annotation properties").is_some());
    h.key_press(Key::Escape);
    h.run_steps(2);
    assert!(h.query_by_label("Annotation properties").is_none());
    assert_eq!(count(&h), 1);
    let set = h.state().annotations().unwrap();
    assert!(set.is_selected(&poly.id));

    // Escape while drawing drops the shape.
    click(&mut h, c + egui::vec2(-100.0, 100.0));
    click(&mut h, c + egui::vec2(-50.0, 100.0));
    h.key_press(Key::Escape);
    h.run_steps(2);
    h.key_press(Key::Enter);
    h.run_steps(2);
    assert_eq!(count(&h), 1);
}

/// Esc steps back once: the shape being drawn, the tool, the selection.
#[test]
fn escape_steps_back_one_level_at_a_time() {
    let mut h = harness();
    let c = center(&h);
    h.key_press(Key::R);
    h.run_steps(2);
    drag(
        &mut h,
        c - egui::vec2(50.0, 50.0),
        c + egui::vec2(50.0, 50.0),
    );
    let selected =
        |h: &Harness<'_, ViewerApp>| h.state().annotations().unwrap().selected_ids().len();
    assert_eq!((count(&h), selected(&h)), (1, 1));

    // Part way through a second box.
    let (from, to) = (c + egui::vec2(80.0, 80.0), c + egui::vec2(140.0, 140.0));
    h.event(egui::Event::PointerMoved(from));
    h.step();
    h.event(button(from, true, Modifiers::NONE));
    h.step();
    h.event(egui::Event::PointerMoved(from.lerp(to, 0.5)));
    h.step();
    h.event(egui::Event::PointerMoved(to));
    h.step();
    h.key_press(Key::Escape);
    h.run_steps(2);
    h.event(button(to, false, Modifiers::NONE));
    h.run_steps(2);
    assert_eq!((count(&h), selected(&h)), (1, 1), "the box is dropped");
    assert_eq!(h.state().tool(), patina_api::Tool::Rectangle);

    h.key_press(Key::Escape);
    h.run_steps(2);
    assert_eq!(h.state().tool(), patina_api::Tool::Move);
    assert_eq!(selected(&h), 1);

    h.key_press(Key::Escape);
    h.run_steps(2);
    assert_eq!((count(&h), selected(&h)), (1, 0));
}

/// The × on the selection's card clears it, whatever tool is in hand.
#[test]
fn closing_the_selection_keeps_the_tool() {
    let mut h = harness();
    let c = center(&h);
    h.key_press(Key::R);
    h.run_steps(2);
    drag(
        &mut h,
        c - egui::vec2(50.0, 50.0),
        c + egui::vec2(50.0, 50.0),
    );
    h.run_steps(2);
    h.get_by_label("Close selection").click();
    h.run_steps(3);
    assert!(h.state().annotations().unwrap().selected_ids().is_empty());
    assert_eq!(h.state().tool(), patina_api::Tool::Rectangle);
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

    h.key_press(Key::M);
    h.run_steps(2);
    h.key_press(Key::Escape);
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

/// One frame's touch events, with the pointer that the first finger drives as
/// egui's own integrations do it.
fn touch(h: &mut Harness<'_, ViewerApp>, id: u64, phase: egui::TouchPhase, pos: Pos2) {
    if id == 0 {
        h.event(egui::Event::PointerMoved(pos));
        match phase {
            egui::TouchPhase::Start => h.event(button(pos, true, Modifiers::NONE)),
            egui::TouchPhase::End => h.event(button(pos, false, Modifiers::NONE)),
            _ => {}
        }
    }
    h.event(egui::Event::Touch {
        device_id: egui::TouchDeviceId(0),
        id: egui::TouchId(id),
        phase,
        pos,
        force: None,
    });
    h.step();
}

/// #886: pinching on a selected outline moved it.
#[test]
fn fingers_move_the_slide_not_the_outline_under_them() {
    use egui::TouchPhase::{End, Move, Start};
    let mut h = harness();
    let c = center(&h);
    h.key_press(Key::R);
    h.run_steps(2);
    let half = egui::vec2(150.0, 150.0);
    drag(&mut h, c - half, c + half);
    h.key_press(Key::M);
    h.run_steps(2);
    let shape = |h: &Harness<'_, ViewerApp>| {
        let set = h.state().annotations().unwrap();
        assert_eq!(set.selected_ids().len(), 1);
        set.all()[0].shape.bounds()
    };
    let x = |v: f32| egui::vec2(v, 0.0);
    let before = shape(&h);

    // Two fingers, the first already moving when the second lands.
    let zoom = h.state().viewport().unwrap().zoom;
    touch(&mut h, 0, Start, c - x(20.0));
    for k in 1..=5 {
        touch(&mut h, 0, Move, c - x(20.0 + 4.0 * k as f32));
    }
    touch(&mut h, 1, Start, c + x(20.0));
    for k in 1..=5 {
        touch(&mut h, 0, Move, c - x(40.0 + 6.0 * k as f32));
        touch(&mut h, 1, Move, c + x(20.0 + 6.0 * k as f32));
    }
    touch(&mut h, 1, End, c + x(50.0));
    touch(&mut h, 0, Move, c - x(60.0));
    touch(&mut h, 0, End, c - x(60.0));
    h.run_steps(2);
    assert!(h.state().viewport().unwrap().zoom > zoom * 1.2);
    assert_eq!(shape(&h), before, "a pinch moved the outline");

    // One finger, from inside: the slide moves.
    let on_screen = |h: &Harness<'_, ViewerApp>, p: [f64; 2]| {
        let vp = h.state().viewport().unwrap();
        let mid = center(h);
        Pos2::new(
            mid.x + ((p[0] - vp.center.x) * vp.zoom) as f32,
            mid.y + ((p[1] - vp.center.y) * vp.zoom) as f32,
        )
    };
    let one_finger = |h: &mut Harness<'_, ViewerApp>, from: Pos2| {
        touch(h, 0, Start, from);
        for k in 1..=6 {
            touch(h, 0, Move, from - x(6.0 * k as f32));
        }
        touch(h, 0, End, from - x(36.0));
        h.run_steps(2);
    };
    let [x0, y0, x1, y1] = before;
    let view = h.state().viewport().unwrap();
    let inside = on_screen(&h, [(x0 + x1) / 2.0, (y0 + y1) / 2.0]);
    one_finger(&mut h, inside);
    assert_eq!(shape(&h), before, "a finger inside moved the outline");
    assert!(h.state().viewport().unwrap().center.x > view.center.x);

    // And from its line, the outline.
    h.state_mut().automate(Cmd::Run(
        "view.set".into(),
        json!({"center": [x0, (y0 + y1) / 2.0]}),
    ));
    settle(&mut h);
    let view = h.state().viewport().unwrap();
    let line = on_screen(&h, [x0, (y0 + y1) / 2.0]);
    one_finger(&mut h, line);
    assert!(shape(&h)[0] < before[0], "its line does not move it");
    assert_eq!(h.state().viewport().unwrap(), view);
}

/// #953: with one finger held still, a pinch stopped after 0.8 seconds.
#[test]
fn a_pinch_goes_on_while_one_finger_stays_still() {
    use egui::TouchPhase::{End, Move, Start};
    let mut h = harness();
    let c = center(&h);
    let x = |v: f32| egui::vec2(v, 0.0);
    let zoom = |h: &Harness<'_, ViewerApp>| h.state().viewport().unwrap().zoom;
    let before = zoom(&h);
    touch(&mut h, 0, Start, c);
    touch(&mut h, 1, Start, c + x(40.0));
    // Longer than a long press takes, with nothing moving at first.
    h.run_steps(60);
    for k in 1..=10 {
        touch(&mut h, 1, Move, c + x(40.0 + 8.0 * k as f32));
    }
    let wide = zoom(&h);
    assert!((wide / before - 3.0).abs() < 0.1, "{before}, then {wide}");
    // The finger that was still takes the slide along when it moves.
    let view = h.state().viewport().unwrap().center;
    touch(&mut h, 0, Move, c + x(4.0));
    touch(&mut h, 1, Move, c + x(124.0));
    assert!(h.state().viewport().unwrap().center.x < view.x);
    touch(&mut h, 1, End, c + x(124.0));
    touch(&mut h, 0, End, c + x(4.0));
}

/// #955: after a finger was held still for a second, the slide stayed where it
/// was.
#[test]
fn the_slide_follows_a_finger_that_was_held_still() {
    use egui::TouchPhase::{End, Move, Start};
    let mut h = harness();
    let c = center(&h);
    let zoom = h.state().viewport().unwrap().zoom * 3.0;
    h.state_mut()
        .automate(Cmd::Run("view.set".into(), json!({ "zoom": zoom })));
    settle(&mut h);
    let mut moved = |hold: usize| {
        let before = h.state().viewport().unwrap().center.x;
        touch(&mut h, 0, Start, c);
        h.run_steps(hold);
        for k in 1..=10 {
            touch(&mut h, 0, Move, c - egui::vec2(8.0 * k as f32, 0.0));
        }
        touch(&mut h, 0, End, c - egui::vec2(80.0, 0.0));
        (h.state().viewport().unwrap().center.x - before) * zoom
    };
    let (at_once, held) = (moved(0), moved(60));
    assert!(at_once > 40.0, "{at_once}");
    assert!((held - 80.0).abs() < 1.0, "{held}");
}

/// #886: zoomed in inside a selected outline, a mouse moves the slide as a
/// finger does. Nothing would show the outline moving.
#[test]
fn a_mouse_moves_an_outline_from_inside_only_when_all_of_it_shows() {
    let mut h = harness();
    let c = center(&h);
    h.key_press(Key::R);
    h.run_steps(2);
    let half = egui::vec2(150.0, 150.0);
    drag(&mut h, c - half, c + half);
    h.key_press(Key::M);
    h.run_steps(2);
    let bounds =
        |h: &Harness<'_, ViewerApp>| h.state().annotations().unwrap().all()[0].shape.bounds();
    let [x0, y0, x1, y1] = bounds(&h);
    let zoom = h.state().viewport().unwrap().zoom;
    let middle = [(x0 + x1) / 2.0, (y0 + y1) / 2.0];
    h.state_mut().automate(Cmd::Run(
        "view.set".into(),
        json!({"center": middle, "zoom": zoom * 10.0}),
    ));
    settle(&mut h);
    let view = h.state().viewport().unwrap();
    drag(&mut h, c, c - egui::vec2(60.0, 0.0));
    assert_eq!(bounds(&h), [x0, y0, x1, y1], "it moved, out of sight");
    assert!(h.state().viewport().unwrap().center.x > view.center.x);

    h.state_mut().automate(Cmd::Run(
        "view.set".into(),
        json!({"center": middle, "zoom": zoom}),
    ));
    settle(&mut h);
    drag(&mut h, c, c - egui::vec2(60.0, 0.0));
    assert!(bounds(&h)[0] < x0, "in full view, it moves");
}

/// #840: a measured distance got the class of the outline before it.
#[test]
fn a_measured_line_has_no_class() {
    let mut h = harness();
    let c = center(&h);
    for (id, args) in [
        ("tools.class", json!({"class": "Tumor"})),
        ("tools.line", json!({})),
    ] {
        h.state_mut().automate(Cmd::Run(id.into(), args));
    }
    settle(&mut h);
    drag(&mut h, c, c + egui::vec2(80.0, 20.0));
    h.key_press(Key::R);
    h.run_steps(2);
    drag(&mut h, c, c + egui::vec2(80.0, 60.0));
    let classes: Vec<_> = (h.state().annotations().unwrap().all().iter())
        .map(|a| a.class.as_deref())
        .collect();
    assert_eq!(classes, [None, Some("Tumor")]);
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
        .wgpu_setup(common::shared_gpu())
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

/// A level-0 point well inside a nucleus of the demo slide (a dark purple
/// pixel whose neighbours 6 pixels away are purple too), and the pixel count
/// of the purple patch around it within 40 pixels: what the wand should find.
fn a_nucleus() -> ([f64; 2], usize) {
    use patina_core::{SyntheticSource, TileData, TileKey};
    let src = SyntheticSource::demo();
    let purple = |px: &[u8], w: usize, x: usize, y: usize| {
        let i = (y * w + x) * 4;
        px[i] < 150 && px[i + 2] > 120 && px[i + 1] < 120
    };
    for ty in 78..90 {
        for tx in 117..130 {
            let t = src.render(TileKey::new(0, tx, ty)).unwrap();
            let TileData::Rgba8(px) = &t.data else {
                unreachable!()
            };
            let (w, h) = (t.width as usize, t.height as usize);
            for y in (48..h - 48).step_by(3) {
                for x in (48..w - 48).step_by(3) {
                    let around = [(x, y), (x + 6, y), (x - 6, y), (x, y + 6), (x, y - 6)];
                    if !around.iter().all(|&(x, y)| purple(px, w, x, y)) {
                        continue;
                    }
                    // Flood the purple patch, as far as 40 pixels out.
                    let mut seen = std::collections::HashSet::from([(x, y)]);
                    let mut stack = vec![(x, y)];
                    while let Some((a, b)) = stack.pop() {
                        for (na, nb) in [(a + 1, b), (a - 1, b), (a, b + 1), (a, b - 1)] {
                            let d2 =
                                (na as f64 - x as f64).powi(2) + (nb as f64 - y as f64).powi(2);
                            if d2 <= 1600.0 && purple(px, w, na, nb) && seen.insert((na, nb)) {
                                stack.push((na, nb));
                            }
                        }
                    }
                    let at = [(tx * 512) as f64 + x as f64, (ty * 512) as f64 + y as f64];
                    return (at, seen.len());
                }
            }
        }
    }
    panic!("no nucleus found in the demo slide")
}

#[test]
fn wand_click_traces_a_nucleus() {
    let mut h = harness();
    let (seed, truth) = a_nucleus();
    // Centre on the nucleus at 0.6 points a pixel: the wand's 24-point
    // radius is then 40 slide pixels, more than a nucleus.
    h.state_mut().automate(Cmd::Run(
        "view.set".into(),
        json!({"center": seed, "zoom": 0.6}),
    ));
    settle(&mut h);
    h.key_press(Key::W);
    h.run_steps(2);
    assert_eq!(h.state().tool(), patina_api::Tool::Wand);
    let c = center(&h);
    click(&mut h, c);
    assert_eq!(count(&h), 1, "{}", h.state().state_json());
    let a = h.state().annotations().unwrap().all()[0].clone();
    assert_eq!(a.shape.kind(), "polygon");
    // The region matches the purple patch under the click, give or take
    // its soft one-pixel rim and the pyramid level the wand read.
    let area = a.shape.area();
    let truth = truth as f64;
    assert!(
        (area / truth - 1.0).abs() < 0.3,
        "wand {area} vs nucleus {truth}"
    );
    assert_eq!(a.shape.distance_to(seed), 0.0, "the region holds the click");

    // Undo takes it away like any drawing.
    h.key_press_modifiers(Modifiers::COMMAND, Key::Z);
    h.run_steps(2);
    assert_eq!(count(&h), 0);

    // The agent path grows the same region from the same seed.
    let r = h
        .state_mut()
        .invoke(
            "objects.wand",
            &json!({"x": seed[0], "y": seed[1], "radius": 40}),
            patina_app::Source::Agent,
        )
        .unwrap();
    assert!(r["id"].is_string(), "{r}");
    let agent = h.state().annotations().unwrap().all()[0].clone();
    assert!(
        (agent.shape.area() / area - 1.0).abs() < 0.3,
        "{} vs {area}",
        agent.shape.area()
    );
    let off = h.state_mut().invoke(
        "objects.wand",
        &json!({"x": -500, "y": -500}),
        patina_app::Source::Agent,
    );
    assert!(off.is_err(), "outside the slide: {off:?}");
}

#[test]
fn selection_mode_selects_inside_the_shape() {
    let mut h = harness();
    let vp = h.state().viewport().unwrap();
    let c = vp.center;
    // Three small boxes: two near the middle of the view, one far off.
    for (dx, dy) in [(-300.0, 0.0), (300.0, 0.0), (3000.0, 2000.0)] {
        h.state_mut().automate(Cmd::Run(
            "objects.add".into(),
            json!({"rectangle": [c.x + dx - 50.0, c.y + dy - 50.0, 100.0, 100.0]}),
        ));
    }
    settle(&mut h);
    assert_eq!(count(&h), 3);
    let ids: Vec<String> = h
        .state()
        .annotations()
        .unwrap()
        .all()
        .iter()
        .map(|a| a.id.clone())
        .collect();

    // S turns selection mode on; a rectangle then selects, not draws.
    h.key_press(Key::S);
    h.key_press(Key::R);
    h.run_steps(2);
    assert_eq!(h.state().state_json()["selection_mode"], true);
    assert!(h.query_by_label("Select").is_some());
    let half = (500.0 * vp.zoom) as f32;
    let p = center(&h);
    drag(
        &mut h,
        p - egui::vec2(half, half),
        p + egui::vec2(half, half),
    );
    assert_eq!(count(&h), 3, "selection mode draws nothing");
    let set = h.state().annotations().unwrap();
    assert!(set.is_selected(&ids[0]) && set.is_selected(&ids[1]));
    assert!(!set.is_selected(&ids[2]));

    // A line through only the first box selects just that one.
    let r = h
        .state_mut()
        .invoke(
            "objects.select-in",
            &json!({"geometry": {"type": "LineString", "coordinates": [[c.x - 300.0, c.y - 200.0], [c.x - 300.0, c.y + 200.0]]}}),
            patina_app::Source::Agent,
        )
        .unwrap();
    assert_eq!(r["selected"], json!([ids[0]]));

    // S again goes back to drawing.
    h.key_press(Key::S);
    h.run_steps(2);
    drag(
        &mut h,
        p - egui::vec2(20.0, 20.0),
        p + egui::vec2(20.0, 20.0),
    );
    assert_eq!(count(&h), 4);
}

/// N61 and N16: changes that leave locked annotations alone say so, and a
/// shape off the slide is refused.
#[test]
fn locked_and_off_slide_changes_say_why() {
    let mut h = harness();
    let run = |h: &mut Harness<'_, ViewerApp>, c: &str, a: Value| {
        h.state_mut().invoke(c, &a, patina_app::Source::Agent)
    };
    let off = run(
        &mut h,
        "objects.add",
        json!({"rectangle": [99999999, 99999999, 10, 10]}),
    );
    assert!(off.unwrap_err().contains("outside the slide"));
    let a = run(
        &mut h,
        "objects.add",
        json!({"rectangle": [100, 100, 50, 50], "class": "Tumor"}),
    )
    .unwrap();
    let b = run(
        &mut h,
        "objects.add",
        json!({"rectangle": [300, 100, 50, 50], "class": "Tumor"}),
    )
    .unwrap();
    let (a, b) = (
        a["id"].as_str().unwrap().to_owned(),
        b["id"].as_str().unwrap().to_owned(),
    );
    let class_of = |h: &mut Harness<'_, ViewerApp>, id: &str| {
        run(h, "objects.get", json!({"ids": [id]}))
            .unwrap()["features"][0]["properties"]["classification"]["name"]
            .as_str()
            .map(str::to_owned)
    };
    run(&mut h, "objects.lock", json!({"ids": [a]})).unwrap();

    // Only locked ones named: an error, as objects.update gives.
    let e = run(
        &mut h,
        "objects.translate",
        json!({"ids": [a], "dx": 5, "dy": 0}),
    )
    .unwrap_err();
    assert!(e.contains("locked"), "{e}");
    let e = run(
        &mut h,
        "objects.set-class",
        json!({"ids": [a], "class": "Stroma"}),
    )
    .unwrap_err();
    assert!(e.contains("locked"), "{e}");
    assert_eq!(class_of(&mut h, &a).as_deref(), Some("Tumor"));
    let e = run(
        &mut h,
        "objects.update",
        json!({"id": a, "class": "Stroma"}),
    )
    .unwrap_err();
    assert!(e.contains("locked"), "{e}");
    assert_eq!(class_of(&mut h, &a).as_deref(), Some("Tumor"));
    let e = run(&mut h, "edit.delete", json!({"ids": [a]})).unwrap_err();
    assert!(e.contains("locked"), "{e}");
    run(&mut h, "edit.select-all", json!({})).unwrap();
    run(&mut h, "objects.lock", json!({})).unwrap();
    let e = run(&mut h, "objects.simplify", json!({})).unwrap_err();
    assert!(e.contains("locked"), "{e}");
    run(&mut h, "objects.unlock", json!({"ids": [b]})).unwrap();

    // Some locked: done for the rest, and the locked ones are named.
    let r = run(
        &mut h,
        "objects.set-class",
        json!({"ids": [a, b], "class": "Stroma"}),
    )
    .unwrap();
    assert_eq!(r["changed"], 1);
    assert_eq!(r["locked"], json!([a]));
    assert_eq!(class_of(&mut h, &a).as_deref(), Some("Tumor"));
    assert_eq!(class_of(&mut h, &b).as_deref(), Some("Stroma"));
    let r = run(
        &mut h,
        "objects.set-class",
        json!({"ids": ["nope"], "class": "Stroma"}),
    );
    assert!(r.unwrap_err().contains("no annotation nope"));
    // Unlocking in the same objects.update call is still allowed.
    run(
        &mut h,
        "objects.update",
        json!({"id": a, "locked": false, "class": "Stroma"}),
    )
    .unwrap();
    assert_eq!(class_of(&mut h, &a).as_deref(), Some("Stroma"));
    run(
        &mut h,
        "objects.update",
        json!({"id": a, "class": "Tumor", "locked": true}),
    )
    .unwrap();
    assert_eq!(class_of(&mut h, &a).as_deref(), Some("Tumor"));

    let r = run(
        &mut h,
        "objects.translate",
        json!({"ids": [a, b], "dx": 5, "dy": 0}),
    )
    .unwrap();
    assert_eq!(r["moved"], 1);
    assert_eq!(r["locked"], json!([a]));
    let r = run(
        &mut h,
        "objects.translate",
        json!({"ids": ["nope"], "dx": 5, "dy": 0}),
    );
    assert!(r.unwrap_err().contains("no annotation nope"));
    let r = run(&mut h, "edit.delete", json!({"ids": [a, b]})).unwrap();
    assert_eq!(
        (r["deleted"].as_u64(), &r["locked"]),
        (Some(1), &json!([a]))
    );
    assert_eq!(count(&h), 1);
}

/// Two people's shapes: coloured by person, one of them switched off and so
/// not picked either, from the panel as from commands.
#[test]
fn shapes_are_told_apart_by_who_drew_them() {
    let mut h = harness();
    let square = |x: f64, by: &str| {
        json!({
            "type": "Feature", "id": format!("of-{by}"),
            "geometry": {"type": "Polygon", "coordinates": [[[x, 30000.0], [x + 3000.0, 30000.0], [x + 3000.0, 33000.0], [x, 33000.0], [x, 30000.0]]]},
            "properties": {"objectType": "annotation", "patina": {"author": by, "owner": by}}
        })
    };
    let run = |h: &mut Harness<'static, ViewerApp>, id: &str, args| {
        let r = h.state_mut().invoke(id, &args, Source::Agent);
        settle(h);
        r
    };
    let one = json!({"type": "FeatureCollection", "features": [square(50000.0, "ann")]});
    run(&mut h, "objects.import", json!({"geojson": one})).unwrap();
    assert!(h.query_by_label("My annotations").is_some());
    assert!(h.query_by_label("Colour by").is_none(), "only one person");
    let two = json!({"type": "FeatureCollection", "features": [square(56000.0, "ben")]});
    run(&mut h, "objects.import", json!({"geojson": two})).unwrap();
    assert!(h.query_by_label("Colour by").is_some());

    h.get_by_label("Person").click();
    settle(&mut h);
    let who = run(&mut h, "objects.people", json!({})).unwrap();
    assert_eq!(who["by"], "person");
    let [ann, ben] = [&who["people"][0], &who["people"][1]];
    assert_eq!(
        (&ann["login"], &ben["login"]),
        (&json!("ann"), &json!("ben"))
    );
    assert_ne!(ann["color"], ben["color"]);

    h.get_by_label("Hide ben").click();
    settle(&mut h);
    let who = run(&mut h, "objects.people", json!({})).unwrap();
    assert_eq!(who["people"][1]["shown"], false, "{who}");
    run(&mut h, "objects.select", json!({"ids": []})).unwrap();
    run(&mut h, "view.set", json!({"center": [57500.0, 31500.0]})).unwrap();
    let at = center(&h);
    click(&mut h, at);
    let picked =
        |h: &Harness<'static, ViewerApp>| h.state().annotations().unwrap().selected_ids().to_vec();
    assert!(picked(&h).is_empty(), "a hidden shape can't be picked");
    run(&mut h, "view.person", json!({"login": "ben", "on": true})).unwrap();
    click(&mut h, at);
    assert_eq!(picked(&h), ["of-ben"]);
    // Where the two differ: here everywhere, since their squares don't meet.
    h.get_by_label("Show where they differ").click();
    settle(&mut h);
    assert!(h.query_by_label_contains("Overlap 0% (Dice)").is_some());
    let two = json!({"first": "ann", "second": "ben"});
    let d = run(&mut h, "objects.differences", two).unwrap();
    assert_eq!(d["dice"], 0.0, "{d}");
    assert_eq!(d["areas"].as_array().unwrap().len(), 2);
    assert_eq!(d["first_only"]["area_px"], 9e6);
    // Showing or hiding someone ends it.
    h.get_by_label("Hide ben").click();
    settle(&mut h);
    assert!(h.query_by_label_contains("Overlap").is_none());
    let who = run(&mut h, "objects.people", json!({})).unwrap();
    assert_eq!(who["people"][1]["shown"], false, "{who}");
    let same = json!({"first": "ann", "second": "ann"});
    assert!(run(&mut h, "view.differences", same).is_err());
    let err = run(&mut h, "view.person", json!({"login": "eve"})).unwrap_err();
    assert!(err.contains("nothing"), "{err}");
}

#[test]
fn catalog_layers_get_their_own_card_and_shift_digits_pick_a_class() {
    let mut h = harness();
    let contour = |x: f64| {
        json!({
            "type": "Feature",
            "geometry": {"type": "Polygon", "coordinates": [[[x, 30000.0], [x + 3000.0, 30000.0], [x, 33000.0], [x, 30000.0]]]},
            "properties": {
                "objectType": "annotation",
                "isLocked": true,
                "catalogLayer": "camelyon16/tumour-contours",
                "classification": {"name": "Tumor", "color": [200, 0, 0]},
                "patina": {
                    "author": "CAMELYON16 pathologists",
                    "description": "Tumour contours from CAMELYON16 2.0 (CC0-1.0), slide tumor_001"
                }
            }
        })
    };
    h.state_mut().automate(Cmd::Run(
        "objects.import".into(),
        json!({"geojson": {"type": "FeatureCollection", "features": [contour(50000.0), contour(56000.0)]}}),
    ));
    h.state_mut().automate(Cmd::Run(
        "objects.add".into(),
        json!({"rectangle": [60000, 40000, 2000, 2000], "class": "Stroma"}),
    ));
    settle(&mut h);
    assert_eq!(count(&h), 3);
    // The catalog's shapes have their own card, named in plain words, and
    // stay out of the list of shapes drawn here.
    assert!(h.query_by_label("Tumour contours").is_some());
    assert!(
        h.query_by_label("CAMELYON16 pathologists · 2 shapes, locked")
            .is_some()
    );
    assert!(h.query_by_label("My annotations").is_some());
    assert!(h.query_by_label("Rectangle (Stroma)").is_some());
    assert!(h.query_by_label_contains("Polygon (Tumor)").is_none());
    // Classes nobody used stay in the toolbar picker.
    assert!(h.query_by_label("Necrosis").is_none());

    // Each layer's record: the catalog fills in what the shapes don't say.
    let list = h
        .state_mut()
        .invoke("layers.list", &json!({}), Source::Agent)
        .unwrap();
    let layers = list["layers"].as_array().unwrap();
    assert_eq!(layers.len(), 2, "{list}");
    let c16 = &layers[0];
    assert_eq!(c16["id"], "camelyon16/tumour-contours", "{c16}");
    assert_eq!(c16["title"], "Tumour contours");
    assert_eq!(c16["licence"], "CC0-1.0");
    assert!(c16["method"].as_str().unwrap().contains("by hand"), "{c16}");
    // What the mapping says about the published label. These shapes carry
    // only their class, as ones loaded before mappings do.
    let label = &c16["classes"][0]["published"][0];
    assert_eq!(label["published"], "Tumor", "{c16}");
    assert_eq!(
        (&label["count"], &label["kind"]),
        (&json!(2), &json!("region"))
    );
    assert_eq!(
        (&label["code"], &label["fit"]),
        (&json!("C9305"), &json!("narrower"))
    );
    assert!(!label["sources"].as_array().unwrap().is_empty());
    assert_eq!(layers[1]["title"], "My annotations");
    assert_eq!(layers[1]["count"], 1);
    let err = h
        .state_mut()
        .invoke("layers.describe", &json!({"id": "nope"}), Source::Agent)
        .unwrap_err();
    assert!(err.contains("layers.list"), "{err}");
    // The same record behind the card's info button.
    h.get_by_label("About Tumour contours").click();
    h.run_steps(10);
    assert!(h.query_by_label("About this layer").is_some());
    assert!(
        h.query_by_label_contains("Drawn by hand by a lab technician")
            .is_some()
    );
    assert!(
        h.query_by_label_contains("Published as \"Tumor\" (2)")
            .is_some()
    );
    assert!(
        h.query_by_label("Malignant Neoplasm (NCI Thesaurus C9305), the label is narrower")
            .is_some()
    );
    assert!(h.query_by_label("Copy citation").is_some());
    if cfg!(target_os = "linux") && std::env::var_os("PATINA_SKIP_SNAPSHOTS").is_none() {
        let opts = egui_kittest::SnapshotOptions::new()
            .threshold(2.0)
            .max_failed_pixels(2000);
        h.snapshot_options("layer_details", &opts);
    }

    // Shift+digit picks the class new shapes get; Shift+0 picks none.
    let picked = |h: &Harness<'_, ViewerApp>, name: &str| {
        let name = format!("Draw {name}");
        let chip = h.get_by_label(&name);
        chip.accesskit_node().toggled() == Some(egui::accesskit::Toggled::True)
    };
    h.state_mut()
        .invoke("view.mode", &json!({"mode": "annotate"}), Source::Agent)
        .unwrap();
    h.run_steps(3);
    assert!(picked(&h, "No class"));
    h.key_press_modifiers(Modifiers::SHIFT, Key::Num1);
    h.run_steps(2);
    let first = h.state().annotations().unwrap().classes()[0].name.clone();
    assert!(picked(&h, &first), "{first}");
    h.key_press_modifiers(Modifiers::SHIFT, Key::Num0);
    h.run_steps(2);
    assert!(picked(&h, "No class"));
}

/// #740: a set of counted points is as many as it has points, in the class
/// list beside the slide and on the project's page alike.
#[test]
fn counted_points_are_counted_one_by_one() {
    use egui_kittest::kittest::NodeT;
    fn run(h: &mut Harness<'_, ViewerApp>, id: &str, args: serde_json::Value) -> serde_json::Value {
        let r = h.state_mut().invoke(id, &args, patina_app::Source::User);
        let r = r.unwrap_or_else(|e| panic!("{id}: {e}"));
        settle(h);
        r
    }
    let mut h = harness();
    let h = &mut h;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("counts.patina");
    run(h, "project.new", json!({ "path": path, "name": "Counts" }));
    run(h, "project.add-slides", json!({ "paths": ["patina:demo"] }));
    run(h, "project.open-slide", json!({ "slide": "Demo slide" }));
    for (class, n) in [("Tumor", 7), ("Stroma", 4)] {
        let points: Vec<_> = (0..n).map(|i| [1000 + 100 * i, 1000]).collect();
        let geometry = json!({ "type": "MultiPoint", "coordinates": points });
        let args = json!({ "geometry": geometry, "class": class });
        run(h, "objects.add", args);
    }
    if h.query_by_label("Show the card").is_some() {
        run(h, "view.annotation-panel", json!({}));
    }
    for x in h.root().children_recursive() {
        let a = x.accesskit_node();
        if a.value().is_some() || a.label().is_some() {
            eprintln!("DBG {:?} {:?} {:?}", a.role(), a.label(), a.value());
        }
    }
    for n in ["7", "4", "11"] {
        let mut all = h.root().children_recursive();
        let there = all.any(|x| x.accesskit_node().value().as_deref() == Some(n));
        assert!(there, "{n} is in the list of layers");
    }
    let want = json!({ "Tumor": 7, "Stroma": 4 });
    let mut list = json!(null);
    // Saved a second after the last change.
    for _ in 0..300 {
        h.step();
        list = run(h, "project.list-slides", json!({}));
        if list["slides"][0]["annotation_counts"] == want {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("{list}");
}

/// Issues 674 and 848: a model's tiles are not cells, and a box of the PHI
/// check says where to look, not how much ink there is.
#[test]
fn tiles_and_places_to_check_are_named_for_what_they_are() {
    let mut h = harness();
    let square = |x: f64, side: f64, props: serde_json::Value| {
        json!({
            "type": "Feature",
            "geometry": {"type": "Polygon", "coordinates": [[[x, 20000.0], [x + side, 20000.0], [x + side, 20000.0 + side], [x, 20000.0 + side], [x, 20000.0]]]},
            "properties": props
        })
    };
    let file = std::env::temp_dir().join(format!("patina-tiles-{}.geojson", std::process::id()));
    let tile = |x| {
        square(
            x,
            512.0,
            json!({ "objectType": "tile", "measurements": { "Score": 0.5 } }),
        )
    };
    let tiles = json!({ "type": "FeatureCollection", "features": [tile(20000.0), tile(20512.0)] });
    std::fs::write(&file, tiles.to_string()).unwrap();
    let mut run = |command: &str, args| {
        h.state_mut().automate(Cmd::Run(command.into(), args));
        settle(&mut h);
        (
            h.query_by_label_contains("tiles").is_some(),
            h.query_by_label("Place to check").is_some(),
            h.query_by_label_contains("mm²").is_some(),
        )
    };
    let shown = run("detections.import-geojson", json!({ "path": file }));
    std::fs::remove_file(&file).unwrap();
    assert!(
        shown.0,
        "the card of a model's tiles doesn't call them tiles"
    );
    let boxes = |phi: bool| {
        let mut p =
            json!({ "objectType": "annotation", "classification": { "name": "Candidate" } });
        if phi {
            p["phi"] = json!("pen-mark");
        }
        json!({ "geojson": { "type": "FeatureCollection", "features": [square(30000.0, 8000.0, p)] } })
    };
    // A person's own shape of that class has its area.
    run("objects.import", boxes(false));
    let shown = run("edit.select-all", json!({}));
    assert_eq!((shown.1, shown.2), (false, true), "a drawn shape's size");
    run("edit.delete", json!({}));
    run("objects.import", boxes(true));
    let shown = run("edit.select-all", json!({}));
    assert_eq!((shown.1, shown.2), (true, false), "a box of the PHI check");
}
