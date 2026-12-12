//! The open project: its store, a cached copy of what the browser shows,
//! the slide open from it, and background reading of new slides'
//! thumbnails and file details.

// The browser build has no local projects yet; the helpers wait for it.
#![cfg_attr(target_arch = "wasm32", allow(dead_code))]

use std::collections::HashMap;
use std::sync::Arc;

use patina_core::project::{
    Dataset, DisplaySettings, KeyValue, ProjectId, ProjectInfo, ProjectStore, SOURCE_READER, Slide,
    SlideId, SlideQuery, SlideUpdate, Tag,
};
use patina_core::{ChannelDisplay, Channels, SyntheticSource, TileSource};

use crate::loader::{Job, block_on};
use crate::overview;

/// Slide URIs for the generated demo slides, so a project (and the tests)
/// can hold them like any other slide.
pub const DEMO_URI: &str = "patina:demo";
pub const DEMO_MULTIPLEX_URI: &str = "patina:demo-multiplex";

/// Longest edge of a stored thumbnail, in pixels.
pub const THUMB_PX: u32 = 256;

/// Slides read per background job, so thumbnails appear as they are made.
const SCAN_BATCH: usize = 6;

/// Open a slide by URI: a demo slide, a server URL or a local file.
pub fn open_uri(uri: &str) -> Result<Arc<dyn TileSource>, String> {
    match uri {
        DEMO_URI => return Ok(Arc::new(SyntheticSource::demo())),
        DEMO_MULTIPLEX_URI => return Ok(Arc::new(SyntheticSource::demo_multiplex())),
        _ => {}
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let r = if patina_remote::is_url(uri) {
            patina_remote::open(uri)
        } else {
            patina_slide::open(uri)
        };
        r.map_err(|e| e.to_string())
    }
    #[cfg(target_arch = "wasm32")]
    {
        Err(format!("Opening {uri} is not available in the browser yet"))
    }
}

/// Records who makes the next changes in a store.
pub type ActorSetter = Box<dyn Fn(&str) + Send + Sync>;

/// Opens a project's slides; server projects need the sign-in token.
pub type Opener = Arc<dyn Fn(&str) -> Result<Arc<dyn TileSource>, String> + Send + Sync>;

type ScanJob = Job<Vec<(SlideId, Result<Option<Vec<u8>>, String>)>>;

/// The slide from the project that is open in the viewer, and what of it
/// has been saved.
pub struct OpenEntry {
    pub slide: SlideId,
    /// The annotation revision last loaded or saved.
    pub revision: u64,
    /// `Annotations::generation` when last saved.
    pub saved_generation: u64,
    /// `Detections::generation` when last saved.
    pub saved_detections: u64,
    pub saved_display: Option<DisplaySettings>,
    /// When unsaved changes were first seen (egui time), for the autosave
    /// delay.
    pub dirty_since: Option<f64>,
}

/// View options and drafts of the browser's text fields.
pub struct BrowserUi {
    pub list: bool,
    pub thumb_size: f32,
    /// Last clicked slide, for shift-click ranges.
    pub anchor: Option<SlideId>,
    pub new_dataset: String,
    pub new_tag: String,
    pub new_key: String,
    pub new_value: String,
    /// Dataset being renamed, and the draft name.
    pub renaming: Option<(String, String)>,
    /// The slide whose fields the drafts below hold.
    pub draft_for: Option<SlideId>,
    pub name: String,
    pub description: String,
    pub pixel_size: String,
    pub channel_names: String,
    /// Add-slides dialog: files chosen, target dataset, tags.
    pub add_dialog: Option<AddDialog>,
    /// CSV import preview: path, chosen column, and the dry-run plan.
    pub csv_dialog: Option<CsvDialog>,
    /// Relink dialog: from and to prefixes.
    pub relink_dialog: Option<(String, String)>,
    /// Slides waiting for "Remove from project" to be confirmed.
    pub confirm_remove: Option<Vec<SlideId>>,
    /// Picking slides from a server's slide folders.
    pub server_files: Option<ServerFiles>,
}

/// The server file picker: the folder shown, its entries, and the files
/// ticked so far.
#[derive(Default)]
pub struct ServerFiles {
    /// `None` is the list of slide folders.
    pub dir: Option<String>,
    /// Folders visited before this one, for "Up".
    pub back: Vec<Option<String>>,
    pub entries: Vec<FileEntryUi>,
    pub chosen: Vec<String>,
    pub error: Option<String>,
}

