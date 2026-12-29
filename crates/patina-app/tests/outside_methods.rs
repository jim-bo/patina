//! An outside method from the window to the slide: a person switches them on
//! and allows it, it runs only on a slide someone signed off, and its results
//! are prediction layers that one Undo takes back. The method is a shell
//! script, so the test needs nothing installed. See `docs/outside-methods.md`.
#![cfg(unix)]

mod common;

use std::path::Path;

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use patina_app::{Source, StartOptions, ViewerApp};
use patina_methods::Consent;
use patina_phi::synth::{Page, write_tiff};
use serde_json::{Value, json};

type App = Harness<'static, ViewerApp>;

fn settle(h: &mut App) {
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

fn try_as(h: &mut App, who: Source, id: &str, args: Value) -> Result<Value, String> {
    h.state_mut().invoke(id, &args, who)
}

fn run(h: &mut App, id: &str, args: Value) -> Value {
    try_as(h, Source::User, id, args).unwrap_or_else(|e| panic!("{id}: {e}"))
}

fn refused(h: &mut App, args: Value) -> String {
    let e = try_as(h, Source::Agent, "method.run", args).unwrap_err();
    assert_eq!(run(h, "method.status", json!({}))["state"], "idle", "{e}");
    e
}

/// A picture to look at, when asked for.
fn shot(h: &mut App, name: &str) {
    if let Ok(dir) = std::env::var("PATINA_SHOTS") {
        let image = h.render().unwrap();
        image
            .save(Path::new(&dir).join(format!("method-{name}.png")))
            .unwrap();
    }
}

const TOML: &str = r#"
schema = 1
id = "lab.test"
name = "Test method"
version = "2"
licence = "MIT"
description = "Marks one place."
limits = "It can't tell whether anything is there."
modalities = ["brightfield"]
scope = "slide"
inputs = { slide = "file_ro", annotations = ["Tumor"] }
outputs = { scored_points = true, prediction_map = true, summary_table = true }
[runtime]
kind = "command"
argv = ["sh", "run.sh"]
[params_schema]
type = "object"
[params_schema.properties.threshold]
type = "number"
title = "Lowest score"
default = 0.5
minimum = 0.0
maximum = 1.0
"#;

const SCRIPT: &str = r#"
cd "$PATINA_JOB_DIR"
cp request.json "$OLDPWD/seen.json"
cp annotations.geojson "$OLDPWD/outlines.json" 2>/dev/null
echo '{"done": 1, "total": 2, "message": "Halfway"}'
echo '{"points": [{"x": 100, "y": 90, "score": 0.9}]}' > out/scored_points.json
echo '{"tiles": [[0, 0, 256, 256]], "values": [0.4]}' > out/prediction_map.json
echo '{"values": [{"name": "Places", "value": 1, "unit": "places"}]}' > out/summary.json
"#;

fn write_method(dir: &Path, script: &str) {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join("method.toml"), TOML).unwrap();
    std::fs::write(dir.join("run.sh"), script).unwrap();
}

/// A window with one checked slide open, and the method's folder listed but
/// nothing switched on or allowed.
fn app(dir: &Path, script: &str) -> App {
    let slide = dir.join("plain.tif");
    let page = Page {
        width: 512,
        height: 512,
        rgb: vec![210; 512 * 512 * 3],
        tags: Vec::new(),
        tile: Some(256),
    };
    write_tiff(&slide, &[page]).unwrap();
    write_method(&dir.join("method"), script);
    open(dir, &slide, &dir.join("method"))
}

