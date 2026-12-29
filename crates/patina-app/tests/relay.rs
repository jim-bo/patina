//! This window in a server's viewer relay: the relay thread against a real
//! server, with a stand-in for the UI thread that answers its commands.

use std::sync::Arc;
use std::time::Duration;

use patina_app::AutomationCmd as Cmd;
use patina_app::relay::{self, Status, Target};
use patina_server::{Config, Server, auth};
use serde_json::{Value, json};

fn server() -> (patina_server::Background, String, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let server = Arc::new(
        Server::new(Config {
            data_dir: dir.path().to_path_buf(),
            ..Config::default()
        })
        .unwrap(),
    );
    let u = patina_server::wait(server.db.create_user("alice", "Alice", None, false)).unwrap();
    let token = "alices-test-token-0123456789".to_owned();
    patina_server::wait(server.db.add_token(u.id, &auth::token_hash(&token), "test")).unwrap();
    (patina_server::spawn(server).unwrap(), token, dir)
}

/// What the window offers, as the registry describes commands.
fn commands() -> Vec<Value> {
    vec![
        json!({"id": "view.set", "label": "Set view", "params": {"type": "object", "properties": {"region": {"type": "array"}}}}),
        json!({"id": "file.open-path", "label": "Open path", "params": {"type": "object", "properties": {"path": {"type": "string"}}}}),
    ]
}

/// A stand-in UI thread: answers each command with what it was.
fn ui_thread() -> (patina_app::AgentSender, std::sync::mpsc::Receiver<String>) {
    let (tx, rx) = std::sync::mpsc::channel::<(Cmd, Option<patina_app::Reply>)>();
    let (seen_tx, seen) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for (cmd, reply) in rx {
            let (line, what) = match &cmd {
                Cmd::Run(id, args) => (
                    json!({"ok": true, "result": {"ran": id, "args": args}}),
                    id.clone(),
                ),
                Cmd::Capture { .. } => (
                    json!({"ok": true, "result": {"data": "aGk=", "mime_type": "image/png", "region": [0, 0, 1, 1], "width": 1, "height": 1}}),
                    "screenshot".into(),
                ),
                other => (
                    json!({"ok": false, "error": format!("{other:?}")}),
                    "other".into(),
                ),
            };
            seen_tx.send(what).unwrap();
            if let Some(r) = reply {
                let _ = r.send(line.to_string());
            }
        }
    });
    (tx, seen)
}

fn post(url: &str, token: &str, path: &str, body: Value) -> (u16, Value) {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .build()
        .into();
    let mut r = agent
        .post(format!("{url}{path}"))
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json")
        .send(body.to_string())
        .unwrap();
    let status = r.status().as_u16();
    let v = serde_json::from_str(&r.body_mut().read_to_string().unwrap()).unwrap_or(Value::Null);
    (status, v)
}

