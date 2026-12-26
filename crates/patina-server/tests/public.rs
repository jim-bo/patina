//! A server open to the public: slides from public datasets only, quotas,
//! personal projects that expire, a read-only switch and requests per
//! caller (`crate::limits`).

use std::sync::Arc;

use patina_core::project::{AnnotationSet, NewSlide, ProjectStore};
use patina_core::{GroupRole, PatinaError, PermissionLevel};
use patina_remote::{ConnectOptions, ServerStore};
use patina_server::limits::{GuestsConfig, LimitsConfig, RateConfig, SlideSources, SlidesConfig};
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
    patina_server::wait(server.db.create_user("admin", "Admin", Some(&hash), true)).unwrap();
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
            ..Default::default()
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
            max_revisions_per_slide: 2,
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
    // The history keeps the newest two saves.
    save(&alice, &p, &s, vec![point("a", "a")]).unwrap();
    save(&alice, &p, &s, vec![point("b", "b")]).unwrap();
    let kept = b!(alice.annotation_revisions(&p, &s)).unwrap();
    assert_eq!(kept.len(), 2, "{kept:?}");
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
    assert!(patina_server::wait(t.server.expire_idle_projects()).is_empty());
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
    assert_eq!(
        patina_server::wait(t.server.expire_idle_projects()),
        vec![mine.info.id.clone()]
    );
    assert!(alice.server_projects().unwrap().is_empty());
    assert_eq!(
        admin.server_projects().unwrap().len(),
        1,
        "the shared one stays"
    );
    let log = patina_server::wait(t.server.db.audit_log(None, None, 100)).unwrap();
    assert!(log.iter().any(|e| e.action == "project_expired"));
}

