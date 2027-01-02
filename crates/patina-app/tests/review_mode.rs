//! Review mode, clicked through: entering it from My work, the case bar
//! with every case and the open one, moving on after a sign-off (and
//! staying when that is off), switching cases from the bar across
//! projects, next and previous case, the summary at the end, and leaving
//! back to a refreshed My work. Then the same on a server, with a second
//! checker. See `docs/review-mode.md`.

use crate::common;

use std::collections::HashMap;
use std::sync::Arc;

use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use patina_app::{Source, StartOptions, ViewerApp};
use patina_core::project::{NewSlide, ProjectStore};
use patina_core::{GroupRole, PermissionLevel};
use patina_remote::{ConnectOptions, ServerStore};
use patina_server::{Config, Server, auth};
use serde_json::{Value, json};

const DATE: &str = "field:tiff/ifd[0]/tag 270/aperio/Date";
const LABEL: &str = "image:label";
const PASSWORD: &str = "a good password";

fn harness(config: &std::path::Path) -> Harness<'static, ViewerApp> {
    let options = StartOptions {
        config_dir: Some(config.to_path_buf()),
        ..Default::default()
    };
    Harness::builder()
        .with_size(egui::vec2(1280.0, 1300.0))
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

fn phi_pairs() -> Value {
    json!({"PHI check": "flagged", "PHI findings": "2", "PHI report": phi_report().to_string()})
}

fn position(h: &mut Harness<'_, ViewerApp>) -> Value {
    run(h, "work.position", json!({}))
}

fn open_slide(h: &Harness<'_, ViewerApp>) -> String {
    h.state().state_json()["project"]["open_slide"]
        .as_str()
        .unwrap_or_default()
        .to_owned()
}

fn shot(h: &mut Harness<'_, ViewerApp>, name: &str) {
    if let Some(out) = std::env::var_os("PATINA_SCREENSHOT_DIR") {
        let out = std::path::PathBuf::from(out);
        std::fs::create_dir_all(&out).unwrap();
        h.render().unwrap().save(out.join(name)).unwrap();
    }
}

/// Answer the open slide's sheet as a person: the date field `date`, the
/// label kept.
fn answer(h: &mut Harness<'_, ViewerApp>, date: &str) {
    person(h, "review.answer", json!({"key": DATE, "answer": date}));
    person(h, "review.answer", json!({"key": LABEL, "answer": "keep"}));
    settle(h);
}

