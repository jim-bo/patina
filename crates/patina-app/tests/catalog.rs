//! Public datasets in the app: the `catalog.*` commands and the Data
//! catalog screen.
//!
//! Offline by default (CI must not depend on the network). With
//! `PATINA_NETWORK_TESTS=1` the live test resolves CAMELYON16 from its S3
//! bucket and streams one slide into the viewer; `PATINA_SCREENSHOT_DIR`
//! saves what the window and the slide look like.

mod common;

use egui_kittest::Harness;
use patina_app::{Source, StartOptions, ViewerApp};
use serde_json::{Value, json};

fn harness(options: StartOptions) -> Harness<'static, ViewerApp> {
    Harness::builder()
        .with_size(egui::vec2(1280.0, 800.0))
        .with_pixels_per_point(1.0)
        .wgpu_setup(common::shared_gpu())
        .build_eframe(move |cc| ViewerApp::new(cc, options))
}

fn settle(h: &mut Harness<'_, ViewerApp>) {
    for _ in 0..24_000 {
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

fn fails(h: &mut Harness<'_, ViewerApp>, id: &str, args: Value) -> String {
    match h.state_mut().invoke(id, &args, Source::Agent) {
        Ok(v) => panic!("{id} should fail, got {v}"),
        Err(e) => e,
    }
}

fn temp_dir(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!(
        "patina-catalog-{name}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn catalog_commands_offline() {
    let config = temp_dir("offline");
    // A group's own catalog entry beside the built-in ones.
    std::fs::create_dir_all(config.join("catalog")).unwrap();
    std::fs::write(
        config.join("catalog/our-bucket.toml"),
        "schema = 1\nid = \"our-bucket\"\nversion = \"2026-12\"\ntitle = \"Our slides\"\nlicence = \"NOASSERTION\"\nterms = \"login\"\n\n[source]\nadapter = \"s3\"\nbucket = \"ours\"\nprefix = \"wsi/\"\nanonymous = false\n\n[[files]]\nmatch = \"{name}.svs\"\nrole = \"slide\"\nslide = \"{name}\"\n",
    )
    .unwrap();
    std::fs::write(config.join("catalog/broken.toml"), "schema = 9\n").unwrap();
    let mut h = harness(StartOptions {
        config_dir: Some(config.clone()),
        ..Default::default()
    });
    settle(&mut h);

    let list = run(&mut h, "catalog.list", json!({}));
    let ids: Vec<&str> = list["datasets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        ids,
        [
            "camelyon16",
            "orion-crc",
            "our-bucket",
            "tcga-chol",
            "tcga-dlbc",
            "tcga-uvm"
        ],
        "{list}"
    );
    assert_eq!(
        list["errors"].as_array().unwrap().len(),
        1,
        "the broken entry is reported"
    );

    let c16 = run(&mut h, "catalog.show", json!({"id": "camelyon16"}));
    assert_eq!(c16["licence"], "CC0-1.0");
    assert_eq!(c16["source"], "s3://camelyon-dataset/CAMELYON16/");
    assert!(c16["lock"].is_null(), "not resolved yet");

    let e = fails(&mut h, "catalog.slides", json!({"id": "camelyon16"}));
    assert!(e.contains("not resolved"), "{e}");
    let e = fails(&mut h, "catalog.resolve", json!({"id": "our-bucket"}));
    assert!(e.contains("sign-in"), "{e}");
    let e = fails(&mut h, "catalog.open", json!({"url": "/etc/hosts"}));
    assert!(e.contains("not an s3://"), "{e}");

    // A lock saved earlier is picked up.
    std::fs::create_dir_all(config.join("catalog-locks")).unwrap();
    std::fs::write(
        config.join("catalog-locks/camelyon16@2016.1.lock.tsv"),
        "# patina-lock 1\n# catalog camelyon16 2016.1\n# source s3://camelyon-dataset/CAMELYON16/\n# resolved 2026-12-13T00:00:00Z\n# checksums md5\nkey\turl\tsize\tchecksum\tcase\tslide\trole\tdataset\tstain\tlicence\taction\nimages/normal_001.tif\ts3://camelyon-dataset/CAMELYON16/images/normal_001.tif\t1255854916\tmd5:00\tnormal_001\tnormal_001\tslide\tnormal\tH&E\tCC0-1.0\tstream\nmasks/normal_001_mask.tif\ts3://camelyon-dataset/CAMELYON16/masks/normal_001_mask.tif\t10\tmd5:01\tnormal_001\tnormal_001\tmask\tnormal\t\tCC0-1.0\tdownload\n",
    )
    .unwrap();
    let slides = run(
        &mut h,
        "catalog.slides",
        json!({"id": "camelyon16", "filter": "normal"}),
    );
    assert_eq!(slides["total"], 1, "{slides}");
    assert_eq!(slides["slides"][0]["action"], "stream");
    let e = fails(
        &mut h,
        "catalog.open",
        json!({"id": "camelyon16", "slide": "masks/normal_001_mask.tif"}),
    );
    assert!(e.contains("download"), "{e}");

    // Search: words and facets, with counts per facet value.
    let s = run(
        &mut h,
        "catalog.search",
        json!({"query": "breast has:region-annotations"}),
    );
    assert_eq!(s["count"], 1, "{s}");
    assert_eq!(s["datasets"][0]["id"], "camelyon16");
    assert_eq!(s["datasets"][0]["loads"], "streams");
    assert_eq!(s["datasets"][0]["licence_class"], "open");
    let has = s["facets"]["has"].as_array().unwrap();
    assert!(
        has.iter()
            .any(|v| v["value"] == "region-annotations" && v["picked"] == true),
        "{s}"
    );
    let all = run(&mut h, "catalog.search", json!({}));
    assert_eq!(all["count"], 6, "every entry, the group's own too");
    let none = run(
        &mut h,
        "catalog.search",
        json!({"query": "organ:eye licence:open"}),
    );
    assert_eq!(none["count"], 0);

    // The screen opens and draws.
    run(&mut h, "catalog.browse", json!({}));
    h.run_steps(3);
    let _ = h.render();
}

/// The Data catalog screen: search, pick a facet, open a dataset. With
/// `PATINA_SCREENSHOT_DIR` it saves each step.
#[test]
fn data_catalog_search_screen() {
    use egui_kittest::kittest::Queryable;
    let config = temp_dir("screen");
    let mut h = harness(StartOptions {
        config_dir: Some(config.clone()),
        ..Default::default()
    });
    settle(&mut h);
    let shots = std::env::var_os("PATINA_SCREENSHOT_DIR").map(std::path::PathBuf::from);
    let shot = |h: &mut Harness<'_, ViewerApp>, name: &str| {
        if let Some(out) = &shots {
            std::fs::create_dir_all(out).unwrap();
            h.render().unwrap().save(out.join(name)).unwrap();
        }
    };
    run(&mut h, "catalog.browse", json!({"query": "breast"}));
    h.run_steps(4);
    assert!(h.query_by_label("Data catalog").is_some());
    assert!(
        h.query_by_label("1 dataset").is_some(),
        "breast finds CAMELYON16 only"
    );
    shot(&mut h, "data-catalog-search.png");

    // Clear the words, then pick an organ: only that study is left.
    h.get_by_label("Clear").click();
    h.run_steps(3);
    assert!(h.query_by_label("5 datasets").is_some());
    h.get_by_label("Eye  1").click();
    h.run_steps(3);
    assert!(h.query_by_label("1 dataset").is_some());
    assert!(
        h.query_by_label("Organ: Eye ×").is_some(),
        "the pick shows as a chip"
    );
    shot(&mut h, "data-catalog-facet.png");

    // Open the dataset: its slides page, with the way back.
    h.get_by_label("Open dataset").click();
    h.run_steps(4);
    assert!(h.query_by_label("‹ Data catalog").is_some());
    h.get_by_label("‹ Data catalog").click();
    h.run_steps(3);
    assert!(
        h.query_by_label("Open dataset").is_some(),
        "back on the search"
    );
    h.get_by_label("Close").click();
    h.run_steps(3);
    assert!(h.query_by_label("Data catalog").is_none(), "closed");
}

#[test]
fn stream_a_camelyon16_slide_live() {
    if std::env::var_os("PATINA_NETWORK_TESTS").is_none() {
        eprintln!(
            "skipped: set PATINA_NETWORK_TESTS=1 to resolve CAMELYON16 and stream a slide from S3"
        );
        return;
    }
    let config = temp_dir("live");
    let mut h = harness(StartOptions {
        config_dir: Some(config.clone()),
        ..Default::default()
    });
    settle(&mut h);
    let r = run(&mut h, "catalog.resolve", json!({"id": "camelyon16"}));
    assert_eq!(r["slides"], 399, "{r}");
    let started = std::time::Instant::now();
    let st = run(
        &mut h,
        "catalog.open",
        json!({"id": "camelyon16", "slide": "normal_108"}),
    );
    eprintln!("opened in {:.2} s", started.elapsed().as_secs_f64());
    assert_eq!(st["slide"], "normal_108.tif", "{st}");
    assert_eq!(
        st["project"]["library"], true,
        "streamed slides go into the library: {st}"
    );
    settle(&mut h);
    eprintln!(
        "first screen of tiles in {:.2} s",
        started.elapsed().as_secs_f64()
    );
    if let Some(out) = std::env::var_os("PATINA_SCREENSHOT_DIR") {
        let out = std::path::PathBuf::from(out);
        std::fs::create_dir_all(&out).unwrap();
        run(
            &mut h,
            "view.set",
            json!({"region": [20_000.0, 14_000.0, 24_000.0, 16_500.0]}),
        );
        settle(&mut h);
        h.render()
            .unwrap()
            .save(out.join("camelyon16-streamed.png"))
            .unwrap();
        run(&mut h, "catalog.browse", json!({"id": "camelyon16"}));
        h.run_steps(6);
        h.render()
            .unwrap()
            .save(out.join("public-datasets-window.png"))
            .unwrap();
    }
}

#[test]
fn catalog_slides_join_a_project_with_their_catalog_info() {
    let config = temp_dir("to-project");
    std::fs::create_dir_all(config.join("catalog-locks")).unwrap();
    let row = |name: &str, label: &str, action: &str| {
        format!(
            "images/{name}.tif\ts3://camelyon-dataset/CAMELYON16/images/{name}.tif\t100\tmd5:00\t{name}\t{name}\tslide\t{label}\tH&E\tCC0-1.0\t{action}\n"
        )
    };
    let mut lock = "# patina-lock 1\n# catalog camelyon16 2016.1\n# source s3://camelyon-dataset/CAMELYON16/\n# resolved 2026-12-13T00:00:00Z\n# checksums md5\nkey\turl\tsize\tchecksum\tcase\tslide\trole\tdataset\tstain\tlicence\taction\n".to_owned();
    lock += &row("normal_001", "normal", "stream");
    lock += &row("normal_002", "normal", "stream");
    lock += &row("tumor_001", "tumor", "stream");
    lock += &row("test_001", "test", "download");
    std::fs::write(
        config.join("catalog-locks/camelyon16@2016.1.lock.tsv"),
        lock,
    )
    .unwrap();
    let mut h = harness(StartOptions {
        config_dir: Some(config.clone()),
        ..Default::default()
    });
    settle(&mut h);
    let path = config.join("c16.patina").to_string_lossy().into_owned();
    run(
        &mut h,
        "project.new",
        json!({ "path": path, "name": "C16" }),
    );
    // A dataset made by hand earlier is reused, whatever its case.
    run(
        &mut h,
        "project.create-dataset",
        json!({ "name": "normal" }),
    );

    let r = run(
        &mut h,
        "catalog.add-to-project",
        json!({ "id": "camelyon16" }),
    );
    assert_eq!(r["added"], 3, "{r}");
    assert_eq!(r["datasets"], json!({ "Normal": 2, "Tumor": 1 }), "{r}");
    assert_eq!(r["skipped"], json!(["test_001"]), "{r}");

    let ds = run(&mut h, "project.datasets", json!({}));
    let counts: Vec<(String, u64)> = ds
        .as_array()
        .unwrap()
        .iter()
        .map(|d| {
            (
                d["name"].as_str().unwrap().to_owned(),
                d["slide_count"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        counts,
        [("normal".to_owned(), 2), ("Tumor".to_owned(), 1)],
        "{ds}"
    );

    let slides = run(&mut h, "project.list-slides", json!({}));
    let tumour = slides["slides"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == "tumor_001")
        .unwrap_or_else(|| panic!("{slides}"))
        .clone();
    let text = tumour.to_string();
    for want in [
        "camelyon16 2016.1",
        "tumor_001",
        "CC0-1.0",
        "catalog:camelyon16",
    ] {
        assert!(text.contains(want), "{want} missing from {text}");
    }

    // Adding again changes nothing: the same files are the same slides.
    let again = run(
        &mut h,
        "catalog.add-to-project",
        json!({ "id": "camelyon16", "filter": "tumor" }),
    );
    assert_eq!(again["added"], 1, "{again}");
    let slides = run(&mut h, "project.list-slides", json!({}));
    assert_eq!(slides["slides"].as_array().unwrap().len(), 3, "{slides}");

    let e = fails(
        &mut h,
        "catalog.add-to-project",
        json!({ "id": "camelyon16", "filter": "test" }),
    );
    assert!(e.contains("download-only"), "{e}");
}

/// The Data catalog on a TCGA study: choosing it lists its slides
/// from the saved lock (no Resolve step), and the action bar's Add button
/// puts every slide in the library with its case. With
/// `PATINA_SCREENSHOT_DIR` it saves the window.
#[test]
fn public_datasets_window_adds_a_study() {
    use egui_kittest::kittest::Queryable;
    let config = temp_dir("window");
    std::fs::create_dir_all(config.join("catalog-locks")).unwrap();
    let lock = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../catalog/locks/tcga-chol@2026-12-13.lock.tsv"
    );
    std::fs::copy(
        lock,
        config.join("catalog-locks/tcga-chol@2026-12-13.lock.tsv"),
    )
    .unwrap();
    let mut h = harness(StartOptions {
        config_dir: Some(config.clone()),
        ..Default::default()
    });
    settle(&mut h);
    run(&mut h, "catalog.browse", json!({"id": "tcga-chol"}));
    h.run_steps(6);
    assert!(!h.state().catalog_busy(), "a saved lock needs no listing");
    let shots = std::env::var_os("PATINA_SCREENSHOT_DIR").map(std::path::PathBuf::from);
    if let Some(out) = &shots {
        std::fs::create_dir_all(out).unwrap();
        h.render()
            .unwrap()
            .save(out.join("public-datasets-tcga-chol.png"))
            .unwrap();
    }
    h.get_by_label("Add 110 slides").click();
    // The add itself is synchronous; no settling, which would wait for
    // the library to stream 110 thumbnails.
    h.run_steps(4);
    let st = h.state().state_json();
    assert_eq!(st["project"]["library"], true, "{st}");
    assert_eq!(st["project"]["slides"], 110, "{st}");
    let msg = h.state().catalog_message().expect("an outcome in the bar");
    assert!(msg.contains("Added 110 slides"), "{msg}");
    if let Some(out) = &shots {
        h.render()
            .unwrap()
            .save(out.join("public-datasets-added.png"))
            .unwrap();
    }
}
