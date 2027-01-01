//! A Xenium run, made up by `scripts/make-xenium-fixture.py`: its folder
//! opens the image with the cells on it, a gene colours them, undo takes
//! both back, and all of it is there when the slide is opened again.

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
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../patina-analysis/tests/fixtures/xenium-run")
}

/// The app with a slide library in `dir`.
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

#[test]
fn a_xenium_run_opens_with_its_cells_and_a_gene_colours_them() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = begin(dir.path());
    let r = run(&mut h, "file.open-xenium", json!({ "path": fixture() }));
    assert_eq!(r["state"], "running", "{r}");
    let done = run(&mut h, "analysis.status", json!({}));
    assert_eq!(
        (&done["cells"], &done["genes"]),
        (&json!(4), &json!(2)),
        "{done}"
    );

    // From the menu of the card, by a part of the name.
    run(&mut h, "view.mode", json!({ "mode": "slide" }));
    h.get_by_label("Xenium cells");
    h.get_by_label("Colour by Class").click();
    h.run_steps(4);
    h.get_by_label("Find a gene or measurement")
        .type_text("epc");
    h.run_steps(4);
    assert!(
        h.query_by_label("PTPRC").is_none(),
        "only what fits is listed"
    );
    h.get_by_label("EPCAM").click();
    settle(&mut h);
    h.get_by_label("Transcripts per cell. Grey: not counted.");
    let table = run(
        &mut h,
        "detections.table",
        json!({ "columns": ["Gene: EPCAM"] }),
    );
    let counts = table["rows"].as_array().unwrap().iter();
    let counts: Vec<&Value> = counts.map(|r| &r["measurements"]["Gene: EPCAM"]).collect();
    assert_eq!(json!(counts), json!([12.0, 0.0, 3.0, 0.0]));

    // Undo goes back to the class, then takes the cells off.
    let undone = run(&mut h, "edit.undo", json!({}));
    assert_eq!(undone["undone"], "Colour cells by Gene: EPCAM");
    assert!(h.query_by_label_contains("Transcripts per cell").is_none());
    run(&mut h, "edit.undo", json!({}));
    assert_eq!(cells(&mut h), 0);
    // The card offers them again.
    h.get_by_label("Add its cells and genes").click();
    h.step();
    assert!(!h.state().is_settled(), "the cells are still being read");
    settle(&mut h);
    assert_eq!(cells(&mut h), 4);
    let r = run(
        &mut h,
        "detections.color-by",
        json!({ "by": "ptprc", "max": 3 }),
    );
    assert_eq!((&r["by"], &r["max"]), (&json!("Gene: PTPRC"), &json!(3.0)));

    // Two genes at once, each in its own colour, and one of them taken away.
    let r = run(
        &mut h,
        "detections.color-by",
        json!({ "by": "EPCAM", "with": ["ptprc"] }),
    );
    let colours: Vec<&Value> = r["genes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|g| &g["color"])
        .collect();
    assert_eq!(
        colours,
        ["#ff5fa2", "#ffd23f"],
        "PTPRC, shown before, has the first: {r}"
    );
    h.step();
    h.get_by_label("Take away EPCAM").click();
    settle(&mut h);
    assert!(h.query_by_label_contains("Take away").is_none());

    // Everything is there the next time, and nothing is read twice.
    drop(h);
    let mut h = begin(dir.path());
    let r = run(&mut h, "file.open-xenium", json!({ "path": fixture() }));
    assert_eq!(
        (&r["state"], &r["cells"]),
        (&json!("done"), &json!(4)),
        "{r}"
    );
    run(&mut h, "view.mode", json!({ "mode": "slide" }));
    h.get_by_label("Colour by PTPRC");
    let g = run(&mut h, "genes.list", json!({}));
    assert_eq!((&g["genes"], &g["controls"]), (&json!(2), &json!(1)));
    assert_eq!(g["found"][0]["name"], "EPCAM");
}

