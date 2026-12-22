//! Evaluate the multiplex ink pass on real slides with simulated writing.
//!
//! ```text
//! cargo run --release -p patina-phi --example multiplex_ink -- fetch SLIDES.txt CACHE
//! cargo run --release -p patina-phi --example multiplex_ink -- run SLIDES.txt CACHE FONTS SEED [OUT] [--channels N]
//! ```
//!
//! `fetch` reads each slide of a list (`NAME URL`, one per line) and keeps
//! its overview in CACHE as `NAME.f32` (every channel, 32-bit little-endian)
//! with `NAME.json`, so later runs read no slide again.
//!
//! `run` checks each slide as it is (a clean control), then with made-up
//! writing and rings in several inks (see `patina_phi::multiplex_writing`),
//! in the handwriting fonts (`.ttf`) of the folder FONTS, and prints what
//! the ink pass finds. The same SEED draws the same marks. With OUT it saves
//! a picture of each case. With `--channels N` each slide keeps its first
//! channel and N - 1 others picked by the SEED, as on a small panel.

use std::path::Path;

use patina_phi::images::Planes;
use patina_phi::ink::{InkClass, InkMark};
use patina_phi::multiplex_ink::{Seen, look, marks as sort};
use patina_phi::multiplex_writing::{Drawn, Marker, Random, Shape, Side, draw, wavelengths};

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let mut channels = None;
    if let Some(at) = args.iter().position(|a| a == "--channels") {
        channels = args.get(at + 1).and_then(|n| n.parse().ok());
        args.drain(at..(at + 2).min(args.len()));
    }
    let r = match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["fetch", list, cache] => fetch(Path::new(list), Path::new(cache)),
        ["run", list, cache, fonts, seed] => run(list, cache, fonts, seed, channels, None),
        ["run", list, cache, fonts, seed, out] => run(list, cache, fonts, seed, channels, Some(out)),
        _ => Err(
            "usage: multiplex_ink fetch SLIDES.txt CACHE | run SLIDES.txt CACHE FONTS SEED [OUT] [--channels N]"
                .into(),
        ),
    };
    if let Err(e) = r {
        eprintln!("{e}");
        std::process::exit(1);
    }
}

/// The slides of a list: name and URL.
fn slides(list: &Path) -> Result<Vec<(String, String)>, String> {
    let text = std::fs::read_to_string(list).map_err(|e| format!("{}: {e}", list.display()))?;
    Ok(text
        .lines()
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| l.trim().split_once(char::is_whitespace))
        .map(|(n, u)| (n.to_owned(), u.trim().to_owned()))
        .collect())
}

fn fetch(list: &Path, cache: &Path) -> Result<(), String> {
    std::fs::create_dir_all(cache).map_err(|e| e.to_string())?;
    let slides = slides(list)?;
    let next = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| {
                while let Some((name, url)) =
                    slides.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
                {
                    if cache.join(format!("{name}.json")).exists() {
                        continue;
                    }
                    match fetch_one(name, url, cache) {
                        Ok(what) => eprintln!("{name}: {what}"),
                        Err(e) => eprintln!("{name}: {e}"),
                    }
                }
            });
        }
    });
    Ok(())
}

fn fetch_one(name: &str, url: &str, cache: &Path) -> Result<String, String> {
    let src = patina_slide::open(Path::new(url)).map_err(|e| e.to_string())?;
    let info = src.info();
    let names: Vec<String> = match &info.channels {
        patina_core::Channels::Multi { channels, .. } => {
            channels.iter().map(|c| c.name.clone()).collect()
        }
        patina_core::Channels::Rgb => return Err("not multichannel".into()),
    };
    let (img, down) =
        patina_phi::images::channel_overview(src.as_ref()).ok_or("no channel overview")?;
    let um = info.microns_per_pixel.map(|m| m * down);
    let bytes: Vec<u8> = img
        .planes
        .iter()
        .flatten()
        .flat_map(|v| v.to_le_bytes())
        .collect();
    std::fs::write(cache.join(format!("{name}.f32")), bytes).map_err(|e| e.to_string())?;
    let meta = serde_json::json!({
        "url": url, "width": img.width, "height": img.height,
        "um_per_px": um, "channels": names,
    });
    std::fs::write(cache.join(format!("{name}.json")), meta.to_string())
        .map_err(|e| e.to_string())?;
    Ok(format!(
        "{} x {} px, {} channels, {um:?} um/px",
        img.width,
        img.height,
        names.len()
    ))
}

