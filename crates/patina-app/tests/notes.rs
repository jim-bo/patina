//! Agent notes (Phase 15, N1) in the real app: an agent posts notes on a
//! project slide, the Notes panel opens with them and pins appear on the
//! slide, a person accepts a finding and answers a question, the agent
//! reads the answers back, and everything survives reopening the slide.
//! See `docs/notes.md`.

use crate::common;

use std::path::Path;

use egui_kittest::kittest::Queryable;
use egui_kittest::{Harness, SnapshotOptions};
use patina_app::{AutomationCmd as Cmd, Source, StartOptions, ViewerApp};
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

/// Send one MCP tool call through the automation queue, as patina-desktop
/// and the viewer relay do, and step the window until it is answered.
fn call(
    h: &mut Harness<'_, ViewerApp>,
    tx: &patina_app::AgentSender,
    tool: &str,
    args: Value,
    mut meanwhile: impl FnMut(&mut Harness<'_, ViewerApp>, usize),
) -> Value {
    let cmd = patina_app::mcp::to_cmd(tool, &args, &[]).unwrap_or_else(|_| {
        patina_app::AutomationCmd::Run(tool.replacen('_', ".", 1), args.clone())
    });
    let (rtx, rrx) = std::sync::mpsc::channel();
    tx.send((cmd, Some(rtx.into()))).unwrap();
    for i in 0..3000 {
        h.step();
        if let Ok(r) = rrx.try_recv() {
            return serde_json::from_str(&r).unwrap_or(Value::String(r));
        }
        meanwhile(h, i);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    panic!("{tool} never answered");
}

/// Step 3: the agent asks and waits for the answer, waits for the person,
/// is paused (its calls wait) and stopped (refused), and with Follow off
/// its view changes no longer move the person's view.
#[test]
fn an_agent_asks_waits_and_can_be_paused_or_stopped() {
    let mut h = harness(StartOptions::default());
    settle(&mut h);
    let tx = h.state_mut().agent_channel();
    agent(&mut h, "file.demo", json!({}));
    settle(&mut h);
    agent(
        &mut h,
        "notes.start",
        json!({ "title": "Node screen", "agent": "Claude Code" }),
    );

    // notes_ask posts the question and waits; the person answers.
    let mut question = None;
    let asked = call(
        &mut h,
        &tx,
        "notes_ask",
        json!({ "text": "Tumour or reactive?", "options": ["Tumour", "Reactive"], "anchor": {"point": [500, 500]}, "timeout": 30 }),
        |h, i| {
            if i == 20 {
                let list = person(h, "notes.list", json!({ "kind": "question" }));
                let id = list["notes"][0]["id"].as_str().unwrap().to_owned();
                person(
                    h,
                    "notes.post",
                    json!({ "kind": "reply", "reply_to": id, "text": "Reactive" }),
                );
                question = Some(id);
            }
        },
    );
    assert!(asked.to_string().contains("Reactive"), "{asked}");
    let asked = if asked["ok"] == true {
        asked["result"].clone()
    } else {
        asked
    };
    assert_eq!(asked["answer"], "Reactive", "{asked}");
    assert_eq!(asked["id"].as_str(), question.as_deref(), "{asked}");
    // Unanswered: it comes back after the timeout with no answer.
    let r = call(
        &mut h,
        &tx,
        "notes_ask",
        json!({ "text": "Anything else?", "timeout": 0.2 }),
        |_, _| {},
    );
    assert!(r.to_string().contains("\"answer\":null"), "{r}");

    // notes_wait returns when the person does something.
    let since = agent(&mut h, "notes.list", json!({}))["rev"]
        .as_u64()
        .unwrap();
    let waited = call(
        &mut h,
        &tx,
        "notes_wait",
        json!({ "since": since, "timeout": 30 }),
        |h, i| {
            if i == 20 {
                person(
                    h,
                    "notes.post",
                    json!({ "text": "Please look at the upper pole too" }),
                );
            }
        },
    );
    assert!(waited.to_string().contains("upper pole"), "{waited}");
    let quiet = call(
        &mut h,
        &tx,
        "notes_wait",
        json!({ "timeout": 0.2 }),
        |_, _| {},
    );
    assert!(quiet.to_string().contains("timed_out"), "{quiet}");

    // Paused: the agent's next call waits until the person resumes.
    person(&mut h, "notes.control", json!({ "state": "pause" }));
    let mut resumed_at = None;
    let r = call(
        &mut h,
        &tx,
        "view_set",
        json!({ "region": [0, 0, 2000, 1500] }),
        |h, i| {
            if i == 40 {
                resumed_at = Some(i);
                person(h, "notes.control", json!({ "state": "resume" }));
            }
        },
    );
    assert!(
        resumed_at.is_some(),
        "the call ran before the person resumed: {r}"
    );
    assert!(!r.to_string().contains("paused"), "{r}");
    // While paused, a direct call is refused and says why; notes_list still runs.
    person(&mut h, "notes.control", json!({ "state": "pause" }));
    let why = agent_err(&mut h, "notes.post", json!({ "text": "x" }));
    assert!(why.contains("paused"), "{why}");
    agent(&mut h, "notes.list", json!({}));
    // Stopped: refused at once, until resumed.
    person(&mut h, "notes.control", json!({ "state": "stop" }));
    let r = call(&mut h, &tx, "state_get", json!({}), |_, _| {});
    assert!(
        !r.to_string().contains("stopped your session"),
        "state_get still runs: {r}"
    );
    let r = call(
        &mut h,
        &tx,
        "view_set",
        json!({ "region": [0, 0, 2000, 1500] }),
        |_, _| {},
    );
    assert!(r.to_string().contains("stopped your session"), "{r}");
    let why = agent_err(&mut h, "notes.start", json!({ "title": "Sneaking back" }));
    assert!(why.contains("stopped"), "{why}");
    // A stopped agent can't resume itself.
    let why = agent_err(&mut h, "notes.control", json!({ "state": "resume" }));
    assert!(why.contains("stopped"), "{why}");
    person(&mut h, "notes.control", json!({ "state": "resume" }));
    // Nor can a running one pause or resume: only a person controls it.
    let why = agent_err(&mut h, "notes.control", json!({ "state": "pause" }));
    assert!(why.contains("only a person"), "{why}");

    // Follow off: the agent's view change leaves the person's view alone.
    let view = |h: &Harness<'_, ViewerApp>| {
        let s = h.state().state_json();
        (s["center"].clone(), s["zoom"].clone())
    };
    let before = view(&h);
    person(&mut h, "notes.follow", json!({ "on": false }));
    let r = agent(
        &mut h,
        "view.set",
        json!({ "region": [100, 100, 600, 500] }),
    );
    assert_eq!(r["moved"], false, "{r}");
    settle(&mut h);
    assert_eq!(view(&h), before);
    // ...and it is on the trail.
    let t = person(&mut h, "notes.trail", json!({ "on": true }));
    assert!(t["regions"].as_u64().unwrap() >= 1, "{t}");
    person(&mut h, "notes.panel", json!({ "open": true }));
    settle(&mut h);
    let _ = h.query_by_label("Follow").expect("Follow checkbox");
    // The agent's "looking here" box fades after ten seconds, and how many
    // steps have passed by now depends on the machine. Twelve seconds of
    // steps leaves only the trail on every machine.
    h.run_steps(48);
    snapshot(&mut h, "notes_controls");
}

/// Phase 15, N5: a person amends a finding in their own words, makes an
/// annotation of another, and the slide list counts what still waits; the
/// notes go out as a report and as GeoJSON, and come back on another slide.
#[test]
fn people_amend_promote_and_export_agent_findings() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir
        .path()
        .join("review.patina")
        .to_string_lossy()
        .into_owned();
    let mut h = harness(StartOptions::default());
    settle(&mut h);
    agent(
        &mut h,
        "project.new",
        json!({ "path": path, "name": "Review" }),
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
    agent(&mut h, "project.open-slide", json!({ "slide": ids[0] }));
    settle(&mut h);
    agent(
        &mut h,
        "notes.start",
        json!({ "title": "Screen", "agent": "Claude Code" }),
    );
    let post = |h: &mut Harness<'_, ViewerApp>, text: &str, region: [u32; 4]| {
        agent(
            h,
            "notes.post",
            json!({ "kind": "finding", "class": "Tumor", "text": text, "anchor": { "region": region } }),
        )["id"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let f1 = post(&mut h, "Atypical cluster", [1000, 1000, 3000, 2500]);
    let f2 = post(&mut h, "Second focus", [5000, 4000, 6000, 5000]);
    agent(
        &mut h,
        "notes.post",
        json!({ "kind": "question", "text": "Tumour or reactive?" }),
    );

    // The slide list counts what waits, and filters on it.
    let waiting = agent(
        &mut h,
        "project.list-slides",
        json!({ "filter": { "notes_to_review": true } }),
    );
    let listed = waiting["slides"].as_array().unwrap();
    assert_eq!(listed.len(), 1, "{waiting}");
    assert_eq!(listed[0]["notes"]["proposed"], 2, "{waiting}");
    assert_eq!(listed[0]["notes"]["questions"], 1, "{waiting}");

    // Only a person reviews.
    let e = agent_err(
        &mut h,
        "notes.review",
        json!({ "id": f1, "decision": "amend", "text": "x" }),
    );
    assert!(e.contains("only a person"), "{e}");
    let amended = person(
        &mut h,
        "notes.review",
        json!({ "id": f1, "decision": "amend", "text": "Isolated tumour cells" }),
    );
    assert_eq!(amended["status"], "amended", "{amended}");
    assert_eq!(amended["text"], "Isolated tumour cells");
    assert_eq!(amended["review"]["original"]["text"], "Atypical cluster");

    // Make annotation: a rectangle where the finding is, with its class.
    let promoted = person(
        &mut h,
        "notes.review",
        json!({ "id": f2, "decision": "promote" }),
    );
    assert_eq!(promoted["status"], "promoted", "{promoted}");
    let ann = promoted["review"]["annotation"]
        .as_str()
        .unwrap()
        .to_owned();
    let objects = agent(&mut h, "objects.get", json!({ "ids": [ann] }));
    let made = objects["features"][0]["properties"].clone();
    assert_eq!(made["classification"]["name"], "Tumor", "{objects}");
    // The agent can no longer change a reviewed finding.
    let e = agent_err(
        &mut h,
        "notes.update",
        json!({ "id": f2, "text": "changed" }),
    );
    assert!(e.contains("frozen"), "{e}");
    settle(&mut h);
    snapshot(&mut h, "notes_reviewed");

    let waiting = agent(&mut h, "project.list-slides", json!({}));
    assert_eq!(waiting["slides"][0]["notes"]["proposed"], 0, "{waiting}");

    // Report and GeoJSON.
    let report = agent(&mut h, "notes.report", json!({}))["markdown"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(report.contains("amended by"), "{report}");
    assert!(report.contains("> Atypical cluster"), "{report}");
    assert!(report.contains("Tumour or reactive?"), "{report}");
    let md = dir.path().join("notes.md").to_string_lossy().into_owned();
    let gj = dir
        .path()
        .join("notes.geojson")
        .to_string_lossy()
        .into_owned();
    person(&mut h, "file.export-notes", json!({ "path": md }));
    let out = person(&mut h, "file.export-notes", json!({ "path": gj }));
    assert_eq!(out["format"], "geojson", "{out}");
    assert!(
        std::fs::read_to_string(&md)
            .unwrap()
            .starts_with("# Agent notes")
    );

    agent(&mut h, "project.open-slide", json!({ "slide": ids[1] }));
    settle(&mut h);
    let e = agent_err(&mut h, "file.import-notes", json!({ "path": gj }));
    assert!(e.contains("only a person"), "{e}");
    let back = person(&mut h, "file.import-notes", json!({ "path": gj }));
    assert_eq!(back["added"], 3, "{back}");
    let again = person(&mut h, "file.import-notes", json!({ "path": gj }));
    assert_eq!(again["added"], 0, "{again}");
    let list = agent(&mut h, "notes.list", json!({ "kind": "finding" }));
    assert_eq!(list["notes"][0]["status"], "amended", "{list}");
}

/// With Follow off no command an agent runs moves the person's screen
/// (rule AI-4). Every command runs here, so a new one that opens a slide or
/// goes somewhere fails until `notes::moves` lists it.
#[test]
fn follow_off_keeps_the_screen() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = harness(StartOptions {
        config_dir: Some(dir.path().to_owned()),
        ..Default::default()
    });
    settle(&mut h);
    person(&mut h, "project.new", json!({ "name": "Mine" }));
    let paths = json!({ "paths": ["patina:demo", "patina:demo-multiplex"] });
    person(&mut h, "project.add-slides", paths);
    let slide = json!({ "slide": "Demo multiplex" });
    person(&mut h, "project.open-slide", slide);
    settle(&mut h);
    let all = json!({ "slides": ["Demo slide", "Demo multiplex"], "add": ["needs-review"] });
    person(&mut h, "project.tag", all);
    person(&mut h, "review.start", json!({}));
    person(
        &mut h,
        "project.open-slide",
        json!({ "slide": "Demo multiplex" }),
    );
    settle(&mut h);
    person(&mut h, "notes.follow", json!({ "on": false }));

    let screen = |h: &mut Harness<'_, ViewerApp>| {
        let s = h.state().state_json();
        let at = person(h, "go.where", json!({}));
        let panes = person(h, "compare.state", json!({}));
        let panes: Vec<_> = panes["panes"].as_array().unwrap().iter().collect();
        let panes: Vec<_> = panes.iter().map(|p| p["slide"].clone()).collect();
        json!([s["center"], s["zoom"], at["place"], at["mode"], panes])
    };
    // Something fitting for each argument a command needs.
    let fill = |name: &str, p: &Value| match name {
        "slide" => json!("Demo slide"),
        "slides" => json!(["Demo slide"]),
        "decision" => json!("clear"),
        "mode" if p["enum"].is_null() => json!("compare"),
        _ if p["enum"].is_array() => p["enum"][0].clone(),
        _ if p["type"] == "integer" || p["type"] == "number" => json!(1),
        _ if p["type"] == "boolean" => json!(true),
        _ => json!("x"),
    };
    let mut before = screen(&mut h);

    // A decision is kept, without going on to the next slide.
    let decide = json!({ "decision": "clear", "slide": "Demo multiplex" });
    let s = agent(&mut h, "review.decide", decide);
    assert_eq!(s["decided"], 1, "{s}");
    assert_eq!(screen(&mut h), before);

    let mut moved = Vec::new();
    for c in h.state().registry_snapshot() {
        let id = c["id"].as_str().unwrap();
        // These reach out over the network or start long work.
        let away = [
            "analysis.",
            "catalog.",
            "classify.",
            "phi.",
            "qc.",
            "server.",
        ];
        if away.iter().any(|a| id.starts_with(a)) {
            continue;
        }
        let mut args = json!({});
        for name in c["params"]["required"].as_array().into_iter().flatten() {
            let name = name.as_str().unwrap();
            args[name] = fill(name, &c["params"]["properties"][name]);
        }
        let _ = h.state_mut().invoke(id, &args, Source::Agent);
        let now = screen(&mut h);
        if now != before {
            moved.push(format!("{id} {args}: {before} -> {now}"));
            before = now;
        }
    }
    assert!(moved.is_empty(), "add to notes::moves: {moved:#?}");
}

/// Send `cmd` as `call` does, without waiting for its reply.
fn send(tx: &patina_app::AgentSender, cmd: Cmd) -> std::sync::mpsc::Receiver<String> {
    let (rtx, rrx) = std::sync::mpsc::channel();
    tx.send((cmd, Some(rtx.into()))).unwrap();
    rrx
}

/// In the browser, what the person does on the page comes through the same
/// queue as the agent's calls. It must get past a call that waits for them:
/// a question, a paused agent's call, or the card that asks to move the
/// screen (#364).
#[test]
fn the_page_can_answer_while_an_agent_waits() {
    let mut h = harness(StartOptions {
        agents_ask: true,
        attended: true,
        shell: true,
        ..Default::default()
    });
    settle(&mut h);
    let tx = h.state_mut().agent_channel();
    let act = |id: &str, args: Value| Cmd::RunAsPerson(id.into(), args);
    let reply = |h: &mut Harness<'_, ViewerApp>, rx: &std::sync::mpsc::Receiver<String>| {
        for _ in 0..40 {
            h.step();
            if let Ok(r) = rx.try_recv() {
                return r;
            }
        }
        panic!("no reply: {}", h.state().state_json());
    };

    // The card, with no slide open.
    let open = send(&tx, Cmd::Run("file.demo".into(), json!({})));
    h.run_steps(5);
    assert!(open.try_recv().is_err(), "it must wait for the answer");
    let old = send(
        &tx,
        act("notes.let-move", json!({ "answer": "go", "ask": 99 })),
    );
    assert!(reply(&mut h, &old).contains("something else"));
    let go = send(&tx, act("notes.let-move", json!({ "answer": "go" })));
    reply(&mut h, &go);
    let opened = reply(&mut h, &open);
    assert!(opened.contains("\"ok\":true"), "{opened}");
    settle(&mut h);
    let e = agent_err(&mut h, "notes.let-move", json!({ "answer": "go" }));
    assert!(e.contains("only the person"), "{e}");

    // A question.
    let args = json!({ "title": "Screen", "agent": "Claude Code" });
    agent(&mut h, "notes.start", args);
    let ask = json!({ "text": "Tumour or reactive?", "timeout": 60 });
    let cmd = patina_app::mcp::to_cmd("notes_ask", &ask, &[])
        .ok()
        .unwrap();
    let asked = send(&tx, cmd);
    h.run_steps(5);
    let list = person(&mut h, "notes.list", json!({ "kind": "question" }));
    let id = &list["notes"][0]["id"];
    let answer = json!({ "kind": "reply", "reply_to": id, "text": "Reactive" });
    let posted = send(&tx, act("notes.post", answer));
    reply(&mut h, &posted);
    assert!(reply(&mut h, &asked).contains("Reactive"));

    // A paused agent's call, which the person's Resume lets through.
    let session = list["sessions"][0]["id"].clone();
    let control = |state: &str| json!({ "session": session, "state": state });
    person(&mut h, "notes.control", control("pause"));
    let held = send(&tx, Cmd::Run("view.fit".into(), json!({})));
    h.run_steps(5);
    assert!(held.try_recv().is_err(), "a paused agent's call must wait");
    let resume = send(&tx, act("notes.control", control("resume")));
    reply(&mut h, &resume);
    reply(&mut h, &held);
}

