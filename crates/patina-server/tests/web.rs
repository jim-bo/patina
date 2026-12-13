//! The browser side of the server: cookie sessions with CSRF protection,
//! one-time sign-in links, the web bundle at `/`, and remote MCP scoped by
//! the caller's group permissions.

use std::sync::Arc;

use patina_core::project::{NewSlide, ProjectStore};
use patina_core::{GroupRole, PermissionLevel};
use patina_remote::{ConnectOptions, ServerStore};
use patina_server::server::SessionPolicy;
use patina_server::{Config, Server, auth};
use serde_json::{Value, json};

const PASSWORD: &str = "a good password";

struct T {
    url: String,
    server: Arc<Server>,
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
        server,
        _dir: dir,
        _rt: rt,
    }
}

fn plain(d: &std::path::Path) -> Config {
    Config {
        data_dir: d.to_path_buf(),
        name: "Test".into(),
        ..Config::default()
    }
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .build()
        .into()
}

struct Reply {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Reply {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }
}

fn send(method: &str, url: &str, headers: &[(&str, &str)], body: Option<Value>) -> Reply {
    let a = agent();
    let mut req = ureq::http::Request::builder().method(method).uri(url);
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    let resp = match body {
        Some(b) => a.run(
            req.header("content-type", "application/json")
                .body(b.to_string())
                .unwrap(),
        ),
        None => a.run(req.body(()).unwrap()),
    };
    let mut resp = resp.unwrap();
    let headers = resp
        .headers()
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_str().unwrap_or("").to_owned()))
        .collect();
    Reply {
        status: resp.status().as_u16(),
        headers,
        body: resp.body_mut().read_to_vec().unwrap(),
    }
}

/// The `name=value` part of a Set-Cookie header.
fn cookie_pair(set_cookie: &str) -> String {
    set_cookie.split(';').next().unwrap().to_owned()
}

#[test]
fn browser_sessions_use_httponly_cookies_and_need_the_csrf_header() {
    let t = start(plain);
    let login = json!({"login": "admin", "password": PASSWORD, "client": "test"});
    let url = format!("{}/api/v1/auth/session", t.url);

    // Without the CSRF header a page on another site could sign us in.
    let r = send("POST", &url, &[], Some(login.clone()));
    assert_eq!(r.status, 403);

    let r = send("POST", &url, &[("x-patina-csrf", "1")], Some(login));
    assert_eq!(r.status, 200, "{}", String::from_utf8_lossy(&r.body));
    let set = r.header("set-cookie").unwrap().to_owned();
    assert!(set.starts_with("patina_session="), "{set}");
    for part in ["HttpOnly", "SameSite=Strict", "Path=/", "Max-Age=604800"] {
        assert!(set.contains(part), "{set} lacks {part}");
    }
    assert!(!set.contains("Secure"), "plain HTTP cookie: {set}");
    // The token is in the cookie only, never in the body.
    assert!(r.json()["token"].is_null());
    assert_eq!(r.json()["user"]["login"], "admin");
    assert_eq!(r.header("cache-control"), Some("no-store"));
    let cookie = cookie_pair(&set);

    // Reads work with the cookie alone.
    let me = send(
        "GET",
        &format!("{}/api/v1/me", t.url),
        &[("cookie", &cookie)],
        None,
    );
    assert_eq!(me.status, 200);
    assert_eq!(me.json()["user"]["login"], "admin");

    // Changes need the CSRF header too.
    let new = json!({"name": "web", "level": "private"});
    let projects = format!("{}/api/v1/groups", t.url);
    let r = send("POST", &projects, &[("cookie", &cookie)], Some(new.clone()));
    assert_eq!(r.status, 403);
    assert!(
        r.json()["message"]
            .as_str()
            .unwrap()
            .contains("x-patina-csrf")
    );
    let r = send(
        "POST",
        &projects,
        &[("cookie", &cookie), ("x-patina-csrf", "1")],
        Some(new),
    );
    assert!(
        r.status < 300,
        "{} {}",
        r.status,
        String::from_utf8_lossy(&r.body)
    );

    // Signing out clears the cookie and revokes the session.
    let r = send(
        "DELETE",
        &url,
        &[("cookie", &cookie), ("x-patina-csrf", "1")],
        None,
    );
    assert_eq!(r.status, 204);
    assert!(r.header("set-cookie").unwrap().contains("Max-Age=0"));
    let me = send(
        "GET",
        &format!("{}/api/v1/me", t.url),
        &[("cookie", &cookie)],
        None,
    );
    assert_eq!(me.status, 401);

    // Wrong passwords are refused and audited as usual.
    let bad = json!({"login": "admin", "password": "nope nope nope"});
    let r = send("POST", &url, &[("x-patina-csrf", "1")], Some(bad));
    assert_eq!(r.status, 401);
}