/// One slide's overview from the cache, at about 20 um per pixel or
/// coarser: image, um per pixel, channel names.
fn cached(cache: &Path, name: &str) -> Result<(Planes, f64, Vec<String>), String> {
    let meta = std::fs::read(cache.join(format!("{name}.json"))).map_err(|e| e.to_string())?;
    let meta: serde_json::Value = serde_json::from_slice(&meta).map_err(|e| e.to_string())?;
    let bytes = std::fs::read(cache.join(format!("{name}.f32"))).map_err(|e| e.to_string())?;
    let (w, h) = (
        meta["width"].as_u64().unwrap_or(0) as u32,
        meta["height"].as_u64().unwrap_or(0) as u32,
    );
    let um = meta["um_per_px"].as_f64().ok_or("no pixel size")?;
    let names: Vec<String> = meta["channels"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|c| c.as_str().unwrap_or("").to_owned())
        .collect();
    let samples: Vec<f32> = bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| f32::from_le_bytes(*b))
        .collect();
    let planes = samples
        .chunks_exact((w * h) as usize)
        .map(<[f32]>::to_vec)
        .collect();
    let k = ((22.0 / um).floor() as u32).max(1);
    let img = Planes {
        width: w,
        height: h,
        planes,
    };
    Ok((img.shrink(k), um * f64::from(k), names))
}

/// The camera's level without light: the lowest value of the darkest
/// channel, or 0 when the background was taken off.
fn dark_level(img: &Planes) -> f32 {
    let mut lows: Vec<f32> = img
        .planes
        .iter()
        .map(|p| {
            let mut v: Vec<f32> = p.iter().step_by(5).copied().filter(|v| *v > 0.0).collect();
            v.sort_unstable_by(f32::total_cmp);
            v.get(v.len() / 1000).copied().unwrap_or(0.0)
        })
        .collect();
    lows.sort_unstable_by(f32::total_cmp);
    let low = lows.first().copied().unwrap_or(0.0);
    if low < 50.0 { 0.0 } else { low * 0.9 }
}

/// Share of the drawn ink that marks of the wanted classes box, leaving out
/// boxes far bigger than the mark.
fn covered(d: &Drawn, marks: &[InkMark], w: usize, writing_only: bool) -> f32 {
    let area = |b: [f32; 4]| (b[2] - b[0]) * (b[3] - b[1]);
    let boxes: Vec<[f32; 4]> = marks
        .iter()
        .filter(|m| match m.class {
            InkClass::Writing => true,
            InkClass::PenMark => !writing_only,
            InkClass::Speck => false,
        })
        .map(|m| m.bbox)
        .filter(|b| area(*b) <= 4.0 * area(d.bbox))
        .collect();
    let (mut all, mut hit) = (0.0, 0.0);
    for (i, v) in d.ink.iter().enumerate().filter(|(_, v)| **v > 0.0) {
        let (x, y) = ((i % w) as f32, (i / w) as f32);
        all += v;
        if boxes
            .iter()
            .any(|b| x >= b[0] && x <= b[2] && y >= b[1] && y <= b[3])
        {
            hit += v;
        }
    }
    hit / f32::max(all, 1e-6)
}

