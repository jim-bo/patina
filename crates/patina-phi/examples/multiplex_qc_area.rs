//! The rules' numbers for areas in a raw file, for
//! `e2e/mxif-qc-benchmark/parity.py`, which compares them with `rules.py`.
//!
//! `multiplex_qc_area FILE LEVELS.json`: the file has areas of 8 bands of
//! 666 x 666 bytes; the levels are `make.py`'s. Prints a line of eight
//! numbers for each area.
use patina_phi::multiplex_qc::{Bands, Level, measure};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let raw = std::fs::read(&args[1]).expect("the areas");
    let levels: Vec<Level> =
        serde_json::from_str(&std::fs::read_to_string(&args[2]).expect("the levels"))
            .expect("levels");
    let bands = Bands {
        names: (0..8).map(|i| i.to_string()).collect(),
        nuclear: 0,
        autofluorescence: Some(7),
    };
    // What `rules.py` does with `max(middle - glass, 1)`.
    let levels: Vec<Level> = levels
        .iter()
        .map(|l| Level {
            middle: (l.middle - l.glass).max(1.0),
            ..*l
        })
        .collect();
    for a in raw.as_chunks::<{ 8 * 666 * 666 }>().0 {
        let px: Vec<Vec<f32>> = a
            .as_chunks::<{ 666 * 666 }>()
            .0
            .iter()
            .map(|b| b.iter().map(|v| f32::from(*v)).collect())
            .collect();
        let r = measure(&px, &levels, &bands, &[true; 81]);
        println!("{}", serde_json::to_string(&r.all).expect("numbers"));
    }
}