#[derive(Clone)]
pub struct FileEntryUi {
    pub name: String,
    pub path: String,
    pub dir: bool,
}

impl Default for BrowserUi {
    fn default() -> Self {
        Self {
            list: false,
            thumb_size: 140.0,
            anchor: None,
            new_dataset: String::new(),
            new_tag: String::new(),
            new_key: String::new(),
            new_value: String::new(),
            renaming: None,
            draft_for: None,
            name: String::new(),
            description: String::new(),
            pixel_size: String::new(),
            channel_names: String::new(),
            add_dialog: None,
            csv_dialog: None,
            relink_dialog: None,
            confirm_remove: None,
            server_files: None,
        }
    }
}

pub struct AddDialog {
    pub paths: Vec<String>,
    /// Dataset id, or empty for none.
    pub dataset: String,
    pub new_dataset: String,
    pub tags: String,
}

pub struct CsvDialog {
    pub path: String,
    pub column: Option<String>,
    pub headers: Vec<String>,
    pub plan: Result<serde_json::Value, String>,
    /// The column changed; run the preview again.
    pub refresh: bool,
}

/// An open project.
pub struct Session {
    pub store: Arc<dyn ProjectStore>,
    pub id: ProjectId,
    /// The project file.
    pub path: Option<String>,
    /// Records who makes the next changes (`created_by`).
    set_actor: Option<ActorSetter>,
    pub info: ProjectInfo,
    pub slides: Vec<Slide>,
    pub datasets: Vec<Dataset>,
    pub tags: Vec<Tag>,
    /// Indices into `slides` that pass `query`, in its order.
    pub visible: Vec<usize>,
    pub query: SlideQuery,
    pub selection: Vec<SlideId>,
    /// Show the browser instead of the slide.
    pub browser: bool,
    pub open: Option<OpenEntry>,
    pub ui: BrowserUi,
    pub display_clipboard: Option<DisplaySettings>,
    thumbs: HashMap<SlideId, egui::TextureHandle>,
    /// Slides that could not be read, with the reason.
    pub unreadable: HashMap<SlideId, String>,
    scan: Option<ScanJob>,
    /// Thumbnails made here but not stored, for users who may not change
    /// the project (a read-only server project).
    local_thumbs: HashMap<SlideId, Vec<u8>>,
    /// Data changed in the store; reload before the next frame.
    pub dirty: bool,
    pub last_error: Option<String>,
    /// The hidden project that keeps slides opened without a project: no
    /// browser, and project commands do not see it.
    pub scratch: bool,
    /// What the user may do here. Local projects allow everything.
    pub access: patina_core::Access,
    /// Where the project lives: "This computer" or a server's name.
    pub source: String,
    /// The server's URL, for server projects.
    pub server_url: Option<String>,
    /// Opens slides; `None` uses [`open_uri`].
    pub opener: Option<Opener>,
}

impl Session {
    pub fn new(
        store: Arc<dyn ProjectStore>,
        id: ProjectId,
        path: Option<String>,
        set_actor: Option<ActorSetter>,
    ) -> Result<Self, String> {
        let info = block_on(store.list_projects())
            .map_err(|e| e.to_string())?
            .into_iter()
            .find(|p| p.id == id)
            .ok_or("the project is not in its store")?;
        let mut s = Self {
            store,
            id,
            path,
            set_actor,
            info,
            slides: Vec::new(),
            datasets: Vec::new(),
            tags: Vec::new(),
            visible: Vec::new(),
            query: SlideQuery::default(),
            selection: Vec::new(),
            browser: true,
            open: None,
            ui: BrowserUi::default(),
            display_clipboard: None,
            thumbs: HashMap::new(),
            unreadable: HashMap::new(),
            scan: None,
            local_thumbs: HashMap::new(),
            dirty: true,
            last_error: None,
            scratch: false,
            access: patina_core::Access::local(""),
            source: "This computer".into(),
            server_url: None,
            opener: None,
        };
        s.refresh();
        Ok(s)
    }

    pub fn set_actor(&self, actor: &str) {
        if let Some(f) = &self.set_actor {
            f(actor);
        }
    }