fn run(
    list: &str,
    cache: &str,
    fonts: &str,
    seed: &str,
    channels: Option<usize>,
    out: Option<&str>,
) -> Result<(), String> {
    let slides = slides(Path::new(list))?;
    let seed: u64 = seed.parse().map_err(|_| "SEED is a number")?;
    let mut files: Vec<_> = std::fs::read_dir(fonts)
        .map_err(|e| format!("{fonts}: {e}"))?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "ttf"))
        .collect();
    files.sort();
    let fonts: Vec<ab_glyph::FontArc> = files
        .iter()
        .filter_map(|p| ab_glyph::FontArc::try_from_vec(std::fs::read(p).ok()?).ok())
        .collect();
    if fonts.is_empty() {
        return Err("no .ttf fonts".into());
    }
    if let Some(o) = out {
        std::fs::create_dir_all(o).map_err(|e| e.to_string())?;
    }
    let next = std::sync::atomic::AtomicUsize::new(0);
    let lines = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| {
                loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some((name, _)) = slides.get(i) else {
                        break;
                    };
                    let seed = seed.wrapping_mul(1000) + i as u64;
                    match one_slide(Path::new(cache), name, &fonts, seed, channels, out) {
                        Ok(l) => lines.lock().expect("lock").extend(l),
                        Err(e) => eprintln!("{name}: {e}"),
                    }
                }
            });
        }
    });
    let mut lines = lines.into_inner().expect("lock");
    lines.sort_by(|a: &Line, b| (&a.kind, &a.slide).cmp(&(&b.kind, &b.slide)));
    println!(
        "{:<16} {:<18} {:>6} {:>6} {:>7} {:>7} {:>6} {:>6}  text",
        "slide", "case", "letter", "tissue", "writing", "any ink", "+write", "+pen"
    );
    let mut sums: std::collections::BTreeMap<&str, [usize; 5]> = std::collections::BTreeMap::new();
    for l in &lines {
        println!(
            "{:<16} {:<18} {:>6.1} {:>6.2} {:>7.2} {:>7.2} {:>6} {:>6}  {}",
            l.slide,
            l.kind,
            l.letter,
            l.tissue,
            l.writing,
            l.any,
            l.extra_writing,
            l.extra_pen,
            l.text
        );
        let t = sums.entry(&l.kind).or_default();
        t[0] += 1;
        t[1] += usize::from(l.writing >= 0.5);
        t[2] += usize::from(l.any >= 0.5);
        t[3] += l.extra_writing;
        t[4] += l.extra_pen;
    }
    println!(
        "\ncase: slides, found as writing, found as any ink, other writing boxes, other pen boxes"
    );
    for (k, t) in sums {
        println!(
            "{k:<18} {:>3} {:>3} {:>3} {:>4} {:>4}",
            t[0], t[1], t[2], t[3], t[4]
        );
    }
    Ok(())
}

struct Line {
    slide: String,
    kind: String,
    text: String,
    letter: f64,
    tissue: f32,
    writing: f32,
    any: f32,
    extra_writing: usize,
    extra_pen: usize,
}

fn one_slide(
    cache: &Path,
    name: &str,
    fonts: &[ab_glyph::FontArc],
    seed: u64,
    channels: Option<usize>,
    out: Option<&str>,
) -> Result<Vec<Line>, String> {
    let (mut clean, um, names) = cached(cache, name)?;
    let mut nm = wavelengths(&names);
    if let Some(n) = channels {
        let mut rng = Random(seed * 7919 + name.bytes().map(u64::from).sum::<u64>());
        while clean.planes.len() > n.max(1) {
            let drop = 1 + rng.below(clean.planes.len() - 1);
            clean.planes.remove(drop);
            nm.remove(drop);
        }
    }
    let dark = dark_level(&clean);
    let mut cases = vec![None];
    cases.extend(Marker::ALL.map(|m| Some((m, Side::Front, Shape::Writing))));
    cases.push(Some((Marker::Black, Side::Back, Shape::Writing)));
    cases.push(Some((Marker::Black, Side::Front, Shape::Ring)));
    cases.push(Some((Marker::Blue, Side::Front, Shape::Ring)));
    let mut lines = Vec::new();
    for (i, case) in cases.into_iter().enumerate() {
        let mut img = clean.clone();
        let mut rng = Random(seed * 100 + i as u64);
        let font = &fonts[(seed as usize + i) % fonts.len()];
        let mut kind = "clean".to_owned();
        let mut drawn = None;
        if let Some((marker, side, shape)) = case {
            kind = format!(
                "{} {}{}",
                if shape == Shape::Ring {
                    "ring"
                } else {
                    "write"
                },
                marker.as_str(),
                if side == Side::Back { " back" } else { "" }
            );
            drawn = draw(&mut img, um, &nm, dark, font, marker, side, shape, &mut rng);
            if drawn.is_none() {
                continue;
            }
        }
        let Some(seen) = look(&img, um) else { continue };
        let marks = sort(&seen);
        let w = img.width as usize;
        let count = |class| {
            marks
                .iter()
                .filter(|m| m.class == class)
                .filter(|m| {
                    drawn.as_ref().is_none_or(|d| {
                        let (a, b) = (m.bbox, d.bbox);
                        a[2] < b[0] || b[2] < a[0] || a[3] < b[1] || b[3] < a[1]
                    })
                })
                .count()
        };
        if let Some(o) = out {
            let file = Path::new(o).join(format!("{name}-{}.png", kind.replace(' ', "-")));
            picture(&img, &seen, &marks, drawn.as_ref(), &file)?;
        }
        lines.push(Line {
            slide: name.to_owned(),
            text: drawn.as_ref().map_or(String::new(), |d| d.text.clone()),
            letter: drawn.as_ref().map_or(0.0, |d| d.letter_mm),
            tissue: drawn.as_ref().map_or(0.0, |d| d.on_tissue),
            writing: drawn.as_ref().map_or(0.0, |d| covered(d, &marks, w, true)),
            any: drawn.as_ref().map_or(0.0, |d| covered(d, &marks, w, false)),
            extra_writing: count(InkClass::Writing),
            extra_pen: count(InkClass::PenMark),
            kind,
        });
    }
    Ok(lines)
}

