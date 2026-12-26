//! A dataset whose publisher asks each reader to accept its terms, on a
//! server several people share (`[slides] own_accounts`), against a stand-in
//! for Hugging Face: nobody's access shows a slide to anyone else.
//!
//! One test, because the stand-in's address is the whole program's.

use std::collections::HashSet;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::{Arc, Mutex};

use patina_core::{GroupRole, PermissionLevel};
use patina_remote::{ConnectOptions, ServerStore};
use patina_server::limits::{GuestsConfig, SlideSources, SlidesConfig};
use patina_server::{Config, Server, auth};
use serde_json::{Value, json};

const PASSWORD: &str = "a good password";
const REPO: &str = "MahmoodLab/hest";
const COMMIT: &str = "7e8d5a0b0aace41d8c8ec0f6ecea80e4ad2a61ec";
const ALICE: &str = "hf_aliceStandIn";
const BOB: &str = "hf_bobStandIn";

#[derive(Default)]
struct World {
    /// The tokens whose owners accepted the terms.
    accepted: HashSet<&'static str>,
    /// Path and token of each request to the hub.
    hub: Vec<(String, String)>,
    /// `authorization` of each request to the file host.
    files: Vec<String>,
}

type Shared = Arc<Mutex<World>>;

fn serve(answer: impl Fn(&str, &str) -> Vec<u8> + Send + Sync + 'static) -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let answer = Arc::new(answer);
    std::thread::spawn(move || {
        for s in listener.incoming() {
            let Ok(mut s) = s else { continue };
            let answer = answer.clone();
            std::thread::spawn(move || {
                let mut req = Vec::new();
                let mut b = [0u8; 1024];
                while !req.windows(4).any(|w| w == b"\r\n\r\n") {
                    match s.read(&mut b) {
                        Ok(n) if n > 0 => req.extend_from_slice(&b[..n]),
                        _ => return,
                    }
                }
                let req = String::from_utf8_lossy(&req).into_owned();
                let path = req.split(' ').nth(1).unwrap_or_default().to_owned();
                let _ = s.write_all(&answer(&path, &req));
            });
        }
    });
    url
}

fn header(req: &str, name: &str) -> String {
    req.lines()
        .filter_map(|l| l.split_once(':'))
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.trim().to_owned())
        .unwrap_or_default()
}

fn reply(status: &str, headers: &str, body: &[u8]) -> Vec<u8> {
    let mut out = format!(
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n{headers}\r\n",
        body.len()
    )
    .into_bytes();
    out.extend_from_slice(body);
    out
}

fn stand_in(slide: Vec<u8>, w: &Shared) -> String {
    let size = slide.len();
    let seen = w.clone();
    let files = serve(move |_, req| {
        seen.lock()
            .unwrap()
            .files
            .push(header(req, "authorization"));
        let range = header(req, "range");
        let Some((from, to)) = range.strip_prefix("bytes=").and_then(|r| r.split_once('-')) else {
            return reply("200 OK", "ETag: \"1\"\r\n", &slide);
        };
        let from: usize = from.parse().unwrap();
        let to = to.parse().unwrap_or(size - 1).min(size - 1);
        reply(
            "206 Partial Content",
            &format!("ETag: \"1\"\r\nContent-Range: bytes {from}-{to}/{size}\r\n"),
            &slide[from..=to],
        )
    });
    let seen = w.clone();
    serve(move |path, req| {
        let mut w = seen.lock().unwrap();
        let auth = header(req, "authorization");
        let token = auth.trim_start_matches("Bearer ").to_owned();
        w.hub.push((path.to_owned(), token.clone()));
        let name = match &*token {
            ALICE => "alice-hf",
            BOB => "bob-hf",
            _ => "",
        };
        if path == "/api/whoami-v2" {
            return if name.is_empty() {
                reply("401 Unauthorized", "", b"{}")
            } else {
                reply("200 OK", "", json!({ "name": name }).to_string().as_bytes())
            };
        }
        if path.starts_with(&format!("/api/datasets/{REPO}/tree/{COMMIT}")) {
            let list = json!([{"type": "file", "size": size, "path": "wsis/S1.tif",
                "lfs": {"oid": "00", "size": size}}]);
            return reply("200 OK", "", list.to_string().as_bytes());
        }
        if name.is_empty() {
            return reply("401 Unauthorized", "X-Error-Code: GatedRepo\r\n", b"");
        }
        if !w.accepted.contains(&*token) {
            return reply("403 Forbidden", "X-Error-Code: GatedRepo\r\n", b"");
        }
        if path == format!("/api/datasets/{REPO}/auth-check") {
            return reply("200 OK", "", b"{}");
        }
        if path == format!("/datasets/{REPO}/resolve/{COMMIT}/wsis/S1.tif") {
            return reply("302 Found", &format!("Location: {files}/blob\r\n"), b"");
        }
        reply("404 Not Found", "", b"")
    })
}

