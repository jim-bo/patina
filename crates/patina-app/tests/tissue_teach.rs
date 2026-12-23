//! Teaching a tissue classifier on a library project, clicked through as a
//! person would, on small made-up H&E slides: an agent drafts example
//! areas, which nothing learns from; the person corrects and approves them;
//! Run automatic steps trains a classifier and maps the slides; a map sent
//! back reopens the examples, and the classifier is trained again. A slide
//! held out scores it. Colour and texture only, so no model is needed.
//! See `docs/workflows.md`.

mod common;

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
/// tumour.
fn he_slide(path: &std::path::Path) {
    let n = SIZE;
    let mut rgb = Vec::with_capacity((n * n * 3) as usize);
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
}

/// Each slide's step states in the run, by slide name.
fn states(h: &mut Harness<'_, ViewerApp>, wid: &str, slide: &str) -> Vec<String> {
    let g = run(
        h,
        "workflow.status",
        json!({"server": "local", "project": "Teach", "workflow": wid}),
    )["grid"]
        .clone();
    g["cases"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|c| c["slides"].as_array().unwrap())
        .find(|s| s["name"] == slide)
        .unwrap_or_else(|| panic!("no {slide}: {g}"))["states"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap().to_owned())
        .collect()
}

/// The open slide's annotations that an agent drafted.
fn drafts(h: &mut Harness<'_, ViewerApp>) -> usize {
    run(h, "objects.get", json!({}))["features"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| !f["properties"]["draft"].is_null())
        .count()
}

fn open(h: &mut Harness<'_, ViewerApp>, slide: &str) {
    run(h, "project.open-slide", json!({ "slide": slide }));
    settle(h);
}

fn add(h: &mut Harness<'_, ViewerApp>, rect: [u32; 4], class: &str, draft: bool) {
    run(
        h,
        "objects.add",
        json!({"rectangle": rect, "class": class, "draft": draft, "select": false}),
    );
}