#[test]
fn single_transcripts_show_as_points() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = begin(dir.path());
    run(&mut h, "file.open-xenium", json!({ "path": fixture() }));
    run(&mut h, "view.mode", json!({ "mode": "slide" }));
    // From the card, by a part of the name.
    h.get_by_label("Add a gene…").click();
    h.run_steps(4);
    h.get_by_label("Find a gene").type_text("epc");
    h.run_steps(4);
    h.get_by_label("EPCAM").click();
    settle(&mut h);
    let r = run(&mut h, "genes.transcripts", json!({}));
    let g = &r["genes"][0];
    assert_eq!((&r["state"], &g["gene"]), (&json!("done"), &json!("EPCAM")));
    // As many in cells as the cells' own counts, and two outside.
    assert_eq!(
        [
            &g["transcripts"],
            &g["in_cells"],
            &g["low_quality_left_out"]
        ],
        [&json!(17), &json!(15), &json!(3)]
    );
    // Pixels in the gene's colour, of the points and of the card.
    let drawn = |h: &mut App| {
        let image = h.render().expect("a picture");
        image.pixels().filter(|p| p.0 == [255, 176, 0, 255]).count()
    };
    let shown = drawn(&mut h);

    // Hidden, shown again with another gene, and taken off.
    h.get_by_label("Hide transcripts of EPCAM").click();
    settle(&mut h);
    let left = drawn(&mut h);
    assert!(left > 0 && shown > left + 17 * 8, "{shown}, then {left}");
    let two = json!({ "genes": ["epcam", "PTPRC"], "hidden": [] });
    run(&mut h, "genes.transcripts", two);
    let r = run(&mut h, "genes.transcripts", json!({}));
    let shown = |k: &str| json!([r["genes"][0][k], r["genes"][1][k]]);
    assert_eq!(shown("transcripts"), json!([17, 5]));
    assert_eq!(shown("visible"), json!([true, true]));
    assert_ne!(r["genes"][0]["color"], r["genes"][1]["color"]);
    h.get_by_label("Remove the transcripts of EPCAM").click();
    settle(&mut h);
    let r = run(&mut h, "genes.transcripts", json!({}));
    assert_eq!(r["genes"].as_array().map(Vec::len), Some(1));
    let none = json!({ "genes": ["GAPDH"] });
    let e = h
        .state_mut()
        .invoke("genes.transcripts", &none, Source::User)
        .unwrap_err();
    assert!(e.contains("no gene of this panel is called"), "{e}");
}

#[test]
fn what_is_not_there_is_said() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = begin(dir.path());
    let mut fails = |id: &str, args: Value| {
        let r = h.state_mut().invoke(id, &args, Source::User);
        settle(&mut h);
        r.unwrap_err()
    };
    let e = fails("file.open-xenium", json!({ "path": dir.path() }));
    assert!(e.contains("is not the folder of a Xenium run"), "{e}");
    run(&mut h, "file.open-xenium", json!({ "path": fixture() }));
    let mut fails = |args: Value| {
        h.state_mut()
            .invoke("detections.color-by", &args, Source::User)
            .unwrap_err()
    };
    let e = fails(json!({ "by": "PTP" }));
    assert!(e.contains("Did you mean PTPRC"), "{e}");
    let e = fails(json!({ "by": "CD8A" }));
    assert!(e.contains("genes.list"), "{e}");
}

