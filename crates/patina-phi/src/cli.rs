//! `patina phi`: check slides for PHI from the command line.

use std::path::PathBuf;

use crate::{Rules, evaluate, inventory};

const USAGE: &str = "Usage: patina phi check [options] SLIDE...
       patina phi inventory [--rules FILE] SLIDE
       patina phi models [--data-dir DIR]
       patina phi images --out DIR SLIDE

  check       check each slide's metadata, file name and images for PHI; print
              a summary, or the JSON report with --json. Exit status 0 when
              every slide has no findings, 1 when any is flagged, 2 on errors.
  inventory   list every field found in one slide, with the class its rule
              gives it and a masked value (for writing site rules)
  images      save the label, macro and overview as PNGs in DIR, to see
              what the check reads
  models      download the OCR models (ocrs, about 12 MB) from their upstream
              source, pinned and checked; needed to read label text

  --rules FILE   a site rules file (TOML, like rules/default.toml); its rules
                 come before the defaults and its [[pattern]]s are added.
                 `--rules submission` names the shipped rules for files a
                 de-identification pipeline made: any label, macro,
                 thumbnail or other image left in them is a finding
  --json         print the reports as JSON, one per line
  --out DIR      also write each report to DIR/<slide name>.phi.json
  --overview     also look for writing on the slide itself (slower)
  --no-ocr       do not read text on labels and macros, even with the models
  --data-dir DIR where the models are (default: PATINA_DATA_DIR, else the
                 platform's data folder, as for the analysis models)

Nothing is sent anywhere and the slides are not changed. Reports hold masked
excerpts only. See docs/phi.md.";

/// Run `patina phi` with its arguments (after `phi`); returns the exit code.
pub fn main(args: Vec<String>) -> i32 {
    let mut it = args.into_iter();
    let Some(cmd) = it.next() else {
        eprintln!("{USAGE}");
        return 2;
    };
    if matches!(cmd.as_str(), "-h" | "--help" | "help") {
        println!("{USAGE}");
        return 0;
    }
    let mut rules_file = None;
    let mut json = false;
    let mut out_dir = None;
    let mut overview = false;
    let mut ocr = true;
    let mut data_dir = crate::models::default_data_dir();
    let mut slides = Vec::new();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--rules" => rules_file = it.next(),
            "--json" => json = true,
            "--out" => out_dir = it.next().map(PathBuf::from),
            "--overview" => overview = true,
            "--no-ocr" => ocr = false,
            "--data-dir" => data_dir = it.next().map(PathBuf::from),
            "-h" | "--help" => {
                println!("{USAGE}");
                return 0;
            }
            s if s.starts_with("--") => {
                eprintln!("unknown option {s}\n\n{USAGE}");
                return 2;
            }
            _ => slides.push(PathBuf::from(a)),
        }
    }
    let rules = match rules_file {
        Some(f) => match Rules::load(&f) {
            Ok(r) => r,
            Err(err) => {
                eprintln!("{err}");
                return 2;
            }
        },
        None => Rules::default_rules(),
    };
    let ocr_dir = data_dir.as_deref().map(crate::models::ocrs_dir);
    if cmd == "models" {
        let Some(dir) = ocr_dir else {
            eprintln!("no data folder: give --data-dir");
            return 2;
        };
        return match crate::models::install_ocrs(&dir) {
            Ok(()) => {
                println!("OCR models in {}", dir.display());
                0
            }
            Err(err) => {
                eprintln!("{err}");
                2
            }
        };
    }
    if slides.is_empty() {
        eprintln!("no slides given\n\n{USAGE}");
        return 2;
    }
    let reader = match ocr_dir.filter(|d| ocr && crate::models::ocrs_installed(d)) {
        Some(d) => match crate::images::Ocrs::load(&d) {
            Ok(r) => Some(r),
            Err(err) => {
                eprintln!("OCR off: {err}");
                None
            }
        },
        None => {
            if ocr && cmd == "check" {
                eprintln!(
                    "note: OCR models not installed (`patina phi models`), so label and macro text is unread and each such image stays a finding"
                );
            }
            None
        }
    };
    let opts = crate::Options {
        rules: &rules,
        reader: reader.as_ref().map(|r| r as &dyn crate::images::TextReader),
        overview,
    };
    match cmd.as_str() {
        "check" => run_check(&slides, &opts, json, out_dir.as_deref()),
        "inventory" => run_inventory(&slides, &rules),
        "images" => run_images(&slides, out_dir.as_deref()),
        _ => {
            eprintln!("unknown command {cmd}\n\n{USAGE}");
            2
        }
    }
}