fn wait_connected(r: &relay::Relay) {
    for _ in 0..100 {
        if matches!(r.status(), Status::Connected(_)) {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("not connected: {:?}", r.status());
}

#[test]
fn a_window_in_the_relay_runs_agents_calls_without_file_access() {
    let (bg, token, _dir) = server();
    let (agent, seen) = ui_thread();
    let r = relay::spawn(
        Target {
            url: bg.url.clone(),
            token: token.clone(),
            files: false,
            name: "Patina on test".into(),
        },
        commands(),
        agent,
        || {},
    );
    wait_connected(&r);

    let (status, v) = post(
        &bg.url,
        &token,
        "/api/v1/viewers/call",
        json!({"tool": "view_set", "arguments": {"region": [0, 0, 10, 10]}}),
    );
    assert_eq!(status, 200, "{v}");
    assert_eq!(v["structuredContent"]["ran"], "view.set");
    assert_eq!(
        v["structuredContent"]["args"]["region"],
        json!([0, 0, 10, 10])
    );
    assert_eq!(seen.recv().unwrap(), "view.set");

    // Screenshots come back as images.
    let (_, v) = post(
        &bg.url,
        &token,
        "/api/v1/viewers/call",
        json!({"tool": "screenshot"}),
    );
    assert_eq!(v["content"][0]["type"], "image", "{v}");
    assert_eq!(seen.recv().unwrap(), "screenshot");

    // Through this server the window offers no file access.
    let (status, _) = post(
        &bg.url,
        &token,
        "/api/v1/viewers/call",
        json!({"tool": "file_open_path", "arguments": {"path": "/etc/passwd"}}),
    );
    assert_eq!(status, 404);
    assert!(seen.recv_timeout(Duration::from_millis(200)).is_err());

    // Leaving the relay takes the window off the server's list.
    drop(r);
    for _ in 0..100 {
        let n = bg
            .server
            .viewers
            .of(patina_server::wait(bg.server.db.user_by_login("alice"))
                .unwrap()
                .id);
        if n.is_empty() {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("still listed");
}

#[test]
fn with_file_access_the_window_offers_its_desktop_tools() {
    let (bg, token, _dir) = server();
    let (agent, seen) = ui_thread();
    let r = relay::spawn(
        Target {
            url: bg.url.clone(),
            token: token.clone(),
            files: true,
            name: "Patina on test".into(),
        },
        commands(),
        agent,
        || {},
    );
    wait_connected(&r);
    let (status, v) = post(
        &bg.url,
        &token,
        "/api/v1/viewers/call",
        json!({"tool": "file_open_path", "arguments": {"path": "/tmp/x.svs"}}),
    );
    assert_eq!(status, 200, "{v}");
    assert_eq!(seen.recv().unwrap(), "file.open-path");
}

#[test]
fn a_refused_sign_in_retries_and_says_why() {
    let (bg, _token, _dir) = server();
    let (agent, _seen) = ui_thread();
    let r = relay::spawn(
        Target {
            url: bg.url.clone(),
            token: "wrong".into(),
            files: false,
            name: "x".into(),
        },
        commands(),
        agent,
        || {},
    );
    for _ in 0..100 {
        if let Status::Retrying(e) = r.status() {
            assert!(e.contains("401"), "{e}");
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("{:?}", r.status());
}

/// Live sync: after anyone saves a slide's annotations, every window in
/// the relay of someone who can see the project is told, and wakes.
#[test]
fn windows_hear_when_a_slide_is_saved() {
    use patina_core::project::{NewSlide, ProjectStore};
    let (bg, token, _dir) = server();
    let db = &bg.server.db;
    let g =
        patina_server::wait(db.create_group("lab", "", patina_core::PermissionLevel::ReadWrite))
            .unwrap();
    let alice = patina_server::wait(db.user_by_login("alice")).unwrap();
    patina_server::wait(db.set_member(g.id, alice.id, patina_core::GroupRole::Member)).unwrap();
    let (agent, _seen) = ui_thread();
    let (woke_tx, woke) = std::sync::mpsc::channel();
    let r = relay::spawn(
        Target {
            url: bg.url.clone(),
            token: token.clone(),
            files: false,
            name: "Patina on test".into(),
        },
        commands(),
        agent,
        move || {
            let _ = woke_tx.send(());
        },
    );
    wait_connected(&r);
    let store = patina_remote::ServerStore::with_token(
        &bg.url,
        &token,
        &patina_remote::ConnectOptions::default(),
    )
    .unwrap();
    let p = store.create_project("Synced", "", Some("lab")).unwrap();
    let slide = pollster::block_on(store.add_slide(
        &p.info.id,
        NewSlide {
            name: "Demo".into(),
            uri: "patina:demo".into(),
            ..Default::default()
        },
    ))
    .unwrap();
    let rev = pollster::block_on(store.save_annotations(
        &p.info.id,
        &slide,
        json!({"type": "FeatureCollection", "features": []}),
        0,
    ))
    .unwrap();
    woke.recv_timeout(Duration::from_secs(5)).expect("woken");
    let notes = patina_app::take_changed(&p.info.id, &slide);
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert_eq!(notes[0].what, "annotations");
    assert!(rev >= 1);

    // Detections carry a fingerprint, so a window knows its own save.
    let mut cells = patina_core::Detections::new();
    let cell = patina_core::Detection {
        id: 1,
        nucleus: vec![[10.0, 10.0], [20.0, 10.0], [20.0, 20.0]],
        ..Default::default()
    };
    cells.append(&[], vec![(cell, Vec::new())]);
    let bytes = cells.encode();
    pollster::block_on(store.save_detections(&p.info.id, &slide, Some(bytes.clone()))).unwrap();
    woke.recv_timeout(Duration::from_secs(5)).expect("woken");
    let notes = patina_app::take_changed(&p.info.id, &slide);
    assert_eq!(notes[0].what, "detections");
    assert_eq!(
        notes[0].fingerprint.as_deref(),
        Some(patina_core::Detections::fingerprint(&bytes).as_str())
    );
}

/// `patina claude-code hook` (the opt-in mirror hook): what Claude wrote
/// in the chat goes through the server's /mcp into the window's live
/// notes session as narration.
#[test]
fn the_claude_code_mirror_hook_posts_chat_text_into_the_window() {
    use patina_app::claude_kit;
    let (bg, token, _dir) = server();
    let (tx, rx) = std::sync::mpsc::channel::<(Cmd, Option<patina_app::Reply>)>();
    let (posted_tx, posted) = std::sync::mpsc::channel::<Value>();
    std::thread::spawn(move || {
        for (cmd, reply) in rx {
            let line = match &cmd {
                Cmd::Run(id, _) if id == "notes.list" => json!({"ok": true, "result": {
                    "sessions": [{"id": "s1", "status": "live", "source": "mcp", "agent": "Claude Code"}],
                    "notes": [], "count": 0}}),
                Cmd::Run(id, args) if id == "notes.post" => {
                    posted_tx.send(args.clone()).unwrap();
                    json!({"ok": true, "result": {"id": "n1"}})
                }
                other => json!({"ok": false, "error": format!("{other:?}")}),
            };
            if let Some(r) = reply {
                let _ = r.send(line.to_string());
            }
        }
    });
    let cmd =
        |id: &str| json!({"id": id, "label": id, "params": {"type": "object", "properties": {}}});
    let r = relay::spawn(
        Target {
            url: bg.url.clone(),
            token: token.clone(),
            files: false,
            name: "Patina on test".into(),
        },
        vec![cmd("notes.list"), cmd("notes.post")],
        tx,
        || {},
    );
    wait_connected(&r);

    let profile = tempfile::tempdir().unwrap();
    let chat = profile.path().join("transcript.jsonl");
    std::fs::write(
        &chat,
        [
            json!({"type": "user", "uuid": "u1", "message": {"role": "user", "content": "read this node"}}),
            json!({"type": "assistant", "uuid": "a1", "message": {"content": [{"type": "text", "text": "Checking the subcapsular sinus."}]}}),
        ]
        .iter()
        .map(|l| l.to_string() + "\n")
        .collect::<String>(),
    )
    .unwrap();
    let input =
        json!({"session_id": "c1", "transcript_path": chat, "hook_event_name": "PostToolUse"})
            .to_string();
    let live = claude_kit::Live {
        url: bg.url.clone(),
        token: token.clone(),
    };
    claude_kit::hook_for(&input, profile.path(), &live).unwrap();
    let args = posted.recv_timeout(Duration::from_secs(10)).unwrap();
    assert_eq!(args["text"], "Checking the subcapsular sinus.", "{args}");
    assert_eq!(args["kind"], "narration");
    assert_eq!(args["session"], "s1");
}

/// A server's approval of an AI reaches the window with each call, and only
/// from the approved AI's own token.
#[test]
fn the_window_hears_which_ai_the_server_approved() {
    let (bg, token, _dir) = server();
    let (agent, rx) = std::sync::mpsc::channel::<(Cmd, Option<patina_app::Reply>)>();
    let (seen_tx, seen) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for (_, reply) in rx {
            let r = reply.unwrap();
            seen_tx.send(r.from.clone()).unwrap();
            let _ = r.send(json!({"ok": true, "result": {}}).to_string());
        }
    });
    let r = relay::spawn(
        Target {
            url: bg.url.clone(),
            token: token.clone(),
            files: false,
            name: "Patina on test".into(),
        },
        commands(),
        agent,
        || {},
    );
    wait_connected(&r);
    let db = &bg.server.db;
    let ai = patina_server::wait(db.add_ai_connection(
        &patina_server::db::NewAiConnection {
            name: "Helper".into(),
            ..Default::default()
        },
        "root",
    ))
    .unwrap();
    let (approved, _) =
        patina_server::wait(patina_server::agents::issue(db, ai.id, "alice", 1)).unwrap();
    for (token, expect) in [
        (&token, patina_app::Approval::None),
        (
            &approved,
            patina_app::Approval::Server(bg.url.clone(), ai.id),
        ),
    ] {
        let (status, v) = post(
            &bg.url,
            token,
            "/mcp",
            json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {
                "name": "viewer_call",
                "arguments": {"tool": "view_set", "arguments": {}}}}),
        );
        assert_eq!(status, 200, "{v}");
        assert_eq!(
            seen.recv_timeout(Duration::from_secs(5)).unwrap(),
            expect,
            "{v}"
        );
    }
}
