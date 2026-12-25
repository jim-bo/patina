//! Evaluate the overview ink pass on a set of real slides.
//!
//! ```text
//! cargo run --release -p patina-phi --example ink_eval -- fetch MANIFEST.toml|KEYS.txt CACHE
//! cargo run --release -p patina-phi --example ink_eval -- run MANIFEST.toml CACHE [OUT]
//! ```
//!
//! `fetch` streams each slide (from a manifest, or a list of `tcga-2-open`
//! keys, `s3://`/`https://` URLs or full local paths, one per line) and keeps its overview in
//! CACHE as `<slide>.png` with `<slide>.json` (micrometres per overview
//! pixel), so later runs read no slide again. `run` prints, for each slide in
//! the manifest (see `crates/patina-phi/eval/ink-tcga.toml`), the marks the
//! ink pass finds with their class and size in mm next to the slide's
//! labels, whether that meets the target, and with OUT draws the boxes on a
//! copy of each overview.

use std::path::Path;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let r = match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["fetch", keys, cache] => fetch(Path::new(keys), Path::new(cache)),
        ["run", manifest, cache] => run(Path::new(manifest), Path::new(cache), None),
        ["run", manifest, cache, out] => {
            run(Path::new(manifest), Path::new(cache), Some(Path::new(out)))
        }
        _ => Err(
            "usage: ink_eval fetch MANIFEST.toml|KEYS.txt CACHE | run MANIFEST.toml CACHE [OUT]"
                .into(),
        ),
    };
    if let Err(e) = r {
        eprintln!("{e}");
        std::process::exit(1);
    }
}

/// The slide's name: the file name up to its first dot.
fn slide_name(key: &str) -> String {
    let file = key.rsplit('/').next().unwrap_or(key);
    file.split('.').next().unwrap_or(file).to_owned()
}

fn url(key: &str) -> String {
    if key.contains("://") || key.starts_with('/') {
        key.to_owned()
    } else {
        format!("s3://tcga-2-open/{key}")
    }
}

fn fetch(list: &Path, cache: &Path) -> Result<(), String> {
    let text = std::fs::read_to_string(list).map_err(|e| format!("{}: {e}", list.display()))?;
    std::fs::create_dir_all(cache).map_err(|e| e.to_string())?;
    let keys: Vec<String> = if list.extension().is_some_and(|e| e == "toml") {
        let m: Manifest = toml::from_str(&text).map_err(|e| e.to_string())?;
        m.slide.into_iter().map(|s| s.key).collect()
    } else {
        text.lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .map(str::to_owned)
            .collect()
    };
    let next = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|s| {
        for _ in 0..8 {
            s.spawn(|| {
                loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(key) = keys.get(i) else { break };
                    let name = slide_name(key);
                    if cache.join(format!("{name}.png")).exists() {
                        continue;
                    }
                    match fetch_one(key, cache, &name) {
                        Ok(um) => eprintln!("{name}: {um:.1} um/px"),
                        Err(e) => eprintln!("{name}: {e}"),
                    }
                }
            });
        }
    });
    Ok(())
}

fn fetch_one(key: &str, cache: &Path, name: &str) -> Result<f64, String> {
    let src = patina_slide::open(Path::new(&url(key))).map_err(|e| e.to_string())?;
    let mpp = src.info().microns_per_pixel;
    let (img, down, _) = patina_phi::images::overview(src.as_ref()).ok_or("no RGB overview")?;
    let um = mpp.map(|m| m * down);
    let out = image::RgbImage::from_raw(img.width, img.height, img.pixels).ok_or("bad size")?;
    out.save(cache.join(format!("{name}.png")))
        .map_err(|e| e.to_string())?;
    let meta = serde_json::json!({ "key": key, "um_per_px": um, "mpp": mpp, "down": down });
    std::fs::write(cache.join(format!("{name}.json")), meta.to_string())
        .map_err(|e| e.to_string())?;
    Ok(um.unwrap_or(f64::NAN))
}

#[derive(serde::Deserialize)]
struct Manifest {
    slide: Vec<Entry>,
}

#[derive(serde::Deserialize)]
struct Entry {
    id: String,
    key: String,
    /// `clean`, `dye`, `pen` or `writing`.
    label: String,
    /// A ring (or long arc) drawn round tissue.
    #[serde(default)]
    ring: bool,
    /// Pen or writing are both right.
    #[serde(default)]
    either: bool,
}

/// One mark as the pass reports it: class and box in overview pixels.
struct Mark {
    class: &'static str,
    bbox: [f32; 4],
    ring: bool,
}

