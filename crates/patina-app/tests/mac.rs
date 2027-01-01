//! The Mac layout (`mac_chrome`) and the trackpad: no menu bar in the
//! window, the tools and the slide's name in one title bar, Settings, and
//! two-finger scrolling that pans while a mouse wheel zooms.
//!
//! The native parts (the system menu bar, the system font, files from
//! Finder) need AppKit's main thread, which test threads are not, so they
//! are left to a person's check; see docs/mac.md.
//!
//! With `PATINA_SAVE_RENDERS=DIR` the renders are written to DIR as PNGs,
//! for pull requests and docs.

use crate::common;

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use patina_app::{AutomationCmd as Cmd, StartOptions, ViewerApp};

const SIZE: egui::Vec2 = egui::vec2(1024.0, 640.0);

fn harness(options: StartOptions) -> Harness<'static, ViewerApp> {
    harness_sized(options, SIZE)
}

fn harness_sized(options: StartOptions, size: egui::Vec2) -> Harness<'static, ViewerApp> {
    Harness::builder()
        .with_size(size)
        .with_pixels_per_point(2.0)
        .wgpu_setup(common::shared_gpu())
        .build_eframe(move |cc| ViewerApp::new(cc, options))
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

/// Render, and save the image when PATINA_SAVE_RENDERS names a folder.
fn render(h: &mut Harness<'_, ViewerApp>, name: &str) {
    let image = h.render().expect("render");
    if let Some(dir) = std::env::var_os("PATINA_SAVE_RENDERS") {
        let dir = std::path::PathBuf::from(dir);
        std::fs::create_dir_all(&dir).unwrap();
        image.save(dir.join(format!("{name}.png"))).unwrap();
    }
}

fn mac(demo: bool) -> StartOptions {
    StartOptions {
        demo,
        mac_chrome: true,
        ..Default::default()
    }
}

#[test]
fn mac_layout_has_one_title_bar_and_no_window_menus() {
    let mut h = harness(mac(true));
    settle(&mut h);
    // The menus are in the system menu bar, not the window.
    assert_eq!(h.query_all_by_label("Analyze").count(), 0);
    // "Annotate" is the task tab over the slide, not a menu.
    assert_eq!(h.query_all_by_label("Annotate").count(), 1);
    // The search and the slide's name share the title bar.
    assert!(h.get_by_label_contains("Find anything").rect().top() < 52.0);
    assert!(h.query_all_by_label("Synthetic slide").count() >= 1);
    render(&mut h, "mac_slide");
}

#[test]
fn mac_start_screen() {
    let mut h = harness(mac(false));
    settle(&mut h);
    assert_eq!(h.query_all_by_label("Analyze").count(), 0);
    // No slide: no drawing tools in the title bar.
    assert_eq!(h.query_all_by_label("Move").count(), 0);
    render(&mut h, "mac_start");
}

#[test]
fn other_systems_keep_the_window_menus() {
    let mut h = harness(StartOptions {
        demo: true,
        ..Default::default()
    });
    settle(&mut h);
    assert_eq!(h.query_all_by_label("Analyze").count(), 1);
    render(&mut h, "window_menus");
}

#[test]
fn settings_turn_the_overview_off() {
    // Tall enough for the whole File menu, so Settings is on screen.
    let mut h = harness_sized(
        StartOptions {
            demo: true,
            ..Default::default()
        },
        egui::vec2(1024.0, 1100.0),
    );
    settle(&mut h);
    let overview = |h: &Harness<'_, ViewerApp>| {
        let hidden = h.state().state_json()["hidden_layers"].clone();
        !hidden.as_array().unwrap().iter().any(|l| l == "Overview")
    };
    assert!(overview(&h));
    h.get_by_label("File").click();
    h.run_steps(2);
    h.get_by_label("Settings…").click();
    settle(&mut h);
    render(&mut h, "settings");
    h.get_by_label("Show the overview of the whole slide")
        .click();
    settle(&mut h);
    assert!(!overview(&h));
}

fn wheel(source: egui::MouseWheelSource, delta: egui::Vec2) -> egui::Event {
    egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta,
        phase: egui::TouchPhase::Move,
        modifiers: egui::Modifiers::NONE,
        source,
    }
}

#[test]
fn trackpad_pans_and_the_wheel_zooms() {
    let mut h = harness(mac(true));
    h.state_mut().automate(Cmd::Zoom(4.0));
    settle(&mut h);
    let before = h.state().viewport().unwrap();
    let centre = egui::pos2(600.0, 350.0);

    h.event(egui::Event::PointerMoved(centre));
    h.step();
    h.event(wheel(
        egui::MouseWheelSource::Trackpad,
        egui::vec2(-40.0, -20.0),
    ));
    settle(&mut h);
    let swiped = h.state().viewport().unwrap();
    assert!(
        (swiped.zoom - before.zoom).abs() < 1e-12,
        "a swipe must not zoom"
    );
    // Fingers moving left and up move the view right and down.
    let dx = (swiped.center.x - before.center.x) * before.zoom;
    let dy = (swiped.center.y - before.center.y) * before.zoom;
    assert!(
        (dx - 40.0).abs() < 1.0 && (dy - 20.0).abs() < 1.0,
        "{dx} {dy}"
    );

    // A mouse wheel zooms.
    h.event(egui::Event::PointerMoved(centre));
    h.step();
    h.event(wheel(egui::MouseWheelSource::Wheel, egui::vec2(0.0, 120.0)));
    settle(&mut h);
    let zoomed = h.state().viewport().unwrap();
    assert!(
        zoomed.zoom > swiped.zoom,
        "{} vs {}",
        zoomed.zoom,
        swiped.zoom
    );
}
