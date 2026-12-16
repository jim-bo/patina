//! Public datasets: the `catalog.*` commands and the Data catalog screen
//! (Data > Data catalog…), which searches the catalog and shows a dataset's
//! slides with the actions to add or download them.
//!
//! The catalog (`patina_catalog`) lists datasets where their publishers
//! keep them. Resolving one lists the source and writes a lock file in the
//! config folder (`catalog-locks/`); its slides then open streamed from the
//! source through the ordinary open path (`patina_slide` streams `s3://`
//! URLs), and land in the slide library like any opened slide. Nothing is
//! copied or re-served.
//!
//! `catalog.add-to-project` puts a dataset's slides in a project with the
//! catalog's per-slide info as key-values and a dataset per label. Cases as
//! first-class project objects wait for the bulk import pipeline (Phase 12a).

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};

use patina_api::{Command, Extension, Menu, Registry, Value, Viewer, json};
use patina_catalog::{Entry, Facet, Lock, Query};

/// What the app gives the catalog commands.
pub trait CatalogHost: Viewer {
    fn catalog_panel(&mut self) -> &mut CatalogPanel;
    /// The config folder, where lock files are kept.
    fn catalog_config_dir(&self) -> Option<PathBuf>;
}

/// The catalog window and the locks resolved this session.
#[derive(Default)]
pub struct CatalogPanel {
    pub open: bool,
    entries: Option<Vec<Entry>>,
    errors: Vec<String>,
    selected: Option<String>,
    locks: Vec<Lock>,
    filter: String,
    job: Option<(String, Receiver<Result<Lock, String>>)>,
    status: String,
    /// A slide URL the window asked to open.
    pub want_open: Option<String>,
    /// `catalog.add-to-project` arguments the window asked to run.
    pub want_add: Option<Value>,
    /// The window's table, target and jobs.
    pub browse: Browse,
    /// The search box: words and `facet:value` terms.
    pub search: String,
    /// Showing the chosen dataset's slides rather than the search.
    pub dataset_open: bool,
    /// A layer job that just finished: the slides it changed and whether
    /// detections came, for the viewer to refresh the open slide.
    pub finished_layers: Option<(Vec<String>, bool)>,
}

impl CatalogPanel {
    fn entries(&mut self, config: Option<&std::path::Path>) -> &[Entry] {
        if self.entries.is_none() {
            let mut dirs: Vec<PathBuf> = config.map(|d| d.join("catalog")).into_iter().collect();
            if let Some(d) = std::env::var_os("PATINA_CATALOG") {
                dirs.push(PathBuf::from(d));
            }
            let refs: Vec<&std::path::Path> = dirs.iter().map(PathBuf::as_path).collect();
            let (e, errors) = patina_catalog::all(&refs);
            self.entries = Some(e);
            self.errors = errors;
        }
        self.entries.as_deref().unwrap_or(&[])
    }

    fn lock(&self, id: &str) -> Option<&Lock> {
        self.locks.iter().find(|l| l.catalog == id)
    }

    /// The entry, its lock and the rows an add request names.
    pub fn request_rows(
        &self,
        req: &AddRequest,
    ) -> Option<(Entry, Lock, Vec<patina_catalog::LockRow>)> {
        let entry = self
            .entries
            .as_ref()?
            .iter()
            .find(|e| e.id == req.id)?
            .clone();
        let lock = self.lock(&req.id)?.clone();
        let rows = lock
            .rows
            .iter()
            .filter(|r| req.keys.contains(&r.key))
            .cloned()
            .collect();
        Some((entry, lock, rows))
    }

    fn keep(&mut self, lock: Lock) {
        self.locks.retain(|l| l.catalog != lock.catalog);
        self.locks.push(lock);
    }

    /// The lock for `id`: this session's, else the last one saved.
    fn load_lock(&mut self, id: &str, config: Option<&std::path::Path>) -> Option<&Lock> {
        if self.lock(id).is_none()
            && let Some(dir) = config.map(locks_dir)
            && let Ok(rd) = std::fs::read_dir(&dir)
        {
            let mut found: Vec<PathBuf> = rd
                .flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
                        n.starts_with(&format!("{id}@")) && n.ends_with(".lock.tsv")
                    })
                })
                .collect();
            found.sort();
            if let Some(p) = found.last()
                && let Ok(text) = std::fs::read_to_string(p)
                && let Ok(lock) = Lock::parse(&text)
            {
                self.keep(lock);
            }
        }
        self.lock(id)
    }

    /// Check on a running resolve.
    pub fn poll(&mut self, config: Option<&std::path::Path>) {
        let Some((id, rx)) = &self.job else { return };
        let Ok(result) = rx.try_recv() else { return };
        let id = id.clone();
        self.job = None;
        match result.and_then(|lock| save_lock(config, &lock).map(|p| (lock, p))) {
            Ok((lock, path)) => {
                let (n, bytes) = lock.slide_totals();
                self.status = format!(
                    "{id}: {n} slides, {:.1} GB; lock saved to {}",
                    bytes as f64 / 1e9,
                    path.map_or_else(
                        || "nowhere (no config folder)".into(),
                        |p| p.display().to_string()
                    )
                );
                self.keep(lock);
            }
            Err(e) => self.status = format!("{id}: {e}"),
        }
    }

    fn start_resolve(&mut self, entry: &Entry) {
        let (tx, rx) = channel();
        let e = entry.clone();
        std::thread::spawn(move || {
            let _ = tx.send(patina_catalog::resolve(&e));
        });
        self.status = format!("Listing {} …", entry.source_url());
        self.job = Some((entry.id.clone(), rx));
    }

    pub fn busy(&self) -> bool {
        self.job.is_some()
    }
}

fn locks_dir(config: &std::path::Path) -> PathBuf {
    config.join("catalog-locks")
}

fn save_lock(config: Option<&std::path::Path>, lock: &Lock) -> Result<Option<PathBuf>, String> {
    let Some(dir) = config.map(locks_dir) else {
        return Ok(None);
    };
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let path = dir.join(format!("{}@{}.lock.tsv", lock.catalog, lock.version));
    std::fs::write(&path, lock.to_tsv()).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(Some(path))
}

fn need(args: &Value, key: &str) -> Result<String, String> {
    args[key]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| format!("{key} is required"))
}

fn row_json(r: &patina_catalog::LockRow) -> Value {
    json!({
        "key": r.key, "url": r.url, "size": r.size, "checksum": r.checksum,
        "case": r.case, "slide": r.slide, "role": r.role, "dataset": r.dataset,
        "stain": r.stain, "licence": r.licence, "action": r.action,
    })
}

/// The slide query of a command: `filter` (words, or terms) and `where`
/// (terms such as `organ:ovary -fixative:formalin objective:>=40`).
fn slide_query(args: &Value) -> patina_catalog::SlideQuery {
    let text = format!(
        "{} {}",
        args["filter"].as_str().unwrap_or(""),
        args["where"].as_str().unwrap_or("")
    );
    patina_catalog::SlideQuery::parse(&text)
}

/// Run a catalog operation; see the `catalog.*` commands.
pub fn run<H: CatalogHost>(h: &mut H, op: &str, args: &Value) -> Result<Value, String> {
    let config = h.catalog_config_dir();
    match op {
        "browse" => {
            let p = h.catalog_panel();
            match args["id"].as_str() {
                Some(id) => {
                    p.open = true;
                    p.selected = Some(id.to_owned());
                    p.dataset_open = true;
                    p.browse.ticked.clear();
                    p.browse.labels.clear();
                    p.browse.project_name.clear();
                    p.filter.clear();
                }
                None => {
                    p.open = !p.open;
                    p.dataset_open = false;
                    if let Some(q) = args["query"].as_str() {
                        p.open = true;
                        p.search = q.to_owned();
                    }
                }
            }
            Ok(Value::Null)
        }
        "search" => {
            let p = h.catalog_panel();
            let q = Query::parse(args["query"].as_str().unwrap_or(""));
            let entries = p.entries(config.as_deref());
            let hits: Vec<Value> = patina_catalog::search(entries, &q)
                .into_iter()
                .map(|e| {
                    let mut j = e.summary();
                    j["description"] = e.description.clone().into();
                    j
                })
                .collect();
            let facets: serde_json::Map<String, Value> = patina_catalog::facet_counts(entries, &q)
                .into_iter()
                .map(|(f, vals)| {
                    let list: Vec<Value> = vals
                        .iter()
                        .map(|c| json!({"value": c.value, "count": c.count, "picked": c.picked}))
                        .collect();
                    (f.key().to_owned(), Value::Array(list))
                })
                .collect();
            Ok(json!({"query": q.text(), "count": hits.len(), "datasets": hits, "facets": facets}))
        }
        "list" => {
            let p = h.catalog_panel();
            let list: Vec<Value> = p
                .entries(config.as_deref())
                .iter()
                .map(Entry::summary)
                .collect();
            Ok(json!({ "datasets": list, "errors": p.errors }))
        }
        "show" => {
            let id = need(args, "id")?;
            let p = h.catalog_panel();
            let e = patina_catalog::find(p.entries(config.as_deref()), &id)?.clone();
            let mut j = e.summary();
            j["licence_note"] = e.licence_note.clone().into();
            j["citation"] = e.citation.clone().into();
            j["description"] = e.description.clone().into();
            j["files"] = e
                .files
                .iter()
                .map(|r| json!({"match": r.pattern, "role": r.role}))
                .collect();
            let lock = p.load_lock(&id, config.as_deref()).cloned();
            j["layers"] = e
                .layers
                .iter()
                .map(|l| {
                    json!({
                        "id": l.id, "title": l.title, "maker": l.maker,
                        "format": l.format, "becomes": l.becomes,
                        "description": l.description,
                        "slides": lock.as_ref().map(|k| l.coverage(k)),
                    })
                })
                .collect();
            if let Some(l) = &lock {
                let (n, bytes) = l.slide_totals();
                j["lock"] = json!({"resolved": l.resolved, "slides": n, "slide_bytes": bytes, "files": l.rows.len()});
            }
            Ok(j)
        }
        "resolve" => {
            let id = need(args, "id")?;
            let p = h.catalog_panel();
            let e = patina_catalog::find(p.entries(config.as_deref()), &id)?.clone();
            let before = p.load_lock(&id, config.as_deref()).cloned();
            let lock = patina_catalog::resolve(&e)?;
            let path = save_lock(config.as_deref(), &lock)?;
            let (n, bytes) = lock.slide_totals();
            let drift = before.map(|b| lock.diff(&b));
            let out = json!({
                "id": id,
                "files": lock.rows.len(),
                "slides": n,
                "slide_bytes": bytes,
                "checksums": lock.checksums,
                "lock_file": path.map(|p| p.display().to_string()),
                "drift": drift,
            });
            h.catalog_panel().keep(lock);
            Ok(out)
        }
        "slides" => {
            let id = need(args, "id")?;
            let q = slide_query(args);
            let limit = args["limit"].as_u64().unwrap_or(50) as usize;
            let p = h.catalog_panel();
            let entry = patina_catalog::find(p.entries(config.as_deref()), &id)?.clone();
            let lock = p
                .load_lock(&id, config.as_deref())
                .ok_or_else(|| format!("{id} is not resolved yet: run catalog.resolve first"))?;
            let all = patina_catalog::slide_rows(&entry, lock);
            let rows: Vec<&patina_catalog::SlideRow> =
                all.iter().filter(|r| q.matches(r)).collect();
            let shown: Vec<patina_catalog::SlideRow> = rows.iter().map(|r| (*r).clone()).collect();
            let facets: serde_json::Map<String, Value> = patina_catalog::slide_facets(&shown)
                .into_iter()
                .map(|(k, v)| {
                    (
                        k,
                        v.into_iter()
                            .map(|(value, count)| json!({"value": value, "count": count}))
                            .collect(),
                    )
                })
                .collect();
            Ok(json!({
                "total": rows.len(),
                "bytes": rows.iter().map(|r| r.lock.size).sum::<u64>(),
                "slides": rows
                    .iter()
                    .take(limit)
                    .map(|r| {
                        let mut j = row_json(r.lock);
                        for (k, v) in &r.fields {
                            if j.get(k).is_none() && !v.is_empty() {
                                j[k] = json!(v);
                            }
                        }
                        j
                    })
                    .collect::<Vec<_>>(),
                "facets": facets,
            }))
        }
        "add" => add_to_project(h, args, config.as_deref()),
        "plan" => plan(h, args, config.as_deref()),
        "job" => {
            let p = h.catalog_panel();
            p.poll_job();
            Ok(p.job_json())
        }
        "stop" => {
            let stopped = h.catalog_panel().stop_job();
            Ok(json!({"stopping": stopped}))
        }
        "add-layer" => add_layer(h, args, config.as_deref()),
        "open" => {
            let url = match args["url"].as_str() {
                Some(u) => u.to_owned(),
                None => {
                    let id = need(args, "id")?;
                    let slide = need(args, "slide")?;
                    let p = h.catalog_panel();
                    let lock = p.load_lock(&id, config.as_deref()).ok_or_else(|| {
                        format!("{id} is not resolved yet: run catalog.resolve first")
                    })?;
                    let row = lock
                        .row(&slide)
                        .ok_or_else(|| format!("{id} has no slide {slide:?}"))?;
                    if row.action != "stream" {
                        return Err(format!(
                            "{} is marked for download, not streaming; fetch it with `patina catalog fetch`",
                            row.key
                        ));
                    }
                    row.url.clone()
                }
            };
            if !patina_slide::is_stream_url(&url) {
                return Err(format!("{url} is not an s3://, gs:// or object-store URL"));
            }
            h.open(&url)?;
            Ok(h.state_json())
        }
        _ => Err(format!("unknown catalog operation {op}")),
    }
}

