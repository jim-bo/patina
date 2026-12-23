//! Agent notes on a server slide (docs/notes.md): changes one op at a time
//! as the signed-in user, the agent's limits, the /mcp notes tools and the
//! revision windows poll.

use std::sync::Arc;

use patina_core::notes::{Author, Op, Post};
use patina_core::project::{NewSlide, ProjectStore};
use patina_core::{GroupRole, PermissionLevel};
use patina_remote::{ConnectOptions, ServerStore};
use patina_server::{Background, Config, Server, auth};
use serde_json::{Value, json};

const PASSWORD: &str = "a good password";

struct Lab {
    server: Background,
    alice: ServerStore,
    project: String,
    slide: String,
    _data: tempfile::TempDir,
}

/// alice and bob annotate in group `lab`; carol may only read.
fn lab() -> Lab {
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
    let lab = patina_server::wait(
        server
            .db
            .create_group("lab", "", PermissionLevel::ReadAnnotate),
    )
    .unwrap();
    for login in ["alice", "bob", "carol"] {
        let u = patina_server::wait(server.db.create_user(
            login,
            &format!("{login} (display)"),
            Some(&hash),
            false,
        ))
        .unwrap();
        patina_server::wait(
            server
                .db
                .add_token(u.id, &auth::token_hash(&token(login)), "test"),
        )
        .unwrap();
        if login != "carol" {
            patina_server::wait(server.db.set_member(lab.id, u.id, GroupRole::Member)).unwrap();
        }
    }
    let server = patina_server::spawn(server).unwrap();
    let alice =
        ServerStore::login(&server.url, "alice", PASSWORD, &ConnectOptions::default()).unwrap();
    let p = alice.create_project("Biopsies", "", Some("lab")).unwrap();
    let slide = pollster::block_on(alice.add_slide(
        &p.info.id,
        NewSlide {
            name: "Demo slide".into(),
            uri: "patina:demo".into(),
            ..Default::default()
        },
    ))
    .unwrap();
    Lab {
        server,
        alice,
        project: p.info.id,
        slide,
        _data: data,
    }
}

fn token(login: &str) -> String {
    format!("token-for-{login}-0123456789")
}

fn http() -> ureq::Agent {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .build()
        .into()
}

/// POST a notes op as `login`; `(status, body)`.
fn post(lab: &Lab, login: &str, agent: bool, body: Value) -> (u16, Value) {
    let url = format!(
        "{}/api/v1/projects/{}/slides/{}/notes",
        lab.server.url, lab.project, lab.slide
    );
    let mut req = http()
        .post(url)
        .header("authorization", format!("Bearer {}", token(login)))
        .header("content-type", "application/json");
    if agent {
        req = req.header("x-patina-agent", "1");
    }
    let mut r = req.send(body.to_string()).unwrap();
    let status = r.status().as_u16();
    let text = r.body_mut().read_to_string().unwrap();
    (
        status,
        serde_json::from_str(&text).unwrap_or(Value::String(text)),
    )
}

fn mcp(lab: &Lab, login: &str, tool: &str, args: Value) -> (bool, Value) {
    let body = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": tool, "arguments": args}});
    let mut r = http()
        .post(format!("{}/mcp", lab.server.url))
        .header("authorization", format!("Bearer {}", token(login)))
        .header("content-type", "application/json")
        .send(body.to_string())
        .unwrap();
    let v: Value = serde_json::from_str(&r.body_mut().read_to_string().unwrap()).unwrap();
    let text = v["result"]["content"][0]["text"].as_str().unwrap_or("");
    let error = v["result"]["isError"] == true;
    (
        error,
        serde_json::from_str(text).unwrap_or(Value::String(text.into())),
    )
}

