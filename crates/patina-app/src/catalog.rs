//! Public datasets: the `catalog.*` commands and the Data catalog screen
//! (File > Data catalog…), which searches the catalog and shows a dataset's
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

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};

use patina_api::{Command, Extension, Menu, Registry, Value, Viewer, json};
use patina_catalog::{Copies, CopyState, CopyStatus, Ctl, Entry, Facet, Lock, Query, layers_onto};

pub mod access;
mod aspera;

/// What the app gives the catalog commands.
pub trait CatalogHost: Viewer {
    fn catalog_panel(&mut self) -> &mut CatalogPanel;
    /// The config folder, where lock files are kept.
    fn catalog_config_dir(&self) -> Option<PathBuf>;
    /// Open a slide by itself, in no project.
    fn open_public(&mut self, url: &str) -> Result<(), String>;
    /// Find or create a project named `name` in this computer's slide library
    /// without replacing any currently open project.
    fn library_project(
        &mut self,
        name: &str,
    ) -> Result<(Arc<dyn patina_core::ProjectStore>, String, String), String>;
    /// Refresh the slide library summary on Home after modifying it.
    fn refresh_library(&mut self);
}

/// The catalog window and the locks resolved this session.
#[derive(Default)]
pub struct CatalogPanel {
    pub open: bool,
    entries: Option<Vec<Entry>>,
    errors: Vec<String>,
    selected: Option<String>,
    locks: Vec<Arc<Lock>>,
    /// Ids whose lock in `locks` is the one shipped with Patina: a lock
    /// saved in the config folder still wins over it.
    shipped: Vec<String>,
    filter: String,
    job: Option<(String, Receiver<Result<Lock, String>>)>,
    status: String,
    /// A slide URL the window asked to open.
    pub want_open: Option<String>,
    /// The library slide last opened from the catalog by itself.
    pub opened: Option<String>,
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
    pub finished_layers: Option<FinishedLayers>,
    /// Filter lists shown in full rather than their first values.
    expanded: BTreeSet<String>,
    /// In a narrow window: the filters are shown in place of the list.
    filters_open: bool,
    /// The dataset page's rows, kept until its lock or filters change.
    page: Option<Page>,
    /// Studies kept on this computer; `None` without a config folder.
    copies: Option<Arc<Copies>>,
    /// The person's account, for datasets that need one.
    access: access::AccessPanel,
    /// What fetches the datasets that come only by Aspera.
    aspera: aspera::AsperaPanel,
}

impl CatalogPanel {
    /// The panel, with the local copies listed in the config folder used
    /// (and carried on with) from now on. Copies the local server keeps
    /// are used too.
    pub fn new(config: Option<&std::path::Path>) -> Self {
        // The keychain only with the person's own settings folder, like the
        // server tokens. Before the copies, which may need the account.
        crate::own_account::start(
            config.is_some()
                && config.map(std::path::Path::to_path_buf) == crate::default_config_dir(),
        );
        let copies = config.map(|d| Copies::open(d, &[d.join("server")]));
        if let Some(c) = &copies {
            c.start();
        }
        Self {
            copies,
            ..Self::default()
        }
    }

    /// Whether the catalog has the dataset.
    pub fn lists(&mut self, id: &str, config: Option<&std::path::Path>) -> bool {
        self.entries(config).iter().any(|e| e.id == id)
    }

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
        self.lock_arc(id).map(Arc::as_ref)
    }

    /// What its study calls the slide at `url`, if a dataset that was looked
    /// at has it.
    pub fn name_of(&self, url: &str) -> Option<String> {
        let mut rows = self.locks.iter().flat_map(|l| &l.rows);
        let row = rows.find(|r| r.url == url && !r.slide.is_empty())?;
        Some(row.slide.clone())
    }

    /// What the Data catalog calls a dataset.
    pub fn title_of(&self, id: &str) -> Option<String> {
        let mut all = self.entries.iter().flatten();
        all.find(|e| e.id == id).map(|e| e.title.clone())
    }

    /// The dataset that has the slide at `url`, and the slide's key there:
    /// one looked at in this session, or one whose list ships with Patina.
    pub fn listing(
        &mut self,
        url: &str,
        config: Option<&std::path::Path>,
    ) -> Option<(String, String)> {
        let of = |l: &Lock| {
            let row = l.rows.iter().find(|r| r.url == url)?;
            Some((l.catalog.clone(), row.key.clone()))
        };
        if !patina_slide::is_stream_url(url) {
            return None;
        }
        if let Some(found) = self.locks.iter().find_map(|l| of(l)) {
            return Some(found);
        }
        let mut shipped = self.entries(config).iter();
        shipped.find_map(|e| of(&patina_catalog::builtin_lock(e)?))
    }

    fn lock_arc(&self, id: &str) -> Option<&Arc<Lock>> {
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
        let keys: std::collections::HashSet<&String> = req.keys.iter().collect();
        let rows = lock
            .rows
            .iter()
            .filter(|r| keys.contains(&r.key))
            .cloned()
            .collect();
        Some((entry, lock, rows))
    }

    fn keep(&mut self, lock: Lock) {
        self.shipped.retain(|id| *id != lock.catalog);
        self.locks.retain(|l| l.catalog != lock.catalog);
        self.locks.push(Arc::new(lock));
    }

    /// The lock for `id`: this session's, else the last one saved for the
    /// entry's version (a newer Patina may bring a newer dataset version,
    /// which its old lock does not describe).
    fn load_lock(&mut self, id: &str, config: Option<&std::path::Path>) -> Option<&Lock> {
        if (self.lock(id).is_none() || self.shipped.iter().any(|s| s == id))
            && let Some(dir) = config.map(locks_dir)
            && let Ok(rd) = std::fs::read_dir(&dir)
        {
            let version = self
                .entries(config)
                .iter()
                .find(|e| e.id == id)
                .map(|e| e.version.clone());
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
                && version.is_none_or(|v| v == lock.version)
            {
                self.keep(lock);
            }
        }
        // A fresh install: the lock that ships with Patina (N35).
        if self.lock(id).is_none()
            && let Some(lock) = self
                .entries(config)
                .iter()
                .find(|e| e.id == id)
                .and_then(patina_catalog::builtin_lock)
        {
            self.keep(lock);
            self.shipped.push(id.to_owned());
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
                let (scans, scan_bytes) = lock.scan_totals();
                self.status = format!(
                    "{id}: {}, {}; lock saved to {}",
                    counts(n, scans),
                    gb(bytes + scan_bytes),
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
        crate::awake::spawn(move || {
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

use patina_catalog::api::{dataset_name, pick_layers};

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
            Ok(patina_catalog::api::search_json(
                p.entries(config.as_deref()),
                args["query"].as_str().unwrap_or(""),
            ))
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
            let lock = p.load_lock(&id, config.as_deref()).cloned();
            Ok(patina_catalog::api::show_json(&e, lock.as_ref()))
        }
        "access" => {
            let id = need(args, "id")?;
            let p = h.catalog_panel();
            let e = patina_catalog::find(p.entries(config.as_deref()), &id)?;
            Ok(access::access_json(e))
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
            let p = h.catalog_panel();
            let entry = patina_catalog::find(p.entries(config.as_deref()), &id)?.clone();
            let lock = p
                .load_lock(&id, config.as_deref())
                .ok_or_else(|| format!("{id} is not resolved yet: run catalog.resolve first"))?;
            Ok(patina_catalog::api::slides_json(&entry, lock, args))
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
        "keep-copy" => keep_copy(h, args, config.as_deref()),
        "copies" => {
            let c = copies_of(h.catalog_panel())?;
            c.refresh();
            Ok(json!({"copies": c.statuses(), "folder": c.last_folder(), "problem": c.problem()}))
        }
        "pause-copy" => {
            let id = need(args, "id")?;
            let c = copies_of(h.catalog_panel())?;
            Ok(json!(
                c.pause(&id, args["paused"].as_bool().unwrap_or(true))?
            ))
        }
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
                        .ok_or_else(|| format!("{id} has no slide {slide:?}"))?
                        .clone();
                    if row.opens_whole() {
                        return open_scan(h, &id, &row, config.as_deref());
                    }
                    if !patina_catalog::copies::opens(&row) {
                        return Err(format!(
                            "{} is marked for download, not streaming; keep a local copy of it (catalog.keep-copy) to open it",
                            row.key
                        ));
                    }
                    row.url.clone()
                }
            };
            if !patina_slide::is_stream_url(&url) {
                return Err(format!("{url} is not an s3://, gs:// or object-store URL"));
            }
            h.open_public(&url)?;
            Ok(h.state_json())
        }
        _ => Err(format!("unknown catalog operation {op}")),
    }
}

fn copies_of(p: &CatalogPanel) -> Result<Arc<Copies>, String> {
    p.copies
        .clone()
        .ok_or_else(|| "local copies need a settings folder, and there is none".into())
}

/// `catalog.keep-copy`: download chosen slides and scans (default: the
/// whole study) with their layers into a folder in the background. Project
/// slides from the dataset are read from there as they arrive.
fn keep_copy<H: CatalogHost>(
    h: &mut H,
    args: &Value,
    config: Option<&std::path::Path>,
) -> Result<Value, String> {
    let (entry, lock, picked) = chosen_rows(h, args, config)?;
    access::need_access(&entry, None)?;
    let layers = pick_layers(&entry, args)?;
    let copies = copies_of(h.catalog_panel())?;
    let folder = args["folder"]
        .as_str()
        .map(PathBuf::from)
        .or_else(|| copies.last_folder())
        .ok_or("say which folder to keep it in (folder: a full path)")?;
    let rows = patina_catalog::copies::rows_for(&entry, &lock, &picked, &layers);
    Ok(json!(copies.keep(&entry, &lock, &rows, &folder)?))
}

fn run_label(adapter: &str) -> &'static str {
    if adapter == "visium-hd" {
        "Visium HD run"
    } else {
        "Xenium run"
    }
}

/// `catalog.open` on a CT, MR or PET scan or a spatial run (Xenium or
/// Visium HD): these are read from a local folder, so it is fetched once (in
/// the background, with progress and Stop) and then opened.
fn open_scan<H: CatalogHost>(
    h: &mut H,
    id: &str,
    row: &patina_catalog::LockRow,
    config: Option<&std::path::Path>,
) -> Result<Value, String> {
    let dir = scans_dir(config, id);
    if let Some(folder) = fetched(row, &dir) {
        h.catalog_panel().open = false;
        h.open(&folder.to_string_lossy())?;
        return Ok(h.state_json());
    }
    let adapter = h
        .catalog_panel()
        .entries(config)
        .iter()
        .find(|e| e.id == id)
        .map(|e| e.source.adapter.clone())
        .unwrap_or_default();
    let p = h.catalog_panel();
    if p.browse.job.is_some() {
        return Err(
            "a Data catalog job is running: wait for it (catalog.job) or stop it (catalog.stop)"
                .into(),
        );
    }
    patina_catalog::check_space(row.disk_size(), &dir)?;
    let label = p.start_scan(row.clone(), dir);
    let kind = run_label(&adapter);
    Ok(json!({
        "background": true,
        "job": label,
        "bytes_to_fetch": row.size,
        "bytes_on_disk": row.disk_size(),
        "status": format!(
            "the {} once it is fetched; catalog.job shows progress, catalog.stop stops it",
            if row.is_run() {
                format!("{kind} opens with its cells")
            } else {
                "scan opens in the slice viewer".into()
            }
        ),
    }))
}

/// Metadata source for what a catalog says about its slides.
fn metadata_source(id: &str) -> String {
    format!("catalog:{id}")
}

/// A catalog dataset label as a project dataset name: `tumor` -> `Tumor`.
/// The slides of a resolved dataset that `args` chooses (`slides`,
/// `filter`, `where`), with the entry and its lock.
fn chosen_rows<H: CatalogHost>(
    h: &mut H,
    args: &Value,
    config: Option<&std::path::Path>,
) -> Result<(Entry, Lock, Vec<patina_catalog::LockRow>), String> {
    let id = need(args, "id")?;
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
    let picked = patina_catalog::api::choose(&entry, &lock, args)?;
    Ok((entry, lock, picked))
}

/// Put `chosen` layers on project slides `on` (project slide id, slide
/// name): now, or in the background, see [`layer_load`]. In the background
/// a strip across the window shows it with Stop, and `catalog.job` /
/// `catalog.stop` follow and stop it.
fn run_layers<H: CatalogHost>(
    h: &mut H,
    target: (Arc<dyn patina_core::ProjectStore>, String),
    (entry, lock): (&Entry, &Lock),
    chosen: &[patina_catalog::Layer],
    on: &[(String, String)],
    config: Option<&std::path::Path>,
    args: &Value,
) -> Result<Value, String> {
    let names: Vec<&str> = on.iter().map(|(_, name)| name.as_str()).collect();
    let load = layer_load(h, entry, lock, chosen, &names, config, args)?;
    if load.background {
        let dir = files_dir(config, &entry.id);
        h.save_open_annotations();
        let (store, p) = target;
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
            load.size,
        );
        Ok(json!({
            "background": true,
            "job": label,
            "slides": load.files,
            "bytes_to_fetch": load.need,
            "status": "catalog.job shows progress; catalog.stop stops it",
        }))
    } else {
        Ok(json!(apply_layers(
            h, target, entry, lock, chosen, on, config
        )?))
    }
}

/// Layer files above this size in all, fetched already or not, make an
/// agent's load run in the background (20 MB): fetching, reading and storing
/// them would hold up the window. Smaller ones are done before the reply, so
/// it can say what was added.
const BACKGROUND_BYTES: u64 = 20_000_000;