/// Metadata source for what a catalog says about its slides.
fn metadata_source(id: &str) -> String {
    format!("catalog:{id}")
}

/// A catalog dataset label as a project dataset name: `tumor` -> `Tumor`.
fn dataset_name(label: &str) -> String {
    let mut c = label.trim().chars();
    c.next()
        .map(|f| f.to_uppercase().chain(c).collect())
        .unwrap_or_default()
}

/// The slides of a resolved dataset that `args` chooses (`slides`,
/// `filter`, `where`), with the entry and its lock.
fn chosen_rows<H: CatalogHost>(
    h: &mut H,
    args: &Value,
    config: Option<&std::path::Path>,
) -> Result<(Entry, Lock, Vec<patina_catalog::LockRow>), String> {
    let id = need(args, "id")?;
    let q = slide_query(args);
    let wanted: Vec<String> = args["slides"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    let lock = h
        .catalog_panel()
        .load_lock(&id, config)
        .cloned()
        .ok_or_else(|| format!("{id} is not resolved yet: run catalog.resolve first"))?;
    let entry = h
        .catalog_panel()
        .entries(config)
        .iter()
        .find(|e| e.id == id)
        .cloned()
        .ok_or_else(|| format!("no dataset {id} in the catalog"))?;
    let picked: Vec<patina_catalog::LockRow> = patina_catalog::slide_rows(&entry, &lock)
        .into_iter()
        .filter(|r| {
            wanted.is_empty()
                || wanted
                    .iter()
                    .any(|w| *w == r.lock.slide || *w == r.lock.key)
        })
        .filter(|r| q.matches(r))
        .map(|r| r.lock.clone())
        .collect();
    if picked.is_empty() {
        return Err(format!("{id} has no slides that match"));
    }
    Ok((entry, lock, picked))
}

/// Put `chosen` layers on project slides `on` (project slide id, slide
/// name): now, or in the background when `args` says so (`background`) or
/// when an agent's load has more than [`BACKGROUND_BYTES`] of layer files
/// to fetch. In the background a strip across the window shows it with
/// Stop, and `catalog.job` / `catalog.stop` follow and stop it.
fn run_layers<H: CatalogHost>(
    h: &mut H,
    entry: &Entry,
    lock: &Lock,
    chosen: &[patina_catalog::Layer],
    on: &[(String, String)],
    config: Option<&std::path::Path>,
    args: &Value,
) -> Result<Value, String> {
    // Layer files still to fetch. An agent's large load runs in the
    // background, with a strip across the window that can stop it.
    let dir = files_dir(config, &entry.id);
    let files: Vec<patina_catalog::LockRow> = chosen
        .iter()
        .flat_map(|l| on.iter().filter_map(|(_, name)| l.row_for(lock, name)))
        .collect();
    let refs: Vec<&patina_catalog::LockRow> = files.iter().collect();
    let need = patina_catalog::bytes_needed(&refs, &dir);
    let background = args["background"]
        .as_bool()
        .unwrap_or(!h.by_person() && need > BACKGROUND_BYTES);
    if background && !chosen.is_empty() && !files.is_empty() {
        if h.catalog_panel().browse.job.is_some() {
            return Err("a Data catalog job is running: wait for it (catalog.job) or stop it (catalog.stop)".into());
        }
        h.save_open_annotations();
        let (store, p) = h.project().ok_or("no project is open")?;
        let who = if h.by_person() { "you" } else { "an agent" };
        let label = format!(
            "Adding {} to {} {} slides (started by {who})",
            chosen
                .iter()
                .map(|l| l.title.as_str())
                .collect::<Vec<_>>()
                .join(", "),
            on.len(),
            entry.id
        );
        h.catalog_panel().start_layer_job(
            store,
            p,
            entry.clone(),
            lock.clone(),
            chosen.to_vec(),
            on.to_vec(),
            dir,
            label.clone(),
            files.len() as u64,
        );
        Ok(json!({
            "background": true,
            "job": label,
            "slides": files.len(),
            "bytes_to_fetch": need,
            "status": "catalog.job shows progress; catalog.stop stops it",
        }))
    } else {
        Ok(json!(apply_layers(h, entry, lock, chosen, on, config)?))
    }
}

/// Layer files above this size, still to fetch, make an agent's load run
/// in the background (1 GB).
const BACKGROUND_BYTES: u64 = 1 << 30;

/// `catalog.plan`: what `catalog.add-to-project` with the same arguments
/// would do, without doing it: the slides (streamed, nothing copied) and
/// those that are download-only, cases and datasets, each annotation
/// layer's files still to fetch against the free space where they go, and
/// whether the slides are checked for PHI.
fn plan<H: CatalogHost>(
    h: &mut H,
    args: &Value,
    config: Option<&std::path::Path>,
) -> Result<Value, String> {
    let (entry, lock, picked) = chosen_rows(h, args, config)?;
    let phi_check = args["phi_check"].as_bool().unwrap_or(false);
    let (rows, skipped): (Vec<_>, Vec<_>) = picked.iter().partition(|r| r.action == "stream");
    let cases: std::collections::BTreeSet<&str> = rows.iter().map(|r| r.case.as_str()).collect();
    let mut datasets: std::collections::BTreeMap<String, usize> = Default::default();
    for r in &rows {
        let n = dataset_name(&r.dataset);
        if !n.is_empty() {
            *datasets.entry(n).or_default() += 1;
        }
    }
    let dir = files_dir(config, &entry.id);
    let free = {
        let mut d = dir.as_path();
        loop {
            if d.exists() || d.parent().is_none() {
                break patina_catalog::free_space(d);
            }
            d = d.parent().unwrap_or(d);
        }
    };
    let chosen_layers = pick_layers(&entry, args)?;
    let mut fetch_total = 0u64;
    let layers: Vec<Value> = chosen_layers
        .iter()
        .map(|l| {
            let files: Vec<patina_catalog::LockRow> = rows
                .iter()
                .filter_map(|r| l.row_for(&lock, &r.slide))
                .collect();
            let refs: Vec<&patina_catalog::LockRow> = files.iter().collect();
            let need = patina_catalog::bytes_needed(&refs, &dir);
            fetch_total += need;
            json!({
                "id": l.id,
                "title": l.title,
                "becomes": l.becomes,
                "slides": files.len(),
                "bytes": files.iter().map(|f| f.size).sum::<u64>(),
                "bytes_to_fetch": need,
            })
        })
        .collect();
    // The same 1 GB spare `patina catalog fetch` keeps.
    let fits = free.is_none_or(|f| fetch_total.saturating_add(1 << 30) <= f);
    let target = match (h.project(), h.project_server_url()) {
        (None, _) => json!({"kind": "library"}),
        (Some(_), Some(url)) => json!({"kind": "server project", "server": url}),
        (Some(_), None) => json!({"kind": "project on this computer"}),
    };
    Ok(json!({
        "id": entry.id,
        "title": entry.title,
        "version": lock.version,
        "licence": entry.licence,
        "terms": entry.terms,
        "target": target,
        "slides": rows.len(),
        "cases": cases.len(),
        "datasets": datasets,
        "stream_bytes": rows.iter().map(|r| r.size).sum::<u64>(),
        "copied_bytes": 0,
        "download_only": skipped.iter().map(|r| r.slide.as_str()).collect::<Vec<_>>(),
        "layers": layers,
        "fetch_bytes": fetch_total,
        "free_bytes": free,
        "fits": fits,
        "phi": if phi_check {
            json!({"check": true, "state": "flagged or no_findings, as the check finds"})
        } else {
            json!({"check": false, "state": patina_core::setup::PUBLIC_SOURCE})
        },
    }))
}

/// `catalog.add-to-project`: put a resolved dataset's streamable slides in
/// the open project (or the library), record what the catalog says about
/// each one as key-values on its project entry, and group them into
/// datasets by the catalog's label. The image files are not touched.
fn add_to_project<H: CatalogHost>(
    h: &mut H,
    args: &Value,
    config: Option<&std::path::Path>,
) -> Result<Value, String> {
    use crate::loader::block_on;
    use patina_core::project::NewSlide;

    let id = need(args, "id")?;
    let group = args["group"].as_bool().unwrap_or(true);
    // Public data is not checked for PHI unless asked (the slides are
    // marked public_source instead).
    let phi_check = args["phi_check"].as_bool().unwrap_or(false);
    let (_, lock, picked) = chosen_rows(h, args, config)?;
    let picked: Vec<&patina_catalog::LockRow> = picked.iter().collect();
    let (rows, skipped): (Vec<_>, Vec<_>) = picked.into_iter().partition(|r| r.action == "stream");
    if rows.is_empty() {
        return Err(format!(
            "those {id} slides are download-only; fetch them with `patina catalog fetch` and add the files"
        ));
    }
    if h.project().is_none() {
        h.open_library()?;
    }
    let (store, p) = h.project().ok_or("no project is open")?;
    let e = |err: patina_core::PatinaError| err.to_string();
    let source = metadata_source(&id);
    let catalog = format!("{} {}", lock.catalog, lock.version);
    let mut datasets: Vec<patina_core::project::Dataset> = if group {
        block_on(store.list_datasets(&p)).map_err(e)?
    } else {
        Vec::new()
    };
    let mut counts: std::collections::BTreeMap<String, usize> = Default::default();
    let mut ids = Vec::new();
    for r in &rows {
        let slide = block_on(store.add_slide(
            &p,
            NewSlide {
                name: r.slide.clone(),
                uri: r.url.clone(),
                public_source: (!phi_check).then(|| id.clone()),
                ..Default::default()
            },
        ))
        .map_err(e)?;
        let pairs: Vec<(String, String)> = [
            ("Catalog", catalog.as_str()),
            ("Case", r.case.as_str()),
            ("Label", r.dataset.as_str()),
            ("Stain", r.stain.as_str()),
            ("Licence", r.licence.as_str()),
            ("Source file", r.key.as_str()),
        ]
        .into_iter()
        .filter(|(_, v)| !v.is_empty())
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect();
        block_on(store.set_metadata(&p, std::slice::from_ref(&slide), &source, &pairs))
            .map_err(e)?;
        let name = dataset_name(&r.dataset);
        if group && !name.is_empty() {
            let ds = match datasets.iter().find(|d| d.name.eq_ignore_ascii_case(&name)) {
                Some(d) => d.id.clone(),
                None => {
                    let d = block_on(store.create_dataset(&p, &name, "")).map_err(e)?;
                    let i = d.id.clone();
                    datasets.push(d);
                    i
                }
            };
            block_on(store.link_slides(&p, &ds, std::slice::from_ref(&slide))).map_err(e)?;
            *counts.entry(name).or_default() += 1;
        }
        ids.push(slide);
    }
    let entry = h
        .catalog_panel()
        .entries(config)
        .iter()
        .find(|e| e.id == id)
        .cloned();
    let layers = match &entry {
        Some(entry) => {
            let chosen = pick_layers(entry, args)?;
            let on: Vec<(String, String)> = ids
                .iter()
                .cloned()
                .zip(rows.iter().map(|r| r.slide.clone()))
                .collect();
            run_layers(h, entry, &lock, &chosen, &on, config, args)?
        }
        None => json!([]),
    };
    // Asked to check: a server checks slides as they are added; on this
    // computer the check runs here, one slide after another.
    let phi = if !phi_check {
        json!({"checked": false, "state": patina_core::setup::PUBLIC_SOURCE})
    } else if h.project_server_url().is_some() {
        json!({"checked": "by the server, in the background"})
    } else {
        let (store, p) = h.project().ok_or("no project is open")?;
        let mut flagged = 0;
        let mut failed = Vec::new();
        for (sid, r) in ids.iter().zip(&rows) {
            match crate::phi::check_and_record(store.as_ref(), &p, sid, &r.url, true) {
                Ok((report, _)) => {
                    if report.status == patina_phi::Status::Flagged {
                        flagged += 1;
                    }
                }
                Err(e) => failed.push(json!({"slide": r.slide, "error": e})),
            }
        }
        json!({"checked": ids.len() - failed.len(), "flagged": flagged, "failed": failed})
    };
    h.project_changed();
    Ok(json!({
        "added": ids.len(),
        "ids": ids,
        "phi": phi,
        "layers": layers,
        "datasets": counts,
        "skipped": skipped.iter().map(|r| r.slide.as_str()).collect::<Vec<_>>(),
        "metadata_source": source,
    }))
}

/// The layers `args["layers"]` names (ids), or all the entry's layers when
/// it names none. An empty list means none.
fn pick_layers(entry: &Entry, args: &Value) -> Result<Vec<patina_catalog::Layer>, String> {
    let Some(asked) = args["layers"].as_array() else {
        return Ok(entry.layers.clone());
    };
    asked
        .iter()
        .map(|v| {
            let want = v.as_str().unwrap_or_default();
            entry
                .layers
                .iter()
                .find(|l| l.id == want)
                .cloned()
                .ok_or_else(|| {
                    let have: Vec<&str> = entry.layers.iter().map(|l| l.id.as_str()).collect();
                    format!(
                        "{} has no layer {want:?} (it has: {})",
                        entry.id,
                        if have.is_empty() {
                            "none".to_owned()
                        } else {
                            have.join(", ")
                        }
                    )
                })
        })
        .collect()
}

/// Where layer files are kept once fetched: `<config>/catalog-files/<id>`.
pub(crate) fn files_dir(config: Option<&std::path::Path>, id: &str) -> PathBuf {
    config
        .map(|c| c.join("catalog-files"))
        .unwrap_or_else(|| std::env::temp_dir().join("patina-catalog-files"))
        .join(id)
}

/// Fetch small files (layer files), eight at a time, checked against the
/// lock; files already there and intact are read, not fetched again.
fn fetch_texts(
    rows: &[&patina_catalog::LockRow],
    dir: &std::path::Path,
) -> Vec<Result<String, String>> {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};
    let next = AtomicUsize::new(0);
    let out: Mutex<Vec<Option<Result<String, String>>>> = Mutex::new(vec![None; rows.len()]);
    std::thread::scope(|s| {
        for _ in 0..rows.len().min(8) {
            s.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(row) = rows.get(i) else { break };
                    let r = patina_catalog::fetch(row, dir).and_then(|o| {
                        std::fs::read_to_string(&o.path)
                            .map_err(|e| format!("{}: {e}", o.path.display()))
                    });
                    if let Ok(mut v) = out.lock() {
                        v[i] = Some(r);
                    }
                }
            });
        }
    });
    out.into_inner()
        .unwrap_or_default()
        .into_iter()
        .map(|r| r.unwrap_or_else(|| Err("not fetched".into())))
        .collect()
}