#[test]
fn people_and_agents_change_notes_one_op_at_a_time() {
    let lab = lab();
    let store = &lab.alice;
    assert_eq!(
        pollster::block_on(store.load_notes(&lab.project, &lab.slide)).unwrap(),
        None
    );
    assert_eq!(
        pollster::block_on(store.notes_rev(&lab.project, &lab.slide)).unwrap(),
        0
    );

    // alice's agent posts through her window: the server takes her account
    // and the agent's name, whatever the window says about the author.
    let agent = Author {
        name: "Claude Code".into(),
        by_person: false,
        user: "mallory".into(),
        source: "mcp".into(),
    };
    let (made, json) = pollster::block_on(store.apply_notes(
        &lab.project,
        &lab.slide,
        &Op::Post(Post {
            text: "Cluster of atypical cells in the sinus".into(),
            kind: Some(patina_core::notes::Kind::Finding),
            ..Default::default()
        }),
        &agent,
        None,
    ))
    .unwrap();
    let finding = made.id.unwrap();
    let set: Value = serde_json::from_str(&json).unwrap();
    assert_eq!(set["notes"][0]["author"], "Claude Code");
    assert_eq!(set["notes"][0]["by_person"], false);
    assert_eq!(set["sessions"][0]["user"], "alice");
    assert!(set["notes"][0]["created"].is_string(), "{set}");
    assert_eq!(set["rev"], 1);

    // An agent may not review; a person may, and then it is frozen.
    let (status, body) = post(
        &lab,
        "alice",
        true,
        json!({"op": "review", "id": finding, "decision": "accepted"}),
    );
    assert_eq!(status, 400, "{body}");
    assert!(body.to_string().contains("only a person"), "{body}");
    let (status, body) = post(
        &lab,
        "bob",
        false,
        json!({"op": "review", "id": finding, "decision": "accepted"}),
    );
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["notes"]["notes"][0]["review"]["decision"], "accepted");
    let (status, body) = post(
        &lab,
        "alice",
        false,
        json!({"op": "update", "id": finding, "text": "changed", "via": "agent", "agent": "Claude Code"}),
    );
    assert_eq!(status, 400, "{body}");
    assert!(body.to_string().contains("frozen"), "{body}");

    // bob answers in his own name; carol, who may only read, cannot post.
    let (status, body) = post(
        &lab,
        "bob",
        false,
        json!({"op": "post", "text": "Agreed", "reply_to": finding}),
    );
    assert_eq!(status, 200, "{body}");
    let reply = body["applied"]["id"].as_str().unwrap().to_owned();
    assert_eq!(body["notes"]["notes"][1]["author"], "bob (display)");
    let (status, _) = post(&lab, "carol", false, json!({"op": "post", "text": "hi"}));
    assert!(status == 403 || status == 404, "{status}");
    // Nor can alice's agent change bob's reply.
    let (status, body) = post(
        &lab,
        "alice",
        true,
        json!({"op": "update", "id": reply, "text": "x", "agent": "Claude Code"}),
    );
    assert_eq!(status, 400, "{body}");
    // A bad op changes nothing.
    let (status, _) = post(&lab, "bob", false, json!({"op": "post", "text": "  "}));
    assert_eq!(status, 400);
    let (status, _) = post(&lab, "bob", false, json!({"op": "dance"}));
    assert_eq!(status, 400);
    // rev counts post, review, reply.
    assert_eq!(
        pollster::block_on(store.notes_rev(&lab.project, &lab.slide)).unwrap(),
        3
    );
    // The store won't replace a server slide's notes whole.
    assert!(pollster::block_on(store.save_notes(&lab.project, &lab.slide, None)).is_err());
}

