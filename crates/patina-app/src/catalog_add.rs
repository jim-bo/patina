//! `patina catalog add ID`: put a public dataset into a project on a
//! Patina server as streamed slides, a batch of slides per call.
//!
//! The server opens each slide from the publisher's bucket (it never copies
//! it), so the account must be allowed to register URLs: an admin, which
//! the one account of `patina serve` is. What the catalog says about each
//! slide goes on its project entry as key-values under the metadata source
//! `catalog:<id>` (`Catalog`, `Case`, `Label`, `Stain`, `Licence`,
//! `Source file`), never into the image, and slides are grouped into
//! datasets by their label, as `catalog.add-to-project` does in the app.
//! New slides are checked for PHI by the server as they are added; with
//! `--wait` this command waits for those checks and prints the states.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use patina_catalog::{Lock, LockRow};
use patina_remote::{ConnectOptions, ServerStore};
use serde_json::{Value, json};

pub const USAGE: &str = "Usage: patina catalog add ID [options]

Add a public dataset's slides to a project on a Patina server, streamed from
where they are published, with the catalog's case, label, stain and licence
on each slide and a dataset per label.

  --project NAME   the project (created when missing; default: the dataset's
                   title)
  --filter TEXT    only slides whose name, case or label contains TEXT
  --lock FILE      use this lock file instead of resolving the source now
  --server URL     the server (default http://127.0.0.1:7272, `patina serve`)
  --wait           wait for the server's PHI checks and print the results

Signs in with PATINA_TOKEN, else the token `patina serve` keeps in the
settings folder. The account must be an admin to add streamed slides.";

/// Slides per request. The server opens each one from its bucket (about a
/// second each) before it answers, so batches stay well inside the
/// client's request timeout.
const BATCH: usize = 25;

pub fn main(mut args: Vec<String>) -> i32 {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        println!("{USAGE}");
        return if args.is_empty() { 2 } else { 0 };
    }
    match run(&mut args) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("patina catalog add: {e}");
            1
        }
    }
}

fn take(args: &mut Vec<String>, name: &str) -> Option<String> {
    let i = args.iter().position(|a| a == name)?;
    args.remove(i);
    (i < args.len()).then(|| args.remove(i))
}