/// A library project of synthetic slides: (case, slide file) pairs, all
/// flagged by the PHI check. An empty case leaves the slide without one.
/// Returns slide names to ids.
fn project(
    h: &mut Harness<'_, ViewerApp>,
    files: &std::path::Path,
    name: &str,
    slides: &[(&str, &str)],
) -> HashMap<String, String> {
    run(h, "project.new", json!({ "name": name }));
    let paths: Vec<String> = slides
        .iter()
        .map(|(_, f)| {
            let p = files.join(f);
            patina_phi::synth::tissue_slide(&p, 256, 60.0, true, 8.0).unwrap();
            p.to_string_lossy().into_owned()
        })
        .collect();
    run(h, "project.add-slides", json!({ "paths": paths }));
    settle(h);
    let list = run(h, "project.list-slides", json!({}));
    let ids: HashMap<String, String> = list["slides"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| {
            (
                s["name"].as_str().unwrap().to_owned(),
                s["id"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    for (case, file) in slides {
        let id = ids
            .iter()
            .find(|(n, _)| n.starts_with(file.trim_end_matches(".svs")))
            .map(|(_, id)| id.clone())
            .unwrap_or_else(|| panic!("no slide for {file}: {list}"));
        if !case.is_empty() {
            run(
                h,
                "project.set-metadata",
                json!({ "slides": [id], "source": "user", "pairs": {"Case": case} }),
            );
        }
        run(
            h,
            "project.set-metadata",
            json!({ "slides": [id], "source": "phi", "pairs": phi_pairs() }),
        );
    }
    run(h, "project.close", json!({}));
    settle(h);
    ids.into_iter()
        .map(|(n, id)| (n.trim_end_matches(".svs").to_owned(), id))
        .collect()
}

#[test]
fn review_mode_walks_the_cases_on_this_computer() {
    let dir = tempfile::tempdir().unwrap();
    let files = tempfile::tempdir().unwrap();
    let mut h = harness(&dir.path().join("config"));
    settle(&mut h);
    let mut ids = project(
        &mut h,
        files.path(),
        "Alpha",
        &[("A", "s1.svs"), ("A", "s2.svs"), ("B", "s3.svs")],
    );
    ids.extend(project(
        &mut h,
        files.path(),
        "Beta",
        &[("C", "s4.svs"), ("D", "s5.svs")],
    ));
    let id = |n: &str| ids[n].clone();

    // Outside the mode the bar's commands are refused.
    assert_eq!(position(&mut h)["active"], false);
    let e = h
        .state_mut()
        .invoke("work.next-case", &json!({}), Source::Agent)
        .unwrap_err();
    assert!(e.contains("review mode"), "{e}");

    // An agent has been through case A before anyone opens it.
    run(&mut h, "project.open", json!({ "path": "Alpha" }));
    run(
        &mut h,
        "review.triage",
        json!({"slides": [
                {"slide": id("s1"), "tier": "pen", "why": "a ring around the tissue"},
                {"slide": id("s2"), "tier": "look", "why": "a faint mark at the left edge"}],
            "case": "A", "summary": "A ring, and one mark to look at",
            "agent": "triage-bot", "model": "m1"}),
    );
    run(&mut h, "project.close", json!({}));
    settle(&mut h);

    // ---- Entering from My work: Continue on the first case (A).
    let w = run(&mut h, "work.list", json!({}));
    assert_eq!(w["local"]["items"].as_array().unwrap().len(), 4, "{w}");
    assert_eq!(w["local"]["items"][0]["case"], "A", "{w}");
    h.query_all_by_label("Continue").next().unwrap().click();
    settle(&mut h);
    let p = position(&mut h);
    assert_eq!(p["active"], true, "{p}");
    assert_eq!(p["name"], "PHI review on this computer", "{p}");
    assert_eq!(p["current"]["case"], "A", "{p}");
    assert_eq!(p["current"]["index"], 1, "{p}");
    assert_eq!(p["current"]["of"], 4, "{p}");
    assert_eq!(open_slide(&h), id("s1"));

    // ---- The bar: every case, the open one, counts and progress.
    for (i, c) in ["A", "B", "C", "D"].iter().enumerate() {
        let label = format!("Case {} {c}: To review", i + 1);
        assert!(h.query_by_label(&label).is_some(), "no mark {label}");
    }
    assert!(h.query_by_label("Case 1 of 4").is_some());
    assert!(h.query_by_label("0 of 4 cases done").is_some());
    assert!(h.query_by_label("Back to My work").is_some());
    assert!(h.query_by_label("PHI review").is_some(), "the sheet shows");
    let cur: Vec<&Value> = p["cases"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["current"] == true)
        .collect();
    assert_eq!(cur.len(), 1, "{p}");
    // The case bar says what the agent found, the sheet why.
    assert_eq!(p["current"]["tier"], "look", "{p}");
    assert_eq!(p["current"]["slides"][0]["tier"], "pen", "{p}");
    assert!(h.query_by_label("Agent: Look closer").is_some());
    assert!(
        h.query_by_label("A ring, and one mark to look at")
            .is_some()
    );
    assert!(h.query_by_label("Agent's triage: Pen mark").is_some());
    assert!(h.query_by_label("a ring around the tissue").is_some());
    shot(&mut h, "review-mode.png");

    // Riskiest first: marked on the bar, kept, and put back.
    for on in [true, false] {
        run(&mut h, "work.risk-first", json!({ "on": on }));
        settle(&mut h);
        let p = position(&mut h);
        assert_eq!(p["risk_first"], on, "{p}");
        assert_eq!(p["cases"].as_array().unwrap().len(), 4, "{p}");
        assert_eq!(open_slide(&h), id("s1"), "the open slide stays");
    }

    // An agent's finding on the open slide shows in the bar; the reviewer
    // accepts it from there without leaving the case (Phase 15).
    run(
        &mut h,
        "notes.post",
        json!({"kind": "finding", "text": "Pen ring at the top edge", "anchor": {"region": [10, 10, 200, 120]}}),
    );
    run(&mut h, "notes.panel", json!({"open": false}));
    settle(&mut h);
    assert!(h.query_by_label("AI: 1 finding to review").is_some());
    // My work lists the slide under From agents.
    let w = run(&mut h, "work.list", json!({}));
    assert_eq!(w["local"]["notes"][0]["slide"], id("s1"), "{w}");
    assert_eq!(w["local"]["notes"][0]["case"], "A", "{w}");
    h.query_by_label("AI: 1 finding to review").unwrap().click();
    h.run_steps(3);
    assert!(h.query_by_label("Pen ring at the top edge").is_some());
    h.query_by_label("Accept").unwrap().click();
    settle(&mut h);
    let listed = run(&mut h, "notes.list", json!({"kind": "finding"}));
    assert_eq!(listed["notes"][0]["status"], "accepted", "{listed}");
    assert!(h.query_by_label("AI: 1 finding to review").is_none());
    let w = run(&mut h, "work.list", json!({}));
    assert!(w["local"]["notes"].is_null(), "{w}");

    // ---- Sign off moves on by default: A's other slide, then case B.
    answer(&mut h, "strip");
    // The sheet keeps its sections open once answered (bug 45).
    assert!(
        h.query_by_label("PHI: strip").is_some(),
        "section folded away"
    );
    h.get_by_label("Sign off").click();
    settle(&mut h);
    assert_eq!(open_slide(&h), id("s2"));
    let p = position(&mut h);
    let moved = p["moved"]["text"].as_str().unwrap();
    assert!(moved.starts_with("Signed off A s1"), "{moved}");
    assert!(moved.contains("opened s2"), "{moved}");
    assert!(h.query_by_label_contains("Signed off A s1").is_some());
    answer(&mut h, "keep");
    h.get_by_label("Sign off").click();
    settle(&mut h);
    assert_eq!(open_slide(&h), id("s3"));
    let p = position(&mut h);
    assert_eq!(p["current"]["case"], "B", "{p}");
    assert!(
        p["moved"]["text"].as_str().unwrap().contains("opened B s3"),
        "{p}"
    );
    assert_eq!(p["cases_done"], 1, "{p}");
    assert!(h.query_by_label("1 of 4 cases done").is_some());
    assert!(h.query_by_label("Case 1 A: Signed off").is_some());
    shot(&mut h, "review-mode-moved-on.png");

    // Stay goes back to the slide just finished.
    h.get_by_label_contains("Stay on s2").click();
    settle(&mut h);
    assert_eq!(open_slide(&h), id("s2"));

    // ---- Next and previous case, by shortcut and command.
    h.key_press_modifiers(egui::Modifiers::ALT, egui::Key::ArrowDown);
    settle(&mut h);
    assert_eq!(open_slide(&h), id("s3"), "Alt+Down opens the next case");
    run(&mut h, "work.previous-case", json!({}));
    settle(&mut h);
    assert_eq!(position(&mut h)["current"]["case"], "A");
    assert_eq!(
        open_slide(&h),
        id("s1"),
        "a finished case opens at its first slide"
    );
    run(&mut h, "work.next-slide", json!({}));
    settle(&mut h);
    assert_eq!(open_slide(&h), id("s2"));
    run(&mut h, "work.next-slide", json!({}));
    settle(&mut h);
    assert_eq!(open_slide(&h), id("s1"), "the case's slides wrap round");

    // ---- Switching case from the bar, into the other project.
    h.get_by_label("Case 3 C: To review").click();
    settle(&mut h);
    let st = h.state().state_json();
    assert_eq!(st["project"]["name"], "Beta", "{st}");
    assert_eq!(open_slide(&h), id("s4"));
    assert!(h.query_by_label("Case 3 of 4").is_some());

    // ---- Moving on turned off: the slide stays.
    h.get_by_label("Move on after sign-off").click();
    settle(&mut h);
    assert_eq!(position(&mut h)["auto_advance"], false);
    answer(&mut h, "keep");
    h.get_by_label("Sign off").click();
    settle(&mut h);
    assert_eq!(open_slide(&h), id("s4"), "stays when moving on is off");
    assert!(
        position(&mut h)["message"]
            .as_str()
            .unwrap()
            .contains("moving on is off")
    );
    run(&mut h, "work.auto-advance", json!({ "on": true }));

    // ---- A second look on D moves on to B, and is not offered again.
    h.get_by_label("Case 4 D: To review").click();
    settle(&mut h);
    assert_eq!(open_slide(&h), id("s5"));
    person(
        &mut h,
        "review.answer",
        json!({"key": DATE, "answer": "unsure"}),
    );
    person(
        &mut h,
        "review.answer",
        json!({"key": LABEL, "answer": "keep"}),
    );
    settle(&mut h);
    person(
        &mut h,
        "review.second-look",
        json!({"note": "is that a date?"}),
    );
    settle(&mut h);
    assert_eq!(open_slide(&h), id("s3"));
    // Its hint no longer offers a second look it already has (bug 45).
    run(&mut h, "work.open-case", json!({ "case": "D" }));
    settle(&mut h);
    assert!(
        h.query_by_label_contains("Sent for a second look; change those answers")
            .is_some()
    );
    run(&mut h, "work.open-case", json!({ "case": "B" }));
    settle(&mut h);

    // ---- B signed off, the first pass is done: D's second look comes up.
    answer(&mut h, "keep");
    h.get_by_label("Sign off").click();
    settle(&mut h);
    assert_eq!(
        open_slide(&h),
        id("s5"),
        "second looks after the first pass"
    );
    assert_eq!(position(&mut h)["finished"], false);

    // ---- The last sign-off: nothing is left, the summary opens.
    answer(&mut h, "keep");
    h.get_by_label("Sign off").click();
    settle(&mut h);
    let p = position(&mut h);
    assert_eq!(p["finished"], true, "{p}");
    assert!(
        h.query_by_label("PHI review on this computer: all done")
            .is_some()
    );
    let s = run(&mut h, "work.summary", json!({}));
    assert_eq!(s["signed_off"], 5, "{s}");
    assert_eq!(s["contains_phi"], 1, "{s}");
    assert_eq!(s["deidentified"], 4, "{s}");
    assert_eq!(s["second_looks"], 0, "{s}");
    shot(&mut h, "review-mode-summary.png");

    // ---- Back to My work: the mode ends and My work is fresh.
    h.query_all_by_label("Back to My work")
        .last()
        .unwrap()
        .click();
    settle(&mut h);
    assert_eq!(position(&mut h)["active"], false);
    let st = h.state().state_json();
    assert!(st["project"].is_null(), "{st}");
    let w = run(&mut h, "work.list", json!({}));
    let c = &w["local"]["counts"];
    assert_eq!(c["done"], 5, "{w}");
    assert_eq!(c["second_look"], 0, "{w}");
    assert!(h.query_by_label("My work").is_some());
}

/// A slide with no case of its own goes by its name for both: the bar said
/// "Signed off s1 s1 · opened s2 s2" (issue 538).
#[test]
fn a_slide_with_no_case_is_named_once() {
    let dir = tempfile::tempdir().unwrap();
    let files = tempfile::tempdir().unwrap();
    let mut h = harness(&dir.path().join("config"));
    settle(&mut h);
    project(
        &mut h,
        files.path(),
        "Alone",
        &[("", "s1.svs"), ("", "s2.svs")],
    );
    run(&mut h, "work.list", json!({}));
    h.query_all_by_label("Continue").next().unwrap().click();
    settle(&mut h);
    answer(&mut h, "strip");
    h.get_by_label("Sign off").click();
    settle(&mut h);
    let p = position(&mut h);
    let moved = p["moved"]["text"].as_str().unwrap();
    assert_eq!(moved.matches("s1").count(), 1, "{moved}");
    assert_eq!(moved.matches("s2").count(), 1, "{moved}");
}

/// A slide sent for a second look but never checked: the sheet offers the
/// check, Approve case names the missing check rather than the second
/// look, and once checked the slide can be signed off.
#[test]
fn an_unchecked_slide_offers_the_check() {
    let dir = tempfile::tempdir().unwrap();
    let files = tempfile::tempdir().unwrap();
    let mut h = harness(&dir.path().join("config"));
    settle(&mut h);
    let ids = project(
        &mut h,
        files.path(),
        "Alpha",
        &[("A", "s1.svs"), ("B", "s2.svs")],
    );
    run(&mut h, "project.open", json!({ "path": "Alpha" }));
    run(
        &mut h,
        "project.remove-metadata",
        json!({"slides": [ids["s1"]], "source": "phi",
               "keys": ["PHI check", "PHI findings", "PHI report"]}),
    );
    run(
        &mut h,
        "project.set-metadata",
        json!({"slides": [ids["s1"]], "source": "review", "pairs": {"review.decision": "unsure"}}),
    );
    run(&mut h, "project.close", json!({}));
    settle(&mut h);

    run(&mut h, "work.list", json!({}));
    h.query_all_by_label("Continue").next().unwrap().click();
    settle(&mut h);
    run(&mut h, "work.open-case", json!({ "case": "A" }));
    settle(&mut h);
    assert_eq!(open_slide(&h), ids["s1"]);
    assert!(h.query_by_label("PHI review").is_some(), "no panel");
    assert!(h.query_by_label("Sign off").is_none());
    shot(&mut h, "review-mode-unchecked.png");

    let e = h
        .state_mut()
        .invoke("work.approve-case", &json!({}), Source::User)
        .unwrap_err();
    assert!(e.contains("not been checked for PHI"), "{e}");
    assert!(!e.contains("second look"), "{e}");

    // The button checks the open slide, not the one selected in the project.
    run(&mut h, "project.select", json!({ "slides": [ids["s2"]] }));
    settle(&mut h);
    h.get_by_label("Check for PHI").click();
    settle(&mut h);
    let report = |h: &mut Harness<'_, ViewerApp>, n: &str| {
        run(h, "phi.report", json!({ "slides": [ids[n]] }))
    };
    let r = report(&mut h, "s1");
    assert!(r["checked_at"].is_string(), "{r}");
    // s2 still has the made-up report, too short for phi.report to read; a
    // check would have replaced it with a whole one.
    let r = report(&mut h, "s2");
    assert_eq!(r["status"], "unchecked", "{r}");

    // Now the sheet has its questions; answered, it signs off, which
    // settles the second look.
    assert!(h.query_by_label("Sign off").is_some());
    let sheet = run(&mut h, "review.sheet", json!({}));
    for i in sheet["items"].as_array().unwrap() {
        let keep = if i["section"] == "marks" {
            "pen-mark"
        } else {
            "keep"
        };
        person(
            &mut h,
            "review.answer",
            json!({"key": i["key"], "answer": keep}),
        );
    }
    settle(&mut h);
    shot(&mut h, "review-mode-now-checked.png");
    h.get_by_label("Sign off").click();
    settle(&mut h);
    let p = position(&mut h);
    assert_eq!(p["cases_done"], 1, "{p}");
}

#[test]
fn review_mode_on_a_server_with_a_second_checker() {
    // alice reviews both cases of a server workflow, every sign-off gets
    // a second check, and bob does them.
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
    let project = owner
        .create_project("Biopsies", "", Some("lab"))
        .unwrap()
        .info
        .id;
    let mut slides = Vec::new();
    for (case, uri, name) in [
        ("C-1", "patina:demo", "Demo slide"),
        ("C-2", "patina:demo-multiplex", "Demo multiplex"),
    ] {
        let id = pollster::block_on(owner.add_slide(
            &project,
            NewSlide {
                name: name.into(),
                uri: uri.into(),
                ..Default::default()
            },
        ))
        .unwrap();
        let one = std::slice::from_ref(&id);
        pollster::block_on(owner.set_metadata(
            &project,
            one,
            "user",
            &[("Case".to_owned(), case.to_owned())],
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
        slides.push(id);
    }
    let w = owner
        .create_workflow(
            &project,
            json!({
                "name": "IP-PHI-02", "reviewers": ["alice", "bob"], "second_check": 1,
                "second_checkers": ["bob"],
                "protocol": "Scanner serials count as identifiers."
            }),
        )
        .unwrap();
    let wid = w["id"].as_str().unwrap().to_owned();
    owner
        .assign_cases(
            &project,
            &wid,
            &["C-1".to_owned(), "C-2".to_owned()],
            Some("alice"),
        )
        .unwrap();

    let alice_cfg = tempfile::tempdir().unwrap();
    let bob_cfg = tempfile::tempdir().unwrap();
    let mut alice = harness(alice_cfg.path());
    let mut bob = harness(bob_cfg.path());
    for (h, login) in [(&mut alice, "alice"), (&mut bob, "bob")] {
        settle(h);
        run(
            h,
            "server.sign-in",
            json!({ "url": url, "login": login, "password": PASSWORD }),
        );
        settle(h);
    }

    // alice: Continue on her first case enters the workflow's mode.
    alice.query_all_by_label("Continue").next().unwrap().click();
    settle(&mut alice);
    let p = position(&mut alice);
    assert_eq!(p["name"], "IP-PHI-02", "{p}");
    assert_eq!(p["workflow"], wid.as_str(), "{p}");
    assert_eq!(p["server"], url.as_str(), "{p}");
    assert_eq!(p["current"]["of"], 2, "{p}");
    assert_eq!(p["protocol"], "Scanner serials count as identifiers.");
    // The workflow's guidance shows above the decision sheet (bug 43).
    assert!(alice.query_by_label("Guidance: IP-PHI-02").is_some());
    assert!(
        alice
            .query_by_label("Scanner serials count as identifiers.")
            .is_some()
    );
    // An agent looked at part of the slide and triaged it: she can see
    // where it looked, and it is off until she asks.
    let post = |path: &str, body: Value| {
        ureq::post(format!("{url}/api/v1/projects/{project}/{path}"))
            .header("authorization", format!("Bearer {}", owner.token()))
            .header("content-type", "application/json")
            .header("x-patina-agent", "1")
            .send(body.to_string())
            .unwrap()
    };
    // The left half from afar, and a corner of it closer.
    for region in [[0, 0, 60000, 80000], [0, 0, 20000, 20000]] {
        post(
            &format!("slides/{}/region", slides[0]),
            json!({"region": region, "max_size": 1000}),
        );
    }
    post(
        "review/triage",
        json!({"slides": [{"slide": slides[0], "tier": "none", "why": "nothing seen"}],
            "agent": "triage-bot", "model": "m1"}),
    );
    run(&mut alice, "work.open-case", json!({"case": "C-1"}));
    settle(&mut alice);
    alice.get_by_label("Show where agents looked").click();
    settle(&mut alice);
    shot(&mut alice, "agents-looked.png");
    let t = run(&mut alice, "notes.trail", json!({"on": true}));
    assert_eq!(t["views"], 2, "{t}");
    assert!(t["coverage"][0]["slide"].as_f64().unwrap() > 0.0, "{t}");
    alice.get_by_label("Show where agents looked").click();
    settle(&mut alice);

    let first = p["current"]["case"].as_str().unwrap().to_owned();
    answer(&mut alice, "keep");
    let sheet = run(&mut alice, "review.sheet", json!({}));
    assert!(alice.query_by_label("Sign off").is_some(), "{sheet}");
    alice.get_by_label("Sign off").click();
    settle(&mut alice);
    let sheet = run(&mut alice, "review.sheet", json!({ "slide": slides[0] }));
    assert!(
        !sheet["signed_off"].is_null(),
        "not signed off: {sheet} {}",
        alice.state().state_json()
    );
    let p = position(&mut alice);
    assert_ne!(
        p["current"]["case"],
        first.as_str(),
        "moved to the other case: {p}"
    );
    answer(&mut alice, "keep");
    alice.get_by_label("Sign off").click();
    settle(&mut alice);
    let p = position(&mut alice);
    assert_eq!(p["finished"], true, "{p}");
    // Both wait for bob's second check, so her cases are done.
    assert_eq!(p["cases_done"], 2, "{p}");
    assert_eq!(p["counts"]["waiting_for_second_check"], 2, "{p}");

    // File > Close project leaves the mode and reads the server's My work
    // again: no Refresh needed (bug 44).
    run(&mut alice, "project.close", json!({}));
    settle(&mut alice);
    assert_eq!(position(&mut alice)["active"], false);
    let w = run(&mut alice, "work.list", json!({}));
    let c = &w["servers"][0]["work"]["counts"];
    assert_eq!(c["done"], 2, "{w}");
    assert_eq!(c["to_review"], 0, "{w}");

    // bob sees the second checks, not alice's queue.
    run(&mut bob, "work.list", json!({ "refresh": true }));
    settle(&mut bob);
    bob.query_all_by_label("Check").next().unwrap().click();
    settle(&mut bob);
    let p = position(&mut bob);
    assert_eq!(p["cases_total"], 2, "{p}");
    assert!(
        p["cases"]
            .as_array()
            .unwrap()
            .iter()
            .all(|c| c["role"] == "second_check"),
        "{p}"
    );
    assert_eq!(p["counts"]["to_second_check"], 2, "{p}");
    assert!(bob.query_by_label("Confirm sign-off").is_some());
    bob.get_by_label("Confirm sign-off").click();
    settle(&mut bob);
    let p = position(&mut bob);
    assert_eq!(p["finished"], false, "{p}");
    assert_eq!(p["counts"]["to_second_check"], 1, "{p}");
    bob.get_by_label("Confirm sign-off").click();
    settle(&mut bob);
    let p = position(&mut bob);
    assert_eq!(p["finished"], true, "{p}");
    assert!(bob.query_by_label("IP-PHI-02: all done").is_some());
    let s = run(&mut bob, "work.summary", json!({}));
    assert_eq!(s["second_checks"], 2, "{s}");

    // Back to My work from the bar.
    bob.query_all_by_label("Back to My work")
        .next()
        .unwrap()
        .click();
    settle(&mut bob);
    assert_eq!(position(&mut bob)["active"], false);
    let w = run(&mut bob, "work.list", json!({}));
    assert_eq!(w["servers"][0]["work"]["counts"]["to_check"], 0, "{w}");
    // alice's cases are signed off for good.
    let mine = owner.my_work().unwrap();
    assert!(
        mine.items
            .iter()
            .all(|i| i.case.stage == patina_core::work::Stage::SignedOff)
    );
    drop(slides);
}

/// The whole case on one screen, then approved with one key: an agent's
/// suggestions become the person's answers, and any slide in the way
/// stops the whole case.
#[test]
fn a_case_is_seen_whole_and_approved_with_one_key() {
    let dir = tempfile::tempdir().unwrap();
    let files = tempfile::tempdir().unwrap();
    let mut h = harness(&dir.path().join("config"));
    settle(&mut h);
    let ids = project(
        &mut h,
        files.path(),
        "Alpha",
        &[
            ("A", "s1.svs"),
            ("A", "s2.svs"),
            ("A", "s3.svs"),
            ("B", "s4.svs"),
        ],
    );
    let id = |n: &str| ids[n].clone();
    let suggest = |h: &mut Harness<'_, ViewerApp>, slide: &str, date: &str| {
        run(
            h,
            "review.suggest",
            json!({"slide": id(slide), "suggestions": [
                {"key": DATE, "answer": date, "why": "a scan date"},
                {"key": LABEL, "answer": "keep", "why": "a stock label"}]}),
        );
    };
    run(&mut h, "project.open", json!({ "path": "Alpha" }));
    suggest(&mut h, "s1", "keep");
    suggest(&mut h, "s2", "keep");
    run(
        &mut h,
        "review.triage",
        json!({"slides": [{"slide": id("s1"), "tier": "none", "why": "nothing seen"},
                {"slide": id("s2"), "tier": "pen", "why": "a ring around the tissue"}],
            "case": "A", "summary": "One ring, no writing",
            "agent": "triage-bot", "model": "m1"}),
    );
    run(&mut h, "project.close", json!({}));
    settle(&mut h);
    // My work says what the agent saw, beside the check's findings.
    assert!(h.query_by_label("Agent: Pen mark").is_some());

    run(&mut h, "work.enter", json!({ "case": "A" }));
    settle(&mut h);
    // s2 and s3 have not been on screen: nothing is approved, and the case
    // view opens to look them over.
    let e = h
        .state_mut()
        .invoke("work.approve-case", &json!({}), Source::User)
        .unwrap_err();
    assert!(e.contains("2 slides have not been on screen"), "{e}");
    settle(&mut h);
    let showing = |h: &mut Harness<'_, ViewerApp>| h.query_by_label_contains("Open s3").is_some();
    assert!(showing(&mut h), "the case view opened");
    h.key_press_modifiers(egui::Modifiers::ALT, egui::Key::G);
    settle(&mut h);
    assert!(!showing(&mut h), "Alt+G goes back to the slide");
    // Alt+G shows the case; s3 has no answers, so it is in the way.
    h.key_press_modifiers(egui::Modifiers::ALT, egui::Key::G);
    settle(&mut h);
    let view = |h: &mut Harness<'_, ViewerApp>| {
        run(h, "work.case-view", json!({"show": true}))["view"].clone()
    };
    let v = view(&mut h);
    assert_eq!(v["loading"], false, "{v}");
    assert_eq!(v["ready"], false, "{v}");
    assert_eq!(v["slides"].as_array().unwrap().len(), 3, "{v}");
    for i in 0..3 {
        assert_eq!(v["slides"][i]["picture"], true, "{v}");
    }
    assert_eq!(v["slides"][0]["suggested"], 2, "{v}");
    assert!(
        v["slides"][2]["blocked"]
            .as_str()
            .unwrap()
            .contains("still need an answer"),
        "{v}"
    );
    assert!(h.query_by_label("One ring, no writing").is_some());
    assert!(h.query_by_label_contains("agent: Pen mark").is_some());
    shot(&mut h, "case-view.png");
    let e = h
        .state_mut()
        .invoke("work.approve-case", &json!({}), Source::User)
        .unwrap_err();
    assert!(
        e.contains("nothing was signed off") && e.contains("s3"),
        "{e}"
    );
    assert_eq!(view(&mut h)["case"], "A", "a refusal stays on the case");
    assert_eq!(position(&mut h)["current"]["slides"][0]["stage"], "review");

    // Clicking the slide in the way opens it.
    h.get_by_label_contains("Open s3").click();
    settle(&mut h);
    assert_eq!(open_slide(&h), id("s3"));
    assert!(h.query_by_label("PHI review").is_some(), "with its sheet");
    answer(&mut h, "strip");
    // Something to remove is not approved with one key either.
    run(&mut h, "work.case-view", json!({"show": true}));
    settle(&mut h);
    let v = view(&mut h);
    assert!(
        v["slides"][2]["blocked"]
            .as_str()
            .unwrap()
            .contains("something to remove"),
        "{v}"
    );
    run(&mut h, "work.case-view", json!({"show": false}));
    answer(&mut h, "keep");
    run(&mut h, "work.case-view", json!({"show": true}));
    settle(&mut h);
    assert_eq!(view(&mut h)["ready"], true);
    assert!(
        h.query_by_label("Ready to approve: 4 suggestions become your answers")
            .is_some()
    );

    // A slide an agent flags takes its own sign-off.
    let tier = |h: &mut Harness<'_, ViewerApp>, tier: &str| {
        run(
            h,
            "review.triage",
            json!({"slides": [{"slide": id("s2"), "tier": tier, "why": "a mark at the edge"}],
                "agent": "triage-bot", "model": "m1"}),
        );
    };
    tier(&mut h, "look");
    let e = h
        .state_mut()
        .invoke("work.approve-case", &json!({}), Source::User)
        .unwrap_err();
    assert!(e.contains("s2") && e.contains("agent flagged it"), "{e}");
    tier(&mut h, "pen");

    // An agent may look but not approve.
    let e = h
        .state_mut()
        .invoke("work.approve-case", &json!({}), Source::Agent)
        .unwrap_err();
    assert!(e.contains("a person's to do"), "{e}");

    // One key signs the case off and shows the next one, in the same view.
    h.key_press_modifiers(egui::Modifiers::ALT, egui::Key::Enter);
    settle(&mut h);
    let p = position(&mut h);
    assert_eq!(p["cases"][0]["finished"], true, "{p}");
    assert_eq!(p["counts"]["signed_off"], 3, "{p}");
    assert_eq!(p["current"]["case"], "B", "{p}");
    let said = p["moved"]["text"].as_str().unwrap();
    assert!(
        said.starts_with("Approved A: 3 slides signed off, 4 suggestions accepted"),
        "{said}"
    );
    let v = view(&mut h);
    assert_eq!(v["case"], "B", "{v}");
    shot(&mut h, "case-approved.png");
    let s = run(&mut h, "review.sheet", json!({"slide": id("s1")}));
    assert_eq!(s["items"][0]["answer"], "keep", "{s}");

    // #1113: a sign-off that ends is counted out at once, whichever way.
    let s1 = id("s1");
    person(
        &mut h,
        "review.withdraw",
        json!({ "slide": s1, "reason": "Too fast" }),
    );
    settle(&mut h);
    let p = position(&mut h);
    assert_eq!(p["counts"]["signed_off"], 2, "{p}");
    person(
        &mut h,
        "review.sign-off",
        json!({ "slide": s1, "advance": false }),
    );
    settle(&mut h);
    assert_eq!(position(&mut h)["counts"]["signed_off"], 3);
    let items = run(&mut h, "review.sheet", json!({ "slide": s1 }))["items"].clone();
    let key = items[0]["key"].clone();
    person(
        &mut h,
        "review.answer",
        json!({ "slide": s1, "key": key, "answer": "unsure" }),
    );
    settle(&mut h);
    assert_eq!(position(&mut h)["counts"]["signed_off"], 2);
}

/// Writing can be in one channel only, so the case view and the decision
/// sheet say which channels a slide opens with switched off, and show them
/// all on one click.
#[test]
fn channels_that_are_not_shown_are_named() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = harness(&dir.path().join("config"));
    settle(&mut h);
    run(&mut h, "project.new", json!({ "name": "Alpha" }));
    // A slide opens with six channels on.
    run(
        &mut h,
        "project.add-slides",
        json!({"paths": ["patina:synthetic?size=1024x1024&channels=8", "patina:synthetic?size=1024x1024"]}),
    );
    settle(&mut h);
    let list = run(&mut h, "project.list-slides", json!({}));
    let ids: Vec<Value> = list["slides"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["id"].clone())
        .collect();
    for (source, pairs) in [("user", json!({"Case": "A"})), ("phi", phi_pairs())] {
        run(
            &mut h,
            "project.set-metadata",
            json!({ "slides": ids, "source": source, "pairs": pairs }),
        );
    }
    run(&mut h, "work.enter", json!({ "case": "A" }));
    settle(&mut h);
    run(&mut h, "work.case-view", json!({"show": true}));
    settle(&mut h);
    let hidden = |h: &mut Harness<'_, ViewerApp>| -> Vec<usize> {
        let v = run(h, "work.case-view", json!({"show": true}))["view"].clone();
        assert_eq!(v["loading"], false, "{v}");
        let slides = v["slides"].as_array().unwrap();
        slides
            .iter()
            .map(|s| s["channels_not_shown"].as_array().unwrap().len())
            .collect()
    };
    let mut n = hidden(&mut h);
    n.sort_unstable();
    assert_eq!(n, [0, 2]);
    assert!(
        h.query_by_label("1 slide with channels not shown")
            .is_some()
    );
    shot(&mut h, "case-view-channels.png");
    h.get_by_label("Show every channel").click();
    h.run_steps(3);
    settle(&mut h);
    assert_eq!(hidden(&mut h), [0, 0]);
    h.get_by_label("Show every channel").click();
    h.run_steps(3);
    settle(&mut h);
    assert_eq!(hidden(&mut h).iter().sum::<usize>(), 2);

    // Opened on its own, the slide's sheet says the same.
    h.get_by_label_contains("2 channels not shown").click();
    h.run_steps(3);
    settle(&mut h);
    assert!(h.query_by_label("PHI review").is_some());
    assert!(h.query_by_label_contains("2 channels not shown").is_some());
    shot(&mut h, "sheet-channels.png");
    h.get_by_label("Show every channel").click();
    h.run_steps(3);
    settle(&mut h);
    assert!(h.query_by_label_contains("channels not shown").is_none());
}

