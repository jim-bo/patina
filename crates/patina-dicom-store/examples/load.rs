//! `cargo run -p patina-dicom-store --example load -- <archive dir> <folder>...`:
//! store every file in the folders and print the studies.

use patina_dicom_store::{DicomStore, NativeStore};

fn main() {
    let mut args = std::env::args().skip(1);
    let root = args.next().expect("usage: load <archive dir> <folder>...");
    let store = NativeStore::open(&root).unwrap_or_else(|e| panic!("{e}"));
    let t = std::time::Instant::now();
    let (mut n, mut bad) = (0, 0);
    for dir in args {
        for e in std::fs::read_dir(&dir).unwrap().flatten() {
            let bytes = std::fs::read(e.path()).unwrap();
            match store.store(&bytes) {
                Ok(_) => n += 1,
                Err(err) => {
                    bad += 1;
                    eprintln!("{}: {err}", e.path().display());
                }
            }
        }
    }
    println!(
        "stored {n} ({bad} refused) in {:.0} ms",
        t.elapsed().as_secs_f64() * 1000.0
    );
    for s in store.studies().unwrap() {
        println!(
            "{} {:?} series {} instances {}",
            s.study_instance_uid, s.modalities, s.series, s.instances
        );
    }
}
