//! `patina catalog …`: list, show, resolve and fetch public datasets.

use std::path::{Path, PathBuf};

use patina_slide::accounts::Access;

use crate::{Entry, Lock, all, fetch, find, resolve};

pub const USAGE: &str = "Usage: patina catalog <command> [options]

  list                       the datasets in the catalog
  search [WORDS] [FACET:VALUE…] [--facets]
                             datasets matching every word and facet, such as
                             `search breast has:region-annotations licence:open`;
                             facets: loads, has, organ, stain, modality,
                             licence, access, source, state; --facets also prints the
                             values with counts
  show ID                    one dataset: source, licence, terms, file rules
  access ID                  whether you can read a dataset that needs your own
                             account, and what to do if not. Uses the account
                             connected in the app, else the token in HF_TOKEN
  resolve ID [-o FILE] [--against OLD]
                             list the source and write a lock file
                             (default ./ID@VERSION.lock.tsv); with --against,
                             report files added, removed or changed since OLD
  fetch LOCK KEY... --to DIR download files of a lock (keys, or slide names)
                             and check size, then checksum; first checks the
                             disk has room (plus 1 GB spare)
  fetch LOCK --all [--filter TEXT] --to DIR
                             the same for every slide (or those matching)
  keep ID [--to DIR] [--filter TEXT] [--layer ID | --no-layers]
                             keep a copy of a study (or the slides matching
                             TEXT) in DIR/ID: slides open right away by
                             streaming, and Patina reads each from its file
                             once that is here. Waits and shows progress;
                             stopping it is safe, and it (or the app) carries
                             on. Its annotation layers come too, but one that
                             is large (`show` marks it: on request) only if
                             named with --layer
  copies                     the studies kept on this computer
  copies pause|resume ID     hold a copy's download, or carry on with it
  copies delete ID           delete a copy's files; its slides stream again
  set-up-aspera [--yes]      install IBM's ascli for this account, which fetches
                             the datasets sent by Aspera (needs Ruby 3.3 or
                             newer, or Homebrew). Stops first where Homebrew
                             would build or upgrade programs; --yes agrees
  check [ID…] [--locks DIR] [--report FILE] [--json FILE] [--probes N] [--no-open] [--tries N]
                             the health check the nightly workflow runs: list
                             each source afresh, compare with the lock kept in
                             DIR (and keep the new one), read the first bytes
                             of N slides (default 3), open one, count each
                             layer's slides; exits 1 if a dataset has errors.
                             With --tries, those with errors are checked up to
                             N times, minutes apart
  names ID [--slides N] [--draft FILE] [--json FILE]
                             the channel names in the dataset's files, with
                             the markers they look like and what to look at
                             twice; --draft writes a mapping file to start
                             from; --slides reads only N slides
  mapping FILE [--files] [--slides N]
                             check a mapping file: its rules, and with --files
                             against the channel names in the dataset's files
  croissant ID [--lock FILE] [-o FILE]
                             the dataset as Croissant 1.0 JSON-LD (MLCommons),
                             its files listed when a lock is given
  add ID [--project NAME]    add the dataset's slides to a project on a Patina
                             server, streamed, with cases and datasets
                             (`patina catalog add --help`)

  --catalog DIR              also read catalog entries (*.toml) from DIR;
                             PATINA_CATALOG does the same

Slides are streamed rather than downloaded: open a lock's s3:// URL in Patina,
for example `patina s3://camelyon-dataset/CAMELYON16/images/normal_001.tif`.";

/// The catalog folders to read besides the built-in one.
pub fn extra_dirs(args: &mut Vec<String>) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATINA_CATALOG")
        .map(PathBuf::from)
        .into_iter()
        .collect();
    while let Some(i) = args.iter().position(|a| a == "--catalog") {
        args.remove(i);
        if i < args.len() {
            dirs.push(PathBuf::from(args.remove(i)));
        }
    }
    dirs
}

fn take_flag(args: &mut Vec<String>, name: &str) -> bool {
    match args.iter().position(|a| a == name) {
        Some(i) => {
            args.remove(i);
            true
        }
        None => false,
    }
}

