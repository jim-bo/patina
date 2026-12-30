//! Figure mode, end to end: a person frames views of an H&E slide file
//! and of the multiplex demo, adds them as panels, draws a rectangle and
//! makes it an inset, checks the figure, and exports it as PNG, TIFF and
//! SVG. The files are opened again and checked pixel by pixel: size at
//! the journal width and dpi, the tissue, the scale bar, the inset box on
//! the overview, and the sidecar with the legend. Then the window, clicked
//! through. See `docs/figures.md`.

use crate::common;

use std::io::Cursor;
use std::path::Path;

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use patina_app::{AutomationCmd as Cmd, Source, StartOptions, ViewerApp};
use patina_phi::synth::{Page, Tag, aperio_description, write_tiff};
use serde_json::{Value, json};

fn harness(options: StartOptions) -> Harness<'static, ViewerApp> {
    Harness::builder()
        .with_size(egui::vec2(1400.0, 1000.0))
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

fn fails(h: &mut Harness<'_, ViewerApp>, id: &str, args: Value) -> String {
    h.state_mut()
        .invoke(id, &args, Source::Agent)
        .expect_err(&format!("{id} should fail"))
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

/// Pink tissue (235, 170, 200) with a dark purple 400 px square at
/// (1200, 1200): 4096 x 4096 pixels of 0.5 µm.
const PINK: [u8; 3] = [235, 170, 200];
const PURPLE: [u8; 3] = [70, 40, 130];

fn he_slide(path: &Path) {
    let n = 4096u32;
    let mut rgb = Vec::with_capacity((n * n * 3) as usize);
    for y in 0..n {
        for x in 0..n {
            let p = if (1200..1600).contains(&x) && (1200..1600).contains(&y) {
                PURPLE
            } else {
                PINK
            };
            rgb.extend_from_slice(&p);
        }
    }
    let desc = aperio_description(&[("AppMag", "20"), ("MPP", "0.5")]);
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

/// The PNG's RGB pixels, size and dpi.
fn read_png(path: &Path) -> (u32, u32, Vec<u8>, f64) {
    let bytes = std::fs::read(path).unwrap();
    let mut r = png::Decoder::new(Cursor::new(bytes)).read_info().unwrap();
    let dims = r.info().pixel_dims.unwrap();
    let dpi = f64::from(dims.xppu) * 0.0254;
    let mut buf = vec![0; r.output_buffer_size().unwrap()];
    let info = r.next_frame(&mut buf).unwrap();
    assert_eq!(info.color_type, png::ColorType::Rgb);
    (
        info.width,
        info.height,
        buf[..info.buffer_size()].to_vec(),
        dpi,
    )
}

fn px(rgb: &[u8], w: u32, x: u32, y: u32) -> [u8; 3] {
    let i = ((y * w + x) * 3) as usize;
    [rgb[i], rgb[i + 1], rgb[i + 2]]
}

fn near(a: [u8; 3], b: [u8; 3], tol: i32) -> bool {
    a.iter()
        .zip(b)
        .all(|(x, y)| (i32::from(*x) - i32::from(y)).abs() <= tol)
}

#[test]
fn a_person_builds_and_exports_a_figure() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("colon.svs");
    he_slide(&file);
    let options = StartOptions {
        config_dir: Some(dir.path().join("config")),
        ..Default::default()
    };
    let mut h = harness(options);
    settle(&mut h);

    // Nothing to add with no slide open.
    fails(&mut h, "figure.add", json!({}));

    h.state_mut()
        .automate(Cmd::Open(file.to_str().unwrap().to_owned()));
    settle(&mut h);
    run(
        &mut h,
        "figure.new",
        json!({ "name": "Figure 1", "preset": "double", "columns": 2 }),
    );

    // Panel a: a 3000 px overview with the purple square in it.
    let a = run(
        &mut h,
        "figure.add",
        json!({ "region": [400, 400, 3000, 3000], "caption": "H&E, colon" }),
    );
    assert_eq!(a["panels"][0]["letter"], "a");
    assert_eq!(a["panels"][0]["kind"], "brightfield");

    // A person draws a rectangle round the square and makes it an inset.
    let r = run(
        &mut h,
        "objects.add",
        json!({ "rectangle": [800, 800, 1200, 1200] }),
    );
    run(&mut h, "objects.select", json!({ "ids": [r["id"]] }));
    let b = run(
        &mut h,
        "figure.inset",
        json!({ "color": "yellow", "caption": "Dense focus" }),
    );
    assert_eq!(b["panels"][1]["inset_of"], "p1");
    assert_eq!(
        b["panels"][1]["region"],
        json!([800.0, 800.0, 1200.0, 1200.0])
    );
    assert!(
        b["legend"]
            .as_str()
            .unwrap()
            .contains("(b) Dense focus, magnified from the yellow box in (a)."),
        "{}",
        b["legend"]
    );
    // Both panels share a row and one height.
    let pa = &b["panels"][0]["placed_mm"];
    let pb = &b["panels"][1]["placed_mm"];
    assert_eq!(pa[3], pb[3]);
    assert!(
        (b["height_mm"].as_f64().unwrap() - 90.5).abs() < 0.01,
        "{}",
        b["height_mm"]
    );

    // An arrow on the inset at the square's corner.
    run(
        &mut h,
        "figure.mark",
        json!({ "panel": "b", "arrow": [1150, 1150, 1200, 1200] }),
    );

    // Checks: notes only, nothing a journal would bounce.
    let c = run(&mut h, "figure.check", json!({}));
    let issues = c["issues"].as_array().unwrap();
    assert!(issues.iter().all(|i| i["level"] == "info"), "{issues:?}");

    // PNG at 300 dpi: 183 mm is 2161 px.
    let out = dir.path().join("out");
    let e = run(
        &mut h,
        "figure.export",
        json!({ "path": out.join("figure-1.png") }),
    );
    let (w, ht, rgb, dpi) = read_png(&out.join("figure-1.png"));
    assert_eq!(w, 2161);
    assert_eq!(
        (w, ht),
        (
            e["width_px"].as_u64().unwrap() as u32,
            e["height_px"].as_u64().unwrap() as u32
        )
    );
    assert!((dpi - 300.0).abs() < 0.1, "{dpi}");

    // Panel a: tissue in the middle of the pink, purple where the square is.
    let rect = |i: usize| -> [u32; 4] {
        let r = &e["panels"][i]["rect"];
        [0, 1, 2, 3].map(|k| r[k].as_u64().unwrap() as u32)
    };
    let [ax, ay, aw, ahh] = rect(0);
    let at = |x: f64, y: f64| -> (u32, u32) {
        // Level-0 position to figure pixel in panel a.
        (
            ax + ((x - 400.0) / 3000.0 * f64::from(aw)) as u32,
            ay + ((y - 400.0) / 3000.0 * f64::from(ahh)) as u32,
        )
    };
    let (x, y) = at(3000.0, 2600.0);
    assert!(near(px(&rgb, w, x, y), PINK, 2), "{:?}", px(&rgb, w, x, y));
    let (x, y) = at(1400.0, 1400.0);
    assert!(
        near(px(&rgb, w, x, y), PURPLE, 2),
        "{:?}",
        px(&rgb, w, x, y)
    );
    // The yellow inset box on panel a, along its left edge (x = 800).
    let (x0, ym) = at(800.0, 1400.0);
    let edge = (x0.saturating_sub(1)..=x0 + 4).map(|x| px(&rgb, w, x, ym));
    assert!(
        edge.clone().any(|c| near(c, [255, 221, 0], 30)),
        "no yellow box edge near x={x0}: {:?}",
        edge.collect::<Vec<_>>()
    );
    // Panel b is the square magnified: purple in the middle, framed yellow.
    let [bx, by, bw, bh] = rect(1);
    assert!(near(px(&rgb, w, bx + bw / 2, by + bh / 2), PURPLE, 2));
    assert!(near(px(&rgb, w, bx + bw / 2, by + 1), [255, 221, 0], 30));
    // 3000 px of 0.5 µm is 1500 µm across panel a: a 200 µm bar.
    assert_eq!(e["panels"][0]["scale_bar_um"], 200.0);
    assert_eq!(e["panels"][1]["scale_bar_um"], 100.0);
    // The bar is black on light tissue, near the bottom right of panel a.
    let dark = (ax + aw * 3 / 4..ax + aw)
        .flat_map(|x| (ay + ahh * 7 / 8..ay + ahh).map(move |y| (x, y)))
        .filter(|&(x, y)| px(&rgb, w, x, y) == [0, 0, 0])
        .count();
    assert!(dark > 200, "no scale bar: {dark} black pixels");
    // Panel a is downsampled (3000 px into ~1080), never enlarged.
    assert!(e["panels"][0]["downsample"].as_f64().unwrap() > 2.0);

    // The sidecar has the figure, the legend and the methods.
    let side: Value =
        serde_json::from_str(&std::fs::read_to_string(out.join("figure-1.png.json")).unwrap())
            .unwrap();
    assert_eq!(side["figure"]["panels"].as_array().unwrap().len(), 2);
    let legend = side["legend"].as_str().unwrap();
    assert!(
        legend.starts_with("Figure 1. (a) H&E, colon. Scale bar, 200 µm."),
        "{legend}"
    );
    assert!(side["methods"].as_str().unwrap().contains("colon.svs"));
    assert!(
        side["methods"]
            .as_str()
            .unwrap()
            .contains("colours as scanned, unadjusted")
    );

    // TIFF and SVG of the same figure.
    run(
        &mut h,
        "figure.export",
        json!({ "path": out.join("figure-1.tif") }),
    );
    let mut dec =
        tiff::decoder::Decoder::new(std::fs::File::open(out.join("figure-1.tif")).unwrap())
            .unwrap();
    assert_eq!(dec.dimensions().unwrap(), (w, ht));
    run(
        &mut h,
        "figure.export",
        json!({ "path": out.join("figure-1.svg") }),
    );
    let svg = std::fs::read_to_string(out.join("figure-1.svg")).unwrap();
    assert!(svg.contains(r#"width="183.00mm""#));
    assert_eq!(svg.matches("<image ").count(), 2);
    assert!(svg.contains(">200 µm</text>") && svg.contains(">b</text>"));

    // Too small a region for the panel: flagged as enlarged.
    run(
        &mut h,
        "figure.add",
        json!({ "region": [1300, 1300, 100, 100] }),
    );
    let e = run(
        &mut h,
        "figure.export",
        json!({ "path": out.join("small.png") }),
    );
    let up: Vec<&Value> = e["issues"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|i| i["code"] == "upsampled")
        .collect();
    assert_eq!(up.len(), 1, "{}", e["issues"]);
    assert_eq!(up[0]["panel"], "c");
    run(&mut h, "figure.remove", json!({ "panel": "c" }));

    // The figure was kept, and comes back from the list and the sidecar.
    let l = run(&mut h, "figure.list", json!({}));
    assert_eq!(l["figures"][0]["name"], "Figure 1");
    run(&mut h, "figure.new", json!({ "name": "Scratch" }));
    let back = run(
        &mut h,
        "figure.open",
        json!({ "path": out.join("figure-1.png.json") }),
    );
    assert_eq!(back["panels"].as_array().unwrap().len(), 2);
    assert_eq!(back["name"], "Figure 1");
}

/// Issue 439: a figure started under a kept one's name replaced it.
#[test]
fn a_new_figure_leaves_the_kept_ones() {
    let dir = tempfile::tempdir().unwrap();
    let options = StartOptions {
        config_dir: Some(dir.path().join("config")),
        ..Default::default()
    };
    let start = || {
        let mut h = harness(options.clone());
        settle(&mut h);
        h.state_mut().automate(Cmd::Demo);
        settle(&mut h);
        h
    };
    let panels = |h: &mut Harness<'_, ViewerApp>, name: &str| {
        let f = run(h, "figure.open", json!({ "name": name }));
        f["panels"].as_array().unwrap().len()
    };
    let region = json!({ "region": [400, 400, 3000, 3000] });
    let mut h = start();
    run(&mut h, "figure.new", json!({}));
    run(&mut h, "figure.add", region.clone());
    let second = run(&mut h, "figure.new", json!({}));
    assert_eq!(second["name"], "Figure 2");
    // Nothing is lost with an empty one, so its name is used again.
    let again = run(&mut h, "figure.new", json!({}));
    assert_eq!(again["name"], "Figure 2");
    let named = run(&mut h, "figure.new", json!({ "name": "Figure 1" }));
    assert_eq!(named["name"], "Figure 2");
    // Nor can one be renamed over another.
    let e = h
        .state_mut()
        .invoke("figure.set", &json!({"name": "Figure 1"}), Source::Agent)
        .unwrap_err();
    assert!(e.contains("Another figure is kept as Figure 1"), "{e}");
    assert_eq!(panels(&mut h, "Figure 1"), 1);

    // An export's own copy, older than the kept figure.
    let out = dir.path().join("old.png");
    run(&mut h, "figure.export", json!({ "path": out }));
    run(&mut h, "figure.add", region.clone());
    let old = json!({ "path": dir.path().join("old.png.json") });
    assert_eq!(run(&mut h, "figure.open", old)["name"], "Figure 2");
    assert_eq!(panels(&mut h, "Figure 1"), 2);

    // The next time Patina starts, the first panel starts a figure.
    drop(h);
    let mut h = start();
    let f = run(&mut h, "figure.add", region);
    assert_eq!(f["name"], "Figure 3");
    assert_eq!(panels(&mut h, "Figure 1"), 2);
}

#[test]
fn multiplex_panels_get_a_colour_key_and_colour_checks() {
    let dir = tempfile::tempdir().unwrap();
    let options = StartOptions {
        config_dir: Some(dir.path().join("config")),
        ..Default::default()
    };
    let mut h = harness(options);
    settle(&mut h);
    h.state_mut().automate(Cmd::DemoMultiplex);
    settle(&mut h);
    run(
        &mut h,
        "figure.new",
        json!({ "name": "mIF", "preset": "single", "columns": 1 }),
    );
    let f = run(
        &mut h,
        "figure.add",
        json!({ "region": [20000, 20000, 4000, 3000], "caption": "Multiplex immunofluorescence", "group": "cd8" }),
    );
    let ch: Vec<String> = f["panels"][0]["channels"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c.as_str().unwrap().to_owned())
        .collect();
    assert!(ch.contains(&"DAPI".to_owned()), "{ch:?}");
    // Every visible channel named, with its colour, in the legend.
    let legend = f["legend"].as_str().unwrap();
    assert!(legend.contains("DAPI ("), "{legend}");

    // Set two channels to red and green: the colour-blindness check says so.
    h.state_mut().automate(Cmd::ChannelColor(1, [255, 0, 0]));
    h.state_mut().automate(Cmd::ChannelColor(2, [0, 255, 0]));
    settle(&mut h);
    run(
        &mut h,
        "figure.panel",
        json!({ "panel": "a", "from_view": true, "region": [20000, 20000, 4000, 3000] }),
    );
    let c = run(&mut h, "figure.check", json!({}));
    assert!(
        c["issues"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["code"] == "red-green"),
        "{c}"
    );

    // A second panel of the group with a different window: flagged.
    h.state_mut().automate(Cmd::ChannelRange(0, 0.0, 1000.0));
    settle(&mut h);
    run(
        &mut h,
        "figure.add",
        json!({ "region": [26000, 20000, 4000, 3000], "group": "cd8" }),
    );
    let c = run(&mut h, "figure.check", json!({}));
    assert!(
        c["issues"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["code"] == "group-display"),
        "{c}"
    );

    // Exported as a deuteranope sees it: red and green come out alike.
    let out = dir.path().join("mif-deutan.png");
    run(
        &mut h,
        "figure.export",
        json!({ "path": out, "simulate": "deuteranopia", "dpi": 150 }),
    );
    let (w, _, rgb, dpi) = read_png(&out);
    assert_eq!(w, 526, "89 mm at 150 dpi");
    assert!((dpi - 150.0).abs() < 0.1);
    // SVG previews of simulated colour vision are refused.
    assert!(
        fails(
            &mut h,
            "figure.export",
            json!({ "path": dir.path().join("x.svg"), "simulate": "deuteranopia" })
        )
        .contains("PNG or TIFF")
    );
    assert!(!rgb.is_empty());

    // The render command returns a PNG for agents to look at.
    let r = run(&mut h, "figure.render", json!({ "dpi": 72 }));
    assert!(r["png_base64"].as_str().unwrap().len() > 100);
}

#[test]
fn the_figure_window_is_clicked_through() {
    let dir = tempfile::tempdir().unwrap();
    let options = StartOptions {
        config_dir: Some(dir.path().join("config")),
        ..Default::default()
    };
    let mut h = harness(options);
    settle(&mut h);
    h.state_mut().automate(Cmd::Demo);
    settle(&mut h);

    // View > Figure mode… opens the window with an empty figure.
    h.get_by_label("View").click();
    h.run_steps(2);
    h.get_by_label("Figure mode…").click();
    settle(&mut h);
    assert!(h.query_by_label("Add current view").is_some());
    assert!(
        h.query_by_label_contains("frame what you want to show")
            .is_some()
    );

    // Add the view twice: two panels, a preview, and their captions to fill.
    h.get_by_label("Add current view").click();
    settle(&mut h);
    run(&mut h, "view.zoom-in", json!({}));
    settle(&mut h);
    h.get_by_label("Add current view").click();
    settle(&mut h);
    assert!(h.query_by_label("Figure preview").is_some(), "no preview");
    let s = run(&mut h, "figure.show", json!({}));
    assert_eq!(s["panels"].as_array().unwrap().len(), 2);
    assert!(h.query_by_label("(b)").is_some());
    // No captions yet: the checks say so.
    assert_eq!(h.query_all_by_label_contains("No caption").count(), 2);
    shot(&mut h, "figure-mode.png");

    // Move b first, then remove it.
    h.get_all_by_label("Earlier").nth(1).unwrap().click();
    settle(&mut h);
    let s = run(&mut h, "figure.show", json!({}));
    assert_eq!(s["panels"][0]["id"], "p2");
    h.get_all_by_label("Remove").next().unwrap().click();
    settle(&mut h);
    let s = run(&mut h, "figure.show", json!({}));
    assert_eq!(s["panels"].as_array().unwrap().len(), 1);
    assert_eq!(s["panels"][0]["id"], "p1");

    // Closing the window keeps the figure.
    run(&mut h, "figure.mode", json!({ "close": true }));
    settle(&mut h);
    assert!(h.query_by_label("Add current view").is_none());
    assert_eq!(
        run(&mut h, "figure.show", json!({}))["panels"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

/// A slide that may show who the patient is is named by the figure's checks,
/// on screen and in the file beside the export, until it is signed off.
#[test]
fn a_figure_names_a_slide_flagged_for_phi() {
    let dir = tempfile::tempdir().unwrap();
    let options = StartOptions {
        config_dir: Some(dir.path().join("config")),
        ..Default::default()
    };
    let mut h = harness(options);
    settle(&mut h);
    run(&mut h, "project.new", json!({ "name": "Paper" }));
    run(
        &mut h,
        "project.add-slides",
        json!({ "paths": ["patina:demo"] }),
    );
    let tag = |h: &mut Harness<'_, ViewerApp>, source: &str, pairs: Value| {
        run(
            h,
            "project.set-metadata",
            json!({ "slides": ["Demo slide"], "source": source, "pairs": pairs }),
        );
    };
    tag(&mut h, "phi", json!({ "PHI check": "flagged" }));
    run(
        &mut h,
        "project.open-slide",
        json!({ "slide": "Demo slide" }),
    );
    settle(&mut h);
    run(&mut h, "figure.new", json!({ "name": "Figure 1" }));
    let region = json!([1000, 1000, 2000, 2000]);
    run(&mut h, "figure.add", json!({ "region": region }));
    let phi = |v: &Value| -> Vec<(String, String)> {
        let all = v["issues"].as_array().unwrap().iter();
        let text = |x: &Value| x.as_str().unwrap_or_default().to_owned();
        all.map(|i| (text(&i["code"]), text(&i["level"])))
            .filter(|(code, _)| code.contains("phi"))
            .collect()
    };
    let flagged = [("phi-flagged".to_owned(), "warning".to_owned())];
    let check = run(&mut h, "figure.check", json!({}));
    assert_eq!(phi(&check), flagged, "{check}");

    run(&mut h, "figure.mode", json!({}));
    h.run_steps(4);
    assert!(
        h.query_by_label_contains("The PHI check flagged this slide")
            .is_some()
    );
    shot(&mut h, "figure-phi.png");

    let out = dir.path().join("figure.png");
    run(&mut h, "figure.export", json!({ "path": out }));
    let side = std::fs::read(dir.path().join("figure.png.json")).unwrap();
    let side: Value = serde_json::from_slice(&side).unwrap();
    assert_eq!(phi(&side), flagged);

    tag(
        &mut h,
        "review",
        json!({ "review.outcome": "contains_phi" }),
    );
    let check = run(&mut h, "figure.check", json!({}));
    assert_eq!(phi(&check), [("contains-phi".into(), "error".into())]);
    tag(
        &mut h,
        "review",
        json!({ "review.outcome": "deidentified" }),
    );
    let check = run(&mut h, "figure.check", json!({}));
    assert_eq!(phi(&check), [], "{check}");
}