/// The files a layer load takes, and whether it runs in the background.
struct LayerLoad {
    files: usize,
    /// Their size in all, and what is still to fetch.
    size: u64,
    need: u64,
    background: bool,
}

/// What putting `chosen` layers on the slides `names` takes. It runs in the
/// background when `args` says so (`background`), else whenever a person asks
/// (the window must stay usable) and when an agent's load has more than
/// [`BACKGROUND_BYTES`] of files. Refused when a job is in the way or the
/// files do not fit, so callers ask before they change anything.
fn layer_load<H: CatalogHost>(
    h: &mut H,
    entry: &Entry,
    lock: &Lock,
    chosen: &[patina_catalog::Layer],
    names: &[&str],
    config: Option<&std::path::Path>,
    args: &Value,
) -> Result<LayerLoad, String> {
    let dir = files_dir(config, &entry.id);
    let files: Vec<patina_catalog::LockRow> = chosen
        .iter()
        .flat_map(|l| names.iter().filter_map(|name| l.row_for(lock, name)))
        .collect();
    let refs: Vec<&patina_catalog::LockRow> = files
        .iter()
        .filter(|r| patina_catalog::copies::held(r).is_none())
        .collect();
    let need = patina_catalog::bytes_needed(&refs, &dir);
    let size = files.iter().map(|r| r.size).sum();
    let background = !files.is_empty()
        && args["background"]
            .as_bool()
            .unwrap_or(h.by_person() || size > BACKGROUND_BYTES);
    if background && h.catalog_panel().browse.job.is_some() {
        return Err(
            "a Data catalog job is running: wait for it (catalog.job) or stop it (catalog.stop)"
                .into(),
        );
    }
    if need > 0 {
        patina_catalog::check_space(need, &dir)?;
    }
    Ok(LayerLoad {
        files: files.len(),
        size,
        need,
        background,
    })
}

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
    let layers = pick_layers(&entry, args)?;
    let target = if args["library"].as_bool().unwrap_or(false) {
        json!({"kind": "library"})
    } else {
        match (h.project(), h.project_server_url()) {
            (None, _) => json!({"kind": "library"}),
            (Some(_), Some(url)) => json!({"kind": "server project", "server": url}),
            (Some(_), None) => json!({"kind": "project on this computer"}),
        }
    };
    Ok(patina_catalog::api::plan_json(
        &entry,
        &lock,
        &picked,
        &layers,
        &files_dir(config, &entry.id),
        phi_check,
        target,
    ))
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
    let to_library = args["library"].as_bool().unwrap_or(false);
    // Public data is not checked for PHI unless asked (the slides are
    // marked public_source instead).
    let phi_check = args["phi_check"].as_bool().unwrap_or(false);
    let (listed, lock, picked) = chosen_rows(h, args, config)?;
    access::need_access(
        &listed,
        if to_library {
            None
        } else {
            h.project_server_url()
                .map(|_| h.project_server_own_accounts())
        },
    )?;
    let picked: Vec<&patina_catalog::LockRow> = picked.iter().collect();
    let (rows, skipped): (Vec<_>, Vec<_>) = picked
        .into_iter()
        .partition(|r| patina_catalog::copies::opens(r));
    if rows.is_empty() && skipped.iter().all(|r| r.role == "series") {
        return Err(format!(
            "those {id} rows are scans, and projects hold slides; catalog.open shows a scan in the slice viewer"
        ));
    }
    if rows.is_empty() && skipped.iter().any(|r| r.is_run()) {
        let what = run_label(&listed.source.adapter);
        return Err(format!(
            "those {id} slides are {what}s, which are fetched whole: catalog.open fetches one, opens it with its cells and puts it in the slide library"
        ));
    }
    if rows.is_empty() {
        return Err(format!(
            "those {id} slides are download-only; keep a local copy of them first (catalog.keep-copy)"
        ));
    }
    // Whether the layers can be loaded, before any slide is added.
    let chosen = pick_layers(&listed, args)?;
    let names: Vec<&str> = rows.iter().map(|r| r.slide.as_str()).collect();
    layer_load(h, &listed, &lock, &chosen, &names, config, args)?;
    let dataset_title = if listed.title.trim().is_empty() {
        id.clone()
    } else {
        listed.title.trim().to_owned()
    };
    let (store, p, project_name, in_library) = if to_library {
        let (store, p, name) = h.library_project(&dataset_title)?;
        (store, p, name, true)
    } else if h
        .project()
        .is_none_or(|(_, pid)| pid == crate::project::LIBRARY_ID)
    {
        let (store, p, name) = h.library_project(&dataset_title)?;
        h.open_project(&p, None)?;
        (store, p, name, true)
    } else {
        let (store, p) = h.project().ok_or("no project is open")?;
        let name = block_on(store.project_info(&p))
            .ok()
            .flatten()
            .map(|i| i.name)
            .unwrap_or_default();
        (store, p, name, false)
    };
    let e = |err: patina_core::PatinaError| err.to_string();
    let source = metadata_source(&id);
    let catalog = format!("{} {}", lock.catalog, lock.version);
    let mut datasets: Vec<patina_core::project::Dataset> = if group {
        block_on(store.list_datasets(&p)).map_err(e)?
    } else {
        Vec::new()
    };
    let mut counts: std::collections::BTreeMap<String, usize> = Default::default();
    let there = block_on(store.list_slides(&p)).map_err(e)?;
    let mut there: std::collections::HashSet<_> = there.into_iter().map(|s| s.id).collect();
    let mut added = 0;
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
        // The same file is the same slide, so this may be one that was there.
        added += usize::from(there.insert(slide.clone()));
        ids.push(slide);
    }
    let entry = h
        .catalog_panel()
        .entries(config)
        .iter()
        .find(|e| e.id == id)
        .cloned();
    let (layers, views) = match &entry {
        Some(entry) => {
            let chosen = pick_layers(entry, args)?;
            let on: Vec<(String, String)> = ids
                .iter()
                .cloned()
                .zip(rows.iter().map(|r| r.slide.clone()))
                .collect();
            let views = patina_catalog::views_onto(store.as_ref(), &p, entry, &lock, &on);
            (
                run_layers(
                    h,
                    (store.clone(), p.clone()),
                    (entry, &lock),
                    &chosen,
                    &on,
                    config,
                    args,
                )?,
                views,
            )
        }
        None => (json!([]), None),
    };
    // Asked to check: a server checks slides as they are added; on this
    // computer the check runs here, one slide after another.
    let phi = if !phi_check {
        json!({"checked": false, "state": patina_core::setup::PUBLIC_SOURCE})
    } else if !to_library && h.project_server_url().is_some() {
        json!({"checked": "by the server, in the background"})
    } else {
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
    if in_library {
        h.refresh_library();
    }
    if !to_library
        || h.project()
            .is_some_and(|(_, open_id)| open_id == p || open_id == crate::project::LIBRARY_ID)
    {
        h.project_changed();
    }
    let missing = crate::clinical_cmds::missing(&(store.clone(), p.clone()))?;
    Ok(json!({
        "patient_data_missing": missing.iter().filter(|m| m["study"] == *id).collect::<Vec<_>>(),
        "project": { "id": p, "name": project_name, "library": in_library },
        "added": added,
        "existing": ids.len() - added,
        "ids": ids,
        "phi": phi,
        "layers": layers,
        "views": views,
        "datasets": counts,
        "skipped": skipped.iter().map(|r| r.slide.as_str()).collect::<Vec<_>>(),
        "metadata_source": source,
    }))
}

/// What to say about slides that were added to `place`, some or all of which
/// it may have had.
pub(crate) fn added_words(added: u64, existing: u64, place: &str) -> String {
    let n = |n: u64| format!("{n} slide{}", if n == 1 { "" } else { "s" });
    match (added, existing) {
        (0, 1) => format!("That slide is in {place} already"),
        (0, k) if k > 0 => format!("Those {} are in {place} already", n(k)),
        (a, 0) => format!("Added {} to {place}", n(a)),
        (a, 1) => format!("Added {} to {place}; 1 was there already", n(a)),
        (a, k) => format!("Added {} to {place}; {k} were there already", n(a)),
    }
}

/// Where layer files are kept once fetched: `<config>/catalog-files/<id>`.
pub(crate) fn files_dir(config: Option<&std::path::Path>, id: &str) -> PathBuf {
    config
        .map(|c| c.join("catalog-files"))
        .unwrap_or_else(|| std::env::temp_dir().join("patina-catalog-files"))
        .join(id)
}

/// Published outlines as the slice viewer takes them: where to read them, and
/// what the list says about them.
pub fn mask_shown(o: patina_catalog::outlines::ScanOutline) -> crate::series_outlines::Listed {
    let mut words = match o.made.as_str() {
        _ if o.software => format!("{}.", o.licence),
        "" if o.note.is_empty() => {
            format!("The file doesn't say how it was made. {}.", o.licence)
        }
        "" => format!("{}.", o.licence),
        made => format!("The publisher labels it as {made}. {}.", o.licence),
    };
    if !o.note.is_empty() {
        words = format!("{} {words}", o.note);
    }
    let about = crate::series_outlines::About {
        set: o.set,
        words,
        link: format!("https://doi.org/{}", o.doi),
    };
    crate::series_outlines::Listed {
        source: o.source,
        about,
        software: o.software.then_some(o.title),
    }
}

/// Where scans opened from the catalog are kept.
fn scans_dir(config: Option<&std::path::Path>, id: &str) -> PathBuf {
    files_dir(config, id).join("scans")
}

/// The scan's folder, when all of it is there: in the study's local copy,
/// else in `dir`.
fn fetched(row: &patina_catalog::LockRow, dir: &std::path::Path) -> Option<PathBuf> {
    if let Some(copy) = patina_catalog::copies::held(row) {
        return Some(copy);
    }
    let folder = patina_catalog::destination(row, dir)?;
    patina_catalog::complete(row, &folder).then_some(folder)
}

/// Put `layers` on the viewer's project slides; see
/// [`patina_catalog::layers_onto`]. The
/// viewer's unsaved edits are saved first and the open slide refreshed.
fn apply_layers<H: CatalogHost>(
    h: &mut H,
    target: (Arc<dyn patina_core::ProjectStore>, String),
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
    let (store, p) = target;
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
    let mut layers = pick_layers(&entry, args)?;
    if layers.is_empty() && args["layers"].is_null() {
        layers = entry.layers.clone();
    }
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
    let out = run_layers(h, (store, p), (&entry, &lock), &layers, &on, config, args)?;
    h.project_changed();
    Ok(json!({"slides": on.len(), "layers": out}))
}

/// ", with Tumour contours on 111 slides (2,021 shapes)" for each layer
/// added, for the window's message.
/// What a channel-views run did, for a load's message.
pub(crate) fn views_message(v: &Value) -> String {
    match v["error"].as_str() {
        Some(e) => format!(", channel views not read ({e})"),
        // Slides loaded before keep the names they had.
        None if v["slides"] == 0 => String::new(),
        None => format!(
            ", with channel views ({}) on {} slides",
            v["views"]
                .as_array()
                .map(|a| a
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(", "))
                .unwrap_or_default(),
            v["slides"].as_u64().unwrap_or(0)
        ),
    }
}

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

use patina_catalog::thousands as fmt_count;