/// Put `layers` on the viewer's project slides; see [`layers_onto`]. The
/// viewer's unsaved edits are saved first and the open slide refreshed.
fn apply_layers<H: CatalogHost>(
    h: &mut H,
    entry: &Entry,
    lock: &Lock,
    layers: &[patina_catalog::Layer],
    slides: &[(String, String)],
    config: Option<&std::path::Path>,
) -> Result<Vec<Value>, String> {
    if layers.is_empty() || slides.is_empty() {
        return Ok(Vec::new());
    }
    h.save_open_annotations();
    let (store, p) = h.project().ok_or("no project is open")?;
    let dir = files_dir(config, &entry.id);
    let (out, touched) = layers_onto(
        store.as_ref(),
        &p,
        entry,
        lock,
        layers,
        slides,
        &dir,
        Ctl::default(),
    );
    if let Some(open) = h.open_project_slide_id()
        && touched.contains(&open)
    {
        h.sync_open_annotations(&open);
        if layers.iter().any(|l| l.detections()) {
            h.sync_open_detections(&open);
        }
    }
    Ok(out)
}

/// How a layer run is watched: Stop between slides, and slides done so far.
#[derive(Default, Clone, Copy)]
pub(crate) struct Ctl<'a> {
    pub cancel: Option<&'a std::sync::atomic::AtomicBool>,
    pub progress: Option<&'a std::sync::Mutex<JobProgress>>,
}

impl Ctl<'_> {
    fn stopped(&self) -> bool {
        self.cancel
            .is_some_and(|c| c.load(std::sync::atomic::Ordering::Relaxed))
    }

    fn step(&self, n: u64) {
        if let Some(p) = self.progress
            && let Ok(mut p) = p.lock()
        {
            p.done += n;
        }
    }
}

/// Put `layers` on project slides, given as (project slide id, slide name
/// in the lock). Each layer's file for a slide is fetched into `dir`
/// (checked against the lock), read, and merged into the slide's stored
/// annotations, replacing that layer's earlier shapes and keeping
/// everything else. One summary per layer, and the slides changed.
#[allow(clippy::too_many_arguments)]
pub(crate) fn layers_onto(
    store: &dyn patina_core::project::ProjectStore,
    p: &patina_core::project::ProjectId,
    entry: &Entry,
    lock: &Lock,
    layers: &[patina_catalog::Layer],
    slides: &[(String, String)],
    dir: &std::path::Path,
    ctl: Ctl<'_>,
) -> (Vec<Value>, std::collections::BTreeSet<String>) {
    use crate::loader::block_on;
    let mut out = Vec::new();
    let mut touched = std::collections::BTreeSet::new();
    for layer in layers {
        if ctl.stopped() {
            break;
        }
        if layer.detections() {
            let (summary, t) = detection_layer_onto(store, p, entry, lock, layer, slides, dir, ctl);
            out.push(summary);
            touched.extend(t);
            continue;
        }
        let todo: Vec<(&String, patina_catalog::LockRow)> = slides
            .iter()
            .filter_map(|(sid, name)| layer.row_for(lock, name).map(|r| (sid, r)))
            .collect();
        let rows: Vec<&patina_catalog::LockRow> = todo.iter().map(|(_, r)| r).collect();
        let texts = fetch_texts(&rows, dir);
        ctl.step(rows.len() as u64);
        let tag = layer.tag(&entry.id);
        let (mut done, mut shapes) = (0usize, 0usize);
        let mut failed = Vec::new();
        for ((sid, row), text) in todo.iter().zip(texts) {
            let saved = text
                .and_then(|t| layer.features(entry, &row.slide, &t))
                .and_then(|fc| {
                    let n = fc["features"].as_array().map_or(0, Vec::len);
                    let stored =
                        block_on(store.load_annotations(p, sid)).map_err(|e| e.to_string())?;
                    let merged = patina_catalog::merge_layer(&stored.features, &tag, &fc);
                    block_on(store.save_annotations(p, sid, merged, stored.revision))
                        .map_err(|e| e.to_string())?;
                    Ok(n)
                });
            match saved {
                Ok(n) => {
                    done += 1;
                    shapes += n;
                    touched.insert((*sid).clone());
                }
                Err(e) => failed.push(json!({"slide": row.slide, "error": e})),
            }
        }
        out.push(json!({
            "layer": layer.id,
            "title": layer.title,
            "maker": layer.maker,
            "slides": done,
            "shapes": shapes,
            "without": slides.len() - todo.len(),
            "failed": failed,
        }));
    }
    (out, touched)
}

/// A detection layer (DICOM bulk annotations, such as IDC's nuclei) on
/// project slides: each slide's annotation series is fetched into `dir`
/// (checked by size and MD5), read, and its shapes replace the layer's
/// earlier detections on the slide; the slide's other detections stay. The
/// layer's detections carry its tag as their parent, so they can be told
/// apart, and the slide's detection runs record where they came from.
#[allow(clippy::too_many_arguments)]
fn detection_layer_onto(
    store: &dyn patina_core::project::ProjectStore,
    p: &patina_core::project::ProjectId,
    entry: &Entry,
    lock: &Lock,
    layer: &patina_catalog::Layer,
    slides: &[(String, String)],
    dir: &std::path::Path,
    ctl: Ctl<'_>,
) -> (Value, std::collections::BTreeSet<String>) {
    let todo: Vec<(&String, patina_catalog::LockRow)> = slides
        .iter()
        .filter_map(|(sid, name)| layer.row_for(lock, name).map(|r| (sid, r)))
        .collect();
    let tag = layer.tag(&entry.id);
    let (mut done, mut shapes) = (0usize, 0usize);
    let mut failed = Vec::new();
    let mut touched = std::collections::BTreeSet::new();
    let mut stopped = false;
    for (sid, row) in &todo {
        if ctl.stopped() {
            stopped = true;
            break;
        }
        let r = detection_layer_slide(store, p, entry, layer, &tag, sid, row, dir);
        ctl.step(1);
        match r {
            Ok(n) => {
                done += 1;
                shapes += n;
                touched.insert((*sid).clone());
            }
            Err(e) => failed.push(json!({"slide": row.slide, "error": e})),
        }
    }
    (
        json!({
            "layer": layer.id,
            "title": layer.title,
            "maker": layer.maker,
            "becomes": "detections",
            "stopped": stopped,
            "slides": done,
            "shapes": shapes,
            "without": slides.len() - todo.len(),
            "failed": failed,
        }),
        touched,
    )
}

