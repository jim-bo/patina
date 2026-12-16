//! A server open to the public: slides from public datasets only, quotas,
//! personal projects that expire, a read-only switch and requests per
//! caller (`crate::limits`).

use std::sync::Arc;

use patina_core::project::{AnnotationSet, NewSlide, ProjectStore};
use patina_core::{GroupRole, PatinaError, PermissionLevel};
use patina_remote::{ConnectOptions, ServerStore};
use patina_server::limits::{LimitsConfig, RateConfig, SlideSources, SlidesConfig};
use patina_server::{Config, Server, auth};
use serde_json::{Value, json};

macro_rules! b {
    ($e:expr) => {
        pollster::block_on($e)
    };
}

const PASSWORD: &str = "a good password";

struct TestServer {
    url: String,
    server: Arc<Server>,
    dir: tempfile::TempDir,
    _rt: tokio::runtime::Runtime,
}

fn start(edit: impl FnOnce(&mut Config)) -> TestServer {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = Config {
        data_dir: dir.path().to_path_buf(),
        name: "Demo".into(),
        ..Config::default()
    };
    edit(&mut cfg);
    let server = Arc::new(Server::new(cfg).unwrap());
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
    let app = rt.block_on(async { patina_server::app(server.clone()) });
    rt.spawn(async move { axum::serve(listener, app).await.unwrap() });
    TestServer {
        url: format!("http://{addr}"),
        server,
        dir,
        _rt: rt,
    }
}

fn login(t: &TestServer, user: &str) -> ServerStore {
    ServerStore::login(&t.url, user, PASSWORD, &ConnectOptions::default()).unwrap()
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .build()
        .new_agent()
}

#[track_caller]
fn forbidden<T: std::fmt::Debug>(r: patina_core::Result<T>) -> String {
    match r {
        Err(PatinaError::Forbidden(m)) => m,
        other => panic!("expected forbidden, got {other:?}"),
    }
}

fn point(id: &str, name: &str) -> Value {
    json!({
        "type": "Feature", "id": id,
        "geometry": {"type": "Point", "coordinates": [1.0, 2.0]},
        "properties": {"objectType": "annotation", "name": name}
    })
}

fn save(who: &ServerStore, p: &str, s: &str, fs: Vec<Value>) -> patina_core::Result<u64> {
    let cur = b!(who.load_annotations(&p.to_owned(), &s.to_owned()))?;
    b!(who.save_annotations(
        &p.to_owned(),
        &s.to_owned(),
        json!({"type": "FeatureCollection", "features": fs}),
        cur.revision,
    ))
}

#[test]
fn a_catalog_only_server_takes_public_datasets_alone() {
    let t = start(|c| {
        c.slides = SlidesConfig {
            sources: SlideSources::Catalog,
            allowed_prefixes: vec!["s3://camelyon-dataset/".into()],
        };
    });
    let admin = login(&t, "admin");
    assert_eq!(
        patina_remote::server_info(&t.url, &ConnectOptions::default())
            .unwrap()
            .slide_sources,
        "catalog"
    );
    let p = admin.create_project("Showcase", "", None).unwrap().info.id;
    // Not even an administrator adds a file from the server ...
    let m = forbidden(b!(admin.add_slide(
        &p,
        NewSlide {
            uri: "patina:demo".into(),
            ..Default::default()
        }
    )));
    assert!(m.contains("public datasets only"), "{m}");
    // ... or a URL outside the public datasets.
    let m = forbidden(b!(admin.add_slide(
        &p,
        NewSlide {
            uri: "s3://someone-else/slide.svs".into(),
            ..Default::default()
        }
    )));
    assert!(m.contains("not one of them"), "{m}");
    // There are no server folders to browse.
    assert!(admin.list_files(None).unwrap().is_empty());
}