/// #835: going from a review to another task keeps the slide open, and
/// Review comes back to that slide.
#[test]
fn another_task_keeps_the_reviewed_slide_open() {
    let dir = tempfile::tempdir().unwrap();
    let files = tempfile::tempdir().unwrap();
    let mut h = harness(&dir.path().join("config"));
    settle(&mut h);
    let cases = [("A", "s1.svs"), ("B", "s2.svs"), ("C", "s3.svs")];
    let ids = project(&mut h, files.path(), "Alpha", &cases);
    run(&mut h, "work.list", json!({}));
    run(&mut h, "work.enter", json!({ "server": "local" }));
    settle(&mut h);
    run(&mut h, "work.next-case", json!({}));
    settle(&mut h);
    assert_eq!(open_slide(&h), ids["s2"]);
    // The menu bar has menus of the same names; the tasks are below it.
    let press = |h: &mut Harness<'_, ViewerApp>, task: &str| {
        let role = egui::accesskit::Role::Button;
        let all = h.query_all_by_role_and_label(role, task);
        let lowest = all.max_by(|a, b| a.rect().top().total_cmp(&b.rect().top()));
        lowest.unwrap().click();
        settle(h);
    };
    for task in ["Look", "Annotate", "Cells", "Compare"] {
        press(&mut h, task);
        assert_eq!(open_slide(&h), ids["s2"], "{task} keeps the slide");
        assert_eq!(position(&mut h)["active"], false, "{task}");
        if task != "Compare" {
            run(
                &mut h,
                "view.set",
                json!({ "center": [120, 90], "zoom": 3.0 }),
            );
            h.run_steps(3);
        }
        let place = |h: &Harness<'_, ViewerApp>| {
            let s = h.state().state_json();
            (s["center"].clone(), s["zoom"].clone())
        };
        let was = place(&h);
        press(&mut h, "Review");
        if task != "Compare" {
            assert_eq!(place(&h), was, "back from {task}, the view stays");
        }
        let p = position(&mut h);
        assert_eq!(p["active"], true, "back from {task}: {p}");
        assert_eq!(p["current"]["case"], "B", "back from {task}: {p}");
        assert_eq!(open_slide(&h), ids["s2"], "back from {task}");
    }
}

