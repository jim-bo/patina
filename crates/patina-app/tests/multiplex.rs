//! The multiplex phase in the app: compartment measurements, marker gates,
//! phenotypes, counts per region, positivity export and reader comparison,
//! channel names from a markers.csv, the gating panel and the channel lens.
//!
//! The multiplex demo slide draws each marker in about a quarter of its
//! cells, chosen by a hash of the cell's grid position, so the true calls
//! are known: the test checks the whole pipeline (detect, measure, gate)
//! against them. Detection uses the tiny fixed-weight model from
//! `crates/patina-analysis/tests/fixtures`, so no real weights are needed.

use crate::common;

use egui_kittest::kittest::{NodeT, Queryable};
use egui_kittest::{Harness, SnapshotOptions};
use patina_app::{Source, StartOptions, ViewerApp};
use serde_json::{Value, json};

const SIZE: egui::Vec2 = egui::vec2(1280.0, 800.0);

fn models() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../patina-analysis/tests/fixtures")
}

fn harness(options: StartOptions) -> Harness<'static, ViewerApp> {
    let options = StartOptions {
        models: vec![models()],
        ..options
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

fn temp_dir(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!(
        "patina-mx-{name}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// A 3000 x 2000 pixel rectangle of the multiplex demo inside tissue.
const RECT: [f64; 4] = [11_000.0, 1_000.0, 3_000.0, 2_000.0];

fn detect(h: &mut Harness<'_, ViewerApp>) -> usize {
    let started = run(
        h,
        "analysis.detect",
        json!({ "detector": "tiny-stardist", "rect": RECT }),
    );
    assert_eq!(started["state"], "running", "{started}");
    settle(h);
    let status = run(h, "analysis.status", json!({}));
    assert_eq!(status["state"], "done", "{status}");
    run(h, "detections.summary", json!({}))["count"]
        .as_u64()
        .unwrap() as usize
}

fn measure(h: &mut Harness<'_, ViewerApp>, args: Value) -> Value {
    let started = run(h, "multiplex.measure", args);
    assert_eq!(started["task"], "measure", "{started}");
    settle(h);
    let status = run(h, "analysis.status", json!({}));
    assert_eq!(status["state"], "done", "{status}");
    status
}

// The demo slide's ground truth, copied from patina-core's synthetic.rs.
fn hash(a: i64, b: i64) -> u32 {
    let mut x = (a as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (b as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F);
    x ^= x >> 31;
    x = x.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    (x >> 32) as u32
}

/// Whether the demo draws marker channel `c` in the cell whose nucleus
/// centre is near (`x`, `y`).
fn truth(x: f64, y: f64, c: i64) -> bool {
    let (cx, cy) = ((x / 60.0).floor() as i64, (y / 60.0).floor() as i64);
    hash(cx + c * 7919, cy - c * 104_729).is_multiple_of(4)
}

#[test]
fn gates_phenotypes_counts_and_exports() {
    let mut h = harness(StartOptions {
        demo_multiplex: true,
        ..Default::default()
    });
    settle(&mut h);
    let n = detect(&mut h);
    assert!(n > 200, "{n} cells");

    // Measure all four compartments at full resolution.
    let status = measure(&mut h, json!({ "stats": ["mean", "median"] }));
    assert_eq!(status["cells"], n, "{status}");
    assert_eq!(status["columns"], 6 * 4 * 2, "{status}");
    let markers = run(&mut h, "multiplex.markers", json!({}));
    let cd3 = &markers["markers"][1];
    assert_eq!(cd3["name"], "CD3");
    assert_eq!(cd3["default_measurement"], "Cell: CD3 mean");
    assert!(
        cd3["measurements"]
            .as_array()
            .unwrap()
            .contains(&json!("Membrane: CD3 mean")),
        "{cd3}"
    );
    assert_eq!(markers["nuclear_channel"], 0);
    assert_eq!(markers["markers"][0]["nuclear"], true);

    // Gate CD3 and CD8 on the cell mean (the default) with automatic
    // thresholds. (The demo draws CD3 as a ring a few pixels outside the
    // nucleus, inside the cell rather than at its edge, so the cell mean is
    // the right measurement for it.)
    run(
        &mut h,
        "multiplex.set-gate",
        json!({"marker": "CD3", "auto": "otsu-log"}),
    );
    let g = run(
        &mut h,
        "multiplex.set-gate",
        json!({"marker": "CD8", "measurement": "Cell: CD8 mean", "auto": "otsu-log"}),
    );
    assert_eq!(g["markers"].as_array().unwrap().len(), 2, "{g}");
    // Without phenotypes, cells get QuPath's composite classes.
    assert!(
        g["classes"].get("CD3: CD8").is_some() || g["classes"].get("CD3").is_some(),
        "{g}"
    );
    assert!(g["classes"].get("Negative").is_some(), "{g}");

    // Accuracy against the demo's ground truth.
    let table = run(
        &mut h,
        "detections.table",
        json!({"limit": 1000, "columns": ["Cell: CD3 mean", "Cell: CD8 mean"]}),
    );
    let gating = run(&mut h, "multiplex.gating", json!({}));
    let rows = table["rows"].as_array().unwrap();
    assert_eq!(rows.len(), n.min(1000));
    for (k, (marker, channel)) in [("CD3", 1), ("CD8", 2)].into_iter().enumerate() {
        let t = gating["gating"]["markers"][k]["threshold"]
            .as_f64()
            .unwrap();
        let mut right = 0;
        for r in rows {
            let (x, y) = (
                r["centroid"][0].as_f64().unwrap(),
                r["centroid"][1].as_f64().unwrap(),
            );
            let v = r["measurements"][format!("Cell: {marker} mean")]
                .as_f64()
                .unwrap();
            if (v >= t) == truth(x, y, channel) {
                right += 1;
            }
        }
        let acc = right as f64 / rows.len() as f64;
        assert!(
            acc > 0.97,
            "{marker} calls match the demo's truth in {acc:.3} of cells"
        );
    }
    let pos3 = gating["markers"][0]["fraction"].as_f64().unwrap();
    assert!((0.1..0.45).contains(&pos3), "about a quarter CD3+: {pos3}");

    // Phenotypes: T cell = CD3+, Cytotoxic T = CD8+ within T cells.
    run(
        &mut h,
        "multiplex.set-phenotype",
        json!({"name": "T cell", "positive": ["CD3"], "color": [0, 200, 0]}),
    );
    let p = run(
        &mut h,
        "multiplex.set-phenotype",
        json!({"name": "Cytotoxic T", "positive": ["CD8"], "parent": "T cell"}),
    );
    let classes = &p["classes"];
    let t = classes["T cell"].as_u64().unwrap_or(0);
    let ct = classes["Cytotoxic T"].as_u64().unwrap_or(0);
    let other = classes["Other"].as_u64().unwrap_or(0);
    assert!(t > 0 && ct > 0 && other > 0, "{p}");
    assert_eq!(t + ct + other, n as u64, "{p}");
    assert!(
        fails(
            &mut h,
            "multiplex.set-phenotype",
            json!({"name": "B", "positive": ["CD20"]})
        )
        .contains("CD20")
    );
    // N11, N12: a mistyped rule or a phenotype with no markers is refused,
    // not a phenotype that claims every cell.
    let e = fails(
        &mut h,
        "multiplex.set-phenotype",
        json!({"name": "CD8 T", "rule": "CD3+ CD8+"}),
    );
    assert!(e.contains("unknown argument rule"), "{e}");
    let e = fails(&mut h, "multiplex.set-phenotype", json!({"name": "Empty"}));
    assert!(e.contains("at least one marker"), "{e}");
    // N47: a value of the wrong type, and N13: arguments to a command that
    // takes none.
    let e = fails(&mut h, "view.set", json!({"zoom": "big"}));
    assert!(e.contains("zoom must be number"), "{e}");
    let e = fails(&mut h, "project.new", json!({"nmae": "x"}));
    assert!(e.contains("did you mean name?"), "{e}");
    let e = fails(&mut h, "project.new", json!({}));
    assert!(e.contains("name is required"), "{e}");
    assert!(
        fails(&mut h, "multiplex.remove-gate", json!({"marker": "CD8"})).contains("Cytotoxic T")
    );
    assert!(
        fails(
            &mut h,
            "multiplex.remove-phenotype",
            json!({"name": "T cell"})
        )
        .contains("refine")
    );

    // A reader overrides one cell.
    let o = run(
        &mut h,
        "multiplex.override",
        json!({"index": 0, "marker": "CD3", "positive": false}),
    );
    assert_eq!(o["cell"]["class"], "Other", "{o}");
    assert_eq!(o["overrides"], 1);

    // Counts in an annotation over the left half, and the whole slide.
    let a = run(
        &mut h,
        "objects.add",
        json!({"rectangle": [RECT[0], RECT[1], RECT[2] / 2.0, RECT[3]], "name": "Left"}),
    );
    let c = run(
        &mut h,
        "multiplex.counts",
        json!({"annotations": [a["id"]], "whole_slide": true}),
    );
    let regions = c["regions"].as_array().unwrap();
    assert_eq!(regions.len(), 2, "{c}");
    assert_eq!(regions[0]["name"], "Left");
    assert_eq!(regions[1]["cells"], n);
    let left = regions[0]["cells"].as_u64().unwrap();
    assert!(left > 0 && left < n as u64, "{c}");
    let area = regions[0]["area"].as_f64().unwrap();
    let mpp = run(&mut h, "state.get", json!({}))["microns_per_pixel"].as_f64();
    if let Some(m) = mpp {
        assert!((area - 1500.0 * 2000.0 * m * m).abs() < 1.0, "{area}");
        assert!(regions[0]["density_per_mm2"]["All cells"].as_f64().unwrap() > 0.0);
    }

    // Exports for reader studies.
    let dir = temp_dir("export");
    let csv = dir.join("reader-a.csv");
    let e = run(
        &mut h,
        "multiplex.export-positivity",
        json!({"path": csv.to_string_lossy()}),
    );
    assert_eq!(e["cells"], n);
    let text = std::fs::read_to_string(&csv).unwrap();
    assert!(
        text.starts_with("Image,Object ID,Parent,"),
        "{}",
        &text[..80]
    );
    assert!(
        text.lines()
            .next()
            .unwrap()
            .contains("Positive: CD3,Positive: CD8")
    );
    assert_eq!(text.lines().count(), n + 1);
    assert!(std::path::Path::new(e["gating"].as_str().unwrap()).exists());
    let counts_csv = dir.join("counts.csv");
    run(
        &mut h,
        "multiplex.export-counts",
        json!({"path": counts_csv.to_string_lossy(), "annotations": [a["id"]]}),
    );
    assert!(
        std::fs::read_to_string(&counts_csv)
            .unwrap()
            .contains(",Left,")
    );

    // Reader B: a stricter CD8 threshold, saved as a gating file.
    let gb = dir.join("reader-b.gating.json");
    run(
        &mut h,
        "multiplex.save-gating",
        json!({"path": gb.to_string_lossy()}),
    );
    let mut b: Value = serde_json::from_str(&std::fs::read_to_string(&gb).unwrap()).unwrap();
    assert_eq!(b["format"], "patina-gating");
    let t8 = b["markers"][1]["threshold"].as_f64().unwrap();
    b["markers"][1]["threshold"] = json!(t8 * 3.0);
    std::fs::write(&gb, b.to_string()).unwrap();

    let same = run(
        &mut h,
        "multiplex.compare",
        json!({"a": csv.to_string_lossy(), "b": "current"}),
    );
    assert_eq!(same["cells_matched"], n);
    assert_eq!(same["markers"][0]["kappa"], 1.0, "{same}");
    let diff = run(
        &mut h,
        "multiplex.compare",
        json!({"a": csv.to_string_lossy(), "b": gb.to_string_lossy()}),
    );
    assert_eq!(diff["markers"][0]["kappa"], 1.0, "CD3 unchanged: {diff}");
    let k8 = diff["markers"][1]["kappa"].as_f64().unwrap();
    assert!(k8 < 1.0, "CD8 differs: {diff}");
    assert!(diff["markers"][1]["positive_b"].as_f64() < diff["markers"][1]["positive_a"].as_f64());

    // Loading reader B's gating keeps this slide's override.
    let l = run(
        &mut h,
        "multiplex.set-gating",
        json!({"path": gb.to_string_lossy()}),
    );
    assert_eq!(l["overrides"], 1, "{l}");
    let hist = run(
        &mut h,
        "multiplex.histogram",
        json!({"marker": "CD8", "bins": 32}),
    );
    assert_eq!(hist["counts"].as_array().unwrap().len(), 32);
    assert_eq!(hist["measurement"], "Cell: CD8 mean");
    assert!(hist["otsu_log"].as_f64().is_some());

    // The gating panel shows the markers and phenotypes.
    run(&mut h, "multiplex.panel", json!({}));
    run(&mut h, "view.fill-detections", json!({}));
    run(
        &mut h,
        "view.set",
        json!({"region": [RECT[0], RECT[1], RECT[0] + 900.0, RECT[1] + 700.0]}),
    );
    settle(&mut h);
    assert!(h.query_by_label("Phenotypes").is_some());
    // In the gating panel, and in the class list as a class on the slide.
    assert_eq!(h.query_all_by_label("Cytotoxic T").count(), 2);
    assert!(h.query_by_label("Measure compartments…").is_some());
    snapshot(&mut h, "multiplex_gating_panel");
}

#[test]
fn channel_names_from_markers_csv() {
    let mut h = harness(StartOptions {
        demo_multiplex: true,
        ..Default::default()
    });
    settle(&mut h);
    let csv = "channel_number,cycle_number,marker_name\n1,1,DNA_1\n2,1,CD3\n3,1,CD8a\n4,2,DNA_2\n5,2,CD20\n6,2,PanCK\n";
    let r = run(
        &mut h,
        "multiplex.set-channel-names",
        json!({"markers_text": csv}),
    );
    assert_eq!(r["names"][2], "CD8a");
    let m = run(&mut h, "multiplex.markers", json!({}));
    assert_eq!(m["markers"][3]["name"], "DNA_2", "{m}");
    assert_eq!(m["markers"][3]["marker"], "DNA");
    assert_eq!(m["markers"][3]["cycle"], 2);
    assert_eq!(m["nuclear_channel"], 0);
    assert!(
        fails(
            &mut h,
            "multiplex.set-channel-names",
            json!({"names": ["a", "b"]})
        )
        .contains("6 channels")
    );

    // Detection and measurement use the new names.
    let n = detect(&mut h);
    assert!(n > 0);
    measure(
        &mut h,
        json!({"compartments": ["cell"], "channels": ["CD8a"]}),
    );
    let cols: Vec<String> = run(&mut h, "detections.summary", json!({}))["measurements"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["name"].as_str().unwrap().to_owned())
        .collect();
    assert!(cols.contains(&"Cell: CD8a mean".to_owned()), "{cols:?}");
    assert!(cols.contains(&"Nucleus: PanCK mean".to_owned()), "{cols:?}");
}

#[test]
fn channel_lens_shows_other_channels() {
    let mut h = harness(StartOptions {
        demo_multiplex: true,
        ..Default::default()
    });
    settle(&mut h);
    // Show only DAPI in the view, and CD3 and CD8 in a pinned lens.
    for c in 1..6 {
        run(
            &mut h,
            "image.set-channel",
            json!({"index": c, "visible": false}),
        );
    }
    run(
        &mut h,
        "view.set",
        json!({"center": [12_500.0, 2_000.0], "zoom": 0.5}),
    );
    let l = run(
        &mut h,
        "lens.set",
        json!({"on": true, "channels": ["CD3", "CD8"], "magnification": 4, "center": [12_500.0, 2_000.0], "radius": 160}),
    );
    assert_eq!(l["on"], true);
    assert_eq!(l["channels"], json!(["CD3", "CD8"]));
    settle(&mut h);
    let s = run(&mut h, "lens.state", json!({}));
    assert_eq!(s["center"], json!([12_500.0, 2_000.0]), "{s}");
    // 160 points at 0.5 × 4 = 2 points per slide pixel.
    assert!(
        (s["radius_slide_px"].as_f64().unwrap() - 80.0).abs() < 1e-6,
        "{s}"
    );
    snapshot(&mut h, "multiplex_lens");

    // Cells under the lens.
    detect(&mut h);
    run(
        &mut h,
        "multiplex.set-gate",
        json!({"marker": "CD3", "auto": "otsu-log"}),
    );
    let st = run(&mut h, "lens.stats", json!({}));
    assert!(st["cells"].as_u64().unwrap() > 0, "{st}");
    assert!(
        st["positive"].get("CD3").is_some() || st["cells"].as_u64().unwrap() < 4,
        "{st}"
    );

    run(&mut h, "view.lens", json!({}));
    assert_eq!(run(&mut h, "lens.state", json!({}))["on"], false);
    assert!(fails(&mut h, "lens.stats", json!({})).contains("off"));
}

/// Real CyCIF data, when available: `PATINA_TEST_CYCIF` names an OME-TIFF
/// of one MCMICRO exemplar-001 cycle (the corpus's `cycif-exemplar-001`,
/// cycle 6), `PATINA_TEST_CYCIF_MARKERS` its `markers.csv`, and
/// `PATINA_TEST_MODELS` (and `PATINA_MODELS`) a folder with the real
/// `stardist-fluo` model. Keep the file name: its OME-XML refers to it. Names
/// the channels from the markers file, segments on the cycle's DNA channel,
/// measures at full resolution, gates every marker with Otsu on log values
/// and writes the positivity export, printing a summary.
#[test]
fn real_cycif_cycle() {
    let (Some(file), Some(markers), Some(models)) = (
        std::env::var_os("PATINA_TEST_CYCIF"),
        std::env::var_os("PATINA_TEST_CYCIF_MARKERS"),
        std::env::var_os("PATINA_TEST_MODELS"),
    ) else {
        eprintln!(
            "skipped: set PATINA_TEST_CYCIF, PATINA_TEST_CYCIF_MARKERS and PATINA_TEST_MODELS"
        );
        return;
    };
    let mut h = harness(StartOptions {
        models: vec![std::path::PathBuf::from(models)],
        ..Default::default()
    });
    settle(&mut h);
    run(
        &mut h,
        "file.open-path",
        json!({"target": file.to_string_lossy()}),
    );
    settle(&mut h);
    let cycle: u64 = std::env::var("PATINA_TEST_CYCIF_CYCLE")
        .ok()
        .and_then(|c| c.parse().ok())
        .unwrap_or(6);
    let names = run(
        &mut h,
        "multiplex.set-channel-names",
        json!({"markers_csv": markers.to_string_lossy(), "cycle": cycle}),
    );
    eprintln!("channels: {}", names["names"]);
    let state = run(&mut h, "state.get", json!({}));
    let (w, hgt) = (
        state["width"].as_f64().unwrap(),
        state["height"].as_f64().unwrap(),
    );
    // The middle 1000 x 1000 pixels.
    let rect = [w / 2.0 - 500.0, hgt / 2.0 - 500.0, 1000.0, 1000.0];
    let t0 = std::time::Instant::now();
    let started = run(
        &mut h,
        "analysis.detect",
        json!({"detector": "stardist-fluo", "rect": rect, "params": {"pixel_size_um": state["microns_per_pixel"].as_f64().unwrap_or(0.65).max(0.5)}}),
    );
    assert_eq!(started["state"], "running", "{started}");
    settle(&mut h);
    let status = run(&mut h, "analysis.status", json!({}));
    assert_eq!(status["state"], "done", "{status}");
    eprintln!(
        "detected {} in {:.1} s (channel {})",
        status["run"]["objects"],
        t0.elapsed().as_secs_f64(),
        status["run"]["channel"]
    );
    let t1 = std::time::Instant::now();
    let m = measure(&mut h, json!({"stats": ["mean"]}));
    eprintln!(
        "measured {} values per cell in {:.1} s",
        m["columns"],
        t1.elapsed().as_secs_f64()
    );
    let list = run(&mut h, "multiplex.markers", json!({}));
    for mk in list["markers"].as_array().unwrap() {
        if mk["nuclear"] == true || mk["background"] == true {
            continue;
        }
        run(
            &mut h,
            "multiplex.set-gate",
            json!({"marker": mk["name"], "auto": "otsu-log"}),
        );
    }
    let g = run(&mut h, "multiplex.gating", json!({}));
    for m in g["markers"].as_array().unwrap() {
        eprintln!(
            "{:>8} on {:<22} threshold {:>9.1}: {:>5.1}% positive ({} of {})",
            m["marker"].as_str().unwrap(),
            m["measurement"].as_str().unwrap(),
            m["threshold"].as_f64().unwrap(),
            100.0 * m["fraction"].as_f64().unwrap(),
            m["positive"],
            m["cells"]
        );
        let f = m["fraction"].as_f64().unwrap();
        assert!(f > 0.0 && f < 1.0, "{m}");
    }
    eprintln!("classes: {}", g["classes"]);
    let out = std::env::var("PATINA_TEST_OUT")
        .map_or_else(|_| temp_dir("cycif"), std::path::PathBuf::from);
    let csv = out.join("cycif-positivity.csv");
    run(
        &mut h,
        "multiplex.export-positivity",
        json!({"path": csv.to_string_lossy()}),
    );
    eprintln!("wrote {}", csv.display());
    run(&mut h, "multiplex.panel", json!({}));
    run(&mut h, "view.fill-detections", json!({}));
    run(
        &mut h,
        "view.set",
        json!({"region": [rect[0], rect[1], rect[0] + rect[2], rect[1] + rect[3]]}),
    );
    run(
        &mut h,
        "lens.set",
        json!({"on": true, "channels": [names["names"][3]], "magnification": 3, "center": [rect[0] + 300.0, rect[1] + 300.0]}),
    );
    settle(&mut h);
    let img = h.render().expect("render");
    let path = out.join("cycif-gating.png");
    img.save(&path).unwrap();
    eprintln!("wrote {}", path.display());
}

/// UNDO-1: gates, phenotypes and populations go back like shapes do.
#[test]
fn gates_and_populations_can_be_undone() {
    let mut h = harness(StartOptions {
        demo_multiplex: true,
        ..Default::default()
    });
    settle(&mut h);
    detect(&mut h);
    measure(&mut h, json!({ "stats": ["mean"] }));

    let now = |h: &mut Harness<'_, ViewerApp>| {
        let mut p = run(h, "population.list", json!({}));
        for x in p["populations"].as_array_mut().unwrap() {
            x.as_object_mut().unwrap().remove("created");
        }
        let mut gating = run(h, "multiplex.gating", json!({}));
        // The time a gate was set differs when it is set again.
        if let Some(g) = gating["gating"].as_object_mut() {
            g.remove("updated");
        }
        let classes = run(h, "detections.summary", json!({}))["classes"].clone();
        json!([gating["gating"], classes, p])
    };
    let gate = |t: f64| json!({ "marker": "CD3", "threshold": t });
    let steps = [
        ("multiplex.set-gate", gate(500.0), "CD3"),
        (
            "multiplex.set-phenotype",
            json!({ "name": "T cell", "positive": ["CD3"] }),
            "T cell",
        ),
        (
            "population.save",
            json!({ "name": "Left", "rect": RECT }),
            "Left",
        ),
        ("population.delete", json!({ "name": "Left" }), "Left"),
        (
            "multiplex.remove-phenotype",
            json!({ "name": "T cell" }),
            "T cell",
        ),
        ("multiplex.remove-gate", json!({ "marker": "CD3" }), "CD3"),
    ];
    let mut seen = vec![now(&mut h)];
    for (id, args, _) in &steps {
        run(&mut h, id, args.clone());
        seen.push(now(&mut h));
    }
    for (k, (id, _, of)) in steps.iter().enumerate().rev() {
        let r = run(&mut h, "edit.undo", json!({}));
        assert!(r["undone"].as_str().unwrap().ends_with(of), "{id}: {r}");
        assert_eq!(now(&mut h), seen[k], "undo {id}");
    }
    for (k, (id, ..)) in steps.iter().enumerate() {
        run(&mut h, "edit.redo", json!({}));
        assert_eq!(now(&mut h), seen[k + 1], "redo {id}");
    }

    // A threshold dragged along is one step, back to where it began.
    let start = now(&mut h);
    for t in [300.0, 400.0, 450.0] {
        run(&mut h, "multiplex.set-gate", gate(t));
    }
    run(&mut h, "edit.undo", json!({}));
    assert_eq!(now(&mut h), start);

    // Cleared cells come back with all that was said about them, and what
    // was changed before that can still be undone.
    run(&mut h, "multiplex.set-gate", gate(500.0));
    let gated = now(&mut h);
    let n = run(&mut h, "detections.clear", json!({}))["removed"].clone();
    assert_eq!(n, 1129);
    let r = run(&mut h, "edit.undo", json!({}));
    assert_eq!(r["undone"], "Clear 1,129 cells");
    assert_eq!(now(&mut h), gated);
    run(&mut h, "edit.undo", json!({}));
    assert_eq!(now(&mut h), start);

    // So can what was changed before cells were found again.
    run(&mut h, "multiplex.set-gate", gate(500.0));
    detect(&mut h);
    let r = run(&mut h, "edit.undo", json!({}));
    assert_eq!(r["undone"], "Find 1,129 cells");
    assert_eq!(now(&mut h), gated);
    run(&mut h, "edit.undo", json!({}));
    assert_eq!(now(&mut h), start);
}

/// An IHC slide's cells are measured in DAB, not in an eosin it hasn't. The
/// slide's Stain value decides; without one the window asks, and a command
/// says that it took the slide for H&E.
#[test]
fn an_ihc_slide_is_measured_in_dab() {
    let dir = temp_dir("ihc");
    let mut h = harness(StartOptions {
        config_dir: Some(dir),
        ..Default::default()
    });
    settle(&mut h);
    run(&mut h, "project.new", json!({ "name": "IHC" }));
    run(
        &mut h,
        "project.add-slides",
        json!({ "paths": ["patina:demo"] }),
    );
    run(
        &mut h,
        "project.open-slide",
        json!({ "slide": "Demo slide" }),
    );
    settle(&mut h);
    run(
        &mut h,
        "analysis.detect",
        json!({ "detector": "nuclei-threshold", "rect": RECT }),
    );
    settle(&mut h);
    let columns = |h: &mut Harness<'_, ViewerApp>| {
        let all = run(h, "detections.summary", json!({}))["measurements"].to_string();
        let has = |what: &str| all.contains(what);
        (has("Eosin OD"), has("DAB OD"))
    };

    // Nothing says what it is stained with.
    let said = run(&mut h, "analysis.detectors", json!({}));
    assert_eq!(said["stain"], Value::Null);
    assert!(said.as_object().unwrap().contains_key("stain"));
    run(&mut h, "multiplex.measure-dialog", json!({}));
    h.run_steps(3);
    let button = h.get_by_role_and_label(egui::accesskit::Role::Button, "Measure");
    assert!(button.accesskit_node().is_disabled(), "it has to be asked");
    h.get_by_label("Cancel").click();
    h.run_steps(3);

    let pairs = json!({ "Stain": "IHC: Ki-67" });
    run(
        &mut h,
        "project.set-metadata",
        json!({ "slides": ["Demo slide"], "pairs": pairs }),
    );
    let started = run(&mut h, "multiplex.measure", json!({}));
    assert!(started["stain_assumed"].is_null(), "{started}");
    settle(&mut h);
    assert_eq!(columns(&mut h), (false, true));
    // What is asked for goes before the slide's own words.
    run(&mut h, "multiplex.measure", json!({ "stain": "H&E" }));
    settle(&mut h);
    assert_eq!(columns(&mut h), (true, true));
}

#[test]
fn a_stain_nobody_gave_is_said_to_be_assumed() {
    let mut h = harness(StartOptions {
        demo: true,
        ..Default::default()
    });
    settle(&mut h);
    run(
        &mut h,
        "analysis.detect",
        json!({ "detector": "nuclei-threshold", "rect": RECT }),
    );
    settle(&mut h);
    let started = run(&mut h, "multiplex.measure", json!({}));
    assert_eq!(started["stain_assumed"], "H&E", "{started}");
}