    /// Reload slides, datasets and tags from the store.
    pub fn refresh(&mut self) {
        self.dirty = false;
        let r = (|| -> patina_core::Result<()> {
            if let Some(p) = block_on(self.store.list_projects())?
                .into_iter()
                .find(|p| p.id == self.id)
            {
                self.info = p;
            }
            self.slides = block_on(self.store.query_slides(&self.id, &SlideQuery::default()))?;
            self.datasets = block_on(self.store.list_datasets(&self.id))?;
            self.tags = block_on(self.store.list_tags(&self.id))?;
            self.access = block_on(self.store.access(&self.id))?;
            Ok(())
        })();
        if let Err(e) = r {
            self.last_error = Some(e.to_string());
        }
        // Drop thumbnails of slides that went or lost theirs.
        let keep: std::collections::HashSet<&str> = self
            .slides
            .iter()
            .filter(|s| s.has_thumbnail)
            .map(|s| s.id.as_str())
            .collect();
        self.thumbs.retain(|k, _| keep.contains(k.as_str()));
        let ids: std::collections::HashSet<&str> =
            self.slides.iter().map(|s| s.id.as_str()).collect();
        self.selection.retain(|s| ids.contains(s.as_str()));
        // A deleted dataset or tag can't stay the tree node.
        let scope_ok = match &self.query.filter.scope {
            patina_core::Scope::Dataset(d) => self.datasets.iter().any(|x| &x.id == d),
            patina_core::Scope::Tag(t) => self.tags.iter().any(|x| x.name.eq_ignore_ascii_case(t)),
            _ => true,
        };
        if !scope_ok {
            self.query.filter.scope = patina_core::Scope::All;
        }
        self.apply_query();
    }

    /// Recompute which slides the browser shows.
    pub fn apply_query(&mut self) {
        let order: Vec<SlideId> = self
            .query
            .apply(self.slides.clone())
            .into_iter()
            .map(|s| s.id)
            .collect();
        let pos: HashMap<&str, usize> = self
            .slides
            .iter()
            .enumerate()
            .map(|(i, s)| (s.id.as_str(), i))
            .collect();
        self.visible = order
            .iter()
            .filter_map(|id| pos.get(id.as_str()).copied())
            .collect();
    }

    /// Open one of the project's slides by its URI.
    pub fn open_slide(&self, uri: &str) -> Result<Arc<dyn TileSource>, String> {
        match &self.opener {
            Some(f) => f(uri),
            None => open_uri(uri),
        }
    }

    /// True for a project on a server.
    pub fn is_remote(&self) -> bool {
        self.server_url.is_some()
    }

    /// `Ok`, or why the user may not do `action` here.
    pub fn check(&self, action: patina_core::Action) -> Result<(), String> {
        self.access.check(action)
    }

    pub fn slide(&self, id: &str) -> Option<&Slide> {
        self.slides.iter().find(|s| s.id == id)
    }

    /// Every distinct metadata key, for filter and sort menus.
    pub fn keys(&self) -> Vec<String> {
        let mut keys: Vec<String> = Vec::new();
        for s in &self.slides {
            for kv in &s.metadata {
                if !keys.iter().any(|k| k.eq_ignore_ascii_case(&kv.key)) {
                    keys.push(kv.key.clone());
                }
            }
        }
        keys.sort_by_key(|k| k.to_lowercase());
        keys
    }

    pub fn unsorted_count(&self) -> usize {
        self.slides.iter().filter(|s| s.datasets.is_empty()).count()
    }

