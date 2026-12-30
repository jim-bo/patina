//! The ImmunoProfile-style multiplex IF workflow on a library project,
//! clicked through as a person would, on a small made-up 6-channel slide
//! (DAPI, CD8, PD-1, PD-L1, FOXP3, CK): tumour cells (CK+, a quarter
//! PD-L1+) on the left, immune cells (half CD8+, half PD-1+, a quarter
//! FOXP3+) on the right. The pathologist checks the H&E; the technician
//! draws ROIs and the tumour border; the pathologist sends them back once,
//! then approves; cells are detected and measured in the ROIs; the
//! technician sets the marker thresholds; the slide is scored (densities,
//! PD-L1 TPS and CPS); the pathologist signs out and the case report is
//! written. No server. See `docs/workflows.md`.

use crate::common;

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use patina_app::{Source, StartOptions, ViewerApp};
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

/// As the person at the desk (a click whose answer we want to read).
fn by_person(h: &mut Harness<'_, ViewerApp>, id: &str, args: Value) -> Result<Value, String> {
    h.state_mut().invoke(id, &args, Source::User)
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

const N: u32 = 1024;
const STEP: u32 = 32;

/// The slide: a cell every 32 px (16 µm) of 0.5 µm pixels.
fn mif_slide(path: &std::path::Path) {
    let names = ["DAPI", "CD8", "PD-1", "PD-L1", "FOXP3", "CK"];
    let mut ch: Vec<Vec<u8>> = vec![vec![8u8; (N * N) as usize]; names.len()];
    for y in 0..N {
        for x in 0..N {
            let (gx, gy) = (x / STEP, y / STEP);
            let dx = (x % STEP) as i32 - 16;
            let dy = (y % STEP) as i32 - 16;
            let r2 = dx * dx + dy * dy;
            let i = (y * N + x) as usize;
            let nucleus = r2 <= 36;
            let ring = (49..=196).contains(&r2);
            if nucleus {
                ch[0][i] = 200;
            }
            if gx < 16 {
                // Tumour: CK in the cytoplasm, PD-L1 on every fourth row.
                if ring {
                    ch[5][i] = 200;
                    if gy % 4 == 0 {
                        ch[3][i] = 200;
                    }
                }
            } else {
                if ring && (gx + gy) % 2 == 0 {
                    ch[1][i] = 200;
                }
                if ring && gy % 2 == 0 {
                    ch[2][i] = 200;
                }
                if nucleus && gx % 4 == 3 {
                    ch[4][i] = 200;
                }
            }
        }
    }
    let list: Vec<(&str, Vec<u8>)> = names.iter().copied().zip(ch).collect();
    patina_phi::synth::multiplex_ome_tiff(path, N, N, &list, 0.5).unwrap();
}

fn states(h: &mut Harness<'_, ViewerApp>, wid: &str) -> Vec<(String, String)> {
    let s = run(
        h,
        "workflow.status",
        json!({"server": "local", "project": "IO lab", "workflow": wid}),
    );
    let steps: Vec<String> = s["grid"]["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["id"].as_str().unwrap().to_owned())
        .collect();
    let st = s["grid"]["cases"][0]["slides"][0]["states"]
        .as_array()
        .unwrap_or_else(|| panic!("{s}"));
    steps
        .into_iter()
        .zip(st.iter().map(|x| x.as_str().unwrap().to_owned()))
        .collect()
}

fn state(h: &mut Harness<'_, ViewerApp>, wid: &str, step: &str) -> String {
    states(h, wid)
        .into_iter()
        .find(|(s, _)| s == step)
        .map(|(_, x)| x)
        .unwrap_or_else(|| panic!("no step {step}"))
}

fn record(h: &mut Harness<'_, ViewerApp>, wid: &str, step: &str) -> Value {
    let s = run(h, "project.slide", json!({ "slide": "case1.ome.tif" }));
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

fn answer(
    h: &mut Harness<'_, ViewerApp>,
    wid: &str,
    step: &str,
    a: Value,
) -> Result<Value, String> {
    by_person(
        h,
        "workflow.answer",
        json!({"server": "local", "project": "IO lab", "workflow": wid, "slide": "case1.ome.tif", "step": step, "answers": a}),
    )
}

#[test]
fn immunoprofile_runs_on_a_library_project() {
    // Untested templates are offered only with the experimental switch.
    patina_core::workflow::set_experimental(true);
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("case1.ome.tif");
    mif_slide(&file);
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
    run(&mut h, "project.new", json!({ "name": "IO lab" }));
    run(&mut h, "project.add-slides", json!({ "paths": [file] }));
    settle(&mut h);
    settle(&mut h);

    // Set up workflow…: ImmunoProfile, with its panel shown as a setting.
    h.get_by_label("Set up workflow…").click();
    settle(&mut h);
    h.get_all_by_value("Slide QC").next().unwrap().click();
    h.run_steps(3);
    h.get_by_label("ImmunoProfile mIF").click();
    settle(&mut h);
    assert!(
        h.query_all_by_label("Panel").count() == 2,
        "no panel setting"
    );
    assert!(h.query_all_by_label("Tumour marker").count() == 2);
    shot(&mut h, "mif-setup.png");
    h.get_by_label("Set up").click();
    settle(&mut h);
    let list = run(
        &mut h,
        "workflow.status",
        json!({"server": "local", "project": "IO lab"}),
    );
    assert_eq!(list[0]["template"], "mif-immunoprofile", "{list}");
    let wid = list[0]["id"].as_str().unwrap().to_owned();
    // The PHI check on import registers the case.
    assert_eq!(
        state(&mut h, &wid, "register"),
        "done",
        "{:?}",
        states(&mut h, &wid)
    );
    assert_eq!(state(&mut h, &wid, "he"), "ready");

    // The pathologist: enough tumour on the H&E.
    run(
        &mut h,
        "project.open-slide",
        json!({ "slide": "case1.ome.tif" }),
    );
    settle(&mut h);
    settle(&mut h);
    assert!(
        h.query_by_label_contains("H&E adequacy: ImmunoProfile")
            .is_some(),
        "no H&E check"
    );
    h.get_by_label("yes").click();
    h.run_steps(2);
    h.get_by_label("Save").click();
    settle(&mut h);
    assert_eq!(state(&mut h, &wid, "rois"), "ready");

    // The technician: ROIs and the tumour border. Two ROIs are too few.
    assert!(
        h.query_by_label("Draw 3 to 6 ROI annotations on the slide.")
            .is_some()
    );
    // The project has no such class until the sheet's button adds it (#591).
    let has_roi = |h: &mut Harness<'_, ViewerApp>| {
        let list = run(h, "objects.classes", json!({}));
        list.as_array().unwrap().iter().any(|c| c["name"] == "ROI")
    };
    assert!(!has_roi(&mut h));
    h.get_by_label("Use class ROI").click();
    settle(&mut h);
    assert!(has_roi(&mut h));
    for y in [0, 256] {
        run(
            &mut h,
            "objects.add",
            json!({"rectangle": [0, y, 1024, 256], "class": "ROI"}),
        );
    }
    run(
        &mut h,
        "objects.add",
        json!({"rectangle": [0, 0, 512, 1024], "class": "Tumor"}),
    );
    settle(&mut h);
    let e = answer(&mut h, &wid, "rois", json!({})).unwrap_err();
    assert!(e.contains("3 to 6 ROI"), "{e}");
    run(
        &mut h,
        "objects.add",
        json!({"rectangle": [0, 512, 1024, 256], "class": "ROI"}),
    );
    settle(&mut h);
    h.get_by_label("Save").click();
    settle(&mut h);
    assert_eq!(state(&mut h, &wid, "rois"), "done");
    assert_eq!(record(&mut h, &wid, "rois")["outputs"]["rois"], 3);

    // The pathologist sends them back once, with a note.
    assert!(
        h.query_by_label_contains("Approve ROIs and border")
            .is_some()
    );
    let e = answer(
        &mut h,
        &wid,
        "approve-rois",
        json!({"verdict": "send back"}),
    )
    .unwrap_err();
    assert!(e.contains("note"), "{e}");
    answer(
        &mut h,
        &wid,
        "approve-rois",
        json!({"verdict": "send back", "note": "Border misses the edge"}),
    )
    .unwrap();
    settle(&mut h);
    assert_eq!(state(&mut h, &wid, "rois"), "sent_back");
    assert_eq!(state(&mut h, &wid, "approve-rois"), "waiting");
    assert!(
        h.query_by_label_contains("Border misses the edge")
            .is_some(),
        "no note on the sent-back sheet"
    );
    shot(&mut h, "mif-sent-back.png");
    h.get_by_label("Save").click();
    settle(&mut h);
    assert_eq!(state(&mut h, &wid, "approve-rois"), "ready");
    h.get_by_label("approve").click();
    h.run_steps(2);
    h.get_by_label("Save").click();
    settle(&mut h);
    assert_eq!(state(&mut h, &wid, "detect"), "ready");

    // Detect and measure in the ROIs (nuclei by threshold on DAPI).
    run(
        &mut h,
        "workflow.run",
        json!({"server": "local", "project": "IO lab", "workflow": wid}),
    );
    settle(&mut h);
    let d = record(&mut h, &wid, "detect");
    assert_eq!(d["outputs"]["detector"], "nuclei-threshold", "{d}");
    // 3 ROIs of 8 rows x 32 cells.
    assert_eq!(d["outputs"]["cells"], 768, "{d}");

    // Thresholds: none yet, so the sheet can't be saved.
    assert!(h.query_by_label_contains("in the Gating panel").is_some());
    let e = answer(&mut h, &wid, "train", json!({})).unwrap_err();
    assert!(e.contains("CD8"), "{e}");
    for m in ["CD8", "PD-1", "PD-L1", "FOXP3", "CK"] {
        run(
            &mut h,
            "multiplex.set-gate",
            json!({"marker": m, "threshold": 30}),
        );
    }
    settle(&mut h);
    h.get_by_label("Save").click();
    settle(&mut h);
    assert_eq!(state(&mut h, &wid, "train"), "done");

    // Scored: a quarter of tumour cells PD-L1+, half the immune cells CD8+.
    run(
        &mut h,
        "workflow.run",
        json!({"server": "local", "project": "IO lab", "workflow": wid}),
    );
    settle(&mut h);
    let sc = record(&mut h, &wid, "score")["outputs"].clone();
    assert_eq!(sc["tumour_cells"], 384, "{sc}");
    assert_eq!(sc["pd_l1_tps"], 25.0, "{sc}");
    assert_eq!(sc["pd_l1_cps"], 25.0, "{sc}");
    // 192 CD8+ cells in 3 x 1024 x 256 px of 0.5 µm (0.197 mm²).
    let cd8 = sc["cd8_per_mm2"].as_f64().unwrap();
    assert!((cd8 - 977.0).abs() < 5.0, "{sc}");
    assert!(sc["cd8_pd_1_per_mm2"].as_f64().unwrap() > 0.0, "{sc}");
    assert!(sc["foxp3_per_mm2"].as_f64().unwrap() > 0.0, "{sc}");

    // The pathologist signs out; the case report is written.
    assert!(
        h.query_by_label("PD-L1 TPS: 25%").is_some(),
        "no scores on the sheet"
    );
    assert!(
        h.query_by_label_contains("CPS counts every PD-L1+ cell")
            .is_some(),
        "the sheet does not say what the scores are"
    );
    shot(&mut h, "mif-sign-out.png");
    h.get_by_label("yes").click();
    h.run_steps(2);
    h.get_by_label("Save").click();
    settle(&mut h);
    run(
        &mut h,
        "workflow.run",
        json!({"server": "local", "project": "IO lab", "workflow": wid}),
    );
    settle(&mut h);
    let r = record(&mut h, &wid, "report");
    let path = r["outputs"]["report"].as_str().unwrap().to_owned();
    let csv = std::fs::read_to_string(&path).unwrap();
    assert!(csv.contains("score.pd_l1_tps"), "{csv}");
    assert!(csv.contains("sign-out.by"), "{csv}");
    assert!(csv.contains("CPS counts every PD-L1+ cell"), "{csv}");
    assert!(
        states(&mut h, &wid).iter().all(|(_, s)| s == "done"),
        "{:?}",
        states(&mut h, &wid)
    );
}
