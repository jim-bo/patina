//! Stream a slide from a URL and report what it cost:
//! `cargo run --release -p patina-slide --example stream-probe -- s3://camelyon-dataset/CAMELYON16/images/normal_001.tif`
//!
//! Opens the slide, reads the overview level, then a 6x6 block of tiles at
//! full resolution from the middle, and prints times, requests and bytes
//! fetched against the file size. Set `PATINA_STREAM_CACHE=off` for a cold
//! run. With `--compare FILE` (a downloaded copy), also checks that the
//! streamed tiles match what [`patina_slide::open`] reads from the file
//! (wsi-rs for plain TIFF and SVS), level by level.

use std::sync::Arc;
use std::time::Instant;

use patina_slide::{ByteSource, HttpSource};
use patina_types::{TileKey, TileSource};

fn main() {
    let url = std::env::args().nth(1).expect("a slide URL");
    let t0 = Instant::now();
    let src = Arc::new(HttpSource::open(&url).expect("open URL"));
    let slide = patina_slide::open_source(src.clone()).expect("open slide");
    let info = slide.info().clone();
    println!(
        "opened {} in {:.2} s: {}x{}, {} levels, {} channels, mpp {:?}",
        info.name,
        t0.elapsed().as_secs_f64(),
        info.levels[0].width,
        info.levels[0].height,
        info.levels.len(),
        match &info.channels {
            patina_types::Channels::Multi { channels, .. } => channels.len(),
            _ => 3,
        },
        info.microns_per_pixel
    );
    let top = (info.levels.len() - 1) as u32;
    let t = Instant::now();
    pollster::block_on(slide.tile(TileKey::new(top, 0, 0))).expect("overview tile");
    println!(
        "first (overview) tile in {:.2} s",
        t.elapsed().as_secs_f64()
    );
    let lv = &info.levels[0];
    let ts = u64::from(info.tile_size);
    let (c0, r0) = (lv.width / ts / 2, lv.height / ts / 2);
    let t = Instant::now();
    let mut n = 0;
    for r in r0..r0 + 6 {
        for c in c0..c0 + 6 {
            pollster::block_on(slide.tile(TileKey::new(0, c, r))).expect("tile");
            n += 1;
        }
    }
    let s = src.stats();
    println!(
        "{n} full-resolution tiles in {:.2} s; {} requests, {:.1} MB fetched of {:.1} MB ({:.3}%)",
        t.elapsed().as_secs_f64(),
        s.requests,
        s.fetched as f64 / 1e6,
        src.len() as f64 / 1e6,
        100.0 * s.fetched as f64 / src.len() as f64
    );
    println!("total {:.2} s", t0.elapsed().as_secs_f64());

    let mut args = std::env::args().skip(2);
    if args.next().as_deref() == Some("--compare") {
        let file = args.next().expect("--compare needs a file");
        let local = patina_slide::open(&file).expect("open local copy");
        let li = local.info();
        assert_eq!(
            (li.levels[0].width, li.levels[0].height),
            (lv.width, lv.height),
            "full-resolution size differs"
        );
        for (l, sl) in info.levels.iter().enumerate() {
            // Compare only levels both readers store at the same size.
            let Some(ll) = li
                .levels
                .iter()
                .position(|x| (x.width, x.height) == (sl.width, sl.height))
            else {
                println!(
                    "level {l}: {}x{} not in the local reader's levels",
                    sl.width, sl.height
                );
                continue;
            };
            let (cols, rows) = info.tile_grid(l as u32).unwrap();
            let mut max = 0u8;
            let mut sum = 0u64;
            let mut count = 0u64;
            for (c, r) in [
                (0, 0),
                (cols / 2, rows / 2),
                (cols - 1, rows - 1),
                (cols / 3, rows / 4),
            ] {
                let a = pollster::block_on(slide.tile(TileKey::new(l as u32, c, r))).unwrap();
                let b = pollster::block_on(local.tile(TileKey::new(ll as u32, c, r))).unwrap();
                let (patina_types::TileData::Rgba8(x), patina_types::TileData::Rgba8(y)) =
                    (&a.data, &b.data)
                else {
                    panic!("not RGBA");
                };
                assert_eq!((a.width, a.height), (b.width, b.height));
                for (p, q) in x.iter().zip(y.iter()) {
                    let d = p.abs_diff(*q);
                    max = max.max(d);
                    sum += u64::from(d);
                    count += 1;
                }
            }
            println!(
                "level {l}: max difference {max}, mean {:.4} over {count} samples",
                sum as f64 / count as f64
            );
        }
    }
}