#[test]
fn agents_post_notes_through_the_server_mcp() {
    let lab = lab();
    let at = json!({"project": lab.project, "slide": lab.slide, "agent": "Claude Code"});
    let with = |extra: Value| {
        let mut a = at.clone();
        a.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        a
    };
    let (err, out) = mcp(
        &lab,
        "alice",
        "start_notes",
        with(json!({"title": "Metastasis screen", "goal": "check the nodes"})),
    );
    assert!(!err, "{out}");
    let session = out["applied"]["session"].as_str().unwrap().to_owned();
    // region is [x, y, width, height], as in the other server tools.
    let (err, out) = mcp(
        &lab,
        "alice",
        "post_note",
        with(
            json!({"text": "Atypical cells", "kind": "finding", "region": [100, 200, 50, 40], "confidence": "medium"}),
        ),
    );
    assert!(!err, "{out}");
    let id = out["applied"]["id"].as_str().unwrap().to_owned();
    // Just this note: list_notes has everyone's.
    assert!(out.get("notes").is_none(), "{out}");
    let list = |lab: &Lab| {
        mcp(
            lab,
            "alice",
            "list_notes",
            json!({"project": lab.project, "slide": lab.slide}),
        )
        .1
    };
    let listed = list(&lab);
    let note = &listed["notes"][0];
    assert_eq!(note["session"], session.as_str());
    assert_eq!(note["anchor"]["rect"], json!([100.0, 200.0, 150.0, 240.0]));
    assert_eq!(note["author"], "Claude Code");
    assert_eq!(note["by_person"], false);
    let (err, out) = mcp(
        &lab,
        "alice",
        "post_note",
        with(
            json!({"text": "Tumour or reactive?", "kind": "question", "options": ["Tumour", "Reactive"], "point": [10, 10]}),
        ),
    );
    assert!(!err, "{out}");
    let (err, out) = mcp(
        &lab,
        "alice",
        "post_note",
        with(json!({"text": "x", "region": [0, 0, 10, 10], "point": [1, 1]})),
    );
    assert!(err, "{out}");
    // Nobody would see a pin off the slide.
    let (err, out) = mcp(
        &lab,
        "alice",
        "post_note",
        with(json!({"text": "x", "region": [9e8, 0, 10, 10]})),
    );
    assert!(
        err && out.to_string().contains("outside the slide"),
        "{out}"
    );
    let (err, out) = mcp(
        &lab,
        "alice",
        "update_note",
        with(json!({"id": id, "confidence": null, "text": "Atypical cells, two foci"})),
    );
    assert!(!err, "{out}");
    let listed = list(&lab);
    assert!(listed["notes"][0]["confidence"].is_null(), "{listed}");
    let (err, out) = mcp(
        &lab,
        "alice",
        "end_notes",
        with(json!({"summary": "One finding to check."})),
    );
    assert!(!err, "{out}");
    let (err, out) = mcp(
        &lab,
        "alice",
        "list_notes",
        json!({"project": lab.project, "slide": lab.slide}),
    );
    assert!(!err, "{out}");
    assert_eq!(out["notes"].as_array().unwrap().len(), 3, "{out}");
    assert_eq!(out["sessions"][0]["status"], "done");
    // Nobody else's session to end now.
    let (err, _) = mcp(&lab, "alice", "end_notes", at.clone());
    assert!(err);
}

