//! Carry places from one CT to another, for checking `follow` against scans
//! on which people marked the same lesions: see `scripts/follow/README.md`.
//!
//! `follow PAIRS` reads lines of JSON, `{"from", "onto": {"raw", "size",
//! "spacing"}, "places": [{"id", "at", "radius"}]}`, in mm from the
//! first corner, and writes one
//! for each place. A raw file holds 16-bit little-endian HU.

use patina_anatomy::engine::Volume;
use patina_anatomy::follow::{Point, Small, lay};
use serde_json::{Value, json};

fn small(v: &Value) -> Small {
    let three = |k: &str| -> [f64; 3] { serde_json::from_value(v[k].clone()).unwrap() };
    let bytes = std::fs::read(v["raw"].as_str().unwrap()).unwrap();
    let (hu, _) = bytes.as_chunks::<2>();
    Small::of(&Volume {
        size: three("size").map(|n| n as usize),
        spacing: three("spacing"),
        values: hu
            .iter()
            .map(|b| f32::from(i16::from_le_bytes(*b)))
            .collect(),
    })
}

fn main() {
    let list = std::fs::read_to_string(std::env::args().nth(1).unwrap()).unwrap();
    for line in list.lines() {
        let job: Value = serde_json::from_str(line).unwrap();
        let (a, b) = (small(&job["from"]), small(&job["onto"]));
        let start = std::time::Instant::now();
        let laid = lay(&a, &b);
        let seconds = start.elapsed().as_secs_f64();
        for p in job["places"].as_array().unwrap() {
            let at: Point = serde_json::from_value(p["at"].clone()).unwrap();
            let mut out = json!({ "id": p["id"], "seconds": seconds });
            let found = laid.as_ref().map_err(Clone::clone).and_then(|l| {
                out["whole"] = json!({ "alike": l.alike, "shared": l.shared, "at": l.whole(at) });
                l.find(at, p["radius"].as_f64().unwrap())
            });
            match found {
                Ok(f) => {
                    out["at"] = json!(f.at);
                    out["alike"] = json!(f.alike);
                }
                Err(e) => out["refused"] = json!(e),
            }
            println!("{out}");
        }
    }
}