/// "782 slides, 787 scan series" for people; the part that is zero is left out.
fn counts(slides: usize, scans: usize) -> String {
    let n = |n: usize, one: &str| match n {
        1 => format!("1 {one}"),
        n => format!("{} {one}s", fmt_count(n as u64)),
    };
    // One row is one DICOM series; an examination usually has several.
    let series = |n: usize| format!("{} scan series", fmt_count(n as u64));
    match (slides, scans) {
        (s, 0) => n(s, "slide"),
        (0, c) => series(c),
        (s, c) => format!("{}, {}", n(s, "slide"), series(c)),
    }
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
                Menu::File,
                obj(
                    json!({
                        "id": {"type": "string", "description": "Show this dataset's slides"},
                        "query": {"type": "string", "description": "Or open the search with this query, as for catalog.search"}
                    }),
                    &[],
                ),
                |v: &mut dyn Viewer, args: &Value| v.catalog("browse", args),
            )
            .describe("Show the Data catalog: search public datasets where their publishers keep them, see a dataset's slides, and add them to a project (streamed) or keep a local copy."),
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
                Menu::File,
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
            json!({"query": {"type": "string", "description": "Words and facet:value terms, all of which must hold; values of one facet are alternatives. Facets: loads (streams, download), has (slides, region-annotations, cell-labels, slide-labels, masks, cell-tables, clinical, embeddings), organ, stain, modality, licence (open, non-commercial, not-stated, other), access (open, needs-access), source (aws, google), state (loadable, verified, retired). Example: \"breast has:region-annotations licence:open\". Empty: every dataset."}}),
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
            "catalog.access",
            "Check access to a public dataset",
            id.clone(),
            &["id"],
            true,
            "Whether the person can read a dataset whose publisher asks each reader to accept terms first (access:needs-access in catalog.search), and what is missing. The person accepts the terms and connects their account themselves, in the Data catalog window; an agent cannot do it for them and must not ask for their token.",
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
        open["slide"] = json!({"type": "string", "description": "A slide name or key from catalog.slides; for a scan, its key"});
        open["url"] =
            json!({"type": "string", "description": "Or an s3:// or gs:// slide URL directly"});
        add(
            "catalog.open",
            "Open a public slide",
            open,
            &[],
            false,
            "Open a slide or a scan from a public dataset. A slide streams from its source with range requests and a local block cache (nothing is downloaded whole). A CT, MRI or PET scan, or a Xenium or Visium HD run, is fetched whole into the config folder in the background (follow with catalog.job); then the scan opens in the slice viewer, and the run as a slide with its cells and genes. A slide opens by itself, in the slide library: an open project stays open behind it (go.projects goes back to it), and catalog.add-open adds the slide to it. Give id and slide (a scan or a run by its key), or url.",
        );
        add(
            "catalog.section",
            "Go to a section of the stack",
            json!({
                "number": {"type": "integer", "minimum": 0, "description": "The section with this number, as its publisher numbered it"},
                "step": {"type": "integer", "description": "Or how many sections to move on, or back if negative; it stops at the first and the last"}
            }),
            &[],
            false,
            "Open another section of the same stack, when the open slide is one of a series of sections through the same tissue (the catalog's htan-em-stacks; state's stack then says which section it is, of how many). The view and the display settings stay. Each section is a slide of its own in the slide library, with its own annotations, and is fetched when it is opened (12 to 92 MB). The sections are as the publisher aligned them.",
        );
        add(
            "catalog.add-open",
            "Add the open slide to the project",
            json!({}),
            &[],
            false,
            "Add the slide that was opened by itself (catalog.open, or a slide file from disk) to the project that was open before it, and show it there. Refused when no project is open behind it.",
        );
        for (id, title, step, key, describe) in [
            (
                "catalog.previous-section",
                "Previous section of the stack",
                -1,
                egui::Key::OpenBracket,
                "Open the section before this one in the stack it belongs to, with the view kept.",
            ),
            (
                "catalog.next-section",
                "Next section of the stack",
                1,
                egui::Key::CloseBracket,
                "Open the section after this one in the stack it belongs to, with the view kept.",
            ),
        ] {
            r.add(
                Command::with_args(
                    id,
                    title,
                    Menu::View,
                    obj(json!({}), &[]),
                    move |v: &mut dyn Viewer, _: &Value| {
                        v.catalog("section", &json!({"step": step}))
                    },
                )
                .shortcut(egui::Modifiers::NONE, key)
                .needs_slide()
                .describe(describe),
            );
        }
        let mut to_project = json!({"id": {"type": "string", "description": "A dataset id from catalog.list, such as camelyon16"}});
        to_project["slides"] = json!({"type": "array", "items": {"type": "string"}, "description": "Slide names or keys from catalog.slides; by default every slide that matches filter"});
        to_project["filter"] = json!({"type": "string", "description": "Words: only slides whose case, slide, label or stain contains each"});
        to_project["where"] = json!({"type": "string", "description": "Field terms, as for catalog.slides: organ:prostate fixative:formalin"});
        to_project["group"] = json!({"type": "boolean", "description": "Put slides in a dataset per catalog label, such as Normal and Tumor (default true)"});
        to_project["layers"] = json!({"type": "array", "items": {"type": "string"}, "description": "Annotation layers to add with the slides, by id from catalog.show (default: all but those catalog.show marks on_request, whose files are large; [] for none)"});
        to_project["background"] = json!({"type": "boolean", "description": "Fetch and add the annotation layers in the background, with a strip across the window that can stop them; follow with catalog.job, stop with catalog.stop. Default: in the background when a person asks, or when the layer files are more than 20 MB in all"});
        to_project["phi_check"] = json!({"type": "boolean", "description": "Check the slides for PHI as they are added (default false: a public dataset's slides were released by their publisher, so they are marked public_source instead)"});
        to_project["library"] = json!({"type": "boolean", "description": "Add to the slide library on this computer (in a library project named after the dataset) even when another project is open (default false)"});
        r.add(
            Command::with_args(
                "catalog.job",
                "Data catalog job",
                Menu::File,
                obj(json!({}), &[]),
                |v: &mut dyn Viewer, _: &Value| v.catalog("job", &json!({})),
            )
            .hidden()
            .read_only()
            .describe("The Data catalog's background job, if one runs: annotation layers being fetched and added, an add to a server, or a scan being fetched. {running, label, done, total, unit} while it runs; {running: false, result or error} once it ends."),
        );
        r.add(
            Command::with_args(
                "catalog.stop",
                "Stop the Data catalog job",
                Menu::File,
                obj(json!({}), &[]),
                |v: &mut dyn Viewer, _: &Value| v.catalog("stop", &json!({})),
            )
            .hidden()
            .describe("Stop the Data catalog's background job. What is done stays; adding again picks up the rest."),
        );
        r.add(
            Command::with_args(
                "catalog.plan",
                "Plan adding public slides",
                Menu::File,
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
                Menu::File,
                obj(to_project, &["id"]),
                |v: &mut dyn Viewer, args: &Value| v.catalog("add", args),
            )
            .hidden()
            .requires(patina_core::Action::Organise)
            .describe("Add a resolved dataset's streamable slides to the open project (or the library when none is open). Each slide's entry gets the catalog's case, label, stain, licence and file as key-values under source catalog:<id>, and slides go into a dataset per label. The dataset's annotation layers (such as CAMELYON16's tumour contours) come too, as locked annotations credited to their maker, unless layers says otherwise. Slide images are not downloaded or changed."),
        );
        let mut keep = json!({"id": {"type": "string", "description": "A dataset id from catalog.list, such as tcga-chol"}});
        keep["slides"] = json!({"type": "array", "items": {"type": "string"}, "description": "Slide or scan names or keys; by default the whole study (or all that match filter and where)"});
        keep["filter"] = json!({"type": "string", "description": "Words: only slides whose case, slide, label or stain contains each"});
        keep["where"] =
            json!({"type": "string", "description": "Field terms, as for catalog.slides"});
        keep["layers"] = json!({"type": "array", "items": {"type": "string"}, "description": "Annotation layers whose files come too, by id (default: all but those marked on_request; [] for none)"});
        keep["folder"] = json!({"type": "string", "description": "Full path of the folder to keep it in; the study gets its own folder inside. Default: the folder chosen last"});
        r.add(
            Command::with_args(
                "catalog.keep-copy",
                "Keep a local copy",
                Menu::File,
                obj(keep, &["id"]),
                |v: &mut dyn Viewer, args: &Value| v.catalog("keep-copy", args),
            )
            .hidden()
            .describe("Keep a local copy of a public study (or chosen slides of it) on this computer or an attached drive. It returns at once: slides open right away by streaming, the files download in the background (checked, resumed after a restart), and each slide is read from its file once that is there, with its annotations and links unchanged. Slides somebody opens are fetched first. Refused when it does not fit with 1 GB to spare. Calling it again with other slides adds them to the copy. Follow with catalog.copies."),
        );
        r.add(
            Command::with_args(
                "catalog.copies",
                "Local copies",
                Menu::File,
                obj(json!({}), &[]),
                |v: &mut dyn Viewer, _: &Value| v.catalog("copies", &json!({})),
            )
            .hidden()
            .read_only()
            .describe("The studies kept on this computer: folder, state (checking, downloading, waiting, paused, incomplete, complete), files and bytes done of the total, speed, why one waits, and files that could not be had."),
        );
        r.add(
            Command::with_args(
                "catalog.pause-copy",
                "Pause a local copy",
                Menu::File,
                obj(
                    json!({
                        "id": {"type": "string", "description": "The dataset id"},
                        "paused": {"type": "boolean", "description": "true (default) pauses its download; false carries on, trying failed files again"}
                    }),
                    &["id"],
                ),
                |v: &mut dyn Viewer, args: &Value| v.catalog("pause-copy", args),
            )
            .hidden()
            .describe("Pause the download of a local copy, or carry on with it. What is there stays and is used. Only a person can delete a copy, in the Data catalog."),
        );
        let mut layer =
            json!({"id": {"type": "string", "description": "A dataset id, such as camelyon16"}});
        layer["layers"] = json!({"type": "array", "items": {"type": "string"}, "description": "Layer ids from catalog.show (default: all but those marked on_request, unless the dataset has no others)"});
        layer["slides"] = json!({"type": "array", "items": {"type": "string"}, "description": "Slide names, keys or project slide ids (default: every slide of the dataset in the project)"});
        layer["background"] = json!({"type": "boolean", "description": "Fetch and add the annotation layers in the background, with a strip across the window that can stop them; follow with catalog.job, stop with catalog.stop. Default: in the background when a person asks, or when the layer files are more than 20 MB in all"});
        r.add(
            Command::with_args(
                "catalog.add-layer",
                "Add annotation layers",
                Menu::File,
                obj(layer, &["id"]),
                |v: &mut dyn Viewer, args: &Value| v.catalog("add-layer", args),
            )
            .hidden()
            .requires(patina_core::Action::Annotate)
            .describe("Put a public dataset's annotation layers on the open project's slides from that dataset (matched by source URL). Each layer file is fetched once into the config folder, checked against the lock, and becomes locked annotations credited to their maker, with ids catalog-<dataset>-<layer>-<n>; detection layers (such as IDC's nuclei on TCGA slides) become detections whose parent is <dataset>/<layer>. Adding a layer again replaces its shapes or detections; other annotations and detections stay."),
        );
    }
}

/// Where the window's Add button puts slides.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AddTarget {
    /// The slide library on this computer.
    Library,
    /// The project currently open in Patina (identified by project id and
    /// server URL so opening a different project doesn't silently retarget
    /// an earlier choice).
    OpenProject { id: String, server: Option<String> },
    /// A project on a signed-in server, found or created by name.
    Server(String),
}

/// The project currently open in Patina, when it is not the slide library view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenProjectChoice {
    pub id: String,
    pub name: String,
    /// Where it lives ("This computer" or a server's name).
    pub source: String,
    /// The server's URL, when it is on a server.
    pub server: Option<String>,
    /// That server takes slides each person opens with their own account.
    pub own_accounts: bool,
}

/// A project the Data catalog outcome bar can open directly: on a server
/// (`server: Some(url)`) or in this computer's slide library (`server: None`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenProject {
    pub server: Option<String>,
    pub id: String,
    pub name: String,
}

/// A server the window can add to: its key (URL) and name.
#[derive(Debug, Clone)]
pub struct ServerChoice {
    pub url: String,
    pub name: String,
    /// It takes slides each person opens with their own account.
    pub own_accounts: bool,
}

/// What the app tells the window about where slides can go.
#[derive(Debug, Clone, Default)]
pub struct Targets {
    /// The open project, when one is open; `None` with only the library open.
    pub project: Option<OpenProjectChoice>,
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

/// A background job the window shows: an add to a server, or a scan being
/// fetched.
pub struct CatalogJob {
    pub label: String,
    progress: std::sync::Arc<std::sync::Mutex<JobProgress>>,
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// What was done before the job began, said again with its outcome.
    pub before: String,
    /// The project slides were added to before a background layer job began.
    pub opened: Option<OpenProject>,
    /// The server the job adds slides to: its projects are listed again
    /// when it ends.
    server: Option<String>,
}

/// What a finished layer job did to the open project.
pub struct FinishedLayers {
    /// The slides it changed.
    pub touched: Vec<String>,
    pub detections: bool,
    pub part_failed: bool,
}

#[derive(Default, Clone)]
struct JobProgress {
    done: u64,
    total: u64,
    /// Bytes or slides: how `done` and `total` read.
    bytes: bool,
    /// Work goes on after the last byte (reading and storing the files).
    then_reads: bool,
    current: Option<PathBuf>,
    finished: Option<Result<String, String>>,
    /// A server project changed; the app reloads it.
    reload: bool,
    /// Project slides a layer job changed, and whether it added detections.
    touched: Vec<String>,
    detections: bool,
    /// Some of its files could not be had, though the job finished.
    part_failed: bool,
    /// A fetched scan to open.
    open: Option<PathBuf>,
    /// A project slides were added to, for the outcome bar's Open button.
    opened_project: Option<OpenProject>,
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
            before: String::new(),
            opened: None,
            server: None,
        }
    }

    fn snapshot(&self) -> JobProgress {
        self.progress.lock().map(|p| p.clone()).unwrap_or_default()
    }

    /// How far along it is, for a progress bar, counting the bytes of the
    /// file or folder in hand.
    fn shown(&self) -> (f32, String) {
        let p = self.snapshot();
        let mut done = p.done;
        if p.bytes
            && let Some(cur) = &p.current
        {
            done += if cur.is_dir() {
                std::fs::read_dir(cur).map_or(0, |rd| {
                    rd.flatten()
                        .filter_map(|e| e.metadata().ok())
                        .map(|m| m.len())
                        .sum()
                })
            } else {
                patina_catalog::landed(cur)
            };
        }
        let frac = if p.total == 0 {
            0.0
        } else {
            (done as f32 / p.total as f32).clamp(0.0, 1.0)
        };
        let text = if p.bytes && p.then_reads && done >= p.total {
            format!("{}: downloaded, reading {}", self.label, gb(p.total))
        } else if p.bytes {
            format!("{}: {} of {}", self.label, gb(done), gb(p.total))
        } else {
            format!("{}: {done} of {}", self.label, p.total)
        };
        (frac, text)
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
    ticked: BTreeSet<String>,
    sort: SortBy,
    descending: bool,
    group_by_case: bool,
    target: Option<AddTarget>,
    /// The name of the open project that `target` is.
    target_name: String,
    /// The open project that was chosen and isn't open any more, with its
    /// name. `target` is the slide library meanwhile.
    target_gone: Option<(AddTarget, String)>,
    project_name: String,
    /// The folder picked for a local copy.
    copy_dir: Option<PathBuf>,
    /// What keeping the chosen slides would take, for what, and when.
    copy_look: Option<(CopyKey, std::time::Instant, CopyLook)>,
    /// "Delete…" was pressed on this dataset's copy: asking again.
    copy_delete: Option<String>,
    /// Datasets listed automatically this session (once each).
    auto_listed: BTreeSet<String>,
    pub job: Option<CatalogJob>,
    /// The last job's outcome, shown in the bar.
    pub message: Option<Result<String, String>>,
    /// A project to reload after a server add.
    pub want_reload: bool,
    /// A server whose list of projects is out of date after an add.
    pub want_projects: Option<String>,
    /// An add the window asked for.
    pub want_add_to: Option<AddRequest>,
    /// The project a finished add wrote to, for the outcome bar's Open button.
    pub opened_project: Option<OpenProject>,
    /// Request to open a project from the catalog outcome bar.
    pub want_open_project: Option<OpenProject>,
    /// Annotation layers (`<dataset>/<layer>`) ticked or unticked by hand;
    /// the rest come with Add unless they are on request.
    layer_ticks: BTreeMap<String, bool>,
    /// "Scan for PHI as they load", off by default.
    phi_check: bool,
}

