//! Download models from the built-in catalogue (or `PATINA_MODELS_URL`)
//! into a folder, with the same checks as Analyze > Download models.
//!
//!     cargo run --release -p patina-analysis --example fetch_models -- \
//!         DEST [NAME...]
//!
//! Without names it fetches every model (Cellpose-SAM is 1.2 GB). This is
//! how to check the catalogue's addresses by hand; CI never downloads.

use patina_analysis::fetch;
use patina_core::Progress;

fn main() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(dest) = args.first() else {
        return Err("usage: fetch_models DEST [NAME...]".into());
    };
    let source = fetch::default_source();
    let progress = Progress::new();
    let t = std::time::Instant::now();
    let got = fetch::install(&source, std::path::Path::new(dest), &args[1..], &progress)?;
    for o in got {
        println!("{} ({})", o.name, o.title);
    }
    eprintln!("from {source} in {:.1} s", t.elapsed().as_secs_f64());
    Ok(())
}
