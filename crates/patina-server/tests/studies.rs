//! Phase 6 reader studies end to end: a real server on a local port,
//! driven through `patina-remote`'s `ServerStore`.
//!
//! `blinded_study_gate` follows the Phase 6 gate at small scale: three
//! readers and an AI model read multiplex cases in an unaided and a
//! second-read arm, readers cannot reach each other's answers, the slide
//! names or the project, and the locked study's results and exports agree.

use std::sync::Arc;

use patina_core::multiplex::{Gating, MarkerGate};
use patina_core::project::{NewSlide, ProjectStore};
use patina_core::study::{AiModel, Arm, Case, Mode, Question, QuestionKind, Study};
use patina_core::{Detection, Detections, GroupRole, PatinaError, PermissionLevel, TileKey};
use patina_remote::{ConnectOptions, ServerStore};
use patina_server::{Config, Server, auth};
use serde_json::{Value, json};

macro_rules! b {
    ($e:expr) => {
        pollster::block_on($e)
    };
}

struct TestServer {
    url: String,
    _server: Arc<Server>,
    _dir: tempfile::TempDir,
    _rt: tokio::runtime::Runtime,
}

const PASSWORD: &str = "a good password";

fn start() -> TestServer {
    let dir = tempfile::tempdir().unwrap();
    let server = Arc::new(
        Server::new(Config {
            data_dir: dir.path().to_path_buf(),
            name: "Test".into(),
            ..Config::default()
        })
        .unwrap(),
    );
    let hash = auth::hash_password(PASSWORD).unwrap();
    server
        .db
        .create_user("admin", "Admin", Some(&hash), true)
        .unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let listener = rt
        .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
        .unwrap();
    let addr = listener.local_addr().unwrap();
    let app = patina_server::app(server.clone());
    rt.spawn(async move { axum::serve(listener, app).await.unwrap() });
    TestServer {
        url: format!("http://{addr}"),
        _server: server,
        _dir: dir,
        _rt: rt,
    }
}

fn login(t: &TestServer, user: &str) -> ServerStore {
    ServerStore::login(&t.url, user, PASSWORD, &ConnectOptions::default()).unwrap()
}

#[track_caller]
fn forbidden<T: std::fmt::Debug>(r: patina_core::Result<T>) -> String {
    match r {
        Err(PatinaError::Forbidden(m)) => m,
        other => panic!("expected forbidden, got {other:?}"),
    }
}

#[track_caller]
fn not_found<T: std::fmt::Debug>(r: patina_core::Result<T>) {
    match r {
        Err(PatinaError::NotFound(_)) => {}
        other => panic!("expected not found, got {other:?}"),
    }
}

fn square(x: f32, y: f32) -> Vec<[f32; 2]> {
    vec![[x, y], [x + 20.0, y], [x + 20.0, y + 20.0], [x, y + 20.0]]
}

/// Ten cells in a row with CD3 values 0, 10, ..., 90, gated at 50.
fn detections() -> Detections {
    let mut d = Detections::new();
    let rows = (0..10)
        .map(|i| {
            let x = 100.0 + 40.0 * i as f32;
            (
                Detection {
                    nucleus: square(x + 5.0, 105.0)[..]
                        .iter()
                        .map(|p| [p[0], p[1]])
                        .take(4)
                        .collect(),
                    cell: square(x, 100.0),
                    ..Default::default()
                },
                vec![10.0 * i as f32],
            )
        })
        .collect();
    d.append(&["Cell: CD3 mean".to_owned()], rows);
    d.gating = Some(Gating {
        markers: vec![MarkerGate {
            marker: "CD3".into(),
            measurement: "Cell: CD3 mean".into(),
            threshold: 50.0,
        }],
        ..Default::default()
    });
    d
}

/// A reader's cells: the same squares, with their own CD3 calls.
fn cells(calls: &[bool]) -> Value {
    let f: Vec<Value> = calls
        .iter()
        .enumerate()
        .map(|(i, pos)| {
            let x = 100.0 + 40.0 * i as f64;
            json!({"type": "Feature", "id": format!("r{i}"),
                "geometry": {"type": "Polygon", "coordinates": [[[x, 100.0], [x + 20.0, 100.0], [x + 20.0, 120.0], [x, 120.0], [x, 100.0]]]},
                "properties": {"calls": {"CD3": pos}}})
        })
        .collect();
    json!({"type": "FeatureCollection", "features": f})
}

