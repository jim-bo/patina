//! Sets of cells kept beside the current ones: a run by another model keeps
//! the earlier cells, and sets can be switched, renamed, compared and
//! removed, each with Undo, and are there when the project opens again.

use crate::common;

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use patina_app::{Source, StartOptions, ViewerApp};
use serde_json::{Value, json};

const SIZE: egui::Vec2 = egui::vec2(1280.0, 800.0);

fn harness(config: &std::path::Path, project: Option<&str>) -> Harness<'static, ViewerApp> {
    let models = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../patina-analysis/tests/fixtures"
    );
    let options = StartOptions {
        models: vec![models.into()],
        config_dir: Some(config.to_owned()),
        project: project.map(str::to_owned),
        ..Default::default()
    };
    Harness::builder()
        .with_size(SIZE)
        .with_pixels_per_point(1.0)
        .wgpu_setup(common::shared_gpu())
        .build_eframe(move |cc| ViewerApp::new(cc, options))
}

fn settle(h: &mut Harness<'_, ViewerApp>) {
    for _ in 0..6000 {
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
    let done = h.state_mut().invoke(id, &args, Source::User);
    done.unwrap_or_else(|e| panic!("{id}: {e}"))
}

/// The current cells, then the kept sets, each with its name and size.
fn sets(h: &mut Harness<'_, ViewerApp>) -> Vec<(String, u64)> {
    let v = run(h, "cellsets.list", json!({}));
    let one = |s: &Value| {
        (
            s["name"].as_str().unwrap().to_owned(),
            s["cells"].as_u64().unwrap(),
        )
    };
    let kept = v["kept"].as_array().unwrap().iter().map(one);
    v["current"]
        .as_object()
        .map(|_| one(&v["current"]))
        .into_iter()
        .chain(kept)
        .collect()
}

fn named(want: &[(&str, u64)]) -> Vec<(String, u64)> {
    want.iter().map(|(n, c)| ((*n).to_owned(), *c)).collect()
}

/// Square cells at these places, as GeoJSON.
fn squares(at: &[(f64, f64, &str)]) -> Value {
    let features = at.iter().map(|(x, y, class)| {
        json!({
            "type": "Feature",
            "geometry": { "type": "Polygon", "coordinates": [[
                [x - 8.0, y - 8.0], [x + 8.0, y - 8.0], [x + 8.0, y + 8.0], [x - 8.0, y + 8.0], [x - 8.0, y - 8.0],
            ]] },
            "properties": { "objectType": "detection", "classification": { "name": class } },
        })
    });
    json!({ "type": "FeatureCollection", "features": features.collect::<Vec<_>>() })
}

fn open(h: &mut Harness<'_, ViewerApp>) {
    let slides = run(h, "project.list-slides", json!({}));
    let id = slides["slides"][0]["id"].clone();
    run(h, "project.open-slide", json!({ "slide": id }));
    settle(h);
}

fn new_project(h: &mut Harness<'_, ViewerApp>) {
    settle(h);
    run(h, "project.new", json!({ "name": "Sets" }));
    let slides = json!({ "paths": ["patina:demo-multiplex"] });
    run(h, "project.add-slides", slides);
    open(h);
}

#[test]
fn sets_are_switched_renamed_compared_and_undone() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = harness(dir.path(), None);
    new_project(&mut h);
    assert_eq!(sets(&mut h), []);

    let a = squares(&[
        (1000.0, 1000.0, "Tumor"),
        (2000.0, 1000.0, "Tumor"),
        (3000.0, 1000.0, "Tumor"),
    ]);
    let b = squares(&[(1003.0, 1000.0, "Tumor"), (2000.0, 1002.0, "Stroma")]);
    run(
        &mut h,
        "cellsets.add",
        json!({ "name": "Model A", "cells": a }),
    );
    run(
        &mut h,
        "cellsets.add",
        json!({ "name": "Model B", "cells": b }),
    );
    assert_eq!(sets(&mut h), named(&[("Model A", 3), ("Model B", 2)]));
    assert_eq!(run(&mut h, "detections.summary", json!({}))["count"], 0);

    // With no current cells there is nothing to keep; then the two swap.
    run(&mut h, "cellsets.use", json!({ "id": "model-a" }));
    assert_eq!(sets(&mut h), named(&[("Model A", 3), ("Model B", 2)]));
    assert_eq!(run(&mut h, "detections.summary", json!({}))["count"], 3);

    let c = run(
        &mut h,
        "cellsets.compare",
        json!({ "id": "model-b", "select": "only_current" }),
    );
    let n = |k: &str| c[k].as_u64().unwrap();
    assert_eq!(
        (n("both"), n("only_current"), n("only_kept")),
        (2, 1, 0),
        "{c}"
    );
    assert_eq!(c["area_known"], false);
    assert_eq!(h.state().state_json()["selected_cells"], 1);
    // Model A has nothing that only B found. The other way round it does.
    run(&mut h, "cellsets.use", json!({ "id": "model-b" }));
    let differ = json!({ "id": "model-a", "select": "only_kept" });
    assert_eq!(run(&mut h, "cellsets.compare", differ)["only_kept"], 1);
    let kept = run(&mut h, "cellsets.list", json!({}))["kept"][0].clone();
    assert_eq!(
        (&kept["visible"], &kept["shown"]),
        (&json!(true), &json!(1))
    );
    run(&mut h, "cellsets.use", json!({ "id": "model-a" }));

    run(
        &mut h,
        "cellsets.set",
        json!({ "id": "model-b", "visible": true }),
    );
    h.run_steps(3);

    run(&mut h, "cellsets.use", json!({ "id": "model-b" }));
    assert_eq!(sets(&mut h), named(&[("Model B", 2), ("Model A", 3)]));
    // What is done to the current cells goes with them.
    run(&mut h, "cellsets.rename", json!({ "name": "B, checked" }));
    run(&mut h, "cellsets.use", json!({ "id": "model-a" }));
    assert_eq!(sets(&mut h), named(&[("Model A", 3), ("B, checked", 2)]));

    for want in [
        [("B, checked", 2), ("Model A", 3)],
        [("Model B", 2), ("Model A", 3)],
        [("Model A", 3), ("Model B", 2)],
    ] {
        run(&mut h, "edit.undo", json!({}));
        assert_eq!(sets(&mut h), named(&want));
    }
    run(&mut h, "edit.redo", json!({}));
    assert_eq!(sets(&mut h), named(&[("Model B", 2), ("Model A", 3)]));

    run(
        &mut h,
        "cellsets.rename",
        json!({ "id": "model-a", "name": "First" }),
    );
    run(&mut h, "cellsets.keep", json!({}));
    assert_eq!(
        sets(&mut h),
        named(&[("Model B", 2), ("First", 3), ("Model B, copy", 2)])
    );
    let ids = run(&mut h, "cellsets.list", json!({}));
    let copy = ids["kept"][1]["id"].clone();
    run(&mut h, "cellsets.remove", json!({ "id": copy }));
    run(&mut h, "cellsets.remove", json!({ "id": "first" }));
    run(&mut h, "edit.undo", json!({}));
    let want = named(&[("Model B", 2), ("First", 3)]);
    assert_eq!(sets(&mut h), want);
    run(&mut h, "project.close", json!({}));
    settle(&mut h);
    drop(h);

    let mut h = harness(dir.path(), Some("Sets"));
    settle(&mut h);
    open(&mut h);
    assert_eq!(sets(&mut h), want);
    run(&mut h, "cellsets.use", json!({ "id": "first" }));
    assert_eq!(sets(&mut h), named(&[("First", 3), ("Model B", 2)]));
    let s = run(&mut h, "detections.summary", json!({}));
    assert_eq!(s["classes"]["Tumor"], 3, "{s}");
}

