//! The whole detection pipeline (tiling, ONNX through tract, StarDist
//! post-processing, seams, cell expansion, measurements) on a synthetic
//! image with a tiny fixed-weight model, so it runs in CI without the real
//! weights. `scripts/make-test-model.py` writes the model.

use std::path::Path;

use patina_analysis::memory::MemorySource;
use patina_analysis::threshold::ThresholdDetector;
use patina_analysis::{ModelCard, StarDistDetector};
use patina_core::analysis::CANCELLED;
use patina_core::detection::ring_centroid;
use patina_core::{Detections, Detector, DetectorOutput, Progress, Region, Share, TileSource};
use serde_json::json;

fn card() -> ModelCard {
    ModelCard::read(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tiny-stardist.json"),
    )
    .unwrap()
}

/// Disks of radius 6 on a dark field, brightest in the middle so the
/// model's peak sits on the centre; every third is CD8-positive.
fn slide() -> (MemorySource, Vec<[f64; 2]>) {
    let (w, h) = (600usize, 500usize);
    let mut dapi = vec![0.0f32; w * h];
    let mut cd8 = vec![1.0f32; w * h];
    let mut centres = Vec::new();
    let mut k = 0;
    // Spacing 37 puts disks on and near the 96-pixel tile seams.
    for cy in (20..h - 20).step_by(37) {
        for cx in (20..w - 20).step_by(37) {
            centres.push([cx as f64, cy as f64]);
            for y in cy - 7..=cy + 7 {
                for x in cx - 7..=cx + 7 {
                    let d2 = (x as f64 - cx as f64).powi(2) + (y as f64 - cy as f64).powi(2);
                    if d2 <= 36.0 {
                        dapi[y * w + x] = 100.0 * (1.0 - d2.sqrt() as f32 / 8.0);
                        if k % 3 == 0 {
                            cd8[y * w + x] = 50.0;
                        }
                    }
                }
            }
            k += 1;
        }
    }
    let src = MemorySource::channels(
        w as u32,
        h as u32,
        vec![("CD8".into(), cd8), ("DAPI".into(), dapi)],
        Some(1.0),
    );
    (src, centres)
}

#[test]
fn finds_every_disk_once_across_tile_seams() {
    let (src, centres) = slide();
    let det = StarDistDetector::new(card());
    det.available().unwrap();
    let progress = Progress::new();
    let region = Region::rect(0.0, 0.0, 600.0, 500.0);
    let out = det
        .detect(&src, &region, &json!({ "threads": 3 }), &progress)
        .unwrap();
    assert_eq!(out.rows.len(), centres.len(), "one object per disk");
    let (done, total) = progress.counts();
    assert_eq!(done, total);
    assert!(total > 20, "small tiles: many seams ({total} tiles)");
    // Every disk found near its centre (pixel centres are at +0.5).
    for c in &centres {
        let near = out.rows.iter().any(|(d, _)| {
            let m = ring_centroid(&d.nucleus);
            (m[0] - c[0] - 0.5).abs() < 2.0 && (m[1] - c[1] - 0.5).abs() < 2.0
        });
        assert!(near, "no object at {c:?}");
    }
    // DAPI picked by name, cells grown 5 µm, measurements named as QuPath.
    assert_eq!(out.run["channel"], "DAPI");
    let col = |n: &str| {
        out.columns
            .iter()
            .position(|c| c == n)
            .unwrap_or_else(|| panic!("{n}"))
    };
    let area = col("Nucleus: Area µm^2");
    let cell_area = col("Cell: Area µm^2");
    let cd8 = col("Nucleus: CD8 mean");
    let cyto = col("Cytoplasm: DAPI mean");
    col("Nucleus/Cell area ratio");
    col("Cell: CD8 max");
    for (d, v) in &out.rows {
        assert!(d.is_cell());
        assert!((v[area] - 113.0).abs() < 15.0, "nucleus area {}", v[area]);
        assert!(v[cell_area] > v[area] * 2.0);
        assert!(v[cyto] < 30.0, "cytoplasm is mostly dark");
    }
    let positive = out.rows.iter().filter(|(_, v)| v[cd8] > 25.0).count();
    assert_eq!(positive, centres.len().div_ceil(3));
}

