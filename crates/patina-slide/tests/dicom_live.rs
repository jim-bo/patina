//! Streaming DICOM series from the Imaging Data Commons bucket.
//!
//! Needs the network: runs with `PATINA_NETWORK_TESTS=1`. With
//! `PATINA_IDC_LOCAL_JPEG` or `PATINA_IDC_LOCAL_J2K` naming a folder holding
//! that series' `.dcm` files, it also checks the streamed tiles against
//! wsi-rs reading those files.

use patina_types::{TileData, TileKey, TileSource};

fn rgba(t: &patina_types::Tile) -> &[u8] {
    match &t.data {
        TileData::Rgba8(p) => p,
        other => panic!("not RGBA: {other:?}"),
    }
}

struct Want {
    series: &'static str,
    local_env: &'static str,
    size: (u64, u64),
    levels: usize,
    mpp: f64,
    associated: &'static [&'static str],
}

fn check(w: &Want) {
    let started = std::time::Instant::now();
    let s = patina_slide::open_url(w.series).unwrap();
    let info = s.info().clone();
    eprintln!(
        "{}: opened in {:.2} s: {} levels, {} x {}, {:?} µm/px, {:?}",
        w.series,
        started.elapsed().as_secs_f64(),
        info.levels.len(),
        info.width(),
        info.height(),
        info.microns_per_pixel,
        info.associated
    );
    assert_eq!((info.width(), info.height()), w.size);
    assert_eq!(info.levels.len(), w.levels);
    assert!((info.microns_per_pixel.unwrap() - w.mpp).abs() < 1e-3);
    for a in w.associated {
        assert!(info.associated.iter().any(|x| x == a), "{a} missing");
        pollster::block_on(s.associated(a)).unwrap();
    }
    let low = info.levels.len() as u32 - 1;
    let (lc, lr) = info.tile_grid(low).unwrap();
    let t = pollster::block_on(s.tile(TileKey::new(low, lc / 2, lr / 2))).unwrap();
    let px = rgba(&t);
    assert!(
        px.chunks(4).any(|p| p[..3] != px[..3]),
        "low tile is one colour"
    );
    let (c, r) = info.tile_grid(0).unwrap();
    let key = TileKey::new(0, c / 2, r / 2);
    let t = pollster::block_on(s.tile(key)).unwrap();
    eprintln!("base tile at {:.2} s", started.elapsed().as_secs_f64());
    let streamed = rgba(&t);
    let Some(dir) = std::env::var_os(w.local_env) else {
        return;
    };
    // wsi-rs opens a series from any of its files, and may use another
    // tile grid: compare pixel by pixel at the same level-0 positions.
    let file = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "dcm"))
        .max_by_key(|p| p.metadata().map(|m| m.len()).unwrap_or(0))
        .unwrap();
    let local = patina_slide::open(&file).unwrap();
    assert_eq!(local.info().width(), info.width());
    let ts = u64::from(info.tile_size);
    let lts = u64::from(local.info().tile_size);
    let mut tiles = std::collections::HashMap::new();
    let mut worst = 0u8;
    let (tw, th) = (u64::from(t.width), u64::from(t.height));
    for y in 0..th {
        for x in 0..tw {
            let (gx, gy) = (key.col * ts + x, key.row * ts + y);
            let k = (gx / lts, gy / lts);
            let lt = tiles.entry(k).or_insert_with(|| {
                pollster::block_on(local.tile(TileKey::new(0, k.0, k.1))).unwrap()
            });
            let i = (((gy % lts) * u64::from(lt.width) + gx % lts) * 4) as usize;
            let j = ((y * tw + x) * 4) as usize;
            let lp = rgba(lt);
            for ch in 0..3 {
                worst = worst.max(lp[i + ch].abs_diff(streamed[j + ch]));
            }
        }
    }
    eprintln!("largest difference from wsi-rs: {worst}");
    assert!(worst <= 6, "streamed differs from wsi-rs by {worst}");
}

#[test]
fn idc_series_stream() {
    if std::env::var_os("PATINA_NETWORK_TESTS").is_none() {
        eprintln!("skipped: set PATINA_NETWORK_TESTS=1 to stream IDC DICOM series");
        return;
    }
    // TCGA-W5-AA34 (TCGA-CHOL): JPEG frames, empty offset tables, 33 MB.
    check(&Want {
        series: "s3://idc-open-data/74df988d-a9fc-46f7-b6cd-eff98f5c8a8c/",
        local_env: "PATINA_IDC_LOCAL_JPEG",
        size: (34018, 9549),
        levels: 3,
        mpp: 0.4957,
        associated: &["thumbnail"],
    });
    // A CPTAC-OV slide: JPEG 2000 frames in YCbCr, label and overview.
    check(&Want {
        series: "s3://idc-open-data/cdb46555-f35b-40a4-aeed-d6af89f8e5bd/",
        local_env: "PATINA_IDC_LOCAL_J2K",
        size: (18240, 21337),
        levels: 3,
        mpp: 0.2501,
        associated: &["label", "macro"],
    });
}
