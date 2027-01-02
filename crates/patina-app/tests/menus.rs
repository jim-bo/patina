//! The menus after the Mac re-test (N67, N74 to N77): the Edit menu reads
//! Undo, Redo, then Cut, Copy and Paste; File has Open Recent (and, in the
//! Mac menu bar, Close Window); the desktop has File > Sign out…, the
//! browser no Quit; and the drawing tools never run under the mode
//! switcher in the Mac title bar. See `tests/ui.rs` for how the harness
//! and snapshots work.

use crate::common;

use egui_kittest::kittest::{By, NodeT, Queryable};
use egui_kittest::{Harness, SnapshotOptions};
use patina_app::{Source, StartOptions, ViewerApp};
use serde_json::{Value, json};

fn harness(options: StartOptions, size: egui::Vec2) -> Harness<'static, ViewerApp> {
    Harness::builder()
        .with_size(size)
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

fn snapshot(h: &mut Harness<'_, ViewerApp>, name: &str, size: egui::Vec2) {
    if cfg!(target_os = "linux") && std::env::var_os("PATINA_SKIP_SNAPSHOTS").is_none() {
        let opts = SnapshotOptions::new()
            .threshold(2.0)
            .max_failed_pixels((size.x * size.y * 0.002) as usize);
        h.snapshot_options(name, &opts);
    } else {
        let _ = h.render();
    }
}

fn run(h: &mut Harness<'_, ViewerApp>, id: &str, args: Value) -> Result<Value, String> {
    h.state_mut().invoke(id, &args, Source::Agent)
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

const WIDE: egui::Vec2 = egui::vec2(1280.0, 800.0);

fn demo() -> StartOptions {
    StartOptions {
        demo: true,
        ..Default::default()
    }
}

/// A menu item by its text: the accessible label also carries the
/// shortcut ("Undo ⌘Z"), so match the start.
fn item<'a>(h: &'a Harness<'_, ViewerApp>, label: &'a str) -> egui_kittest::Node<'a> {
    let mut found: Vec<_> = h
        .query_all(By::new().label_contains(label))
        .filter(|n| {
            let l = n.accesskit_node().label().unwrap_or_default();
            l == label
                || l.starts_with(&format!("{label} "))
                || l.starts_with(&format!("{label}\t"))
        })
        .collect();
    assert!(!found.is_empty(), "no menu item {label}");
    found.remove(0)
}

/// The top of an item's rectangle, to read a menu's order on screen.
fn top(h: &Harness<'_, ViewerApp>, label: &str) -> f32 {
    item(h, label).rect().top()
}

/// N74, N75: Undo above Redo, then Cut, Copy and Paste, as in every Mac
/// app. The Mac menu bar is built from the same registry in the same order.
#[test]
fn edit_menu_reads_undo_redo_cut_copy_paste() {
    let mut h = harness(demo(), WIDE);
    settle(&mut h);
    h.get_by_label("Edit").click();
    h.run_steps(2);
    let order = [
        "Undo",
        "Redo",
        "Cut",
        "Copy",
        "Paste",
        "Delete selected",
        "Select all annotations",
    ];
    let tops: Vec<f32> = order.iter().map(|l| top(&h, l)).collect();
    assert!(
        tops.windows(2).all(|w| w[0] < w[1]),
        "Edit menu order {order:?}: {tops:?}"
    );
    snapshot(&mut h, "menu_edit", WIDE);
}

const SQUARE: &str = r#"{"type":"FeatureCollection","features":[{"type":"Feature","geometry":{"type":"Polygon","coordinates":[[[100,100],[400,100],[400,400],[100,400],[100,100]]]},"properties":{"objectType":"annotation","name":"Square"}}]}"#;

fn count(h: &mut Harness<'_, ViewerApp>) -> usize {
    run(h, "objects.get", json!({})).unwrap()["features"]
        .as_array()
        .map_or(0, Vec::len)
}

