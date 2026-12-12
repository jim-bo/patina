//! Format-support matrix: opens every slide of the public test corpus through
//! `patina_slide::open` (wsi-rs) and reads a few tiles from each.
//!
//! `scripts/fetch-corpus.py` downloads the corpus and writes `index.json`;
//! point `PATINA_CORPUS_DIR` at its folder. The test is skipped when the
//! variable is unset, so `cargo test` works offline.
//!
//! Each slide's result is checked against the manifest's `expect`:
//! `pass` must open and read, `fail` must be rejected (a format wsi-rs does
//! not read yet; if it starts working the test says so and the manifest
//! should change), `unknown` is only reported. A markdown table is written to
//! `PATINA_CORPUS_REPORT` (default `target/corpus-report.md`) and printed.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::Instant;

use patina_core::{SlideInfo, TileData, TileKey, TileSource};
use serde::Deserialize;

#[derive(Deserialize)]
struct Index {
    tier: String,
    slides: Vec<Entry>,
}

#[derive(Deserialize)]
struct Entry {
    id: String,
    format: String,
    codec: Option<String>,
    expect: String,
    path: Option<PathBuf>,
    bytes: Option<u64>,
    error: Option<String>,
}

enum Outcome {
    /// Not on disk; the fetch script recorded why.
    Missing(String),
    Pass(Summary),
    Fail(String),
}

struct Summary {
    info: SlideInfo,
    open_ms: f64,
    tiles_read: usize,
    associated_ok: usize,
}

fn corpus_dir() -> Option<PathBuf> {
    match std::env::var_os("PATINA_CORPUS_DIR") {
        Some(p) => Some(p.into()),
        None => {
            eprintln!("PATINA_CORPUS_DIR not set; skipping corpus test");
            None
        }
    }
}

fn read(source: &dyn TileSource, key: TileKey) -> Result<Vec<u8>, String> {
    let info = source.info();
    let tile = pollster::block_on(source.tile(key)).map_err(|e| format!("tile {key:?}: {e}"))?;
    let (_, _, w, h) = info
        .tile_bounds(key)
        .ok_or_else(|| format!("tile {key:?} outside level"))?;
    if (tile.width, tile.height) != (w, h) {
        return Err(format!(
            "tile {key:?} is {}x{}, expected {w}x{h}",
            tile.width, tile.height
        ));
    }
    match tile.data {
        TileData::Rgba8(px) if px.len() == w as usize * h as usize * 4 => Ok(px),
        TileData::Rgba8(px) => Err(format!("tile {key:?} has {} bytes", px.len())),
        // Encoded and multi-channel tiles are not RGBA display tiles.
        #[allow(unreachable_patterns)]
        _ => Err(format!("tile {key:?} is not decoded RGBA")),
    }
}

/// Open a slide and read, on every level, the first, centre and last tile.
fn check(path: &Path) -> Result<Summary, String> {
    let start = Instant::now();
    let source = patina_slide::open(path).map_err(|e| format!("open: {e}"))?;
    let open_ms = start.elapsed().as_secs_f64() * 1e3;
    let info = source.info().clone();

    if info.width() == 0 || info.height() == 0 {
        return Err("level 0 is empty".into());
    }
    if info.levels[0].downsample != 1.0 {
        return Err(format!(
            "level 0 downsample is {}",
            info.levels[0].downsample
        ));
    }
    if info
        .levels
        .windows(2)
        .any(|p| p[1].downsample <= p[0].downsample)
    {
        return Err("downsamples do not increase".into());
    }

    let mut tiles_read = 0;
    let mut any_detail = false;
    for level in 0..info.levels.len() as u32 {
        let (cols, rows) = info.tile_grid(level).ok_or("no tile grid")?;
        for (c, r) in [(0, 0), (cols / 2, rows / 2), (cols - 1, rows - 1)] {
            let px = read(source.as_ref(), TileKey::new(level, c, r))?;
            tiles_read += 1;
            any_detail |= px.chunks(4).any(|p| p != &px[..4]);
        }
    }
    if !any_detail {
        return Err("every tile read is a single flat colour".into());
    }

    // Past the grid must be an error, not a panic.
    let (cols, _) = info.tile_grid(0).ok_or("no tile grid")?;
    if pollster::block_on(source.tile(TileKey::new(0, cols, 0))).is_ok() {
        return Err("a tile past the grid was returned".into());
    }

    let mut associated_ok = 0;
    for name in &info.associated {
        match pollster::block_on(source.associated(name)) {
            Ok(_) => associated_ok += 1,
            Err(e) => eprintln!("  associated image {name:?} failed: {e}"),
        }
    }

    Ok(Summary {
        info,
        open_ms,
        tiles_read,
        associated_ok,
    })
}

