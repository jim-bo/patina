//! The radiology slice viewer: open a CT series from DICOM files, move
//! through slices with the mouse wheel, set the window by dragging and by
//! preset, and close it. See `tests/ui.rs` for how the harness and
//! snapshots work.

use crate::common;

use egui::{Modifiers, Pos2, Vec2};
use egui_kittest::kittest::Queryable;
use egui_kittest::{Harness, SnapshotOptions};
use patina_app::{Source, StartOptions, ViewerApp};
use patina_radiology::testing::{Phantom, write_contours, write_mask, write_phantom};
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
    // Keys that come faster than the frames all count.
    let down = |pressed| egui::Event::Key {
        key: egui::Key::ArrowDown,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    let twice = [down(true), down(false), down(true), down(false)];
    h.input_mut().events.extend(twice);
    h.run_steps(2);
    assert_eq!(series(&h)["slice"], 15);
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

/// The canvas the HTML shell drives, which shows a series and a slide
/// together.
fn shell_harness() -> Harness<'static, ViewerApp> {
    Harness::builder()
        .with_size(SIZE)
        .with_pixels_per_point(1.0)
        .wgpu_setup(common::shared_gpu())
        .build_eframe(|cc| {
            ViewerApp::new(
                cc,
                StartOptions {
                    shell: true,
                    ..StartOptions::default()
                },
            )
        })
}

fn wheel(h: &mut Harness<'_, ViewerApp>, at: Pos2, y: f32) {
    h.event(egui::Event::PointerMoved(at));
    h.step();
    h.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, y),
        phase: egui::TouchPhase::Move,
        modifiers: Modifiers::NONE,
        source: egui::MouseWheelSource::Wheel,
    });
    h.run_steps(20);
}

fn drag(h: &mut Harness<'_, ViewerApp>, from: Pos2, by: Vec2) {
    h.event(egui::Event::PointerMoved(from));
    h.event(button(from, true));
    h.step();
    for i in 1..=10 {
        h.event(egui::Event::PointerMoved(from + by * (i as f32 / 10.0)));
        h.step();
    }
    h.event(button(from + by, false));
    h.run_steps(2);
}

fn slide_zoom(h: &Harness<'_, ViewerApp>) -> f64 {
    let s = h.state().state_json();
    s["zoom"]
        .as_f64()
        .unwrap_or_else(|| panic!("no zoom in {s}"))
}

#[test]
fn a_series_and_a_slide_share_the_canvas() {
    let dir = tempfile::tempdir().unwrap();
    let phantom = Phantom {
        slices: 24,
        size: 128,
        ..Phantom::default()
    };
    write_phantom(dir.path(), &phantom).unwrap();
    let path = dir.path().to_string_lossy().into_owned();
    let left = Pos2::new(SIZE.x * 0.25, SIZE.y * 0.5);
    let right = Pos2::new(SIZE.x * 0.75, SIZE.y * 0.5);

    let mut h = shell_harness();
    h.state_mut()
        .automate(patina_app::AutomationCmd::Open("patina:demo".into()));
    settle(&mut h);
    let fitted = slide_zoom(&h);

    // Beside the slide, which stays open: each half takes its own input.
    run(
        &mut h,
        "series.open",
        json!({ "path": path, "show": "beside" }),
    );
    settle(&mut h);
    assert_eq!(series(&h)["slice"], 12);
    assert!(slide_zoom(&h) < fitted, "the slide fits its half");
    let zoom = slide_zoom(&h);
    wheel(&mut h, left, -80.0);
    let k = series(&h)["slice"].as_i64().unwrap();
    assert!(k > 12, "the wheel over the scan moves through slices ({k})");
    assert_eq!(slide_zoom(&h), zoom, "and leaves the slide alone");
    wheel(&mut h, right, 80.0);
    let zoomed = slide_zoom(&h);
    assert!(zoomed > zoom, "over the slide it zooms");
    assert_eq!(series(&h)["slice"], k, "and leaves the scan alone");

    // Each keeps its place as the other takes the canvas.
    run(&mut h, "series.show", json!({ "mode": "hidden" }));
    settle(&mut h);
    wheel(&mut h, left, -80.0);
    assert_eq!(series(&h)["slice"], k, "a hidden scan takes no input");
    let away = slide_zoom(&h);
    assert!(away < zoomed);
    run(&mut h, "series.show", json!({ "mode": "only" }));
    settle(&mut h);
    wheel(&mut h, right, -40.0);
    assert_eq!(series(&h)["slice"], k + 1);
    h.key_press(egui::Key::Plus);
    h.run_steps(2);
    assert!(series(&h)["zoom"].as_f64() > Some(1.0), "+ zooms the scan");
    assert_eq!(slide_zoom(&h), away, "not the slide under it");

    // Opened the plain way, a series still closes the slide.
    run(&mut h, "series.open", json!({ "path": path }));
    settle(&mut h);
    assert!(h.state().state_json()["slide"].is_null());
}

