//! A Space Ranger 4+ Visium HD run, made up by `scripts/make-visium-hd-fixture.py`:
//! its folder opens the full-size H&E `.btf` with Space Ranger's cells on it,
//! genes colour them, unmatched outlines stay "no counts" (never 0), single
//! transcripts are hidden, Undo + the offer card work, and Space Ranger < 4.0
//! and misaligned images are handled cleanly.

use crate::common;

use std::path::{Path, PathBuf};

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use patina_app::{Source, StartOptions, ViewerApp};
use serde_json::{Value, json};

type App = Harness<'static, ViewerApp>;

fn settle(h: &mut App) {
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

fn run(h: &mut App, id: &str, args: Value) -> Value {
    let reply = h
        .state_mut()
        .invoke(id, &args, Source::User)
        .unwrap_or_else(|e| panic!("{id}: {e}"));
    settle(h);
    reply
}

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../patina-analysis/tests/fixtures/visium-hd-run")
}

fn begin(dir: &Path) -> App {
    let options = StartOptions {
        config_dir: Some(dir.join("config")),
        ..Default::default()
    };
    let mut h = Harness::builder()
        .with_size(egui::vec2(1280.0, 900.0))
        .with_pixels_per_point(1.0)
        .wgpu_setup(common::shared_gpu())
        .build_eframe(move |cc| ViewerApp::new(cc, options.clone()));
    settle(&mut h);
    h
}

fn cells(h: &mut App) -> u64 {
    run(h, "detections.summary", json!({}))["count"]
        .as_u64()
        .unwrap_or_default()
}

fn maybe_screenshot(h: &mut App, name: &str) {
    let Ok(dir) = std::env::var("PATINA_SCREENSHOT_DIR") else {
        return;
    };
    let dir = PathBuf::from(dir);
    std::fs::create_dir_all(&dir).unwrap();
    let img = h.render().expect("render screenshot");
    img.save(dir.join(name)).unwrap();
}

