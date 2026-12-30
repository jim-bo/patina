//! An outside method from the window to the slide: a person switches them on
//! and allows it, it runs only on a slide someone signed off, and its results
//! are prediction layers that one Undo takes back. The method is a shell
//! script, so the test needs nothing installed. See `docs/outside-methods.md`.
#![cfg(unix)]

use crate::common;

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

fn blank(dir: &Path, name: &str, width: u32) -> String {
    let slide = dir.join(name);
    let page = Page {
        width,
        height: 512,
        rgb: vec![210; width as usize * 512 * 3],
        tags: Vec::new(),
        tile: Some(256),
    };
    write_tiff(&slide, &[page]).unwrap();
    slide.to_string_lossy().into_owned()
}

/// A window with one checked slide open, and the method's folder listed but
/// nothing switched on or allowed.
fn app(dir: &Path, script: &str) -> App {
    let slide = blank(dir, "plain.tif", 512);
    write_method(&dir.join("method"), script);
    open(dir, Path::new(&slide), &dir.join("method"))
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
    checked(&mut h);
    let name = slide.file_name().unwrap().to_string_lossy();
    run(&mut h, "project.open-slide", json!({ "slide": name }));
    settle(&mut h);
    h
}

/// Wait for the check of every slide.
fn checked(h: &mut App) {
    for _ in 0..600 {
        settle(h);
        let st = run(h, "phi.status", json!({}));
        let all = st["slides"].as_array().unwrap();
        let known = ["no_findings", "flagged", "deidentified"];
        if all
            .iter()
            .all(|s| known.contains(&s["phi"].as_str().unwrap_or_default()))
        {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    panic!("the slides were not checked");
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
        h.query_by_label(
            "Done on plain.tif, with the method's own settings. Unreviewed model output:"
        )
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

fn slide_ids(h: &mut App) -> std::collections::BTreeMap<String, String> {
    let all = run(h, "project.list-slides", json!({}));
    let text = |v: &Value| v.as_str().unwrap().to_owned();
    let all = all["slides"].as_array().unwrap();
    all.iter()
        .map(|s| (text(&s["name"]), text(&s["id"])))
        .collect()
}

/// The values a method left on a slide, by key.
fn values(h: &mut App, slide: &str) -> Vec<(String, String)> {
    let s = run(h, "project.slide", json!({ "slide": slide }));
    let all = s["metadata"].as_array().unwrap_or_else(|| panic!("{s}"));
    let text = |v: &Value| v.as_str().unwrap().to_owned();
    let ours = all.iter().filter(|kv| kv["source"] == "method:lab.test");
    ours.map(|kv| (text(&kv["key"]), text(&kv["value"])))
        .collect()
}

fn method_tables(h: &mut App) -> Vec<Value> {
    let t = run(h, "clinical.tables", json!({}));
    let all = t.as_array().unwrap_or_else(|| panic!("{t}"));
    let ours = |t: &&Value| t["id"].as_str().unwrap().starts_with("method-");
    all.iter().filter(ours).cloned().collect()
}

/// One slide after another: a slide nobody signed off is never read, one
/// that fails doesn't stop the others, their numbers are in one table, and
/// one Undo takes all of it back.
#[test]
fn it_runs_on_every_slide_it_may_have_and_one_undo_takes_all_back() {
    let dir = tempfile::tempdir().unwrap();
    let script = format!(
        "grep -q '\"width\": 640' \"$PATINA_JOB_DIR/request.json\" && \
         {{ echo '{{\"error\": \"No tissue found\"}}'; exit 3; }}\n\
         echo run >> runs.txt\n{SCRIPT}"
    );
    let mut h = app(dir.path(), &script);
    let more = [("second.tif", 512), ("empty.tif", 640)];
    let more = more.map(|(name, width)| blank(dir.path(), name, width));
    run(&mut h, "project.add-slides", json!({ "paths": more }));
    checked(&mut h);
    sign_off(&mut h);
    let last = blank(dir.path(), "unsigned.tif", 512);
    run(&mut h, "project.add-slides", json!({ "paths": [last] }));
    checked(&mut h);
    let ids = slide_ids(&mut h);
    let case = json!({ "slides": [ids["second.tif"]], "pairs": { "Case": "P2" } });
    run(&mut h, "project.set-metadata", case);
    switch_on_and_allow(&mut h);
    let runs = || {
        let t = std::fs::read_to_string(dir.path().join("method/runs.txt")).unwrap();
        t.lines().count()
    };

    // The window says beforehand which slides it can't have, and why.
    h.get_by_label("All 4 slides of the project").click();
    h.run_steps(4);
    h.get_by_label("1 slide can't be used").click();
    h.run_steps(30);
    assert!(h.query_by_label("unsigned.tif").is_some());
    shot(&mut h, "many-before");
    h.get_by_label("Run on 3 slides").click();
    settle(&mut h);
    let st = run(&mut h, "method.status", json!({}));
    assert_eq!(st["state"], "done", "{st}");
    assert_eq!(st["slides"]["done"], 2, "{st}");
    assert_eq!(st["failed"][0]["slide_name"], "empty.tif", "{st}");
    assert_eq!(
        st["failed"][0]["why"], "Test method: No tissue found",
        "{st}"
    );
    assert_eq!(st["left_out"][0]["slide_name"], "unsigned.tif", "{st}");
    assert_eq!(runs(), 2);
    h.run_steps(4);
    shot(&mut h, "many-done");
    assert!(
        h.query_by_label(
            "Done on 2 slides, with the method's own settings. Unreviewed model output:"
        )
        .is_some()
    );
    assert!(h.query_by_label("1 slide failed").is_some());

    // On the open slide at once, and kept with the other.
    assert_eq!(layers(&mut h).len(), 2);
    let number = [("Places (places)".to_owned(), "1".to_owned())];
    assert_eq!(values(&mut h, &ids["plain.tif"]), number);
    assert_eq!(values(&mut h, &ids["second.tif"]), number);
    assert!(values(&mut h, &ids["empty.tif"]).is_empty());
    // Only a slide with a case has a patient to stand beside.
    let t = method_tables(&mut h);
    assert_eq!(t.len(), 1, "{t:?}");
    assert_eq!(t[0]["name"], "Test method 2", "{t:?}");
    let places = format!("measured:{}/Places", t[0]["id"].as_str().unwrap());
    let found = run(&mut h, "clinical.patients", json!({ "measured": [places] }));
    let m = &found["shown"][0]["measured"][0];
    assert_eq!(found["shown"][0]["id"], "P2", "{found}");
    assert_eq!(m["value"], "1", "{found}");
    assert_eq!(m["checked"], "no", "{found}");
    assert_eq!(m["image"], ids["second.tif"].as_str(), "{found}");

    // One change for all of it.
    run(&mut h, "edit.undo", json!({}));
    assert!(layers(&mut h).is_empty());
    assert!(values(&mut h, &ids["second.tif"]).is_empty());
    assert!(method_tables(&mut h).is_empty());
    // The window doesn't go on showing what is no longer there.
    std::thread::sleep(std::time::Duration::from_millis(2100));
    h.run_steps(4);
    assert!(
        h.query_by_label("The results of 2 slides were taken back since.")
            .is_some()
    );
    assert!(h.query_by_label("Places (places)").is_none());
    run(&mut h, "edit.redo", json!({}));
    assert_eq!(layers(&mut h).len(), 2);
    assert_eq!(values(&mut h, &ids["second.tif"]), number);
    assert_eq!(method_tables(&mut h).len(), 1);

    // An agent asks for the same again: nothing runs twice.
    let both = json!({ "id": "lab.test", "slides": [ids["plain.tif"], ids["second.tif"]] });
    try_as(&mut h, Source::Agent, "method.run", both).unwrap();
    settle(&mut h);
    let st = run(&mut h, "method.status", json!({}));
    assert_eq!(st["slides"]["from_an_earlier_run"], 2, "{st}");
    assert_eq!(st["results"][1]["numbers"][0]["value"], 1.0, "{st}");
    assert_eq!(runs(), 2);
    // Nor is there anything to undo but the run before.
    let undo = run(&mut h, "state.get", json!({}))["undo"].clone();
    assert_eq!(undo, "Run Test method on 2 slides");
    // A slide whose pixels turn out to be another size is run again.
    let size = json!({ "slide": ids["second.tif"], "pixel_size": 0.3 });
    run(&mut h, "project.update-slide", size);
    let both = json!({ "id": "lab.test", "slides": [ids["plain.tif"], ids["second.tif"]] });
    run(&mut h, "method.run", both);
    settle(&mut h);
    let st = run(&mut h, "method.status", json!({}));
    assert_eq!(st["slides"]["from_an_earlier_run"], 1, "{st}");
    assert_eq!(runs(), 3);
    // And with other outlines to read, the result may be another.
    let square = json!([[[10, 10], [60, 10], [60, 50], [10, 50], [10, 10]]]);
    run(
        &mut h,
        "objects.add",
        json!({ "geometry": { "type": "Polygon", "coordinates": square }, "class": "Tumor" }),
    );
    let both = json!({ "id": "lab.test", "slides": [ids["plain.tif"], ids["second.tif"]] });
    run(&mut h, "method.run", both);
    settle(&mut h);
    let st = run(&mut h, "method.status", json!({}));
    assert_eq!(st["slides"]["from_an_earlier_run"], 1, "{st}");
    assert_eq!(runs(), 4);
    let e = try_as(
        &mut h,
        Source::Agent,
        "method.run",
        json!({ "id": "lab.test", "slides": [ids["unsigned.tif"]] }),
    );
    assert!(e.unwrap_err().contains("nobody has signed off"));

    // The table can be copied, and says that it was.
    h.key_press(egui::Key::Escape);
    run(&mut h, "go.projects", json!({}));
    h.run_steps(4);
    h.get_by_label("Results").click();
    h.run_steps(4);
    h.get_by_label("Copy table").click();
    h.run_steps(3);
    assert!(h.query_by_label("Copied").is_some());
    shot(&mut h, "results-tab");

    // The slide library has the slides of every project, so nothing runs on
    // all of them.
    run(&mut h, "library.open", json!({}));
    settle(&mut h);
    let e = try_as(
        &mut h,
        Source::User,
        "method.run",
        json!({ "id": "lab.test", "all": true }),
    );
    assert!(e.unwrap_err().contains("Open a project first"));
    run(&mut h, "method.dialog", json!({}));
    h.run_steps(4);
    assert!(h.query_by_label_contains("Open a project first").is_some());
    assert!(h.query_by_label_contains("slides of the project").is_none());
    // Nor does it show another project's numbers there.
    assert!(
        h.query_by_label_contains("Unreviewed model output")
            .is_none()
    );
    shot(&mut h, "library");
}

/// A method that can't work at all doesn't try a thousand slides.
#[test]
fn a_run_ends_when_every_slide_fails_in_the_same_way() {
    let dir = tempfile::tempdir().unwrap();
    let script = "echo run >> runs.txt; echo '{\"error\": \"No module named torch\"}'; exit 1";
    let mut h = app(dir.path(), script);
    let more = ["b.tif", "c.tif", "d.tif", "e.tif"].map(|n| blank(dir.path(), n, 512));
    run(&mut h, "project.add-slides", json!({ "paths": more }));
    checked(&mut h);
    sign_off(&mut h);
    switch_on_and_allow(&mut h);
    let all = json!({ "id": "lab.test", "all": true });
    run(&mut h, "method.run", all);
    settle(&mut h);
    let st = run(&mut h, "method.status", json!({}));
    assert_eq!(st["state"], "failed", "{st}");
    assert_eq!(st["slides"]["failed"], 3, "{st}");
    assert_eq!(st["slides"]["waiting"], 2, "{st}");
    assert!(st["stopped"].as_str().unwrap().contains("in the same way"));
    assert!(method_tables(&mut h).is_empty());
}

/// Stop keeps what is finished, and the same run goes on from there.
/// Switching methods off stops it too.
#[test]
fn a_stopped_run_goes_on_where_it_ended() {
    let dir = tempfile::tempdir().unwrap();
    // The first slide is quick, the others signal that they have started
    // and wait until they are let go.
    let script = format!(
        "[ -e first ] && {{ touch running; while [ ! -e go ]; do sleep 0.05; done; }}\ntouch first\n{SCRIPT}"
    );
    let mut h = app(dir.path(), &script);
    let more = ["b.tif", "c.tif"].map(|n| blank(dir.path(), n, 512));
    run(&mut h, "project.add-slides", json!({ "paths": more }));
    checked(&mut h);
    sign_off(&mut h);
    switch_on_and_allow(&mut h);
    let all = json!({ "id": "lab.test", "all": true });
    let running = dir.path().join("method/running");
    let until = |h: &mut App, n: u64| {
        for _ in 0..2000 {
            h.step();
            let st = run(h, "method.status", json!({}));
            if st["slides"]["done"] == n && running.exists() && !st["slide"].is_null() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("{}", run(h, "method.status", json!({})));
    };
    run(&mut h, "method.run", all.clone());
    until(&mut h, 1);
    h.run_steps(3);
    shot(&mut h, "many-running");
    h.get_by_label("Stop").click();
    h.run_steps(2);
    settle(&mut h);
    let _ = std::fs::remove_file(&running);
    let st = run(&mut h, "method.status", json!({}));
    assert_eq!(st["state"], "cancelled", "{st}");
    assert_eq!(st["slides"]["done"], 1, "{st}");
    assert_eq!(st["slides"]["waiting"], 2, "{st}");
    // Who comes back to go on finds what they had chosen.
    h.get_by_label("All 3 slides of the project").click();
    h.run_steps(4);
    h.key_press(egui::Key::Escape);
    h.run_steps(4);
    assert!(h.query_by_label("Run on 3 slides").is_none());
    run(&mut h, "method.dialog", json!({}));
    h.run_steps(4);
    assert!(h.query_by_label("Run on 3 slides").is_some());

    run(&mut h, "method.run", all.clone());
    until(&mut h, 1);
    // Someone switches methods off: the slide that is running ends, and no
    // other is started.
    h.get_by_label("Allow outside methods in this Patina")
        .click();
    h.run_steps(4);
    std::fs::write(dir.path().join("method/go"), "").unwrap();
    settle(&mut h);
    let st = run(&mut h, "method.status", json!({}));
    assert_eq!(st["stopped"], "Outside methods were switched off.", "{st}");
    assert_eq!(st["slides"]["done"], 2, "{st}");
    assert_eq!(st["slides"]["failed"], 0, "{st}");
    assert_eq!(st["slides"]["from_an_earlier_run"], 1, "{st}");
    assert_eq!(st["slides"]["waiting"], 1, "{st}");
    let undo = run(&mut h, "state.get", json!({}))["undo"].clone();
    assert_eq!(undo, "Run Test method on 1 slide", "it takes back one");
}

/// Switching outside methods off while a slide is opening leaves it waiting
/// rather than counting it as failed (#1052, #1059).
#[test]
fn switching_methods_off_while_opening_leaves_slide_waiting() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = app(dir.path(), SCRIPT);
    let more = ["b.tif", "c.tif"].map(|n| blank(dir.path(), n, 512));
    run(&mut h, "project.add-slides", json!({ "paths": more }));
    checked(&mut h);
    sign_off(&mut h);
    switch_on_and_allow(&mut h);
    run(
        &mut h,
        "method.run",
        json!({ "id": "lab.test", "all": true }),
    );
    // One step picks the first slide and starts opening it in the background.
    h.step();
    // Switch outside methods off immediately, before the opened slide starts.
    Consent::load(&dir.path().join("config/outside-methods.json"))
        .unwrap()
        .set_enabled(false)
        .unwrap();
    settle(&mut h);
    let st = run(&mut h, "method.status", json!({}));
    assert_eq!(st["stopped"], "Outside methods were switched off.", "{st}");
    assert_eq!(st["slides"]["failed"], 0, "{st}");
    let done = st["slides"]["done"].as_u64().unwrap();
    let waiting = st["slides"]["waiting"].as_u64().unwrap();
    assert_eq!(done + waiting, 3, "{st}");
    assert!(waiting >= 2, "{st}");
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