impl Browse {
    /// Whether the entry's layer comes with the slides: as ticked, or as
    /// the layer is by default.
    fn brings(&self, e: &Entry, l: &patina_catalog::Layer) -> bool {
        *self
            .layer_ticks
            .get(&l.tag(&e.id))
            .unwrap_or(&!l.on_request)
    }
}

/// What a [`CopyLook`] was for: dataset, rows chosen, their bytes, layers
/// ticked by hand, folder, and files done in the copy.
type CopyKey = (
    String,
    usize,
    u64,
    BTreeMap<String, bool>,
    Option<PathBuf>,
    usize,
);

/// What keeping a local copy of the chosen slides would take.
#[derive(Clone)]
struct CopyLook {
    /// Files not in the copy yet, and their download and on-disk sizes.
    more: usize,
    bytes: u64,
    kept_bytes: u64,
    /// The space check for what is left to download, once there is a
    /// folder.
    space: Option<Result<Option<u64>, String>>,
}

fn gb(b: u64) -> String {
    if b >= 1_000_000_000_000 {
        format!("{:.1} TB", b as f64 / 1e12)
    } else if b >= 1_000_000_000 {
        format!("{:.1} GB", b as f64 / 1e9)
    } else {
        format!("{:.0} MB", b as f64 / 1e6)
    }
}

/// Download size, plus what stays on disk when selected files are extracted
/// from a larger archive.
fn gb_kept(download: u64, kept: u64) -> String {
    if kept > 0 && kept != download {
        format!("{} ({} kept)", gb(download), gb(kept))
    } else {
        gb(download)
    }
}

fn gb_kept_long(download: u64, kept: u64) -> String {
    if kept > 0 && kept != download {
        format!("{} download, {} kept on disk", gb(download), gb(kept))
    } else {
        gb(download)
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
        let mut job = CatalogJob::new(
            format!("Adding {} slides to {project}", rows.len()),
            false,
            rows.len() as u64,
        );
        job.server = Some(store.url().to_owned());
        let progress = job.progress.clone();
        let cancel = job.cancel.clone();
        crate::awake::spawn(move || {
            let set = |f: &dyn Fn(&mut JobProgress)| {
                if let Ok(mut p) = progress.lock() {
                    f(&mut p);
                }
            };
            let result = (|| {
                let (pid, created) = crate::catalog_add::server_project(&store, &project, &entry)?;
                let server_url = store.url().to_owned();
                set(&|p| {
                    p.opened_project = Some(OpenProject {
                        server: Some(server_url.clone()),
                        id: pid.clone(),
                        name: project.clone(),
                    })
                });
                let out = crate::catalog_add::register_rows(
                    &store,
                    &pid,
                    &lock,
                    &rows,
                    phi_check,
                    &mut |done, _, _| set(&|p| p.done = done as u64),
                )?;
                let mut extra = String::new();
                if (out.added > 0 || out.existing > 0)
                    && (!layers.is_empty() || patina_catalog::has_views(&entry))
                {
                    let on: Vec<(String, String)> = out
                        .ids
                        .iter()
                        .filter_map(|(url, id)| {
                            rows.iter()
                                .find(|r| r.url == *url)
                                .map(|r| (id.clone(), r.slide.clone()))
                        })
                        .collect();
                    if let Some(v) =
                        patina_catalog::views_onto(store.as_ref(), &pid, &entry, &lock, &on)
                    {
                        extra.push_str(&views_message(&v));
                    }
                    // The layers' files come now: the bar follows them.
                    let size: u64 = layers
                        .iter()
                        .flat_map(|l| on.iter().filter_map(|(_, name)| l.row_for(&lock, name)))
                        .map(|r| r.size)
                        .sum();
                    if size > 0 {
                        set(&|p| {
                            (p.done, p.total) = (0, size);
                            (p.bytes, p.then_reads) = (true, true);
                        });
                    }
                    let (layer_out, _) = layers_onto(
                        store.as_ref(),
                        &pid,
                        &entry,
                        &lock,
                        &layers,
                        &on,
                        &files,
                        Ctl {
                            cancel: Some(&|| cancel.load(std::sync::atomic::Ordering::Relaxed)),
                            progress: None,
                            bytes: Some(&|n| set(&|p| p.done += n)),
                            most_detections: None,
                        },
                    );
                    extra.push_str(&layer_message(&layer_out));
                }
                server_add_outcome(&project, created, &out, phi_check, &extra)
            })();
            set(&|p| {
                p.finished = Some(result.clone());
                p.reload = true;
            });
        });
        self.browse.job = Some(job);
        self.browse.message = None;
    }

    /// Fetch a scan into `dir` in the background and open it when it is
    /// there. Returns what the job is called.
    fn start_scan(&mut self, row: patina_catalog::LockRow, dir: PathBuf) -> String {
        let label = format!("Fetching {}", fetch_name(&row.case, &row.slide));
        let job = CatalogJob::new(label, true, row.size);
        let label = job.label.clone();
        let (progress, cancel) = (job.progress.clone(), job.cancel.clone());
        crate::awake::spawn(move || {
            let stop = || cancel.load(std::sync::atomic::Ordering::Relaxed);
            let bytes = |n| {
                if let Ok(mut p) = progress.lock() {
                    p.done += n;
                }
            };
            let w = patina_catalog::Watch {
                stop: &stop,
                bytes: &bytes,
            };
            let r = patina_catalog::fetch_watched(&row, &dir, w);
            let kind = if row.is_run() { "run" } else { "scan" };
            if let Ok(mut p) = progress.lock() {
                p.finished = Some(match r {
                    Ok(o) => {
                        p.open = Some(o.path);
                        Ok(format!("Fetched {}", fetch_name(&row.case, &row.slide)))
                    }
                    Err(_) if stop() => Err(format!(
                        "Stopped. Opening the {kind} again keeps the files it finished and fetches the rest."
                    )),
                    Err(e) => Err(format!("Could not fetch the {kind}: {e}")),
                });
            }
        });
        self.browse.job = Some(job);
        self.browse.message = None;
        label
    }

    /// Put annotation layers on project slides in the background, with
    /// progress in bytes of their files (`total`), stoppable at any time.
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
        let job = CatalogJob::new(label, true, total);
        let (progress, cancel) = (job.progress.clone(), job.cancel.clone());
        if let Ok(mut p) = progress.lock() {
            p.then_reads = true;
        }
        crate::awake::spawn(move || {
            let bytes = |n: u64| {
                if let Ok(mut p) = progress.lock() {
                    p.done += n;
                }
            };
            let (out, touched) = layers_onto(
                store.as_ref(),
                &p,
                &entry,
                &lock,
                &layers,
                &on,
                &dir,
                Ctl {
                    cancel: Some(&|| cancel.load(std::sync::atomic::Ordering::Relaxed)),
                    progress: None,
                    bytes: Some(&bytes),
                    most_detections: None,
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
                // Stopped by the person is no failure.
                pr.part_failed = !stopped
                    && (out.iter()).any(|l| l["failed"].as_array().is_some_and(|f| !f.is_empty()));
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

    /// Stop the running job.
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
                self.finished_layers = Some(FinishedLayers {
                    touched: p.touched.clone(),
                    detections: p.detections,
                    part_failed: p.part_failed,
                });
            }
            if let Some(folder) = &p.open {
                self.want_open = Some(folder.to_string_lossy().into_owned());
            }
            self.browse.want_reload |= p.reload;
            // Also after a failure: the project may have been made by then.
            if job.server.is_some() {
                self.browse.want_projects.clone_from(&job.server);
            }
            self.browse.opened_project = if done.is_ok() {
                p.opened_project.clone().or_else(|| job.opened.clone())
            } else {
                None
            };
            let before = &job.before;
            self.browse.message = Some(match done {
                Ok(m) => Ok(format!("{before}{m}")),
                Err(m) => Err(format!("{before}{m}")),
            });
            self.browse.job = None;
        }
    }
}

const STOP_HINT: &str = "What is done stays, and adding again picks up the rest";

/// While the Data catalog is closed, its running job (an agent's load, an
/// add to a server, a scan) as a strip across the top of the window,
/// with Stop.
pub fn job_strip(ui: &mut egui::Ui, panel: &mut CatalogPanel) {
    panel.poll_job();
    let Some(job) = &panel.browse.job else { return };
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_millis(250));
    let (frac, text) = job.shown();
    egui::Panel::top("catalog-job").show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.add(
                egui::ProgressBar::new(frac)
                    .text(text)
                    .desired_width(ui.available_width() - 140.0),
            );
            let stopping = job.cancel.load(std::sync::atomic::Ordering::Relaxed);
            if stopping {
                ui.weak("Stopping…");
            } else if ui.button("Stop").on_hover_text(STOP_HINT).clicked() {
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
    let copying = panel.copies.as_ref().is_some_and(|c| {
        c.statuses()
            .iter()
            .any(|s| !matches!(s.state, CopyState::Complete | CopyState::Paused))
    });
    if copying {
        ctx.request_repaint_after(std::time::Duration::from_secs(1));
    }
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
        panel.browse.message = None;
        panel.selected = Some(e.id.clone());
        panel.filter.clear();
        panel.browse.ticked.clear();
        panel.browse.project_name = e.title.clone();
    }
}

/// A facet value as shown beside its count.
fn facet_value(f: Facet, v: &str) -> String {
    match (f, v) {
        (Facet::Loads, "streams") => "Streams from source".into(),
        (Facet::Loads, "download") => "Downloads to open".into(),
        (Facet::Licence, "open") => "Open (CC0, CC BY)".into(),
        (Facet::Licence, "non-commercial") => "Non-commercial".into(),
        (Facet::Licence, "not-stated") => "Not stated".into(),
        (Facet::Access, "open") => "Open to anyone".into(),
        (Facet::Source, "aws") => "Amazon S3".into(),
        (Facet::Source, "google") => "Google Cloud".into(),
        (Facet::Source, "geo") => "Gene Expression Omnibus".into(),
        (Facet::Source, "biostudies") => "BioImage Archive".into(),
        (Facet::Source, "figshare") => "Figshare".into(),
        (Facet::Source, "10x") => "10x Genomics".into(),
        (Facet::Has, "gene-counts") => "Gene counts per cell".into(),
        (Facet::Has, "region-annotations") => "Outlined regions".into(),
        // A slide's label is the one on the glass.
        (Facet::Has, "slide-labels") => "Slide-level labels".into(),
        (Facet::Has, "scans") => "Scans (CT, MRI, PET)".into(),
        (Facet::Modality, "brightfield") => "Brightfield slides".into(),
        (Facet::Modality, "multiplex") => "Multiplex slides".into(),
        (Facet::Modality, "ct") => "CT".into(),
        (Facet::Modality, "mr") => "MRI".into(),
        (Facet::Modality, "pet") => "PET".into(),
        (Facet::Stain, "multiplex if") => "Multiplex IF".into(),
        (Facet::Stain, "multiplex ihc") => "Multiplex IHC".into(),
        (Facet::Stain, "h&e" | "ihc" | "ish" | "pas" | "dapi") => v.to_uppercase(),
        _ => sentence(&v.replace('-', " ")),
    }
}

/// First letter in upper case.
fn sentence(v: &str) -> String {
    let mut c = v.chars();
    c.next()
        .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
        .unwrap_or_default()
}

/// Window width under which the filters move behind a button.
const NARROW: f32 = 700.0;
/// Window width from which the search shows the chosen dataset beside the
/// list; below it, choosing a dataset opens it.
const WIDE: f32 = 1000.0;
/// Values a filter list shows before "Show all".
const FIRST_VALUES: usize = 8;

/// One value of a filter list.
struct Choice {
    text: String,
    count: usize,
    picked: bool,
}

/// A filter: its title, then a line per value with a tick box, the name
/// (cut short with an ellipsis if it must) and the count at the right.
/// Long lists show their first values, the picked ones and "Show all".
/// Returns the value clicked.
fn filter_list(
    ui: &mut egui::Ui,
    expanded: &mut BTreeSet<String>,
    key: &str,
    title: &str,
    choices: &[Choice],
) -> Option<usize> {
    ui.label(
        egui::RichText::new(title.to_uppercase())
            .small()
            .weak()
            .strong(),
    );
    let all = expanded.contains(key);
    // Two over the limit are not worth a button.
    let long = choices.len() > FIRST_VALUES + 2;
    let mut clicked = None;
    for (i, c) in choices.iter().enumerate() {
        if long && !all && i >= FIRST_VALUES && !c.picked {
            continue;
        }
        if filter_row(ui, c).clicked() {
            clicked = Some(i);
        }
    }
    if long {
        let text = if all {
            "Show fewer".to_owned()
        } else {
            format!("Show all {}", choices.len())
        };
        if ui
            .add(egui::Button::new(egui::RichText::new(text).small()).frame(false))
            .on_hover_text(title)
            .clicked()
        {
            if all {
                expanded.remove(key);
            } else {
                expanded.insert(key.to_owned());
            }
        }
    }
    ui.add_space(10.0);
    clicked
}

