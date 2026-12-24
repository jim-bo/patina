//! The viewer relay: fake windows on real WebSockets, driven through /mcp.

use std::net::TcpStream;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use patina_server::{Config, Server, auth};
use serde_json::{Value, json};
use tungstenite::client::IntoClientRequest;
use tungstenite::{Message, WebSocket};

struct T {
    url: String,
    server: Arc<Server>,
    _dir: tempfile::TempDir,
    _rt: tokio::runtime::Runtime,
}

fn start() -> T {
    start_as(None)
}

/// `single_user`: a `patina serve` server for that login.
fn start_as(single_user: Option<&str>) -> T {
    let dir = tempfile::tempdir().unwrap();
    let server = Arc::new(
        Server::new(Config {
            data_dir: dir.path().to_path_buf(),
            name: "Test server".into(),
            single_user: single_user.map(Into::into),
            ..Config::default()
        })
        .unwrap(),
    );
    let rt = tokio::runtime::Runtime::new().unwrap();
    let listener = rt
        .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
        .unwrap();
    let addr = listener.local_addr().unwrap();
    let app = patina_server::app(server.clone());
    rt.spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await
        .unwrap()
    });
    T {
        url: format!("http://{addr}"),
        server,
        _dir: dir,
        _rt: rt,
    }
}

/// A user with a token.
fn user(t: &T, login: &str, admin: bool) -> String {
    let u = patina_server::wait(t.server.db.create_user(login, login, None, admin)).unwrap();
    let token = format!("token-for-{login}-0123456789");
    patina_server::wait(
        t.server
            .db
            .add_token(u.id, &auth::token_hash(&token), "test"),
    )
    .unwrap();
    token
}

fn mcp(t: &T, token: &str, tool: &str, args: Value) -> Value {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .build()
        .into();
    let body = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": tool, "arguments": args}});
    let mut r = agent
        .post(format!("{}/mcp", t.url))
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json")
        .send(body.to_string())
        .unwrap();
    let v: Value = serde_json::from_str(&r.body_mut().read_to_string().unwrap()).unwrap();
    v["result"].clone()
}

fn text(result: &Value) -> String {
    result["content"][0]["text"]
        .as_str()
        .unwrap_or("")
        .to_owned()
}