#[test]
fn a_visium_hd_run_opens_with_its_cells_and_colours_by_gene() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = begin(dir.path());
    let r = run(&mut h, "file.open-visium-hd", json!({ "path": fixture() }));
    assert_eq!(r["state"], "running", "{r}");

    let done = run(&mut h, "analysis.status", json!({}));
    assert_eq!(
        (
            &done["task"],
            &done["cells"],
            &done["genes"],
            &done["cells_without_outline"],
            &done["outlines_without_counts"],
        ),
        (
            &json!("visium-hd"),
            &json!(5),
            &json!(4),
            &json!(1),
            &json!(1),
        ),
        "{done}"
    );

    // Slide panel shows Visium HD cells and hides Xenium's Transcripts card.
    run(&mut h, "view.mode", json!({ "mode": "slide" }));
    h.get_by_label("Visium HD cells");
    assert!(
        h.query_by_label("Transcripts").is_none(),
        "Visium HD must not show the single-transcripts card"
    );
    assert!(
        h.query_by_label("Add a gene…").is_none(),
        "Visium HD must not show the transcript points button"
    );
    let tx_err = h
        .state_mut()
        .invoke(
            "genes.transcripts",
            &json!({ "genes": ["EPCAM"] }),
            Source::User,
        )
        .unwrap_err();
    assert!(
        tx_err.contains("squares"),
        "expected Visium HD transcripts refusal, got: {tx_err}"
    );

    // Colour by EPCAM from the Colour by menu.
    h.get_by_label("Colour by Class").click();
    h.run_steps(4);
    h.get_by_label("Find a gene or measurement")
        .type_text("epc");
    h.run_steps(4);
    assert!(
        h.query_by_label("PTPRC").is_none(),
        "only matching genes are listed"
    );
    h.get_by_label("EPCAM").click();
    settle(&mut h);
    h.get_by_label(
        "Transcripts per cell; from afar, their average. Outline only: 0. Grey: not counted.",
    );
    maybe_screenshot(&mut h, "visium_hd_epcam.png");

    // Load the other three genes too and verify exact counts vs filtered_feature_cell_matrix.h5,
    // with unmatched cell 2 staying null ("no counts") and counted zero cell 5 staying 0.
    for gene in ["PTPRC", "KRT19", "GAPDH"] {
        run(&mut h, "detections.color-by", json!({ "by": gene }));
    }
    let table = run(
        &mut h,
        "detections.table",
        json!({
            "columns": [
                "Gene: EPCAM",
                "Gene: PTPRC",
                "Gene: KRT19",
                "Gene: GAPDH",
                "Transcripts"
            ]
        }),
    );
    let col = |name: &str| -> Value {
        let rows = table["rows"].as_array().unwrap();
        json!(
            rows.iter()
                .map(|r| &r["measurements"][name])
                .collect::<Vec<_>>()
        )
    };
    assert_eq!(col("Gene: EPCAM"), json!([12.0, null, 3.0, 0.0, 0.0]));
    assert_eq!(col("Gene: PTPRC"), json!([0.0, null, 0.0, 8.0, 0.0]));
    assert_eq!(col("Gene: KRT19"), json!([6.0, null, 9.0, 0.0, 0.0]));
    assert_eq!(col("Gene: GAPDH"), json!([4.0, null, 2.0, 5.0, 0.0]));
    assert_eq!(col("Transcripts"), json!([22.0, null, 14.0, 13.0, 0.0]));

    // Open the cell table and verify the unmatched outline displays "no counts" (not 0).
    run(&mut h, "view.mode", json!({ "mode": "cells" }));
    h.get_by_label_contains("Table").click();
    settle(&mut h);
    assert!(
        h.query_all_by_label("no counts").next().is_some(),
        "unmatched outline should display 'no counts' in the cell table"
    );
    maybe_screenshot(&mut h, "visium_hd_table_no_counts.png");
    run(&mut h, "view.measurements", json!({}));

    // Multi-gene colouring works on Visium HD just as on Xenium.
    run(&mut h, "view.mode", json!({ "mode": "slide" }));
    let multi = run(
        &mut h,
        "detections.color-by",
        json!({ "by": "EPCAM", "with": ["PTPRC"] }),
    );
    assert_eq!(multi["genes"].as_array().map(Vec::len), Some(2));
    maybe_screenshot(&mut h, "visium_hd_multi_gene.png");

    // Undo back to removing the cells, then verify the Visium HD offer card appears on the H&E.
    for _ in 0..5 {
        run(&mut h, "edit.undo", json!({}));
    }
    run(&mut h, "edit.undo", json!({}));
    assert_eq!(cells(&mut h), 0);
    h.get_by_label("Visium HD run");
    maybe_screenshot(&mut h, "visium_hd_offer_card.png");
    h.get_by_label("Add its cells and genes").click();
    h.step();
    settle(&mut h);
    assert_eq!(cells(&mut h), 5);

    // Persisted in slide library across restarts without re-reading the folder.
    run(&mut h, "detections.color-by", json!({ "by": "EPCAM" }));
    drop(h);
    let mut h = begin(dir.path());
    let r = run(&mut h, "file.open-visium-hd", json!({ "path": fixture() }));
    assert_eq!(
        (&r["state"], &r["cells"]),
        (&json!("done"), &json!(5)),
        "{r}"
    );
    run(&mut h, "view.mode", json!({ "mode": "slide" }));
    h.get_by_label("Colour by EPCAM");
    let g = run(&mut h, "genes.list", json!({}));
    assert_eq!((&g["genes"], &g["controls"]), (&json!(4), &json!(1)));
}

