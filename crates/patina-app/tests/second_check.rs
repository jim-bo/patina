//! A second check clicked through by two reviewers on a server running
//! in-process, with a small made-up PHI report: alice signs a slide off,
//! bob's My work asks him to check it, he sends it back with a note, alice
//! sees why, fixes it and signs off again, and bob confirms. See
//! `docs/workflows.md`.

use crate::common;

use std::sync::Arc;

use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use patina_app::{Source, StartOptions, ViewerApp};
use patina_core::project::{NewSlide, ProjectStore};
use patina_core::{GroupRole, PermissionLevel};
use patina_remote::{ConnectOptions, ServerStore};
use patina_server::{Config, Server, auth};
use serde_json::{Value, json};

const PASSWORD: &str = "a good password";
const DATE: &str = "field:tiff/ifd[0]/tag 270/aperio/Date";
const LABEL: &str = "image:label";

fn harness(config: &std::path::Path) -> Harness<'static, ViewerApp> {
    let options = StartOptions {
        config_dir: Some(config.to_path_buf()),
        ..Default::default()
    };
    Harness::builder()
        .with_size(egui::vec2(1280.0, 900.0))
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

fn person(h: &mut Harness<'_, ViewerApp>, id: &str, args: Value) -> Value {
    h.state_mut()
        .invoke(id, &args, Source::User)
        .unwrap_or_else(|e| panic!("{id}: {e}"))
}

fn phi_report() -> Value {
    json!({
        "schema": 1, "status": "flagged", "checked_at": "2026-12-14T10:00:00Z",
        "findings": [
            {"location": "tiff/ifd[0]/tag 270/aperio/Date", "kind": "date", "severity": "high", "excerpt": "12/0*/2*"},
            {"location": "image/label/text[0]", "kind": "label-text", "severity": "medium", "excerpt": "J. S****"}
        ],
        "regions": []
    })
}

/// Sign in to the server and return this person's item for case C-1.
fn sign_in(h: &mut Harness<'_, ViewerApp>, url: &str, login: &str) {
    settle(h);
    run(
        h,
        "server.sign-in",
        json!({ "url": url, "login": login, "password": PASSWORD }),
    );
    settle(h);
}

fn my_item(h: &mut Harness<'_, ViewerApp>) -> Value {
    let w = run(h, "work.list", json!({ "refresh": true }));
    settle(h);
    w["servers"][0]["work"]["items"]
        .as_array()
        .and_then(|a| a.iter().find(|i| i["case"] == "C-1"))
        .cloned()
        .unwrap_or_else(|| panic!("no C-1 item: {w}"))
}

