//! Phase 7, Compare, in the real app: panes, links, landmarks, automatic
//! registration, the registered overlay and the lens, all driven through
//! commands as an agent would (MCP calls the same registry). Uses the demo
//! slide and a copy of it moved by a known transform, so it needs no files.
//! See `tests/ui.rs` for how the harness and snapshots work.

use crate::common;

use egui_kittest::kittest::Queryable;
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
    // Long enough for an automatic registration on a slow CI machine: its
    // second, finer fit reads the slides at close to cell resolution.
    let start = std::time::Instant::now();
    while start.elapsed() < std::time::Duration::from_secs(180) {
        h.step();
        // The slide list's thumbnails come from the background read of the
        // project's slides, which "settled" does not cover.
        if h.state().is_settled()
            && !h.state().automation_busy()
            && h.state().state_json()["project"]["reading"] != true
        {
            h.run_steps(4);
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    panic!("viewer did not settle: {}", h.state().state_json());
}

fn snapshot(h: &mut Harness<'_, ViewerApp>, name: &str) {
    // A message about what a command did stays up for five seconds, and a
    // slow machine takes more steps to settle than a fast one. Five seconds
    // of steps puts every machine past it.
    h.run_steps(20);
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
    assert_eq!(pane(&s, 1)["name"], "patina:demo-moved");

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
    // The points fit perfectly, which says nothing about the rest.
    assert!(last["fit_residual_um"].as_f64().unwrap() < 1e-3, "{last}");
    assert_eq!(last["status"], "not_verified", "{last}");
    assert_eq!(last["trust"], "from 4 landmarks, not verified");
    let regs = run(&mut h, "registration.list", json!({}));
    assert_eq!(regs.as_array().unwrap().len(), 1);
    assert_eq!(regs[0]["fixed"], fixed.as_str());
    assert_eq!(regs[0]["moving"], moving.as_str());

    // Automatic registration in the background. It is collected, and waited
    // for, also when the slides are no longer being compared.
    let started = run(&mut h, "registration.run", json!({"method": "similarity"}));
    assert_eq!(started["state"], "running");
    // Seen at once: a message, and the pane being aligned says so.
    h.step();
    let note = h.state().notice().unwrap_or_default().to_owned();
    assert!(note.starts_with("Registering "), "{note}");
    run(&mut h, "compare.layout", json!({"rows": 1, "cols": 1}));
    settle(&mut h);
    let status = run(&mut h, "registration.status", json!({}));
    assert_eq!(status["state"], "done", "{status}");
    assert_eq!(status["status"], "verified", "{status}");
    run(&mut h, "compare.layout", json!({"rows": 1, "cols": 2}));
    run(&mut h, "compare.open", json!({"pane": 1, "slide": moving}));
    // Checked at near-cell resolution; the second fit is under 1 µm off.
    assert!(status["error_um"].as_f64().unwrap() < 5.0, "{status}");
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

/// Check points measure every alignment of the two slides and change none.
#[test]
fn check_points_measure_alignments_and_points_map_across() {
    let dir = temp_dir("compare-checks");
    let mut h = harness(StartOptions::default());
    settle(&mut h);
    let (fixed, moving) = two_panes(&mut h, &dir);
    let m = SyntheticSource::DEMO_MOVED;
    let on_fixed = |p: [f64; 2]| apply(&m, Vec2::new(p[0], p[1]));
    let places = [
        [10_000.0, 12_000.0],
        [90_000.0, 20_000.0],
        [50_000.0, 70_000.0],
        [100_000.0, 60_000.0],
        [60_000.0, 40_000.0],
    ];

    // Placed before anything is aligned. The points are 40 px (10 µm) to
    // the right of where the true transform puts them.
    let mut last = Value::Null;
    for p in places {
        let q = on_fixed(p);
        last = run(
            &mut h,
            "registration.add-check-point",
            json!({"fixed_px": [q.x + 40.0, q.y], "moving_px": p}),
        );
    }
    assert_eq!(last["points"].as_array().unwrap().len(), 5, "{last}");
    assert!(last["registrations"].as_array().unwrap().is_empty());
    assert!(
        h.state_mut()
            .invoke(
                "compare.map-point",
                &json!({"point_px": [1.0, 2.0]}),
                Source::Agent
            )
            .is_err(),
        "nothing to map through yet"
    );

    // An alignment made elsewhere is measured at once, and stays as it was.
    let file = dir.join("true.json");
    let t = patina_core::Transform::affine(m);
    std::fs::write(&file, serde_json::to_string(&t).unwrap()).unwrap();
    let imp = run(
        &mut h,
        "registration.import",
        json!({"path": file.to_string_lossy()}),
    );
    let regs = run(&mut h, "registration.list", json!({}));
    assert_eq!(regs[0]["status"], "verified", "{regs}");
    assert!(
        (regs[0]["error_um"].as_f64().unwrap() - 10.0).abs() < 0.01,
        "{regs}"
    );
    assert_eq!(
        regs[0]["trust"],
        "median error 10.0 µm at 5 check points (largest 10.0 µm), a few cells"
    );

    // A landmark would replace that alignment with a fit to one point.
    let refused = h.state_mut().invoke(
        "registration.add-landmark",
        &json!({"registration": imp["registration"], "fixed_px": [1.0, 2.0], "moving_px": [3.0, 4.0]}),
        Source::Agent,
    );
    assert!(refused.unwrap_err().contains("add-check-point"));

    // Both ways through it.
    let p = [30_000.0, 25_000.0];
    let q = run(
        &mut h,
        "compare.map-point",
        json!({"from": moving, "to": fixed, "point_px": p}),
    );
    let want = on_fixed(p);
    assert!(
        (q["point_px"][0].as_f64().unwrap() - want.x).abs() < 0.01,
        "{q}"
    );
    let back = run(
        &mut h,
        "compare.map-point",
        json!({"point_px": q["point_px"]}),
    );
    assert!(
        (back["point_px"][1].as_f64().unwrap() - p[1]).abs() < 0.01,
        "{back}"
    );
    assert_eq!(back["status"], "verified");

    // With one taken away there are too few to give an error.
    let left = run(
        &mut h,
        "registration.remove-check-point",
        json!({"index": 0}),
    );
    assert_eq!(left["registrations"][0]["at_points"]["count"], 4, "{left}");
    assert_eq!(left["registrations"][0]["status"], "not_verified");

    // Clicking them in: the same command again stops.
    run(&mut h, "registration.check-mode", json!({}));
    settle(&mut h);
    assert_eq!(h.state().state_json()["compare"]["check_mode"], true);
    snapshot(&mut h, "compare_check_points");
    run(&mut h, "registration.check-mode", json!({}));
    assert_eq!(h.state().state_json()["compare"]["landmark_mode"], false);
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

/// A stained slide on the left, a multiplex one on the right. Returns
/// their slide ids.
fn stained_and_multiplex(
    h: &mut Harness<'_, ViewerApp>,
    dir: &std::path::Path,
) -> (String, String) {
    let path = dir.join("two.patina");
    run(
        h,
        "project.new",
        json!({"path": path.to_string_lossy(), "name": "Two"}),
    );
    run(
        h,
        "project.add-slides",
        json!({"paths": ["patina:demo", "patina:demo-multiplex"]}),
    );
    let list = run(h, "project.list-slides", json!({}));
    let id = |uri: &str| {
        let s = list["slides"].as_array().unwrap();
        let s = s.iter().find(|s| s["uri"] == uri).unwrap();
        s["id"].as_str().unwrap().to_owned()
    };
    let (stained, multiplex) = (id("patina:demo"), id("patina:demo-multiplex"));
    run(h, "project.open-slide", json!({"slide": stained}));
    run(h, "compare.open", json!({"pane": 1, "slide": multiplex}));
    settle(h);
    (stained, multiplex)
}

fn channel(h: &mut Harness<'_, ViewerApp>, pane: usize, i: usize) -> Value {
    let s = run(h, "compare.state", json!({}));
    s["panes"][pane]["display"]["channels"][i].clone()
}

/// The middle of pane `k` in the window.
fn middle(h: &mut Harness<'_, ViewerApp>, k: usize) -> egui::Pos2 {
    let r = run(h, "compare.state", json!({}))["panes"][k]["rect"].clone();
    let at = |i: usize| r[i].as_f64().unwrap() as f32;
    egui::pos2(at(0) + at(2) / 2.0, at(1) + at(3) / 2.0)
}

/// The second slide's channels, ranges and brightness are its own, from
/// the card, the keyboard and commands, and are kept with it.
#[test]
fn second_pane_has_its_own_display_controls() {
    let dir = temp_dir("compare-controls");
    let mut h = harness(StartOptions::default());
    settle(&mut h);
    let (_, multiplex) = stained_and_multiplex(&mut h, &dir);
    assert_eq!(channel(&mut h, 1, 0)["visible"], true);

    // By command, naming the pane; the main slide is the default.
    run(
        &mut h,
        "image.set-channel",
        json!({"pane": 1, "index": 0, "visible": false, "min": 100, "max": 900}),
    );
    let c = channel(&mut h, 1, 0);
    assert_eq!(
        (c["visible"].as_bool(), c["max"].as_f64()),
        (Some(false), Some(900.0))
    );
    let err = h
        .state_mut()
        .invoke("image.set-channel", &json!({"index": 0}), Source::Agent)
        .unwrap_err();
    assert!(err.contains("no separate channels"), "{err}");
    let err = h
        .state_mut()
        .invoke("image.auto-range", &json!({"pane": 3}), Source::Agent)
        .unwrap_err();
    assert_eq!(err, "no slide in pane 3");
    run(
        &mut h,
        "image.adjust",
        json!({"pane": 1, "brightness": 0.2}),
    );
    let s = run(&mut h, "compare.state", json!({}));
    let bright = |k: usize| {
        s["panes"][k]["display"]["adjust"]["brightness"]
            .as_f64()
            .unwrap()
    };
    assert_eq!(bright(0), 0.0);
    assert!((bright(1) - 0.2).abs() < 1e-6);
    run(&mut h, "image.reset", json!({"pane": 1}));

    // From the card: the right slide's section shows without asking, and
    // a channel's name switches it off.
    settle(&mut h);
    let c = channel(&mut h, 1, 1);
    assert_eq!(c["visible"], true);
    let name = c["name"].as_str().unwrap().to_owned();
    h.get_by_label("Right: channels");
    h.get_by_label("Left: brightness and colour");
    h.get_by_label(&name).click();
    settle(&mut h);
    assert_eq!(channel(&mut h, 1, 1)["visible"], false);

    // Keys act on the pane last pressed.
    let at = middle(&mut h, 1);
    for pressed in [true, false] {
        h.event(egui::Event::PointerMoved(at));
        h.event(egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
        h.step();
    }
    h.key_press(egui::Key::Num2);
    settle(&mut h);
    assert_eq!(run(&mut h, "compare.state", json!({}))["active"], 1);
    assert_eq!(channel(&mut h, 1, 1)["visible"], true);
    snapshot(&mut h, "compare_second_pane_controls");

    // Kept with the slide: there when it is opened again.
    run(&mut h, "compare.layout", json!({"rows": 1, "cols": 1}));
    run(
        &mut h,
        "compare.open",
        json!({"pane": 1, "slide": multiplex}),
    );
    settle(&mut h);
    let c = channel(&mut h, 1, 0);
    assert_eq!(
        (c["visible"].as_bool(), c["max"].as_f64()),
        (Some(false), Some(900.0))
    );
}

/// The lens needs only a second pane, and shows the other slide whichever
/// pane the pointer is over.
#[test]
fn lens_shows_the_other_slide_from_either_pane() {
    let dir = temp_dir("compare-lens");
    let mut h = harness(StartOptions::default());
    settle(&mut h);
    let err = h
        .state_mut()
        .invoke(
            "compare.lens",
            &json!({"mode": "registered"}),
            Source::Agent,
        )
        .unwrap_err();
    assert!(err.contains("second slide"), "{err}");
    stained_and_multiplex(&mut h, &dir);
    // Tell the two apart: the multiplex slide all black.
    run(&mut h, "image.hide-all-channels", json!({"pane": 1}));
    for pane in [0, 1] {
        run(
            &mut h,
            "compare.view",
            json!({"pane": pane, "center_px": [2000.0, 2000.0], "zoom": 0.2}),
        );
    }
    let brightness = |h: &mut Harness<'_, ViewerApp>, at: egui::Pos2| {
        let img = h.render().unwrap();
        // Inside the lens, clear of the drawn pointer.
        let p = img.get_pixel(at.x as u32 - 40, at.y as u32 - 40).0;
        u32::from(p[0]) + u32::from(p[1]) + u32::from(p[2])
    };
    let (left, right) = (middle(&mut h, 0), middle(&mut h, 1));
    settle(&mut h);
    assert!(brightness(&mut h, left) > 300);
    assert!(brightness(&mut h, right) < 60);

    run(&mut h, "compare.lens-registered", json!({}));
    h.event(egui::Event::PointerMoved(left));
    settle(&mut h);
    assert!(
        brightness(&mut h, left) < 60,
        "multiplex over the stained slide"
    );
    h.event(egui::Event::PointerMoved(right));
    settle(&mut h);
    assert!(
        brightness(&mut h, right) > 300,
        "stained over the multiplex slide"
    );
    assert!(
        brightness(&mut h, left) > 300,
        "one lens, under the pointer"
    );

    // Pinned in the second pane, for screenshots.
    run(&mut h, "image.show-all-channels", json!({"pane": 1}));
    let s = run(
        &mut h,
        "compare.lens",
        json!({"mode": "split", "pane": 1, "at": [2000.0, 2000.0], "radius": 90}),
    );
    assert_eq!(s["lens"]["pane"], 1);
    settle(&mut h);
    snapshot(&mut h, "compare_lens_second_pane");
}

/// Whether `words` are painted anywhere, as the pane headers and the lens's
/// label are: a screen reader has no control for them.
fn painted(h: &Harness<'_, ViewerApp>, words: &str) -> bool {
    fn holds(s: &egui::Shape, words: &str) -> bool {
        match s {
            egui::Shape::Vec(all) => all.iter().any(|s| holds(s, words)),
            egui::Shape::Text(t) => t.galley.text().contains(words),
            _ => false,
        }
    }
    h.output().shapes.iter().any(|s| holds(&s.shape, words))
}

/// Where text holding `words` is painted, in the window's points.
fn places(h: &Harness<'_, ViewerApp>, words: &str) -> Vec<egui::Rect> {
    fn find(s: &egui::Shape, words: &str, out: &mut Vec<egui::Rect>) {
        match s {
            egui::Shape::Vec(all) => all.iter().for_each(|s| find(s, words, out)),
            egui::Shape::Text(t) if t.galley.text().contains(words) => {
                out.push(t.visual_bounding_rect());
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    for s in &h.output().shapes {
        find(&s.shape, words, &mut out);
    }
    out
}

/// Issue 516: low in a pane the caption was drawn over the scale bar.
#[test]
fn the_lens_caption_keeps_clear_of_the_scale_bar() {
    let dir = temp_dir("compare-lens-caption");
    let mut h = harness(StartOptions::default());
    settle(&mut h);
    let (stained, multiplex) = stained_and_multiplex(&mut h, &dir);
    for (slide, name) in [(&stained, "Stained"), (&multiplex, "Multiplex")] {
        let args = json!({"slide": slide, "name": name});
        run(&mut h, "project.update-slide", args);
    }
    run(&mut h, "compare.link-off", json!({}));
    for pane in [0, 1] {
        let view = json!({"pane": pane, "center_px": [2000.0, 2000.0], "zoom": 0.2});
        run(&mut h, "compare.view", view);
    }
    run(&mut h, "compare.lens-registered", json!({}));
    for (pane, other) in [(0, "Multiplex\n"), (1, "Stained\n")] {
        settle(&mut h);
        let bar = places(&h, " µm")[pane];
        // Just above the bar, over it, and beside it.
        for from_bar in [[0.0, -60.0], [0.0, -110.0], [0.0, 0.0], [60.0, -20.0]] {
            h.event(egui::Event::PointerMoved(bar.center() + from_bar.into()));
            settle(&mut h);
            let caption = places(&h, other);
            assert_eq!(
                caption.len(),
                1,
                "one caption, with the lens at {from_bar:?}"
            );
            assert!(
                !caption[0].expand(3.0).intersects(bar),
                "pane {pane}, {from_bar:?}: {:?} over {bar:?}",
                caption[0]
            );
        }
    }
}

/// Issue 429: the image's own name can be a code.
#[test]
fn headers_and_lens_use_the_projects_names() {
    let dir = temp_dir("compare-names");
    let mut h = harness(StartOptions::default());
    settle(&mut h);
    let (stained, multiplex) = stained_and_multiplex(&mut h, &dir);
    for (slide, name) in [(&stained, "Case 1 H&E"), (&multiplex, "Case 1 mIF")] {
        run(
            &mut h,
            "project.update-slide",
            json!({"slide": slide, "name": name}),
        );
    }
    // The lens over each slide names the other one.
    for (pane, other) in [(0, "Case 1 mIF"), (1, "Case 1 H&E")] {
        run(
            &mut h,
            "compare.lens",
            json!({"mode": "registered", "pane": pane, "at": [2000.0, 2000.0]}),
        );
        settle(&mut h);
        for name in ["Left: Case 1 H&E", "Right: Case 1 mIF"] {
            assert!(painted(&h, name), "each side says which slide it is");
        }
        assert!(painted(&h, &format!("{other}\n")), "the lens's label");
    }

    // How they move is said in words, and only while they move together.
    run(&mut h, "compare.link-off", json!({}));
    settle(&mut h);
    assert!(
        !painted(&h, "mIF\nMoves"),
        "nothing on a slide that moves alone"
    );
    run(&mut h, "compare.link-physical", json!({}));
    settle(&mut h);
    let moves = "Right: Case 1 mIF\nMoves to the same position";
    assert!(painted(&h, moves), "the words for moving together");

    run(&mut h, "compare.overlay", json!({"slide": multiplex}));
    let s = run(&mut h, "compare.state", json!({}));
    assert_eq!(s["panes"][0]["name"], "Case 1 H&E");
    assert_eq!(s["panes"][1]["name"], "Case 1 mIF");
    assert_eq!(s["overlay"]["name"], "Case 1 mIF");
}

/// Issue 1124: linked by position, a slide that ends before the other's
/// position stays at its edge, and must not claim to show the same place.
#[test]
fn a_linked_slide_that_ends_says_so() {
    let dir = temp_dir("compare-ends");
    let mut h = harness(StartOptions::default());
    settle(&mut h);
    let (large, _) = two_panes(&mut h, &dir);
    let args = json!({"slide": large, "pixel_size": 5.0});
    run(&mut h, "project.update-slide", args);
    run(&mut h, "compare.link-physical", json!({}));
    let (same, mine, other) = (
        "Moves to the same position",
        "This slide does not reach the other's position",
        "The other slide does not reach this position",
    );
    let look = |h: &mut Harness<'_, ViewerApp>, pane: u32, at: [f64; 2]| {
        let view = json!({"pane": pane, "center_px": at, "zoom": 0.2});
        run(h, "compare.view", view);
        settle(h);
        [same, mine, other].map(|w| painted(h, w))
    };
    assert_eq!(look(&mut h, 0, [100.0, 100.0]), [true, false, false]);
    assert_eq!(look(&mut h, 0, [9000.0, 9000.0]), [false, true, false]);
    let s = run(&mut h, "compare.state", json!({}));
    assert_eq!(
        (&s["panes"][0]["ran_out"], &s["panes"][1]["ran_out"]),
        (&json!(false), &json!(true))
    );
    // The other way round, the first slide is the one that ends.
    let args = json!({"slide": large, "pixel_size": 0.01});
    run(&mut h, "project.update-slide", args);
    assert_eq!(look(&mut h, 1, [9000.0, 9000.0]), [false, true, true]);
}

/// Check alignments: the pairs in the order to look at them, a picture of
/// each, and from there to the slides themselves.
#[test]
fn alignments_are_checked_from_one_list() {
    let dir = temp_dir("compare-list");
    let mut h = harness(StartOptions::default());
    settle(&mut h);
    let (fixed, moving) = two_panes(&mut h, &dir);
    let import = |h: &mut Harness<'_, ViewerApp>, status: &str| {
        let file = dir.join("r.json");
        let rec = json!({
            "fixed": fixed, "moving": moving, "method": "similarity",
            "transform": patina_core::Transform::affine(SyntheticSource::DEMO_MOVED),
            "details": {"status": status, "places_matched": 3, "places_checked": 40},
        });
        std::fs::write(&file, rec.to_string()).unwrap();
        let r = run(
            h,
            "registration.import",
            json!({"path": file.to_string_lossy()}),
        );
        r["registration"].as_str().unwrap().to_owned()
    };
    let good = import(&mut h, "not_verified");
    import(&mut h, "failed");

    // One line for the two alignments of one pair: the usable one.
    let list = run(&mut h, "registration.worklist", json!({}));
    assert_eq!(list["counts"]["not_verified"], 1, "{list}");
    assert_eq!(list["counts"]["failed"], 0, "{list}");
    assert_eq!(list["pairs"][0]["registration"], good.as_str());
    assert_eq!(list["pairs"][0]["other_alignments"], 1);
    let none = run(
        &mut h,
        "registration.worklist",
        json!({"status": "verified"}),
    );
    assert!(none["pairs"].as_array().unwrap().is_empty());

    // The first call starts the picture, a later one writes it.
    let png = dir.join("pair.png");
    let args = json!({"registration": good, "path": png.to_string_lossy()});
    let first = run(&mut h, "registration.picture", args.clone());
    assert_eq!(first["state"], "drawing");
    assert!(!png.exists());
    settle(&mut h);
    let done = run(&mut h, "registration.picture", args);
    assert_eq!(done["state"], "done", "{done}");
    assert_eq!(done["places"].as_array().unwrap().len(), 4, "{done}");
    // The true transform: what matched is not off.
    assert!(done["places"][0]["off"].as_f64().unwrap() < 5.0, "{done}");
    assert!(std::fs::metadata(&png).unwrap().len() > 100_000);

    // The window has the pair and its picture; from there to the slides.
    run(&mut h, "compare.layout", json!({"rows": 1, "cols": 1}));
    run(&mut h, "registration.review", json!({}));
    h.run_steps(3);
    settle(&mut h);
    snapshot(&mut h, "compare_check_alignments");
    h.get_by_label("Open side by side").click();
    h.run_steps(3);
    settle(&mut h);
    let s = run(&mut h, "compare.state", json!({}));
    assert_eq!(s["layout"], json!([1, 2]));
    assert_eq!(s["link"]["mode"], "registered");
    assert!(h.query_by_label("Open side by side").is_none());
}

/// A registration made elsewhere is used like the project's own, and put
/// away: what a guided tour in the browser does.
#[test]
fn a_registration_made_elsewhere_is_used_and_put_away() {
    let dir = temp_dir("compare-given");
    let mut h = harness(StartOptions::default());
    settle(&mut h);
    let (fixed, moving) = two_panes(&mut h, &dir);
    let record = json!({
        "fixed": fixed,
        "moving": moving,
        "transform": patina_core::Transform::affine(SyntheticSource::DEMO_MOVED),
        "method": "similarity",
        "error_um": 0.5,
        "details": {"status": "verified"},
    });
    let used = run(&mut h, "registration.use", json!({"record": record}));
    assert_eq!(used["status"], "verified", "{used}");
    // The panes are linked by it at once.
    let s = run(&mut h, "compare.state", json!({}));
    assert_eq!(s["link"]["mode"], "registered", "{s}");
    assert_eq!(s["last_run"]["state"], "done");
    assert_eq!(s["last_run"]["error_um"], 0.5);
    let at = run(
        &mut h,
        "compare.map-point",
        json!({"from": moving, "to": fixed, "point_px": [50_000.0, 40_000.0]}),
    );
    assert_eq!(at["registrations"][0], used["registration"], "{at}");

    // Using it again replaces it.
    run(&mut h, "registration.use", json!({"record": record}));
    let list = run(&mut h, "registration.list", json!({}));
    assert_eq!(list.as_array().unwrap().len(), 1, "{list}");

    run(
        &mut h,
        "registration.delete",
        json!({"registration": used["registration"]}),
    );
    let list = run(&mut h, "registration.list", json!({}));
    assert!(list.as_array().unwrap().is_empty(), "{list}");

    let mut same = record;
    same["moving"] = json!(fixed);
    assert!(
        h.state_mut()
            .invoke("registration.use", &json!({"record": same}), Source::Agent)
            .is_err()
    );
}

/// Two slides scanned at different angles: registered, the second is turned
/// to lie as the first, and a drag or a scroll in either pane moves the same
/// tissue the same way in both.
#[test]
fn registered_panes_move_the_same_way() {
    let dir = temp_dir("compare-turned");
    let mut h = harness(StartOptions::default());
    settle(&mut h);
    let (fixed, moving) = two_panes(&mut h, &dir);
    // The second slide lies a quarter turn round.
    let turn = patina_core::Transform::affine([0.0, -1.0, 80_000.0, 1.0, 0.0, 0.0]);
    let record = json!({
        "fixed": fixed, "moving": moving, "transform": turn, "method": "similarity",
        "error_um": 0.5, "details": {"status": "verified"},
    });
    run(&mut h, "registration.use", json!({"record": record}));
    run(
        &mut h,
        "compare.view",
        json!({"pane": 0, "center_px": [40_000.0, 40_000.0], "zoom": 0.02}),
    );
    settle(&mut h);
    let panes = |h: &mut Harness<'_, ViewerApp>| {
        let s = run(h, "compare.state", json!({}));
        [0, 1].map(|k| {
            let p = &s["panes"][k];
            let c = [0, 1].map(|i| p["center"][i].as_f64().unwrap());
            // Where the middle of the pane is on the first slide.
            let on_first = if k == 0 { c } else { [80_000.0 - c[1], c[0]] };
            let r = [0, 1, 2, 3].map(|i| p["rect"][i].as_f64().unwrap() as f32);
            let mid = egui::pos2(r[0] + r[2] / 2.0, r[1] + r[3] / 2.0);
            (
                on_first,
                p["zoom"].as_f64().unwrap(),
                mid,
                p["turned"].clone(),
            )
        })
    };
    let start = panes(&mut h);
    assert_eq!(start[0].3, Value::Null);
    assert_eq!(start[1].3, json!(90.0));
    for k in [1, 0] {
        let before = panes(&mut h);
        let from = before[k].2;
        for e in [
            egui::Event::PointerMoved(from),
            egui::Event::PointerButton {
                pos: from,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: Default::default(),
            },
            egui::Event::PointerMoved(from + egui::vec2(30.0, 0.0)),
            egui::Event::PointerMoved(from + egui::vec2(60.0, 0.0)),
            egui::Event::PointerButton {
                pos: from + egui::vec2(60.0, 0.0),
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: Default::default(),
            },
        ] {
            h.event(e);
            h.step();
        }
        settle(&mut h);
        let after = panes(&mut h);
        for j in [0, 1] {
            let moved = (after[j].0[0] - before[j].0[0]) * before[j].1;
            let aside = (after[j].0[1] - before[j].0[1]) * before[j].1;
            assert!(
                (moved + 60.0).abs() < 8.0 && aside.abs() < 0.1,
                "dragging pane {k} to the right moved pane {j} by {moved}, {aside}"
            );
        }
    }
    let p = panes(&mut h);
    assert!((p[0].0[0] - p[1].0[0]).abs() < 1.0 && (p[0].1 - p[1].1).abs() < 1e-9);
}

/// #953 and #955: with a finger held still, either slide let go of it.
#[test]
fn both_panes_follow_fingers_after_one_was_held_still() {
    use egui::TouchPhase::{End, Move, Start};
    let dir = temp_dir("held-finger");
    let mut h = harness(StartOptions::default());
    two_panes(&mut h, &dir);
    let touch = |h: &mut Harness<'_, ViewerApp>, id: u64, phase, pos: egui::Pos2| {
        if id == 0 {
            h.event(egui::Event::PointerMoved(pos));
            if phase != Move {
                h.event(egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: phase == Start,
                    modifiers: egui::Modifiers::NONE,
                });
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
    };
    let x = |v: f32| egui::vec2(v, 0.0);
    for k in 0..2 {
        let view = |h: &mut Harness<'_, ViewerApp>| {
            let p = run(h, "compare.state", json!({}))["panes"][k].clone();
            [
                p["center"][0].as_f64().unwrap(),
                p["zoom"].as_f64().unwrap(),
            ]
        };
        let c = middle(&mut h, k);
        let before = view(&mut h);
        touch(&mut h, 0, Start, c);
        touch(&mut h, 1, Start, c + x(40.0));
        h.run_steps(60);
        for i in 1..=10 {
            touch(&mut h, 1, Move, c + x(40.0 + 8.0 * i as f32));
        }
        let wide = view(&mut h);
        assert!(wide[1] > before[1] * 2.5, "pane {k}: {before:?}, {wide:?}");
        touch(&mut h, 1, End, c + x(120.0));
        for i in 1..=5 {
            touch(&mut h, 0, Move, c - x(8.0 * i as f32));
        }
        touch(&mut h, 0, End, c - x(40.0));
        let after = view(&mut h);
        assert!(after[0] > wide[0], "pane {k}: {wide:?}, {after:?}");
    }
    std::fs::remove_dir_all(&dir).ok();
}

/// Registering slides that already move together lines them up through the
/// new result at once, not at the next pan.
#[test]
fn linked_panes_follow_a_new_registration_at_once() {
    let dir = temp_dir("compare-follow");
    let mut h = harness(StartOptions::default());
    settle(&mut h);
    let (fixed, moving) = two_panes(&mut h, &dir);
    let mark = |h: &mut Harness<'_, ViewerApp>, f: [f64; 2], m: [f64; 2]| {
        let args = json!({"fixed": fixed, "moving": moving, "fixed_px": f, "moving_px": m});
        run(h, "registration.add-landmark", args);
        settle(h);
    };
    let agree = |h: &mut Harness<'_, ViewerApp>| {
        let s = run(h, "compare.state", json!({}));
        let (left, right) = (centre(&s, 0), centre(&s, 1));
        let args = json!({"from": fixed, "to": moving, "point_px": [left.x, left.y]});
        let at = run(h, "compare.map-point", args)["point_px"].clone();
        let (x, y) = (at[0].as_f64().unwrap(), at[1].as_f64().unwrap());
        assert!(
            (x - right.x).hypot(y - right.y) < 1.0,
            "the right pane is at {right:?}, not {at}"
        );
        left
    };
    mark(&mut h, [20_000.0, 15_000.0], [21_000.0, 15_500.0]);
    run(&mut h, "compare.link", json!({"mode": "registered"}));
    run(
        &mut h,
        "view.set",
        json!({"center": [22_000, 16_000], "zoom": 0.5}),
    );
    settle(&mut h);
    let before = agree(&mut h);
    mark(&mut h, [24_000.0, 18_000.0], [25_600.0, 18_900.0]);
    let after = agree(&mut h);
    assert!((before.x - after.x).hypot(before.y - after.y) < 1.0);
}