fn filter_row(ui: &mut egui::Ui, c: &Choice) -> egui::Response {
    let h = ui.text_style_height(&egui::TextStyle::Body) + 6.0;
    let (rect, resp) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), h), egui::Sense::click());
    let count = fmt_count(c.count as u64);
    resp.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::Role::CheckBox,
            true,
            c.picked,
            format!("{} {count}", c.text),
        )
    });
    let v = ui.style().interact_selectable(&resp, c.picked);
    let p = ui.painter();
    if resp.hovered() || resp.has_focus() || c.picked {
        p.rect_filled(rect, 4.0, v.weak_bg_fill);
    }
    let tick = egui::Rect::from_center_size(
        egui::pos2(rect.left() + 12.0, rect.center().y),
        egui::vec2(12.0, 12.0),
    );
    let line = egui::Stroke::new(1.0, ui.visuals().weak_text_color());
    p.rect_stroke(tick, 2.0, line, egui::StrokeKind::Inside);
    if c.picked {
        p.line(
            vec![
                tick.left_top() + egui::vec2(2.5, 6.0),
                tick.left_top() + egui::vec2(5.0, 9.0),
                tick.left_top() + egui::vec2(9.5, 3.0),
            ],
            egui::Stroke::new(1.6, v.text_color()),
        );
    }
    let font = egui::TextStyle::Body.resolve(ui.style());
    let number = p.layout_no_wrap(
        count,
        egui::TextStyle::Small.resolve(ui.style()),
        ui.visuals().weak_text_color(),
    );
    let left = tick.right() + 7.0;
    let room = (rect.right() - 6.0 - number.size().x - 8.0 - left).max(10.0);
    let mut job = egui::text::LayoutJob::simple_singleline(c.text.clone(), font, v.text_color());
    job.wrap = egui::text::TextWrapping::truncate_at_width(room);
    let name = p.layout_job(job);
    let cut = name.elided;
    p.galley(
        egui::pos2(
            rect.right() - 6.0 - number.size().x,
            rect.center().y - number.size().y / 2.0,
        ),
        number,
        ui.visuals().weak_text_color(),
    );
    p.galley(
        egui::pos2(left, rect.center().y - name.size().y / 2.0),
        name,
        v.text_color(),
    );
    if cut {
        resp.on_hover_text(&c.text)
    } else {
        resp
    }
}

/// Where the filters go: a column at the left, or in a narrow window the
/// whole page while "Filters" is on. True when they took the page.
fn filters_place(
    ui: &mut egui::Ui,
    panel: &mut CatalogPanel,
    id: &'static str,
    mut show: impl FnMut(&mut egui::Ui, &mut CatalogPanel),
) -> bool {
    let list = |ui: &mut egui::Ui,
                panel: &mut CatalogPanel,
                show: &mut dyn FnMut(&mut egui::Ui, &mut CatalogPanel)| {
        egui::ScrollArea::vertical()
            .id_salt(id)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add_space(6.0);
                ui.spacing_mut().item_spacing.y = 1.0;
                show(ui, panel);
            });
    };
    if ui.available_width() >= NARROW {
        egui::Panel::left(id)
            .resizable(true)
            .default_size(230.0)
            .min_size(180.0)
            .max_size(380.0)
            .show(ui, |ui| list(ui, panel, &mut show));
        return false;
    }
    if panel.filters_open {
        egui::CentralPanel::default().show(ui, |ui| list(ui, panel, &mut show));
    }
    panel.filters_open
}

/// The button that shows the filters in a narrow window.
fn filters_button(ui: &mut egui::Ui, panel: &mut CatalogPanel, window: f32, on: usize) {
    if window >= NARROW {
        return;
    }
    let text = match (panel.filters_open, on) {
        (true, _) => "Show results".to_owned(),
        (false, 0) => "Filters".to_owned(),
        (false, n) => format!("Filters ({n})"),
    };
    if ui.button(text).clicked() {
        panel.filters_open = !panel.filters_open;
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
    // A frame does not wrap by itself: start a new line when it is too wide.
    let font = egui::TextStyle::Small.resolve(ui.style());
    let wide = ui
        .painter()
        .layout_no_wrap(text.to_owned(), font, fg)
        .size()
        .x
        + 14.0;
    if wide > ui.available_size_before_wrap().x && ui.cursor().left() > ui.max_rect().left() + 1.0 {
        ui.end_row();
    }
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
            _ => chip(ui, "Downloads to open", Chip::Plain),
        }
        if e.needs_account() {
            chip(ui, "Needs access", Chip::Warn);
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
    let window = ui.available_width();
    egui::Panel::top("catalog-search-bar").show(ui, |ui| {
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.heading("Data catalog");
            let picks = q.facets.values().map(|v| v.len()).sum();
            filters_button(ui, panel, window, picks);
            let w = (ui.available_width() - 120.0).max(80.0);
            ui.add(
                egui::TextEdit::singleline(&mut panel.search)
                    .hint_text("Search: breast, camelyon, organ:breast stain:ihc")
                    .desired_width(w),
            )
            .accessible_name("Search the catalog");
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
        copies_line(ui, panel, entries);
        ui.add_space(6.0);
    });
    let filters = |ui: &mut egui::Ui, panel: &mut CatalogPanel| {
        for (f, values) in patina_catalog::facet_counts(entries, &q) {
            // Every entry in one state, or one source, says nothing.
            if values.len() < 2 && !values.iter().any(|c| c.picked) {
                continue;
            }
            let choices: Vec<Choice> = values
                .iter()
                .map(|c| Choice {
                    text: facet_value(f, &c.value),
                    count: c.count,
                    picked: c.picked,
                })
                .collect();
            if let Some(i) = filter_list(ui, &mut panel.expanded, f.key(), f.title(), &choices) {
                let mut q2 = q.clone();
                if values[i].picked {
                    q2.unpick(f, &values[i].value);
                } else {
                    q2.pick(f, &values[i].value);
                }
                panel.search = q2.text();
            }
        }
    };
    if filters_place(ui, panel, "catalog-facets", filters) {
        return;
    }
    let shown = panel
        .selected
        .as_ref()
        .and_then(|id| hits.iter().find(|e| &e.id == id))
        .or(hits.first())
        .filter(|_| window >= WIDE)
        .cloned();
    if let Some(e) = &shown {
        egui::Panel::right("catalog-preview")
            .resizable(true)
            .default_size(330.0)
            .min_size(260.0)
            .max_size((window * 0.4).max(260.0))
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("catalog-preview")
                    .auto_shrink([false, false])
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
            .auto_shrink([false, false])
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
                            ui.label(egui::RichText::new(&e.title).strong());
                            ui.label(
                                egui::RichText::new(format!(
                                    "{} · {}",
                                    e.count_text(),
                                    gb_kept(e.size_bytes, e.kept_bytes)
                                ))
                                .small()
                                .weak(),
                            );
                            if !e.description.is_empty() {
                                // Two lines here; the rest is in the preview.
                                let mut job = egui::text::LayoutJob::simple(
                                    e.description.clone(),
                                    egui::TextStyle::Small.resolve(ui.style()),
                                    ui.visuals().text_color(),
                                    ui.available_width(),
                                );
                                job.wrap.max_rows = 2;
                                ui.label(job);
                            }
                            entry_chips(ui, e);
                        })
                        .response
                        .interact(egui::Sense::click());
                    if r.clicked() {
                        choose(panel, e);
                    }
                    if r.double_clicked() || (r.clicked() && window < WIDE) {
                        choose(panel, e);
                        panel.dataset_open = true;
                    }
                    ui.add_space(6.0);
                }
            });
    });
}

/// Where a dataset's files are, in words.
fn source_name(e: &Entry) -> String {
    match e.source.adapter.as_str() {
        "idc" => "the Imaging Data Commons".to_owned(),
        _ => e.source_url(),
    }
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
                ui.add(egui::Label::new(v).wrap());
                ui.end_row();
            };
            if e.slides > 0 {
                row(ui, "Slides", fmt_count(e.slides));
            }
            if e.scans > 0 {
                row(ui, "Scan series", fmt_count(e.scans));
            }
            row(ui, "Size", gb_kept_long(e.size_bytes, e.kept_bytes));
            row(ui, "Licence", e.licence.clone());
            if e.needs_account() {
                row(ui, "Access", e.access_note().into());
            }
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
                    _ => "downloads to open".into(),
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
                "Slides stream from {}. Nothing is copied unless you keep a local copy.",
                source_name(e)
            ))
            .small(),
        );
    }
    if matches!(e.source.adapter.as_str(), "xenium" | "visium-hd") {
        let note = if e.source.adapter == "visium-hd" {
            "A Visium HD run is fetched whole when you open it, then shown with its H&E image, cells and genes."
        } else {
            "A Xenium run is fetched whole when you open it, then shown with its cells and genes."
        };
        ui.label(egui::RichText::new(note).small());
    }
    if e.scans > 0 {
        ui.label(
            egui::RichText::new(
                "A CT, MRI or PET scan is fetched when you open it, then shown in the slice viewer.",
            )
            .small(),
        );
    }
    if !e.citation.is_empty() {
        ui.label(egui::RichText::new(format!("Cite: {}", e.citation)).small());
    }
    ui.horizontal_wrapped(|ui| {
        if e.needs_account() {
            ui.hyperlink_to("Terms", e.terms_url());
        }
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
        .on_hover_text(
            "See its slides and scans; open them, add them to a project or keep a local copy",
        )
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
    let lock = panel.lock_arc(&id).cloned();
    let page = lock.as_ref().map(|l| Page::get(panel, &e, l));
    let rows: &[Row] = page.as_ref().map_or(&[], |p| &p.rows);
    let chosen = chosen(
        &panel.browse.ticked,
        rows.iter().map(|r| &r.lock),
        lock.as_ref().map_or(&[], |l| &l.rows),
    );
    let window = ui.available_width();

    // Bottom: the actions, always in view.
    egui::Panel::bottom("catalog-actions")
        .resizable(false)
        .show(ui, |ui| {
            ui.add_space(6.0);
            action_bar(ui, panel, &e, &chosen, targets);
            ui.add_space(4.0);
        });

    egui::Panel::top("catalog-dataset").show(ui, |ui| {
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if ui
                .button("‹ Data catalog")
                .on_hover_text("Back to the search (Esc)")
                .clicked()
            {
                panel.dataset_open = false;
            }
            let picks = patina_catalog::SlideQuery::parse(&panel.filter);
            filters_button(ui, panel, window, usize::from(!picks.is_empty()));
            ui.add(egui::Label::new(egui::RichText::new(&e.title).heading()).truncate());
        });
        ui.label(
            egui::RichText::new(format!(
                "{} · {} · {}",
                e.source_url(),
                e.licence,
                if e.needs_account() {
                    format!("needs {}", e.access_note())
                } else {
                    format!("terms: {}", e.terms)
                }
            ))
            .small()
            .weak(),
        );
        if e.needs_account() {
            access::card(ui, &mut panel.access, &e);
        }
        if aspera::needed(&e) {
            aspera::card(ui, &mut panel.aspera);
        }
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
        ui.add_space(4.0);
    });
    let Some(page) = &page else {
        egui::CentralPanel::default().show(ui, |_| {});
        return;
    };
    let took_page = !page.facets.is_empty()
        && filters_place(ui, panel, "catalog-slide-filters", |ui, panel| {
            slide_filters(ui, panel, &page.facets);
        });
    if took_page {
        return;
    }
    egui::CentralPanel::default().show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut panel.filter)
                    .hint_text("Search, or organ:ovary objective:>=40 …")
                    .desired_width(260.0_f32.min(ui.available_width())),
            )
            .accessible_name("Search this dataset");
            if !panel.filter.is_empty() && ui.button("Clear").clicked() {
                panel.filter.clear();
            }
            ui.checkbox(&mut panel.browse.group_by_case, "Group by case");
            ui.label(
                egui::RichText::new(format!(
                    "{}{}, {}",
                    counts(page.slides, page.scans),
                    case_count(page.cases, page.no_case),
                    if page.has_kept {
                        gb_kept(page.bytes, page.kept_bytes)
                    } else {
                        gb(page.bytes)
                    }
                ))
                .weak(),
            );
        });
        layer_ticks(ui, panel, &e, page);
        ui.add_space(2.0);
        slide_table(ui, panel, page, config, &e);
    });
}

/// The cases of the slides listed, and how many slides are of no known one:
/// they may share a patient, so they are never counted as cases.
fn case_count(cases: usize, without: usize) -> String {
    let named = match cases {
        0 => String::new(),
        1 => ", 1 case".to_owned(),
        n => format!(", {} cases", fmt_count(n as u64)),
    };
    match (cases, without) {
        (_, 0) => named,
        (0, _) => ", patients not stated".to_owned(),
        (_, n) => format!("{named}, patient not stated for {}", fmt_count(n as u64)),
    }
}

/// One row of the slide table.
struct Row {
    lock: patina_catalog::LockRow,
    /// What it is: "CT · chest · 133 images", or a slide's stain and organ.
    detail: String,
}

/// A field's name and its values with counts.
type Field = (String, Vec<(String, usize)>);

