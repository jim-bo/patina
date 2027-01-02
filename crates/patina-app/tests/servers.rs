//! Server projects in the real app: signing in, opening a project from a
//! server running in-process, and the group's permission level greying out
//! and refusing what the signed-in user may not do. See `tests/ui.rs` for
//! how the harness works.

use crate::common;

use std::sync::Arc;

use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use patina_app::{Source, StartOptions, ViewerApp};
use patina_core::project::{NewSlide, ProjectStore};
use patina_core::{GroupRole, PermissionLevel};
use patina_remote::{ConnectOptions, ServerStore};
use patina_server::docs::{Docs, Folder, memory::Memory};
use patina_server::stores::Stores;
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
    // Counted in time, not steps: an automatic registration on a slow CI
    // machine takes minutes, as in compare.rs.
    let start = std::time::Instant::now();
    while start.elapsed() < std::time::Duration::from_secs(300) {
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
    lab_on(level, false)
}

/// [`lab`], with the server's records in files or, with `documents`, in a
/// document database.
fn lab_on(level: PermissionLevel, documents: bool) -> Lab {
    lab_with(level, documents, Config::default())
}

/// [`lab_on`], with the rest of the server's settings from `cfg`.
fn lab_with(level: PermissionLevel, documents: bool, cfg: Config) -> Lab {
    let data = tempfile::tempdir().unwrap();
    let cfg = Config {
        data_dir: data.path().to_path_buf(),
        name: "Lab server".into(),
        ..cfg
    };
    let server = Arc::new(if documents {
        let files = Folder::new(&data.path().join("files"));
        let stores = Stores::documents(Docs::new(Memory::default(), files));
        Server::with_stores(cfg, &stores).unwrap()
    } else {
        Server::new(cfg).unwrap()
    });
    let hash = auth::hash_password(PASSWORD).unwrap();
    let g = patina_server::wait(server.db.create_group("lab", "", level)).unwrap();
    for login in ["alice", "bob"] {
        let u =
            patina_server::wait(server.db.create_user(login, login, Some(&hash), false)).unwrap();
        patina_server::wait(server.db.set_member(g.id, u.id, GroupRole::Member)).unwrap();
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

/// N56: a save made elsewhere while the slide is open is merged with
/// this window's edits, not lost.
#[test]
fn edits_merge_with_a_save_made_elsewhere() {
    let lab = lab(PermissionLevel::ReadAnnotate);
    let mut h = bob_opens(&lab);
    run(&mut h, "project.open-slide", json!({ "slide": lab.slide }));
    settle(&mut h);
    assert_eq!(h.state().state_json()["annotations"], 1);

    // alice, in another client, adds a second shape (revision 1 -> 2).
    let set = pollster::block_on(lab.alice.load_annotations(&lab.project, &lab.slide)).unwrap();
    let mut features = set.features["features"].as_array().unwrap().clone();
    features.push(json!({
        "type": "Feature", "id": "alice-2",
        "geometry": {"type": "Polygon", "coordinates": [[[800.0, 800.0], [900.0, 800.0], [900.0, 900.0], [800.0, 800.0]]]},
        "properties": {"objectType": "annotation", "name": "alice's second"}
    }));
    pollster::block_on(lab.alice.save_annotations(
        &lab.project,
        &lab.slide,
        json!({"type": "FeatureCollection", "features": features}),
        set.revision,
    ))
    .unwrap();

    // bob, who still has revision 1, draws an ellipse; it is saved and
    // alice's new shape comes in.
    run(
        &mut h,
        "objects.add",
        json!({ "ellipse": [500, 500, 200, 100], "name": "bob's" }),
    );
    h.run_steps(2);
    // Closing saves; before the fix the save was refused as a conflict
    // and the ellipse dropped.
    run(&mut h, "project.close", json!({}));
    let set = pollster::block_on(lab.alice.load_annotations(&lab.project, &lab.slide)).unwrap();
    let names: Vec<&str> = set.features["features"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|f| f["properties"]["name"].as_str())
        .collect();
    assert_eq!(names.len(), 3, "{names:?}");
    for n in ["alice's", "alice's second", "bob's"] {
        assert!(names.contains(&n), "{n} missing: {names:?}");
    }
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

/// #343 and #344: in a project bob can only look at, what slide QC outlined
/// is off, and can't be picked, until he switches it on; and a shape he
/// picks can't be dragged out of place.
#[test]
fn qc_outlines_start_off_and_shapes_stay_put_when_read_only() {
    let lab = lab(PermissionLevel::ReadOnly);
    let set = pollster::block_on(lab.alice.load_annotations(&lab.project, &lab.slide)).unwrap();
    let mut features = set.features["features"].as_array().unwrap().clone();
    for (id, class, side) in [
        ("qc-tissue-0", "Tissue", 3000),
        ("qc-ignored-0", "Ignored", 50),
    ] {
        features.push(json!({
            "type": "Feature", "id": id,
            "geometry": {"type": "Polygon", "coordinates": [[[1000, 1000], [1000 + side, 1000], [1000 + side, 1000 + side], [1000, 1000 + side], [1000, 1000]]]},
            "properties": {"objectType": "annotation", "classification": {"name": class}, "qc": true}
        }));
    }
    let all = json!({"type": "FeatureCollection", "features": features});
    pollster::block_on(
        lab.alice
            .save_annotations(&lab.project, &lab.slide, all, set.revision),
    )
    .unwrap();

    let mut h = bob_opens(&lab);
    run(&mut h, "project.open-slide", json!({ "slide": lab.slide }));
    settle(&mut h);
    run(
        &mut h,
        "view.set",
        json!({ "center": [2500, 2500], "zoom": 0.1 }),
    );
    settle(&mut h);
    let state = h.state().state_json();
    let c: Vec<f32> = state["canvas"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_f64().unwrap() as f32)
        .collect();
    let middle = egui::pos2((c[0] + c[2]) / 2.0, (c[1] + c[3]) / 2.0);
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    // Press in the middle, move by `by`, and let go.
    let press = |h: &mut Harness<'_, ViewerApp>, by: egui::Vec2| {
        h.event(egui::Event::PointerMoved(middle));
        h.step();
        h.event(button(middle, true));
        h.step();
        if by != egui::Vec2::ZERO {
            for k in 1..=10 {
                h.event(egui::Event::PointerMoved(middle + by * (k as f32 / 10.0)));
                h.step();
            }
        }
        h.event(button(middle + by, false));
        h.run_steps(30);
    };
    let selected = |h: &mut Harness<'_, ViewerApp>| {
        run(h, "objects.get", json!({ "selected_only": true }))["features"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["id"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };

    // Off: a click goes through it.
    press(&mut h, egui::Vec2::ZERO);
    assert!(selected(&mut h).is_empty());
    // They are a layer of their own, not among what people drew.
    let layers = run(&mut h, "layers.list", json!({}));
    let count = |id: &str| {
        let all = layers["layers"].as_array().or(layers.as_array()).unwrap();
        all.iter()
            .find(|l| l["id"] == id)
            .map(|l| l["count"].clone())
    };
    assert_eq!(count("patina:my-annotations"), Some(json!(1)), "{layers}");
    assert_eq!(count("patina:slide-qc"), Some(json!(2)), "{layers}");

    // On: it can be picked, and a drag on it moves the slide.
    run(&mut h, "view.qc-outlines", json!({}));
    h.run_steps(2);
    press(&mut h, egui::Vec2::ZERO);
    assert_eq!(selected(&mut h), ["qc-tissue-0"]);
    let before = h.state().viewport().unwrap().center.x;
    press(&mut h, egui::vec2(60.0, 0.0));
    let after = h.state().viewport().unwrap().center.x;
    // 60 points at 0.1x is 600 pixels, less what tells a drag from a click.
    assert!(
        (400.0..=600.0).contains(&(before - after)),
        "the drag moved the slide from {before} to {after}"
    );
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
    // Home's title is the way there and back.
    let title = |place: &str| format!("{place}, choose where your projects are");
    h.get_by_label(&title("This computer")).click();
    h.run_steps(3);
    h.get_by_label_contains("signed in as bob").click();
    settle(&mut h);
    h.get_by_label("Biopsies");
    h.get_by_label(&title("Lab server")).click();
    h.run_steps(3);
    h.get_by_label_contains("This computer: ").click();
    settle(&mut h);
    h.get_by_label(&title("This computer"));
    assert!(h.query_by_label("Biopsies").is_none());
    // Home on "This computer" points straight to connected servers that have projects (#1010).
    h.get_by_label("Lab server (1 project)").click();
    settle(&mut h);
    h.get_by_label("Biopsies");
    // Signing out forgets it.
    run(
        &mut h,
        "server.sign-out",
        json!({ "server": lab.server.url }),
    );
    let servers = run(&mut h, "server.list", json!({}));
    assert_eq!(servers.as_array().map_or(0, Vec::len), 0, "{servers}");
}

/// Typing into the sign-in dialog and pressing Enter in the password field
/// signs in, and that Enter runs no shortcut too (bare Enter is "Set
/// properties…", which used to fail with "needs an open slide").
#[test]
fn enter_in_the_password_field_signs_in_and_nothing_else() {
    use egui::accesskit::Role;
    let lab = lab(PermissionLevel::ReadOnly);
    let mut h = harness(StartOptions {
        config_dir: Some(lab.config.path().to_path_buf()),
        ..Default::default()
    });
    settle(&mut h);
    run(&mut h, "server.sign-in", json!({ "url": lab.server.url }));
    h.run_steps(4);
    // The fields in order: server, login, password.
    let fields: Vec<_> = h
        .get_all_by(|n| matches!(n.role(), Role::TextInput | Role::PasswordInput))
        .collect();
    assert_eq!(fields.len(), 3, "server, login and password fields");
    fields[1].focus();
    h.run_steps(2);
    let fields: Vec<_> = h
        .get_all_by(|n| matches!(n.role(), Role::TextInput | Role::PasswordInput))
        .collect();
    fields[1].type_text("bob");
    h.run_steps(2);
    let fields: Vec<_> = h
        .get_all_by(|n| matches!(n.role(), Role::TextInput | Role::PasswordInput))
        .collect();
    fields[2].focus();
    h.run_steps(2);
    let fields: Vec<_> = h
        .get_all_by(|n| matches!(n.role(), Role::TextInput | Role::PasswordInput))
        .collect();
    fields[2].type_text(PASSWORD);
    h.run_steps(2);
    h.key_press(egui::Key::Enter);
    h.run_steps(4);
    let servers = run(&mut h, "server.list", json!({}));
    assert_eq!(servers[0]["signed_in"], true, "{servers}");
    assert_eq!(servers[0]["login"], "bob", "{servers}");
    let notice = h.state().notice().unwrap_or_default().to_owned();
    assert!(!notice.contains("needs an open slide"), "{notice}");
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

/// A stand-in for a model on the server (CI downloads none): one cell
/// per 64-pixel grid square inside the region.
struct Grid;

impl patina_core::Detector for Grid {
    fn id(&self) -> &str {
        "grid"
    }

    fn label(&self) -> &str {
        "Grid cells"
    }

    fn detect(
        &self,
        _source: &dyn patina_core::TileSource,
        region: &patina_core::Region,
        _params: &Value,
        _progress: &patina_core::Progress,
    ) -> Result<patina_core::DetectorOutput, String> {
        let sq = |x: f32, y: f32, r: f32| {
            vec![
                [x - r, y - r],
                [x + r, y - r],
                [x + r, y + r],
                [x - r, y + r],
            ]
        };
        let b = region.bounds;
        let mut rows = Vec::new();
        let mut y = (b[1] / 64.0).ceil() * 64.0 + 32.0;
        while y < b[3] {
            let mut x = (b[0] / 64.0).ceil() * 64.0 + 32.0;
            while x < b[2] {
                if region.contains([x, y]) {
                    let d = patina_core::Detection {
                        id: 0,
                        nucleus: sq(x as f32, y as f32, 8.0),
                        cell: sq(x as f32, y as f32, 16.0),
                        class: None,
                        parent: region.parent.clone(),
                    };
                    rows.push((d, vec![256.0]));
                }
                x += 64.0;
            }
            y += 64.0;
        }
        Ok(patina_core::DetectorOutput {
            columns: vec!["Nucleus: Area px^2".into()],
            rows,
            run: json!({ "detector": "grid" }),
        })
    }
}

#[test]
fn analysis_runs_on_the_server_and_results_come_back() {
    let lab = lab(PermissionLevel::ReadAnnotate);
    lab.server.server.add_detector(Arc::new(Grid));
    let mut h = bob_opens(&lab);
    run(&mut h, "project.open-slide", json!({ "slide": lab.slide }));
    settle(&mut h);

    let list = run(&mut h, "analysis.detectors", json!({}));
    let server = list["server_detectors"]
        .as_array()
        .expect("server detectors");
    assert!(server.iter().any(|d| d["id"] == "grid"), "{list}");

    // This computer has no "grid" model, so it runs on the server, over
    // alice's annotation.
    let started = run(
        &mut h,
        "analysis.detect",
        json!({ "detector": "grid", "annotation": "alice-1" }),
    );
    assert_eq!(started["on"], "server", "{started}");
    // `wait` (settling) lasts until the server's job is done.
    settle(&mut h);
    let status = run(&mut h, "analysis.status", json!({}));
    assert_eq!(status["state"], "done", "{status}");
    let summary = run(&mut h, "detections.summary", json!({}));
    let n = summary["count"].as_u64().unwrap();
    assert!(n > 5, "{summary}");

    // The server stored them with the slide, as bob's work.
    let bytes = pollster::block_on(lab.alice.load_detections(&lab.project, &lab.slide))
        .unwrap()
        .expect("stored on the server");
    assert_eq!(
        patina_core::Detections::decode(&bytes).unwrap().len() as u64,
        n
    );

    // Measuring runs there too; the new columns come back.
    run(
        &mut h,
        "multiplex.measure",
        json!({ "on": "server", "compartments": ["cell"] }),
    );
    settle(&mut h);
    let status = run(&mut h, "analysis.status", json!({}));
    assert_eq!(status["state"], "done", "{status}");
    let summary = run(&mut h, "detections.summary", json!({}));
    assert!(
        summary["measurements"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["name"].as_str().unwrap().starts_with("Cell: ")),
        "{summary}"
    );

    // A model the server lacks is refused at once.
    let why = refused(
        &mut h,
        "analysis.detect",
        json!({ "detector": "nope", "on": "server", "whole_slide": true }),
    );
    assert!(why.contains("nope"), "{why}");
}

/// Issue 738: a server's project keeps no registrations, and a registration
/// there ended without a word and without a result.
#[test]
fn a_registration_in_a_servers_project_is_not_lost_in_silence() {
    let lab = lab(PermissionLevel::ReadAnnotate);
    let other = NewSlide {
        name: "Multiplex".into(),
        uri: "patina:demo-multiplex".into(),
        ..Default::default()
    };
    let other = pollster::block_on(lab.alice.add_slide(&lab.project, other)).unwrap();
    let mut h = bob_opens(&lab);
    run(&mut h, "project.open-slide", json!({ "slide": lab.slide }));
    run(&mut h, "compare.layout", json!({ "rows": 1, "cols": 2 }));
    run(&mut h, "compare.open", json!({ "pane": 1, "slide": other }));
    settle(&mut h);
    run(&mut h, "registration.run", json!({}));
    settle(&mut h);
    let status = run(&mut h, "registration.status", json!({}));
    assert_eq!(status["state"], "done", "{status}");
    assert_eq!(status["saved"], false, "{status}");
    h.get_by_label_contains("lasts until you close Patina");
    let list = run(&mut h, "registration.list", json!({}));
    assert_eq!(list[0]["id"], status["registration"], "{list}");
    assert_eq!(list.as_array().unwrap().len(), 1, "{list}");
}

/// Issue 736: what the server's detectors do badly on is said here too,
/// before a run and in its answer.
#[test]
fn a_servers_detector_says_what_it_does_badly_on() {
    let lab = lab(PermissionLevel::ReadAnnotate);
    let mut h = bob_opens(&lab);
    run(&mut h, "project.open-slide", json!({ "slide": lab.slide }));
    settle(&mut h);
    let of = |list: &Value| -> Value {
        let all = list["server_detectors"].as_array().unwrap();
        let d = all.iter().find(|d| d["id"] == "nuclei-threshold").unwrap();
        d["cautions"].clone()
    };
    let list = run(&mut h, "analysis.detectors", json!({ "stain": "H&E" }));
    assert_eq!(of(&list), json!([]));
    let list = run(&mut h, "analysis.detectors", json!({ "stain": "H-DAB" }));
    assert!(of(&list)[0].as_str().unwrap().contains("immunostain"));
    let started = run(
        &mut h,
        "analysis.detect",
        json!({ "detector": "nuclei-threshold", "on": "server", "rect": [20000, 15000, 3000, 2000],
                "params": { "stain": "H-DAB" } }),
    );
    assert_eq!(started["on"], "server", "{started}");
    assert_eq!(started["cautions"], of(&list), "{started}");
    settle(&mut h);
    let layers = run(&mut h, "detections.summary", json!({}));
    assert_eq!(layers["runs"][0]["cautions"], of(&list), "{layers}");
}

/// The study setup tools work on a server project too, through the
/// server's own routes and permissions.
#[test]
fn phi_status_and_registering_go_through_the_server() {
    let lab = lab(PermissionLevel::ReadAnnotate);
    let mut h = bob_opens(&lab);
    let st = run(&mut h, "phi.status", json!({}));
    assert_eq!(st["slides"][0]["phi"], "unknown", "{st}");
    run(
        &mut h,
        "phi.set",
        json!({ "slides": [lab.slide], "state": "flagged", "reason": "name on label" }),
    );
    let all = pollster::block_on(ProjectStore::phi_states(&lab.alice, &lab.project)).unwrap();
    assert_eq!(all[0].phi, "flagged");
    assert_eq!(all[0].set_by.as_deref(), Some("bob"));
    // bob may annotate but not organise, so he cannot register slides.
    let why = refused(
        &mut h,
        "project.register-slides",
        json!({ "slides": [{ "path": "patina:demo", "case": "C1" }] }),
    );
    assert!(why.contains("read-annotate"), "{why}");
}

/// Typing a project name on the start screen and pressing Create, as a
/// person would: a refusal keeps the name, and an administrator who is in
/// no group still gets a project (in the server's only group).
#[test]
fn new_project_from_the_start_screen() {
    use egui::accesskit::Role;
    let lab = lab(PermissionLevel::ReadOnly);
    let hash = auth::hash_password(PASSWORD).unwrap();
    let db = &lab.server.server.db;
    patina_server::wait(db.create_user("carol", "carol", Some(&hash), false)).unwrap();
    patina_server::wait(db.create_user("root", "root", Some(&hash), true)).unwrap();

    let create = |h: &mut Harness<'_, ViewerApp>, name: &str| {
        h.get_by_role_and_label(Role::TextInput, "New project")
            .focus();
        h.run_steps(2);
        h.get_by_role_and_label(Role::TextInput, "New project")
            .type_text(name);
        h.run_steps(2);
        h.get_by_label("Create").click();
        settle(h);
    };

    // carol is in no group and not an administrator: refused, and the
    // name she typed is still there to try again.
    let config = tempfile::tempdir().unwrap();
    let mut h = harness(StartOptions {
        config_dir: Some(config.path().to_path_buf()),
        ..Default::default()
    });
    settle(&mut h);
    run(
        &mut h,
        "server.sign-in",
        json!({ "url": lab.server.url, "login": "carol", "password": PASSWORD }),
    );
    settle(&mut h);
    create(&mut h, "Carol's slides");
    let notice = h.state().notice().unwrap_or_default().to_owned();
    assert!(notice.contains("not in any group"), "{notice}");
    let kept = h
        .get_by_role_and_label(Role::TextInput, "New project")
        .value();
    assert_eq!(kept.as_deref(), Some("Carol's slides"));
    drop(h);

    // root, an administrator in no group, makes one and it opens.
    let config = tempfile::tempdir().unwrap();
    let mut h = harness(StartOptions {
        config_dir: Some(config.path().to_path_buf()),
        ..Default::default()
    });
    settle(&mut h);
    run(
        &mut h,
        "server.sign-in",
        json!({ "url": lab.server.url, "login": "root", "password": PASSWORD }),
    );
    settle(&mut h);
    create(&mut h, "Admin's slides");
    let state = h.state().state_json();
    assert_eq!(state["project"]["name"], "Admin's slides", "{state}");
    let row = patina_server::wait(db.list_groups()).unwrap();
    assert_eq!(row.len(), 1, "no new group when the server has one");
}

#[test]
fn a_servers_terms_are_accepted_before_its_projects_show() {
    let data = tempfile::tempdir().unwrap();
    let theme = data.path().join("theme");
    std::fs::create_dir_all(&theme).unwrap();
    std::fs::write(
        theme.join("terms.md"),
        "# Hospital rules\n\nUse **{{ site.name }}** for approved research only.\n\n1. Keep data here.\n2. Report PHI.\n",
    )
    .unwrap();
    let mut site = patina_server::site::SiteConfig {
        name: Some("Hospital server".into()),
        theme_dir: Some(theme),
        ..Default::default()
    };
    site.terms.version = Some("v1".into());
    let server = Arc::new(
        Server::new(Config {
            data_dir: data.path().join("data"),
            name: "Hospital server".into(),
            site,
            ..Config::default()
        })
        .unwrap(),
    );
    let hash = auth::hash_password(PASSWORD).unwrap();
    let g = patina_server::wait(
        server
            .db
            .create_group("lab", "", PermissionLevel::ReadWrite),
    )
    .unwrap();
    let u = patina_server::wait(server.db.create_user("dana", "Dana", Some(&hash), false)).unwrap();
    patina_server::wait(server.db.set_member(g.id, u.id, GroupRole::Member)).unwrap();
    let server = patina_server::spawn(server).unwrap();

    let config = tempfile::tempdir().unwrap();
    let mut h = harness(StartOptions {
        config_dir: Some(config.path().to_path_buf()),
        ..Default::default()
    });
    settle(&mut h);
    run(
        &mut h,
        "server.sign-in",
        json!({ "url": server.url, "login": "dana", "password": PASSWORD }),
    );
    settle(&mut h);

    // Signed in, but the terms come first: they show, and nothing else.
    let list = run(&mut h, "server.list", json!({}));
    assert_eq!(list[0]["signed_in"], true, "{list}");
    assert_eq!(list[0]["terms"]["version"], "v1", "{list}");
    assert!(
        list[0]["terms"]["text"]
            .as_str()
            .unwrap()
            .contains("**Hospital server**"),
        "{list}"
    );
    let why = refused(&mut h, "server.projects", json!({ "server": server.url }));
    assert!(why.contains("terms of use"), "{why}");
    h.get_by_label("Terms of use");
    h.get_by_label("Decline and sign out");
    h.get_by_label("Accept").click();
    settle(&mut h);

    let list = run(&mut h, "server.list", json!({}));
    assert!(list[0]["terms"].is_null(), "{list}");
    run(&mut h, "server.projects", json!({ "server": server.url }));
    let dana = patina_server::wait(server.server.db.user_by_login("dana")).unwrap();
    assert!(
        patina_server::wait(server.server.db.terms_accepted(dana.id, "v1"))
            .unwrap()
            .is_some()
    );
}

/// alice adds a shape to the slide on the server.
fn alice_adds(lab: &Lab, id: &str, x: f64) {
    let set = pollster::block_on(lab.alice.load_annotations(&lab.project, &lab.slide)).unwrap();
    let mut features = set.features["features"].as_array().unwrap().clone();
    features.push(json!({
        "type": "Feature", "id": id,
        "geometry": {"type": "Polygon", "coordinates": [[[x, 800.0], [x + 100.0, 800.0], [x + 100.0, 900.0], [x, 800.0]]]},
        "properties": {"objectType": "annotation", "name": id}
    }));
    pollster::block_on(lab.alice.save_annotations(
        &lab.project,
        &lab.slide,
        json!({"type": "FeatureCollection", "features": features}),
        set.revision,
    ))
    .unwrap();
}

/// Let the autosave run (it waits a second after the last change).
fn autosave(h: &mut Harness<'_, ViewerApp>) {
    for _ in 0..400 {
        h.step();
        let st = h.state().state_json();
        if st["sync"]["state"] != "saving" {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("never saved: {}", h.state().state_json()["sync"]);
}

/// The server's note that the slide changed, as the viewer relay hands
/// it over (tests/relay.rs checks the relay itself).
fn push(lab: &Lab, what: &str, fingerprint: Option<String>) {
    patina_app::note_changed(patina_app::Changed {
        what: what.into(),
        project: lab.project.clone(),
        slide: lab.slide.clone(),
        fingerprint,
    });
}

fn names(h: &mut Harness<'_, ViewerApp>) -> Vec<String> {
    let all = run(h, "objects.get", json!({}));
    all["features"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|f| f["properties"]["name"].as_str().map(str::to_owned))
        .collect()
}

/// Live sync: a save made elsewhere shows up in an open window as soon
/// as the server says so, and undo still takes back only this window's
/// own changes.
#[test]
fn a_save_elsewhere_shows_up_and_undo_stays_mine() {
    let lab = lab(PermissionLevel::ReadAnnotate);
    let mut h = bob_opens(&lab);
    run(&mut h, "project.open-slide", json!({ "slide": lab.slide }));
    settle(&mut h);
    run(
        &mut h,
        "objects.add",
        json!({ "rectangle": [500, 500, 200, 100], "name": "bob's" }),
    );
    // Saved.
    autosave(&mut h);
    assert_eq!(h.state().state_json()["sync"]["state"], "saved");

    alice_adds(&lab, "alice-2", 800.0);
    push(&lab, "annotations", None);
    for _ in 0..200 {
        h.step();
        if h.state().state_json()["annotations"] == 3 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let n = names(&mut h);
    assert!(n.contains(&"alice-2".to_owned()), "{n:?}");
    // Undo takes back bob's rectangle, not alice's new shape.
    run(&mut h, "edit.undo", json!({}));
    let n = names(&mut h);
    assert!(!n.contains(&"bob's".to_owned()), "{n:?}");
    assert!(n.contains(&"alice-2".to_owned()), "{n:?}");
    assert!(n.contains(&"alice's".to_owned()), "{n:?}");
}

/// Selecting an annotation changes nothing, so it saves nothing under the
/// name of who only looked (issue 606).
#[test]
fn looking_at_someones_annotation_saves_nothing() {
    let lab = lab(PermissionLevel::ReadAnnotate);
    let mut h = bob_opens(&lab);
    run(&mut h, "project.open-slide", json!({ "slide": lab.slide }));
    settle(&mut h);
    run(&mut h, "objects.select", json!({ "ids": ["alice-1"] }));
    // Longer than the autosave waits after a change.
    let until = std::time::Instant::now() + std::time::Duration::from_millis(1500);
    while std::time::Instant::now() < until {
        h.step();
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    run(&mut h, "objects.select", json!({ "ids": [] }));
    run(&mut h, "project.close", json!({}));
    let set = pollster::block_on(lab.alice.load_annotations(&lab.project, &lab.slide)).unwrap();
    assert_eq!(set.revision, 1, "only alice's own save");
}

/// A shape changed here and elsewhere at once keeps both versions,
/// marked as a conflict until one is deleted.
#[test]
fn a_shape_changed_in_two_places_keeps_both_versions() {
    let lab = lab(PermissionLevel::ReadWrite);
    let mut h = bob_opens(&lab);
    run(&mut h, "project.open-slide", json!({ "slide": lab.slide }));
    settle(&mut h);
    // alice renames her shape on the server...
    let set = pollster::block_on(lab.alice.load_annotations(&lab.project, &lab.slide)).unwrap();
    let mut features = set.features["features"].as_array().unwrap().clone();
    features[0]["properties"]["name"] = "alice's, renamed".into();
    pollster::block_on(lab.alice.save_annotations(
        &lab.project,
        &lab.slide,
        json!({"type": "FeatureCollection", "features": features}),
        set.revision,
    ))
    .unwrap();
    // ...while bob, not yet told, renames it too.
    run(
        &mut h,
        "objects.update",
        json!({ "id": "alice-1", "name": "bob's name for it" }),
    );
    autosave(&mut h);
    let n = names(&mut h);
    assert!(n.contains(&"bob's name for it".to_owned()), "{n:?}");
    assert!(
        n.contains(&"alice's, renamed (other version)".to_owned()),
        "{n:?}"
    );
    let sync = h.state().state_json()["sync"].clone();
    assert_eq!(sync["state"], "conflict", "{sync}");
    assert_eq!(sync["conflicts"], 2, "{sync}");
    // The server has both too.
    let stored = pollster::block_on(lab.alice.load_annotations(&lab.project, &lab.slide)).unwrap();
    assert_eq!(stored.features["features"].as_array().unwrap().len(), 2);
    // Deleting the other version settles it.
    run(&mut h, "edit.delete", json!({ "ids": ["alice-1-other"] }));
    autosave(&mut h);
    let sync = h.state().state_json()["sync"].clone();
    assert_eq!(sync["conflicts"], 0, "{sync}");
    assert_eq!(sync["state"], "saved", "{sync}");
}

/// Offline: changes are kept and counted, not dropped as saved.
#[test]
fn offline_changes_wait() {
    let lab = lab(PermissionLevel::ReadAnnotate);
    let mut h = bob_opens(&lab);
    run(&mut h, "project.open-slide", json!({ "slide": lab.slide }));
    settle(&mut h);
    let Lab { server, .. } = lab;
    drop(server);
    run(
        &mut h,
        "objects.add",
        json!({ "rectangle": [500, 500, 200, 100], "name": "bob's" }),
    );
    autosave(&mut h);
    let sync = h.state().state_json()["sync"].clone();
    assert_eq!(sync["state"], "offline", "{sync}");
    assert_eq!(sync["waiting"], 1, "{sync}");
}

/// The server refuses a save (issue 446): the message says so and stays, the
/// shape stays on the slide, and the next change is tried again.
#[test]
fn a_refused_shape_says_so_until_it_is_saved() {
    let mut cfg = Config::default();
    cfg.limits.max_features_per_slide = 2;
    let lab = lab_with(PermissionLevel::ReadAnnotate, false, cfg);
    let mut h = bob_opens(&lab);
    run(&mut h, "project.open-slide", json!({ "slide": lab.slide }));
    settle(&mut h);
    let add = |h: &mut Harness<'_, ViewerApp>, name: &str| {
        run(
            h,
            "objects.add",
            json!({ "rectangle": [500, 500, 200, 100], "name": name }),
        );
        autosave(h);
        // The message comes up in the next frame.
        h.run_steps(2);
        h.state().state_json()["sync"].clone()
    };
    assert_eq!(add(&mut h, "first")["state"], "saved");
    assert_eq!(add(&mut h, "second")["state"], "saved");
    let sync = add(&mut h, "third");
    assert_eq!(sync["state"], "refused", "{sync}");
    assert_eq!(sync["waiting"], 1, "{sync}");
    let one = "1 change to the annotations on \u{201c}Demo slide\u{201d} is not saved";
    h.get_by_label_contains(one);
    h.get_by_label("1 change not saved");
    // One message, however many are waiting.
    assert_eq!(add(&mut h, "fourth")["waiting"], 2);
    h.get_by_label_contains("2 changes to the annotations");
    assert!(h.query_by_label_contains(one).is_none());

    // A save elsewhere is taken in without losing what waits here.
    alice_adds(&lab, "alice-2", 800.0);
    push(&lab, "annotations", None);
    for _ in 0..200 {
        h.step();
        if h.state().state_json()["annotations"] == 6 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let n = names(&mut h);
    assert!(n.contains(&"third".to_owned()), "{n:?}");

    // Back within the limit: saved, and the message goes.
    let all = run(&mut h, "objects.get", json!({}));
    let extra: Vec<&Value> = all["features"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| ["third", "fourth"].contains(&f["properties"]["name"].as_str().unwrap_or("")))
        .map(|f| &f["id"])
        .collect();
    run(&mut h, "edit.delete", json!({ "ids": extra }));
    autosave(&mut h);
    let sync = h.state().state_json()["sync"].clone();
    assert_eq!(sync["state"], "saved", "{sync}");
    h.run_steps(2);
    assert!(h.query_by_label_contains("not saved").is_none());
}

/// Detections: the newest run wins. A run saved elsewhere replaces what a
/// window shows when it has nothing of its own waiting.
#[test]
fn detections_from_a_newer_run_elsewhere_replace_these() {
    let lab = lab(PermissionLevel::ReadAnnotate);
    let mut h = bob_opens(&lab);
    run(&mut h, "project.open-slide", json!({ "slide": lab.slide }));
    settle(&mut h);
    assert_eq!(h.state().state_json()["detections"], 0);
    let mut d = patina_core::Detections::new();
    let cell = |id: u64, x: f32| {
        let nucleus = vec![[x, 10.0], [x + 10.0, 10.0], [x + 10.0, 20.0]];
        let d = patina_core::Detection {
            id,
            nucleus,
            ..Default::default()
        };
        (d, Vec::new())
    };
    d.append(&[], vec![cell(1, 10.0), cell(2, 40.0)]);
    let bytes = d.encode();
    pollster::block_on(
        lab.alice
            .save_detections(&lab.project, &lab.slide, Some(bytes.clone())),
    )
    .unwrap();
    push(
        &lab,
        "detections",
        Some(patina_core::Detections::fingerprint(&bytes)),
    );
    wait_for_cells(&mut h, 2);
}

fn wait_for_cells(h: &mut Harness<'_, ViewerApp>, n: usize) {
    for _ in 0..1000 {
        h.step();
        if h.state().state_json()["detections"] == n {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("never {n} cells: {}", h.state().state_json()["detections"]);
}

/// Small cells of alice's in a row, as a slide's stored cells.
fn cells_of_alice(n: u64) -> Vec<u8> {
    let mut d = patina_core::Detections::new();
    let cell = |id: u64| {
        let x = id as f32 * 30.0;
        let cell = patina_core::Detection {
            id,
            nucleus: vec![[x, 10.0], [x + 10.0, 10.0], [x + 10.0, 20.0]],
            class: Some("alice's".into()),
            ..Default::default()
        };
        (cell, Vec::new())
    };
    d.append(&[], (1..=n).map(cell).collect());
    d.encode()
}

fn alice_saves(lab: &Lab, cells: &[u8]) {
    let save = lab
        .alice
        .save_detections(&lab.project, &lab.slide, Some(cells.to_vec()));
    pollster::block_on(save).unwrap();
}

fn stored_cells(lab: &Lab) -> Option<Vec<u8>> {
    pollster::block_on(lab.alice.load_detections(&lab.project, &lab.slide)).unwrap()
}

/// #814: cells saved elsewhere show in an open window within seconds, with
/// a word about it, and with no viewer relay.
#[test]
fn cells_saved_elsewhere_show_in_an_open_window() {
    let lab = lab(PermissionLevel::ReadAnnotate);
    let mut h = bob_opens(&lab);
    run(&mut h, "project.open-slide", json!({ "slide": lab.slide }));
    settle(&mut h);
    alice_saves(&lab, &cells_of_alice(2));
    wait_for_cells(&mut h, 2);
    wait_for(&mut h, "Cells changed elsewhere are shown (0 → 2 cells)");
    alice_saves(&lab, &cells_of_alice(5));
    wait_for_cells(&mut h, 5);

    // A job of alice's on the server counts, too, and nothing is saved back.
    let gone = lab.alice.save_detections(&lab.project, &lab.slide, None);
    pollster::block_on(gone).unwrap();
    wait_for_cells(&mut h, 0);
    autosave(&mut h);
    assert_eq!(stored_cells(&lab), None);
}

/// [`Grid`], which begins once it is let go.
struct Held(Arc<std::sync::atomic::AtomicBool>);

impl patina_core::Detector for Held {
    fn id(&self) -> &str {
        "held"
    }

    fn label(&self) -> &str {
        "Held cells"
    }

    fn detect(
        &self,
        source: &dyn patina_core::TileSource,
        region: &patina_core::Region,
        params: &Value,
        progress: &patina_core::Progress,
    ) -> Result<patina_core::DetectorOutput, String> {
        while !self.0.load(std::sync::atomic::Ordering::Relaxed) {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        Grid.detect(source, region, params, progress)
    }
}

/// #860: Undo of a run on the server leaves the cells that someone else
/// saved while it was going.
#[test]
fn undo_of_a_server_run_leaves_cells_saved_elsewhere() {
    let lab = lab(PermissionLevel::ReadAnnotate);
    let go = Arc::new(std::sync::atomic::AtomicBool::new(false));
    lab.server.server.add_detector(Arc::new(Held(go.clone())));
    let mut h = bob_opens(&lab);
    run(&mut h, "project.open-slide", json!({ "slide": lab.slide }));
    settle(&mut h);
    let detect = json!({ "detector": "held", "annotation": "alice-1" });
    let started = run(&mut h, "analysis.detect", detect);
    assert_eq!(started["on"], "server", "{started}");
    let theirs = cells_of_alice(2);
    alice_saves(&lab, &theirs);
    // As long as a real run takes to be told of them.
    for _ in 0..200 {
        h.step();
        if h.state().state_json()["detections"] == 2 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    go.store(true, std::sync::atomic::Ordering::Relaxed);
    settle(&mut h);
    let status = run(&mut h, "analysis.status", json!({}));
    assert_eq!(status["state"], "done", "{status}");
    let n = h.state().state_json()["detections"].as_u64().unwrap();
    assert!(n > 7, "hers and bob's: {n}");

    run(&mut h, "edit.undo", json!({}));
    assert_eq!(h.state().state_json()["detections"], 2);
    autosave(&mut h);
    assert_eq!(stored_cells(&lab), Some(theirs), "hers are as they were");
}

/// #860: where Undo would take away cells that someone else saved after the
/// run, it is not offered, and the window says so.
#[test]
fn a_server_run_that_cannot_be_undone_says_so() {
    let lab = lab(PermissionLevel::ReadAnnotate);
    lab.server.server.add_detector(Arc::new(Grid));
    let mut h = bob_opens(&lab);
    run(&mut h, "project.open-slide", json!({ "slide": lab.slide }));
    settle(&mut h);
    let detect = json!({ "detector": "grid", "annotation": "alice-1" });
    run(&mut h, "analysis.detect", detect);
    // The run is stored, and alice saves over it before bob's window hears.
    let start = std::time::Instant::now();
    while stored_cells(&lab).is_none() {
        assert!(start.elapsed().as_secs() < 60, "the run never ended");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let theirs = cells_of_alice(3);
    alice_saves(&lab, &theirs);
    wait_for(&mut h, "Undo can't take back this run");
    settle(&mut h);
    assert_eq!(h.state().state_json()["detections"], 3);
    let _ = h
        .state_mut()
        .invoke("edit.undo", &json!({}), patina_app::Source::User);
    autosave(&mut h);
    assert_eq!(stored_cells(&lab), Some(theirs));
}

/// #896: reloading a slide's detections from a server after someone else adds
/// or removes a class keeps the colours the window already gave each class.
#[test]
fn reloading_detections_from_a_server_keeps_class_colours() {
    let lab = lab(PermissionLevel::ReadAnnotate);
    let mut h = bob_opens(&lab);
    run(&mut h, "project.open-slide", json!({ "slide": lab.slide }));
    settle(&mut h);

    let save = |classes: &[&str]| {
        let mut d = patina_core::Detections::new();
        let rows: Vec<_> = classes
            .iter()
            .enumerate()
            .map(|(i, &c)| {
                let x = 10.0 + i as f32 * 25.0;
                (
                    patina_core::Detection {
                        id: (i + 1) as u64,
                        class: Some(c.to_owned()),
                        nucleus: vec![[x, 10.0], [x + 10.0, 10.0], [x + 10.0, 20.0]],
                        ..Default::default()
                    },
                    Vec::new(),
                )
            })
            .collect();
        d.append(&[], rows);
        let bytes = d.encode();
        pollster::block_on(lab.alice.save_detections(
            &lab.project,
            &lab.slide,
            Some(bytes.clone()),
        ))
        .unwrap();
        push(
            &lab,
            "detections",
            Some(patina_core::Detections::fingerprint(&bytes)),
        );
    };

    let four = [
        "Epithelial cells",
        "Macrophages",
        "Endothelial cells",
        "Unclassified cells",
    ];
    save(&four);
    wait_for_cells(&mut h, 4);
    let before = run(&mut h, "detections.summary", json!({}))["colors"].clone();

    // A colleague saves a new class that sorts alphabetically before all four.
    save(&[
        "B cells",
        "Epithelial cells",
        "Macrophages",
        "Endothelial cells",
        "Unclassified cells",
    ]);
    wait_for_cells(&mut h, 5);
    let with_b = run(&mut h, "detections.summary", json!({}))["colors"].clone();
    for c in four {
        assert_eq!(
            with_b[c], before[c],
            "{c} changed colour after reload: {before} -> {with_b}"
        );
    }
    let unique: std::collections::HashSet<&str> = with_b
        .as_object()
        .unwrap()
        .values()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert_eq!(unique.len(), 5, "{with_b}");

    // Removing an earlier class on a subsequent reload still keeps the rest.
    save(&[
        "B cells",
        "Macrophages",
        "Endothelial cells",
        "Unclassified cells",
    ]);
    wait_for_cells(&mut h, 4);
    let without_epi = run(&mut h, "detections.summary", json!({}))["colors"].clone();
    for c in [
        "B cells",
        "Macrophages",
        "Endothelial cells",
        "Unclassified cells",
    ] {
        assert_eq!(
            without_epi[c], with_b[c],
            "{c} changed colour after class removal: {with_b} -> {without_epi}"
        );
    }
}

/// #753: Undo of a cell detection never overwrites cells saved from another
/// device. It refuses with the reason and loads the newer cells instead.
#[test]
fn undo_of_detections_does_not_overwrite_cells_saved_elsewhere() {
    let lab = lab(PermissionLevel::ReadAnnotate);
    let mut h = bob_opens(&lab);
    run(&mut h, "project.open-slide", json!({ "slide": lab.slide }));
    settle(&mut h);

    // Bob imports a cell, autosaves, then clears it (recording a Swapped Undo step).
    let one = json!({
        "type": "FeatureCollection",
        "features": [{
            "type": "Feature",
            "geometry": {"type": "Polygon", "coordinates": [[[100.0, 100.0], [120.0, 100.0], [120.0, 120.0], [100.0, 120.0], [100.0, 100.0]]]},
            "properties": {"objectType": "cell"}
        }]
    });
    let file = lab.config.path().join("one-cell.geojson");
    std::fs::write(&file, one.to_string()).unwrap();
    run(
        &mut h,
        "detections.import-geojson",
        json!({ "path": file.to_string_lossy() }),
    );
    assert_eq!(h.state().state_json()["detections"], 1);
    autosave(&mut h);

    run(&mut h, "detections.clear", json!({}));
    assert_eq!(h.state().state_json()["detections"], 0);
    autosave(&mut h);
    assert_eq!(
        pollster::block_on(lab.alice.load_detections(&lab.project, &lab.slide)).unwrap(),
        None
    );

    // Normal single-client Undo + Redo works and updates the server.
    run(&mut h, "edit.undo", json!({}));
    assert_eq!(h.state().state_json()["detections"], 1);
    assert!(
        pollster::block_on(lab.alice.load_detections(&lab.project, &lab.slide))
            .unwrap()
            .is_some()
    );
    run(&mut h, "edit.redo", json!({}));
    assert_eq!(h.state().state_json()["detections"], 0);
    assert_eq!(
        pollster::block_on(lab.alice.load_detections(&lab.project, &lab.slide)).unwrap(),
        None
    );

    // Alice saves her own 3 cells to the server; Bob has not seen the push.
    let mut alice_cells = patina_core::Detections::new();
    let cell = |id: u64, x: f32| {
        let nucleus = vec![[x, 10.0], [x + 10.0, 10.0], [x + 10.0, 20.0]];
        (
            patina_core::Detection {
                id,
                nucleus,
                ..Default::default()
            },
            Vec::new(),
        )
    };
    alice_cells.append(&[], vec![cell(1, 10.0), cell(2, 40.0), cell(3, 70.0)]);
    let alice_bytes = alice_cells.encode();
    pollster::block_on(lab.alice.save_detections(
        &lab.project,
        &lab.slide,
        Some(alice_bytes.clone()),
    ))
    .unwrap();

    // Bob presses Undo: refused because the server's cells changed since;
    // Alice's cells stay on the server, and Bob now sees them too.
    let err = h
        .state_mut()
        .invoke("edit.undo", &json!({}), patina_app::Source::User)
        .unwrap_err();
    assert!(err.contains("changed since"), "{err}");
    assert_eq!(
        pollster::block_on(lab.alice.load_detections(&lab.project, &lab.slide)).unwrap(),
        Some(alice_bytes)
    );
    assert_eq!(h.state().state_json()["detections"], 3);
}

/// #813: a run on this computer takes the place of cells in its own area
/// only, also of those someone else saved since the slide was opened.
#[test]
fn a_run_keeps_cells_someone_else_saved_outside_its_area() {
    let lab = lab(PermissionLevel::ReadAnnotate);
    let mut h = bob_opens(&lab);
    run(&mut h, "project.open-slide", json!({ "slide": lab.slide }));
    settle(&mut h);
    let started = run(
        &mut h,
        "analysis.detect",
        json!({ "detector": "nuclei-threshold", "on": "local", "rect": [1000, 900, 600, 600] }),
    );
    assert_eq!(started["state"], "running", "{started}");

    // Alice's cells arrive while bob's run is going: two far from its area
    // and one in it.
    let mut theirs = patina_core::Detections::new();
    let cell = |id: u64, x: f32, y: f32| {
        let nucleus = vec![[x, y], [x + 10.0, y], [x + 10.0, y + 10.0]];
        let cell = patina_core::Detection {
            id,
            nucleus,
            class: Some("alice's".into()),
            ..Default::default()
        };
        (cell, Vec::new())
    };
    let cells = vec![
        cell(1, 10.0, 10.0),
        cell(2, 40.0, 10.0),
        cell(3, 1200.0, 1100.0),
    ];
    theirs.append(&[], cells);
    let bytes = theirs.encode();
    pollster::block_on(
        lab.alice
            .save_detections(&lab.project, &lab.slide, Some(bytes)),
    )
    .unwrap();

    settle(&mut h);
    let status = run(&mut h, "analysis.status", json!({}));
    assert_eq!(status["state"], "done", "{status}");
    let stored = || {
        let b = pollster::block_on(lab.alice.load_detections(&lab.project, &lab.slide)).unwrap();
        patina_core::Detections::decode(&b.expect("cells are stored")).unwrap()
    };
    let hers = |d: &patina_core::Detections| {
        let of = |x: &&patina_core::Detection| x.class.as_deref() == Some("alice's");
        d.items().iter().filter(of).count()
    };
    let after = stored();
    assert_eq!(hers(&after), 2, "hers outside the area stay");
    assert!(after.len() > 2, "and bob's are saved with them");
    assert_eq!(h.state().state_json()["detections"], after.len());
    // The one his run took the place of is in a set of its own, with the rest.
    let kept = || {
        let list = lab.alice.list_predictions(&lab.project, &lab.slide);
        let list = pollster::block_on(list).unwrap();
        list.iter().map(|k| k.count).collect::<Vec<_>>()
    };
    assert_eq!(kept(), [3]);

    // Undo takes back bob's run and leaves all of hers.
    run(&mut h, "edit.undo", json!({}));
    assert_eq!(kept(), [0; 0]);
    let back = stored();
    assert_eq!((back.len(), hers(&back)), (3, 3));
}

/// N62: changes an agent makes in a window are saved as the person, but
/// the server's revision history says an agent made them.
#[test]
fn agent_edits_are_recorded_as_an_agents() {
    let lab = lab(PermissionLevel::ReadAnnotate);
    let mut h = bob_opens(&lab);
    run(&mut h, "project.open-slide", json!({ "slide": lab.slide }));
    settle(&mut h);
    run(
        &mut h,
        "objects.add",
        json!({ "rectangle": [500, 500, 200, 100], "name": "the agent's" }),
    );
    run(&mut h, "project.close", json!({}));
    let revs =
        pollster::block_on(lab.alice.annotation_revisions(&lab.project, &lab.slide)).unwrap();
    assert_eq!(revs[0].saved_by, "bob", "{revs:?}");
    assert_eq!(revs[0].via.as_deref(), Some("agent"), "{revs:?}");

    // bob's own change is his alone.
    run(
        &mut h,
        "server.open-project",
        json!({ "server": lab.server.url, "project": "Biopsies" }),
    );
    settle(&mut h);
    run(&mut h, "project.open-slide", json!({ "slide": lab.slide }));
    settle(&mut h);
    h.state_mut()
        .invoke(
            "objects.add",
            &json!({ "rectangle": [800, 500, 100, 100], "name": "bob's" }),
            Source::User,
        )
        .unwrap();
    run(&mut h, "project.close", json!({}));
    let revs =
        pollster::block_on(lab.alice.annotation_revisions(&lab.project, &lab.slide)).unwrap();
    assert_eq!(revs[0].via, None, "{revs:?}");
}

/// Navigation slice 6: the app's Home shows what the server's /home page
/// shows: the slide to continue with and recent slides.
#[test]
fn home_shows_the_servers_continue_and_recent_slides() {
    let lab = lab(PermissionLevel::ReadOnly);
    let mut h = bob_opens(&lab);
    let slides = run(&mut h, "project.list-slides", json!({}));
    let slide = &slides["slides"][0];
    let (id, name) = (
        slide["id"].as_str().unwrap().to_owned(),
        slide["name"].as_str().unwrap().to_owned(),
    );
    run(&mut h, "project.open-slide", json!({ "slide": id }));
    settle(&mut h);
    // The server's Home is read again with its projects.
    run(
        &mut h,
        "server.projects",
        json!({ "server": lab.server.url }),
    );
    run(&mut h, "go.home", json!({}));
    settle(&mut h);
    let label = format!("Continue with {name}");
    assert!(
        h.query_all_by_label(&label).count() >= 1,
        "Home offers the server's last slide"
    );
    // The open slide's own Continue comes first; the server's is last.
    run(&mut h, "project.close", json!({}));
    settle(&mut h);
    run(&mut h, "go.home", json!({}));
    settle(&mut h);
    h.get_all_by_label(&label).last().unwrap().click();
    settle(&mut h);
    let state = h.state().state_json();
    assert_eq!(state["project"]["name"], "Biopsies", "{state}");
    assert_eq!(run(&mut h, "go.where", json!({}))["place"], "viewer");
}

/// Agent notes on a server slide (Phase 15, N2): the window's agent posts
/// through the server, a note posted elsewhere shows up live, and the
/// server's rules come back as the command's error.
#[test]
fn agent_notes_on_a_server_slide_are_shared_live() {
    use patina_core::notes::{Author, Op, Post};
    let lab = lab(PermissionLevel::ReadAnnotate);
    let mut h = bob_opens(&lab);
    run(&mut h, "project.open-slide", json!({ "slide": lab.slide }));
    settle(&mut h);
    run(
        &mut h,
        "notes.start",
        json!({ "title": "Node screen", "agent": "Claude Code" }),
    );
    let posted = run(
        &mut h,
        "notes.post",
        json!({ "text": "Atypical cells here", "kind": "finding", "anchor": {"region": [100, 100, 600, 500]} }),
    );
    assert!(posted["not_saved"].is_null(), "{posted}");
    assert_eq!(posted["pin"], 1, "{posted}");
    let finding = posted["id"].as_str().unwrap().to_owned();
    // On the server, under bob's account and the agent's name.
    let stored = pollster::block_on(lab.alice.load_notes(&lab.project, &lab.slide))
        .unwrap()
        .unwrap();
    let stored: Value = serde_json::from_str(&stored).unwrap();
    assert_eq!(stored["notes"][0]["author"], "Claude Code", "{stored}");
    assert_eq!(stored["sessions"][0]["user"], "bob", "{stored}");

    // alice replies from elsewhere; the server says so and it shows up.
    let alice = Author {
        name: "alice".into(),
        by_person: true,
        user: "alice".into(),
        source: "person".into(),
    };
    pollster::block_on(lab.alice.apply_notes(
        &lab.project,
        &lab.slide,
        &Op::Post(Post {
            text: "Looks reactive to me".into(),
            reply_to: Some(finding.clone()),
            ..Default::default()
        }),
        &alice,
        None,
    ))
    .unwrap();
    push(&lab, "notes", None);
    let mut seen = false;
    for _ in 0..300 {
        h.step();
        let list = run(&mut h, "notes.list", json!({}));
        if list["count"] == 2 {
            assert_eq!(list["notes"][1]["author"], "alice", "{list}");
            assert_eq!(list["saved"], true, "{list}");
            seen = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(seen, "alice's reply never arrived");

    // bob reviews the finding in the panel; then the agent can't change it,
    // and the server's reason comes back as the error.
    h.state_mut()
        .invoke(
            "notes.review",
            &json!({ "id": finding, "decision": "accept" }),
            Source::User,
        )
        .unwrap();
    let why = refused(
        &mut h,
        "notes.update",
        json!({ "id": finding, "text": "changed" }),
    );
    assert!(why.contains("frozen"), "{why}");
    let stored = pollster::block_on(lab.alice.load_notes(&lab.project, &lab.slide))
        .unwrap()
        .unwrap();
    assert!(stored.contains("\"accepted\""), "{stored}");
}

/// The app's Home on a server: projects as cards in a grid that fits the
/// window (no column squeezed to a letter a line), each opening its
/// project on a click; and a project's details panel keeps long names
/// inside it.
#[test]
fn home_lays_projects_out_as_cards_that_fit() {
    let lab = lab(PermissionLevel::ReadOnly);
    for (name, description) in [
        (
            "ORION colorectal cancer: 19-plex immunofluorescence and H&E",
            "One section imaged twice: 19-channel Orion immunofluorescence with its cell marker table, and the H&E of the same section.",
        ),
        (
            "TCGA uveal melanoma: 177,000 nuclei",
            "Nuclei found by the TCGA nuclei challenge.",
        ),
        ("Annotation tour", ""),
    ] {
        lab.alice
            .create_project(name, description, Some("lab"))
            .unwrap();
    }
    let shots = std::env::var_os("PATINA_SCREENSHOT_DIR").map(std::path::PathBuf::from);
    let shot = |h: &mut Harness<'_, ViewerApp>, name: &str| {
        if let Some(out) = &shots {
            std::fs::create_dir_all(out).unwrap();
            h.render().unwrap().save(out.join(name)).unwrap();
        }
    };
    let mut h = Harness::builder()
        .with_size(egui::vec2(1280.0, 720.0))
        .with_pixels_per_point(1.0)
        .wgpu_setup(common::shared_gpu())
        .build_eframe({
            let config = lab.config.path().to_path_buf();
            move |cc| {
                ViewerApp::new(
                    cc,
                    StartOptions {
                        config_dir: Some(config),
                        ..Default::default()
                    },
                )
            }
        });
    settle(&mut h);
    run(
        &mut h,
        "server.sign-in",
        json!({ "url": lab.server.url, "login": "bob", "password": PASSWORD }),
    );
    settle(&mut h);
    h.run_steps(8);
    let card = |h: &Harness<'_, ViewerApp>, name: &str| h.get_by_label(name).rect();
    let orion = card(
        &h,
        "ORION colorectal cancer: 19-plex immunofluorescence and H&E",
    );
    let tour = card(&h, "Annotation tour");
    shot(&mut h, "home-wide.png");
    assert!(
        orion.width() >= 220.0,
        "cards keep a readable width: {orion:?}"
    );
    assert_eq!(
        orion.top(),
        tour.top(),
        "the cards share a row at 1280 wide"
    );

    // A phone-wide window: one card a row, as wide as the window allows.
    h.set_size(egui::vec2(400.0, 800.0));
    h.run_steps(4);
    let orion = card(
        &h,
        "ORION colorectal cancer: 19-plex immunofluorescence and H&E",
    );
    let tour = card(&h, "Annotation tour");
    assert!(tour.top() > orion.bottom(), "one card a row when narrow");
    shot(&mut h, "home-narrow.png");

    // A click on a card opens its project; its details stay in the panel.
    h.set_size(egui::vec2(1269.0, 694.0));
    h.run_steps(2);
    h.get_by_label("ORION colorectal cancer: 19-plex immunofluorescence and H&E")
        .click();
    settle(&mut h);
    let state = h.state().state_json();
    assert_eq!(
        state["project"]["name"], "ORION colorectal cancer: 19-plex immunofluorescence and H&E",
        "{state}"
    );
    shot(&mut h, "project-details.png");
    let window = 1269.0;
    for label in ["Import metadata from CSV…", "Relink moved slides…"] {
        let r = h.get_by_label(label).rect();
        assert!(
            r.left() >= window * 0.5 && r.right() <= window,
            "{label} is inside the details panel: {r:?}"
        );
    }
}

/// An owner's cards have buttons, and still lie beside each other (#991).
#[test]
fn an_owners_cards_on_home_do_not_overlap() {
    use egui::accesskit::Role;
    let lab = lab(PermissionLevel::ReadOnly);
    let long = "Sections of breast and colorectal tumours, scanned at one site. ".repeat(8);
    for name in ["Long", "Empty"] {
        let about = if name == "Long" { long.as_str() } else { "" };
        lab.alice.create_project(name, about, Some("lab")).unwrap();
    }
    let mut h = harness(StartOptions {
        config_dir: Some(lab.config.path().to_path_buf()),
        ..Default::default()
    });
    settle(&mut h);
    let who = json!({ "url": lab.server.url, "login": "alice", "password": PASSWORD });
    run(&mut h, "server.sign-in", who);
    settle(&mut h);
    h.run_steps(8);
    look(&mut h, "home-owner");
    let mut cards =
        ["Biopsies", "Long", "Empty"].map(|n| h.get_by_role_and_label(Role::Button, n).rect());
    cards.sort_by(|a, b| a.left().total_cmp(&b.left()));
    assert_eq!(cards[0].top(), cards[2].top(), "one row: {cards:?}");
    for two in cards.windows(2) {
        let gap = two[1].left() - two[0].right();
        assert!((8.0..40.0).contains(&gap), "{gap} between {two:?}");
    }
}

/// Open from server starts with a server that is there, or with nothing
/// (#992).
#[test]
fn open_from_server_suggests_the_server_in_use() {
    use egui::accesskit::Role;
    let lab = lab(PermissionLevel::ReadOnly);
    let mut h = harness(StartOptions {
        config_dir: Some(lab.config.path().to_path_buf()),
        ..Default::default()
    });
    settle(&mut h);
    let address = |h: &mut Harness<'_, ViewerApp>| {
        run(h, "file.open-url", json!({}));
        h.run_steps(3);
        let name = "Server or slide URL, from patina-server:";
        let field = h.get_by_role_and_label(Role::TextInput, name);
        let is = field.value().unwrap_or_default();
        h.key_press(egui::Key::Escape);
        h.run_steps(3);
        is
    };
    assert_eq!(address(&mut h), "");
    let who = json!({ "url": lab.server.url, "login": "alice", "password": PASSWORD });
    run(&mut h, "server.sign-in", who);
    settle(&mut h);
    assert_eq!(address(&mut h), lab.server.url);
}

/// Enter in the address field is the Open button.
#[test]
fn open_from_server_takes_enter() {
    let mut h = harness(StartOptions::default());
    settle(&mut h);
    run(&mut h, "file.open-url", json!({}));
    h.run_steps(3);
    h.event(egui::Event::Text("nowhere.invalid/slides/x".into()));
    h.run_steps(2);
    assert!(h.query_by_label("Open").is_some());
    h.key_press(egui::Key::Enter);
    h.run_steps(3);
    let field = "Server or slide URL, from patina-server:";
    assert!(h.query_all_by_label(field).next().is_none());
}

/// UNDO-1 on a server, whichever way it keeps its records.
#[test]
fn project_changes_on_a_server_can_be_undone() {
    for documents in [false, true] {
        let lab = lab_on(PermissionLevel::ReadWrite, documents);
        let mut h = bob_opens(&lab);
        let now = |h: &mut Harness<'_, ViewerApp>| {
            let slides = run(h, "project.list-slides", json!({}));
            let slides = slides["slides"].as_array().unwrap().iter();
            let slides: Vec<Value> = slides
                .map(|s| {
                    let sets = s["datasets"].as_array().unwrap().len();
                    json!([s["name"], s["tags"], s["metadata"], sets])
                })
                .collect();
            let count = |v: Value| -> Vec<Value> {
                let of = v.as_array().unwrap().iter();
                of.map(|x| json!([x["name"], x["slide_count"]])).collect()
            };
            let tags = count(run(h, "project.tags", json!({})));
            let clinical = run(h, "clinical.tables", json!({}));
            let clinical: Vec<_> = clinical
                .as_array()
                .unwrap()
                .iter()
                .map(|t| t["columns"].clone())
                .collect();
            json!([
                slides,
                tags,
                count(run(h, "project.datasets", json!({}))),
                clinical
            ])
        };
        let one = json!(["Demo slide"]);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("clinical.csv");
        std::fs::write(&file, "id,Age\nP1,61\n").unwrap();
        let age = json!([{ "source": "Age", "field": "age" }]);
        let steps = [
            ("project.tag", json!({ "slides": one, "add": ["Rescan"] })),
            (
                "project.set-metadata",
                json!({ "slides": one, "pairs": { "Case": "P1" } }),
            ),
            ("clinical.import", json!({ "path": file })),
            (
                "clinical.map",
                json!({ "table": "clinical.csv", "columns": age }),
            ),
            ("clinical.remove", json!({ "table": "clinical.csv" })),
            (
                "project.create-dataset",
                json!({ "name": "Batch 1", "slides": one }),
            ),
            ("project.delete-dataset", json!({ "dataset": "Batch 1" })),
            ("project.delete-tag", json!({ "tag": "Rescan" })),
            ("project.remove-slides", json!({ "slides": one })),
        ];
        let mut seen = vec![now(&mut h)];
        for (id, args) in &steps {
            run(&mut h, id, args.clone());
            seen.push(now(&mut h));
        }
        for (k, (id, _)) in steps.iter().enumerate().rev() {
            run(&mut h, "edit.undo", json!({}));
            assert_eq!(now(&mut h), seen[k], "undo {id}, documents {documents}");
        }
        for (k, (id, _)) in steps.iter().enumerate() {
            run(&mut h, "edit.redo", json!({}));
            assert_eq!(now(&mut h), seen[k + 1], "redo {id}, documents {documents}");
        }
    }
}

/// Masks and contours stored in a study of the project's DICOM archive show
/// on their scan, whether the study or one of its series is opened.
#[test]
fn outlines_in_the_projects_archive_show_on_their_scan() {
    use patina_radiology::testing::{Phantom, write_contours, write_mask, write_phantom};
    let lab = lab(PermissionLevel::ReadOnly);
    let dir = tempfile::tempdir().unwrap();
    let phantom = Phantom::default();
    let mut files = write_phantom(&dir.path().join("ct"), &phantom).unwrap();
    for made in ["mask.dcm", "plan.dcm"] {
        files.push(dir.path().join(made));
    }
    write_mask(&files[phantom.slices], &phantom, "MANUAL").unwrap();
    write_contours(&files[phantom.slices + 1], &phantom).unwrap();
    let mut body = Vec::new();
    for f in &files {
        body.extend_from_slice(b"--part\r\nContent-Type: application/dicom\r\n\r\n");
        body.extend(std::fs::read(f).unwrap());
        body.extend_from_slice(b"\r\n");
    }
    body.extend_from_slice(b"--part--\r\n");
    let root = format!("{}/api/v1/projects/{}", lab.server.url, lab.project);
    let r = ureq::post(format!("{root}/dicomweb/studies"))
        .header("authorization", format!("Bearer {}", lab.alice.token()))
        .content_type("multipart/related; type=\"application/dicom\"; boundary=part")
        .send(&body[..])
        .unwrap();
    assert_eq!(r.status(), 200);

    let mut h = bob_opens(&lab);
    let study = "1.2.826.0.1.3680043.10.1234";
    for series in [None, Some(&phantom.series_uid)] {
        let args = json!({ "project": lab.project, "study": study, "series": series });
        run(&mut h, "series.open", args);
        settle(&mut h);
        assert_eq!(h.state().state_json()["series"]["shown"], true);
        let mut names = Vec::new();
        let mut last = Value::Null;
        for _ in 0..500 {
            h.step();
            let all = h.state().state_json()["series"]["outlines"].clone();
            last = h.state().state_json()["series"].clone();
            let all = all.as_array().unwrap().clone();
            assert_eq!(all.len(), 2, "{series:?}: {all:?}");
            assert!(all.iter().all(|m| m["status"] != "failed"), "{all:?}");
            if all
                .iter()
                .all(|m| m["status"] == "ready" && m["here"] == true)
            {
                let of = |m: &Value| m["structures"].as_array().unwrap().clone();
                names = all.iter().flat_map(of).map(|s| s["name"].clone()).collect();
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        names.sort_by_key(Value::to_string);
        assert_eq!(names, ["Body", "Box", "Mark", "Rod"], "{series:?}: {last}");
    }
}

/// #1010: the outcome of an add to a project on a server has a way straight
/// to that project, and the next add's outcome doesn't keep it.
#[test]
fn a_project_the_catalog_added_to_opens_from_its_outcome() {
    crate::behaviour::guide_slides_as_stores();
    let lab = lab(PermissionLevel::ReadAnnotate);
    let locks = lab.config.path().join("catalog-locks");
    std::fs::create_dir_all(&locks).unwrap();
    // A tumour contour and an exclusion, already fetched.
    let contours = crate::catalog::ASAP;
    let files = lab.config.path().join("catalog-files/camelyon16");
    std::fs::create_dir_all(&files).unwrap();
    std::fs::write(files.join("A.xml"), contours).unwrap();
    std::fs::write(
        locks.join("camelyon16@2016.1.lock.tsv"),
        format!("# patina-lock 1\n# catalog camelyon16 2016.1\n# source s3://camelyon-dataset/CAMELYON16/\n# resolved 2026-12-13T00:00:00Z\n# checksums md5\nkey\turl\tsize\tchecksum\tcase\tslide\trole\tdataset\tstain\tlicence\taction\nimages/a.tif\tloc://codes/pancreas-he.ome.tif\t100\tmd5:00\tA\tA\tslide\tnormal\tH&E\tCC0-1.0\tstream\nannotations/A.xml\ts3://patina-no-such-bucket/A.xml\t{}\t\tA\tA\tannotation\tnormal\t\tCC0-1.0\tdownload\n", contours.len()),
    )
    .unwrap();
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
    run(&mut h, "catalog.browse", json!({ "id": "camelyon16" }));
    h.run_steps(6);
    let add = |h: &mut Harness<'_, ViewerApp>, to: &str| {
        h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Add to")
            .click();
        h.run_steps(3);
        // The box itself reads as its choice too; the list comes after it.
        h.query_all_by_label(to).last().expect(to).click();
        h.run_steps(3);
        h.get_by_label("Add 1 slide").click();
        h.run_steps(2);
        for _ in 0..1000 {
            if !h.state().catalog_busy() {
                break;
            }
            h.step();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        h.run_steps(3);
        h.state().catalog_message().expect("an outcome in the bar")
    };
    // The project is named after the dataset unless one types another name.
    const NAME: &str = "CAMELYON16: lymph node metastases in breast cancer";
    let open = format!("Open {NAME}");
    let said = add(&mut h, "A project on Lab server");
    assert!(said.contains("1 added"), "{said}");
    // #1073: with the ticked layer.
    assert!(
        said.contains("with Tumour contours on 1 slides (2 shapes)"),
        "{said}"
    );
    look(&mut h, "catalog-open-project");
    h.get_by_label(&open);
    let said = add(&mut h, "Slide library on this computer");
    assert!(said.contains("Added 1 slide"), "{said}");
    assert!(said.contains("(in your slide library)"), "{said}");
    // #1075: adding to the slide library offers Open for the local library
    // project rather than keeping the server project's Open target.
    h.get_by_label(&open).click();
    settle(&mut h);
    let st = h.state().state_json();
    assert_eq!(st["project"]["name"], NAME, "{st}");
    assert_eq!(
        st["project"]["in_library"], true,
        "library Open should open the local slide-library project, not the server: {st}"
    );
    let local_id = st["project"]["id"].clone();
    run(&mut h, "catalog.browse", json!({ "id": "camelyon16" }));
    h.run_steps(6);
    add(&mut h, "A project on Lab server");
    h.get_by_label(&open).click();
    settle(&mut h);
    let st = h.state().state_json();
    assert_eq!(st["project"]["name"], NAME, "{st}");
    assert_eq!(st["project"]["in_library"], false, "{st}");
    assert_ne!(st["project"]["id"], local_id, "{st}");
    look(&mut h, "catalog-opened");
    assert_eq!(run(&mut h, "go.where", json!({}))["place"], "projects");
}

/// Step until `what` is on screen.
fn wait_for(h: &mut Harness<'_, ViewerApp>, what: &str) {
    for _ in 0..500 {
        h.step();
        if h.query_all_by_label_contains(what).next().is_some() {
            h.run_steps(2);
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("{what:?} never showed");
}

fn type_text(h: &mut Harness<'_, ViewerApp>, label: &str, text: &str) {
    h.get_by_label(label).focus();
    h.run_steps(2);
    h.get_by_label(label).type_text(text);
    h.run_steps(2);
}

/// A PNG to look at, where `PATINA_LOOK` names a folder.
fn look(h: &mut Harness<'_, ViewerApp>, name: &str) {
    if let Some(dir) = std::env::var_os("PATINA_LOOK") {
        let path = std::path::Path::new(&dir).join(format!("{name}.png"));
        h.render().unwrap().save(path).unwrap();
    }
}

fn stored_notes(lab: &Lab) -> Value {
    let json = pollster::block_on(lab.alice.load_notes(&lab.project, &lab.slide)).unwrap();
    serde_json::from_str(&json.expect("notes")).unwrap()
}

/// In the Notes panel a person writes a note, mentions a colleague by
/// picking them after an @, answers, and resolves it.
#[test]
fn people_talk_in_the_notes_panel() {
    let lab = lab(PermissionLevel::ReadAnnotate);
    let mut h = bob_opens(&lab);
    run(&mut h, "project.open-slide", json!({ "slide": lab.slide }));
    settle(&mut h);
    run(&mut h, "notes.panel", json!({ "open": true }));
    // Who else is on the project is known once the server has said so.
    for _ in 0..50 {
        h.step();
        std::thread::sleep(std::time::Duration::from_millis(10));
    }

    type_text(&mut h, "Write a note", "Look here @al");
    h.get_by_label("alice");
    look(&mut h, "mac-mention");
    h.key_press(egui::Key::Enter);
    h.run_steps(2);
    h.get_by_label("Write a note").type_text("please");
    h.run_steps(2);
    h.get_by_label("Add note").click();
    h.run_steps(4);
    let n = &stored_notes(&lab)["notes"][0];
    assert_eq!(n["text"], "Look here @alice please", "{n}");
    assert_eq!(n["mentions"][0]["login"], "alice", "{n}");
    assert!(!n["anchor"].is_null(), "{n}");

    // The box is empty again, and the note can be answered and closed.
    h.get_by_label("Reply").click();
    h.run_steps(2);
    type_text(&mut h, "Write a reply", "Never mind");
    look(&mut h, "mac-reply");
    h.get_by_label("Reply").click();
    h.run_steps(4);
    assert!(h.query_by_label("Write a reply").is_none());
    assert_eq!(stored_notes(&lab)["notes"][1]["text"], "Never mind");
    h.get_by_label("Resolve").click();
    h.run_steps(4);
    assert_eq!(stored_notes(&lab)["notes"][0]["resolved"]["by"], "bob");
    h.get_by_label("Resolved by bob");
    assert!(h.query_by_label("Reopen").is_none(), "folded away");
    h.get_by_label("Show").click();
    h.run_steps(2);
    h.get_by_label("Reopen").click();
    h.run_steps(4);
    assert!(stored_notes(&lab)["notes"][0]["resolved"].is_null());
}

/// In a project read independently the app says that others' work is hidden,
/// asks before the slide is finished, and then shows what others who
/// finished it did.
#[test]
fn a_slide_read_independently_is_finished_in_the_app() {
    let lab = lab(PermissionLevel::ReadAnnotate);
    // Times are kept to the second, and what was made in the same one hides.
    std::thread::sleep(std::time::Duration::from_millis(1100));
    lab.alice.read_independently(&lab.project, true).unwrap();
    alice_adds(&lab, "alice-2", 800.0);
    lab.alice.finish_reading(&lab.project, &lab.slide).unwrap();

    let mut h = bob_opens(&lab);
    run(&mut h, "project.open-slide", json!({ "slide": lab.slide }));
    settle(&mut h);
    let seen = names(&mut h);
    assert_eq!(seen, ["alice's"], "from before it was read independently");
    run(&mut h, "notes.panel", json!({ "open": true }));
    wait_for(&mut h, "alice has finished.");
    look(&mut h, "mac-reading");
    let why = refused(&mut h, "project.finish-reading", json!({ "sure": true }));
    assert!(why.contains("only a person"), "{why}");

    h.get_by_label("I've finished this slide").click();
    wait_for(&mut h, "This can't be taken back.");
    look(&mut h, "mac-finish");
    h.get_by_label("Keep reading").click();
    h.run_steps(4);
    assert!(h.query_by_label_contains("taken back").is_none());
    h.get_by_label("I've finished this slide").click();
    h.run_steps(4);
    h.get_by_label("I've finished").click();
    wait_for(&mut h, "alice has too");
    for _ in 0..300 {
        h.step();
        if names(&mut h).len() == 2 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(names(&mut h).contains(&"alice-2".to_owned()));
}

/// Step until the server has it so.
fn until(h: &mut Harness<'_, ViewerApp>, what: &str, done: impl Fn() -> bool) {
    for _ in 0..500 {
        h.step();
        if done() {
            h.run_steps(4);
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    look(h, "never");
    panic!("never: {what}");
}

/// The Share dialog: a project's owner finds someone by name, says what
/// they may do, changes it, takes that back, stops sharing, and turns on
/// independent reading. A member who doesn't own it only looks.
#[test]
fn a_project_is_shared_from_the_app() {
    let lab = lab(PermissionLevel::Private);
    let (alice, id) = (&lab.alice, &lab.project);
    let level = || alice.sharing(id).unwrap().shares.first().map(|s| s.level);
    let mut h = harness(StartOptions {
        config_dir: Some(lab.config.path().to_path_buf()),
        ..Default::default()
    });
    settle(&mut h);
    let url = &lab.server.url;
    let sign_in = json!({ "url": url, "login": "alice", "password": PASSWORD });
    run(&mut h, "server.sign-in", sign_in);
    let open = json!({ "server": url, "project": "Biopsies" });
    run(&mut h, "server.open-project", open);
    settle(&mut h);
    let why = refused(&mut h, "project.share", json!({}));
    assert!(why.contains("only a person"), "{why}");
    h.get_by_label("Share…").click();
    wait_for(&mut h, "Who can open it");
    h.get_by_label("alice (you)");
    h.get_by_label("Owners of the group lab");

    let field = egui::accesskit::Role::TextInput;
    let label = "Add a person or a group";
    h.get_by_role_and_label(field, label).focus();
    h.run_steps(2);
    h.get_by_role_and_label(field, label).type_text("bo");
    wait_for(&mut h, "bob");
    look(&mut h, "mac-share-find");
    h.get_by_label("bob").click();
    h.run_steps(2);
    h.get_by_label("Share").click();
    until(&mut h, "shared", || {
        level() == Some(PermissionLevel::ReadAnnotate)
    });
    wait_for(&mut h, "bob can annotate");
    look(&mut h, "mac-share");

    h.get_by_label("What bob may do").click();
    h.run_steps(2);
    h.get_by_role_and_label(egui::accesskit::Role::Button, "Can edit")
        .click();
    until(&mut h, "edits", || {
        level() == Some(PermissionLevel::ReadWrite)
    });
    wait_for(&mut h, "bob can edit");
    h.get_by_label("Undo").click();
    until(&mut h, "put back", || {
        level() == Some(PermissionLevel::ReadAnnotate)
    });
    wait_for(&mut h, "bob can annotate");
    h.get_by_label("Stop").click();
    until(&mut h, "stopped", || level().is_none());
    wait_for(&mut h, "No longer shared with bob");

    h.get_by_label("People annotate without seeing each other's work")
        .click();
    until(&mut h, "on", || alice.reading(id).unwrap().on);
    wait_for(&mut h, "Read independently from now on");
    h.get_by_label("People annotate without seeing each other's work")
        .click();
    wait_for(&mut h, "can't be undone");
    assert!(alice.reading(id).unwrap().on, "asks first");
    h.get_by_label("Turn it off").click();
    until(&mut h, "off", || !alice.reading(id).unwrap().on);
    h.get_by_label("Close").click();
    h.run_steps(4);
    assert!(h.query_by_label("Who can open it").is_none());
}

/// Someone a project is shared with sees who has it, can't change that, and
/// can leave it.
#[test]
fn who_a_project_is_shared_with_can_leave_it() {
    use patina_remote::{Person, store::Who};
    let lab = lab(PermissionLevel::Private);
    let bob = Who::Person(Person {
        login: "bob".into(),
        display_name: String::new(),
    });
    let shared = lab
        .alice
        .share(&lab.project, &bob, PermissionLevel::ReadOnly);
    shared.unwrap();
    let mut h = bob_opens(&lab);
    h.get_by_label("Share…").click();
    wait_for(&mut h, "Who can open it");
    assert!(h.query_by_label("Add a person or a group").is_none());
    h.get_by_label("Leave…").click();
    h.run_steps(2);
    look(&mut h, "mac-share-leave");
    h.get_by_label("Leave project").click();
    until(&mut h, "left", || {
        lab.alice.sharing(&lab.project).unwrap().shares.is_empty()
    });
    for _ in 0..200 {
        h.step();
        if h.state().state_json()["project"].is_null() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("the project never closed");
}

/// Issue 1076: on a single-user local server ("This computer's server"),
/// Share… explains why sharing isn't possible and what to use instead, and
/// omits Copy link, group member wording, and independent reading.
/// Also checks issue 1074 with a server project open: opening a server project
/// does not switch the Data catalog's Add to away from the slide library.
#[test]
fn share_on_single_user_server_explains_why_and_hides_broken_controls() {
    let lab = lab_with(
        PermissionLevel::Private,
        false,
        Config {
            single_user: Some("alice".into()),
            ..Default::default()
        },
    );
    let config = lab.config.path().to_path_buf();
    std::fs::create_dir_all(config.join("catalog-locks")).unwrap();
    std::fs::write(
        config.join("catalog-locks/camelyon16@2016.1.lock.tsv"),
        "# patina-lock 1\n# catalog camelyon16 2016.1\n# source s3://camelyon-dataset/CAMELYON16/\n# resolved 2026-12-13T00:00:00Z\n# checksums md5\nkey\turl\tsize\tchecksum\tcase\tslide\trole\tdataset\tstain\tlicence\taction\nimages/tumor_005.tif\ts3://camelyon-dataset/CAMELYON16/images/tumor_005.tif\t1255854916\tmd5:00\ttumor_005\ttumor_005\tslide\ttumor\tH&E\tCC0-1.0\tstream\n",
    )
    .unwrap();
    let mut h = harness(StartOptions {
        config_dir: Some(config),
        ..Default::default()
    });
    settle(&mut h);

    let add_to = |h: &Harness<'_, ViewerApp>| {
        h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Add to")
            .value()
            .unwrap_or_default()
    };

    // First open Data catalog with no project open: Add to is the slide library.
    run(&mut h, "catalog.browse", json!({"id": "camelyon16"}));
    h.run_steps(6);
    assert_eq!(add_to(&h), "Slide library on this computer");

    // Sign in to the single-user server and open its project.
    let url = &lab.server.url;
    run(
        &mut h,
        "server.sign-in",
        json!({ "url": url, "login": "alice", "password": PASSWORD }),
    );
    run(
        &mut h,
        "server.open-project",
        json!({ "server": url, "project": "Biopsies" }),
    );
    run(&mut h, "go.projects", json!({}));
    settle(&mut h);

    // Share… on a single-user server explains why and offers nothing broken.
    h.get_by_label("Share…").click();
    h.run_steps(6);
    assert!(
        h.query_by_label_contains("one account and answers only on this computer")
            .is_some(),
        "Share dialog should explain that this server is for one person on this computer"
    );
    assert!(
        h.query_by_label_contains("sign in to a shared Patina server")
            .is_some(),
        "Share dialog should tell the user what to use to work with others"
    );
    assert!(
        h.query_by_label("Copy link").is_none(),
        "Copy link must not appear on a single-user local server"
    );
    assert!(
        h.query_by_label_contains("Other members can't").is_none(),
        "group member wording must not appear on a single-user local server"
    );
    assert!(
        h.query_by_label("People annotate without seeing each other's work")
            .is_none(),
        "independent reading toggle must not appear on a single-user local server"
    );
    assert!(
        h.query_by_label("Who can open it").is_none(),
        "Who can open it must not appear on a single-user local server"
    );
    look(&mut h, "mac-share-single-user");
    h.get_by_label("Close").click();
    h.run_steps(4);
    assert!(
        h.query_by_label_contains("one account and answers only on this computer")
            .is_none()
    );

    // Returning to the Data catalog with the server project open keeps
    // "Slide library on this computer" selected (issue 1074).
    run(&mut h, "catalog.browse", json!({"id": "camelyon16"}));
    h.run_steps(6);
    assert_eq!(
        add_to(&h),
        "Slide library on this computer",
        "Add to must stay on the slide library after opening a server project"
    );
    h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Add to")
        .click();
    h.run_steps(4);
    assert!(
        h.query_by_label("Open project: Biopsies (Lab server)")
            .is_some(),
        "the open server project should be a separate choice in Add to"
    );
    look(&mut h, "catalog-add-to-server-open");
}

/// alice's window on the slide, as a browser or another Mac app holds it.
struct Window(tungstenite::WebSocket<std::net::TcpStream>);

impl Window {
    fn open(lab: &Lab) -> Self {
        use tungstenite::client::IntoClientRequest;
        let at = lab.server.url.trim_start_matches("http://");
        let path = format!(
            "ws://{at}/api/v1/projects/{}/slides/{}/here",
            lab.project, lab.slide
        );
        let mut req = path.into_client_request().unwrap();
        let bearer = format!("Bearer {}", lab.alice.token());
        req.headers_mut()
            .insert("authorization", bearer.parse().unwrap());
        let stream = std::net::TcpStream::connect(at).unwrap();
        let (ws, _) = tungstenite::client(req, stream).unwrap();
        let wait = std::time::Duration::from_millis(10);
        ws.get_ref().set_read_timeout(Some(wait)).unwrap();
        Self(ws)
    }

    fn say(&mut self, look: &Value) {
        let text = tungstenite::Message::text(look.to_string());
        self.0.send(text).unwrap();
    }

    /// Step the app until what the server says of bob's window is `so`.
    fn hears(
        &mut self,
        h: &mut Harness<'_, ViewerApp>,
        what: &str,
        so: impl Fn(&Value) -> bool,
    ) -> Value {
        let mut last = Value::Null;
        for _ in 0..500 {
            h.step();
            while let Ok(m) = self.0.read() {
                if let tungstenite::Message::Text(t) = m {
                    last = serde_json::from_str(t.as_str()).unwrap();
                }
            }
            let windows = last["windows"].as_array();
            let bob = windows.and_then(|w| w.iter().find(|w| w["user"]["login"] == "bob"));
            if let Some(bob) = bob
                && so(bob)
            {
                return bob.clone();
            }
        }
        panic!("{what}: {last}");
    }
}

/// Two people on one slide: the app shows who else is there and where they
/// point, tells them where this person looks and points, follows them until
/// the person moves the view, and stops when they leave.
#[test]
fn people_on_a_slide_see_and_follow_each_other() {
    let lab = lab(PermissionLevel::ReadAnnotate);
    let mut h = bob_opens(&lab);
    run(&mut h, "project.open-slide", json!({ "slide": lab.slide }));
    settle(&mut h);
    let mut alice = Window::open(&lab);
    alice.say(&json!({ "view": [100, 100, 900, 700], "pointer": [500, 400] }));
    wait_for(&mut h, "Also here: alice");

    // bob's view and pointer reach alice, and the pointer goes with it.
    h.hover_at(egui::pos2(500.0, 350.0));
    let bob = alice.hears(&mut h, "bob points", |b| !b["pointer"].is_null());
    let (v, p) = (&bob["view"], &bob["pointer"]);
    let f = |v: &Value| v.as_f64().unwrap();
    assert!(f(&v[0]) < f(&p[0]) && f(&p[0]) < f(&v[2]), "{bob}");
    assert!(f(&v[1]) < f(&p[1]) && f(&p[1]) < f(&v[3]), "{bob}");
    look(&mut h, "mac-here-pointer");

    // An agent with open notes is among them, marked as one.
    run(
        &mut h,
        "notes.start",
        json!({ "title": "Node screen", "agent": "Claude Code" }),
    );
    wait_for(&mut h, "Claude Code (AI)");

    h.get_by_label_contains("Also here").click();
    h.run_steps(4);
    h.get_by_label("On this slide now");
    look(&mut h, "mac-here-people");
    h.get_by_label("Follow").click();
    wait_for(&mut h, "Following alice");
    let bob = alice.hears(&mut h, "bob follows", |b| !b["following"].is_null());
    assert!(bob["view"].is_null(), "not while following: {bob}");
    settle(&mut h);
    h.run_steps(4);
    look(&mut h, "mac-here-following");
    let middle = |h: &Harness<'_, ViewerApp>| {
        let c = h.state().state_json()["center"].clone();
        [f(&c[0]), f(&c[1])]
    };
    let was = middle(&h);

    // alice moves by 400, and so does bob's view.
    alice.say(&json!({ "view": [500, 100, 1300, 700] }));
    for _ in 0..300 {
        h.step();
        if middle(&h) != was {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let now = middle(&h);
    assert!((now[0] - was[0] - 400.0).abs() < 1.0, "{was:?} {now:?}");
    assert!((now[1] - was[1]).abs() < 1.0, "{was:?} {now:?}");

    // Moving the view oneself ends it.
    run(&mut h, "view.set", json!({ "center": [2000.0, 2000.0] }));
    h.run_steps(4);
    assert!(h.query_by_label_contains("Following alice").is_none());
    alice.say(&json!({ "view": [100, 100, 900, 700] }));
    alice.hears(&mut h, "bob's own view again", |b| {
        b["following"].is_null() && !b["view"].is_null()
    });
    assert!((middle(&h)[0] - now[0]).abs() > 100.0, "bob stays put");

    // Not wanting to be seen hides both, and alice still sees bob is there.
    h.get_by_label_contains("Also here").click();
    h.run_steps(4);
    h.get_by_label("Let them see where I look and point")
        .click();
    alice.hears(&mut h, "bob hides", |b| {
        b["view"].is_null() && b["pointer"].is_null()
    });
    if h.query_by_label("Follow").is_none() {
        h.get_by_label_contains("Also here").click();
        h.run_steps(4);
    }
    h.get_by_label("Follow").click();
    wait_for(&mut h, "Following alice");
    drop(alice);
    wait_for(&mut h, "alice left this slide, so you stopped following");
    assert!(h.query_by_label_contains("Also here").is_none());
}

/// Send a made-up scan to the archive of the lab's project.
fn send_scan(lab: &Lab, slices: usize, mm: f64, uid: &str, date: &str) {
    use patina_radiology::testing::{Phantom, write_phantom};
    let dir = tempfile::tempdir().unwrap();
    let scan = Phantom {
        slices,
        size: (256.0 / mm) as _,
        spacing_mm: mm,
        thickness_mm: mm,
        pixel_mm: Some(mm),
        study_uid: uid.into(),
        series_uid: format!("{uid}.1"),
        frame_of_reference: format!("{uid}.5"),
        study_date: date.into(),
        ..Phantom::default()
    };
    write_phantom(dir.path(), &scan).unwrap();
    let mut body = Vec::new();
    for f in std::fs::read_dir(dir.path()).unwrap() {
        body.extend_from_slice(b"--scan\r\nContent-Type: application/dicom\r\n\r\n");
        body.extend(std::fs::read(f.unwrap().path()).unwrap());
        body.extend_from_slice(b"\r\n");
    }
    body.extend_from_slice(b"--scan--\r\n");
    let url = format!(
        "{}/api/v1/projects/{}/dicomweb/studies",
        lab.server.url, lab.project
    );
    ureq::post(&url)
        .header("authorization", format!("Bearer {}", lab.alice.token()))
        .header(
            "content-type",
            "multipart/related; type=\"application/dicom\"; boundary=scan",
        )
        .send(&body[..])
        .unwrap();
}

fn drag_over(h: &mut Harness<'_, ViewerApp>, a: egui::Pos2, b: egui::Pos2) {
    let press = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    h.event(egui::Event::PointerMoved(a));
    h.step();
    h.event(press(a, true));
    h.step();
    for k in 1..=4 {
        h.event(egui::Event::PointerMoved(a + (b - a) * (k as f32 / 4.0)));
        h.step();
    }
    h.event(press(b, false));
    settle(h);
}

/// Measured on one CT, a finding is looked for on the patient's next, and
/// the person settles the place: the same findings the browser shows.
#[test]
fn a_finding_on_a_scan_is_found_again_on_the_next_ct() {
    const FIRST: &str = "1.2.826.0.1.3680043.10.1236";
    const LATER: &str = "1.2.826.0.1.3680043.10.1237";
    let lab = lab(PermissionLevel::ReadAnnotate);
    send_scan(&lab, 80, 2.0, LATER, "20270305");
    send_scan(&lab, 40, 4.0, FIRST, "20261221");
    let mut h = bob_opens(&lab);
    run(&mut h, "go.projects", json!({ "tab": "scans" }));
    settle(&mut h);
    let scans = run(&mut h, "scans.list", json!({}));
    assert_eq!(scans["scans"][0]["study"], FIRST, "{scans}");
    assert_eq!(scans["scans"][1]["same_patient_as"], FIRST, "{scans}");
    h.get_by_label_contains("(1st by date)");
    h.get_by_label_contains("74 days after the 1st");

    h.get_all_by_label("Open").next().unwrap().click();
    settle(&mut h);
    assert_eq!(
        h.state().state_json()["series"]["study_instance_uid"],
        FIRST
    );
    run(&mut h, "series.slice", json!({ "index": 10 }));
    settle(&mut h);
    h.get_by_label("Ruler").click();
    settle(&mut h);
    h.get_by_label("New finding on this scan").click();
    settle(&mut h);
    drag_over(&mut h, egui::pos2(330.0, 300.0), egui::pos2(380.0, 330.0));
    let list = run(&mut h, "findings.list", json!({}));
    let f = list["findings"][0].clone();
    assert_eq!(f["name"], "Finding 1", "{list}");
    assert!(
        f["marks"][0]["size"]
            .as_str()
            .unwrap()
            .starts_with("length ")
    );

    h.get_by_label("Find it on the CT 74 days later").click();
    settle(&mut h);
    let list = run(&mut h, "findings.list", json!({}));
    let m = list["findings"][0]["marks"][1].clone();
    assert_eq!(m["scan"], format!("study:{LATER}"), "{list}");
    assert_eq!(m["carried"]["checked"], false, "{list}");

    // Its button opens the later scan at the slice.
    h.get_by_label_contains("CT: to check").click();
    settle(&mut h);
    settle(&mut h);
    let s = h.state().state_json()["series"].clone();
    assert_eq!(s["study_instance_uid"], LATER);
    assert_eq!(s["slice"], m["slice"]);
    // A line again, which takes the circle's place.
    h.get_by_label("Measure it here").click();
    settle(&mut h);
    drag_over(&mut h, egui::pos2(330.0, 300.0), egui::pos2(380.0, 330.0));
    let list = run(&mut h, "findings.list", json!({}));
    let marks = list["findings"][0]["marks"].as_array().unwrap().clone();
    assert_eq!(marks.len(), 2, "{list}");
    assert!(marks[1]["carried"].is_null() && marks[1]["closed"] == false);
    // And it is the server's.
    let kept = lab.alice.findings(&lab.project).unwrap();
    assert_eq!(kept["findings"][0]["marks"].as_array().unwrap().len(), 2);

    h.get_by_label("Close").click();
    settle(&mut h);
    h.get_by_label_contains("(2nd by date)");
}
