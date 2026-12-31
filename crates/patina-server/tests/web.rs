//! The browser side of the server: cookie sessions with CSRF protection,
//! one-time sign-in links, the web bundle at `/app/`, and remote MCP scoped by
//! the caller's group permissions.

use std::collections::HashMap;
use std::sync::Arc;

use patina_core::project::{NewSlide, ProjectStore};
use patina_core::{GroupRole, PermissionLevel};
use patina_remote::{ConnectOptions, ServerStore};
use patina_server::server::SessionPolicy;
use patina_server::{Config, Server, auth};
use serde_json::{Value, json};

macro_rules! b {
    ($e:expr) => {
        pollster::block_on($e)
    };
}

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
    let code = patina_server::wait(t.server.sign_in_code("admin")).unwrap();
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
    let u = patina_server::wait(db.create_user("u", "U", None, false)).unwrap();
    patina_server::wait(db.add_session(u.id, "live", "", None, Some(3600))).unwrap();
    patina_server::wait(db.add_session(u.id, "idle", "", None, Some(0))).unwrap();
    patina_server::wait(db.add_session(u.id, "old", "", Some("2000-01-01T00:00:00Z"), None))
        .unwrap();
    patina_server::wait(db.add_token(u.id, "plain", "")).unwrap();
    assert!(
        patina_server::wait(db.user_for_token("live"))
            .unwrap()
            .is_some()
    );
    assert!(
        patina_server::wait(db.user_for_token("plain"))
            .unwrap()
            .is_some()
    );
    assert!(
        patina_server::wait(db.user_for_token("idle"))
            .unwrap()
            .is_none()
    );
    assert!(
        patina_server::wait(db.user_for_token("old"))
            .unwrap()
            .is_none()
    );
}

/// N41: a token the server never issued said "the sign-in has expired".
#[test]
fn a_wrong_token_is_not_an_expired_one() {
    let t = start(plain);
    let u = patina_server::wait(t.server.db.user_by_login("admin")).unwrap();
    patina_server::wait(t.server.db.add_session(
        u.id,
        &patina_server::auth::token_hash("old"),
        "",
        Some("2000-01-01T00:00:00Z"),
        None,
    ))
    .unwrap();
    let ask = |token: &str| {
        let r = send(
            "GET",
            &format!("{}/api/v1/projects", t.url),
            &[("authorization", &format!("Bearer {token}"))],
            None,
        );
        assert_eq!(r.status, 401);
        r.json()["message"].as_str().unwrap().to_owned()
    };
    assert!(ask("typo").contains("invalid token"), "{}", ask("typo"));
    assert!(ask("old").contains("expired"), "{}", ask("old"));
}

#[test]
fn schema_1_databases_are_upgraded() {
    let dir = tempfile::tempdir().unwrap();
    {
        let db = patina_server::db::Db::open(dir.path()).unwrap();
        patina_server::wait(db.create_user("u", "U", None, false)).unwrap();
    }
    // Make it look like a schema 1 database: no idle_secs column (schema
    // 2), no single sign-on management columns (schema 3), and no `via`
    // on annotation revisions (schema 4).
    {
        let c = rusqlite::Connection::open(dir.path().join("server.db")).unwrap();
        c.execute_batch(
            "ALTER TABLE token DROP COLUMN idle_secs;
             ALTER TABLE member DROP COLUMN managed_by;
             ALTER TABLE user DROP COLUMN admin_managed_by;
             ALTER TABLE annotation_revision DROP COLUMN via;
             UPDATE meta SET value = '1' WHERE key = 'schema_version';",
        )
        .unwrap();
    }
    let db = patina_server::db::Db::open(dir.path()).unwrap();
    let u = patina_server::wait(db.user_by_login("u")).unwrap();
    patina_server::wait(db.add_session(u.id, "h", "", None, Some(60))).unwrap();
    assert!(
        patina_server::wait(db.user_for_token("h"))
            .unwrap()
            .is_some()
    );
    assert_eq!(
        patina_server::wait(db.admin_managed_by(u.id)).unwrap(),
        None
    );
    patina_server::wait(db.add_revision("p", "s", 1, "u", Some("agent"), 0, "{}")).unwrap();
    assert_eq!(
        patina_server::wait(db.revisions("p", "s")).unwrap()[0]
            .via
            .as_deref(),
        Some("agent")
    );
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
    let r = send("GET", &format!("{}/app/", t.url), &[], None);
    assert_eq!(r.status, 200);
    assert!(String::from_utf8_lossy(&r.body).contains("Patina"));
    assert_eq!(r.header("x-frame-options"), Some("DENY"));
    assert_eq!(r.header("x-content-type-options"), Some("nosniff"));
    let r = send("GET", &format!("{}/app/app.wasm", t.url), &[], None);
    assert_eq!(r.header("content-type"), Some("application/wasm"));
    // Big files are compressed for clients that ask (ureq here does not
    // decode gzip, so only the negotiation is checked).
    std::fs::write(web.path().join("big.js"), "x".repeat(4096)).unwrap();
    let r = send("GET", &format!("{}/app/big.js", t.url), &[], None);
    assert_eq!(r.header("vary"), Some("accept-encoding"));
    // The API still answers, and unknown API paths are not the web page.
    let r = send("GET", &format!("{}/api/v1/server", t.url), &[], None);
    assert_eq!(r.json()["name"], "Test");
}

