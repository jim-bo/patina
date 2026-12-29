//! Run KongNet on tiles in a file, to compare with PyTorch:
//! `kongnet_tiles WEIGHTS TILES OUT`, where TILES holds tiles of 256 x 256
//! RGB values from 0 to 255 and OUT gets the maps, both little-endian f32.
//! `OUT.nuclei` gets two u32 a pixel for each tile: which nucleus it is in,
//! and the nucleus's type, both counted from 1, 0 for none.

use std::path::Path;
use std::time::Instant;

use patina_analysis::kongnet::{KongNet, MAPS, TILE};
use patina_analysis::kongnet_cells::{Maps, Settings};

fn main() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [weights, tiles, out] = args.as_slice() else {
        return Err("usage: kongnet_tiles WEIGHTS TILES OUT".into());
    };
    let bytes = std::fs::read(tiles).map_err(|e| e.to_string())?;
    let values: Vec<f32> = bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| f32::from_le_bytes(*b))
        .collect();
    let started = Instant::now();
    let net = KongNet::load(Path::new(weights), &[1, 2, 3, 4, 5])?;
    eprintln!("loaded in {:.2} s", started.elapsed().as_secs_f64());
    let each = TILE * TILE * 3;
    let started = Instant::now();
    let maps = net.run(&values, values.len() / each)?;
    let n = values.len() / each;
    let s = started.elapsed().as_secs_f64();
    eprintln!("{n} tiles in {s:.2} s, {:.3} s each", s / n as f64);
    let bytes: Vec<u8> = maps.iter().flat_map(|v| v.to_le_bytes()).collect();
    std::fs::write(out, bytes).map_err(|e| e.to_string())?;

    let mut bytes = Vec::new();
    for tile in maps.chunks(5 * MAPS * TILE * TILE) {
        let (labels, nuclei) = Maps {
            width: TILE,
            height: TILE,
            values: tile.to_vec(),
        }
        .nuclei(&Settings::default());
        for label in labels {
            let kind = match label {
                0 => 0,
                l => nuclei[l as usize - 1].kind as u32 + 1,
            };
            bytes.extend(label.to_le_bytes());
            bytes.extend(kind.to_le_bytes());
        }
    }
    std::fs::write(format!("{out}.nuclei"), bytes).map_err(|e| e.to_string())
}
