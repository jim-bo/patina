//! First-class prediction layers (`PredictionMap` + `ScoredPoints`) in the
//! headless viewer: `predictions.*` commands, "Top tiles" viewport jump,
//! `A - B` comparison, GeoJSON/CSV export, Undo/Redo, and project persistence.

use crate::common;

use egui_kittest::Harness;
use patina_app::{Source, StartOptions, ViewerApp};
use serde_json::{Value, json};

const SIZE: egui::Vec2 = egui::vec2(1280.0, 800.0);

fn harness() -> Harness<'static, ViewerApp> {
    Harness::builder()
        .with_size(SIZE)
        .with_pixels_per_point(1.0)
        .wgpu_setup(common::shared_gpu())
        .build_eframe(|cc| ViewerApp::new(cc, StartOptions::default()))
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
        .invoke(id, &args, Source::User)
        .unwrap_or_else(|e| panic!("{id}: {e}"))
}

#[test]
fn prediction_layers_commands_undo_and_persistence() {
    let dir = tempfile::tempdir().unwrap();
    let project_path = dir
        .path()
        .join("preds.patina")
        .to_string_lossy()
        .into_owned();
    let mut h = harness();
    settle(&mut h);

    run(
        &mut h,
        "project.new",
        json!({ "path": project_path, "name": "Predictions" }),
    );
    run(
        &mut h,
        "project.add-slides",
        json!({ "paths": ["patina:demo"] }),
    );
    let slides = run(&mut h, "project.list-slides", json!({}));
    let slide_id = slides["slides"][0]["id"].as_str().unwrap().to_owned();
    run(&mut h, "project.open-slide", json!({ "slide": slide_id }));
    settle(&mut h);

    // 1. Add two PredictionMap layers + one ScoredPoints layer.
    let a = run(
        &mut h,
        "predictions.add",
        json!({
            "id": "model-a",
            "name": "Model A",
            "kind": "map",
            "channels": ["Tumour", "Stroma"],
            "tiles": [
                [1000, 1000, 256, 256],
                [1256, 1000, 256, 256],
                [1000, 1256, 256, 256]
            ],
            "values": [0.2, 0.8, 0.95, 0.05, 0.5, 0.5],
            "provenance": { "method": "conch-probe", "version": "v1" }
        }),
    );
    assert_eq!(a["id"], "model-a");
    assert_eq!(a["count"], 3);
    assert_eq!(a["provenance"]["reviewed"], false);

    run(
        &mut h,
        "predictions.add",
        json!({
            "id": "model-b",
            "name": "Model B",
            "kind": "map",
            "channels": ["Tumour"],
            "tiles": [
                [1000, 1000, 256, 256],
                [1256, 1000, 256, 256],
                [1000, 1256, 256, 256]
            ],
            "values": [0.4, 0.55, 0.5],
            "provenance": { "method": "uni-probe", "version": "v2" }
        }),
    );

    run(
        &mut h,
        "predictions.add",
        json!({
            "id": "mitoses",
            "name": "Mitotic figures",
            "kind": "points",
            "points": [
                { "x": 2000, "y": 2100, "score": 0.92, "class": "Mitosis" },
                { "x": 3000, "y": 3100, "score": 0.65, "class": "Mitosis" }
            ],
            "provenance": { "method": "mitosis-net" }
        }),
    );

    let list = run(&mut h, "predictions.list", json!({}));
    assert_eq!(list["layers"].as_array().unwrap().len(), 3);
    assert_eq!(list["visible"], true);

    // Paint a frame so GPU texture rasterization & point rendering execute.
    h.run_steps(3);

    // 2. Adjust display settings via predictions.set.
    let updated = run(
        &mut h,
        "predictions.set",
        json!({
            "id": "model-a",
            "opacity": 0.75,
            "colormap": "magma",
            "threshold": 0.3
        }),
    );
    assert_eq!(updated["display"]["colormap"], "magma");
    assert!((updated["display"]["opacity"].as_f64().unwrap() - 0.75).abs() < 1e-4);
    h.run_steps(2);

    // 3. Top tiles jump moves viewport center to the highest-scoring tile (1256 + 128, 1000 + 128).
    let top = run(
        &mut h,
        "predictions.top",
        json!({ "id": "model-a", "index": 0 }),
    );
    assert_eq!(top["jumped"]["index"], 1);
    let state = h.state().state_json();
    let center = state["center"].as_array().unwrap();
    assert!((center[0].as_f64().unwrap() - 1384.0).abs() < 1.0);
    assert!((center[1].as_f64().unwrap() - 1128.0).abs() < 1.0);

    // 4. Compare A - B creates a diverging difference layer.
    let diff = run(
        &mut h,
        "predictions.compare",
        json!({ "a": "model-a", "b": "model-b", "id": "diff-ab" }),
    );
    assert_eq!(diff["id"], "diff-ab");
    assert_eq!(diff["display"]["colormap"], "diverging");
    assert_eq!(diff["count"], 3);
    // One map shows at a time, unless someone turns on another.
    let shown = |h: &mut Harness<'_, ViewerApp>| -> Vec<String> {
        let l = run(h, "predictions.list", json!({}));
        let l = l["layers"].as_array().unwrap().clone();
        l.iter()
            .filter(|l| l["visible"] == true)
            .map(|l| l["id"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(shown(&mut h), ["diff-ab", "mitoses"]);
    // The largest difference comes first, whichever way it goes: 0.2 − 0.4 is
    // the lowest value, but further from zero than 0.5 − 0.5.
    let top = run(&mut h, "predictions.top", json!({ "id": "diff-ab" }));
    let order: Vec<u64> = top["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["index"].as_u64().unwrap())
        .collect();
    assert_eq!(order, [1, 0, 2]);
    // The cut-off leaves out what it hides.
    let set = json!({ "id": "mitoses", "threshold": 0.8 });
    assert_eq!(run(&mut h, "predictions.set", set)["shown"], 1);
    let top = run(
        &mut h,
        "predictions.top",
        json!({ "id": "mitoses", "index": 1 }),
    );
    assert_eq!(top["jumped"]["rank"], 0);

    // 5. Export GeoJSON (inline) and CSV (to disk).
    let gj = run(
        &mut h,
        "predictions.export",
        json!({ "id": "diff-ab", "format": "geojson" }),
    );
    assert_eq!(gj["data"]["type"], "FeatureCollection");
    assert_eq!(gj["data"]["features"].as_array().unwrap().len(), 3);

    let csv_path = dir.path().join("mitoses.csv");
    let exp = run(
        &mut h,
        "predictions.export",
        json!({
            "id": "mitoses",
            "format": "csv",
            "path": csv_path.to_string_lossy()
        }),
    );
    assert!(exp["bytes"].as_u64().unwrap() > 20);
    let csv_text = std::fs::read_to_string(&csv_path).unwrap();
    assert!(csv_text.contains("2000,2100,0.92,Mitosis"));

    // 6. Remove a layer, then Undo restores it, and Redo removes it again.
    run(&mut h, "predictions.remove", json!({ "id": "diff-ab" }));
    assert_eq!(shown(&mut h), ["mitoses", "model-a"]);
    assert_eq!(
        run(&mut h, "predictions.list", json!({}))["layers"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    run(&mut h, "edit.undo", json!({}));
    assert_eq!(
        run(&mut h, "predictions.list", json!({}))["layers"]
            .as_array()
            .unwrap()
            .len(),
        4
    );
    run(&mut h, "edit.redo", json!({}));
    assert_eq!(
        run(&mut h, "predictions.list", json!({}))["layers"]
            .as_array()
            .unwrap()
            .len(),
        3
    );

    // 7. Reopening the slide in a fresh viewer reloads all 3 persisted layers.
    drop(h);
    let mut h2 = harness();
    settle(&mut h2);
    run(&mut h2, "project.open", json!({ "path": project_path }));
    run(&mut h2, "project.open-slide", json!({ "slide": slide_id }));
    settle(&mut h2);

    let reloaded = run(&mut h2, "predictions.list", json!({}));
    let ids: Vec<&str> = reloaded["layers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, vec!["mitoses", "model-a", "model-b"]);
    assert_eq!(reloaded["layers"][1]["visible"], true);
    assert_eq!(reloaded["layers"][2]["visible"], false, "one map at a time");
    let reloaded_a = reloaded["layers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["id"] == "model-a")
        .unwrap();
    // How a layer is shown is each window's own: the stored one is as saved.
    assert_eq!(reloaded_a["display"]["colormap"], "viridis");
}

/// A layer saved elsewhere, as a notebook does, is never put back to what a
/// window still shows: not by changing its look, nor by Undo or Remove.
#[test]
fn a_newer_layer_saved_elsewhere_is_kept() {
    use patina_core::ProjectStore as _;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("shared.patina");
    let mut h = harness();
    settle(&mut h);
    run(
        &mut h,
        "project.new",
        json!({ "path": path.to_string_lossy(), "name": "Shared" }),
    );
    run(
        &mut h,
        "project.add-slides",
        json!({ "paths": ["patina:demo"] }),
    );
    let slides = run(&mut h, "project.list-slides", json!({}));
    let slide = slides["slides"][0]["id"].as_str().unwrap().to_owned();
    run(&mut h, "project.open-slide", json!({ "slide": slide }));
    settle(&mut h);
    let layer = |v: f32| json!({ "name": "Score", "tiles": [[0, 0, 256, 256]], "values": [v] });
    run(&mut h, "predictions.add", layer(0.1));

    let elsewhere = patina_project::LocalStore::open(&path, "notebook").unwrap();
    let p = elsewhere.id().to_owned();
    let newer = patina_core::PredictionLayer::from_json(&layer(0.8), None).unwrap();
    let saved = elsewhere.save_prediction(&p, &slide, "score", Some(newer.encode()));
    pollster::block_on(saved).unwrap();
    let stored = || {
        let bytes = pollster::block_on(elsewhere.load_prediction(&p, &slide, "score"));
        let bytes = bytes.unwrap().expect("still there");
        let l = patina_core::PredictionLayer::decode(&bytes).unwrap();
        l.to_json()["values"][0].as_f64().unwrap()
    };
    run(
        &mut h,
        "predictions.set",
        json!({ "id": "score", "opacity": 0.3 }),
    );
    assert!(stored() > 0.7, "a change of look");
    let e = h.state_mut().invoke(
        "predictions.remove",
        &json!({ "id": "score" }),
        Source::User,
    );
    assert!(e.unwrap_err().contains("changed elsewhere"));
    let _ = h.state_mut().invoke("edit.undo", &json!({}), Source::User);
    assert!(stored() > 0.7, "Undo");
}

/// A layer that can't be shown is refused, one off the slide says so, and a
/// removed one comes back from the trash into the open slide.
#[test]
fn a_layer_off_the_slide_says_so_and_a_removed_one_is_in_the_trash() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("p.patina");
    let mut h = harness();
    settle(&mut h);
    let new = json!({ "path": path.to_string_lossy(), "name": "P" });
    run(&mut h, "project.new", new);
    let paths = json!({ "paths": ["patina:demo"] });
    let first = run(&mut h, "project.add-slides", paths.clone());
    assert_eq!(
        (&first["added"], &first["existing"]),
        (&json!(1), &json!(0))
    );
    let again = run(&mut h, "project.add-slides", paths);
    assert_eq!(
        (&again["added"], &again["existing"]),
        (&json!(0), &json!(1))
    );
    let slides = run(&mut h, "project.list-slides", json!({}));
    let slide = slides["slides"][0]["id"].clone();
    run(&mut h, "project.open-slide", json!({ "slide": slide }));
    settle(&mut h);

    let layer = |t: Value| json!({ "name": "Score", "tiles": t, "values": [0.5, 0.6] });
    let mut bad = layer(json!([[0, 0, 256, 256], [256, 0, 256, 256]]));
    bad["display"] = json!({ "opacity": 55 });
    let e = h.state_mut().invoke("predictions.add", &bad, Source::User);
    assert!(e.unwrap_err().contains("0 to 1"));
    let far = 10_000_000;
    let half = layer(json!([[0, 0, 256, 256], [far, 0, 256, 256]]));
    let said = run(&mut h, "predictions.add", half);
    assert_eq!(said["outside"], "partly", "{said}");
    assert_eq!(said["outside_count"], 1);
    let set = json!({ "id": "score", "range": [1, 0] });
    let e = h.state_mut().invoke("predictions.set", &set, Source::User);
    assert!(e.unwrap_err().contains("max"));

    run(&mut h, "predictions.remove", json!({ "id": "score" }));
    let trash = run(&mut h, "project.trash", json!({}));
    assert_eq!(trash[0]["kind"], "prediction", "{trash}");
    let id = trash[0]["id"].clone();
    run(&mut h, "project.restore", json!({ "entry": id }));
    let list = run(&mut h, "predictions.list", json!({}));
    assert_eq!(list["layers"][0]["name"], "Score", "{list}");
    // Back already, so there is nothing for Undo to complain of.
    run(&mut h, "edit.undo", json!({}));

    // Two maps are showing. One goes and comes back, and both still are.
    let mut other = layer(json!([[0, 0, 256, 256], [256, 0, 256, 256]]));
    other["name"] = json!("Other");
    run(&mut h, "predictions.add", other);
    let show = json!({ "id": "score", "visible": true });
    run(&mut h, "predictions.set", show);
    let showing = |h: &mut _| {
        let list = run(h, "predictions.list", json!({}));
        let all = list["layers"].as_array().unwrap().clone();
        let on = |l: &Value| l["visible"] == true;
        all.iter().filter(|l| on(l)).count()
    };
    assert_eq!(showing(&mut h), 2);
    run(&mut h, "predictions.remove", json!({ "id": "other" }));
    let said = h.state().notice().unwrap_or_default().to_owned();
    assert_eq!(said, "Moved Other to the trash");
    assert_eq!(showing(&mut h), 1);
    run(&mut h, "edit.undo", json!({}));
    assert_eq!(showing(&mut h), 2);
}