fn take_opt(args: &mut Vec<String>, names: &[&str]) -> Option<String> {
    let i = args.iter().position(|a| names.contains(&a.as_str()))?;
    args.remove(i);
    (i < args.len()).then(|| args.remove(i))
}

fn gb(b: u64) -> String {
    if b >= 1 << 40 {
        format!("{:.2} TB", b as f64 / 1e12)
    } else {
        format!("{:.1} GB", b as f64 / 1e9)
    }
}

/// `patina catalog list`: one line per entry, columns as wide as their
/// longest value (N1: a TCGA version string shifted its rows). Slide
/// count and size come from the shipped lock when there is one, so they
/// match what `resolve` reports (N3), else from the entry's estimate.
fn list_lines(entries: &[crate::Entry]) -> Vec<String> {
    let rows: Vec<[String; 5]> = entries
        .iter()
        .map(|e| {
            let mut held = e.clone();
            // An IDC entry's own numbers are its table's.
            if e.source.adapter != "idc"
                && let Some(l) = crate::builtin_lock(e)
            {
                let (n, b) = l.slide_totals();
                (held.slides, held.size_bytes) = (n as u64, b);
            }
            [
                e.id.clone(),
                e.version.clone(),
                held.count_text(),
                gb(held.size_bytes),
                e.licence.clone(),
            ]
        })
        .collect();
    let width = |c: usize| rows.iter().map(|r| r[c].chars().count()).max().unwrap_or(0);
    let w: Vec<usize> = (0..5).map(width).collect();
    rows.iter()
        .zip(entries)
        .map(|(r, e)| {
            format!(
                "{:<w0$}  {:<w1$}  {:>w2$}  {:>w3$}  {:<w4$}  {}",
                r[0],
                r[1],
                r[2],
                r[3],
                r[4],
                e.title,
                w0 = w[0],
                w1 = w[1],
                w2 = w[2],
                w3 = w[3],
                w4 = w[4]
            )
        })
        .collect()
}

/// Run `patina catalog` with the arguments after `catalog`; returns the
/// exit code.
pub fn main(args: Vec<String>) -> i32 {
    main_in(args, None)
}

/// [`main`], with the settings folder that lists the local copies.
pub fn main_in(mut args: Vec<String>, config: Option<&Path>) -> i32 {
    match run(&mut args, config) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("patina catalog: {e}");
            1
        }
    }
}