/// #1142: once a project has reviews, the slides that were never checked are
/// named in My work and in the project, and checked from there.
#[test]
fn slides_never_checked_are_named_and_checked_from_my_work() {
    let dir = tempfile::tempdir().unwrap();
    let files = tempfile::tempdir().unwrap();
    let mut h = harness(&dir.path().join("config"));
    settle(&mut h);
    let ids = project(
        &mut h,
        files.path(),
        "Alpha",
        &[("A", "s1.svs"), ("B", "s2.svs"), ("B", "s3.svs")],
    );
    // As an app closed before the check got to them left them: read, with a
    // thumbnail, and not a word about PHI.
    let never = [ids["s2"].as_str(), ids["s3"].as_str()];
    let forget = |h: &mut Harness<'_, ViewerApp>| {
        run(h, "project.open", json!({ "path": "Alpha" }));
        run(
            h,
            "project.remove-metadata",
            json!({"slides": never, "source": "phi",
                   "keys": ["PHI check", "PHI findings", "PHI report"]}),
        );
        run(h, "project.close", json!({}));
        settle(h);
    };
    forget(&mut h);

    let w = run(&mut h, "work.list", json!({ "refresh": true }));
    settle(&mut h);
    assert_eq!(w["local"]["counts"]["unchecked"], 2, "{w}");
    assert!(
        h.query_by_label("Alpha: 2 slides haven't been checked for PHI")
            .is_some()
    );
    shot(&mut h, "my-work-not-checked.png");

    // The project's page names them too, and nothing checks them unasked.
    run(&mut h, "project.open", json!({ "path": "Alpha" }));
    settle(&mut h);
    let said = "2 slides haven't been checked for PHI";
    assert!(h.query_by_label(said).is_some());
    shot(&mut h, "project-not-checked.png");
    run(&mut h, "project.close", json!({}));
    settle(&mut h);

    run(&mut h, "work.list", json!({}));
    settle(&mut h);
    h.get_by_label("Check for PHI: Alpha").click();
    let all_checked = |h: &mut Harness<'_, ViewerApp>| {
        for _ in 0..600 {
            settle(h);
            let list = run(h, "project.list-slides", json!({}));
            let slides = list["slides"].as_array().cloned().unwrap_or_default();
            let done = |s: &Value| s.to_string().contains("PHI report");
            if slides.len() == 3 && slides.iter().all(done) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        panic!("the slides were not checked");
    };
    all_checked(&mut h);
    settle(&mut h);
    assert!(h.query_by_label(said).is_none());
    let w = run(&mut h, "work.list", json!({ "refresh": true }));
    assert!(w["local"]["counts"]["unchecked"].is_null(), "{w}");

    // Closed while a check was still to come: it goes on by itself when the
    // project is opened again.
    forget(&mut h);
    run(&mut h, "project.open", json!({ "path": "Alpha" }));
    run(
        &mut h,
        "project.set-metadata",
        json!({"slides": never, "source": "phi",
               "pairs": {"PHI check waiting": "2027-01-01T00:00:00Z"}}),
    );
    run(&mut h, "project.close", json!({}));
    settle(&mut h);
    run(&mut h, "project.open", json!({ "path": "Alpha" }));
    all_checked(&mut h);
    let list = run(&mut h, "project.list-slides", json!({}));
    assert!(!list.to_string().contains("PHI check waiting"), "{list}");
}

