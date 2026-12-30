//! Outline anatomy on an open CT series: the dialog, the run with its
//! progress and Cancel, the list with volumes, undo, and the files saved.
//! A stand-in draws the outlines; `patina-anatomy` tests the networks.

use crate::common;

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use patina_anatomy::run::Outliner;
use patina_app::{Source, StartOptions, ViewerApp};
use patina_core::analysis::{CANCELLED, Progress};
use patina_radiology::label_map::{About, Concept, Label, label_map};
use patina_radiology::testing::{Phantom, phantom_hu, write_phantom};
use patina_radiology::{Series, SeriesSource, SlicePixels};
use serde_json::{Value, json};

/// Calls the phantom's body its liver and the rod in it a rib.
#[derive(Default)]
struct StandIn {
    /// Wait to be cancelled or let go.
    hold: AtomicBool,
    fails: AtomicBool,
}

impl Outliner for StandIn {
    fn to_download(&self, fast: bool) -> Option<u64> {
        (!fast).then_some(205_135_085)
    }

    fn outline(
        &self,
        series: &Series,
        source: &(dyn SeriesSource + Sync),
        fast: bool,
        progress: &Progress,
    ) -> Result<Vec<u8>, String> {
        progress.set_total(4);
        progress.set_done(1);
        while self.hold.load(Ordering::Relaxed) {
            if progress.cancelled() {
                return Err(CANCELLED.into());
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        if self.fails.load(Ordering::Relaxed) {
            return Err("there is not enough memory".into());
        }
        let label = |number, name| Label {
            number,
            name,
            category: Concept("123037004", "Anatomical Structure"),
            kind: Concept("10200004", "Liver"),
            side: None,
            lies_in: None,
        };
        let about = About {
            description: "Anatomy outlined by a model",
            model: if fast { "Quick model" } else { "Test model" },
            model_version: "1",
            version: "0",
            date: "20261226",
            time: "120000",
            series_uid: "2.25.1",
            instance_uid: "2.25.2",
        };
        let SlicePixels::Part10(slice) = pollster::block_on(source.pixels(series, 0)).unwrap()
        else {
            panic!("no file");
        };
        let p = phantom();
        let drawn: Vec<Vec<u8>> = (0..p.slices)
            .map(|k| {
                let at = |i: u32| match phantom_hu(&p, k, i % p.size, i / p.size) {
                    1000 => 92,
                    0 if k > 0 && k + 1 < p.slices => 5,
                    _ => 0,
                };
                (0..p.size * p.size).map(at).collect()
            })
            .collect();
        let labels = [label(5, "Liver"), label(92, "Left rib 1")];
        label_map(series, &slice, &about, &labels, |k| Some(&drawn[k][..]))
            .map_err(|e| e.to_string())
    }
}

fn phantom() -> Phantom {
    Phantom {
        slices: 12,
        size: 64,
        ..Phantom::default()
    }
}

struct Desk {
    h: Harness<'static, ViewerApp>,
    model: Arc<StandIn>,
}

impl Desk {
    fn new(config: &Path) -> Self {
        let options = StartOptions {
            config_dir: Some(config.to_owned()),
            ..StartOptions::default()
        };
        let mut h = Harness::builder()
            .with_size(egui::vec2(1200.0, 760.0))
            .with_pixels_per_point(1.0)
            .wgpu_setup(common::shared_gpu())
            .build_eframe(move |cc| ViewerApp::new(cc, options.clone()));
        let model = Arc::new(StandIn::default());
        h.state_mut().set_outliner(model.clone());
        let mut d = Self { h, model };
        d.settle();
        d
    }

    fn settle(&mut self) {
        for _ in 0..4000 {
            self.h.step();
            if self.h.state().is_settled() && !self.h.state().automation_busy() {
                self.h.run_steps(4);
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        panic!("did not settle: {}", self.h.state().state_json());
    }

    fn ask(&mut self, id: &str, args: Value) -> Result<Value, String> {
        self.h.state_mut().invoke(id, &args, Source::Agent)
    }

    fn run(&mut self, id: &str, args: Value) -> Value {
        self.ask(id, args).unwrap_or_else(|e| panic!("{id}: {e}"))
    }

    fn open(&mut self, dir: &Path) {
        self.run("series.open", json!({ "path": dir.to_string_lossy() }));
        self.settle();
    }

    fn outlines(&self) -> Vec<Value> {
        let s = self.h.state().state_json();
        s["series"]["outlines"].as_array().unwrap().clone()
    }

    /// A picture of the window, where `PATINA_SHOTS` names a folder for them.
    fn shot(&mut self, name: &str) {
        if let Some(dir) = std::env::var_os("PATINA_SHOTS") {
            let picture = self.h.render().unwrap();
            picture.save(Path::new(&dir).join(name)).unwrap();
        }
    }

    fn click(&mut self, label: &str) {
        self.h.get_by_label(label).click();
        self.h.run_steps(3);
    }
}

#[test]
fn anatomy_is_outlined_listed_and_undone() {
    let (dir, config) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    write_phantom(dir.path(), &phantom()).unwrap();
    let before = std::fs::read_dir(dir.path()).unwrap().count();
    let mut d = Desk::new(config.path());
    d.open(dir.path());

    // The dialog says what it will do before it does it.
    d.click("Outline anatomy…");
    for words in ["205 MB, CC BY 4.0", "Nobody has checked", "6 GB"] {
        d.h.get_by_label_contains(words);
    }
    d.shot("dialog.png");
    d.h.get_by_label_contains("Fast: 3 mm").click();
    d.h.run_steps(3);
    d.shot("fast.png");
    assert!(d.h.query_by_label_contains("205 MB").is_none());
    d.h.get_by_label_contains("Fine: 1.5 mm").click();
    d.h.run_steps(2);
    d.model.hold.store(true, Ordering::Relaxed);
    let button = egui::accesskit::Role::Button;
    d.h.get_by_role_and_label(button, "Outline anatomy").click();
    d.h.run_steps(3);

    // It runs in the background, with a way to stop it.
    let s = d.run("anatomy.status", json!({}));
    assert_eq!(
        (&s["state"], &s["fast"]),
        (&json!("running"), &json!(false))
    );
    d.h.run_steps(2);
    d.h.get_by_label("Cancel");
    assert!(!d.h.state().is_settled());
    let e = d.ask("anatomy.outline", json!({})).unwrap_err();
    assert!(e.contains("already"), "{e}");
    d.model.hold.store(false, Ordering::Relaxed);
    d.settle();

    // Listed with volumes, and out of the way until asked for.
    let o = d.outlines();
    assert_eq!(o.len(), 1);
    assert_eq!(o[0]["by_patina"], true);
    let parts = o[0]["structures"].as_array().unwrap();
    assert!(parts.iter().all(|s| s["on"] == false), "{parts:?}");
    let v = d.run("anatomy.volumes", json!({}));
    assert_eq!(
        (&v["model"], &v["checked"]),
        (&json!("Test model"), &json!(false))
    );
    let all = v["structures"].as_array().unwrap();
    assert_eq!(
        all.iter().map(|s| s["group"].clone()).collect::<Vec<_>>(),
        ["Organs", "Bones"]
    );
    assert_eq!(all[0]["reaches_end_of_scan"], false);
    assert_eq!(all[1]["reaches_end_of_scan"], true);
    let p = phantom();
    let count = |hu: i16| {
        let at = |k: usize, i: u32| phantom_hu(&p, k, i % p.size, i / p.size) == hu;
        (0..p.slices)
            .map(|k| (0..p.size * p.size).filter(|i| at(k, *i)).count())
            .sum::<usize>()
    };
    let rib = count(1000) as f64 * 0.8 * 0.8 * p.spacing_mm / 1000.0;
    let ml = all[1]["volume_ml"].as_f64().unwrap();
    assert!((ml - rib).abs() < 1e-6 * rib, "{ml}, not {rib}");
    d.h.get_by_label("Anatomy");
    d.h.get_by_label_contains("Outlined by a model, Test model. Nobody has checked");
    d.h.get_by_label_contains("≥ ");

    d.shot("list.png");

    // Its boxes: one structure, a whole group.
    d.click("Show Liver");
    let on = |d: &Desk| {
        let all = d.outlines()[0]["structures"].as_array().unwrap().clone();
        all.iter().map(|s| s["on"] == true).collect::<Vec<_>>()
    };
    assert_eq!(on(&d), [true, false]);
    d.click("Show bones");
    assert_eq!(on(&d), [true, true]);
    d.click("Show organs");
    assert_eq!(on(&d), [false, true]);
    d.click("Left rib 1");

    // Nothing was put beside the scan.
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), before);

    // Removed, brought back, and taken back with the run itself.
    d.click("Remove");
    d.settle();
    assert!(d.outlines().is_empty());
    d.run("edit.undo", json!({}));
    d.settle();
    assert_eq!(d.outlines().len(), 1);
    d.run("edit.undo", json!({}));
    d.settle();
    assert!(d.outlines().is_empty());
    let e = d.ask("anatomy.volumes", json!({})).unwrap_err();
    assert!(e.contains("not outlined"), "{e}");
    d.run("edit.redo", json!({}));
    d.settle();
    assert_eq!(d.outlines().len(), 1);

    // Another run replaces the first, and undo brings the first back.
    d.run("anatomy.outline", json!({ "fast": true }));
    d.settle();
    assert_eq!(d.outlines().len(), 1);
    assert_eq!(d.run("anatomy.volumes", json!({}))["model"], "Quick model");
    d.run("edit.undo", json!({}));
    d.settle();
    assert_eq!(d.run("anatomy.volumes", json!({}))["model"], "Test model");

    // Kept with the scan.
    drop(d);
    let mut d = Desk::new(config.path());
    d.open(dir.path());
    assert_eq!(d.run("anatomy.volumes", json!({}))["model"], "Test model");

    // Saved as files for others.
    let to = tempfile::tempdir().unwrap();
    let path = |n: &str| to.path().join(n).to_string_lossy().into_owned();
    d.run("anatomy.export-volumes", json!({ "path": path("v.csv") }));
    let csv = std::fs::read_to_string(path("v.csv")).unwrap();
    let rows: Vec<&str> = csv.lines().collect();
    assert_eq!(rows.len(), 3);
    assert!(rows[2].contains(",Left rib 1,Bones,") && rows[2].ends_with(",yes,Test model,no"));
    d.run("anatomy.export", json!({ "path": path("o.dcm") }));
    let seg = std::fs::read(path("o.dcm")).unwrap();
    let seg = patina_radiology::seg::Segmentation::read(&seg).unwrap();
    assert_eq!(seg.structures.len(), 2);
}

#[test]
fn a_run_cancelled_failed_or_left_behind_loses_nothing() {
    let (dir, config) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    write_phantom(dir.path(), &phantom()).unwrap();
    let mut d = Desk::new(config.path());
    d.open(dir.path());

    d.model.hold.store(true, Ordering::Relaxed);
    d.run("anatomy.outline", json!({}));
    d.h.run_steps(2);
    d.click("Cancel");
    d.settle();
    assert_eq!(d.run("anatomy.status", json!({}))["state"], "cancelled");
    assert!(d.outlines().is_empty());

    d.model.hold.store(false, Ordering::Relaxed);
    d.model.fails.store(true, Ordering::Relaxed);
    d.run("anatomy.outline", json!({}));
    d.settle();
    let s = d.run("anatomy.status", json!({}));
    assert_eq!(s["state"], "failed");
    assert_eq!(s["error"], "there is not enough memory");
    d.h.get_by_label_contains("could not be outlined: there is not enough memory");

    // The scan is closed before the run is over: what it draws is kept.
    d.model.fails.store(false, Ordering::Relaxed);
    d.model.hold.store(true, Ordering::Relaxed);
    d.run("anatomy.outline", json!({}));
    d.run("series.close", json!({}));
    d.model.hold.store(false, Ordering::Relaxed);
    d.settle();
    assert_eq!(d.run("anatomy.status", json!({}))["state"], "done");
    d.open(dir.path());
    assert_eq!(d.outlines().len(), 1);
}

#[test]
fn what_cannot_be_outlined_is_refused_with_the_reason() {
    let config = tempfile::tempdir().unwrap();
    let mut d = Desk::new(config.path());
    let e = d.ask("anatomy.outline", json!({})).unwrap_err();
    assert_eq!(e, "Outline anatomy needs an open CT scan");

    let mri = tempfile::tempdir().unwrap();
    let p = Phantom {
        modality: "MR".into(),
        ..phantom()
    };
    write_phantom(mri.path(), &p).unwrap();
    d.open(mri.path());
    let e = d.ask("anatomy.dialog", json!({})).unwrap_err();
    assert_eq!(e, "Outline anatomy works on CT, and this is an MRI series");
    assert!(d.h.query_by_label("Outline anatomy…").is_none());

    // A slice is missing.
    let gap = tempfile::tempdir().unwrap();
    let files = write_phantom(gap.path(), &phantom()).unwrap();
    std::fs::remove_file(&files[5]).unwrap();
    d.open(gap.path());
    let e = d.ask("anatomy.outline", json!({})).unwrap_err();
    assert!(e.contains("A slice may be missing"), "{e}");
}

/// A structure is measured from its dialog, listed, kept with the scan, saved
/// and taken back.
#[test]
fn an_outline_is_measured_kept_and_undone() {
    let (config, scan) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    write_phantom(scan.path(), &phantom()).unwrap();
    let mut d = Desk::new(config.path());
    d.open(scan.path());

    // Greyed until something is outlined, with the reason.
    let e = d.ask("features.dialog", json!({})).unwrap_err();
    assert!(e.starts_with("Nothing is outlined on this series"), "{e}");
    d.run("anatomy.outline", json!({}));
    d.settle();
    assert!(d.ask("features.list", json!({})).is_err());

    d.click("Measure features…");
    d.shot("features-dialog.png");
    let button = egui::accesskit::Role::Button;
    d.h.get_by_role_and_label(button, "Measure").click();
    d.h.run_steps(3);
    d.settle();
    let s = d.run("features.status", json!({}));
    assert_eq!(
        (&s["state"], &s["measured"]),
        (&json!("done"), &json!(["Liver"]))
    );
    d.h.get_by_label("Mean attenuation");
    d.shot("features-done.png");

    // The phantom's soft tissue is 0 HU, and its volume is that of the outline.
    let v = d.run("features.list", json!({}));
    let of = &v["measured"][0];
    assert_eq!(
        (&of["outlined_by"], &of["checked"]),
        (&json!("A program: Test model"), &json!("no"))
    );
    let value = |n: &str| {
        let all = of["features"].as_array().unwrap();
        let f = all.iter().find(|f| f["name"] == n).unwrap();
        (
            f["value"].as_f64().unwrap(),
            f["unit"].as_str().unwrap().to_owned(),
        )
    };
    let (mm3, unit) = value("shape_volume");
    assert_eq!(unit, "mm³");
    let volumes = d.run("anatomy.volumes", json!({}));
    let ml = volumes["structures"][0]["volume_ml"].as_f64().unwrap();
    assert!((mm3 / 1000.0 / ml - 1.0).abs() < 0.05, "{mm3} {ml}");
    let (mean, unit) = value("intensity_mean");
    assert!(unit == "HU" && mean.abs() < 100.0, "{mean} {unit}");

    let csv = config.path().join("f.csv");
    d.run("features.export", json!({ "path": csv.to_string_lossy() }));
    let text = std::fs::read_to_string(&csv).unwrap();
    assert!(text.lines().count() > 80 && text.contains(",shape_volume,"));

    // Opened again, the numbers are there. Undo takes them away, and Redo
    // brings them back.
    d.open(scan.path());
    assert_eq!(d.run("features.list", json!({})), v);
    d.run("features.remove", json!({}));
    assert!(d.ask("features.list", json!({})).is_err());
    d.run("edit.undo", json!({}));
    assert_eq!(d.run("features.list", json!({})), v);
    d.run("edit.redo", json!({}));
    assert!(d.ask("features.list", json!({})).is_err());

    let e = d.ask("features.measure", json!({ "structures": ["Spleen"] }));
    assert_eq!(e.unwrap_err(), "Spleen is not outlined on this series");
}