#[test]
fn visium_hd_older_run_and_alignment_guard_and_project_import() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = begin(dir.path());

    // 1. Space Ranger < 4.0 folder opens its H&E image alone and explains why there are no cells.
    let old_run = dir.path().join("old-visium-hd");
    std::fs::create_dir_all(old_run.join("outs/binned_outputs/square_008um/spatial")).unwrap();
    let he_src = fixture().join("Visium_HD_Made_Up_tissue_image.btf");
    std::fs::copy(&he_src, old_run.join("old_he.btf")).unwrap();
    let err = h
        .state_mut()
        .invoke(
            "file.open-visium-hd",
            &json!({ "path": old_run }),
            Source::User,
        )
        .unwrap_err();
    settle(&mut h);
    assert!(err.contains("Space Ranger 4"), "{err}");
    assert_eq!(cells(&mut h), 0);
    let state = h.state().state_json().to_string();
    assert!(
        state.contains("old_he.btf"),
        "older run should still open its H&E image alone: {state}"
    );

    // 2. Explicit wrong-size image (cytassist_image.tiff, 64x64) is rejected by alignment guard.
    let wrong = fixture().join("outs/cytassist_image.tiff");
    let r = run(
        &mut h,
        "file.open-visium-hd",
        json!({ "path": fixture(), "image": wrong }),
    );
    assert_eq!(r["state"], "running", "{r}");
    let status = run(&mut h, "analysis.status", json!({}));
    assert_eq!(status["state"], "failed", "{status}");
    let err = status["error"].as_str().unwrap_or_default();
    assert!(
        err.contains("64 × 64") && err.contains("512 × 512"),
        "alignment guard should report image vs expected full-res dimensions: {err}"
    );
    assert_eq!(cells(&mut h), 0);

    // 3. Adding a Visium HD folder to a project adds only the single full-size H&E slide.
    run(&mut h, "project.new", json!({ "name": "Visium study" }));
    let added = run(&mut h, "project.add-folder", json!({ "path": fixture() }));
    assert_eq!(added["added"], json!(1), "{added}");
    let list = run(&mut h, "project.list-slides", json!({}));
    let names: Vec<&str> = list["slides"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|s| s["name"].as_str())
        .collect();
    assert_eq!(names, ["Visium_HD_Made_Up_tissue_image.btf"]);
}