#[test]
fn secure_cookies_use_the_host_prefix() {
    let t = start(|d| Config {
        sessions: SessionPolicy {
            secure: true,
            ..Default::default()
        },
        ..plain(d)
    });
    let r = send(
        "POST",
        &format!("{}/api/v1/auth/session", t.url),
        &[("x-patina-csrf", "1")],
        Some(json!({"login": "admin", "password": PASSWORD})),
    );
    let set = r.header("set-cookie").unwrap();
    assert!(set.starts_with("__Host-patina_session="), "{set}");
    assert!(set.ends_with("; Secure"), "{set}");
}

#[test]
fn sign_in_links_work_once() {
    let t = start(plain);
    let code = t.server.sign_in_code("admin").unwrap();
    let url = format!("{}/api/v1/auth/session", t.url);
    let body = json!({"code": code});
    let r = send("POST", &url, &[("x-patina-csrf", "1")], Some(body.clone()));
    assert_eq!(r.status, 200);
    assert_eq!(r.json()["user"]["login"], "admin");
    let r = send("POST", &url, &[("x-patina-csrf", "1")], Some(body));
    assert_eq!(r.status, 401);
    assert!(
        r.json()["message"]
            .as_str()
            .unwrap()
            .contains("expired or was used")
    );
}

#[test]
fn sessions_end_when_idle_or_expired() {
    let db = patina_server::db::Db::in_memory().unwrap();
    let u = db.create_user("u", "U", None, false).unwrap();
    db.add_session(u.id, "live", "", None, Some(3600)).unwrap();
    db.add_session(u.id, "idle", "", None, Some(0)).unwrap();
    db.add_session(u.id, "old", "", Some("2000-01-01T00:00:00Z"), None)
        .unwrap();
    db.add_token(u.id, "plain", "").unwrap();
    assert!(db.user_for_token("live").unwrap().is_some());
    assert!(db.user_for_token("plain").unwrap().is_some());
    assert!(db.user_for_token("idle").unwrap().is_none());
    assert!(db.user_for_token("old").unwrap().is_none());
}

#[test]
fn schema_1_databases_are_upgraded() {
    let dir = tempfile::tempdir().unwrap();
    {
        let db = patina_server::db::Db::open(dir.path()).unwrap();
        db.create_user("u", "U", None, false).unwrap();
    }
    // Make it look like a schema 1 database: no idle_secs column (schema
    // 2), and no single sign-on management columns (schema 3).
    {
        let c = rusqlite::Connection::open(dir.path().join("server.db")).unwrap();
        c.execute_batch(
            "ALTER TABLE token DROP COLUMN idle_secs;
             ALTER TABLE member DROP COLUMN managed_by;
             ALTER TABLE user DROP COLUMN admin_managed_by;
             UPDATE meta SET value = '1' WHERE key = 'schema_version';",
        )
        .unwrap();
    }
    let db = patina_server::db::Db::open(dir.path()).unwrap();
    let u = db.user_by_login("u").unwrap();
    db.add_session(u.id, "h", "", None, Some(60)).unwrap();
    assert!(db.user_for_token("h").unwrap().is_some());
    assert_eq!(db.admin_managed_by(u.id).unwrap(), None);
}

#[test]
fn serves_the_web_bundle_with_safe_headers() {
    let web = tempfile::tempdir().unwrap();
    std::fs::write(
        web.path().join("index.html"),
        "<!doctype html><title>Patina</title>",
    )
    .unwrap();
    std::fs::write(web.path().join("app.wasm"), b"\0asm").unwrap();
    let root = web.path().to_path_buf();
    let t = start(move |d| Config {
        web_dir: Some(root),
        ..plain(d)
    });
    let r = send("GET", &format!("{}/", t.url), &[], None);
    assert_eq!(r.status, 200);
    assert!(String::from_utf8_lossy(&r.body).contains("Patina"));
    assert_eq!(r.header("x-frame-options"), Some("DENY"));
    assert_eq!(r.header("x-content-type-options"), Some("nosniff"));
    let r = send("GET", &format!("{}/app.wasm", t.url), &[], None);
    assert_eq!(r.header("content-type"), Some("application/wasm"));
    // Big files are compressed for clients that ask (ureq here does not
    // decode gzip, so only the negotiation is checked).
    std::fs::write(web.path().join("big.js"), "x".repeat(4096)).unwrap();
    let r = send("GET", &format!("{}/big.js", t.url), &[], None);
    assert_eq!(r.header("vary"), Some("accept-encoding"));
    // The API still answers, and unknown API paths are not the web page.
    let r = send("GET", &format!("{}/api/v1/server", t.url), &[], None);
    assert_eq!(r.json()["name"], "Test");
}