    /// The texture of a slide's thumbnail, loading it from the store the
    /// first time. `budget` limits loads per frame.
    pub fn thumbnail(
        &mut self,
        ctx: &egui::Context,
        slide: &Slide,
        budget: &mut usize,
    ) -> Option<egui::TextureHandle> {
        if let Some(t) = self.thumbs.get(&slide.id) {
            return Some(t.clone());
        }
        let local = self.local_thumbs.get(&slide.id);
        if !(slide.has_thumbnail || local.is_some()) || *budget == 0 {
            return None;
        }
        *budget -= 1;
        let png = match local {
            Some(png) => png.clone(),
            None => block_on(self.store.thumbnail(&self.id, &slide.id)).ok()??,
        };
        let img = image::load_from_memory(&png).ok()?.to_rgba8();
        let (w, h) = img.dimensions();
        let ci = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &img);
        let t = ctx.load_texture(
            format!("thumb-{}", slide.id),
            ci,
            egui::TextureOptions::LINEAR,
        );
        self.thumbs.insert(slide.id.clone(), t.clone());
        Some(t)
    }

    /// True while slides are being read in the background.
    pub fn busy(&self) -> bool {
        self.scan.is_some()
    }

    /// Collect a finished background batch and start the next one.
    pub fn poll(&mut self, ctx: &egui::Context) {
        if let Some(done) = self.scan.as_mut().and_then(Job::take) {
            self.scan = None;
            for (id, r) in done {
                match r {
                    Err(e) => {
                        self.unreadable.insert(id, e);
                    }
                    Ok(Some(png)) => {
                        self.local_thumbs.insert(id, png);
                    }
                    Ok(None) => {}
                }
            }
            self.dirty = true;
        }
        if self.dirty {
            self.refresh();
        }
        // Reading new slides records their details and a thumbnail, which
        // changes the project; where that is not allowed, the thumbnail is
        // made and kept here only.
        let store_results = self.access.allows(patina_core::Action::Organise);
        if self.scan.is_none() {
            let todo: Vec<(SlideId, String)> = self
                .slides
                .iter()
                .filter(|s| {
                    !s.has_thumbnail
                        && !self.unreadable.contains_key(&s.id)
                        && !self.local_thumbs.contains_key(&s.id)
                })
                .take(SCAN_BATCH)
                .map(|s| (s.id.clone(), s.uri.clone()))
                .collect();
            if !todo.is_empty() {
                let store = self.store.clone();
                let project = self.id.clone();
                let opener = self.opener.clone();
                self.scan = Some(Job::spawn(ctx, move || {
                    todo.into_iter()
                        .map(|(id, uri)| {
                            let source = match &opener {
                                Some(f) => f(&uri),
                                None => open_uri(&uri),
                            };
                            let r = source.and_then(|src| {
                                if store_results {
                                    scan_slide(store.as_ref(), &project, &id, &uri, src)
                                        .map(|()| None)
                                } else {
                                    thumbnail_png(src.as_ref()).map(Some)
                                }
                            });
                            (id, r)
                        })
                        .collect()
                }));
            }
        }
    }
}

/// Open a slide file, record what the reader says about it (pixel size,
/// channel names, size) and store a thumbnail.
fn scan_slide(
    store: &dyn ProjectStore,
    project: &ProjectId,
    id: &SlideId,
    uri: &str,
    source: Arc<dyn TileSource>,
) -> Result<(), String> {
    let info = source.info();
    let existing = block_on(store.get_slide(project, id)).map_err(|e| e.to_string())?;
    let names: Vec<String> = match &info.channels {
        Channels::Rgb => Vec::new(),
        Channels::Multi { channels, .. } => channels.iter().map(|c| c.name.clone()).collect(),
    };
    let reader = match uri {
        DEMO_URI | DEMO_MULTIPLEX_URI => "synthetic".to_owned(),
        _ => info.vendor.clone().unwrap_or_else(|| "unknown".into()),
    };
    block_on(store.update_slide(
        project,
        id,
        SlideUpdate {
            file_pixel_size: info.microns_per_pixel.map(|m| [m, m]),
            channel_names:
                (existing.channel_names.is_empty() && !names.is_empty()).then_some(names),
            reader: Some(reader),
            ..Default::default()
        },
    ))
    .map_err(|e| e.to_string())?;
    let mut pairs = vec![
        ("Width".to_owned(), info.width().to_string()),
        ("Height".to_owned(), info.height().to_string()),
        ("Levels".to_owned(), info.levels.len().to_string()),
    ];
    if let Some(v) = &info.vendor {
        pairs.push(("Vendor".into(), v.clone()));
    }
    if let Some(m) = info.microns_per_pixel {
        pairs.push(("Microns per pixel".into(), format!("{m:.4}")));
    }
    // RGB slides say so, rather than leave the column blank.
    pairs.push((
        "Channels".into(),
        match &info.channels {
            Channels::Multi { channels, .. } => channels.len().to_string(),
            Channels::Rgb => "RGB".into(),
        },
    ));
    block_on(store.set_metadata(project, std::slice::from_ref(id), SOURCE_READER, &pairs))
        .map_err(|e| e.to_string())?;
    let png = thumbnail_png(source.as_ref())?;
    block_on(store.set_thumbnail(project, id, &png)).map_err(|e| e.to_string())
}