/// #1144: the bar's names and buttons never lie on top of each other.
#[test]
fn the_bars_names_make_room_for_its_buttons() {
    let dir = tempfile::tempdir().unwrap();
    let files = tempfile::tempdir().unwrap();
    let mut h = harness(&dir.path().join("config"));
    h.set_size(egui::vec2(1280.0, 800.0));
    settle(&mut h);
    let name = "Biopsies for sharing";
    project(
        &mut h,
        files.path(),
        name,
        &[("Case 2026-0114", "s1.svs"), ("B", "s2.svs")],
    );
    run(&mut h, "work.list", json!({}));
    h.query_all_by_label("Continue").next().unwrap().click();
    settle(&mut h);
    for help in [false, true] {
        if help {
            run(&mut h, "help.panel", json!({}));
            settle(&mut h);
        }
        shot(&mut h, &format!("review-bar-1280-help-{help}.png"));
        let buttons = ["Approve case", "Case view", "Back to My work"];
        let buttons = buttons.map(|b| {
            let mut all = h.query_all_by_label_contains(b);
            let is_button = |r| r == egui::accesskit::Role::Button;
            let found = all.find(|n| is_button(n.accesskit_node().role()));
            (b, found.unwrap_or_else(|| panic!("no button {b}")).rect())
        });
        for n in ["PHI review on this computer", "Case 2026-0114", name] {
            for l in h.query_all_by_label(n) {
                for (b, r) in &buttons {
                    let over = l.rect().shrink(1.0).intersects(r.shrink(1.0));
                    assert!(!over, "{n} {:?} lies on {b} {r:?}", l.rect());
                }
            }
        }
    }
}

