//! Review queues in the real app: start a queue from a tag, record
//! decisions from commands, the panel and shortcuts, export them with the
//! Redact regions, import candidate regions, and blind the slide names.
//! See `docs/review.md`.

use crate::common;

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use patina_app::{Source, StartOptions, ViewerApp};
use serde_json::{Value, json};

const SIZE: egui::Vec2 = egui::vec2(1024.0, 640.0);

fn harness() -> Harness<'static, ViewerApp> {
    Harness::builder()
        .with_size(SIZE)
        .with_pixels_per_point(1.0)
        .wgpu_setup(common::shared_gpu())
        .build_eframe(move |cc| ViewerApp::new(cc, StartOptions::default()))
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

fn temp_dir(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!(
        "patina-review-{name}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// A project with both demo slides tagged for review and one slide that
/// is not.
fn project(h: &mut Harness<'_, ViewerApp>, dir: &std::path::Path) {
    let path = dir.join("review.patina").to_string_lossy().into_owned();
    run(
        h,
        "project.new",
        json!({ "path": path, "name": "Writing check" }),
    );
    run(
        h,
        "project.add-slides",
        json!({ "paths": ["patina:demo", "patina:demo-multiplex"], "tags": ["needs-review"] }),
    );
    settle(h);
}

#[test]
fn review_queue_records_decisions_and_exports_them() {
    let dir = temp_dir("queue");
    let mut h = harness();
    settle(&mut h);
    project(&mut h, &dir);

    // Not started: decisions are refused with a reason.
    assert!(
        h.state_mut()
            .invoke(
                "review.decide",
                &json!({ "decision": "clear" }),
                Source::Agent
            )
            .unwrap_err()
            .contains("no review")
    );

    let st = run(&mut h, "review.start", json!({}));
    settle(&mut h);
    assert_eq!(st["total"], 2, "{st}");
    assert_eq!(st["position"], 1, "{st}");
    // Not blind: queued by name, so the multiplex demo comes first.
    assert_eq!(st["current"]["name"], "Demo multiplex", "{st}");
    assert_eq!(
        h.state().state_json()["project"]["review"]["tag"],
        "needs-review"
    );
    // "Review" is also the Viewer's mode switcher; the panel's heading
    // makes a second.
    assert!(
        h.query_all_by_label("Review").count() >= 2,
        "the review panel shows"
    );

    // Mark writing on the first slide and say it needs redacting.
    run(
        &mut h,
        "objects.add",
        json!({ "rectangle": [100, 100, 400, 200], "class": "Redact" }),
    );
    let st = run(
        &mut h,
        "review.decide",
        json!({ "decision": "text", "note": "handwritten initials" }),
    );
    settle(&mut h);
    assert_eq!(st["decided"], 1, "{st}");
    assert_eq!(st["position"], 2, "advanced to the next undecided: {st}");
    assert_eq!(st["current"]["name"], "Demo slide");

    // The shortcut records a decision too (Alt+3 is Clear).
    h.key_press_modifiers(egui::Modifiers::ALT, egui::Key::Num3);
    settle(&mut h);
    let st = run(&mut h, "review.status", json!({}));
    assert_eq!(st["decided"], 2, "{st}");
    assert_eq!(st["counts"]["text"], 1);
    assert_eq!(st["counts"]["clear"], 1);
    assert_eq!(st["remaining"], 0);

    // Decisions are slide metadata, from the review source.
    let s = run(
        &mut h,
        "project.slide",
        json!({ "slide": "Demo multiplex" }),
    );
    let md = s["metadata"].as_array().unwrap();
    let get = |k: &str| {
        md.iter()
            .find(|kv| kv["key"] == k && kv["source"] == "review")
            .map(|kv| kv["value"].clone())
    };
    assert_eq!(get("review.decision"), Some(json!("text")), "{s}");
    assert_eq!(get("review.note"), Some(json!("handwritten initials")));
    assert_eq!(get("review.by"), Some(json!("agent")));

    // Export: one CSV row per slide, and the Redact region with its slide.
    let csv = dir.join("decisions.csv");
    let gj = dir.join("redactions.geojson");
    let out = run(
        &mut h,
        "review.export",
        json!({ "path": csv.to_string_lossy(), "redactions": gj.to_string_lossy() }),
    );
    assert_eq!(out["slides"], 2);
    assert_eq!(out["redactions"], 1, "{out}");
    let text = std::fs::read_to_string(&csv).unwrap();
    let rows: Vec<&str> = text.lines().collect();
    assert_eq!(rows.len(), 3, "{text}");
    assert!(rows[0].starts_with("order,slide_id,slide,uri,decision"));
    assert!(
        rows[1].contains("Demo multiplex") && rows[1].contains(",text,"),
        "{text}"
    );
    assert!(
        rows[2].contains("Demo slide") && rows[2].contains(",clear,"),
        "{text}"
    );
    let fc: Value = serde_json::from_str(&std::fs::read_to_string(&gj).unwrap()).unwrap();
    assert_eq!(fc["features"][0]["properties"]["slide"], "Demo multiplex");
    assert_eq!(
        fc["features"][0]["properties"]["classification"]["name"],
        "Redact"
    );

    // Every slide decided: next-undecided stays put and says so.
    run(&mut h, "review.next-undecided", json!({}));
    assert!(h.state().notice().is_some_and(|n| n.contains("complete")));

    run(&mut h, "review.stop", json!({}));
    assert_eq!(h.state().state_json()["project"]["review"], Value::Null);
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn blind_review_hides_names_and_keeps_its_order() {
    let dir = temp_dir("blind");
    let mut h = harness();
    settle(&mut h);
    project(&mut h, &dir);

    let a = run(&mut h, "review.start", json!({ "blind": true, "seed": 7 }));
    settle(&mut h);
    assert_eq!(a["blind"], true);
    assert!(a["current"].get("name").is_none(), "{a}");
    let first = a["current"]["id"].clone();
    // The panel and the slide details leave the name out.
    assert!(h.query_by_label("hidden (blind review)").is_some());

    // Resuming keeps the order fixed at the start.
    run(&mut h, "review.stop", json!({}));
    let b = run(&mut h, "review.start", json!({ "blind": true, "seed": 99 }));
    assert_eq!(b["current"]["id"], first, "{b}");

    // Next and previous wrap round the queue.
    run(&mut h, "review.next", json!({}));
    let c = run(&mut h, "review.next", json!({}));
    assert_eq!(c["current"]["id"], first, "{c}");
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn candidate_regions_import_into_queue_slides() {
    let dir = temp_dir("candidates");
    let mut h = harness();
    settle(&mut h);
    project(&mut h, &dir);
    let st = run(&mut h, "review.start", json!({}));
    settle(&mut h);
    assert_eq!(st["current"]["name"], "Demo multiplex");

    let cand = dir.join("candidates");
    std::fs::create_dir_all(&cand).unwrap();
    let feature = |x: i32| {
        json!({
            "type": "Feature",
            "geometry": { "type": "Polygon", "coordinates": [[[x, 10], [x + 50, 10], [x + 50, 40], [x, 40], [x, 10]]] },
            "properties": { "objectType": "annotation" }
        })
    };
    let fc = json!({ "type": "FeatureCollection", "features": [feature(10), feature(100)] });
    std::fs::write(cand.join("Demo slide.geojson"), fc.to_string()).unwrap();
    std::fs::write(cand.join("Demo multiplex.geojson"), fc.to_string()).unwrap();

    let out = run(
        &mut h,
        "review.import-candidates",
        json!({ "dir": cand.to_string_lossy() }),
    );
    assert_eq!(out["slides"], 2, "{out}");
    assert_eq!(out["features"], 4);
    assert_eq!(out["skipped_open"], json!([]));
    // The open slide's boxes go straight into its live annotations.
    assert_eq!(h.state().state_json()["annotations"], 2);

    // Importing again replaces earlier candidate boxes instead of adding more.
    let again = run(
        &mut h,
        "review.import-candidates",
        json!({ "dir": cand.to_string_lossy() }),
    );
    assert_eq!(again["features"], 4, "{again}");
    assert_eq!(again["kept_locked"], 0, "{again}");
    assert_eq!(h.state().state_json()["annotations"], 2);

    // #765: one that is locked stays, on the open slide and on the other.
    let got = run(&mut h, "objects.get", json!({}));
    let id = got["features"][0]["id"].clone();
    run(
        &mut h,
        "objects.update",
        json!({ "id": id, "locked": true }),
    );
    let import = json!({ "dir": cand.to_string_lossy() });
    let out = run(&mut h, "review.import-candidates", import.clone());
    assert_eq!(out["kept_locked"], 1, "{out}");
    assert_eq!(h.state().state_json()["annotations"], 3);
    run(&mut h, "review.next", json!({}));
    settle(&mut h);
    let out = run(&mut h, "review.import-candidates", import);
    assert_eq!(out["kept_locked"], 1, "{out}");
    run(&mut h, "review.previous", json!({}));
    settle(&mut h);
    assert_eq!(h.state().state_json()["annotations"], 3);

    // The other slide opens with the candidates, classed Candidate.
    let st = run(&mut h, "review.next", json!({}));
    settle(&mut h);
    assert_eq!(st["current"]["name"], "Demo slide");
    assert_eq!(h.state().state_json()["annotations"], 2);
    let classes: Vec<String> = h
        .state()
        .annotations()
        .unwrap()
        .all()
        .iter()
        .filter_map(|a| a.class.clone())
        .collect();
    assert_eq!(classes, ["Candidate", "Candidate"]);
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn review_commands_are_listed_for_agents() {
    let h = harness();
    let ids: Vec<String> = h
        .state()
        .registry_snapshot()
        .iter()
        .filter_map(|c| c["id"].as_str().map(str::to_owned))
        .collect();
    for id in [
        "review.start",
        "review.stop",
        "review.status",
        "review.decide",
        "review.next",
        "review.previous",
        "review.next-undecided",
        "review.export",
        "review.import-candidates",
    ] {
        assert!(ids.iter().any(|x| x == id), "{id} missing");
    }
}

/// A stored PHI report, as the check leaves it: two metadata fields, a
/// label with text on it and one ink box on the slide.
fn phi_report() -> Value {
    json!({
        "schema": 1, "status": "flagged", "checked_at": "2026-12-14T10:00:00Z",
        "findings": [
            {"location": "tiff/ifd[0]/tag 270/aperio/Date", "kind": "date", "severity": "high", "excerpt": "12/0*/2*"},
            {"location": "tiff/ifd[0]/tag 270/aperio/Rack", "kind": "unclassified", "severity": "low", "excerpt": "1*"},
            {"location": "image/label/text[0]", "kind": "label-text", "severity": "medium", "excerpt": "J. S****"},
            {"location": "image/overview/ink[0]", "kind": "pen-mark", "severity": "medium"}
        ],
        "regions": [{"image": "slide", "kind": "ink", "bbox": [2000.0, 2000.0, 2600.0, 2500.0], "excerpt": ""}]
    })
}

/// A slide with nothing found that a second checker sent back keeps its
/// sheet, which has the note, outside review mode too.
#[test]
fn a_clean_slide_sent_back_keeps_its_sheet() {
    let dir = temp_dir("sent-back");
    let mut h = Harness::builder()
        .with_size(egui::vec2(1280.0, 820.0))
        .with_pixels_per_point(1.0)
        .wgpu_setup(common::shared_gpu())
        .build_eframe(move |cc| ViewerApp::new(cc, StartOptions::default()));
    settle(&mut h);
    project(&mut h, &dir);
    run(
        &mut h,
        "project.tag",
        json!({"slides": ["Demo slide"], "remove": ["needs-review"]}),
    );
    let report = json!({"schema": 1, "status": "no_findings", "findings": [], "regions": []});
    for (source, pairs) in [
        (
            "phi",
            json!({"PHI check": "no_findings", "PHI report": report.to_string()}),
        ),
        (
            "review",
            json!({"review.second_check": "sent_back", "review.second_note": "Look at the edge"}),
        ),
    ] {
        run(
            &mut h,
            "project.set-metadata",
            json!({"slides": ["Demo slide"], "source": source, "pairs": pairs}),
        );
    }
    run(&mut h, "project.open-slide", json!({"slide": "Demo slide"}));
    settle(&mut h);
    assert!(h.query_by_label("Sent back for changes").is_some());
    assert!(h.query_by_label("Note: Look at the edge").is_some());
    assert!(h.query_by_label("Sign off").is_some());
}

#[test]
fn decision_sheet_asks_per_finding_and_sign_off_sets_phi_status() {
    let dir = temp_dir("sheet");
    let mut h = Harness::builder()
        .with_size(egui::vec2(1280.0, 820.0))
        .with_pixels_per_point(1.0)
        .wgpu_setup(common::shared_gpu())
        .build_eframe(move |cc| ViewerApp::new(cc, StartOptions::default()));
    settle(&mut h);
    project(&mut h, &dir);
    // The PHI check's pairs and its box on the slide, as patina_phi::record
    // leaves them.
    run(
        &mut h,
        "project.set-metadata",
        json!({
            "slides": ["Demo slide"],
            "source": "phi",
            "pairs": {"PHI check": "flagged", "PHI report": phi_report().to_string()},
        }),
    );
    run(&mut h, "project.open-slide", json!({"slide": "Demo slide"}));
    settle(&mut h);
    run(
        &mut h,
        "objects.import",
        json!({ "geojson": {"type": "Feature", "id": "phi-0",
            "geometry": {"type": "Polygon", "coordinates": [[[2000, 2000], [2600, 2000], [2600, 2500], [2000, 2500], [2000, 2000]]]},
            "properties": {"objectType": "annotation", "name": "Pen mark",
                "classification": {"name": "Candidate", "color": [240, 180, 0]},
                "phi": {"kind": "ink", "excerpt": ""}}} }),
    );
    settle(&mut h);

    // An agent can read the sheet: one item per finding, numbered.
    let sheet = run(&mut h, "review.sheet", json!({}));
    let keys: Vec<&str> = sheet["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["key"].as_str().unwrap())
        .collect();
    assert_eq!(
        keys,
        [
            "field:tiff/ifd[0]/tag 270/aperio/Date",
            "field:tiff/ifd[0]/tag 270/aperio/Rack",
            "image:label",
            "mark:phi-0",
        ],
        "{sheet}"
    );
    assert_eq!(sheet["items"][3]["number"], "4.1");
    assert_eq!(sheet["outcome"]["answered"], 0);
    // ...but answering and signing off are a person's.
    let e = h
        .state_mut()
        .invoke(
            "review.answer",
            &json!({"key": "image:label", "answer": "drop"}),
            Source::Agent,
        )
        .unwrap_err();
    assert!(e.contains("person"), "{e}");

    // The panel shows without starting a review: the slide is flagged.
    assert!(h.query_by_label("PHI review").is_some(), "the sheet shows");
    assert!(
        h.query_by_label(
            "Is each mark writing that could identify someone, or a pathologist's pen mark?"
        )
        .is_some()
    );

    let person = |h: &mut Harness<'_, ViewerApp>, id: &str, args: Value| {
        let out = h.state_mut().invoke(id, &args, Source::User);
        settle(h);
        out
    };
    person(
        &mut h,
        "review.answer",
        json!({"key": "field:tiff/ifd[0]/tag 270/aperio/Date", "answer": "strip"}),
    )
    .unwrap();
    person(
        &mut h,
        "review.answer",
        json!({"key": "field:tiff/ifd[0]/tag 270/aperio/Rack", "answer": "keep"}),
    )
    .unwrap();
    // The label takes drop or keep, not crop.
    assert!(
        person(
            &mut h,
            "review.answer",
            json!({"key": "image:label", "answer": "crop"})
        )
        .is_err()
    );
    // A click in the panel answers too.
    h.get_by_label("Has PHI: drop").click();
    settle(&mut h);
    let e = person(&mut h, "review.sign-off", json!({})).unwrap_err();
    assert!(e.contains("1 item still needs an answer"), "{e}");
    let shown = person(&mut h, "review.show-item", json!({"key": "mark:phi-0"})).unwrap();
    assert_eq!(shown["annotation"], "phi-0");
    if let Some(out) = std::env::var_os("PATINA_SCREENSHOT_DIR") {
        let out = std::path::PathBuf::from(out);
        std::fs::create_dir_all(&out).unwrap();
        h.render()
            .unwrap()
            .save(out.join("phi-decision-sheet.png"))
            .unwrap();
    }

    person(
        &mut h,
        "review.answer",
        json!({"key": "mark:phi-0", "answer": "pen_mark"}),
    )
    .unwrap();
    let sheet = run(&mut h, "review.sheet", json!({}));
    assert_eq!(sheet["outcome"]["answered"], 4, "{sheet}");
    assert_eq!(
        sheet["outcome"]["summary"],
        "Contains PHI. A de-identified copy will strip 1 metadata field and drop the label."
    );

    // Sign off: the PHI status follows the answers.
    let done = person(&mut h, "review.sign-off", json!({"note": "name on label"})).unwrap();
    assert_eq!(done["phi"], "contains_phi", "{done}");
    let st = run(&mut h, "phi.status", json!({}));
    let row = st["slides"]
        .as_array()
        .or_else(|| st.as_array())
        .unwrap()
        .iter()
        .find(|s| s["name"] == "Demo slide")
        .unwrap()
        .clone();
    assert_eq!(row["phi"], "contains_phi", "{st}");
    let s = run(&mut h, "project.slide", json!({ "slide": "Demo slide" }));
    let md = s["metadata"].as_array().unwrap();
    let get = |k: &str| {
        md.iter()
            .find(|kv| kv["key"] == k && kv["source"] == "review")
            .map(|kv| kv["value"].clone())
    };
    assert_eq!(get("review.outcome"), Some(json!("contains_phi")));
    assert_eq!(get("review.decision"), Some(json!("pen-mark")));
    assert_eq!(get("review.copy"), Some(json!("needed")));

    // Another answer ends the sign-off, and no copy is made of it (the
    // slide goes back to the review list) until it is signed again.
    person(
        &mut h,
        "review.answer",
        json!({"key": "mark:phi-0", "answer": "redact"}),
    )
    .unwrap();
    let s = run(&mut h, "project.slide", json!({ "slide": "Demo slide" }));
    assert!(!s.to_string().contains("review.outcome"), "{s}");
    let st = run(&mut h, "phi.status", json!({}));
    assert!(st.to_string().contains("flagged"), "{st}");
    let e = person(&mut h, "review.make-copy", json!({})).unwrap_err();
    assert!(e.contains("not signed off"), "{e}");
    // Signed again with a region to black out, the panel takes the sign-off
    // for what it is; with the box moved since, it asks for a new one.
    let again = "Sign off again";
    person(&mut h, "review.sign-off", json!({})).unwrap();
    settle(&mut h);
    assert!(h.query_by_label("Shared copy").is_some());
    assert!(h.query_by_label(again).is_none());
    person(
        &mut h,
        "objects.update",
        json!({"id": "phi-0", "rectangle": [40, 40, 300, 200]}),
    )
    .unwrap();
    settle(&mut h);
    h.get_by_label(again).scroll_to_me();
    settle(&mut h);
    h.get_by_label(again).click();
    settle(&mut h);
    assert!(h.query_by_label(again).is_none());
    person(
        &mut h,
        "review.answer",
        json!({"key": "mark:phi-0", "answer": "pen_mark"}),
    )
    .unwrap();

    // Keeping the label instead certifies the slide as it stands.
    person(
        &mut h,
        "review.answer",
        json!({"key": "field:tiff/ifd[0]/tag 270/aperio/Date", "answer": "keep"}),
    )
    .unwrap();
    person(
        &mut h,
        "review.answer",
        json!({"key": "image:label", "answer": "keep"}),
    )
    .unwrap();
    let done = person(&mut h, "review.sign-off", json!({})).unwrap();
    assert_eq!(done["phi"], "deidentified", "{done}");
    std::fs::remove_dir_all(dir).ok();
}