#[allow(clippy::too_many_arguments)]
fn detection_layer_slide(
    store: &dyn patina_core::project::ProjectStore,
    p: &patina_core::project::ProjectId,
    entry: &Entry,
    layer: &patina_catalog::Layer,
    tag: &str,
    sid: &str,
    row: &patina_catalog::LockRow,
    dir: &std::path::Path,
) -> Result<usize, String> {
    use crate::loader::block_on;
    let got = patina_catalog::fetch(row, dir)?;
    let mut files = Vec::new();
    dicom_files(&got.path, &mut files);
    if files.is_empty() {
        return Err(format!("{}: no DICOM files", got.path.display()));
    }
    let mut rows: Vec<(patina_core::Detection, Vec<f32>)> = Vec::new();
    let mut columns: Vec<String> = Vec::new();
    for f in &files {
        let bytes = std::fs::read(f).map_err(|e| format!("{}: {e}", f.display()))?;
        let ann = patina_slide::read_annotations(&bytes).map_err(|e| e.to_string())?;
        if let Some(c) = &ann.container
            && c != &row.slide
        {
            return Err(format!(
                "{} was drawn on slide {c}, not {}",
                f.display(),
                row.slide
            ));
        }
        for g in ann.groups {
            let prefix = match g.property.as_deref() {
                Some(p) if !p.is_empty() => format!("{p}: "),
                _ => String::new(),
            };
            let at: Vec<usize> = g
                .measurements
                .iter()
                .map(|m| {
                    let name = format!("{prefix}{} {}", m.name, ucum(&m.unit));
                    let name = name.trim_end().to_owned();
                    columns.iter().position(|c| *c == name).unwrap_or_else(|| {
                        columns.push(name);
                        columns.len() - 1
                    })
                })
                .collect();
            for (i, mut ring) in g.shapes.into_iter().enumerate() {
                if ring.len() > 1 && ring.first() == ring.last() {
                    ring.pop();
                }
                if ring.len() < 3 {
                    continue;
                }
                let mut vals = vec![f32::NAN; columns.len()];
                for (m, &c) in g.measurements.iter().zip(&at) {
                    vals[c] = m.values.get(i).copied().unwrap_or(f32::NAN);
                }
                rows.push((
                    patina_core::Detection {
                        nucleus: ring,
                        parent: Some(tag.to_owned()),
                        ..Default::default()
                    },
                    vals,
                ));
            }
        }
    }
    // Rows made before a later group added columns are shorter; pad them.
    for (_, v) in &mut rows {
        v.resize(columns.len(), f32::NAN);
    }
    let n = rows.len();
    let mut dets =
        match block_on(store.load_detections(p, &sid.to_owned())).map_err(|e| e.to_string())? {
            Some(b) => patina_core::Detections::decode(&b)?,
            None => patina_core::Detections::new(),
        };
    dets.remove_where(|d, _| d.parent.as_deref() == Some(tag));
    dets.runs
        .retain(|r| r["catalogLayer"].as_str() != Some(tag));
    dets.append(&columns, rows);
    let licence = if layer.licence.is_empty() {
        &entry.licence
    } else {
        &layer.licence
    };
    dets.runs.push(json!({
        "catalogLayer": tag,
        "model": layer.title,
        "maker": layer.maker,
        "licence": licence,
        "source": row.url,
        "detections": n,
        "time": crate::actions::now_rfc3339(),
    }));
    block_on(store.save_detections(p, &sid.to_owned(), Some(dets.encode())))
        .map_err(|e| e.to_string())?;
    Ok(n)
}

/// The `.dcm` files in a fetched series folder (and its subfolders).
fn dicom_files(dir: &std::path::Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<PathBuf> = rd.filter_map(|e| e.ok().map(|e| e.path())).collect();
    entries.sort();
    for p in entries {
        if p.is_dir() {
            dicom_files(&p, out);
        } else if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("dcm")) {
            out.push(p);
        }
    }
}

/// A UCUM unit as Patina's measurement names write it (`um2` is `µm^2`).
fn ucum(unit: &str) -> String {
    match unit {
        "um2" => "µm^2".into(),
        "um" => "µm".into(),
        "mm2" => "mm^2".into(),
        "1" | "{ratio}" => String::new(),
        u => u.to_owned(),
    }
}

/// `catalog.add-layer`: put a dataset's annotation layers on the slides of
/// the open project that came from it (matched by URL).
fn add_layer<H: CatalogHost>(
    h: &mut H,
    args: &Value,
    config: Option<&std::path::Path>,
) -> Result<Value, String> {
    use crate::loader::block_on;
    let id = need(args, "id")?;
    let entry = h
        .catalog_panel()
        .entries(config)
        .iter()
        .find(|e| e.id == id)
        .cloned()
        .ok_or_else(|| format!("no dataset {id} in the catalog"))?;
    if entry.layers.is_empty() {
        return Err(format!("{id} has no annotation layers"));
    }
    let layers = pick_layers(&entry, args)?;
    let lock = h
        .catalog_panel()
        .load_lock(&id, config)
        .cloned()
        .ok_or_else(|| format!("{id} is not resolved yet: run catalog.resolve first"))?;
    let wanted: Vec<String> = args["slides"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    let (store, p) = h.project().ok_or("no project is open")?;
    let listed = block_on(store.list_slides(&p)).map_err(|e| e.to_string())?;
    let by_url: std::collections::HashMap<&str, &patina_catalog::LockRow> = lock
        .rows
        .iter()
        .filter(|r| r.role == "slide")
        .map(|r| (r.url.as_str(), r))
        .collect();
    let on: Vec<(String, String)> = listed
        .iter()
        .filter_map(|s| by_url.get(s.uri.as_str()).map(|r| (s, *r)))
        .filter(|(s, r)| {
            wanted.is_empty()
                || wanted
                    .iter()
                    .any(|w| *w == r.slide || *w == r.key || *w == s.id || *w == s.name)
        })
        .map(|(s, r)| (s.id.clone(), r.slide.clone()))
        .collect();
    if on.is_empty() {
        return Err(format!(
            "the open project has no {id} slides{}: add them with catalog.add-to-project",
            if wanted.is_empty() { "" } else { " of those" }
        ));
    }
    let out = run_layers(h, &entry, &lock, &layers, &on, config, args)?;
    h.project_changed();
    Ok(json!({"slides": on.len(), "layers": out}))
}

/// ", with Tumour contours on 111 slides (2,021 shapes)" for each layer
/// added, for the window's message.
pub(crate) fn layer_message(out: &[Value]) -> String {
    let mut m = String::new();
    for l in out {
        let n = l["slides"].as_u64().unwrap_or(0);
        let failed = l["failed"].as_array().map_or(0, Vec::len);
        if n == 0 && failed == 0 {
            continue;
        }
        let what = if l["becomes"] == "detections" {
            "detections"
        } else {
            "shapes"
        };
        m.push_str(&format!(
            ", with {} on {n} slides ({} {what})",
            l["title"].as_str().unwrap_or_default(),
            fmt_count(l["shapes"].as_u64().unwrap_or(0))
        ));
        if failed > 0 {
            m.push_str(&format!(", {failed} layer files failed"));
        }
    }
    m
}

/// 1234567 as "1,234,567".
fn fmt_count(n: u64) -> String {
    let d = n.to_string();
    let mut out = String::new();
    for (i, c) in d.chars().enumerate() {
        if i > 0 && (d.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

pub struct CatalogCommands;

impl Extension for CatalogCommands {
    fn name(&self) -> &'static str {
        "catalog"
    }

    fn register(&self, r: &mut Registry) {
        let obj = |props: Value, req: &[&str]| json!({"type": "object", "properties": props, "required": req});
        r.add(
            Command::with_args(
                "catalog.browse",
                "Data catalog…",
                Menu::Data,
                obj(
                    json!({
                        "id": {"type": "string", "description": "Show this dataset's slides"},
                        "query": {"type": "string", "description": "Or open the search with this query, as for catalog.search"}
                    }),
                    &[],
                ),
                |v: &mut dyn Viewer, args: &Value| v.catalog("browse", args),
            )
            .describe("Show the Data catalog: search public datasets where their publishers keep them, see a dataset's slides, and add them to a project (streamed) or download them."),
        );
        let mut add = |id: &'static str,
                       title: &'static str,
                       props: Value,
                       req: &[&str],
                       read_only: bool,
                       describe: &'static str| {
            let op = id.trim_start_matches("catalog.");
            let mut c = Command::with_args(
                id,
                title,
                Menu::Data,
                obj(props, req),
                move |v: &mut dyn Viewer, args: &Value| v.catalog(op, args),
            )
            .hidden()
            .describe(describe);
            if read_only {
                c = c.read_only();
            }
            r.add(c);
        };
        add(
            "catalog.search",
            "Search public datasets",
            json!({"query": {"type": "string", "description": "Words and facet:value terms, all of which must hold; values of one facet are alternatives. Facets: loads (streams, download), has (slides, region-annotations, cell-labels, slide-labels, masks, cell-tables, clinical, embeddings), organ, stain, modality, licence (open, non-commercial, not-stated, other), source (aws, google), state (loadable, verified, retired). Example: \"breast has:region-annotations licence:open\". Empty: every dataset."}}),
            &[],
            true,
            "Search the public dataset catalog. Returns the matching datasets (best first) with their licence, size, contents and how they load, and every facet's values with how many datasets each would match.",
        );
        let id = json!({"id": {"type": "string", "description": "A dataset id from catalog.list, such as camelyon16"}});
        add(
            "catalog.list",
            "List public datasets",
            json!({}),
            &[],
            true,
            "The public datasets in the catalog: id, title, licence, terms, slide count, size and source. Patina never hosts these; it reads them from their publishers.",
        );
        add(
            "catalog.show",
            "Show a public dataset",
            id.clone(),
            &["id"],
            true,
            "One dataset: licence and note, citation, description, file rules, and the last resolve if any.",
        );
        add(
            "catalog.resolve",
            "Resolve a public dataset",
            id.clone(),
            &["id"],
            false,
            "List the dataset's source and save a lock file (URL, size, checksum, case, slide, role, licence and action per file). Read-only at the source; reports drift since the last lock.",
        );
        let mut slides = id.clone();
        slides["filter"] = json!({"type": "string", "description": "Words: only slides whose case, slide, label or stain contains each"});
        slides["where"] = json!({"type": "string", "description": "Field terms over the slide's fields (case, slide, label, stain, size and, for IDC datasets, organ, fixative, embedding, objective, mpp, width, height): organ:ovary, -fixative:formalin, objective:>=40. One field's values are alternatives; different fields must all hold"});
        slides["limit"] =
            json!({"type": "integer", "description": "Most slides to return (default 50)"});
        add(
            "catalog.slides",
            "Slides of a public dataset",
            slides,
            &["id"],
            true,
            "The slides of a resolved dataset with their fields (from the lock and, for IDC datasets, the slide table), filtered by words and field terms, with the fields worth choosing by and their counts.",
        );
        let mut open = id;
        open["slide"] =
            json!({"type": "string", "description": "A slide name or key from catalog.slides"});
        open["url"] =
            json!({"type": "string", "description": "Or an s3:// or gs:// slide URL directly"});
        add(
            "catalog.open",
            "Open a public slide",
            open,
            &[],
            false,
            "Open a slide from a public dataset, streamed from its source with range requests and a local block cache (nothing is downloaded whole). Give id and slide, or url.",
        );
        let mut to_project = json!({"id": {"type": "string", "description": "A dataset id from catalog.list, such as camelyon16"}});
        to_project["slides"] = json!({"type": "array", "items": {"type": "string"}, "description": "Slide names or keys from catalog.slides; by default every slide that matches filter"});
        to_project["filter"] = json!({"type": "string", "description": "Words: only slides whose case, slide, label or stain contains each"});
        to_project["where"] = json!({"type": "string", "description": "Field terms, as for catalog.slides: organ:prostate fixative:formalin"});
        to_project["group"] = json!({"type": "boolean", "description": "Put slides in a dataset per catalog label, such as Normal and Tumor (default true)"});
        to_project["layers"] = json!({"type": "array", "items": {"type": "string"}, "description": "Annotation layers to add with the slides, by id from catalog.show (default: all the dataset has; [] for none)"});
        to_project["background"] = json!({"type": "boolean", "description": "Fetch and add the annotation layers in the background, with a strip across the window that can stop them; follow with catalog.job, stop with catalog.stop. Default: in the background when an agent asks and more than 1 GB of layer files is still to fetch"});
        to_project["phi_check"] = json!({"type": "boolean", "description": "Check the slides for PHI as they are added (default false: a public dataset's slides were released by their publisher, so they are marked public_source instead)"});
        r.add(
            Command::with_args(
                "catalog.job",
                "Data catalog job",
                Menu::Data,
                obj(json!({}), &[]),
                |v: &mut dyn Viewer, _: &Value| v.catalog("job", &json!({})),
            )
            .hidden()
            .read_only()
            .describe("The Data catalog's background job, if one runs: an agent's large load (annotation layers being fetched and added), an add to a server, or a download. {running, label, done, total, unit} while it runs; {running: false, result or error} once it ends."),
        );
        r.add(
            Command::with_args(
                "catalog.stop",
                "Stop the Data catalog job",
                Menu::Data,
                obj(json!({}), &[]),
                |v: &mut dyn Viewer, _: &Value| v.catalog("stop", &json!({})),
            )
            .hidden()
            .describe("Stop the Data catalog's background job after the slide or file in hand. What is done stays; adding again picks up the rest."),
        );
        r.add(
            Command::with_args(
                "catalog.plan",
                "Plan adding public slides",
                Menu::Data,
                obj(to_project.clone(), &["id"]),
                |v: &mut dyn Viewer, args: &Value| v.catalog("plan", args),
            )
            .hidden()
            .read_only()
            .describe("What catalog.add-to-project with the same arguments would do, without doing it: where the slides go, how many slides, cases and datasets, their size at the source (they stream; nothing is copied), slides that are download-only and left out, each annotation layer's slides and the bytes still to fetch for it against the free disk space (fits), and whether the slides are checked for PHI (by default not: public data is marked public_source). Use it before a large load."),
        );
        r.add(
            Command::with_args(
                "catalog.add-to-project",
                "Add public slides to project",
                Menu::Data,
                obj(to_project, &["id"]),
                |v: &mut dyn Viewer, args: &Value| v.catalog("add", args),
            )
            .hidden()
            .requires(patina_core::Action::Organise)
            .describe("Add a resolved dataset's streamable slides to the open project (or the library when none is open). Each slide's entry gets the catalog's case, label, stain, licence and file as key-values under source catalog:<id>, and slides go into a dataset per label. The dataset's annotation layers (such as CAMELYON16's tumour contours) come too, as locked annotations credited to their maker, unless layers says otherwise. Slide images are not downloaded or changed."),
        );
        let mut layer =
            json!({"id": {"type": "string", "description": "A dataset id, such as camelyon16"}});
        layer["layers"] = json!({"type": "array", "items": {"type": "string"}, "description": "Layer ids from catalog.show (default: all)"});
        layer["slides"] = json!({"type": "array", "items": {"type": "string"}, "description": "Slide names, keys or project slide ids (default: every slide of the dataset in the project)"});
        layer["background"] = json!({"type": "boolean", "description": "Fetch and add the annotation layers in the background, with a strip across the window that can stop them; follow with catalog.job, stop with catalog.stop. Default: in the background when an agent asks and more than 1 GB of layer files is still to fetch"});
        r.add(
            Command::with_args(
                "catalog.add-layer",
                "Add annotation layers",
                Menu::Data,
                obj(layer, &["id"]),
                |v: &mut dyn Viewer, args: &Value| v.catalog("add-layer", args),
            )
            .hidden()
            .requires(patina_core::Action::Annotate)
            .describe("Put a public dataset's annotation layers on the open project's slides from that dataset (matched by source URL). Each layer file is fetched once into the config folder, checked against the lock, and becomes locked annotations credited to their maker, with ids catalog-<dataset>-<layer>-<n>; detection layers (such as IDC's nuclei on TCGA-UVM) become detections whose parent is <dataset>/<layer>. Adding a layer again replaces its shapes or detections; other annotations and detections stay."),
        );
    }
}

/// Where the window's Add button puts slides.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AddTarget {
    /// The open project (or the slide library when none is open).
    Here,
    /// A project on a signed-in server, found or created by name.
    Server(String),
}

/// A server the window can add to: its key (URL) and name.
#[derive(Debug, Clone)]
pub struct ServerChoice {
    pub url: String,
    pub name: String,
}

/// What the app tells the window about where slides can go.
#[derive(Debug, Clone, Default)]
pub struct Targets {
    /// The open project's name and where it lives ("This computer" or a
    /// server's name); `None` with only the library open.
    pub project: Option<(String, String)>,
    /// The open project is on a server: its URL.
    pub project_server: Option<String>,
    pub servers: Vec<ServerChoice>,
}

/// An add the window asked for, carried out by the app.
#[derive(Debug, Clone)]
pub struct AddRequest {
    pub id: String,
    /// Lock keys of the slides.
    pub keys: Vec<String>,
    pub target: AddTarget,
    /// For a server target: the project's name.
    pub project: String,
    /// Annotation layers to add with the slides, by id.
    pub layers: Vec<String>,
    /// Check the slides for PHI as they are added ("Scan for PHI as they
    /// load"); off by default for public data.
    pub phi_check: bool,
}

/// A background job the window shows: an add to a server, or a download.
pub struct CatalogJob {
    pub label: String,
    progress: std::sync::Arc<std::sync::Mutex<JobProgress>>,
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// The download folder and the file being fetched, for live bytes.
    watch: Option<PathBuf>,
}

#[derive(Default, Clone)]
pub(crate) struct JobProgress {
    done: u64,
    total: u64,
    /// Bytes or slides: how `done` and `total` read.
    bytes: bool,
    current: Option<PathBuf>,
    finished: Option<Result<String, String>>,
    /// A server project changed; the app reloads it.
    reload: bool,
    /// Project slides a layer job changed, and whether it added detections.
    touched: Vec<String>,
    detections: bool,
}

impl CatalogJob {
    fn new(label: String, bytes: bool, total: u64) -> Self {
        Self {
            label,
            progress: std::sync::Arc::new(std::sync::Mutex::new(JobProgress {
                total,
                bytes,
                ..Default::default()
            })),
            cancel: Default::default(),
            watch: None,
        }
    }

    fn snapshot(&self) -> JobProgress {
        self.progress.lock().map(|p| p.clone()).unwrap_or_default()
    }
}

/// Columns the slide table sorts by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SortBy {
    #[default]
    Case,
    Slide,
    Label,
    Size,
}

