//! The workflow templates on real public slides, from set-up to the last
//! sign-off. Ignored: it needs real slides, and it downloads the cell and
//! tissue models. The folder holds:
//!
//! - `TCGA-<case>-DX1.ome.tif` and `.geojson` for the six cases below: about
//!   1 mm² of each at full resolution (TCGA-BRCA from the Imaging Data
//!   Commons), with example areas for the four to teach from and the BCSS
//!   experts' outlines for the two held out;
//! - `orion.ome.tif`: 2048² pixels of an Orion colorectal slide, with
//!   channels Hoechst, CD8, FOXP3, PD-L1, PD-1 and CK among others;
//! - `cycif.ome.tif`: 1024² pixels of the CRC atlas's CyCIF slide CRC02, all
//!   36 channels, with each round's DNA channel named `DNA`, `DNA (2)` ...
//!
//! ```sh
//! PATINA_REAL_SLIDES=/tmp/real cargo test -p patina-app --test app real_workflows:: \
//!     -- --ignored --nocapture --test-threads 1
//! ```
//!
//! It answers the person's steps itself, so it shows that a workflow runs
//! and what it measures, not that a pathologist would agree.

use crate::common;

use std::path::PathBuf;

use egui_kittest::Harness;
use patina_app::{Source, StartOptions, ViewerApp};
use serde_json::{Value, json};

struct Lab {
    h: Harness<'static, ViewerApp>,
    wid: String,
    _dir: tempfile::TempDir,
}

fn folder() -> PathBuf {
    std::env::var_os("PATINA_REAL_SLIDES")
        .expect("PATINA_REAL_SLIDES: the folder with the slides")
        .into()
}

impl Lab {
    /// A project "Lab" with these slides of the folder, and the models.
    fn new(slides: &[&str], models: &[&str]) -> Self {
        patina_core::workflow::set_experimental(true);
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("config");
        std::fs::create_dir_all(&config).unwrap();
        // Models are kept beside the slides, for the next run.
        let settings = json!({ "data_dir": folder().join("data") });
        std::fs::write(config.join("settings.json"), settings.to_string()).unwrap();
        let options = StartOptions {
            config_dir: Some(config),
            ..Default::default()
        };
        let h = Harness::builder()
            .with_size(egui::vec2(1280.0, 900.0))
            .with_pixels_per_point(1.0)
            .wgpu_setup(common::shared_gpu())
            .build_eframe(move |cc| ViewerApp::new(cc, options.clone()));
        let mut lab = Self {
            h,
            wid: String::new(),
            _dir: dir,
        };
        lab.settle();
        if !models.is_empty() {
            lab.run("analysis.download-models", json!({ "models": models }));
        }
        lab.run("project.new", json!({ "name": "Lab" }));
        let paths: Vec<PathBuf> = slides.iter().map(|s| folder().join(s)).collect();
        lab.run("project.add-slides", json!({ "paths": paths }));
        lab
    }

