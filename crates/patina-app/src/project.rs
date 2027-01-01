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
/// The demo slide rotated and shifted by a known amount, for trying
/// registration and synced panes.
pub const DEMO_MOVED_URI: &str = "patina:demo-moved";

/// The id that opens the whole slide library as a project.
#[cfg(not(target_arch = "wasm32"))]
pub use patina_project::LIBRARY_ID;
#[cfg(target_arch = "wasm32")]
pub const LIBRARY_ID: &str = "library";

/// Longest edge of a stored thumbnail, in pixels.
pub const THUMB_PX: u32 = 256;

/// How many streamed slides are read for their thumbnails at the same time:
/// fast enough to fill the screen quickly, gentle on S3, GCS and archives.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
const STREAM_CONCURRENCY: usize = 4;
/// How many local or synthetic slides are read for their thumbnails at once.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
const LOCAL_CONCURRENCY: usize = 1;
/// Up to this many changed slides are read again one by one; past it the
/// whole project is.
const ONE_BY_ONE: usize = 50;

/// Open a slide by URI: a demo slide, a server URL or a local file.
pub fn open_uri(uri: &str) -> Result<Arc<dyn TileSource>, String> {
    match uri {
        DEMO_URI => return Ok(Arc::new(SyntheticSource::demo())),
        DEMO_MULTIPLEX_URI => return Ok(Arc::new(SyntheticSource::demo_multiplex())),
        DEMO_MOVED_URI => return Ok(Arc::new(SyntheticSource::demo_moved())),
        _ => {}
    }
    if let Some(s) = SyntheticSource::from_uri(uri) {
        return Ok(Arc::new(s));
    }
    // Object storage first: an https:// URL on S3 or GCS is a slide to
    // stream, not a Patina server.
    if is_stream_url(uri) {
        #[cfg(not(target_arch = "wasm32"))]
        return patina_slide::open_url(uri).map_err(|e| e.to_string());
    }
    if patina_remote::is_url(uri) {
        return patina_remote::open(uri).map_err(|e| e.to_string());
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        patina_slide::open(uri).map_err(|e| e.to_string())
    }
    #[cfg(target_arch = "wasm32")]
    {
        Err(format!(
            "The browser opens slides from its Patina server only, not {uri}"
        ))
    }
}

/// Records who makes the next changes in a store.
pub type ActorSetter = Box<dyn Fn(&str) + Send + Sync>;

/// Writes the open project to a project file at the path given.
pub type Exporter = Arc<dyn Fn(&str) -> Result<serde_json::Value, String> + Send + Sync>;

/// Opens a project's slides; server projects need the sign-in token.
pub type Opener = Arc<dyn Fn(&str) -> Result<Arc<dyn TileSource>, String> + Send + Sync>;

/// One slide's result (a thumbnail kept here only, or an error), and what
/// its PHI check did, if it had one.
type ScanJob = Job<(SlideId, Result<Option<Vec<u8>>, String>, Option<Checked>)>;

/// A PHI check that ran in the background.
#[derive(Default)]
struct Checked {
    /// It changed the slide's stored annotations.
    annotations: bool,
    failed: bool,
}

/// One background thumbnail scan in flight.
struct ScanSlot {
    slide: SlideId,
    stream: bool,
    job: ScanJob,
}

/// The slide from the project that is open in the viewer, and what of it
/// has been saved.
pub struct OpenEntry {
    pub slide: SlideId,
    /// The annotation revision last loaded or saved.
    pub revision: u64,
    /// `Annotations::edits` when last saved.
    pub saved_generation: u64,
    /// The features as last loaded or saved here, in this app's own GeoJSON
    /// form: the base for merging with a save made elsewhere.
    pub saved_features: Vec<serde_json::Value>,
    /// `Detections::generation` when last saved.
    pub saved_detections: u64,
    pub saved_display: Option<DisplaySettings>,
    /// When unsaved changes were first seen (egui time), for the autosave
    /// delay.
    pub dirty_since: Option<f64>,
    /// The server could not be reached: changes wait here and the next
    /// try is at this time (egui time).
    pub retry_at: Option<f64>,
    /// `Annotations::generation` when the server last refused them: tried
    /// again after the next change, not every frame.
    pub refused_generation: Option<u64>,
    /// Fingerprint of the detections as last loaded or saved here, to tell
    /// this window's own saves from a run saved elsewhere.
    pub detections_fingerprint: Option<String>,
    /// Detections were saved elsewhere while this window had its own
    /// unsaved run; saving ours replaces them (the newest run wins) and
    /// says so.
    pub detections_replaced: bool,
    /// The window has been among those on this slide since it was opened
    /// ([`crate::here`]).
    pub was_here: bool,
}

/// View options and drafts of the browser's text fields.
pub struct BrowserUi {
    /// The project tab shown.
    pub tab: crate::project_tabs::Tab,
    /// The patient tabs, and the filter that also narrows the Slides tab.
    pub patients: crate::patients_ui::PatientsUi,
    pub list: bool,
    pub thumb_size: f32,
    /// Last clicked slide, for shift-click ranges.
    pub anchor: Option<SlideId>,
    /// The name typed for a new project or dataset, while there is a field
    /// for it.
    pub new_dataset: Option<String>,
    pub new_tag: String,
    pub new_key: String,
    pub new_value: String,
    /// Dataset being renamed, and the draft name.
    pub renaming: Option<(String, String)>,
    /// The slide whose fields the drafts below hold.
    pub draft_for: Option<SlideId>,
    /// Whether the slide's file had been read when they were filled.
    pub draft_read: bool,
    pub name: String,
    pub description: String,
    pub pixel_size: String,
    pub channel_names: String,
    /// Add-slides dialog: files chosen, target dataset, tags.
    pub add_dialog: Option<AddDialog>,
    /// CSV import preview: path, chosen column, and the dry-run plan.
    pub csv_dialog: Option<CsvDialog>,
    #[cfg(not(target_arch = "wasm32"))]
    pub clinical_dialog: Option<crate::clinical_ui::ClinicalDialog>,
    #[cfg(not(target_arch = "wasm32"))]
    pub cell_count: Option<crate::slide_cells_ui::CellCount>,
    /// Relink dialog: from and to prefixes.
    pub relink_dialog: Option<(String, String)>,
    /// Slides waiting for "Remove from project" to be confirmed.
    pub confirm_remove: Option<Vec<SlideId>>,
    /// A tag or dataset waiting for its delete to be confirmed.
    pub confirm_delete: Option<ConfirmDelete>,
    /// The trash, while its window is open.
    pub trash: Option<Result<Vec<TrashRow>, String>>,
    /// Picking slides from a server's slide folders.
    pub server_files: Option<ServerFiles>,
}

/// Something in the trash, as its window lists it.
#[derive(Clone)]
pub struct TrashRow {
    pub id: String,
    /// "Slide", "Dataset"…
    pub kind: &'static str,
    pub name: String,
    /// "2026-12-24 by me".
    pub when: String,
}