/// The window's own state beyond the panel's.
#[derive(Default)]
pub struct Browse {
    /// Ticked lock keys, for the selected dataset.
    ticked: std::collections::BTreeSet<String>,
    /// Labels shown (none chosen: all).
    labels: std::collections::BTreeSet<String>,
    sort: SortBy,
    descending: bool,
    group_by_case: bool,
    target: Option<AddTarget>,
    project_name: String,
    download_dir: Option<PathBuf>,
    /// Datasets listed automatically this session (once each).
    auto_listed: std::collections::BTreeSet<String>,
    pub job: Option<CatalogJob>,
    /// The last job's outcome, shown in the bar.
    pub message: Option<Result<String, String>>,
    /// A project to reload after a server add.
    pub want_reload: bool,
    /// An add the window asked for.
    pub want_add_to: Option<AddRequest>,
    /// Annotation layers unticked (`<dataset>/<layer>`); the rest come
    /// with Add.
    layers_off: std::collections::BTreeSet<String>,
    /// "Scan for PHI as they load", off by default.
    phi_check: bool,
}

fn gb(b: u64) -> String {
    if b >= 1_000_000_000 {
        format!("{:.1} GB", b as f64 / 1e9)
    } else {
        format!("{:.0} MB", b as f64 / 1e6)
    }
}

impl CatalogPanel {
    /// Start registering `rows` in a server project, in the background.
    #[allow(clippy::too_many_arguments)]
    pub fn start_server_add(
        &mut self,
        store: std::sync::Arc<patina_remote::ServerStore>,
        entry: Entry,
        lock: Lock,
        rows: Vec<patina_catalog::LockRow>,
        project: String,
        // The annotation layers to put on the slides, and the folder their
        // files are fetched into.
        (layers, files): (Vec<patina_catalog::Layer>, PathBuf),
        phi_check: bool,
    ) {
        let job = CatalogJob::new(
            format!("Adding {} slides to {project}", rows.len()),
            false,
            rows.len() as u64,
        );
        let progress = job.progress.clone();
        let cancel = job.cancel.clone();
        std::thread::spawn(move || {
            let set = |f: &dyn Fn(&mut JobProgress)| {
                if let Ok(mut p) = progress.lock() {
                    f(&mut p);
                }
            };
            let result = (|| {
                let (pid, created) = crate::catalog_add::server_project(&store, &project, &entry)?;
                let out = crate::catalog_add::register_rows(
                    &store,
                    &pid,
                    &lock,
                    &rows,
                    phi_check,
                    &mut |done, _, _| set(&|p| p.done = done as u64),
                )?;
                let mut msg = format!(
                    "{} {project}: {} added, {} already there",
                    if created { "Created" } else { "Added to" },
                    out.added,
                    out.existing
                );
                if out.failed > 0 {
                    msg.push_str(&format!(
                        ", {} failed ({})",
                        out.failed,
                        out.errors.join("; ")
                    ));
                }
                if !layers.is_empty() {
                    let listed = crate::loader::block_on(
                        patina_core::project::ProjectStore::list_slides(store.as_ref(), &pid),
                    )
                    .map_err(|e| e.to_string())?;
                    let on: Vec<(String, String)> = listed
                        .iter()
                        .filter_map(|s| {
                            rows.iter()
                                .find(|r| r.url == s.uri)
                                .map(|r| (s.id.clone(), r.slide.clone()))
                        })
                        .collect();
                    let (out, _) = layers_onto(
                        store.as_ref(),
                        &pid,
                        &entry,
                        &lock,
                        &layers,
                        &on,
                        &files,
                        Ctl {
                            cancel: Some(cancel.as_ref()),
                            progress: None,
                        },
                    );
                    msg.push_str(&layer_message(&out));
                }
                msg.push_str(". The server is checking the new slides for PHI.");
                Ok(msg)
            })();
            set(&|p| {
                p.finished = Some(result.clone());
                p.reload = true;
            });
        });
        self.browse.job = Some(job);
        self.browse.message = None;
    }

