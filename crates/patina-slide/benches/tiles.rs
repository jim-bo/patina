//! Tile read and decode speed for each slide in the test corpus.
//!
//! Slides come from `PATINA_CORPUS_DIR/index.json` (see
//! `scripts/fetch-corpus.py`; slides expected to fail are skipped) or a single
//! file in `PATINA_BENCH_SLIDE`. With neither set the benchmarks do nothing.
//!
//! Groups, each with one entry per slide:
//!
//! - `open`: open the file and build the `SlideInfo`.
//! - `tile_cold`: a 512 px display tile with wsi-rs's caches off, cycling
//!   through distinct tiles near the centre of level 0 (and, separately, of
//!   the coarsest level). File read + decode + crop to RGBA: what the viewer
//!   pays for a tile it has not seen. The OS page cache is warm, so this is
//!   not a cold-disk number.
//! - `tile_encoded`: the same tiles' compressed bytes, not decoded. The gap
//!   between this and `tile_cold` is roughly the decode cost. For formats
//!   whose stored tiles do not line up with the 512 px grid (NDPI, some
//!   TIFFs) this includes a lossless JPEG crop.
//! - `tile_warm`: the same tile again with caches on: the cost of a cache hit.
//!
//! Run: `cargo bench -p patina-slide --bench tiles`. Filter with a slide id,
//! for example `cargo bench -p patina-slide --bench tiles -- ndpi`.

use std::hint::black_box;
use std::path::PathBuf;
use std::time::Duration;

use criterion::{Criterion, Throughput, criterion_group, criterion_main};
use patina_core::{TileKey, TileSource};
use patina_slide::WsiSlide;
use serde::Deserialize;

#[derive(Deserialize)]
struct Index {
    slides: Vec<Entry>,
}

#[derive(Deserialize)]
struct Entry {
    id: String,
    expect: String,
    path: Option<PathBuf>,
}

fn slides() -> Vec<(String, PathBuf)> {
    if let Some(p) = std::env::var_os("PATINA_BENCH_SLIDE") {
        let p = PathBuf::from(p);
        let id = p
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "slide".into());
        return vec![(id, p)];
    }
    let Some(dir) = std::env::var_os("PATINA_CORPUS_DIR") else {
        eprintln!("set PATINA_CORPUS_DIR or PATINA_BENCH_SLIDE to benchmark real slides");
        return Vec::new();
    };
    let path = PathBuf::from(dir).join("index.json");
    let text =
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    let index: Index = serde_json::from_str(&text).expect("parse index.json");
    index
        .slides
        .into_iter()
        .filter(|e| e.expect != "fail")
        .filter_map(|e| Some((e.id, e.path?)))
        .collect()
}

/// Up to 64 distinct tiles in a square around the centre of `level`.
fn centre_keys(slide: &WsiSlide, level: u32) -> Vec<TileKey> {
    let (cols, rows) = slide.info().tile_grid(level).expect("level exists");
    let (cc, cr) = (cols / 2, rows / 2);
    let span = 4i64;
    let mut keys = Vec::new();
    for dr in -span..span {
        for dc in -span..span {
            let (c, r) = (cc as i64 + dc, cr as i64 + dr);
            if c >= 0 && r >= 0 && (c as u64) < cols && (r as u64) < rows {
                keys.push(TileKey::new(level, c as u64, r as u64));
            }
        }
    }
    keys
}

fn bench_tiles(c: &mut Criterion) {
    for (id, path) in slides() {
        let cold = match WsiSlide::open_uncached(&path) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("skipping {id}: {e}");
                continue;
            }
        };
        let probe = centre_keys(&cold, 0)[0];
        if let Err(e) = cold.read_tile(probe) {
            // Multichannel images have no RGBA display path yet.
            eprintln!("skipping {id}: {e}");
            continue;
        }
        let warm = WsiSlide::open(&path).expect("open with cache");
        let coarsest = cold.info().coarsest_level();

        c.benchmark_group("open").bench_function(&id, |b| {
            b.iter(|| WsiSlide::open(black_box(&path)).unwrap())
        });

        let mut group = c.benchmark_group("tile_cold");
        group.throughput(Throughput::Elements(1));
        for (label, level) in [("level0", 0), ("coarsest", coarsest)] {
            let keys = centre_keys(&cold, level);
            let mut i = 0;
            group.bench_function(format!("{id}/{label}"), |b| {
                b.iter(|| {
                    i = (i + 1) % keys.len();
                    cold.read_tile(black_box(keys[i])).unwrap()
                })
            });
        }
        group.finish();

        let mut group = c.benchmark_group("tile_encoded");
        group.throughput(Throughput::Elements(1));
        let keys = centre_keys(&cold, 0);
        if cold.read_tile_encoded(keys[0]).is_ok() {
            let mut i = 0;
            group.bench_function(format!("{id}/level0"), |b| {
                b.iter(|| {
                    i = (i + 1) % keys.len();
                    cold.read_tile_encoded(black_box(keys[i])).unwrap()
                })
            });
        } else {
            eprintln!("{id}: raw tile reads not supported, skipping tile_encoded");
        }
        group.finish();

        let mut group = c.benchmark_group("tile_warm");
        group.throughput(Throughput::Elements(1));
        let key = keys[0];
        warm.read_tile(key).unwrap();
        group.bench_function(format!("{id}/level0"), |b| {
            b.iter(|| warm.read_tile(black_box(key)).unwrap())
        });
        group.finish();
    }
}

criterion_group! {
    name = benches;
    config = Criterion::default()
        .sample_size(20)
        .warm_up_time(Duration::from_millis(500))
        .measurement_time(Duration::from_secs(3));
    targets = bench_tiles
}
criterion_main!(benches);