#[test]
fn keeps_only_objects_inside_the_outline() {
    let (src, centres) = slide();
    let det = StarDistDetector::new(card());
    // A triangle over the top-left half.
    let region = Region {
        bounds: [0.0, 0.0, 600.0, 500.0],
        rings: vec![vec![[0.0, 0.0], [600.0, 0.0], [0.0, 500.0]]],
        parent: Some("ann-1".into()),
    };
    let out = det
        .detect(
            &src,
            &region,
            &json!({ "cell_expansion_um": 0, "measure": false }),
            &Progress::new(),
        )
        .unwrap();
    let inside = centres
        .iter()
        .filter(|c| c[0] / 600.0 + c[1] / 500.0 < 1.0)
        .count();
    assert!(
        out.rows.len().abs_diff(inside) <= 2,
        "{} vs {inside}",
        out.rows.len()
    );
    assert!(out.rows.iter().all(|(d, v)| !d.is_cell() && v.len() == 1));
    assert!(
        out.rows
            .iter()
            .all(|(d, _)| d.parent.as_deref() == Some("ann-1"))
    );
}

#[test]
fn stops_when_cancelled_and_checks_the_slide() {
    let (src, _) = slide();
    let det = StarDistDetector::new(card());
    let p = Progress::new();
    p.cancel();
    let e = det
        .detect(&src, &Region::rect(0.0, 0.0, 600.0, 500.0), &json!({}), &p)
        .unwrap_err();
    assert_eq!(e, CANCELLED);
    assert!(det.params(&src, &json!({ "channel": "Ki67" })).is_err());
    assert!(det.params(&src, &json!({ "channel": 5 })).is_err());
    assert_eq!(
        det.params(&src, &json!({ "channel": 0 })).unwrap().channel,
        Some(0)
    );
    // An RGB model refuses a multichannel slide.
    let mut c = card();
    c.input = patina_analysis::model::InputKind::Rgb;
    assert!(StarDistDetector::new(c).params(&src, &json!({})).is_err());
}

/// The real StarDist models, when `PATINA_TEST_MODELS` names the folder
/// Analyze > Download models (or the `fetch_models` example) filled.
/// Skipped otherwise.
#[test]
fn real_models_load_when_present() {
    let Some(dir) = std::env::var_os("PATINA_TEST_MODELS") else {
        eprintln!("PATINA_TEST_MODELS not set; skipping");
        return;
    };
    let models = patina_analysis::find_models(&[dir.into()]);
    assert!(models.iter().any(|m| m.name == "stardist-he"));
    let fluo = models.iter().find(|m| m.name == "stardist-fluo").unwrap();
    let (src, centres) = slide();
    let out = StarDistDetector::new(fluo.clone())
        .detect(
            &src,
            &Region::rect(0.0, 0.0, 600.0, 500.0),
            &json!({}),
            &Progress::new(),
        )
        .unwrap();
    // A real nucleus model finds most of the synthetic nuclei.
    assert!(
        out.rows.len() * 10 >= centres.len() * 8,
        "{} of {}",
        out.rows.len(),
        centres.len()
    );
}

/// N48: a fluorescence model asked to run on an RGB slide is refused
/// before any job starts, by `fits` on the slide's channels.
#[test]
fn a_model_says_up_front_which_slides_it_reads() {
    let det = StarDistDetector::new(card());
    let (src, _) = slide();
    assert!(
        det.fits(&patina_core::TileSource::info(&src).channels)
            .is_ok()
    );
    let e = det.fits(&patina_core::Channels::Rgb).unwrap_err();
    assert!(e.contains("this slide is RGB"), "{e}");
}

/// Several machines each do a share of a slide; together they find what one
/// does.
#[test]
fn shares_joined_are_the_whole() {
    let (src, _) = slide();
    let region = Region::rect(0.0, 0.0, 600.0, 500.0);
    let params = json!({ "skip_empty": true, "threads": 2 });
    joined_are_the_whole(&StarDistDetector::new(card()), &src, &region, &params);
    let src = patina_core::SyntheticSource::multiplex(5000, 3000, 256, 2);
    let region = Region::rect(100.0, 0.0, 5000.0, 3000.0);
    for params in [json!({}), json!({ "compact": true, "skip_empty": true })] {
        joined_are_the_whole(&ThresholdDetector, &src, &region, &params);
    }
}

