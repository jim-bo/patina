//! Slide QC on many files, for the benchmark in `e2e/qc-benchmark`.
//!
//! ```text
//! cargo run --release -p patina-phi --example qc_eval -- LIST > reports.jsonl
//! ```
//!
//! LIST has one slide path per line. Writes one JSON object per slide, as it
//! finishes: `path`, `seconds`, and `report` (a `QcReport`) or `error`.

use std::sync::atomic::{AtomicUsize, Ordering};

fn main() {
    let Some(list) = std::env::args().nth(1) else {
        eprintln!("usage: qc_eval LIST");
        std::process::exit(2);
    };
    let text = match std::fs::read_to_string(&list) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("{list}: {e}");
            std::process::exit(1);
        }
    };
    let paths: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    let next = AtomicUsize::new(0);
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(4));
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                while let Some(path) = paths.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let t = std::time::Instant::now();
                    let r = patina_phi::qc::check_path(
                        std::path::Path::new(path),
                        &patina_phi::qc::Options::default(),
                    );
                    let seconds = t.elapsed().as_secs_f64();
                    let line = match r {
                        Ok(report) => {
                            serde_json::json!({ "path": path, "seconds": seconds, "report": report })
                        }
                        Err(error) => {
                            serde_json::json!({ "path": path, "seconds": seconds, "error": error })
                        }
                    };
                    println!("{line}");
                }
            });
        }
    });
}