fn open(dir: &Path, slide: &Path, method: &Path) -> App {
    let config = dir.join("config");
    let mut c = Consent::load(&config.join("outside-methods.json")).unwrap();
    c.add_folder(method).unwrap();
    let options = StartOptions {
        config_dir: Some(config),
        ..Default::default()
    };
    let mut h = Harness::builder()
        .with_size(egui::vec2(1348.0, 1000.0))
        .with_pixels_per_point(1.0)
        .wgpu_setup(common::shared_gpu())
        .build_eframe(move |cc| ViewerApp::new(cc, options.clone()));
    settle(&mut h);
    run(&mut h, "project.new", json!({ "name": "Methods" }));
    run(
        &mut h,
        "project.add-slides",
        json!({ "paths": [slide.to_string_lossy()] }),
    );
    for _ in 0..600 {
        settle(&mut h);
        let st = run(&mut h, "phi.status", json!({}));
        if ["no_findings", "flagged"].contains(&st["slides"][0]["phi"].as_str().unwrap()) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let name = slide.file_name().unwrap().to_string_lossy();
    run(&mut h, "project.open-slide", json!({ "slide": name }));
    settle(&mut h);
    h
}

fn sign_off(h: &mut App) {
    run(h, "review.sign-off-clean", json!({}));
    settle(h);
    let st = run(h, "phi.status", json!({}));
    assert_eq!(st["slides"][0]["phi"], "deidentified", "{st}");
}

/// What a person does in the window.
fn switch_on_and_allow(h: &mut App) {
    run(h, "method.dialog", json!({}));
    h.run_steps(3);
    h.get_by_label("Allow outside methods in this Patina")
        .click();
    h.run_steps(4);
    h.get_by_label("Allow this method").click();
    h.run_steps(4);
}

fn layers(h: &mut App) -> Vec<Value> {
    let l = run(h, "predictions.list", json!({}));
    l["layers"].as_array().unwrap().clone()
}

#[test]
fn a_person_allows_it_and_one_undo_takes_its_results_back() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = app(dir.path(), SCRIPT);
    let id = json!({ "id": "lab.test" });

    // Off at first, for people and agents alike.
    let e = refused(&mut h, id.clone());
    assert!(e.contains("switched off"), "{e}");
    let l = run(&mut h, "method.list", json!({}));
    assert_eq!(l["enabled"], false, "{l}");
    assert_eq!(l["methods"][0]["allowed"], false, "{l}");

    run(&mut h, "method.dialog", json!({}));
    h.run_steps(3);
    assert!(h.query_by_label("Allow this method").is_none());
    h.get_by_label("Allow outside methods in this Patina")
        .click();
    h.run_steps(4);
    shot(&mut h, "allow");
    // The command is shown before anyone agrees to it.
    assert!(h.query_by_label("sh run.sh").is_some());
    let e = refused(&mut h, id.clone());
    assert!(e.contains("not been allowed"), "{e}");
    h.get_by_label("Allow this method").click();
    h.run_steps(4);

    // The check found nothing, but nobody has signed.
    let e = refused(&mut h, id.clone());
    assert!(e.contains("nobody has signed off"), "{e}");
    assert!(h.query_by_label_contains("nobody has signed off").is_some());
    assert!(!dir.path().join("method/seen.json").exists());
    sign_off(&mut h);

    // An outline goes with its shape and class only.
    let square = json!([[[10, 10], [60, 10], [60, 50], [10, 50], [10, 10]]]);
    run(
        &mut h,
        "objects.add",
        json!({ "geometry": { "type": "Polygon", "coordinates": square },
                "class": "Tumor", "name": "Seen by Dr A" }),
    );

    run(&mut h, "method.dialog", json!({}));
    h.run_steps(130);
    std::thread::sleep(std::time::Duration::from_millis(2100));
    h.run_steps(4);
    h.get_by_label("Run").click();
    settle(&mut h);
    let st = run(&mut h, "method.status", json!({}));
    assert_eq!(st["state"], "done", "{st}");
    shot(&mut h, "done");
    assert!(h.query_by_label("Places: 1 places").is_some());
    assert!(
        h.query_by_label("Done on plain.tif. Unreviewed model output:")
            .is_some()
    );
    // In the window twice, and on both cards of the panel, which opened.
    let limits = h.query_all_by_label("It can't tell whether anything is there.");
    assert_eq!(limits.count(), 4);

    let seen: Value =
        serde_json::from_slice(&std::fs::read(dir.path().join("method/seen.json")).unwrap())
            .unwrap();
    assert_eq!(seen["slide"]["width"], 512, "{seen}");
    assert_eq!(seen["params"]["threshold"], 0.5, "{seen}");
    let outlines = std::fs::read_to_string(dir.path().join("method/outlines.json")).unwrap();
    assert!(outlines.contains("Tumor"), "{outlines}");
    assert!(!outlines.contains("Dr A"), "{outlines}");

    let all = layers(&mut h);
    assert_eq!(all.len(), 2, "{all:?}");
    for l in &all {
        let p = &l["provenance"];
        assert_eq!(p["reviewed"], false, "{l}");
        assert_eq!(p["method"], "lab.test", "{l}");
        assert_eq!(p["run"]["params"]["threshold"], 0.5, "{l}");
        assert_eq!(p["run"]["numbers"][0]["value"], 1.0, "{l}");
        assert_ne!(p["created_by"], "", "{l}");
    }

    // Both layers were one change.
    run(&mut h, "edit.undo", json!({}));
    assert!(layers(&mut h).is_empty());
    run(&mut h, "edit.redo", json!({}));
    assert_eq!(layers(&mut h).len(), 2);

    // Another setting gives layers of its own, which say what was changed.
    let other = json!({ "id": "lab.test", "params": { "threshold": 0.7 } });
    run(&mut h, "method.run", other);
    settle(&mut h);
    let both = layers(&mut h);
    let named = |n: &str| both.iter().filter(|l| l["name"] == n).count();
    assert_eq!(named("Test method: map"), 1, "{both:?}");
    assert_eq!(named("Test method: map (Lowest score 0.7)"), 1, "{both:?}");
    shot(&mut h, "two");
    // One command and one step of Undo for a whole run.
    let second = both
        .iter()
        .find(|l| l["name"] == "Test method: map (Lowest score 0.7)");
    let whole = json!({ "id": second.unwrap()["id"], "run": true });
    run(&mut h, "predictions.remove", whole.clone());
    assert_eq!(layers(&mut h).len(), 2);
    run(&mut h, "edit.undo", json!({}));
    assert_eq!(layers(&mut h).len(), 4);
    run(&mut h, "predictions.remove", whole);

    // Kept with the slide.
    run(&mut h, "project.close", json!({}));
    run(&mut h, "project.open", json!({ "path": "Methods" }));
    run(
        &mut h,
        "project.open-slide",
        json!({ "slide": "plain.tif" }),
    );
    settle(&mut h);
    let again = layers(&mut h);
    assert_eq!(again.len(), 2);
    assert_eq!(again[0]["provenance"]["run"], all[0]["provenance"]["run"]);

    // A changed script has to be allowed again.
    write_method(&dir.path().join("method"), "echo changed");
    let e = try_as(&mut h, Source::User, "method.run", id).unwrap_err();
    assert!(e.contains("changed since it was allowed"), "{e}");
}

