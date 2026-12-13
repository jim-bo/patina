//! Reader studies in the real app: a reader signs in, opens a blinded
//! study from a server running in-process, reads cases through the study
//! panel's commands (typed answers, a drawn region), and in a second-read
//! arm sees the AI output only after locking their first answers. See
//! `tests/ui.rs` for how the harness works.

mod common;

use std::sync::Arc;

use egui_kittest::Harness;
use egui_kittest::SnapshotOptions;
use patina_app::{Source, StartOptions, ViewerApp};
use patina_core::project::{NewSlide, ProjectStore};
use patina_core::study::{AiModel, Arm, Case, Mode, Question, QuestionKind, Study};
use patina_core::{GroupRole, PermissionLevel};
use patina_remote::{ConnectOptions, ServerStore};
use patina_server::{Config, Server, auth};
use serde_json::{Value, json};

const SIZE: egui::Vec2 = egui::vec2(1024.0, 640.0);
const PASSWORD: &str = "a good password";

fn harness(options: StartOptions) -> Harness<'static, ViewerApp> {
    Harness::builder()
        .with_size(SIZE)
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

fn snapshot(h: &mut Harness<'_, ViewerApp>, name: &str) {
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

fn refused(h: &mut Harness<'_, ViewerApp>, id: &str, args: Value) -> String {
    match h.state_mut().invoke(id, &args, Source::Agent) {
        Ok(v) => panic!("{id} should have been refused, got {v}"),
        Err(e) => e,
    }
}

fn region(x: f64) -> Value {
    json!({"type": "FeatureCollection", "features": [{"type": "Feature",
        "geometry": {"type": "Polygon", "coordinates": [[[x, 200.0], [x + 600.0, 200.0], [x + 600.0, 700.0], [x, 700.0], [x, 200.0]]]},
        "properties": {"objectType": "annotation"}}]})
}

#[test]
fn reader_reads_a_blinded_study_in_the_app() {
    let data = tempfile::tempdir().unwrap();
    let server = Arc::new(
        Server::new(Config {
            data_dir: data.path().to_path_buf(),
            name: "Lab server".into(),
            ..Config::default()
        })
        .unwrap(),
    );
    let hash = auth::hash_password(PASSWORD).unwrap();
    let g = server
        .db
        .create_group("lab", "", PermissionLevel::Private)
        .unwrap();
    let alice = server
        .db
        .create_user("alice", "alice", Some(&hash), false)
        .unwrap();
    server
        .db
        .set_member(g.id, alice.id, GroupRole::Member)
        .unwrap();
    server
        .db
        .create_user("bob", "bob", Some(&hash), false)
        .unwrap();
    let server = patina_server::spawn(server).unwrap();
    let alice =
        ServerStore::login(&server.url, "alice", PASSWORD, &ConnectOptions::default()).unwrap();
    let p = alice
        .create_project("Panel", "", Some("lab"))
        .unwrap()
        .info
        .id;
    let mut cases = Vec::new();
    for i in 0..2 {
        let s = pollster::block_on(alice.add_slide(
            &p,
            NewSlide {
                name: format!("MRN-{i}.svs"),
                uri: "patina:demo".into(),
                ..Default::default()
            },
        ))
        .unwrap();
        cases.push(Case {
            id: String::new(),
            slide: s,
            region: Some([100.0, 100.0, 2000.0, 1500.0]),
            training: false,
            seeded_ai_error: false,
        });
    }
    let study = alice
        .create_study(
            &p,
            &Study {
                title: "Tumour grading".into(),
                protocol: "Grade the tumour and outline it.".into(),
                readers: vec!["bob".into()],
                arms: vec![Arm {
                    id: "second".into(),
                    name: "AI second read".into(),
                    mode: Mode::SecondRead,
                }],
                cases,
                form: vec![
                    Question {
                        id: "grade".into(),
                        label: "Grade".into(),
                        kind: QuestionKind::Ordinal {
                            levels: vec!["1".into(), "2".into(), "3".into()],
                        },
                        required: true,
                        help: "Nottingham grade".into(),
                    },
                    Question {
                        id: "til".into(),
                        label: "Stromal TILs".into(),
                        kind: QuestionKind::Percentage { marker: None },
                        required: false,
                        help: String::new(),
                    },
                    Question {
                        id: "tumour".into(),
                        label: "Tumour".into(),
                        kind: QuestionKind::Region {
                            class: Some("Tumor".into()),
                        },
                        required: false,
                        help: String::new(),
                    },
                ],
                ai: Some(AiModel {
                    model: "grader".into(),
                    version: "1".into(),
                }),
                ..Default::default()
            },
        )
        .unwrap();
    let id = study.id.clone();
    alice
        .study_call("POST", &format!("/{id}/open"), None)
        .unwrap();
    for c in ["C001", "C002"] {
        alice
            .study_call(
                "POST",
                &format!("/{id}/ai-reads"),
                Some(json!({"case": c, "answers": {"grade": "3", "tumour": region(900.0)}})),
            )
            .unwrap();
    }

    let config = tempfile::tempdir().unwrap();
    let mut h = harness(StartOptions {
        config_dir: Some(config.path().to_path_buf()),
        ..Default::default()
    });
    settle(&mut h);
    run(
        &mut h,
        "server.sign-in",
        json!({"url": server.url, "login": "bob", "password": PASSWORD}),
    );
    let list = run(&mut h, "study.list", json!({"server": server.url}));
    assert_eq!(list[0]["title"], "Tumour grading", "{list}");
    assert_eq!(list[0]["role"], "reader");
    run(
        &mut h,
        "study.open",
        json!({"server": server.url, "study": id}),
    );
    let st = run(&mut h, "study.start", json!({}));
    settle(&mut h);
    let case = st["current"]["case"].as_str().unwrap().to_owned();
    assert_eq!(st["current"]["mode"], "second_read");
    assert_eq!(st["current"]["ai_available"], false);

    // The slide is the blinded case, pixels and all.
    let vs = h.state().state_json();
    assert_eq!(vs["slide"], case.as_str(), "{vs}");
    assert!(vs["gpu_tiles"].as_u64().unwrap() > 0, "{vs}");
    assert_eq!(vs["tile_errors"], 0, "{vs}");
    // Only the case region outline is drawn: no AI yet.
    assert_eq!(vs["annotations"], 1, "{vs}");
    assert!(refused(&mut h, "study.ai", json!({"show": true})).contains("first answers"));

    // Answer: a grade, a percentage, and a tumour outline.
    refused(
        &mut h,
        "study.answer",
        json!({"question": "grade", "value": "4"}),
    );
    run(
        &mut h,
        "study.answer",
        json!({"question": "grade", "value": "2"}),
    );
    run(
        &mut h,
        "study.answer",
        json!({"question": "til", "value": 30}),
    );
    run(
        &mut h,
        "objects.add",
        json!({"rectangle": [300, 300, 500, 400], "class": "Tumor"}),
    );
    h.run_steps(3);
    snapshot(&mut h, "study_panel");

    // Locking the first answers shows the AI's grade region.
    let out = run(&mut h, "study.submit", json!({}));
    assert_eq!(out["stage"], "first_answers_locked", "{out}");
    let st = run(&mut h, "study.state", json!({}));
    assert_eq!(st["current"]["ai_shown"], true, "{st}");
    assert_eq!(h.state().state_json()["annotations"], 3);
    run(&mut h, "study.ai", json!({"show": false}));
    assert_eq!(h.state().state_json()["annotations"], 2);
    // The reader revises after seeing the AI, and submits.
    run(
        &mut h,
        "study.answer",
        json!({"question": "grade", "value": "3"}),
    );
    assert_eq!(run(&mut h, "study.submit", json!({}))["stage"], "submitted");

    // Next case: the first one's read is on the server as the reader left it.
    let st = run(&mut h, "study.next", json!({}));
    settle(&mut h);
    assert_ne!(st["current"]["case"], case.as_str());
    assert_eq!(st["done"], 1);
    let read = ServerStore::login(&server.url, "bob", PASSWORD, &ConnectOptions::default())
        .unwrap()
        .study_read(&id, "second", &case)
        .unwrap();
    assert_eq!(read.answers["grade"], "3");
    assert_eq!(read.first_answers.as_ref().unwrap()["grade"], "2");
    assert_eq!(read.answers["til"], 30);
    let tumour = read.answers["tumour"]["features"].as_array().unwrap();
    assert_eq!(tumour.len(), 1, "only the reader's own region: {tumour:?}");
    assert!(read.events.iter().any(|e| e.kind == "ai_hidden"));
    assert!(!read.trail.is_empty() || read.seconds > 0.0);

    // The reader cannot use the coordinator's commands.
    assert!(refused(&mut h, "study.results", json!({})).contains("coordinator"));
    run(&mut h, "study.close", json!({}));
    assert_eq!(run(&mut h, "study.state", json!({})), Value::Null);
}