/// The ink pass under test.
fn marks(img: &patina_phi::images::Rgb, um: Option<f64>) -> (Vec<Mark>, usize) {
    use patina_phi::ink::{ASSUMED_MPP, InkClass, ink_marks};
    // As the check does: an unknown pixel size reads as a 40x scan's
    // overview (see `patina_phi::ink::ASSUMED_MPP`).
    let um = um.unwrap_or(ASSUMED_MPP * 128.0);
    let all = ink_marks(img, um);
    let specks = all.iter().filter(|m| m.class == InkClass::Speck).count();
    (
        all.into_iter()
            .map(|m| Mark {
                class: match m.class {
                    InkClass::Speck => "speck",
                    InkClass::PenMark => "pen",
                    InkClass::Writing => "writing",
                },
                bbox: m.bbox,
                ring: m.ring,
            })
            .collect(),
        specks,
    )
}

/// Whether a class puts a question on the review sheet.
fn asks(class: &str) -> bool {
    class != "speck"
}

fn run(manifest: &Path, cache: &Path, out: Option<&Path>) -> Result<(), String> {
    let text =
        std::fs::read_to_string(manifest).map_err(|e| format!("{}: {e}", manifest.display()))?;
    let m: Manifest = toml::from_str(&text).map_err(|e| e.to_string())?;
    if let Some(o) = out {
        std::fs::create_dir_all(o).map_err(|e| e.to_string())?;
    }
    let mut table = String::new();
    macro_rules! say {
        ($($t:tt)*) => {{
            let l = format!($($t)*);
            println!("{l}");
            table.push_str(&l);
            table.push('\n');
        }};
    }
    say!("| slide | label | questions | specks | marks (class w x h mm) | target |");
    say!("|---|---|---|---|---|---|");
    let (mut met, mut total_q, mut clean_q) = (0, 0, 0);
    for e in &m.slide {
        let meta: serde_json::Value = std::fs::read_to_string(cache.join(format!("{}.json", e.id)))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        let um = meta["um_per_px"].as_f64();
        let Ok(img) = image::open(cache.join(format!("{}.png", e.id))) else {
            say!("| {} | {} | not cached | | | |", e.id, e.label);
            continue;
        };
        let mut img = img.to_rgb8();
        let rgb = patina_phi::images::Rgb {
            width: img.width(),
            height: img.height(),
            pixels: img.as_raw().clone(),
        };
        let (found, specks) = marks(&rgb, um);
        let mm = |px: f32| um.map_or(f64::NAN, |u| f64::from(px) * u / 1000.0);
        let questions = found.iter().filter(|k| asks(k.class)).count();
        total_q += questions;
        let writing = found
            .iter()
            .any(|k| k.class == "writing" || k.class == "text");
        let big = |k: &Mark| mm((k.bbox[2] - k.bbox[0]).max(k.bbox[3] - k.bbox[1])) >= 8.0;
        // A ring is found when a mark is classed as one, or a pen mark at
        // least 8 mm long covers it.
        let ring_found = found.iter().any(|k| asks(k.class) && (k.ring || big(k)));
        let ok = match e.label.as_str() {
            "clean" => questions == 0,
            "dye" => !writing,
            "pen" => questions > 0 && (!e.ring || ring_found) && (e.either || !writing),
            "writing" => writing,
            _ => false,
        };
        if e.label == "clean" {
            clean_q += questions;
        }
        met += usize::from(ok);
        let desc: Vec<String> = found
            .iter()
            .filter(|k| asks(k.class))
            .map(|k| {
                format!(
                    "{}{} {:.1}x{:.1}",
                    k.class,
                    if k.ring { " (ring)" } else { "" },
                    mm(k.bbox[2] - k.bbox[0]),
                    mm(k.bbox[3] - k.bbox[1])
                )
            })
            .collect();
        let label = format!(
            "{}{}{}",
            e.label,
            if e.ring { " +ring" } else { "" },
            if e.either { " (or writing)" } else { "" }
        );
        say!(
            "| {} | {label} | {questions} | {specks} | {} | {} |",
            e.id,
            desc.join("; "),
            if ok { "met" } else { "MISSED" }
        );
        if let Some(o) = out {
            let (w, h) = (img.width(), img.height());
            for k in &found {
                let c = match k.class {
                    "speck" => image::Rgb([255, 200, 0]),
                    "pen" | "ink" => image::Rgb([255, 0, 0]),
                    _ => image::Rgb([0, 200, 0]),
                };
                let [l, t, r, btm] = k.bbox.map(|v| v as u32);
                let (r, btm) = (r.min(w).max(l + 1) - 1, btm.min(h).max(t + 1) - 1);
                for x in l..=r {
                    img.put_pixel(x, t.min(h - 1), c);
                    img.put_pixel(x, btm, c);
                }
                for y in t..=btm {
                    img.put_pixel(l.min(w - 1), y, c);
                    img.put_pixel(r, y, c);
                }
            }
            img.save(o.join(format!("{}.png", e.id)))
                .map_err(|e| e.to_string())?;
        }
    }
    say!(
        "\n{met} of {} slides meet the target; {total_q} questions in all, {clean_q} on clean slides.",
        m.slide.len()
    );
    if let Some(o) = out {
        std::fs::write(o.join("table.md"), table).map_err(|e| e.to_string())?;
    }
    Ok(())
}
