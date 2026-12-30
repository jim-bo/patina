//! OME-TIFF and OME-Zarr readers against files written by tifffile and
//! zarr-python.
//!
//! `scripts/make-ome-fixtures.py --out DIR` writes the fixtures and
//! `DIR/expected.json` with checksums of tiles as those libraries read them. Point
//! `PATINA_OME_FIXTURES` at DIR; without it the test is skipped.

use std::collections::BTreeMap;
use std::path::PathBuf;

use patina_types::{Channels, TileData, TileKey, TileSource};
use serde::Deserialize;
use sha2::{Digest, Sha256};

#[derive(Deserialize)]
struct Expected {
    file: String,
    /// (height, width) of each level.
    levels: Vec<(u64, u64)>,
    stored_levels: usize,
    rgb: bool,
    channels: Vec<String>,
    tiles: Vec<ExpectedTile>,
    #[serde(default)]
    associated: Vec<String>,
    /// JPEG: decoders differ by a few levels, so compare block means.
    #[serde(default)]
    lossy: bool,
}

#[derive(Deserialize)]
struct ExpectedTile {
    level: u32,
    col: u64,
    row: u64,
    sha256: Vec<String>,
    /// Per channel, means of 32x32 blocks in row-major order.
    blocks: Vec<Vec<f64>>,
}

/// Means of 32x32 blocks of a plane of `w` x `h` samples taken from `get`.
fn blocks(w: usize, h: usize, get: impl Fn(usize) -> f64) -> Vec<f64> {
    let mut out = Vec::new();
    for by in (0..h).step_by(32) {
        for bx in (0..w).step_by(32) {
            let (mut sum, mut n) = (0.0, 0.0);
            for y in by..(by + 32).min(h) {
                for x in bx..(bx + 32).min(w) {
                    sum += get(y * w + x);
                    n += 1.0;
                }
            }
            out.push(sum / n);
        }
    }
    out
}

fn hex(b: &[u8]) -> String {
    Sha256::digest(b)
        .iter()
        .map(|x| format!("{x:02x}"))
        .collect()
}

#[test]
fn ome_fixtures_match_python_readers() {
    let Some(dir) = std::env::var_os("PATINA_OME_FIXTURES").map(PathBuf::from) else {
        eprintln!("PATINA_OME_FIXTURES not set; skipping");
        return;
    };
    let text = std::fs::read_to_string(dir.join("expected.json")).expect("expected.json");
    let all: BTreeMap<String, Expected> = serde_json::from_str(&text).expect("parse");
    assert!(!all.is_empty());
    let mut failures = Vec::new();
    for (name, e) in &all {
        let path = dir.join(&e.file);
        // Through the public entry point, so routing is tested too.
        let slide = match patina_slide::open(&path) {
            Ok(s) => s,
            Err(err) => {
                failures.push(format!("{name}: open: {err}"));
                continue;
            }
        };
        if e.file.ends_with(".tiff") {
            let tiff = patina_slide::OmeTiffSlide::open(&path).expect("OME-TIFF");
            assert_eq!(
                tiff.stored_levels(),
                e.stored_levels,
                "{name}: stored levels"
            );
        }
        let info = slide.info();
        let levels: Vec<(u64, u64)> = info.levels.iter().map(|l| (l.height, l.width)).collect();
        if levels != e.levels {
            failures.push(format!(
                "{name}: levels {levels:?}, expected {:?}",
                e.levels
            ));
            continue;
        }
        match &info.channels {
            Channels::Rgb => assert!(e.rgb, "{name}: read as RGB"),
            Channels::Multi { channels, .. } => {
                assert!(!e.rgb, "{name}: RGB read as multichannel");
                let names: Vec<&str> = channels.iter().map(|c| c.name.as_str()).collect();
                assert_eq!(names, e.channels, "{name}: channel names");
            }
        }
        if !e.associated.is_empty() {
            assert_eq!(info.associated, e.associated, "{name}: associated");
            for a in &e.associated {
                pollster::block_on(slide.associated(a)).expect("associated image");
            }
        }
        assert!(
            (info.microns_per_pixel.unwrap_or(0.325) - 0.325).abs() < 1e-9,
            "{name}: mpp"
        );
        for t in &e.tiles {
            let key = TileKey::new(t.level, t.col, t.row);
            let tile = match pollster::block_on(slide.tile(key)) {
                Ok(t) => t,
                Err(err) => {
                    failures.push(format!("{name} {key:?}: {err}"));
                    continue;
                }
            };
            let got: Vec<String> = match &tile.data {
                TileData::Rgba8(px) => vec![hex(px)],
                TileData::Channels { planes, .. } => planes.iter().map(|p| hex(p)).collect(),
                TileData::Encoded { .. } => vec!["encoded".into()],
            };
            if e.lossy {
                let (w, h) = (tile.width as usize, tile.height as usize);
                let TileData::Rgba8(px) = &tile.data else {
                    failures.push(format!("{name} {key:?}: not RGBA"));
                    continue;
                };
                for (c, want) in t.blocks.iter().enumerate() {
                    let got = blocks(w, h, |i| f64::from(px[i * 4 + c]));
                    let worst = got
                        .iter()
                        .zip(want)
                        .map(|(a, b)| (a - b).abs())
                        .fold(0.0, f64::max);
                    if got.len() != want.len() || worst > 1.5 {
                        failures.push(format!(
                            "{name} {key:?}: channel {c} block means differ by up to {worst:.2}"
                        ));
                    }
                }
            } else if got != t.sha256 {
                let which: Vec<usize> = (0..got.len().max(t.sha256.len()))
                    .filter(|&i| got.get(i) != t.sha256.get(i))
                    .collect();
                failures.push(format!("{name} {key:?}: channels {which:?} differ"));
            }
        }
        // A subset of channels comes back in the order asked for.
        if !e.rgb && e.channels.len() > 1 {
            let key = TileKey::new(0, 0, 0);
            let full = pollster::block_on(slide.tile(key)).unwrap();
            let sub = pollster::block_on(slide.tile_channels(key, &[1, 0])).unwrap();
            if let (
                TileData::Channels { planes: f, .. },
                TileData::Channels {
                    planes: s,
                    channels,
                    ..
                },
            ) = (&full.data, &sub.data)
            {
                assert_eq!(channels, &[1, 0]);
                assert!(s[0] == f[1] && s[1] == f[0], "{name}: channel subset");
            }
        }
        eprintln!("{name}: ok ({} tiles)", e.tiles.len());
    }
    assert!(failures.is_empty(), "failures:\n{}", failures.join("\n"));
}
