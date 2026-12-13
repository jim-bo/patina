//! Server projects in the real app: signing in, opening a project from a
//! server running in-process, and the group's permission level greying out
//! and refusing what the signed-in user may not do. See `tests/ui.rs` for
//! how the harness works.

mod common;

use std::sync::Arc;

use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use patina_app::{Source, StartOptions, ViewerApp};
use patina_core::project::{NewSlide, ProjectStore};
use patina_core::{GroupRole, PermissionLevel};
use patina_remote::{ConnectOptions, ServerStore};
use patina_server::{Background, Config, Server, auth};
use serde_json::{Value, json};

const SIZE: egui::Vec2 = egui::vec2(1024.0, 640.0);
const PASSWORD: &str = "a good password";

fn harness(options: StartOptions) -> Harness<'static, ViewerApp> {
    Harness::builder()
        .with_size(SIZE)
        .with_pixels_per_point(1.0)
        .wgpu_setup(common::shared_gpu())
        .build_eframe(move |cc| ViewerApp::new(cc, options))
}

fn settle(h: &mut Harness<'_, ViewerApp>) {
    for _ in 0..4000 {
        h.step();
        if h.state().is_settled() && !h.state().automation_busy() {
            h.run_steps(4);
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    panic!("viewer did not settle: {}", h.state().state_json());
}

fn run(h: &mut Harness<'_, ViewerApp>, id: &str, args: Value) -> Value {
    h.state_mut()
        .invoke(id, &args, Source::Agent)
        .unwrap_or_else(|e| panic!("{id}: {e}"))
}

fn refused(h: &mut Harness<'_, ViewerApp>, id: &str, args: Value) -> String {
    match h.state_mut().invoke(id, &args, Source::Agent) {
        Ok(v) => panic!("{id} should have been refused, got {v}"),
        Err(e) => e,
    }
}

struct Lab {
    server: Background,
    alice: ServerStore,
    project: String,
    slide: String,
    config: tempfile::TempDir,
    _data: tempfile::TempDir,
}

/// alice and bob in group `lab` at `level`; alice's project "Biopsies"
/// holds the demo slide with one annotation of hers.
fn lab(level: PermissionLevel) -> Lab {
    let data = tempfile::tempdir().unwrap();
    let server = Arc::new(
        Server::new(Config {
            data_dir: data.path().to_path_buf(),
            name: "Lab server".into(),
            ..Config::default()
        })
        .unwrap(),
    );
    let hash = auth::hash_password(PASSWORD).unwrap();
    let g = server.db.create_group("lab", "", level).unwrap();
    for login in ["alice", "bob"] {
        let u = server
            .db
            .create_user(login, login, Some(&hash), false)
            .unwrap();
        server.db.set_member(g.id, u.id, GroupRole::Member).unwrap();
    }
    let server = patina_server::spawn(server).unwrap();
    let alice =
        ServerStore::login(&server.url, "alice", PASSWORD, &ConnectOptions::default()).unwrap();
    let p = alice.create_project("Biopsies", "", Some("lab")).unwrap();
    let slide = pollster::block_on(alice.add_slide(
        &p.info.id,
        NewSlide {
            name: "Demo slide".into(),
            uri: "patina:demo".into(),
            ..Default::default()
        },
    ))
    .unwrap();
    let mine = json!({"type": "FeatureCollection", "features": [{
        "type": "Feature", "id": "alice-1",
        "geometry": {"type": "Polygon", "coordinates": [[[100.0, 100.0], [400.0, 100.0], [400.0, 400.0], [100.0, 100.0]]]},
        "properties": {"objectType": "annotation", "name": "alice's"}
    }]});
    pollster::block_on(alice.save_annotations(&p.info.id, &slide, mine, 0)).unwrap();
    Lab {
        server,
        alice,
        project: p.info.id,
        slide,
        config: tempfile::tempdir().unwrap(),
        _data: data,
    }
}

/// bob signs in through the app and opens the lab's project.
fn bob_opens(lab: &Lab) -> Harness<'static, ViewerApp> {
    let mut h = harness(StartOptions {
        config_dir: Some(lab.config.path().to_path_buf()),
        ..Default::default()
    });
    settle(&mut h);
    run(
        &mut h,
        "server.sign-in",
        json!({ "url": lab.server.url, "login": "bob", "password": PASSWORD }),
    );
    let servers = run(&mut h, "server.list", json!({}));
    assert_eq!(servers[0]["signed_in"], true, "{servers}");
    assert_eq!(servers[0]["name"], "Lab server", "{servers}");
    let projects = run(
        &mut h,
        "server.projects",
        json!({ "server": lab.server.url }),
    );
    assert!(projects.to_string().contains("Biopsies"), "{projects}");
    run(
        &mut h,
        "server.open-project",
        json!({ "server": lab.server.url, "project": "Biopsies" }),
    );
    settle(&mut h);
    h
}

#[test]
fn read_annotate_members_annotate_but_cannot_touch_others_work() {
    let lab = lab(PermissionLevel::ReadAnnotate);
    let mut h = bob_opens(&lab);

    let access = run(&mut h, "project.access", json!({}));
    assert_eq!(access["may"]["view"], true, "{access}");
    assert_eq!(access["may"]["annotate"], true, "{access}");
    assert_eq!(access["may"]["edit_others_annotations"], false, "{access}");
    assert_eq!(access["may"]["organise"], false, "{access}");
    assert_eq!(access["level"], "read-annotate", "{access}");

    // Organising is refused, with the reason.
    let why = refused(&mut h, "project.create-dataset", json!({ "name": "Mine" }));
    assert!(why.contains("read-annotate"), "{why}");

    // The slide opens over the server, tiles and all, with alice's work.
    run(&mut h, "project.open-slide", json!({ "slide": lab.slide }));
    settle(&mut h);
    let st = h.state().state_json();
    assert_eq!(st["project"]["open_slide"], lab.slide.as_str(), "{st}");
    assert!(st["gpu_tiles"].as_u64().unwrap() > 0, "{st}");
    assert_eq!(st["tile_errors"], 0, "{st}");
    assert_eq!(st["annotations"], 1, "{st}");

    // bob adds his own...
    run(
        &mut h,
        "objects.add",
        json!({ "rectangle": [500, 500, 200, 200], "name": "bob's" }),
    );
    h.run_steps(2);
    // ...but deleting alice's is put back, with the reason shown.
    run(&mut h, "edit.delete", json!({ "ids": ["alice-1"] }));
    h.run_steps(2);
    assert_eq!(h.state().state_json()["annotations"], 2);
    let notice = h.state().notice().unwrap_or_default().to_owned();
    assert!(notice.contains("alice"), "{notice}");

    // Closing saves bob's annotation to the server, stamped as his.
    run(&mut h, "project.close", json!({}));
    let set = pollster::block_on(lab.alice.load_annotations(&lab.project, &lab.slide)).unwrap();
    let features = set.features["features"].as_array().unwrap().clone();
    assert_eq!(features.len(), 2, "{features:?}");
    let bobs = features
        .iter()
        .find(|f| f["id"] != "alice-1")
        .expect("bob's annotation");
    assert_eq!(bobs["properties"]["patina"]["author"], "bob", "{bobs}");
}

#[test]
fn read_only_members_see_actions_greyed_out() {
    let lab = lab(PermissionLevel::ReadOnly);
    let mut h = bob_opens(&lab);

    let access = run(&mut h, "project.access", json!({}));
    assert_eq!(access["may"]["annotate"], false, "{access}");
    let reason = access["reasons"]["annotate"].as_str().unwrap().to_owned();
    assert!(reason.contains("read-only"), "{reason}");

    // The browser greys out what bob may not do.
    h.run_steps(2);
    assert!(h.get_by_label("Add slides…").accesskit_node().is_disabled());
    assert!(
        h.get_by_label("Import metadata from CSV…")
            .accesskit_node()
            .is_disabled()
    );

    run(&mut h, "project.open-slide", json!({ "slide": lab.slide }));
    settle(&mut h);
    assert_eq!(h.state().state_json()["annotations"], 1);
    // Annotating is refused by every route, with the reason.
    let why = refused(
        &mut h,
        "objects.add",
        json!({ "rectangle": [500, 500, 200, 200] }),
    );
    assert!(why.contains("read-only"), "{why}");
    let why = refused(&mut h, "edit.delete", json!({ "ids": ["alice-1"] }));
    assert!(why.contains("read-only"), "{why}");
    assert_eq!(h.state().state_json()["annotations"], 1);
}

#[test]
fn signed_in_servers_are_remembered() {
    let lab = lab(PermissionLevel::ReadOnly);
    drop(bob_opens(&lab));
    // A fresh start connects again with the saved sign-in.
    let mut h = harness(StartOptions {
        config_dir: Some(lab.config.path().to_path_buf()),
        ..Default::default()
    });
    settle(&mut h);
    let servers = run(&mut h, "server.list", json!({}));
    assert_eq!(servers[0]["signed_in"], true, "{servers}");
    assert_eq!(servers[0]["login"], "bob", "{servers}");
    // The start screen lists it as a source.
    h.get_by_label("This computer");
    h.get_by_label("Lab server");
    // Signing out forgets it.
    run(
        &mut h,
        "server.sign-out",
        json!({ "server": lab.server.url }),
    );
    let servers = run(&mut h, "server.list", json!({}));
    assert_eq!(servers.as_array().map_or(0, Vec::len), 0, "{servers}");
}

/// Signing in with a device code, as `--headless` and agents do: the app
/// shows a code, the person approves it in a browser (here with a
/// password), and the server shows as signed in and is remembered.
#[test]
fn device_code_sign_in() {
    let lab = lab(PermissionLevel::ReadOnly);
    let mut h = harness(StartOptions {
        config_dir: Some(lab.config.path().to_path_buf()),
        ..Default::default()
    });
    settle(&mut h);
    let methods = run(
        &mut h,
        "server.sign-in-methods",
        json!({ "url": lab.server.url }),
    );
    assert_eq!(methods["sign_in"], json!(["password"]), "{methods}");
    assert_eq!(methods["providers"], json!([]), "{methods}");
    let e = refused(
        &mut h,
        "server.sign-in-sso",
        json!({ "url": lab.server.url }),
    );
    assert!(e.contains("no single sign-on"), "{e}");

    let dev = run(
        &mut h,
        "server.sign-in-device",
        json!({ "url": lab.server.url }),
    );
    let code = dev["user_code"].as_str().unwrap().to_owned();
    let servers = run(&mut h, "server.list", json!({}));
    assert_eq!(
        servers[0]["waiting"]["user_code"],
        code.as_str(),
        "{servers}"
    );
    assert_eq!(servers[0]["signed_in"], false);

    // The person approves in a browser.
    let r = ureq::post(dev["verification_uri"].as_str().unwrap())
        .send_form([
            ("user_code", code.as_str()),
            ("action", "approve"),
            ("login", "bob"),
            ("password", PASSWORD),
        ])
        .unwrap();
    assert_eq!(r.status(), 200);

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        h.step();
        let s = run(&mut h, "server.list", json!({}));
        if s[0]["signed_in"] == true {
            assert_eq!(s[0]["login"], "bob", "{s}");
            assert!(s[0]["waiting"].is_null(), "{s}");
            break;
        }
        assert!(std::time::Instant::now() < deadline, "never signed in: {s}");
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    // Remembered for next time (in servers.json here: a temporary settings
    // folder never touches the system keychain).
    let saved = std::fs::read_to_string(lab.config.path().join("servers.json")).unwrap();
    assert!(saved.contains("\"login\": \"bob\""), "{saved}");
}
