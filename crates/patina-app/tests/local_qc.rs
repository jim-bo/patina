//! Slide QC on a project in this computer's slide library, clicked through
//! as a person would, with two small made-up slides: Set up workflow…
//! starts a QC run, Run automatic steps measures both, the slide with too
//! little tissue comes to My work, Open shows the QC check beside it, and
//! the answer goes stale when the slide is measured again. No server.
//! See `docs/workflows.md`.

use crate::common;

use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use patina_app::{Source, StartOptions, ViewerApp};
use serde_json::{Value, json};

fn harness(options: StartOptions) -> Harness<'static, ViewerApp> {
    Harness::builder()
        .with_size(egui::vec2(1280.0, 900.0))
        .with_pixels_per_point(1.0)
        .wgpu_setup(common::shared_gpu())
        .build_eframe(move |cc| ViewerApp::new(cc, options.clone()))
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

fn shot(h: &mut Harness<'_, ViewerApp>, name: &str) {
    if let Some(out) = std::env::var_os("PATINA_SCREENSHOT_DIR") {
        let out = std::path::PathBuf::from(out);
        std::fs::create_dir_all(&out).unwrap();
        if let Ok(img) = h.render() {
            img.save(out.join(name)).unwrap();
        }
    }
}

/// Each step's state on the slide that is its own case (`case`).
fn states(h: &mut Harness<'_, ViewerApp>, project: &str, wid: &str, case: &str) -> Vec<String> {
    let s = run(
        h,
        "workflow.status",
        json!({"server": "local", "project": project, "workflow": wid}),
    );
    s["grid"]["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["case"] == case)
        .unwrap_or_else(|| panic!("no case {case}: {s}"))["slides"][0]["states"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn slide_qc_runs_on_a_library_project() {
    // Untested templates are offered only with the experimental switch.
    patina_core::workflow::set_experimental(true);
    let dir = tempfile::tempdir().unwrap();
    // 8 µm pixels: 8 mm² of tissue, and 0.3 mm² (below the 1 mm² limit).
    let big = dir.path().join("big.svs");
    let thin = dir.path().join("thin.svs");
    patina_phi::synth::tissue_slide(&big, 512, 200.0, true, 8.0).unwrap();
    patina_phi::synth::tissue_slide(&thin, 512, 40.0, true, 8.0).unwrap();
    let options = StartOptions {
        config_dir: Some(dir.path().join("config")),
        ..Default::default()
    };
    let mut h = harness(options);
    settle(&mut h);
    let p = run(&mut h, "project.new", json!({ "name": "QC lab" }));
    let project = p["id"].as_str().unwrap_or("QC lab").to_owned();
    run(
        &mut h,
        "project.add-slides",
        json!({ "paths": [big.to_string_lossy(), thin.to_string_lossy()] }),
    );
    settle(&mut h);

    // Set up workflow… beside the project: Slide QC is offered first, and
    // there are no reviewers to name.
    h.get_by_label("Set up workflow…").click();
    settle(&mut h);
    assert!(h.query_by_label("Set up workflow: QC lab").is_some());
    assert!(h.query_by_label("Reviewers").is_none());
    shot(&mut h, "local-qc-setup.png");
    h.get_by_label("Set up").click();
    settle(&mut h);
    let list = run(
        &mut h,
        "workflow.status",
        json!({"server": "local", "project": "QC lab"}),
    );
    assert_eq!(list.as_array().map(Vec::len), Some(1), "{list}");
    assert_eq!(list[0]["template"], "slide-qc", "{list}");
    let wid = list[0]["id"].as_str().unwrap().to_owned();
    // PHI review needs no run here.
    let e = h
        .state_mut()
        .invoke(
            "workflow.create",
            &json!({"server": "local", "project": "QC lab", "name": "PHI", "template": "phi-review"}),
            Source::Agent,
        )
        .unwrap_err();
    assert!(e.contains("needs no set up"), "{e}");

    // Progress, then Run automatic steps measures both slides here.
    h.get_by_label("Workflow progress…").click();
    settle(&mut h);
    assert!(h.query_by_label("Workflow progress: QC lab").is_some());
    h.get_by_label("Run automatic steps").click();
    settle(&mut h);
    assert_eq!(
        states(&mut h, &project, &wid, "big.svs"),
        ["done", "done", "done", "done", "ready"]
    );
    assert_eq!(
        states(&mut h, &project, &wid, "thin.svs"),
        ["done", "done", "failed", "done", "sent_back"]
    );
    shot(&mut h, "local-qc-progress.png");
    run(
        &mut h,
        "workflow.progress",
        json!({"server": "local", "project": project, "close": true}),
    );
    settle(&mut h);

    // My work lists both checks, the thin slide first.
    let w = run(&mut h, "work.list", json!({ "refresh": true }));
    let tasks = &w["local"]["tasks"];
    assert_eq!(tasks.as_array().map(Vec::len), Some(2), "{w}");
    assert_eq!(tasks[0]["slide_name"], "thin.svs", "{w}");
    assert_eq!(tasks[0]["state"], "sent_back", "{w}");
    // They are cases too, the thin one first, with a row each in My work
    // (so no separate Checks list).
    // (The PHI check ran on both when they were added, so the library's
    // own PHI review lists them as well.)
    let items: Vec<&Value> = w["local"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|i| i["template"] == "slide-qc")
        .collect();
    assert_eq!(items.len(), 2, "{w}");
    assert_eq!(items[0]["stage"], "sent_back", "{w}");
    run(&mut h, "workflow.my-work", json!({}));
    settle(&mut h);
    assert!(h.query_by_label("Checks").is_none());
    shot(&mut h, "local-qc-my-work.png");
    run(&mut h, "workflow.my-work", json!({ "close": true }));
    let thin_id = tasks[0]["slide"].as_str().unwrap().to_owned();
    run(
        &mut h,
        "work.open",
        json!({ "project": project, "slide": thin_id }),
    );
    settle(&mut h);
    settle(&mut h);
    assert!(
        h.query_by_label("QC check: Slide QC").is_some(),
        "no task window"
    );
    assert!(h.get_by_label("Save").accesskit_node().is_disabled());
    h.get_by_label("rescan").click();
    h.run_steps(2);
    h.get_by_label("too little tissue").click();
    h.run_steps(2);
    h.get_by_label("Save").click();
    settle(&mut h);
    assert!(h.query_by_label_contains("Done by").is_some());
    assert_eq!(
        states(&mut h, &project, &wid, "thin.svs"),
        ["done", "done", "failed", "done", "done"]
    );
    shot(&mut h, "local-qc-check.png");

    // Agents may read the check but not answer it.
    let e = h
        .state_mut()
        .invoke(
            "workflow.answer",
            &json!({"server": "local", "project": project, "workflow": wid, "slide": "big.svs", "step": "review", "answers": {"verdict": "accept"}}),
            Source::Agent,
        )
        .unwrap_err();
    assert!(e.contains("person"), "{e}");

    // Measured again with other numbers: the answer goes stale, the check
    // says so, and My work lists the slide again.
    run(
        &mut h,
        "project.set-metadata",
        json!({"slides": ["thin.svs"], "source": "qc", "pairs": {"QC tissue mm2": "0.5"}}),
    );
    settle(&mut h);
    let t = run(
        &mut h,
        "workflow.tasks",
        json!({"server": "local", "project": project}),
    );
    assert_eq!(t["tasks"][0]["state"], "stale", "{t}");
    settle(&mut h);
    assert!(
        h.query_by_label_contains("check it again").is_some(),
        "no stale notice"
    );
    let w = run(&mut h, "work.list", json!({ "refresh": true }));
    assert_eq!(w["local"]["tasks"][0]["state"], "stale", "{w}");
    h.get_by_label("Save").click();
    settle(&mut h);
    assert_eq!(
        states(&mut h, &project, &wid, "thin.svs"),
        ["done", "done", "failed", "done", "done"]
    );
}

/// N81, N82, N83 on a library project, clicked through: the slides were
/// PHI-checked when added (so each also has a PHI decision sheet), a QC
/// run measures three of them and sends the thin one back, which the
/// viewer says. My work lists the QC cases; Continue works through them
/// in review mode with only the QC check beside each slide (no PHI sheet
/// under it), Save moves on to the next case, and the run's totals count
/// finished slides as done.
#[test]
fn slide_qc_cases_go_through_review_mode() {
    patina_core::workflow::set_experimental(true);
    let dir = tempfile::tempdir().unwrap();
    let mut paths = Vec::new();
    for (name, radius) in [("big.svs", 200.0), ("mid.svs", 150.0), ("thin.svs", 40.0)] {
        let p = dir.path().join(name);
        patina_phi::synth::tissue_slide(&p, 512, radius, true, 8.0).unwrap();
        if name == "thin.svs" {
            // A made-up person in its metadata, so it has a PHI sheet too.
            let mut file = std::fs::read(&p).unwrap();
            let (from, to) = (b"AppMag = 20", b"User = Jane");
            let at = file.windows(from.len()).position(|w| w == from).unwrap();
            file[at..at + to.len()].copy_from_slice(to);
            std::fs::write(&p, file).unwrap();
        }
        paths.push(p.to_string_lossy().into_owned());
    }
    let options = StartOptions {
        config_dir: Some(dir.path().join("config")),
        ..Default::default()
    };
    let mut h = harness(options);
    settle(&mut h);
    let p = run(&mut h, "project.new", json!({ "name": "QC lab" }));
    let project = p["id"].as_str().unwrap_or("QC lab").to_owned();
    run(&mut h, "project.add-slides", json!({ "paths": paths }));
    settle(&mut h);
    // The PHI check runs on new slides in the background.
    for _ in 0..600 {
        settle(&mut h);
        let l = run(&mut h, "project.list-slides", json!({}));
        let checked = l["slides"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|s| s.to_string().contains("PHI report"))
            .count();
        if checked == 3 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let w = run(
        &mut h,
        "workflow.create",
        json!({"server": "local", "project": project, "name": "Slide QC", "template": "slide-qc"}),
    );
    let wid = w["id"].as_str().unwrap().to_owned();
    // Before anything is measured every slide waits for automatic steps.
    let s = run(
        &mut h,
        "workflow.status",
        json!({"server": "local", "project": project, "workflow": wid}),
    );
    assert_eq!(s["summary"]["counts"]["check"], 3, "{s}");

    h.get_by_label("Workflow progress…").click();
    settle(&mut h);
    h.get_by_label("Run automatic steps").click();
    settle(&mut h);
    run(
        &mut h,
        "workflow.progress",
        json!({"server": "local", "project": project, "close": true}),
    );
    settle(&mut h);
    // The thin slide is sent back, and the viewer says so.
    assert!(
        h.query_by_label_contains("1 slide sent back to you by Slide QC")
            .is_some(),
        "no notice"
    );
    // N82: the totals are the run's own: none done, one sent back.
    let s = run(
        &mut h,
        "workflow.status",
        json!({"server": "local", "project": project, "workflow": wid}),
    );
    assert_eq!(s["summary"]["done"], 0, "{s}");
    assert_eq!(s["summary"]["counts"]["sent_back"], 1, "{s}");
    assert_eq!(s["summary"]["counts"]["review"], 2, "{s}");

    // N81: My work's QC rows, the sent-back one first; Continue enters
    // review mode on it.
    run(&mut h, "work.list", json!({ "refresh": true }));
    run(&mut h, "workflow.my-work", json!({}));
    settle(&mut h);
    shot(&mut h, "qc-review-my-work.png");
    let w = run(&mut h, "work.list", json!({}));
    let first_qc = w["local"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .position(|i| i["template"] == "slide-qc")
        .unwrap();
    assert_eq!(w["local"]["items"][first_qc]["case"], "thin.svs", "{w}");
    // The rows' buttons in list order: the first QC row's Continue.
    h.get_all_by_label("Continue")
        .nth(first_qc)
        .unwrap()
        .click();
    settle(&mut h);
    settle(&mut h);
    run(&mut h, "workflow.my-work", json!({ "close": true }));
    settle(&mut h);
    let m = run(&mut h, "work.position", json!({}));
    assert_eq!(m["active"], true, "{m}");
    assert_eq!(m["cases"].as_array().map(Vec::len), Some(3), "{m}");
    assert_eq!(m["current"]["case"], "thin.svs", "{m}");
    // N83: the QC check alone, not the PHI decision sheet under it.
    assert!(
        h.query_by_label("QC check: Slide QC").is_some(),
        "no QC check"
    );
    assert!(h.query_by_label("PHI review").is_none(), "PHI sheet shown");
    assert!(h.query_by_label("Move on when done").is_some());
    shot(&mut h, "qc-review-mode.png");

    // Save: the next case opens with its check.
    h.get_by_label("exclude").click();
    h.run_steps(2);
    h.get_by_label("too little tissue").click();
    h.run_steps(2);
    h.get_by_label("Save").click();
    settle(&mut h);
    let m = run(&mut h, "work.position", json!({}));
    assert_ne!(m["current"]["case"], "thin.svs", "did not move on: {m}");
    assert!(h.query_by_label("QC check: Slide QC").is_some());
    assert!(h.query_by_label("PHI review").is_none());
    for _ in 0..2 {
        h.get_by_label("accept").click();
        h.run_steps(2);
        h.get_by_label("Save").click();
        settle(&mut h);
    }
    // Done: the summary says so, in the run's words.
    let m = run(&mut h, "work.position", json!({}));
    assert!(
        m["cases"]
            .as_array()
            .unwrap()
            .iter()
            .all(|c| c["finished"] == true),
        "{m}"
    );
    assert!(h.query_by_label("Slides done").is_some(), "no summary");
    shot(&mut h, "qc-review-done.png");
    let s = run(
        &mut h,
        "workflow.status",
        json!({"server": "local", "project": project, "workflow": wid}),
    );
    assert_eq!(s["summary"]["done"], 3, "{s}");

    // Outside review mode the PHI sheet is back for a flagged slide, and
    // a QC check opened beside it stands clear of the side panel.
    run(&mut h, "work.leave", json!({}));
    settle(&mut h);
    let thin = w["local"]["items"][first_qc]["slides"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    run(
        &mut h,
        "work.open",
        json!({ "project": project, "slide": thin }),
    );
    settle(&mut h);
    settle(&mut h);
    let sheet = h.get_by_label("PHI review").rect();
    let qc = h.get_by_label("QC check: Slide QC").rect();
    assert!(
        qc.right() <= sheet.left(),
        "QC check {qc:?} over the PHI sheet {sheet:?}"
    );
}

/// Analyze > Slide QC… on a project: the smallest piece that counts is
/// picked, the slides are measured with it, and the dialog says so.
#[test]
fn the_dialog_measures_with_the_smallest_piece_picked() {
    let dir = tempfile::tempdir().unwrap();
    let one = dir.path().join("one.svs");
    patina_phi::synth::tissue_slide(&one, 512, 200.0, true, 8.0).unwrap();
    let mut h = harness(StartOptions {
        config_dir: Some(dir.path().join("config")),
        ..Default::default()
    });
    settle(&mut h);
    run(&mut h, "project.new", json!({ "name": "QC lab" }));
    run(
        &mut h,
        "project.add-slides",
        json!({ "paths": [one.to_string_lossy()] }),
    );
    settle(&mut h);
    run(&mut h, "qc.dialog", json!({}));
    settle(&mut h);
    h.get_by_label("Resections").click();
    h.run_steps(2);
    h.get_by_label("Check all slides").click();
    settle(&mut h);
    // 8 µm pixels are too coarse for the outlines of folds and the rest.
    assert!(
        h.query_by_label_contains("mm² of tissue").is_some()
            && h.query_by_label_contains("were not outlined").is_some()
    );
    shot(&mut h, "slide-qc-dialog.png");
    let r = run(&mut h, "qc.check", json!({ "all": true }));
    assert_eq!(r["slides"][0]["min_part_mm2"], 0.02, "{r}");
    let s = run(&mut h, "qc.status", json!({}));
    assert_eq!(s["running"], false, "{s}");
    assert_eq!(s["slides"][0]["min_part_mm2"], 0.25, "{s}");
    let e = h
        .state_mut()
        .invoke(
            "qc.check",
            &json!({ "all": true, "min_part_mm2": -1 }),
            Source::Agent,
        )
        .unwrap_err();
    assert!(e.contains("mm²"), "{e}");
    h.get_by_label("Close").click();
    settle(&mut h);
    assert!(h.query_by_label("Check all slides").is_none());
}

/// Mean brightness of 9 x 9 screen pixels round `x`, `y`, in screen points
/// from the canvas's middle.
fn grey(h: &mut Harness<'_, ViewerApp>, x: f64, y: f64) -> u32 {
    let state = h.state().state_json();
    let c: Vec<f64> = state["canvas"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_f64().unwrap())
        .collect();
    let at = [(c[0] + c[2]) / 2.0 + x, (c[1] + c[3]) / 2.0 + y];
    let img = h.render().unwrap();
    let mut sum = 0;
    for i in 0..81 {
        let p = img
            .get_pixel(at[0] as u32 - 4 + i % 9, at[1] as u32 - 4 + i / 9)
            .0;
        sum += u32::from(p[0]) + u32::from(p[1]) + u32::from(p[2]);
    }
    sum / 243
}

/// View > Hide background: on a brightfield slide the glass turns plain
/// white on screen, or black when switched, tissue stays, and only once
/// slide QC has read the slide. Flagged areas turn grey.
#[test]
fn the_background_is_hidden_on_screen_after_qc() {
    let dir = tempfile::tempdir().unwrap();
    let one = dir.path().join("one.svs");
    patina_phi::synth::tissue_slide(&one, 512, 150.0, true, 8.0).unwrap();
    let mut h = harness(StartOptions {
        config_dir: Some(dir.path().join("config")),
        ..Default::default()
    });
    settle(&mut h);
    run(&mut h, "project.new", json!({ "name": "QC lab" }));
    run(
        &mut h,
        "project.add-slides",
        json!({ "paths": [one.to_string_lossy()] }),
    );
    settle(&mut h);
    let slides = run(&mut h, "project.list-slides", json!({}));
    let id = slides["slides"][0]["id"].clone();
    run(&mut h, "project.open-slide", json!({ "slide": id }));
    settle(&mut h);
    let e = h
        .state_mut()
        .invoke("view.qc-blackout", &json!({}), Source::Agent)
        .unwrap_err();
    assert!(e.contains("run Slide QC first"), "{e}");
    run(&mut h, "qc.check", json!({}));
    settle(&mut h);
    run(
        &mut h,
        "view.set",
        json!({ "center": [256, 256], "zoom": 1 }),
    );
    settle(&mut h);
    // From the middle of the canvas, where slide pixel 256, 256 is.
    let (glass, tissue) = ((0.0, -196.0), (0.0, 74.0));
    let before = grey(&mut h, tissue.0, tissue.1);
    assert!(grey(&mut h, glass.0, glass.1) > 230 && before > 100);
    // The outlines have a card of their own; hiding them leaves the background hidden.
    shot(&mut h, "slide-qc-card.png");
    h.get_by_label("About Slide QC");
    run(&mut h, "view.qc-outlines", json!({ "on": false }));
    settle(&mut h);
    let r = run(&mut h, "view.qc-blackout", json!({}));
    assert_eq!(
        r,
        json!({ "background": true, "flagged": false, "fill": "white" })
    );
    settle(&mut h);
    shot(&mut h, "slide-qc-white.png");
    assert_eq!(grey(&mut h, glass.0, glass.1), 255);
    assert_eq!(grey(&mut h, tissue.0, tissue.1), before);

    // Switched to black, by a click in the dialog.
    run(&mut h, "qc.dialog", json!({}));
    settle(&mut h);
    shot(&mut h, "slide-qc-dialog-fill.png");
    h.get_by_label("Black").click();
    settle(&mut h);
    h.get_by_label("Close").click();
    settle(&mut h);
    assert_eq!(grey(&mut h, glass.0, glass.1), 0);
    assert_eq!(grey(&mut h, tissue.0, tissue.1), before);
    let r = run(&mut h, "view.qc-fill", json!({}));
    assert_eq!(r["fill"], "white", "the other one");

    // A person brings back what QC missed by drawing it as tissue.
    run(
        &mut h,
        "objects.add",
        json!({ "geometry": { "type": "Polygon", "coordinates": [[[200, 40], [310, 40], [310, 80], [200, 80], [200, 40]]] }, "class": "Tissue" }),
    );
    settle(&mut h);
    assert!(grey(&mut h, glass.0, glass.1) > 200);
    run(&mut h, "view.qc-blackout", json!({ "on": false }));
    settle(&mut h);
    assert_eq!(grey(&mut h, tissue.0, tissue.1), before);
}

/// On a fluorescence slide the background turns black, a switch to white
/// is for such slides only, and what QC flagged turns grey on either.
#[test]
fn a_fluorescence_background_is_hidden_in_black() {
    let mut h = harness(StartOptions::default());
    let qc = |class: &str, x: i32, w: i32| {
        json!({
            "type": "Feature",
            "geometry": { "type": "Polygon", "coordinates": [[[x, 1000], [x + w, 1000], [x + w, 5000], [x, 5000], [x, 1000]]] },
            "properties": { "objectType": "annotation", "classification": { "name": class }, "qc": true },
        })
    };
    let outlines = json!({ "type": "FeatureCollection", "features": [
        qc("Tissue", 1000, 4000),
        qc("Fold", 1000, 1000),
    ] });
    let look = |h: &mut Harness<'_, ViewerApp>, demo: &str| {
        run(h, demo, json!({}));
        settle(h);
        run(h, "objects.import", json!({ "geojson": outlines.clone() }));
        // Glass on the left of slide pixel 1000, the fold on the right.
        run(
            h,
            "view.set",
            json!({ "center": [1000, 3000], "zoom": 0.2 }),
        );
        settle(h);
    };
    look(&mut h, "file.demo-multiplex");
    let r = run(&mut h, "view.qc-blackout-flagged", json!({}));
    assert_eq!(
        r,
        json!({ "background": true, "flagged": true, "fill": "black" })
    );
    settle(&mut h);
    shot(&mut h, "slide-qc-black-flagged.png");
    assert_eq!(grey(&mut h, -60.0, 0.0), 0);
    assert_eq!(grey(&mut h, 60.0, 0.0), 128);
    run(&mut h, "view.qc-fill", json!({ "colour": "white" }));
    settle(&mut h);
    assert_eq!(grey(&mut h, -60.0, 0.0), 255);
    run(&mut h, "view.qc-fill", json!({ "colour": "black" }));

    // A brightfield slide is still covered in white.
    look(&mut h, "file.demo");
    shot(&mut h, "slide-qc-white-flagged.png");
    assert_eq!(grey(&mut h, -60.0, 0.0), 255);
    assert_eq!(grey(&mut h, 60.0, 0.0), 128);
}
