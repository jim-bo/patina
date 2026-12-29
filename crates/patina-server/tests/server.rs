//! The Phase 5 server end to end: a real server on a local port, driven
//! through `patina-remote`'s `ServerStore`, the client the desktop app uses.
//!
//! The Phase 5 gate is `read_annotate_gate`: two users in a read-annotate
//! group see each other's slides and annotate them, but cannot edit each
//! other's annotations.

use std::sync::Arc;

use patina_core::project::{AnnotationSet, NewSlide, ProjectStore, SlideQuery};
use patina_core::{Action, GroupRole, PatinaError, PermissionLevel, TileData, TileKey};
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
    server: Arc<Server>,
    dir: tempfile::TempDir,
    _rt: tokio::runtime::Runtime,
}

const PASSWORD: &str = "a good password";

fn start_with(cfg: impl FnOnce(&std::path::Path) -> Config) -> TestServer {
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
    TestServer {
        url: format!("http://{addr}"),
        server,
        dir,
        _rt: rt,
    }
}

fn start() -> TestServer {
    start_with(|d| Config {
        data_dir: d.to_path_buf(),
        name: "Test server".into(),
        ..Config::default()
    })
}

fn login(t: &TestServer, user: &str) -> ServerStore {
    ServerStore::login(&t.url, user, PASSWORD, &ConnectOptions::default()).unwrap()
}

/// alice and bob in a group `lab` at `level`; alice owns a project with
/// the demo slide. Returns (admin, alice, bob, group id, project, slide).
fn lab(
    t: &TestServer,
    level: PermissionLevel,
) -> (ServerStore, ServerStore, ServerStore, i64, String, String) {
    let admin = login(t, "admin");
    admin.create_user("alice", PASSWORD, false).unwrap();
    admin.create_user("bob", PASSWORD, false).unwrap();
    let g = admin.create_group("lab", level).unwrap();
    admin.set_member(g.id, "alice", GroupRole::Member).unwrap();
    admin.set_member(g.id, "bob", GroupRole::Member).unwrap();
    let alice = login(t, "alice");
    let bob = login(t, "bob");
    let p = alice.create_project("Biopsies", "", Some("lab")).unwrap();
    let slide = pollster::block_on(alice.add_slide(
        &p.info.id,
        NewSlide {
            name: "demo".into(),
            uri: "patina:demo".into(),
            ..Default::default()
        },
    ))
    .unwrap();
    (admin, alice, bob, g.id, p.info.id, slide)
}

fn feature(id: &str, x: f64) -> Value {
    json!({
        "type": "Feature", "id": id,
        "geometry": {"type": "Point", "coordinates": [x, 10.0]},
        "properties": {"objectType": "annotation", "name": id}
    })
}