fn run(args: &mut Vec<String>) -> Result<(), String> {
    let wait = args
        .iter()
        .position(|a| a == "--wait")
        .map(|i| args.remove(i))
        .is_some();
    let project = take(args, "--project");
    let filter = take(args, "--filter").unwrap_or_default().to_lowercase();
    let lock_file = take(args, "--lock");
    let url = take(args, "--server").unwrap_or_else(|| crate::servers::LOCAL_URL.to_owned());
    let mut extra = patina_catalog::cli::extra_dirs(args);
    let config = crate::default_config_dir();
    if let Some(c) = &config {
        extra.push(c.join("catalog"));
    }
    let [id] = args.as_slice() else {
        return Err(format!("give one dataset id\n\n{USAGE}"));
    };
    let refs: Vec<&std::path::Path> = extra.iter().map(PathBuf::as_path).collect();
    let (entries, _) = patina_catalog::all(&refs);
    let entry = entries
        .iter()
        .find(|e| e.id == *id)
        .ok_or_else(|| format!("no dataset {id:?} in the catalog (`patina catalog list`)"))?;

    let lock = match lock_file {
        Some(f) => Lock::parse(&std::fs::read_to_string(&f).map_err(|e| format!("{f}: {e}"))?)?,
        None => {
            eprintln!("resolving {id} …");
            let lock = patina_catalog::resolve(entry)?;
            if let Some(dir) = config.as_ref().map(|c| c.join("catalog-locks")) {
                let path = dir.join(entry.lock_name());
                let _ = std::fs::create_dir_all(&dir);
                if std::fs::write(&path, lock.to_tsv()).is_ok() {
                    eprintln!("lock saved to {}", path.display());
                }
            }
            lock
        }
    };
    let rows: Vec<&LockRow> = lock
        .rows
        .iter()
        .filter(|r| r.role == "slide" && r.action == "stream")
        .filter(|r| {
            filter.is_empty()
                || r.slide.to_lowercase().contains(&filter)
                || r.case.to_lowercase().contains(&filter)
                || r.dataset.to_lowercase().contains(&filter)
        })
        .collect();
    if rows.is_empty() {
        return Err(format!("{id} has no streamable slides that match"));
    }

    let store = connect(&url, config.as_deref())?;
    let name = project.unwrap_or_else(|| entry.title.clone());
    let projects = store.server_projects().map_err(|e| e.to_string())?;
    let pid = match projects.iter().find(|p| p.info.name == name) {
        Some(p) => {
            eprintln!("adding to project {name:?}");
            p.info.id.clone()
        }
        None => {
            let description = format!(
                "{} ({} {}), streamed from {}. Licence: {}. {}",
                entry.title,
                entry.id,
                entry.version,
                entry.source_url(),
                entry.licence,
                entry.licence_note
            );
            let p = store
                .create_project(&name, description.trim(), None)
                .map_err(|e| e.to_string())?;
            eprintln!("created project {name:?}");
            p.info.id
        }
    };

    let catalog = format!("{} {}", lock.catalog, lock.version);
    let mut by_label: BTreeMap<String, Vec<&LockRow>> = BTreeMap::new();
    for r in &rows {
        by_label
            .entry(dataset_name(&r.dataset))
            .or_default()
            .push(r);
    }
    let (mut added, mut existing, mut failed) = (0u64, 0u64, 0u64);
    let started = Instant::now();
    for (label, rows) in &by_label {
        for chunk in rows.chunks(BATCH) {
            let slides: Vec<Value> = chunk
                .iter()
                .map(|r| {
                    let mut kv = serde_json::Map::new();
                    for (k, v) in [
                        ("Catalog", catalog.as_str()),
                        ("Label", r.dataset.as_str()),
                        ("Stain", r.stain.as_str()),
                        ("Licence", r.licence.as_str()),
                        ("Source file", r.key.as_str()),
                    ] {
                        if !v.is_empty() {
                            kv.insert(k.into(), v.into());
                        }
                    }
                    json!({ "path": r.url, "name": r.slide, "case": r.case, "metadata": kv })
                })
                .collect();
            let mut body =
                json!({ "slides": slides, "source": format!("catalog:{}", lock.catalog) });
            if !label.is_empty() {
                body["dataset"] = label.clone().into();
            }
            eprintln!(
                "registering {} {} slides …",
                chunk.len(),
                if label.is_empty() {
                    "unlabelled"
                } else {
                    label
                }
            );
            let out = store
                .register_slides(&pid, body)
                .map_err(|e| e.to_string())?;
            added += out["added"].as_u64().unwrap_or(0);
            existing += out["existing"].as_u64().unwrap_or(0);
            failed += out["failed"].as_u64().unwrap_or(0);
            for s in out["slides"].as_array().into_iter().flatten() {
                if let Some(e) = s["error"].as_str() {
                    eprintln!("  failed: {}: {e}", s["path"].as_str().unwrap_or(""));
                }
            }
        }
    }
    println!(
        "{name}: {added} added, {existing} already there, {failed} failed, in {:.0} s",
        started.elapsed().as_secs_f64()
    );

    if wait {
        wait_for_phi(&store, &pid)?;
    } else if added > 0 {
        println!(
            "The server is checking the new slides for PHI; run again with --wait to see the results."
        );
    }
    if failed > 0 {
        return Err(format!("{failed} slides could not be added"));
    }
    Ok(())
}

fn connect(url: &str, config: Option<&std::path::Path>) -> Result<ServerStore, String> {
    if let Ok(t) = std::env::var("PATINA_TOKEN")
        && !t.trim().is_empty()
    {
        return ServerStore::with_token(url, t.trim(), &ConnectOptions::default())
            .map_err(|e| e.to_string());
    }
    let dir = config
        .map(|c| c.join("server"))
        .ok_or("no settings folder: set PATINA_TOKEN")?;
    ServerStore::local(url, &dir).map_err(|e| {
        format!(
            "{e}: is `patina serve` running? (it keeps its token in {}; or set PATINA_TOKEN)",
            dir.display()
        )
    })
}

/// Poll the project's PHI states until no slide is `unknown`, or nothing
/// has changed for five minutes, then print the counts.
fn wait_for_phi(store: &ServerStore, project: &str) -> Result<(), String> {
    let mut last = (usize::MAX, Instant::now());
    loop {
        let v = store.phi_states(project).map_err(|e| e.to_string())?;
        let list = v.as_array().cloned().unwrap_or_default();
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        for s in &list {
            *counts
                .entry(s["phi"].as_str().unwrap_or("").to_owned())
                .or_default() += 1;
        }
        let unknown = counts.get("unknown").copied().unwrap_or(0);
        if unknown != last.0 {
            last = (unknown, Instant::now());
        }
        let stalled = last.1.elapsed() > Duration::from_secs(300);
        if unknown == 0 || stalled {
            let summary: Vec<String> = counts.iter().map(|(k, n)| format!("{n} {k}")).collect();
            println!("PHI check: {}", summary.join(", "));
            if stalled {
                println!(
                    "({unknown} slides were not checked in five minutes; see the server's jobs)"
                );
            }
            return Ok(());
        }
        eprintln!(
            "PHI check: {unknown} of {} slides still to check …",
            list.len()
        );
        std::thread::sleep(Duration::from_secs(10));
    }
}

/// A catalog label as a dataset name: `tumor` -> `Tumor`.
fn dataset_name(label: &str) -> String {
    let mut c = label.trim().chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}