#[test]
fn a_second_reviewer_sends_back_then_confirms() {
    // The server: alice and bob in group lab; alice's project holds one
    // case with one slide the PHI check flagged.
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
    let g = patina_server::wait(
        server
            .db
            .create_group("lab", "", PermissionLevel::ReadAnnotate),
    )
    .unwrap();
    for login in ["alice", "bob"] {
        let u =
            patina_server::wait(server.db.create_user(login, login, Some(&hash), false)).unwrap();
        patina_server::wait(server.db.set_member(g.id, u.id, GroupRole::Member)).unwrap();
    }
    let bg = patina_server::spawn(server).unwrap();
    let url = bg.url.clone();
    let owner = ServerStore::login(&url, "alice", PASSWORD, &ConnectOptions::default()).unwrap();
    let p = owner.create_project("Biopsies", "", Some("lab")).unwrap();
    let project = p.info.id.clone();
    let slide = pollster::block_on(owner.add_slide(
        &project,
        NewSlide {
            name: "Demo slide".into(),
            uri: "patina:demo".into(),
            ..Default::default()
        },
    ))
    .unwrap();
    let one = std::slice::from_ref(&slide);
    pollster::block_on(owner.set_metadata(
        &project,
        one,
        "user",
        &[("Case".to_owned(), "C-1".to_owned())],
    ))
    .unwrap();
    pollster::block_on(owner.set_metadata(
        &project,
        one,
        "phi",
        &[
            ("PHI check".to_owned(), "flagged".to_owned()),
            ("PHI findings".to_owned(), "2".to_owned()),
            ("PHI report".to_owned(), phi_report().to_string()),
        ],
    ))
    .unwrap();
    // Every signed-off slide gets a second check; alice reviews C-1.
    let w = owner
        .create_workflow(
            &project,
            json!({"name": "PHI review", "reviewers": ["alice", "bob"], "second_check": 1}),
        )
        .unwrap();
    let wid = w["id"].as_str().unwrap().to_owned();
    owner
        .assign_cases(&project, &wid, &["C-1".to_owned()], Some("alice"))
        .unwrap();

    let alice_cfg = tempfile::tempdir().unwrap();
    let bob_cfg = tempfile::tempdir().unwrap();
    let mut alice = harness(alice_cfg.path());
    let mut bob = harness(bob_cfg.path());
    sign_in(&mut alice, &url, "alice");
    sign_in(&mut bob, &url, "bob");

    // bob has nothing to check until alice signs off.
    let w = run(&mut bob, "work.list", json!({ "refresh": true }));
    assert!(
        !w.to_string().contains("\"C-1\""),
        "bob sees C-1 early: {w}"
    );

    // alice answers and clicks Sign off.
    let item = my_item(&mut alice);
    assert_eq!(item["stage"], "review", "{item}");
    person(
        &mut alice,
        "work.open",
        json!({ "server": url, "project": project, "slide": slide }),
    );
    settle(&mut alice);
    for key in [DATE, LABEL] {
        person(
            &mut alice,
            "review.answer",
            json!({"key": key, "answer": "keep"}),
        );
    }
    settle(&mut alice);
    // The questions scroll by themselves: Sign off is whole and in sight.
    let button = alice.get_by_label("Sign off").rect();
    assert!(button.bottom() < 885.0, "{button}");
    alice.get_by_label("Sign off").click();
    settle(&mut alice);
    let sheet = run(&mut alice, "review.sheet", json!({}));
    assert!(!sheet["signed_off"].is_null(), "{sheet}");
    // The signer gets no second-check buttons on their own slide.
    assert!(alice.query_by_label("Confirm sign-off").is_none());

    // bob's My work now asks him to check it; Check opens the slide.
    let item = my_item(&mut bob);
    assert_eq!(item["role"], "second_check", "{item}");
    assert_eq!(item["stage"], "second_check", "{item}");
    assert!(bob.query_by_label("Second check for alice").is_some());
    bob.get_by_label("Check").click();
    settle(&mut bob);
    let st = bob.state().state_json();
    assert_eq!(st["project"]["open_slide"], slide.as_str(), "{st}");

    // Send back is held until there is a note saying why.
    assert!(bob.get_by_label("Send back").accesskit_node().is_disabled());
    bob.get_by_label("Note for the reviewer").click();
    bob.run_steps(2);
    bob.get_by_label("Note for the reviewer")
        .type_text("The label has a name on it: strip it");
    bob.run_steps(2);
    bob.get_by_label("Send back").click();
    settle(&mut bob);
    assert!(bob.query_by_label("Sent back for changes").is_some());
    let phi = owner.phi_states(&project).unwrap();
    assert!(phi.to_string().contains("flagged"), "{phi}");

    // alice sees it sent back, with bob's note, and signs off again.
    let item = my_item(&mut alice);
    assert_eq!(item["stage"], "sent_back", "{item}");
    person(
        &mut alice,
        "work.open",
        json!({ "server": url, "project": project, "slide": slide }),
    );
    settle(&mut alice);
    assert!(alice.query_by_label("Sent back for changes").is_some());
    assert!(
        alice
            .query_by_label_contains("The label has a name on it")
            .is_some()
    );
    person(
        &mut alice,
        "review.answer",
        json!({"key": LABEL, "answer": "drop"}),
    );
    settle(&mut alice);
    alice.get_by_label("Sign off").click();
    settle(&mut alice);

    // bob confirms from the start screen; the case is done for both.
    run(&mut bob, "project.close", json!({}));
    let item = my_item(&mut bob);
    assert_eq!(item["stage"], "second_check", "{item}");
    bob.get_by_label("Check").click();
    settle(&mut bob);
    bob.get_by_label("Confirm sign-off").click();
    settle(&mut bob);
    assert!(bob.query_by_label("Second check: confirmed").is_some());
    let w = run(&mut bob, "work.list", json!({ "refresh": true }));
    assert!(
        !w.to_string()
            .contains("\"role\":\"second_check\",\"stage\":\"second_check\""),
        "{w}"
    );
    let item = my_item(&mut alice);
    assert_eq!(item["stage"], "signed_off", "{item}");
    assert_eq!(item["done"], 1, "{item}");

    // #1113: anyone who may sign off may withdraw one: bob takes alice's
    // back, confirmed as it is, and the case waits for alice again.
    bob.get_by_label("Withdraw sign-off…").click();
    settle(&mut bob);
    bob.get_by_label("Reason").click();
    bob.run_steps(2);
    bob.get_by_label("Reason")
        .type_text("Meant for another slide");
    bob.run_steps(2);
    bob.get_by_label("Withdraw sign-off").click();
    settle(&mut bob);
    assert!(bob.query_by_label("Sign-off withdrawn").is_some());
    let phi = owner.phi_states(&project).unwrap();
    assert!(phi.to_string().contains("flagged"), "{phi}");
    let item = my_item(&mut alice);
    assert_eq!(item["stage"], "review", "{item}");
    person(
        &mut alice,
        "work.open",
        json!({ "server": url, "project": project, "slide": slide }),
    );
    settle(&mut alice);
    let told = "confirmed by bob";
    assert!(alice.query_by_label_contains(told).is_some());
    person(&mut alice, "review.sign-off", json!({}));
    settle(&mut alice);
    run(&mut bob, "project.close", json!({}));
    my_item(&mut bob);
    bob.get_by_label("Check").click();
    settle(&mut bob);
    person(
        &mut bob,
        "review.second-check",
        json!({"verdict": "confirm"}),
    );
    settle(&mut bob);

    // alice's copy with something blacked out is bob's to check, in the
    // original's case; alice is told so and gets no buttons.
    let copy = pollster::block_on(owner.add_slide(
        &project,
        NewSlide {
            name: "deid-abc.ome.tif".into(),
            uri: "patina:synthetic?size=4096x4096".into(),
            ..Default::default()
        },
    ))
    .unwrap();
    let set = |id: &String, source: &str, pairs: &[(&str, &str)]| {
        let pairs: Vec<(String, String)> = pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        // In the server's own file: over its API only the review writes these.
        let file = std::fs::read_dir(data.path().join("projects")).unwrap();
        let file = file
            .map(|f| f.unwrap().path())
            .find(|f| f.extension().is_some_and(|x| x == "patina"))
            .unwrap();
        let store = patina_project::LocalStore::open(file, "alice").unwrap();
        pollster::block_on(store.set_metadata(&project, std::slice::from_ref(id), source, &pairs))
            .unwrap();
    };
    let clean = json!({"schema": 1, "status": "no_findings", "checked_at": "2026-12-14T10:00:00Z", "findings": [
        {"location": "tiff/ifd[0]/tag 270/aperio/Date", "kind": "date", "severity": "high", "excerpt": "12/0*/2*"}
    ], "regions": []}).to_string();
    set(
        &copy,
        "phi",
        &[("PHI check", "no_findings"), ("PHI report", &clean)],
    );
    set(
        &copy,
        "review",
        &[
            ("review.outcome", "deidentified"),
            ("review.by", "alice"),
            ("review.copy_profile", "patina-basic-1"),
            ("review.copy_blackouts", "2"),
        ],
    );
    set(&slide, "review", &[("review.copy_slide", &copy)]);
    person(
        &mut alice,
        "work.open",
        json!({ "server": url, "project": project, "slide": copy }),
    );
    settle(&mut alice);
    let waits = "Needs a second check before it is shared";
    assert!(alice.query_by_label(waits).is_some());
    assert!(alice.query_by_label("Confirm sign-off").is_none());
    run(&mut bob, "project.close", json!({}));
    let item = my_item(&mut bob);
    assert_eq!(item["role"], "second_check", "{item}");
    bob.get_by_label("Check").click();
    settle(&mut bob);
    let st = bob.state().state_json();
    assert_eq!(st["project"]["open_slide"], copy.as_str(), "{st}");
    assert!(bob.query_by_label(waits).is_some());
    if let Some(out) = std::env::var_os("PATINA_SCREENSHOT_DIR") {
        let out = std::path::PathBuf::from(out);
        std::fs::create_dir_all(&out).unwrap();
        bob.render()
            .unwrap()
            .save(out.join("copy-check.png"))
            .unwrap();
    }
    // #773: not before the copy's own question has an answer.
    let left = "Before you can confirm: 1 question still needs an answer.";
    assert!(bob.query_by_label(left).is_some());
    let confirm = bob.get_by_label("Confirm sign-off");
    assert!(confirm.accesskit_node().is_disabled());
    person(
        &mut bob,
        "review.answer",
        json!({"key": DATE, "answer": "keep"}),
    );
    settle(&mut bob);
    assert!(bob.query_by_label(left).is_none());
    bob.get_by_label("Confirm sign-off").click();
    settle(&mut bob);
    assert!(bob.query_by_label(waits).is_none());
    let checked = pollster::block_on(owner.get_slide(&project, &copy)).unwrap();
    assert!(!patina_core::review_sheet::blackouts_unchecked(&checked));

    // alice owns the project: Progress… shows the case done, who checked
    // it, and each reviewer's share.
    run(&mut alice, "project.close", json!({}));
    settle(&mut alice);
    alice.get_by_label("Progress…").click();
    settle(&mut alice);
    assert!(alice.query_by_label("Review progress: Biopsies").is_some());
    assert!(alice.query_by_label("second check: every slide").is_some());
    assert!(alice.query_by_label("2 / 2").is_some());
    // The run's steps, from the PHI review template.
    assert!(alice.query_by_label("Steps (phi-review@1)").is_some());
    assert!(alice.query_by_label("De-identified copy").is_some());
    assert!(alice.query_all_by_label("Signed off").count() >= 2);
    if let Some(out) = std::env::var_os("PATINA_SCREENSHOT_DIR") {
        let out = std::path::PathBuf::from(out);
        std::fs::create_dir_all(&out).unwrap();
        alice
            .render()
            .unwrap()
            .save(out.join("review-progress.png"))
            .unwrap();
    }
    alice.get_by_label("Close").click();
    settle(&mut alice);
    assert!(alice.query_by_label("Review progress: Biopsies").is_none());

    // With writing to black out, the sheet names the case's other images.
    let roi = pollster::block_on(owner.add_slide(
        &project,
        NewSlide {
            name: "Demo region".into(),
            uri: "patina:synthetic?size=2048x2048".into(),
            ..Default::default()
        },
    ))
    .unwrap();
    set(&roi, "user", &[("Case", "C-1")]);
    person(
        &mut alice,
        "work.open",
        json!({ "server": url, "project": project, "slide": slide }),
    );
    settle(&mut alice);
    let warning = "Check this case's other images";
    assert!(alice.query_by_label(warning).is_none());
    run(
        &mut alice,
        "objects.add-class",
        json!({ "name": "Redact", "color": "#000000" }),
    );
    run(
        &mut alice,
        "objects.add",
        json!({ "rectangle": [100, 100, 400, 200], "class": "Redact" }),
    );
    settle(&mut alice);
    assert!(alice.query_by_label(warning).is_some());
    assert!(
        alice
            .query_by_label_contains("same writing: Demo region.")
            .is_some()
    );
}