/// What the delete dialog asks about.
#[derive(Clone)]
pub enum ConfirmDelete {
    /// By name, with how many slides carry it.
    Tag { name: String, slides: usize },
    /// A dataset, or a project in the library.
    Dataset {
        id: String,
        name: String,
        slides: usize,
    },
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
            tab: Default::default(),
            patients: Default::default(),
            list: false,
            thumb_size: 140.0,
            anchor: None,
            new_dataset: None,
            new_tag: String::new(),
            new_key: String::new(),
            new_value: String::new(),
            renaming: None,
            draft_for: None,
            draft_read: false,
            name: String::new(),
            description: String::new(),
            pixel_size: String::new(),
            channel_names: String::new(),
            add_dialog: None,
            csv_dialog: None,
            #[cfg(not(target_arch = "wasm32"))]
            clinical_dialog: None,
            #[cfg(not(target_arch = "wasm32"))]
            cell_count: None,
            relink_dialog: None,
            confirm_delete: None,
            confirm_remove: None,
            trash: None,
            server_files: None,
        }
    }
}

pub struct AddDialog {
    pub paths: Vec<String>,
    /// How many files of scans were in the folder, and stay out.
    pub scan_files: usize,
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
    /// Check new local slides for PHI as they are read. Off only for a
    /// guided demo about something else.
    pub check_phi: bool,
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
    /// The slides' names as they fit under their pictures; made when first
    /// drawn after the slides were read.
    short_names: Option<crate::short_names::ShortNames>,
    /// Show the browser instead of the slide.
    pub browser: bool,
    pub open: Option<OpenEntry>,
    pub ui: BrowserUi,
    pub display_clipboard: Option<DisplaySettings>,
    /// Who else is on a server's project, and whether it is read
    /// independently.
    pub together: crate::together::Together,
    thumbs: HashMap<SlideId, egui::TextureHandle>,
    /// Slides that could not be read, with the reason.
    pub unreadable: HashMap<SlideId, String>,
    scanning: Vec<ScanSlot>,
    /// The slides nobody has checked for PHI. Empty for a server's project,
    /// which checks its own.
    pub unchecked: patina_core::work::Unchecked,
    /// Slides whose PHI check was asked for and isn't done.
    check_waiting: std::collections::HashSet<SlideId>,
    /// Slides whose PHI check failed since the project was opened: it is not
    /// tried again by itself.
    check_failed: std::collections::HashSet<SlideId>,
    /// PHI checks ended in the background: what counts them is read again.
    pub checks_ended: bool,
    /// Slides whose thumbnail was asked for on screen in `on_screen_frame`,
    /// in paint order, so they are read before off-screen slides.
    on_screen: Vec<SlideId>,
    on_screen_frame: u64,
    /// Thumbnails made here but not stored, for users who may not change
    /// the project (a read-only server project).
    local_thumbs: HashMap<SlideId, Vec<u8>>,
    /// Data changed in the store; reload before the next frame.
    pub dirty: bool,
    /// Slides whose own records changed in the store; read again before the
    /// next frame.
    pub stale: Vec<SlideId>,
    pub last_error: Option<String>,
    /// The whole slide library rather than one project: its projects show
    /// where a project's datasets do.
    pub library_view: bool,
    /// The project lives in the slide library (as opposed to a project file
    /// opened on its own, or a server).
    pub in_library: bool,
    /// Writes the project to a standalone project file.
    pub export: Option<Exporter>,
    /// What the user may do here. Local projects allow everything.
    pub access: patina_core::Access,
    /// Where the project lives: "This computer" or a server's name.
    pub source: String,
    /// The server's URL, for server projects.
    pub server_url: Option<String>,
    /// Opens slides; `None` uses [`open_uri`].
    pub opener: Option<Opener>,
    /// The server connection, for server projects: analysis can run there.
    pub server: Option<Arc<patina_remote::ServerStore>>,
    /// A reload of the project's lists under way (browser: never blocks).
    refreshing: Option<Job<patina_core::Result<Listing>>>,
    /// Thumbnails on their way from the store (browser: never blocks).
    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    thumb_loads: HashMap<SlideId, Job<Option<Vec<u8>>>>,
}

/// What [`Session::refresh`] reads from the store.
struct Listing {
    info: Option<ProjectInfo>,
    slides: Vec<Slide>,
    datasets: Vec<Dataset>,
    tags: Vec<Tag>,
    access: patina_core::Access,
}

/// Read the project's lists from the store.
async fn read_listing(store: Arc<dyn ProjectStore>, id: ProjectId) -> patina_core::Result<Listing> {
    // Every read is made before any error counts: in the browser, opening a
    // project then starts them all at once (`http::deferring`).
    let info = store.project_info(&id).await;
    let slides = store.query_slides(&id, &SlideQuery::default()).await;
    let datasets = store.list_datasets(&id).await;
    let tags = store.list_tags(&id).await;
    let access = store.access(&id).await;
    Ok(Listing {
        info: info?,
        slides: slides?,
        datasets: datasets?,
        tags: tags?,
        access: access?,
    })
}

/// What the browser calls things: a project's datasets, or the library's
/// projects.
#[derive(Clone, Copy)]
pub struct Words {
    /// "Dataset" or "Project".
    pub group: &'static str,
    /// "Datasets" or "Projects".
    pub groups: &'static str,
    /// "dataset" or "project".
    pub group_lc: &'static str,
    /// "Unsorted" or "Not in a project".
    pub ungrouped: &'static str,
    /// "project" or "library": what holds the slides.
    pub container: &'static str,
}

impl Session {
    /// Ask whether to take the slides picked in the list out of the project.
    /// Nothing where none are, or where this person may not.
    pub fn ask_to_remove_selected(&mut self) {
        if self.ui.tab == crate::project_tabs::Tab::Slides
            && !self.selection.is_empty()
            && self.check(patina_core::Action::Organise).is_ok()
        {
            self.ui.confirm_remove = Some(self.selection.clone());
        }
    }

    /// The browser's words for this session.
    pub fn words(&self) -> Words {
        if self.library_view {
            Words {
                group: "Project",
                groups: "Projects",
                group_lc: "project",
                ungrouped: "Not in a project",
                container: "library",
            }
        } else {
            Words {
                group: "Dataset",
                groups: "Datasets",
                group_lc: "dataset",
                ungrouped: "Unsorted",
                container: "project",
            }
        }
    }

    pub fn new(
        store: Arc<dyn ProjectStore>,
        id: ProjectId,
        path: Option<String>,
        set_actor: Option<ActorSetter>,
    ) -> Result<Self, String> {
        let info = block_on(store.project_info(&id))
            .map_err(|e| e.to_string())?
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
            short_names: None,
            browser: true,
            open: None,
            ui: BrowserUi::default(),
            display_clipboard: None,
            thumbs: HashMap::new(),
            unreadable: HashMap::new(),
            scanning: Vec::new(),
            unchecked: Default::default(),
            check_waiting: Default::default(),
            check_failed: Default::default(),
            checks_ended: false,
            on_screen: Vec::new(),
            on_screen_frame: 0,
            local_thumbs: HashMap::new(),
            dirty: true,
            stale: Vec::new(),
            last_error: None,
            check_phi: true,
            library_view: false,
            in_library: false,
            export: None,
            access: patina_core::Access::local(""),
            source: "This computer".into(),
            server_url: None,
            opener: None,
            server: None,
            refreshing: None,
            thumb_loads: HashMap::new(),
            together: Default::default(),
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
        let r = block_on(read_listing(self.store.clone(), self.id.clone()));
        self.apply_listing(r);
    }