#[test]
fn scroll_and_drag_can_be_switched() {
    let dir = tempfile::tempdir().unwrap();
    let phantom = Phantom {
        slices: 24,
        size: 128,
        ..Phantom::default()
    };
    write_phantom(dir.path(), &phantom).unwrap();
    let path = dir.path().to_string_lossy().into_owned();
    let at = Pos2::new(SIZE.x * 0.4, SIZE.y * 0.4);

    let mut h = shell_harness();
    settle(&mut h);
    run(
        &mut h,
        "series.gestures",
        json!({ "scroll": "zoom", "drag": "move" }),
    );
    run(&mut h, "series.open", json!({ "path": path }));
    settle(&mut h);
    assert_eq!(
        series(&h)["gestures"]["scroll"],
        "zoom",
        "kept for the next series"
    );
    let window = series(&h)["window"].clone();
    wheel(&mut h, at, 200.0);
    drag(&mut h, at, egui::vec2(40.0, 20.0));
    let s = series(&h);
    assert_eq!(s["slice"], 12, "scrolling zooms instead");
    assert!(s["zoom"].as_f64() > Some(1.0));
    assert_eq!(s["window"], window, "and a drag moves the image");

    run(&mut h, "series.gestures", json!({ "drag": "contrast" }));
    drag(&mut h, at, egui::vec2(40.0, 20.0));
    assert_ne!(series(&h)["window"], window);
    let bad = h.state_mut().invoke(
        "series.gestures",
        &json!({ "scroll": "spin" }),
        Source::Agent,
    );
    assert!(bad.unwrap_err().contains("slices or zoom"));

    // A slide: the wheel zooms, or moves it when asked to.
    run(&mut h, "series.close", json!({}));
    h.state_mut()
        .automate(patina_app::AutomationCmd::Open("patina:demo".into()));
    settle(&mut h);
    wheel(&mut h, at, 200.0);
    let zoom = slide_zoom(&h);
    let centre = h.state().state_json()["center"].clone();
    run(&mut h, "view.scroll", json!({ "does": "move" }));
    wheel(&mut h, at, 60.0);
    assert_eq!(slide_zoom(&h), zoom);
    assert_ne!(h.state().state_json()["center"], centre);
}

#[test]
fn findings_are_outlined_on_their_slice() {
    let dir = tempfile::tempdir().unwrap();
    let phantom = Phantom {
        slices: 24,
        size: 128,
        ..Phantom::default()
    };
    write_phantom(dir.path(), &phantom).unwrap();
    let path = dir.path().to_string_lossy().into_owned();
    let mut h = shell_harness();
    settle(&mut h);
    run(&mut h, "series.open", json!({ "path": path }));
    settle(&mut h);
    let mid = Pos2::new((SIZE.x - 14.0) / 2.0, SIZE.y / 2.0);
    let before = series(&h);

    // One drag draws one outline; the scan does not move under it.
    run(&mut h, "series.draw", json!({ "shape": "rectangle" }));
    drag(&mut h, mid, egui::vec2(60.0, 40.0));
    let s = series(&h);
    let drawn = s["marks"]["drawn"].clone();
    assert!(s["marks"]["draw"].is_null(), "one shape at a time: {s}");
    assert_eq!(s["window"], before["window"]);
    assert_eq!(
        (&drawn["slice"], &drawn["closed"]),
        (&json!(12), &json!(true))
    );
    assert_eq!(drawn["series"], before["series_instance_uid"]);
    assert_eq!(drawn["instance"], before["sop_instance_uid"]);
    assert_eq!(drawn["spacing"], before["pixel_spacing_mm"]);
    let pts: Vec<[f64; 2]> = serde_json::from_value(drawn["points"].clone()).unwrap();
    // The image is as tall as the canvas: 128 pixels.
    let px = 128.0 / f64::from(SIZE.y);
    let near = |a: f64, b: f64| (a - b).abs() < 1.0;
    assert!(near(pts[0][0], 64.0) && near(pts[0][1], 64.0), "{pts:?}");
    assert!(
        near(pts[2][0], 64.0 + 60.0 * px) && near(pts[2][1], 64.0 + 40.0 * px),
        "{pts:?}"
    );

    // Shown on its slice alone: a click there picks it, elsewhere nothing.
    let mark = json!({ "id": "f1", "name": "Mass", "color": "#ffb224", "series": drawn["series"],
        "instance": drawn["instance"], "points": drawn["points"], "closed": true });
    // As the page around the canvas gives them.
    h.state_mut()
        .invoke("series.marks", &json!({ "marks": [mark] }), Source::User)
        .unwrap();
    let click = |h: &mut Harness<'_, ViewerApp>| {
        let at = mid + egui::vec2(30.0, 20.0);
        for pressed in [true, false] {
            h.event(egui::Event::PointerMoved(at));
            h.event(button(at, pressed));
            h.step();
        }
        h.run_steps(2);
        series(h)["marks"]["picked"]["id"].clone()
    };
    assert_eq!(click(&mut h), "f1");
    run(&mut h, "series.slice", json!({ "index": 3 }));
    settle(&mut h);
    assert!(click(&mut h).is_null());
    run(&mut h, "series.show-mark", json!({ "id": "f1" }));
    assert_eq!(series(&h)["slice"], 12);
    let bad =
        json!({ "marks": [{ "id": "x", "series": "s", "instance": "i", "points": [[1.0, 1.0]] }] });
    assert!(
        h.state_mut()
            .invoke("series.marks", &bad, Source::Agent)
            .is_err()
    );
}