struct TestServer {
    url: String,
    _rt: tokio::runtime::Runtime,
}

fn config(dir: &Path) -> Config {
    Config {
        data_dir: dir.to_path_buf(),
        name: "Lab".into(),
        slides: SlidesConfig {
            own_accounts: true,
            ..Default::default()
        },
        ..Config::default()
    }
}

fn start(dir: &Path, first: bool) -> TestServer {
    let server = Arc::new(Server::new(config(dir)).unwrap());
    if first {
        let hash = auth::hash_password(PASSWORD).unwrap();
        for (login, admin) in [("admin", true), ("alice", false), ("bob", false)] {
            patina_server::wait(server.db.create_user(login, login, Some(&hash), admin)).unwrap();
        }
    }
    let rt = tokio::runtime::Runtime::new().unwrap();
    let listener = rt
        .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
        .unwrap();
    let addr = listener.local_addr().unwrap();
    let app = rt.block_on(async { patina_server::app(server) });
    rt.spawn(async move { axum::serve(listener, app).await.unwrap() });
    TestServer {
        url: format!("http://{addr}"),
        _rt: rt,
    }
}

/// One person at the server.
struct Person {
    url: String,
    store: ServerStore,
}

impl Person {
    fn new(t: &TestServer, login: &str) -> Self {
        Self {
            url: t.url.clone(),
            store: ServerStore::login(&t.url, login, PASSWORD, &ConnectOptions::default()).unwrap(),
        }
    }

    fn send(&self, method: &str, path: &str, body: &[u8], agent: bool) -> (u16, Vec<u8>) {
        let mut req = ureq::http::Request::builder()
            .method(method)
            .uri(format!("{}/api/v1/{path}", self.url))
            .header("authorization", format!("Bearer {}", self.store.token()))
            .header("content-type", "application/json");
        if agent {
            req = req.header("x-patina-agent", "1");
        }
        let mut r = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .allow_non_standard_methods(true)
            .build()
            .new_agent()
            .run(req.body(body.to_vec()).unwrap())
            .unwrap();
        (r.status().as_u16(), r.body_mut().read_to_vec().unwrap())
    }

    fn json(&self, method: &str, path: &str, body: &Value) -> (u16, Value) {
        let (s, b) = self.send(method, path, body.to_string().as_bytes(), false);
        (s, serde_json::from_slice(&b).unwrap_or(Value::Null))
    }

    fn get(&self, path: &str) -> (u16, Value) {
        self.json("GET", path, &Value::Null)
    }
}

/// Every way to a slide's pixels.
fn ways(p: &str, s: &str, image: &str) -> Vec<(&'static str, String, Value)> {
    let slide = format!("projects/{p}/slides/{s}");
    vec![
        ("GET", format!("{slide}/info"), Value::Null),
        ("GET", format!("{slide}/tiles/0/0/0"), Value::Null),
        ("GET", format!("{slide}/thumbnail"), Value::Null),
        ("GET", format!("{slide}/views"), Value::Null),
        ("POST", format!("{slide}/region"), json!({"max_size": 64})),
        ("GET", format!("{image}/info"), Value::Null),
        ("GET", format!("{image}/tiles/0/0/0"), Value::Null),
    ]
}