fn cell(s: &str) -> String {
    let s = s.replace('|', "\\|").replace('\n', " ");
    if s.chars().count() > 140 {
        format!("{}…", s.chars().take(140).collect::<String>())
    } else {
        s
    }
}

#[test]
fn corpus_format_matrix() {
    let Some(dir) = corpus_dir() else { return };
    let index_path = dir.join("index.json");
    let text = std::fs::read_to_string(&index_path)
        .unwrap_or_else(|e| panic!("read {}: {e}", index_path.display()));
    let index: Index = serde_json::from_str(&text).expect("parse index.json");

    let mut report = String::new();
    writeln!(
        report,
        "# Format-support matrix\n\nwsi-rs via `patina_slide::open`, corpus tier `{}`.\n",
        index.tier
    )
    .unwrap();
    writeln!(
        report,
        "| Slide | Format | Codec | Size | Expected | Result | Levels | Level 0 | MPP | Associated | Open | Notes |"
    )
    .unwrap();
    writeln!(report, "|---|---|---|---|---|---|---|---|---|---|---|---|").unwrap();

    let mut problems = Vec::new();
    for e in &index.slides {
        eprintln!("== {} ({})", e.id, e.format);
        let outcome = match (&e.path, &e.error) {
            (Some(p), _) => match check(p) {
                Ok(s) => Outcome::Pass(s),
                Err(msg) => Outcome::Fail(msg),
            },
            (None, err) => Outcome::Missing(err.clone().unwrap_or_else(|| "missing".into())),
        };

        let size = e
            .bytes
            .map(|b| format!("{:.1} MB", b as f64 / 1e6))
            .unwrap_or_default();
        let codec = e.codec.clone().unwrap_or_default();
        let row = match &outcome {
            Outcome::Pass(s) => format!(
                "| {} | {} | {} | {} | {} | ✅ pass | {} | {}×{} | {} | {}/{} | {:.0} ms | {} tiles read{} |",
                e.id,
                cell(&e.format),
                codec,
                size,
                e.expect,
                s.info.levels.len(),
                s.info.width(),
                s.info.height(),
                s.info
                    .microns_per_pixel
                    .map(|m| format!("{m:.3}"))
                    .unwrap_or_else(|| "–".into()),
                s.associated_ok,
                s.info.associated.len(),
                s.open_ms,
                s.tiles_read,
                s.info
                    .vendor
                    .as_deref()
                    .map(|v| format!(", vendor {v}"))
                    .unwrap_or_default(),
            ),
            Outcome::Fail(msg) => format!(
                "| {} | {} | {} | {} | {} | ❌ fail | | | | | | {} |",
                e.id,
                cell(&e.format),
                codec,
                size,
                e.expect,
                cell(msg)
            ),
            Outcome::Missing(msg) => format!(
                "| {} | {} | {} | | {} | ⚠️ {} | | | | | | |",
                e.id,
                cell(&e.format),
                codec,
                e.expect,
                cell(msg)
            ),
        };
        eprintln!("{row}");
        writeln!(report, "{row}").unwrap();

        match (&outcome, e.expect.as_str()) {
            (Outcome::Fail(msg), "pass") => {
                problems.push(format!("{}: expected to pass, failed: {msg}", e.id))
            }
            (Outcome::Pass(_), "fail") => problems.push(format!(
                "{}: expected to fail but now passes; set expect = \"pass\" in test-corpus/corpus.toml",
                e.id
            )),
            (Outcome::Missing(msg), "pass") if std::env::var_os("PATINA_CORPUS_STRICT").is_some() => {
                problems.push(format!("{}: {msg}", e.id))
            }
            _ => {}
        }
    }

    let report_path = std::env::var_os("PATINA_CORPUS_REPORT")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/corpus-report.md")
        });
    if let Some(parent) = report_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    std::fs::write(&report_path, &report).expect("write report");
    println!("{report}");
    eprintln!("report written to {}", report_path.display());

    assert!(
        problems.is_empty(),
        "corpus mismatches:\n  {}",
        problems.join("\n  ")
    );
}