/// The words painted over the scan that hold one of `of`, and where.
fn painted(h: &Harness<'_, ViewerApp>, of: &[&str]) -> Vec<(String, egui::Rect)> {
    fn walk(s: &egui::Shape, of: &[&str], out: &mut Vec<(String, egui::Rect)>) {
        match s {
            egui::Shape::Vec(all) => all.iter().for_each(|s| walk(s, of, out)),
            egui::Shape::Text(t) if of.iter().any(|w| t.galley.text().contains(w)) => {
                out.push((t.galley.text().to_owned(), t.visual_bounding_rect()));
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    for s in &h.output().shapes {
        walk(&s.shape, of, &mut out);
    }
    out
}

/// Issue 389: a size in millimetres was made up for such a scan.
#[test]
fn a_scan_without_a_pixel_size_is_not_measured() {
    let dir = tempfile::tempdir().unwrap();
    let phantom = Phantom {
        slices: 6,
        size: 128,
        pixel_mm: None,
        ..Phantom::default()
    };
    write_phantom(&dir.path().join("ct"), &phantom).unwrap();
    let contours = dir.path().join("rtstruct.dcm");
    write_contours(&contours, &phantom).unwrap();
    let mut h = shell_harness();
    settle(&mut h);
    let ct = dir.path().join("ct");
    run(&mut h, "series.open", json!({ "path": ct }));
    settle(&mut h);
    let at = series(&h);
    assert!(at["pixel_spacing_mm"].is_null(), "{at}");
    assert_eq!(painted(&h, &["no pixel size"]).len(), 1, "said once");

    // What a person draws is kept, without a scale to measure it by.
    let mid = Pos2::new((SIZE.x - 14.0) / 2.0, SIZE.y / 2.0);
    run(&mut h, "series.draw", json!({ "shape": "line" }));
    drag(&mut h, mid, egui::vec2(60.0, 40.0));
    let drawn = series(&h)["marks"]["drawn"].clone();
    assert_eq!(drawn["points"].as_array().map(Vec::len), Some(2), "{drawn}");
    assert!(drawn["spacing"].is_null(), "{drawn}");

    // So is what an agent draws.
    let mark = json!({ "id": "a", "series": at["series_instance_uid"],
        "instance": at["sop_instance_uid"], "points": [[10.0, 10.0], [60.0, 60.0]] });
    run(&mut h, "series.marks", json!({ "marks": [mark] }));
    let seen = run(&mut h, "series.agent-marks", json!({}));
    assert_eq!(seen["marks"][0]["id"], "a");
    assert!(seen["marks"][0]["spacing"].is_null(), "{seen}");

    // Published outlines are in millimetres, so they can't be put on it.
    run(&mut h, "series.outlines", json!({ "sources": [contours] }));
    let o = outlines(&mut h);
    assert_eq!(o[0]["status"], "failed", "{o}");
    assert!(
        o[0]["error"].as_str().unwrap().contains("pixel size"),
        "{o}"
    );
}

/// Issue 428: the image number was shown as a place in millimetres.
#[test]
fn a_scan_without_slice_positions_gives_no_location() {
    let dir = tempfile::tempdir().unwrap();
    let phantom = Phantom {
        slices: 6,
        size: 128,
        positions: false,
        ..Phantom::default()
    };
    write_phantom(&dir.path().join("ct"), &phantom).unwrap();
    let contours = dir.path().join("rtstruct.dcm");
    write_contours(&contours, &phantom).unwrap();
    let mut h = shell_harness();
    settle(&mut h);
    let ct = dir.path().join("ct");
    run(&mut h, "series.open", json!({ "path": ct }));
    settle(&mut h);
    let at = series(&h);
    assert!(at["location_mm"].is_null(), "{at}");
    assert!(!painted(&h, &["Im: 4 / 6"]).is_empty());
    assert_eq!(painted(&h, &["Loc:"]), []);
    let e = h
        .state_mut()
        .invoke(
            "series.slice",
            &json!({ "location_mm": 5.0 }),
            Source::Agent,
        )
        .unwrap_err();
    assert!(e.contains("where its slices are"), "{e}");
    assert_eq!(series(&h)["slice"], at["slice"]);

    // Published outlines are placed in the patient, so they can't be put on it.
    run(&mut h, "series.outlines", json!({ "sources": [contours] }));
    let o = outlines(&mut h);
    assert_eq!(o[0]["status"], "failed", "{o}");
    assert!(
        o[0]["error"]
            .as_str()
            .unwrap()
            .contains("where its slices are"),
        "{o}"
    );
}

/// Issue 438: a scan that doesn't say which way it faces was called axial.
#[test]
fn a_scan_without_an_orientation_has_no_plane_or_location() {
    let dir = tempfile::tempdir().unwrap();
    let phantom = Phantom {
        slices: 6,
        size: 128,
        oriented: false,
        ..Phantom::default()
    };
    write_phantom(&dir.path().join("ct"), &phantom).unwrap();
    let mut h = shell_harness();
    settle(&mut h);
    let ct = dir.path().join("ct");
    run(&mut h, "series.open", json!({ "path": ct }));
    settle(&mut h);
    let at = series(&h);
    assert!(at["location_mm"].is_null(), "{at}");
    assert!(at["series"][0]["plane"].is_null(), "{at}");
    assert_eq!(painted(&h, &["Loc:"]), []);
}

/// Issue 391: names of close outlines were drawn over each other.
#[test]
fn names_of_close_outlines_can_be_read() {
    let dir = tempfile::tempdir().unwrap();
    let phantom = Phantom {
        slices: 6,
        size: 128,
        ..Phantom::default()
    };
    write_phantom(&dir.path().join("ct"), &phantom).unwrap();
    let contours = dir.path().join("rtstruct.dcm");
    write_contours(&contours, &phantom).unwrap();
    let mut h = shell_harness();
    settle(&mut h);
    let ct = dir.path().join("ct");
    run(&mut h, "series.open", json!({ "path": ct }));
    settle(&mut h);
    let at = series(&h);
    // Boxes 40 pixels wide, whose tops are 5 to 10 points apart.
    let mark = |name: &str, x: f64, y: f64, selected: bool| {
        json!({ "id": name, "name": name, "series": at["series_instance_uid"],
                "instance": at["sop_instance_uid"], "selected": selected,
                "points": [[x, y], [x + 40.0, y], [x + 40.0, y + 40.0], [x, y + 40.0]] })
    };
    let all = ["Nodule one", "Nodule two", "Nodule three"];
    let show = |h: &mut Harness<'_, ViewerApp>, marks: Vec<Value>| {
        run(h, "series.marks", json!({ "marks": marks }));
        h.run_steps(2);
        let names = painted(h, &all);
        for (i, a) in names.iter().enumerate() {
            for b in &names[..i] {
                assert!(!a.1.intersects(b.1), "{a:?} is over {b:?}");
            }
        }
        names.into_iter().map(|n| n.0).collect::<Vec<_>>()
    };

    // Two find room, above and below.
    let two = vec![
        mark(all[0], 40.0, 40.0, false),
        mark(all[1], 42.0, 41.0, false),
    ];
    assert_eq!(show(&mut h, two.clone()).len(), 2);

    // A third in the same place goes without, unless it is the one picked.
    let with = |picked| [two.clone(), vec![mark(all[2], 41.0, 42.0, picked)]].concat();
    assert_eq!(show(&mut h, with(false)), all[..2]);
    let names = show(&mut h, with(true));
    assert!(names.iter().any(|n| n == all[2]), "{names:?}");
    assert_eq!(names.len(), 2);

    // Names of published outlines keep clear of them too.
    run(&mut h, "series.outlines", json!({ "sources": [contours] }));
    let o = outlines(&mut h);
    let body = o[0]["structures"][0]["name"].as_str().unwrap().to_owned();
    h.run_steps(2);
    let theirs = painted(&h, &[&body]);
    let ours = painted(&h, &all);
    assert_eq!((theirs.len(), ours.len()), (1, 2));
    // An outline just like the published one: its name goes above, where the
    // published one's was, which makes way.
    let was = theirs[0].1;
    let mut same = mark(all[0], 0.0, 0.0, false);
    same["points"] = json!([
        [113.0, 113.0],
        [138.0, 113.0],
        [138.0, 138.0],
        [113.0, 138.0]
    ]);
    show(&mut h, vec![same]);
    let ours = painted(&h, &all);
    assert_eq!(ours.len(), 1);
    assert!(ours[0].1.intersects(was), "{ours:?}, not {was:?}");
    for n in painted(&h, &[&body]) {
        assert!(!n.1.intersects(ours[0].1), "{n:?} is over {ours:?}");
    }
}

/// Step until the masks asked for have been read.
fn outlines(h: &mut Harness<'_, ViewerApp>) -> Value {
    for _ in 0..500 {
        h.step();
        let o = series(h)["outlines"].clone();
        let all = o.as_array().unwrap();
        if !all.is_empty() && all.iter().all(|m| m["status"] != "loading") {
            return o;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    panic!("the masks were not read");
}

#[test]
fn published_outlines_show_on_the_scan_they_were_drawn_on() {
    let dir = tempfile::tempdir().unwrap();
    let phantom = Phantom {
        slices: 24,
        size: 128,
        ..Phantom::default()
    };
    write_phantom(&dir.path().join("ct"), &phantom).unwrap();
    let mask = dir.path().join("mask.dcm");
    write_mask(&mask, &phantom, "SEMIAUTOMATIC").unwrap();
    let elsewhere = dir.path().join("other.dcm");
    let other = Phantom {
        series_uid: "1.2.3.4".into(),
        ..phantom.clone()
    };
    write_mask(&elsewhere, &other, "MANUAL").unwrap();
    let text = |p: &std::path::Path| p.to_string_lossy().into_owned();
    let (path, mask, elsewhere) = (text(&dir.path().join("ct")), text(&mask), text(&elsewhere));

    let mut h = shell_harness();
    settle(&mut h);
    run(&mut h, "series.open", json!({ "path": path }));
    settle(&mut h);
    run(&mut h, "series.overlay", json!({ "on": false }));
    let plain = h.render().unwrap();
    run(
        &mut h,
        "series.outlines",
        json!({ "sources": [mask, elsewhere] }),
    );
    let o = outlines(&mut h);
    assert_eq!(
        (&o[0]["status"], &o[0]["here"]),
        (&json!("ready"), &json!(true))
    );
    let rod = &o[0]["structures"][1];
    assert_eq!(
        (&rod["name"], &rod["made"]),
        (&json!("Rod"), &json!("semiautomatic"))
    );
    assert_eq!(rod["slices"], json!([0, 23]));
    assert_eq!(o[1]["status"], "failed");
    assert!(
        o[1]["error"].as_str().unwrap().contains("another scan"),
        "{o}"
    );

    // Drawn round the rod: its edge on this slice, in its colour.
    h.run_steps(2);
    let at = |x: f32, y: f32| {
        let px = SIZE.y / 128.0;
        (
            ((SIZE.x - 14.0) / 2.0 + (x - 64.0) * px) as u32,
            (y * px) as u32,
        )
    };
    let color = |image: &image::RgbaImage, (x, y): (u32, u32)| {
        // The strongest colour near there: lines are thin.
        (x - 3..=x + 3)
            .flat_map(|x| (y - 3..=y + 3).map(move |y| (x, y)))
            .map(|(x, y)| image.get_pixel(x, y).0)
            .map(|p| {
                i32::from(*p[..3].iter().max().unwrap()) - i32::from(*p[..3].iter().min().unwrap())
            })
            .max()
            .unwrap()
    };
    // The rod's middle is at 32 + 12 * 64 / 24 on slice 12; its radius 7.7.
    let (edge, inside) = (at(64.0 + 7.7, 64.0), at(64.0, 64.0));
    let drawn = h.render().unwrap();
    assert!(color(&plain, edge) < 10);
    assert!(color(&drawn, edge) > 100, "an edge there");
    assert!(color(&drawn, inside) < 10, "and nothing inside it");

    // Hidden, and shown again by going to where most of it is.
    let one = |more: Value| {
        let mut a = json!({ "source": mask, "number": 2 });
        a.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        a
    };
    run(&mut h, "series.structure", one(json!({ "on": false })));
    h.run_steps(2);
    assert!(color(&h.render().unwrap(), edge) < 10);
    run(&mut h, "series.slice", json!({ "index": 20 }));
    run(&mut h, "series.structure", one(json!({ "go": true })));
    let s = series(&h);
    assert_eq!(s["slice"], s["outlines"][0]["structures"][1]["best"]);
    assert_eq!(s["outlines"][0]["structures"][1]["on"], true);
    let none = json!({ "source": mask, "number": 9, "on": false });
    assert!(
        h.state_mut()
            .invoke("series.structure", &none, Source::Agent)
            .is_err()
    );

    run(&mut h, "series.outlines", json!({ "sources": [] }));
    assert_eq!(series(&h)["outlines"], json!([]));
}

#[test]
fn published_contours_show_like_masks() {
    let dir = tempfile::tempdir().unwrap();
    let phantom = Phantom {
        slices: 24,
        size: 128,
        ..Phantom::default()
    };
    write_phantom(&dir.path().join("ct"), &phantom).unwrap();
    let file = dir.path().join("contours.dcm");
    write_contours(&file, &phantom).unwrap();
    let file = file.to_string_lossy();

    let mut h = harness();
    settle(&mut h);
    let ct = dir.path().join("ct");
    run(
        &mut h,
        "series.open",
        json!({ "path": ct.to_string_lossy() }),
    );
    settle(&mut h);
    run(&mut h, "series.outlines", json!({ "sources": [file] }));
    let o = outlines(&mut h);
    assert_eq!(o[0]["status"], "ready", "{o}");
    assert_eq!(o[0]["title"], "Phantom contours");
    let names: Vec<_> = o[0]["structures"].as_array().unwrap().iter().collect();
    assert_eq!(names.len(), 2, "one never drawn is not listed: {o}");
    assert_eq!(names[0]["slices"], json!([0, 23]));
    // A place marked with a point is shown, and gone to, like an outline.
    let mark = json!({ "source": file, "number": 2, "go": true });
    run(&mut h, "series.structure", mark);
    assert_eq!(series(&h)["slice"], 3);
    let ring = h.render().unwrap();
    run(
        &mut h,
        "series.structure",
        json!({ "source": file, "number": 2, "on": false }),
    );
    h.run_steps(2);
    assert_ne!(ring, h.render().unwrap());
}

#[test]
fn an_agents_outlines_are_kept_apart_from_findings() {
    let dir = tempfile::tempdir().unwrap();
    let phantom = Phantom {
        slices: 24,
        size: 128,
        ..Phantom::default()
    };
    write_phantom(dir.path(), &phantom).unwrap();
    let path = dir.path().to_string_lossy().into_owned();
    let mut h = shell_harness();
    settle(&mut h);
    run(&mut h, "series.open", json!({ "path": path }));
    settle(&mut h);
    let at = series(&h);
    let mark = |id: &str, x: f64| {
        json!({ "id": id, "name": id, "color": "#ff0000", "series": at["series_instance_uid"], "instance": at["sop_instance_uid"],
                "points": [[x, 54.0], [x + 20.0, 54.0], [x + 20.0, 74.0], [x, 74.0]] })
    };
    let as_page = |h: &mut Harness<'_, ViewerApp>, id: &str, args: Value| {
        h.state_mut().invoke(id, &args, Source::User).unwrap()
    };
    let ids = |v: &Value| -> Vec<String> {
        let list = v["marks"].as_array().unwrap();
        list.iter()
            .map(|m| m["id"].as_str().unwrap().to_owned())
            .collect()
    };
    let click = |h: &mut Harness<'_, ViewerApp>, x: f32| {
        // The 128-pixel image is as tall as the canvas.
        let px = SIZE.y / 128.0;
        let at = Pos2::new((SIZE.x - 14.0) / 2.0 + (x - 64.0) * px, SIZE.y / 2.0);
        for pressed in [true, false] {
            h.event(egui::Event::PointerMoved(at));
            h.event(button(at, pressed));
            h.step();
        }
        h.run_steps(2);
        series(h)["marks"]["picked"]["id"].clone()
    };

    as_page(
        &mut h,
        "series.marks",
        json!({ "marks": [mark("finding", 20.0)] }),
    );
    run(
        &mut h,
        "series.marks",
        json!({ "marks": [mark("a", 60.0), mark("b", 90.0)] }),
    );
    assert_eq!(click(&mut h, 30.0), "finding", "the finding is still there");
    // The page hears of them, with their slice.
    assert_eq!(series(&h)["marks"]["agent"]["count"], 2);
    let seen = as_page(&mut h, "series.agent-marks", json!({}));
    assert_eq!(ids(&seen), ["a", "b"]);
    assert_eq!(
        (&seen["marks"][0]["slice"], &seen["marks"][0]["spacing"]),
        (&json!(12), &at["pixel_spacing_mm"])
    );

    // The page's update leaves the agent's alone.
    as_page(&mut h, "series.marks", json!({ "marks": [] }));
    assert!(click(&mut h, 70.0).is_null(), "it is no finding");
    let seen = as_page(&mut h, "series.agent-marks", json!({}));
    assert_eq!(ids(&seen), ["a", "b"]);
    assert_eq!(seen["marks"][0]["selected"], true, "a click picks it");

    // Go to one, hide them, take one off.
    run(&mut h, "series.slice", json!({ "index": 3 }));
    as_page(&mut h, "series.show-mark", json!({ "id": "b" }));
    assert_eq!(series(&h)["slice"], 12);
    let seen = as_page(&mut h, "series.agent-marks", json!({ "visible": false }));
    assert_eq!(seen["visible"], false);
    let seen = as_page(&mut h, "series.agent-marks", json!({ "remove": ["a"] }));
    assert_eq!(ids(&seen), ["b"]);

    // One that is not on the scan is refused, not dropped in silence.
    let mut lost = mark("c", 10.0);
    lost["instance"] = json!("1.2.3");
    let e = h
        .state_mut()
        .invoke("series.marks", &json!({ "marks": [lost] }), Source::Agent)
        .unwrap_err();
    assert!(e.contains("not on this scan"), "{e}");
}

#[test]
fn the_desktop_window_lists_published_outlines() {
    let dir = tempfile::tempdir().unwrap();
    let phantom = Phantom {
        slices: 24,
        size: 128,
        ..Phantom::default()
    };
    write_phantom(&dir.path().join("ct"), &phantom).unwrap();
    let mask = dir.path().join("mask.dcm");
    write_mask(&mask, &phantom, "MANUAL").unwrap();

    let mut h = harness();
    settle(&mut h);
    run(
        &mut h,
        "series.open",
        json!({ "path": dir.path().join("ct").to_string_lossy() }),
    );
    settle(&mut h);
    assert!(h.query_by_label("Published outlines").is_none());
    run(
        &mut h,
        "series.outlines",
        json!({ "sources": [mask.to_string_lossy()] }),
    );
    outlines(&mut h);
    h.run_steps(2);
    h.get_by_label("Published outlines");

    // The box hides a structure; its name goes to where most of it is.
    h.get_by_label("Show Rod").click();
    h.run_steps(3);
    let rod = |h: &Harness<'_, ViewerApp>| series(h)["outlines"][0]["structures"][1].clone();
    assert_eq!(rod(&h)["on"], false);
    run(&mut h, "series.slice", json!({ "index": 20 }));
    h.get_by_label("Rod").click();
    h.run_steps(3);
    assert_eq!(rod(&h)["on"], true, "going to it shows it");
    assert_eq!(series(&h)["slice"], rod(&h)["best"]);
}

#[test]
fn structures_of_two_masks_keep_their_own_names() {
    let dir = tempfile::tempdir().unwrap();
    let phantom = Phantom::default();
    write_phantom(&dir.path().join("ct"), &phantom).unwrap();
    let text = |n: &str| dir.path().join(n).to_string_lossy().into_owned();
    for f in ["one.dcm", "two.dcm"] {
        write_mask(&dir.path().join(f), &phantom, "MANUAL").unwrap();
    }
    let mut h = harness();
    settle(&mut h);
    run(&mut h, "series.open", json!({ "path": text("ct") }));
    let sources = json!({ "sources": [text("one.dcm"), text("two.dcm")] });
    run(&mut h, "series.outlines", sources);
    for m in outlines(&mut h).as_array().unwrap() {
        let of = |i: usize| m["structures"][i]["name"].clone();
        assert_eq!([of(0), of(1)], ["Body", "Rod"]);
    }
}

#[test]
fn outlines_in_the_scans_folder_show_by_themselves() {
    let dir = tempfile::tempdir().unwrap();
    let phantom = |uid: &str, slices| Phantom {
        slices,
        size: 128,
        series_uid: uid.into(),
        ..Phantom::default()
    };
    let (long, short) = (phantom("1.2.3.1", 24), phantom("1.2.3.2", 12));
    let at = |n: &str| dir.path().join(n);
    write_phantom(&at("long"), &long).unwrap();
    write_phantom(&at("short"), &short).unwrap();
    write_mask(&at("mask.dcm"), &long, "AUTOMATIC").unwrap();
    write_contours(&at("plan.dcm"), &short).unwrap();
    write_mask(&at("stray.dcm"), &phantom("1.2.3.3", 12), "MANUAL").unwrap();

    let mut h = harness();
    settle(&mut h);
    let path = dir.path().to_string_lossy();
    run(&mut h, "series.open", json!({ "path": path }));
    let o = outlines(&mut h);
    let of = |k: &str| {
        let all = o.as_array().unwrap();
        all.iter().map(|m| m[k].clone()).collect::<Vec<_>>()
    };
    assert_eq!(of("stored"), [json!(true), json!(true), json!(true)]);
    assert_eq!(of("status"), ["ready", "ready", "elsewhere"]);
    assert_eq!(of("here")[..2], [json!(true), json!(false)]);
    assert_eq!(o[0]["how"], "The file says it was made by software.");
    assert_eq!(o[1]["how"], "The file says it was drawn by hand.");
    h.run_steps(2);
    h.get_by_label("Outlines stored with the scan");
    h.get_by_label("1 more on scans that aren't open here");
    // What software made waits to be asked for; its box shows all of it.
    let on = |h: &Harness<'_, ViewerApp>, i: usize| {
        let all = series(h)["outlines"][i]["structures"].clone();
        let all = all.as_array().unwrap().clone();
        all.iter().map(|s| s["on"] == true).collect::<Vec<_>>()
    };
    assert_eq!((on(&h, 0), on(&h, 1)), (vec![false; 2], vec![true; 2]));
    h.get_by_label("Phantom mask").click();
    h.run_steps(3);
    assert_eq!(on(&h, 0), [true, true]);
    assert!(h.query_by_label("Published outlines").is_none());

    // A structure of the study's other series: going to it opens that one.
    h.get_by_label("Mark").click();
    h.run_steps(3);
    let s = series(&h);
    assert_eq!(s["series_instance_uid"], "1.2.3.2");
    assert_eq!(s["slice"], 3);
    assert_eq!(s["outlines"][1]["here"], true);

    // Asking for published ones, or none, leaves them.
    run(&mut h, "series.outlines", json!({ "sources": [] }));
    assert_eq!(series(&h)["outlines"].as_array().unwrap().len(), 3);
}

#[test]
fn the_desktop_window_keeps_one_at_a_time() {
    let mut h = harness();
    settle(&mut h);
    let e = h
        .state_mut()
        .invoke("series.show", &json!({ "mode": "beside" }), Source::Agent)
        .unwrap_err();
    assert!(e.contains("web viewer only"), "{e}");
}

/// "Not for diagnosis" stays, and reads over a white image: with the other
/// text off, and on a dark plate of its own.
#[test]
fn the_notice_reads_over_a_white_scan_with_the_text_off() {
    let dir = tempfile::tempdir().unwrap();
    write_phantom(dir.path(), &Phantom::default()).unwrap();
    let mut h = harness();
    settle(&mut h);
    let path = dir.path().to_string_lossy().into_owned();
    run(&mut h, "series.open", json!({ "path": path }));
    settle(&mut h);
    run(&mut h, "series.overlay", json!({ "on": false }));
    // Everything is far above this window: the whole image is white.
    run(
        &mut h,
        "series.window",
        json!({ "center": -3000, "width": 10 }),
    );
    h.run_steps(3);
    let image = h.render().unwrap();
    // Across the bottom of the image, above its edge: white, but for the
    // plate, with light letters on it.
    let row = |y: u32| (0..image.width()).map(move |x| (x, y));
    let lum = |(x, y): (u32, u32)| image.get_pixel(x, y).0[0];
    let dark = |y: u32| {
        let near = row(y).filter(|&p| (40..110).contains(&lum(p)));
        near.count()
    };
    let y = image.height() - 17;
    let widest = (y - 6..y + 6).map(dark).max().unwrap();
    assert!(widest > 60, "no plate under the notice: {widest} px");
}

#[test]
fn a_missing_slice_is_said_over_the_picture() {
    let dir = tempfile::tempdir().unwrap();
    let p = Phantom {
        slices: 24,
        size: 128,
        ..Phantom::default()
    };
    let paths = write_phantom(dir.path(), &p).unwrap();
    std::fs::remove_file(&paths[9]).unwrap();
    let mut h = harness();
    settle(&mut h);
    let s = run(
        &mut h,
        "series.open",
        json!({ "path": dir.path().to_string_lossy() }),
    );
    let note = "Slices 9 and 10 are 5 mm apart, the others 2.5 mm. A slice may be missing.";
    assert_eq!(s["spacing_note"], note);
    // It stays with the corner text off and on other slices.
    run(&mut h, "series.overlay", json!({ "on": false }));
    run(&mut h, "series.slice", json!({ "index": 20 }));
    settle(&mut h);
    if cfg!(target_os = "linux") && std::env::var_os("PATINA_SKIP_SNAPSHOTS").is_none() {
        let opts = SnapshotOptions::new()
            .threshold(2.0)
            .max_failed_pixels((SIZE.x * SIZE.y * 0.002) as usize);
        h.snapshot_options("series_missing_slice", &opts);
    }
}

#[test]
fn a_scan_from_disk_is_not_shown_under_the_open_project() {
    let dir = tempfile::tempdir().unwrap();
    let scan = dir.path().join("ct");
    std::fs::create_dir(&scan).unwrap();
    let p = Phantom {
        slices: 6,
        size: 64,
        ..Phantom::default()
    };
    write_phantom(&scan, &p).unwrap();
    let mut h = harness();
    settle(&mut h);
    let project = dir.path().join("other.patina");
    run(
        &mut h,
        "project.new",
        json!({ "name": "Another patient", "path": project.to_string_lossy() }),
    );
    settle(&mut h);
    assert!(
        h.query_all_by_label_contains("Another patient")
            .next()
            .is_some()
    );
    run(
        &mut h,
        "series.open",
        json!({ "path": scan.to_string_lossy() }),
    );
    settle(&mut h);
    let label = series(&h)["series"][0]["label"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        h.query_all_by_label(&label).next().is_some(),
        "its own name"
    );
    assert!(
        h.query_all_by_label_contains("Another patient")
            .next()
            .is_none()
    );
}

/// A CT and a PET, each in a folder of its own.
fn ct_and_pet(dir: &std::path::Path) -> [String; 2] {
    let ct = Phantom {
        slices: 24,
        size: 128,
        ..Phantom::default()
    };
    let pet = Phantom {
        series_uid: "1.2.3.7".into(),
        modality: "PT".into(),
        pet_slope: Some(0.4),
        ..ct.clone()
    };
    [("ct", ct), ("pet", pet)].map(|(name, p)| {
        write_phantom(&dir.join(name), &p).unwrap();
        dir.join(name).to_string_lossy().into_owned()
    })
}

#[test]
fn a_scan_comes_back_as_it_was_left() {
    let dir = tempfile::tempdir().unwrap();
    let [ct, pet] = ct_and_pet(dir.path());
    let mut h = harness();
    settle(&mut h);
    let open = |h: &mut Harness<'_, ViewerApp>, args: Value| {
        run(h, "series.open", args);
        settle(h);
        let s = series(h);
        [
            &s["window"]["width"],
            &s["window"]["center"],
            &s["slice"],
            &s["zoom"],
            &s["invert"],
        ]
        .map(Clone::clone)
    };
    let auto = open(&mut h, json!({ "path": pet }));
    run(
        &mut h,
        "series.window",
        json!({ "width": 20000, "center": 10000 }),
    );
    run(&mut h, "series.slice", json!({ "index": 5 }));
    run(&mut h, "series.zoom", json!({ "zoom": 2.0 }));
    run(&mut h, "series.invert", json!({ "on": true }));
    let fresh = open(&mut h, json!({ "path": ct }));
    assert_eq!(
        fresh,
        [
            json!(400.0),
            json!(40.0),
            json!(12),
            json!(1.0),
            json!(false)
        ],
        "nothing of one scan goes over to another"
    );
    let left = [
        json!(20000.0),
        json!(10000.0),
        json!(5),
        json!(2.0),
        json!(true),
    ];
    assert_eq!(open(&mut h, json!({ "path": pet })), left);

    // A slice that is asked for is the one shown.
    open(&mut h, json!({ "path": ct }));
    let at = open(&mut h, json!({ "path": pet, "slice": 9 }));
    assert_eq!((&at[0], &at[2]), (&left[0], &json!(9)));

    // An Auto window is worked out again, not frozen half way.
    run(&mut h, "series.window", json!({ "preset": "Auto" }));
    open(&mut h, json!({ "path": ct }));
    assert_eq!(open(&mut h, json!({ "path": pet }))[..2], auto[..2]);
    assert_eq!(series(&h)["preset"], "Auto");

    // Closed, it is forgotten.
    run(&mut h, "series.close", json!({}));
    assert_eq!(open(&mut h, json!({ "path": pet })), auto);

    // Several series in one folder: the one shown last, as each was left.
    let both = dir.path().to_string_lossy().into_owned();
    open(&mut h, json!({ "path": both }));
    let first = series(&h)["current"].as_u64().unwrap();
    run(
        &mut h,
        "series.window",
        json!({ "width": 700, "center": 7 }),
    );
    run(&mut h, "series.choose", json!({ "index": 1 - first }));
    run(&mut h, "series.slice", json!({ "index": 3 }));
    open(&mut h, json!({ "path": ct }));
    assert_eq!(open(&mut h, json!({ "path": both }))[2], json!(3));
    assert_eq!(series(&h)["current"], json!(1 - first));
    run(&mut h, "series.choose", json!({ "index": first }));
    assert_eq!(
        series(&h)["window"],
        json!({ "width": 700.0, "center": 7.0 })
    );
}