#[track_caller]
fn sees(who: &Person, ways: &[(&str, String, Value)]) {
    for (m, path, body) in ways {
        let (s, b) = who.send(m, path, body.to_string().as_bytes(), false);
        assert_eq!(s, 200, "{path}: {}", String::from_utf8_lossy(&b));
    }
}

#[track_caller]
fn refused(who: &Person, ways: &[(&str, String, Value)]) {
    for (m, path, body) in ways {
        let (s, v) = who.json(m, path, body);
        assert_eq!(
            (s, &v["error"]),
            (403, &json!("needs_access")),
            "{path}: {v}"
        );
    }
}

#[test]
fn each_person_sees_only_what_their_own_account_opens() {
    let files = tempfile::tempdir().unwrap();
    let file = files.path().join("slide.tif");
    let mut page = patina_phi::synth::Page::grey(512, 256, Vec::new());
    page.tile = Some(256);
    patina_phi::synth::write_tiff(&file, &[page]).unwrap();
    let w = Shared::default();
    w.lock().unwrap().accepted.insert(ALICE);
    patina_slide::hf::use_endpoint(&stand_in(std::fs::read(&file).unwrap(), &w));

    let dir = tempfile::tempdir().unwrap();
    let t = start(dir.path(), true);
    let admin = Person::new(&t, "admin");
    let (alice, bob) = (Person::new(&t, "alice"), Person::new(&t, "bob"));
    let g = admin
        .store
        .create_group("lab", PermissionLevel::ReadWrite)
        .unwrap();
    for who in ["alice", "bob"] {
        admin
            .store
            .set_member(g.id, who, GroupRole::Member)
            .unwrap();
    }
    let p = alice
        .store
        .create_project("Gated", "", Some("lab"))
        .unwrap()
        .info
        .id;
    let load = format!("projects/{p}/catalog/hest-1k/load");

    // Without an account of her own, Alice can't add the slides.
    let (s, v) = alice.json("POST", &load, &json!({}));
    assert_eq!((s, &v["error"]), (403, &json!("needs_access")), "{v}");
    // A token Hugging Face does not know, and an agent, connect nothing.
    let me = "me/hugging-face";
    let (s, v) = alice.json("PUT", me, &json!({"token": "hf_mistyped"}));
    assert_eq!(s, 400, "{v}");
    let body = json!({ "token": ALICE }).to_string();
    assert_eq!(alice.send("PUT", me, body.as_bytes(), true).0, 403);
    let (_, v) = alice.get(me);
    assert_eq!(
        (&v["enabled"], &v["connected"]),
        (&json!(true), &json!(false))
    );

    let (s, v) = alice.json("PUT", me, &json!({ "token": ALICE }));
    assert_eq!((s, &v["name"]), (200, &json!("alice-hf")), "{v}");
    assert!(!v.to_string().contains(ALICE));
    // The server cannot look at them for everyone's sake.
    let (s, v) = alice.json("POST", &load, &json!({"phi_check": true}));
    assert_eq!(s, 400, "{v}");
    let (s, v) = alice.json("POST", &load, &json!({}));
    assert_eq!(s, 200, "{v}");
    let slide = (0..600)
        .find_map(|_| {
            std::thread::sleep(std::time::Duration::from_millis(50));
            let (_, v) = alice.get(&format!("projects/{p}/slides"));
            v.as_array()?.first().cloned()
        })
        .expect("the slide was added");
    let sid = slide["id"].as_str().unwrap().to_owned();
    let uri = slide["uri"].as_str().unwrap();
    let image = uri.strip_prefix("/api/v1/").unwrap().to_owned();
    assert!(image.starts_with("images/"), "{image}");
    let all = ways(&p, &sid, &image);
    sees(&alice, &all);

    // Bob is in the project, and what Alice looked at is in the server's
    // memory; he still sees none of it. Nor does the administrator.
    let (_, v) = bob.get(&format!("projects/{p}/slides"));
    assert_eq!(v[0]["id"], json!(sid));
    refused(&bob, &all);
    refused(&admin, &all);
    // Nor does he add it to a project of his own.
    let own = bob
        .store
        .create_project("Bob's", "", Some("lab"))
        .unwrap()
        .info
        .id;
    let hf = format!("hf://datasets/{REPO}@{COMMIT}/wsis/S1.tif");
    let body = json!({"name": "S1", "uri": hf});
    assert_ne!(
        bob.json("POST", &format!("projects/{own}/slides"), &body).0,
        200
    );
    let body = json!({"slides": [{"path": hf}]});
    let (_, v) = bob.json("POST", &format!("projects/{own}/slides/register"), &body);
    assert_eq!(v["added"].as_u64().unwrap_or(0), 0, "{v}");

    // An account that has not accepted the terms opens nothing either.
    let (s, _) = bob.json("PUT", me, &json!({ "token": BOB }));
    assert_eq!(s, 200);
    refused(&bob, &all);
    let mine = format!("{me}?project={p}");
    let (_, v) = bob.get(&mine);
    assert_eq!(v["datasets"][0]["access"], "needs-terms", "{v}");
    assert_eq!(
        v["datasets"][0]["page"],
        format!("https://huggingface.co/datasets/{REPO}")
    );
    w.lock().unwrap().accepted.insert(BOB);
    let (_, v) = bob.get(&format!("{mine}&again=true"));
    assert_eq!(v["datasets"][0]["access"], "granted", "{v}");
    sees(&bob, &all);

    // Nothing drawn or found from it is kept where the project sees it.
    let slide = format!("projects/{p}/slides/{sid}");
    let png = b"\x89PNG....";
    assert_eq!(
        alice
            .send("PUT", &format!("{slide}/thumbnail"), png, false)
            .0,
        403
    );
    let run = json!({"kind": "detect", "detector": "stardist-he"});
    let (s, v) = alice.json("POST", &format!("{slide}/analysis"), &run);
    assert_eq!(s, 403, "{v}");
    assert!(v["message"].as_str().unwrap().contains("own access"), "{v}");

    // Each asked with their own token, and the file host saw none.
    {
        let w = w.lock().unwrap();
        for token in [ALICE, BOB] {
            assert!(
                w.hub
                    .iter()
                    .any(|(p, t)| p.contains("/resolve/") && t == token)
            );
        }
        assert!(!w.files.is_empty() && w.files.iter().all(String::is_empty));
    }

    // The records hold no token in the clear, and it outlasts a restart.
    drop(t);
    for f in std::fs::read_dir(dir.path()).unwrap() {
        let f = f.unwrap().path();
        if f.is_file() {
            let bytes = std::fs::read(&f).unwrap();
            for token in [ALICE, BOB] {
                let found = bytes.windows(token.len()).any(|w| w == token.as_bytes());
                assert!(!found, "{} holds a token", f.display());
            }
        }
    }
    let t = start(dir.path(), false);
    let (alice, bob) = (Person::new(&t, "alice"), Person::new(&t, "bob"));
    sees(&alice, &all);
    sees(&bob, &all);

    // Disconnected, Alice sees nothing from that moment, and Bob still does.
    assert_eq!(alice.send("DELETE", me, b"", false).0, 204);
    refused(&alice, &all);
    sees(&bob, &all);
}

#[test]
fn own_accounts_are_for_servers_with_accounts() {
    let edits: [fn(&mut Config); 3] = [
        |c| c.slides.sources = SlideSources::Catalog,
        |c| c.slides.public_tiles = true,
        |c| {
            c.guests = GuestsConfig {
                enabled: true,
                ..Default::default()
            };
        },
    ];
    for edit in edits {
        let dir = tempfile::tempdir().unwrap();
        let mut c = config(dir.path());
        edit(&mut c);
        let e = Server::new(c).err().expect("refused").to_string();
        assert!(e.contains("own_accounts"), "{e}");
    }
}