/// What the dataset page shows, worked out once per lock, filter and sort:
/// the largest datasets have tens of thousands of rows.
#[derive(Clone)]
struct Page {
    lock: Arc<Lock>,
    filter: String,
    sort: (SortBy, bool),
    /// Fields worth choosing by, with their values and counts.
    facets: Arc<Vec<Field>>,
    rows: Arc<Vec<Row>>,
    slides: usize,
    scans: usize,
    cases: usize,
    /// Slides and scans that the dataset names no case for.
    no_case: usize,
    bytes: u64,
    kept_bytes: u64,
    has_kept: bool,
    labels: bool,
    /// Slides in the dataset, and how many each annotation layer covers.
    all_slides: usize,
    coverage: Vec<(usize, u64)>,
}

impl Page {
    fn get(panel: &mut CatalogPanel, e: &Entry, lock: &Arc<Lock>) -> Page {
        let sort = (panel.browse.sort, panel.browse.descending);
        if let Some(p) = &panel.page
            && Arc::ptr_eq(&p.lock, lock)
            && p.filter == panel.filter
            && p.sort == sort
        {
            return p.clone();
        }
        let page = Page::new(e, lock, &panel.filter, sort);
        panel.page = Some(page.clone());
        page
    }

    fn new(e: &Entry, lock: &Arc<Lock>, filter: &str, sort: (SortBy, bool)) -> Page {
        let q = patina_catalog::SlideQuery::parse(filter);
        let all = patina_catalog::slide_rows(e, lock);
        let facets = patina_catalog::slide_facets(&all);
        let detail = |r: &patina_catalog::SlideRow| {
            let field = |k| r.get(k).filter(|v: &&str| !v.is_empty());
            let mut parts: Vec<String> = Vec::new();
            if r.lock.role == "series" {
                parts.extend(
                    field("modality").map(|m| if m == "MR" { "MRI" } else { m }.to_owned()),
                );
                parts.extend(field("organ").map(str::to_owned));
                parts.extend(field("images").map(|n| format!("{n} images")));
                parts.extend(
                    field("outlines")
                        .filter(|n| *n != "0")
                        .map(|_| "outlined".into()),
                );
            } else {
                parts.extend(field("stain").map(str::to_owned));
                parts.extend(field("organ").map(str::to_owned));
            }
            parts.join(" · ")
        };
        let mut rows: Vec<Row> = all
            .iter()
            .filter(|r| q.matches(r))
            .map(|r| Row {
                lock: r.lock.clone(),
                detail: detail(r),
            })
            .collect();
        rows.sort_by(|a, b| {
            let (a, b) = (&a.lock, &b.lock);
            match sort.0 {
                SortBy::Case => (&a.case, &a.slide).cmp(&(&b.case, &b.slide)),
                SortBy::Slide => a.slide.cmp(&b.slide),
                SortBy::Label => (&a.dataset, &a.case).cmp(&(&b.dataset, &b.case)),
                SortBy::Size => a.size.cmp(&b.size),
            }
        });
        if sort.1 {
            rows.reverse();
        }
        let scans = rows.iter().filter(|r| r.lock.role == "series").count();
        // Some datasets do not say which case a slide is from.
        let cases: BTreeSet<&str> = rows
            .iter()
            .map(|r| r.lock.case.as_str())
            .filter(|c| !c.is_empty())
            .collect();
        Page {
            lock: lock.clone(),
            filter: filter.to_owned(),
            sort,
            slides: rows.len() - scans,
            scans,
            cases: cases.len(),
            no_case: rows.iter().filter(|r| r.lock.case.is_empty()).count(),
            bytes: rows.iter().map(|r| r.lock.size).sum(),
            kept_bytes: rows.iter().map(|r| r.lock.disk_size()).sum(),
            has_kept: rows
                .iter()
                .any(|r| r.lock.kept > 0 && r.lock.kept != r.lock.size),
            labels: all.iter().any(|r| !r.lock.dataset.is_empty()),
            all_slides: lock.slide_totals().0,
            coverage: e.layers.iter().map(|l| l.covers(lock)).collect(),
            facets: Arc::new(facets),
            rows: Arc::new(rows),
        }
    }
}

/// The dataset page's filters: a list per field worth choosing by (from the
/// slide table: organ, fixative, objective, …). A click adds or removes
/// `field:value` in the search box.
fn slide_filters(ui: &mut egui::Ui, panel: &mut CatalogPanel, facets: &[Field]) {
    let q = patina_catalog::SlideQuery::parse(&panel.filter);
    for (field, values) in facets {
        let title = match field.as_str() {
            "modality" => "Image type".to_owned(),
            "mpp" => "Microns per pixel".to_owned(),
            f => sentence(f),
        };
        let choices: Vec<Choice> = values
            .iter()
            .map(|(v, n)| Choice {
                text: match (field.as_str(), v.as_str()) {
                    ("label", v) => dataset_name(v),
                    ("modality", "MR") => "MRI".to_owned(),
                    (_, v) => sentence(v),
                },
                count: *n,
                picked: q.has(field, v),
            })
            .collect();
        let key = format!("slides/{field}");
        if let Some(i) = filter_list(ui, &mut panel.expanded, &key, &title, &choices) {
            panel.filter = patina_catalog::SlideQuery::toggle(&panel.filter, field, &values[i].0);
        }
    }
}

/// What the actions act on: every ticked row of the dataset, also those that
/// the search doesn't show, or else all rows shown.
fn chosen<'a>(
    ticked: &BTreeSet<String>,
    shown: impl Iterator<Item = &'a patina_catalog::LockRow>,
    all: &'a [patina_catalog::LockRow],
) -> Vec<&'a patina_catalog::LockRow> {
    if ticked.is_empty() {
        return shown.collect();
    }
    all.iter().filter(|r| ticked.contains(&r.key)).collect()
}

/// The dataset's annotation layers, ticked to come with Add: title, who
/// made them and how many of the slides they cover.
fn layer_ticks(ui: &mut egui::Ui, panel: &mut CatalogPanel, e: &Entry, page: &Page) {
    if e.layers.is_empty() {
        return;
    }
    let slides = page.all_slides;
    ui.horizontal_wrapped(|ui| {
        ui.label(egui::RichText::new("Annotation layers").strong());
        for (l, (covered, bytes)) in e.layers.iter().zip(&page.coverage) {
            let mut on = panel.browse.brings(e, l);
            let r = ui
                .checkbox(&mut on, &l.title)
                .on_hover_text(format!(
                    "{}{}Added with the slides as {}, credited to their maker. {}",
                    l.description,
                    if l.description.is_empty() { "" } else { "\n\n" },
                    if l.detections() { "detections" } else { "locked annotations" },
                    if l.on_request {
                        "Off until you tick it, because the files are large: each chosen slide's is downloaded."
                    } else {
                        "Untick to leave them out."
                    }
                ));
            if r.changed() {
                panel.browse.layer_ticks.insert(l.tag(&e.id), on);
            }
            ui.label(
                egui::RichText::new(format!(
                    "{} · {covered} of {slides} slides{}",
                    l.maker,
                    if l.on_request {
                        format!(", {} for all of them", gb(*bytes))
                    } else {
                        String::new()
                    }
                ))
                .small()
                .weak(),
            );
        }
    });
}

const W_TICK: f32 = 22.0;
const W_OPEN: f32 = 52.0;
const W_LABEL: f32 = 90.0;
const W_SIZE: f32 = 72.0;
const W_SIZE_KEPT: f32 = 160.0;

/// Column widths for the room there is: the size column goes first as the
/// table narrows, then the details.
#[derive(Clone, Copy)]
struct Columns {
    case: f32,
    slide: f32,
    label: f32,
    detail: f32,
    size: f32,
}

impl Columns {
    fn fit(room: f32, labels: bool, has_kept: bool, gap: f32) -> Self {
        let size = if room > 480.0 {
            if has_kept { W_SIZE_KEPT } else { W_SIZE }
        } else {
            0.0
        };
        let label = if labels && room > 420.0 { W_LABEL } else { 0.0 };
        // Six gaps between the columns, and the scroll bar.
        let left = room - W_TICK - W_OPEN - size - label - 6.0 * gap - 14.0;
        let detail = if left > 380.0 { left * 0.4 } else { 0.0 };
        let names = left - detail;
        Self {
            case: (names * 0.4).clamp(60.0, 220.0),
            slide: (names - (names * 0.4).clamp(60.0, 220.0)).max(60.0),
            label,
            detail,
            size,
        }
    }
}

