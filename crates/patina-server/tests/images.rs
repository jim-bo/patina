//! Images: one server-wide record per slide file, shared by every project
//! that uses it. Two people with the same file in their own projects get
//! the same image URL, the same tiles and the same PHI status, and someone
//! with neither project cannot read it.

use std::sync::Arc;

use patina_core::project::{NewSlide, ProjectStore};
use patina_core::{GroupRole, PatinaError, PermissionLevel, TileKey};
use patina_remote::{ConnectOptions, ServerStore};
use patina_server::{Config, Server, auth};

macro_rules! b {
    ($e:expr) => {
        pollster::block_on($e)
    };
}

const PASSWORD: &str = "a good password";

struct TestServer {
    url: String,
    server: Arc<Server>,
    rt: tokio::runtime::Runtime,
}

fn config(dir: &std::path::Path) -> Config {
    Config {
        data_dir: dir.to_path_buf(),
        name: "Test server".into(),
        ..Config::default()
    }
}

fn serve(server: Arc<Server>) -> TestServer {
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
        rt,
    }
}

fn start(dir: &std::path::Path) -> TestServer {
    let server = Arc::new(Server::new(config(dir)).unwrap());
    let hash = auth::hash_password(PASSWORD).unwrap();
    patina_server::wait(server.db.create_user("admin", "Admin", Some(&hash), true)).unwrap();
    serve(server)
}

fn login(t: &TestServer, user: &str) -> ServerStore {
    ServerStore::login(&t.url, user, PASSWORD, &ConnectOptions::default()).unwrap()
}

/// GET `path` as `who`, returning the status.
fn status(t: &TestServer, who: &ServerStore, path: &str) -> u16 {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .build()
        .new_agent()
        .get(&format!("{}{path}", t.url))
        .header("authorization", &format!("Bearer {}", who.token()))
        .call()
        .unwrap()
        .status()
        .as_u16()
}

fn demo() -> NewSlide {
    NewSlide {
        name: "demo".into(),
        uri: "patina:demo".into(),
        ..Default::default()
    }
}

/// alice and bob each own a project, in groups of their own, holding the
/// same file; carol is in neither group. Returns (admin, alice, bob,
/// carol, alice's project, her slide, bob's project, his slide).
#[allow(clippy::type_complexity)]
fn two_projects(
    t: &TestServer,
) -> (
    ServerStore,
    ServerStore,
    ServerStore,
    ServerStore,
    String,
    String,
    String,
    String,
) {
    let admin = login(t, "admin");
    for u in ["alice", "bob", "carol"] {
        admin.create_user(u, PASSWORD, false).unwrap();
    }
    let ga = admin.create_group("a", PermissionLevel::Private).unwrap();
    let gb = admin.create_group("b", PermissionLevel::Private).unwrap();
    admin.set_member(ga.id, "alice", GroupRole::Member).unwrap();
    admin.set_member(gb.id, "bob", GroupRole::Member).unwrap();
    let (alice, bob, carol) = (login(t, "alice"), login(t, "bob"), login(t, "carol"));
    let pa = alice.create_project("Mine", "", Some("a")).unwrap().info.id;
    let pb = bob
        .create_project("Mine too", "", Some("b"))
        .unwrap()
        .info
        .id;
    let sa = b!(alice.add_slide(&pa, demo())).unwrap();
    let sb = b!(bob.add_slide(&pb, demo())).unwrap();
    (admin, alice, bob, carol, pa, sa, pb, sb)
}

#[test]
fn projects_using_one_file_share_its_image() {
    let dir = tempfile::tempdir().unwrap();
    let t = start(dir.path());
    let (_admin, alice, bob, carol, pa, sa, pb, sb) = two_projects(&t);

    let ua = b!(alice.list_slides(&pa)).unwrap()[0].uri.clone();
    let ub = b!(bob.list_slides(&pb)).unwrap()[0].uri.clone();
    assert_eq!(ua, ub, "one file, one image URL");
    assert!(ua.contains("/api/v1/images/"), "{ua}");
    assert_eq!(b!(alice.get_slide(&pa, &sa)).unwrap().uri, ua);
    let image = ua.rsplit('/').next().unwrap().to_owned();
    assert_eq!(image, patina_server::db::image_id("patina:demo"));

    // Both read pixels through it, from the one server-side cache.
    for (who, uri) in [(&alice, &ua), (&bob, &ub)] {
        let src = who.open_slide(uri).unwrap();
        assert!(src.info().width() > 0);
        b!(src.tile(TileKey::new(0, 0, 0))).unwrap();
    }
    assert_eq!(
        status(&t, &alice, &format!("/api/v1/images/{image}/tiles/0/0/0")),
        200
    );
    // The old per-project URLs still work.
    assert_eq!(
        status(
            &t,
            &bob,
            &format!("/api/v1/projects/{pb}/slides/{sb}/tiles/0/0/0")
        ),
        200
    );
    // carol can see neither project, so the image does not exist for her.
    assert_eq!(
        status(&t, &carol, &format!("/api/v1/images/{image}/info")),
        404
    );
    assert_eq!(
        status(&t, &carol, &format!("/api/v1/images/{image}/tiles/0/0/0")),
        404
    );

    // alice takes her slide out: the image is bob's alone now.
    b!(alice.remove_slides(&pa, std::slice::from_ref(&sa))).unwrap();
    assert_eq!(
        status(&t, &alice, &format!("/api/v1/images/{image}/info")),
        404
    );
    assert_eq!(
        status(&t, &bob, &format!("/api/v1/images/{image}/info")),
        200
    );
    assert_eq!(
        patina_server::wait(t.server.db.image_users(&image)).unwrap(),
        vec![(pb.clone(), sb.clone())]
    );
}

