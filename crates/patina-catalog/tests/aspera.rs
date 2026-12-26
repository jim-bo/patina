//! One slide of each dataset the archive sends by Aspera, really fetched and
//! opened. Needs IBM's `ascli`, a network that lets out port 33001 and about
//! 3 GB of disk, so it runs by hand:
//!
//! ```sh
//! cargo test --release -p patina-catalog --test aspera -- --ignored --nocapture
//! ```
//!
//! `PATINA_ASPERA_SETS=sln-breast,he-vs-mpm` picks datasets.

use patina_catalog::{builtin, builtin_lock, fetch};

#[test]
#[ignore = "downloads a few GB by Aspera, which needs IBM's ascli"]
fn the_smallest_slide_of_each_set_is_fetched_and_opens() {
    let only = std::env::var("PATINA_ASPERA_SETS").unwrap_or_default();
    let mut failed = Vec::new();
    let entries = builtin();
    for e in entries.iter().filter(|e| {
        e.source.adapter == "aspera" && (only.is_empty() || only.split(',').any(|o| o == e.id))
    }) {
        let dir = tempfile::tempdir().unwrap();
        let lock = builtin_lock(e).unwrap();
        let row = lock.rows.iter().min_by_key(|r| r.size).unwrap();
        let r = fetch(row, dir.path()).and_then(|got| {
            let s = patina_slide::open(&got.path).map_err(|e| e.to_string())?;
            let i = s.info();
            let (w, h) = (i.width(), i.height());
            println!(
                "{}: {} ({} bytes, {}) {w} × {h}, {} levels, {:?} µm per pixel",
                e.id,
                row.slide,
                row.size,
                got.checked,
                i.levels.len(),
                i.microns_per_pixel
            );
            if std::fs::read_dir(dir.path()).unwrap().count() != 1 {
                return Err("something is left beside the slide".into());
            }
            Ok(())
        });
        if let Err(why) = r {
            println!("{}: {}: {why}", e.id, row.slide);
            failed.push(&e.id);
        }
    }
    assert!(failed.is_empty(), "{failed:?}");
}