#[test]
fn another_models_run_keeps_the_cells_from_before() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = harness(dir.path(), None);
    new_project(&mut h);
    let mine = squares(&[(21_000.0, 16_000.0, "Tumor"), (100.0, 100.0, "Tumor")]);
    run(
        &mut h,
        "cellsets.add",
        json!({ "name": "Mine", "cells": mine }),
    );
    run(&mut h, "cellsets.use", json!({ "id": "mine" }));

    let detect = json!({ "detector": "tiny-stardist", "rect": [20_000, 15_000, 4_000, 3_000] });
    run(&mut h, "analysis.detect", detect.clone());
    settle(&mut h);
    let after = sets(&mut h);
    assert_eq!(after.len(), 2, "{after:?}");
    assert_eq!(after[1], ("Mine".to_owned(), 2));
    assert!(after[0].1 > 2);
    // The same model again: nothing of another's is lost.
    run(&mut h, "analysis.detect", detect);
    settle(&mut h);
    assert_eq!(sets(&mut h).len(), 2);

    run(&mut h, "edit.undo", json!({}));
    run(&mut h, "edit.undo", json!({}));
    assert_eq!(
        sets(&mut h),
        named(&[("Mine", 2)]),
        "one step took both back"
    );
    run(&mut h, "edit.redo", json!({}));
    assert_eq!(sets(&mut h), after);
}

#[test]
fn the_panel_lists_the_sets() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = harness(dir.path(), None);
    new_project(&mut h);
    let cells = squares(&[(1000.0, 1000.0, "Tumor"), (2000.0, 1000.0, "Tumor")]);
    run(
        &mut h,
        "cellsets.add",
        json!({ "name": "Model A", "cells": cells }),
    );
    h.get_by_label("Cells").click();
    settle(&mut h);
    let _ = h.get_by_label("Sets of cells");
    h.get_by_label("Switch to Model A").click();
    settle(&mut h);
    assert_eq!(sets(&mut h), named(&[("Model A", 2)]));
    h.get_by_label("Keep a copy").click();
    settle(&mut h);
    h.get_by_label_contains("with the current cells").click();
    settle(&mut h);
    let _ = h.get_by_label("In both: 2 cells");
    if let Some(to) = std::env::var_os("PATINA_LOOK") {
        h.render().unwrap().save(to).unwrap();
    }
}