#[test]
fn quotas_hold_per_person() {
    let t = start(|c| {
        c.limits = LimitsConfig {
            max_features_per_slide: 2,
            max_projects_per_user: 1,
            max_annotation_mb_per_user: 1,
            ..Default::default()
        };
    });
    let admin = login(&t, "admin");
    admin.create_user("alice", PASSWORD, false).unwrap();
    let g = admin
        .create_group("sandbox", PermissionLevel::ReadAnnotate)
        .unwrap();
    admin.set_member(g.id, "alice", GroupRole::Member).unwrap();
    let alice = login(&t, "alice");
    let p = alice
        .create_project("Mine", "", Some("sandbox"))
        .unwrap()
        .info
        .id;
    let m = forbidden(
        alice
            .create_project("Another", "", Some("sandbox"))
            .map(|_| ()),
    );
    assert!(m.contains("at most 1 projects"), "{m}");

    let s = b!(alice.add_slide(
        &p,
        NewSlide {
            uri: "patina:demo".into(),
            ..Default::default()
        }
    ))
    .unwrap();
    save(&alice, &p, &s, vec![point("a", "a"), point("b", "b")]).unwrap();
    let m = forbidden(save(
        &alice,
        &p,
        &s,
        vec![point("a", "a"), point("b", "b"), point("c", "c")],
    ));
    assert!(m.contains("at most 2 annotations"), "{m}");
    // About 1.1 MB in one annotation's name is past the 1 MB a person keeps.
    let big = "x".repeat(1_100_000);
    let m = forbidden(save(&alice, &p, &s, vec![point("a", &big)]));
    assert!(m.contains("1 MB"), "{m}");
    // The administrator is not counted.
    let admin_set: AnnotationSet = b!(admin.load_annotations(&p, &s)).unwrap();
    assert_eq!(features(&admin_set), 2);
}

fn features(set: &AnnotationSet) -> usize {
    set.features["features"].as_array().map_or(0, Vec::len)
}

#[test]
fn personal_projects_expire_when_unused() {
    let t = start(|c| {
        c.limits = LimitsConfig {
            personal_groups: true,
            idle_days: 14,
            ..Default::default()
        };
    });
    let admin = login(&t, "admin");
    admin.create_user("alice", PASSWORD, false).unwrap();
    let alice = login(&t, "alice");
    // With no group named, a project goes to alice's own group.
    let mine = alice.create_project("Mine", "", None).unwrap();
    assert_eq!(mine.group.name, "personal-alice");
    let listed = alice.server_projects().unwrap();
    let expires = listed[0]
        .expires_at
        .clone()
        .expect("a personal project expires");
    let days = (patina_core::time::parse_rfc3339(&expires).unwrap()
        - patina_core::time::now_secs().unwrap())
        / 86_400;
    assert!((13..=14).contains(&days), "{expires}");
    // A shared project never expires.
    let shared = admin.create_project("Showcase", "", None).unwrap();
    assert!(
        admin
            .server_projects()
            .unwrap()
            .iter()
            .find(|p| p.info.id == shared.info.id)
            .unwrap()
            .expires_at
            .is_none()
    );
    // Nothing is idle yet.
    assert!(t.server.expire_idle_projects().is_empty());
    // Both were last used long ago.
    {
        let c = rusqlite::Connection::open(t.dir.path().join("server.db")).unwrap();
        c.execute(
            "UPDATE project_activity SET at = '2000-01-01T00:00:00Z'",
            [],
        )
        .unwrap();
        c.execute("UPDATE project SET created_at = '2000-01-01T00:00:00Z'", [])
            .unwrap();
    }
    assert_eq!(t.server.expire_idle_projects(), vec![mine.info.id.clone()]);
    assert!(alice.server_projects().unwrap().is_empty());
    assert_eq!(
        admin.server_projects().unwrap().len(),
        1,
        "the shared one stays"
    );
    let log = t.server.db.audit_log(None, None, 100).unwrap();
    assert!(log.iter().any(|e| e.action == "project_expired"));
}

#[test]
fn a_read_only_server_refuses_changes() {
    let t = start(|c| c.read_only = true);
    // Signing in still works.
    let admin = login(&t, "admin");
    assert!(admin.create_project("Anything", "", None).is_err());
    assert!(admin.server_projects().unwrap().is_empty());
}

#[test]
fn requests_are_limited_per_caller() {
    let t = start(|c| {
        c.trusted_proxy = Some("cloudflare".into());
        c.limits = LimitsConfig {
            rate: RateConfig {
                api_per_sec: 1,
                api_burst: 2,
                ..Default::default()
            },
            ..Default::default()
        };
    });
    let ask = |ip: &str| {
        agent()
            .get(&format!("{}/api/v1/server", t.url))
            .header("cf-connecting-ip", ip)
            .call()
            .unwrap()
    };
    assert_eq!(ask("203.0.113.1").status(), 200);
    assert_eq!(ask("203.0.113.1").status(), 200);
    let r = ask("203.0.113.1");
    assert_eq!(r.status(), 429);
    assert!(r.headers().contains_key("retry-after"));
    // Behind Cloudflare, another visitor has a bucket of their own.
    assert_eq!(ask("203.0.113.2").status(), 200);
}
