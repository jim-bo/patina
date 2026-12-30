//! The H&E tumour workflow on a library project, clicked through as a
//! person would, on a small made-up H&E slide: tumour (nuclei on lavender)
//! on the left, stroma (pink with fibres) on the right, glass on top. The
//! lab trains a pixel classifier, sets up the workflow, and Run automatic
//! steps does slide QC and classifies the tissue; the gate finds enough
//! tumour; the person accepts the region; cells are detected in it (nuclei
//! by haematoxylin, no model) and the person checks the counts. No server.
//! See `docs/workflows.md`.

use crate::common;

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use patina_app::{Source, StartOptions, ViewerApp};
use patina_phi::synth::{Page, Tag, aperio_description, write_tiff};
use serde_json::{Value, json};

fn harness(options: StartOptions) -> Harness<'static, ViewerApp> {
    Harness::builder()
        .with_size(egui::vec2(1280.0, 900.0))
        .with_pixels_per_point(1.0)
        .wgpu_setup(common::shared_gpu())
        .build_eframe(move |cc| ViewerApp::new(cc, options.clone()))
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

fn shot(h: &mut Harness<'_, ViewerApp>, name: &str) {
    if let Some(out) = std::env::var_os("PATINA_SCREENSHOT_DIR") {
        let out = std::path::PathBuf::from(out);
        std::fs::create_dir_all(&out).unwrap();
        if let Ok(img) = h.render() {
            img.save(out.join(name)).unwrap();
        }
    }
}

const SIZE: u32 = 2048;
const GLASS: u32 = 192;
const TUMOUR_W: u32 = 1400;
const SPACING: u32 = 32;

/// 2048 x 2048 pixels of 0.5 µm. Nuclei of 7 px radius every 32 px in the
/// tumour; returns how many there are.
fn he_slide(path: &std::path::Path) -> usize {
    let n = SIZE;
    let mut rgb = Vec::with_capacity((n * n * 3) as usize);
    let mut nuclei = 0;
    for y in 0..n {
        for x in 0..n {
            let p = if y < GLASS {
                [245, 245, 247]
            } else if x < TUMOUR_W {
                let (dx, dy) = (
                    (x % SPACING) as i32 - 16,
                    ((y - GLASS) % SPACING) as i32 - 16,
                );
                if dx * dx + dy * dy <= 49 {
                    [70, 40, 130]
                } else {
                    [200, 160, 210]
                }
            } else if (x + 2 * y) % 23 < 3 {
                [200, 90, 150]
            } else {
                [235, 170, 200]
            };
            rgb.extend_from_slice(&p);
        }
    }
    for y in (GLASS..n).step_by(SPACING as usize) {
        for x in (0..TUMOUR_W).step_by(SPACING as usize) {
            if x + 23 < TUMOUR_W && y + 23 < n {
                nuclei += 1;
            }
        }
    }
    let desc = aperio_description(&[("AppMag", "20"), ("MPP", "0.5")]);
    write_tiff(
        path,
        &[Page {
            width: n,
            height: n,
            rgb,
            tags: vec![Tag::Ascii(270, desc)],
            tile: Some(256),
        }],
    )
    .unwrap();
    nuclei
}

fn grid(h: &mut Harness<'_, ViewerApp>, wid: &str) -> Value {
    run(
        h,
        "workflow.status",
        json!({"server": "local", "project": "Tumour lab", "workflow": wid}),
    )["grid"]
        .clone()
}

fn states(h: &mut Harness<'_, ViewerApp>, wid: &str) -> Vec<String> {
    grid(h, wid)["cases"][0]["slides"][0]["states"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap().to_owned())
        .collect()
}

/// A step's record on the slide, from its pairs.
fn record(h: &mut Harness<'_, ViewerApp>, wid: &str, step: &str) -> Value {
    let s = run(h, "project.slide", json!({ "slide": "he.svs" }));
    let key = format!("step:{wid}:{step}");
    let v = s["metadata"]
        .as_array()
        .unwrap()
        .iter()
        .find(|kv| kv["source"] == "workflow" && kv["key"] == key)
        .unwrap_or_else(|| panic!("no {key}: {s}"))["value"]
        .as_str()
        .unwrap()
        .to_owned();
    serde_json::from_str(&v).unwrap()
}