/// #1223: the bar says what was signed off only while it is.
#[test]
fn the_bar_forgets_a_sign_off_that_ended() {
    let dir = tempfile::tempdir().unwrap();
    let files = tempfile::tempdir().unwrap();
    let mut h = harness(&dir.path().join("config"));
    settle(&mut h);
    let ids = project(
        &mut h,
        files.path(),
        "Biopsies for sharing",
        &[("A", "s1.svs"), ("B", "s2.svs")],
    );
    for advance in [false, true] {
        run(&mut h, "work.list", json!({ "refresh": true }));
        person(&mut h, "work.auto-advance", json!({ "on": advance }));
        run(&mut h, "work.enter", json!({ "slide": ids["s1"] }));
        settle(&mut h);
        answer(&mut h, "strip");
        person(&mut h, "review.sign-off", json!({}));
        settle(&mut h);
        assert!(h.query_by_label_contains("Signed off A").is_some());
        // Reading the cases again changes nothing while it stands.
        run(&mut h, "work.position", json!({ "refresh": true }));
        settle(&mut h);
        assert!(h.query_by_label_contains("Signed off A").is_some());
        person(
            &mut h,
            "review.answer",
            json!({ "slide": ids["s1"], "key": DATE, "answer": "keep" }),
        );
        settle(&mut h);
        assert!(
            h.query_by_label_contains("Signed off A").is_none(),
            "moving on: {advance}"
        );
        let at = position(&mut h);
        assert!(at["message"].is_null() && at["moved"].is_null(), "{at}");
    }
}

