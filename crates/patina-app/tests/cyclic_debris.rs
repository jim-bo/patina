//! The cyclic multiplex and debris clean-up workflows on a library
//! project, clicked through as a person would, on a small made-up
//! registered 2-cycle slide (DNA1, CD3, CD8, DNA2): a cell every 32 px,
//! CD3+ on the left (half of them CD8+), an antibody aggregate in the top
//! right corner, a row of oversized nuclei, and a bottom row lost before
//! the second cycle (no DNA2). See `docs/workflows.md`.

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

fn shot(h: &mut Harness<'_, ViewerApp>, name: &str) {
    if let Some(out) = std::env::var_os("PATINA_SCREENSHOT_DIR") {
        let out = std::path::PathBuf::from(out);
        std::fs::create_dir_all(&out).unwrap();
        if let Ok(img) = h.render() {
            img.save(out.join(name)).unwrap();
        }
    }
}

const N: u32 = 512;
const STEP: u32 = 32;

fn cyclic_slide(path: &std::path::Path) {
    let names = ["DNA1", "CD3", "CD8", "DNA2"];
    let mut ch: Vec<Vec<u8>> = vec![vec![8u8; (N * N) as usize]; names.len()];
    for y in 0..N {
        for x in 0..N {
            let (gx, gy) = (x / STEP, y / STEP);
            let dx = (x % STEP) as i32 - 16;
            let dy = (y % STEP) as i32 - 16;
            let r2 = dx * dx + dy * dy;
            let i = (y * N + x) as usize;
            // Row 14 has oversized nuclei.
            let nucleus = r2 <= if gy == 14 { 100 } else { 36 };
            let ring = (121..=196).contains(&r2);
            if nucleus {
                ch[0][i] = 200;
                // Row 15 came off before the second cycle.
                if gy != 15 {
                    ch[3][i] = 200;
                }
            }
            if gx < 8 && ring {
                ch[1][i] = 200;
                if gy % 2 == 0 {
                    ch[2][i] = 200;
                }
            }
            // An antibody aggregate, top right.
            if gx >= 12 && gy < 4 && (x + y) % 3 == 0 {
                ch[2][i] = 255;
            }
        }
    }
    let list: Vec<(&str, Vec<u8>)> = names.iter().copied().zip(ch).collect();
    patina_phi::synth::multiplex_ome_tiff(path, N, N, &list, 0.5).unwrap();
}

/// A library project with the slide, a run of `template` set up through
/// Set up workflow…, and the slide open. Returns the harness and run id.
fn set_up(dir: &std::path::Path, template: &str) -> (Harness<'static, ViewerApp>, String) {
    let file = dir.join("cycif.ome.tif");
    cyclic_slide(&file);
    let options = StartOptions {
        config_dir: Some(dir.join("config")),
        ..Default::default()
    };
    let mut h = harness(options);
    settle(&mut h);
    run(&mut h, "project.new", json!({ "name": "CyCIF lab" }));
    run(&mut h, "project.add-slides", json!({ "paths": [file] }));
    settle(&mut h);
    h.get_by_label("Set up workflow…").click();
    settle(&mut h);
    h.get_all_by_value("Slide QC").next().unwrap().click();
    h.run_steps(3);
    h.get_by_label(template).click();
    settle(&mut h);
    h.get_by_label("Set up").click();
    settle(&mut h);
    let list = run(
        &mut h,
        "workflow.status",
        json!({"server": "local", "project": "CyCIF lab"}),
    );
    let wid = list[0]["id"].as_str().unwrap().to_owned();
    run(
        &mut h,
        "project.open-slide",
        json!({ "slide": "cycif.ome.tif" }),
    );
    settle(&mut h);
    settle(&mut h);
    (h, wid)
}

fn step(h: &mut Harness<'_, ViewerApp>, wid: &str) {
    run(
        h,
        "workflow.run",
        json!({"server": "local", "project": "CyCIF lab", "workflow": wid}),
    );
    settle(h);
}

