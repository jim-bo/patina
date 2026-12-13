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
//! Importing a whole dataset as a project with cases waits for the bulk
//! import pipeline (Phase 12a); this is the browse-and-open half.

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
    }
}

/// Draw the window. Returns nothing; a slide to open lands in
/// `panel.want_open`.
pub fn window(ctx: &egui::Context, panel: &mut CatalogPanel, config: Option<&std::path::Path>) {
    if !panel.open {
        return;
    }
    panel.poll(config);
    if panel.busy() {
        ctx.request_repaint_after(std::time::Duration::from_millis(200));
    }
    let mut open = !crate::dialog::escape(ctx);
    crate::dialog::window("Public datasets", ctx)
        .default_size([760.0, 520.0])
        .min_width(680.0)
        .resizable(true)
        .open(&mut open)
        .show(ctx, |ui| {
            ui.label(
                "Datasets where their publishers keep them. Patina lists the source, then streams slides from it; nothing is copied or re-served.",
            );
            ui.separator();
            let entries: Vec<Entry> = panel.entries(config).to_vec();
            for e in &panel.errors {
                ui.colored_label(egui::Color32::from_rgb(220, 120, 60), e);
            }
            ui.horizontal_wrapped(|ui| {
                for e in &entries {
                    let sel = panel.selected.as_deref() == Some(e.id.as_str());
                    let label = format!("{} ({} slides, {})", e.title, e.slides, e.licence);
                    if ui.selectable_label(sel, label).clicked() {
                        panel.selected = Some(e.id.clone());
                        panel.filter.clear();
                    }
                }
            });
            ui.separator();
            let Some(id) = panel.selected.clone() else {
                ui.label("Choose a dataset.");
                return;
            };
            let Some(e) = entries.iter().find(|e| e.id == id) else {
                return;
            };
            ui.heading(&e.title);
            ui.label(format!("Source: {}", e.source_url()));
            ui.label(format!("Licence: {}   Terms: {}", e.licence, e.terms));
            if !e.licence_note.is_empty() {
                ui.label(egui::RichText::new(&e.licence_note).weak());
            }
            if !e.homepage.is_empty() {
                ui.hyperlink(&e.homepage);
            }
            if !e.description.is_empty() {
                ui.label(&e.description);
            }
            ui.horizontal(|ui| {
                let busy = panel.busy();
                let has = panel.load_lock(&id, config).is_some();
                let label = if has { "Resolve again" } else { "Resolve" };
                if ui.add_enabled(!busy, egui::Button::new(label)).on_hover_text("List the source and save a lock file").clicked() {
                    panel.start_resolve(e);
                }
                if busy {
                    ui.spinner();
                }
                ui.label(&panel.status);
            });
            let Some(lock) = panel.load_lock(&id, config).cloned() else {
                return;
            };
            ui.horizontal(|ui| {
                ui.label("Filter:");
                ui.text_edit_singleline(&mut panel.filter);
                ui.label(egui::RichText::new(format!("resolved {}", lock.resolved)).weak());
            });
            let f = panel.filter.to_lowercase();
            let rows: Vec<&patina_catalog::LockRow> = lock
                .rows
                .iter()
                .filter(|r| r.role == "slide")
                .filter(|r| f.is_empty() || r.slide.to_lowercase().contains(&f) || r.case.to_lowercase().contains(&f) || r.dataset.to_lowercase().contains(&f))
                .collect();
            egui::ScrollArea::vertical().auto_shrink([false, false]).show_rows(
                ui,
                ui.text_style_height(&egui::TextStyle::Body) + 6.0,
                rows.len(),
                |ui, range| {
                    for r in &rows[range] {
                        ui.horizontal(|ui| {
                            let stream = r.action == "stream";
                            if ui
                                .add_enabled(stream, egui::Button::new("Open"))
                                .on_hover_text(if stream { "Stream from the source" } else { "This file is download-only" })
                                .clicked()
                            {
                                panel.want_open = Some(r.url.clone());
                            }
                            ui.label(format!("{}  ·  {}  ·  {:.2} GB  ·  {}", r.slide, r.stain, r.size as f64 / 1e9, r.dataset));
                        });
                    }
                },
            );
        });
    if !open {
        panel.open = false;
    }
}
