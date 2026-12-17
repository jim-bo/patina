//! `patina-server publish-static`: a read-only snapshot of chosen projects
//! for a view-only site (`crate::publish`).

use std::sync::Arc;

use patina_core::project::{NewSlide, ProjectStore};
use patina_remote::{ConnectOptions, ServerStore};
use patina_server::publish::{self, Manifest, Options};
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

fn start() -> TestServer {
    let dir = tempfile::tempdir().unwrap();
    let cfg = Config {
        data_dir: dir.path().to_path_buf(),
        name: "Showcase".into(),
        ..Config::default()
    };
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

fn login(t: &TestServer) -> ServerStore {
    ServerStore::login(&t.url, "admin", PASSWORD, &ConnectOptions::default()).unwrap()
}

fn get(t: &TestServer, who: &ServerStore, path: &str) -> (u16, Vec<u8>) {
    let agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .build()
        .new_agent();
    let mut r = agent
        .get(format!("{}{path}", t.url))
        .header("Authorization", format!("Bearer {}", who.token()))
        .call()
        .unwrap();
    (r.status().as_u16(), r.body_mut().read_to_vec().unwrap())
}

/// A showcase project with one generated slide and an annotation, and a
/// second project nobody publishes.
fn showcase(t: &TestServer, who: &ServerStore) -> (String, String) {
    let p = who
        .create_project("Showcase", "On show", None)
        .unwrap()
        .info
        .id;
    let s = b!(who.add_slide(
        &p,
        NewSlide {
            uri: "patina:demo".into(),
            ..Default::default()
        }
    ))
    .unwrap();
    let feature = json!({
        "type": "Feature", "id": "a1",
        "geometry": {"type": "Point", "coordinates": [1.0, 2.0]},
        "properties": {"name": "tumour"}
    });
    b!(who.save_annotations(
        &p,
        &s,
        json!({"type": "FeatureCollection", "features": [feature]}),
        0
    ))
    .unwrap();
    who.create_project("Private work", "", None).unwrap();
    let _ = t;
    (p, s)
}

fn walk(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            out.extend(walk(&p));
        } else {
            out.push(p);
        }
    }
    out
}

fn manifest_at(out: &std::path::Path) -> Manifest {
    let current: Value =
        serde_json::from_slice(&std::fs::read(out.join("current.json")).unwrap()).unwrap();
    let m = current["manifest"].as_str().unwrap();
    serde_json::from_slice(&std::fs::read(out.join(m)).unwrap()).unwrap()
}

fn body(out: &std::path::Path, m: &Manifest, path: &str) -> Vec<u8> {
    let e = m
        .routes
        .get(path)
        .unwrap_or_else(|| panic!("{path} not published"));
    std::fs::read(out.join(&e.blob)).unwrap()
}