#[test]
fn app_is_the_html_shell_when_the_build_has_one() {
    let web = tempfile::tempdir().unwrap();
    std::fs::write(
        web.path().join("index.html"),
        "<!doctype html><title>Patina</title><p>classic</p>",
    )
    .unwrap();
    std::fs::create_dir(web.path().join("shell")).unwrap();
    std::fs::write(
        web.path().join("shell/index.html"),
        "<!doctype html><title>Patina</title><p>shell</p>",
    )
    .unwrap();
    let root = web.path().to_path_buf();
    let t = start(move |d| Config {
        web_dir: Some(root),
        ..plain(d)
    });
    let body = |path: &str| {
        let r = send("GET", &format!("{}{path}", t.url), &[], None);
        assert_eq!(r.status, 200, "{path}");
        String::from_utf8_lossy(&r.body).into_owned()
    };
    // /app/ is the shell, as is /app/index.html (the shell looks for the
    // wasm there first); the classic viewer moved.
    assert!(body("/app/").contains("shell"));
    assert!(body("/app/index.html").contains("shell"));
    assert!(body("/app/shell/").contains("shell"));
    let classic = body("/app/classic.html");
    assert!(classic.contains("classic"), "{classic}");
    let r = send("GET", &format!("{}/app/", t.url), &[], None);
    assert_eq!(r.header("cache-control"), Some("no-cache"));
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
fn remote_mcp_refuses_changing_or_deleting_locked_annotations() {
    let t = start(plain);
    let opts = ConnectOptions::default();
    let admin = ServerStore::login(&t.url, "admin", PASSWORD, &opts).unwrap();
    admin.create_user("alice", PASSWORD, false).unwrap();
    let g = admin
        .create_group("lab", PermissionLevel::ReadAnnotate)
        .unwrap();
    admin.set_member(g.id, "alice", GroupRole::Member).unwrap();
    let alice = ServerStore::login(&t.url, "alice", PASSWORD, &opts).unwrap();
    let p = alice
        .create_project("Locked", "", Some("lab"))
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
    let locked = json!({
        "type": "Feature",
        "id": "a1",
        "geometry": {"type": "Point", "coordinates": [1.0, 2.0]},
        "properties": {
            "objectType": "annotation",
            "isLocked": true,
            "classification": {"name": "Tumor"}
        }
    });
    let rev = pollster::block_on(alice.save_annotations(
        &p,
        &s,
        json!({"type": "FeatureCollection", "features": [locked.clone()]}),
        0,
    ))
    .unwrap();

    // Changing class on a locked annotation over MCP is refused.
    let mut stroma = locked.clone();
    stroma["properties"]["classification"] = json!({"name": "Stroma"});
    let r = call(
        &t,
        alice.token(),
        "save_annotations",
        json!({
            "project": p,
            "slide": s,
            "features": {"type": "FeatureCollection", "features": [stroma.clone()]},
            "base_revision": rev
        }),
    );
    assert_eq!(r["isError"], true, "{r}");
    assert!(
        r["content"][0]["text"].as_str().unwrap().contains("locked"),
        "{r}"
    );

    // Deleting a locked annotation over MCP is refused.
    let r = call(
        &t,
        alice.token(),
        "save_annotations",
        json!({
            "project": p,
            "slide": s,
            "features": {"type": "FeatureCollection", "features": []},
            "base_revision": rev
        }),
    );
    assert_eq!(r["isError"], true, "{r}");
    assert!(
        r["content"][0]["text"].as_str().unwrap().contains("locked"),
        "{r}"
    );

    // Stored annotation is still Tumor, locked, at the original revision.
    let ann = call(
        &t,
        alice.token(),
        "get_annotations",
        json!({"project": p, "slide": s}),
    );
    assert_eq!(ann["structuredContent"]["revision"], rev);
    assert_eq!(
        ann["structuredContent"]["features"]["features"][0]["properties"]["classification"]["name"],
        "Tumor"
    );
    assert_eq!(
        ann["structuredContent"]["features"]["features"][0]["properties"]["isLocked"],
        true
    );

    // Unlocking first succeeds, and then changing class succeeds.
    let mut unlocked = locked;
    unlocked["properties"]["isLocked"] = json!(false);
    let r = call(
        &t,
        alice.token(),
        "save_annotations",
        json!({
            "project": p,
            "slide": s,
            "features": {"type": "FeatureCollection", "features": [unlocked.clone()]},
            "base_revision": rev
        }),
    );
    assert!(r["isError"].is_null(), "{r}");
    let rev2 = r["structuredContent"]["revision"].as_u64().unwrap();

    unlocked["properties"]["classification"] = json!({"name": "Stroma"});
    let r = call(
        &t,
        alice.token(),
        "save_annotations",
        json!({
            "project": p,
            "slide": s,
            "features": {"type": "FeatureCollection", "features": [unlocked]},
            "base_revision": rev2
        }),
    );
    assert!(r["isError"].is_null(), "{r}");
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
fn remote_mcp_sets_up_a_study() {
    let slides = tempfile::tempdir().unwrap();
    let root = slides.path().to_path_buf();
    let a1 = tiny_zarr(&root, "C1-A1.ome.zarr");
    let a2 = tiny_zarr(&root, "C1-A2.ome.zarr");
    let b1 = tiny_zarr(&root, "C2-B1.ome.zarr");
    let missing = root.join("nope.svs").to_string_lossy().into_owned();
    let roots = vec![root.clone()];
    // The PHI check is off here, so the statuses below are only what
    // people and agents set; `phi_check_on_add` tests the check.
    let t = start(move |d| Config {
        slide_roots: roots,
        phi: patina_server::phi::PhiConfig {
            check_on_add: false,
            ..Default::default()
        },
        ..plain(d)
    });
    let opts = ConnectOptions::default();
    let admin = ServerStore::login(&t.url, "admin", PASSWORD, &opts).unwrap();
    for u in ["alice", "bob"] {
        admin.create_user(u, PASSWORD, false).unwrap();
    }
    let g = admin
        .create_group("lab", PermissionLevel::ReadAnnotate)
        .unwrap();
    admin.set_member(g.id, "alice", GroupRole::Member).unwrap();
    admin.set_member(g.id, "bob", GroupRole::Member).unwrap();
    let alice = ServerStore::login(&t.url, "alice", PASSWORD, &opts).unwrap();
    let bob = ServerStore::login(&t.url, "bob", PASSWORD, &opts).unwrap();
    let (at, bt) = (alice.token(), bob.token());
    let ok = |r: &Value| assert!(r["isError"].is_null(), "{r}");
    let err = |r: &Value| {
        assert_eq!(r["isError"], true, "{r}");
        r["content"][0]["text"].as_str().unwrap().to_owned()
    };

    // An agent makes the project and finds the files.
    let r = call(
        &t,
        at,
        "create_project",
        json!({"name": "PHI review", "description": "cases for review", "group": "lab"}),
    );
    ok(&r);
    let p = r["structuredContent"]["id"].as_str().unwrap().to_owned();
    let r = call(&t, at, "list_server_files", json!({}));
    ok(&r);
    let r = call(
        &t,
        at,
        "list_server_files",
        json!({"dir": root.to_str().unwrap()}),
    );
    let listed = r["content"][0]["text"].as_str().unwrap();
    assert!(listed.contains("C1-A2.ome.zarr"), "{listed}");

    // Registers the cases into a dataset, queued for review.
    let entries = json!([
        {"path": a1, "case": "C1", "metadata": {"Stain": "H&E"}},
        {"path": a2, "case": "C1", "name": "C1 second"},
        {"path": b1, "case": "C2"},
        {"path": missing, "case": "C3"},
        {"path": "/etc/passwd"},
    ]);
    let args =
        json!({"project": p, "slides": entries, "dataset": "Batch 1", "tags": ["needs-review"]});
    let r = call(&t, at, "register_slides", args.clone());
    ok(&r);
    let out = &r["structuredContent"];
    assert_eq!(out["added"], 3, "{out}");
    assert_eq!(out["failed"], 2, "{out}");
    assert_eq!(out["dataset"]["name"], "Batch 1");
    assert_eq!(out["dataset"]["slide_count"], 3, "{out}");
    assert_eq!(out["slides"][1]["name"], "C1 second");
    assert!(
        out["slides"][4]["error"]
            .as_str()
            .unwrap()
            .contains("outside"),
        "{out}"
    );
    let s1 = out["slides"][0]["id"].as_str().unwrap().to_owned();
    let s3 = out["slides"][2]["id"].as_str().unwrap().to_owned();

    // A retry reuses the slides rather than adding them twice.
    let r = call(&t, at, "register_slides", args);
    assert_eq!(r["structuredContent"]["added"], 0, "{r}");
    assert_eq!(r["structuredContent"]["existing"], 3, "{r}");
    assert_eq!(r["structuredContent"]["dataset"]["slide_count"], 3, "{r}");
    let listed = alice.server_projects().unwrap();
    let mine = listed.iter().find(|x| x.info.id == p).unwrap();
    assert_eq!(mine.info.description, "cases for review");
    assert_eq!(b!(alice.list_slides(&p)).unwrap().len(), 3);
    let slide = b!(alice.get_slide(&p, &s1)).unwrap();
    let kv = serde_json::to_string(&slide).unwrap();
    assert!(kv.contains("\"Case\"") && kv.contains("C1"), "{kv}");
    assert!(kv.contains("Stain") && kv.contains("needs-review"), "{kv}");
    let tags = call(&t, at, "list_tags", json!({"project": p}));
    assert!(
        tags["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("needs-review")
    );

    // Too many in one call is refused outright.
    let many: Vec<Value> = (0..201).map(|_| json!({"path": a1})).collect();
    let e = err(&call(
        &t,
        at,
        "register_slides",
        json!({"project": p, "slides": many}),
    ));
    assert!(e.contains("smaller batches"), "{e}");

    // N40: a call where every file fails leaves no empty dataset.
    let r = call(
        &t,
        at,
        "register_slides",
        json!({"project": p, "slides": [{"path": "nope.svs"}], "dataset": "Never made"}),
    );
    assert!(r.to_string().contains("nope.svs"), "{r}");
    let ds = call(&t, at, "list_datasets", json!({"project": p}));
    let text = ds["content"][0]["text"].as_str().unwrap();
    assert!(!text.contains("Never made"), "{text}");

    // N47: a mistyped or unknown argument is an error, not ignored.
    let e = err(&call(
        &t,
        at,
        "tag_slides",
        json!({"project": p, "slides": [s1], "add": ["x"], "bogus": true}),
    ));
    assert!(e.contains("unknown argument bogus"), "{e}");
    let e = err(&call(&t, at, "list_slides", json!({"projet": p})));
    assert!(e.contains("did you mean project?"), "{e}");

    // bob may annotate but not organise: he cannot register slides...
    let e = err(&call(
        &t,
        bt,
        "register_slides",
        json!({"project": p, "slides": [{"path": b1}]}),
    ));
    assert!(e.contains("cannot change"), "{e}");

    // PHI status: every slide starts unknown; anyone who annotates can
    // tighten it, nobody can clear it by hand.
    let r = call(&t, at, "phi_status", json!({"project": p}));
    let st: Value = serde_json::from_str(r["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(st.as_array().unwrap().len(), 3);
    assert!(st.as_array().unwrap().iter().all(|x| x["phi"] == "unknown"));
    ok(&call(
        &t,
        bt,
        "set_phi",
        json!({"project": p, "slides": [s3], "state": "flagged", "reason": "name on the label"}),
    ));
    let e = err(&call(
        &t,
        at,
        "set_phi",
        json!({"project": p, "slides": [s1], "state": "no_findings"}),
    ));
    assert!(e.contains("PHI check"), "{e}");
    let r = call(&t, at, "phi_status", json!({"project": p}));
    let text = r["content"][0]["text"].as_str().unwrap();
    let st: Value = serde_json::from_str(text).unwrap();
    let flagged = st
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["slide"] == s3.as_str())
        .unwrap();
    assert_eq!(flagged["phi"], "flagged");
    assert_eq!(flagged["set_by"], "bob");

    // N26: a person's contains_phi is not loosened back to flagged by an
    // agent (MCP), nor by hand without the right to organise.
    ok(&call(
        &t,
        bt,
        "set_phi",
        json!({"project": p, "slides": [s3], "state": "contains_phi", "reason": "confirmed"}),
    ));
    let e = err(&call(
        &t,
        at,
        "set_phi",
        json!({"project": p, "slides": [s3], "state": "flagged"}),
    ));
    assert!(e.contains("only tighten"), "{e}");
    assert_eq!(phi_states(&t, at, &p)[&s3]["phi"], "contains_phi");
    assert_eq!(phi_states(&t, at, &p)[&s3]["standing"], "contains_phi");
    let url = format!("{}/api/v1/projects/{p}/phi", t.url);
    for (who, want) in [(bt, 403), (at, 200)] {
        let auth = format!("Bearer {who}");
        let r = send(
            "PUT",
            &url,
            &[("authorization", &auth), ("x-patina-csrf", "1")],
            Some(json!({"slides": [s3], "state": "flagged"})),
        );
        assert_eq!(r.status, want, "{}", String::from_utf8_lossy(&r.body));
    }

    // The API refuses clearing states too, and `unknown` needs organise.
    for (who, state, want) in [
        (at, "deidentified", 403),
        (bt, "unknown", 403),
        (at, "unknown", 200),
        (at, "bogus", 400),
    ] {
        let auth = format!("Bearer {who}");
        let r = send(
            "PUT",
            &url,
            &[("authorization", &auth), ("x-patina-csrf", "1")],
            Some(json!({"slides": [s3], "state": state})),
        );
        assert_eq!(
            r.status,
            want,
            "{state}: {}",
            String::from_utf8_lossy(&r.body)
        );
    }

    // Everything is in the project's audit log, under alice's and bob's names.
    let r = call(&t, at, "audit_log", json!({"project": p}));
    let log = r["content"][0]["text"].as_str().unwrap();
    for a in [
        "project_create",
        "dataset_create",
        "slides_register",
        "phi_set",
    ] {
        assert!(log.contains(a), "{a} missing from {log}");
    }
    assert!(log.contains("name on the label"), "{log}");
}

/// Each slide's PHI status, by slide id.
fn phi_states(t: &T, token: &str, p: &str) -> HashMap<String, Value> {
    let r = call(t, token, "phi_status", json!({"project": p}));
    let st: Vec<Value> = serde_json::from_str(r["content"][0]["text"].as_str().unwrap()).unwrap();
    st.into_iter()
        .map(|x| (x["slide"].as_str().unwrap().to_owned(), x))
        .collect()
}

#[test]
fn phi_check_on_add() {
    let slides = tempfile::tempdir().unwrap();
    let root = slides.path().to_path_buf();
    // Made-up slides: an SVS with invented PHI in its metadata, file name
    // and label, and a tiny OME-Zarr with nothing in it.
    let truth = patina_phi::corpus::make(&root.join("svs"), 1, 3).expect("synthetic slide");
    let svs = truth[0].file.to_string_lossy().into_owned();
    let zarr = tiny_zarr(&root, "plain.ome.zarr");
    let roots = vec![root.clone()];
    let t = start(move |d| Config {
        slide_roots: roots,
        ..plain(d)
    });
    let opts = ConnectOptions::default();
    let admin = ServerStore::login(&t.url, "admin", PASSWORD, &opts).unwrap();
    let at = admin.token();
    admin
        .create_group("lab", PermissionLevel::ReadAnnotate)
        .unwrap();
    let r = call(
        &t,
        at,
        "create_project",
        json!({"name": "Check", "group": "lab"}),
    );
    let p = r["structuredContent"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("{r}"))
        .to_owned();
    let r = call(
        &t,
        at,
        "register_slides",
        json!({"project": p, "slides": [{"path": svs}, {"path": zarr}]}),
    );
    assert_eq!(r["structuredContent"]["added"], 2, "{r}");
    let s_svs = r["structuredContent"]["slides"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let s_zarr = r["structuredContent"]["slides"][1]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    // The background job sets each slide's status.
    let mut states = HashMap::new();
    for _ in 0..600 {
        states = phi_states(&t, at, &p);
        if states.values().all(|x| x["phi"] != "unknown") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert_eq!(states[&s_svs]["phi"], "flagged", "{states:?}");
    assert_eq!(states[&s_svs]["set_by"], patina_server::phi::CHECKER);
    assert_ne!(states[&s_zarr]["phi"], "unknown", "{states:?}");

    // The result stays with the slide: masked report, review tag.
    let slide = b!(admin.get_slide(&p, &s_svs)).unwrap();
    assert!(slide.tags.iter().any(|t| t == "needs-review"), "{slide:?}");
    let report = slide
        .metadata
        .iter()
        .find(|kv| kv.source == "phi" && kv.key == "PHI report")
        .expect("report kept");
    for planted in &truth[0].planted {
        if planted.value.len() >= 4 {
            assert!(!report.value.contains(&planted.value), "{}", planted.value);
        }
    }

    // A person's verdict stands when the check runs again.
    let auth = format!("Bearer {at}");
    let r = send(
        "PUT",
        &format!("{}/api/v1/projects/{p}/phi", t.url),
        &[("authorization", &auth), ("x-patina-csrf", "1")],
        Some(json!({"slides": [s_svs], "state": "contains_phi"})),
    );
    assert_eq!(r.status, 200);
    let r = call(
        &t,
        at,
        "phi_check",
        json!({"project": p, "slides": [s_svs]}),
    );
    assert!(r["isError"].is_null(), "{r}");
    let job = r["structuredContent"]["id"].as_str().unwrap().to_owned();
    for _ in 0..600 {
        let r = call(&t, at, "job_status", json!({"job": job}));
        if r["structuredContent"]["state"] == "done" {
            assert_eq!(
                r["structuredContent"]["result"]["slides"][0]["phi"], "contains_phi",
                "{r}"
            );
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert_eq!(phi_states(&t, at, &p)[&s_svs]["phi"], "contains_phi");
    let r = call(&t, at, "audit_log", json!({"project": p}));
    assert!(
        r["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("phi_check")
    );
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

    // View tiles: 8-bit JPEG per channel, close to the raw values and
    // much smaller.
    let view = send(
        "GET",
        &format!("{base}/tiles/4/0/0?c=0,2&enc=view"),
        &h,
        None,
    );
    assert_eq!(view.status, 200);
    assert_eq!(
        view.header("content-type"),
        Some(patina_core::wire::VIEW_MIME)
    );
    let v = patina_core::wire::ViewTile::decode(&view.body).unwrap();
    assert_eq!(
        v.channels.iter().map(|c| c.index).collect::<Vec<_>>(),
        [0, 2]
    );
    assert!(
        view.body.len() * 3 < some.body.len(),
        "{} vs {}",
        view.body.len(),
        some.body.len()
    );
    let back = v
        .to_tile(|j| Ok(image::load_from_memory(j).unwrap().into_luma8().into_raw()))
        .unwrap();
    let (
        TileData::Channels {
            planes: got,
            pixel_type,
            ..
        },
        TileData::Channels { planes: raw, .. },
    ) = (
        back.data,
        patina_core::wire::decode_channels(&some.body).unwrap().data,
    )
    else {
        panic!()
    };
    for (g, r) in got.iter().zip(&raw) {
        let (mut err, mut n) = (0f64, 0f64);
        for i in 0..g.len() / pixel_type.bytes() {
            err += f64::from((pixel_type.sample(g, i) - pixel_type.sample(r, i)).abs());
            n += 1.0;
        }
        let top = f64::from(v.channels[0].scale.top.max(v.channels[1].scale.top));
        assert!(err / n < top * 0.02, "mean error {} of {top}", err / n);
    }
    // Every request for the image agrees on each channel's scale.
    let one = send("GET", &format!("{base}/tiles/3/0/0?c=2&enc=view"), &h, None);
    let one = patina_core::wire::ViewTile::decode(&one.body).unwrap();
    assert_eq!(one.channels[0].scale, v.channels[1].scale);
    let bad = send("GET", &format!("{base}/tiles/4/0/0?c=0&enc=webp"), &h, None);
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
    assert_eq!(r.json()["path"], format!("/app/#sign-in={code}"));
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

/// Slides streamed from a public dataset are not checked for PHI unless
/// asked: they start public_source, which nobody can set by hand. Asked to
/// check, the server checks them as any other slide; a file on the server
/// is checked whatever the source says. Streams two TCGA-UVM slides from
/// tcga-2-open, so it runs with `PATINA_NETWORK_TESTS=1`; the
/// rules themselves are tested offline in patina-core and patina-project.
#[test]
fn public_dataset_slides_skip_the_phi_check_unless_asked() {
    if std::env::var_os("PATINA_NETWORK_TESTS").is_none() {
        eprintln!("skipped: set PATINA_NETWORK_TESTS=1 to stream TCGA slides");
        return;
    }
    // TCGA's Aperio headers name a scan date, user and scanner, so a check
    // flags every TCGA slide.
    let a = "s3://tcga-2-open/ef714ed2-53c7-4e8e-966e-572b2309497a/TCGA-WC-A885-01Z-00-DX1.E38A80BB-5313-4ED5-8818-C5CC21365E16.svs";
    let b = "s3://tcga-2-open/00e1b43d-6217-47f5-bb65-57bc7b8b5fb4/TCGA-V4-A9EY-01Z-00-DX1.685E5631-DF28-479B-AB4A-20B2BF07E97D.svs";
    let slides = tempfile::tempdir().unwrap();
    let root = slides.path().to_path_buf();
    let zarr = tiny_zarr(&root, "local.ome.zarr");
    let roots = vec![root.clone()];
    let t = start(move |d| Config {
        slide_roots: roots,
        ..plain(d)
    });
    let opts = ConnectOptions::default();
    let admin = ServerStore::login(&t.url, "admin", PASSWORD, &opts).unwrap();
    let at = admin.token();
    let r = call(&t, at, "create_project", json!({"name": "Public"}));
    let p = r["structuredContent"]["id"].as_str().unwrap().to_owned();
    let r = call(
        &t,
        at,
        "register_slides",
        json!({"project": p, "source": "catalog:demo", "slides": [
            {"path": a, "case": "TCGA-WC-A885"},
            {"path": zarr},
        ]}),
    );
    assert_eq!(r["structuredContent"]["added"], 2, "{r}");
    let public = r["structuredContent"]["slides"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let local = r["structuredContent"]["slides"][1]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        r["structuredContent"]["slides"][0]["public_source"], true,
        "{r}"
    );
    assert!(
        r["structuredContent"]["slides"][1]["public_source"].is_null(),
        "{r}"
    );
    // Asked to check.
    let r = call(
        &t,
        at,
        "register_slides",
        json!({"project": p, "source": "catalog:demo", "phi_check": true, "slides": [
            {"path": b},
        ]}),
    );
    let checked = r["structuredContent"]["slides"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let mut states = HashMap::new();
    for _ in 0..600 {
        states = phi_states(&t, at, &p);
        if states[&local]["phi"] != "unknown" && states[&checked]["phi"] != "unknown" {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert_eq!(states[&public]["phi"], "public_source", "{states:?}");
    assert_eq!(states[&public]["set_by"], "admin");
    assert_eq!(states[&checked]["phi"], "flagged", "{states:?}");
    assert_ne!(
        states[&local]["phi"], "public_source",
        "a server file is checked"
    );
    assert_ne!(states[&local]["phi"], "unknown");

    // Nobody marks a slide public by hand.
    let auth = format!("Bearer {at}");
    let r = send(
        "PUT",
        &format!("{}/api/v1/projects/{p}/phi", t.url),
        &[("authorization", &auth), ("x-patina-csrf", "1")],
        Some(json!({"slides": [local], "state": "public_source"})),
    );
    assert_eq!(r.status, 403);
    // The check, run on a public slide, can still flag it.
    let r = call(
        &t,
        at,
        "phi_check",
        json!({"project": p, "slides": [public]}),
    );
    let job = r["structuredContent"]["id"].as_str().unwrap().to_owned();
    for _ in 0..600 {
        let r = call(&t, at, "job_status", json!({"job": job}));
        if r["structuredContent"]["state"] == "done" {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert_eq!(phi_states(&t, at, &p)[&public]["phi"], "flagged");
}

/// The catalog over the server's MCP: search, describe, slides, plan and a
/// load as a job, as a group member who is not an administrator. The
/// dataset is a server-side entry whose lock (already resolved) points at
/// two slide files outside the server's slide folders: a catalog load may
/// add them because the URLs come from the server's catalog, while the
/// same member registering them by hand is refused.
#[test]
fn catalog_tools_load_a_dataset_as_a_job() {
    let files = tempfile::tempdir().unwrap();
    let a = tiny_zarr(files.path(), "a1.ome.zarr");
    let b = tiny_zarr(files.path(), "b1.ome.zarr");
    const SCAN: &str = "40db0070-9773-413a-8d7e-c91c37c0006b/";
    let (a2, b2) = (a.clone(), b.clone());
    let t = start(move |d| {
        std::fs::create_dir_all(d.join("catalog")).unwrap();
        std::fs::write(
            d.join("catalog/demo-set.toml"),
            r#"schema = 1
id = "demo-set"
version = "1"
title = "Demo set: two tiny slides"
licence = "CC0-1.0"
terms = "none"
modalities = ["brightfield"]
stains = ["H&E"]
slides = 2
organs = ["lymph node"]
contents = ["slides"]
state = "verified"
description = "Test data."

[source]
adapter = "s3"
bucket = "nowhere"
prefix = "demo/"
anonymous = true

[[files]]
match = "{label:normal|tumor}_{n:\\d+}.ome.zarr/"
role = "slide"
case = "{label}_{n}"
slide = "{label}_{n}"
dataset = "{label}"
"#,
        )
        .unwrap();
        let row = |key: &str, url: &str, label: &str| patina_catalog::LockRow {
            key: key.into(),
            url: url.into(),
            size: 1000,
            case: key.trim_end_matches(".ome.zarr/").into(),
            slide: key.trim_end_matches(".ome.zarr/").into(),
            role: "slide".into(),
            dataset: label.into(),
            stain: "H&E".into(),
            licence: "CC0-1.0".into(),
            action: "stream".into(),
            ..Default::default()
        };
        // A scan of one of the patients, in one of the public buckets.
        let mut ct = row(SCAN, &format!("s3://idc-open-data-two/{SCAN}"), "");
        ct.role = "series".into();
        ct.case = "tumor_1".into();
        let lock = patina_catalog::Lock {
            catalog: "demo-set".into(),
            version: "1".into(),
            source: "s3://nowhere/demo/".into(),
            resolved: "2026-12-16T00:00:00Z".into(),
            checksums: "none".into(),
            rows: vec![
                row("normal_1.ome.zarr/", &a2, "normal"),
                row("tumor_1.ome.zarr/", &b2, "tumor"),
                ct,
            ],
        };
        std::fs::create_dir_all(d.join("catalog-locks")).unwrap();
        std::fs::write(d.join("catalog-locks/demo-set@1.lock.tsv"), lock.to_tsv()).unwrap();
        plain(d)
    });
    let opts = ConnectOptions::default();
    let admin = ServerStore::login(&t.url, "admin", PASSWORD, &opts).unwrap();
    admin.create_user("alice", PASSWORD, false).unwrap();
    let g = admin
        .create_group("lab", PermissionLevel::ReadAnnotate)
        .unwrap();
    admin.set_member(g.id, "alice", GroupRole::Member).unwrap();
    let alice = ServerStore::login(&t.url, "alice", PASSWORD, &opts).unwrap();
    let at = alice.token();
    let p = alice
        .create_project("Nodes", "", Some("lab"))
        .unwrap()
        .info
        .id;

    let r = call(&t, at, "catalog_search", json!({"query": "lymph"}));
    let hits = &r["structuredContent"]["datasets"];
    assert!(
        hits.as_array()
            .unwrap()
            .iter()
            .any(|d| d["id"] == "demo-set"),
        "{r}"
    );
    let r = call(&t, at, "catalog_describe", json!({"id": "demo-set"}));
    assert_eq!(r["structuredContent"]["lock"]["slides"], 2, "{r}");
    let r = call(
        &t,
        at,
        "catalog_slides",
        json!({"id": "demo-set", "where": "label:tumor"}),
    );
    assert_eq!(r["structuredContent"]["total"], 1, "{r}");
    assert_eq!(r["structuredContent"]["slides"][0]["slide"], "tumor_1");
    let auth = format!("Bearer {at}");
    let c: Value = agent()
        .get(format!("{}/api/v1/catalog/demo-set/croissant", t.url))
        .header("Authorization", &auth)
        .call()
        .unwrap()
        .body_mut()
        .read_to_vec()
        .map(|b| serde_json::from_slice(&b).unwrap())
        .unwrap();
    assert_eq!(c["conformsTo"], "http://mlcommons.org/croissant/1.0", "{c}");
    assert_eq!(
        c["recordSet"][0]["data"].as_array().unwrap().len(),
        2,
        "{c}"
    );
    let r = call(&t, at, "catalog_describe", json!({"id": "nope"}));
    assert_eq!(r["isError"], true, "{r}");

    // Drafting a mapping: the names in the files, and a check of the text.
    let r = call(
        &t,
        at,
        "catalog_channels",
        json!({"id": "demo-set", "draft": true}),
    );
    let c = &r["structuredContent"];
    assert_eq!(c["dataset_slides"], 2, "{r}");
    // This made-up dataset's slides are on disk, not at a source.
    assert_eq!(c["failed"].as_array().unwrap().len(), 2, "{r}");
    let draft = c["draft"].as_str().unwrap();
    assert!(draft.contains("dataset = \"demo-set@1\""), "{draft}");
    let bad =
        "schema = 1\ndataset = \"other@1\"\n[[channels]]\nsource = \"x\"\nmarker = \"nope\"\n";
    let r = call(
        &t,
        at,
        "catalog_check_mapping",
        json!({"id": "demo-set", "text": bad}),
    );
    let c = &r["structuredContent"];
    assert_eq!(c["ok"], false, "{r}");
    let problems = c["check"]["problems"].to_string();
    assert!(problems.contains("unknown marker"), "{problems}");
    assert!(problems.contains("dataset is demo-set@1"), "{problems}");
    // Clean names cannot be written as plain metadata by an agent.
    for (path, body) in [
        (
            "set",
            json!({"slides": [], "source": "mapping", "pairs": [["Channel mapping", "{}"]]}),
        ),
        ("remove", json!({"slides": [], "keys": ["Channel mapping"]})),
    ] {
        let send = |by_agent: bool| {
            let mut q = agent()
                .post(format!("{}/api/v1/projects/{p}/metadata/{path}", t.url))
                .header("Authorization", &auth);
            if by_agent {
                q = q.header("x-patina-agent", "1");
            }
            q.header("Content-Type", "application/json")
                .send(body.to_string())
                .unwrap()
                .status()
                .as_u16()
        };
        assert_eq!(send(true), 400, "{path}");
        assert!(send(false) < 300, "{path}");
    }

    let r = call(
        &t,
        at,
        "catalog_plan",
        json!({"project": p, "id": "demo-set"}),
    );
    let plan = &r["structuredContent"];
    assert_eq!(plan["slides"], 2, "{r}");
    assert_eq!(plan["scans"], 1, "{r}");
    assert_eq!(plan["download_only"], json!([]), "{r}");
    assert_eq!(plan["datasets"]["Tumor"], 1);
    assert_eq!(plan["target"]["project"], p.as_str());
    assert_eq!(plan["phi"]["check"], false);

    // By hand, these files are outside the server's slide folders.
    let r = call(
        &t,
        at,
        "register_slides",
        json!({"project": p, "slides": [{"path": a}]}),
    );
    assert!(
        r["structuredContent"]["slides"][0]["error"]
            .as_str()
            .is_some_and(|e| e.contains("outside")),
        "{r}"
    );

    let r = call(
        &t,
        at,
        "catalog_load",
        json!({"project": p, "id": "demo-set"}),
    );
    assert!(r["isError"].is_null(), "{r}");
    let job = r["structuredContent"]["id"].as_str().unwrap().to_owned();
    let mut done = Value::Null;
    for _ in 0..600 {
        let r = call(&t, at, "job_status", json!({"job": job}));
        let s = &r["structuredContent"];
        if s["state"] == "done" || s["state"] == "failed" {
            done = s.clone();
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert_eq!(done["state"], "done", "{done}");
    assert_eq!(done["result"]["added"], 2, "{done}");
    assert_eq!(done["result"]["scans_added"], 1, "{done}");
    let sets = b!(alice.list_scans(&p)).unwrap();
    let key = format!("idc-2:{}", SCAN.trim_end_matches('/'));
    assert_eq!((&*sets[0].catalog, sets[0].scans.len()), ("demo-set", 1));
    assert_eq!(sets[0].scans[0].key, key);
    let list = b!(alice.list_slides(&p)).unwrap();
    assert_eq!(list.len(), 2);
    let r = call(&t, at, "list_datasets", json!({"project": p}));
    let names = r["content"][0]["text"].as_str().unwrap().to_owned();
    assert!(
        names.contains("Normal") && names.contains("Tumor"),
        "{names}"
    );

    // Its slides have no patient data: the load says so, and what to do.
    let lacks = &done["result"]["patient_data_missing"][0];
    assert_eq!(lacks["study"], "demo-set", "{done}");
    let slides: Vec<String> = list.iter().map(|s| s.id.clone()).collect();
    for (id, case) in slides.iter().zip(["P1", "P2"]) {
        let args = json!({"project": p, "slides": [id], "pairs": {"Case": case}});
        assert!(call(&t, at, "set_metadata", args)["isError"].is_null());
    }
    let look = || call(&t, at, "patient_data", json!({"project": p}))["structuredContent"].clone();
    let next = look()["missing"][0]["next"].as_str().unwrap().to_owned();
    assert!(next.contains("import_patient_data"), "{next}");
    let e = call(&t, at, "add_published_patient_data", json!({"project": p}));
    assert_eq!(e["isError"], true, "{e}");
    let mut table = json!({
        "project": p, "name": "Table S1", "study": ["demo-set"],
        "text": "id,Name,Age\nP1,Ann Smith,61\nP2,Bob Jones,48\nP3,Cy Hill,70\n",
        "dry_run": true,
    });
    let plan = call(&t, at, "import_patient_data", table.clone())["structuredContent"].clone();
    assert_eq!(plan["matched"], 2, "{plan}");
    assert_eq!(plan["headers"], json!(["Age"]), "names stay out: {plan}");
    assert_eq!(plan["suggested"][0]["field"], "age", "{plan}");
    let warnings = plan["warnings"].to_string();
    assert!(warnings.contains("licence"), "{warnings}");
    assert_eq!(look()["tables"], json!([]), "a dry run stores nothing");
    table["dry_run"] = false.into();
    table["page"] = "https://example.org/s1".into();
    table["licence"] = "CC-BY-4.0".into();
    table["columns"] = json!([{"source": "Age", "field": "age"}]);
    let r = call(&t, at, "import_patient_data", table);
    assert!(r["isError"].is_null(), "{r}");
    let now = look();
    assert_eq!(now["missing"], json!([]), "{now}");
    assert_eq!(now["tables"][0]["rows"], 3, "{now}");
    assert_eq!(now["tables"][0]["origin"]["licence"], "CC-BY-4.0", "{now}");
    let r = call(
        &t,
        at,
        "find_patients",
        json!({"project": p, "where": [{"key": "age", "op": ">", "value": "50"}]}),
    );
    assert_eq!(r["structuredContent"]["found"], 1, "{r}");
    // The cells on its slides stand beside the patients.
    let mut cells = patina_core::Detections::new();
    let cell = |x: f32, class: &str| {
        let d = patina_core::detection::Detection {
            nucleus: vec![[x, 1.0], [x + 2.0, 1.0], [x, 3.0]],
            class: Some(class.into()),
            ..Default::default()
        };
        (d, vec![])
    };
    let rows = vec![
        cell(1.0, "Tumor"),
        cell(5.0, "Tumor"),
        cell(9.0, "Lymphocyte"),
    ];
    cells.append(&[], rows);
    cells
        .runs
        .push(json!({"model": "A model", "region": [0.0, 0.0, 64.0, 64.0]}));
    b!(alice.save_detections(&p, &slides[0], Some(cells.encode()))).unwrap();
    let count = |args: Value| {
        let r = call(&t, at, "count_cells", args);
        let Some(job) = r["structuredContent"]["id"].as_str() else {
            return r;
        };
        loop {
            let s = call(&t, at, "job_status", json!({"job": job}))["structuredContent"].clone();
            if s["state"] == "done" || s["state"] == "failed" {
                return s;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    };
    let r = count(json!({"project": p, "within": "Tumor"}));
    assert_eq!(r["state"], "failed", "nothing is outlined as tumour: {r}");
    let r = count(json!({"project": p}));
    assert_eq!(r["result"]["slides"], 1, "{r}");
    assert_eq!(r["result"]["left_out"][0]["slide"], json!(slides[1]), "{r}");
    assert_eq!(r["result"]["no_density_count"], 1, "{r}");
    let field = "measured:cells/Tumor: share of cells";
    assert!(look()["measured"].to_string().contains(field));
    let ask = json!({"project": p, "measured": [field], "text": "P1"});
    let r = call(&t, at, "find_patients", ask);
    let got = &r["structuredContent"]["shown"][0]["measured"][0];
    assert_eq!(
        (&got["shown"], &got["checked"]),
        (&json!("66.67 %"), &json!("no")),
        "{r}"
    );
    // #1126: they go with the slide to another patient, and back.
    let case = |to: &str| {
        let args = json!({"project": p, "slides": [slides[0]], "pairs": {"Case": to}});
        assert!(call(&t, at, "set_metadata", args)["isError"].is_null());
    };
    case("P9");
    for whole in [
        json!({"measured": [field]}),
        json!({"project": p, "measured": [field]}),
    ] {
        let r = call(&t, at, "find_patients", whole);
        let shown = r["structuredContent"]["shown"].as_array().unwrap();
        let with = shown.iter().filter(|x| !x["measured"].is_null());
        let with: Vec<&Value> = with.map(|x| &x["id"]).collect();
        assert_eq!(with, [&json!("P9")], "{r}");
    }
    case("P1");
    let near = json!({"from": "Lymphocyte", "to": "Tumor"});
    let r = count(json!({"project": p, "distances": near}));
    assert_eq!(r["state"], "failed", "no microns per pixel: {r}");
    let far = json!({"from": "Lymphocyte", "to": "Tumor", "radius": 5});
    let r = count(json!({"project": p, "distances": far}));
    assert_eq!(r["isError"], true, "{r}");
    let few = json!({"near": 3, "groups": 2});
    let r = count(json!({"project": p, "groups": few}));
    let error = r["error"].as_str().unwrap_or_default();
    assert!(error.contains("ask for fewer groups"), "{r}");
    let model = json!({"near": 3, "classes": ["Lymphocyte", "Tumor"], "centres": [[0.0, 1.0], [0.5, 0.5]], "learned_on": "it"});
    let r = count(json!({"project": p, "groups": {"like": model}}));
    assert_eq!(r["result"]["groups"], model, "{r}");
    let field = "Group 2 (Lymphocyte 50%, Tumor 50%): share of cells";
    assert!(look()["measured"].to_string().contains(field));
    let r = count(json!({"project": p, "within": "Tumor", "groups": few}));
    assert_eq!(r["isError"], true, "{r}");
    let r = call(
        &t,
        at,
        "count_cells",
        json!({"project": p, "slides": ["none"]}),
    );
    assert_eq!(r["isError"], true, "{r}");

    // Without a project: all the user may see.
    let r = call(&t, at, "find_patients", json!({"text": "p1"}));
    let r = &r["structuredContent"];
    assert_eq!((&r["found"], &r["patients"]), (&json!(1), &json!(3)), "{r}");
    assert_eq!(r["shown"][0]["projects"][0]["id"], json!(p), "{r}");
    let r = call(
        &t,
        at,
        "summarise_patients",
        json!({"filters": [{"field": "study", "any": ["demo-set"]}]}),
    );
    assert_eq!(r["structuredContent"]["patients"]["fit"], 3, "{r}");
    let r = call(&t, at, "patient_fields", json!({}));
    assert!(r["content"].to_string().contains("vital-status"), "{r}");

    // Loading again reuses the slides.
    let r = call(
        &t,
        at,
        "catalog_load",
        json!({"project": p, "id": "demo-set", "slides": ["tumor_1"]}),
    );
    let job = r["structuredContent"]["id"].as_str().unwrap().to_owned();
    for _ in 0..600 {
        let r = call(&t, at, "job_status", json!({"job": job}));
        let s = &r["structuredContent"];
        if s["state"] == "done" {
            assert_eq!(s["result"]["existing"], 1, "{s}");
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert_eq!(b!(alice.list_slides(&p)).unwrap().len(), 2);
}

/// A study kept on the server's own storage: administrators alone keep,
/// see and delete it, and everyone's slides are read from it. The bucket
/// does not exist, so only the copy can answer.
#[test]
fn a_study_kept_on_the_server_serves_its_slides() {
    let t = start(move |d| {
        std::fs::create_dir_all(d.join("catalog")).unwrap();
        std::fs::write(
            d.join("catalog/kept-set.toml"),
            "schema = 1\nid = \"kept-set\"\nversion = \"1\"\ntitle = \"Kept set\"\nlicence = \"CC0-1.0\"\nterms = \"none\"\nslides = 1\n\n[source]\nadapter = \"s3\"\nbucket = \"patina-no-such-bucket\"\n\n[[files]]\nmatch = \"wsi/{name}.tif\"\nrole = \"slide\"\nslide = \"{name}\"\n",
        )
        .unwrap();
        // Its file is there already, as after an earlier download.
        let slide = d.join("catalog-copies/kept-set/wsi/a.tif");
        std::fs::create_dir_all(slide.parent().unwrap()).unwrap();
        let mut page = patina_phi::synth::Page::grey(512, 256, Vec::new());
        page.tile = Some(256);
        patina_phi::synth::write_tiff(&slide, &[page]).unwrap();
        let lock = patina_catalog::Lock {
            catalog: "kept-set".into(),
            version: "1".into(),
            rows: vec![patina_catalog::LockRow {
                key: "wsi/a.tif".into(),
                url: "s3://patina-no-such-bucket/wsi/a.tif".into(),
                size: std::fs::metadata(&slide).unwrap().len(),
                slide: "a".into(),
                role: "slide".into(),
                action: "stream".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        std::fs::create_dir_all(d.join("catalog-locks")).unwrap();
        std::fs::write(d.join("catalog-locks/kept-set@1.lock.tsv"), lock.to_tsv()).unwrap();
        plain(d)
    });
    let opts = ConnectOptions::default();
    let admin = ServerStore::login(&t.url, "admin", PASSWORD, &opts).unwrap();
    admin.create_user("alice", PASSWORD, false).unwrap();
    let g = admin
        .create_group("lab", PermissionLevel::ReadAnnotate)
        .unwrap();
    admin.set_member(g.id, "alice", GroupRole::Member).unwrap();
    let alice = ServerStore::login(&t.url, "alice", PASSWORD, &opts).unwrap();
    let (at, root) = (alice.token(), admin.token());

    for (tool, args) in [
        ("catalog_keep_copy", json!({"id": "kept-set"})),
        ("catalog_copies", json!({})),
        ("catalog_pause_copy", json!({"id": "kept-set"})),
    ] {
        let r = call(&t, at, tool, args);
        assert_eq!(r["isError"], true, "{tool}: {r}");
        assert!(r.to_string().contains("administrator"), "{tool}: {r}");
    }
    let r = call(
        &t,
        root,
        "catalog_keep_copy",
        json!({"id": "kept-set", "folder": "loc://nowhere/x"}),
    );
    assert_eq!(r["isError"], true, "{r}");
    let r = call(&t, root, "catalog_keep_copy", json!({"id": "kept-set"}));
    assert!(r["isError"].is_null(), "{r}");
    let mut copy = Value::Null;
    for _ in 0..400 {
        let r = call(&t, root, "catalog_copies", json!({}));
        copy = r["structuredContent"]["copies"][0].clone();
        if copy["state"] == "complete" {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert_eq!(copy["state"], "complete", "{copy}");

    // A member loads the study as before; its slide keeps the published
    // address and opens from the copy.
    let p = alice
        .create_project("Kept", "", Some("lab"))
        .unwrap()
        .info
        .id;
    let r = call(
        &t,
        at,
        "catalog_load",
        json!({"project": p, "id": "kept-set"}),
    );
    let job = r["structuredContent"]["id"].as_str().unwrap().to_owned();
    let mut done = Value::Null;
    for _ in 0..400 {
        done = call(&t, at, "job_status", json!({"job": job}))["structuredContent"].clone();
        if done["state"] == "done" || done["state"] == "failed" {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert_eq!(done["result"]["added"], 1, "{done}");
    let slide = b!(alice.list_slides(&p)).unwrap().remove(0);
    let src = alice.open_slide(&slide.uri).unwrap();
    assert_eq!(src.info().levels[0].width, 512);

    let copy_url = format!("{}/api/v1/catalog/kept-set/copy", t.url);
    let auth = |t: &str| format!("Bearer {t}");
    let r = send("DELETE", &copy_url, &[("authorization", &auth(at))], None);
    assert_eq!(r.status, 403);
    let r = send("DELETE", &copy_url, &[("authorization", &auth(root))], None);
    assert_eq!(r.status, 200);
    let r = call(&t, root, "catalog_copies", json!({}));
    assert_eq!(r["structuredContent"]["copies"], json!([]), "{r}");
}

/// Regression for #686: a non-admin member adding public catalog slides to
/// their own server project (as the desktop's Data catalog does via
/// `register_slides`, or via `POST /projects/{p}/slides`) succeeds, while a
/// remote address outside the catalog is refused with the real reason rather
/// than "No such file or directory".
#[test]
fn member_can_add_catalog_slides_and_disallowed_remote_is_refused() {
    let t = start(move |d| {
        std::fs::create_dir_all(d.join("catalog")).unwrap();
        std::fs::write(
            d.join("catalog/kept-set.toml"),
            "schema = 1\nid = \"kept-set\"\nversion = \"1\"\ntitle = \"Kept set\"\nlicence = \"CC0-1.0\"\nterms = \"none\"\nslides = 1\n\n[source]\nadapter = \"s3\"\nbucket = \"patina-no-such-bucket\"\nprefix = \"wsi/\"\n\n[[files]]\nmatch = \"{name}.tif\"\nrole = \"slide\"\nslide = \"{name}\"\n",
        )
        .unwrap();
        let slide = d.join("catalog-copies/kept-set/a.tif");
        std::fs::create_dir_all(slide.parent().unwrap()).unwrap();
        let mut page = patina_phi::synth::Page::grey(512, 256, Vec::new());
        page.tile = Some(256);
        patina_phi::synth::write_tiff(&slide, &[page]).unwrap();
        let lock = patina_catalog::Lock {
            catalog: "kept-set".into(),
            version: "1".into(),
            rows: vec![patina_catalog::LockRow {
                key: "a.tif".into(),
                url: "s3://patina-no-such-bucket/wsi/a.tif".into(),
                size: std::fs::metadata(&slide).unwrap().len(),
                slide: "a".into(),
                role: "slide".into(),
                action: "stream".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        std::fs::create_dir_all(d.join("catalog-locks")).unwrap();
        std::fs::write(d.join("catalog-locks/kept-set@1.lock.tsv"), lock.to_tsv()).unwrap();
        plain(d)
    });
    let opts = ConnectOptions::default();
    let admin = ServerStore::login(&t.url, "admin", PASSWORD, &opts).unwrap();
    admin.create_user("alice", PASSWORD, false).unwrap();
    let g = admin
        .create_group("lab", PermissionLevel::ReadAnnotate)
        .unwrap();
    admin.set_member(g.id, "alice", GroupRole::Member).unwrap();
    let alice = ServerStore::login(&t.url, "alice", PASSWORD, &opts).unwrap();
    let root = admin.token();

    // Register the kept copy so opening the s3:// address works offline.
    let r = call(&t, root, "catalog_keep_copy", json!({"id": "kept-set"}));
    assert!(r["isError"].is_null(), "{r}");
    for _ in 0..400 {
        let r = call(&t, root, "catalog_copies", json!({}));
        if r["structuredContent"]["copies"][0]["state"] == "complete" {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }

    let p = alice
        .create_project("Desktop catalog", "", Some("lab"))
        .unwrap()
        .info
        .id;
    let url = "s3://patina-no-such-bucket/wsi/a.tif";

    // Desktop's catalog adds slides through POST /projects/{p}/slides/register.
    let res = alice
        .register_slides(
            &p,
            json!({
                "source": "catalog:kept-set",
                "slides": [{"path": url, "slide": "a", "dataset": "kept-set"}]
            }),
        )
        .unwrap();
    assert_eq!(res["added"], 1, "{res}");
    assert_eq!(res["failed"], 0, "{res}");
    let slides = b!(alice.list_slides(&p)).unwrap();
    assert_eq!(slides.len(), 1);
    let src = alice.open_slide(&slides[0].uri).unwrap();
    assert_eq!(src.info().levels[0].width, 512);

    // Direct POST /projects/{p}/slides also accepts a public catalog address.
    let p2 = alice
        .create_project("Direct slide", "", Some("lab"))
        .unwrap()
        .info
        .id;
    let id = b!(alice.add_slide(
        &p2,
        patina_core::NewSlide {
            uri: url.into(),
            ..Default::default()
        }
    ))
    .unwrap();
    assert!(!id.is_empty());

    // Disallowed remote addresses (outside the catalog, wrong prefix, or
    // path traversal) are refused with 403 and the real reason — never
    // "No such file or directory".
    let auth = format!("Bearer {}", alice.token());
    for bad in [
        "s3://someone-else/secret.svs",
        "s3://patina-no-such-bucket/other/secret.svs",
        "s3://patina-no-such-bucket/wsi/../other/secret.svs",
        "https://example.com/secret.svs",
    ] {
        let r = send(
            "POST",
            &format!("{}/api/v1/projects/{p2}/slides", t.url),
            &[
                ("authorization", &auth),
                ("content-type", "application/json"),
            ],
            Some(json!({"name": "bad", "uri": bad})),
        );
        let body = String::from_utf8_lossy(&r.body);
        assert_eq!(r.status, 403, "{bad}: {} {body}", r.status);
        assert!(!body.contains("No such file or directory"), "{bad}: {body}");
        assert!(
            body.contains("catalog") || body.contains("administrator"),
            "{bad}: {body}"
        );

        let reg = alice
            .register_slides(&p2, json!({"slides": [{"path": bad}]}))
            .unwrap();
        assert_eq!(reg["added"], 0, "{bad}: {reg}");
        assert_eq!(reg["failed"], 1, "{bad}: {reg}");
        let err = reg["slides"][0]["error"].as_str().unwrap_or("");
        assert!(!err.contains("No such file or directory"), "{bad}: {err}");
        assert!(
            err.contains("catalog") || err.contains("administrator"),
            "{bad}: {err}"
        );
    }
}

/// A catalog load with a detection layer: one TCGA-UVM slide streamed from
/// tcga-2-open and IDC's nuclei for it (a 50 MB DICOM file from
/// idc-open-data) stored as the slide's detections. Runs with
/// `PATINA_NETWORK_TESTS=1`.
#[test]
fn catalog_load_brings_nuclei_as_detections() {
    if std::env::var_os("PATINA_NETWORK_TESTS").is_none() {
        eprintln!("skipped: set PATINA_NETWORK_TESTS=1 to stream TCGA slides");
        return;
    }
    let t = start(plain);
    let opts = ConnectOptions::default();
    let admin = ServerStore::login(&t.url, "admin", PASSWORD, &opts).unwrap();
    let at = admin.token();
    let p = admin.create_project("UVM", "", None).unwrap().info.id;
    let slide = "TCGA-WC-A885-01Z-00-DX1";
    let r = call(
        &t,
        at,
        "catalog_plan",
        json!({"project": p, "id": "tcga-uvm", "slides": [slide]}),
    );
    assert_eq!(r["structuredContent"]["layers"][0]["slides"], 1, "{r}");
    let r = call(
        &t,
        at,
        "catalog_load",
        json!({"project": p, "id": "tcga-uvm", "slides": [slide]}),
    );
    let job = r["structuredContent"]["id"].as_str().unwrap().to_owned();
    let mut done = Value::Null;
    for _ in 0..2400 {
        let r = call(&t, at, "job_status", json!({"job": job}));
        let s = &r["structuredContent"];
        if s["state"] == "done" || s["state"] == "failed" {
            done = s.clone();
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert_eq!(done["state"], "done", "{done}");
    let layer = &done["result"]["layers"][0];
    assert_eq!(layer["slides"], 1, "{done}");
    assert!(layer["shapes"].as_u64().unwrap() > 100_000, "{done}");
    let sid = b!(admin.list_slides(&p)).unwrap()[0].id.clone();
    let r = call(
        &t,
        at,
        "detections_summary",
        json!({"project": p, "slide": sid}),
    );
    assert!(r["isError"].is_null(), "{r}");
    assert!(
        r["content"][0]["text"].as_str().unwrap().contains("Nucle"),
        "{r}"
    );
    let phi = phi_states(&t, at, &p);
    assert_eq!(phi[&sid]["phi"], "public_source", "{phi:?}");
}