/// What the page around the canvas is told.
fn told(h: &mut Harness<'_, ViewerApp>) -> String {
    let page = h.state_mut().page_state();
    h.run_steps(2);
    let page: Value = serde_json::from_str(&page.lock().unwrap()).unwrap();
    page["messages"].to_string()
}

#[test]
fn a_freehand_line_that_encloses_nothing_is_not_kept() {
    let dir = tempfile::tempdir().unwrap();
    let [ct, _] = ct_and_pet(dir.path());
    let mut h = shell_harness();
    settle(&mut h);
    run(&mut h, "series.open", json!({ "path": ct }));
    settle(&mut h);
    let mid = Pos2::new((SIZE.x - 14.0) / 2.0, SIZE.y / 2.0);
    run(&mut h, "series.draw", json!({ "shape": "freehand" }));
    drag(&mut h, mid, egui::vec2(120.0, 40.0));
    let marks = series(&h)["marks"].clone();
    assert!(marks["drawn"].is_null(), "{marks}");
    assert_eq!(marks["draw"], "freehand", "to draw it again");
    let said = told(&mut h);
    assert!(said.contains("encloses nothing"), "{said}");

    // Around something, it is kept.
    let at = |i: usize| mid + 40.0 * Vec2::angled(i as f32 / 20.0 * std::f32::consts::TAU);
    h.event(egui::Event::PointerMoved(at(0)));
    h.event(button(at(0), true));
    h.step();
    for i in 1..=19 {
        h.event(egui::Event::PointerMoved(at(i)));
        h.step();
    }
    h.event(button(at(19), false));
    h.run_steps(2);
    let marks = series(&h)["marks"].clone();
    assert!(marks["draw"].is_null(), "{marks}");
    assert!(marks["drawn"]["points"].as_array().unwrap().len() > 10);

    // A ruler is a straight line.
    run(&mut h, "series.draw", json!({ "shape": "line" }));
    drag(&mut h, mid, egui::vec2(120.0, 40.0));
    assert_eq!(series(&h)["marks"]["drawn"]["closed"], false);
}

