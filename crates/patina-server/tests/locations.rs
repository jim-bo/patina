//! Storage locations on the server: `[[storage]]` in server.toml shows up
//! in the slide picker, members may add slides from it, and paths that
//! climb out of it are refused.
//!
//! In its own test binary because the locations in use are process-wide.

use std::sync::Arc;

use patina_core::project::{NewSlide, ProjectStore};
use patina_core::{GroupRole, PatinaError, PermissionLevel};
use patina_remote::{ConnectOptions, ServerStore};
use patina_server::{Config, Server, auth};

const PASSWORD: &str = "a good password";

#[test]
fn members_add_slides_from_storage_locations() {
    let share = tempfile::tempdir().unwrap();
    std::fs::create_dir(share.path().join("case 1")).unwrap();
    std::fs::write(share.path().join("case 1/broken.svs"), b"not a slide").unwrap();
    std::fs::write(share.path().join("case 1/notes.txt"), b"skip me").unwrap();
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("other.svs"), b"x").unwrap();

    let toml = format!(
        "[[storage]]\nname = \"archive\"\nkind = \"posix\"\nroot = {:?}\ndescription = \"Pathology archive\"\n",
        share.path().display().to_string()
    );
    let file: patina_server::oidc::ServerFile = toml::from_str(&toml).unwrap();
    patina_slide::locations::set(file.locations().unwrap());

    let dir = tempfile::tempdir().unwrap();
    let server = Arc::new(
        Server::new(Config {
            data_dir: dir.path().to_path_buf(),
            ..Config::default()
        })
        .unwrap(),
    );
    let hash = auth::hash_password(PASSWORD).unwrap();
    server
        .db
        .create_user("admin", "Admin", Some(&hash), true)
        .unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let listener = rt
        .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
        .unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let app = patina_server::app(server.clone());
    rt.spawn(async move { axum::serve(listener, app).await.unwrap() });

    let login =
        |u: &str| ServerStore::login(&url, u, PASSWORD, &ConnectOptions::default()).unwrap();
    let admin = login("admin");
    admin.create_user("alice", PASSWORD, false).unwrap();
    let g = admin
        .create_group("lab", PermissionLevel::ReadAnnotate)
        .unwrap();
    admin.set_member(g.id, "alice", GroupRole::Member).unwrap();
    let alice = login("alice");
    let p = alice.create_project("Biopsies", "", Some("lab")).unwrap();

    // The picker lists the location by its description, then its folders.
    let roots = alice.list_files(None).unwrap();
    assert_eq!(roots.len(), 1);
    assert_eq!(roots[0].name, "Pathology archive");
    assert_eq!(roots[0].path, "loc://archive/");
    let top = alice.list_files(Some("loc://archive/")).unwrap();
    assert_eq!(top.len(), 1);
    assert_eq!(top[0].path, "loc://archive/case 1/");
    let inner = alice.list_files(Some("loc://archive/case 1/")).unwrap();
    let names: Vec<&str> = inner.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names, vec!["broken.svs"], "only slide files are offered");

    let add = |uri: &str| {
        pollster::block_on(alice.add_slide(
            &p.info.id,
            NewSlide {
                uri: uri.into(),
                ..Default::default()
            },
        ))
    };
    // Allowed, then refused only because the file is not a slide.
    let e = add("loc://archive/case 1/broken.svs").unwrap_err();
    assert!(!matches!(e, PatinaError::Forbidden(_)), "{e:?}");
    // Climbing out, and unknown locations, are refused outright.
    for bad in ["loc://archive/../other.svs", "loc://nowhere/a.svs"] {
        assert!(
            matches!(add(bad), Err(PatinaError::Forbidden(_))),
            "{bad} was not refused"
        );
    }
    assert!(alice.list_files(Some("loc://archive/../")).is_err());
}
