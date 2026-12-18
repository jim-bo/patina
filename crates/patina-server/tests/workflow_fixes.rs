//! PHI review fixes from the 2026-12-16 TCGA run (bug log 40 and 41):
//! asking the server to run a step it does not run says where that step is
//! done, and a slide checked under older PHI rules is checked again before
//! anyone reviews it, keeping the answers given so far.

use std::sync::Arc;

use patina_core::project::ProjectStore as _;
use patina_core::{GroupRole, PermissionLevel};
use patina_remote::{ConnectOptions, ServerStore};
use patina_server::{Config, Server, auth};
use serde_json::{Value, json};

const PASSWORD: &str = "a good password";

struct T {
    url: String,
    _server: Arc<Server>,
    _dir: tempfile::TempDir,
    _rt: tokio::runtime::Runtime,
}

fn start(cfg: impl FnOnce(&std::path::Path) -> Config) -> T {
    let dir = tempfile::tempdir().unwrap();
    let server = Arc::new(Server::new(cfg(dir.path())).unwrap());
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
    T {
        url: format!("http://{addr}"),
        _server: server,
        _dir: dir,
        _rt: rt,
    }
}

fn call(t: &T, token: &str, name: &str, args: Value) -> Value {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .build()
        .into();
    let body = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": args}});
    let req = ureq::http::Request::builder()
        .method("POST")
        .uri(format!("{}/mcp", t.url))
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json")
        .body(body.to_string())
        .unwrap();
    let mut resp = agent.run(req).unwrap();
    let bytes = resp.body_mut().read_to_vec().unwrap();
    let v: Value = serde_json::from_slice(&bytes).unwrap();
    v["result"].clone()
}

fn ok(r: &Value) -> &Value {
    assert!(r["isError"].is_null(), "{r}");
    &r["structuredContent"]
}

