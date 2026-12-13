//! Review queues in the real app: start a queue from a tag, record
//! decisions from commands, the panel and shortcuts, export them with the
//! Redact regions, import candidate regions, and blind the slide names.
//! See `docs/review.md`.

mod common;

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
    assert!(
        h.query_by_label("Review").is_some(),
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
    assert_eq!(h.state().state_json()["annotations"], 2);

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
