//! Review workflows on a server: an agent sets one up over MCP and hands
//! the cases out; each reviewer's My work lists their cases with progress
//! read from the slides' own PHI check and sign-off pairs.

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
    patina_server::wait(server.db.create_user("admin", "Admin", Some(&hash), true)).unwrap();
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

fn mcp(t: &T, token: &str, body: Value) -> Value {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .build()
        .into();
    let req = ureq::http::Request::builder()
        .method("POST")
        .uri(format!("{}/mcp", t.url))
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json")
        .body(body.to_string())
        .unwrap();
    let mut resp = agent.run(req).unwrap();
    let bytes = resp.body_mut().read_to_vec().unwrap();
    assert_eq!(
        resp.status().as_u16(),
        200,
        "{}",
        String::from_utf8_lossy(&bytes)
    );
    serde_json::from_slice(&bytes).unwrap()
}

fn call(t: &T, token: &str, name: &str, args: Value) -> Value {
    mcp(
        t,
        token,
        json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": args}}),
    )["result"]
        .clone()
}

fn ok(r: &Value) -> &Value {
    assert!(r["isError"].is_null(), "{r}");
    &r["structuredContent"]
}

/// A one-level, one-channel OME-Zarr slide at `dir/name`.
fn tiny_zarr(dir: &std::path::Path, name: &str) -> String {
    let root = dir.join(name);
    let write = |rel: &str, bytes: &[u8]| {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, bytes).unwrap();
    };
    let attrs = json!({ "multiscales": [{
        "version": "0.4",
        "axes": [{"name": "c", "type": "channel"}, {"name": "y", "type": "space"}, {"name": "x", "type": "space"}],
        "datasets": [{"path": "0", "coordinateTransformations": [{"type": "scale", "scale": [1.0, 0.5, 0.5]}]}]
    }]});
    write(".zattrs", attrs.to_string().as_bytes());
    let zarray = json!({
        "zarr_format": 2, "shape": [1, 48, 64], "chunks": [1, 48, 64],
        "dtype": "|u1", "compressor": null, "fill_value": 0,
        "order": "C", "filters": null, "dimension_separator": "/"
    });
    write("0/.zarray", zarray.to_string().as_bytes());
    let pixels: Vec<u8> = (0..48 * 64).map(|i| (i % 251) as u8).collect();
    write("0/0/0/0", &pixels);
    root.to_string_lossy().into_owned()
}

