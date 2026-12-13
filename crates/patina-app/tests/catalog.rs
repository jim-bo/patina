//! Public datasets in the app: the `catalog.*` commands and the File >
//! Public datasets window.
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
    assert_eq!(ids, ["camelyon16", "orion-crc", "our-bucket"], "{list}");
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

    // The window opens and draws.
    run(&mut h, "catalog.browse", json!({}));
    h.run_steps(3);
    let _ = h.render();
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