#[test]
fn a_snapshot_matches_the_live_server() {
    let t = start();
    let admin = login(&t);
    let (p, s) = showcase(&t, &admin);
    let out = t.dir.path().join("site");
    let m = publish::publish(
        t.server.clone(),
        &Options {
            out: out.clone(),
            projects: vec![p.clone()],
            version: Some("v1".into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(m, manifest_at(&out));
    // For the Worker's tests (deploy/cloudflare): keep this snapshot.
    if let Some(keep) = std::env::var_os("PATINA_SNAPSHOT_OUT") {
        let keep = std::path::PathBuf::from(keep);
        for f in walk(&out) {
            let to = keep.join(f.strip_prefix(&out).unwrap());
            std::fs::create_dir_all(to.parent().unwrap()).unwrap();
            std::fs::copy(&f, to).unwrap();
        }
    }
    assert_eq!(m.images, vec![patina_server::db::image_id("patina:demo")]);

    // Everything a viewer reads about the project is there ...
    let base = format!("/api/v1/projects/{p}");
    let image = format!("/api/v1/images/{}", m.images[0]);
    for path in [
        "/api/v1/server".to_owned(),
        "/api/v1/projects".to_owned(),
        base.clone(),
        format!("{base}/access"),
        format!("{base}/slides"),
        format!("{base}/datasets"),
        format!("{base}/tags"),
        format!("{base}/phi"),
        format!("{base}/slides/{s}"),
        format!("{base}/slides/{s}/annotations"),
        format!("{base}/slides/{s}/display"),
        format!("{base}/slides/{s}/detections"),
        format!("{image}/info"),
    ] {
        assert!(m.routes.contains_key(&path), "{path} missing");
    }
    // ... and a slide with no detections yet keeps the live answer, 204.
    assert_eq!(
        m.routes[&format!("{base}/slides/{s}/detections")].status,
        Some(204)
    );

    // Responses that are not rewritten are byte for byte the live
    // server's, so the site and the server stay one API.
    let rewritten = [
        "/api/v1/server".to_owned(),
        "/api/v1/projects".to_owned(),
        base.clone(),
        format!("{base}/access"),
    ];
    for (path, e) in &m.routes {
        if rewritten.contains(path) {
            continue;
        }
        let (status, live) = get(&t, &admin, path);
        assert_eq!(Some(status).filter(|s| *s != 200), e.status, "{path}");
        assert_eq!(live, body(&out, &m, path), "{path} differs from the server");
    }

    // The site is anonymous and read-only, and lists the published
    // project alone, as something a visitor may only view.
    let info: Value = serde_json::from_slice(&body(&out, &m, "/api/v1/server")).unwrap();
    assert_eq!(info["read_only"], true);
    assert_eq!(info["anonymous"], true);
    assert_eq!(info["sign_in"], json!([]));
    let list: Value = serde_json::from_slice(&body(&out, &m, "/api/v1/projects")).unwrap();
    assert_eq!(list.as_array().unwrap().len(), 1);
    assert_eq!(list[0]["id"], p.as_str());
    assert_eq!(list[0]["access"]["level"], "read-only");
    assert_eq!(list[0]["access"]["admin"], false);
    // It still reads as the client's project type.
    let parsed: Vec<patina_remote::store::ServerProject> = serde_json::from_value(list).unwrap();
    assert_eq!(parsed[0].info.name, "Showcase");
    let live_info = patina_remote::server_info(&t.url, &ConnectOptions::default()).unwrap();
    assert_eq!(live_info.name, info["name"].as_str().unwrap());

    // The publishing token is gone.
    assert!(!m.routes.keys().any(|k| k.contains("token")));

    // A second publish shares unchanged blobs and switches current.json.
    let m2 = publish::publish(
        t.server.clone(),
        &Options {
            out: out.clone(),
            projects: vec![p.clone()],
            version: Some("v2".into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(manifest_at(&out).version, "v2");
    assert!(out.join("manifests/v1.json").exists());
    let blobs = std::fs::read_dir(out.join("blobs")).unwrap().count();
    let distinct: std::collections::BTreeSet<_> = m
        .routes
        .values()
        .chain(m2.routes.values())
        .map(|e| e.blob.clone())
        .collect();
    assert_eq!(blobs, distinct.len());
    // The same version is not written twice.
    let again = publish::publish(
        t.server.clone(),
        &Options {
            out,
            projects: vec![p],
            version: Some("v2".into()),
            ..Default::default()
        },
    );
    assert!(again.unwrap_err().contains("already published"));
}

#[test]
fn only_public_images_are_published() {
    let t = start();
    let admin = login(&t);
    let p = admin.create_project("Lab", "", None).unwrap().info.id;
    let s = b!(admin.add_slide(
        &p,
        NewSlide {
            uri: "patina:demo".into(),
            ..Default::default()
        }
    ))
    .unwrap();
    // Point the slide at a file of the server's own, as if added from a
    // slide folder (no such file is needed to refuse it).
    t.server
        .db
        .sync_image_links(&p, &[(s, "/data/slides/case-1.svs".into())])
        .unwrap();
    let out = t.dir.path().join("site");
    let e = publish::publish(
        t.server.clone(),
        &Options {
            out: out.clone(),
            projects: vec![p],
            ..Default::default()
        },
    )
    .unwrap_err();
    assert!(e.contains("/data/slides/case-1.svs (unknown)"), "{e}");
    // Nothing was written.
    assert!(!out.exists());
}

#[test]
fn which_images_count_as_public() {
    let open = "s3://camelyon-dataset/CAMELYON16/images/normal_001.tif";
    assert!(publish::publishable(open, "public_source", &[]));
    assert!(publish::publishable(
        open,
        "public_source",
        &["s3://camelyon-dataset/".into()]
    ));
    assert!(!publish::publishable(
        open,
        "public_source",
        &["s3://other/".into()]
    ));
    assert!(!publish::publishable(open, "no_findings", &[]));
    assert!(!publish::publishable(open, "unknown", &[]));
    assert!(!publish::publishable(
        "/data/slides/a.svs",
        "public_source",
        &[]
    ));
    assert!(publish::publishable("patina:demo", "unknown", &[]));
}