    /// `name` cut to `max` points, still unlike the other slides' names.
    pub fn short_name(&mut self, name: &str, max: f32, width: impl Fn(&str) -> f32) -> String {
        let all = self.short_names.get_or_insert_with(|| {
            crate::short_names::ShortNames::new(self.slides.iter().map(|s| &*s.name))
        });
        all.fit(name, max, width)
    }

    /// Read the trash for its window, the newest first.
    pub fn read_trash(&mut self) {
        let kind = |k: &str| match k {
            "slide" => "Slide",
            "dataset" => "Dataset",
            "prediction" => "Prediction layer",
            "tag" => "Tag",
            "project" => "Project",
            "annotations" => "Annotations",
            _ => "Other",
        };
        let all = block_on(self.store.list_trash(&self.id)).map_err(|e| e.to_string());
        self.ui.trash = Some(all.map(|all| {
            all.into_iter()
                .rev()
                .map(|e| TrashRow {
                    kind: kind(&e.kind),
                    when: format!(
                        "{} by {}",
                        e.deleted_at.get(..10).unwrap_or(""),
                        e.deleted_by
                    ),
                    id: e.id,
                    name: e.name,
                })
                .collect()
        }));
    }

    /// Read some slides' records again: what a sign-off, a saved answer or
    /// saved annotations change. The whole project is read when that is
    /// less work, or when a slide is not listed yet or can't be read.
    pub fn refresh_slides(&mut self, ids: &[SlideId]) {
        if self.dirty || ids.len() > ONE_BY_ONE {
            return self.refresh();
        }
        // Every read is made before any error counts, as in `read_listing`.
        let read: Vec<_> = ids
            .iter()
            .map(|id| block_on(self.store.get_slide(&self.id, id)))
            .collect();
        let read: patina_core::Result<Vec<Slide>> = read.into_iter().collect();
        if !read.is_ok_and(|records| self.take_records(records)) {
            self.refresh();
        }
    }

    /// Put fresh records in place of the listed ones; false when one is not
    /// listed.
    fn take_records(&mut self, records: Vec<Slide>) -> bool {
        for r in records {
            let Some(s) = self.slides.iter_mut().find(|s| s.id == r.id) else {
                return false;
            };
            *s = r;
        }
        self.short_names = None;
        self.ui.patients.stale();
        self.count_unchecked();
        self.apply_query();
        true
    }

    /// Reload in the background; [`Session::poll`] takes the lists in.
    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    pub fn refresh_in_background(&mut self, ctx: &egui::Context) {
        self.dirty = false;
        let (store, id) = (self.store.clone(), self.id.clone());
        self.refreshing = Some(Job::spawn_async(ctx, move || read_listing(store, id)));
    }

    fn apply_listing(&mut self, r: patina_core::Result<Listing>) {
        match r {
            Ok(l) => {
                if let Some(p) = l.info {
                    self.info = p;
                }
                self.slides = l.slides;
                self.short_names = None;
                self.ui.patients.stale();
                self.datasets = l.datasets;
                self.tags = l.tags;
                self.access = l.access;
            }
            Err(e) => self.last_error = Some(e.to_string()),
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
        self.count_unchecked();
        self.apply_query();
    }

    /// Is it one of the slides that nobody has checked for PHI?
    pub fn is_unchecked(&self, slide: &str) -> bool {
        let u = &self.unchecked;
        u.files.iter().chain(&u.streamed).any(|s| s == slide)
    }

    #[cfg(target_arch = "wasm32")]
    fn count_unchecked(&mut self) {}

    #[cfg(not(target_arch = "wasm32"))]
    fn count_unchecked(&mut self) {
        if self.is_remote() {
            return;
        }
        self.unchecked = unchecked(self.store.as_ref(), &self.id, &self.info.name, &self.slides);
        self.check_waiting.clear();
        for s in &self.slides {
            if patina_core::work::check_waiting(s) {
                self.check_waiting.insert(s.id.clone());
                // Its file is gone: that is no check under way.
                if !crate::phi::is_local_file(&s.uri) {
                    self.check_failed.insert(s.id.clone());
                }
            }
        }
    }

    /// Will the slide, never checked for PHI, be checked by itself: because
    /// it is new, or because somebody asked?
    #[cfg(not(target_arch = "wasm32"))]
    fn check_comes(&self, s: &Slide) -> bool {
        self.check_phi
            && self.opener.is_none()
            && self.access.allows(patina_core::Action::Organise)
            && !self.check_failed.contains(&s.id)
            && (self.check_waiting.contains(&s.id)
                || !s.has_thumbnail && !self.unreadable.contains_key(&s.id))
    }

    /// Of the files nobody has checked for PHI, how many are being checked,
    /// and which wait for somebody to ask.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn checks_to_come(&self) -> (usize, Vec<SlideId>) {
        let files: std::collections::HashSet<&str> =
            self.unchecked.files.iter().map(String::as_str).collect();
        let (come, rest): (Vec<&Slide>, Vec<&Slide>) = self
            .slides
            .iter()
            .filter(|s| files.contains(s.id.as_str()))
            .partition(|s| self.check_comes(s));
        (come.len(), rest.into_iter().map(|s| s.id.clone()).collect())
    }