#[test]
fn he_tumour_workflow_runs_on_a_library_project() {
    // Untested templates are offered only with the experimental switch.
    patina_core::workflow::set_experimental(true);
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("he.svs");
    let nuclei = he_slide(&file);
    // A data folder of the test's own, so models installed on this
    // computer (StarDist in the user's data folder) are not used (N8).
    let config = dir.path().join("config");
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(
        config.join("settings.json"),
        serde_json::json!({ "data_dir": dir.path().join("data") }).to_string(),
    )
    .unwrap();
    let options = StartOptions {
        config_dir: Some(config),
        ..Default::default()
    };
    let mut h = harness(options);
    settle(&mut h);
    run(&mut h, "project.new", json!({ "name": "Tumour lab" }));
    run(&mut h, "project.add-slides", json!({ "paths": [file] }));
    settle(&mut h);

    // The lab's tissue classifier, from one example of each class.
    run(&mut h, "project.open-slide", json!({ "slide": "he.svs" }));
    settle(&mut h);
    run(
        &mut h,
        "objects.add",
        json!({"rectangle": [200, 600, 400, 400], "class": "Tumor"}),
    );
    run(
        &mut h,
        "objects.add",
        json!({"rectangle": [1600, 1200, 300, 400], "class": "Stroma"}),
    );
    settle(&mut h);
    let t = run(
        &mut h,
        "classify.train",
        json!({"name": "Tissue", "classes": ["Tumor", "Stroma"]}),
    );
    assert!(t["accuracy"].as_f64().unwrap_or(0.0) > 0.9, "{t}");
    run(&mut h, "project.browser", json!({}));
    run(&mut h, "project.select", json!({ "slides": [] }));
    settle(&mut h);

    // Set up workflow…, pick the H&E workflow: its settings show, with
    // the classifier and class the lab uses as defaults.
    h.get_by_label("Set up workflow…").click();
    settle(&mut h);
    // The workflow combo comes before the Name field, which says the same.
    h.get_all_by_value("Slide QC").next().unwrap().click();
    h.run_steps(3);
    h.get_by_label("Tissue and tumour segmentation (H&E)")
        .click();
    settle(&mut h);
    for l in ["Classifier", "Tumour class", "Min tumour mm2", "Detector"] {
        // The words and the field they name.
        assert!(h.query_all_by_label(l).count() == 2, "no setting {l}");
    }
    shot(&mut h, "he-tumour-setup.png");
    h.get_by_label("Set up").click();
    settle(&mut h);
    let list = run(
        &mut h,
        "workflow.status",
        json!({"server": "local", "project": "Tumour lab"}),
    );
    assert_eq!(list[0]["template"], "he-tumour", "{list}");
    let wid = list[0]["id"].as_str().unwrap().to_owned();

    // Run automatic steps: QC and the classifier; the gate passes and the
    // region check is the person's.
    h.get_by_label("Workflow progress…").click();
    settle(&mut h);
    h.get_by_label("Run automatic steps").click();
    settle(&mut h);
    assert_eq!(
        states(&mut h, &wid),
        ["done", "done", "done", "ready", "waiting", "waiting"]
    );
    let c = record(&mut h, &wid, "classify");
    let tumour = c["outputs"]["tumour_mm2"].as_f64().unwrap();
    // 1400 x 1856 px of 0.5 µm.
    assert!((tumour - 0.65).abs() < 0.1, "{c}");
    shot(&mut h, "he-tumour-progress.png");
    run(
        &mut h,
        "workflow.progress",
        json!({"server": "local", "project": "Tumour lab", "close": true}),
    );
    settle(&mut h);

    // On the open slide the tumour region is drawn, and the check beside
    // it says what the classifier found.
    run(&mut h, "project.browser", json!({}));
    settle(&mut h);
    let anns = run(&mut h, "objects.get", json!({}));
    assert!(
        anns["features"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["properties"]["pixelClassifier"] == "Tissue"),
        "{anns}"
    );
    assert!(
        h.query_by_label("Accept the tumour region: Tissue and tumour segmentation (H&E)")
            .is_some(),
        "no region check"
    );
    assert!(
        h.query_by_label_contains("Tumour area: ").is_some(),
        "no facts"
    );
    shot(&mut h, "he-tumour-region.png");
    h.get_by_label("accepted").click();
    h.run_steps(2);
    h.get_by_label("yes").click();
    h.run_steps(2);
    h.get_by_label("Save").click();
    settle(&mut h);
    assert_eq!(
        states(&mut h, &wid),
        ["done", "done", "done", "done", "ready", "waiting"]
    );

    // Detect cells in the tumour: nuclei by haematoxylin, as StarDist is
    // not installed.
    run(
        &mut h,
        "workflow.run",
        json!({"server": "local", "project": "Tumour lab", "workflow": wid}),
    );
    settle(&mut h);
    let d = record(&mut h, &wid, "detect");
    assert_eq!(d["outputs"]["detector"], "nuclei-threshold", "{d}");
    let cells = d["outputs"]["cells"].as_u64().unwrap() as f64;
    let want = nuclei as f64;
    assert!(
        (cells - want).abs() < want * 0.15,
        "{cells} cells, {want} nuclei: {d}"
    );
    let summary = run(&mut h, "detections.summary", json!({}));
    assert_eq!(summary["count"].as_u64(), Some(cells as u64), "{summary}");
    assert_eq!(
        states(&mut h, &wid),
        ["done", "done", "done", "done", "done", "ready"]
    );

    // The person checks the counts and the slide is done.
    assert!(
        h.query_by_label("Check the counts: Tissue and tumour segmentation (H&E)")
            .is_some(),
        "no counts check"
    );
    assert!(
        h.query_by_label("Cell detector: Nuclei by threshold")
            .is_some()
    );
    shot(&mut h, "he-tumour-counts.png");
    // The region check, done, has made way for it.
    assert!(
        h.query_by_label_contains("Accept the tumour region")
            .is_none()
    );
    h.get_by_label("yes").click();
    h.run_steps(2);
    h.get_by_label("Save").click();
    settle(&mut h);
    assert!(states(&mut h, &wid).iter().all(|s| s == "done"));
}
