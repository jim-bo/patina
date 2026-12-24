//! `patina --mcp-http --headless`: the desktop MCP over localhost HTTP.
//! Its own test binary: `run_headless` makes its own GPU device.

use std::time::{Duration, Instant};

use patina_app::{StartOptions, run_headless};
use patina_server::access_log::{AccessLog, AccessLogConfig, Filter};
use serde_json::{Value, json};

/// A port nobody is listening on just now.
fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(120)))
        .build()
        .into()
}

/// POST `body` with these headers; the status and the body as text.
fn post(url: &str, headers: &[(&str, &str)], body: &Value) -> Result<(u16, String), ureq::Error> {
    let mut req = agent().post(url).header("Content-Type", "application/json");
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    let mut r = req.send(body.to_string())?;
    let status = r.status().as_u16();
    Ok((status, r.body_mut().read_to_string().unwrap_or_default()))
}

#[test]
fn mcp_over_http_with_a_token() {
    let dir = tempfile::tempdir().unwrap();
    let port = free_port();
    let addr: std::net::SocketAddr = ([127, 0, 0, 1], port).into();
    let options = StartOptions {
        headless: true,
        demo: true,
        mcp_http: Some(addr),
        config_dir: Some(dir.path().to_owned()),
        ..Default::default()
    };
    std::thread::spawn(move || run_headless(options, [800.0, 600.0]));

    let url = format!("http://{addr}/mcp");
    let token_file = dir.path().join("mcp-token");
    let init = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": {"protocolVersion": "2025-06-18", "capabilities": {},
                   "clientInfo": {"name": "test", "version": "0"}}});

    // Wait for the token file and the listener.
    let start = Instant::now();
    let (token, first) = loop {
        assert!(
            start.elapsed() < Duration::from_secs(120),
            "--mcp-http never came up"
        );
        if let Ok(t) = std::fs::read_to_string(&token_file) {
            let auth = format!("Bearer {t}");
            if let Ok(r) = post(&url, &[("Authorization", &auth)], &init) {
                break (t, r);
            }
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&token_file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "the token file is for this user only");
    }
    let auth = format!("Bearer {token}");
    let h = [("Authorization", auth.as_str())];

    // initialize
    assert_eq!(first.0, 200, "{}", first.1);
    let v: Value = serde_json::from_str(&first.1).unwrap();
    assert_eq!(v["result"]["serverInfo"]["name"], "patina-desktop");
    assert_eq!(v["result"]["protocolVersion"], "2025-06-18");

    // A notification: 202 and no body.
    let (s, body) = post(
        &url,
        &h,
        &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
    )
    .unwrap();
    assert_eq!(s, 202);
    assert!(body.is_empty(), "{body}");

    // tools/list
    let (s, body) = post(
        &url,
        &h,
        &json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
    )
    .unwrap();
    assert_eq!(s, 200);
    let v: Value = serde_json::from_str(&body).unwrap();
    let names: Vec<&str> = v["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    for n in ["state_get", "view_set", "objects_add", "screenshot", "wait"] {
        assert!(names.contains(&n), "{n} missing from {names:?}");
    }

    // tools/call runs on the viewer: the demo slide is open.
    let (s, body) = post(
        &url,
        &h,
        &json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call",
                "params": {"name": "state_get", "arguments": {}}}),
    )
    .unwrap();
    assert_eq!(s, 200);
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_ne!(v["result"]["isError"], true, "{body}");
    assert!(v["result"]["structuredContent"].is_object(), "{body}");

    // A batch gets an array back, with nothing for the notification.
    let (s, body) = post(
        &url,
        &h,
        &json!([{"jsonrpc": "2.0", "id": 4, "method": "ping"},
                {"jsonrpc": "2.0", "method": "notifications/initialized"}]),
    )
    .unwrap();
    assert_eq!(s, 200);
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v.as_array().map(Vec::len), Some(1), "{body}");

    // No event stream.
    let r = agent()
        .get(&url)
        .header("Authorization", &auth)
        .call()
        .unwrap();
    assert_eq!(r.status().as_u16(), 405);

    // No token, a wrong token, another scheme: 401.
    let ping = json!({"jsonrpc": "2.0", "id": 5, "method": "ping"});
    assert_eq!(post(&url, &[], &ping).unwrap().0, 401);
    assert_eq!(
        post(&url, &[("Authorization", "Bearer not-the-token")], &ping)
            .unwrap()
            .0,
        401
    );
    assert_eq!(
        post(&url, &[("Authorization", &token)], &ping).unwrap().0,
        401
    );

    // An approved AI connection's token works too, until it is ended.
    {
        let db = patina_server::db::Db::open(&dir.path().join("server")).unwrap();
        patina_server::wait(db.create_user("me", "me", None, true)).unwrap();
        let new = patina_server::db::NewAiConnection {
            name: "Helper".into(),
            ..Default::default()
        };
        let id = patina_server::wait(db.add_ai_connection(&new, "me"))
            .unwrap()
            .id;
        let (ai, _) = patina_server::wait(patina_server::agents::issue(&db, id, "me", 1)).unwrap();
        let ai = format!("Bearer {ai}");
        let h = [("Authorization", ai.as_str())];
        assert_eq!(post(&url, &h, &ping).unwrap().0, 200);
        patina_server::wait(db.end_ai_connection(id, "me")).unwrap();
        assert_eq!(post(&url, &h, &ping).unwrap().0, 401);
    }

    // Another site's page: refused even with the token.
    let (s, _) = post(
        &url,
        &[
            ("Authorization", auth.as_str()),
            ("Origin", "http://evil.example"),
        ],
        &ping,
    )
    .unwrap();
    assert_eq!(s, 403);

    // Clients come and go; the viewer stays up for the next one.
    let (s, _) = post(&url, &h, &init).unwrap();
    assert_eq!(s, 200);

    // What the agent did is in the access log, which outlives the viewer.
    let (_, body) = post(
        &url,
        &h,
        &json!({"jsonrpc": "2.0", "id": 6, "method": "tools/call",
                "params": {"name": "screenshot", "arguments": {"region": [0, 0, 500, 500]}}}),
    )
    .unwrap();
    assert!(
        body.contains("\"image\""),
        "{}",
        &body[..body.len().min(300)]
    );
    let log = AccessLog::open(dir.path(), &AccessLogConfig::default()).unwrap();
    let mut all = patina_server::wait(log.list(&Filter::default(), 100)).unwrap();
    all.reverse();
    let opened = all.iter().find(|e| e.action == "slide.view").unwrap();
    assert!(!opened.agent, "the person started Patina with the slide");
    assert!(opened.target.is_some());
    let read = all.iter().find(|e| e.action == "command").unwrap();
    assert!(read.agent);
    assert_eq!(read.detail["command"], "state.get");
    let picture = all.iter().find(|e| e.action == "slide.picture").unwrap();
    assert!(picture.agent);
    assert_eq!(picture.target, opened.target);
    assert_eq!(picture.detail["region"], json!([0.0, 0.0, 500.0, 500.0]));
    assert!(log.verify().unwrap().ok);
}