/// The middle channel beside what the pass sees (blue: darker together,
/// yellow: brighter together, purple: darker in half, dark green: glass), with the marks boxed
/// (green writing, red pen) and the drawn mark's box in white.
fn picture(
    img: &Planes,
    seen: &Seen,
    marks: &[InkMark],
    drawn: Option<&Drawn>,
    file: &Path,
) -> Result<(), String> {
    let k = seen.shrink;
    let small = img.shrink(k);
    let (w, h) = (seen.width, seen.height);
    let logs: Vec<Vec<f32>> = small
        .planes
        .iter()
        .step_by((small.planes.len() / 9).max(1))
        .map(|p| {
            let mut v: Vec<f32> = p.iter().map(|v| (v + 20.0).ln()).collect();
            let mut s = v.clone();
            s.sort_unstable_by(f32::total_cmp);
            let (lo, hi) = (s[s.len() / 50], s[s.len() - 1 - s.len() / 200]);
            v.iter_mut()
                .for_each(|v| *v = (*v - lo) / (hi - lo).max(1e-6));
            v
        })
        .collect();
    let mut out = image::RgbImage::new(2 * w as u32 + 4, h as u32);
    for i in 0..w * h {
        let mut v: Vec<f32> = logs.iter().map(|p| p[i]).collect();
        v.sort_unstable_by(f32::total_cmp);
        let g = (v[v.len() / 2].clamp(0.0, 1.0) * 255.0) as u8;
        let (x, y) = ((i % w) as u32, (i / w) as u32);
        out.put_pixel(x, y, image::Rgb([g, g, g]));
        let c = if seen.dark[i] {
            [80, 140, 255]
        } else if seen.bright[i] {
            [255, 220, 0]
        } else if seen.some[i] {
            [150, 0, 150]
        } else if seen.glass[i] {
            [0, 50, 0]
        } else {
            [g / 3, g / 3, g / 3]
        };
        out.put_pixel(x + w as u32 + 4, y, image::Rgb(c));
    }
    let mut frame = |b: [f32; 4], c: [u8; 3]| {
        let b = b.map(|v| (v / k as f32) as u32);
        let (r, btm) = (b[2].min(w as u32 - 1), b[3].min(h as u32 - 1));
        for x in b[0]..=r {
            out.put_pixel(x, b[1].min(btm), image::Rgb(c));
            out.put_pixel(x, btm, image::Rgb(c));
        }
        for y in b[1]..=btm {
            out.put_pixel(b[0].min(r), y, image::Rgb(c));
            out.put_pixel(r, y, image::Rgb(c));
        }
    };
    if let Some(d) = drawn {
        frame(d.bbox, [255, 255, 255]);
    }
    for m in marks {
        match m.class {
            InkClass::Speck => {}
            InkClass::PenMark => frame(m.bbox, [255, 40, 40]),
            InkClass::Writing => frame(m.bbox, [0, 230, 0]),
        }
    }
    out.save(file).map_err(|e| e.to_string())
}