    fn settle(&mut self) {
        for _ in 0..120_000 {
            self.h.step();
            if self.h.state().is_settled() && !self.h.state().automation_busy() {
                self.h.run_steps(4);
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("did not settle: {}", self.h.state().state_json());
    }

    fn as_(&mut self, who: Source, id: &str, args: Value) -> Result<Value, String> {
        let r = self.h.state_mut().invoke(id, &args, who);
        self.settle();
        r
    }

    fn run(&mut self, id: &str, args: Value) -> Value {
        self.as_(Source::Agent, id, args)
            .unwrap_or_else(|e| panic!("{id}: {e}"))
    }

    fn set_up(&mut self, template: &str, settings: Value) {
        let w = self.run(
            "workflow.create",
            json!({"server": "local", "project": "Lab", "template": template, "settings": settings}),
        );
        self.wid = w["id"].as_str().unwrap().to_owned();
    }

    /// Run automatic steps; how long it took goes to the log.
    fn automatic(&mut self) {
        let t = std::time::Instant::now();
        let r = self.run(
            "workflow.run",
            json!({"server": "local", "project": "Lab", "workflow": self.wid}),
        );
        println!("  automatic steps: {:.0} s {r}", t.elapsed().as_secs_f32());
    }

    fn answer(&mut self, slide: &str, step: &str, answers: Value) {
        self.as_(
            Source::User,
            "workflow.answer",
            json!({"server": "local", "project": "Lab", "workflow": self.wid,
                   "slide": slide, "step": step, "answers": answers}),
        )
        .unwrap_or_else(|e| panic!("{slide} {step}: {e}"));
    }

    fn open(&mut self, slide: &str) {
        self.run("project.open-slide", json!({ "slide": slide }));
    }

    fn states(&mut self, slide: &str) -> Vec<String> {
        let g = self.run(
            "workflow.status",
            json!({"server": "local", "project": "Lab", "workflow": self.wid}),
        )["grid"]
            .clone();
        let cases = g["cases"].as_array().unwrap();
        let mut slides = cases.iter().flat_map(|c| c["slides"].as_array().unwrap());
        let s = slides.find(|s| s["name"] == slide).unwrap();
        let states = s["states"].as_array().unwrap();
        states
            .iter()
            .map(|x| x.as_str().unwrap().to_owned())
            .collect()
    }

    /// What a step wrote for the slide.
    fn outputs(&mut self, slide: &str, step: &str) -> Value {
        let s = self.run("project.slide", json!({ "slide": slide }));
        let key = format!("step:{}:{step}", self.wid);
        let pairs = s["metadata"].as_array().unwrap();
        let kv = pairs.iter().find(|kv| kv["key"] == key);
        let text = kv.unwrap_or_else(|| panic!("no {step} on {slide}: {s}"))["value"].clone();
        let r: Value = serde_json::from_str(text.as_str().unwrap()).unwrap();
        println!("  {slide} {step}: {}", r["outputs"]);
        r["outputs"].clone()
    }

    fn shot(&mut self, name: &str) {
        self.settle();
        let out = folder().join("pictures");
        std::fs::create_dir_all(&out).unwrap();
        let img = self.h.render().unwrap();
        img.save(out.join(name)).unwrap();
    }

    /// Nothing is left to do; `failed` is a limit a person was asked about.
    fn done(&mut self, slide: &str) {
        let s = self.states(slide);
        let over = |s: &String| s == "done" || s == "failed";
        assert!(s.iter().all(over), "{slide}: {s:?}");
    }
}

/// `tissue-teach` on four breast slides with example areas, scored on two
/// that experts outlined; then `he-tumour` with the classifier it made.
#[test]
#[ignore = "needs real slides"]
fn teach_a_tissue_classifier_then_count_cells_in_the_tumour() {
    let teach = ["A2-A3XX", "AO-A12F", "HN-A2NL", "A7-A26I"];
    let held = ["OL-A5RW", "LL-A740"];
    let file = |s: &str| format!("TCGA-{s}-DX1.ome.tif");
    let all: Vec<String> = teach.iter().chain(&held).map(|s| file(s)).collect();
    let all: Vec<&str> = all.iter().map(String::as_str).collect();
    let mut lab = Lab::new(&all, &["dinov2-small", "stardist-he"]);
    lab.run(
        "project.set-metadata",
        json!({"slides": held.map(file), "pairs": {"Classifier use": "held out"}}),
    );
    for f in &all {
        lab.open(f);
        let areas = folder().join(f.replace(".ome.tif", ".geojson"));
        let areas = std::fs::read_to_string(areas).unwrap();
        lab.run("objects.import", json!({ "geojson": areas }));
    }
    lab.set_up("tissue-teach", json!({}));
    for s in teach.map(file) {
        lab.open(&s);
        lab.answer(&s, "examples", json!({"use": "yes"}));
    }
    lab.automatic();
    let kept = lab.run("classify.list", json!({}))["classifiers"][0].clone();
    println!("  held out: {}", kept["held_out"]);
    let right = kept["held_out"]["accuracy"].as_f64().unwrap();
    assert!(right > 0.5, "{kept}");
    for s in teach.map(file) {
        lab.open(&s);
        lab.shot(&format!("teach-{s}.png"));
        lab.answer(&s, "check", json!({"verdict": "approve"}));
        lab.done(&s);
    }

    lab.set_up("he-tumour", json!({}));
    lab.automatic();
    for s in &all {
        println!("  {s}: {:?}", lab.states(s));
        lab.outputs(s, "classify");
        lab.open(s);
        lab.answer(
            s,
            "region",
            json!({"tumour": "accepted", "adequate": "yes"}),
        );
    }
    lab.automatic();
    for s in &all {
        let d = lab.outputs(s, "detect");
        assert_eq!(d["detector"], "stardist-he", "{d}");
        lab.open(s);
        lab.shot(&format!("tumour-{s}.png"));
        lab.answer(s, "counts", json!({"right": "yes"}));
        lab.done(s);
    }
}

/// `mif-immunoprofile` on a tile of an Orion slide: unmixed, one round.
#[test]
#[ignore = "needs real slides"]
fn immunoprofile_scores_an_orion_tile() {
    let s = "orion.ome.tif";
    let mut lab = Lab::new(&[s], &["stardist-fluo"]);
    lab.set_up("mif-immunoprofile", json!({}));
    println!("  {:?}", lab.states(s));
    lab.open(s);
    lab.answer(s, "he", json!({"cells": "yes"}));
    lab.run(
        "objects.add-class",
        json!({"name": "ROI", "color": "#f0c020"}),
    );
    for r in [
        [100, 100, 600, 600],
        [1300, 200, 600, 600],
        [700, 1300, 600, 600],
    ] {
        lab.run("objects.add", json!({"rectangle": r, "class": "ROI"}));
    }
    lab.run(
        "objects.add",
        json!({"rectangle": [0, 0, 2048, 2048], "class": "Tumor"}),
    );
    lab.answer(s, "rois", json!({}));
    lab.answer(s, "approve-rois", json!({"verdict": "approve"}));
    lab.automatic();
    assert_eq!(lab.outputs(s, "detect")["detector"], "stardist-fluo");
    for (m, t) in [
        ("CD8", 400.0),
        ("PD-1", 400.0),
        ("PD-L1", 500.0),
        ("FOXP3", 260.0),
        ("CK", 700.0),
    ] {
        let r = lab.run("multiplex.set-gate", json!({"marker": m, "threshold": t}));
        println!("  gate {m}: {r}");
    }
    lab.answer(s, "train", json!({}));
    lab.automatic();
    let scores = lab.outputs(s, "score");
    assert!(scores["tumour_cells"].as_u64().unwrap() > 0, "{scores}");
    lab.shot("immunoprofile.png");
    lab.answer(s, "sign-out", json!({"right": "yes"}));
    lab.automatic();
    let report = lab.outputs(s, "report")["report"].clone();
    println!(
        "{}",
        std::fs::read_to_string(report.as_str().unwrap()).unwrap()
    );
    lab.done(s);
}

/// `debris-cleanup`, then `cyclic-multiplex`, on a tile of a CyCIF slide of
/// nine registered rounds, 36 channels.
#[test]
#[ignore = "needs real slides"]
fn cyclic_rounds_are_cleaned_up_and_phenotyped() {
    let s = "cycif.ome.tif";
    let mut lab = Lab::new(&[s], &["stardist-fluo"]);
    lab.set_up("debris-cleanup", json!({}));
    lab.open(s);
    lab.automatic();
    let all = lab.outputs(s, "segment")["cells"].as_u64().unwrap();
    lab.shot("debris-cells.png");
    lab.answer(s, "artefacts", json!({}));
    lab.answer(
        s,
        "cutoffs",
        json!({"dna_min": 2000, "area_min": 15, "area_max": 300}),
    );
    lab.answer(s, "cycles", json!({"ratio_min": 0.3}));
    lab.automatic();
    let r = lab.outputs(s, "remove");
    assert!(r["kept"].as_u64().unwrap() < all, "{r}");
    assert!(r["cycle_loss"].as_u64().unwrap() > 0, "{r}");
    lab.shot("debris-removed.png");
    lab.answer(s, "check", json!({"ok": "no"}));
    lab.done(s);

    lab.set_up("cyclic-multiplex", json!({}));
    lab.open(s);
    lab.answer(s, "channels", json!({"aligned": "yes"}));
    lab.automatic();
    lab.outputs(s, "segment");
    lab.outputs(s, "quantify");
    for (m, t) in [
        ("CD3", 5000.0),
        ("CD8a", 5000.0),
        ("Pan-cytokeratin", 3000.0),
        ("CD68", 1500.0),
    ] {
        let r = lab.run("multiplex.set-gate", json!({"marker": m, "threshold": t}));
        println!("  gate {m}: {r}");
    }
    for p in [
        json!({"name": "Epithelial", "positive": ["Pan-cytokeratin"]}),
        json!({"name": "T cell", "positive": ["CD3"], "negative": ["Pan-cytokeratin"]}),
        json!({"name": "Cytotoxic T", "positive": ["CD3", "CD8a"], "parent": "T cell"}),
        json!({"name": "Macrophage", "positive": ["CD68"], "negative": ["CD3"]}),
    ] {
        lab.run("multiplex.set-phenotype", p);
    }
    lab.answer(s, "gates", json!({}));
    lab.automatic();
    lab.outputs(s, "phenotype");
    lab.shot("cyclic-phenotypes.png");
    lab.answer(s, "verify", json!({"right": "yes"}));
    lab.done(s);
}