fn record(h: &mut Harness<'_, ViewerApp>, wid: &str, step: &str) -> Value {
    let s = run(h, "project.slide", json!({ "slide": "cycif.ome.tif" }));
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

fn all_done(h: &mut Harness<'_, ViewerApp>, wid: &str) -> bool {
    let s = run(
        h,
        "workflow.status",
        json!({"server": "local", "project": "CyCIF lab", "workflow": wid}),
    );
    s["grid"]["cases"][0]["slides"][0]["states"]
        .as_array()
        .unwrap()
        .iter()
        .all(|x| x == "done")
}

#[test]
fn cyclic_multiplex_segments_gates_and_phenotypes() {
    // Untested templates are offered only with the experimental switch.
    patina_core::workflow::set_experimental(true);
    let dir = tempfile::tempdir().unwrap();
    let (mut h, wid) = set_up(dir.path(), "Cyclic multiplex");

    // The analyst checks the cycles line up.
    assert!(
        h.query_by_label_contains("Channel and cycle check")
            .is_some()
    );
    h.get_by_label("yes").click();
    h.run_steps(2);
    h.get_by_label("Save").click();
    settle(&mut h);

    // Segment (nuclei by threshold on DNA1) and quantify every channel.
    step(&mut h, &wid);
    assert_eq!(record(&mut h, &wid, "segment")["outputs"]["cells"], 256);
    let q = record(&mut h, &wid, "quantify");
    assert!(q["outputs"]["columns"].as_u64().unwrap() >= 16, "{q}");

    // Gates and phenotypes in the Gating panel; the sheet needs a gate.
    assert!(h.query_by_label_contains("in the Gating panel").is_some());
    let e = by_person(&mut h, &wid, "gates", json!({})).unwrap_err();
    assert!(e.contains("at least one marker"), "{e}");
    for m in ["CD3", "CD8"] {
        run(
            &mut h,
            "multiplex.set-gate",
            json!({"marker": m, "threshold": 30}),
        );
    }
    run(
        &mut h,
        "multiplex.set-phenotype",
        json!({"name": "T cell", "positive": ["CD3"]}),
    );
    run(
        &mut h,
        "multiplex.set-phenotype",
        json!({"name": "Cytotoxic T", "positive": ["CD3", "CD8"], "parent": "T cell"}),
    );
    settle(&mut h);
    h.get_by_label("Save").click();
    settle(&mut h);

    // Phenotypes called: 128 CD3+ cells on the left, half of them CD8+.
    step(&mut h, &wid);
    let p = record(&mut h, &wid, "phenotype")["outputs"].clone();
    assert_eq!(p["cytotoxic_t_cells"], 64, "{p}");
    assert_eq!(p["t_cell_cells"], 64, "{p}");
    assert!(h.query_by_label_contains("Verify phenotypes").is_some());
    shot(&mut h, "cyclic-verify.png");
    h.get_by_label("yes").click();
    h.run_steps(2);
    h.get_by_label("Save").click();
    settle(&mut h);
    assert!(all_done(&mut h, &wid));
}

#[test]
fn debris_cleanup_removes_flagged_cells() {
    // Untested templates are offered only with the experimental switch.
    patina_core::workflow::set_experimental(true);
    let dir = tempfile::tempdir().unwrap();
    let (mut h, wid) = set_up(dir.path(), "Debris clean-up");
    step(&mut h, &wid);
    assert_eq!(record(&mut h, &wid, "segment")["outputs"]["cells"], 256);

    // The aggregate, top right, as an Artefact area.
    assert!(h.query_by_label_contains("Mark artefact regions").is_some());
    run(
        &mut h,
        "objects.add-class",
        json!({"name": "Artefact", "color": "#808080"}),
    );
    run(
        &mut h,
        "objects.add",
        json!({"rectangle": [384, 0, 128, 128], "class": "Artefact"}),
    );
    settle(&mut h);
    h.get_by_label("Save").click();
    settle(&mut h);

    // Cut-offs: nuclei over 50 µm² go (row 14's are 78 µm²). The
    // template opens the cut-offs to agents, and the record says an agent
    // set them.
    let cut = answer(
        &mut h,
        Source::Agent,
        &wid,
        "cutoffs",
        json!({"dna_min": 50, "area_max": 50}),
    );
    assert!(cut.is_ok(), "{cut:?}");
    assert_eq!(cut.unwrap()["record"]["agent"], true);
    settle(&mut h);
    // Cycle loss: cells whose DNA2 is under half their DNA1 go.
    assert!(h.query_by_label_contains("Cycle correlation").is_some());
    let cyc = answer(
        &mut h,
        Source::Agent,
        &wid,
        "cycles",
        json!({"ratio_min": 0.5}),
    );
    assert!(cyc.is_ok(), "{cyc:?}");
    settle(&mut h);

    step(&mut h, &wid);
    let r = record(&mut h, &wid, "remove")["outputs"].clone();
    assert_eq!(r["in_artefacts"], 16, "{r}");
    assert_eq!(r["dna_cutoff"], 0, "{r}");
    assert_eq!(r["area_cutoff"], 16, "{r}");
    assert_eq!(r["cycle_loss"], 16, "{r}");
    assert_eq!(r["kept"], 208, "{r}");
    let summary = run(&mut h, "detections.summary", json!({}));
    assert_eq!(summary["count"], 208, "{summary}");
    // Where they were, as Removed points over the slide.
    let anns = run(&mut h, "objects.get", json!({}));
    assert!(
        anns["features"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["properties"]["classification"]["name"] == "Removed"),
        "{anns}"
    );
    assert!(
        h.query_by_label_contains("Check what was removed")
            .is_some()
    );
    shot(&mut h, "debris-check.png");
    // The final check is a person's sign-off: an agent is refused.
    let e = answer(&mut h, Source::Agent, &wid, "check", json!({"ok": "yes"})).unwrap_err();
    assert!(e.contains("sign-off"), "{e}");
    // ("no" is also the Selected panel's Locked value.)
    let done = by_person(&mut h, &wid, "check", json!({"ok": "no"})).unwrap();
    assert!(done["record"].get("agent").is_none(), "{done}");
    settle(&mut h);
    assert!(all_done(&mut h, &wid));
}

fn by_person(
    h: &mut Harness<'_, ViewerApp>,
    wid: &str,
    step: &str,
    a: Value,
) -> Result<Value, String> {
    answer(h, Source::User, wid, step, a)
}

fn answer(
    h: &mut Harness<'_, ViewerApp>,
    who: Source,
    wid: &str,
    step: &str,
    a: Value,
) -> Result<Value, String> {
    let args = json!({"server": "local", "project": "CyCIF lab", "workflow": wid, "slide": "cycif.ome.tif", "step": step, "answers": a});
    // An "agent": false argument cannot make an agent a person: it is not
    // an argument at all, and is refused.
    let mut posing = args.clone();
    posing["agent"] = json!(false);
    let e = h
        .state_mut()
        .invoke("workflow.answer", &posing, who)
        .unwrap_err();
    assert!(e.contains("unknown argument agent"), "{e}");
    h.state_mut().invoke("workflow.answer", &args, who)
}
