//! Distances between cells in the app: measured on the open slide by an
//! agent and by a person, undone, and measured the same way on every slide
//! of the project. The numbers are checked in `patina-core/tests/spatial.rs`.

use crate::common;

use egui::accesskit::Role;
use egui_kittest::kittest::Queryable;
use egui_kittest::{Harness, SnapshotOptions};
use patina_app::{Source, StartOptions, ViewerApp};
use patina_core::detection::{Detection, Detections};
use patina_core::project::{ProjectStore, SlideQuery, SlideUpdate};
use serde_json::{Value, json};

const SIZE: egui::Vec2 = egui::vec2(1280.0, 1000.0);

fn temp_dir(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("patina-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d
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

fn run(h: &mut Harness<'_, ViewerApp>, id: &str, args: Value) -> Value {
    let r = h.state_mut().invoke(id, &args, Source::Agent);
    r.unwrap_or_else(|e| panic!("{id}: {e}"))
}

fn fails(h: &mut Harness<'_, ViewerApp>, id: &str, args: Value) -> String {
    match h.state_mut().invoke(id, &args, Source::Agent) {
        Ok(v) => panic!("{id} should fail, got {v}"),
        Err(e) => e,
    }
}

/// Three slides of three patients. Immune cells lie along the edge of a
/// tumour, nearer on each slide than on the one before; the last has no
/// cells.
fn project(dir: &std::path::Path) -> Harness<'static, ViewerApp> {
    let options = StartOptions {
        config_dir: Some(dir.to_path_buf()),
        ..Default::default()
    };
    let mut h = Harness::builder()
        .with_size(SIZE)
        .with_pixels_per_point(1.0)
        .wgpu_setup(common::shared_gpu())
        .build_eframe(move |cc| ViewerApp::new(cc, options));
    settle(&mut h);
    run(&mut h, "project.new", json!({ "name": "Tumour border" }));
    let slides: Vec<Value> = (0..3)
        .map(|i| json!({ "path": format!("patina:synthetic?size={}x2048", 2048 + i), "name": format!("P{i} H&E"), "case": format!("P{i}") }))
        .collect();
    run(
        &mut h,
        "project.register-slides",
        json!({ "slides": slides }),
    );
    let store = patina_project::LocalStore::open_library(dir.join("library.db"), "me").unwrap();
    let infos = pollster::block_on(store.list_projects()).unwrap();
    let p = &infos.iter().find(|p| p.name == "Tumour border").unwrap().id;
    let all = pollster::block_on(store.query_slides(p, &SlideQuery::default())).unwrap();
    for (i, s) in all.iter().enumerate() {
        let size = SlideUpdate {
            pixel_size: Some(Some([0.5, 0.5])),
            ..SlideUpdate::default()
        };
        pollster::block_on(store.update_slide(p, &s.id, size)).unwrap();
        if i == 2 {
            continue;
        }
        let mut cells = Detections::new();
        // Tumour every 40 px in a square from 600 to 1400, immune cells in a
        // row under it.
        let tumour = (0..441).map(|k| (600 + 40 * (k % 21), 600 + 40 * (k / 21), "Tumor"));
        let immune = (0..60).map(|k| (400 + 20 * k, 1460 - 20 * i as i32, "Immune cells"));
        let stroma = (0..100).map(|k| (200 + 16 * k, 1800, "Stroma"));
        let rows = tumour.chain(immune).chain(stroma).map(|(x, y, class)| {
            let (x, y) = (x as f32, y as f32);
            let d = Detection {
                nucleus: vec![
                    [x - 7.0, y - 7.0],
                    [x + 7.0, y - 7.0],
                    [x + 7.0, y + 7.0],
                    [x - 7.0, y + 7.0],
                ],
                class: Some(class.into()),
                ..Detection::default()
            };
            (d, vec![])
        });
        cells.append(&[], rows.collect());
        cells
            .runs
            .push(json!({ "model": "A model", "region": [0.0, 0.0, 2048.0, 2048.0] }));
        pollster::block_on(store.save_detections(p, &s.id, Some(cells.encode()))).unwrap();
        let shape = |class: &str, a: i32, b: i32| {
            json!({ "type": "Feature", "id": format!("{class}-{i}"),
                "geometry": { "type": "Polygon", "coordinates": [[[a, a], [b, a], [b, b], [a, b], [a, a]]] },
                "properties": { "objectType": "annotation", "classification": { "name": class } } })
        };
        let drawn = json!({ "type": "FeatureCollection", "features": [shape("Tumor", 580, 1420), shape("Tissue", 100, 1900)] });
        pollster::block_on(store.save_annotations(p, &s.id, drawn, 0)).unwrap();
    }
    let id = all[0].id.clone();
    run(&mut h, "project.open-slide", json!({ "slide": id }));
    settle(&mut h);
    h
}

#[test]
fn an_agent_measures_reads_and_undoes() {
    let dir = temp_dir("spatial-agent");
    let mut h = project(&dir);
    assert_eq!(
        run(&mut h, "spatial.get", json!({})),
        json!({"measured": false})
    );
    let why = fails(
        &mut h,
        "spatial.measure",
        json!({ "from": "Immune cells", "to": "Tumour" }),
    );
    assert!(why.contains("Immune cells, Stroma, Tumor"), "{why}");
    let why = fails(
        &mut h,
        "spatial.measure",
        json!({ "from": "Tumor", "to": "Tumor", "radius": 9 }),
    );
    assert!(why.contains("radius_um"), "{why}");
    let r = run(
        &mut h,
        "spatial.measure",
        json!({ "from": "Immune cells", "to": "Tumor", "border": "Tumor" }),
    );
    // 60 px below the last row of tumour cells, at 0.5 µm each.
    assert_eq!(r["pair"]["quartiles"][0], 30.0, "{r}");
    let band = &r["bands"][4];
    assert_eq!(band["name"], "0 to 50 µm outside", "{r}");
    assert!(
        band["density_per_mm2"]["Immune cells"].as_f64().unwrap() > 100.0,
        "{r}"
    );
    let column = "Distance to nearest Tumor µm";
    run(&mut h, "detections.color-by", json!({ "by": column }));
    let csv = run(&mut h, "spatial.get", json!({ "csv": true }));
    assert!(
        csv["csv"]
            .as_str()
            .unwrap()
            .contains("Method,Cells found by,,,A model"),
        "{csv}"
    );

    // Other classes: the result no longer describes the cells.
    run(
        &mut h,
        "detections.classify",
        json!({ "measurement": column, "threshold": 40.0, "above": "Far", "below": "Near" }),
    );
    assert_eq!(run(&mut h, "spatial.get", json!({}))["current"], false);
    run(&mut h, "edit.undo", json!({}));
    assert_eq!(run(&mut h, "spatial.get", json!({}))["current"], true);

    run(&mut h, "spatial.remove", json!({}));
    assert_eq!(
        run(&mut h, "spatial.get", json!({})),
        json!({"measured": false})
    );
    run(&mut h, "edit.undo", json!({}));
    assert_eq!(run(&mut h, "spatial.get", json!({}))["current"], true);
}

#[test]
fn a_person_measures_a_slide_and_then_the_project() {
    let dir = temp_dir("spatial-person");
    let mut h = project(&dir);
    run(&mut h, "explore.panel", json!({}));
    settle(&mut h);
    let open = |h: &mut Harness<'_, ViewerApp>, label: &str| {
        h.get_by_label(label).scroll_to_me();
        settle(h);
        h.get_by_label(label).click();
        settle(h);
    };
    open(&mut h, "Distances between cells");
    let pick = |h: &mut Harness<'_, ViewerApp>, list: &str, of: &str| {
        h.get_by_role_and_label(Role::ComboBox, list).scroll_to_me();
        settle(h);
        h.get_by_role_and_label(Role::ComboBox, list).click();
        h.run_steps(3);
        h.get_by_role_and_label(Role::Button, of).click();
        h.run_steps(3);
    };
    pick(&mut h, "From each", "Immune cells");
    pick(&mut h, "To the nearest", "Tumor");
    pick(&mut h, "Bands along the border of", "Tumor");
    h.get_by_role_and_label(Role::Button, "Measure distances")
        .scroll_to_me();
    settle(&mut h);
    h.get_by_role_and_label(Role::Button, "Measure distances")
        .click();
    settle(&mut h);
    let r = run(&mut h, "spatial.get", json!({}));
    assert_eq!(r["settings"]["border"], "Tumor", "{r}");
    h.get_by_label_contains("Median 31.6 µm").scroll_to_me();
    settle(&mut h);
    let opts = SnapshotOptions::new()
        .threshold(2.0)
        .max_failed_pixels(2560);
    if cfg!(target_os = "linux") && std::env::var_os("PATINA_SKIP_SNAPSHOTS").is_none() {
        h.snapshot_options("spatial_result", &opts);
    }

    // One plot of the curves at a time.
    for plot in [
        "Ripley's L",
        "Pairs against chance",
        "Co-occurrence",
        "G-cross",
    ] {
        h.get_by_label(plot).scroll_to_me();
        settle(&mut h);
        h.get_by_label(plot).click();
        settle(&mut h);
        if cfg!(target_os = "linux") && std::env::var_os("PATINA_SKIP_SNAPSHOTS").is_none() {
            let name = format!("spatial_{}", plot.replace([' ', '\''], "_").to_lowercase());
            h.snapshot_options(&name, &opts);
        }
    }

    h.get_by_label("Measure every slide like this…")
        .scroll_to_me();
    settle(&mut h);
    h.get_by_label("Measure every slide like this…").click();
    settle(&mut h);
    h.get_by_role_and_label(Role::Button, "Measure").click();
    for _ in 0..400 {
        h.run_steps(1);
        if h.query_by_label("Measured 2 slides.").is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    h.get_by_label("Measured 2 slides.");
    h.get_by_label("1 slide left out");
    let t = run(&mut h, "clinical.tables", json!({}));
    let t = t.as_array().unwrap().last().unwrap().clone();
    let units = &t["measured"]["units"];
    assert_eq!(
        units["Immune cells to the nearest Tumor: median distance"], "µm",
        "{t}"
    );
    let near = "Immune cells, 0 to 50 µm outside the border of Tumor: density";
    assert_eq!(units[near], "per mm²", "{t}");
    run(&mut h, "edit.undo", json!({}));
    let t = run(&mut h, "clinical.tables", json!({}));
    assert_eq!(t, json!([]), "undone");
}

