//! UI tests: the real `ViewerApp` in a headless egui harness.
//!
//! Widgets are found through AccessKit (the accessibility tree), so the
//! tests click menus and read labels the way a screen reader would. Frames
//! are rendered with wgpu, including the slide canvas, and compared against
//! the PNGs in `tests/snapshots/`. On a mismatch the harness writes
//! `NAME.new.png` and `NAME.diff.png` next to them; run with
//! `UPDATE_SNAPSHOTS=1` to accept new images.
//!
//! Snapshots are compared on Linux only, where CI renders with Mesa's
//! software Vulkan like a developer's container does. Other platforms run
//! the same interactions and skip the image comparison.

mod common;

use egui_kittest::kittest::{By, Queryable};
use egui_kittest::{Harness, SnapshotOptions};
use patina_app::{AutomationCmd as Cmd, StartOptions, ViewerApp};

const SIZE: egui::Vec2 = egui::vec2(1024.0, 640.0);

fn harness(options: StartOptions) -> Harness<'static, ViewerApp> {
    Harness::builder()
        .with_size(SIZE)
        .with_pixels_per_point(1.0)
        .wgpu_setup(common::shared_gpu())
        .build_eframe(move |cc| ViewerApp::new(cc, options))
}

/// Step frames until every visible tile has loaded and automation is idle.
/// Tiles load on worker threads, so this also sleeps between frames.
fn settle(h: &mut Harness<'_, ViewerApp>) {
    for _ in 0..2000 {
        h.step();
        if h.state().is_settled() && !h.state().automation_busy() {
            // A few more frames so egui's layout and animations finish.
            h.run_steps(4);
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    panic!("viewer did not settle: {}", h.state().state_json());
}

fn snapshot(h: &mut Harness<'_, ViewerApp>, name: &str) {
    if cfg!(target_os = "linux") && std::env::var_os("PATINA_SKIP_SNAPSHOTS").is_none() {
        // Software rasterisers differ slightly between Mesa versions, so
        // allow small per-pixel differences on a few pixels.
        let opts = SnapshotOptions::new()
            .threshold(2.0)
            .max_failed_pixels((SIZE.x * SIZE.y * 0.002) as usize);
        h.snapshot_options(name, &opts);
    } else {
        // Still render, so the wgpu path is exercised.
        let _ = h.render();
    }
}

/// Drag with the primary button over several frames, like a person would.
fn drag(h: &mut Harness<'_, ViewerApp>, from: egui::Pos2, to: egui::Pos2) {
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    h.event(egui::Event::PointerMoved(from));
    h.step();
    h.event(button(from, true));
    h.step();
    for i in 1..=10 {
        h.event(egui::Event::PointerMoved(from.lerp(to, i as f32 / 10.0)));
        h.step();
    }
    h.event(button(to, false));
    h.step();
}

fn demo() -> StartOptions {
    StartOptions {
        demo: true,
        ..Default::default()
    }
}

#[test]
fn opens_the_demo_from_the_file_menu() {
    let mut h = harness(StartOptions::default());
    settle(&mut h);
    assert!(h.query_by_label("Synthetic slide").is_none());

    h.get_by_label("File").click();
    h.run_steps(2);
    h.get_by_label_contains("Open demo slide").click();
    settle(&mut h);

    // The slide name shows in the menu bar and the side panel.
    assert!(h.query_all_by_label("Synthetic slide").count() >= 1);
    assert!(h.query_all_by_label("120000 × 80000 px").count() >= 2);
    snapshot(&mut h, "demo_fit");
}

#[test]
fn keyboard_and_menus_zoom() {
    let mut h = harness(demo());
    settle(&mut h);
    let fit = h.state().viewport().unwrap().zoom;

    h.key_press(egui::Key::Plus);
    settle(&mut h);
    let zoomed = h.state().viewport().unwrap().zoom;
    assert!((zoomed / fit - 1.5).abs() < 1e-6, "{zoomed} vs {fit}");

    // View → Actual pixels: one slide pixel per screen pixel at 1x.
    h.get_by_label("View").click();
    h.run_steps(2);
    h.get_by_label_contains("Actual pixels").click();
    settle(&mut h);
    assert!((h.state().viewport().unwrap().zoom - 1.0).abs() < 1e-9);

    h.key_press(egui::Key::Num0);
    settle(&mut h);
    assert!((h.state().viewport().unwrap().zoom - fit).abs() < 1e-9);
}

#[test]
fn dragging_the_canvas_pans() {
    let mut h = harness(demo());
    settle(&mut h);
    h.state_mut().automate(Cmd::Zoom(4.0));
    settle(&mut h);
    let before = h.state().viewport().unwrap();

    drag(&mut h, egui::pos2(500.0, 300.0), egui::pos2(300.0, 200.0));
    settle(&mut h);
    let after = h.state().viewport().unwrap();
    // Dragging left and up moves the view right and down, by the drag
    // distance in slide pixels.
    let dx = (after.center.x - before.center.x) * before.zoom;
    let dy = (after.center.y - before.center.y) * before.zoom;
    assert!(
        (dx - 200.0).abs() < 2.0 && (dy - 100.0).abs() < 2.0,
        "{dx} {dy}"
    );
    snapshot(&mut h, "demo_zoomed_panned");
}

#[test]
fn display_adjustments_and_panels() {
    let mut h = harness(demo());
    h.state_mut().automate(Cmd::Zoom(40.0));
    h.state_mut().automate(Cmd::Adjust(0.05, 1.5, 0.8));
    settle(&mut h);
    assert!(h.query_all_by_label("Brightness").next().is_some());
    snapshot(&mut h, "demo_adjusted");

    // The I key hides slide details; the panel still shows Display.
    h.key_press(egui::Key::I);
    settle(&mut h);
    assert!(h.query_by_label("Pixel size").is_none());
    assert!(h.query_all_by_label("Brightness").next().is_some());
}

fn multiplex() -> StartOptions {
    StartOptions {
        demo_multiplex: true,
        zoom: Some(30.0),
        ..Default::default()
    }
}

#[test]
fn multiplex_channels_toggle() {
    let mut h = harness(multiplex());
    settle(&mut h);
    for name in ["DAPI", "CD3", "CD8", "CD20", "PanCK", "CD68"] {
        assert!(h.query_all_by_label(name).count() >= 1, "{name} missing");
    }
    // Statistics arrived and every channel got the Auto range.
    let st = h.state().state_json();
    assert_eq!(st["channel_stats"].as_array().unwrap().len(), 6);
    let max = st["channels"][1]["max"].as_f64().unwrap();
    assert!(max < 65_535.0 && max > 1000.0, "{max}");
    // Default colours: DAPI blue, CD3 at 520 nm green.
    assert_eq!(st["channels"][0]["color"], "0000ff");
    assert_eq!(st["channels"][1]["color"], "00ff00");
    snapshot(&mut h, "multiplex");
    let read = st["tiles_read"].as_u64().unwrap();
    let blends = st["gpu_blends"].as_u64().unwrap();
    assert!(read > 0 && blends >= read, "{read} read, {blends} blended");

    h.state_mut()
        .automate(Cmd::Channel(0, patina_app::Toggle::Off));
    settle(&mut h);
    let st = h.state().state_json();
    assert_eq!(st["channels"][0]["visible"], false);
    assert_eq!(st["channels"][1]["visible"], true);
    // Hiding a channel re-blends the tiles on the GPU without reading any.
    assert_eq!(st["tiles_read"].as_u64(), Some(read));
    assert!(st["gpu_blends"].as_u64().unwrap() > blends);
    snapshot(&mut h, "multiplex_dapi_off");

    // Key 1 toggles channel 1 back on, as in QuPath; key 2 hides CD3.
    h.key_press(egui::Key::Num1);
    h.key_press(egui::Key::Num2);
    settle(&mut h);
    let st = h.state().state_json();
    assert_eq!(st["channels"][0]["visible"], true);
    assert_eq!(st["channels"][1]["visible"], false);
    // Showing it again needs no reads either: the tiles kept its plane.
    assert_eq!(st["tiles_read"].as_u64(), Some(read));

    // Clicking a channel's coloured button toggles it (OMERO.iviewer).
    h.get_by_role_and_label(egui::accesskit::Role::Button, "CD3")
        .click();
    settle(&mut h);
    assert_eq!(h.state().state_json()["channels"][1]["visible"], true);
}

#[test]
fn channel_ranges_and_presets() {
    let mut h = harness(multiplex());
    settle(&mut h);
    let auto = h.state().state_json();

    // The Full range button runs image.full-range.
    h.get_by_label("Full range").click();
    settle(&mut h);
    let st = h.state().state_json();
    for c in st["channels"].as_array().unwrap() {
        assert_eq!(
            (c["min"].as_f64(), c["max"].as_f64()),
            (Some(0.0), Some(65_535.0))
        );
    }

    // Min/Max uses each channel's data range.
    h.state_mut().automate(Cmd::Run(
        "image.min-max-range".into(),
        serde_json::json!({}),
    ));
    settle(&mut h);
    let st = h.state().state_json();
    assert_eq!(st["channels"][2]["max"], st["channel_stats"][2]["max"]);

    let read = st["tiles_read"].as_u64().unwrap();

    // Ranges and colours through automation, one channel at a time.
    h.state_mut().automate(Cmd::ChannelRange(2, 500.0, 9000.0));
    h.state_mut()
        .automate(Cmd::ChannelColor(2, [255, 255, 255]));
    h.state_mut()
        .automate(Cmd::Range(patina_core::RangePreset::Auto, Some(0)));
    settle(&mut h);
    let st = h.state().state_json();
    assert_eq!(st["channels"][2]["min"], 500.0);
    assert_eq!(st["channels"][2]["max"], 9000.0);
    assert_eq!(st["channels"][2]["color"], "ffffff");
    assert_eq!(st["channels"][0]["max"], auto["channels"][0]["max"]);
    assert_eq!(st["selected_channel"], 0);
    // Ranges and colours blend on the GPU: no tile was read again.
    assert_eq!(st["tiles_read"].as_u64(), Some(read));
    snapshot(&mut h, "multiplex_ranges");
}

#[test]
fn cursor_readout_shows_channel_values() {
    let mut h = harness(multiplex());
    settle(&mut h);
    h.event(egui::Event::PointerMoved(egui::pos2(450.0, 300.0)));
    settle(&mut h);
    let st = h.state().state_json();
    let cur = &st["cursor"];
    let values = cur["values"]
        .as_array()
        .unwrap_or_else(|| panic!("no readout values: {st}"));
    assert_eq!(values.len(), 6);
    // The same pixel read at full resolution through the API.
    let (x, y) = (cur["x"].as_f64().unwrap(), cur["y"].as_f64().unwrap());
    assert!(x > 0.0 && y > 0.0);
    assert!(h.query_all_by_label_contains("x ").count() >= 1);
    snapshot(&mut h, "multiplex_readout");

    // Brightfield shows R, G, B.
    let mut h = harness(demo());
    settle(&mut h);
    h.event(egui::Event::PointerMoved(egui::pos2(450.0, 300.0)));
    settle(&mut h);
    let st = h.state().state_json();
    assert_eq!(st["cursor"]["values"].as_array().unwrap().len(), 3);
    assert!(h.query_all_by_label_contains("RGB ").count() >= 1);
}

/// Whether the slide is whole, fitted along its limiting side and centred
/// in the canvas, from `state_json`.
fn assert_fitted(st: &serde_json::Value) {
    let c: Vec<f64> = serde_json::from_value(st["canvas"].clone()).unwrap();
    let (cw, ch) = (c[2] - c[0], c[3] - c[1]);
    let (w, h, z) = (
        st["width"].as_f64().unwrap(),
        st["height"].as_f64().unwrap(),
        st["zoom"].as_f64().unwrap(),
    );
    let center: Vec<f64> = serde_json::from_value(st["center"].clone()).unwrap();
    assert!((center[0] - w / 2.0).abs() * z < 1.0, "not centred: {st}");
    assert!((center[1] - h / 2.0).abs() * z < 1.0, "not centred: {st}");
    let fill = (w * z / cw).max(h * z / ch);
    assert!((0.9..=1.0).contains(&fill), "not fitted ({fill}): {st}");
}

#[test]
fn a_slide_opens_on_the_whole_canvas_with_panels_collapsed() {
    let mut h = harness(StartOptions {
        panels_collapsed: true,
        ..demo()
    });
    settle(&mut h);
    let st = h.state().state_json();
    let hidden = st["hidden_layers"].to_string();
    for p in ["AnnotationPanel", "SlidePanel", "AdjustPanel"] {
        assert!(hidden.contains(p), "{p} starts open: {hidden}");
    }
    let c: Vec<f32> = serde_json::from_value(st["canvas"].clone()).unwrap();
    // Only the place rail and the two slim panel rails are taken from
    // the width.
    assert!(c[2] - c[0] >= SIZE.x - 72.0 - 68.0, "canvas {c:?}");
    assert_fitted(&st);

    // The right rail opens the display and slide panels; the untouched
    // slide fits the smaller canvas again.
    let at = egui::pos2(c[2] + 10.0, c[1] + 200.0);
    h.event(egui::Event::PointerMoved(at));
    h.step();
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
        h.step();
    }
    settle(&mut h);
    let st = h.state().state_json();
    assert!(
        !st["hidden_layers"].to_string().contains("AdjustPanel"),
        "{st}"
    );
    let c2: Vec<f32> = serde_json::from_value(st["canvas"].clone()).unwrap();
    assert!(c2[2] < c[2] - 100.0, "the panel did not open: {c2:?}");
    assert_fitted(&st);
}

/// The viewer's modes are tabs leading the toolbar row, not squeezed in at
/// the right end of the menu bar.
#[test]
fn modes_lead_the_toolbar_row() {
    let mut h = harness(demo());
    settle(&mut h);
    let file = h.get_by_label("File").rect();
    let slide = h
        .query_all(By::new().label("Slide").role(egui::accesskit::Role::Button))
        .map(|n| n.rect())
        .next()
        .expect("a Slide tab");
    let explore = h.get_by_label("Explore").rect();
    let rect = h.get_by_label("Rectangle").rect();
    assert!(
        slide.top() > file.bottom(),
        "Slide {slide:?} is in the menu bar"
    );
    assert!(
        (slide.center().y - rect.center().y).abs() < 4.0,
        "the tabs and tools are on one row: {slide:?} {rect:?}"
    );
    assert!(slide.left() < explore.left() && explore.right() < rect.left());
}

/// A first-time viewer whose slide has layers sees a hint beside the
/// collapsed Layers rail; Show layers opens the panel, and the hint does
/// not come back once seen.
#[test]
fn a_hint_points_new_viewers_at_the_layers() {
    let mut h = harness(StartOptions {
        panels_collapsed: true,
        ..demo()
    });
    settle(&mut h);
    // No layers yet: the rail, but no hint.
    assert!(h.query_by_label("Show layers").is_none());
    h.get_by_label("Layers");
    h.state_mut().automate(Cmd::Run(
        "objects.add".into(),
        serde_json::json!({"rectangle": [2000, 2000, 9000, 6000], "class": "Tumor"}),
    ));
    settle(&mut h);
    h.get_by_label_contains("This slide has a layer");
    snapshot(&mut h, "layers_hint");
    h.get_by_label("Show layers").click();
    settle(&mut h);
    let st = h.state().state_json();
    assert!(
        !st["hidden_layers"].to_string().contains("AnnotationPanel"),
        "the Layers panel did not open: {st}"
    );
    assert!(h.query_by_label("Show layers").is_none());

    // Collapsed again: the rail stays, the hint does not come back.
    h.state_mut().automate(Cmd::Run(
        "view.annotation-panel".into(),
        serde_json::json!({}),
    ));
    settle(&mut h);
    let st = h.state().state_json();
    assert!(
        st["hidden_layers"].to_string().contains("AnnotationPanel"),
        "{st}"
    );
    assert!(h.query_by_label("Show layers").is_none());
    h.get_by_label("Layers");
}
