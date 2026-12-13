//! The Phase 10a gate: make the synthetic corpus, check every slide with OCR
//! and the overview pass, and score the result.
//!
//! `cargo run --release -p patina-phi --example gate -- [DIR] [N] [--data-dir D]`
//!
//! Prints the score as JSON and exits 1 when the gate fails. The OCR models
//! must be installed (`patina phi models`).
use std::path::PathBuf;
use std::time::Instant;

use patina_phi::{Options, Rules, check_with, corpus, images, models};

fn main() {
    let mut args = std::env::args().skip(1);
    let mut dir = std::env::temp_dir().join("patina-phi-corpus");
    let mut n = 60usize;
    let mut data = models::default_data_dir();
    let mut positional = 0;
    while let Some(a) = args.next() {
        match a.as_str() {
            "--data-dir" => data = args.next().map(PathBuf::from),
            _ if positional == 0 => {
                dir = PathBuf::from(a);
                positional += 1;
            }
            _ => n = a.parse().expect("N is a number"),
        }
    }
    let ocr_dir = models::ocrs_dir(&data.expect("no data folder; give --data-dir"));
    let reader = images::Ocrs::load(&ocr_dir).unwrap_or_else(|e| {
        eprintln!("{e}\nInstall the models first: patina phi models");
        std::process::exit(2)
    });
    let truth = corpus::make(&dir, n, 0x05EE_D10A).unwrap_or_else(|e| {
        eprintln!("{e}");
        std::process::exit(2)
    });
    let rules = Rules::default_rules();
    let opts = Options {
        rules: &rules,
        reader: Some(&reader),
        overview: true,
    };
    let mut reports = Vec::new();
    for t in &truth {
        let start = Instant::now();
        let r = check_with(&t.file, &opts);
        let secs = start.elapsed().as_secs_f64();
        // For the exact-read rate only: what OCR reads on the label, raw.
        let read = patina_slide::open(&t.file)
            .ok()
            .and_then(|s| pollster::block_on(s.associated("label")).ok())
            .as_ref()
            .and_then(images::tile_rgb)
            .and_then(|img| images::read_any_orientation(&reader, &img).ok())
            .map(|f| f.into_iter().map(|f| f.text).collect::<Vec<_>>().join(" "))
            .unwrap_or_default();
        eprintln!(
            "{}: {} ({} findings, {:.2} s)",
            t.file.file_name().unwrap_or_default().to_string_lossy(),
            r.status.as_str(),
            r.findings.len(),
            secs
        );
        reports.push((r, read, secs));
    }
    let s = corpus::score(&truth, &reports);
    println!("{}", serde_json::to_string_pretty(&s).unwrap_or_default());
    println!(
        "metadata {:.0}%, labels {:.0}%, gate {}",
        100.0 * s.metadata_recall(),
        100.0 * s.label_recall(),
        if s.passes() { "PASSES" } else { "FAILS" }
    );
    std::process::exit(if s.passes() { 0 } else { 1 });
}