/// The card in the app's own window.
#[test]
fn the_card_that_asks_to_move_the_screen() {
    let mut h = harness(StartOptions {
        agents_ask: true,
        attended: true,
        ..Default::default()
    });
    settle(&mut h);
    person(&mut h, "file.demo", json!({}));
    settle(&mut h);
    let tx = h.state_mut().agent_channel();
    let open = send(&tx, Cmd::Run("file.demo-multiplex".into(), json!({})));
    h.run_steps(5);
    h.get_by_label("Go there");
    snapshot(&mut h, "agent_asks");
    h.get_by_label("Stay here").click();
    h.run_steps(5);
    assert!(open.try_recv().unwrap().contains("chose to stay"));
}

/// AI-6: a file is written only once the person said yes, and the answer
/// counts only for what the card said.
#[test]
fn an_agent_asks_before_it_writes_a_file() {
    let mut h = harness(StartOptions {
        attended: true,
        ..Default::default()
    });
    settle(&mut h);
    person(&mut h, "file.demo", json!({}));
    settle(&mut h);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("shapes.geojson");
    let tx = h.state_mut().agent_channel();
    let export_to = |p: &Path| Cmd::Run("file.export-annotations".into(), json!({ "path": p }));
    let export = || export_to(&path);

    let no = send(&tx, export_to(Path::new("/nowhere/study 4/shapes.geojson")));
    h.run_steps(5);
    snapshot(&mut h, "agent_asks_to_write_a_file");
    h.get_by_label("Don't write it").click();
    h.run_steps(5);
    let told = no.try_recv().unwrap();
    assert!(told.contains("\"done\":false"), "{told}");

    // Another program puts a file there while the card is up: the card
    // didn't say that it would be replaced.
    let stale = send(&tx, export());
    h.run_steps(5);
    std::fs::write(&path, "mine").unwrap();
    h.get_by_label("Write the file").click();
    h.run_steps(5);
    let told = stale.try_recv().unwrap();
    assert!(told.contains("changed while"), "{told}");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "mine");

    // Keep following is no answer to it.
    let yes = send(&tx, export());
    h.run_steps(5);
    h.get_by_label_contains("It replaces the file");
    let follow = json!({ "answer": "follow" });
    let e = h
        .state_mut()
        .invoke("notes.let-move", &follow, Source::User)
        .unwrap_err();
    assert!(e.contains("go or stay"), "{e}");
    h.get_by_label("Write the file").click();
    h.run_steps(5);
    let told = yes.try_recv().unwrap();
    assert!(told.contains("\"ok\":true"), "{told}");
    assert_ne!(std::fs::read_to_string(&path).unwrap(), "mine");
}