fn copy_dir_all(src: &Path, dst: &Path) {
    std::fs::create_dir_all(dst).unwrap();
    for entry in std::fs::read_dir(src).unwrap() {
        let entry = entry.unwrap();
        let target = dst.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir_all(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

#[test]
fn visium_hd_catalog_lists_runs_and_opens_fetched_run() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = begin(dir.path());

    // 1. Search, show, and list the built-in Visium HD catalog entry.
    let found = run(&mut h, "catalog.search", json!({ "query": "visium-hd" }));
    let hits = found["datasets"].as_array().unwrap();
    assert!(
        hits.iter().any(|d| d["id"] == "visium-hd-10x"),
        "expected visium-hd-10x in catalog.search: {found}"
    );

    let shown = run(&mut h, "catalog.show", json!({ "id": "visium-hd-10x" }));
    assert_eq!(shown["licence"], "CC-BY-4.0", "{shown}");
    assert_eq!(shown["slides"], 13, "{shown}");

    let slides = run(&mut h, "catalog.slides", json!({ "id": "visium-hd-10x" }));
    let rows = slides["slides"].as_array().unwrap();
    assert_eq!(rows.len(), 13, "{slides}");
    let brain = rows
        .iter()
        .find(|r| r["key"] == "Visium_HD_6p5mm_Human_Brain_Cancer/")
        .expect("brain cancer run in visium-hd-10x");
    let brain_url = brain["url"].as_str().unwrap().to_owned();
    let brain_name = brain["slide"].as_str().unwrap().to_owned();
    assert_eq!(
        brain_name,
        "Brain cancer (anaplastic oligodendroglioma), 6.5 mm"
    );
    let ovarian_case = rows
        .iter()
        .filter(|r| r["case"] == "Ovarian cancer 1")
        .count();
    assert_eq!(
        ovarian_case, 2,
        "two adjacent ovarian sections share a case"
    );

    // 2. Visual catalog check (and optional headless screenshots).
    h.get_by_label("Catalog").click();
    h.run_steps(4);
    h.get_by_label("Search the catalog").click();
    h.run_steps(2);
    // Type into the search box so the UI filters to visium-hd-10x.
    for ch in "visium-hd".chars() {
        let mut s = String::new();
        s.push(ch);
        h.input_mut().events.push(egui::Event::Text(s));
    }
    h.run_steps(4);
    h.get_by_label("A Visium HD run is fetched whole when you open it, then shown with its H&E image, cells and genes.");
    maybe_screenshot(&mut h, "visium_hd_catalog_search.png");
    h.get_by_label("Open dataset").click();
    h.run_steps(6);
    maybe_screenshot(&mut h, "visium_hd_catalog_dataset.png");
    h.get_by_label("Open a Visium HD run to see it with its cells and genes. It is put in your slide library, and can be added to a project from there.");

    // 3. Pre-stage a fetched Visium HD run folder under scans_dir and open it via catalog.open.
    let run_dir = dir
        .path()
        .join("config/catalog-files/visium-hd-10x/scans/Visium_HD_6p5mm_Human_Brain_Cancer");
    copy_dir_all(&fixture(), &run_dir);
    std::fs::write(
        run_dir.join("patina-run.txt"),
        format!("{brain_url}\n{brain_name}\n"),
    )
    .unwrap();

    let opened = run(
        &mut h,
        "catalog.open",
        json!({ "id": "visium-hd-10x", "slide": "Visium_HD_6p5mm_Human_Brain_Cancer/" }),
    );
    assert_eq!(
        opened["slide"],
        json!("Visium_HD_Made_Up_tissue_image.btf"),
        "{opened}"
    );
    let done = run(&mut h, "analysis.status", json!({}));
    assert_eq!(
        (&done["task"], &done["cells"], &done["genes"]),
        (&json!("visium-hd"), &json!(5), &json!(4)),
        "{done}"
    );
    // The slide library keeps the catalog run's readable name from patina-run.txt.
    let lib = run(&mut h, "project.list-slides", json!({}));
    let names: Vec<&str> = lib["slides"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|s| s["name"].as_str())
        .collect();
    assert!(
        names.contains(&brain_name.as_str()),
        "expected {brain_name:?} in library slides: {lib}"
    );
    run(&mut h, "detections.color-by", json!({ "by": "EPCAM" }));
    h.get_by_label("Colour by EPCAM");
    maybe_screenshot(&mut h, "visium_hd_catalog_opened.png");

    // 4. Adding a Visium HD run directly to a project is refused with Visium HD wording.
    run(&mut h, "project.new", json!({ "name": "Catalog check" }));
    let err = h
        .state_mut()
        .invoke(
            "catalog.add-to-project",
            &json!({ "id": "visium-hd-10x", "slides": ["Visium_HD_6p5mm_Human_Brain_Cancer/"] }),
            Source::User,
        )
        .unwrap_err();
    assert!(
        err.contains("Visium HD runs"),
        "expected Visium HD runs refusal, got: {err}"
    );
}

#[test]
fn catalog_run_queues_cleanly_while_another_spatial_run_is_reading() {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    struct Release(Arc<AtomicBool>);
    impl Drop for Release {
        fn drop(&mut self) {
            self.0.store(false, Ordering::Release);
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let mut h = begin(dir.path());
    let hold = Arc::new(AtomicBool::new(true));
    let _release = Release(hold.clone());
    h.state_mut().set_hold_spatial_read(Some(hold.clone()));

    // Pre-stage a fetched Visium HD catalog run under scans_dir.
    let slides = run(
        &mut h,
        "catalog.slides",
        json!({ "id": "visium-hd-10x", "limit": 20 }),
    );
    let brain = slides["slides"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["key"] == "Visium_HD_6p5mm_Human_Brain_Cancer/")
        .expect("brain cancer run in visium-hd-10x");
    let brain_url = brain["url"].as_str().unwrap().to_owned();
    let brain_name = brain["slide"].as_str().unwrap().to_owned();
    let catalog_run_dir = dir
        .path()
        .join("config/catalog-files/visium-hd-10x/scans/Visium_HD_6p5mm_Human_Brain_Cancer");
    copy_dir_all(&fixture(), &catalog_run_dir);
    std::fs::write(
        catalog_run_dir.join("patina-run.txt"),
        format!("{brain_url}\n{brain_name}\n"),
    )
    .unwrap();

    // Open a separate Visium HD run from disk while reads are held.
    let disk_run = dir.path().join("disk-run");
    copy_dir_all(&fixture(), &disk_run);
    let r = h
        .state_mut()
        .invoke(
            "file.open-visium-hd",
            &json!({ "path": disk_run }),
            Source::User,
        )
        .unwrap();
    assert_eq!(r["state"], "running", "{r}");
    h.run_steps(6);

    // Persistent reading UI stays visible in On this slide and the status pill.
    h.get_by_label("Visium HD run");
    h.get_by_label("Reading cells and gene counts…");
    h.get_by_label("Reading Visium HD cells…");
    maybe_screenshot(&mut h, "visium_hd_reading.png");

    // While the first run's cells are still being read, open the fetched
    // catalog run: it must NOT fail or expose its folder path.
    let queued = h
        .state_mut()
        .invoke(
            "catalog.open",
            &json!({ "id": "visium-hd-10x", "slide": "Visium_HD_6p5mm_Human_Brain_Cancer/" }),
            Source::User,
        )
        .expect("catalog.open must not error while another spatial run is reading");
    assert_eq!(
        queued["slide"],
        json!("Visium_HD_Made_Up_tissue_image.btf"),
        "{queued}"
    );
    h.run_steps(4);

    // Friendly non-error notice names the catalog run (no raw scans path).
    let expected_notice =
        format!("{brain_name} is ready — it will open once the current run finishes reading");
    h.get_by_label(&expected_notice);
    assert!(
        h.query_by_label_contains("catalog-files").is_none(),
        "raw catalog folder path leaked onto screen"
    );
    assert!(
        h.query_by_label_contains("Could not open").is_none(),
        "unexpected error toast while queueing catalog run"
    );
    maybe_screenshot(&mut h, "visium_hd_queued.png");

    // Release the hold: the first run finishes and saves its cells, then the
    // queued catalog run opens automatically and loads its cells and genes.
    hold.store(false, Ordering::Release);
    settle(&mut h);

    let done = run(&mut h, "analysis.status", json!({}));
    assert_eq!(
        (&done["task"], &done["cells"], &done["genes"]),
        (&json!("visium-hd"), &json!(5), &json!(4)),
        "{done}"
    );
    assert!(
        h.query_by_label("Reading cells and gene counts…").is_none(),
        "reading card stayed visible after cells arrived"
    );
    assert!(
        h.query_by_label("Reading Visium HD cells…").is_none(),
        "reading status pill stayed visible after cells arrived"
    );
    assert!(
        h.query_by_label_contains("Could not open").is_none(),
        "unexpected error toast after queued run opened"
    );

    // Both slides are in the slide library, and the catalog run is the active one.
    let lib = run(&mut h, "project.list-slides", json!({}));
    let names: Vec<&str> = lib["slides"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|s| s["name"].as_str())
        .collect();
    assert!(
        names.contains(&brain_name.as_str()),
        "expected {brain_name:?} in library slides: {lib}"
    );
    assert_eq!(
        lib["slides"].as_array().unwrap().len(),
        2,
        "expected both disk run and catalog run in slide library: {lib}"
    );
    h.get_by_label("Visium HD cells");
}