fn post(t: &T, token: &str, path: &str, body: Value) -> (u16, Value) {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .build()
        .into();
    let req = ureq::http::Request::builder()
        .method("POST")
        .uri(format!("{}{path}", t.url))
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json")
        .body(body.to_string())
        .unwrap();
    let mut resp = agent.run(req).unwrap();
    let bytes = resp.body_mut().read_to_vec().unwrap();
    (
        resp.status().as_u16(),
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

/// A PHI review on two synthetic slides (cases A and B), alice its only
/// reviewer: the server, alice's store and token, the project, the
/// workflow and the slide ids.
fn setup(files: &std::path::Path) -> (T, ServerStore, String, String, Vec<String>) {
    let a = files.join("a.svs");
    let b = files.join("b.svs");
    patina_phi::synth::tissue_slide(&a, 256, 60.0, true, 8.0).unwrap();
    patina_phi::synth::tissue_slide(&b, 256, 60.0, true, 8.0).unwrap();
    let roots = vec![files.to_path_buf()];
    let t = start(move |d| Config {
        data_dir: d.to_path_buf(),
        name: "Test".into(),
        slide_roots: roots,
        phi: patina_server::phi::PhiConfig {
            check_on_add: false,
            ..Default::default()
        },
        ..Config::default()
    });
    let opts = ConnectOptions::default();
    let admin = ServerStore::login(&t.url, "admin", PASSWORD, &opts).unwrap();
    admin.create_user("alice", PASSWORD, false).unwrap();
    let g = admin
        .create_group("lab", PermissionLevel::ReadAnnotate)
        .unwrap();
    admin.set_member(g.id, "alice", GroupRole::Member).unwrap();
    let alice = ServerStore::login(&t.url, "alice", PASSWORD, &opts).unwrap();
    let at = alice.token().to_owned();
    let p = ok(&call(
        &t,
        &at,
        "create_project",
        json!({"name": "TCGA-CHOL", "group": "lab"}),
    ))["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let entries = json!([
        {"path": a.to_string_lossy(), "case": "A"},
        {"path": b.to_string_lossy(), "case": "B"},
    ]);
    let r = call(
        &t,
        &at,
        "register_slides",
        json!({"project": p, "slides": entries}),
    );
    let ids: Vec<String> = ok(&r)["slides"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["id"].as_str().unwrap().to_owned())
        .collect();
    let w = ok(&call(
        &t,
        &at,
        "create_workflow",
        json!({"project": p, "name": "PHI review", "reviewers": ["alice"], "distribute": true}),
    ))
    .clone();
    let wid = w["id"].as_str().unwrap().to_owned();
    (t, alice, p, wid, ids)
}

#[test]
fn a_step_the_server_does_not_run_says_where_it_runs() {
    let files = tempfile::tempdir().unwrap();
    let (t, alice, p, wid, _) = setup(files.path());
    let at = alice.token();

    // Over MCP: an error naming where the copy is made, not an empty run.
    let r = call(
        &t,
        at,
        "run_workflow_steps",
        json!({"project": p, "workflow": wid, "step": "copy"}),
    );
    assert_eq!(r["isError"], true, "{r}");
    let text = r["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("not run in bulk"), "{text}");
    assert!(text.contains("Make de-identified copy"), "{text}");
    assert!(text.contains("review.make-copy"), "{text}");
    assert!(text.contains("phi.check"), "{text}");

    // Over HTTP: a 400 with the same reason.
    let (status, body) = post(
        &t,
        at,
        &format!("/api/v1/projects/{p}/workflows/{wid}/run"),
        json!({"step": "copy"}),
    );
    assert_eq!(status, 400, "{body}");
    assert!(body.to_string().contains("not run in bulk"), "{body}");

    // The steps the server runs still run.
    let r = ok(&call(
        &t,
        at,
        "run_workflow_steps",
        json!({"project": p, "workflow": wid, "step": "check"}),
    ))
    .clone();
    assert_eq!(r["slides"], 2, "{r}");
}

/// Each slide's state in the PHI review's steps (check, decide, copy).
fn states(t: &T, token: &str, p: &str, wid: &str, case: &str) -> Vec<String> {
    let s = ok(&call(
        t,
        token,
        "workflow_status",
        json!({"project": p, "workflow": wid}),
    ))
    .clone();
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
fn a_check_under_older_rules_runs_again_and_keeps_the_answers() {
    let files = tempfile::tempdir().unwrap();
    let (t, alice, p, wid, ids) = setup(files.path());
    let at = alice.token().to_owned();
    let now = patina_phi::Rules::default_rules().version;
    let report = |rules: &str| {
        json!({
            "schema": 1, "status": "flagged", "checked_at": "2026-12-14T10:00:00Z",
            "format": "svs", "rules_version": rules, "engines": {},
            "file": {"size": 0}, "counts": {},
            "findings": [{"location": "image/label/text[0]", "kind": "label-text", "severity": "medium", "excerpt": "J. S****"}],
        })
        .to_string()
    };
    // A was checked under the rules of 2026-12-13 and half answered; B
    // under today's.
    for (id, rules) in [(&ids[0], "2026-12-13.2"), (&ids[1], now.as_str())] {
        pollster::block_on(alice.set_metadata(
            &p,
            std::slice::from_ref(id),
            "phi",
            &[
                ("PHI check".to_owned(), "flagged".to_owned()),
                ("PHI findings".to_owned(), "1".to_owned()),
                ("PHI rules".to_owned(), rules.to_owned()),
                ("PHI report".to_owned(), report(rules)),
            ],
        ))
        .unwrap();
    }
    let answers = r#"{"field:tiff/ifd[0]/tag 305":"keep"}"#;
    pollster::block_on(alice.set_metadata(
        &p,
        std::slice::from_ref(&ids[0]),
        "review",
        &[("review.items".to_owned(), answers.to_owned())],
    ))
    .unwrap();

    // A's check is stale and it waits for it; B goes to review.
    assert_eq!(
        states(&t, &at, &p, &wid, "A"),
        ["stale", "running", "waiting"]
    );
    assert_eq!(states(&t, &at, &p, &wid, "B")[..2], ["done", "ready"]);
    let mine = alice.my_work().unwrap();
    let stage = |case: &str| {
        mine.items
            .iter()
            .find(|i| i.case.case == case)
            .map(|i| i.case.stage)
            .unwrap()
    };
    assert_eq!(stage("A"), patina_core::work::Stage::Check);
    assert_eq!(stage("B"), patina_core::work::Stage::Review);
    // The server says which rules it checks under, so a desktop app of
    // another version judges its slides by those.
    let rules = alice.phi_rules().expect("the server says its PHI rules");
    assert_eq!(rules.rules, now);
    // A stale check can't be signed off over the API either.
    let (code, body) = post(
        &t,
        &at,
        &format!("/api/v1/projects/{p}/review/sign-off"),
        json!({"slide": ids[0]}),
    );
    assert_eq!(code, 400, "{body}");
    assert!(body.to_string().contains("check it again"), "{body}");

    // Running the check step (naming the slide) checks A again.
    let r = ok(&call(
        &t,
        &at,
        "run_workflow_steps",
        json!({"project": p, "workflow": wid, "step": "check", "slides": [ids[0]]}),
    ))
    .clone();
    assert_eq!(r["slides"], 1, "{r}");
    let job = r["jobs"][0]["id"].as_str().unwrap().to_owned();
    let mut state = Value::Null;
    for _ in 0..3000 {
        state = ok(&call(&t, &at, "job_status", json!({"job": job}))).clone();
        if state["state"] == "done" || state["state"] == "failed" {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(state["state"], "done", "{state}");
    let s = states(&t, &at, &p, &wid, "A");
    assert_eq!(s[0], "done", "{s:?}");
    assert_ne!(s[1], "waiting", "{s:?}");
    // The rules it ran under now are today's, and the answers are kept.
    let slide = pollster::block_on(alice.get_slide(&p, &ids[0])).unwrap();
    let pair = |src: &str, key: &str| {
        slide
            .metadata
            .iter()
            .find(|kv| kv.source == src && kv.key == key)
            .map(|kv| kv.value.clone())
    };
    assert_eq!(pair("phi", "PHI rules").as_deref(), Some(now.as_str()));
    assert_eq!(pair("review", "review.items").as_deref(), Some(answers));
}
