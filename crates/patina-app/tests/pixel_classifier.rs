//! The pixel classifier clicked through as a person would, on a small
//! made-up H&E slide: tumour (dense purple nuclei) on the left, stroma
//! (pale pink with fibres) on the right, glass along the top. The person
//! draws one example of each, opens Analyze > Pixel classifier…, trains,
//! and applies it; each half comes back as an annotation of its class with
//! its area. See `docs/pixel-classifier.md`.

use crate::common;

use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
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

/// 1024 x 1024 pixels of 2 µm: tumour left, stroma right, glass on top.
fn he_slide(path: &std::path::Path) {
    let n = 1024u32;
    let mut rgb = Vec::with_capacity((n * n * 3) as usize);
    for y in 0..n {
        for x in 0..n {
            let p = if y < 96 {
                [245, 245, 247]
            } else if x < n / 2 {
                if (x / 6 + y / 6) % 2 == 0 {
                    [80, 50, 140]
                } else {
                    [160, 110, 180]
                }
            } else if (x + 2 * y) % 23 < 2 {
                [200, 90, 150]
            } else {
                [235, 170, 200]
            };
            rgb.extend_from_slice(&p);
        }
    }
    let desc = aperio_description(&[("AppMag", "20"), ("MPP", "2.0")]);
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

fn pixel_annotations(h: &mut Harness<'_, ViewerApp>) -> Vec<Value> {
    let g = run(h, "objects.get", json!({}));
    g["features"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|f| f["properties"]["pixelClassifier"] == "Tissue")
        .collect()
}

#[test]
fn a_person_trains_a_pixel_classifier_and_applies_it() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("he.svs");
    he_slide(&file);
    let options = StartOptions {
        config_dir: Some(dir.path().join("config")),
        ..Default::default()
    };
    let mut h = harness(options);
    settle(&mut h);
    run(&mut h, "project.new", json!({ "name": "H&E" }));
    run(&mut h, "project.add-slides", json!({ "paths": [file] }));
    settle(&mut h);
    run(&mut h, "project.open-slide", json!({ "slide": "he.svs" }));
    settle(&mut h);
    // One example of each class (level-0 pixels).
    run(
        &mut h,
        "objects.add",
        json!({"rectangle": [100, 300, 200, 200], "class": "Tumor"}),
    );
    run(
        &mut h,
        "objects.add",
        json!({"rectangle": [700, 600, 200, 200], "class": "Stroma"}),
    );
    settle(&mut h);

    // The dialog lists both classes, ticked; Train learns them.
    let d = run(&mut h, "classify.dialog", json!({}));
    assert_eq!(d["classes"].as_array().map(Vec::len), Some(2), "{d}");
    settle(&mut h);
    assert!(h.query_by_label("Pixel classifier").is_some());
    assert_eq!(h.query_all_by_label("1 example").count(), 2);
    h.get_by_label("Train").click();
    settle(&mut h);
    assert!(
        h.query_by_label_contains("% on held-back pixels of the same slides")
            .is_some(),
        "no training result; the window reads: {:?}",
        h.query_all_by(|_| true)
            .filter_map(|n| n.accesskit_node().label().or(n.accesskit_node().value()))
            .collect::<Vec<_>>()
    );
    let list = run(&mut h, "classify.list", json!({}));
    let c = &list["classifiers"][0];
    assert_eq!(c["name"], "Tissue", "{list}");
    assert!(c["accuracy"].as_f64().unwrap() > 0.95, "{list}");

    // Apply to this slide: one annotation per class, each about half the
    // tissue (1024 x 928 px of 2 µm, so ~1.9 mm² a half).
    h.get_by_label("Apply to this slide").click();
    settle(&mut h);
    assert!(h.query_by_label("Classified 1 slide(s).").is_some());
    shot(&mut h, "pixel-classifier-dialog.png");
    let px = pixel_annotations(&mut h);
    assert_eq!(px.len(), 2, "{px:?}");
    let s = run(&mut h, "project.slide", json!({ "slide": "he.svs" }));
    let area = |class: &str| -> f64 {
        s["metadata"]
            .as_array()
            .unwrap()
            .iter()
            .find(|kv| kv["source"] == "classify" && kv["key"] == format!("Tissue {class} mm2"))
            .and_then(|kv| kv["value"].as_str()?.parse().ok())
            .unwrap_or_else(|| panic!("no {class} area: {s}"))
    };
    assert!((area("Tumor") - 1.9).abs() < 0.25, "{}", area("Tumor"));
    assert!((area("Stroma") - 1.9).abs() < 0.25, "{}", area("Stroma"));
    run(&mut h, "classify.dialog", json!({ "close": true }));
    settle(&mut h);
    shot(&mut h, "pixel-classifier-result.png");

    // Applying again replaces its own annotations, keeping the examples.
    run(&mut h, "classify.pixels", json!({ "classifier": "Tissue" }));
    settle(&mut h);
    assert_eq!(pixel_annotations(&mut h).len(), 2);
    let all = run(&mut h, "objects.get", json!({}));
    assert_eq!(all["features"].as_array().map(Vec::len), Some(4), "{all}");

    // Issue 440: training again under the same name can be undone.
    let trained_at = |h: &mut Harness<'_, ViewerApp>| {
        let list = run(h, "classify.list", json!({}));
        assert_eq!(list["classifiers"].as_array().map(Vec::len), Some(1));
        list["classifiers"][0]["um_per_px"].clone()
    };
    let first = trained_at(&mut h);
    run(
        &mut h,
        "classify.train",
        json!({"name": "Tissue", "classes": ["Tumor", "Stroma"], "um_per_px": 8.0}),
    );
    let second = trained_at(&mut h);
    assert_ne!(first, second);
    run(&mut h, "edit.undo", json!({}));
    assert_eq!(trained_at(&mut h), first);
    run(&mut h, "edit.redo", json!({}));
    assert_eq!(trained_at(&mut h), second);

    // Training needs two classes with examples.
    let e = h
        .state_mut()
        .invoke(
            "classify.train",
            &json!({"name": "x", "classes": ["Tumor", "Necrosis"]}),
            Source::Agent,
        )
        .unwrap_err();
    assert!(e.contains("Necrosis"), "{e}");
}
