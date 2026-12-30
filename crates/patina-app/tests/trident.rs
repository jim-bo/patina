//! A Trident folder beside the viewer, on what Trident 0.3.2 itself wrote
//! for a small made-up slide: opening it brings the tissue outlines and the
//! patches, corrected outlines are saved back for it, and an agent asks
//! before it does that. See `docs/trident.md`.

use crate::common;

use std::path::{Path, PathBuf};
use std::sync::mpsc::channel;

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use patina_app::{AutomationCmd, Source, StartOptions, ViewerApp};
use serde_json::{Value, json};

type App = Harness<'static, ViewerApp>;

const FINE: &str = "20x_256px_0px_overlap";
const COARSE: &str = "10x_256px_64px_overlap";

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

fn run(h: &mut App, id: &str, args: Value) -> Value {
    let reply = h
        .state_mut()
        .invoke(id, &args, Source::User)
        .unwrap_or_else(|e| panic!("{id}: {e}"));
    settle(h);
    reply
}

fn count(h: &App) -> usize {
    h.state().annotations().map_or(0, |a| a.len())
}

fn shot(h: &mut App, name: &str) {
    if let Some(out) = std::env::var_os("PATINA_SCREENSHOT_DIR") {
        let out = PathBuf::from(out);
        std::fs::create_dir_all(&out).unwrap();
        if let Ok(img) = h.render() {
            img.save(out.join(name)).unwrap();
        }
    }
}

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let to = to.join(e.file_name());
        if e.path().is_dir() {
            copy(&e.path(), &to);
        } else {
            std::fs::copy(e.path(), to).unwrap();
        }
    }
}

/// The app with the slide `disc.svs` open, `size` pixels wide, and Trident's
/// folder for the one of 2048.
fn begin(dir: &Path, size: u32, agents_ask: bool) -> (App, PathBuf) {
    let slide = dir.join("disc.svs");
    let radius = f64::from(size) * 700.0 / 2048.0;
    patina_phi::synth::tissue_slide(&slide, size, radius, true, 0.5).unwrap();
    let folder = dir.join("trident-out");
    let fixture = "../patina-analysis/tests/fixtures/trident-0.3.2";
    copy(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join(fixture),
        &folder,
    );
    let options = StartOptions {
        config_dir: Some(dir.join("config")),
        target: Some(slide.to_string_lossy().into_owned()),
        agents_ask,
        attended: agents_ask,
        ..Default::default()
    };
    let mut h = Harness::builder()
        .with_size(egui::vec2(1280.0, 900.0))
        .with_pixels_per_point(1.0)
        .wgpu_setup(common::shared_gpu())
        .build_eframe(move |cc| ViewerApp::new(cc, options.clone()));
    settle(&mut h);
    (h, folder)
}

fn open(h: &mut App, folder: &Path) -> Value {
    run(h, "trident.open", json!({ "path": folder }))
}

#[test]
fn a_trident_folder_shows_its_outlines_and_patches() {
    let dir = tempfile::tempdir().unwrap();
    let (mut h, folder) = begin(dir.path(), 2048, false);
    let s = open(&mut h, &folder);
    assert_eq!(s["outlines_added"], 1, "{s}");
    assert_eq!(s["slide"]["name"], "disc", "{s}");
    assert_eq!(s["slide"]["found_with"]["segmenter"], "otsu", "{s}");
    assert_eq!(count(&h), 1);
    shot(&mut h, "trident-coarse.png");

    // Choosing the other patches in the window.
    assert!(
        h.query_by_label("Found by Trident 0.3.2 with otsu, confidence 0.4, holes filled.")
            .is_some()
    );
    run(&mut h, "trident.show", json!({ "patches": FINE }));
    let s = run(&mut h, "trident.status", json!({}));
    let p = &s["slide"]["patches"];
    assert_eq!((&p["folder"], &p["count"]), (&json!(FINE), &json!(32)));
    assert_eq!(p["encoders"], json!(["kaiko-vits16"]));
    assert_eq!(p["older_than_outlines"], false);
    assert!(
        h.query_by_label("Described by kaiko-vits16.").is_some(),
        "the window says which encoder"
    );
    shot(&mut h, "trident-fine.png");

    // Opened again, the outlines are not added twice; undo takes them away,
    // and the window brings them back.
    assert_eq!(open(&mut h, &folder)["outlines_added"], 0);
    run(&mut h, "edit.undo", json!({}));
    assert_eq!(count(&h), 0);
    h.get_by_label("Show the outlines").click();
    settle(&mut h);
    assert_eq!(count(&h), 1);

    run(&mut h, "trident.close", json!({}));
    assert_eq!(count(&h), 1, "the outlines stay");
    assert!(h.query_by_label("Save corrected outlines").is_none());
}

#[test]
fn corrected_outlines_go_back_to_trident() {
    let dir = tempfile::tempdir().unwrap();
    let (mut h, folder) = begin(dir.path(), 2048, false);
    open(&mut h, &folder);
    let file = folder.join("contours_geojson/disc.geojson");
    let theirs = std::fs::read(&file).unwrap();

    // The person draws a second piece of tissue that Trident missed.
    run(
        &mut h,
        "objects.add",
        json!({"rectangle": [40, 40, 200, 160], "class": "Tissue"}),
    );
    h.get_by_label("Save corrected outlines").click();
    settle(&mut h);
    let saved: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(saved["features"].as_array().map(Vec::len), Some(2));
    let kept = file.with_file_name("disc.geojson.before-patina");
    assert_eq!(std::fs::read(kept).unwrap(), theirs);
    assert!(
        h.query_by_label("The outlines were changed after these patches were made.")
            .is_some()
    );
    shot(&mut h, "trident-saved.png");
    let s = run(&mut h, "trident.show", json!({ "patches": COARSE }));
    assert_eq!(s["slide"]["patches"]["older_than_outlines"], true, "{s}");
}

/// The same name is not enough: outlines drawn on another slide would be
/// wrong without anyone seeing why.
#[test]
fn another_slide_of_the_same_name_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let (mut h, folder) = begin(dir.path(), 1024, false);
    let args = json!({ "path": folder });
    let e = h.state_mut().invoke("trident.open", &args, Source::User);
    let e = e.unwrap_err();
    assert!(e.contains("another slide of this name"), "{e}");
    settle(&mut h);
    assert_eq!(count(&h), 0);
    let s = run(&mut h, "trident.status", json!({}));
    assert_eq!(s["slide"]["patches"], Value::Null, "{s}");
}

#[test]
fn an_agent_asks_before_it_saves_outlines() {
    let dir = tempfile::tempdir().unwrap();
    let (mut h, folder) = begin(dir.path(), 2048, true);
    open(&mut h, &folder);
    let file = folder.join("contours_geojson/disc.geojson");
    let theirs = std::fs::read(&file).unwrap();
    let agent = h.state_mut().agent_channel();
    let (tx, rx) = channel();
    let save = AutomationCmd::Run("trident.export-outlines".into(), json!({}));
    agent.send((save, Some(tx.into()))).unwrap();
    h.run_steps(10);
    assert!(rx.try_recv().is_err(), "it waits for an answer");
    assert_eq!(std::fs::read(&file).unwrap(), theirs);
    shot(&mut h, "trident-agent.png");
    h.get_by_label("Don't write it").click();
    h.run_steps(10);
    assert!(rx.try_recv().unwrap().contains("The person said no"));
    assert_eq!(std::fs::read(&file).unwrap(), theirs);
}