fn run(args: &mut Vec<String>, config: Option<&Path>) -> Result<(), String> {
    let dirs = extra_dirs(args);
    let dir_refs: Vec<&Path> = dirs.iter().map(PathBuf::as_path).collect();
    let (entries, errors) = all(&dir_refs);
    for e in &errors {
        eprintln!("warning: {e}");
    }
    if args.is_empty() || args.iter().any(|a| a == "--help" || a == "-h") {
        println!("{USAGE}");
        return Ok(());
    }
    let cmd = args.remove(0);
    match cmd.as_str() {
        "list" => {
            for l in list_lines(&entries) {
                println!("{l}");
            }
            Ok(())
        }
        "search" => {
            let facets = take_flag(args, "--facets");
            let q = crate::Query::parse(&args.join(" "));
            let hits = crate::search(&entries, &q);
            for e in &hits {
                println!(
                    "{:<14} {:>5} slides {:>10}  {:<9} {:<14} {}",
                    e.id,
                    e.slides,
                    gb(e.size_bytes),
                    crate::search::loads(e),
                    crate::search::licence_class(&e.licence),
                    e.title
                );
            }
            if hits.is_empty() {
                println!("no datasets match {:?}", q.text());
            }
            if facets {
                for (f, values) in crate::facet_counts(&entries, &q) {
                    let list: Vec<String> = values
                        .iter()
                        .map(|c| {
                            format!("{}{} {}", if c.picked { "*" } else { "" }, c.value, c.count)
                        })
                        .collect();
                    println!("{:<9} {}", f.key(), list.join(" · "));
                }
            }
            Ok(())
        }
        "show" => {
            let id = args.first().ok_or("show needs a dataset id")?;
            show(find(&entries, id)?);
            Ok(())
        }
        "access" => {
            let id = args.first().ok_or("access needs a dataset id")?;
            access(find(&entries, id)?)
        }
        "resolve" => {
            let out = take_opt(args, &["-o", "--out"]);
            let against = take_opt(args, &["--against"]);
            let id = args.first().ok_or("resolve needs a dataset id")?;
            let entry = find(&entries, id)?;
            eprintln!("listing {} …", entry.source_url());
            let lock = resolve(entry)?;
            let path = PathBuf::from(out.unwrap_or_else(|| entry.lock_name()));
            std::fs::write(&path, lock.to_tsv()).map_err(|e| format!("{}: {e}", path.display()))?;
            let (n, bytes) = lock.slide_totals();
            println!(
                "{}: {} files, {n} slides ({}), written to {}",
                entry.id,
                lock.rows.len(),
                gb(bytes),
                path.display()
            );
            println!("checksums: {}", lock.checksums);
            if let Some(old) = against {
                let text = std::fs::read_to_string(&old).map_err(|e| format!("{old}: {e}"))?;
                let d = lock.diff(&Lock::parse(&text)?);
                if d.is_empty() {
                    println!("no drift since {old}");
                } else {
                    for (what, keys) in [
                        ("added", &d.added),
                        ("removed", &d.removed),
                        ("changed", &d.changed),
                    ] {
                        for k in keys {
                            println!("{what}\t{k}");
                        }
                    }
                    return Err(format!(
                        "the source changed since {old}: {} added, {} removed, {} changed",
                        d.added.len(),
                        d.removed.len(),
                        d.changed.len()
                    ));
                }
            }
            Ok(())
        }
        "check" => {
            let locks = take_opt(args, &["--locks"]).map(PathBuf::from);
            let report = take_opt(args, &["--report"]);
            let json_out = take_opt(args, &["--json"]);
            let probes = take_opt(args, &["--probes"])
                .map(|n| n.parse::<usize>().map_err(|e| format!("--probes: {e}")))
                .transpose()?
                .unwrap_or(3);
            let tries = take_opt(args, &["--tries"])
                .map(|n| n.parse::<usize>().map_err(|e| format!("--tries: {e}")))
                .transpose()?
                .unwrap_or(1);
            let open = !take_flag(args, "--no-open");
            let chosen: Vec<&Entry> = if args.is_empty() {
                entries.iter().filter(|e| e.retired.is_empty()).collect()
            } else {
                args.iter()
                    .map(|id| find(&entries, id))
                    .collect::<Result<_, _>>()?
            };
            // Six datasets at a time: nearly all the time is waiting on
            // their sources.
            let next = std::sync::atomic::AtomicUsize::new(0);
            let done = std::sync::Mutex::new(Vec::new());
            let work = || -> Result<(), String> {
                loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(e) = chosen.get(i) else {
                        return Ok(());
                    };
                    let h = check_one(e, locks.as_deref(), probes, open)?;
                    if let Ok(mut d) = done.lock() {
                        d.push((i, h));
                    }
                }
            };
            std::thread::scope(|s| {
                let workers: Vec<_> = (0..6).map(|_| s.spawn(work)).collect();
                workers.into_iter().try_for_each(|w| {
                    w.join()
                        .unwrap_or_else(|_| Err("a check stopped unexpectedly".into()))
                })
            })?;
            let mut all = done.into_inner().map_err(|e| e.to_string())?;
            all.sort_by_key(|(i, _)| *i);
            let mut all: Vec<crate::health::Health> = all.into_iter().map(|(_, h)| h).collect();
            crate::health::again(
                &mut all,
                tries,
                |round| {
                    let minutes = 1 << (round - 1).min(4);
                    println!("Trying those with errors again in {minutes} min");
                    std::thread::sleep(std::time::Duration::from_secs(60 * minutes));
                },
                |i| check_one(chosen[i], locks.as_deref(), probes, open),
            )?;
            let when = crate::resolve::now_rfc3339();
            if let Some(r) = report {
                std::fs::write(
                    &r,
                    crate::health::markdown(&all, &when[..10.min(when.len())]),
                )
                .map_err(|e| format!("{r}: {e}"))?;
            }
            if let Some(j) = json_out {
                let text = serde_json::to_string_pretty(&all).map_err(|e| e.to_string())?;
                std::fs::write(&j, text).map_err(|e| format!("{j}: {e}"))?;
            }
            let bad = all.iter().filter(|h| !h.ok()).count();
            if bad > 0 {
                return Err(format!("{bad} of {} datasets have errors", all.len()));
            }
            Ok(())
        }
        "names" => names(args, &entries),
        "mapping" => mapping(args, &entries),
        "keep" => keep(args, &entries, config),
        "copies" => copies(args, config),
        "set-up-aspera" => {
            if !take_flag(args, "--yes")
                && let Some(what) = crate::aspera_setup::homebrew_would(&|| false)?
            {
                return Err(format!(
                    "{what} Add --yes to let it, or install Ruby 3.3 or newer another way first"
                ));
            }
            crate::aspera_setup::set_up(&|s| eprintln!("{s}"), &|| false)?;
            println!("Ready: datasets sent by Aspera can be downloaded.");
            Ok(())
        }
        "croissant" => {
            let lock_file = take_opt(args, &["--lock"]);
            let out = take_opt(args, &["-o", "--out"]);
            let id = args.first().ok_or("croissant needs a dataset id")?;
            let entry = find(&entries, id)?;
            let lock = match lock_file {
                Some(f) => Some(Lock::parse(
                    &std::fs::read_to_string(&f).map_err(|e| format!("{f}: {e}"))?,
                )?),
                None => None,
            };
            let text =
                serde_json::to_string_pretty(&crate::croissant::croissant(entry, lock.as_ref()))
                    .map_err(|e| e.to_string())?;
            match out {
                Some(f) => std::fs::write(&f, text).map_err(|e| format!("{f}: {e}"))?,
                None => println!("{text}"),
            }
            Ok(())
        }
        "fetch" => {
            let to = take_opt(args, &["--to"]).ok_or("fetch needs --to DIR")?;
            let all = take_flag(args, "--all");
            let filter = take_opt(args, &["--filter"])
                .unwrap_or_default()
                .to_lowercase();
            if args.is_empty() || (args.len() < 2 && !all) {
                return Err("fetch needs a lock file and keys, or --all".into());
            }
            let lock_path = args.remove(0);
            let text =
                std::fs::read_to_string(&lock_path).map_err(|e| format!("{lock_path}: {e}"))?;
            let lock = Lock::parse(&text)?;
            let rows: Vec<&crate::LockRow> = if all {
                lock.rows
                    .iter()
                    .filter(|r| r.role == "slide")
                    .filter(|r| {
                        filter.is_empty()
                            || r.slide.to_lowercase().contains(&filter)
                            || r.case.to_lowercase().contains(&filter)
                            || r.dataset.to_lowercase().contains(&filter)
                    })
                    .collect()
            } else {
                args.iter()
                    .map(|key| {
                        lock.row(key)
                            .ok_or_else(|| format!("{lock_path} has no file or slide {key:?}"))
                    })
                    .collect::<Result<_, _>>()?
            };
            // Check the disk first, so a study that cannot fit never starts.
            let dir = Path::new(&to);
            let need = crate::bytes_needed(&rows, dir);
            let free = crate::check_space(need, dir)?;
            eprintln!(
                "{} files, {} to download{}",
                rows.len(),
                gb(need),
                free.map_or_else(String::new, |f| format!(", {} free", gb(f)))
            );
            for row in rows {
                eprintln!("{} ({}) …", row.key, gb(row.size));
                // A dropped connection leaves a partial file to resume.
                let mut tries = 0;
                let out = loop {
                    match fetch(row, dir) {
                        Ok(o) => break o,
                        Err(e) if tries < 2 && e.contains("bytes, the lock says") => {
                            tries += 1;
                            eprintln!("  {e}; resuming");
                        }
                        Err(e) => return Err(e),
                    }
                };
                println!(
                    "{}\t{}\t{}",
                    out.path.display(),
                    if out.downloaded {
                        "downloaded"
                    } else {
                        "already there"
                    },
                    out.checked
                );
            }
            Ok(())
        }
        other => Err(format!("unknown command {other:?}\n\n{USAGE}")),
    }
}