#[test]
fn a_failed_or_cancelled_run_leaves_nothing_and_says_why() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = app(
        dir.path(),
        "echo '{\"error\": \"No tissue found\"}'; exit 3",
    );
    sign_off(&mut h);
    switch_on_and_allow(&mut h);
    let id = json!({ "id": "lab.test" });
    // An agent may start one that a person allowed.
    try_as(&mut h, Source::Agent, "method.run", id.clone()).unwrap();
    settle(&mut h);
    let st = run(&mut h, "method.status", json!({}));
    assert_eq!(st["state"], "failed", "{st}");
    assert_eq!(st["error"], "Test method: No tissue found", "{st}");

    write_method(&dir.path().join("method"), "sleep 60");
    std::thread::sleep(std::time::Duration::from_millis(2100));
    h.run_steps(4);
    assert!(
        h.query_by_label("This method has changed since you allowed it.")
            .is_some()
    );
    h.get_by_label("Allow this method").click();
    h.run_steps(4);
    run(&mut h, "method.run", id.clone());
    let e = try_as(&mut h, Source::User, "method.run", id).unwrap_err();
    assert!(e.contains("still running"), "{e}");
    let st = run(&mut h, "method.cancel", json!({}));
    assert_eq!(st["state"], "cancelling", "{st}");
    settle(&mut h);
    let st = run(&mut h, "method.status", json!({}));
    assert_eq!(st["state"], "cancelled", "{st}");
    assert!(layers(&mut h).is_empty());
}

