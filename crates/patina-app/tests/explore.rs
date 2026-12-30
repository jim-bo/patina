//! Explore (Phase 8) in the app: the shared cell selection and its scopes,
//! populations, statistics, embeddings, density maps, and brushing in the
//! linked plots.
//!
//! Cells come from the multiplex demo slide, detected with the tiny
//! fixed-weight model from `crates/patina-analysis/tests/fixtures` and
//! measured per compartment, as in `tests/multiplex.rs`.

use crate::common;

use egui::Pos2;
use egui_kittest::kittest::Queryable;
use egui_kittest::{Harness, SnapshotOptions};
use patina_app::{Source, StartOptions, ViewerApp};
use serde_json::{Value, json};

const SIZE: egui::Vec2 = egui::vec2(1280.0, 800.0);

/// A 3000 x 2000 pixel rectangle of the multiplex demo inside tissue.
const RECT: [f64; 4] = [11_000.0, 1_000.0, 3_000.0, 2_000.0];

fn harness() -> Harness<'static, ViewerApp> {
    let models =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../patina-analysis/tests/fixtures");
    let options = StartOptions {
        demo_multiplex: true,
        models: vec![models],
        ..Default::default()
    };
    Harness::builder()
        .with_size(SIZE)
        .with_pixels_per_point(1.0)
        .wgpu_setup(common::shared_gpu())
        .build_eframe(move |cc| ViewerApp::new(cc, options))
}