    /// Start downloading `rows` into `dir`, in the background, after the
    /// window checked the space.
    fn start_download(&mut self, rows: Vec<patina_catalog::LockRow>, dir: PathBuf) {
        let total: u64 = rows.iter().map(|r| r.size).sum();
        let mut job = CatalogJob::new(
            format!("Downloading {} files to {}", rows.len(), dir.display()),
            true,
            total,
        );
        job.watch = Some(dir.clone());
        let (progress, cancel) = (job.progress.clone(), job.cancel.clone());
        std::thread::spawn(move || {
            let set = |f: &dyn Fn(&mut JobProgress)| {
                if let Ok(mut p) = progress.lock() {
                    f(&mut p);
                }
            };
            let mut done = 0u64;
            let mut fetched = 0;
            let mut result = Ok(());
            for row in &rows {
                if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                    result = Err("stopped".to_owned());
                    break;
                }
                set(&|p| p.current = patina_catalog::destination(row, &dir));
                let mut tries = 0;
                let r = loop {
                    match patina_catalog::fetch(row, &dir) {
                        Err(e) if tries < 2 && e.contains("bytes, the lock says") => tries += 1,
                        other => break other,
                    }
                };
                match r {
                    Ok(o) => {
                        if o.downloaded {
                            fetched += 1;
                        }
                    }
                    Err(e) => {
                        result = Err(e);
                        break;
                    }
                }
                done += row.size;
                set(&|p| {
                    p.done = done;
                    p.current = None;
                });
            }
            let msg = match result {
                Ok(()) => Ok(format!(
                    "Downloaded {fetched} files ({} checked) to {}",
                    rows.len(),
                    dir.display()
                )),
                Err(e) => Err(format!(
                    "Download {}: {e}. Downloading again resumes it.",
                    if e == "stopped" { "stopped" } else { "failed" }
                )),
            };
            set(&|p| p.finished = Some(msg.clone()));
        });
        self.browse.job = Some(job);
        self.browse.message = None;
    }

    /// Put annotation layers on project slides in the background (an
    /// agent's large load), stoppable between slides.
    #[allow(clippy::too_many_arguments)]
    pub fn start_layer_job(
        &mut self,
        store: std::sync::Arc<dyn patina_core::project::ProjectStore>,
        p: patina_core::project::ProjectId,
        entry: Entry,
        lock: Lock,
        layers: Vec<patina_catalog::Layer>,
        on: Vec<(String, String)>,
        dir: PathBuf,
        label: String,
        total: u64,
    ) {
        let job = CatalogJob::new(label, false, total);
        let (progress, cancel) = (job.progress.clone(), job.cancel.clone());
        std::thread::spawn(move || {
            let (out, touched) = layers_onto(
                store.as_ref(),
                &p,
                &entry,
                &lock,
                &layers,
                &on,
                &dir,
                Ctl {
                    cancel: Some(cancel.as_ref()),
                    progress: Some(progress.as_ref()),
                },
            );
            let stopped = cancel.load(std::sync::atomic::Ordering::Relaxed);
            let msg = layer_message(&out);
            let msg = msg.trim_start_matches(", ").replacen("with ", "Added ", 1);
            let result = if stopped {
                Err(format!(
                    "Stopped. {}",
                    if msg.is_empty() {
                        "Nothing was added."
                    } else {
                        msg.as_str()
                    }
                ))
            } else {
                Ok(if msg.is_empty() {
                    "No layer files to add.".to_owned()
                } else {
                    msg
                })
            };
            if let Ok(mut pr) = progress.lock() {
                pr.touched = touched.into_iter().collect();
                pr.detections = layers.iter().any(|l| l.detections());
                pr.finished = Some(result);
            }
        });
        self.browse.message = None;
        self.browse.job = Some(job);
    }

    /// The running job, or the last one's outcome, for `catalog.job`.
    pub fn job_json(&self) -> Value {
        match &self.browse.job {
            Some(job) => {
                let p = job.snapshot();
                json!({
                    "running": true,
                    "label": job.label,
                    "done": p.done,
                    "total": p.total,
                    "unit": if p.bytes { "bytes" } else { "slides" },
                    "stopping": job.cancel.load(std::sync::atomic::Ordering::Relaxed),
                })
            }
            None => match &self.browse.message {
                Some(Ok(m)) => json!({"running": false, "result": m}),
                Some(Err(m)) => json!({"running": false, "error": m}),
                None => json!({"running": false}),
            },
        }
    }

    /// Stop the running job (after the slide or file in hand).
    pub fn stop_job(&mut self) -> bool {
        match &self.browse.job {
            Some(job) => {
                job.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                true
            }
            None => false,
        }
    }

    /// Collect a finished job's outcome.
    pub fn poll_job(&mut self) {
        let Some(job) = &self.browse.job else { return };
        let p = job.snapshot();
        if let Some(done) = p.finished {
            if !p.touched.is_empty() {
                self.finished_layers = Some((p.touched.clone(), p.detections));
            }
            self.browse.want_reload |= p.reload;
            self.browse.message = Some(done);
            self.browse.job = None;
        }
    }
}

/// While the Data catalog is closed, its running job (an agent's load, an
/// add to a server, a download) as a strip across the top of the window,
/// with Stop.
pub fn job_strip(ui: &mut egui::Ui, panel: &mut CatalogPanel) {
    panel.poll_job();
    let Some(job) = &panel.browse.job else { return };
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_millis(250));
    let p = job.snapshot();
    let frac = if p.total == 0 {
        0.0
    } else {
        p.done as f32 / p.total as f32
    };
    let text = if p.bytes {
        format!("{}: {} of {}", job.label, gb(p.done), gb(p.total))
    } else {
        format!("{}: {} of {}", job.label, p.done, p.total)
    };
    egui::Panel::top("catalog-job").show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.add(
                egui::ProgressBar::new(frac.clamp(0.0, 1.0))
                    .text(text)
                    .desired_width(ui.available_width() - 140.0),
            );
            let stopping = job.cancel.load(std::sync::atomic::Ordering::Relaxed);
            if stopping {
                ui.weak("Stopping…");
            } else if ui
                .button("Stop")
                .on_hover_text("Stops after the slide or file in hand; what is done stays")
                .clicked()
            {
                job.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
            }
        });
    });
}

/// Draw the Data catalog over the whole window: the search page, or one
/// dataset's slides with the action bar. A slide to open lands in
/// `panel.want_open`, an add in `panel.browse.want_add_to`.
pub fn screen(
    ui: &mut egui::Ui,
    panel: &mut CatalogPanel,
    config: Option<&std::path::Path>,
    targets: &Targets,
) {
    if !panel.open {
        return;
    }
    let ctx = ui.ctx().clone();
    panel.poll(config);
    panel.poll_job();
    if panel.busy() || panel.browse.job.is_some() {
        ctx.request_repaint_after(std::time::Duration::from_millis(200));
    }
    if crate::dialog::escape(&ctx) {
        if panel.dataset_open {
            panel.dataset_open = false;
        } else {
            panel.open = false;
            return;
        }
    }
    let entries: Vec<Entry> = panel.entries(config).to_vec();
    let chosen = panel
        .selected
        .as_ref()
        .and_then(|id| entries.iter().find(|e| &e.id == id))
        .cloned();
    match chosen {
        Some(e) if panel.dataset_open => dataset_page(ui, panel, config, targets, &e),
        _ => {
            panel.dataset_open = false;
            search_page(ui, panel, &entries);
        }
    }
}

/// Make `e` the chosen dataset, clearing the last one's table state.
fn choose(panel: &mut CatalogPanel, e: &Entry) {
    if panel.selected.as_deref() != Some(e.id.as_str()) {
        panel.selected = Some(e.id.clone());
        panel.filter.clear();
        panel.browse.ticked.clear();
        panel.browse.labels.clear();
        panel.browse.project_name = e.title.clone();
    }
}

/// A facet value as shown beside its count.
fn facet_value(f: Facet, v: &str) -> String {
    match (f, v) {
        (Facet::Loads, "streams") => "Streams from source".into(),
        (Facet::Loads, "download") => "Download only".into(),
        (Facet::Licence, "open") => "Open (CC0, CC BY)".into(),
        (Facet::Licence, "non-commercial") => "Non-commercial".into(),
        (Facet::Licence, "not-stated") => "Not stated".into(),
        (Facet::Source, "aws") => "Amazon S3".into(),
        (Facet::Source, "google") => "Google Cloud".into(),
        (Facet::Stain, _) if v.contains("&") || v.len() <= 4 => v.to_uppercase(),
        _ => {
            let v = v.replace('-', " ");
            let mut c = v.chars();
            c.next()
                .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
                .unwrap_or_default()
        }
    }
}

/// A small rounded tag.
fn chip(ui: &mut egui::Ui, text: &str, kind: Chip) {
    let (fill, fg) = match (kind, ui.visuals().dark_mode) {
        (Chip::Good, true) => (
            egui::Color32::from_rgb(29, 77, 53),
            egui::Color32::from_rgb(185, 240, 208),
        ),
        (Chip::Good, false) => (
            egui::Color32::from_rgb(217, 242, 227),
            egui::Color32::from_rgb(20, 83, 45),
        ),
        (Chip::Warn, true) => (
            egui::Color32::from_rgb(90, 58, 20),
            egui::Color32::from_rgb(255, 217, 168),
        ),
        (Chip::Warn, false) => (
            egui::Color32::from_rgb(253, 231, 214),
            egui::Color32::from_rgb(124, 45, 18),
        ),
        (Chip::Plain, _) => (ui.visuals().faint_bg_color, ui.visuals().text_color()),
    };
    egui::Frame::new()
        .fill(fill)
        .corner_radius(8.0)
        .inner_margin(egui::Margin::symmetric(7, 1))
        .show(ui, |ui| {
            ui.add(
                egui::Label::new(egui::RichText::new(text).small().color(fg))
                    .wrap_mode(egui::TextWrapMode::Extend),
            );
        });
}

#[derive(Clone, Copy)]
enum Chip {
    Good,
    Warn,
    Plain,
}

/// The chips for an entry: how it loads, licence, contents.
fn entry_chips(ui: &mut egui::Ui, e: &Entry) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        match patina_catalog::search::loads(e) {
            "streams" => chip(ui, "Streams", Chip::Good),
            _ => chip(ui, "Download only", Chip::Plain),
        }
        let class = patina_catalog::search::licence_class(&e.licence);
        let licence = if e.licence == "NOASSERTION" {
            "Licence not stated"
        } else {
            e.licence.as_str()
        };
        chip(
            ui,
            licence,
            if class == "open" {
                Chip::Plain
            } else {
                Chip::Warn
            },
        );
        for c in e.contents.iter().filter(|c| c.as_str() != "slides") {
            chip(ui, &facet_value(Facet::Has, c), Chip::Plain);
        }
        if e.state == "verified" {
            chip(ui, "Verified", Chip::Plain);
        }
        if e.state == "retired" {
            chip(ui, "Retired", Chip::Warn);
        }
    });
}

fn search_page(ui: &mut egui::Ui, panel: &mut CatalogPanel, entries: &[Entry]) {
    let q = Query::parse(&panel.search);
    let hits: Vec<Entry> = patina_catalog::search(entries, &q)
        .into_iter()
        .cloned()
        .collect();
    egui::Panel::top("catalog-search-bar").show(ui, |ui| {
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.heading("Data catalog");
            ui.add_space(12.0);
            let w = (ui.available_width() - 150.0).max(220.0);
            ui.add(
                egui::TextEdit::singleline(&mut panel.search)
                    .hint_text("Search: breast, camelyon, organ:breast has:region-annotations")
                    .desired_width(w),
            );
            if !panel.search.is_empty() && ui.button("Clear").clicked() {
                panel.search.clear();
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .button("Close")
                    .on_hover_text("Back to the viewer (Esc)")
                    .clicked()
                {
                    panel.open = false;
                }
            });
        });
        if !q.facets.is_empty() {
            ui.horizontal_wrapped(|ui| {
                for (f, vs) in &q.facets {
                    for v in vs {
                        if ui
                            .button(format!("{}: {} ×", f.title(), facet_value(*f, v)))
                            .on_hover_text("Remove this filter")
                            .clicked()
                        {
                            let mut q2 = q.clone();
                            q2.unpick(*f, v);
                            panel.search = q2.text();
                        }
                    }
                }
            });
        }
        for e in &panel.errors {
            ui.colored_label(egui::Color32::from_rgb(220, 120, 60), e);
        }
        ui.add_space(6.0);
    });
    egui::Panel::left("catalog-facets")
        .resizable(false)
        .default_size(220.0)
        .show(ui, |ui| {
            egui::ScrollArea::vertical()
                .id_salt("catalog-facets")
                .show(ui, |ui| {
                    ui.add_space(6.0);
                    for (f, values) in patina_catalog::facet_counts(entries, &q) {
                        // Every entry in one state, or one source, says nothing.
                        if values.len() < 2 && !values.iter().any(|c| c.picked) {
                            continue;
                        }
                        ui.label(
                            egui::RichText::new(f.title().to_uppercase())
                                .small()
                                .weak()
                                .strong(),
                        );
                        for c in values {
                            let text = format!("{}  {}", facet_value(f, &c.value), c.count);
                            if ui.add(egui::Button::selectable(c.picked, text)).clicked() {
                                let mut q2 = q.clone();
                                if c.picked {
                                    q2.unpick(f, &c.value);
                                } else {
                                    q2.pick(f, &c.value);
                                }
                                panel.search = q2.text();
                            }
                        }
                        ui.add_space(10.0);
                    }
                });
        });
    let shown = panel
        .selected
        .as_ref()
        .and_then(|id| hits.iter().find(|e| &e.id == id))
        .or(hits.first())
        .cloned();
    if let Some(e) = &shown {
        egui::Panel::right("catalog-preview")
            .resizable(true)
            .default_size(330.0)
            .min_size(260.0)
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("catalog-preview")
                    .show(ui, |ui| {
                        preview(ui, panel, e);
                    });
            });
    }
    egui::CentralPanel::default().show(ui, |ui| {
        let n = hits.len();
        ui.label(
            egui::RichText::new(match n {
                1 => "1 dataset".to_owned(),
                n => format!("{n} datasets"),
            })
            .weak(),
        );
        ui.add_space(4.0);
        if hits.is_empty() {
            ui.label("No datasets match. Remove a filter or try other words.");
        }
        egui::ScrollArea::vertical()
            .id_salt("catalog-results")
            .show(ui, |ui| {
                for e in &hits {
                    let on = shown.as_ref().is_some_and(|s| s.id == e.id);
                    let v = ui.visuals();
                    let frame = egui::Frame::group(ui.style())
                        .fill(if on {
                            v.selection.bg_fill.gamma_multiply(0.35)
                        } else {
                            v.extreme_bg_color
                        })
                        .stroke(if on {
                            v.selection.stroke
                        } else {
                            v.widgets.noninteractive.bg_stroke
                        })
                        .corner_radius(8.0)
                        .inner_margin(egui::Margin::symmetric(12, 10));
                    let r = frame
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                ui.label(egui::RichText::new(&e.title).strong());
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        ui.label(
                                            egui::RichText::new(format!(
                                                "{} slides · {}",
                                                e.slides,
                                                gb(e.size_bytes)
                                            ))
                                            .small()
                                            .weak(),
                                        );
                                    },
                                );
                            });
                            if !e.description.is_empty() {
                                ui.label(egui::RichText::new(&e.description).small());
                            }
                            entry_chips(ui, e);
                        })
                        .response
                        .interact(egui::Sense::click());
                    if r.clicked() {
                        choose(panel, e);
                    }
                    if r.double_clicked() {
                        choose(panel, e);
                        panel.dataset_open = true;
                    }
                    ui.add_space(6.0);
                }
            });
    });
}

