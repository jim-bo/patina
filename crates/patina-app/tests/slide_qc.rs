//! Slide QC clicked through on a server running in-process, with two small
//! made-up slides: the owner sets up a QC run, Run automatic steps
//! measures both, the slide with too little tissue is sent to the
//! reviewer, who opens it, sees the QC check beside it and asks for a
//! rescan. See `docs/workflows.md`.

use crate::common;

use std::sync::Arc;

use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use patina_app::{Source, StartOptions, ViewerApp};
use patina_core::project::{NewSlide, ProjectStore};
use patina_core::{GroupRole, PermissionLevel};
use patina_remote::{ConnectOptions, ServerStore};
use patina_server::{Config, Server, auth};
use serde_json::{Value, json};

const PASSWORD: &str = "a good password";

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
        h.render().unwrap().save(out.join(name)).unwrap();
    }
}

/// Each slide's states in the run, by case.
fn states(
    h: &mut Harness<'_, ViewerApp>,
    url: &str,
    project: &str,
    wid: &str,
    case: &str,
) -> Vec<String> {
    let s = run(
        h,
        "workflow.status",
        json!({"server": url, "project": project, "workflow": wid}),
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
fn slide_qc_sends_a_thin_slide_to_the_reviewer_who_asks_for_a_rescan() {
    // Untested templates are offered only with the experimental switch.
    patina_core::workflow::set_experimental(true);
    let files = tempfile::tempdir().unwrap();
    // 8 µm pixels: 8 mm² of tissue, and 0.3 mm² (below the 1 mm² limit).
    let big = files.path().join("big.svs");
    let thin = files.path().join("thin.svs");
    patina_phi::synth::tissue_slide(&big, 512, 200.0, true, 8.0).unwrap();
    patina_phi::synth::tissue_slide(&thin, 512, 40.0, true, 8.0).unwrap();

    let data = tempfile::tempdir().unwrap();
    let server = Arc::new(
        Server::new(Config {
            data_dir: data.path().to_path_buf(),
            name: "Lab server".into(),
            slide_roots: vec![files.path().to_path_buf()],
            phi: patina_server::phi::PhiConfig {
                check_on_add: false,
                ..Default::default()
            },
            ..Config::default()
        })
        .unwrap(),
    );
    let hash = auth::hash_password(PASSWORD).unwrap();
    let g = patina_server::wait(
        server
            .db
            .create_group("lab", "", PermissionLevel::ReadAnnotate),
    )
    .unwrap();
    let u =
        patina_server::wait(server.db.create_user("alice", "alice", Some(&hash), false)).unwrap();
    patina_server::wait(server.db.set_member(g.id, u.id, GroupRole::Member)).unwrap();
    let bg = patina_server::spawn(server).unwrap();
    let url = bg.url.clone();
    let owner = ServerStore::login(&url, "alice", PASSWORD, &ConnectOptions::default()).unwrap();
    let p = owner.create_project("QC batch", "", Some("lab")).unwrap();
    let project = p.info.id.clone();
    let mut ids = Vec::new();
    for (path, case) in [(&big, "A"), (&thin, "B")] {
        let id = pollster::block_on(owner.add_slide(
            &project,
            NewSlide {
                name: path.file_name().unwrap().to_string_lossy().into_owned(),
                uri: path.to_string_lossy().into_owned(),
                ..Default::default()
            },
        ))
        .unwrap();
        pollster::block_on(owner.set_metadata(
            &project,
            std::slice::from_ref(&id),
            "user",
            &[("Case".to_owned(), case.to_owned())],
        ))
        .unwrap();
        ids.push(id);
    }

    let cfg = tempfile::tempdir().unwrap();
    let options = StartOptions {
        config_dir: Some(cfg.path().to_path_buf()),
        ..Default::default()
    };
    let mut h = Harness::builder()
        .with_size(egui::vec2(1280.0, 900.0))
        .with_pixels_per_point(1.0)
        .wgpu_setup(common::shared_gpu())
        .build_eframe(move |cc| ViewerApp::new(cc, options));
    settle(&mut h);
    run(
        &mut h,
        "server.sign-in",
        json!({ "url": url, "login": "alice", "password": PASSWORD }),
    );
    settle(&mut h);

    // The owner sets up a slide QC run.
    let w = run(
        &mut h,
        "workflow.create",
        json!({"server": url, "project": project, "name": "QC", "template": "slide-qc", "reviewers": ["alice"]}),
    );
    let wid = w["id"].as_str().unwrap().to_owned();
    assert_eq!(
        states(&mut h, &url, &project, &wid, "A"),
        ["ready", "waiting", "waiting", "waiting", "waiting"]
    );

    // Progress… shows the steps; Run automatic steps measures both slides.
    // (My work above the server's projects now lists the run's cases, so
    // the project's button may be below the fold: open it by command.)
    run(
        &mut h,
        "workflow.progress",
        json!({"server": url, "project": project}),
    );
    settle(&mut h);
    assert!(h.query_by_label("Steps (slide-qc@1)").is_some());
    h.get_by_label("Run automatic steps").click();
    settle(&mut h);
    let mut a = Vec::new();
    for _ in 0..500 {
        a = states(&mut h, &url, &project, &wid, "A");
        let b = states(&mut h, &url, &project, &wid, "B");
        if a[1] == "done" && b[1] == "done" {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert_eq!(a, ["done", "done", "done", "done", "ready"]);
    assert_eq!(
        states(&mut h, &url, &project, &wid, "B"),
        ["done", "done", "failed", "done", "sent_back"]
    );
    run(
        &mut h,
        "workflow.progress",
        json!({"server": url, "project": project}),
    );
    settle(&mut h);
    shot(&mut h, "slide-qc-progress.png");
    run(
        &mut h,
        "workflow.progress",
        json!({"server": url, "project": project, "close": true}),
    );
    settle(&mut h);

    // My work lists both slides' QC checks, the thin one first; Open
    // opens it with the QC check beside it.
    let w = run(&mut h, "work.list", json!({ "refresh": true }));
    let tasks = &w["servers"][0]["work"]["tasks"];
    assert_eq!(tasks.as_array().map(Vec::len), Some(2), "{w}");
    assert_eq!(tasks[0]["slide"], ids[1].as_str(), "{w}");
    assert_eq!(tasks[0]["state"], "sent_back", "{w}");
    // N81: they are cases of the run too, the thin one first, so the
    // start screen gives each a row (no separate Checks list) and
    // Continue works through them in review mode.
    let items = w["servers"][0]["work"]["items"].as_array().unwrap();
    assert_eq!(items.len(), 2, "{w}");
    assert_eq!(items[0]["template"], "slide-qc", "{w}");
    assert_eq!(items[0]["stage"], "sent_back", "{w}");
    assert_eq!(w["servers"][0]["work"]["counts"]["sent_back"], 1, "{w}");
    settle(&mut h);
    assert!(h.query_by_label("Checks").is_none());
    assert!(h.query_by_label_contains("Sent back").is_some());
    shot(&mut h, "slide-qc-my-work.png");
    h.get_all_by_label("Continue").next().unwrap().click();
    settle(&mut h);
    settle(&mut h);
    let m = run(&mut h, "work.position", json!({}));
    assert_eq!(m["active"], true, "{m}");
    assert_eq!(m["cases"].as_array().map(Vec::len), Some(2), "{m}");
    assert_eq!(m["current"]["case"], "B", "{m}");
    assert!(h.query_by_label("QC check: QC").is_some(), "no task window");
    assert!(
        h.query_by_label_contains("This run asks for at least")
            .is_some(),
        "the reason names the limit"
    );
    // Save waits for the verdict.
    assert!(h.get_by_label("Save").accesskit_node().is_disabled());
    h.get_by_label("rescan").click();
    h.run_steps(2);
    h.get_by_label("too little tissue").click();
    h.run_steps(2);
    shot(&mut h, "slide-qc-check.png");
    h.get_by_label("Save").click();
    settle(&mut h);
    // Saved, review mode moves on to the other case, as after a sign-off.
    assert_eq!(
        states(&mut h, &url, &project, &wid, "B"),
        ["done", "done", "failed", "done", "done"]
    );
    let m = run(&mut h, "work.position", json!({}));
    assert_eq!(m["current"]["case"], "A", "{m}");
    assert!(h.query_by_label("Move on when done").is_some());
    // N82: the run's totals count the finished slide as done.
    let s = run(
        &mut h,
        "workflow.status",
        json!({"server": url, "project": project, "workflow": wid}),
    );
    assert_eq!(s["summary"]["done"], 1, "{s}");
    assert_eq!(s["summary"]["counts"]["review"], 1, "{s}");
    run(&mut h, "work.leave", json!({}));
    settle(&mut h);
    run(
        &mut h,
        "work.open",
        json!({"server": url, "project": project, "slide": ids[1]}),
    );
    settle(&mut h);
    settle(&mut h);
    assert!(h.query_by_label("Done by alice").is_some());
    // Measured again with other numbers, the answer goes stale: the QC
    // check says so and My work lists it again.
    pollster::block_on(owner.set_metadata(
        &project,
        std::slice::from_ref(&ids[1]),
        "qc",
        &[("QC tissue mm2".to_owned(), "0.5".to_owned())],
    ))
    .unwrap();
    let t = run(
        &mut h,
        "workflow.tasks",
        json!({"server": url, "project": project}),
    );
    assert_eq!(t["tasks"][0]["state"], "stale", "{t}");
    settle(&mut h);
    assert!(
        h.query_by_label("Measured again since alice answered: check it again.")
            .is_some()
    );
    h.get_by_label("Save").click();
    settle(&mut h);
    assert!(h.query_by_label("Done by alice").is_some());
    // Agents may read the task but not answer it.
    let t = run(
        &mut h,
        "workflow.tasks",
        json!({"server": url, "project": project}),
    );
    assert_eq!(t["tasks"][0]["answers"]["verdict"], "rescan", "{t}");
    let e = h
        .state_mut()
        .invoke(
            "workflow.answer",
            &json!({"server": url, "project": project, "workflow": wid, "slide": ids[0], "step": "review", "answers": {"verdict": "accept"}}),
            Source::Agent,
        )
        .unwrap_err();
    assert!(e.contains("a person"), "{e}");
    // The tissue outline is on the slide.
    let ann = pollster::block_on(owner.load_annotations(&project, &ids[1])).unwrap();
    assert!(ann.features.to_string().contains("\"Tissue\""));
}