fn joined_are_the_whole(
    det: &dyn Detector,
    src: &dyn TileSource,
    region: &Region,
    params: &serde_json::Value,
) {
    let progress = Progress::new();
    let whole = det.detect(src, region, params, &progress).unwrap();
    assert!(!whole.rows.is_empty());
    let plan = det.plan(src, region, params).unwrap().unwrap();
    assert_eq!(progress.counts().1, plan.tiles);

    let of = 5;
    // As they come back from other machines.
    let sent = |out: DetectorOutput| {
        let mut d = Detections::new();
        d.append(&out.columns, out.rows);
        let d = Detections::decode(&d.encode()).unwrap();
        let rows = (0..d.len()).map(|i| (d.get(i).unwrap().clone(), d.row(i).to_vec()));
        DetectorOutput {
            columns: out.columns,
            rows: rows.collect(),
            run: out.run,
        }
    };
    let share = |part| {
        let share = Share { part, of };
        sent(
            det.detect_share(src, region, params, share, &Progress::new())
                .unwrap(),
        )
    };
    let found: Vec<DetectorOutput> = (0..of).map(share).collect();
    let more: usize = found.iter().map(|s| s.rows.len()).sum();
    assert!(more >= whole.rows.len());
    let joined = det.join(found).unwrap();
    assert_eq!(joined.columns, whole.columns);
    let of = |out: &DetectorOutput| -> Vec<_> {
        let rows = out.rows.iter();
        rows.map(|(d, v)| (d.nucleus.clone(), d.cell.clone(), v.clone()))
            .collect()
    };
    assert!(of(&joined) == of(&whole), "{} differs", det.id());
    assert_eq!(joined.run["tiles"], whole.run["tiles"]);
}

#[test]
fn empty_parts_are_left_out_and_nothing_is_missed() {
    // The same disks in one corner of a large dark slide.
    let (w, h) = (3000usize, 2000usize);
    let mut dapi = vec![2.0f32; w * h];
    let mut n = 0;
    for cy in (1020..1400).step_by(37) {
        for cx in (1620..2300).step_by(37) {
            n += 1;
            for y in cy - 7..=cy + 7 {
                for x in cx - 7..=cx + 7 {
                    let r =
                        ((x as f32 - cx as f32).powi(2) + (y as f32 - cy as f32).powi(2)).sqrt();
                    if r <= 6.0 {
                        dapi[y * w + x] = 100.0 * (1.0 - r / 8.0);
                    }
                }
            }
        }
    }
    let src = MemorySource::channels(w as u32, h as u32, vec![("DAPI".into(), dapi)], Some(1.0));
    let det = StarDistDetector::new(card());
    let region = Region::rect(0.0, 0.0, w as f64, h as f64);
    let all = det.plan(&src, &region, &json!({})).unwrap().unwrap();
    let params = json!({ "skip_empty": true, "compact": true, "cell_expansion_um": 0 });
    let some = det.plan(&src, &region, &params).unwrap().unwrap();
    assert!(some.tiles * 8 < all.tiles, "{some:?} of {all:?}");
    let area = some.area_mm2.unwrap();
    assert!((0.26..0.45).contains(&area), "{area}");

    let out = det
        .detect(&src, &region, &params, &Progress::new())
        .unwrap();
    assert_eq!(out.rows.len(), n);
    // Compact: a mean, and no more of each channel; fewer points.
    assert!(out.columns.contains(&"Nucleus: DAPI mean".to_owned()));
    assert!(!out.columns.iter().any(|c| c.ends_with("DAPI max")));
    for (d, v) in &out.rows {
        assert_eq!(v.len(), out.columns.len());
        assert!((4..32).contains(&d.nucleus.len()), "{}", d.nucleus.len());
    }

    // Nothing at all is no failure.
    let src = MemorySource::channels(900, 900, vec![("DAPI".into(), vec![2.0; 810_000])], None);
    let region = Region::rect(0.0, 0.0, 900.0, 900.0);
    let out = det
        .detect(&src, &region, &params, &Progress::new())
        .unwrap();
    assert_eq!((out.rows.len(), out.run["tiles"].as_u64()), (0, Some(0)));
}