#[test]
fn a_slides_drawing_tool_leaves_the_scan_beside_it_alone() {
    let dir = tempfile::tempdir().unwrap();
    let [ct, _] = ct_and_pet(dir.path());
    let mut h = shell_harness();
    h.state_mut()
        .automate(patina_app::AutomationCmd::Open("patina:demo".into()));
    settle(&mut h);
    run(
        &mut h,
        "series.open",
        json!({ "path": ct, "show": "beside" }),
    );
    settle(&mut h);
    run(&mut h, "tools.ellipse", json!({}));
    let before = series(&h);
    let left = Pos2::new(SIZE.x * 0.25, SIZE.y * 0.5);
    drag(&mut h, left, egui::vec2(60.0, 40.0));
    let s = series(&h);
    assert_eq!(
        (&s["window"], &s["slice"]),
        (&before["window"], &before["slice"])
    );
    let said = told(&mut h);
    assert!(said.contains("draws on slides"), "{said}");
    // On the slide it draws.
    let right = Pos2::new(SIZE.x * 0.75, SIZE.y * 0.5);
    drag(&mut h, right, egui::vec2(60.0, 40.0));
    let all = run(&mut h, "objects.get", json!({}));
    assert_eq!(all["features"].as_array().unwrap().len(), 1, "{all}");

    // With the scan alone, the tool is put down and can't be picked.
    run(&mut h, "series.show", json!({ "mode": "only" }));
    h.run_steps(2);
    assert_eq!(h.state().state_json()["tool"], "move");
    let e = h
        .state_mut()
        .invoke("tools.line", &json!({}), Source::User)
        .unwrap_err();
    assert!(e.contains("not on scans"), "{e}");
}