#[test]
fn a_read_only_server_refuses_changes() {
    let t = start(|c| c.read_only = true);
    // Signing in still works.
    let admin = login(&t, "admin");
    assert!(admin.create_project("Anything", "", None).is_err());
    assert!(admin.server_projects().unwrap().is_empty());
    // Finding slides is a POST, but it changes nothing.
    let r = agent()
        .post(format!("{}/api/v1/projects/nope/slides/query", t.url))
        .header("Authorization", format!("Bearer {}", admin.token()))
        .header("Content-Type", "application/json")
        .send("{}")
        .unwrap();
    assert_eq!(r.status(), 404);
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

/// Issue 443: too many nuclei were refused only after their download.
#[test]
fn the_most_detections_a_slide_can_have_fit_one_request() {
    for (mb, most) in [(8, 8 << 20), (0, 256 << 20), (4096, patina_core::MOST_SENT)] {
        let t = start(|c| c.limits.max_request_mb = mb);
        assert_eq!(login(&t, "admin").detections_limit(), Some(most));
    }
}

#[test]
fn a_server_behind_a_worker_takes_only_its_requests() {
    let secret = "0123456789abcdef0123456789abcdef";
    let t = start(|c| {
        let file = c.data_dir.join("proxy.secret");
        std::fs::write(&file, format!("{secret}\n")).unwrap();
        c.trusted_proxy = Some("worker".into());
        c.proxy_secret_file = Some(file);
        c.limits.rate = RateConfig {
            api_per_sec: 1,
            api_burst: 1,
            ..Default::default()
        };
    });
    let ask = |path: &str, secret: Option<&str>, visitor: &str| {
        let mut r = agent()
            .get(format!("{}{path}", t.url))
            .header("x-patina-visitor", visitor)
            // Whatever a visitor claims here is not believed.
            .header("cf-connecting-ip", "203.0.113.9");
        if let Some(s) = secret {
            r = r.header("x-patina-proxy-secret", s);
        }
        r.call().unwrap().status().as_u16()
    };
    // Pages, the API, agents' door and slide images alike.
    for path in ["/", "/sign-in", "/api/v1/server", "/mcp", "/slides"] {
        assert_eq!(ask(path, None, "203.0.113.1"), 403, "{path}");
    }
    let wrong = "x".repeat(32);
    assert_eq!(ask("/api/v1/server", Some(&wrong), "203.0.113.1"), 403);
    // Each visitor has a bucket of their own, by the address the site gives.
    assert_eq!(ask("/api/v1/server", Some(secret), "203.0.113.1"), 200);
    assert_eq!(ask("/api/v1/server", Some(secret), "203.0.113.1"), 429);
    assert_eq!(ask("/api/v1/server", Some(secret), "203.0.113.2"), 200);
}

#[test]
fn wrong_proxy_settings_stop_the_server() {
    let try_with = |proxy: Option<&str>, secret: Option<&str>| {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("proxy.secret");
        std::fs::write(&file, secret.unwrap_or_default()).unwrap();
        Server::new(Config {
            data_dir: dir.path().to_path_buf(),
            trusted_proxy: proxy.map(Into::into),
            proxy_secret_file: secret.map(|_| file),
            ..Config::default()
        })
        .map(|_| ())
        .map_err(|e| e.to_string())
    };
    let long = "x".repeat(32);
    try_with(None, None).unwrap();
    try_with(Some("cloudflare"), None).unwrap();
    try_with(Some("worker"), Some(&long)).unwrap();
    for (proxy, secret, says) in [
        (Some("worker"), None, "needs proxy_secret_file"),
        (Some("worker"), Some("short"), "at least 32"),
        (Some("cloudflare"), Some(&*long), "needs trusted_proxy"),
        (Some("wroker"), None, "use cloudflare or worker"),
    ] {
        let e = try_with(proxy, secret).unwrap_err();
        assert!(e.contains(says), "{e}");
    }
}

/// The first slide's image URL in `p`, as clients get it.
fn image_of(t: &TestServer, who: &ServerStore, p: &str) -> String {
    let body = agent()
        .get(format!("{}/api/v1/projects/{p}/slides", t.url))
        .header("Authorization", format!("Bearer {}", who.token()))
        .call()
        .unwrap()
        .body_mut()
        .read_to_string()
        .unwrap();
    let r: Value = serde_json::from_str(&body).unwrap();
    let uri = r[0]["uri"].as_str().unwrap_or_default().to_owned();
    let at = uri.find("/api/v1/images/").expect("an image URL");
    uri[at..].to_owned()
}

#[test]
fn private_images_need_a_sign_in() {
    let t = start(|c| c.slides.public_tiles = true);
    let admin = login(&t, "admin");
    let p = admin.create_project("Lab", "", None).unwrap().info.id;
    b!(admin.add_slide(
        &p,
        NewSlide {
            uri: "patina:demo".into(),
            ..Default::default()
        }
    ))
    .unwrap();
    let image = image_of(&t, &admin, &p);
    // A file of the server's own is never public, whatever the setting.
    let tile = format!("{}{image}/tiles/0/0/0", t.url);
    let r = agent().get(&tile).call().unwrap();
    assert_eq!(r.status(), 401);
    let r = agent()
        .get(&tile)
        .header("Authorization", format!("Bearer {}", admin.token()))
        .call()
        .unwrap();
    assert_eq!(r.status(), 200);
    let cache = r.headers()["cache-control"].to_str().unwrap().to_owned();
    assert!(cache.starts_with("private"), "{cache}");
    // A token that doesn't work is refused, not taken for nobody.
    let r = agent()
        .get(&tile)
        .header("Authorization", "Bearer nonsense")
        .call()
        .unwrap();
    assert_eq!(r.status(), 401);
}

/// Streams one CAMELYON16 tile from the public bucket, so it runs with
/// `PATINA_NETWORK_TESTS=1`; `SlidesConfig::is_public` is tested offline.
#[test]
fn public_dataset_tiles_need_no_sign_in() {
    if std::env::var_os("PATINA_NETWORK_TESTS").is_none() {
        eprintln!("skipped: set PATINA_NETWORK_TESTS=1 to stream a CAMELYON16 slide");
        return;
    }
    let t = start(|c| {
        c.slides = SlidesConfig {
            sources: SlideSources::Catalog,
            allowed_prefixes: vec!["s3://camelyon-dataset/".into()],
            public_tiles: true,
            ..Default::default()
        };
    });
    let admin = login(&t, "admin");
    let p = admin.create_project("Showcase", "", None).unwrap().info.id;
    admin
        .register_slides(
            &p,
            json!({"source": "catalog:camelyon16", "slides": [
                {"path": "s3://camelyon-dataset/CAMELYON16/images/normal_001.tif"}
            ]}),
        )
        .unwrap();
    let image = image_of(&t, &admin, &p);
    let r = agent()
        .get(format!("{}{image}/tiles/9/0/0", t.url))
        .call()
        .unwrap();
    assert_eq!(r.status(), 200);
    let cache = r.headers()["cache-control"].to_str().unwrap().to_owned();
    assert!(cache.starts_with("public"), "{cache}");
}

fn guest(t: &TestServer) -> ureq::http::Response<ureq::Body> {
    agent()
        .post(format!("{}/api/v1/auth/guest", t.url))
        .header("Content-Type", "application/json")
        .send(json!({"client": "test"}).to_string())
        .unwrap()
}

#[test]
fn guests_try_the_server_without_an_account() {
    // Off unless asked.
    let off = start(|_| {});
    assert_eq!(guest(&off).status(), 403);

    let t = start(|c| {
        c.guests = GuestsConfig {
            enabled: true,
            per_hour: 2,
            ..Default::default()
        };
        c.limits = LimitsConfig {
            personal_groups: true,
            idle_days: 14,
            ..Default::default()
        };
    });
    let info = patina_remote::server_info(&t.url, &ConnectOptions::default()).unwrap();
    assert!(
        info.sign_in.contains(&"guest".to_owned()),
        "{:?}",
        info.sign_in
    );
    // The sign-in page offers it.
    let page = agent()
        .get(format!("{}/sign-in", t.url))
        .call()
        .unwrap()
        .body_mut()
        .read_to_string()
        .unwrap();
    assert!(page.contains("Try it as a guest"));

    let mut r = guest(&t);
    assert_eq!(r.status(), 200);
    let reply: Value = serde_json::from_str(&r.body_mut().read_to_string().unwrap()).unwrap();
    let name = reply["user"]["login"].as_str().unwrap().to_owned();
    assert!(name.starts_with("guest-"), "{name}");
    let token = reply["token"].as_str().unwrap().to_owned();
    let g = ServerStore::with_token(&t.url, &token, &ConnectOptions::default()).unwrap();
    // A guest's project is their own, and expires like anyone's.
    let mine = g.create_project("Trying", "", None).unwrap();
    assert_eq!(mine.group.name, format!("personal-{name}"));
    assert!(g.server_projects().unwrap()[0].expires_at.is_some());

    // Two an hour here; apps use ServerStore::guest.
    let second = ServerStore::guest(&t.url, &ConnectOptions::default()).unwrap();
    assert!(second.login_name().starts_with("guest-"));
    let r = guest(&t);
    assert_eq!(r.status(), 429);
    assert!(r.headers().contains_key("retry-after"));

    // Signed out, a guest can never come back: the account is closed.
    assert_eq!(
        patina_server::wait(t.server.close_finished_guests()),
        0,
        "both still signed in"
    );
    drop(second);
    g.logout().unwrap();
    {
        let c = rusqlite::Connection::open(t.dir.path().join("server.db")).unwrap();
        c.execute(
            "UPDATE guest_user SET created_at = '2000-01-01T00:00:00Z'",
            [],
        )
        .unwrap();
    }
    assert_eq!(patina_server::wait(t.server.close_finished_guests()), 1);
    let users = login(&t, "admin").users().unwrap();
    let closed = users.iter().find(|u| u.login == name).unwrap();
    assert!(closed.disabled);
}

#[test]
fn a_browser_tries_the_server_as_a_guest() {
    let t = start(|c| {
        c.guests = GuestsConfig {
            enabled: true,
            ..Default::default()
        };
    });
    // The web shell's "Try it as a guest": the session cookie, no token.
    let mut r = agent()
        .post(format!("{}/api/v1/auth/session", t.url))
        .header("Content-Type", "application/json")
        .header("x-patina-csrf", "1")
        .send(json!({"guest": true, "client": "test"}).to_string())
        .unwrap();
    assert_eq!(r.status(), 200);
    let cookie = r.headers()["set-cookie"].to_str().unwrap().to_owned();
    assert!(cookie.contains("HttpOnly"), "{cookie}");
    let body = r.body_mut().read_to_string().unwrap();
    assert!(!body.contains("token"), "{body}");
    let pair = cookie.split(';').next().unwrap().to_owned();
    let me: Value = serde_json::from_str(
        &agent()
            .get(format!("{}/api/v1/me", t.url))
            .header("Cookie", &pair)
            .call()
            .unwrap()
            .body_mut()
            .read_to_string()
            .unwrap(),
    )
    .unwrap();
    assert!(
        me["user"]["login"].as_str().unwrap().starts_with("guest-"),
        "{me}"
    );

    // Not without the CSRF header, and not where guests are off.
    let r = agent()
        .post(format!("{}/api/v1/auth/session", t.url))
        .header("Content-Type", "application/json")
        .send(json!({"guest": true}).to_string())
        .unwrap();
    assert_eq!(r.status(), 403);
    let off = start(|_| {});
    let r = agent()
        .post(format!("{}/api/v1/auth/session", off.url))
        .header("Content-Type", "application/json")
        .header("x-patina-csrf", "1")
        .send(json!({"guest": true}).to_string())
        .unwrap();
    assert_eq!(r.status(), 403);
}

/// Slides that each person needs their own access to stay off servers,
/// whoever asks and whatever the server's settings allow.
#[test]
fn a_dataset_with_terms_to_accept_stays_off_servers() {
    let uri =
        "hf://datasets/MahmoodLab/hest@7e8d5a0b0aace41d8c8ec0f6ecea80e4ad2a61ec/wsis/TENX95.tif";
    for sources in [SlideSources::Files, SlideSources::Catalog] {
        let t = start(|c| {
            c.slides = SlidesConfig {
                sources,
                allowed_prefixes: vec!["hf://".into()],
                public_tiles: true,
                ..Default::default()
            };
        });
        let admin = login(&t, "admin");
        let p = admin.create_project("Gated", "", None).unwrap().info.id;
        let m = forbidden(b!(admin.add_slide(
            &p,
            NewSlide {
                uri: uri.into(),
                public_source: Some("hest-1k".into()),
                ..Default::default()
            }
        )));
        assert!(m.contains("own access"), "{m}");
        let auth = format!("Bearer {}", admin.token());
        for path in [
            format!("projects/{p}/catalog/hest-1k/plan"),
            format!("projects/{p}/catalog/hest-1k/load"),
            "catalog/hest-1k/copy".to_owned(),
        ] {
            let mut r = agent()
                .post(format!("{}/api/v1/{path}", t.url))
                .header("authorization", &auth)
                .header("content-type", "application/json")
                .send("{}")
                .unwrap();
            let said = r.body_mut().read_to_string().unwrap();
            assert_eq!(r.status(), 403, "{path}: {said}");
            assert!(said.contains("own access"), "{path}: {said}");
        }
    }
    assert!(patina_server::server::open_uri(uri).is_err());
}