/// Read the channel names of a dataset's slides, saying how far it got.
fn read_names(entry: &Entry, limit: usize) -> Result<crate::names::Names, String> {
    let lock = match crate::builtin_lock(entry) {
        Some(l) => l,
        None => resolve(entry)?,
    };
    let rows = crate::names::choose(&lock, limit);
    eprintln!("reading the headers of {} slides …", rows.len());
    let names = crate::names::read(&rows);
    for (s, e) in &names.failed {
        eprintln!("warning: {s}: {e}");
    }
    Ok(names)
}

fn slide_limit(args: &mut Vec<String>) -> Result<usize, String> {
    take_opt(args, &["--slides"])
        .map(|n| n.parse::<usize>().map_err(|e| format!("--slides: {e}")))
        .transpose()
        .map(|n| n.unwrap_or(usize::MAX).max(1))
}

fn names(args: &mut Vec<String>, entries: &[Entry]) -> Result<(), String> {
    let limit = slide_limit(args)?;
    let draft = take_opt(args, &["--draft"]);
    let json = take_opt(args, &["--json"]);
    let id = args.first().ok_or("names needs a dataset id")?;
    let entry = find(entries, id)?;
    let names = read_names(entry, limit)?;
    let report = names.seen.report();
    let words = |v: &serde_json::Value| -> String {
        v.as_array()
            .into_iter()
            .flatten()
            .filter_map(|w| w.as_str())
            .collect::<Vec<_>>()
            .join("; ")
    };
    println!(
        "{} slides read, {} of them plain pictures, {} with unnamed channels",
        names.read,
        names.pictures,
        names.seen.unnamed().len()
    );
    for p in report["panels"].as_array().into_iter().flatten() {
        println!(
            "{}: {} channels, {} slides",
            p["name"].as_str().unwrap_or_default(),
            p["channels"].as_array().map_or(0, Vec::len),
            p["slides"].as_array().map_or(0, Vec::len)
        );
    }
    for c in report["channels"].as_array().into_iter().flatten() {
        println!(
            "{}\t{}\t{}\t{}",
            c["name"].as_str().unwrap_or_default(),
            c["slides"],
            c["marker"]["id"].as_str().unwrap_or("?"),
            words(&c["look_at"])
        );
    }
    if let Some(f) = json {
        let text = serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?;
        std::fs::write(&f, text).map_err(|e| format!("{f}: {e}"))?;
    }
    if let Some(f) = draft {
        let dataset = format!("{}@{}", entry.id, entry.version);
        let text = patina_core::mapping_draft::draft(&dataset, &names.seen);
        std::fs::write(&f, text).map_err(|e| format!("{f}: {e}"))?;
        println!("draft written to {f}");
    }
    Ok(())
}

