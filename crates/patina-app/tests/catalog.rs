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
            "cmb-pca",
            "cptac-coad",
            "cptac-ov",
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
    assert_eq!(all["count"], 9, "every entry, the group's own too");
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
    assert!(h.query_by_label("8 datasets").is_some());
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
        run(&mut h, "catalog.browse", json!({}));
        h.run_steps(2);
    }

    // The tumour contours come with a tumour slide, fetched from the
    // bucket and checked against the lock.
    let r = run(
        &mut h,
        "catalog.add-to-project",
        json!({"id": "camelyon16", "slides": ["tumor_001"]}),
    );
    let l = &r["layers"][0];
    assert_eq!(l["slides"], 1, "{r}");
    assert!(l["shapes"].as_u64().unwrap() > 0, "{r}");
    eprintln!("tumor_001: {} contour shapes", l["shapes"]);
    run(&mut h, "project.open-slide", json!({"slide": r["ids"][0]}));
    settle(&mut h);
    if let Some(out) = std::env::var_os("PATINA_SCREENSHOT_DIR") {
        let out = std::path::PathBuf::from(out);
        let xml =
            std::fs::read_to_string(config.join("catalog-files/camelyon16/tumor_001.xml")).unwrap();
        let shapes = patina_catalog::read_asap(&xml).unwrap();
        let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
        for s in &shapes {
            for p in s.geometry["coordinates"][0]
                .as_array()
                .into_iter()
                .flatten()
            {
                let (x, y) = (p[0].as_f64().unwrap(), p[1].as_f64().unwrap());
                (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
            }
        }
        let pad = (x1 - x0).max(y1 - y0) * 0.1;
        run(
            &mut h,
            "view.set",
            json!({"region": [x0 - pad, y0 - pad, x1 + pad, y1 + pad]}),
        );
        settle(&mut h);
        h.render()
            .unwrap()
            .save(out.join("camelyon16-contours.png"))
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

/// An IDC dataset's slides carry its slide table's fields: filter by them
/// with `where`, get the choices with counts, and pick one on the dataset
/// page. Offline: an IDC entry resolves from its committed table.
#[test]
fn idc_slides_filter_by_their_fields() {
    use egui_kittest::kittest::Queryable;
    let config = temp_dir("fields");
    let mut h = harness(StartOptions {
        config_dir: Some(config.clone()),
        ..Default::default()
    });
    settle(&mut h);
    let r = run(&mut h, "catalog.resolve", json!({"id": "cmb-pca"}));
    assert_eq!(r["slides"], 66, "{r}");
    let all = run(
        &mut h,
        "catalog.slides",
        json!({"id": "cmb-pca", "limit": 1}),
    );
    let organs = all["facets"]["organ"].as_array().unwrap();
    assert_eq!(
        organs[0],
        json!({"value": "prostate", "count": 63}),
        "{all}"
    );
    assert_eq!(organs[1], json!({"value": "lung", "count": 3}), "{all}");
    assert_eq!(all["slides"][0]["fixative"], "Formalin", "{all}");
    let lung = run(
        &mut h,
        "catalog.slides",
        json!({"id": "cmb-pca", "where": "organ:lung"}),
    );
    assert_eq!(lung["total"], 3, "{lung}");
    let not = run(
        &mut h,
        "catalog.slides",
        json!({"id": "cmb-pca", "where": "-organ:lung objective:>=40"}),
    );
    assert_eq!(not["total"], 63, "{not}");

    // The dataset page: the organ chips narrow the table.
    run(&mut h, "catalog.browse", json!({"id": "cmb-pca"}));
    h.run_steps(6);
    assert!(h.query_by_label("Organ").is_some());
    h.get_by_label("lung 3").click();
    h.run_steps(4);
    assert!(
        h.query_by_label_contains("3 slides,").is_some(),
        "the lung chip leaves 3 slides"
    );
    if let Some(out) = std::env::var_os("PATINA_SCREENSHOT_DIR") {
        let out = std::path::PathBuf::from(out);
        std::fs::create_dir_all(&out).unwrap();
        h.render()
            .unwrap()
            .save(out.join("data-catalog-fields.png"))
            .unwrap();
    }
}

/// An IDC slide (DICOM, JPEG 2000) from the CPTAC-OV entry: listed from
/// its slide table, streamed series folder and all, added to the library
/// with its case. Needs `PATINA_NETWORK_TESTS=1`; `PATINA_SCREENSHOT_DIR`
/// saves the slide.
#[test]
fn stream_an_idc_slide_live() {
    if std::env::var_os("PATINA_NETWORK_TESTS").is_none() {
        eprintln!("skipped: set PATINA_NETWORK_TESTS=1 to stream a CPTAC-OV slide from IDC");
        return;
    }
    let config = temp_dir("idc");
    let mut h = harness(StartOptions {
        config_dir: Some(config.clone()),
        ..Default::default()
    });
    settle(&mut h);
    let r = run(&mut h, "catalog.resolve", json!({"id": "cptac-ov"}));
    assert_eq!(r["slides"], 222, "{r}");
    let slides = run(
        &mut h,
        "catalog.slides",
        json!({"id": "cptac-ov", "filter": "01OV007"}),
    );
    let slide = slides["slides"][0]["slide"].as_str().unwrap().to_owned();
    let started = std::time::Instant::now();
    let st = run(
        &mut h,
        "catalog.open",
        json!({"id": "cptac-ov", "slide": slide}),
    );
    settle(&mut h);
    eprintln!(
        "opened and drew in {:.2} s: {st}",
        started.elapsed().as_secs_f64()
    );
    let added = run(
        &mut h,
        "catalog.add-to-project",
        json!({"id": "cptac-ov", "slides": [slide]}),
    );
    assert_eq!(added["added"], 1, "{added}");
    if let Some(out) = std::env::var_os("PATINA_SCREENSHOT_DIR") {
        let out = std::path::PathBuf::from(out);
        std::fs::create_dir_all(&out).unwrap();
        h.render()
            .unwrap()
            .save(out.join("cptac-ov-streamed.png"))
            .unwrap();
    }
}

/// A CAMELYON16-style ASAP file: one tumour contour, one exclusion inside
/// it, as the real files are written.
const ASAP: &str = r##"<?xml version="1.0"?>
<ASAP_Annotations>
	<Annotations>
		<Annotation Name="_0" Type="Polygon" PartOfGroup="Tumor" Color="#F4FA58">
			<Coordinates>
				<Coordinate Order="0" X="1000" Y="1000" />
				<Coordinate Order="1" X="3000" Y="1000" />
				<Coordinate Order="2" X="3000" Y="3000" />
				<Coordinate Order="3" X="1000" Y="3000" />
			</Coordinates>
		</Annotation>
		<Annotation Name="_1" Type="Polygon" PartOfGroup="Exclusion" Color="#64FE2E">
			<Coordinates>
				<Coordinate Order="0" X="1500" Y="1500" />
				<Coordinate Order="1" X="2000" Y="1500" />
				<Coordinate Order="2" X="2000" Y="2000" />
			</Coordinates>
		</Annotation>
	</Annotations>
	<AnnotationGroups>
		<Group Name="Tumor" PartOfGroup="None" Color="#FF0000"><Attributes /></Group>
		<Group Name="Exclusion" PartOfGroup="None" Color="#00FF00"><Attributes /></Group>
	</AnnotationGroups>
</ASAP_Annotations>
"##;

/// CAMELYON16's tumour contours come with its slides: the layer file is
/// fetched once (here: already in the cache, checked by size), read, and
/// stored as locked, classed annotations credited to the pathologists.
/// Adding the layer again replaces it, and annotations made by hand stay.
#[test]
fn camelyon16_contours_come_with_the_slides() {
    use patina_core::project::ProjectStore;
    let config = temp_dir("layers");
    std::fs::create_dir_all(config.join("catalog-locks")).unwrap();
    std::fs::create_dir_all(config.join("catalog-files/camelyon16")).unwrap();
    std::fs::write(config.join("catalog-files/camelyon16/tumor_001.xml"), ASAP).unwrap();
    let mut lock = "# patina-lock 1\n# catalog camelyon16 2016.1\n# source s3://camelyon-dataset/CAMELYON16/\n# resolved 2026-12-15T00:00:00Z\n# checksums md5\nkey\turl\tsize\tchecksum\tcase\tslide\trole\tdataset\tstain\tlicence\taction\n".to_owned();
    for (name, label) in [("normal_001", "normal"), ("tumor_001", "tumor")] {
        lock += &format!(
            "images/{name}.tif\ts3://camelyon-dataset/CAMELYON16/images/{name}.tif\t100\tmd5:00\t{name}\t{name}\tslide\t{label}\tH&E\tCC0-1.0\tstream\n"
        );
    }
    lock += &format!(
        "annotations/tumor_001.xml\ts3://camelyon-dataset/CAMELYON16/annotations/tumor_001.xml\t{}\t\ttumor_001\ttumor_001\tannotation\ttumor\t\tCC0-1.0\tdownload\n",
        ASAP.len()
    );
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

    let show = run(&mut h, "catalog.show", json!({ "id": "camelyon16" }));
    assert_eq!(show["layers"][0]["id"], "tumour-contours", "{show}");
    assert_eq!(show["layers"][0]["slides"], 1, "{show}");

    let path = config.join("c16.patina");
    run(
        &mut h,
        "project.new",
        json!({ "path": path.to_string_lossy(), "name": "C16" }),
    );
    let r = run(
        &mut h,
        "catalog.add-to-project",
        json!({ "id": "camelyon16" }),
    );
    assert_eq!(r["added"], 2, "{r}");
    let l = &r["layers"][0];
    assert_eq!(l["layer"], "tumour-contours", "{r}");
    assert_eq!(
        (
            l["slides"].as_u64(),
            l["shapes"].as_u64(),
            l["without"].as_u64()
        ),
        (Some(1), Some(2), Some(1)),
        "{r}"
    );
    assert_eq!(l["failed"], json!([]), "{r}");

    let slides = run(&mut h, "project.list-slides", json!({}));
    let tumour = slides["slides"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == "tumor_001")
        .unwrap_or_else(|| panic!("{slides}"))["id"]
        .as_str()
        .unwrap()
        .to_owned();
    // The project lives in the slide library's file.
    let info = run(&mut h, "project.info", json!({}));
    let pid = info["id"]
        .as_str()
        .unwrap_or_else(|| panic!("{info}"))
        .to_owned();
    let store = patina_project::LocalStore::open(config.join("library.db"), "test").unwrap();
    let read = |store: &patina_project::LocalStore| {
        let set = pollster::block_on(store.load_annotations(&pid, &tumour)).unwrap();
        patina_core::geojson::parse(&set.features).unwrap().0
    };
    let a = read(&store);
    assert_eq!(a.len(), 2);
    assert_eq!(a[0].id, "catalog-camelyon16-tumour-contours-0");
    assert_eq!(a[0].class.as_deref(), Some("Tumor"));
    assert_eq!(a[1].class.as_deref(), Some("Exclusion"));
    assert!(a.iter().all(|x| x.locked), "{a:?}");

    // A note of one's own, then the layer again: no doubles, note kept.
    let set = pollster::block_on(store.load_annotations(&pid, &tumour)).unwrap();
    let mut features = set.features.clone();
    features["features"].as_array_mut().unwrap().push(json!({
        "type": "Feature", "id": "mine",
        "geometry": {"type": "Point", "coordinates": [10.0, 10.0]},
        "properties": {"objectType": "annotation", "name": "look here"}
    }));
    pollster::block_on(store.save_annotations(&pid, &tumour, features, set.revision)).unwrap();
    let again = run(&mut h, "catalog.add-layer", json!({ "id": "camelyon16" }));
    assert_eq!(again["slides"], 2, "{again}");
    assert_eq!(again["layers"][0]["shapes"], 2, "{again}");
    let a = read(&store);
    assert_eq!(a.len(), 3, "{a:?}");
    assert!(a.iter().any(|x| x.id == "mine"));

    // Leave layers out, or ask for one the dataset lacks.
    let none = run(
        &mut h,
        "catalog.add-to-project",
        json!({ "id": "camelyon16", "layers": [] }),
    );
    assert_eq!(none["layers"], json!([]), "{none}");
    let e = fails(
        &mut h,
        "catalog.add-layer",
        json!({ "id": "camelyon16", "layers": ["nuclei"] }),
    );
    assert!(e.contains("no layer \"nuclei\""), "{e}");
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