/// Cut and Paste move annotations through the clipboard as GeoJSON.
#[test]
fn cut_copy_and_paste_annotations() {
    let mut h = harness(demo(), WIDE);
    settle(&mut h);
    run(&mut h, "objects.import", json!({ "geojson": SQUARE })).unwrap();
    settle(&mut h);
    assert_eq!(count(&mut h), 1);
    run(&mut h, "edit.escape", json!({})).unwrap();
    let err = run(&mut h, "edit.cut", json!({})).unwrap_err();
    assert!(err.contains("select"), "{err}");

    run(&mut h, "edit.select-all", json!({})).unwrap();
    run(&mut h, "edit.copy", json!({})).unwrap();
    run(&mut h, "edit.paste", json!({})).unwrap();
    settle(&mut h);
    assert_eq!(count(&mut h), 2, "a pasted copy");

    run(&mut h, "edit.select-all", json!({})).unwrap();
    let cut = run(&mut h, "edit.cut", json!({})).unwrap();
    assert_eq!(cut["cut"], 2, "{cut}");
    settle(&mut h);
    assert_eq!(count(&mut h), 0);
    run(&mut h, "edit.paste", json!({})).unwrap();
    settle(&mut h);
    assert_eq!(count(&mut h), 2, "the cut shapes come back");
}

/// N77, N76: File has Open Recent with the library's projects, Sign out…,
/// and (on the desktop) Settings and Quit.
#[test]
fn file_menu_has_open_recent_and_sign_out() {
    let dir = temp_dir("menus");
    let mut h = harness(
        StartOptions {
            config_dir: Some(dir.clone()),
            ..Default::default()
        },
        egui::vec2(1280.0, 1000.0),
    );
    settle(&mut h);
    run(&mut h, "project.new", json!({ "name": "Tonsil cohort" })).unwrap();
    settle(&mut h);
    run(&mut h, "project.close", json!({})).unwrap();
    settle(&mut h);

    h.get_by_label("File").click();
    h.run_steps(2);
    for label in ["Open slide…", "Open Recent", "Sign out…", "Quit Patina"] {
        item(&h, label);
    }
    assert!(top(&h, "Open slide…") < top(&h, "Open Recent"));
    item(&h, "Open Recent").hover();
    h.run_steps(3);
    snapshot(&mut h, "menu_file_open_recent", egui::vec2(1280.0, 1000.0));
    // Home lists it too, on a card further down.
    h.query_all_by_label("Tonsil cohort")
        .min_by(|a, b| a.rect().top().total_cmp(&b.rect().top()))
        .unwrap()
        .click();
    settle(&mut h);
    let open = run(&mut h, "project.info", json!({})).unwrap();
    assert_eq!(open["name"], "Tonsil cohort", "{open}");

    // Not signed in anywhere: Sign out… says so.
    let err = run(&mut h, "server.sign-out-menu", json!({})).unwrap_err();
    assert!(err.contains("not signed in"), "{err}");
    std::fs::remove_dir_all(dir).ok();
}

/// The task tabs and the drawing tools float over the slide, inside the
/// canvas and clear of the card, at any width a laptop has.
#[test]
fn tabs_and_tools_stay_clear_of_the_card() {
    let mut results = egui_kittest::SnapshotResults::new();
    for width in [1512.0, 1280.0, 1024.0] {
        let size = egui::vec2(width, 800.0);
        let mut h = harness(
            StartOptions {
                demo: true,
                mac_chrome: true,
                ..Default::default()
            },
            size,
        );
        settle(&mut h);
        run(&mut h, "view.mode", json!({ "mode": "annotate" })).unwrap();
        settle(&mut h);
        let card = h.get_by_label("Fold the card").rect().right();
        // The card keeps its place at the top: nothing reaches it.
        let fold = h.get_by_label("Fold the card").rect();
        let look = h.get_by_label("Look").rect();
        assert!(
            fold.top() < look.bottom(),
            "at {width} pt the card moved down"
        );
        for name in ["Look", "Undo last change"] {
            let r = h.get_by_label(name).rect();
            assert!(r.left() > card, "at {width} pt {name} is under the card");
        }
        for name in ["Review", "Select"] {
            let r = h.get_by_label(name).rect();
            assert!(r.right() < width, "at {width} pt {name} is cut off");
        }
        snapshot(&mut h, &format!("mac_title_bar_{width}"), size);
        results.extend_harness(&mut h);
    }
}

/// Help > About Patina shows the logo above the name and version.
#[test]
fn about_shows_the_logo() {
    let size = egui::vec2(1000.0, 700.0);
    let mut h = harness(demo(), size);
    settle(&mut h);
    // The rail has a Help button too; the menu is the one at the top.
    h.get_all_by_label("Help")
        .min_by(|a, b| a.rect().top().total_cmp(&b.rect().top()))
        .unwrap()
        .click();
    h.run_steps(4);
    h.get_by_label("About Patina").click();
    h.run_steps(4);
    let logo = h.get_by_label("Patina logo").rect();
    assert_eq!(logo.size(), egui::vec2(96.0, 96.0));
    snapshot(&mut h, "about", size);
}