/// A run has an image for each stain, and others that are not to look at.
#[test]
fn a_folder_with_a_run_in_it_adds_one_slide() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = begin(dir.path());
    let run_dir = dir.path().join("data/run");
    let focus = run_dir.join("morphology_focus");
    std::fs::create_dir_all(&focus).unwrap();
    std::fs::copy(
        fixture().join("experiment.xenium"),
        run_dir.join("experiment.xenium"),
    )
    .unwrap();
    let image = "morphology_focus/morphology_focus_0000.ome.tif";
    for to in [
        "morphology.ome.tif",
        image,
        "morphology_focus/morphology_focus_0001.ome.tif",
    ] {
        std::fs::copy(fixture().join(image), run_dir.join(to)).unwrap();
    }
    let file = dir.path().join("p.patina");
    run(&mut h, "project.new", json!({ "path": file, "name": "p" }));
    let r = run(
        &mut h,
        "project.add-folder",
        json!({ "path": dir.path().join("data") }),
    );
    let slides = run(&mut h, "project.list-slides", json!({}));
    let text = slides.to_string();
    assert_eq!(
        text.matches("ome.tif\"").count(),
        text.matches("focus_0000.ome.tif\"").count(),
        "{r} {text}"
    );
    assert!(text.contains("focus_0000.ome.tif"), "{text}");
}

/// A run fetched from the Data catalog: the images of all runs have the same
/// file name, so the slide is called what the catalog calls the run.
#[test]
fn a_run_from_the_catalog_keeps_its_name_there() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = begin(dir.path());
    let run_dir = dir.path().join("run");
    let mut folders = vec![(fixture(), run_dir.clone())];
    while let Some((from, to)) = folders.pop() {
        std::fs::create_dir_all(&to).unwrap();
        for f in std::fs::read_dir(from).unwrap().flatten() {
            let (from, to) = (f.path(), to.join(f.file_name()));
            match from.is_dir() {
                true => folders.push((from, to)),
                false => drop(std::fs::copy(from, to).unwrap()),
            }
        }
    }
    let from = "https://example.org/{cells.parquet}\nPatient 1, before\n";
    std::fs::write(run_dir.join("patina-run.txt"), from).unwrap();
    run(&mut h, "file.open-xenium", json!({ "path": run_dir }));
    // In the title and in Slide details.
    assert_eq!(h.query_all_by_label("Patient 1, before").count(), 2);
    assert_eq!(cells(&mut h), 4);
}

/// A copy of the run with the genes of `xenium-genes`, as the Data catalog
/// fetched it from 10x Genomics' glioblastoma when `from_catalog`.
fn glioma_run(dir: &Path, from_catalog: bool) -> PathBuf {
    let run = dir.join("run");
    let genes = fixture().join("../xenium-genes/cell_feature_matrix");
    for part in ["morphology_focus", "cell_feature_matrix"] {
        std::fs::create_dir_all(run.join(part)).unwrap();
    }
    let files = |d: &Path| std::fs::read_dir(d).unwrap().map(|f| f.unwrap().path());
    let copy = |from: PathBuf, to: PathBuf| {
        std::fs::copy(&from, to.join(from.file_name().unwrap())).unwrap();
    };
    for f in files(&fixture()).filter(|f| f.is_file() && f.extension().unwrap() != "h5") {
        copy(f, run.clone());
    }
    files(&fixture().join("morphology_focus")).for_each(|f| copy(f, run.join("morphology_focus")));
    files(&genes).for_each(|f| copy(f, run.join("cell_feature_matrix")));
    if from_catalog {
        let table = include_str!("../../../catalog/tables/xenium-10x.tsv");
        let row = table
            .lines()
            .find(|l| l.contains("\tGlioblastoma, added genes\t"));
        let url = row.unwrap().rsplit('\t').next().unwrap();
        let text = format!("{url}\nGlioblastoma, added genes\n");
        std::fs::write(run.join("patina-run.txt"), text).unwrap();
    }
    run
}