    /// Check these slides in the background: [`Session::poll`] does.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn check_in_background(&mut self, ids: &[SlideId]) -> Result<(), String> {
        if self.is_remote() {
            return Err("this project is on a server, which checks its own slides".into());
        }
        self.check(patina_core::Action::Organise)?;
        block_on(wait_for_check(self.store.as_ref(), &self.id, ids)).map_err(|e| e.to_string())?;
        for id in ids {
            self.check_failed.remove(id);
        }
        self.refresh_slides(ids);
        Ok(())
    }

    /// Recompute which slides the browser shows.
    pub fn apply_query(&mut self) {
        self.visible = self.query.order(&self.slides);
        let (patients, slides) = (&self.ui.patients, &self.slides);
        self.visible.retain(|i| patients.shows(&slides[*i].id));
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
                if !patina_core::project::is_internal_key(&kv.key)
                    && !keys.iter().any(|k| k.eq_ignore_ascii_case(&kv.key))
                {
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

    /// Remember a slide that was painted on screen in `frame`, so background
    /// thumbnail reading fetches slides in view before the rest of the project.
    fn note_on_screen(&mut self, frame: u64, slide: &Slide) {
        if self.on_screen_frame != frame {
            self.on_screen.clear();
            self.on_screen_frame = frame;
        }
        if !slide.has_thumbnail
            && !self.local_thumbs.contains_key(&slide.id)
            && !self.unreadable.contains_key(&slide.id)
            && !self.on_screen.contains(&slide.id)
        {
            self.on_screen.push(slide.id.clone());
        }
    }

    /// The texture of a slide's thumbnail, loading it from the store the
    /// first time. `budget` limits loads per frame.
    pub fn thumbnail(
        &mut self,
        ctx: &egui::Context,
        slide: &Slide,
        budget: &mut usize,
    ) -> Option<egui::TextureHandle> {
        self.note_on_screen(ctx.cumulative_frame_nr(), slide);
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
            #[cfg(not(target_arch = "wasm32"))]
            None => block_on(self.store.thumbnail(&self.id, &slide.id)).ok()??,
            // The browser asks in the background and shows it once here.
            #[cfg(target_arch = "wasm32")]
            None => {
                let job = self.thumb_loads.entry(slide.id.clone()).or_insert_with(|| {
                    let (store, id, sid) = (self.store.clone(), self.id.clone(), slide.id.clone());
                    Job::spawn_async(ctx, move || async move {
                        store.thumbnail(&id, &sid).await.ok().flatten()
                    })
                });
                let png = job.take()?;
                self.thumb_loads.remove(&slide.id);
                png?
            }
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
        !self.scanning.is_empty()
    }

    /// Collect finished background scans and fill free scan slots, reading
    /// slides on screen and in the current filter before the rest, and
    /// reading streamed slides a few at a time.
    /// Returns the slides whose stored annotations changed in the
    /// background (the PHI check's candidate boxes).
    pub fn poll(&mut self, ctx: &egui::Context) -> Vec<SlideId> {
        let mut annotated = Vec::new();
        let mut i = 0;
        while i < self.scanning.len() {
            if let Some((id, r, check)) = self.scanning[i].job.take() {
                self.scanning.swap_remove(i);
                if let Some(c) = check {
                    self.checks_ended = true;
                    if c.annotations {
                        annotated.push(id.clone());
                    }
                    if c.failed {
                        self.check_failed.insert(id.clone());
                    }
                }
                match r {
                    Err(e) => {
                        self.unreadable.insert(id, e);
                    }
                    Ok(Some(png)) => {
                        self.local_thumbs.insert(id, png);
                    }
                    // Stored: only this slide's record changed. It is read
                    // again now, as it may have changed since by other hands.
                    Ok(None) => self.stale.push(id),
                }
            } else {
                i += 1;
            }
        }
        if let Some(r) = self.refreshing.as_mut().and_then(Job::take) {
            self.refreshing = None;
            self.apply_listing(r);
        }
        let stale = std::mem::take(&mut self.stale);
        if !stale.is_empty() && !self.dirty {
            #[cfg(target_arch = "wasm32")]
            {
                self.dirty = true;
            }
            #[cfg(not(target_arch = "wasm32"))]
            self.refresh_slides(&stale);
        }
        if self.dirty {
            // The browser reloads without holding up the page; the lists
            // shown meanwhile are the ones from before.
            #[cfg(target_arch = "wasm32")]
            if self.refreshing.is_none() {
                self.refresh_in_background(ctx);
            }
            #[cfg(not(target_arch = "wasm32"))]
            self.refresh();
        }
        // Drop on-screen priority once a full frame has passed without painting
        // thumbnails (e.g. switched to Summary or closed the browser).
        if ctx.cumulative_frame_nr() > self.on_screen_frame.saturating_add(1) {
            self.on_screen.clear();
        }
        // In the browser every slide is the server's, which makes its own
        // thumbnails; reading tiles here would hold up the page.
        #[cfg(not(target_arch = "wasm32"))]
        {
            // Reading new slides records their details and a thumbnail, which
            // changes the project; where that is not allowed, the thumbnail is
            // made and kept here only.
            let store_results = self.access.allows(patina_core::Action::Organise);
            let running_total = self.scanning.len();
            let running_stream = self.scanning.iter().filter(|s| s.stream).count();
            let running_local = running_total - running_stream;
            let total_slots = STREAM_CONCURRENCY.saturating_sub(running_total);
            let stream_slots = STREAM_CONCURRENCY.saturating_sub(running_stream);
            let local_slots = LOCAL_CONCURRENCY.saturating_sub(running_local);
            if total_slots > 0 && (stream_slots > 0 || local_slots > 0) {
                let has_opener = self.opener.is_some();
                let check_phi = |s: &Slide| {
                    (self.check_waiting.contains(&s.id) || patina_phi::record::status(s).is_none())
                        && self.check_comes(s)
                        && crate::phi::is_local_file(&s.uri)
                };
                // Read already, and its PHI check is still to be done: the
                // app closed before it ended, or somebody asked for it.
                let only_check = |s: &Slide| {
                    s.has_thumbnail && self.check_waiting.contains(&s.id) && check_phi(s)
                };
                let todo: Vec<(SlideId, String, bool, bool, bool)> = pick_next_scans(
                    &self.slides,
                    &self.on_screen,
                    &self.visible,
                    |s| {
                        (s.has_thumbnail && !only_check(s))
                            || self.unreadable.contains_key(&s.id)
                            || self.local_thumbs.contains_key(&s.id)
                            || self.scanning.iter().any(|slot| slot.slide == s.id)
                    },
                    |s| is_streamed_slide(&s.uri, has_opener),
                    total_slots,
                    stream_slots,
                    local_slots,
                )
                .into_iter()
                .map(|s| {
                    (
                        s.id.clone(),
                        s.uri.clone(),
                        is_streamed_slide(&s.uri, has_opener),
                        check_phi(s),
                        s.has_thumbnail,
                    )
                })
                .collect();
                for (id, uri, stream, phi, read) in todo {
                    let store = self.store.clone();
                    let project = self.id.clone();
                    let opener = self.opener.clone();
                    let slide = id.clone();
                    let job = Job::spawn(ctx, move || {
                        // Said before the slide is read: closing the app
                        // from here on leaves the check waiting, not
                        // forgotten.
                        if phi && !read {
                            let one = std::slice::from_ref(&id);
                            if let Err(e) = block_on(wait_for_check(store.as_ref(), &project, one))
                            {
                                log::warn!("PHI check of a new slide: {e}");
                            }
                        }
                        let source = if read {
                            None
                        } else {
                            Some(match &opener {
                                Some(f) => f(&uri),
                                None => open_uri(&uri),
                            })
                        };
                        let r = source.map_or(Ok(None), |src| {
                            let src = src?;
                            if store_results {
                                scan_slide(store.as_ref(), &project, &id, &uri, src).map(|()| None)
                            } else {
                                thumbnail_png(src.as_ref()).map(Some)
                            }
                        });
                        let mut check = None;
                        if phi && r.is_ok() {
                            check = Some(
                                match crate::phi::check_and_record(
                                    store.as_ref(),
                                    &project,
                                    &id,
                                    &uri,
                                    true,
                                ) {
                                    Ok((_, done)) => Checked {
                                        annotations: done.annotations_changed,
                                        failed: false,
                                    },
                                    Err(e) => {
                                        log::warn!("PHI check of a slide failed: {e}");
                                        Checked {
                                            failed: true,
                                            ..Default::default()
                                        }
                                    }
                                },
                            );
                        }
                        (id, r, check)
                    });
                    self.scanning.push(ScanSlot { slide, stream, job });
                }
            }
        }
        annotated
    }
}

/// True for a slide whose thumbnail comes over the network (object storage,
/// public archive, or Patina server) and benefits from concurrent reads.
#[cfg(not(target_arch = "wasm32"))]
fn is_streamed_slide(uri: &str, has_opener: bool) -> bool {
    is_stream_url(uri) || has_opener || patina_remote::is_url(uri)
}

/// Pick the next slides to scan for thumbnails and file details.
///
/// Priority order:
/// 1. Slides whose thumbnails were asked for on screen (`on_screen`).
/// 2. Slides passing the active filter (`visible`), in display order.
/// 3. The remaining slides in the project, in project order.
///
/// Up to `stream_slots` streamed slides and `local_slots` non-streamed slides
/// are picked, capped at `total_slots` overall.
#[cfg(not(target_arch = "wasm32"))]
#[allow(clippy::too_many_arguments)]
fn pick_next_scans<'a>(
    slides: &'a [Slide],
    on_screen: &[SlideId],
    visible: &[usize],
    skip: impl Fn(&Slide) -> bool,
    is_stream: impl Fn(&Slide) -> bool,
    mut total_slots: usize,
    mut stream_slots: usize,
    mut local_slots: usize,
) -> Vec<&'a Slide> {
    if total_slots == 0 || (stream_slots == 0 && local_slots == 0) {
        return Vec::new();
    }
    let mut picked: Vec<&'a Slide> = Vec::new();
    let mut seen: std::collections::HashSet<&str> = std::collections::HashSet::new();
    let by_id: HashMap<&str, &'a Slide> = slides.iter().map(|s| (s.id.as_str(), s)).collect();
    let tier1 = on_screen
        .iter()
        .filter_map(|id| by_id.get(id.as_str()).copied());
    let tier2 = visible.iter().filter_map(|&i| slides.get(i));
    let tier3 = slides.iter();
    for s in tier1.chain(tier2).chain(tier3) {
        if total_slots == 0 || (stream_slots == 0 && local_slots == 0) {
            break;
        }
        if skip(s) || !seen.insert(s.id.as_str()) {
            continue;
        }
        if is_stream(s) {
            if stream_slots == 0 {
                continue;
            }
            stream_slots -= 1;
        } else {
            if local_slots == 0 {
                continue;
            }
            local_slots -= 1;
        }
        total_slots -= 1;
        picked.push(s);
    }
    picked
}

