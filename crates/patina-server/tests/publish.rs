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
    assert_eq!(m.images, vec![patina_server::db::image_id("patina:demo")]);
    assert_eq!(m.image_uris[&m.images[0]], "patina:demo");

    // Everything a viewer reads about the project is there ...
    let base = format!("/api/v1/projects/{p}");
    let image = format!("/api/v1/images/{}", m.images[0]);
    for path in [
        "/api/v1/server".to_owned(),
        "/api/v1/projects".to_owned(),
        base.clone(),
        format!("{base}/access"),
        format!("{base}/slides"),
        format!("{base}/slides/query"),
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
        format!("{base}/findings"),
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

    let found: Value =
        serde_json::from_slice(&body(&out, &m, &format!("{base}/findings"))).unwrap();
    assert_eq!(
        found,
        json!({"findings": [], "can_add": false, "can_carry": false})
    );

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
    patina_server::wait(
        t.server
            .db
            .sync_image_links(&p, &[(s, "/data/slides/case-1.svs".into())]),
    )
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

/// A stand-in for the Worker (deploy/cloudflare): answers GETs from a
/// snapshot folder, refuses everything else.
fn serve_snapshot(rt: &tokio::runtime::Runtime, out: std::path::PathBuf) -> String {
    use axum::http::{Method, StatusCode, Uri, header};
    use axum::response::IntoResponse;
    let m = manifest_at(&out);
    let handler = move |method: Method, uri: Uri| {
        let m = m.clone();
        let out = out.clone();
        async move {
            if method != Method::GET {
                return (StatusCode::METHOD_NOT_ALLOWED, "read only").into_response();
            }
            // As the Worker does: a route published with its query wins.
            let path = uri.path().trim_end_matches('/');
            let with_query = uri.query().map(|q| format!("{path}?{q}"));
            match with_query
                .and_then(|k| m.routes.get(&k))
                .or_else(|| m.routes.get(path))
            {
                Some(e) => {
                    let status = StatusCode::from_u16(e.status.unwrap_or(200)).unwrap();
                    let body = std::fs::read(out.join(&e.blob)).unwrap();
                    (
                        status,
                        [(header::CONTENT_TYPE, e.content_type.clone())],
                        body,
                    )
                        .into_response()
                }
                None if path == "/api/v1/me" => StatusCode::UNAUTHORIZED.into_response(),
                None => StatusCode::NOT_FOUND.into_response(),
            }
        }
    };
    let listener = rt
        .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
        .unwrap();
    let addr = listener.local_addr().unwrap();
    let app = axum::Router::new().fallback(handler);
    rt.spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{addr}")
}

#[test]
fn the_apps_open_a_snapshot_without_signing_in() {
    let t = start();
    let admin = login(&t);
    let (p, s) = showcase(&t, &admin);
    // A second slide, tagged, to find by query.
    let s2 = b!(admin.add_slide(
        &p,
        NewSlide {
            uri: "patina:demo-multiplex".into(),
            name: "second".into(),
            ..Default::default()
        }
    ))
    .unwrap();
    b!(admin.tag_slides(&p, std::slice::from_ref(&s2), &["tumour".into()], &[])).unwrap();
    // Cells on it, which the browser fetches in the compact form.
    let mut cells = patina_core::Detections::new();
    cells.append(
        &["Area".to_owned()],
        (0..50)
            .map(|i| {
                let x = i as f32 * 10.0;
                (
                    patina_core::Detection {
                        nucleus: vec![[x, 0.0], [x + 4.0, 0.0], [x + 4.0, 4.0]],
                        class: Some(if i % 2 == 0 { "Tumor" } else { "Stroma" }.into()),
                        ..Default::default()
                    },
                    vec![i as f32],
                )
            })
            .collect(),
    );
    b!(admin.save_detections(&p, &s2, Some(cells.encode()))).unwrap();
    let out = t.dir.path().join("site");
    publish::publish(
        t.server.clone(),
        &Options {
            out: out.clone(),
            projects: vec![p.clone()],
            ..Default::default()
        },
    )
    .unwrap();
    let site = serve_snapshot(&t._rt, out);

    // A server that wants a sign-in is not opened anonymously ...
    assert!(ServerStore::anonymous(&t.url, &ConnectOptions::default()).is_err());
    // ... a snapshot is.
    let info = patina_remote::server_info(&site, &ConnectOptions::default()).unwrap();
    assert!(info.anonymous && info.read_only);
    let visitor = ServerStore::anonymous(&site, &ConnectOptions::default()).unwrap();
    assert!(visitor.is_anonymous() && visitor.read_only());
    assert_eq!(visitor.me().user.display_name, "Visitor");

    let projects = visitor.server_projects().unwrap();
    assert_eq!(projects.len(), 1);
    assert!(!projects[0].access.allows(patina_core::Action::Annotate));
    assert!(projects[0].access.allows(patina_core::Action::View));
    let pid = projects[0].info.id.clone();
    assert_eq!(b!(visitor.list_slides(&pid)).unwrap().len(), 2);
    let set = b!(visitor.load_annotations(&pid, &s)).unwrap();
    assert_eq!(set.features["features"].as_array().unwrap().len(), 1);

    // Queries are answered on this side, from every slide's record.
    let q = patina_core::project::SlideQuery {
        filter: patina_core::project::SlideFilter {
            tags: vec!["tumour".into()],
            ..Default::default()
        },
        ..Default::default()
    };
    let found = b!(visitor.query_slides(&pid, &q)).unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].id, s2);
    // The image opens at the site, with no token.
    let src = visitor.open_slide(&found[0].uri).unwrap();
    assert!(src.info().width() > 0);
    // Its channel statistics come with it, as the live server works them
    // out, so the viewer reads no raw pixels to set channel ranges.
    let stats = b!(src.precomputed_stats()).expect("published channel stats");
    let uri = &found[0].uri;
    let image = &uri[uri.find("/api/v1/images/").unwrap()..];
    let (status, live) = get(&t, &admin, &format!("{image}/stats"));
    assert_eq!(status, 200);
    let live: Vec<patina_core::ChannelStats> = serde_json::from_slice(&live).unwrap();
    assert_eq!(stats, live);
    assert_eq!(stats.len(), src.info().channels.count());
    assert_eq!(b!(patina_core::channel_stats(src.as_ref())).unwrap(), live);
    // Detections: the stored form, and the compact one at ?format=4.
    use patina_core::DetectionPart;
    let url = visitor
        .detections_url(&pid, &s2, DetectionPart::All)
        .expect("a cookie-less store gives a URL");
    assert!(
        url.starts_with(&site) && url.ends_with(&format!("/slides/{s2}/detections?format=4")),
        "{url}"
    );
    let stored = b!(visitor.load_detections(&pid, &s2)).unwrap().unwrap();
    assert_eq!(stored, cells.encode());
    let compact = ureq::get(&url)
        .call()
        .unwrap()
        .body_mut()
        .read_to_vec()
        .unwrap();
    assert_eq!(&compact[4..8], &4u32.to_le_bytes());
    assert_eq!(
        patina_core::Detections::decode(&compact).unwrap().encode(),
        stored
    );
    // Outlines first, then the measurements, make the same set.
    let fetch = |part| {
        let url = visitor.detections_url(&pid, &s2, part).unwrap();
        assert!(url.ends_with(part.query()), "{url}");
        ureq::get(&url)
            .call()
            .unwrap()
            .body_mut()
            .read_to_vec()
            .unwrap()
    };
    let mut outlines = patina_core::Detections::decode(&fetch(DetectionPart::Outlines)).unwrap();
    assert_eq!(outlines.len(), cells.len());
    assert!(outlines.columns().is_empty());
    let values = b!(visitor.load_detection_part(&pid, &s2, DetectionPart::Values))
        .unwrap()
        .expect("published measurements");
    assert_eq!(values, fetch(DetectionPart::Values));
    assert_eq!(outlines.attach_values(&values).unwrap(), cells.len());
    assert_eq!(outlines.encode(), stored);
    // RGB images have none.
    let rgb = patina_server::db::image_id("patina:demo");
    assert_eq!(
        get(&t, &admin, &format!("/api/v1/images/{rgb}/stats")).0,
        404
    );
    // Changes are refused.
    assert!(
        b!(visitor.save_annotations(
            &pid,
            &s,
            json!({"type": "FeatureCollection", "features": []}),
            1
        ))
        .is_err()
    );
}