/// A slide's thumbnail as PNG.
fn thumbnail_png(source: &dyn TileSource) -> Result<Vec<u8>, String> {
    let info = source.info();
    let mut displays = ChannelDisplay::defaults(&info.channels);
    // Multichannel thumbnails use Auto ranges, as the viewer does on open.
    if let Channels::Multi { pixel_type, .. } = &info.channels
        && let Ok(stats) = block_on(patina_core::channel_stats(source))
    {
        for (c, st) in displays.iter_mut().zip(&stats) {
            c.apply_preset(patina_core::RangePreset::Auto, *pixel_type, Some(st));
        }
    }
    let d = overview::build_overview(source, &displays)?;
    let d = overview::shrink(d, THUMB_PX);
    let mut png = Vec::new();
    image::RgbaImage::from_raw(d.width, d.height, d.pixels().to_vec())
        .ok_or("bad thumbnail buffer")?
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .map_err(|e| e.to_string())?;
    Ok(png)
}

/// A slide as compact JSON for commands and agents.
pub fn slide_json(s: &Slide) -> serde_json::Value {
    let kv: Vec<serde_json::Value> = s
        .metadata
        .iter()
        .map(|KeyValue { key, value, source }| {
            serde_json::json!({ "key": key, "value": value, "source": source })
        })
        .collect();
    serde_json::json!({
        "id": s.id,
        "name": s.name,
        "description": s.description,
        "uri": s.uri,
        "reader": s.reader,
        "series": s.series,
        "pixel_size": s.pixel_size,
        "pixel_size_overridden": s.pixel_size_overridden,
        "channel_names": s.channel_names,
        "datasets": s.datasets,
        "tags": s.tags,
        "metadata": kv,
        "annotation_counts": s.annotation_counts,
        "created_by": s.details.created_by,
        "created_at": s.details.created_at,
        "updated_at": s.details.updated_at,
    })
}

/// Patina's settings folder for this user: `PATINA_CONFIG_DIR`, or the
/// platform's usual place. The recent-projects list and the scratch project
/// live here.
#[cfg(not(target_arch = "wasm32"))]
pub fn default_config_dir() -> Option<std::path::PathBuf> {
    use std::path::PathBuf;
    if let Some(d) = std::env::var_os("PATINA_CONFIG_DIR") {
        return Some(PathBuf::from(d));
    }
    if cfg!(windows) {
        std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join("Patina"))
    } else if cfg!(target_os = "macos") {
        std::env::var_os("HOME")
            .map(|h| PathBuf::from(h).join("Library/Application Support/Patina"))
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
            .map(|c| c.join("patina"))
    }
}

#[cfg(target_arch = "wasm32")]
pub fn default_config_dir() -> Option<std::path::PathBuf> {
    None
}

/// Most projects kept in the recent list.
const RECENT_LIMIT: usize = 10;

/// Recently opened project files in `dir`'s list, newest first.
pub fn recent_projects(dir: &std::path::Path) -> Vec<String> {
    read_list(dir, "recent-projects.json")
}

/// Put `path` at the top of the recent projects in `dir`, remember its
/// project name for the start screen, and return the new list.
pub fn remember_project(dir: &std::path::Path, path: &str, name: &str) -> Vec<String> {
    let path = std::fs::canonicalize(path)
        .map_or_else(|_| path.to_owned(), |p| p.to_string_lossy().into_owned());
    let mut names = recent_project_names(dir);
    names.insert(path.clone(), name.to_owned());
    let list = push_front(dir, "recent-projects.json", path);
    names.retain(|k, _| list.contains(k));
    write_json(dir, "recent-project-names.json", &names);
    list
}