/// #1224, #1218: with Help open there is less room than the window has.
/// Everything stays in reach, and nothing lies on anything else.
#[test]
fn a_narrow_review_keeps_everything_in_reach() {
    let dir = tempfile::tempdir().unwrap();
    let files = tempfile::tempdir().unwrap();
    let mut h = harness(&dir.path().join("config"));
    h.set_size(egui::vec2(1280.0, 800.0));
    settle(&mut h);
    project(
        &mut h,
        files.path(),
        "Biopsies for sharing",
        &[("Case 2026-0114", "s1.svs"), ("B", "s2.svs")],
    );
    run(&mut h, "work.list", json!({}));
    h.query_all_by_label("Continue").next().unwrap().click();
    settle(&mut h);
    let float = |h: &Harness<'_, ViewerApp>, name: &'static str| {
        let id = egui::Id::unique(("float", name)).with("surface");
        h.ctx.read_response(id).map(|r| r.rect)
    };
    let apart = |h: &Harness<'_, ViewerApp>, what: &str| {
        let names = ["task", "unfold", "review", "notes", "tabs", "zoom"];
        let all: Vec<_> = names
            .iter()
            .filter_map(|n| Some((*n, float(h, n)?)))
            .collect();
        for (i, (a, ra)) in all.iter().enumerate() {
            for (b, rb) in &all[i + 1..] {
                let over = ra.shrink(1.0).intersects(rb.shrink(1.0));
                assert!(!over, "{what}: {a} {ra:?} lies on {b} {rb:?}");
            }
        }
        all.into_iter().map(|(n, _)| n).collect::<Vec<_>>()
    };
    for (width, help) in [
        (1280.0, true),
        (1000.0, false),
        (1000.0, true),
        (720.0, true),
    ] {
        h.set_size(egui::vec2(width, 800.0));
        let help_is = json!({ "close": true });
        let help_is = if help {
            json!({ "page": "here" })
        } else {
            help_is
        };
        run(&mut h, "help.panel", help_is);
        settle(&mut h);
        h.run_steps(4);
        let what = format!("{width} wide, Help {help}");
        shot(&mut h, &format!("review-narrow-{width}-help-{help}.png"));
        let right = if help {
            // The panel's title, not the button that opens it.
            let titles = h.query_all_by_label("Help");
            let is_title = |r| r == egui::accesskit::Role::Label;
            let mut titles = titles.filter(|n| is_title(n.accesskit_node().role()));
            titles.next().expect("Help is open").rect().left()
        } else {
            width
        };
        for b in [
            "Case view",
            "Approve case",
            "‹ Previous",
            "Next case ›",
            "Summary",
            "Back to My work",
            "Move on after sign-off",
        ] {
            let mut all = h.query_all_by_label_contains(b);
            let n = all
                .find(|n| n.accesskit_node().role() != egui::accesskit::Role::Label)
                .unwrap_or_else(|| panic!("{what}: no {b}"));
            let r = n.rect();
            assert!(
                r.left() >= 0.0 && r.right() <= right,
                "{what}: {b} {r:?} is cut off"
            );
        }
        assert!(apart(&h, &what).contains(&"review"), "{what}: no sheet");
        // Sign off stays in sight under the questions, and the overview map
        // isn't under the sheet.
        let sheet = float(&h, "review").unwrap();
        if width >= 1000.0 {
            let sign = h.get_by_label("Sign off").rect();
            assert!(sheet.contains_rect(sign), "{what}: {sign:?} in {sheet:?}");
        }
        let map = h.state().state_json()["overview_rect"].clone();
        if let Some(r) = map.as_array() {
            let right = r[2].as_f64().unwrap() as f32;
            assert!(right <= sheet.left(), "{what}: map {r:?} under {sheet:?}");
        }
    }

    // Where the two don't fit, the card takes the sheet's place when asked
    // for, and gives it back.
    h.set_size(egui::vec2(1000.0, 800.0));
    settle(&mut h);
    h.get_by_label("Show the card").click();
    settle(&mut h);
    h.run_steps(4);
    let shown = apart(&h, "the card asked for");
    assert!(
        shown.contains(&"task") && !shown.contains(&"review"),
        "{shown:?}"
    );
    h.get_by_label("Fold the card").click();
    settle(&mut h);
    h.run_steps(4);
    let shown = apart(&h, "the card folded");
    assert!(
        shown.contains(&"review") && !shown.contains(&"task"),
        "{shown:?}"
    );
    // So do the notes, until they are closed.
    run(&mut h, "notes.panel", json!({ "open": true }));
    settle(&mut h);
    h.run_steps(4);
    let shown = apart(&h, "notes open");
    assert!(
        shown.contains(&"notes") && !shown.contains(&"review"),
        "{shown:?}"
    );
    run(&mut h, "notes.panel", json!({ "open": false }));
    // With room for both again, both are back.
    run(&mut h, "help.panel", json!({ "close": true }));
    h.set_size(egui::vec2(1280.0, 800.0));
    settle(&mut h);
    h.run_steps(4);
    let shown = apart(&h, "room again");
    assert!(
        shown.contains(&"review") && shown.contains(&"task"),
        "{shown:?}"
    );
}
