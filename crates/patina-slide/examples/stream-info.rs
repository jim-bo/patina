//! Open many streamed slides and print what each is:
//! `cargo run -p patina-slide --example stream-info < addresses.txt > opened.tsv`
//!
//! One address a line in; a line of tabs for each out, in the order they
//! finish: address, seconds, `OK`, width, height, smaller levels, microns per
//! pixel (or nothing), channels (`rgb`, or names with `|` between them) and
//! bytes. A slide that does not open has `FAIL` and why. Set
//! `PATINA_STREAM_CACHE=off` when the disk is small.

use std::io::BufRead;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use patina_slide::{ByteSource, HttpSource};
use patina_types::Channels;

/// Slides opened at once: few enough not to trouble a public server.
const AT_ONCE: usize = 8;

fn what(url: &str) -> Result<String, String> {
    let source = Arc::new(HttpSource::open(url).map_err(|e| e.to_string())?);
    let bytes = source.len();
    let slide = patina_slide::open_source(source).map_err(|e| e.to_string())?;
    let info = slide.info();
    let channels = match &info.channels {
        Channels::Multi { channels, .. } => channels
            .iter()
            .map(|c| c.name.as_str())
            .collect::<Vec<_>>()
            .join("|"),
        Channels::Rgb => "rgb".into(),
    };
    Ok(format!(
        "OK\t{}\t{}\t{}\t{}\t{}\t{bytes}",
        info.levels[0].width,
        info.levels[0].height,
        info.levels.len() - 1,
        info.microns_per_pixel
            .map_or_else(String::new, |m| m.to_string()),
        channels.replace(['\t', '\n'], " "),
    ))
}

fn main() {
    let urls = Mutex::new(std::io::BufReader::new(std::io::stdin()).lines());
    let next = || urls.lock().ok()?.next()?.ok();
    std::thread::scope(|s| {
        for _ in 0..AT_ONCE {
            s.spawn(|| {
                while let Some(url) = next() {
                    let start = Instant::now();
                    let line = what(&url)
                        .unwrap_or_else(|e| format!("FAIL\t{}", e.replace(['\t', '\n'], " ")));
                    println!("{url}\t{:.1}\t{line}", start.elapsed().as_secs_f32());
                }
            });
        }
    });
}
