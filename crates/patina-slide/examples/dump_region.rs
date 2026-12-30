//! Write a region of one pyramid level as raw RGB, for pixel comparisons with
//! other readers (`scripts/compare-openslide.py`).
//!
//!     dump_region SLIDE --info
//!         print the pyramid as JSON: {"tile_size", "rgb", "levels": [{width, height, downsample}]}
//!     dump_region SLIDE LEVEL X Y W H OUT
//!         write W x H pixels from (X, Y) of LEVEL (level coordinates) to OUT
//!         as RGB bytes; pixels outside the level are white
//!
//! Several regions can be written in one run (one slide open) by giving
//! `-` for LEVEL and reading "LEVEL X Y W H OUT" lines on stdin.
use std::io::BufRead;

use patina_types::{TileData, TileKey, TileSource};

fn region(
    slide: &dyn TileSource,
    level: u32,
    x0: u64,
    y0: u64,
    w: u64,
    h: u64,
) -> Result<Vec<u8>, String> {
    let info = slide.info();
    let lv = info.levels.get(level as usize).ok_or("no such level")?;
    let ts = u64::from(info.tile_size);
    let mut out = vec![255u8; (w * h * 3) as usize];
    let (x1, y1) = ((x0 + w).min(lv.width), (y0 + h).min(lv.height));
    if x1 <= x0 || y1 <= y0 {
        return Ok(out);
    }
    for ty in y0 / ts..=(y1 - 1) / ts {
        for tx in x0 / ts..=(x1 - 1) / ts {
            let key = TileKey::new(level, tx, ty);
            let tile = pollster::block_on(slide.tile(key)).map_err(|e| format!("{key:?}: {e}"))?;
            let TileData::Rgba8(px) = &tile.data else {
                return Err(format!("{key:?}: not an RGBA tile"));
            };
            let tw = u64::from(tile.width);
            let (bx, by) = (tx * ts, ty * ts);
            for y in y0.max(by)..y1.min(by + u64::from(tile.height)) {
                for x in x0.max(bx)..x1.min(bx + tw) {
                    let s = (((y - by) * tw + (x - bx)) * 4) as usize;
                    let d = (((y - y0) * w + (x - x0)) * 3) as usize;
                    out[d..d + 3].copy_from_slice(&px[s..s + 3]);
                }
            }
        }
    }
    Ok(out)
}

fn run(slide: &dyn TileSource, args: &[&str]) -> Result<(), String> {
    let [level, x, y, w, h, out] = args else {
        return Err("want LEVEL X Y W H OUT".into());
    };
    let n = |s: &str| s.parse::<u64>().map_err(|e| format!("{s}: {e}"));
    let px = region(slide, n(level)? as u32, n(x)?, n(y)?, n(w)?, n(h)?)?;
    std::fs::write(out, px).map_err(|e| format!("{out}: {e}"))
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let Some(path) = a.first() else {
        eprintln!("usage: dump_region SLIDE (--info | LEVEL X Y W H OUT | -)");
        std::process::exit(2);
    };
    let slide = patina_slide::open(path).unwrap_or_else(|e| {
        eprintln!("{path}: {e}");
        std::process::exit(1);
    });
    let rest: Vec<&str> = a[1..].iter().map(String::as_str).collect();
    let result = match rest.as_slice() {
        ["--info"] => {
            let info = slide.info();
            let levels: Vec<_> = info
                .levels
                .iter()
                .map(|l| {
                    serde_json::json!({"width": l.width, "height": l.height, "downsample": l.downsample})
                })
                .collect();
            println!(
                "{}",
                serde_json::json!({"tile_size": info.tile_size, "rgb": info.channels.is_rgb(), "levels": levels})
            );
            Ok(())
        }
        ["-"] => {
            let mut r = Ok(());
            for line in std::io::stdin().lock().lines() {
                let line = line.unwrap_or_default();
                let parts: Vec<&str> = line.split_whitespace().collect();
                if parts.is_empty() {
                    continue;
                }
                match run(slide.as_ref(), &parts) {
                    Ok(()) => println!("ok"),
                    Err(e) => {
                        println!("error {e}");
                        r = Err(e);
                    }
                }
            }
            r
        }
        args => run(slide.as_ref(), args),
    };
    if let Err(e) = result {
        eprintln!("{e}");
        std::process::exit(1);
    }
}