#[test]
fn slide_queries_work_on_a_read_only_server() {
    let t = start();
    let admin = login(&t);
    let (p, _) = showcase(&t, &admin);
    // GET .../slides/query is the query with no filter.
    let (status, all) = get(&t, &admin, &format!("/api/v1/projects/{p}/slides/query"));
    assert_eq!(status, 200);
    let post = b!(admin.query_slides(&p, &Default::default())).unwrap();
    let all: Vec<patina_core::project::Slide> = serde_json::from_slice(&all).unwrap();
    assert_eq!(all.len(), post.len());
    assert_eq!(all[0].id, post[0].id);
}

#[test]
fn tiles_are_rendered_ahead_for_the_site() {
    let t = start();
    let admin = login(&t);
    let (p, _) = showcase(&t, &admin);
    // A multichannel image, whose tiles the viewer asks for by channel.
    b!(admin.add_slide(
        &p,
        NewSlide {
            uri: "patina:demo-multiplex".into(),
            ..Default::default()
        }
    ))
    .unwrap();
    let out = t.dir.path().join("site");
    let opts = |version: &str, max: u64| Options {
        out: out.clone(),
        projects: vec![p.clone()],
        version: Some(version.into()),
        tiles: true,
        tile_levels: Some(2),
        max_tiles: max,
        jobs: 2,
        ..Default::default()
    };
    // Too many tiles for the limit: nothing is published.
    let e = publish::publish(t.server.clone(), &opts("v0", 1)).unwrap_err();
    assert!(e.contains("--max-tiles 1"), "{e}");
    assert!(!out.join("current.json").exists());

    let m = publish::publish(t.server.clone(), &opts("v1", 0)).unwrap();
    // For the Worker's tests (deploy/cloudflare): keep this snapshot.
    if let Some(keep) = std::env::var_os("PATINA_SNAPSHOT_OUT") {
        let keep = std::path::PathBuf::from(keep);
        for f in walk(&out) {
            let to = keep.join(f.strip_prefix(&out).unwrap());
            std::fs::create_dir_all(to.parent().unwrap()).unwrap();
            std::fs::copy(&f, to).unwrap();
        }
    }
    let demo = patina_server::db::image_id("patina:demo");
    let mx = patina_server::db::image_id("patina:demo-multiplex");
    assert_eq!(m.tiles.len(), 2, "{:?}", m.tiles);
    let set = &m.tiles[&demo];
    assert_eq!(set.levels.len(), 2);
    let files = walk(&out.join("tiles"));
    assert_eq!(files.len() as u64, set.count + m.tiles[&mx].count);
    // The multichannel image: a view tile per channel, named as the
    // Worker names them, each what the server answers.
    let mset = &m.tiles[&mx];
    let level = mset.levels[0];
    let (status, live) = get(
        &t,
        &admin,
        &format!("/api/v1/images/{mx}/tiles/{level}/0/0?c=2&enc=view"),
    );
    assert_eq!(status, 200);
    assert_eq!(&live[..4], b"PCV1");
    assert_eq!(
        live,
        std::fs::read(out.join(format!("tiles/{mx}/{level}/0/0.c2.view"))).unwrap()
    );
    // Each is what the server answers at that address.
    let level = set.levels[0];
    let path = format!("/api/v1/images/{demo}/tiles/{level}/0/0");
    let (status, live) = get(&t, &admin, &path);
    assert_eq!(status, 200);
    assert_eq!(
        live,
        std::fs::read(out.join(format!("tiles/{demo}/{level}/0/0"))).unwrap()
    );
    assert_eq!(&live[..2], &[0xff, 0xd8], "a JPEG");

    // More levels of the multichannel image than the default, when asked
    // for (all of them would be thousands of tiles here).
    let more = publish::publish(
        t.server.clone(),
        &Options {
            multichannel_levels: Some(mset.levels.len() + 1),
            ..opts("v1b", 0)
        },
    )
    .unwrap();
    assert_eq!(more.tiles[&mx].levels.len(), mset.levels.len() + 1);

    // A later run keeps the tiles it finds.
    let before = std::fs::metadata(&files[0]).unwrap().modified().unwrap();
    publish::publish(t.server.clone(), &opts("v2", 0)).unwrap();
    assert_eq!(
        std::fs::metadata(&files[0]).unwrap().modified().unwrap(),
        before
    );
}