#[test]
fn an_image_has_one_phi_status() {
    let dir = tempfile::tempdir().unwrap();
    let t = start(dir.path());
    let (admin, alice, bob, _carol, pa, sa, pb, sb) = two_projects(&t);
    let phi = |who: &ServerStore, p: &str| {
        b!(ProjectStore::phi_states(who, &p.to_owned())).unwrap()[0]
            .phi
            .clone()
    };

    // alice flags the file in her project: bob's project sees it too.
    b!(alice.set_phi(
        &pa,
        std::slice::from_ref(&sa),
        "flagged",
        "name on the label"
    ))
    .unwrap();
    assert_eq!(phi(&bob, &pb), "flagged");

    // bob may tighten it from his side ...
    b!(bob.set_phi(&pb, std::slice::from_ref(&sb), "contains_phi", "seen")).unwrap();
    assert_eq!(phi(&alice, &pa), "contains_phi");
    // ... but not put it back to unknown, since alice's project uses it too.
    match b!(bob.set_phi(&pb, std::slice::from_ref(&sb), "unknown", "")) {
        Err(PatinaError::Forbidden(m)) => assert!(m.contains("administrator"), "{m}"),
        other => panic!("expected forbidden, got {other:?}"),
    }
    // A server administrator can.
    b!(admin.set_phi(&pb, std::slice::from_ref(&sb), "unknown", "reset")).unwrap();
    assert_eq!(phi(&alice, &pa), "unknown");
}

#[test]
fn adding_a_file_another_project_uses_skips_opening_it() {
    let dir = tempfile::tempdir().unwrap();
    let t = start(dir.path());
    let (_admin, alice, _bob, _carol, _pa, _sa, _pb, _sb) = two_projects(&t);
    let image = patina_server::db::image_id("patina:demo");
    let info = patina_server::wait(t.server.db.image(&image))
        .unwrap()
        .unwrap()
        .info;
    assert!(
        info.is_some(),
        "the first add keeps the slide's info on its image"
    );
    // A second slide of the same file in another of alice's projects links
    // to the same image.
    let pc = alice
        .create_project("Again", "", Some("a"))
        .unwrap()
        .info
        .id;
    let sc = b!(alice.add_slide(&pc, demo())).unwrap();
    assert_eq!(
        patina_server::wait(t.server.db.image_of(&pc, &sc)).unwrap(),
        Some(image.clone())
    );
    assert_eq!(
        patina_server::wait(t.server.db.image_users(&image))
            .unwrap()
            .len(),
        3
    );
}

#[test]
fn a_server_from_before_images_links_its_projects_on_start() {
    let dir = tempfile::tempdir().unwrap();
    let (pa, sa, pb, sb) = {
        let t = start(dir.path());
        let (_admin, _alice, _bob, _carol, pa, sa, pb, sb) = two_projects(&t);
        let TestServer { server, rt, .. } = t;
        drop(rt);
        drop(server);
        (pa, sa, pb, sb)
    };
    // Turn the database back into one from before images: no image tables,
    // and a PHI status kept per project slide.
    {
        let c = rusqlite::Connection::open(dir.path().join("server.db")).unwrap();
        c.execute_batch(
            "DROP TABLE image_link; DROP TABLE image;
             INSERT INTO slide_flag (project, slide, phi) VALUES ('{pa}', '{sa}', 'flagged');"
                .replace("{pa}", &pa)
                .replace("{sa}", &sa)
                .as_str(),
        )
        .unwrap();
    }
    let server = Server::new(config(dir.path())).unwrap();
    let image = patina_server::db::image_id("patina:demo");
    assert_eq!(
        patina_server::wait(server.db.image_of(&pa, &sa)).unwrap(),
        Some(image.clone())
    );
    assert_eq!(
        patina_server::wait(server.db.image_of(&pb, &sb)).unwrap(),
        Some(image.clone())
    );
    // alice's earlier flag is now the image's, so bob's project shows it.
    assert_eq!(
        patina_server::wait(server.db.phi(&pb, &sb)).unwrap(),
        "flagged"
    );
}
