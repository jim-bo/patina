//! The PHI check in the real app: new local slides are checked as they are
//! read, flagged ones join the review queue, writing on the slide becomes
//! Candidate boxes, and `phi.check` / `phi.report` work from an agent.
//! See `docs/phi.md`.

use crate::common;

use egui_kittest::Harness;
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

fn pair<'a>(slide: &'a Value, key: &str) -> Option<&'a str> {
    slide["metadata"]
        .as_array()?
        .iter()
        .find(|kv| kv["source"] == "phi" && kv["key"] == key)?["value"]
        .as_str()
}

/// Every slide's details, once each has been checked.
fn checked(h: &mut Harness<'_, ViewerApp>, n: usize) -> Vec<Value> {
    for _ in 0..600 {
        settle(h);
        let list = run(h, "project.list-slides", json!({}));
        let slides: Vec<Value> = list["slides"].as_array().unwrap().clone();
        if slides.len() == n && slides.iter().all(|s| pair(s, "PHI check").is_some()) {
            return slides;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    panic!("slides were not all checked");
}

#[test]
fn new_slides_are_checked_tagged_and_boxed() {
    let dir = tempfile::tempdir().unwrap();
    let slides_dir = dir.path().join("slides");
    let truth = patina_phi::corpus::make(&slides_dir, 6, 7).expect("synthetic slides");

    let mut h = harness();
    settle(&mut h);
    run(&mut h, "project.new", json!({ "name": "PHI check" }));
    let paths: Vec<String> = truth
        .iter()
        .map(|t| t.file.to_string_lossy().into_owned())
        .collect();
    run(&mut h, "project.add-slides", json!({ "paths": paths }));
    let slides = checked(&mut h, truth.len());

    let planted: Vec<String> = truth
        .iter()
        .flat_map(|t| t.planted.iter().map(|p| p.value.clone()))
        .filter(|v| v.len() >= 4)
        .collect();
    let mut boxed = 0;
    for s in &slides {
        // Every made-up slide carries PHI somewhere (at least the file name
        // or an unread label), so each is flagged and queued for review.
        assert_eq!(pair(s, "PHI check"), Some("flagged"), "{}", s["name"]);
        assert!(
            s["tags"]
                .as_array()
                .unwrap()
                .iter()
                .any(|t| t == "needs-review"),
            "{}",
            s["name"]
        );
        // The stored report is masked.
        let report = run(&mut h, "phi.report", json!({ "slides": [s["id"]] }));
        assert_eq!(report["status"], "flagged");
        let text = report.to_string();
        for p in &planted {
            assert!(!text.contains(p.as_str()), "report holds {p}");
        }
        boxed += s["annotation_counts"]["Candidate"].as_u64().unwrap_or(0);
    }
    // The slide with marker writing on the tissue gets Candidate boxes.
    assert!(boxed > 0, "no Candidate boxes: {slides:?}");

    // Checking again from a command replaces the boxes rather than adding
    // to them, and the open slide's viewer shows the same boxes.
    let marked = slides
        .iter()
        .find(|s| s["annotation_counts"]["Candidate"].as_u64().unwrap_or(0) > 0)
        .unwrap();
    let before = marked["annotation_counts"]["Candidate"].as_u64().unwrap();
    run(
        &mut h,
        "project.open-slide",
        json!({ "slide": marked["id"] }),
    );
    settle(&mut h);
    let out = run(&mut h, "phi.check", json!({}));
    assert_eq!(out["checked"], 1);
    assert_eq!(out["slides"][0]["candidates"], before);
    settle(&mut h);
    let state = h.state().state_json();
    let shown = state["slide"]["annotations"]
        .as_u64()
        .or(state["annotations"].as_u64());
    assert_eq!(shown, Some(before), "viewer: {state}");
    let again = run(&mut h, "project.slide", json!({ "slide": marked["id"] }));
    assert_eq!(
        again["annotation_counts"]["Candidate"].as_u64(),
        Some(before)
    );
}

/// An agent sets up a study on this computer alone, as it would on a
/// server: register slides with their cases, see the PHI check's status,
/// flag a slide, and fail to clear one.
#[test]
fn an_agent_registers_a_local_study_and_reads_its_phi_status() {
    let dir = tempfile::tempdir().unwrap();
    let truth = patina_phi::corpus::make(&dir.path().join("slides"), 3, 11).expect("slides");
    let mut h = harness();
    settle(&mut h);
    run(&mut h, "project.new", json!({ "name": "Local study" }));
    let mut entries: Vec<Value> = truth
        .iter()
        .enumerate()
        .map(|(i, t)| json!({ "path": t.file.to_string_lossy(), "case": format!("C{}", i / 2) }))
        .collect();
    entries.push(json!({ "path": dir.path().join("missing.svs").to_string_lossy(), "case": "C9" }));
    let args = json!({ "slides": entries, "dataset": "Cohort", "tags": ["needs-review"] });
    let r = run(&mut h, "project.register-slides", args.clone());
    assert_eq!(r["added"], truth.len());
    assert_eq!(r["failed"], 1);
    assert_eq!(r["dataset"]["slide_count"], truth.len());
    let again = run(&mut h, "project.register-slides", args);
    assert_eq!(again["added"], 0);
    assert_eq!(again["existing"], truth.len());

    let slides = checked(&mut h, truth.len());
    assert!(slides.iter().all(|s| {
        s["metadata"]
            .as_array()
            .unwrap()
            .iter()
            .any(|kv| kv["key"] == "Case")
    }));
    // The made-up slides all carry PHI, so the check flagged each.
    let st = run(&mut h, "phi.status", json!({}));
    assert_eq!(st["counts"]["flagged"], truth.len(), "{st}");
    let id = st["slides"][0]["slide"].as_str().unwrap().to_owned();
    assert_eq!(st["slides"][0]["set_by"], "phi-check");

    // An agent may tighten, never clear.
    let r = run(
        &mut h,
        "phi.set",
        json!({ "slides": [id], "state": "contains_phi", "reason": "identified cohort" }),
    );
    assert_eq!(r["set"], 1);
    for state in ["unknown", "no_findings", "deidentified"] {
        let err = h
            .state_mut()
            .invoke(
                "phi.set",
                &json!({ "slides": [id], "state": state }),
                Source::Agent,
            )
            .unwrap_err();
        assert!(
            err.contains("agent") || err.contains("not by hand"),
            "{state}: {err}"
        );
    }
    // N26: nor loosen a person's contains_phi back to flagged.
    let err = h
        .state_mut()
        .invoke(
            "phi.set",
            &json!({ "slides": [id], "state": "flagged" }),
            Source::Agent,
        )
        .unwrap_err();
    assert!(err.contains("only tighten"), "{err}");
    let st = run(&mut h, "phi.status", json!({ "state": "contains_phi" }));
    assert_eq!(st["slides"].as_array().unwrap().len(), 1, "{st}");
    // A person may.
    h.state_mut()
        .invoke(
            "phi.set",
            &json!({ "slides": [id], "state": "flagged" }),
            Source::User,
        )
        .unwrap();
    // A person may send it back to be checked again.
    h.state_mut()
        .invoke(
            "phi.set",
            &json!({ "slides": [id], "state": "unknown" }),
            Source::User,
        )
        .unwrap();
    let st = run(&mut h, "phi.status", json!({ "state": "unknown" }));
    assert_eq!(st["slides"].as_array().unwrap().len(), 1);
}