/// Project names by path, as last seen, so the start screen can show
/// "Lung study" rather than the file name.
pub fn recent_project_names(dir: &std::path::Path) -> std::collections::BTreeMap<String, String> {
    std::fs::read_to_string(dir.join("recent-project-names.json"))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

/// Slide files recently opened outside a project, newest first.
pub fn recent_slides(dir: &std::path::Path) -> Vec<String> {
    read_list(dir, "recent-slides.json")
}

/// Put a slide file at the top of the recent slides and return the list.
pub fn remember_slide(dir: &std::path::Path, path: &str) -> Vec<String> {
    let path = std::fs::canonicalize(path)
        .map_or_else(|_| path.to_owned(), |p| p.to_string_lossy().into_owned());
    push_front(dir, "recent-slides.json", path)
}

fn read_list(dir: &std::path::Path, file: &str) -> Vec<String> {
    std::fs::read_to_string(dir.join(file))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn push_front(dir: &std::path::Path, file: &str, item: String) -> Vec<String> {
    let mut list = read_list(dir, file);
    list.retain(|p| *p != item);
    list.insert(0, item);
    list.truncate(RECENT_LIMIT);
    write_json(dir, file, &list);
    list
}

fn write_json(dir: &std::path::Path, file: &str, value: &impl serde::Serialize) {
    let _ = std::fs::create_dir_all(dir);
    let _ = std::fs::write(
        dir.join(file),
        serde_json::to_string_pretty(value).unwrap_or_default(),
    );
}

/// The file that keeps slides opened without a project.
pub fn scratch_path(dir: &std::path::Path) -> std::path::PathBuf {
    dir.join("scratch.patina")
}

/// True for a slide on this computer, as opposed to a URL or a demo slide.
pub fn is_local_file(target: &str) -> bool {
    !target.starts_with("patina:")
        && !target.contains("://")
        && std::path::Path::new(target).exists()
}

/// Open or create a local project file.
#[cfg(not(target_arch = "wasm32"))]
pub fn open_local(path: &str, create: Option<&str>, user: &str) -> Result<Session, String> {
    let store = match create {
        Some(name) => patina_project::LocalStore::create(path, name, user),
        None => patina_project::LocalStore::open(path, user),
    }
    .map_err(|e| e.to_string())?;
    let store = Arc::new(store);
    let id = store.id().to_owned();
    let s2 = store.clone();
    Session::new(
        store,
        id,
        Some(path.to_owned()),
        Some(Box::new(move |a: &str| s2.set_actor(a))),
    )
}

/// Open a project on a signed-in server.
#[cfg(not(target_arch = "wasm32"))]
pub fn open_server(server: &crate::servers::ServerEntry, project: &str) -> Result<Session, String> {
    let store = server
        .store
        .clone()
        .ok_or_else(|| format!("not signed in to {}", server.label()))?;
    let opener_store = store.clone();
    let opener: Opener = Arc::new(move |uri: &str| {
        if patina_remote::is_url(uri) {
            opener_store.open_slide(uri).map_err(|e| e.to_string())
        } else {
            open_uri(uri)
        }
    });
    let mut s = Session::new(store, project.to_owned(), None, None)?;
    s.source = server.label();
    s.server_url = Some(server.url.clone());
    s.opener = Some(opener);
    Ok(s)
}

#[cfg(target_arch = "wasm32")]
pub fn open_local(_path: &str, _create: Option<&str>, _user: &str) -> Result<Session, String> {
    Err("local projects are not available in the browser".into())
}

/// Files under `paths` that look like slides: files with a slide
/// extension, and `.zarr` folders (not looked inside).
#[cfg(not(target_arch = "wasm32"))]
pub fn expand_slide_paths(paths: &[String]) -> Vec<String> {
    use std::path::Path;
    let exts = patina_slide::supported_extensions();
    let is_slide = |p: &Path| {
        p.extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| exts.contains(&e.to_lowercase().as_str()))
    };
    fn walk(dir: &Path, out: &mut Vec<String>, is_slide: &dyn Fn(&Path) -> bool, depth: u32) {
        let Ok(rd) = std::fs::read_dir(dir) else {
            return;
        };
        let mut entries: Vec<_> = rd.filter_map(Result::ok).map(|e| e.path()).collect();
        entries.sort();
        for p in entries {
            let zarr = p
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("zarr"));
            if p.is_dir() && !zarr {
                if depth < 8 {
                    walk(&p, out, is_slide, depth + 1);
                }
            } else if is_slide(&p) {
                out.push(p.to_string_lossy().into_owned());
            }
        }
    }
    let mut out = Vec::new();
    for p in paths {
        let path = Path::new(p);
        let zarr = path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("zarr"));
        if path.is_dir() && !zarr {
            walk(path, &mut out, &is_slide, 0);
        } else {
            out.push(p.clone());
        }
    }
    out
}

#[cfg(target_arch = "wasm32")]
pub fn expand_slide_paths(paths: &[String]) -> Vec<String> {
    paths.to_vec()
}
