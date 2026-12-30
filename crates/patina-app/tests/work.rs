//! My work on the start screen: library projects' slides with a PHI check
//! show as cases to review, and Continue opens the next slide with its
//! decision sheet. See `docs/workflows.md`.

use crate::common;

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use patina_app::{Source, StartOptions, ViewerApp};
use serde_json::{Value, json};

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
        "patina-work-{name}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&d).unwrap();
    d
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

#[test]
fn my_work_lists_cases_and_continue_opens_the_sheet() {
    let dir = temp_dir("start");
    let options = StartOptions {
        config_dir: Some(dir.join("config")),
        ..Default::default()
    };
    let mut h = Harness::builder()
        .with_size(egui::vec2(1100.0, 720.0))
        .with_pixels_per_point(1.0)
        .wgpu_setup(common::shared_gpu())
        .build_eframe(move |cc| ViewerApp::new(cc, options.clone()));
    settle(&mut h);

    // Nothing checked yet: no work.
    let w = run(&mut h, "work.list", json!({}));
    assert_eq!(w["local"]["items"], json!([]), "{w}");

    // A library project with one case of two slides; the PHI check has
    // seen one of them.
    run(&mut h, "project.new", json!({ "name": "Biopsies" }));
    run(
        &mut h,
        "project.add-slides",
        json!({ "paths": ["patina:demo", "patina:demo-multiplex"] }),
    );
    settle(&mut h);
    run(
        &mut h,
        "project.set-metadata",
        json!({ "slides": ["Demo slide", "Demo multiplex"], "source": "user", "pairs": {"Case": "C-17"} }),
    );
    run(
        &mut h,
        "project.set-metadata",
        json!({
            "slides": ["Demo slide"],
            "source": "phi",
            "pairs": {"PHI check": "flagged", "PHI findings": "2", "PHI report": phi_report().to_string()},
        }),
    );
    // N28: My work is current while the project is still open, as review
    // mode is, without asking for a refresh.
    let w = run(&mut h, "work.list", json!({}));
    assert_eq!(w["local"]["items"].as_array().unwrap().len(), 1, "{w}");
    let w = run(&mut h, "work.list", json!({ "refresh": false }));
    assert_eq!(w["local"]["items"].as_array().unwrap().len(), 1, "{w}");
    run(&mut h, "project.close", json!({}));
    settle(&mut h);

    let w = run(&mut h, "work.list", json!({}));
    let local = &w["local"];
    assert_eq!(local["items"].as_array().unwrap().len(), 1, "{w}");
    let item = &local["items"][0];
    assert_eq!(item["case"], "C-17");
    assert_eq!(item["project_name"], "Biopsies");
    assert_eq!(item["stage"], "review");
    assert_eq!(item["total"], 2);
    assert_eq!(item["findings"], 2);
    assert_eq!(item["next"]["name"], "Demo slide");
    assert_eq!(local["counts"]["to_review"], 1);
    assert_eq!(local["counts"]["waiting"], 1);

    // The start screen shows it.
    assert!(h.query_by_label("My work").is_some());
    assert!(h.query_by_label("C-17").is_some());
    if let Some(out) = std::env::var_os("PATINA_SCREENSHOT_DIR") {
        let out = std::path::PathBuf::from(out);
        std::fs::create_dir_all(&out).unwrap();
        h.render()
            .unwrap()
            .save(out.join("my-work-start-screen.png"))
            .unwrap();
    }

    // Continue opens the project, the slide and its decision sheet.
    h.get_by_label("Continue").click();
    settle(&mut h);
    let st = h.state().state_json();
    assert_eq!(st["project"]["open_slide"], item["next"]["id"], "{st}");
    assert_eq!(st["project"]["name"], "Biopsies", "{st}");
    assert!(h.query_by_label("PHI review").is_some(), "the sheet shows");

    // Signing off (as a person) moves the case on.
    let person = |h: &mut Harness<'_, ViewerApp>, id: &str, args: Value| {
        h.state_mut().invoke(id, &args, Source::User).unwrap()
    };
    for key in ["field:tiff/ifd[0]/tag 270/aperio/Date", "image:label"] {
        person(
            &mut h,
            "review.answer",
            json!({"key": key, "answer": "keep"}),
        );
    }
    person(&mut h, "review.sign-off", json!({}));
    settle(&mut h);
    let w = run(&mut h, "work.list", json!({ "refresh": true }));
    let item = &w["local"]["items"][0];
    assert_eq!(item["done"], 1, "{w}");
    assert_eq!(item["stage"], "check", "{w}");
    assert!(item["next"].is_null(), "{w}");

    // work.open opens a case's slide directly.
    run(&mut h, "project.close", json!({}));
    let id = item["slides"][1]["id"].as_str().unwrap().to_owned();
    let project = item["project"].as_str().unwrap().to_owned();
    let opened = run(
        &mut h,
        "work.open",
        json!({ "project": project, "slide": id }),
    );
    assert_eq!(opened["name"], "Biopsies", "{opened}");
    settle(&mut h);
    assert_eq!(h.state().state_json()["project"]["open_slide"], id.as_str());
}