fn run_check(
    slides: &[PathBuf],
    opts: &crate::Options,
    json: bool,
    out: Option<&std::path::Path>,
) -> i32 {
    let mut code = 0;
    for s in slides {
        let streamed = s.to_str().is_some_and(patina_slide::is_stream_url);
        if !streamed && !s.exists() {
            eprintln!("{}: not found", s.display());
            code = 2;
            continue;
        }
        let started = std::time::Instant::now();
        let r = crate::check_with(s, opts);
        let took = started.elapsed();
        // Not a slide at all (N4): say so plainly and fail as a usage
        // error, rather than report the file as flagged with its own
        // path masked. The report still says flagged for anyone storing it.
        if r.format == "other" && !json {
            eprintln!(
                "{}: not a slide the PHI check can read (TIFF/SVS/NDPI, DICOM, MRXS, OME-Zarr or VMS)",
                s.display()
            );
            code = 2;
            continue;
        }
        if let Some(dir) = out {
            let name = s
                .file_name()
                .map_or_else(|| "slide".into(), |n| n.to_string_lossy().into_owned());
            let path = dir.join(format!("{name}.phi.json"));
            if let Err(err) = std::fs::create_dir_all(dir).and_then(|()| {
                std::fs::write(&path, serde_json::to_vec_pretty(&r).unwrap_or_default())
            }) {
                eprintln!("{}: {err}", path.display());
                code = 2;
            }
        }
        if json {
            println!("{}", serde_json::to_string(&r).unwrap_or_default());
        } else {
            println!(
                "{}: {} ({} findings, {} high; {} fields, {} unclassified; {:.2} s)",
                s.display(),
                r.status.as_str(),
                r.findings.len(),
                r.high(),
                r.counts.items,
                r.counts.unclassified,
                took.as_secs_f64()
            );
            for f in &r.findings {
                println!(
                    "  {:<6} {:<16} {}{}{}",
                    format!("{:?}", f.severity).to_lowercase(),
                    f.kind,
                    f.location,
                    f.excerpt
                        .as_deref()
                        .map(|e| format!("  {e}"))
                        .unwrap_or_default(),
                    if f.repeats > 1 {
                        format!("  (x{})", f.repeats)
                    } else {
                        String::new()
                    }
                );
            }
        }
        if r.format == "other" {
            code = 2;
        } else if r.status == crate::Status::Flagged && code == 0 {
            code = 1;
        }
    }
    code
}

fn run_inventory(slides: &[PathBuf], rules: &Rules) -> i32 {
    for s in slides {
        let (format, items) = inventory::scan(s);
        println!("{}: {format:?}, {} fields", s.display(), items.len());
        for i in &items {
            let class = rules
                .classify(&i.location)
                .map_or("unclassified".to_owned(), |r| {
                    format!("{:?}", r.class).to_lowercase()
                });
            let v = match &i.value {
                crate::ItemValue::Text(t) | crate::ItemValue::Number(t) => crate::detect::mask(t),
                crate::ItemValue::Image => "(image)".into(),
                crate::ItemValue::Binary(n) => format!("({n} bytes)"),
            };
            println!("  {class:<12} {}  {v}", i.location);
        }
        let (f, _) = evaluate(&items, rules);
        println!("  => {} findings", f.len());
    }
    0
}

fn run_images(slides: &[PathBuf], out: Option<&std::path::Path>) -> i32 {
    let Some(out) = out else {
        eprintln!("images needs --out DIR");
        return 2;
    };
    if let Err(err) = std::fs::create_dir_all(out) {
        eprintln!("{}: {err}", out.display());
        return 2;
    }
    let mut code = 0;
    for s in slides {
        let src = match patina_slide::open(s) {
            Ok(src) => src,
            Err(err) => {
                eprintln!("{}: {err}", s.display());
                code = 2;
                continue;
            }
        };
        let stem = s
            .file_name()
            .map_or_else(|| "slide".into(), |n| n.to_string_lossy().into_owned());
        let mut imgs: Vec<(String, crate::images::Rgb)> = src
            .info()
            .associated
            .iter()
            .filter_map(|n| {
                let t = pollster::block_on(src.associated(n)).ok()?;
                Some((n.clone(), crate::images::tile_rgb(&t)?))
            })
            .collect();
        if let Some((o, _, _)) = crate::images::overview(src.as_ref()) {
            imgs.push(("overview".into(), o));
        }
        for (name, img) in imgs {
            let path = out.join(format!("{stem}.{name}.png"));
            let res = image::RgbImage::from_raw(img.width, img.height, img.pixels)
                .ok_or_else(|| "bad image size".to_owned())
                .and_then(|i| i.save(&path).map_err(|e| e.to_string()));
            match res {
                Ok(()) => println!("{}", path.display()),
                Err(err) => {
                    eprintln!("{}: {err}", path.display());
                    code = 2;
                }
            }
        }
    }
    code
}

#[cfg(test)]
mod tests {
    /// N4: a file that is not a slide is a usage error (exit 2), not a
    /// flagged slide (exit 1).
    #[test]
    fn a_non_slide_is_an_error() {
        let d = tempfile::tempdir().unwrap();
        let script = d.path().join("run.sh");
        std::fs::write(&script, "#!/bin/sh\necho hi\n").unwrap();
        let args =
            |p: &std::path::Path| vec!["check".into(), "--no-ocr".into(), p.display().to_string()];
        assert_eq!(super::main(args(&script)), 2);
        let tif = d.path().join("plain.tif");
        crate::synth::write_tiff(&tif, &[crate::synth::Page::grey(8, 8, vec![])]).unwrap();
        assert_eq!(super::main(args(&tif)), 0);
    }
}