/// Note that these slides' PHI check is to be done.
#[cfg(not(target_arch = "wasm32"))]
async fn wait_for_check(
    store: &dyn ProjectStore,
    project: &ProjectId,
    ids: &[SlideId],
) -> patina_core::Result<()> {
    let now = patina_core::time::now_rfc3339().unwrap_or_else(|| "yes".into());
    store
        .set_metadata(
            project,
            ids,
            patina_core::project::SOURCE_PHI,
            &[(patina_core::project::KEY_PHI_WAITING.to_owned(), now)],
        )
        .await
}

/// The slides of a library project or project file that nobody has checked
/// for PHI.
#[cfg(not(target_arch = "wasm32"))]
fn unchecked(
    store: &dyn ProjectStore,
    project: &ProjectId,
    name: &str,
    slides: &[Slide],
) -> patina_core::work::Unchecked {
    patina_core::work::unchecked(project, name, slides, || {
        match block_on(store.phi_states(project)) {
            Ok(all) => all
                .into_iter()
                .filter(|s| s.phi == patina_core::setup::PUBLIC_SOURCE)
                .map(|s| s.slide)
                .collect(),
            Err(e) => {
                log::warn!("PHI states: {e}");
                Default::default()
            }
        }
    })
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
        DEMO_URI | DEMO_MULTIPLEX_URI | DEMO_MOVED_URI => "synthetic".to_owned(),
        u if SyntheticSource::is_synthetic_uri(u) => "synthetic".to_owned(),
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
pub(crate) fn thumbnail_png(source: &dyn TileSource) -> Result<Vec<u8>, String> {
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
        "notes": s.notes,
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

/// Project files listed in the settings folder's `recent-projects.json`
/// (written by Patina before the library), newest first.
pub fn recent_project_files(dir: &std::path::Path) -> Vec<String> {
    std::fs::read_to_string(dir.join("recent-projects.json"))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

/// Most slides kept in the recent list.
const RECENT_LIMIT: usize = 10;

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

/// What a recent slide is called: its name in the library, else its file's.
pub fn recent_name(library: Option<&Library>, path: &str) -> String {
    let known = library.and_then(|l| l.recent.get(path));
    let file = || std::path::Path::new(path).file_name();
    known.cloned().unwrap_or_else(|| {
        file().map_or_else(|| path.to_owned(), |n| n.to_string_lossy().into_owned())
    })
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

/// A project in the library, as the start screen lists it.
#[derive(Clone, Debug, serde::Serialize)]
pub struct LibraryProject {
    pub id: String,
    pub name: String,
    pub slides: usize,
    pub datasets: usize,
    pub opened_at: Option<String>,
}

/// The slide library: one store in the settings folder that indexes every
/// slide opened or added, wherever it is, with projects as collections of
/// those slides.
#[derive(Clone)]
pub struct Library {
    #[cfg(not(target_arch = "wasm32"))]
    pub store: Arc<patina_project::LocalStore>,
    /// The projects, last opened first, for the start screen.
    pub projects: Vec<LibraryProject>,
    /// How many slides the library holds.
    pub slides: usize,
    /// Names of the slides opened last, by where they are.
    pub recent: HashMap<String, String>,
    /// My work: the library projects' cases with a PHI check or a review
    /// tag, with the person at the desk as their only reviewer.
    pub work: patina_core::work::MyWork,
}

#[cfg(not(target_arch = "wasm32"))]
impl Library {
    /// Open the library in `dir`, creating it the first time. A new library
    /// takes in what older Patina kept: the scratch project's slides and
    /// every project file in the recent list, which stay as they are.
    /// Returns what was imported, if anything.
    pub fn open(dir: &std::path::Path, user: &str) -> Result<(Self, serde_json::Value), String> {
        let path = dir.join(patina_project::LIBRARY_FILE);
        let new = !path.exists();
        let store =
            patina_project::LocalStore::open_library(&path, user).map_err(|e| e.to_string())?;
        let mut imported = Vec::new();
        if new {
            let scratch = dir.join("scratch.patina");
            if scratch.is_file() {
                match store.import_file(&scratch, false) {
                    Ok(r) => imported.push(serde_json::json!({ "file": scratch, "report": r })),
                    Err(e) => log::warn!("library: {e}"),
                }
            }
            for file in recent_project_files(dir) {
                if !std::path::Path::new(&file).is_file() {
                    continue;
                }
                match store.import_file(std::path::Path::new(&file), true) {
                    Ok(r) => imported.push(serde_json::json!({ "file": file, "report": r })),
                    Err(e) => log::warn!("library: {e}"),
                }
            }
        }
        let mut lib = Self {
            store: Arc::new(store),
            projects: Vec::new(),
            slides: 0,
            recent: HashMap::new(),
            work: Default::default(),
        };
        lib.refresh();
        Ok((lib, serde_json::Value::Array(imported)))
    }

    /// Reload the project list.
    pub fn refresh(&mut self) {
        self.slides = self.store.slide_count().unwrap_or(0);
        self.projects = self
            .store
            .projects()
            .unwrap_or_default()
            .into_iter()
            .map(|p| LibraryProject {
                id: p.id,
                name: p.name,
                slides: p.slides,
                datasets: p.datasets,
                opened_at: p.opened_at,
            })
            .collect();
        self.refresh_work();
    }

    /// Look up what the slides at `uris` are called.
    pub fn name_recent(&mut self, uris: &[String]) {
        self.recent = self.store.names_at(uris).unwrap_or_default();
    }

    /// Rebuild My work from the library projects' slides.
    pub fn refresh_work(&mut self) {
        let me = self.store.actor();
        let mut items = Vec::new();
        let mut notes = Vec::new();
        let mut not_checked = Vec::new();
        for p in &self.projects {
            let q = patina_core::project::SlideQuery::default();
            match block_on(self.store.query_slides(&p.id, &q)) {
                Ok(slides) => {
                    let u = unchecked(self.store.as_ref(), &p.id, &p.name, &slides);
                    let cases = patina_core::work::local_items(&me, &p.id, &p.name, &slides, &u);
                    // A library of slides nobody has checked is not work.
                    if !cases.is_empty() && !u.is_empty() {
                        not_checked.push(u);
                    }
                    items.extend(cases);
                    notes.extend(patina_core::work::notes_items(
                        None, &p.id, &p.name, &slides,
                    ));
                }
                Err(e) => log::warn!("my work: {}: {e}", p.name),
            }
        }
        let (runs, tasks) = crate::local_workflows::my_work(&self.store, &me);
        items.extend(runs);
        self.work = patina_core::work::my_work(&me, items);
        self.work.tasks = tasks;
        self.work.notes = notes;
        self.work.unchecked = not_checked;
    }

    /// The project a `project.open` argument names: the library itself, a
    /// project file to import (or that is already imported), or a project
    /// in the library by id or name. Also returns what an import did.
    pub fn resolve(&self, target: &str) -> Result<(String, Option<serde_json::Value>), String> {
        if target == LIBRARY_ID {
            return Ok((target.to_owned(), None));
        }
        let path = std::path::Path::new(target);
        if path.is_file() {
            let r = self
                .store
                .import_file(path, true)
                .map_err(|e| e.to_string())?;
            let id = r
                .projects
                .first()
                .cloned()
                .ok_or_else(|| format!("{target} holds no project"))?;
            return Ok((id, Some(serde_json::to_value(&r).unwrap_or_default())));
        }
        match self.store.find_project(target).map_err(|e| e.to_string())? {
            Some(id) => Ok((id, None)),
            None => Err(format!("no project or project file called {target}")),
        }
    }

    /// Add an empty project.
    pub fn create(&self, name: &str) -> Result<String, String> {
        self.store
            .create_project(name, "")
            .map(|p| p.id)
            .map_err(|e| e.to_string())
    }

    /// A session on one of the library's projects, or on the whole library.
    pub fn session(&self, project: &str) -> Result<Session, String> {
        let store = self.store.clone();
        let s2 = store.clone();
        let mut s = Session::new(
            store.clone(),
            project.to_owned(),
            None,
            Some(Box::new(move |a: &str| s2.set_actor(a))),
        )?;
        s.in_library = true;
        s.library_view = project == LIBRARY_ID;
        if !s.library_view {
            let _ = store.mark_opened(project);
            let (store, id) = (store.clone(), project.to_owned());
            s.export = Some(Arc::new(move |path: &str| {
                store
                    .export_project(&id, std::path::Path::new(path))
                    .map(|r| serde_json::to_value(r).unwrap_or_default())
                    .map_err(|e| e.to_string())
            }));
        }
        Ok(s)
    }
}

#[cfg(target_arch = "wasm32")]
impl Library {
    pub fn open(_dir: &std::path::Path, _user: &str) -> Result<(Self, serde_json::Value), String> {
        Err("the slide library is not available in the browser".into())
    }
    pub fn refresh(&mut self) {}
    pub fn name_recent(&mut self, _uris: &[String]) {}
    pub fn resolve(&self, _target: &str) -> Result<(String, Option<serde_json::Value>), String> {
        Err("the slide library is not available in the browser".into())
    }
    pub fn create(&self, _name: &str) -> Result<String, String> {
        Err("the slide library is not available in the browser".into())
    }
    pub fn session(&self, _project: &str) -> Result<Session, String> {
        Err("the slide library is not available in the browser".into())
    }
}

/// True for a slide on this computer, as opposed to a URL or a demo slide.
pub fn is_local_file(target: &str) -> bool {
    !target.starts_with("patina:")
        && !target.contains("://")
        && std::path::Path::new(target).exists()
}

/// True for a slide streamed from object storage (`s3://`, `gs://`).
pub fn is_stream_url(target: &str) -> bool {
    #[cfg(not(target_arch = "wasm32"))]
    {
        patina_slide::is_stream_url(target)
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = target;
        false
    }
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
    let mut s = Session::new(
        store.clone(),
        id.clone(),
        Some(path.to_owned()),
        Some(Box::new(move |a: &str| s2.set_actor(a))),
    )?;
    s.export = Some(Arc::new(move |path: &str| {
        store
            .export_project(&id, std::path::Path::new(path))
            .map(|r| serde_json::to_value(r).unwrap_or_default())
            .map_err(|e| e.to_string())
    }));
    Ok(s)
}

/// Open a project on a signed-in server.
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
    let mut s = Session::new(store.clone(), project.to_owned(), None, None)?;
    s.server = Some(store);
    s.source = server.label();
    s.server_url = Some(server.url.clone());
    s.opener = Some(opener);
    Ok(s)
}

#[cfg(target_arch = "wasm32")]
pub fn open_local(_path: &str, _create: Option<&str>, _user: &str) -> Result<Session, String> {
    Err("local projects are not available in the browser".into())
}

/// True for a folder that is one OME-Zarr image: named `*.zarr`, or with
/// Zarr metadata (`.zattrs`, `.zgroup` or `zarr.json`) at its top.
#[cfg(not(target_arch = "wasm32"))]
pub fn is_zarr_folder(p: &std::path::Path) -> bool {
    p.is_dir()
        && (p
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("zarr"))
            || [".zattrs", ".zgroup", "zarr.json"]
                .iter()
                .any(|f| p.join(f).is_file()))
}

/// The one image of a Xenium run's folder. Its other images are the same
/// field in other stains, which open with it, or are not to look at.
#[cfg(not(target_arch = "wasm32"))]
fn xenium_image(p: &std::path::Path) -> Option<String> {
    if !patina_analysis::xenium::is_run(p) {
        return None;
    }
    let image = patina_analysis::xenium::Folder::open(p).ok()?.image();
    Some(image.ok()?.to_string_lossy().into_owned())
}

/// The full-size H&E image beside a Space Ranger 4+ Visium HD run folder, if
/// there is one. Ignores CytAssist, low-res previews, and segmentation masks.
#[cfg(not(target_arch = "wasm32"))]
fn visium_hd_image(p: &std::path::Path) -> Option<String> {
    if !patina_analysis::visium_hd::is_run(p) {
        return None;
    }
    let folder = patina_analysis::visium_hd::Folder::open(p).ok()?;
    match folder.image() {
        patina_analysis::visium_hd::ImageLookup::One(img) => {
            Some(img.to_string_lossy().into_owned())
        }
        _ => None,
    }
}

/// The single display slide of a Xenium or Visium HD run folder, if `p` is one.
#[cfg(not(target_arch = "wasm32"))]
fn spatial_run_image(p: &std::path::Path) -> Option<String> {
    xenium_image(p).or_else(|| visium_hd_image(p))
}

/// What there is to add under some paths.
#[derive(Debug, Default, PartialEq)]
pub struct SlideFiles {
    pub slides: Vec<String>,
    /// How many files of scans (CT, MRI, PET, their masks and reports) were
    /// left out: a project here holds slides.
    pub scan_files: usize,
    /// Paths on this computer with nothing there.
    pub missing: Vec<String>,
}

impl SlideFiles {
    /// Refuse paths that lead nowhere, before anything is added.
    pub fn check(&self) -> Result<(), String> {
        match self.missing.as_slice() {
            [] => Ok(()),
            [one] => Err(format!("There is no file or folder {one}")),
            all => Err(format!("There are no files or folders {}", all.join(", "))),
        }
    }

    /// Why nothing under `place` can be added.
    pub fn why_none(&self, place: &str) -> String {
        match scans_left_out(self.scan_files) {
            Some(s) => format!("No slide files found in {place}. {s}"),
            None => format!("No slide files found in {place}"),
        }
    }
}

/// What to tell a person about the files of scans that were left out.
pub fn scans_left_out(n: usize) -> Option<String> {
    let files = match n {
        0 => return None,
        1 => "1 scan file was".to_owned(),
        n => format!("{n} scan files were"),
    };
    Some(format!(
        "{files} left out. To see a scan, use File > Open folder."
    ))
}

/// Files under `paths` that look like slides: files with a slide
/// extension, OME-Zarr folders (not looked inside), and the image of each
/// Xenium run. Folders are
/// searched recursively. Local paths come back absolute, so the same file
/// is always the same slide in the library.
#[cfg(not(target_arch = "wasm32"))]
pub fn expand_slide_paths(paths: &[String]) -> SlideFiles {
    use std::path::Path;
    let exts = patina_slide::supported_extensions();
    let is_slide = |p: &Path| {
        p.extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| exts.contains(&e.to_lowercase().as_str()))
    };
    fn walk(dir: &Path, found: &mut SlideFiles, is_slide: &dyn Fn(&Path) -> bool, depth: u32) {
        let Ok(rd) = std::fs::read_dir(dir) else {
            return;
        };
        let mut entries: Vec<_> = rd.filter_map(Result::ok).map(|e| e.path()).collect();
        entries.sort();
        for p in entries {
            let hidden = p
                .file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with('.'));
            if hidden {
                continue;
            }
            if is_zarr_folder(&p) {
                found.slides.push(p.to_string_lossy().into_owned());
            } else if let Some(image) = spatial_run_image(&p) {
                found.slides.push(image);
            } else if patina_analysis::visium_hd::is_run(&p)
                || patina_analysis::visium_hd::is_older_run(&p)
            {
                // Do not descend into Space Ranger's outs/ helper TIFFs (CytAssist, masks).
            } else if p.is_dir() {
                if depth < 8 {
                    walk(&p, found, is_slide, depth + 1);
                }
            } else if patina_radiology::is_scan_file(&p) {
                // DICOM is a slide's format too: only the file tells.
                found.scan_files += 1;
            } else if is_slide(&p) {
                found.slides.push(p.to_string_lossy().into_owned());
            }
        }
    }
    let absolute = |p: String| {
        if is_local_file(&p) {
            std::fs::canonicalize(&p).map_or(p, |c| c.to_string_lossy().into_owned())
        } else {
            p
        }
    };
    let mut found = SlideFiles::default();
    for p in paths {
        let path = Path::new(p);
        if let Some(image) = spatial_run_image(path) {
            found.slides.push(image);
        } else if patina_analysis::visium_hd::is_run(path)
            || patina_analysis::visium_hd::is_older_run(path)
        {
            // Do not descend into Space Ranger's outs/ helper TIFFs.
        } else if path.is_dir() && !is_zarr_folder(path) {
            walk(path, &mut found, &is_slide, 0);
        } else if patina_radiology::is_scan_file(path) {
            found.scan_files += 1;
        } else if !p.starts_with("patina:") && !p.contains("://") && !path.exists() {
            found.missing.push(p.clone());
        } else {
            found.slides.push(p.clone());
        }
    }
    found.slides = found.slides.into_iter().map(absolute).collect();
    found
}