#[test]
fn the_tile_server_answers_as_the_full_server_does() {
    let t = start();
    let admin = login(&t);
    showcase(&t, &admin);
    let tiles = patina_server::tiles_only::router(Arc::new(Default::default()));
    let listener = t
        ._rt
        .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
        .unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    t._rt
        .spawn(async move { axum::serve(listener, tiles).await.unwrap() });
    let agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .build()
        .new_agent();
    let ask = |path: &str, uri: Option<&str>| {
        let mut req = agent.get(format!("{url}{path}"));
        if let Some(u) = uri {
            req = req.header(patina_server::tiles_only::HEADER, u);
        }
        let mut r = req.call().unwrap();
        (r.status().as_u16(), r.body_mut().read_to_vec().unwrap())
    };
    assert_eq!(ask("/health", None).0, 200);

    let demo = patina_server::db::image_id("patina:demo");
    let path = format!("/api/v1/images/{demo}/tiles/0/0/0");
    let (status, bytes) = ask(&path, Some("patina:demo"));
    assert_eq!(status, 200);
    assert_eq!(bytes, get(&t, &admin, &path).1, "same bytes as the server");
    let (status, info) = ask(&format!("/api/v1/images/{demo}/info"), Some("patina:demo"));
    assert_eq!(status, 200);
    assert_eq!(
        info,
        get(&t, &admin, &format!("/api/v1/images/{demo}/info")).1
    );

    // The URI must be given, be the image's own, and be public.
    assert_eq!(ask(&path, None).0, 400);
    assert_eq!(ask(&path, Some("patina:demo-multiplex")).0, 403);
    let private = "/data/slides/case-1.svs";
    let id = patina_server::db::image_id(private);
    assert_eq!(
        ask(&format!("/api/v1/images/{id}/tiles/0/0/0"), Some(private)).0,
        403
    );
}