fn features(set: &AnnotationSet) -> Vec<Value> {
    set.features["features"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

fn with(mut fs: Vec<Value>, f: Value) -> Value {
    fs.retain(|x| x["id"] != f["id"]);
    fs.push(f);
    json!({"type": "FeatureCollection", "features": fs})
}

fn without(fs: &[Value], id: &str) -> Value {
    let fs: Vec<Value> = fs.iter().filter(|x| x["id"] != id).cloned().collect();
    json!({"type": "FeatureCollection", "features": fs})
}

#[track_caller]
fn forbidden<T: std::fmt::Debug>(r: patina_core::Result<T>) -> String {
    match r {
        Err(PatinaError::Forbidden(m)) => m,
        other => panic!("expected forbidden, got {other:?}"),
    }
}

#[test]
fn read_annotate_gate() {
    let t = start();
    let (_admin, alice, bob, _g, p, s) = lab(&t, PermissionLevel::ReadAnnotate);

    // bob sees alice's project and its slide, and reads its pixels.
    let projects = b!(bob.list_projects()).unwrap();
    assert_eq!(projects.len(), 1);
    assert_eq!(projects[0].name, "Biopsies");
    let slides = b!(bob.list_slides(&p)).unwrap();
    assert_eq!(slides.len(), 1);
    assert!(slides[0].uri.starts_with(&t.url), "{}", slides[0].uri);
    let src = bob.open_slide(&slides[0].uri).unwrap();
    let tile = b!(src.tile(TileKey::new(0, 0, 0))).unwrap();
    assert!(matches!(tile.data, TileData::Encoded { .. }));
    // Without a token the pixels are refused.
    assert!(matches!(
        patina_remote::open(&slides[0].uri).err(),
        Some(PatinaError::Unauthorized(_))
    ));

    // What each may do, as the desktop app will show it.
    let ab = b!(bob.access(&p)).unwrap();
    assert!(ab.allows(Action::Annotate));
    assert!(!ab.allows(Action::Organise));
    assert!(b!(alice.access(&p)).unwrap().allows(Action::Manage));

    // Both annotate the same slide.
    let a0 = b!(alice.load_annotations(&p, &s)).unwrap();
    let r1 =
        b!(alice.save_annotations(&p, &s, with(vec![], feature("a1", 0.0)), a0.revision)).unwrap();
    let cur = b!(bob.load_annotations(&p, &s)).unwrap();
    assert_eq!(cur.revision, r1);
    let r2 = b!(bob.save_annotations(
        &p,
        &s,
        with(features(&cur), feature("b1", 5.0)),
        cur.revision
    ))
    .unwrap();
    let cur = b!(alice.load_annotations(&p, &s)).unwrap();
    assert_eq!(cur.revision, r2);
    let fs = features(&cur);
    assert_eq!(fs.len(), 2);
    let owner = |id: &str| {
        fs.iter().find(|f| f["id"] == id).unwrap()["properties"]["patina"]["owner"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    assert_eq!(owner("a1"), "alice");
    assert_eq!(owner("b1"), "bob");

    // Neither may move or delete the other's.
    let why = forbidden(b!(bob.save_annotations(
        &p,
        &s,
        with(fs.clone(), feature("a1", 99.0)),
        r2
    )));
    assert!(why.contains("belongs to alice"), "{why}");
    forbidden(b!(bob.save_annotations(&p, &s, without(&fs, "a1"), r2)));
    forbidden(b!(alice.save_annotations(
        &p,
        &s,
        with(fs.clone(), feature("b1", 99.0)),
        r2
    )));
    // Each may move their own. An agent driving bob's window says so, and
    // the revision records it (N62).
    let r3 = b!(bob.save_annotations_via(
        &p,
        &s,
        with(fs.clone(), feature("b1", 7.0)),
        r2,
        Some("agent")
    ))
    .unwrap();
    // A stale save is a conflict, not a silent overwrite.
    assert!(matches!(
        b!(alice.save_annotations(&p, &s, with(fs.clone(), feature("a1", 1.0)), r2)),
        Err(PatinaError::Conflict { expected, actual }) if expected == r2 && actual == r3
    ));

    // bob may tag (an annotation in OMERO's sense) but not reorganise.
    b!(bob.tag_slides(&p, std::slice::from_ref(&s), &["reviewed".into()], &[])).unwrap();
    let why = forbidden(b!(bob.create_dataset(&p, "Bob's", "")));
    assert!(why.contains("read-annotate"), "{why}");

    // Every save is kept.
    let revs = b!(bob.annotation_revisions(&p, &s)).unwrap();
    assert_eq!(
        revs.iter().map(|r| r.revision).collect::<Vec<_>>(),
        vec![r3, r2, r1]
    );
    assert_eq!(revs[1].saved_by, "bob");
    assert_eq!(revs[0].via.as_deref(), Some("agent"));
    assert_eq!(revs[1].via, None);
    let first = b!(bob.annotations_at(&p, &s, r1)).unwrap();
    assert_eq!(features(&first).len(), 1);

    // The audit log: the project owner reads it, bob may not.
    let log = alice.audit_log(Some(&p), 100).unwrap();
    let saves: Vec<&str> = log
        .iter()
        .filter(|e| e.action == "annotations_save")
        .map(|e| e.actor.as_str())
        .collect();
    assert_eq!(saves, vec!["bob", "bob", "alice"]);
    assert!(
        log.iter()
            .any(|e| e.action == "tag_slides" && e.actor == "bob")
    );
    forbidden(bob.audit_log(Some(&p), 10));
}

#[test]
fn levels_change_what_members_see_and_do() {
    let t = start();
    let (admin, alice, bob, g, p, s) = lab(&t, PermissionLevel::Private);
    let save = |who: &ServerStore, id: &str| {
        let cur = b!(who.load_annotations(&p, &s))?;
        b!(who.save_annotations(&p, &s, with(features(&cur), feature(id, 1.0)), cur.revision))
    };
    // Private: bob does not see alice's project at all.
    assert!(b!(bob.list_projects()).unwrap().is_empty());
    assert!(matches!(
        b!(bob.list_slides(&p)),
        Err(PatinaError::NotFound(_))
    ));
    save(&alice, "a1").unwrap();

    // Read-only: bob sees it but cannot annotate.
    admin.set_group_level(g, PermissionLevel::ReadOnly).unwrap();
    assert_eq!(b!(bob.list_projects()).unwrap().len(), 1);
    let why = forbidden(save(&bob, "b1"));
    assert!(why.contains("read-only"), "{why}");
    forbidden(b!(bob.tag_slides(
        &p,
        std::slice::from_ref(&s),
        &["x".into()],
        &[]
    )));

    // Read-write: bob edits alice's annotations and her datasets.
    admin
        .set_group_level(g, PermissionLevel::ReadWrite)
        .unwrap();
    let cur = b!(bob.load_annotations(&p, &s)).unwrap();
    b!(bob.save_annotations(&p, &s, without(&features(&cur), "a1"), cur.revision)).unwrap();
    b!(bob.create_dataset(&p, "Bob's", "")).unwrap();
    // But only the owner (or a group owner) manages the project.
    forbidden(bob.delete_project(&p));

    // A group owner may manage it.
    admin.set_member(g, "bob", GroupRole::Owner).unwrap();
    bob.delete_project(&p).unwrap();
    assert!(b!(alice.list_projects()).unwrap().is_empty());
    assert!(t.dir.path().join("trash").read_dir().unwrap().count() == 1);

    // Members manage nothing in the group; only admins change the level.
    forbidden(alice.set_member(g, "bob", GroupRole::Member));
    forbidden(bob.set_group_level(g, PermissionLevel::Private));
}

#[test]
fn signing_in_and_out() {
    let t = start();
    let admin = login(&t, "admin");
    assert!(admin.me().user.admin);
    assert!(matches!(
        ServerStore::login(
            &t.url,
            "admin",
            "wrong password",
            &ConnectOptions::default()
        ),
        Err(PatinaError::Unauthorized(_))
    ));
    assert!(matches!(
        ServerStore::login(&t.url, "nobody", PASSWORD, &ConnectOptions::default()),
        Err(PatinaError::Unauthorized(_))
    ));
    assert!(matches!(
        ServerStore::with_token(&t.url, "made-up", &ConnectOptions::default()),
        Err(PatinaError::Unauthorized(_))
    ));
    let again = ServerStore::with_token(&t.url, admin.token(), &ConnectOptions::default()).unwrap();
    again.logout().unwrap();
    assert!(matches!(admin.users(), Err(PatinaError::Unauthorized(_))));
    // Short passwords are refused, and only admins add users.
    let admin = login(&t, "admin");
    assert!(admin.create_user("carol", "short", false).is_err());
    admin.create_user("carol", PASSWORD, false).unwrap();
    forbidden(login(&t, "carol").create_user("dave", PASSWORD, false));
    // Failed sign-ins are in the audit log.
    let log = admin.audit_log(None, 100).unwrap();
    assert_eq!(log.iter().filter(|e| e.action == "login_failed").count(), 2);
    // Nobody can create a project before joining a group.
    forbidden(login(&t, "carol").create_project("P", "", None));
}

#[test]
fn an_administrator_in_no_group_can_start_a_project() {
    let t = start();
    let admin = login(&t, "admin");
    // A fresh server: the first project gets a private group of the
    // administrator's own.
    let p = admin.create_project("First", "", None).unwrap();
    assert_eq!(p.group.name, "admin");
    // The only group is used from then on, even by an administrator who
    // is not in it.
    let t = start();
    let admin = login(&t, "admin");
    admin
        .create_group("lab", PermissionLevel::ReadOnly)
        .unwrap();
    assert_eq!(
        admin.create_project("P", "", None).unwrap().group.name,
        "lab"
    );
    // With several, the refusal names them.
    admin
        .create_group("pathology", PermissionLevel::ReadOnly)
        .unwrap();
    let e = admin.create_project("Q", "", None).unwrap_err().to_string();
    assert!(e.contains("lab, pathology"), "{e}");
}

#[test]
fn repeated_wrong_passwords_slow_down_sign_in() {
    let t = start_with(|d| Config {
        data_dir: d.to_path_buf(),
        auth: patina_server::oidc::AuthConfig {
            rate_limit: patina_server::throttle::RateLimit {
                after_failures: 3,
                first_delay_secs: 60,
                ..Default::default()
            },
            ..Default::default()
        },
        ..Config::default()
    });
    login(&t, "admin")
        .create_user("carol", PASSWORD, false)
        .unwrap();
    let opts = ConnectOptions::default();
    for _ in 0..3 {
        assert!(matches!(
            ServerStore::login(&t.url, "admin", "wrong password", &opts),
            Err(PatinaError::Unauthorized(_))
        ));
    }
    // Now even the right password waits, and the server says for how long.
    match ServerStore::login(&t.url, "admin", PASSWORD, &opts) {
        Err(PatinaError::Backend(m)) => assert!(m.contains("try again in"), "{m}"),
        other => panic!("expected a wait, got {:?}", other.map(|_| ())),
    }
    let reply = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .build()
        .new_agent()
        .post(&format!("{}/api/v1/auth/login", t.url))
        .header("content-type", "application/json")
        .send(json!({ "login": "Admin", "password": PASSWORD }).to_string())
        .unwrap();
    assert_eq!(reply.status(), 429);
    let wait: u64 = reply.headers()["retry-after"]
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    assert!((59..=60).contains(&wait), "{wait}");
    // Other accounts are not affected.
    login(&t, "carol");
}

#[test]
fn a_server_project_organises_like_a_local_one() {
    let t = start();
    let (_admin, alice, _bob, _g, p, s) = lab(&t, PermissionLevel::ReadAnnotate);
    let s2 = b!(alice.add_slide(
        &p,
        NewSlide {
            name: "multiplex".into(),
            uri: "patina:demo-multiplex".into(),
            ..Default::default()
        },
    ))
    .unwrap();
    let d = b!(alice.create_dataset(&p, "H&E / batch 1", "first")).unwrap();
    assert_eq!(
        b!(alice.link_slides(&p, &d.id, std::slice::from_ref(&s))).unwrap(),
        1
    );
    b!(alice.set_metadata(
        &p,
        &[s.clone(), s2.clone()],
        "user",
        &[("age".into(), "61".into())]
    ))
    .unwrap();
    b!(alice.set_metadata(
        &p,
        std::slice::from_ref(&s2),
        "user",
        &[("age".into(), "40".into())]
    ))
    .unwrap();
    b!(alice.tag_slides(&p, std::slice::from_ref(&s2), &["needs review".into()], &[])).unwrap();
    let tags = b!(alice.list_tags(&p)).unwrap();
    assert_eq!(tags[0].name, "needs review");
    b!(alice.update_tag(&p, "needs review", None, None, Some(Some("ff0000".into())))).unwrap();
    assert_eq!(
        b!(alice.list_tags(&p)).unwrap()[0].colour.as_deref(),
        Some("ff0000")
    );

    let q: SlideQuery = serde_json::from_value(json!({
        "filter": {"metadata": [{"key": "age", "op": ">", "value": "50"}]}
    }))
    .unwrap();
    let hits = b!(alice.query_slides(&p, &q)).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].id, s);
    assert_eq!(hits[0].datasets, vec![d.id.clone()]);
    assert!(hits[0].uri.starts_with(&t.url));
    // The server read the demo slide's pixel size when it was added.
    assert!(hits[0].pixel_size.is_some());

    let renamed = b!(alice.update_dataset(&p, &d.id, Some("Batch 1".into()), None)).unwrap();
    assert_eq!(renamed.name, "Batch 1");
    b!(alice.delete_dataset(&p, &d.id)).unwrap();
    assert!(b!(alice.list_datasets(&p)).unwrap().is_empty());

    // Thumbnails and display settings.
    // The server makes one when the app has not yet.
    let open = t.server.open_slides();
    let made = b!(alice.thumbnail(&p, &s)).unwrap().unwrap();
    // Covers of many slides must not fill the memory (issue 496).
    assert_eq!(t.server.open_slides(), open, "a cover keeps no slide open");
    let img = image::load_from_memory(&made).unwrap();
    assert_eq!(img.width().max(img.height()), 256);
    assert!(b!(alice.get_slide(&p, &s)).unwrap().has_thumbnail);
    let png = b"\x89PNG\r\n\x1a\nnot really".to_vec();
    b!(alice.set_thumbnail(&p, &s, &png)).unwrap();
    assert_eq!(b!(alice.thumbnail(&p, &s)).unwrap(), Some(png));
    assert_eq!(b!(alice.load_display(&p, &s)).unwrap(), None);

    let info = b!(alice.update_project(&p, Some("Biopsies 2026".into()), None)).unwrap();
    assert_eq!(info.name, "Biopsies 2026");
    assert_eq!(
        b!(alice.remove_slides(&p, std::slice::from_ref(&s2))).unwrap(),
        1
    );
    let trash = b!(alice.list_trash(&p)).unwrap();
    assert!(
        trash
            .iter()
            .any(|e| e.kind == "slide" && e.name == "multiplex")
    );
    let e = trash.iter().find(|e| e.name == "multiplex").unwrap();
    let back = b!(alice.restore(&p, &e.id)).unwrap();
    assert_eq!((&*back.kind, &back.id), ("slide", &s2));
    assert!(b!(alice.get_slide(&p, &s2)).is_ok());
    assert!(b!(alice.restore(&p, &e.id)).is_err());
}

#[test]
fn members_add_slides_only_from_the_slide_folders() {
    let slides = tempfile::tempdir().unwrap();
    std::fs::write(slides.path().join("broken.svs"), b"not a slide").unwrap();
    std::fs::create_dir(slides.path().join("cases")).unwrap();
    let root = slides.path().to_path_buf();
    let t = start_with(|d| Config {
        data_dir: d.to_path_buf(),
        slide_roots: vec![root.clone()],
        ..Config::default()
    });
    let (_admin, alice, ..) = lab(&t, PermissionLevel::ReadAnnotate);
    let p = alice.server_projects().unwrap()[0].info.id.clone();
    let add = |uri: &str| {
        pollster::block_on(alice.add_slide(
            &p,
            NewSlide {
                uri: uri.into(),
                ..Default::default()
            },
        ))
    };
    let outside = t.dir.path().join("server.db");
    forbidden(add(outside.to_str().unwrap()));
    // Inside, but not a slide: refused as unreadable.
    let err = add(root.join("broken.svs").to_str().unwrap()).unwrap_err();
    assert!(err.to_string().contains("cannot open"), "{err}");

    let roots = alice.list_files(None).unwrap();
    assert_eq!(roots.len(), 1);
    let entries = alice.list_files(Some(root.to_str().unwrap())).unwrap();
    let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names, vec!["cases", "broken.svs"]);
    forbidden(alice.list_files(Some(t.dir.path().to_str().unwrap())));
}

#[test]
fn single_user_server() {
    let dir = tempfile::tempdir().unwrap();
    let server = Arc::new(
        Server::new(Config {
            data_dir: dir.path().to_path_buf(),
            single_user: Some("me".into()),
            ..Config::default()
        })
        .unwrap(),
    );
    let token = patina_server::wait(server.setup_single_user("me")).unwrap();
    let mcp = std::fs::read_to_string(dir.path().join("mcp-token")).unwrap();
    assert_ne!(token, mcp, "agents get a token of their own");
    // A restart keeps the account and both tokens, so `claude mcp add`
    // is needed once.
    assert_eq!(
        patina_server::wait(server.setup_single_user("me")).unwrap(),
        token
    );
    assert_eq!(
        std::fs::read_to_string(dir.path().join("mcp-token")).unwrap(),
        mcp
    );
    // Deleting the file gives a new token.
    std::fs::remove_file(dir.path().join("mcp-token")).unwrap();
    patina_server::wait(server.setup_single_user("me")).unwrap();
    assert_ne!(
        std::fs::read_to_string(dir.path().join("mcp-token")).unwrap(),
        mcp
    );
    let rt = tokio::runtime::Runtime::new().unwrap();
    let listener = rt
        .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
        .unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    rt.spawn(async move {
        axum::serve(listener, patina_server::app(server))
            .await
            .unwrap()
    });
    assert!(
        patina_remote::server_info(&url, &ConnectOptions::default())
            .unwrap()
            .single_user
    );
    let me = ServerStore::local(&url, dir.path()).unwrap();
    assert_eq!(me.login_name(), "me");
    assert!(me.me().user.admin);
    // One group, so no need to name it.
    let p = me.create_project("Mine", "my slides", None).unwrap();
    assert_eq!(p.group.name, "Personal");
    assert_eq!(p.info.description, "my slides");
    assert!(p.access.allows(Action::Manage));
}

#[test]
fn https_with_a_self_signed_certificate() {
    let dir = tempfile::tempdir().unwrap();
    let cert = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
    let cert_pem = cert.cert.pem();
    std::fs::write(dir.path().join("cert.pem"), &cert_pem).unwrap();
    std::fs::write(dir.path().join("key.pem"), cert.key_pair.serialize_pem()).unwrap();
    let server = Arc::new(
        Server::new(Config {
            data_dir: dir.path().join("data"),
            ..Config::default()
        })
        .unwrap(),
    );
    let hash = auth::hash_password(PASSWORD).unwrap();
    patina_server::wait(server.db.create_user("admin", "", Some(&hash), true)).unwrap();
    let tls = patina_server::Tls {
        cert: dir.path().join("cert.pem"),
        key: dir.path().join("key.pem"),
    };
    let (tx, rx) = std::sync::mpsc::channel();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let app = patina_server::app(server);
    rt.spawn(async move {
        patina_server::run(app, ([127, 0, 0, 1], 0).into(), Some(tls), move |a| {
            tx.send(a).unwrap();
        })
        .await
        .unwrap()
    });
    let addr = rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
    let url = format!("https://localhost:{}", addr.port());

    let trusted = ConnectOptions {
        ca_pem: Some(cert_pem.into_bytes()),
    };
    let admin = ServerStore::login(&url, "admin", PASSWORD, &trusted).unwrap();
    let g = admin
        .create_group("lab", PermissionLevel::ReadWrite)
        .unwrap();
    admin.set_member(g.id, "admin", GroupRole::Owner).unwrap();
    let p = admin.create_project("P", "", None).unwrap();
    let s = pollster::block_on(admin.add_slide(
        &p.info.id,
        NewSlide {
            uri: "patina:demo".into(),
            ..Default::default()
        },
    ))
    .unwrap();
    let slide = pollster::block_on(admin.get_slide(&p.info.id, &s)).unwrap();
    assert!(slide.uri.starts_with("https://"));
    let src = admin.open_slide(&slide.uri).unwrap();
    pollster::block_on(src.tile(TileKey::new(0, 0, 0))).unwrap();

    // An untrusted certificate is refused.
    let untrusted = ServerStore::login(
        &url,
        "admin",
        PASSWORD,
        &ConnectOptions {
            ca_pem: Some(
                rcgen::generate_simple_self_signed(vec!["localhost".into()])
                    .unwrap()
                    .cert
                    .pem()
                    .into_bytes(),
            ),
        },
    );
    assert!(untrusted.is_err());
}

#[test]
fn prototype_routes_still_work() {
    // `patina-server --demo` with no data folder, as CI's end-to-end job runs it.
    let mut slides = patina_server::Slides::default();
    slides.add("demo", Arc::new(patina_core::SyntheticSource::demo()));
    let t = start_with(move |d| Config {
        data_dir: d.to_path_buf(),
        open_slides: slides,
        ..Config::default()
    });
    let src = patina_remote::open(&format!("{}/slides/demo", t.url)).unwrap();
    pollster::block_on(src.tile(TileKey::new(0, 0, 0))).unwrap();
    let _ = &t.server;
}

#[test]
fn detections_are_stored_for_those_who_may_annotate() {
    let t = start();
    let (_admin, alice, bob, g, p, slide) = lab(&t, PermissionLevel::ReadAnnotate);
    assert_eq!(b!(bob.load_detections(&p, &slide)).unwrap(), None);
    b!(bob.save_detections(&p, &slide, Some(one_cell(1)))).unwrap();
    assert_eq!(
        b!(alice.load_detections(&p, &slide)).unwrap(),
        Some(one_cell(1))
    );
    let admin = login(&t, "admin");
    admin.set_group_level(g, PermissionLevel::ReadOnly).unwrap();
    forbidden(b!(bob.save_detections(&p, &slide, None)));
    b!(alice.save_detections(&p, &slide, None)).unwrap();
    assert_eq!(b!(alice.load_detections(&p, &slide)).unwrap(), None);
}

/// A set of detections with one cell, `size` across.
fn one_cell(size: u8) -> Vec<u8> {
    let far = 10.0 + f32::from(size);
    let mut dets = patina_core::Detections::new();
    let cell = patina_core::Detection {
        id: 1,
        nucleus: vec![[10.0, 10.0], [far, 10.0], [far, far]],
        ..Default::default()
    };
    dets.append(&[], vec![(cell, Vec::new())]);
    dets.encode()
}

/// Bytes that aren't a set of detections are refused, and the cells already
/// stored stay (#816).
#[test]
fn bytes_that_are_not_detections_are_refused_and_the_cells_stay() {
    let t = start();
    let (_admin, alice, _bob, _g, p, slide) = lab(&t, PermissionLevel::ReadAnnotate);
    let cells = one_cell(1);
    let url = format!("{}/api/v1/projects/{p}/slides/{slide}/detections", t.url);
    let agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .build()
        .new_agent();
    let auth = format!("Bearer {}", alice.token());
    let put = |body: &[u8]| {
        let mut r = agent
            .put(&url)
            .header("authorization", &auth)
            .header("content-type", "application/octet-stream")
            .send(body)
            .unwrap();
        (
            r.status().as_u16(),
            r.body_mut().read_to_string().unwrap_or_default(),
        )
    };
    let compact = patina_core::Detections::decode(&cells)
        .unwrap()
        .encode_compact();
    // Both of the app's own forms are taken.
    assert_eq!(put(&compact).0, 204);
    assert_eq!(put(&cells).0, 204);

    let cut_short = &cells[..cells.len() / 2];
    for bad in [&b"junk"[..], b"", cut_short, &compact[..compact.len() / 2]] {
        let (status, text) = put(bad);
        assert_eq!(status, 400, "{} bytes: {text}", bad.len());
        assert_eq!(
            b!(alice.load_detections(&p, &slide)).unwrap().as_ref(),
            Some(&cells)
        );
    }
    let (status, text) = put(b"junk");
    assert_eq!(status, 400);
    assert!(text.contains("not a Patina detection set"), "{text}");
    let r = agent
        .get(format!("{url}/summary"))
        .header("authorization", &auth)
        .call()
        .unwrap();
    assert_eq!(r.status().as_u16(), 200);
}

#[test]
fn stale_detection_save_if_match_is_refused() {
    let t = start();
    let (_admin, alice, bob, _g, p, slide) = lab(&t, PermissionLevel::ReadAnnotate);
    let b_bytes = one_cell(1);
    let a_bytes = one_cell(2);
    let b_fp = patina_core::Detections::fingerprint(&b_bytes);
    let a_fp = patina_core::Detections::fingerprint(&a_bytes);

    // Matching an empty slide succeeds; mismatching an empty slide conflicts.
    assert!(matches!(
        b!(bob.save_detections_if_match(&p, &slide, Some(b_bytes.clone()), Some(&a_fp))),
        Err(PatinaError::Conflict { .. })
    ));
    b!(bob.save_detections_if_match(&p, &slide, Some(b_bytes.clone()), None)).unwrap();

    // Alice replaces the detections with a newer run.
    b!(alice.save_detections(&p, &slide, Some(a_bytes.clone()))).unwrap();

    // Bob's conditional save (PUT or DELETE) with his stale fingerprint is
    // refused, leaving Alice's detections untouched.
    assert!(matches!(
        b!(bob.save_detections_if_match(&p, &slide, None, Some(&b_fp))),
        Err(PatinaError::Conflict { .. })
    ));
    assert!(matches!(
        b!(bob.save_detections_if_match(&p, &slide, Some(one_cell(3)), Some(&b_fp))),
        Err(PatinaError::Conflict { .. })
    ));
    assert_eq!(
        b!(alice.load_detections(&p, &slide)).unwrap(),
        Some(a_bytes)
    );

    // Deleting with the current fingerprint succeeds.
    b!(alice.save_detections_if_match(&p, &slide, None, Some(&a_fp))).unwrap();
    assert_eq!(b!(alice.load_detections(&p, &slide)).unwrap(), None);

    // Compact format=4 re-encodes the bytes, so GET must return the stored
    // bytes' fingerprint in x-patina-fingerprint for browser Undo (#753).
    let stored_bytes = one_cell(1);
    let stored_fp = patina_core::Detections::fingerprint(&stored_bytes);
    b!(alice.save_detections(&p, &slide, Some(stored_bytes))).unwrap();

    let agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .build()
        .new_agent();
    let r = agent
        .get(format!(
            "{}/api/v1/projects/{p}/slides/{slide}/detections?format=4",
            t.url
        ))
        .header("authorization", &format!("Bearer {}", bob.token()))
        .call()
        .unwrap();
    assert_eq!(r.status().as_u16(), 200);
    let header_fp = r
        .headers()
        .get(patina_server::server::FINGERPRINT_HEADER)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let compact_bytes = r.into_body().read_to_vec().unwrap();
    assert_eq!(header_fp.as_deref(), Some(stored_fp.as_str()));
    assert_ne!(
        patina_core::Detections::fingerprint(&compact_bytes),
        stored_fp,
        "format=4 should differ from stored bytes"
    );
    b!(bob.save_detections_if_match(&p, &slide, None, header_fp.as_deref())).unwrap();
    assert_eq!(b!(alice.load_detections(&p, &slide)).unwrap(), None);
}

#[test]
fn an_administrator_may_choose_a_new_projects_id() {
    let t = start();
    let (admin, alice, ..) = lab(&t, PermissionLevel::Private);
    let id = "1512326d-ad21-4099-8cc4-5794eee79349";
    let post = |who: &ServerStore, id: &str| {
        let agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .build()
            .new_agent();
        let mut r = agent
            .post(format!("{}/api/v1/projects", t.url))
            .header("Authorization", format!("Bearer {}", who.token()))
            .header("Content-Type", "application/json")
            .send(json!({"name": "Showcase", "group": "lab", "id": id}).to_string())
            .unwrap();
        let body: Value = serde_json::from_slice(&r.body_mut().read_to_vec().unwrap()).unwrap();
        (r.status().as_u16(), body)
    };
    assert_eq!(post(&alice, id).0, 403);
    for bad in ["", "library", "../x", &id.to_uppercase()] {
        assert_eq!(post(&admin, bad).0, 400, "{bad}");
    }
    let (status, made) = post(&admin, id);
    assert_eq!(status, 200, "{made}");
    assert_eq!(made["id"], id);
    assert_eq!(post(&admin, id).0, 409);
}
