//! Two copies of the server on one database, as when Cloud Run starts a
//! second one: whatever a person or a program does, the next request may
//! reach the other copy.

use std::sync::Arc;

use patina_core::notes::{Author, Op, Post};
use patina_core::project::{NewSlide, ProjectStore};
use patina_core::review_sheet::{Answer, answers_pair};
use patina_core::{GroupRole, PermissionLevel, TileSource};
use patina_phi::synth::{Page, Tag, aperio_description, write_tiff};
use patina_remote::{ConnectOptions, ServerStore, sso::DeviceSignIn};
use patina_server::docs::{Docs, Folder, memory::Memory};
use patina_server::stores::Stores;
use patina_server::{Background, Config, Server, auth, wait};
use serde_json::{Value, json};

const PASSWORD: &str = "a good password";

pub(crate) struct Two {
    pub(crate) servers: [Arc<Server>; 2],
    pub(crate) at: [Background; 2],
    dirs: [tempfile::TempDir; 3],
}

/// alice is in the group `lab`.
pub(crate) fn two() -> Two {
    let dirs = [(); 3].map(|()| tempfile::tempdir().unwrap());
    let docs = Docs::new(Memory::default(), Folder::new(dirs[2].path()));
    let servers = [0, 1].map(|i| {
        let mut cfg = Config {
            data_dir: dirs[i].path().to_path_buf(),
            ..Config::default()
        };
        cfg.database.shared = Some(dirs[2].path().join("shared"));
        cfg.slide_roots = vec![dirs[2].path().join("slides")];
        // Longer than a slow machine takes to check one password.
        cfg.auth.rate_limit.first_delay_secs = 60;
        let stores = Stores::documents(docs.another_server());
        Arc::new(Server::with_stores(cfg, &stores).unwrap())
    });
    let db = &servers[0].db;
    let hash = auth::hash_password(PASSWORD).unwrap();
    let u = wait(db.create_user("alice", "", Some(&hash), false)).unwrap();
    let g = wait(db.create_group("lab", "", PermissionLevel::ReadAnnotate)).unwrap();
    wait(db.set_member(g.id, u.id, GroupRole::Member)).unwrap();
    let at = servers
        .each_ref()
        .map(|s| patina_server::spawn(s.clone()).unwrap());
    Two { servers, at, dirs }
}

fn http() -> ureq::Agent {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .build()
        .into()
}

fn sign_in(t: &Two, copy: usize, login: Value) -> u16 {
    let r = http()
        .post(format!("{}/api/v1/auth/session", t.at[copy].url))
        .header("x-patina-csrf", "1")
        .header("content-type", "application/json")
        .send(login.to_string());
    r.unwrap().status().as_u16()
}

#[test]
fn a_sign_in_link_works_once_on_either_copy() {
    let t = two();
    let code = wait(t.servers[0].sign_in_code("alice")).unwrap();
    assert_eq!(sign_in(&t, 1, json!({ "code": code })), 200);
    assert_eq!(sign_in(&t, 0, json!({ "code": code })), 401);
    assert_eq!(sign_in(&t, 1, json!({ "code": code })), 401);
}

#[test]
fn a_device_is_approved_on_another_copy_than_it_asked() {
    let t = two();
    let opts = ConnectOptions::default();
    let mut dev = DeviceSignIn::start(&t.at[0].url, "a tool", &opts).unwrap();
    let r = http().post(format!("{}/device", t.at[1].url)).send_form([
        ("user_code", dev.user_code.as_str()),
        ("action", "approve"),
        ("login", "alice"),
        ("password", PASSWORD),
    ]);
    let page = r.unwrap().body_mut().read_to_string().unwrap();
    assert!(page.contains("signed in as <b>alice</b>"), "{page}");
    let store = dev.poll().unwrap().expect("approved");
    assert_eq!(store.login_name(), "alice");
}

#[test]
fn guessing_a_password_does_not_go_faster_through_two_copies() {
    let t = two();
    let guess = |i: usize| sign_in(&t, i % 2, json!({ "login": "alice", "password": "wrong" }));
    let said: Vec<u16> = (0..11).map(guess).collect();
    assert_eq!(said[..10], [401; 10]);
    assert_eq!(said[10], 429);
}

