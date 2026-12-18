//! Agent notes (Phase 15, N1) in the real app: an agent posts notes on a
//! project slide, the Notes panel opens with them and pins appear on the
//! slide, a person accepts a finding and answers a question, the agent
//! reads the answers back, and everything survives reopening the slide.
//! See `docs/notes.md`.

mod common;

use egui_kittest::kittest::Queryable;
use egui_kittest::{Harness, SnapshotOptions};
use patina_app::{Source, StartOptions, ViewerApp};
use serde_json::{Value, json};

const SIZE: egui::Vec2 = egui::vec2(1280.0, 800.0);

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

fn snapshot(h: &mut Harness<'_, ViewerApp>, name: &str) {
    if cfg!(target_os = "linux") && std::env::var_os("PATINA_SKIP_SNAPSHOTS").is_none() {
        let opts = SnapshotOptions::new()
            .threshold(2.0)
            .max_failed_pixels((SIZE.x * SIZE.y * 0.002) as usize);
        h.snapshot_options(name, &opts);
    } else {
        let _ = h.render();
    }
}

fn agent(h: &mut Harness<'_, ViewerApp>, id: &str, args: Value) -> Value {
    h.state_mut()
        .invoke(id, &args, Source::Agent)
        .unwrap_or_else(|e| panic!("{id}: {e}"))
}

fn agent_err(h: &mut Harness<'_, ViewerApp>, id: &str, args: Value) -> String {
    h.state_mut()
        .invoke(id, &args, Source::Agent)
        .expect_err(id)
}

fn person(h: &mut Harness<'_, ViewerApp>, id: &str, args: Value) -> Value {
    h.state_mut()
        .invoke(id, &args, Source::User)
        .unwrap_or_else(|e| panic!("{id}: {e}"))
}