#[test]
fn an_agent_sets_up_a_workflow_and_reviewers_see_their_cases() {
    // Library-only templates are offered here only with the experimental switch.
    patina_core::workflow::set_experimental(true);
    use patina_core::project::ProjectStore as _;
    let files = tempfile::tempdir().unwrap();
    let root = files.path().to_path_buf();
    let paths: Vec<String> = ["A1", "A2", "B1", "C1"]
        .iter()
        .map(|n| tiny_zarr(&root, &format!("{n}.ome.zarr")))
        .collect();
    let roots = vec![root.clone()];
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
    for u in ["alice", "bob", "carol"] {
        admin.create_user(u, PASSWORD, false).unwrap();
    }
    let g = admin
        .create_group("lab", PermissionLevel::ReadAnnotate)
        .unwrap();
    admin.set_member(g.id, "alice", GroupRole::Member).unwrap();
    admin.set_member(g.id, "bob", GroupRole::Member).unwrap();
    let alice = ServerStore::login(&t.url, "alice", PASSWORD, &opts).unwrap();
    let bob = ServerStore::login(&t.url, "bob", PASSWORD, &opts).unwrap();
    let at = alice.token();
    let p = ok(&call(
        &t,
        at,
        "create_project",
        json!({"name": "PHI study", "group": "lab"}),
    ))["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let cases = ["A", "A", "B", "C"];
    let entries: Vec<Value> = paths
        .iter()
        .zip(cases)
        .map(|(p, c)| json!({"path": p, "case": c}))
        .collect();
    let r = call(
        &t,
        at,
        "register_slides",
        json!({"project": p, "slides": entries}),
    );
    let ids: Vec<String> = ok(&r)["slides"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["id"].as_str().unwrap().to_owned())
        .collect();

    // Carol is not in the project's group, so she cannot review it.
    let e = call(
        &t,
        at,
        "create_workflow",
        json!({"project": p, "name": "PHI review", "reviewers": ["carol"]}),
    );
    assert_eq!(e["isError"], true, "{e}");
    assert!(
        e["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("carol may not annotate"),
        "{e}"
    );
    // Bob can see the project but may not organise it.
    let e = call(
        &t,
        bob.token(),
        "create_workflow",
        json!({"project": p, "name": "Mine", "reviewers": ["bob"]}),
    );
    assert_eq!(e["isError"], true, "{e}");

    let w = ok(&call(
        &t,
        at,
        "create_workflow",
        json!({
            "project": p, "name": "PHI review", "reviewers": ["alice", "bob"],
            "protocol": "Scanner serials count as identifiers.", "due": "2027-01-31",
            "distribute": true
        }),
    ))
    .clone();
    let wid = w["id"].as_str().unwrap().to_owned();
    assert_eq!(w["summary"]["cases"], 3, "{w}");
    assert_eq!(w["summary"]["unassigned"], 0, "{w}");
    // A (2 slides) to alice, then B to bob, then C to bob (1 against 2).
    let who: Vec<(String, String)> = w["case_rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            (
                r["case"].as_str().unwrap().to_owned(),
                r["assignee"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert_eq!(
        who,
        [("A", "alice"), ("B", "bob"), ("C", "bob")].map(|(a, b)| (a.to_owned(), b.to_owned()))
    );

    // Nothing checked yet: bob's cases wait for the PHI check.
    let mine = bob.my_work().unwrap();
    assert_eq!(mine.items.len(), 2);
    assert_eq!(mine.counts.waiting, 2);
    assert_eq!(
        mine.items[0].protocol,
        "Scanner serials count as identifiers."
    );

    // B1 gets a PHI report; C1 is signed off.
    pollster::block_on(alice.set_metadata(
        &p,
        std::slice::from_ref(&ids[2]),
        "phi",
        &[
            ("PHI check".to_owned(), "flagged".to_owned()),
            ("PHI findings".to_owned(), "3".to_owned()),
        ],
    ))
    .unwrap();
    let clean = json!({"checked_at": "2026-12-14T10:00:00Z", "findings": [], "regions": []});
    pollster::block_on(alice.set_metadata(
        &p,
        std::slice::from_ref(&ids[3]),
        "phi",
        &[("PHI report".to_owned(), clean.to_string())],
    ))
    .unwrap();
    pollster::block_on(alice.sign_off_phi(&p, &ids[3], None)).unwrap();
    let mine = ok(&call(&t, bob.token(), "my_work", json!({}))).clone();
    assert_eq!(mine["login"], "bob");
    assert_eq!(mine["counts"]["to_review"], 1, "{mine}");
    assert_eq!(mine["counts"]["done"], 1, "{mine}");
    assert_eq!(mine["counts"]["open_cases"], 1, "{mine}");
    let first = &mine["items"][0];
    assert_eq!(first["case"], "B");
    assert_eq!(first["stage"], "review");
    assert_eq!(first["findings"], 3);
    assert_eq!(first["next"]["id"], ids[2].as_str());
    assert_eq!(first["project_name"], "PHI study");
    assert_eq!(mine["items"][1]["stage"], "signed_off");

    // Move A to bob, then take C back.
    let r = ok(&call(
        &t,
        at,
        "assign_cases",
        json!({"project": p, "workflow": wid, "cases": ["A"], "assignee": "bob"}),
    ))
    .clone();
    assert_eq!(r["changed"], 1);
    alice
        .assign_cases(&p, &wid, &["C".to_owned()], None)
        .unwrap();
    let e = call(
        &t,
        at,
        "assign_cases",
        json!({"project": p, "workflow": wid, "cases": ["Z"], "assignee": "bob"}),
    );
    assert!(
        e["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("no case Z"),
        "{e}"
    );
    let s = ok(&call(
        &t,
        at,
        "workflow_status",
        json!({"project": p, "workflow": wid}),
    ))
    .clone();
    assert_eq!(s["summary"]["unassigned"], 1, "{s}");
    // The run follows the PHI review template; its grid has each slide's
    // state in each step.
    assert_eq!(s["template"], "phi-review", "{s}");
    assert_eq!(s["template_summary"]["runnable"], true, "{s}");
    let grid = &s["grid"];
    assert_eq!(grid["template"], "phi-review@1");
    let steps: Vec<&str> = grid["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|h| h["id"].as_str().unwrap())
        .collect();
    assert_eq!(steps, ["check", "decide", "copy"]);
    let state = |case: &str, step: usize| {
        grid["cases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["case"] == case)
            .unwrap()["slides"][0]["states"][step]
            .as_str()
            .unwrap()
            .to_owned()
    };
    assert_eq!(state("B", 0), "done", "{grid}");
    assert_eq!(state("B", 1), "ready", "{grid}");
    assert_eq!(state("C", 1), "done", "{grid}");
    // Signed off with nothing removed: no copy is needed.
    assert_eq!(state("C", 2), "skipped", "{grid}");
    assert_eq!(grid["steps"][1]["counts"]["done"], 1, "{grid}");
    let bobs = s["reviewer_rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["login"] == "bob")
        .unwrap()
        .clone();
    assert_eq!(
        (bobs["cases"].as_u64(), bobs["slides"].as_u64()),
        (Some(2), Some(3))
    );
    assert!(alice.my_work().unwrap().items.is_empty());

    // Distributing again hands C out; the list shows the workflow's totals.
    let d = alice.distribute_cases(&p, &wid).unwrap();
    assert_eq!(d["assigned"], 1, "{d}");
    let r = call(&t, at, "workflow_status", json!({"project": p}));
    assert!(r["isError"].is_null(), "{r}");
    let listed: Value = serde_json::from_str(r["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(listed[0]["id"], wid.as_str());
    let list = alice.workflows(&p, None).unwrap();
    assert_eq!(list[0]["summary"]["slides"], 4, "{list}");
    assert_eq!(list[0]["summary"]["done"], 1, "{list}");

    // Removing the project's access removes the work from My work.
    admin.remove_member(g.id, "bob").unwrap();
    assert!(bob.my_work().unwrap().items.is_empty());

    let audit = alice.audit_log(Some(&p), 50).unwrap();
    for a in ["workflow_create", "workflow_assign", "workflow_distribute"] {
        assert!(audit.iter().any(|e| e.action == a), "{a}");
    }
    let tools = mcp(
        &t,
        at,
        json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}),
    );
    let names: Vec<&str> = tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    for n in [
        "create_workflow",
        "workflow_status",
        "assign_cases",
        "distribute_cases",
        "my_work",
        "list_templates",
        "get_template",
        "check_template",
        "answer_step",
    ] {
        assert!(names.contains(&n), "{n}");
    }
}

#[test]
fn templates_are_listed_shown_and_checked() {
    // Library-only templates are offered here only with the experimental switch.
    patina_core::workflow::set_experimental(true);
    let t = start(|d| Config {
        data_dir: d.to_path_buf(),
        name: "Test".into(),
        ..Config::default()
    });
    let admin = ServerStore::login(&t.url, "admin", PASSWORD, &ConnectOptions::default()).unwrap();
    let tok = admin.token();
    let r = call(&t, tok, "list_templates", json!({}));
    assert!(r["isError"].is_null(), "{r}");
    let list: Value = serde_json::from_str(r["content"][0]["text"].as_str().unwrap()).unwrap();
    let list = list.as_array().unwrap();
    assert_eq!(list.len(), 10, "{list:?}");
    let runnable: Vec<&str> = list
        .iter()
        .filter(|t| t["runnable"] == true)
        .map(|t| t["id"].as_str().unwrap())
        .collect();
    // Every built-in template runs.
    assert_eq!(runnable.len(), 10, "{runnable:?}");

    let mif = ok(&call(
        &t,
        tok,
        "get_template",
        json!({"template": "mif-immunoprofile@1"}),
    ))
    .clone();
    assert_eq!(mif["id"], "mif-immunoprofile");
    assert!(mif["toml"].as_str().unwrap().contains("[[step]]"));
    let sign = mif["step"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == "sign-out")
        .unwrap();
    assert_eq!(sign["basis"], "sourced", "{sign}");
    let e = call(&t, tok, "get_template", json!({"template": "nope"}));
    assert_eq!(e["isError"], true, "{e}");

    // A broken template: a step needs one that is not there.
    let bad = r#"
id = "mine"
version = 1
name = "Mine"
unit = "slide"

[[step]]
id = "a"
kind = "auto"
command = "phi.check"
needs = ["zzz"]
"#;
    let c = ok(&call(&t, tok, "check_template", json!({"toml": bad}))).clone();
    assert_eq!(c["ok"], false, "{c}");
    assert!(c["problems"].to_string().contains("zzz"), "{c}");
    let good = bad.replace("needs = [\"zzz\"]\n", "");
    let c = ok(&call(&t, tok, "check_template", json!({"toml": good}))).clone();
    assert_eq!(c["ok"], true, "{c}");
    assert_eq!(c["runnable"], true, "{c}");

    // An unknown template can't start a run.
    let p = ok(&call(&t, tok, "create_project", json!({"name": "QC"})))["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let e = call(
        &t,
        tok,
        "create_workflow",
        json!({"project": p, "name": "X", "template": "no-such-template"}),
    );
    assert_eq!(e["isError"], true, "{e}");
}

fn get(t: &T, token: &str, path: &str) -> (u16, Value) {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .build()
        .into();
    let mut resp = agent
        .get(format!("{}{path}", t.url))
        .header("authorization", format!("Bearer {token}"))
        .call()
        .unwrap();
    let bytes = resp.body_mut().read_to_vec().unwrap();
    (
        resp.status().as_u16(),
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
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

#[test]
fn slide_qc_runs_gates_and_a_reviewer_decides() {
    // Library-only templates are offered here only with the experimental switch.
    patina_core::workflow::set_experimental(true);
    let files = tempfile::tempdir().unwrap();
    let root = files.path().to_path_buf();
    // 8 µm pixels: a 1.6 mm disc of tissue (8 mm²), and a speck of 0.3 mm².
    let big = root.join("big.svs");
    let small = root.join("small.svs");
    patina_phi::synth::tissue_slide(&big, 512, 200.0, true, 8.0).unwrap();
    patina_phi::synth::tissue_slide(&small, 512, 40.0, true, 8.0).unwrap();
    let roots = vec![root.clone()];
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
    let admin = ServerStore::login(&t.url, "admin", PASSWORD, &ConnectOptions::default()).unwrap();
    admin.create_user("alice", PASSWORD, false).unwrap();
    let g = admin
        .create_group("lab", PermissionLevel::ReadAnnotate)
        .unwrap();
    admin.set_member(g.id, "alice", GroupRole::Member).unwrap();
    let alice = ServerStore::login(&t.url, "alice", PASSWORD, &ConnectOptions::default()).unwrap();
    let at = alice.token();
    let p = ok(&call(
        &t,
        at,
        "create_project",
        json!({"name": "QC batch", "group": "lab"}),
    ))["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let entries = json!([
        {"path": big.to_string_lossy(), "case": "A"},
        {"path": small.to_string_lossy(), "case": "B"},
    ]);
    let r = call(
        &t,
        at,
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
        at,
        "create_workflow",
        json!({"project": p, "name": "QC", "template": "slide-qc", "reviewers": ["alice"]}),
    ))
    .clone();
    let wid = w["id"].as_str().unwrap().to_owned();
    assert_eq!(w["grid"]["template"], "slide-qc@1", "{w}");
    // Nothing calls it a PHI review.
    let listed = call(&t, at, "workflow_status", json!({ "project": p }));
    let mine = call(&t, at, "my_work", json!({}));
    for said in [&w, ok(&listed), ok(&mine)] {
        assert!(!said.to_string().contains("phi_review"), "{said}");
    }

    // An agent runs the automatic steps; one job measures both slides.
    let r = ok(&call(
        &t,
        at,
        "run_workflow_steps",
        json!({"project": p, "workflow": wid}),
    ))
    .clone();
    assert_eq!(r["slides"], 2, "{r}");
    let job = r["jobs"][0]["id"].as_str().unwrap().to_owned();
    let mut state = Value::Null;
    for _ in 0..1000 {
        state = ok(&call(&t, at, "job_status", json!({"job": job}))).clone();
        if state["state"] == "done" || state["state"] == "failed" {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(state["state"], "done", "{state}");
    let tissue = state["result"]["slides"][0]["tissue_mm2"].as_f64().unwrap();
    assert!((tissue - 8.0).abs() < 0.5, "{state}");

    let s = ok(&call(
        &t,
        at,
        "workflow_status",
        json!({"project": p, "workflow": wid}),
    ))
    .clone();
    let states = |s: &Value, case: &str| -> Vec<String> {
        s["grid"]["cases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["case"] == case)
            .unwrap()["slides"][0]["states"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x.as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(
        states(&s, "A"),
        ["done", "done", "done", "done", "ready"],
        "{s}"
    );
    assert_eq!(
        states(&s, "B"),
        ["done", "done", "failed", "done", "sent_back"],
        "{s}"
    );
    // The tissue is outlined.
    let ann = pollster::block_on(patina_core::project::ProjectStore::load_annotations(
        &alice,
        &p.clone(),
        &ids[0],
    ))
    .unwrap();
    assert!(ann.features.to_string().contains("\"Tissue\""));
    // Nothing left to run.
    let r = ok(&call(
        &t,
        at,
        "run_workflow_steps",
        json!({"project": p, "workflow": wid}),
    ))
    .clone();
    assert_eq!(r["slides"], 0, "{r}");

    // alice's My work lists both slides' QC checks, the sent-back one
    // first.
    let mine = alice.my_work().unwrap();
    let tasks: Vec<(String, String)> = mine
        .tasks
        .iter()
        .map(|t| (t.case.clone(), format!("{:?}", t.state)))
        .collect();
    assert_eq!(
        tasks,
        [
            ("B".to_owned(), "SentBack".to_owned()),
            ("A".to_owned(), "Ready".to_owned())
        ],
        "{mine:?}"
    );
    // And as cases, by the stages the run's steps put them in, so review
    // mode can work through them (N81).
    let cases: Vec<(String, String, String)> = mine
        .items
        .iter()
        .map(|i| {
            (
                i.case.case.clone(),
                i.case.stage.id().to_owned(),
                i.template.clone(),
            )
        })
        .collect();
    assert_eq!(
        cases,
        [
            (
                "B".to_owned(),
                "sent_back".to_owned(),
                "slide-qc".to_owned()
            ),
            ("A".to_owned(), "review".to_owned(), "slide-qc".to_owned())
        ],
        "{mine:?}"
    );
    assert_eq!(mine.counts.sent_back, 1);

    // What the sheet beside a slide shows, to a reviewer and to someone else.
    let steps = format!("/api/v1/projects/{p}/slides/{}/person-steps", ids[1]);
    let (code, r) = get(&t, at, &steps);
    assert_eq!(code, 200, "{r}");
    assert_eq!(r[0]["state"], "sent_back", "{r}");
    assert_eq!(r[0]["may_answer"], true, "{r}");
    assert_eq!(r[0]["items"][0]["id"], "verdict", "{r}");
    let why = r[0]["outside"][0].as_str().unwrap();
    assert!(why.ends_with("This run asks for at least 1 mm²."), "{why}");
    let (_, r) = get(&t, admin.token(), &steps);
    assert_eq!(r[0]["may_answer"], false, "{r}");

    // The reviewer answers: a wrong answer is refused, then a rescan.
    let path = format!("/api/v1/projects/{p}/workflows/{wid}/answer");
    let (code, e) = post(
        &t,
        at,
        &path,
        json!({"slide": ids[1], "step": "review", "answers": {"verdict": "later"}}),
    );
    assert_eq!(code, 400, "{e}");
    let (code, e) = post(
        &t,
        at,
        &path,
        json!({"slide": ids[1], "step": "masks", "answers": {}}),
    );
    assert_eq!(code, 400, "{e}");
    let (code, r) = post(
        &t,
        at,
        &path,
        json!({"slide": ids[1], "step": "review", "answers": {"verdict": "rescan", "reasons": ["too little tissue"]}}),
    );
    assert_eq!(code, 200, "{r}");
    assert_eq!(r["states"][4]["state"], "done", "{r}");
    // The admin is not a reviewer of this run.
    let (code, _) = post(
        &t,
        admin.token(),
        &path,
        json!({"slide": ids[0], "step": "review", "answers": {"verdict": "accept"}}),
    );
    assert!(code == 403 || code == 404, "{code}");
    let s = ok(&call(
        &t,
        at,
        "workflow_status",
        json!({"project": p, "workflow": wid}),
    ))
    .clone();
    assert_eq!(s["grid"]["steps"][4]["counts"]["done"], 1, "{s}");
    assert_eq!(alice.my_work().unwrap().tasks.len(), 1);

    // Measured again with other numbers, the answer goes stale and comes
    // back to My work.
    pollster::block_on(alice.set_metadata(
        &p,
        std::slice::from_ref(&ids[1]),
        "qc",
        &[("QC tissue mm2".to_owned(), "0.5".to_owned())],
    ))
    .unwrap();
    let s = ok(&call(
        &t,
        at,
        "workflow_status",
        json!({"project": p, "workflow": wid}),
    ))
    .clone();
    assert_eq!(states(&s, "B")[4], "stale", "{s}");
    let mine = alice.my_work().unwrap();
    assert!(
        mine.tasks
            .iter()
            .any(|t| t.case == "B" && format!("{:?}", t.state) == "Stale"),
        "{mine:?}"
    );
    let (code, r) = post(
        &t,
        at,
        &path,
        json!({"slide": ids[1], "step": "review", "answers": {"verdict": "exclude"}}),
    );
    assert_eq!(code, 200, "{r}");
    assert_eq!(r["states"][4]["state"], "done", "{r}");
    let audit = alice.audit_log(Some(&p), 50).unwrap();
    for a in ["workflow_run", "slide_qc", "workflow_answer"] {
        assert!(audit.iter().any(|e| e.action == a), "{a}");
    }

    // An agent cannot answer the QC check: it is a person's sign-off.
    let e = call(
        &t,
        at,
        "answer_step",
        json!({"project": p, "workflow": wid, "slide": ids[0], "step": "review", "answers": {"verdict": "accept"}}),
    );
    assert_eq!(e["isError"], true, "{e}");
    assert!(e.to_string().contains("sign-off"), "{e}");
    // It can answer a step a template opens to agents: a cyclic run's
    // channel check, recorded as an agent's.
    let cy = ok(&call(
        &t,
        at,
        "create_workflow",
        json!({"project": p, "name": "Cycles", "template": "cyclic-multiplex", "reviewers": ["alice"]}),
    ))["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let r = ok(&call(
        &t,
        at,
        "answer_step",
        json!({"project": p, "workflow": cy, "slide": ids[0], "step": "channels", "answers": {"aligned": "yes"}}),
    ))
    .clone();
    assert_eq!(r["record"]["agent"], true, "{r}");
    assert_eq!(r["record"]["by"], "alice", "{r}");
    assert_eq!(r["states"][0]["state"], "done", "{r}");
}

/// A lab checks the multiplex slide QC on its own slides, signs the version,
/// and sets up its routine QC from it (#867).
#[test]
fn a_lab_checks_and_signs_the_multiplex_qc() {
    let files = tempfile::tempdir().unwrap();
    let root = files.path().to_path_buf();
    let paths: Vec<_> = (1..=5)
        .map(|i| root.join(format!("s{i}.ome.tif")))
        .collect();
    for (i, path) in paths.iter().enumerate() {
        patina_phi::synth::multiplex_qc_slide(path, i as u64 + 1).unwrap();
    }
    let t = start(move |d| Config {
        data_dir: d.to_path_buf(),
        name: "Test".into(),
        slide_roots: vec![root],
        phi: patina_server::phi::PhiConfig {
            check_on_add: false,
            ..Default::default()
        },
        ..Config::default()
    });
    let admin = ServerStore::login(&t.url, "admin", PASSWORD, &ConnectOptions::default()).unwrap();
    let at = admin.token();
    let p = ok(&call(
        &t,
        at,
        "create_project",
        json!({"name": "Panel check"}),
    ))["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let entries: Vec<Value> = paths
        .iter()
        .enumerate()
        .map(|(i, f)| json!({"path": f.to_string_lossy(), "case": format!("C{i}")}))
        .collect();
    let r = call(
        &t,
        at,
        "register_slides",
        json!({"project": p, "slides": entries}),
    );
    let ids: Vec<String> = ok(&r)["slides"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["id"].as_str().unwrap().to_owned())
        .collect();
    // The project knows their channels (#884), which the browser goes by.
    let (_, r) = get(&t, at, &format!("/api/v1/projects/{p}/slides/query"));
    let channels = json!(patina_phi::synth::MULTIPLEX_QC_CHANNELS);
    assert!(
        r.as_array()
            .unwrap()
            .iter()
            .all(|s| s["channel_names"] == channels),
        "{r}"
    );
    let runs = format!("/api/v1/projects/{p}/workflows");
    let new = |body: Value| post(&t, at, &runs, body);
    let run = |w: &str| {
        let (code, r) = post(&t, at, &format!("{runs}/{w}/run"), json!({}));
        assert_eq!(code, 200, "{r}");
        for j in r["jobs"].as_array().unwrap() {
            let job = j["id"].as_str().unwrap();
            let state = (0..6000)
                .map(|_| {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                    get(&t, at, &format!("/api/v1/jobs/{job}")).1
                })
                .find(|s| s["state"] == "done" || s["state"] == "failed")
                .unwrap();
            assert_eq!(state["state"], "done", "{state}");
        }
        r["slides"].as_u64().unwrap()
    };
    let states = |w: &str| -> Vec<String> {
        let (_, r) = get(&t, at, &format!("{runs}/{w}"));
        r["grid"]["cases"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["slides"][0]["states"].as_array().unwrap().last().unwrap())
            .map(|s| s.as_str().unwrap().to_owned())
            .collect()
    };

    // A setting that means nothing is refused when the run is set up.
    let (code, e) =
        new(json!({"name": "x", "template": "mxif-qc", "settings": {"strictness": "very"}}));
    assert_eq!(code, 400, "{e}");

    let (code, w) = new(json!({
        "name": "Panel 1", "template": "mxif-qc-check", "reviewers": ["admin"],
        "settings": {"areas_per_slide": 10, "min_slides": 5, "min_caught": 0.5, "strictness": "standard"},
    }));
    assert_eq!(code, 200, "{w}");
    let check = w["id"].as_str().unwrap().to_owned();
    assert_eq!(run(&check), 5);
    assert_eq!(states(&check), ["ready"; 5]);
    let lock = format!("{runs}/{check}/lock");
    let (code, e) = post(&t, at, &lock, json!({"scope": "research"}));
    assert_eq!(code, 400);
    assert!(e.to_string().contains("5 slides still to judge"), "{e}");

    // The judge isn't told what the rules said.
    let mut judged = Vec::new();
    for slide in &ids {
        let (_, r) = get(
            &t,
            at,
            &format!("/api/v1/projects/{p}/slides/{slide}/person-steps"),
        );
        let step = r
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["step"] == "judge")
            .unwrap();
        assert!(!step.to_string().contains("blur 1"), "{step}");
        let areas = step["items"][0]["areas"].as_array().unwrap().clone();
        assert_eq!(areas.len(), 10, "{step}");
        assert!(areas.iter().all(|a| a.get("found").is_none()), "{step}");
        // This person agrees with what was planted: areas (1, 1), (3, 1) and
        // (3, 2) of the tissue.
        let answers: Vec<Value> = areas
            .iter()
            .map(|a| {
                let at = |k: &str| (a[k].as_f64().unwrap() / 666.0).round() as i64 - 1;
                let n = &a["area"];
                match (at("x"), at("y")) {
                    (1, 1) => json!({"area": n, "verdict": "leave-out", "why": ["blur"]}),
                    (3, 1 | 2) => json!({"area": n, "verdict": "some", "markers": ["CD3"]}),
                    _ => json!({"area": n, "verdict": "use"}),
                }
            })
            .collect();
        judged.push((slide.clone(), answers));
    }
    let answer = format!("{runs}/{check}/answer");
    let send = |slide: &str, areas: &[Value]| {
        post(
            &t,
            at,
            &answer,
            json!({"slide": slide, "step": "judge", "answers": {"areas": areas}}),
        )
    };
    let (code, e) = send(&judged[0].0, &judged[0].1[1..]);
    assert_eq!(code, 400, "one area is missing: {e}");
    for (slide, areas) in &judged {
        let (code, r) = send(slide, areas);
        assert_eq!(code, 200, "{r}");
    }
    // The outlines are shown once a slide is saved, so that is the last word.
    let (code, e) = send(&judged[0].0, &judged[0].1);
    assert!(code == 400 && e.to_string().contains("can't change"), "{e}");
    let (_, r) = get(
        &t,
        at,
        &format!("/api/v1/projects/{p}/slides/{}/person-steps", ids[0]),
    );
    assert_eq!(r[0]["may_answer"], false, "{r}");
    let (_, r) = get(&t, at, &format!("{runs}/{check}"));
    let q = &r["multiplex_qc"];
    assert_eq!(q["tally"]["slides"], 5, "{q}");
    assert_eq!(q["tally"]["flagged"], q["tally"]["flagged_bad"], "{q}");
    assert_eq!(q["tally"]["passed_bad"], 0, "{q}");
    assert_eq!(q["tally"]["caught"]["share"], 1.0, "{q}");
    assert_eq!(
        q["tally"]["caught"]["low"], 1.0,
        "five slides give a range: {q}"
    );
    assert!(
        q["tally"]["caught_one_worse"].as_f64().unwrap() < 1.0,
        "{q}"
    );
    assert_eq!(q["unmet"], json!([]), "{q}");

    // Not before it is signed, and never without saying what for.
    let from = json!({"project": p, "workflow": check});
    let routine = json!({"name": "Routine", "template": "mxif-qc", "reviewers": ["admin"], "checked_by": from});
    let (code, e) = new(routine.clone());
    assert_eq!(code, 400, "{e}");
    let (code, _) = post(&t, at, &lock, json!({"scope": " "}));
    assert_eq!(code, 400);
    let (code, r) = post(&t, at, &lock, json!({"scope": "research, lung"}));
    assert_eq!(code, 200, "{r}");
    assert_eq!(r["multiplex_qc"]["lock"]["by"], "admin", "{r}");
    // Signed is signed: no second signature and no changed answer.
    assert_eq!(post(&t, at, &lock, json!({"scope": "all"})).0, 400);
    assert_eq!(send(&judged[0].0, &judged[0].1).0, 400);

    let (code, w) = new(routine.clone());
    assert_eq!(code, 200, "{w}");
    assert_eq!(w["multiplex_qc"]["checked"], true, "{w}");
    let id = w["id"].as_str().unwrap();
    run(id);
    // 3 of 20 areas flagged is within the limits; CD3 usable in 17 of 20.
    assert_eq!(states(id), ["ready"; 5]);
    // Another strictness is another version.
    let mut other = routine;
    other["settings"] = json!({"strictness": "strict"});
    let (code, w) = new(other);
    assert_eq!(code, 200, "{w}");
    assert_eq!(w["multiplex_qc"]["checked"], false, "{w}");
    let text = w["multiplex_qc"]["text"].as_str().unwrap();
    assert!(text.starts_with("Changed since your lab's check"), "{text}");
    // Deleting the check leaves the routine QC its copy of the signature.
    let audit = admin.audit_log(Some(&p), 50).unwrap();
    assert!(audit.iter().any(|e| e.action == "workflow_lock"));
}