#[test]
fn a_person_pauses_an_agent_and_it_waits_for_them() {
    let lab = lab();
    let at = json!({"project": lab.project, "slide": lab.slide, "agent": "Claude Code"});
    let with = |extra: Value| {
        let mut a = at.clone();
        a.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        a
    };
    let (err, out) = mcp(
        &lab,
        "alice",
        "post_note",
        with(json!({"text": "Is this reactive?", "kind": "question", "options": ["Yes", "No"]})),
    );
    assert!(!err, "{out}");
    let question = out["applied"]["id"].as_str().unwrap().to_owned();
    let session = out["applied"]["session"].as_str().unwrap().to_owned();
    let rev = out["rev"].as_u64().unwrap();

    // Nothing yet: the wait times out.
    let (err, out) = mcp(
        &lab,
        "alice",
        "wait_for_notes",
        with(json!({"since": rev, "timeout": 0.3})),
    );
    assert!(!err, "{out}");
    assert_eq!(out["timed_out"], true, "{out}");

    // bob answers while the agent waits.
    let url = lab.server.url.clone();
    let (p, s) = (lab.project.clone(), lab.slide.clone());
    let q = question.clone();
    let answer = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(600));
        let mut r = http()
            .post(format!("{url}/api/v1/projects/{p}/slides/{s}/notes"))
            .header("authorization", format!("Bearer {}", token("bob")))
            .header("content-type", "application/json")
            .send(json!({"op": "post", "text": "No", "reply_to": q}).to_string())
            .unwrap();
        assert_eq!(
            r.status().as_u16(),
            200,
            "{}",
            r.body_mut().read_to_string().unwrap()
        );
    });
    let (err, out) = mcp(
        &lab,
        "alice",
        "wait_for_notes",
        with(json!({"since": rev, "timeout": 20})),
    );
    answer.join().unwrap();
    assert!(!err, "{out}");
    assert_eq!(out["timed_out"], false, "{out}");
    assert_eq!(out["notes"][0]["text"], "No", "{out}");
    assert_eq!(out["notes"][0]["reply_to"], question.as_str(), "{out}");
    let rev = out["rev"].as_u64().unwrap();

    // bob pauses the agent: its notes are refused until he resumes it, and
    // the wait reports the pause. An agent can't resume itself.
    let (status, body) = post(
        &lab,
        "bob",
        false,
        json!({"op": "control", "session": session, "state": "pause"}),
    );
    assert_eq!(status, 200, "{body}");
    let (err, out) = mcp(
        &lab,
        "alice",
        "wait_for_notes",
        with(json!({"since": rev, "timeout": 5})),
    );
    assert!(!err, "{out}");
    assert_eq!(out["sessions"][0]["status"], "paused", "{out}");
    assert_eq!(out["sessions"][0]["held_by"], "bob (display)", "{out}");
    let (err, out) = mcp(
        &lab,
        "alice",
        "post_note",
        with(json!({"text": "carrying on"})),
    );
    assert!(err, "{out}");
    assert!(out.to_string().contains("paused"), "{out}");
    let (status, _) = post(
        &lab,
        "alice",
        true,
        json!({"op": "control", "session": session, "state": "resume", "agent": "Claude Code"}),
    );
    assert_eq!(status, 400);
    let (status, body) = post(
        &lab,
        "bob",
        false,
        json!({"op": "control", "session": session, "state": "resume"}),
    );
    assert_eq!(status, 200, "{body}");
    let (err, out) = mcp(
        &lab,
        "alice",
        "post_note",
        with(json!({"text": "carrying on"})),
    );
    assert!(!err, "{out}");
}

/// My work lists the slides whose agent findings, written for you, wait
/// for your review; not other people's, and not once reviewed (Phase 15).
#[test]
fn my_work_lists_slides_with_agent_findings_for_you() {
    let lab = lab();
    let my_work = |login: &str| -> Value {
        let mut r = http()
            .get(format!("{}/api/v1/my-work", lab.server.url))
            .header("authorization", format!("Bearer {}", token(login)))
            .call()
            .unwrap();
        serde_json::from_str(&r.body_mut().read_to_string().unwrap()).unwrap()
    };
    assert!(my_work("alice")["notes"].is_null());
    let (status, out) = post(
        &lab,
        "alice",
        true,
        json!({"op": "post", "kind": "finding", "text": "Atypical cells"}),
    );
    assert_eq!(status, 200, "{out}");
    let id = out["applied"]["id"].as_str().unwrap().to_owned();
    let w = my_work("alice");
    assert_eq!(w["notes"][0]["slide"], lab.slide.as_str(), "{w}");
    assert_eq!(w["notes"][0]["notes"]["proposed"], 1, "{w}");
    assert_eq!(w["notes"][0]["project_name"], "Biopsies", "{w}");
    // bob sees the slide, but the agent worked for alice.
    assert!(my_work("bob")["notes"].is_null());
    let (status, out) = post(
        &lab,
        "alice",
        false,
        json!({"op": "review", "id": id, "decision": "accepted"}),
    );
    assert_eq!(status, 200, "{out}");
    assert!(my_work("alice")["notes"].is_null());
}
