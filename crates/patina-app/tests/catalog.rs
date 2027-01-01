//! Public datasets in the app: the `catalog.*` commands and the Data
//! catalog screen.
//!
//! Offline by default (CI must not depend on the network). With
//! `PATINA_NETWORK_TESTS=1` the live test resolves CAMELYON16 from its S3
//! bucket and streams one slide into the viewer; `PATINA_SCREENSHOT_DIR`
//! saves what the window and the slide look like.

use crate::common;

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
    let builtin = patina_catalog::builtin().len();
    assert_eq!(ids.len(), builtin + 1, "the built-in ones and the group's");
    for id in [
        "camelyon16",
        "cptac-ov",
        "lidc-idri",
        "orion-crc",
        "our-bucket",
    ] {
        assert!(ids.contains(&id), "{id} in {ids:?}");
    }
    assert_eq!(
        list["errors"].as_array().unwrap().len(),
        1,
        "the broken entry is reported"
    );

    let c16 = run(&mut h, "catalog.show", json!({"id": "camelyon16"}));
    assert_eq!(c16["licence"], "CC0-1.0");
    assert_eq!(c16["source"], "s3://camelyon-dataset/CAMELYON16/");
    assert_eq!(c16["lock"]["slides"], 399, "the shipped lock: {c16}");

    // N35: a fresh install uses the lock shipped with Patina.
    let shipped = run(&mut h, "catalog.slides", json!({"id": "camelyon16"}));
    assert_eq!(shipped["total"], 399, "{shipped}");
    let plan = run(
        &mut h,
        "catalog.plan",
        json!({"id": "camelyon16", "slides": ["normal_001"]}),
    );
    assert_eq!(plan["slides"], 1, "{plan}");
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
    let c16 = s["datasets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["id"] == "camelyon16")
        .unwrap_or_else(|| panic!("{s}"));
    assert_eq!(c16["loads"], "streams");
    assert_eq!(c16["licence_class"], "open");
    let has = s["facets"]["has"].as_array().unwrap();
    assert!(
        has.iter()
            .any(|v| v["value"] == "region-annotations" && v["picked"] == true),
        "{s}"
    );
    let all = run(&mut h, "catalog.search", json!({}));
    assert_eq!(
        all["count"],
        builtin + 1,
        "every entry, the group's own too"
    );
    let none = run(
        &mut h,
        "catalog.search",
        json!({"query": "organ:eye has:masks"}),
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
    let datasets = |query: &str| {
        let all = patina_catalog::builtin();
        match patina_catalog::search(&all, &patina_catalog::Query::parse(query)).len() {
            1 => "1 dataset".to_owned(),
            n => format!("{n} datasets"),
        }
    };
    assert!(h.query_by_label(&datasets("breast")).is_some());
    shot(&mut h, "data-catalog-search.png");

    // Clear the words, then pick an organ: only that study is left.
    h.get_by_label("Clear").click();
    h.run_steps(3);
    assert!(h.query_by_label(&datasets("")).is_some());
    let all = patina_catalog::builtin();
    let (_, organs) = patina_catalog::facet_counts(&all, &patina_catalog::Query::default())
        .into_iter()
        .find(|(f, _)| f.key() == "organ")
        .unwrap();
    let organ = |name: &str| {
        let c = organs.iter().find(|c| c.value == name.to_lowercase());
        format!("{name} {}", c.unwrap().count)
    };
    // The filter column is as wide as it was made, not as its words are.
    let row = h.get_by_label(&organ("Lung")).rect();
    assert!(row.width() > 180.0, "{row:?}");
    // A rare organ is behind "Show all".
    assert!(h.query_by_label(&organ("Eye")).is_none());
    h.get_by_label(&format!("Show all {}", organs.len()))
        .click();
    h.run_steps(3);
    // In reach of a click: scrolled to if the list is long.
    h.get_by_label(&organ("Eye")).scroll_to_me();
    h.run_steps(3);
    h.get_by_label(&organ("Eye")).click();
    h.run_steps(3);
    assert!(h.query_by_label(&datasets("organ:eye")).is_some());
    assert!(
        h.query_by_label("Organ: Eye ×").is_some(),
        "the pick shows as a chip"
    );
    shot(&mut h, "data-catalog-facet.png");

    // Open the dataset: its slides page, with the way back.
    h.get_by_label("Open dataset").scroll_to_me();
    h.run_steps(3);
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
    assert_eq!(again["added"], 0, "{again}");
    assert_eq!(again["existing"], 1, "{again}");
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
    // The patients' CT, MR and PET scans are rows of the same table.
    let scans = patina_catalog::builtin()
        .iter()
        .find(|e| e.id == "cmb-pca")
        .unwrap()
        .scans;
    assert!(scans > 200, "{scans}");
    assert_eq!(all["total"], 66 + scans, "{all}");
    let kinds = all["facets"]["modality"].as_array().unwrap();
    assert!(
        kinds.contains(&json!({"value": "Slide", "count": 66})),
        "{all}"
    );
    let organs = all["facets"]["organ"].as_array().unwrap();
    assert!(
        organs.contains(&json!({"value": "lung", "count": 3})),
        "{all}"
    );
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
    assert!(h.query_by_label("ORGAN").is_some());
    // The parts of the spine are one choice, so the list is short.
    assert!(h.query_by_label_contains("Spine").is_some());
    assert!(h.query_by_label_contains("Lumbar spine 14").is_none());
    h.get_by_label("Lung 3").scroll_to_me();
    h.run_steps(3);
    h.get_by_label("Lung 3").click();
    h.run_steps(4);
    assert!(
        h.query_by_label_contains("3 slides,").is_some(),
        "the lung filter leaves 3 slides"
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
pub(crate) const ASAP: &str = r##"<?xml version="1.0"?>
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
    let msg = h.state().catalog_message().expect("an outcome in the bar");
    assert!(msg.contains("Added 110 slides"), "{msg}");
    assert!(msg.contains("(in your slide library)"), "{msg}");
    let recent = run(&mut h, "project.recent", json!({}));
    let study = recent
        .as_array()
        .unwrap()
        .iter()
        .find(|p| {
            p["name"]
                .as_str()
                .is_some_and(|n| n.starts_with("TCGA-CHOL"))
        })
        .unwrap_or_else(|| panic!("expected TCGA-CHOL project in library: {recent}"));
    assert_eq!(study["slides"], 110, "{study}");
    let open_label = format!("Open {}", study["name"].as_str().unwrap());
    assert!(h.query_by_label(&open_label).is_some(), "{msg}");
    if let Some(out) = &shots {
        h.render()
            .unwrap()
            .save(out.join("public-datasets-added.png"))
            .unwrap();
    }
}

/// A DICOM bulk annotations file as IDC writes the Pan-Cancer nuclei: one
/// group of polygons with an area each. Padded with Data Set Trailing
/// Padding to `size` bytes, so it passes the layer table's size check.
fn nuclei_file(slide: &str, size: usize) -> Vec<u8> {
    fn el(out: &mut Vec<u8>, g: u16, e: u16, vr: &[u8; 2], v: &[u8]) {
        out.extend_from_slice(&g.to_le_bytes());
        out.extend_from_slice(&e.to_le_bytes());
        out.extend_from_slice(vr);
        if matches!(vr, b"OB" | b"OF" | b"OL" | b"SQ") {
            out.extend_from_slice(&[0, 0]);
            out.extend_from_slice(&(v.len() as u32).to_le_bytes());
        } else {
            out.extend_from_slice(&(v.len() as u16).to_le_bytes());
        }
        out.extend_from_slice(v);
    }
    fn s(v: &str) -> Vec<u8> {
        let mut b = v.as_bytes().to_vec();
        if b.len() % 2 == 1 {
            b.push(b' ');
        }
        b
    }
    fn item(body: Vec<u8>) -> Vec<u8> {
        let mut out = vec![0xFE, 0xFF, 0x00, 0xE0];
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend(body);
        out
    }
    fn code(value: &str, meaning: &str) -> Vec<u8> {
        let mut i = Vec::new();
        el(&mut i, 0x0008, 0x0100, b"SH", &s(value));
        el(&mut i, 0x0008, 0x0104, b"LO", &s(meaning));
        item(i)
    }
    let mut out = vec![0u8; 128];
    out.extend_from_slice(b"DICM");
    let mut meta = Vec::new();
    el(&mut meta, 0x0002, 0x0010, b"UI", b"1.2.840.10008.1.2.1\0");
    el(
        &mut out,
        0x0002,
        0x0000,
        b"UL",
        &(meta.len() as u32).to_le_bytes(),
    );
    out.extend(meta);
    el(&mut out, 0x0008, 0x0060, b"CS", &s("ANN"));
    el(&mut out, 0x0040, 0x0512, b"LO", &s(slide));
    el(&mut out, 0x006A, 0x0001, b"CS", &s("2D"));
    let pts: Vec<u8> = [
        100.0f32, 100.0, 110.0, 100.0, 105.0, 110.0, // a triangle
        200.0, 200.0, 210.0, 200.0, 210.0, 210.0, 200.0, 210.0, // a square
    ]
    .iter()
    .flat_map(|x| x.to_le_bytes())
    .collect();
    let idx: Vec<u8> = [1u32, 7].iter().flat_map(|x| x.to_le_bytes()).collect();
    let area: Vec<u8> = [12.5f32, 25.0]
        .iter()
        .flat_map(|x| x.to_le_bytes())
        .collect();
    let mut g = Vec::new();
    el(&mut g, 0x0066, 0x0016, b"OF", &pts);
    el(&mut g, 0x0066, 0x0040, b"OL", &idx);
    let mut vals = Vec::new();
    el(&mut vals, 0x0066, 0x0125, b"OF", &area);
    let mut m = Vec::new();
    el(
        &mut m,
        0x0040,
        0x08EA,
        b"SQ",
        &code("um2", "square micrometer"),
    );
    el(&mut m, 0x0040, 0xA043, b"SQ", &code("42798000", "Area"));
    el(&mut m, 0x0066, 0x0132, b"SQ", &item(vals));
    el(&mut g, 0x0066, 0x0121, b"SQ", &item(m));
    el(&mut g, 0x006A, 0x0005, b"LO", &s("Nuclei"));
    el(&mut g, 0x006A, 0x000A, b"SQ", &code("84640000", "Nucleus"));
    el(&mut g, 0x006A, 0x000C, b"UL", &2u32.to_le_bytes());
    el(&mut g, 0x0070, 0x0023, b"CS", &s("POLYGON"));
    el(&mut out, 0x006A, 0x0002, b"SQ", &item(g));
    let pad = size - out.len() - 12;
    el(&mut out, 0xFFFC, 0xFFFC, b"OB", &vec![0u8; pad]);
    assert_eq!(out.len(), size);
    out
}

/// The IDC nuclei layer on a TCGA-UVM slide: adding the slide to a project
/// fetches its annotation series (here already in the files folder) and
/// stores the nuclei as detections with their areas, parented to the
/// layer, beside the slide's other detections. Adding the layer again
/// replaces them. With `PATINA_NETWORK_TESTS` the real series is fetched
/// from IDC instead (50 MB, 176,866 nuclei).
#[test]
fn tcga_uvm_nuclei_come_as_detections() {
    use patina_core::project::ProjectStore;
    let live = std::env::var_os("PATINA_NETWORK_TESTS").is_some();
    let slide = "TCGA-WC-A885-01Z-00-DX1";
    let series = "8990f561-69de-45a9-9229-2f0540213361";
    let config = temp_dir("nuclei");
    std::fs::create_dir_all(config.join("catalog-locks")).unwrap();
    std::fs::write(
        config.join("catalog-locks/tcga-uvm@2026-12-13.lock.tsv"),
        include_str!("../../../catalog/locks/tcga-uvm@2026-12-13.lock.tsv"),
    )
    .unwrap();
    if !live {
        let dir = config.join("catalog-files/tcga-uvm").join(series);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("ann.dcm"), nuclei_file(slide, 49_723_062)).unwrap();
    }
    let mut h = harness(StartOptions {
        config_dir: Some(config.clone()),
        ..Default::default()
    });
    settle(&mut h);
    let show = run(&mut h, "catalog.show", json!({ "id": "tcga-uvm" }));
    assert_eq!(show["layers"][0]["id"], "nuclei", "{show}");
    assert_eq!(show["layers"][0]["becomes"], "detections", "{show}");
    assert_eq!(show["layers"][0]["slides"], 62, "{show}");

    let path = config.join("uvm.patina");
    run(
        &mut h,
        "project.new",
        json!({ "path": path.to_string_lossy(), "name": "UVM" }),
    );
    let r = run(
        &mut h,
        "catalog.add-to-project",
        json!({ "id": "tcga-uvm", "slides": [slide, "TCGA-WC-A885-01A-01-TS1"], "background": false }),
    );
    assert_eq!(r["added"], 2, "{r}");
    let l = &r["layers"][0];
    assert_eq!(l["failed"], json!([]), "{r}");
    let want = if live { 176_866 } else { 2 };
    assert_eq!(
        (
            l["slides"].as_u64(),
            l["shapes"].as_u64(),
            l["without"].as_u64()
        ),
        (Some(1), Some(want), Some(1)),
        "{r}"
    );

    let slides = run(&mut h, "project.list-slides", json!({}));
    let sid = slides["slides"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"].as_str().is_some_and(|n| n.starts_with(slide)))
        .unwrap_or_else(|| panic!("{slides}"))["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let pid = run(&mut h, "project.info", json!({}))["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let store = patina_project::LocalStore::open(config.join("library.db"), "test").unwrap();
    let read = |store: &patina_project::LocalStore| {
        let b = pollster::block_on(store.load_detections(&pid, &sid))
            .unwrap()
            .expect("detections stored");
        patina_core::Detections::decode(&b).unwrap()
    };
    let d = read(&store);
    assert_eq!(d.len() as u64, want);
    let area = d.column_index("Nucleus: Area µm^2").expect("area column");
    assert!(d.value(0, area) > 0.0);
    assert_eq!(d.items()[0].parent.as_deref(), Some("tcga-uvm/nuclei"));
    assert!(d.items()[0].nucleus.len() >= 3);
    assert_eq!(d.runs.last().unwrap()["catalogLayer"], "tcga-uvm/nuclei");
    let check = d.runs.last().unwrap()["check"].as_str().unwrap();
    assert!(check.contains("did not check"), "{check}");
    if !live {
        assert_eq!(d.value(1, area), 25.0);
        assert_eq!(
            d.items()[0].nucleus,
            vec![[100.0, 100.0], [110.0, 100.0], [105.0, 110.0]]
        );
    }

    if live && let Some(out) = std::env::var_os("PATINA_SCREENSHOT_DIR") {
        // The streamed slide with its nuclei, around a nucleus mid-list.
        let [x, y] = d.centroid(d.len() / 2);
        let (x, y) = (f64::from(x), f64::from(y));
        run(&mut h, "project.open-slide", json!({"slide": sid}));
        settle(&mut h);
        run(
            &mut h,
            "view.set",
            json!({"region": [x - 400.0, y - 250.0, x + 400.0, y + 250.0]}),
        );
        settle(&mut h);
        let out = std::path::PathBuf::from(out);
        std::fs::create_dir_all(&out).unwrap();
        h.render()
            .unwrap()
            .save(out.join("tcga-uvm-nuclei.png"))
            .unwrap();
    }

    // In the background, as an agent's large load runs: the job reports
    // progress, the strip shows it, and the result lands the same.
    let bg = run(
        &mut h,
        "catalog.add-layer",
        json!({ "id": "tcga-uvm", "background": true }),
    );
    assert_eq!(bg["layers"]["background"], true, "{bg}");
    {
        let mut job = json!({});
        for _ in 0..1200 {
            settle(&mut h);
            job = run(&mut h, "catalog.job", json!({}));
            if job["running"] == false {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert!(
            job["result"]
                .as_str()
                .unwrap_or_default()
                .contains("Nuclei"),
            "{job}"
        );
        assert_eq!(read(&store).len() as u64, want, "replaced, not doubled");
    }
    assert_eq!(
        run(&mut h, "catalog.stop", json!({}))["stopping"],
        false,
        "nothing left to stop"
    );

    // A detection of one's own, then the layer again: replaced, not doubled.
    let mut mine = d.clone();
    mine.append(
        &["Nucleus: Area µm^2".to_owned()],
        vec![(
            patina_core::Detection {
                nucleus: vec![[0.0, 0.0], [5.0, 0.0], [0.0, 5.0]],
                ..Default::default()
            },
            vec![1.0],
        )],
    );
    pollster::block_on(store.save_detections(&pid, &sid, Some(mine.encode()))).unwrap();
    let again = run(
        &mut h,
        "catalog.add-layer",
        json!({ "id": "tcga-uvm", "background": false }),
    );
    assert_eq!(again["layers"][0]["shapes"].as_u64(), Some(want), "{again}");
    let d = read(&store);
    assert_eq!(d.len() as u64, want + 1);
    assert_eq!(
        d.items().iter().filter(|x| x.parent.is_none()).count(),
        1,
        "own detection kept"
    );
    assert_eq!(
        d.runs
            .iter()
            .filter(|r| r["catalogLayer"] == "tcga-uvm/nuclei")
            .count(),
        1
    );
}

/// catalog.plan says what an add would do without doing it, and the add
/// marks a public dataset's slides public_source instead of checking them
/// for PHI.
#[test]
fn plan_then_add_without_a_phi_check() {
    let config = temp_dir("plan");
    std::fs::create_dir_all(config.join("catalog-locks")).unwrap();
    std::fs::write(
        config.join("catalog-locks/tcga-uvm@2026-12-13.lock.tsv"),
        include_str!("../../../catalog/locks/tcga-uvm@2026-12-13.lock.tsv"),
    )
    .unwrap();
    let mut h = harness(StartOptions {
        config_dir: Some(config.clone()),
        ..Default::default()
    });
    settle(&mut h);
    let path = config.join("plan.patina");
    run(
        &mut h,
        "project.new",
        json!({ "path": path.to_string_lossy(), "name": "Plan" }),
    );
    let two = json!(["TCGA-WC-A885-01Z-00-DX1", "TCGA-WC-A885-01A-01-TS1"]);
    let p = run(
        &mut h,
        "catalog.plan",
        json!({ "id": "tcga-uvm", "slides": two }),
    );
    assert_eq!(
        (p["slides"].as_u64(), p["cases"].as_u64()),
        (Some(2), Some(1)),
        "{p}"
    );
    assert_eq!(p["datasets"], json!({"Diagnostic": 1, "Frozen": 1}), "{p}");
    assert_eq!(p["copied_bytes"], 0);
    assert_eq!(p["stream_bytes"], 767_066_266, "{p}");
    assert_eq!(p["target"]["kind"], "project on this computer", "{p}");
    let l = &p["layers"][0];
    assert_eq!(
        (l["id"].as_str(), l["slides"].as_u64()),
        (Some("nuclei"), Some(1)),
        "{p}"
    );
    assert_eq!(l["bytes_to_fetch"], 49_723_062, "{p}");
    assert_eq!(p["fetch_bytes"], 49_723_062, "{p}");
    assert!(p["fits"].is_boolean(), "{p}");
    assert_eq!(p["phi"]["check"], false, "{p}");
    assert_eq!(p["phi"]["state"], "public_source", "{p}");
    // Nuclei of the large studies come only when asked for by id: the whole
    // of TCGA-BRCA's would be 238 GB.
    let brca = "TCGA-3C-AALI-01Z-00-DX1";
    let show = run(&mut h, "catalog.show", json!({ "id": "tcga-brca" }));
    assert_eq!(show["layers"][0]["on_request"], true, "{show}");
    assert_eq!(show["layers"][0]["slides"], 1_087, "{show}");
    assert_eq!(show["layers"][0]["bytes"], 238_205_511_862u64, "{show}");
    let plan = |h: &mut _, layers: Value| {
        let mut a = json!({ "id": "tcga-brca", "slides": [brca] });
        if !layers.is_null() {
            a["layers"] = layers;
        }
        run(h, "catalog.plan", a)
    };
    let p = plan(&mut h, Value::Null);
    // Unasked, only the outlines come, which are small.
    assert_eq!(p["layers"].as_array().map(Vec::len), Some(1), "{p}");
    assert_eq!(p["layers"][0]["id"], "tumour-outlines", "{p}");
    assert!(p["fetch_bytes"].as_u64().unwrap() < 1_000_000, "{p}");
    let p = plan(&mut h, json!(["nuclei"]));
    assert_eq!(p["layers"][0]["id"], "nuclei", "{p}");
    assert_eq!(p["layers"][0]["slides"], 1, "{p}");
    assert!(p["fetch_bytes"].as_u64().unwrap() > 1_000_000, "{p}");
    // Leave the layer out: nothing to fetch.
    let p = run(
        &mut h,
        "catalog.plan",
        json!({ "id": "tcga-uvm", "slides": two, "layers": [] }),
    );
    assert_eq!(p["fetch_bytes"], 0, "{p}");
    // Planning changed nothing.
    let listed = run(&mut h, "project.list-slides", json!({}));
    assert_eq!(
        listed["slides"].as_array().map(Vec::len),
        Some(0),
        "{listed}"
    );

    let r = run(
        &mut h,
        "catalog.add-to-project",
        json!({ "id": "tcga-uvm", "slides": two, "layers": [] }),
    );
    assert_eq!(r["added"], 2, "{r}");
    assert_eq!(r["phi"]["checked"], false, "{r}");
    let st = run(&mut h, "phi.status", json!({}));
    assert_eq!(st["counts"], json!({"public_source": 2}), "{st}");
    // Nobody sets it by hand, agents included.
    let e = fails(
        &mut h,
        "phi.set",
        json!({ "slides": [r["ids"][0]], "state": "public_source" }),
    );
    assert!(e.contains("public_source"), "{e}");
}

/// The catalog at the sizes windows have: the filters keep their column and
/// whole words, and in a narrow window they move behind a button.
#[test]
fn data_catalog_fits_the_window() {
    use egui_kittest::kittest::Queryable;
    let shots = std::env::var_os("PATINA_SCREENSHOT_DIR").map(std::path::PathBuf::from);
    for (w, height) in [
        (1600.0, 1000.0),
        (1100.0, 700.0),
        (820.0, 700.0),
        (480.0, 700.0),
    ] {
        let mut h = Harness::builder()
            .with_size(egui::vec2(w, height))
            .with_pixels_per_point(1.0)
            .wgpu_setup(common::shared_gpu())
            .build_eframe(move |cc| {
                ViewerApp::new(
                    cc,
                    StartOptions {
                        config_dir: Some(temp_dir("sizes")),
                        ..Default::default()
                    },
                )
            });
        settle(&mut h);
        let shot = |h: &mut Harness<'_, ViewerApp>, name: &str| {
            if let Some(out) = &shots {
                std::fs::create_dir_all(out).unwrap();
                let name = format!("data-catalog-{name}-{w}.png");
                h.render().unwrap().save(out.join(name)).unwrap();
            }
        };
        run(&mut h, "catalog.browse", json!({"query": ""}));
        h.run_steps(4);
        shot(&mut h, "search");
        let narrow = w < 700.0;
        if narrow {
            assert!(h.query_by_label_contains("Streams from source ").is_none());
            h.get_by_label("Filters").click();
            h.run_steps(3);
            shot(&mut h, "filters");
        }
        let row = h.get_by_label_contains("Streams from source ").rect();
        assert!(row.width() >= 180.0, "{w}: {row:?}");
        assert!(row.height() < 30.0, "one line: {row:?}");
        assert!(row.right() <= w, "{w}: {row:?}");
        if narrow {
            h.get_by_label("Show results").click();
            h.run_steps(3);
        }
        assert_eq!(h.query_by_label("Open dataset").is_some(), w >= 1000.0);
        run(&mut h, "catalog.browse", json!({"id": "cptac-ov"}));
        h.run_steps(4);
        assert!(h.get_by_label_contains("‹ Data catalog").rect().right() <= w);
        shot(&mut h, "dataset");
    }
}

/// A CT scan from the catalog: fetched once in the background, then shown in
/// the slice viewer. Needs `PATINA_NETWORK_TESTS=1`.
#[test]
fn open_a_ct_scan_live() {
    if std::env::var_os("PATINA_NETWORK_TESTS").is_none() {
        eprintln!("skipped: set PATINA_NETWORK_TESTS=1 to fetch a CT scan from IDC");
        return;
    }
    let config = temp_dir("scan");
    let mut h = harness(StartOptions {
        config_dir: Some(config.clone()),
        ..Default::default()
    });
    settle(&mut h);
    let all = run(
        &mut h,
        "catalog.slides",
        json!({"id": "lidc-idri", "where": "modality:CT size:<80000000", "limit": 1}),
    );
    let key = all["slides"][0]["key"].as_str().unwrap().to_owned();
    // An add takes slides only.
    let e = fails(
        &mut h,
        "catalog.add-to-project",
        json!({"id": "lidc-idri", "slides": [key]}),
    );
    assert!(e.contains("scans"), "{e}");
    let args = json!({"id": "lidc-idri", "slide": key});
    let r = run(&mut h, "catalog.open", args.clone());
    assert_eq!(r["background"], true, "{r}");
    let started = std::time::Instant::now();
    while run(&mut h, "catalog.job", json!({}))["running"] == true {
        assert!(started.elapsed().as_secs() < 100, "the scan did not come");
        h.step();
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    h.run_steps(4);
    settle(&mut h);
    let info = run(&mut h, "series.state", json!({}));
    assert!(info.to_string().contains("CT"), "{info}");
    if let Some(out) = std::env::var_os("PATINA_SCREENSHOT_DIR") {
        let out = std::path::PathBuf::from(out);
        std::fs::create_dir_all(&out).unwrap();
        h.render()
            .unwrap()
            .save(out.join("catalog-ct.png"))
            .unwrap();
    }
    // Again: the copy is used, with no job.
    let again = run(&mut h, "catalog.open", args);
    assert!(again["background"].is_null(), "{again}");
}

/// A multiplex slide kept as one DICOM file per marker opens with its marker
/// names. Needs `PATINA_NETWORK_TESTS=1`.
#[test]
fn open_an_htan_multiplex_slide_live() {
    if std::env::var_os("PATINA_NETWORK_TESTS").is_none() {
        eprintln!("skipped: set PATINA_NETWORK_TESTS=1 to stream an HTAN slide from IDC");
        return;
    }
    let mut h = harness(StartOptions {
        config_dir: Some(temp_dir("htan")),
        ..Default::default()
    });
    settle(&mut h);
    let st = run(
        &mut h,
        "catalog.open",
        json!({"id": "htan-ohsu", "slide": "fae65243-f2f2-4697-8da5-7631fb08f0cf/"}),
    );
    assert!(st.to_string().contains("KI67"), "{st}");
    settle(&mut h);
    if let Some(out) = std::env::var_os("PATINA_SCREENSHOT_DIR") {
        let out = std::path::PathBuf::from(out);
        std::fs::create_dir_all(&out).unwrap();
        h.render()
            .unwrap()
            .save(out.join("catalog-htan.png"))
            .unwrap();
    }
}

/// "Keep a local copy": files already in the folder are found, slides keep
/// their published address in the project and open from the copy, and the
/// dataset page shows how it stands. The files are made here, with the size
/// a group's own lock gives, so nothing is downloaded.
#[test]
fn a_local_copy_is_used_by_the_slides_already_in_the_project() {
    use egui_kittest::kittest::Queryable;
    let config = temp_dir("copy");
    let disk = temp_dir("copy-disk");
    std::fs::create_dir_all(config.join("catalog")).unwrap();
    std::fs::create_dir_all(config.join("catalog-locks")).unwrap();
    std::fs::write(
        config.join("catalog/ours.toml"),
        "schema = 1\nid = \"ours\"\nversion = \"1\"\ntitle = \"Our study\"\nlicence = \"CC0-1.0\"\nterms = \"none\"\nslides = 3\n\n[source]\nadapter = \"s3\"\nbucket = \"patina-no-such-bucket\"\nprefix = \"\"\n\n[[files]]\nmatch = \"wsi/{name}.tif\"\nrole = \"slide\"\nslide = \"{name}\"\n",
    )
    .unwrap();
    // A slide any reader opens, twice.
    let slide = disk.join("slide.tif");
    let mut page = patina_phi::synth::Page::grey(512, 256, Vec::new());
    page.tile = Some(256);
    patina_phi::synth::write_tiff(&slide, &[page]).unwrap();
    let size = std::fs::metadata(&slide).unwrap().len();
    let mut lock = String::from(
        "# patina-lock 1\n# catalog ours 1\n# source s3://patina-no-such-bucket/\n# resolved 2026-12-22T00:00:00Z\n# checksums none\nkey\turl\tsize\tchecksum\tcase\tslide\trole\tdataset\tstain\tlicence\taction\n",
    );
    std::fs::create_dir_all(disk.join("ours/wsi")).unwrap();
    // `c` comes by Aspera, which nothing streams (issue 1197).
    for (n, action, at) in [
        ("a", "stream", "s3://patina-no-such-bucket/wsi"),
        ("b", "download", "s3://patina-no-such-bucket/wsi"),
        (
            "c",
            "download",
            "aspera://example.org/collection/ours/#1/wsi",
        ),
    ] {
        lock.push_str(&format!(
            "wsi/{n}.tif\t{at}/{n}.tif\t{size}\t\tcase-{n}\t{n}\tslide\ttumor\tH&E\tCC0-1.0\t{action}\n"
        ));
        std::fs::copy(&slide, disk.join(format!("ours/wsi/{n}.tif"))).unwrap();
    }
    std::fs::write(config.join("catalog-locks/ours@1.lock.tsv"), &lock).unwrap();
    let mut h = harness(StartOptions {
        config_dir: Some(config.clone()),
        ..Default::default()
    });
    settle(&mut h);
    // Before the copy: only the slide that streams can be added.
    let added = run(&mut h, "catalog.add-to-project", json!({"id": "ours"}));
    assert_eq!(added["added"], 1, "{added}");
    let id = added["ids"][0].as_str().unwrap().to_owned();
    let e = fails(&mut h, "catalog.keep-copy", json!({"id": "ours"}));
    assert!(e.contains("which folder"), "{e}");

    let kept = run(
        &mut h,
        "catalog.keep-copy",
        json!({"id": "ours", "folder": disk.display().to_string()}),
    );
    assert_eq!(kept["files"], 3, "{kept}");
    let end = std::time::Instant::now() + std::time::Duration::from_secs(20);
    let copy = loop {
        let c = run(&mut h, "catalog.copies", json!({}))["copies"][0].clone();
        if c["state"] == "complete" {
            break c;
        }
        assert!(std::time::Instant::now() < end, "{c}");
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    assert_eq!(copy["files_done"], 3);

    // The same project slide, at the same address, opens with no network;
    // so do those that cannot stream.
    run(&mut h, "project.open-slide", json!({"slide": id}));
    settle(&mut h);
    let st = h.state().state_json();
    assert_eq!(st["width"], 512, "{st}");
    let added = run(&mut h, "catalog.add-to-project", json!({"id": "ours"}));
    // One of the three was there.
    assert_eq!(added["added"], 2, "{added}");
    assert_eq!(added["existing"], 1, "{added}");
    assert_eq!(added["ids"][0], id, "still the same slide");
    let ids = added["ids"].as_array().unwrap().clone();
    let mut seen = Vec::new();
    for id in ids {
        run(&mut h, "project.open-slide", json!({"slide": id}));
        settle(&mut h);
        let st = h.state().state_json();
        seen.push(st["slide"].clone());
        assert_eq!(st["notice"], Value::Null, "{st}");
    }
    assert_eq!(seen, ["a.tif", "b.tif", "c.tif"]);
    for slide in ["b", "c"] {
        run(
            &mut h,
            "catalog.open",
            json!({"id": "ours", "slide": slide}),
        );
        settle(&mut h);
        let st = h.state().state_json();
        assert_eq!(st["slide"], format!("{slide}.tif"), "{st}");
        assert_eq!(st["notice"], Value::Null, "{st}");
    }

    run(&mut h, "catalog.browse", json!({"id": "ours"}));
    h.run_steps(4);
    h.get_by_label_contains("Complete: 3 files");
    if let Some(out) = std::env::var_os("PATINA_SCREENSHOT_DIR").map(std::path::PathBuf::from) {
        std::fs::create_dir_all(&out).unwrap();
        h.render()
            .unwrap()
            .save(out.join("copy-complete.png"))
            .unwrap();
    }
    // Deleting asks first, then leaves nothing of it behind.
    h.get_by_label("Delete copy…").click();
    h.run_steps(3);
    h.get_by_label("Delete files").click();
    h.run_steps(3);
    let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while disk.join("ours").exists() && std::time::Instant::now() < end {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(!disk.join("ours").exists());
    assert_eq!(
        run(&mut h, "catalog.copies", json!({}))["copies"],
        json!([])
    );
}

/// Serve `body` at any path, a little at a time while `slow` is set, taking
/// up a download where a Range header says. Gives the address and where each
/// request started.
fn file_server(
    body: Vec<u8>,
    slow: std::sync::Arc<std::sync::atomic::AtomicBool>,
) -> (String, std::sync::Arc<std::sync::Mutex<Vec<usize>>>) {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let starts = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen = starts.clone();
    std::thread::spawn(move || {
        for s in listener.incoming() {
            let Ok(mut s) = s else { continue };
            let mut req = Vec::new();
            let mut b = [0u8; 1024];
            while !req.windows(4).any(|w| w == b"\r\n\r\n") {
                match s.read(&mut b) {
                    Ok(n) if n > 0 => req.extend_from_slice(&b[..n]),
                    _ => break,
                }
            }
            let req = String::from_utf8_lossy(&req).to_lowercase();
            let from: usize = req
                .split("range: bytes=")
                .nth(1)
                .and_then(|r| r.split('-').next()?.parse().ok())
                .unwrap_or(0);
            seen.lock().unwrap().push(from);
            let status = if from > 0 {
                "206 Partial Content"
            } else {
                "200 OK"
            };
            let head = format!(
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len() - from
            );
            if s.write_all(head.as_bytes()).is_err() {
                continue;
            }
            for c in body[from..].chunks(16 << 10) {
                if s.write_all(c).is_err() {
                    break;
                }
                if slow.load(std::sync::atomic::Ordering::Relaxed) {
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
            }
        }
    });
    (url, starts)
}

/// The Add button with a large cell table: the slide is there at once, the
/// window goes on while the table downloads, Stop ends the download part way,
/// and adding again carries on from there.
#[test]
fn a_cell_table_downloads_while_the_window_goes_on() {
    use egui_kittest::kittest::Queryable;
    use std::sync::atomic::Ordering;
    use std::time::{Duration, Instant};
    let mut table = String::from(
        "CellID,DNA,X_centroid,Y_centroid,Area,MajorAxisLength,MinorAxisLength,Eccentricity,Solidity,Orientation\n",
    );
    let cells = 40_000;
    for i in 0..cells {
        table.push_str(&format!(
            "{i},100.5,{}.5,{}.5,50,10,8,0.5,0.9,0.1\n",
            i % 500,
            i / 500
        ));
    }
    let size = table.len();
    let slow = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
    let (url, starts) = file_server(table.into_bytes(), slow.clone());

    let config = temp_dir("cells");
    std::fs::create_dir_all(config.join("catalog")).unwrap();
    std::fs::create_dir_all(config.join("catalog-locks")).unwrap();
    std::fs::write(
        config.join("catalog/ours.toml"),
        "schema = 1\nid = \"ours\"\nversion = \"1\"\ntitle = \"Our study\"\nlicence = \"CC0-1.0\"\nterms = \"none\"\nslides = 1\n\n[source]\nadapter = \"s3\"\nbucket = \"patina-no-such-bucket\"\nprefix = \"\"\n\n[[files]]\nmatch = \"wsi/{name}.tif\"\nrole = \"slide\"\nslide = \"{name}\"\n\n[[files]]\nmatch = \"cells/{name}.csv\"\nrole = \"cells\"\nslide = \"{name}\"\n\n[[layers]]\nid = \"cells\"\ntitle = \"Cells\"\nmaker = \"Us\"\nrole = \"cells\"\nformat = \"cell-table\"\nbecomes = \"detections\"\ndescription = \"Every cell\"\nmethod = \"By hand\"\n",
    )
    .unwrap();
    std::fs::write(
        config.join("catalog-locks/ours@1.lock.tsv"),
        format!(
            "# patina-lock 1\n# catalog ours 1\n# source s3://patina-no-such-bucket/\n# resolved 2026-12-22T00:00:00Z\n# checksums none\nkey\turl\tsize\tchecksum\tcase\tslide\trole\tdataset\tstain\tlicence\taction\nwsi/a.tif\ts3://patina-no-such-bucket/wsi/a.tif\t1000\t\tcase-a\ta\tslide\t\tH&E\tCC0-1.0\tstream\ncells/a.csv\t{url}/a.csv\t{size}\t\tcase-a\ta\tcells\t\t\tCC0-1.0\tdownload\n"
        ),
    )
    .unwrap();
    let mut h = harness(StartOptions {
        config_dir: Some(config.clone()),
        ..Default::default()
    });
    settle(&mut h);
    run(&mut h, "catalog.browse", json!({"id": "ours"}));
    h.run_steps(6);

    // At this pace the table takes over five seconds; the click must not.
    let t = Instant::now();
    h.get_by_label("Add 1 slide").click();
    h.run_steps(4);
    assert!(t.elapsed() < Duration::from_secs(3), "{:?}", t.elapsed());
    let recent = run(&mut h, "project.recent", json!({}));
    let study = recent
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "Our study")
        .unwrap_or_else(|| panic!("expected Our study in library: {recent}"));
    assert_eq!(study["slides"], 1, "{study}");
    let part = config.join("catalog-files/ours/a.csv.part");
    let end = Instant::now() + Duration::from_secs(20);
    let job = loop {
        h.step();
        let job = run(&mut h, "catalog.job", json!({}));
        assert_eq!(job["running"], true, "{job}");
        if job["done"].as_u64().unwrap() > 0 {
            break job;
        }
        assert!(Instant::now() < end, "{job}");
        std::thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(job["unit"], "bytes", "{job}");
    assert_eq!(job["total"].as_u64(), Some(size as u64), "{job}");
    // A second load has to wait, and says so before it adds anything.
    let e = fails(
        &mut h,
        "catalog.add-to-project",
        json!({"id": "ours", "background": true}),
    );
    assert!(e.contains("job is running"), "{e}");
    if let Some(out) = std::env::var_os("PATINA_SCREENSHOT_DIR").map(std::path::PathBuf::from) {
        std::fs::create_dir_all(&out).unwrap();
        h.render()
            .unwrap()
            .save(out.join("cells-downloading.png"))
            .unwrap();
    }

    let wait = |h: &mut Harness<'_, ViewerApp>| {
        let end = Instant::now() + Duration::from_secs(60);
        while h.state().catalog_busy() {
            assert!(Instant::now() < end, "the job goes on");
            h.step();
            std::thread::sleep(Duration::from_millis(10));
        }
        h.state().catalog_message().expect("an outcome in the bar")
    };
    h.get_by_label("Stop").click();
    let msg = wait(&mut h);
    assert!(
        msg.contains("Added 1 slide to") && msg.contains("Stopped. Nothing was added."),
        "{msg}"
    );
    let have = std::fs::metadata(&part).expect("kept to carry on").len() as usize;
    assert!(have > 0 && have < size, "stopped part way: {have}");

    slow.store(false, Ordering::Relaxed);
    h.run_steps(2);
    h.get_by_label("Add 1 slide").click();
    h.run_steps(2);
    let msg = wait(&mut h);
    assert!(msg.contains("(40,000 detections)"), "{msg}");
    assert_eq!(*starts.lock().unwrap(), [0, have], "carried on, not again");
    assert!(!part.exists());
}

/// #702: a catalog slide's file is often named by a code. It is shown under
/// the catalog's name for it wherever its name shows.
#[test]
fn a_catalog_slide_goes_by_the_catalogs_name() {
    use egui_kittest::kittest::Queryable;
    const NAME: &str = "CASE-0042-DX1";
    crate::behaviour::guide_slides_as_stores();
    let url = "loc://codes/pancreas-he.ome.tif";
    let config = temp_dir("names");
    std::fs::create_dir_all(config.join("catalog-locks")).unwrap();
    let lock = format!(
        "# patina-lock 1\n# catalog camelyon16 2016.1\n# source s3://camelyon-dataset/CAMELYON16/\n# resolved 2026-12-13T00:00:00Z\n# checksums md5\nkey\turl\tsize\tchecksum\tcase\tslide\trole\tdataset\tstain\tlicence\taction\nimages/a.tif\t{url}\t100\tmd5:00\t{NAME}\t{NAME}\tslide\tnormal\tH&E\tCC0-1.0\tstream\n"
    );
    std::fs::write(
        config.join("catalog-locks/camelyon16@2016.1.lock.tsv"),
        lock,
    )
    .unwrap();
    let start = || {
        let mut h = harness(StartOptions {
            config_dir: Some(config.clone()),
            ..Default::default()
        });
        settle(&mut h);
        h
    };
    let mut h = start();
    run(&mut h, "project.new", json!({ "name": "My study" }));
    run(&mut h, "catalog.slides", json!({ "id": "camelyon16" }));
    run(&mut h, "catalog.open", json!({ "url": url }));
    settle(&mut h);
    assert!(h.query_all_by_label_contains(NAME).next().is_some());
    let code = |h: &Harness<'_, ViewerApp>| {
        h.query_all_by_label_contains("pancreas-he.ome.tif")
            .next()
            .is_some()
    };
    assert!(
        !code(&h),
        "nor the file's name in the title or Slide details"
    );
    let compare = run(&mut h, "compare.state", json!({}));
    assert_eq!(compare["panes"][0]["name"], NAME, "{compare}");
    // On Home, which stays, over the slide.
    run(&mut h, "go.home", json!({}));
    settle(&mut h);
    assert_eq!(run(&mut h, "go.where", json!({}))["place"], "home");
    h.get_by_label(&format!("Continue with {NAME}"));
    assert!(!code(&h), "nor on Home over the slide");
    run(&mut h, "go.viewer", json!({}));
    settle(&mut h);
    // Added to the project it keeps the name.
    run(&mut h, "catalog.add-open", json!({}));
    settle(&mut h);
    let list = run(&mut h, "project.list-slides", json!({}));
    assert_eq!(list["slides"][0]["name"], NAME, "{list}");
    // Issue 1011: and has the case the catalog gives it.
    let case = |h: &mut Harness<'_, ViewerApp>| {
        let slide = run(h, "project.slide", json!({ "slide": NAME }));
        let all = slide["metadata"].as_array().unwrap().clone();
        let case = all.into_iter().find(|kv| kv["key"] == "Case");
        case.unwrap_or_else(|| panic!("{slide}"))["value"].clone()
    };
    assert_eq!(case(&mut h), NAME);
    drop(h);
    // And among the slides opened last, the next time.
    let mut h = start();
    run(&mut h, "go.home", json!({}));
    settle(&mut h);
    assert!(h.query_all_by_label_contains(NAME).next().is_some());
    assert!(!code(&h), "nor on Home");
    // Issue 990: patient data needs a project, and one made for it has the
    // case too. This dataset published no table, so nothing is fetched.
    run(&mut h, "catalog.slides", json!({ "id": "camelyon16" }));
    run(&mut h, "catalog.open", json!({ "url": url }));
    settle(&mut h);
    let state = h.state_mut();
    let asked = state.invoke("clinical.add-published", &json!({}), Source::User);
    asked.unwrap();
    settle(&mut h);
    h.get_by_label_contains(&format!("Patient data is kept in a project, and {NAME} is"));
    h.get_by_label("Make the project").click();
    settle(&mut h);
    let info = run(&mut h, "project.info", json!({}));
    let title = "CAMELYON16: lymph node metastases in breast cancer";
    assert_eq!(info["name"], title, "{info}");
    assert_eq!(case(&mut h), NAME);
}

/// A link from a web page shows a dataset's page and does nothing else. One
/// whose slides can't stream doesn't say that they do (issue 972).
#[test]
fn a_link_shows_a_dataset() {
    use egui_kittest::kittest::Queryable;
    let open = |link: &str| {
        let mut h = harness(StartOptions {
            config_dir: Some(temp_dir("link")),
            target: Some(link.into()),
            ..Default::default()
        });
        settle(&mut h);
        h
    };
    let h = open("patina://catalog/acrobat");
    assert!(
        h.query_by_label_contains("ACROBAT: breast cancer")
            .is_some()
    );
    assert!(
        h.query_by_label_contains("Each slide opens once its file is here")
            .is_some()
    );
    assert!(
        h.query_by_label_contains("These slides don't stream")
            .is_some()
    );
    assert!(h.query_by_label_contains("slides stream until").is_none());
    assert_eq!(h.state().state_json()["notice"], Value::Null);
    assert!(
        h.query_by_label_contains("Keep a copy of all 4,212 slides")
            .is_some()
    );
    // The table's tick boxes have names (issue 975).
    assert!(h.query_by_label("All slides shown").is_some());

    // One that comes only by Aspera says so before anything is downloaded.
    let mut h = open("patina://catalog/sln-breast");
    for _ in 0..400 {
        if h.query_by_label_contains("Looking for the program")
            .is_none()
        {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
        h.step();
    }
    // Issue 1034: nor does it say that its slides stream, and a greyed Open
    // says why.
    assert!(h.query_by_label_contains("Slides stream from").is_none());
    assert!(h.query_by_label_contains("slides stream until").is_none());
    let open_row = h.query_all_by_label("Open").next().unwrap().rect().center();
    h.event(egui::Event::PointerMoved(open_row));
    h.run_steps(8);
    assert!(
        h.query_by_label_contains("This file does not stream")
            .is_some()
    );
    let ready =
        patina_catalog::aspera_setup::has() == patina_catalog::aspera_setup::Has::Everything;
    assert_eq!(
        h.query_by_label("This dataset needs IBM Aspera").is_none(),
        ready
    );
    if let Some(out) = std::env::var_os("PATINA_SCREENSHOT_DIR") {
        let image = h.render().unwrap();
        image
            .save(std::path::Path::new(&out).join("aspera.png"))
            .unwrap();
    }

    for (link, says) in [
        ("patina://catalog/not-here", "doesn't list the dataset"),
        ("patina://open?path=/etc/hosts", "doesn't know that link"),
    ] {
        let h = open(link);
        assert!(h.query_by_label_contains(says).is_some(), "{link}");
    }
}

/// Issues 1074 & 1075: adding a catalog slide to the slide library puts it in a
/// project named after the dataset (not after the slide's label), offers an
/// Open button to go straight there, and keeps "Slide library on this computer"
/// selected even after another project is opened.
#[test]
fn catalog_library_add_names_project_and_keeps_choice() {
    use egui_kittest::kittest::Queryable;
    let config = temp_dir("lib-target-1074-1075");
    std::fs::create_dir_all(config.join("catalog-locks")).unwrap();
    std::fs::write(
        config.join("catalog-locks/camelyon16@2016.1.lock.tsv"),
        "# patina-lock 1\n# catalog camelyon16 2016.1\n# source s3://camelyon-dataset/CAMELYON16/\n# resolved 2026-12-13T00:00:00Z\n# checksums md5\nkey\turl\tsize\tchecksum\tcase\tslide\trole\tdataset\tstain\tlicence\taction\nimages/tumor_005.tif\ts3://camelyon-dataset/CAMELYON16/images/tumor_005.tif\t1255854916\tmd5:00\ttumor_005\ttumor_005\tslide\ttumor\tH&E\tCC0-1.0\tstream\nimages/normal_001.tif\ts3://camelyon-dataset/CAMELYON16/images/normal_001.tif\t1255854916\tmd5:01\tnormal_001\tnormal_001\tslide\tnormal\tH&E\tCC0-1.0\tstream\n",
    )
    .unwrap();
    let mut h = harness(StartOptions {
        config_dir: Some(config.clone()),
        ..Default::default()
    });
    settle(&mut h);

    let add_to = |h: &Harness<'_, ViewerApp>| {
        h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Add to")
            .value()
            .unwrap_or_default()
    };

    // Open CAMELYON16 in the Data catalog with no project open.
    run(&mut h, "catalog.browse", json!({"id": "camelyon16"}));
    h.run_steps(6);
    assert_eq!(
        add_to(&h),
        "Slide library on this computer",
        "Add to should start on the slide library"
    );

    // Add the slides to the slide library; outcome names the dataset project
    // and offers an Open button.
    h.get_by_label("Add 2 slides").click();
    h.run_steps(8);
    let title = "CAMELYON16: lymph node metastases in breast cancer";
    assert!(
        h.query_by_label_contains(&format!(
            "Added 2 slides to {title} (in your slide library)"
        ))
        .is_some(),
        "outcome should name the dataset project in the slide library"
    );
    let open_label = format!("Open {title}");
    assert!(
        h.query_by_label(&open_label).is_some(),
        "outcome should offer an Open button for the library project"
    );
    if let Some(out) = std::env::var_os("PATINA_SCREENSHOT_DIR") {
        h.render()
            .unwrap()
            .save(std::path::Path::new(&out).join("catalog-library-outcome.png"))
            .unwrap();
    }

    // Clicking Open leads straight to the CAMELYON16 project with Tumor/Normal datasets.
    h.get_by_label(&open_label).click();
    settle(&mut h);
    let info = run(&mut h, "project.info", json!({}));
    assert_eq!(info["name"], title, "{info}");
    let slides = run(&mut h, "project.list-slides", json!({}));
    assert_eq!(slides["slides"].as_array().unwrap().len(), 2, "{slides}");
    let datasets: Vec<&str> = info["datasets"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|d| d["name"].as_str())
        .collect();
    assert!(datasets.contains(&"Tumor"), "{info}");
    assert!(datasets.contains(&"Normal"), "{info}");

    // Home lists the dataset project and never a stray project called "Tumor".
    let projects = run(&mut h, "project.recent", json!({}));
    let names: Vec<&str> = projects
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|p| p["name"].as_str())
        .collect();
    assert!(names.contains(&title), "library projects: {names:?}");
    assert!(!names.contains(&"Tumor"), "stray Tumor project: {names:?}");

    // Issue 1074: open another project and return to the Data catalog;
    // "Slide library on this computer" stays selected, and both targets are
    // available in the Add to dropdown.
    run(&mut h, "project.new", json!({"name": "Separate study"}));
    settle(&mut h);
    run(&mut h, "catalog.browse", json!({"id": "camelyon16"}));
    h.run_steps(6);
    assert_eq!(
        add_to(&h),
        "Slide library on this computer",
        "opening another project must not switch Add to away from the slide library"
    );
    h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Add to")
        .click();
    h.run_steps(4);
    assert!(
        h.query_by_label("Open project: Separate study (This computer)")
            .is_some(),
        "the open project should be its own choice beside the slide library"
    );
    if let Some(out) = std::env::var_os("PATINA_SCREENSHOT_DIR") {
        h.render()
            .unwrap()
            .save(std::path::Path::new(&out).join("catalog-add-to-choices.png"))
            .unwrap();
    }
    // Pick the slide library choice to close the popup, then click Add:
    // slides stay out of "Separate study".
    h.query_all_by_label("Slide library on this computer")
        .last()
        .expect("Slide library choice in popup")
        .click();
    h.run_steps(3);
    h.get_by_label("Add 2 slides").click();
    h.run_steps(8);
    let separate = run(&mut h, "project.list-slides", json!({}));
    assert_eq!(
        separate["slides"].as_array().unwrap().len(),
        0,
        "adding to the slide library must not touch the open project: {separate}"
    );

    // #1130: with the open project chosen and then closed, Add to goes back
    // to the library and says so, until something is chosen there.
    let gone = "Separate study is no longer open, so Add to went back";
    h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Add to")
        .click();
    h.run_steps(4);
    h.get_by_label("Open project: Separate study (This computer)")
        .click();
    h.run_steps(4);
    assert!(h.query_by_label_contains(gone).is_none());
    run(&mut h, "project.close", json!({}));
    settle(&mut h);
    run(&mut h, "catalog.browse", json!({"id": "camelyon16"}));
    h.run_steps(6);
    assert_eq!(add_to(&h), "Slide library on this computer");
    assert!(h.query_by_label_contains(gone).is_some());
    if let Some(out) = std::env::var_os("PATINA_SCREENSHOT_DIR") {
        h.render()
            .unwrap()
            .save(std::path::Path::new(&out).join("catalog-target-gone.png"))
            .unwrap();
    }
    // Open again, it is the choice again.
    run(&mut h, "project.open", json!({"path": "Separate study"}));
    settle(&mut h);
    run(&mut h, "catalog.browse", json!({"id": "camelyon16"}));
    h.run_steps(6);
    assert_eq!(add_to(&h), "Open project: Separate study (This computer)");
    assert!(h.query_by_label_contains(gone).is_none());
    // The library chosen by hand: nothing to explain.
    run(&mut h, "project.close", json!({}));
    settle(&mut h);
    run(&mut h, "catalog.browse", json!({"id": "camelyon16"}));
    h.run_steps(6);
    assert!(h.query_by_label_contains(gone).is_some());
    h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Add to")
        .click();
    h.run_steps(4);
    h.query_all_by_label("Slide library on this computer")
        .last()
        .expect("Slide library choice in popup")
        .click();
    h.run_steps(4);
    assert!(h.query_by_label_contains(gone).is_none());
}