#[test]
fn a_person_corrects_approves_and_retrains() {
    patina_core::workflow::set_experimental(true);
    let dir = tempfile::tempdir().unwrap();
    let files = ["a.svs", "b.svs", "held.svs"].map(|n| dir.path().join(n));
    for f in &files {
        he_slide(f);
    }
    let config = dir.path().join("config");
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(
        config.join("settings.json"),
        json!({ "data_dir": dir.path().join("data") }).to_string(),
    )
    .unwrap();
    let mut h = harness(StartOptions {
        config_dir: Some(config),
        ..Default::default()
    });
    settle(&mut h);
    run(&mut h, "project.new", json!({ "name": "Teach" }));
    run(&mut h, "project.add-slides", json!({ "paths": files }));
    settle(&mut h);
    run(
        &mut h,
        "project.set-metadata",
        json!({"slides": ["held.svs"], "pairs": {"Classifier use": "held out"}}),
    );

    // The person's own areas on the held-out slide, to score against.
    open(&mut h, "held.svs");
    add(&mut h, [0, 192, 1400, 1856], "Tumor", false);
    add(&mut h, [1400, 192, 648, 1856], "Stroma", false);
    // The agent's drafts on the others; one of b's has the wrong class.
    open(&mut h, "b.svs");
    add(&mut h, [200, 600, 400, 400], "Tumor", true);
    open(&mut h, "a.svs");
    add(&mut h, [200, 600, 400, 400], "Tumor", true);
    add(&mut h, [1600, 1200, 300, 400], "Stroma", true);
    settle(&mut h);
    shot(&mut h, "tissue-teach-drafts.png");

    // Nothing learns from drafts, and an agent can't approve them.
    let e = h
        .state_mut()
        .invoke(
            "classify.train",
            &json!({"name": "x", "classes": ["Tumor", "Stroma"]}),
            Source::Agent,
        )
        .unwrap_err();
    assert!(e.contains("draw some Tumor"), "{e}");
    let e = h
        .state_mut()
        .invoke("classify.approve-drafts", &json!({}), Source::Agent)
        .unwrap_err();
    assert!(e.contains("person"), "{e}");

    let w = run(
        &mut h,
        "workflow.create",
        json!({"server": "local", "project": "Teach", "template": "tissue-teach",
               "settings": {"classes": "Tumor, Stroma", "model": "", "um_per_px": 4}}),
    );
    let wid = w["id"].as_str().unwrap().to_owned();
    settle(&mut h);
    assert_eq!(
        states(&mut h, &wid, "a.svs"),
        ["ready", "waiting", "waiting", "waiting"]
    );
    assert_eq!(states(&mut h, &wid, "held.svs"), ["skipped"; 4]);

    // The sheet beside slide a counts its areas; the person approves them.
    let title = "Correct the example areas: Teach a tissue classifier (H&E)";
    assert!(h.query_by_label(title).is_some(), "no examples sheet");
    assert!(
        h.query_by_label("1 Tumor, 1 Stroma. Still drafts: 2")
            .is_some()
    );
    shot(&mut h, "tissue-teach-examples.png");
    h.get_by_label("yes").click();
    h.run_steps(2);
    h.get_by_label("Save").click();
    settle(&mut h);
    assert_eq!(drafts(&mut h), 0);
    assert!(h.query_by_label("1 Tumor, 1 Stroma").is_some());
    let f = run(&mut h, "objects.get", json!({}));
    assert_eq!(
        f["features"][0]["properties"]["approved"]["drafted_by"],
        "agent",
        "{f}"
    );

    // Train and map, in the background: slide a's map is ready to check.
    h.get_by_label("Run automatic steps").click();
    settle(&mut h);
    assert_eq!(
        states(&mut h, &wid, "a.svs"),
        ["done", "done", "done", "ready"]
    );
    assert_eq!(states(&mut h, &wid, "b.svs")[0], "ready");
    let kept = run(&mut h, "classify.list", json!({}))["classifiers"][0].clone();
    assert_eq!(kept["name"], "Tissue");
    assert_eq!(kept["from_drafts"], false);
    let dice = kept["held_out"]["classes"]["Tumor"]["dice"]
        .as_f64()
        .unwrap();
    assert!(dice > 0.9, "{kept}");
    shot(&mut h, "tissue-teach-check.png");

    // Not good enough: back it goes, with a note.
    h.get_by_label("send back").click();
    h.run_steps(2);
    let r = h.state_mut().invoke(
        "workflow.answer",
        &json!({"server": "local", "project": "Teach", "workflow": wid, "slide": "a.svs",
                "step": "check", "answers": {"verdict": "send back", "note": "edge is off"}}),
        Source::User,
    );
    r.unwrap();
    settle(&mut h);
    assert_eq!(
        states(&mut h, &wid, "a.svs"),
        ["sent_back", "done", "done", "waiting"]
    );
    assert!(h.query_by_label_contains("edge is off").is_some());

    // One more area, saved again: the classifier is due again.
    let first = kept["trained_on"].clone();
    add(&mut h, [1500, 300, 400, 500], "Stroma", false);
    h.run_steps(2);
    h.get_by_label("Save").click();
    settle(&mut h);
    assert_eq!(
        states(&mut h, &wid, "a.svs"),
        ["done", "stale", "waiting", "waiting"]
    );
    h.get_by_label("Run automatic steps").click();
    settle(&mut h);
    assert_eq!(
        states(&mut h, &wid, "a.svs"),
        ["done", "done", "done", "ready"]
    );
    let kept = run(&mut h, "classify.list", json!({}))["classifiers"][0].clone();
    assert_ne!(kept["trained_on"], first, "{kept}");
    h.get_by_label("approve").click();
    h.run_steps(2);
    h.get_by_label("Save").click();
    settle(&mut h);
    assert_eq!(states(&mut h, &wid, "a.svs"), ["done"; 4]);
}