fn mcp(t: &T, token: &str, body: Value) -> Value {
    let auth = format!("Bearer {token}");
    let r = send(
        "POST",
        &format!("{}/mcp", t.url),
        &[("authorization", &auth)],
        Some(body),
    );
    assert_eq!(r.status, 200, "{}", String::from_utf8_lossy(&r.body));
    r.json()
}

fn call(t: &T, token: &str, name: &str, args: Value) -> Value {
    mcp(
        t,
        token,
        json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": args}}),
    )["result"]
        .clone()
}

#[test]
fn remote_mcp_acts_as_the_user_with_their_permissions() {
    let t = start(plain);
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
    let carol = ServerStore::login(&t.url, "carol", PASSWORD, &opts).unwrap();
    let p = alice
        .create_project("Biopsies", "", Some("lab"))
        .unwrap()
        .info
        .id;
    let s = pollster::block_on(alice.add_slide(
        &p,
        NewSlide {
            name: "demo".into(),
            uri: "patina:demo".into(),
            ..Default::default()
        },
    ))
    .unwrap();
    let f = json!({"type": "Feature", "id": "a1",
        "geometry": {"type": "Point", "coordinates": [1.0, 2.0]},
        "properties": {"objectType": "annotation"}});
    let rev = pollster::block_on(alice.save_annotations(
        &p,
        &s,
        json!({"type": "FeatureCollection", "features": [f]}),
        0,
    ))
    .unwrap();

    // The handshake and tool list.
    let init = mcp(
        &t,
        bob.token(),
        json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {"protocolVersion": "2025-06-18"}}),
    );
    assert_eq!(init["result"]["protocolVersion"], "2025-06-18");
    let tools = mcp(
        &t,
        bob.token(),
        json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}),
    );
    let names: Vec<&str> = tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"save_annotations") && names.contains(&"get_tile"));

    // bob sees alice's project, reads its pixels and annotations...
    let listed = call(&t, bob.token(), "list_projects", json!({}));
    assert!(
        listed["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("Biopsies")
    );
    let tile = call(
        &t,
        bob.token(),
        "get_tile",
        json!({"project": p, "slide": s, "level": 0, "col": 0, "row": 0}),
    );
    assert_eq!(tile["content"][0]["type"], "image");
    assert_eq!(tile["content"][0]["mimeType"], "image/jpeg");
    let ann = call(
        &t,
        bob.token(),
        "get_annotations",
        json!({"project": p, "slide": s}),
    );
    assert_eq!(ann["structuredContent"]["revision"], rev);

    // ...may add his own annotation, but not move alice's.
    let mut moved = f.clone();
    moved["geometry"]["coordinates"] = json!([5.0, 5.0]);
    let r = call(
        &t,
        bob.token(),
        "save_annotations",
        json!({"project": p, "slide": s,
        "features": {"type": "FeatureCollection", "features": [moved]}, "base_revision": rev}),
    );
    assert_eq!(r["isError"], true, "{r}");
    assert!(
        r["content"][0]["text"].as_str().unwrap().contains("alice"),
        "{r}"
    );
    let mine = json!({"type": "Feature", "id": "b1",
        "geometry": {"type": "Point", "coordinates": [3.0, 4.0]},
        "properties": {"objectType": "annotation"}});
    let r = call(
        &t,
        bob.token(),
        "save_annotations",
        json!({"project": p, "slide": s,
        "features": {"type": "FeatureCollection", "features": [f, mine]}, "base_revision": rev}),
    );
    assert!(r["isError"].is_null(), "{r}");

    // carol is not in the group: the project does not exist for her.
    let r = call(&t, carol.token(), "list_slides", json!({"project": p}));
    assert_eq!(r["isError"], true);
    let listed = call(&t, carol.token(), "list_projects", json!({}));
    assert!(
        !listed["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("Biopsies")
    );

    // No credentials: 401 with a challenge. Another site's page: refused.
    let r = send(
        "POST",
        &format!("{}/mcp", t.url),
        &[],
        Some(json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"})),
    );
    assert_eq!(r.status, 401);
    assert!(r.header("www-authenticate").unwrap().starts_with("Bearer"));
    let auth = format!("Bearer {}", bob.token());
    let r = send(
        "POST",
        &format!("{}/mcp", t.url),
        &[("authorization", &auth), ("origin", "https://evil.example")],
        Some(json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"})),
    );
    assert_eq!(r.status, 403);
    // Notifications get 202 and no body.
    let r = send(
        "POST",
        &format!("{}/mcp", t.url),
        &[("authorization", &auth)],
        Some(json!({"jsonrpc": "2.0", "method": "notifications/initialized"})),
    );
    assert_eq!(r.status, 202);
}

#[test]
fn multichannel_tiles_send_only_the_channels_asked_for() {
    use patina_core::{TileData, TileKey, TileSource};
    let t = start(plain);
    let opts = ConnectOptions::default();
    let admin = ServerStore::login(&t.url, "admin", PASSWORD, &opts).unwrap();
    admin.create_group("lab", PermissionLevel::Private).unwrap();
    let p = admin
        .create_project("Multiplex", "", Some("lab"))
        .unwrap()
        .info
        .id;
    let s = pollster::block_on(admin.add_slide(
        &p,
        NewSlide {
            name: "mx".into(),
            uri: "patina:demo-multiplex".into(),
            ..Default::default()
        },
    ))
    .unwrap();
    let base = format!("{}/api/v1/projects/{p}/slides/{s}", t.url);
    let auth = format!("Bearer {}", admin.token());
    let h = [("authorization", auth.as_str())];
    let channels_of = |r: &Reply| match patina_core::wire::decode_channels(&r.body).unwrap().data {
        TileData::Channels { channels, .. } => channels,
        _ => panic!("not a channel tile"),
    };
    let some = send("GET", &format!("{base}/tiles/4/0/0?c=0,2"), &h, None);
    assert_eq!(some.status, 200);
    assert_eq!(
        some.header("content-type"),
        Some(patina_core::wire::CHANNELS_MIME)
    );
    assert_eq!(channels_of(&some), vec![0, 2]);
    let all = send("GET", &format!("{base}/tiles/4/0/0"), &h, None);
    assert_eq!(channels_of(&all).len(), 6);
    assert!(all.body.len() > some.body.len());
    let bad = send("GET", &format!("{base}/tiles/4/0/0?c=0,x"), &h, None);
    assert_eq!(bad.status, 400);

    // The client asks for the same (the browser build's tile URLs too,
    // which e2e/web.mjs covers).
    let source = admin.open_slide(&base).unwrap();
    let tile = pollster::block_on(source.tile_channels(TileKey::new(4, 0, 0), &[1])).unwrap();
    assert!(matches!(tile.data, TileData::Channels { ref channels, .. } if channels == &[1]));
}

#[test]
fn slides_without_detections_answer_204() {
    let t = start(plain);
    let opts = ConnectOptions::default();
    let admin = ServerStore::login(&t.url, "admin", PASSWORD, &opts).unwrap();
    admin.create_group("lab", PermissionLevel::Private).unwrap();
    let p = admin.create_project("D", "", Some("lab")).unwrap().info.id;
    let s = pollster::block_on(admin.add_slide(
        &p,
        NewSlide {
            name: "demo".into(),
            uri: "patina:demo".into(),
            ..Default::default()
        },
    ))
    .unwrap();
    let auth = format!("Bearer {}", admin.token());
    let r = send(
        "GET",
        &format!("{}/api/v1/projects/{p}/slides/{s}/detections", t.url),
        &[("authorization", auth.as_str())],
        None,
    );
    assert_eq!(r.status, 204);
    let none = pollster::block_on(admin.load_detections(&p, &s)).unwrap();
    assert!(none.is_none());
}

#[test]
fn signed_in_callers_can_make_a_sign_in_link() {
    let t = start(plain);
    let opts = ConnectOptions::default();
    let admin = ServerStore::login(&t.url, "admin", PASSWORD, &opts).unwrap();
    let auth = format!("Bearer {}", admin.token());
    let url = format!("{}/api/v1/auth/sign-in-link", t.url);
    assert_eq!(send("POST", &url, &[], None).status, 401);
    let r = send("POST", &url, &[("authorization", auth.as_str())], None);
    assert_eq!(r.status, 200);
    let code = r.json()["code"].as_str().unwrap().to_owned();
    assert_eq!(r.json()["path"], format!("/#sign-in={code}"));
    let session = format!("{}/api/v1/auth/session", t.url);
    let body = json!({"code": code});
    let ok = send(
        "POST",
        &session,
        &[("x-patina-csrf", "1")],
        Some(body.clone()),
    );
    assert_eq!(ok.status, 200);
    assert_eq!(ok.json()["user"]["login"], "admin");
    let again = send("POST", &session, &[("x-patina-csrf", "1")], Some(body));
    assert_eq!(again.status, 401);
}