/// No command may do what only a person may: every `method.*` command there
/// is, called by an agent, leaves the choice as it was.
#[test]
fn no_command_switches_methods_on() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = app(dir.path(), SCRIPT);
    let file = dir.path().join("config/outside-methods.json");
    let before = std::fs::read(&file).unwrap();
    for op in ["dialog", "list", "run", "status", "cancel"] {
        let args = json!({ "id": "lab.test", "enabled": true, "allow": true, "agree": true });
        let _ = try_as(&mut h, Source::Agent, &format!("method.{op}"), args);
        h.run_steps(3);
    }
    assert_eq!(std::fs::read(&file).unwrap(), before);
}

/// The run goes on when another slide is opened, and its results land on the
/// slide it was started on.
#[test]
fn results_stay_with_the_slide_they_are_of() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = app(dir.path(), &format!("sleep 1\n{SCRIPT}"));
    sign_off(&mut h);
    switch_on_and_allow(&mut h);
    run(&mut h, "method.run", json!({ "id": "lab.test" }));
    run(
        &mut h,
        "project.add-slides",
        json!({ "paths": ["patina:demo"] }),
    );
    let all = run(&mut h, "project.list-slides", json!({}));
    let slides = all["slides"].as_array().unwrap();
    let other = slides.iter().find(|s| s["name"] != "plain.tif").unwrap();
    run(
        &mut h,
        "project.open-slide",
        json!({ "slide": other["id"] }),
    );
    settle(&mut h);
    let st = run(&mut h, "method.status", json!({}));
    assert_eq!(st["state"], "done", "{st}");
    assert!(layers(&mut h).is_empty());
    // The window doesn't show its numbers as if they were this slide's.
    h.run_steps(4);
    assert!(h.query_by_label("Places: 1 places").is_none());
    assert!(
        h.query_by_label_contains("The last run was on plain.tif")
            .is_some()
    );
    run(
        &mut h,
        "project.open-slide",
        json!({ "slide": "plain.tif" }),
    );
    settle(&mut h);
    assert_eq!(layers(&mut h).len(), 2);
}

/// `methods/lymph-node-metastasis` on `test_065.tif` of CAMELYON16.
#[test]
#[ignore = "needs uv, the network and PATINA_METHOD_SLIDE"]
fn a_real_model_scores_a_real_slide() {
    let slide = std::env::var("PATINA_METHOD_SLIDE").unwrap();
    let methods = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../methods");
    let dir = tempfile::tempdir().unwrap();
    let method = methods
        .join("lymph-node-metastasis")
        .canonicalize()
        .unwrap();
    let mut h = open(dir.path(), Path::new(&slide), &method);
    // A file is never taken for public: someone answers what the check found.
    let sheet = run(&mut h, "review.sheet", json!({}));
    for item in sheet["items"].as_array().unwrap() {
        println!("{item}");
        let answer = json!({ "key": item["key"], "answer": "keep" });
        run(&mut h, "review.answer", answer);
        settle(&mut h);
    }
    run(&mut h, "review.sign-off", json!({}));
    settle(&mut h);
    switch_on_and_allow(&mut h);
    let id = json!({ "id": "patina.lymph-node-metastasis" });
    run(&mut h, "method.run", id);
    let status = loop {
        h.run_steps(1);
        let st = run(&mut h, "method.status", json!({}));
        if st["state"] != "running" {
            break st;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    };
    println!("{status}");
    assert_eq!(status["state"], "done");
    settle(&mut h);
    shot(&mut h, "real");
    assert_eq!(layers(&mut h).len(), 2);
}
