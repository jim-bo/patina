//! One slide of each dataset the archive sends by Aspera, and of each file
//! format in it, really fetched and opened. Needs IBM's `ascli`, a network that lets out port 33001 and about
//! 3 GB of disk, so it runs by hand:
//!
//! ```sh
//! cargo test --release -p patina-catalog --test aspera -- --ignored --nocapture
//! ```
//!
//! `PATINA_ASPERA_SETS=sln-breast,he-vs-mpm` picks datasets.

use std::collections::BTreeMap;

use patina_catalog::{LockRow, builtin, builtin_lock, fetch};
use patina_core::TileKey;

#[test]
#[ignore = "downloads a few GB by Aspera, which needs IBM's ascli"]
fn the_smallest_slide_of_each_kind_is_fetched_and_opens() {
    let only = std::env::var("PATINA_ASPERA_SETS").unwrap_or_default();
    let mut failed = Vec::new();
    let entries = builtin();
    for e in entries.iter().filter(|e| {
        e.source.adapter == "aspera" && (only.is_empty() || only.split(',').any(|o| o == e.id))
    }) {
        let lock = builtin_lock(e).unwrap();
        let mut smallest: BTreeMap<&str, &LockRow> = BTreeMap::new();
        for r in &lock.rows {
            let kind = r.key.rsplit('.').next().unwrap_or_default();
            let s = smallest.entry(kind).or_insert(r);
            if r.size < s.size {
                *s = r;
            }
        }
        for row in smallest.into_values() {
            if let Err(why) = fetch_and_open(&e.id, row) {
                println!("{}: {}: {why}", e.id, row.key);
                failed.push(row.key.clone());
            }
        }
    }
    assert!(failed.is_empty(), "{failed:?}");
}

fn fetch_and_open(set: &str, row: &LockRow) -> Result<(), String> {
    let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
    let got = fetch(row, dir.path())?;
    let s = patina_slide::open(&got.path).map_err(|e| e.to_string())?;
    let i = s.info();
    println!(
        "{set}: {} ({} bytes, {}) {} × {}, {} levels, {:?} µm per pixel",
        row.key,
        row.size,
        got.checked,
        i.width(),
        i.height(),
        i.levels.len(),
        i.microns_per_pixel
    );
    let last = i.coarsest_level();
    let (columns, rows) = i.tile_grid(last).ok_or("no tiles")?;
    pollster::block_on(s.tile(TileKey::new(last, columns / 2, rows / 2)))
        .map_err(|e| format!("its middle: {e}"))?;
    match std::fs::read_dir(dir.path()).map(Iterator::count) {
        Ok(1) => Ok(()),
        _ => Err("something is left beside the slide".into()),
    }
}