#[test]
fn cells_are_grouped_by_their_neighbourhood() {
    let dir = temp_dir("spatial-groups");
    let mut h = project(&dir);
    assert_eq!(
        run(&mut h, "spatial.groups", json!({})),
        json!({"grouped": false})
    );
    let why = fails(&mut h, "spatial.group", json!({ "groups": 40 }));
    assert!(why.contains("2 to 12"), "{why}");
    run(&mut h, "explore.panel", json!({}));
    settle(&mut h);
    let click = |h: &mut Harness<'_, ViewerApp>, label: &str| {
        h.get_by_role_and_label(Role::Button, label).scroll_to_me();
        settle(h);
        h.get_by_role_and_label(Role::Button, label).click();
        settle(h);
    };
    h.get_by_label("Neighbourhoods").scroll_to_me();
    settle(&mut h);
    h.get_by_label("Neighbourhoods").click();
    settle(&mut h);
    h.get_by_label("Groups").scroll_to_me();
    settle(&mut h);
    click(&mut h, "Group cells");
    let r = run(&mut h, "spatial.groups", json!({}));
    assert_eq!((&r["cells"], &r["current"]), (&json!(601), &json!(true)));
    assert_eq!(r["groups"].as_array().unwrap().len(), 6, "{r}");
    assert_eq!(r["model"]["learned_on"], "P0 H&E", "{r}");

    // Of three groups, one is all tumour. A person sees and selects it.
    run(&mut h, "spatial.group", json!({ "groups": 3 }));
    settle(&mut h);
    let r = run(&mut h, "spatial.groups", json!({}));
    let first = &r["groups"][0];
    assert!(first["name"].as_str().unwrap().starts_with("Tumor"), "{r}");
    h.get_by_label("Remove groups").scroll_to_me();
    settle(&mut h);
    if cfg!(target_os = "linux") && std::env::var_os("PATINA_SKIP_SNAPSHOTS").is_none() {
        let opts = SnapshotOptions::new()
            .threshold(2.0)
            .max_failed_pixels(2560);
        h.snapshot_options("spatial_groups", &opts);
    }
    click(&mut h, "1");
    let n = run(&mut h, "selection.get", json!({}))["count"].clone();
    assert_eq!(n, first["cells"], "{r}");
    let csv = run(&mut h, "spatial.groups", json!({ "csv": true }));
    let csv = csv["csv"].as_str().unwrap();
    assert!(csv.contains("Method,Surroundings of a cell,"), "{csv}");

    // Undone and redone, and gone with the colours when removed.
    click(&mut h, "Remove groups");
    assert_eq!(
        run(&mut h, "spatial.groups", json!({})),
        json!({"grouped": false})
    );
    run(&mut h, "edit.undo", json!({}));
    settle(&mut h);
    assert_eq!(run(&mut h, "spatial.groups", json!({}))["current"], true);

    // Every slide of the project, in new groups that all of them taught.
    click(&mut h, "Group every slide…");
    h.get_by_label("The 3 groups (10 nearest cells) learned on P0 H&E");
    h.get_by_label("New groups, learned on all slides together")
        .click();
    settle(&mut h);
    click(&mut h, "Measure");
    for _ in 0..400 {
        h.run_steps(1);
        if h.query_by_label("Measured 2 slides.").is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    h.get_by_label("Measured 2 slides.");
    // The slides side by side, and the same groups on the open one.
    h.get_by_label("Mostly around the cells");
    click(&mut h, "Show these groups on this slide");
    let r = run(&mut h, "spatial.groups", json!({}));
    assert_eq!(r["learned_on"], "2 slides together", "{r}");
    h.get_by_label("Close").click();
    settle(&mut h);
    let t = run(&mut h, "clinical.tables", json!({}));
    let t = t.as_array().unwrap().last().unwrap().clone();
    let model = &t["measured"]["groups"];
    assert_eq!(model["learned_on"], "2 slides together", "{t}");
    // An agent finds those on the open slide.
    let r = run(&mut h, "spatial.group", json!({ "like": model }));
    assert_eq!(r["learned_on"], "2 slides together", "{r}");
    let share = r["groups"][0]["percent"].as_f64().unwrap();
    assert!(share > 0.0, "{r}");
}