/// #809: a note or reply that is not sent yet is still there when the slide
/// is opened again, and only there.
#[test]
fn an_unsent_note_waits_on_its_slide() {
    let mut h = harness(StartOptions {
        config_dir: Some(tempfile::tempdir().unwrap().keep()),
        ..Default::default()
    });
    settle(&mut h);
    person(&mut h, "project.new", json!({ "name": "Notes" }));
    person(
        &mut h,
        "project.add-slides",
        json!({ "paths": ["patina:demo", "patina:demo-multiplex"] }),
    );
    let open = |h: &mut Harness<'_, ViewerApp>, slide: &str| {
        person(h, "project.open-slide", json!({ "slide": slide }));
        settle(h);
        person(h, "notes.panel", json!({ "open": true }));
        h.run_steps(3);
    };
    let text = |h: &Harness<'_, ViewerApp>, label: &str| {
        h.query_by_label(label)
            .map(|n| n.value().unwrap_or_default())
    };
    let write = |h: &mut Harness<'_, ViewerApp>, label: &str, words: &str| {
        h.get_by_label(label).focus();
        h.run_steps(2);
        h.get_by_label(label).type_text(words);
        h.run_steps(2);
    };
    open(&mut h, "Demo slide");
    write(&mut h, "Write a note", "First");
    h.get_by_label("Add note").click();
    h.run_steps(4);
    assert_eq!(text(&h, "Write a note").as_deref(), Some(""));
    h.get_by_label("Reply").click();
    h.run_steps(2);
    write(&mut h, "Write a reply", "Half a reply");

    open(&mut h, "Demo multiplex");
    assert_eq!(text(&h, "Write a reply"), None);
    write(&mut h, "Write a note", "Half a note");

    open(&mut h, "Demo slide");
    assert_eq!(text(&h, "Write a reply").as_deref(), Some("Half a reply"));
    let listed = person(&mut h, "notes.list", json!({}));
    assert_eq!(listed["notes"].as_array().unwrap().len(), 1, "{listed}");

    open(&mut h, "Demo multiplex");
    assert_eq!(text(&h, "Write a note").as_deref(), Some("Half a note"));
    // Sent, it is gone from the box for good.
    h.get_by_label("Add note").click();
    h.run_steps(4);
    open(&mut h, "Demo slide");
    open(&mut h, "Demo multiplex");
    assert_eq!(text(&h, "Write a note").as_deref(), Some(""));
}