#[test]
fn agent_notes_show_live_and_survive_reopening() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir
        .path()
        .join("notes.patina")
        .to_string_lossy()
        .into_owned();
    let mut h = harness(StartOptions::default());
    settle(&mut h);
    agent(
        &mut h,
        "project.new",
        json!({ "path": path, "name": "Notes" }),
    );
    agent(
        &mut h,
        "project.add-slides",
        json!({ "paths": ["patina:demo", "patina:demo-multiplex"] }),
    );
    let slides = agent(&mut h, "project.list-slides", json!({}));
    let ids: Vec<String> = slides["slides"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["id"].as_str().unwrap().to_owned())
        .collect();
    let (id, other) = (ids[0].clone(), ids[1].clone());
    agent(&mut h, "project.open-slide", json!({ "slide": id }));
    settle(&mut h);
    let annotation = agent(
        &mut h,
        "objects.add",
        json!({ "rectangle": [9000, 6000, 3000, 2000], "class": "Tumor" }),
    )["id"]
        .as_str()
        .map(str::to_owned);

    // The Notes panel opens for the agent's first note.
    let s = agent(
        &mut h,
        "notes.start",
        json!({ "title": "Metastasis screen", "goal": "Is there tumour?", "agent": "Claude Code" }),
    );
    assert_eq!(s["agent"], "Claude Code");
    let session = s["session"].as_str().unwrap().to_owned();
    agent(
        &mut h,
        "notes.post",
        json!({ "kind": "narration", "text": "Scanning the capsule at low power.", "anchor": "view" }),
    );
    let f = agent(
        &mut h,
        "notes.post",
        json!({
            "kind": "finding", "class": "Tumor", "confidence": "medium",
            "text": "Cohesive cluster of large atypical cells, about 0.6 mm.",
            "anchor": { "region": [2000, 2000, 6000, 5000] }
        }),
    );
    assert_eq!(f["pin"], 1, "{f}");
    let finding = f["id"].as_str().unwrap().to_owned();
    let q = agent(
        &mut h,
        "notes.post",
        json!({
            "kind": "question", "text": "Is this region tumour or reactive?",
            "options": ["Tumour", "Reactive"], "anchor": "selection"
        }),
    );
    assert_eq!(q["pin"], 2, "{q}");
    let question = q["id"].as_str().unwrap().to_owned();
    if let Some(a) = &annotation {
        let listed = agent(&mut h, "notes.list", json!({ "kind": "question" }));
        assert_eq!(
            listed["notes"][0]["anchor"]["ids"][0],
            a.as_str(),
            "{listed}"
        );
    }
    // An agent looking somewhere moves the focus box, not just its notes.
    agent(
        &mut h,
        "notes.focus",
        json!({ "region": [12000, 8000, 16000, 11000], "label": "lower pole" }),
    );
    settle(&mut h);
    assert!(
        h.query_by_label("Metastasis screen").is_some(),
        "the Notes panel opened"
    );
    assert!(h.query_by_label("Accept").is_some());
    snapshot(&mut h, "notes_panel");

    // Agents can't review, and can't break the rules.
    assert!(
        agent_err(
            &mut h,
            "notes.review",
            json!({ "id": finding, "decision": "accept" })
        )
        .contains("only a person")
    );
    assert!(
        agent_err(
            &mut h,
            "notes.post",
            json!({ "text": "x", "kind": "guess" })
        )
        .contains("unknown kind")
    );
    assert!(
        agent_err(
            &mut h,
            "notes.post",
            json!({ "text": "x", "anchor": { "region": [1, 2] } })
        )
        .contains("anchor")
    );

    // The person accepts the finding and answers the question, by clicks.
    h.get_by_label("Accept").click();
    settle(&mut h);
    h.get_by_label("Reactive").click();
    settle(&mut h);
    assert!(
        agent_err(
            &mut h,
            "notes.update",
            json!({ "id": finding, "text": "changed" })
        )
        .contains("frozen")
    );
    let accepted = agent(&mut h, "notes.list", json!({ "status": "accepted" }));
    assert_eq!(accepted["count"], 1, "{accepted}");
    let replies = agent(&mut h, "notes.list", json!({ "kind": "reply" }));
    assert_eq!(replies["notes"][0]["text"], "Reactive", "{replies}");
    assert_eq!(replies["notes"][0]["reply_to"], question.as_str());
    assert_eq!(replies["notes"][0]["by_person"], true);
    assert_eq!(accepted["open_questions"], 0);

    let end = agent(
        &mut h,
        "notes.end",
        json!({ "summary": "One suspicious focus; the rest looked clear." }),
    );
    assert_eq!(end["session"], session.as_str());
    assert!(
        agent_err(
            &mut h,
            "notes.post",
            json!({ "text": "late", "session": session })
        )
        .contains("ended")
    );

    // Open another slide (no notes there), then this one again: the notes
    // come back from the project.
    agent(&mut h, "project.open-slide", json!({ "slide": other }));
    settle(&mut h);
    assert_eq!(agent(&mut h, "notes.list", json!({}))["count"], 0);
    agent(&mut h, "project.open-slide", json!({ "slide": id }));
    settle(&mut h);
    let all = agent(&mut h, "notes.list", json!({}));
    assert_eq!(all["saved"], true, "{all}");
    assert_eq!(all["count"], 5, "{all}");
    assert_eq!(all["sessions"][0]["status"], "done");
    assert_eq!(all["proposed_findings"], 0);

    // A person can take a review back.
    person(
        &mut h,
        "notes.review",
        json!({ "id": finding, "decision": "clear" }),
    );
    let back = agent(&mut h, "notes.list", json!({ "status": "proposed" }));
    assert_eq!(back["count"], 1);
}

#[test]
fn notes_outside_a_project_are_kept_for_the_session() {
    let mut h = harness(StartOptions::default());
    settle(&mut h);
    agent(&mut h, "file.demo", json!({}));
    settle(&mut h);
    let p = agent(
        &mut h,
        "notes.post",
        json!({ "text": "Looks like lymph node." }),
    );
    assert!(p["not_saved"].as_str().is_some(), "{p}");
    // An agent's view change moves its focus box.
    agent(&mut h, "view.set", json!({ "region": [0, 0, 4000, 3000] }));
    let listed = agent(&mut h, "notes.list", json!({}));
    assert_eq!(listed["saved"], false);
    assert_eq!(listed["sessions"][0]["agent"], "agent");
}