fn settle(h: &mut Harness<'_, ViewerApp>) {
    for _ in 0..12_000 {
        h.step();
        if h.state().is_settled() && !h.state().automation_busy() {
            h.run_steps(4);
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    panic!("viewer did not settle: {}", h.state().state_json());
}

fn snapshot(h: &mut Harness<'_, ViewerApp>, name: &str) {
    if cfg!(target_os = "linux") && std::env::var_os("PATINA_SKIP_SNAPSHOTS").is_none() {
        let opts = SnapshotOptions::new()
            .threshold(2.0)
            .max_failed_pixels((SIZE.x * SIZE.y * 0.002) as usize);
        h.snapshot_options(name, &opts);
    } else {
        let _ = h.render();
    }
}

fn run(h: &mut Harness<'_, ViewerApp>, id: &str, args: Value) -> Value {
    h.state_mut()
        .invoke(id, &args, Source::Agent)
        .unwrap_or_else(|e| panic!("{id}: {e}"))
}

fn fails(h: &mut Harness<'_, ViewerApp>, id: &str, args: Value) -> String {
    match h.state_mut().invoke(id, &args, Source::Agent) {
        Ok(v) => panic!("{id} should fail, got {v}"),
        Err(e) => e,
    }
}

/// Detect and measure cells; returns the cell count.
fn cells(h: &mut Harness<'_, ViewerApp>) -> usize {
    settle(h);
    let started = run(
        h,
        "analysis.detect",
        json!({ "detector": "tiny-stardist", "rect": RECT }),
    );
    assert_eq!(started["state"], "running", "{started}");
    settle(h);
    let started = run(h, "multiplex.measure", json!({ "stats": ["mean"] }));
    assert_eq!(started["task"], "measure", "{started}");
    settle(h);
    let status = run(h, "analysis.status", json!({}));
    assert_eq!(status["state"], "done", "{status}");
    run(h, "detections.summary", json!({}))["count"]
        .as_u64()
        .unwrap() as usize
}

/// Every row of the table, with the given measurements.
fn table(h: &mut Harness<'_, ViewerApp>, columns: &[&str]) -> Vec<Value> {
    let mut rows = Vec::new();
    loop {
        let t = run(
            h,
            "detections.table",
            json!({"offset": rows.len(), "limit": 1000, "columns": columns}),
        );
        let page = t["rows"].as_array().unwrap().clone();
        if page.is_empty() {
            return rows;
        }
        rows.extend(page);
    }
}

fn selected(h: &mut Harness<'_, ViewerApp>) -> usize {
    run(h, "selection.get", json!({}))["count"]
        .as_u64()
        .unwrap() as usize
}

#[test]
fn selection_scopes_populations_stats_embeddings_and_density() {
    let mut h = harness();
    let n = cells(&mut h);
    assert!(n > 200, "{n} cells");
    let cd8 = "Cell: CD8 mean";
    let rows = table(&mut h, &[cd8, "Cell: CD3 mean"]);
    assert_eq!(rows.len(), n);
    let val = |r: &Value, c: &str| r["measurements"][c].as_f64().unwrap_or(f64::NAN);

    // A measurement range, checked against the table.
    let t = {
        let mut v: Vec<f64> = rows.iter().map(|r| val(r, cd8)).collect();
        v.sort_by(f64::total_cmp);
        v[v.len() * 3 / 4]
    };
    let want = rows.iter().filter(|r| val(r, cd8) >= t).count();
    let s = run(&mut h, "selection.set", json!({"column": cd8, "min": t}));
    assert_eq!(s["count"], want, "{s}");
    assert_eq!(selected(&mut h), want);
    assert_eq!(run(&mut h, "state.get", json!({}))["selected_cells"], want);

    // Set operations.
    let s = run(
        &mut h,
        "selection.set",
        json!({"column": "Cell: CD3 mean", "min": t, "op": "intersect"}),
    );
    let both = rows
        .iter()
        .filter(|r| val(r, cd8) >= t && val(r, "Cell: CD3 mean") >= t)
        .count();
    assert_eq!(s["count"], both);
    run(
        &mut h,
        "selection.set",
        json!({"indices": [0, 1, 2], "op": "add"}),
    );
    assert!(selected(&mut h) >= both);
    run(
        &mut h,
        "selection.set",
        json!({"indices": [0, 1, 2], "op": "remove"}),
    );
    run(&mut h, "selection.invert", json!({}));
    let inv = selected(&mut h);
    run(&mut h, "selection.invert", json!({}));
    assert_eq!(inv + selected(&mut h), n);
    assert!(fails(&mut h, "selection.set", json!({"op": "xor"})).contains("unknown op"));
    assert!(fails(&mut h, "selection.set", json!({"column": "nope"})).contains("nope"));

    // Scopes: the selection, the slide, the view and an annotation.
    run(&mut h, "selection.set", json!({"column": cd8, "min": t}));
    let sum = run(
        &mut h,
        "stats.summary",
        json!({"scope": "selection", "columns": ["Cell: * mean"]}),
    );
    assert_eq!(sum["cells"], want, "{sum}");
    let c = sum["columns"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["column"] == cd8)
        .unwrap()
        .clone();
    assert!(c["min"].as_f64().unwrap() >= t, "{c}");
    let all = run(
        &mut h,
        "stats.summary",
        json!({"scope": "slide", "columns": [cd8]}),
    );
    assert_eq!(all["cells"], n);
    run(&mut h, "view.fit", json!({}));
    let view = run(
        &mut h,
        "stats.summary",
        json!({"scope": "view", "columns": [cd8]}),
    );
    assert_eq!(view["cells"], n, "the whole slide is in view");
    let left = run(
        &mut h,
        "objects.add",
        json!({"rectangle": [RECT[0], RECT[1], RECT[2] / 2.0, RECT[3]], "name": "Left"}),
    );
    let in_left = rows
        .iter()
        .filter(|r| r["centroid"][0].as_f64().unwrap() <= RECT[0] + RECT[2] / 2.0)
        .count();
    let a = run(
        &mut h,
        "stats.summary",
        json!({"scope": {"annotation": left["id"]}, "columns": [cd8], "group_by": "class"}),
    );
    assert_eq!(a["cells"], in_left, "{a}");
    assert!(a["by_class"].is_object());
    // The selected annotation, too.
    let s = run(&mut h, "selection.set", json!({"scope": "annotation"}));
    assert_eq!(s["count"], in_left);
    assert!(fails(&mut h, "stats.summary", json!({"scope": "lens"})).contains("lens is off"));

    // Brushing on the slide: selection mode's shapes select cells too.
    let r = run(
        &mut h,
        "objects.select-in",
        json!({"rectangle": [RECT[0] + RECT[2] / 2.0, RECT[1], RECT[2] / 2.0, RECT[3]]}),
    );
    assert_eq!(r["cells"], n - in_left, "{r}");

    // Populations.
    let p = run(&mut h, "population.save", json!({"name": "Right"}));
    assert_eq!(p["cells"], n - in_left, "{p}");
    let p = run(
        &mut h,
        "population.save",
        json!({"name": "CD8 high", "column": cd8, "min": t, "color": "ff00aa"}),
    );
    assert_eq!(p["cells"], want);
    assert_eq!(p["color"], "ff00aa");
    let c = run(
        &mut h,
        "population.combine",
        json!({"name": "CD8 high right", "a": "CD8 high", "b": "Right", "op": "intersect"}),
    );
    let both = rows
        .iter()
        .filter(|r| {
            val(r, cd8) >= t && r["centroid"][0].as_f64().unwrap() > RECT[0] + RECT[2] / 2.0
        })
        .count();
    assert_eq!(c["cells"], both, "{c}");
    let list = run(&mut h, "population.list", json!({}));
    assert_eq!(list["populations"].as_array().unwrap().len(), 3);
    let s = run(&mut h, "selection.set", json!({"population": "CD8 high"}));
    assert_eq!(s["count"], want);
    let k = run(
        &mut h,
        "population.apply-class",
        json!({"name": "CD8 high"}),
    );
    assert_eq!(k["cells"], want);
    let classes = run(&mut h, "detections.summary", json!({}))["classes"].clone();
    assert_eq!(classes["CD8 high"], want, "{classes}");
    let m = run(&mut h, "stats.class-means", json!({"columns": [cd8]}));
    let ci = m["classes"]
        .as_array()
        .unwrap()
        .iter()
        .position(|c| c == "CD8 high")
        .unwrap();
    assert!(m["z"][ci][0].as_f64().unwrap() > 0.0, "{m}");
    run(&mut h, "population.delete", json!({"name": "Right"}));
    assert!(
        fails(&mut h, "selection.set", json!({"population": "Right"})).contains("no population")
    );

    // A histogram with the selection counted apart.
    let hist = run(
        &mut h,
        "stats.histogram",
        json!({"measurement": cd8, "bins": 20}),
    );
    let counts: u64 = hist["histogram"]["counts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_u64().unwrap())
        .sum();
    let hl: u64 = hist["histogram"]["highlighted"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_u64().unwrap())
        .sum();
    assert_eq!(counts as usize, n);
    assert_eq!(hl as usize, want);

    // PCA, then a lasso over half of it.
    let e = run(&mut h, "embedding.compute", json!({"method": "pca"}));
    assert_eq!(e["columns"], json!(["PC 1", "PC 2"]), "{e}");
    assert!(e["plot"].as_u64().is_some(), "a scatter opens: {e}");
    let pcs = table(&mut h, &["PC 1", "PC 2"]);
    let neg = pcs.iter().filter(|r| val(r, "PC 1") < 0.0).count();
    let big = 1e6;
    let s = run(
        &mut h,
        "selection.set",
        json!({"lasso": {"x": "PC 1", "y": "PC 2", "points": [[-big, -big], [0.0, -big], [0.0, big], [-big, big]]}}),
    );
    assert_eq!(s["count"], neg, "{s}");

    // UMAP, small and quick.
    let u = run(
        &mut h,
        "embedding.compute",
        json!({"method": "umap", "n_epochs": 30, "sample": 300, "n_neighbors": 10, "plot": false}),
    );
    assert_eq!(u["columns"], json!(["UMAP 1", "UMAP 2"]), "{u}");
    let us = table(&mut h, &["UMAP 1", "UMAP 2"]);
    assert!(us.iter().all(|r| val(r, "UMAP 1").is_finite()));
    // In the background, as for large slides.
    let b = run(
        &mut h,
        "embedding.compute",
        json!({"method": "umap", "n_epochs": 20, "sample": 200, "seed": 7, "plot": false, "wait": false}),
    );
    assert_eq!(b["state"], "running", "{b}");
    settle(&mut h);
    let status = run(&mut h, "analysis.status", json!({}));
    assert_eq!(status["state"], "done", "{status}");
    assert_eq!(status["task"], "embedding", "{status}");
    assert_eq!(status["cells"], n, "{status}");
    let st = run(&mut h, "explore.state", json!({}));
    assert_eq!(st["embeddings"].as_array().unwrap().len(), 2, "{st}");

    // Importing columns and clusters from another tool, by id.
    let mut csv = String::from("Object ID,score,cluster\n");
    for r in rows.iter().take(10) {
        csv.push_str(&format!("{},{},C7\n", r["id"].as_str().unwrap(), 1.5));
    }
    let imp = run(
        &mut h,
        "embedding.import",
        json!({"text": csv, "class_column": "cluster"}),
    );
    assert_eq!(imp["matched"], 10, "{imp}");
    assert_eq!(imp["columns"], json!(["score"]));
    let s = run(&mut h, "selection.set", json!({"class": "C7"}));
    assert_eq!(s["count"], 10);

    // Density maps: all cells, and percent of them in a population.
    let d = run(&mut h, "density.create", json!({"radius_um": 40}));
    let peak = d["peak"].as_array().unwrap();
    let (px, py) = (peak[0].as_f64().unwrap(), peak[1].as_f64().unwrap());
    assert!(
        (RECT[0] - 500.0..=RECT[0] + RECT[2] + 500.0).contains(&px)
            && (RECT[1] - 500.0..=RECT[1] + RECT[3] + 500.0).contains(&py),
        "peak inside the detected region: {d}"
    );
    assert!(d["max"].as_f64().unwrap() > 0.0);
    let pp = run(
        &mut h,
        "density.create",
        json!({"measure": "percent_positive", "positive_population": "CD8 high", "radius_um": 60}),
    );
    assert_eq!(pp["units"], "%");
    let v = run(
        &mut h,
        "density.value",
        json!({"id": pp["id"], "x": RECT[0] + RECT[2] / 2.0, "y": RECT[1] + RECT[3] / 2.0}),
    );
    let pct = v["value"].as_f64().unwrap();
    assert!((5.0..60.0).contains(&pct), "about a quarter CD8 high: {v}");
    run(
        &mut h,
        "density.set",
        json!({"id": d["id"], "visible": false}),
    );
    run(&mut h, "density.remove", json!({"id": d["id"]}));
    assert_eq!(
        run(&mut h, "density.list", json!({}))["densities"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert!(
        fails(
            &mut h,
            "density.create",
            json!({"measure": "percent_positive"})
        )
        .contains("positive")
    );
}

/// Press at the first point, move through the others, release at the last.
fn drag(h: &mut Harness<'_, ViewerApp>, points: &[Pos2]) {
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    h.event(egui::Event::PointerMoved(points[0]));
    h.step();
    h.event(button(points[0], true));
    h.step();
    for w in points.windows(2) {
        for i in 1..=6 {
            h.event(egui::Event::PointerMoved(w[0].lerp(w[1], i as f32 / 6.0)));
            h.step();
        }
    }
    h.event(button(*points.last().unwrap(), false));
    h.run_steps(3);
}

/// Where a plot is, scrolled into view in the Cells card.
fn plot(h: &mut Harness<'_, ViewerApp>, name: &str) -> egui::Rect {
    h.get_by_label(name).scroll_to_me();
    h.run_steps(30);
    h.get_by_label(name).rect()
}

#[test]
fn brushing_in_plots_selects_cells_everywhere() {
    let mut h = harness();
    let n = cells(&mut h);
    let hist = run(
        &mut h,
        "stats.open-plot",
        json!({"kind": "histogram", "x": "Cell: CD8 mean"}),
    )["id"]
        .as_u64()
        .unwrap();
    let e = run(&mut h, "embedding.compute", json!({"method": "pca"}));
    let scatter = e["plot"].as_u64().unwrap();
    run(&mut h, "view.fit", json!({}));
    settle(&mut h);
    assert_eq!(run(&mut h, "explore.state", json!({}))["panel"], true);

    // Lasso the whole scatter: every plotted cell.
    let r = plot(&mut h, &format!("Scatter plot {scatter}"));
    let inset = r.shrink(6.0);
    drag(
        &mut h,
        &[
            inset.left_top(),
            inset.right_top(),
            inset.right_bottom(),
            inset.left_bottom(),
            inset.left_top() + egui::vec2(0.0, 2.0),
        ],
    );
    let all = selected(&mut h);
    assert!(all > n * 9 / 10, "lasso over the whole plot: {all} of {n}");

    // Drag across the right half of the histogram: the high CD8 cells.
    let r = plot(&mut h, &format!("Histogram plot {hist}"));
    drag(
        &mut h,
        &[
            Pos2::new(r.center().x, r.center().y),
            Pos2::new(r.right() - 2.0, r.center().y),
        ],
    );
    let high = selected(&mut h);
    assert!(high > 0 && high < n / 2, "{high} of {n}");
    // "add" keeps what was brushed.
    let s = run(
        &mut h,
        "selection.set",
        json!({"column": "Cell: CD8 mean", "max": 0.0, "op": "add"}),
    );
    assert!(s["count"].as_u64().unwrap() as usize >= high);

    // The table, a heatmap of the gated classes and a density map, drawn
    // together.
    run(&mut h, "view.measurements", json!({}));
    run(&mut h, "stats.open-plot", json!({"kind": "heatmap"}));
    run(
        &mut h,
        "multiplex.set-gate",
        json!({"marker": "CD8", "auto": "otsu-log"}),
    );
    run(&mut h, "selection.set", json!({"class": "CD8"}));
    run(
        &mut h,
        "density.create",
        json!({"radius_um": 40, "opacity": 0.5}),
    );
    for layer in ["view.slide-panel", "view.annotation-panel"] {
        run(&mut h, layer, json!({}));
    }
    run(
        &mut h,
        "view.set",
        json!({"center": [RECT[0] + RECT[2] / 2.0, RECT[1] + RECT[3] / 2.0], "zoom": 0.12}),
    );
    settle(&mut h);
    snapshot(&mut h, "explore-panel");
}

/// N14: panels for detections are put away on a slide without any, so
/// they don't eat its canvas, and come back with the next detections.
#[test]
fn detection_panels_make_way_on_a_slide_without_cells() {
    let hidden =
        |h: &mut Harness<'_, ViewerApp>| h.state().state_json()["hidden_layers"].to_string();
    // Open (toggle) a panel unless it is open already.
    let open = |h: &mut Harness<'_, ViewerApp>, cmd: &str, layer: &str| {
        if hidden(h).contains(layer) {
            run(h, cmd, json!({}));
        }
        h.run_steps(2);
        assert!(!hidden(h).contains(layer), "{layer}");
    };
    let mut h = harness();
    assert!(cells(&mut h) > 0);
    open(&mut h, "explore.panel", "ExplorePanel");
    open(&mut h, "view.measurements", "MeasurementPanel");

    run(&mut h, "file.demo", json!({}));
    settle(&mut h);
    let st = hidden(&mut h);
    for l in ["ExplorePanel", "MeasurementPanel", "GatingPanel"] {
        assert!(st.contains(l), "{l} still open: {st}");
    }
    // Opened again by the person, it stays open.
    open(&mut h, "explore.panel", "ExplorePanel");
    h.run_steps(4);
    assert!(!hidden(&mut h).contains("ExplorePanel"));

    // Back on a slide with cells, the table returns.
    run(&mut h, "file.demo-multiplex", json!({}));
    settle(&mut h);
    assert!(cells(&mut h) > 0);
    h.run_steps(2);
    assert!(!hidden(&mut h).contains("MeasurementPanel"));
}

/// What the web page's own panels use: scatter points with the selection,
/// hiding one cell class, and the class new shapes get.
#[test]
fn page_panels_scatter_hide_a_class_and_pick_the_drawing_class() {
    let mut h = harness();
    let n = cells(&mut h);
    let (x, y) = ("Cell: CD3 mean", "Cell: CD8 mean");

    // Every cell when there are few; an even sample when asked for fewer.
    let all = run(&mut h, "stats.scatter", json!({"x": x, "y": y}));
    assert_eq!(all["x"].as_array().unwrap().len(), n, "{}", all["step"]);
    assert_eq!(all["step"], 1);
    let some = run(&mut h, "stats.scatter", json!({"x": x, "y": y, "max": 50}));
    assert!(some["x"].as_array().unwrap().len() <= 50);
    assert_eq!(
        some["class"].as_array().unwrap().len(),
        some["x"].as_array().unwrap().len()
    );
    assert!(
        fails(&mut h, "stats.scatter", json!({"x": "No such", "y": y})).contains("no measurement")
    );

    // A box on the plot selects those cells; the scatter marks them.
    let vals = |k: &str| -> Vec<f64> {
        all[k]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_f64().unwrap_or(f64::NAN))
            .collect()
    };
    let (xs, ys) = (vals("x"), vals("y"));
    let mut sorted = xs.clone();
    sorted.sort_by(f64::total_cmp);
    let mid = sorted[sorted.len() / 2];
    let top = f64::from(f32::MAX);
    let picked = run(
        &mut h,
        "selection.set",
        json!({"query": {"kind": "lasso", "x": x, "y": y, "points": [[mid, -1.0], [top, -1.0], [top, top], [mid, top]]}}),
    );
    let want = xs
        .iter()
        .zip(&ys)
        .filter(|(a, b)| **a >= mid && b.is_finite())
        .count();
    assert!(
        picked["count"].as_u64().unwrap().abs_diff(want as u64) <= 2,
        "{picked} vs {want}"
    );
    let marked = run(&mut h, "stats.scatter", json!({"x": x, "y": y}));
    assert_eq!(
        marked["selected"].as_array().unwrap().len() as u64,
        picked["count"].as_u64().unwrap()
    );
    assert_eq!(marked["selected_cells"], picked["count"]);

    // Hide one class of cells, then show it again.
    let summary = run(&mut h, "detections.summary", json!({}));
    let class = summary["classes"]
        .as_object()
        .unwrap()
        .keys()
        .next()
        .unwrap()
        .clone();
    assert!(
        summary["colors"][&class].as_str().unwrap().starts_with('#'),
        "{summary}"
    );
    let r = run(&mut h, "detections.show-class", json!({"class": class}));
    assert_eq!(r["shown"], false);
    assert_eq!(r["hidden"], json!([class]));
    let r = run(
        &mut h,
        "detections.show-class",
        json!({"class": class, "shown": true}),
    );
    assert_eq!(r["hidden"], json!([]));

    // The class new shapes get.
    assert_eq!(
        run(&mut h, "tools.class", json!({"class": "Tumor"}))["class"],
        "Tumor"
    );
    assert!(fails(&mut h, "tools.class", json!({"class": "Not a class"})).contains("no class"));
    assert_eq!(run(&mut h, "tools.class", json!({}))["class"], Value::Null);
}