/// A fake window: answers every call with what it was asked, and records
/// the calls.
struct FakeViewer {
    id: String,
    calls: Arc<Mutex<Vec<(String, Value)>>>,
    close: Arc<Mutex<bool>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl FakeViewer {
    fn connect(t: &T, token: &str, name: &str) -> Self {
        Self::connect_url(&t.url, token, name)
    }

    fn connect_url(url: &str, token: &str, name: &str) -> Self {
        let mut ws = open_url(url, token, None).unwrap();
        let tools = json!([
            {"name": "view_set"}, {"name": "screenshot"},
            {"name": "server_open_project"}, {"name": "project_open_slide"}
        ]);
        let hello = json!({"type": "hello", "name": name, "kind": "desktop", "version": "test",
                           "server": url, "tools": tools, "state": {"slide": null}});
        ws.send(Message::text(hello.to_string())).unwrap();
        let welcome: Value = match ws.read().unwrap() {
            Message::Text(s) => serde_json::from_str(s.as_str()).unwrap(),
            m => panic!("{m:?}"),
        };
        assert_eq!(welcome["type"], "welcome");
        let id = welcome["id"].as_str().unwrap().to_owned();
        ws.get_mut()
            .set_read_timeout(Some(Duration::from_millis(50)))
            .unwrap();
        let calls = Arc::new(Mutex::new(Vec::new()));
        let close = Arc::new(Mutex::new(false));
        let (c, stop) = (calls.clone(), close.clone());
        let thread = std::thread::spawn(move || {
            loop {
                if *stop.lock().unwrap() {
                    let _ = ws.close(None);
                    let _ = ws.flush();
                    return;
                }
                let m = match ws.read() {
                    Ok(m) => m,
                    Err(tungstenite::Error::Io(e))
                        if e.kind() == std::io::ErrorKind::WouldBlock
                            || e.kind() == std::io::ErrorKind::TimedOut =>
                    {
                        continue;
                    }
                    Err(_) => return,
                };
                if let Message::Text(s) = m {
                    let v: Value = serde_json::from_str(s.as_str()).unwrap();
                    if v["type"] == "call" {
                        let tool = v["tool"].as_str().unwrap().to_owned();
                        c.lock()
                            .unwrap()
                            .push((tool.clone(), v["arguments"].clone()));
                        let mut result =
                            json!({"content": [{"type": "text", "text": format!("ran {tool}")}]});
                        // As a window with Follow off answers.
                        if v["arguments"]["slide"] == "held" {
                            result["structuredContent"] = json!({"moved": false});
                        }
                        ws.send(Message::text(
                            json!({"type": "result", "id": v["id"], "result": result}).to_string(),
                        ))
                        .unwrap();
                    }
                }
            }
        });
        Self {
            id,
            calls,
            close,
            thread: Some(thread),
        }
    }

    fn calls(&self) -> Vec<(String, Value)> {
        self.calls.lock().unwrap().clone()
    }

    fn close(mut self) {
        *self.close.lock().unwrap() = true;
        self.thread.take().unwrap().join().unwrap();
    }
}

fn open(
    t: &T,
    token: &str,
    origin: Option<&str>,
) -> Result<WebSocket<TcpStream>, tungstenite::Error> {
    open_url(&t.url, token, origin)
}

fn open_url(
    url: &str,
    token: &str,
    origin: Option<&str>,
) -> Result<WebSocket<TcpStream>, tungstenite::Error> {
    let ws_url = url.replace("http://", "ws://") + "/api/v1/viewers/connect";
    let mut req = ws_url.as_str().into_client_request().unwrap();
    req.headers_mut()
        .insert("authorization", format!("Bearer {token}").parse().unwrap());
    if let Some(o) = origin {
        req.headers_mut().insert("origin", o.parse().unwrap());
    }
    let host = url.trim_start_matches("http://");
    let stream = TcpStream::connect(host).unwrap();
    tungstenite::client(req, stream)
        .map(|(ws, _)| ws)
        .map_err(|e| match e {
            tungstenite::HandshakeError::Failure(e) => e,
            tungstenite::HandshakeError::Interrupted(_) => panic!("interrupted"),
        })
}

fn wait_for(mut f: impl FnMut() -> bool) {
    for _ in 0..100 {
        if f() {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("timed out");
}

#[test]
fn an_agent_drives_its_own_window_and_nobody_elses() {
    let t = start();
    let alice = user(&t, "alice", false);
    let bob = user(&t, "bob", false);
    let admin = user(&t, "admin", true);

    // Nothing connected yet.
    let r = mcp(&t, &alice, "viewer_call", json!({"tool": "view_set"}));
    assert_eq!(r["isError"], true);
    assert!(text(&r).contains("no Patina window"), "{r}");

    let v = FakeViewer::connect(&t, &alice, "Patina on this Mac");
    let list = mcp(&t, &alice, "list_viewers", json!({}));
    assert_eq!(list["structuredContent"]["viewers"][0]["id"], v.id.as_str());
    assert_eq!(
        list["structuredContent"]["viewers"][0]["name"],
        "Patina on this Mac"
    );
    let tools = mcp(&t, &alice, "viewer_tools", json!({}));
    assert_eq!(tools["structuredContent"]["tools"][0]["name"], "view_set");

    // The window's own result comes back as the MCP result.
    let r = mcp(
        &t,
        &alice,
        "viewer_call",
        json!({"tool": "view_set", "arguments": {"center": [1, 2]}}),
    );
    assert_eq!(text(&r), "ran view_set", "{r}");
    assert_eq!(v.calls()[0], ("view_set".into(), json!({"center": [1, 2]})));

    let r = mcp(&t, &alice, "viewer_screenshot", json!({"max_size": 256}));
    assert_eq!(text(&r), "ran screenshot");
    assert_eq!(
        v.calls()[1],
        ("screenshot".into(), json!({"max_size": 256}))
    );
    mcp(&t, &alice, "viewer_screenshot", json!({"window": true}));
    assert_eq!(v.calls()[2], ("screenshot".into(), json!({"window": true})));

    // A tool the window does not offer never reaches it.
    let r = mcp(&t, &alice, "viewer_call", json!({"tool": "file_open_path"}));
    assert_eq!(r["isError"], true);
    assert_eq!(v.calls().len(), 3);

    // Other users, admins included, neither see nor drive it.
    for other in [&bob, &admin] {
        let list = mcp(&t, other, "list_viewers", json!({}));
        assert_eq!(list["structuredContent"]["viewers"], json!([]));
        let r = mcp(
            &t,
            other,
            "viewer_call",
            json!({"viewer": v.id, "tool": "view_set"}),
        );
        assert_eq!(r["isError"], true);
    }
    assert_eq!(v.calls().len(), 3);

    // Closing the window takes it off the list.
    v.close();
    wait_for(|| {
        mcp(&t, &alice, "list_viewers", json!({}))["structuredContent"]["viewers"] == json!([])
    });
}

#[test]
fn several_viewers_need_an_id_and_open_in_viewer_shows_a_slide() {
    let t = start();
    let alice = user(&t, "alice", false);
    let a = FakeViewer::connect(&t, &alice, "window 1");
    let b = FakeViewer::connect(&t, &alice, "window 2");

    let r = mcp(&t, &alice, "viewer_call", json!({"tool": "view_set"}));
    assert_eq!(r["isError"], true);
    assert!(text(&r).contains(&a.id) && text(&r).contains(&b.id), "{r}");

    let r = mcp(
        &t,
        &alice,
        "open_in_viewer",
        json!({"viewer": b.id, "project": "p1", "slide": "s1", "region": [30500, 8000, 2000, 1500]}),
    );
    assert_eq!(text(&r), "ran view_set", "{r}");
    assert!(a.calls().is_empty());
    assert_eq!(
        b.calls(),
        vec![
            (
                "server_open_project".into(),
                json!({"server": t.url, "project": "p1"})
            ),
            ("project_open_slide".into(), json!({"slide": "s1"})),
            (
                "view_set".into(),
                // [x, y, w, h] as the figure tools take it (N53), sent to
                // the window as its corners.
                json!({"region": [30500.0, 8000.0, 32500.0, 9500.0]})
            ),
        ]
    );
    // A window that stays on its slide is not told to look at a region of it.
    let r = mcp(
        &t,
        &alice,
        "open_in_viewer",
        json!({"viewer": b.id, "project": "p1", "slide": "held", "region": [0, 0, 20, 10]}),
    );
    assert_eq!(r["structuredContent"]["moved"], false, "{r}");
    assert_eq!(b.calls().last().unwrap().0, "project_open_slide");
    // A region read as corners is caught, not shown somewhere else.
    let r = mcp(
        &t,
        &alice,
        "open_in_viewer",
        json!({"viewer": b.id, "project": "p1", "slide": "s1", "region": [30500, 8000, 2000, -10]}),
    );
    assert_eq!(r["isError"], true, "{r}");
    assert!(text(&r).contains("width"), "{r}");
    a.close();
    b.close();
}

#[test]
fn another_sites_page_and_strangers_cannot_connect() {
    let t = start();
    let alice = user(&t, "alice", false);
    match open(&t, &alice, Some("https://evil.example")) {
        Err(tungstenite::Error::Http(r)) => assert_eq!(r.status(), 403),
        other => panic!("{:?}", other.map(|_| ())),
    }
    match open(&t, "not-a-token", None) {
        Err(tungstenite::Error::Http(r)) => assert_eq!(r.status(), 401),
        other => panic!("{:?}", other.map(|_| ())),
    }
    // Its own origin is fine.
    let host = t.url.clone();
    assert!(open(&t, &alice, Some(&host)).is_ok());
}

#[test]
fn a_window_that_never_says_hello_is_not_listed() {
    let t = start();
    let alice = user(&t, "alice", false);
    let _ws = open(&t, &alice, None).unwrap();
    std::thread::sleep(Duration::from_millis(200));
    let list = mcp(&t, &alice, "list_viewers", json!({}));
    assert_eq!(list["structuredContent"]["viewers"], json!([]));
}

/// The desktop app's own server opens Patina for an agent when no window
/// is connected, and only for its own account.
#[cfg(unix)]
#[test]
fn the_app_s_own_server_opens_patina_when_no_window_is_open() {
    use std::os::unix::fs::PermissionsExt;
    let t = start_as(Some("me"));
    let me = user(&t, "me", false);
    let other = user(&t, "other", false);

    // Not allowed to open windows yet: the agent is told to open Patina.
    let r = mcp(&t, &me, "start_viewer", json!({"wait_secs": 1}));
    assert_eq!(r["isError"], true, "{r}");
    assert!(text(&r).contains("open Patina yourself"), "{r}");

    // A stand-in for the app: it leaves a mark, and the test then joins as
    // the window.
    let dir = tempfile::tempdir().unwrap();
    let mark = dir.path().join("opened");
    let exe = dir.path().join("patina");
    std::fs::write(&exe, format!("#!/bin/sh\necho x >> '{}'\n", mark.display())).unwrap();
    std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
    t.server.viewers.set_launcher(Some(exe));

    // Someone else's account on it can't.
    let r = mcp(&t, &other, "start_viewer", json!({"wait_secs": 1}));
    assert_eq!(r["isError"], true, "{r}");
    assert!(!mark.exists());

    // Opened, but nothing joined in time.
    let r = mcp(&t, &me, "start_viewer", json!({"wait_secs": 1}));
    assert_eq!(r["isError"], true, "{r}");
    assert!(text(&r).contains("no window joined"), "{r}");
    wait_for(|| mark.exists());
    std::fs::remove_file(&mark).unwrap();

    // viewer_call with no window open opens Patina and waits for it.
    let (mark2, url, me2) = (mark.clone(), t.url.clone(), me.clone());
    let joiner = std::thread::spawn(move || {
        wait_for(|| mark2.exists());
        FakeViewer::connect_url(&url, &me2, "Opened")
    });
    let r = mcp(
        &t,
        &me,
        "viewer_call",
        json!({"tool": "view_set", "arguments": {"zoom": 2}}),
    );
    assert_eq!(text(&r), "ran view_set", "{r}");
    let viewer = joiner.join().unwrap();
    assert_eq!(viewer.calls()[0].0, "view_set");

    // With a window open, start_viewer opens nothing more.
    let r = mcp(&t, &me, "start_viewer", json!({}));
    let v: Value = serde_json::from_str(&text(&r)).unwrap();
    assert_eq!(v["started"], false, "{r}");
    assert_eq!(v["viewer"]["id"], viewer.id.as_str());
    assert_eq!(std::fs::read_to_string(&mark).unwrap().lines().count(), 1);
    viewer.close();
}