/// Adding a note reads all of a slide's notes and writes them again.
#[test]
fn changes_through_both_copies_at_once_are_all_kept() {
    let t = two();
    let opts = ConnectOptions::default();
    let [a, b] =
        t.at.each_ref()
            .map(|s| ServerStore::login(&s.url, "alice", PASSWORD, &opts).unwrap());
    let p = a
        .create_project("Biopsies", "", Some("lab"))
        .unwrap()
        .info
        .id;
    let new = NewSlide {
        name: "Demo slide".into(),
        uri: "patina:demo".into(),
        ..Default::default()
    };
    let slide = wait(a.add_slide(&p, new)).unwrap();
    std::thread::scope(|s| {
        for store in [&a, &b] {
            let (p, slide) = (&p, &slide);
            for _ in 0..8 {
                s.spawn(move || {
                    let op = Op::Post(Post {
                        text: "Look here".into(),
                        ..Default::default()
                    });
                    let who = Author {
                        name: "alice".into(),
                        by_person: true,
                        user: "alice".into(),
                        source: "test".into(),
                    };
                    wait(store.apply_notes(p, slide, &op, &who, None)).unwrap();
                });
            }
        }
    });
    let all = wait(b.load_notes(&p, &slide)).unwrap().unwrap();
    let all: Value = serde_json::from_str(&all).unwrap();
    assert_eq!(all["notes"].as_array().unwrap().len(), 16, "{all}");
}

/// Models and de-identified copies are files in a folder that both copies of
/// the server see, and nowhere else.
#[test]
fn both_copies_see_new_models_and_deidentified_copies() {
    let t = two();
    let opts = ConnectOptions::default();
    let [a, b] =
        t.at.each_ref()
            .map(|s| ServerStore::login(&s.url, "alice", PASSWORD, &opts).unwrap());

    // As one copy leaves it when it has downloaded a model.
    let models = t.servers[0].models_dir();
    assert_eq!(models, t.servers[1].models_dir());
    std::fs::create_dir_all(&models).unwrap();
    let card = r#"{"name": "new-model", "title": "New", "kind": "stardist", "file": "m.onnx",
        "input": "nuclear", "channels_in": 1, "pixel_size_um": 0.5, "n_rays": 32,
        "prob_threshold": 0.5, "nms_threshold": 0.3}"#;
    std::fs::write(models.join("new-model.json"), card).unwrap();
    for store in [&a, &b] {
        let all = store.detectors().unwrap();
        assert!(all.iter().any(|d| d["id"] == "new-model"), "{all:?}");
    }

    let slides = t.dirs[2].path().join("slides");
    std::fs::create_dir_all(&slides).unwrap();
    let path = slides.join("a.svs");
    let page = Page {
        width: 64,
        height: 64,
        rgb: vec![150; 64 * 64 * 3],
        tags: vec![Tag::Ascii(
            270,
            aperio_description(&[("MPP", "0.5"), ("Date", "12/01/26")]),
        )],
        tile: Some(64),
    };
    write_tiff(&path, &[page]).unwrap();
    let project = a.create_project("PHI", "", Some("lab")).unwrap();
    let p = project.info.id;
    let new = NewSlide {
        name: "a".into(),
        uri: path.display().to_string(),
        ..Default::default()
    };
    let slide = wait(a.add_slide(&p, new)).unwrap();
    let place = "tiff/ifd[0]/tag 270/aperio/Date";
    let report = json!({
        "checked_at": "2026-12-14T10:00:00Z",
        "findings": [{"location": place, "kind": "date", "severity": "high", "excerpt": "12/0*/2*"}],
        "regions": [],
    });
    let strip = [(format!("field:{place}"), Answer::Strip)].into();
    let ids = std::slice::from_ref(&slide);
    let report = ("PHI report".to_owned(), report.to_string());
    wait(a.set_metadata(&p, ids, "phi", &[report])).unwrap();
    wait(a.set_metadata(&p, ids, "review", &[answers_pair(&strip)])).unwrap();
    wait(ProjectStore::sign_off_phi(&a, &p, &slide, None)).unwrap();
    let made = wait(ProjectStore::make_deid_copy(&a, &p, &slide)).unwrap();
    let copy = made["slide"].as_str().unwrap().to_owned();
    let uri = wait(b.get_slide(&p, &copy)).unwrap().uri;
    let source = b.open_slide(&uri).unwrap();
    assert_eq!(source.info().width(), 64);
    for own in &t.dirs[..2] {
        assert!(!own.path().join("deidentified").exists());
        assert!(!own.path().join("models").exists());
    }
}