fn region(x: f64) -> Value {
    json!({"type": "FeatureCollection", "features": [{"type": "Feature",
        "geometry": {"type": "Polygon", "coordinates": [[[x, 0.0], [x + 500.0, 0.0], [x + 500.0, 300.0], [x, 300.0], [x, 0.0]]]},
        "properties": {}}]})
}

#[test]
fn blinded_study_gate() {
    let t = start();
    let admin = login(&t, "admin");
    for u in ["alice", "bob", "cy", "dee", "eve"] {
        admin.create_user(u, PASSWORD, false).unwrap();
    }
    // alice's lab is private: the readers are not in it and get no project
    // access at all.
    let g = admin.create_group("lab", PermissionLevel::Private).unwrap();
    admin.set_member(g.id, "alice", GroupRole::Member).unwrap();
    let alice = login(&t, "alice");
    let p = alice
        .create_project("Multiplex panel", "", Some("lab"))
        .unwrap()
        .info
        .id;
    let mut slides = Vec::new();
    for i in 0..4 {
        let s = b!(alice.add_slide(
            &p,
            NewSlide {
                name: format!("PATIENT-{i}-secret.ome.tiff"),
                uri: "patina:demo-multiplex".into(),
                ..Default::default()
            },
        ))
        .unwrap();
        b!(alice.save_detections(&p, &s, Some(detections().encode()))).unwrap();
        slides.push(s);
    }

    let mut cases: Vec<Case> = slides
        .iter()
        .map(|s| Case {
            id: String::new(),
            slide: s.clone(),
            region: None,
            training: false,
            seeded_ai_error: false,
        })
        .collect();
    cases[3].seeded_ai_error = true;
    let draft = Study {
        title: "CD3 positivity".into(),
        protocol: "Call CD3 per cell; outline the tumour.".into(),
        readers: vec!["bob".into(), "cy".into(), "dee".into()],
        arms: vec![
            Arm {
                id: "unaided".into(),
                name: String::new(),
                mode: Mode::Unaided,
            },
            Arm {
                id: "second".into(),
                name: String::new(),
                mode: Mode::SecondRead,
            },
            Arm {
                id: "ai".into(),
                name: String::new(),
                mode: Mode::AiReader,
            },
        ],
        cases,
        form: vec![
            Question {
                id: "grade".into(),
                label: "CD3 grade".into(),
                kind: QuestionKind::Ordinal {
                    levels: vec!["low".into(), "mid".into(), "high".into()],
                },
                required: true,
                help: String::new(),
            },
            Question {
                id: "pct".into(),
                label: "CD3 %".into(),
                kind: QuestionKind::Percentage {
                    marker: Some("CD3".into()),
                },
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
            Question {
                id: "cells".into(),
                label: "Cells".into(),
                kind: QuestionKind::Cells {
                    markers: vec!["CD3".into()],
                },
                required: false,
                help: String::new(),
            },
        ],
        ai: Some(AiModel {
            model: "stardist-fluo".into(),
            version: "0.9".into(),
        }),
        ..Default::default()
    };
    let bob = login(&t, "bob");
    // bob cannot see the project, so he cannot make a study in it.
    not_found(bob.create_study(&p, &draft).map(|_| ()));
    let s = alice.create_study(&p, &draft).unwrap();
    let id = s.id.clone();
    assert_eq!(s.cases[0].id, "C001");
    // A draft is invisible to readers.
    not_found(bob.study(&id));
    alice
        .study_call("POST", &format!("/{id}/open"), None)
        .unwrap();
    alice
        .study_call("POST", &format!("/{id}/ai-reads/from-detections"), None)
        .unwrap();
    // The seeded case gets a deliberately wrong AI read: every cell positive.
    alice
        .study_call(
            "POST",
            &format!("/{id}/ai-reads"),
            Some(json!({"case": "C004", "seeded": true, "answers": {"grade": "high", "cells": cells(&[true; 10])}})),
        )
        .unwrap();

    // ---- readers see the blinded study, not the project ----
    let view = bob.study(&id).unwrap();
    let text = view.to_string();
    assert_eq!(view["role"], "reader");
    for secret in [
        "PATIENT",
        "\"slide\"",
        &s.design.seed,
        "seeded",
        // Logins as JSON strings: random ids can contain "cy" or "bob".
        "\"bob\"",
        "\"cy\"",
    ] {
        assert!(!text.contains(secret), "reader view leaks {secret}: {text}");
    }
    assert_eq!(b!(bob.list_projects()).unwrap().len(), 0);
    not_found(b!(bob.list_slides(&p)));
    let src = bob.open_study_case(&id, "C001").unwrap();
    assert_eq!(src.info().name, "C001");
    assert!(src.info().associated.iter().all(|a| a == "thumbnail"));
    b!(src.tile(TileKey::new(0, 0, 0))).unwrap();
    not_found(
        bob.open_slide(&format!(
            "{}/api/v1/projects/{p}/slides/{}",
            t.url, slides[0]
        ))
        .map(|_| ()),
    );
    // eve is not a reader: the study does not exist for her.
    not_found(login(&t, "eve").study(&id));

    // ---- reading ----
    let wl = bob.study_worklist(&id).unwrap();
    assert_eq!(wl["total"], 8);
    assert_eq!(
        login(&t, "cy").study_worklist(&id).unwrap()["items"][0]["arm"],
        "second",
        "crossover"
    );

    let grades = |r: &str| -> [&str; 4] {
        match r {
            "bob" => ["low", "mid", "high", "high"],
            "cy" => ["low", "mid", "high", "mid"],
            _ => ["low", "high", "high", "low"],
        }
    };
    for r in ["bob", "cy", "dee"] {
        let st = login(&t, r);
        for (ci, case) in ["C001", "C002", "C003", "C004"].iter().enumerate() {
            // Unaided: no AI output, ever.
            assert!(forbidden(st.study_ai(&id, "unaided", case)).contains("without AI"));
            let calls: Vec<bool> = (0..10)
                .map(|i| i >= 5 + usize::from(r == "dee" && ci == 1))
                .collect();
            let body = json!({
                "answers": {"grade": grades(r)[ci], "tumour": region(if r == "cy" { 50.0 } else { 0.0 }), "cells": cells(&calls)},
                "seconds": 12.0, "submit": true,
                "trail": [{"t": 0.0, "x": 0.0, "y": 0.0, "w": 1000.0, "h": 800.0}],
            });
            let out = st.save_study_read(&id, "unaided", case, body).unwrap();
            assert_eq!(out["stage"], "submitted");
            // Second read: AI hidden until the first answers are locked.
            assert!(forbidden(st.study_ai(&id, "second", case)).contains("first answers"));
            let first = json!({"answers": {"grade": grades(r)[ci], "cells": cells(&calls)}, "submit": true});
            let out = st.save_study_read(&id, "second", case, first).unwrap();
            assert_eq!(out["stage"], "first_answers_locked");
            let ai = st.study_ai(&id, "second", case).unwrap();
            assert_eq!(ai["model"], "stardist-fluo");
            assert!(!ai.to_string().contains("seeded"));
            // On the seeded case the AI says every cell is CD3+; bob follows it.
            let n_ai = ai["answers"]["cells"]["features"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|f| f["properties"]["calls"]["CD3"] == true)
                .count();
            assert_eq!(n_ai, if *case == "C004" { 10 } else { 5 });
            let grade = if r == "bob" && *case == "C004" {
                "high"
            } else {
                ["low", "mid", "high", "mid"][ci]
            };
            let fin = json!({"answers": {"grade": grade, "cells": cells(&calls)}, "submit": true});
            assert_eq!(
                st.save_study_read(&id, "second", case, fin).unwrap()["stage"],
                "submitted"
            );
        }
    }
    // Readers get only their own read back; there is no route to another's.
    let mine = bob.study_read(&id, "unaided", "C002").unwrap();
    assert_eq!(mine.reader, "bob");
    assert_eq!(
        mine.answers["pct"],
        json!(50.0),
        "derived from the cell calls"
    );
    for path in ["/progress", "/results", "/export/reads.csv"] {
        forbidden(bob.study_call("GET", &format!("/{id}{path}"), None));
    }
    // A change after submission is a new revision.
    let out = bob
        .save_study_read(
            &id,
            "unaided",
            "C001",
            json!({"answers": {"grade": "mid", "cells": cells(&[false; 10])}}),
        )
        .unwrap();
    assert_eq!(out["stage"], "revised");
    assert_eq!(out["revision"], 1);

    // ---- the coordinator is blind until the study is locked ----
    let prog = alice
        .study_call("GET", &format!("/{id}/progress"), None)
        .unwrap();
    assert_eq!(prog["readers"][0]["submitted"], 4);
    assert!(!prog.to_string().contains("\"grade\""));
    assert!(
        forbidden(alice.study_call("GET", &format!("/{id}/results"), None)).contains("blinded")
    );
    for (ci, g) in ["low", "mid", "high", "mid"].iter().enumerate() {
        alice
            .study_call(
                "PUT",
                &format!("/{id}/reference/C00{}", ci + 1),
                Some(json!({"answers": {"grade": g}})),
            )
            .unwrap();
    }
    alice.lock_study(&id).unwrap();
    assert!(
        forbidden(bob.save_study_read(&id, "unaided", "C001", json!({"answers": {}})))
            .contains("locked")
    );

    let r = alice
        .study_call("GET", &format!("/{id}/results?reps=200"), None)
        .unwrap();
    let grade = &r["questions"][0];
    let unaided = &grade["arms"][0];
    assert_eq!(unaided["arm"], "unaided");
    assert_eq!(unaided["readers"], json!(["bob", "cy", "dee"]));
    assert_eq!(unaided["pairwise"].as_array().unwrap().len(), 3);
    let second = &grade["arms"][1];
    assert_eq!(
        second["revisions"]["changed"], 2,
        "dee revised two cases: {second:#}"
    );
    assert_eq!(second["revisions"]["closer_to_reference"], 2);
    assert_eq!(second["seeded_errors"]["seeded_cases"]["reads"], 3);
    assert_eq!(
        second["seeded_errors"]["seeded_cases"]["agreed_with_ai"], 1,
        "bob followed the wrong AI"
    );
    assert!(grade["assisted_vs_unaided"][0]["difference"].is_number());
    let cells_q = &r["questions"][3]["arms"][0];
    assert_eq!(cells_q["pairwise"][0]["f1"], json!(1.0));
    assert!(cells_q["vs_ai"][0]["markers"][0]["kappa"].is_number());
    assert!(
        r["questions"][2]["arms"][0]["pairwise"][0]["dice"]
            .as_f64()
            .unwrap()
            < 1.0
    );

    // The CSV export reproduces the pairwise kappa.
    let csv = alice.study_export(&id, "reads.csv", "").unwrap();
    let pick = |reader: &str| -> Vec<String> {
        let mut rows: Vec<(String, String)> = csv
            .lines()
            .filter(|l| {
                l.starts_with(&format!("{id},{reader},human,unaided,")) && l.contains(",grade,")
            })
            .map(|l| {
                let f: Vec<&str> = l.split(',').collect();
                (f[5].to_owned(), f[10].to_owned())
            })
            .collect();
        rows.sort();
        rows.into_iter().map(|r| r.1).collect()
    };
    let (a, c) = (pick("bob"), pick("cy"));
    assert_eq!(a.len(), 4);
    let lv = |s: &str| ["low", "mid", "high"].iter().position(|x| *x == s).unwrap();
    let pairs: Vec<(usize, usize)> = a.iter().zip(&c).map(|(x, y)| (lv(x), lv(y))).collect();
    let k = patina_stats::weighted_kappa(&pairs, 3, patina_stats::Weights::None).unwrap();
    let bob_cy = unaided["pairwise"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["a"] == "bob" && p["b"] == "cy")
        .unwrap();
    assert!((bob_cy["kappa"].as_f64().unwrap() - k).abs() < 1e-6);

    let m = alice
        .study_export(&id, "imrmc.txt", "question=grade&positive=high")
        .unwrap();
    assert!(m.contains("BEGIN DATA:\n-1, C001, 0, 0\n"), "{m}");
    assert!(m.contains("bob, C003, unaided, 2"));
    let geo: Value =
        serde_json::from_str(&alice.study_export(&id, "shapes.geojson", "").unwrap()).unwrap();
    assert!(geo["features"].as_array().unwrap().len() > 10);
    let audit: Value =
        serde_json::from_str(&alice.study_export(&id, "audit.json", "").unwrap()).unwrap();
    let actions: Vec<&str> = audit
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e["action"].as_str())
        .collect();
    for a in [
        "study_open",
        "study_read_submitted",
        "study_read_first_answers_locked",
        "study_ai_shown",
        "study_read_revised",
        "study_lock",
    ] {
        assert!(actions.contains(&a), "audit lacks {a}: {actions:?}");
    }
}