fn mapping(args: &mut Vec<String>, entries: &[Entry]) -> Result<(), String> {
    let limit = slide_limit(args)?;
    let files = take_flag(args, "--files");
    let path = args.first().ok_or("mapping needs a file")?;
    let text = std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
    let seen = if files {
        let m = patina_core::mapping::Mapping::read(&text)?;
        let id = m.dataset.split('@').next().unwrap_or_default();
        Some(read_names(find(entries, id)?, limit)?.seen)
    } else {
        None
    };
    let r = patina_core::mapping_draft::review(&text, seen.as_ref());
    for (what, rows) in [("waits for a person", &r.waiting), ("note", &r.notes)] {
        for w in rows {
            println!("{what}: {}: {}", w.channel, w.question);
        }
    }
    for p in &r.problems {
        println!("problem: {p}");
    }
    if r.ok() {
        println!("{path}: sound, {} rows wait for a person", r.waiting.len());
        Ok(())
    } else {
        Err(format!("{} problems", r.problems.len()))
    }
}

fn open_copies(config: Option<&Path>) -> Result<std::sync::Arc<crate::Copies>, String> {
    let dir = config.ok_or("there is no settings folder to list the copies in")?;
    Ok(crate::Copies::open(dir, &[]))
}

/// One copy on a line.
fn copy_line(s: &crate::CopyStatus) -> String {
    let state = serde_json::to_value(s.state)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default();
    format!(
        "{}  {state}  {} of {} files, {} of {}  {}{}",
        s.id,
        s.files_done,
        s.files,
        gb(s.bytes_done),
        gb(s.bytes),
        s.folder.display(),
        s.waiting_for
            .as_ref()
            .map_or_else(String::new, |w| format!("  ({w})"))
    )
}

