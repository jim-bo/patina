//! Finding nuclei and their types across tiles on a made-up slide, with a
//! stand-in network, so it runs without KongNet's 2.1 GB: a disc's red says
//! its type, and its green how near its middle is.

use std::sync::Arc;

use patina_analysis::image::Image;
use patina_analysis::memory::MemorySource;
use patina_analysis::net::{Network, Output};
use patina_analysis::{ModelCard, StarDistDetector};
use patina_core::analysis::CANCELLED;
use patina_core::detection::ring_centroid;
use patina_core::stain::Stain;
use patina_core::{Detector, Progress, Region, Share};
use serde_json::{Value, json};

struct Fake;

impl Network for Fake {
    fn run(&self, input: &Image) -> Result<Vec<Output>, String> {
        let (w, h) = (input.width, input.height);
        let mut maps = vec![0f32; 2 * 3 * w * h];
        for i in 0..w * h {
            let [r, g] = [input.data[i * 3], input.data[i * 3 + 1]];
            let kind = match r as u32 {
                100 => 0,
                50 => 1,
                _ => continue,
            };
            maps[kind * 3 * w * h + i] = 0.9;
            maps[(kind * 3 + 2) * w * h + i] = g / 255.0;
        }
        Ok(vec![(maps, vec![6, h, w])])
    }

    fn outputs(&self) -> &[String] {
        &[]
    }
}

fn detector() -> StarDistDetector {
    let card: ModelCard = serde_json::from_value(json!({
        "name": "fake-kongnet", "title": "Fake KongNet", "kind": "kongnet",
        "file": "none", "input": "rgb", "channels_in": 3, "pixel_size_um": 0.25,
        "grid": [1, 1], "prob_threshold": 0.5, "tile_size": 384, "tile_overlap": 48,
        "classes": ["", "Neoplastic", "", "Inflammatory"]
    }))
    .unwrap();
    StarDistDetector::new(card).with_network(Arc::new(Fake))
}

const SIZE: (usize, usize) = (900, 700);

type Nucleus = ([usize; 2], &'static str);

/// A slide with a disc of radius 10.4 for each nucleus.
fn drawn((w, h): (usize, usize), nuclei: &[Nucleus]) -> MemorySource {
    let mut rgb = vec![255u8; w * h * 3];
    for ([cx, cy], class) in nuclei {
        let red = if *class == "Neoplastic" { 100 } else { 50 };
        for y in cy.saturating_sub(10)..(cy + 11).min(h) {
            for x in cx.saturating_sub(10)..(cx + 11).min(w) {
                let d = (x as f64 - *cx as f64).hypot(y as f64 - *cy as f64);
                if d < 10.4 {
                    let near = (250.0 - 10.0 * d) as u8;
                    rgb[(y * w + x) * 3..][..3].copy_from_slice(&[red, near, 120]);
                }
            }
        }
    }
    MemorySource::rgb(w as u32, h as u32, rgb, Some(0.25))
}

/// Nuclei every 45 pixels, of two types in turn.
fn slide() -> (MemorySource, Vec<Nucleus>) {
    let mut there = Vec::new();
    for (row, y) in (20..SIZE.1 - 15).step_by(45).enumerate() {
        for (col, x) in (20..SIZE.0 - 15).step_by(45).enumerate() {
            let types = ["Neoplastic", "Inflammatory"];
            there.push(([x, y], types[(row + col) % 2]));
        }
    }
    (drawn(SIZE, &there), there)
}

/// At the slide's edge the tiles end: a mirror image, or glass, right beside a
/// nucleus would hide it.
#[test]
fn nuclei_at_the_edge_are_found() {
    let there = [
        ([3, 150], "Neoplastic"),
        ([150, 297], "Inflammatory"),
        ([298, 60], "Neoplastic"),
    ];
    let slide = drawn((300, 300), &there);
    let region = Region::rect(0.0, 0.0, 300.0, 300.0);
    let out = detector()
        .detect(&slide, &region, &json!({}), &Progress::new())
        .unwrap();
    assert_eq!(out.rows.len(), 3);
}

fn whole() -> Region {
    Region::rect(0.0, 0.0, SIZE.0 as f64, SIZE.1 as f64)
}

#[test]
fn every_nucleus_is_found_once_with_its_type() {
    let (slide, there) = slide();
    let out = detector()
        .detect(&slide, &whole(), &json!({}), &Progress::new())
        .unwrap();
    assert_eq!(out.rows.len(), there.len());
    for (at, class) in there {
        let mut here = out.rows.iter().filter(|(d, _)| {
            let [x, y] = ring_centroid(&d.nucleus);
            (x - at[0] as f64 - 0.5).hypot(y - at[1] as f64 - 0.5) < 0.3
        });
        let (d, values) = here.next().unwrap_or_else(|| panic!("nothing at {at:?}"));
        assert!(here.next().is_none(), "twice at {at:?}");
        assert_eq!(d.class.as_deref(), Some(class));
        assert!(d.is_cell());
        let value = |name: &str| values[out.columns.iter().position(|c| c == name).unwrap()];
        assert!((value("Detection probability") - 250.0 / 255.0).abs() < 1e-3);
        assert!((value(&format!("Probability: {class}")) - 0.9).abs() < 1e-3);
        // A disc of 340 pixels, which is round.
        assert!((value("Nucleus: Area µm^2") - 340.0 / 16.0).abs() < 0.6);
        assert!(value("Nucleus: Circularity") > 0.9);
    }
    assert_eq!(out.run["types"], json!(["Neoplastic", "Inflammatory"]));
}

#[test]
fn shares_joined_are_one_run() {
    let (slide, _) = slide();
    let (d, p) = (detector(), Progress::new());
    let params = json!({ "skip_empty": true, "compact": true });
    let sorted = |rows: &[(patina_core::Detection, Vec<f32>)]| {
        let mut v: Vec<(String, Option<String>)> = rows
            .iter()
            .map(|r| (format!("{:?}", r.0.nucleus), r.0.class.clone()))
            .collect();
        v.sort();
        v
    };
    let one = d.detect(&slide, &whole(), &params, &p).unwrap();
    let shares = (0..3).map(|part| {
        let share = Share { part, of: 3 };
        d.detect_share(&slide, &whole(), &params, share, &p)
            .unwrap()
    });
    let joined = d.join(shares.collect()).unwrap();
    assert!(sorted(&joined.rows) == sorted(&one.rows));
}

#[test]
fn it_reads_he_only_and_stops_when_asked() {
    let d = detector();
    let dapi = MemorySource::channels(
        300,
        300,
        vec![("DAPI".into(), vec![0.0; 300 * 300])],
        Some(0.25),
    );
    assert!(
        d.fits(&patina_core::TileSource::info(&dapi).channels)
            .is_err()
    );
    let said = |mpp: f64, stain: Stain| d.made_for().cautions(Some(mpp), Some(stain), &json!({}));
    assert!(said(0.5, Stain::He).is_empty());
    assert!(said(1.0, Stain::He)[0].contains("too coarse"));
    assert!(said(0.25, Stain::HDab)[0].contains("H&E only"));
    let ihc = json!({ "stain": "H-DAB" });
    let e = d.detect(&slide().0, &whole(), &ihc, &Progress::new());
    assert!(e.err().unwrap().contains("H&E only"));
    let p = Progress::new();
    p.cancel();
    let e = d.detect(&slide().0, &whole(), &Value::Null, &p);
    assert_eq!(e.err().as_deref(), Some(CANCELLED));
}
