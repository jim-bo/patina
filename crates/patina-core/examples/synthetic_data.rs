//! Write the detections and annotations of a synthetic slide, for seeding a
//! test server with data at real scale (scripts/make-synthetic-data.mjs):
//!
//!     cargo run --release -p patina-core --example synthetic_data -- \
//!         'patina:synthetic?size=60000x40000&channels=20' OUT_DIR [--annotations N]
//!
//! Writes OUT_DIR/detections.bin (the binary form a slide's detections are
//! stored in, `PUT .../detections`) and OUT_DIR/annotations.json (a GeoJSON
//! FeatureCollection, the `features` of `PUT .../annotations`). The cells
//! are the ones the slide's picture draws, so outlines sit on nuclei.

use std::path::PathBuf;

use patina_core::SyntheticSource;

fn main() {
    let mut args = std::env::args().skip(1);
    let usage = "usage: synthetic_data URI OUT_DIR [--annotations N]";
    let uri = args.next().expect(usage);
    let out = PathBuf::from(args.next().expect(usage));
    let mut annotations = 200usize;
    while let Some(a) = args.next() {
        match a.as_str() {
            "--annotations" => {
                annotations = args.next().and_then(|n| n.parse().ok()).expect(usage);
            }
            other => panic!("unknown argument {other}; {usage}"),
        }
    }
    let Some(slide) = SyntheticSource::from_uri(&uri) else {
        eprintln!("{uri} is not a synthetic slide URI");
        std::process::exit(2);
    };
    std::fs::create_dir_all(&out).expect("make the output folder");
    let t = std::time::Instant::now();
    let detections = patina_core::synthetic::detections(&slide);
    std::fs::write(out.join("detections.bin"), detections.encode()).expect("write detections");
    let fc = patina_core::synthetic::annotations(&slide, annotations);
    std::fs::write(out.join("annotations.json"), fc.to_string()).expect("write annotations");
    println!(
        "{}: {} cells, {} annotations in {:.1} s",
        out.display(),
        detections.len(),
        annotations,
        t.elapsed().as_secs_f64()
    );
}
