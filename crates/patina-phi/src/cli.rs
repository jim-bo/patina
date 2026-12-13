//! `patina phi`: check slides for PHI from the command line.

use std::path::PathBuf;

use crate::{Rules, check, evaluate, inventory};

const USAGE: &str = "Usage: patina phi check [options] SLIDE...
       patina phi inventory [--rules FILE] SLIDE

  check       check each slide's metadata, file name and images for PHI; print
              a summary, or the JSON report with --json. Exit status 0 when
              every slide has no findings, 1 when any is flagged, 2 on errors.
  inventory   list every field found in one slide, with the class its rule
              gives it and a masked value (for writing site rules)

  --rules FILE   a site rules file (TOML, like rules/default.toml); its rules
                 come before the defaults and its [[pattern]]s are added
  --json         print the reports as JSON, one per line
  --out DIR      also write each report to DIR/<slide name>.phi.json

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
    let mut slides = Vec::new();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--rules" => rules_file = it.next(),
            "--json" => json = true,
            "--out" => out_dir = it.next().map(PathBuf::from),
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
        Some(f) => match std::fs::read_to_string(&f)
            .map_err(|e| format!("{f}: {e}"))
            .and_then(|t| Rules::with_site(&t))
        {
            Ok(r) => r,
            Err(err) => {
                eprintln!("{err}");
                return 2;
            }
        },
        None => Rules::default_rules(),
    };
    if slides.is_empty() {
        eprintln!("no slides given\n\n{USAGE}");
        return 2;
    }
    match cmd.as_str() {
        "check" => run_check(&slides, &rules, json, out_dir.as_deref()),
        "inventory" => run_inventory(&slides, &rules),
        _ => {
            eprintln!("unknown command {cmd}\n\n{USAGE}");
            2
        }
    }
}

fn run_check(slides: &[PathBuf], rules: &Rules, json: bool, out: Option<&std::path::Path>) -> i32 {
    let mut code = 0;
    for s in slides {
        if !s.exists() {
            eprintln!("{}: not found", s.display());
            code = 2;
            continue;
        }
        let r = check(s, rules);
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
                "{}: {} ({} findings, {} high; {} fields, {} unclassified)",
                s.display(),
                r.status.as_str(),
                r.findings.len(),
                r.high(),
                r.counts.items,
                r.counts.unclassified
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
        if r.status == crate::Status::Flagged && code == 0 {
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
