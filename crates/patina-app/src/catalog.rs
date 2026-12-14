//! Public datasets: the `catalog.*` commands and the File > Public
//! datasets window.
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
use patina_catalog::{Entry, Lock};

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
                }
                None => p.open = !p.open,
            }
            Ok(Value::Null)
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
            if let Some(l) = p.load_lock(&id, config.as_deref()) {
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
            let filter = args["filter"].as_str().unwrap_or("").to_lowercase();
            let limit = args["limit"].as_u64().unwrap_or(50) as usize;
            let p = h.catalog_panel();
            let lock = p
                .load_lock(&id, config.as_deref())
                .ok_or_else(|| format!("{id} is not resolved yet: run catalog.resolve first"))?;
            let rows: Vec<&patina_catalog::LockRow> = lock
                .rows
                .iter()
                .filter(|r| r.role == "slide")
                .filter(|r| {
                    filter.is_empty()
                        || r.slide.to_lowercase().contains(&filter)
                        || r.case.to_lowercase().contains(&filter)
                        || r.dataset.to_lowercase().contains(&filter)
                        || r.stain.to_lowercase().contains(&filter)
                })
                .collect();
            Ok(json!({
                "total": rows.len(),
                "slides": rows.iter().take(limit).map(|r| row_json(r)).collect::<Vec<_>>(),
            }))
        }
        "add" => add_to_project(h, args, config.as_deref()),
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
    let filter = args["filter"].as_str().unwrap_or("").to_lowercase();
    let wanted: Vec<String> = args["slides"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    let group = args["group"].as_bool().unwrap_or(true);
    let lock = h
        .catalog_panel()
        .load_lock(&id, config)
        .cloned()
        .ok_or_else(|| format!("{id} is not resolved yet: run catalog.resolve first"))?;
    let picked: Vec<&patina_catalog::LockRow> = lock
        .rows
        .iter()
        .filter(|r| r.role == "slide")
        .filter(|r| wanted.is_empty() || wanted.iter().any(|w| *w == r.slide || *w == r.key))
        .filter(|r| {
            filter.is_empty()
                || r.slide.to_lowercase().contains(&filter)
                || r.case.to_lowercase().contains(&filter)
                || r.dataset.to_lowercase().contains(&filter)
                || r.stain.to_lowercase().contains(&filter)
        })
        .collect();
    if picked.is_empty() {
        return Err(format!("{id} has no slides that match"));
    }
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
    h.project_changed();
    Ok(json!({
        "added": ids.len(),
        "ids": ids,
        "datasets": counts,
        "skipped": skipped.iter().map(|r| r.slide.as_str()).collect::<Vec<_>>(),
        "metadata_source": source,
    }))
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
                "Public datasets…",
                Menu::File,
                obj(json!({"id": {"type": "string", "description": "Show this dataset"}}), &[]),
                |v: &mut dyn Viewer, args: &Value| v.catalog("browse", args),
            )
            .describe("Show the public datasets window: datasets where their publishers keep them, to resolve and stream."),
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
        slides["filter"] = json!({"type": "string", "description": "Only slides whose name, case, dataset or stain contains this"});
        slides["limit"] =
            json!({"type": "integer", "description": "Most slides to return (default 50)"});
        add(
            "catalog.slides",
            "Slides of a public dataset",
            slides,
            &["id"],
            true,
            "The slides of a resolved dataset, from its lock file.",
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
        to_project["filter"] = json!({"type": "string", "description": "Only slides whose name, case, label or stain contains this"});
        to_project["group"] = json!({"type": "boolean", "description": "Put slides in a dataset per catalog label, such as Normal and Tumor (default true)"});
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
            .describe("Add a resolved dataset's streamable slides to the open project (or the library when none is open). Each slide's entry gets the catalog's case, label, stain, licence and file as key-values under source catalog:<id>, and slides go into a dataset per label. Nothing is downloaded and the image files are not changed."),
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
struct JobProgress {
    done: u64,
    total: u64,
    /// Bytes or slides: how `done` and `total` read.
    bytes: bool,
    current: Option<PathBuf>,
    finished: Option<Result<String, String>>,
    /// A server project changed; the app reloads it.
    reload: bool,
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
    pub fn start_server_add(
        &mut self,
        store: std::sync::Arc<patina_remote::ServerStore>,
        entry: Entry,
        lock: Lock,
        rows: Vec<patina_catalog::LockRow>,
        project: String,
    ) {
        let job = CatalogJob::new(
            format!("Adding {} slides to {project}", rows.len()),
            false,
            rows.len() as u64,
        );
        let progress = job.progress.clone();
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

    /// Collect a finished job's outcome.
    pub fn poll_job(&mut self) {
        let Some(job) = &self.browse.job else { return };
        let p = job.snapshot();
        if let Some(done) = p.finished {
            self.browse.want_reload |= p.reload;
            self.browse.message = Some(done);
            self.browse.job = None;
        }
    }
}

/// Draw the window. A slide to open lands in `panel.want_open`, an add in
/// `panel.browse.want_add_to`.
pub fn window(
    ctx: &egui::Context,
    panel: &mut CatalogPanel,
    config: Option<&std::path::Path>,
    targets: &Targets,
) {
    if !panel.open {
        return;
    }
    panel.poll(config);
    panel.poll_job();
    if panel.busy() || panel.browse.job.is_some() {
        ctx.request_repaint_after(std::time::Duration::from_millis(200));
    }
    let mut open = !crate::dialog::escape(ctx);
    crate::dialog::window("Public datasets", ctx)
        .default_size([1040.0, 660.0])
        .min_width(820.0)
        .min_height(460.0)
        .resizable(true)
        .open(&mut open)
        .show(ctx, |ui| {
            let entries: Vec<Entry> = panel.entries(config).to_vec();
            // Left: the datasets.
            egui::Panel::left("catalog-datasets")
                .resizable(true)
                .default_size(280.0)
                .min_size(200.0)
                .show(ui, |ui| {
                    ui.label(
                        egui::RichText::new(
                            "Datasets where their publishers keep them. Slides stream from there; nothing is re-served.",
                        )
                        .weak()
                        .small(),
                    );
                    for e in &panel.errors {
                        ui.colored_label(egui::Color32::from_rgb(220, 120, 60), e);
                    }
                    ui.add_space(4.0);
                    egui::ScrollArea::vertical().id_salt("catalog-dataset-list").show(ui, |ui| {
                        for e in &entries {
                            let sel = panel.selected.as_deref() == Some(e.id.as_str());
                            let text = egui::RichText::new(&e.title).strong();
                            let r = ui.add(egui::Button::selectable(sel, text).wrap());
                            ui.label(
                                egui::RichText::new(format!(
                                    "{} slides · {} · {}",
                                    e.slides,
                                    gb(e.size_bytes),
                                    e.licence
                                ))
                                .small()
                                .weak(),
                            );
                            ui.add_space(4.0);
                            if r.clicked() && !sel {
                                panel.selected = Some(e.id.clone());
                                panel.filter.clear();
                                panel.browse.ticked.clear();
                                panel.browse.labels.clear();
                                panel.browse.project_name = e.title.clone();
                            }
                        }
                    });
                });
            let Some(id) = panel.selected.clone() else {
                egui::CentralPanel::default().show(ui, |ui| {
                    ui.centered_and_justified(|ui| ui.label("Choose a dataset on the left."));
                });
                return;
            };
            let Some(e) = entries.iter().find(|e| e.id == id).cloned() else {
                return;
            };
            if panel.browse.project_name.is_empty() {
                panel.browse.project_name = e.title.clone();
            }
            // Listing is cheap (a second or so): do it on choosing.
            let has_lock = panel.load_lock(&id, config).is_some();
            if !has_lock && !panel.busy() && panel.browse.auto_listed.insert(id.clone()) {
                panel.start_resolve(&e);
            }
            let lock = panel.load_lock(&id, config).cloned();
            let f = panel.filter.to_lowercase();
            let mut rows: Vec<patina_catalog::LockRow> = lock
                .as_ref()
                .map(|l| {
                    l.rows
                        .iter()
                        .filter(|r| r.role == "slide")
                        .filter(|r| {
                            panel.browse.labels.is_empty() || panel.browse.labels.contains(&r.dataset)
                        })
                        .filter(|r| {
                            f.is_empty()
                                || r.slide.to_lowercase().contains(&f)
                                || r.case.to_lowercase().contains(&f)
                                || r.dataset.to_lowercase().contains(&f)
                        })
                        .cloned()
                        .collect()
                })
                .unwrap_or_default();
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
                    action_bar(ui, panel, &e, lock.as_ref(), &chosen, chosen_bytes, &what, targets);
                    ui.add_space(4.0);
                });

            egui::CentralPanel::default().show(ui, |ui| {
                ui.horizontal(|ui| {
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
                                .on_hover_text("Ask the source for its files again and save a new lock file")
                                .clicked()
                            {
                                panel.start_resolve(&e);
                            }
                            if let Some(l) = &lock {
                                ui.label(egui::RichText::new(format!("listed {}", l.resolved)).small().weak());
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
                            .hint_text("Search slide or case")
                            .desired_width(200.0),
                    );
                    let labels: std::collections::BTreeSet<String> = lock
                        .rows
                        .iter()
                        .filter(|r| r.role == "slide" && !r.dataset.is_empty())
                        .map(|r| r.dataset.clone())
                        .collect();
                    for l in &labels {
                        let on = panel.browse.labels.contains(l);
                        let n = lock.rows.iter().filter(|r| r.role == "slide" && &r.dataset == l).count();
                        if ui.selectable_label(on, format!("{} {n}", dataset_name(l))).clicked() {
                            if on {
                                panel.browse.labels.remove(l);
                            } else {
                                panel.browse.labels.insert(l.clone());
                            }
                        }
                    }
                    ui.separator();
                    ui.checkbox(&mut panel.browse.group_by_case, "Group by case");
                    let cases: std::collections::BTreeSet<&str> = rows.iter().map(|r| r.case.as_str()).collect();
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
                ui.add_space(2.0);
                slide_table(ui, panel, &rows);
            });
        });
    if !open {
        panel.open = false;
    }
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
            });
        }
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
            if p.bytes
                && ui
                    .button("Stop")
                    .on_hover_text("Stops after the file being fetched; downloading again resumes")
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