/// The right-hand summary of the highlighted dataset.
fn preview(ui: &mut egui::Ui, panel: &mut CatalogPanel, e: &Entry) {
    ui.add_space(6.0);
    ui.heading(&e.title);
    ui.label(
        egui::RichText::new(format!("{} · {}", e.version, e.source_url()))
            .small()
            .weak(),
    );
    ui.add_space(6.0);
    egui::Grid::new(("catalog-preview-facts", &e.id))
        .num_columns(2)
        .striped(false)
        .spacing([12.0, 4.0])
        .show(ui, |ui| {
            let row = |ui: &mut egui::Ui, k: &str, v: String| {
                ui.label(egui::RichText::new(k).weak());
                ui.label(v);
                ui.end_row();
            };
            row(ui, "Slides", e.slides.to_string());
            row(ui, "Size", gb(e.size_bytes));
            row(ui, "Licence", e.licence.clone());
            if !e.organs.is_empty() {
                row(ui, "Organ", e.organs.join(", "));
            }
            if !e.stains.is_empty() {
                row(ui, "Stain", e.stains.join(", "));
            }
            row(
                ui,
                "Loads",
                match patina_catalog::search::loads(e) {
                    "streams" => "streams from the source".into(),
                    _ => "download only".into(),
                },
            );
            row(ui, "State", facet_value(Facet::State, &e.state));
        });
    ui.add_space(6.0);
    entry_chips(ui, e);
    ui.add_space(6.0);
    if !e.description.is_empty() {
        ui.label(&e.description);
    }
    if !e.licence_note.is_empty() {
        ui.label(egui::RichText::new(&e.licence_note).small().weak());
    }
    if !e.retired.is_empty() {
        ui.colored_label(
            egui::Color32::from_rgb(220, 120, 60),
            format!("Retired: {}", e.retired),
        );
    }
    ui.add_space(4.0);
    if patina_catalog::search::loads(e) == "streams" {
        ui.label(
            egui::RichText::new(format!(
                "Slides stream from {}. Nothing is copied unless you choose Download.",
                e.source_url()
            ))
            .small(),
        );
    }
    if !e.citation.is_empty() {
        ui.label(egui::RichText::new(format!("Cite: {}", e.citation)).small());
    }
    ui.horizontal_wrapped(|ui| {
        if !e.homepage.is_empty() {
            ui.hyperlink_to("Homepage", &e.homepage);
        }
        if !e.kb.is_empty() {
            ui.hyperlink_to(
                "What the knowledge base says",
                patina_catalog::kb_url(&e.kb),
            );
        }
    });
    ui.add_space(10.0);
    if ui
        .add(
            egui::Button::new(egui::RichText::new("Open dataset").strong())
                .min_size(egui::vec2(140.0, 28.0)),
        )
        .on_hover_text("See its slides, then add them to a project or download them")
        .clicked()
    {
        choose(panel, e);
        panel.dataset_open = true;
    }
}

/// One dataset: its slides, filters and the action bar.
fn dataset_page(
    ui: &mut egui::Ui,
    panel: &mut CatalogPanel,
    config: Option<&std::path::Path>,
    targets: &Targets,
    e: &Entry,
) {
    let e = e.clone();
    let id = e.id.clone();
    if panel.browse.project_name.is_empty() {
        panel.browse.project_name = e.title.clone();
    }
    // Listing is cheap (a second or so): do it on choosing.
    let has_lock = panel.load_lock(&id, config).is_some();
    if !has_lock && !panel.busy() && panel.browse.auto_listed.insert(id.clone()) {
        panel.start_resolve(&e);
    }
    let lock = panel.load_lock(&id, config).cloned();
    let q = patina_catalog::SlideQuery::parse(&panel.filter);
    let all_rows: Vec<patina_catalog::SlideRow> = lock
        .as_ref()
        .map(|l| patina_catalog::slide_rows(&e, l))
        .unwrap_or_default();
    let facets = patina_catalog::slide_facets(&all_rows);
    let mut rows: Vec<patina_catalog::LockRow> = all_rows
        .iter()
        .filter(|r| panel.browse.labels.is_empty() || panel.browse.labels.contains(&r.lock.dataset))
        .filter(|r| q.matches(r))
        .map(|r| r.lock.clone())
        .collect();
    let b = &panel.browse;
    let key = |r: &patina_catalog::LockRow| match b.sort {
        SortBy::Case => (r.case.clone(), r.slide.clone(), 0),
        SortBy::Slide => (r.slide.clone(), String::new(), 0),
        SortBy::Label => (r.dataset.clone(), r.case.clone(), 0),
        SortBy::Size => (String::new(), String::new(), r.size),
    };
    rows.sort_by_key(key);
    if panel.browse.descending {
        rows.reverse();
    }
    // What the actions act on: the ticked slides, else all shown.
    let ticked: Vec<&patina_catalog::LockRow> = rows
        .iter()
        .filter(|r| panel.browse.ticked.contains(&r.key))
        .collect();
    let chosen: Vec<&patina_catalog::LockRow> = if ticked.is_empty() {
        rows.iter().collect()
    } else {
        ticked
    };
    let chosen_bytes: u64 = chosen.iter().map(|r| r.size).sum();
    let what = if panel.browse.ticked.is_empty() {
        format!("{} slides", chosen.len())
    } else {
        format!("{} ticked slides", chosen.len())
    };

    // Bottom: the actions, always in view.
    egui::Panel::bottom("catalog-actions")
        .resizable(false)
        .show(ui, |ui| {
            ui.add_space(6.0);
            action_bar(
                ui,
                panel,
                &e,
                lock.as_ref(),
                &chosen,
                chosen_bytes,
                &what,
                targets,
            );
            ui.add_space(4.0);
        });

    egui::CentralPanel::default().show(ui, |ui| {
        ui.horizontal(|ui| {
            if ui
                .button("‹ Data catalog")
                .on_hover_text("Back to the search (Esc)")
                .clicked()
            {
                panel.dataset_open = false;
            }
            ui.heading(&e.title);
        });
        ui.label(
            egui::RichText::new(format!(
                "{} · {} · terms: {}",
                e.source_url(),
                e.licence,
                e.terms
            ))
            .small()
            .weak(),
        );
        egui::CollapsingHeader::new("About this dataset")
            .id_salt(("catalog-about", &id))
            .default_open(false)
            .show(ui, |ui| {
                if !e.description.is_empty() {
                    ui.label(&e.description);
                }
                if !e.licence_note.is_empty() {
                    ui.label(egui::RichText::new(&e.licence_note).weak());
                }
                if !e.citation.is_empty() {
                    ui.label(format!("Cite: {}", e.citation));
                }
                if !e.homepage.is_empty() {
                    ui.hyperlink(&e.homepage);
                }
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(!panel.busy(), egui::Button::new("List the source again"))
                        .on_hover_text(
                            "Ask the source for its files again and save a new lock file",
                        )
                        .clicked()
                    {
                        panel.start_resolve(&e);
                    }
                    if let Some(l) = &lock {
                        ui.label(
                            egui::RichText::new(format!("listed {}", l.resolved))
                                .small()
                                .weak(),
                        );
                    }
                });
            });
        if panel.busy() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(&panel.status);
            });
        } else if lock.is_none() && !panel.status.is_empty() {
            ui.colored_label(egui::Color32::from_rgb(220, 120, 60), &panel.status);
        }
        let Some(lock) = &lock else { return };
        ui.separator();
        // Filters: search, label chips, grouping.
        ui.horizontal_wrapped(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut panel.filter)
                    .hint_text("Search, or organ:ovary objective:>=40 …")
                    .desired_width(260.0),
            );
            let labels: std::collections::BTreeSet<String> = lock
                .rows
                .iter()
                .filter(|r| r.role == "slide" && !r.dataset.is_empty())
                .map(|r| r.dataset.clone())
                .collect();
            for l in &labels {
                let on = panel.browse.labels.contains(l);
                let n = lock
                    .rows
                    .iter()
                    .filter(|r| r.role == "slide" && &r.dataset == l)
                    .count();
                if ui
                    .selectable_label(on, format!("{} {n}", dataset_name(l)))
                    .clicked()
                {
                    if on {
                        panel.browse.labels.remove(l);
                    } else {
                        panel.browse.labels.insert(l.clone());
                    }
                }
            }
            ui.separator();
            ui.checkbox(&mut panel.browse.group_by_case, "Group by case");
            let cases: std::collections::BTreeSet<&str> =
                rows.iter().map(|r| r.case.as_str()).collect();
            ui.label(
                egui::RichText::new(format!(
                    "{} slides, {} cases, {}",
                    rows.len(),
                    cases.len(),
                    gb(rows.iter().map(|r| r.size).sum())
                ))
                .weak(),
            );
        });
        field_choices(ui, panel, &facets);
        layer_ticks(ui, panel, &e, lock);
        ui.add_space(2.0);
        slide_table(ui, panel, &rows);
    });
}

/// A row per field worth choosing by (from the slide table: organ,
/// fixative, objective, …), its values as chips with counts; a click adds
/// or removes `field:value` in the search box. Label has its own chips.
fn field_choices(
    ui: &mut egui::Ui,
    panel: &mut CatalogPanel,
    facets: &[(String, Vec<(String, usize)>)],
) {
    let q = patina_catalog::SlideQuery::parse(&panel.filter);
    for (field, values) in facets.iter().filter(|(f, _)| f != "label") {
        ui.horizontal_wrapped(|ui| {
            let mut name = field.clone();
            if let Some(c) = name.get_mut(..1) {
                c.make_ascii_uppercase();
            }
            ui.label(egui::RichText::new(name).strong());
            for (v, n) in values {
                if ui
                    .selectable_label(q.has(field, v), format!("{v} {n}"))
                    .on_hover_text(format!("Only slides with {field} {v} (again to undo)"))
                    .clicked()
                {
                    panel.filter = patina_catalog::SlideQuery::toggle(&panel.filter, field, v);
                }
            }
        });
    }
}