fn keep(args: &mut Vec<String>, entries: &[Entry], config: Option<&Path>) -> Result<(), String> {
    let to = take_opt(args, &["--to"]);
    let filter = take_opt(args, &["--filter"]);
    let no_layers = take_flag(args, "--no-layers");
    let layer = take_opt(args, &["--layer"]);
    let id = args.first().ok_or("keep needs a dataset id")?;
    let entry = find(entries, id)?;
    let copies = open_copies(config)?;
    let folder = match to {
        Some(d) => std::path::absolute(&d).map_err(|e| format!("{d}: {e}"))?,
        None => copies
            .last_folder()
            .ok_or("keep needs --to DIR the first time")?,
    };
    // The file list the app uses, so both name the same files.
    let saved = config
        .map(|c| c.join("catalog-locks").join(entry.lock_name()))
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|t| Lock::parse(&t).ok());
    let lock = match saved.or_else(|| crate::builtin_lock(entry)) {
        Some(l) => l,
        None => resolve(entry)?,
    };
    let picked = crate::api::choose(entry, &lock, &serde_json::json!({"filter": filter}))?;
    let layers = match (no_layers, layer) {
        (true, _) => Vec::new(),
        (false, Some(l)) => crate::api::pick_layers(entry, &serde_json::json!({"layers": [l]}))?,
        (false, None) => entry.usual_layers(),
    };
    let rows = crate::copies::rows_for(entry, &lock, &picked, &layers);
    copies.keep(entry, &lock, &rows, &folder)?;
    let mut last = String::new();
    loop {
        let Some(s) = copies.status(id) else {
            return Err(format!("the copy of {id} was removed"));
        };
        let line = copy_line(&s);
        if line != last {
            eprintln!("{line}");
            last = line;
        }
        match s.state {
            crate::CopyState::Complete => return Ok(()),
            crate::CopyState::Incomplete => {
                return Err(format!(
                    "{} files could not be downloaded:\n{}",
                    s.failed,
                    s.errors.join("\n")
                ));
            }
            crate::CopyState::Paused => return Err("paused".into()),
            _ => std::thread::sleep(std::time::Duration::from_secs(1)),
        }
    }
}

fn copies(args: &mut [String], config: Option<&Path>) -> Result<(), String> {
    let copies = open_copies(config)?;
    let id = || args.get(1).ok_or("which dataset?");
    match args.first().map(String::as_str) {
        None => {
            // Look at each folder once, without downloading.
            copies.look();
            let all = copies.statuses();
            for s in &all {
                println!("{}", copy_line(s));
            }
            if all.is_empty() {
                println!("no studies are kept on this computer");
            }
            copies.problem().map_or(Ok(()), Err)
        }
        // The app, or the next `keep`, carries on.
        Some("pause") => copies.set_paused(id()?, true),
        Some("resume") => copies.set_paused(id()?, false),
        Some("delete") => copies.remove_now(id()?),
        Some(other) => Err(format!("copies {other}: use pause, resume or delete")),
    }
}