/// Every corner's text reads over a white picture: at least the 4.5 to 1
/// that WCAG asks for.
#[test]
fn the_corners_read_over_a_white_scan() {
    let dir = tempfile::tempdir().unwrap();
    let [ct, _] = ct_and_pet(dir.path());
    let mut h = harness();
    settle(&mut h);
    run(&mut h, "series.open", json!({ "path": ct }));
    settle(&mut h);
    // White to the edges, also behind the corners.
    let white = json!({ "center": -3000, "width": 10 });
    run(&mut h, "series.window", white);
    run(&mut h, "series.zoom", json!({ "zoom": 3.0 }));
    h.event(egui::Event::PointerMoved(Pos2::new(
        SIZE.x * 0.5,
        SIZE.y * 0.5,
    )));
    h.run_steps(20);
    let words = ["Phantom", "Im: ", "Zoom: ", "HU  ("];
    let corners: Vec<_> = (words.iter())
        .map(|w| {
            // The last painted is the text itself, over any shadow of it.
            let all = painted(&h, &[w]);
            let last = all
                .into_iter()
                .rfind(|(t, _)| t.contains('\n') || *w == "HU  (");
            last.unwrap_or_else(|| panic!("no {w}"))
        })
        .collect();
    let image = h.render().unwrap();
    let light = |v: u8| {
        let c = f64::from(v) / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    for (text, r) in corners {
        let mut seen = [0usize; 256];
        for y in r.min.y as u32..r.max.y as u32 {
            for x in r.min.x as u32..r.max.x as u32 {
                seen[usize::from(image.get_pixel(x, y).0[0])] += 1;
            }
        }
        // The most of it is what is behind the letters, which are light.
        let behind = (0..256).max_by_key(|&v| seen[v]).unwrap() as u8;
        let ratio = (light(225) + 0.05) / (light(behind) + 0.05);
        assert!(ratio > 4.5, "{text:?}: {ratio:.1} to 1 over {behind}");
    }
}