/// The dataset's annotation layers, ticked to come with Add: title, who
/// made them and how many of the slides they cover.
fn layer_ticks(ui: &mut egui::Ui, panel: &mut CatalogPanel, e: &Entry, lock: &Lock) {
    if e.layers.is_empty() {
        return;
    }
    let slides = lock.rows.iter().filter(|r| r.role == "slide").count();
    ui.horizontal_wrapped(|ui| {
        ui.label(egui::RichText::new("Annotation layers").strong());
        for l in &e.layers {
            let tag = l.tag(&e.id);
            let mut on = !panel.browse.layers_off.contains(&tag);
            let r = ui
                .checkbox(&mut on, &l.title)
                .on_hover_text(format!(
                    "{}{}Added with the slides as locked annotations, credited to their maker. Untick to leave them out.",
                    l.description,
                    if l.description.is_empty() { "" } else { "\n\n" }
                ));
            if r.changed() {
                if on {
                    panel.browse.layers_off.remove(&tag);
                } else {
                    panel.browse.layers_off.insert(tag);
                }
            }
            ui.label(
                egui::RichText::new(format!(
                    "{} · {} of {slides} slides",
                    l.maker,
                    l.coverage(lock)
                ))
                .small()
                .weak(),
            );
        }
    });
}

const W_TICK: f32 = 22.0;
const W_OPEN: f32 = 52.0;
const W_CASE: f32 = 120.0;
const W_LABEL: f32 = 90.0;
const W_SIZE: f32 = 72.0;

fn slide_table(ui: &mut egui::Ui, panel: &mut CatalogPanel, rows: &[patina_catalog::LockRow]) {
    let row_h = ui.text_style_height(&egui::TextStyle::Body) + 8.0;
    let slide_w = |ui: &egui::Ui| {
        (ui.available_width() - W_TICK - W_OPEN - W_CASE - W_LABEL - W_SIZE - 40.0).max(160.0)
    };
    // Header: tick all, and sortable columns.
    ui.horizontal(|ui| {
        let all = !rows.is_empty() && rows.iter().all(|r| panel.browse.ticked.contains(&r.key));
        let mut a = all;
        if ui
            .add_sized([W_TICK, row_h], egui::Checkbox::without_text(&mut a))
            .on_hover_text("Tick every slide shown")
            .changed()
        {
            for r in rows {
                if a {
                    panel.browse.ticked.insert(r.key.clone());
                } else {
                    panel.browse.ticked.remove(&r.key);
                }
            }
        }
        let sw = slide_w(ui);
        let mut head = |ui: &mut egui::Ui, title: &str, by: SortBy, w: f32| {
            let b = &mut panel.browse;
            let arrow = if b.sort == by {
                if b.descending { " ▼" } else { " ▲" }
            } else {
                ""
            };
            let r = ui.add_sized(
                [w, row_h],
                egui::Button::new(egui::RichText::new(format!("{title}{arrow}")).strong())
                    .frame(false),
            );
            if r.clicked() {
                if b.sort == by {
                    b.descending = !b.descending;
                } else {
                    b.sort = by;
                    b.descending = false;
                }
            }
        };
        head(ui, "Case", SortBy::Case, W_CASE);
        head(ui, "Slide", SortBy::Slide, sw);
        head(ui, "Label", SortBy::Label, W_LABEL);
        head(ui, "Size", SortBy::Size, W_SIZE);
    });
    ui.separator();
    egui::ScrollArea::vertical()
        .id_salt("catalog-slides")
        .auto_shrink([false, false])
        .show_rows(ui, row_h, rows.len(), |ui, range| {
            let sw = slide_w(ui);
            for i in range {
                let r = &rows[i];
                let first_of_case = i == 0 || rows[i - 1].case != r.case;
                ui.horizontal(|ui| {
                    let mut t = panel.browse.ticked.contains(&r.key);
                    if ui
                        .add_sized([W_TICK, row_h], egui::Checkbox::without_text(&mut t))
                        .changed()
                    {
                        if t {
                            panel.browse.ticked.insert(r.key.clone());
                        } else {
                            panel.browse.ticked.remove(&r.key);
                        }
                    }
                    let case = if !panel.browse.group_by_case
                        || first_of_case
                        || panel.browse.sort != SortBy::Case
                    {
                        egui::RichText::new(&r.case)
                    } else {
                        egui::RichText::new("  ″").weak()
                    };
                    ui.add_sized([W_CASE, row_h], egui::Label::new(case).truncate());
                    ui.add_sized([sw, row_h], egui::Label::new(&r.slide).truncate())
                        .on_hover_text(format!("{}\n{}", r.key, r.url));
                    ui.add_sized(
                        [W_LABEL, row_h],
                        egui::Label::new(dataset_name(&r.dataset)).truncate(),
                    );
                    ui.add_sized([W_SIZE, row_h], egui::Label::new(gb(r.size)));
                    let stream = r.action == "stream";
                    if ui
                        .add_enabled(stream, egui::Button::new("Open").small())
                        .on_hover_text(if stream {
                            "Open this slide, streamed from the source"
                        } else {
                            "This file is download-only"
                        })
                        .clicked()
                    {
                        panel.want_open = Some(r.url.clone());
                    }
                });
                if panel.browse.group_by_case
                    && panel.browse.sort == SortBy::Case
                    && rows.get(i + 1).is_some_and(|n| n.case != r.case)
                {
                    // A thin rule between cases.
                    let y = ui.cursor().top();
                    ui.painter().hline(
                        ui.max_rect().x_range(),
                        y,
                        ui.visuals().widgets.noninteractive.bg_stroke,
                    );
                }
            }
        });
}

#[allow(clippy::too_many_arguments)]
fn action_bar(
    ui: &mut egui::Ui,
    panel: &mut CatalogPanel,
    e: &Entry,
    lock: Option<&Lock>,
    chosen: &[&patina_catalog::LockRow],
    chosen_bytes: u64,
    what: &str,
    targets: &Targets,
) {
    let busy = panel.browse.job.is_some();
    let ready = lock.is_some() && !chosen.is_empty() && !busy;
    // Where Add puts slides.
    let here_label = match &targets.project {
        Some((name, source)) => format!("Open project: {name} ({source})"),
        None => "Slide library on this computer".to_owned(),
    };
    if panel.browse.target.is_none() {
        panel.browse.target = Some(match &targets.project_server {
            // An open server project: adding there is the usual wish.
            Some(_) => AddTarget::Here,
            None => AddTarget::Here,
        });
    }
    let target = panel.browse.target.clone().unwrap_or(AddTarget::Here);
    let target_label = match &target {
        AddTarget::Here => here_label.clone(),
        AddTarget::Server(url) => format!(
            "New or existing project on {}",
            targets
                .servers
                .iter()
                .find(|s| &s.url == url)
                .map_or(url.as_str(), |s| s.name.as_str())
        ),
    };
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new("Add to").strong());
        egui::ComboBox::from_id_salt("catalog-target")
            .width(300.0)
            .selected_text(target_label)
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut panel.browse.target, Some(AddTarget::Here), here_label.clone());
                for s in &targets.servers {
                    ui.selectable_value(
                        &mut panel.browse.target,
                        Some(AddTarget::Server(s.url.clone())),
                        format!("A project on {}", s.name),
                    );
                }
            });
        if matches!(target, AddTarget::Server(_)) {
            ui.label("named");
            ui.add(egui::TextEdit::singleline(&mut panel.browse.project_name).desired_width(220.0));
        }
        let streams: Vec<&&patina_catalog::LockRow> = chosen.iter().filter(|r| r.action == "stream").collect();
        if ui
            .add_enabled(ready && !streams.is_empty(), egui::Button::new(format!("Add {what}")))
            .on_hover_text("Each slide keeps the catalog's case, label, stain and licence as key-values, and goes into a dataset per label")
            .clicked()
        {
            panel.browse.want_add_to = Some(AddRequest {
                id: e.id.clone(),
                keys: streams.iter().map(|r| r.key.clone()).collect(),
                target: target.clone(),
                project: panel.browse.project_name.trim().to_owned(),
                layers: e
                    .layers
                    .iter()
                    .filter(|l| !panel.browse.layers_off.contains(&l.tag(&e.id)))
                    .map(|l| l.id.clone())
                    .collect(),
                phi_check: panel.browse.phi_check,
            });
        }
        ui.checkbox(&mut panel.browse.phi_check, "Scan for PHI as they load")
            .on_hover_text("Off by default: a public dataset's slides were released by their publisher, so they are marked public source instead of checked. Tick to run Patina's PHI check on each slide as it is added.");
    });
    ui.label(
        egui::RichText::new(format!(
            "Streams from {}: nothing is copied, so this takes no disk space.{}",
            e.source_url(),
            if targets.servers.is_empty() {
                " Sign in to a server (File > Servers) to add there."
            } else {
                ""
            }
        ))
        .small()
        .weak(),
    );
    ui.add_space(4.0);
    // Download, with the space check before it can start.
    let dir = panel.browse.download_dir.clone();
    let need = dir.as_deref().map(|d| {
        let rows: Vec<&patina_catalog::LockRow> = chosen.to_vec();
        patina_catalog::bytes_needed(&rows, d)
    });
    let space = match (&dir, need) {
        (Some(d), Some(n)) => Some(patina_catalog::check_space(n, d)),
        _ => None,
    };
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new("Download").strong());
        let folder = dir
            .as_ref()
            .map_or_else(|| "choose a folder".to_owned(), |d| d.display().to_string());
        if ui.button("Folder…").clicked()
            && let Some(p) = rfd::FileDialog::new()
                .set_title("Download slides to")
                .pick_folder()
        {
            panel.browse.download_dir = Some(p.join(&e.id));
        }
        ui.add(egui::Label::new(egui::RichText::new(folder).monospace()).truncate());
    });
    ui.horizontal(|ui| {
        let fits = matches!(space, Some(Ok(_)));
        if ui
            .add_enabled(ready && fits, egui::Button::new(format!("Download {what} ({})", gb(chosen_bytes))))
            .on_hover_text("Copies the files whole, resuming partial ones, and checks each one's size and checksum")
            .clicked()
            && let Some(d) = &dir
        {
            let rows: Vec<patina_catalog::LockRow> = chosen.iter().map(|r| (*r).clone()).collect();
            panel.start_download(rows, d.clone());
        }
        let note = match (&space, need) {
            (Some(Ok(free)), Some(n)) => egui::RichText::new(format!(
                "Copies {} to disk{}.",
                gb(n),
                free.map_or_else(String::new, |f| format!("; {} free there", gb(f)))
            ))
            .weak(),
            (Some(Err(err)), _) => egui::RichText::new(err.clone()).color(egui::Color32::from_rgb(220, 120, 60)),
            _ => egui::RichText::new(format!("Copies {} to disk. Choose a folder to check the space.", gb(chosen_bytes))).weak(),
        };
        ui.label(note.small());
    });
    // A running job, or the last one's outcome.
    if let Some(job) = &panel.browse.job {
        let p = job.snapshot();
        let mut done = p.done;
        if p.bytes
            && let Some(cur) = &p.current
        {
            let mut part = cur.clone().into_os_string();
            part.push(".part");
            done += std::fs::metadata(PathBuf::from(part)).map_or(0, |m| m.len());
        }
        let frac = if p.total == 0 {
            0.0
        } else {
            done as f32 / p.total as f32
        };
        let text = if p.bytes {
            format!("{}: {} of {}", job.label, gb(done), gb(p.total))
        } else {
            format!("{}: {done} of {}", job.label, p.total)
        };
        ui.horizontal(|ui| {
            ui.add(
                egui::ProgressBar::new(frac.clamp(0.0, 1.0))
                    .text(text)
                    .desired_width(ui.available_width() - 80.0),
            );
            if ui
                .button("Stop")
                .on_hover_text("Stops after the slide or file in hand; what is done stays, and adding again picks up the rest")
                .clicked()
            {
                job.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
            }
        });
    } else if let Some(m) = &panel.browse.message {
        match m {
            Ok(t) => ui.colored_label(egui::Color32::from_rgb(110, 190, 120), t),
            Err(t) => ui.colored_label(egui::Color32::from_rgb(220, 120, 60), t),
        };
    }
}