fn slide_table(
    ui: &mut egui::Ui,
    panel: &mut CatalogPanel,
    page: &Page,
    config: Option<&std::path::Path>,
    e: &Entry,
) {
    let id = e.id.as_str();
    let access = panel.access.granted(e);
    let rows: &[Row] = &page.rows;
    let row_h = ui.text_style_height(&egui::TextStyle::Body) + 8.0;
    let gap = ui.spacing().item_spacing.x;
    let col = Columns::fit(ui.available_width(), page.labels, page.has_kept, gap);
    // Text at the left of its column, cut short if it must.
    let cell = |ui: &mut egui::Ui, w: f32, text: egui::RichText| {
        ui.allocate_ui_with_layout(
            egui::vec2(w, row_h),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.set_min_width(w);
                ui.add(egui::Label::new(text).truncate())
            },
        )
        .inner
    };
    // Header: tick all, and sortable columns.
    ui.horizontal(|ui| {
        let all = !rows.is_empty()
            && rows
                .iter()
                .all(|r| panel.browse.ticked.contains(&r.lock.key));
        let mut a = all;
        if ui
            .add_sized([W_TICK, row_h], egui::Checkbox::without_text(&mut a))
            .accessible_name("All slides shown")
            .on_hover_text("Tick every row shown")
            .changed()
        {
            for r in rows {
                if a {
                    panel.browse.ticked.insert(r.lock.key.clone());
                } else {
                    panel.browse.ticked.remove(&r.lock.key);
                }
            }
        }
        let mut head = |ui: &mut egui::Ui, title: &str, by: SortBy, w: f32| {
            if w == 0.0 {
                return;
            }
            let b = &mut panel.browse;
            let arrow = if b.sort == by {
                if b.descending { " ▼" } else { " ▲" }
            } else {
                ""
            };
            let r = ui
                .allocate_ui_with_layout(
                    egui::vec2(w, row_h),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        ui.set_min_width(w);
                        ui.add(
                            egui::Button::new(
                                egui::RichText::new(format!("{title}{arrow}")).strong(),
                            )
                            .frame(false),
                        )
                    },
                )
                .inner;
            if r.clicked() {
                if b.sort == by {
                    b.descending = !b.descending;
                } else {
                    b.sort = by;
                    b.descending = false;
                }
            }
        };
        head(ui, "Case", SortBy::Case, col.case);
        let name = match (page.slides, page.scans) {
            (_, 0) => "Slide",
            (0, _) => "Scan",
            _ => "Slide or scan",
        };
        head(ui, name, SortBy::Slide, col.slide);
        head(ui, "Label", SortBy::Label, col.label);
        if col.detail > 0.0 {
            cell(ui, col.detail, egui::RichText::new("Details").strong());
        }
        head(ui, "Size", SortBy::Size, col.size);
    });
    ui.separator();
    if rows.is_empty() {
        ui.label("Nothing matches. Remove a filter or try other words.");
    }
    let busy = panel.browse.job.is_some();
    egui::ScrollArea::vertical()
        .id_salt("catalog-slides")
        .auto_shrink([false, false])
        .show_rows(ui, row_h, rows.len(), |ui, range| {
            for i in range {
                let r = &rows[i].lock;
                let first_of_case = i == 0 || rows[i - 1].lock.case != r.case;
                ui.horizontal(|ui| {
                    let mut t = panel.browse.ticked.contains(&r.key);
                    if ui
                        .add_sized([W_TICK, row_h], egui::Checkbox::without_text(&mut t))
                        .accessible_name(if r.slide.is_empty() { &r.key } else { &r.slide })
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
                    cell(ui, col.case, case);
                    cell(ui, col.slide, egui::RichText::new(&r.slide))
                        .on_hover_text(format!("{}\n{}\n{}", r.slide, r.key, r.url));
                    if col.label > 0.0 {
                        cell(ui, col.label, dataset_name(&r.dataset).into());
                    }
                    if col.detail > 0.0 {
                        cell(ui, col.detail, egui::RichText::new(&rows[i].detail).weak());
                    }
                    let here = on_disk(panel, id, r);
                    if col.size > 0.0 {
                        let size_text = gb_kept(r.size, r.kept);
                        if here {
                            cell(ui, col.size, format!("✓ {size_text}").into())
                                .on_hover_text("In the local copy");
                        } else if r.kept > 0 && r.kept != r.size {
                            cell(ui, col.size, size_text.into())
                                .on_hover_text(gb_kept_long(r.size, r.kept));
                        } else {
                            cell(ui, col.size, size_text.into());
                        }
                    }
                    let scan = r.opens_whole();
                    let opens = here || (access && if scan { !busy } else { r.action == "stream" });
                    let hint = if here {
                        "Open it from the local copy".to_owned()
                    } else if !access {
                        "You need access to this dataset first: see the top of the page".to_owned()
                    } else if scan && busy {
                        "Wait for the running job, or stop it".to_owned()
                    } else if r.is_run() {
                        format!(
                            "Fetch this {} ({}) and open it with its cells",
                            run_label(&e.source.adapter),
                            gb_kept_long(r.size, r.kept)
                        )
                    } else if scan {
                        format!(
                            "Fetch this scan ({}) and open it in the slice viewer",
                            gb(r.size)
                        )
                    } else if opens {
                        "Open this slide, streamed from the source".to_owned()
                    } else {
                        "This file does not stream: keep a local copy to open it".to_owned()
                    };
                    if ui
                        .add_enabled(opens, egui::Button::new("Open").small())
                        .on_hover_text(&hint)
                        .on_disabled_hover_text(&hint)
                        .clicked()
                    {
                        if scan {
                            let dir = scans_dir(config, id);
                            match (
                                fetched(r, &dir),
                                patina_catalog::check_space(r.disk_size(), &dir),
                            ) {
                                (Some(p), _) => {
                                    panel.want_open = Some(p.to_string_lossy().into_owned());
                                }
                                (None, Err(e)) => panel.browse.message = Some(Err(e)),
                                (None, Ok(_)) => {
                                    panel.start_scan(r.clone(), dir);
                                }
                            }
                        } else {
                            panel.want_open = Some(r.url.clone());
                        }
                    }
                });
                if panel.browse.group_by_case
                    && panel.browse.sort == SortBy::Case
                    && rows.get(i + 1).is_some_and(|n| n.lock.case != r.case)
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

fn action_bar(
    ui: &mut egui::Ui,
    panel: &mut CatalogPanel,
    e: &Entry,
    chosen: &[&patina_catalog::LockRow],
    targets: &Targets,
) {
    let busy = panel.browse.job.is_some();
    // Slides that need the person's own access go only on servers that take
    // each person's own account.
    let own = e.server_refusal(false).is_some();
    let refuses = |own_accounts| e.server_refusal(own_accounts).is_some();
    let servers: Vec<&ServerChoice> = targets
        .servers
        .iter()
        .filter(|s| !refuses(s.own_accounts))
        .collect();
    let open_choice = targets
        .project
        .as_ref()
        .filter(|p| p.server.is_none() || !refuses(p.own_accounts));
    let open_target = open_choice.map(|p| AddTarget::OpenProject {
        id: p.id.clone(),
        server: p.server.clone(),
    });
    let open_refused = targets
        .project
        .as_ref()
        .is_some_and(|p| p.server.is_some() && refuses(p.own_accounts));
    let ticked = if panel.browse.ticked.is_empty() {
        ""
    } else {
        "ticked "
    };
    let scans = chosen.iter().filter(|r| r.role == "series").count();
    let what = format!("{ticked}{}", counts(chosen.len() - scans, scans));
    let streams: Vec<&patina_catalog::LockRow> = chosen
        .iter()
        .copied()
        .filter(|r| r.action == "stream" || (!r.is_run() && on_disk(panel, &e.id, r)))
        .collect();
    let what_added = format!("{ticked}{}", counts(streams.len(), 0));
    // Where Add puts slides: default once to an open project if allowed, else
    // the slide library. Never silently retarget a choice when projects change.
    if panel.browse.target.is_none() {
        panel.browse.target = Some(open_target.clone().unwrap_or(AddTarget::Library));
    }
    // Open again: what was chosen stands.
    if open_target.is_some()
        && panel.browse.target_gone.as_ref().map(|g| &g.0) == open_target.as_ref()
    {
        panel.browse.target = panel.browse.target_gone.take().map(|g| g.0);
    }
    let still_valid = match panel.browse.target.as_ref() {
        Some(AddTarget::Library) => true,
        Some(AddTarget::OpenProject { id, server }) => {
            open_choice.is_some_and(|p| p.id == *id && p.server == *server)
        }
        Some(AddTarget::Server(u)) => servers.iter().any(|s| s.url == *u),
        None => false,
    };
    if !still_valid {
        let was = panel.browse.target.replace(AddTarget::Library);
        if let Some(was @ AddTarget::OpenProject { .. }) = was {
            panel.browse.target_gone = Some((was, panel.browse.target_name.clone()));
        }
    } else if let (Some(AddTarget::OpenProject { .. }), Some(p)) =
        (&panel.browse.target, open_choice)
    {
        panel.browse.target_name.clone_from(&p.name);
    }
    let target = panel.browse.target.clone().unwrap_or(AddTarget::Library);
    let ready = !chosen.is_empty() && !busy && panel.access.granted(e);
    let library_label = "Slide library on this computer";
    let open_label = open_choice.map(|p| format!("Open project: {} ({})", p.name, p.source));
    let target_label = match &target {
        AddTarget::Library => library_label.to_owned(),
        AddTarget::OpenProject { .. } => open_label
            .clone()
            .unwrap_or_else(|| library_label.to_owned()),
        AddTarget::Server(url) => format!(
            "New or existing project on {}",
            targets
                .servers
                .iter()
                .find(|s| &s.url == url)
                .map_or(url.as_str(), |s| s.name.as_str())
        ),
    };
    if streams.is_empty() && chosen.iter().any(|r| r.is_run()) {
        ui.label(
            egui::RichText::new(format!(
                "Open a {} to see it with its cells and genes. It is put in your slide library, and can be added to a project from there.",
                run_label(&e.source.adapter)
            ))
            .small()
            .weak(),
        );
    } else if streams.is_empty() && scans > 0 {
        ui.label(
            egui::RichText::new(
                "Open a scan to see it in the slice viewer. Projects hold slides, so scans cannot be added to one from here yet.",
            )
            .small()
            .weak(),
        );
    } else {
        ui.horizontal_wrapped(|ui| {
        ui.label(egui::RichText::new("Add to").strong());
        let before = panel.browse.target.clone();
        let mut picked = false;
        egui::ComboBox::from_id_salt("catalog-target")
            .width(300.0_f32.min(ui.available_width() - 20.0))
            .truncate()
            .selected_text(target_label)
            .show_ui(ui, |ui| {
                picked = ui
                    .selectable_value(&mut panel.browse.target, Some(AddTarget::Library), library_label)
                    .clicked();
                if let (Some(ot), Some(ol)) = (&open_target, &open_label) {
                    ui.selectable_value(&mut panel.browse.target, Some(ot.clone()), ol.clone());
                }
                for s in &servers {
                    ui.selectable_value(
                        &mut panel.browse.target,
                        Some(AddTarget::Server(s.url.clone())),
                        format!("A project on {}", s.name),
                    );
                }
            }).response.accessible_name("Add to");
        // Chosen anew, be it the library itself: the note has been read.
        if picked || panel.browse.target != before {
            panel.browse.target_gone = None;
        }
        if panel.browse.target != before {
            panel.browse.message = None;
            panel.browse.opened_project = None;
        }
        if matches!(target, AddTarget::Server(_)) {
            let l = ui.label("named");
            ui.add(egui::TextEdit::singleline(&mut panel.browse.project_name).desired_width(220.0)).labelled_by(l.id);
        }
        if ui
            .add_enabled(ready && !streams.is_empty(), egui::Button::new(format!("Add {what_added}")))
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
                    .filter(|l| panel.browse.brings(e, l))
                    .map(|l| l.id.clone())
                    .collect(),
                phi_check: panel.browse.phi_check,
            });
        }
        ui.checkbox(&mut panel.browse.phi_check, "Scan for PHI as they load")
            .on_hover_text("Off by default: a public dataset's slides were released by their publisher, so they are marked public source instead of checked. Tick to run Patina's PHI check on each slide as it is added.");
    });
        if let Some((_, name)) = &panel.browse.target_gone {
            ui.horizontal_wrapped(|ui| {
                ui.label(crate::icons::icon(crate::icons::WARNING).color(crate::theme::tokens::WARNING));
                ui.label(format!(
                    "{name} is no longer open, so Add to went back to the slide library on this computer."
                ));
            });
        }
        ui.label(
            egui::RichText::new(format!(
                "{}{}{}{}",
                if patina_catalog::search::loads(e) == "streams" {
                    format!(
                        "Slides stream from {}: adding them takes no disk space.",
                        source_name(e)
                    )
                } else {
                    "These slides don't stream. Keep a copy below, then add the slides that have arrived."
                        .to_owned()
                },
                if e.layers.iter().any(|l| panel.browse.brings(e, l)) {
                    " The files of the ticked annotation layers are downloaded."
                } else {
                    ""
                },
                if scans > 0 {
                    " Scans are left out: projects hold slides."
                } else {
                    ""
                },
                if refuses(true) {
                    " Servers do not take them yet."
                } else if own
                    && (open_refused || servers.is_empty())
                    && !targets.project.as_ref().is_some_and(|p| p.own_accounts)
                {
                    " They can go only on a server where each person connects their own account."
                } else if own {
                    " On a server, each person connects their own account to see them."
                } else if targets.servers.is_empty() {
                    " Sign in to a server (File > Servers) to add there."
                } else {
                    ""
                }
            ))
            .small()
            .weak(),
        );
    }
    ui.add_space(4.0);
    copy_bar(ui, panel, e, chosen, &what);
    // A running job, or the last one's outcome.
    if let Some(job) = &panel.browse.job {
        let (frac, text) = job.shown();
        ui.horizontal(|ui| {
            ui.add(
                egui::ProgressBar::new(frac)
                    .text(text)
                    .desired_width(ui.available_width() - 80.0),
            );
            if job.cancel.load(std::sync::atomic::Ordering::Relaxed) {
                ui.weak("Stopping…");
            } else if ui.button("Stop").on_hover_text(STOP_HINT).clicked() {
                job.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
            }
        });
    } else if let Some(m) = &panel.browse.message {
        let open_target = match m {
            Ok(_) => panel.browse.opened_project.clone(),
            Err(_) => None,
        };
        ui.horizontal_wrapped(|ui| {
            match m {
                Ok(t) => ui.colored_label(egui::Color32::from_rgb(110, 190, 120), t),
                Err(t) => ui.colored_label(egui::Color32::from_rgb(220, 120, 60), t),
            };
            if let Some(open) = open_target
                && ui.button(format!("Open {}", open.name)).clicked()
            {
                panel.browse.want_open_project = Some(open);
            }
        });
    }
}

/// Whether the study's local copy has this row's file.
fn on_disk(panel: &CatalogPanel, id: &str, r: &patina_catalog::LockRow) -> bool {
    panel.copies.as_ref().is_some_and(|c| c.has(id, &r.url))
}

/// "31% · 29.5 of 95.1 GB · 48 MB/s · 23 min left".
fn copy_text(s: &CopyStatus) -> String {
    let mut out = format!(
        "{} of {} files · {} of {}",
        fmt_count(s.files_done as u64),
        fmt_count(s.files as u64),
        gb(s.bytes_done),
        gb(s.bytes)
    );
    if let Some(speed) = s.bytes_per_second.filter(|b| *b > 0) {
        let left = (s.bytes - s.bytes_done) / speed;
        out.push_str(&format!(
            " · {}/s · {} left",
            gb(speed),
            match left {
                0..=90 => "a minute".to_owned(),
                91..=5400 => format!("{} min", left.div_ceil(60)),
                5401..=172_800 => format!("{} hours", left.div_ceil(3600)),
                _ => format!("{} days", left.div_ceil(86_400)),
            }
        ));
    }
    out
}

/// What a copy is doing, in a few words.
fn copy_state(s: &CopyStatus) -> String {
    match s.state {
        CopyState::Checking => "looking at the files already there".into(),
        CopyState::Downloading => "downloading".into(),
        CopyState::Waiting => format!(
            "waiting: {}",
            s.waiting_for.as_deref().unwrap_or("trying again soon")
        ),
        CopyState::Paused => "paused".into(),
        CopyState::Incomplete => format!(
            "{} could not be downloaded ({})",
            match s.failed {
                1 => "1 file".to_owned(),
                n => format!("{n} files"),
            },
            s.errors.first().map_or("", String::as_str)
        ),
        CopyState::Complete => "complete".into(),
    }
}

