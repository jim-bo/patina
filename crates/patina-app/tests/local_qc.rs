//! Slide QC on a project in this computer's slide library, clicked through
//! as a person would, with two small made-up slides: Set up workflow…
//! starts a QC run, Run automatic steps measures both, the slide with too
//! little tissue comes to My work, Open shows the QC check beside it, and
//! the answer goes stale when the slide is measured again. No server.
//! See `docs/workflows.md`.

mod common;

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
        ["done", "done", "done", "ready"]
    );
    assert_eq!(
        states(&mut h, &project, &wid, "thin.svs"),
        ["done", "done", "failed", "sent_back"]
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
    run(&mut h, "workflow.my-work", json!({}));
    settle(&mut h);
    assert!(h.query_by_label("Checks").is_some());
    shot(&mut h, "local-qc-my-work.png");
    h.get_all_by_label("Open").next().unwrap().click();
    settle(&mut h);
    settle(&mut h);
    run(&mut h, "workflow.my-work", json!({ "close": true }));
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
        ["done", "done", "failed", "done"]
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
        ["done", "done", "failed", "done"]
    );
}