#[cfg(target_arch = "wasm32")]
pub fn expand_slide_paths(paths: &[String]) -> SlideFiles {
    SlideFiles {
        slides: paths.to_vec(),
        ..Default::default()
    }
}

/// A server's note that a slide's data changed, from the viewer relay
/// (live sync).
#[derive(Debug, Clone, PartialEq)]
pub struct Changed {
    /// `annotations` or `detections`.
    pub what: String,
    pub project: String,
    pub slide: String,
    /// For detections: the saved set's fingerprint, `None` once deleted.
    pub fingerprint: Option<String>,
}

/// [`Changed::what`] when nobody could tell this window what was saved for a
/// while: look whether the cells are still those shown.
pub const CHECK_CELLS: &str = "check-detections";

/// Notes waiting for live sync to look.
static CHANGED: std::sync::Mutex<Vec<Changed>> = std::sync::Mutex::new(Vec::new());

/// A server said a slide's data changed (viewer relay).
pub fn note_changed(c: Changed) {
    let mut v = CHANGED.lock().expect("changed");
    v.retain(|o| !(o.what == c.what && o.project == c.project && o.slide == c.slide));
    v.push(c);
}

/// The notes about this slide since the last look, newest last. Notes
/// about other slides stay for whichever window shows them, up to the
/// newest 64.
pub fn take_changed(project: &str, slide: &str) -> Vec<Changed> {
    let mut v = CHANGED.lock().expect("changed");
    let (mine, rest): (Vec<Changed>, Vec<Changed>) = std::mem::take(&mut *v)
        .into_iter()
        .partition(|c| c.project == project && c.slide == slide);
    *v = rest;
    let extra = v.len().saturating_sub(64);
    v.drain(..extra);
    mine
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    fn fake_slide(id: &str, uri: &str) -> Slide {
        Slide {
            id: id.to_owned(),
            uri: uri.to_owned(),
            name: id.to_owned(),
            ..Default::default()
        }
    }

    #[test]
    fn pick_next_scans_prefers_on_screen_then_filtered_then_rest() {
        let slides: Vec<Slide> = (0..10)
            .map(|i| fake_slide(&format!("s{i}"), &format!("s3://bucket/s{i}.svs")))
            .collect();
        let on_screen = vec!["s9".to_owned(), "s7".to_owned()];
        let visible = vec![6, 7, 8];

        // Tier 1 (on_screen) first, then Tier 2 (visible, deduplicated), never
        // starting earlier off-screen slides while on-screen/visible need slots.
        let picked: Vec<&str> = pick_next_scans(
            &slides,
            &on_screen,
            &visible,
            |_| false,
            |s| is_streamed_slide(&s.uri, false),
            STREAM_CONCURRENCY,
            STREAM_CONCURRENCY,
            LOCAL_CONCURRENCY,
        )
        .into_iter()
        .map(|s| s.id.as_str())
        .collect();
        assert_eq!(picked, vec!["s9", "s7", "s6", "s8"]);

        // Without on-screen slides (e.g. after filtering in Summary), visible
        // slides come before the rest of the project.
        let picked: Vec<&str> = pick_next_scans(
            &slides,
            &[],
            &[6, 7],
            |_| false,
            |s| is_streamed_slide(&s.uri, false),
            STREAM_CONCURRENCY,
            STREAM_CONCURRENCY,
            LOCAL_CONCURRENCY,
        )
        .into_iter()
        .map(|s| s.id.as_str())
        .collect();
        assert_eq!(picked, vec!["s6", "s7", "s0", "s1"]);

        // Local slides stay capped at LOCAL_CONCURRENCY (1), while mixed
        // projects can still stream concurrently up to STREAM_CONCURRENCY.
        let mixed = vec![
            fake_slide("l0", "/data/l0.svs"),
            fake_slide("l1", "/data/l1.svs"),
            fake_slide("r0", "crdc://case/r0.svs"),
            fake_slide("r1", "crdc://case/r1.svs"),
            fake_slide("r2", "crdc://case/r2.svs"),
            fake_slide("r3", "crdc://case/r3.svs"),
        ];
        let picked: Vec<&str> = pick_next_scans(
            &mixed,
            &[],
            &[],
            |_| false,
            |s| is_streamed_slide(&s.uri, false),
            STREAM_CONCURRENCY,
            STREAM_CONCURRENCY,
            LOCAL_CONCURRENCY,
        )
        .into_iter()
        .map(|s| s.id.as_str())
        .collect();
        assert_eq!(picked, vec!["l0", "r0", "r1", "r2"]);
    }

    #[test]
    fn session_scans_filtered_and_on_screen_slides_first_and_streams_concurrently() {
        use patina_core::project::NewSlide;

        let make_session = |count: usize, tag_from: Option<usize>| {
            let store = Arc::new(patina_project::LocalStore::in_memory("p", "me").unwrap());
            let pid = store.id().to_owned();
            for i in 0..count {
                let sid = block_on(store.add_slide(
                    &pid,
                    NewSlide {
                        uri: format!("s3://bucket/slide-{i:02}.svs"),
                        name: format!("slide-{i:02}"),
                        ..Default::default()
                    },
                ))
                .unwrap();
                if tag_from.is_some_and(|start| i >= start) {
                    block_on(store.tag_slides(
                        &pid,
                        &[sid],
                        &["moderate-dysplasia".to_owned()],
                        &[],
                    ))
                    .unwrap();
                }
            }
            let mut session = Session::new(store, pid, None, None).unwrap();
            session.check_phi = false;
            session
        };

        let make_opener = |delay_ms: u64| {
            let order = Arc::new(Mutex::new(Vec::<String>::new()));
            let now = Arc::new(AtomicUsize::new(0));
            let peak = Arc::new(AtomicUsize::new(0));
            let (o2, n2, p2) = (order.clone(), now.clone(), peak.clone());
            let opener: Opener = Arc::new(move |uri: &str| {
                let active = n2.fetch_add(1, Ordering::SeqCst) + 1;
                p2.fetch_max(active, Ordering::SeqCst);
                o2.lock().unwrap().push(uri.to_owned());
                std::thread::sleep(Duration::from_millis(delay_ms));
                n2.fetch_sub(1, Ordering::SeqCst);
                Ok(Arc::new(SyntheticSource::demo()))
            });
            (opener, order, peak)
        };

        // 1. Filtered grid: slides 8..12 match the filter and are scanned before
        //    slides 0..8, with multiple streamed reads running concurrently.
        let mut s = make_session(12, Some(8));
        let (opener, order, peak) = make_opener(40);
        s.opener = Some(opener);
        s.query.filter.scope = patina_core::Scope::Tag("moderate-dysplasia".to_owned());
        s.apply_query();
        let ctx = egui::Context::default();
        for _ in 0..400 {
            s.poll(&ctx);
            if s.slides.iter().all(|sl| sl.has_thumbnail) && !s.busy() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(s.slides.iter().all(|sl| sl.has_thumbnail));
        let started = order.lock().unwrap().clone();
        assert_eq!(started.len(), 12);
        let first_four: HashSet<&str> = started[..4].iter().map(String::as_str).collect();
        let expected_filtered: HashSet<&str> = (8..12)
            .map(|i| match i {
                8 => "s3://bucket/slide-08.svs",
                9 => "s3://bucket/slide-09.svs",
                10 => "s3://bucket/slide-10.svs",
                _ => "s3://bucket/slide-11.svs",
            })
            .collect();
        assert_eq!(
            first_four, expected_filtered,
            "filtered slides must be scanned before earlier slides: {started:?}"
        );
        let max_concurrent = peak.load(Ordering::SeqCst);
        assert!(
            (2..=STREAM_CONCURRENCY).contains(&max_concurrent),
            "expected 2..={STREAM_CONCURRENCY} concurrent streamed scans, saw {max_concurrent}"
        );

        // 2. Unfiltered project where slides 8 and 9 are painted on screen
        //    (e.g. on a patient's page): they are read in the first wave.
        let mut s = make_session(10, None);
        let (opener, order, _) = make_opener(10);
        s.opener = Some(opener);
        let ctx = egui::Context::default();
        let mut budget = 4;
        for idx in [8usize, 9] {
            let slide = s.slides[idx].clone();
            let _ = s.thumbnail(&ctx, &slide, &mut budget);
        }
        for _ in 0..400 {
            s.poll(&ctx);
            if s.slides.iter().all(|sl| sl.has_thumbnail) && !s.busy() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(s.slides.iter().all(|sl| sl.has_thumbnail));
        let started = order.lock().unwrap().clone();
        let first_wave: HashSet<&str> = started[..STREAM_CONCURRENCY]
            .iter()
            .map(String::as_str)
            .collect();
        assert!(
            first_wave.contains("s3://bucket/slide-08.svs")
                && first_wave.contains("s3://bucket/slide-09.svs"),
            "on-screen slides must be scanned in the first wave: {started:?}"
        );
    }
}