/// The action bar's local copy: keep one of the chosen rows, or how the one
/// there is coming along.
fn copy_bar(
    ui: &mut egui::Ui,
    panel: &mut CatalogPanel,
    e: &Entry,
    chosen: &[&patina_catalog::LockRow],
    what: &str,
) {
    let Some(copies) = panel.copies.clone() else {
        return;
    };
    let streams = patina_catalog::search::loads(e) == "streams";
    let status = copies.status(&e.id);
    let folder = match (&status, &panel.browse.copy_dir) {
        (Some(s), _) => Some(s.folder.clone()),
        (None, Some(d)) => Some(d.join(&e.id)),
        (None, None) => copies.last_folder().map(|d| d.join(&e.id)),
    };
    // Nothing ticked is every slide shown, which can be a whole study.
    let every = if chosen.len() > 1 && panel.browse.ticked.is_empty() {
        "all "
    } else {
        ""
    };
    let look = look_at_copy(panel, &copies, e, chosen, folder.as_deref(), &status);
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new("Local copy").strong());
        if status.is_none()
            && ui
                .button("Folder…")
                .on_hover_text("Where to keep it: this computer or an attached drive")
                .clicked()
            && let Some(p) = rfd::FileDialog::new()
                .set_title("Keep local copies in")
                .pick_folder()
        {
            panel.browse.copy_dir = Some(p);
        }
        let folder = folder
            .as_ref()
            .map_or_else(|| "choose a folder".to_owned(), |d| d.display().to_string());
        ui.add(egui::Label::new(egui::RichText::new(folder).monospace()).truncate());
    });
    if let Some(s) = &status {
        ui.horizontal_wrapped(|ui| {
            let done = if s.bytes == 0 {
                0.0
            } else {
                s.bytes_done as f32 / s.bytes as f32
            };
            if s.state == CopyState::Complete {
                ui.label(format!(
                    "Complete: {} files, {}.",
                    fmt_count(s.files as u64),
                    gb(s.bytes)
                ));
            } else {
                ui.add(
                    egui::ProgressBar::new(done)
                        .text(copy_text(s))
                        .desired_width((ui.available_width() - 190.0).clamp(160.0, 520.0)),
                );
            }
            let result = match s.state {
                CopyState::Paused | CopyState::Incomplete => {
                    let label = if s.state == CopyState::Paused {
                        "Resume"
                    } else {
                        "Try again"
                    };
                    ui.button(label)
                        .clicked()
                        .then(|| copies.pause(&e.id, false).map(|_| ()))
                }
                CopyState::Complete => None,
                _ => ui
                    .button("Pause")
                    .on_hover_text("What is there stays and is used")
                    .clicked()
                    .then(|| copies.pause(&e.id, true).map(|_| ())),
            };
            let result = result.or_else(|| {
                if panel.browse.copy_delete.as_deref() != Some(e.id.as_str()) {
                    if ui.button("Delete copy…").clicked() {
                        panel.browse.copy_delete = Some(e.id.clone());
                    }
                    return None;
                }
                ui.label(if streams {
                    "Delete its files? The slides stream again."
                } else {
                    "Delete its files? To open these slides again, you download them again."
                });
                let out = ui
                    .button("Delete files")
                    .clicked()
                    .then(|| copies.remove(&e.id, true));
                if out.is_some() || ui.button("Cancel").clicked() {
                    panel.browse.copy_delete = None;
                }
                out
            });
            if let Some(Err(err)) = result {
                panel.browse.message = Some(Err(err));
            }
        });
        if !matches!(s.state, CopyState::Complete | CopyState::Downloading) {
            ui.label(egui::RichText::new(copy_state(s)).small().weak());
        }
        if s.state == CopyState::Downloading && s.bytes_done == 0 && aspera::needed(e) {
            ui.label(egui::RichText::new(aspera::CONNECTING).small().weak());
        }
    }
    if look.more == 0 || chosen.is_empty() {
        return;
    }
    ui.horizontal_wrapped(|ui| {
        let fits = matches!(look.space, Some(Ok(_))) && panel.access.granted(e) && panel.aspera.ready(e);
        let sizes = gb_kept_long(look.bytes, look.kept_bytes);
        let label = if status.is_some() {
            format!("Add {every}{what} to the copy ({sizes})")
        } else {
            format!("Keep a copy of {every}{what} ({sizes})")
        };
        if ui
            .add_enabled(fits, egui::Button::new(label))
            .on_hover_text("Downloads the files in the background, with the ticked layers, and checks each one. Slides you open are fetched first. It carries on after a restart.")
            .clicked()
            && let Some(into) = folder.as_ref().and_then(|d| d.parent())
            && let Some(rows) = copy_rows(panel, e, chosen)
            && let Some(lock) = panel.lock(&e.id)
        {
            let r = copies.keep(e, lock, &rows, into);
            panel.browse.copy_look = None;
            panel.browse.message = r.err().map(Err);
        }
        let how = if streams {
            "Browse now, fill in behind: slides stream until their file is here, then open from disk."
        } else {
            "Each slide opens once its file is here."
        };
        let note = match &look.space {
            Some(Err(err)) => {
                egui::RichText::new(err.clone()).color(egui::Color32::from_rgb(220, 120, 60))
            }
            Some(Ok(free)) => egui::RichText::new(format!(
                "{how}{}",
                free.map_or_else(String::new, |f| format!(" {} free there.", gb(f)))
            ))
            .weak(),
            None => egui::RichText::new(format!("{how} Choose a folder to check the space."))
            .weak(),
        };
        ui.label(note.small());
    });
}

/// The files a copy of the chosen rows keeps, with the ticked layers.
fn copy_rows(
    panel: &CatalogPanel,
    e: &Entry,
    chosen: &[&patina_catalog::LockRow],
) -> Option<Vec<patina_catalog::LockRow>> {
    let picked: Vec<patina_catalog::LockRow> = chosen.iter().map(|r| (*r).clone()).collect();
    let layers: Vec<patina_catalog::Layer> = e
        .layers
        .iter()
        .filter(|l| panel.browse.brings(e, l))
        .cloned()
        .collect();
    let lock = panel.lock(&e.id)?;
    Some(patina_catalog::copies::rows_for(e, lock, &picked, &layers))
}

/// What keeping the chosen rows would take. It asks the disk about every
/// file, so the answer is kept for a few seconds rather than found every
/// frame.
fn look_at_copy(
    panel: &mut CatalogPanel,
    copies: &Copies,
    e: &Entry,
    chosen: &[&patina_catalog::LockRow],
    folder: Option<&std::path::Path>,
    status: &Option<CopyStatus>,
) -> CopyLook {
    let key: CopyKey = (
        e.id.clone(),
        chosen.len(),
        chosen.iter().map(|r| r.size).sum(),
        panel.browse.layer_ticks.clone(),
        folder.map(std::path::Path::to_path_buf),
        status.as_ref().map_or(0, |s| s.files),
    );
    if let Some((k, at, look)) = &panel.browse.copy_look
        && *k == key
        && at.elapsed().as_secs() < 5
    {
        return look.clone();
    }
    copies.refresh();
    let rows = copy_rows(panel, e, chosen).unwrap_or_default();
    let (more, bytes) = copies.not_kept(&e.id, &rows);
    let kept_bytes = copies.not_kept_disk(&e.id, &rows);
    let look = CopyLook {
        more,
        bytes,
        kept_bytes,
        space: folder
            .filter(|_| more > 0)
            .map(|d| patina_catalog::check_space(Copies::needed(&rows, d), d)),
    };
    panel.browse.copy_look = Some((key, std::time::Instant::now(), look.clone()));
    look
}

/// The studies kept on this computer, as buttons to their pages.
fn copies_line(ui: &mut egui::Ui, panel: &mut CatalogPanel, entries: &[Entry]) {
    let Some(copies) = &panel.copies else { return };
    let all = copies.statuses();
    if all.is_empty() {
        return;
    }
    let mut go = None;
    ui.horizontal_wrapped(|ui| {
        ui.label(egui::RichText::new("Local copies").strong());
        for s in &all {
            let how = match s.state {
                CopyState::Complete => "complete".to_owned(),
                _ => format!("{}%", s.bytes_done * 100 / s.bytes.max(1)),
            };
            let held = match s.state {
                CopyState::Paused => ", paused",
                CopyState::Waiting => ", waiting",
                CopyState::Incomplete => ", files missing",
                _ => "",
            };
            if ui
                .button(format!("{}: {how}{held}", s.id))
                .on_hover_text(format!(
                    "{}\n{}\n{}\n{}",
                    s.title,
                    s.folder.display(),
                    copy_text(s),
                    copy_state(s)
                ))
                .clicked()
            {
                go = Some(s.id.clone());
            }
        }
    });
    if let Some(e) = go.and_then(|id| entries.iter().find(|e| e.id == id)) {
        choose(panel, e);
        panel.dataset_open = true;
    }
}

fn failed_slides_text(out: &crate::catalog_add::Registered) -> String {
    if out.errors.is_empty() {
        format!("{} failed", out.failed)
    } else {
        format!("{} failed ({})", out.failed, out.errors.join("; "))
    }
}

/// The message shown after registering catalog slides on a server.
///
/// Returns `Err` when slides failed and none were added (so the window shows an
/// error rather than a green success), names which slides failed whenever any
/// did, and mentions PHI checking only when new slides are actually being
/// checked.
fn server_add_outcome(
    project: &str,
    created: bool,
    out: &crate::catalog_add::Registered,
    phi_check: bool,
    extra: &str,
) -> Result<String, String> {
    if out.added == 0 && out.failed > 0 {
        let mut msg = if out.existing > 0 {
            format!(
                "{} {project}: 0 added, {} already there, {}",
                if created { "Created" } else { "Added to" },
                out.existing,
                failed_slides_text(out)
            )
        } else {
            format!(
                "Could not add slides to {project}: {}",
                failed_slides_text(out)
            )
        };
        msg.push_str(extra);
        return Err(msg);
    }
    let mut msg = format!(
        "{} {project}: {} added, {} already there",
        if created { "Created" } else { "Added to" },
        out.added,
        out.existing
    );
    if out.failed > 0 {
        msg.push_str(&format!(", {}", failed_slides_text(out)));
    }
    msg.push_str(extra);
    if out.added > 0 && phi_check {
        msg.push_str(". The server is checking the new slides for PHI.");
    }
    Ok(msg)
}

/// How a scan or run being fetched is named in the progress line: its case
/// and its slide, with the case left out when the slide's name already starts
/// with it, as it does for most Xenium runs (#654).
fn fetch_name(case: &str, slide: &str) -> String {
    let (case, slide) = (case.trim(), slide.trim());
    // The case counts as said only when it ends at a word boundary, so case
    // "SJST3" is still named beside slide "SJST36813".
    let said = slide
        .strip_prefix(case)
        .is_some_and(|rest| !rest.starts_with(|c: char| c.is_alphanumeric()));
    if case.is_empty() || said {
        slide.to_owned()
    } else if slide.is_empty() {
        case.to_owned()
    } else {
        format!("{case} {slide}")
    }
}

#[cfg(test)]
mod tests {
    use super::{fetch_name, server_add_outcome};
    use crate::catalog_add::Registered;

    #[test]
    fn fetch_name_says_a_run_once() {
        let n = "Kidney cancer, genes and proteins";
        assert_eq!(fetch_name(n, n), n);
        assert_eq!(fetch_name("SJST36813", "SJST36813"), "SJST36813");
        assert_eq!(
            fetch_name("SJST36813", "SJST36813 region 2"),
            "SJST36813 region 2"
        );
    }

    #[test]
    fn fetch_name_keeps_case_and_slide_when_they_differ() {
        assert_eq!(fetch_name("TCGA-AB-1234", "DX1"), "TCGA-AB-1234 DX1");
        assert_eq!(fetch_name("TCGA-AB-1234", ""), "TCGA-AB-1234");
        assert_eq!(fetch_name("", "DX1"), "DX1");
        assert_eq!(fetch_name("SJST3", "SJST36813"), "SJST3 SJST36813");
    }

    /// Issue 1007: slides ticked under an earlier search were left out.
    #[test]
    fn ticked_slides_are_added_whatever_the_search_shows() {
        let row = |key: &str| patina_catalog::LockRow {
            key: key.into(),
            ..Default::default()
        };
        let all = ["a", "b", "c"].map(row);
        let keys = |ticked: &[&str]| -> Vec<&str> {
            let ticked = ticked.iter().map(|t| (*t).to_owned()).collect();
            let chosen = super::chosen(&ticked, all[1..].iter(), &all);
            chosen.iter().map(|r| r.key.as_str()).collect()
        };
        assert_eq!(keys(&["a", "c"]), ["a", "c"]);
        assert_eq!(keys(&[]), ["b", "c"], "nothing ticked: all shown");
    }

    /// Issue 988: a new project was missing from Home until another was made.
    #[test]
    fn an_add_to_a_server_has_its_projects_listed_again() {
        let mut panel = crate::catalog::CatalogPanel::default();
        for end in [Ok("Created Lab: 1 added".to_owned()), Err("cut off".into())] {
            let mut job =
                crate::catalog::CatalogJob::new("Adding 1 slides to Lab".into(), false, 1);
            job.server = Some("http://127.0.0.1:7275".into());
            job.progress.lock().unwrap().finished = Some(end);
            panel.browse.job = Some(job);
            panel.poll_job();
            assert_eq!(
                panel.browse.want_projects.take().as_deref(),
                Some("http://127.0.0.1:7275")
            );
        }
    }

    #[test]
    fn all_failed_is_an_error_without_phi_claim() {
        let out = Registered {
            added: 0,
            existing: 0,
            failed: 2,
            errors: vec![
                "s3://b/one.tif: forbidden".into(),
                "s3://b/two.tif: forbidden".into(),
            ],
            ..Default::default()
        };
        for phi_check in [false, true] {
            let err = server_add_outcome("Lab", false, &out, phi_check, "").unwrap_err();
            assert!(err.contains("2 failed"), "{err}");
            assert!(err.contains("s3://b/one.tif: forbidden"), "{err}");
            assert!(err.contains("s3://b/two.tif: forbidden"), "{err}");
            assert!(!err.contains("checking"), "{err}");
            assert!(!err.contains("PHI"), "{err}");
        }
    }

    #[test]
    fn none_added_with_existing_and_failures_is_an_error() {
        let out = Registered {
            added: 0,
            existing: 1,
            failed: 1,
            errors: vec!["s3://b/bad.tif: cannot open".into()],
            ..Default::default()
        };
        let err = server_add_outcome("Lab", false, &out, true, "").unwrap_err();
        assert!(err.contains("1 already there"), "{err}");
        assert!(err.contains("s3://b/bad.tif: cannot open"), "{err}");
        assert!(!err.contains("PHI"), "{err}");
    }

    #[test]
    fn partial_failure_names_failed_slides_and_respects_phi_check() {
        let out = Registered {
            added: 1,
            existing: 0,
            failed: 1,
            errors: vec!["s3://b/bad.tif: timeout".into()],
            ..Default::default()
        };
        let without = server_add_outcome("Lab", false, &out, false, "").unwrap();
        assert!(without.contains("1 added"), "{without}");
        assert!(without.contains("s3://b/bad.tif: timeout"), "{without}");
        assert!(!without.contains("PHI"), "{without}");

        let with = server_add_outcome("Lab", true, &out, true, "").unwrap();
        assert!(with.starts_with("Created Lab: 1 added"), "{with}");
        assert!(with.contains("s3://b/bad.tif: timeout"), "{with}");
        assert!(
            with.contains("The server is checking the new slides for PHI."),
            "{with}"
        );
    }

    #[test]
    fn already_present_only_does_not_claim_phi_check() {
        let out = Registered {
            added: 0,
            existing: 2,
            failed: 0,
            errors: vec![],
            ..Default::default()
        };
        let ok = server_add_outcome("Lab", false, &out, true, "").unwrap();
        assert!(ok.contains("0 added, 2 already there"), "{ok}");
        assert!(!ok.contains("PHI"), "{ok}");
    }
}
