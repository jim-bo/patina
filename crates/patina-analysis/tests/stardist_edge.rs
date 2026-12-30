//! Nuclei that the edge of the slide cuts through, with StarDist (issue 996).

use std::sync::{Arc, Mutex};

use patina_analysis::image::Image;
use patina_analysis::memory::MemorySource;
use patina_analysis::net::{Network, Output};
use patina_analysis::{ModelCard, StarDistDetector};
use patina_core::detection::ring_centroid;
use patina_core::{Detector, Progress, Region};
use serde_json::json;

const RAYS: usize = 32;

/// Stands in for the network: a nucleus is a bright patch, and its centre the
/// middle of what the tile shows of it. A patch mirrored at the edge is one
/// twice as large, centred on the edge, as it is for the real one.
struct Patches {
    outputs: Vec<String>,
    step: Option<usize>,
    /// The size of each tile it was shown.
    seen: Arc<Mutex<Vec<[usize; 2]>>>,
}

impl Network for Patches {
    fn run(&self, input: &Image) -> Result<Vec<Output>, String> {
        let (w, h) = (input.width, input.height);
        self.seen.lock().unwrap().push([w, h]);
        let (gw, gh) = (w / 2, h / 2);
        let mut prob = vec![0.0f32; gw * gh];
        let dist = vec![6.0f32; gw * gh * RAYS];
        let mut left: Vec<bool> = input.data.iter().map(|v| *v > 0.5).collect();
        for at in 0..left.len() {
            let mut todo = vec![at];
            let (mut n, mut sx, mut sy) = (0, 0, 0);
            while let Some(i) = todo.pop() {
                if !std::mem::take(&mut left[i]) {
                    continue;
                }
                let (x, y) = (i % w, i / w);
                (n, sx, sy) = (n + 1, sx + x, sy + y);
                todo.extend((x > 0).then(|| i - 1));
                todo.extend((x + 1 < w).then_some(i + 1));
                todo.extend((y > 0).then(|| i - w));
                todo.extend((y + 1 < h).then_some(i + w));
            }
            if let (Some(x), Some(y)) = (sx.checked_div(n), sy.checked_div(n)) {
                prob[y / 2 * gw + x / 2] = 0.9;
            }
        }
        Ok(vec![
            (prob, vec![1, gh, gw, 1]),
            (dist, vec![1, gh, gw, RAYS]),
        ])
    }

    fn size_step(&self) -> Option<usize> {
        self.step
    }

    fn outputs(&self) -> &[String] {
        &self.outputs
    }
}

fn card() -> ModelCard {
    serde_json::from_value(json!({
        "name": "patches", "title": "Patches", "kind": "stardist", "file": "none.onnx",
        "input": "nuclear", "channels_in": 1, "pixel_size_um": 1.0, "grid": [2, 2],
        "n_rays": RAYS, "prob_threshold": 0.5, "nms_threshold": 0.3,
        "normalize_percentiles": [0.0, 100.0], "tile_size": 128, "tile_overlap": 16,
    }))
    .unwrap()
}

/// Where nuclei are found on a slide with a disk of radius 12 at each of
/// `at`, and the tiles that the network saw.
fn found(
    [w, h]: [usize; 2],
    at: &[[f64; 2]],
    step: Option<usize>,
) -> (Vec<[f64; 2]>, Vec<[usize; 2]>) {
    let bright = |i: usize| {
        let (x, y) = ((i % w) as f64, (i / w) as f64);
        let near = |c: &[f64; 2]| (x - c[0]).hypot(y - c[1]) <= 12.0;
        f32::from(u8::from(at.iter().any(near)))
    };
    let dapi = (0..w * h).map(bright).collect();
    let src = MemorySource::channels(w as u32, h as u32, vec![("DAPI".into(), dapi)], Some(1.0));
    let seen = Arc::new(Mutex::new(Vec::new()));
    let net = Patches {
        outputs: vec!["prob".into(), "dist".into()],
        step,
        seen: seen.clone(),
    };
    let det = StarDistDetector::new(card()).with_network(Arc::new(net));
    let region = Region::rect(0.0, 0.0, w as f64, h as f64);
    let out = det
        .detect(&src, &region, &json!({}), &Progress::new())
        .unwrap();
    let rows = out.rows.iter().map(|(d, _)| ring_centroid(&d.nucleus));
    let seen = seen.lock().unwrap().clone();
    (rows.collect(), seen)
}

/// Middles 1 to 3 pixels from the left, right, top and bottom edge, in a
/// corner, and one whole nucleus.
fn cut([w, h]: [f64; 2]) -> [[f64; 2]; 6] {
    [
        [2.0, 70.0],
        [w - 3.0, 100.0],
        [60.0, 1.0],
        [130.0, h - 2.0],
        [w - 2.0, h - 2.0],
        [70.0, 70.0],
    ]
}

fn all_there(got: &[[f64; 2]], want: &[[f64; 2]]) {
    for c in want {
        let near = got
            .iter()
            .filter(|g| (g[0] - c[0]).hypot(g[1] - c[1]) < 9.0);
        assert_eq!(near.count(), 1, "{c:?} in {got:?}");
    }
    assert_eq!(got.len(), want.len(), "{got:?}");
}

#[test]
fn a_nucleus_cut_by_the_edge_is_found() {
    // A multiple of the network's step, as most small images are, and one
    // that is not.
    for size in [[256, 192], [250, 187]] {
        let at = cut(size.map(|n| n as f64));
        let (got, seen) = found(size, &at, Some(16));
        all_there(&got, &at);
        assert!(seen.iter().flatten().all(|n| n % 16 == 0 && *n <= 128));
        // A network of one size gets whole tiles, moved in from the edge.
        let (got, seen) = found(size, &at, None);
        all_there(&got, &at);
        assert!(seen.iter().all(|s| *s == [128, 128]), "{seen:?}");
    }
}

#[test]
fn an_image_smaller_than_a_tile_is_shown_as_it_is() {
    let (got, seen) = found([64, 48], &[[2.0, 20.0], [61.0, 30.0]], Some(16));
    all_there(&got, &[[2.0, 20.0], [61.0, 30.0]]);
    assert_eq!(seen, [[64, 48]]);
}