/// A point has no size to fit: Show leaves the tissue around it in view.
#[test]
fn showing_a_point_keeps_the_tissue_around_it_in_view() {
    let mut h = harness(StartOptions::default());
    h.state_mut().automate(Cmd::Demo);
    settle(&mut h);
    let post = json!({ "kind": "observation", "text": "Necrosis?",
                       "anchor": { "point": [20_000, 15_000] } });
    agent(&mut h, "notes.post", post);
    person(&mut h, "notes.panel", json!({ "open": true }));
    h.run_steps(4);
    h.get_by_label("Show Point").click();
    settle(&mut h);
    let s = h.state().state_json();
    let r: Vec<f64> = serde_json::from_value(s["visible_rect"].clone()).unwrap();
    // The demo slide has 0.25 µm a pixel.
    let um = (r[3] - r[1]) * 0.25;
    assert!((100.0..1000.0).contains(&um), "{um} µm of tissue in view");
    assert!(r[0] < 20_000.0 && r[2] > 20_000.0, "{r:?}");
}

/// #1004: a note says how long ago it was made, not its time in UTC.
#[test]
fn a_note_written_now_says_so() {
    let mut h = harness(StartOptions::default());
    settle(&mut h);
    h.state_mut().automate(Cmd::Demo);
    settle(&mut h);
    let note = json!({
        "kind": "observation", "text": "Is this necrosis?", "anchor": { "point": [20000, 15000] }
    });
    person(&mut h, "notes.post", note);
    person(&mut h, "notes.panel", json!({ "open": true }));
    settle(&mut h);
    assert!(h.query_by_label_contains("just now").is_some());
}