#[test]
fn a_gene_set_from_a_paper_colours_the_cells() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = begin(dir.path());
    let path = glioma_run(dir.path(), true);
    run(&mut h, "file.open-xenium", json!({ "path": path }));
    run(&mut h, "view.mode", json!({ "mode": "slide" }));

    // Sets from studies of the same cancer come before those for any tissue.
    let r = run(&mut h, "genes.sets", json!({}));
    assert_eq!(
        (&r["dataset"], &r["run"]),
        (&json!("xenium-10x"), &json!("Glioblastoma, added genes"))
    );
    let sets = r["sets"].as_array().unwrap();
    let name = "Glioma cells, vessels and macrophages";
    assert_eq!(
        (&sets[0]["name"], &sets[0]["from"]),
        (&json!(name), &json!("same-cancer"))
    );
    assert_eq!(sets[0]["missing"], json!(["PECAM1"]));
    assert_eq!(sets.last().unwrap()["from"], "anywhere");
    assert!(r["shown"].is_null());

    h.get_by_label("Gene sets: Choose…").click();
    h.run_steps(4);
    h.get_by_label("From studies of glioblastoma");
    h.get_by_label(name).click();
    settle(&mut h);
    // What the colours stand for, and where that comes from.
    h.get_by_label(&format!("Gene sets: {name}"));
    h.get_by_label("Cells with at least one transcript: SOX2 50%, OLIG1 25%, RGS5 25%, CD163 25%.");
    h.get_by_label("PECAM1 is not on this panel.");
    h.get_by_label("From another study: Giordano et al. 2026, glioblastoma");
    let r = run(&mut h, "genes.sets", json!({}));
    let genes = r["shown"]["genes"].as_array().unwrap();
    let genes: Vec<_> = genes.iter().map(|g| (&g["gene"], &g["color"])).collect();
    let has = |g: &str, c: &str| genes.contains(&(&json!(g), &json!(c)));
    assert!(
        has("SOX2", "#ff5fa2")
            && has("OLIG1", "#ffd23f")
            && has("RGS5", "#3aa6ff")
            && has("CD163", "#42e695")
    );
    h.get_by_label("Take away CD163").click();
    settle(&mut h);
    h.get_by_label("Gene sets: Choose…");

    // Undo takes the set back, as any colours.
    run(&mut h, "edit.undo", json!({}));
    h.get_by_label(&format!("Gene sets: {name}"));
}

/// A set's whole name made the panel wider, and it then covered the key to the
/// colours on the slide.
#[test]
fn a_long_set_name_leaves_the_panel_as_wide() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = begin(dir.path());
    h.set_size(egui::vec2(1280.0, 800.0));
    let path = glioma_run(dir.path(), true);
    run(&mut h, "file.open-xenium", json!({ "path": path }));
    run(&mut h, "view.mode", json!({ "mode": "slide" }));
    settle(&mut h);
    let edge = |h: &App| h.get_by_label("Fold the card").rect().right();
    let before = edge(&h);
    let r = run(&mut h, "genes.sets", json!({}));
    let name = "Glioma cells, vessels and macrophages";
    let set = r["sets"].as_array().unwrap().iter();
    let set = set.clone().find(|s| s["name"] == name).unwrap();
    run(&mut h, "detections.color-by", set["show"].clone());
    settle(&mut h);
    let button = h.get_by_label(&format!("Gene sets: {name}")).rect();
    assert_eq!(edge(&h), before, "the panel is as wide as it was");
    assert!(button.right() <= before, "{button} is inside the panel");
}

#[test]
fn a_run_of_ones_own_has_sets_for_any_tissue() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = begin(dir.path());
    let path = glioma_run(dir.path(), false);
    run(&mut h, "file.open-xenium", json!({ "path": path }));
    let names = |r: &Value| -> Vec<String> {
        let sets = r["sets"].as_array().unwrap().iter();
        sets.map(|s| s["name"].as_str().unwrap().to_owned())
            .collect()
    };
    let r = run(&mut h, "genes.sets", json!({}));
    assert!(r["run"].is_null());
    assert_eq!(names(&r), ["Regulatory T cells"]);
    // The others are a search away.
    let r = run(&mut h, "genes.sets", json!({ "search": "glio" }));
    assert!(names(&r).contains(&"Glioma cells, vessels and macrophages".to_owned()));
}