/// Check one dataset against the lock kept in `locks` (and keep the fresh
/// one there), and print how it fared.
fn check_one(
    e: &Entry,
    locks: Option<&Path>,
    probes: usize,
    open: bool,
) -> Result<crate::health::Health, String> {
    let kept = locks.map(|d| d.join(e.lock_name()));
    let previous = kept
        .as_ref()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|t| Lock::parse(&t).ok());
    let (h, fresh) = crate::health::check(e, previous.as_ref(), probes, open);
    println!(
        "{:<32} {:>6} slides {:>10}  {:>4.0} s  {}",
        h.id,
        h.slides,
        gb(h.slide_bytes),
        h.seconds,
        if !h.ok() {
            format!("ERROR {}", h.errors.join("; "))
        } else if !h.warnings.is_empty() {
            format!("warning {}", h.warnings.join("; "))
        } else {
            "ok".into()
        }
    );
    if let (Some(p), Some(lock)) = (&kept, fresh) {
        if let Some(d) = p.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        std::fs::write(p, lock.to_tsv()).map_err(|e| format!("{}: {e}", p.display()))?;
    }
    Ok(h)
}

/// Whether this person can read the dataset. An error when not, so that a
/// script can stop there.
fn access(e: &Entry) -> Result<(), String> {
    if !e.needs_account() {
        println!("{}: open to anyone", e.id);
        return Ok(());
    }
    let (site, what) = e
        .account()
        .ok_or_else(|| format!("{}: Patina cannot sign in to its source yet", e.id))?;
    let token = site.token();
    let access = match &token {
        None => Access::NoToken,
        Some(t) => site.check_access(&what, Some(t)),
    };
    let says = site.message(&access);
    if access == Access::Granted {
        println!("{}: {says}", e.id);
        return Ok(());
    }
    let mut why = format!("{}: {says}\nterms: {}", e.id, e.terms_url());
    if token.is_none() {
        why.push_str(&format!(
            "\nnew token: {}\nor set {}",
            site.new_token_page(),
            site.variable()
        ));
    }
    Err(why)
}

fn show(e: &Entry) {
    println!("{} {}: {}", e.id, e.version, e.title);
    println!("source     {}", e.source_url());
    println!("licence    {}", e.licence);
    if !e.licence_note.is_empty() {
        println!("           {}", e.licence_note);
    }
    println!("terms      {}", e.terms);
    if e.needs_account() {
        println!("access     {}: {}", e.access_note(), e.terms_url());
    }
    println!("homepage   {}", e.homepage);
    println!("citation   {}", e.citation);
    println!("holds      {} ({})", e.count_text(), gb(e.size_bytes));
    println!("organs     {}", e.organs.join(", "));
    println!("contains   {}", e.contents.join(", "));
    println!("loads      {}", crate::search::loads(e));
    println!(
        "state      {}{}",
        e.state,
        if e.retired.is_empty() {
            String::new()
        } else {
            format!(" ({})", e.retired)
        }
    );
    if !e.kb.is_empty() {
        println!("knowledge  {}", crate::kb_url(&e.kb));
    }
    if !e.description.is_empty() {
        println!("\n{}", e.description);
    }
    if !e.layers.is_empty() {
        println!("\nannotation layers:");
    }
    for l in &e.layers {
        let when = if l.on_request { ", on request" } else { "" };
        println!("  {:<11} {} ({}{when})", l.id, l.title, l.maker);
    }
    println!("\nfiles:");
    for r in &e.files {
        println!("  {:<11} {}", r.role, r.pattern);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// N1 and N3: columns line up whatever the version's length, and the
    /// built-in datasets list the size their shipped lock adds up to.
    #[test]
    fn list_lines_up_and_matches_the_locks() {
        let entries = crate::builtin();
        let lines = list_lines(&entries);
        let title_at: Vec<usize> = lines
            .iter()
            .zip(&entries)
            .map(|(l, e)| l.find(&e.title).unwrap())
            .collect();
        assert!(title_at.windows(2).all(|w| w[0] == w[1]), "{lines:#?}");
        let c16 = entries.iter().position(|e| e.id == "camelyon16").unwrap();
        let (n, bytes) = crate::builtin_lock(&entries[c16]).unwrap().slide_totals();
        assert!(
            lines[c16].contains(&format!("{n} slides")),
            "{}",
            lines[c16]
        );
        assert!(lines[c16].contains(&gb(bytes)), "{}", lines[c16]);
        assert_ne!(
            gb(bytes),
            gb(entries[c16].size_bytes),
            "the estimate differs"
        );
    }
}
