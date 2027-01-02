//! The slide viewer: a canvas that pans and zooms over tiled slides, with an
//! overview map, scale bar, display adjustments and a side panel.

use std::collections::{HashSet, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender};

use egui::{Color32, Pos2, Rect as ERect, Sense, TextureHandle, Vec2 as EVec2};
use patina_api::{
    Annotations, CommandResult, Detections, Detector, Layer, Menu, Region, Registry, Tool, Value,
    Viewer,
};
use patina_core::mapping::Mapping;
use patina_core::mapping_draft::Draft;
use patina_core::{
    ChannelDisplay, ChannelStats, Channels, DisplayAdjust, RangePreset, Rect, SlideInfo,
    SyntheticSource, Tile, TileKey, TileSource, Vec2, Viewport,
};

use crate::actions::{self, ActionLog, Source};
use crate::analysis::{self, AnalysisRun, DetectDraft, TableUi};
use crate::annotate::{self, Interaction, PropsDraft};
use crate::automation::{self, Cmd, Toggle};
use crate::builtin::toggled_layer;
#[cfg(not(target_arch = "wasm32"))]
use crate::clinical_ui::ClinicalDialog;
use crate::decode::Decoded;
use crate::in_page::InPage;
use crate::loader::{Job, TileLoader, block_on};
use crate::overview;
use crate::readout::{self, Readout};
use crate::render::TileRenderer;
use crate::toasts::{Kind, Notice};
use crate::wand::WandReader;

#[cfg(not(target_arch = "wasm32"))]
mod agents;
#[cfg(not(target_arch = "wasm32"))]
mod alignments;
#[cfg(not(target_arch = "wasm32"))]
mod anatomy;
mod asks;
mod cell_sets;
mod cells_elsewhere;
#[cfg(not(target_arch = "wasm32"))]
mod clinical_project;
pub(crate) mod compare;
#[cfg(not(target_arch = "wasm32"))]
mod features;
#[cfg(not(target_arch = "wasm32"))]
mod guide;
mod history;
#[cfg(target_arch = "wasm32")]
mod leaving;
mod log_window;
#[cfg(not(target_arch = "wasm32"))]
mod method_batch;
#[cfg(not(target_arch = "wasm32"))]
mod methods;
mod reopen;
pub use history::cells as count_cells;
#[cfg(not(target_arch = "wasm32"))]
mod scan_findings;
pub(crate) use log_window::LogCommands;
#[cfg(not(target_arch = "wasm32"))]
pub use scan_findings::ScanFindingCommands;
#[cfg(not(target_arch = "wasm32"))]
mod sections;
mod work_mode;
mod workspace;

/// Most tile textures kept on the GPU. 512 x 512 RGBA with mipmaps is about
/// 1.4 MB each, so this is roughly 540 MB at worst.
const MAX_TEXTURES: usize = 384;

/// Tiles of prefetch ring around the screen.
const PREFETCH_MARGIN: u64 = 1;

/// How the app starts.
#[derive(Debug, Default, Clone)]
pub struct StartOptions {
    /// A slide file or server URL to open on start.
    pub target: Option<String>,
    /// Open the generated demo slide on start.
    pub demo: bool,
    /// Open the generated multiplex (6-channel, 16-bit) demo slide on start.
    pub demo_multiplex: bool,
    /// Zoom relative to "fit whole slide" for the first view.
    pub zoom: Option<f64>,
    /// Display adjustments to start with.
    pub adjust: Option<DisplayAdjust>,
    /// Hide the side panel on start.
    pub no_panel: bool,
    /// Start with the slide's details folded, so the card has room for the
    /// layers and channels. The desktop app and the browser set it; the
    /// default (off) keeps them open, as tests expect.
    pub panels_collapsed: bool,
    /// Save a screenshot here once every visible tile has loaded, then quit.
    /// Used by CI and for documentation.
    pub screenshot: Option<std::path::PathBuf>,
    /// Pan across the slide at full resolution for a few seconds, print
    /// frame-time and blank-tile statistics, then quit.
    pub bench: bool,
    /// Automation commands to run, in order (from `--automation FILE`).
    pub script: Vec<Cmd>,
    /// Take automation commands on this local TCP port.
    pub automation_port: Option<u16>,
    /// Serve MCP on stdin and stdout (`--mcp`).
    pub mcp: bool,
    /// Serve MCP over HTTP at this address (`--mcp-http`), with a bearer
    /// token written to `mcp-token` in the config folder.
    #[cfg(not(target_arch = "wasm32"))]
    pub mcp_http: Option<std::net::SocketAddr>,
    /// No window: a driver steps and renders frames (`--headless`).
    pub headless: bool,
    /// Follow starts off, so agents ask before they move the screen. The
    /// app and the browser set it; the default (off) lets agents move it,
    /// as tests and runs without a person at the window expect.
    pub agents_ask: bool,
    /// Someone is at the window to answer, so agents ask before they do
    /// what can't be undone, Follow on or off, and what else they do is
    /// shown. Off by default, as a question
    /// with nobody there would hold every such call until it is refused.
    pub attended: bool,
    /// A project file to open on start (`--project`, or a `.patina` file
    /// given as the target).
    pub project: Option<String>,
    /// Patina's settings folder, which holds the slide library
    /// (`library.db`): every slide opened or added, and the projects as
    /// collections of them. `None` (the default, and what most tests use)
    /// has no library: projects are files opened on their own.
    pub config_dir: Option<std::path::PathBuf>,
    /// The name of the person at the keyboard, recorded as the author of
    /// what they draw and draft. `None` uses the computer account's name.
    /// Tests that picture a name set it, so the picture is the same on
    /// every machine.
    pub user: Option<String>,
    /// More folders to look in for model cards (`--models`), before
    /// `PATINA_MODELS` and the per-user model folder.
    pub models: Vec<std::path::PathBuf>,
    /// Lay the window out as a Mac app: content runs under a transparent
    /// title bar, the traffic lights sit in Patina's own title bar, and
    /// there is no menu bar in the window. Set by the Mac binary for its
    /// window; tests set it to check the layout.
    pub mac_chrome: bool,
    /// Also hook into macOS itself: the system menu bar, the system font and
    /// accent colour, files opened from Finder. Only the Mac binary sets it
    /// (AppKit wants the main thread, which tests do not run on).
    pub mac_native: bool,
    /// Draw only the slide canvas: no menu bar, rail, toolbar, side
    /// panels, Home or project pages. The page around the canvas (the
    /// HTML shell in `web-shell/`) draws those and drives the viewer through
    /// `window.patina`. Set by the browser build when the canvas carries
    /// `data-shell="html"`.
    pub shell: bool,
}

/// Where Help > Patina Help goes.
#[cfg(target_os = "macos")]
const HELP_URL: &str = "https://github.com/jim-bo/patina/tree/main/docs";

static AUTOMATION_FAILED: AtomicBool = AtomicBool::new(false);

/// True once a scripted automation command has failed; `main` exits non-zero.
pub fn automation_failed() -> bool {
    AUTOMATION_FAILED.load(Ordering::Relaxed)
}

/// The strings in a JSON list (others are left out).
fn str_list(v: &Value) -> Vec<String> {
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

/// `--mcp-http`: the token in `<config dir>/mcp-token` (made on first use,
/// readable only by this user), the server, and the line that adds it to Claude Code.
#[cfg(not(target_arch = "wasm32"))]
fn start_mcp_http(
    addr: std::net::SocketAddr,
    config_dir: Option<&std::path::Path>,
    commands: Vec<serde_json::Value>,
    approvals: Option<Arc<patina_server::agents::Local>>,
    call: impl FnMut(Cmd, &str) -> Result<String, String> + Send + 'static,
) -> Result<(), String> {
    // The token is kept between runs, so `claude mcp add` (which copies it
    // into Claude's settings) is needed once. Delete the file for a new one.
    let mut token = crate::mcp::new_token()?;
    let token_file = match config_dir {
        Some(dir) => {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
            let f = dir.join("mcp-token");
            if let Ok(t) = std::fs::read_to_string(&f)
                && t.trim().len() >= 32
            {
                token = t.trim().to_owned();
            }
            // Written every time, so the file is this user's only.
            patina_core::files::write_private(&f, &token)
                .map_err(|e| format!("{}: {e}", f.display()))?;
            Some(f)
        }
        None => None,
    };
    let bound = crate::mcp::serve_http(addr, token.clone(), approvals, commands, call)
        .map_err(|e| e.to_string())?;
    println!("patina-desktop MCP on http://{bound}/mcp");
    match token_file {
        Some(f) => {
            println!("Token in {}", f.display());
            println!(
                "For agents (Claude Code): claude mcp add --transport http patina-desktop http://{bound}/mcp \
                 --header \"Authorization: Bearer $(cat '{}')\"",
                f.display()
            );
        }
        // No settings folder to keep it in: show it once.
        None => println!(
            "For agents (Claude Code): claude mcp add --transport http patina-desktop http://{bound}/mcp \
             --header \"Authorization: Bearer {token}\""
        ),
    }
    Ok(())
}

/// An automation command and where to send its reply (socket clients).
type AutoJob = (Cmd, Option<Reply>);

/// Whether the AI behind an agent's call is approved for patient data, and
/// by whom.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Approval {
    #[default]
    None,
    /// On this computer (`patina ai`), with the connection's id.
    Here(i64),
    /// By the server at this address, through which the call came.
    Server(String, i64),
}

/// Where an agent's reply goes, and which AI is asking.
pub struct Reply {
    to: Sender<String>,
    pub from: Approval,
}

impl Reply {
    pub fn new(to: Sender<String>, from: Approval) -> Self {
        Self { to, from }
    }

    pub fn send(&self, line: String) -> Result<(), std::sync::mpsc::SendError<String>> {
        self.to.send(line)
    }
}

/// From an AI nobody has approved.
impl From<Sender<String>> for Reply {
    fn from(to: Sender<String>) -> Self {
        Self::new(to, Approval::None)
    }
}

/// A command waiting, in the browser, for the replies its reads need; it
/// runs again once they are here (see `patina_remote::http::deferring`).
enum Deferred {
    Auto(AutoJob, Source),
    Ui(annotate::Edit),
}

/// Commands that open a project or slide: in the browser they wait for
/// the server without holding up the page, so the view keeps moving.
fn defers(id: &str) -> bool {
    cfg!(target_arch = "wasm32")
        && matches!(
            id,
            "server.open-project" | "project.open-slide" | "workflow.tasks" | "detections.color-by"
        )
}

/// Agent calls that go on while a person has paused or stopped the agent.
fn runs_while_held(cmd: &Cmd) -> bool {
    match cmd {
        Cmd::Run(id, _) => crate::notes::runs_while_held(id),
        Cmd::NotesAwait { ask, .. } => !ask,
        Cmd::State | Cmd::Commands => true,
        _ => false,
    }
}

/// Sends automation commands, each with a channel for its reply, to the
/// viewer (see [`ViewerApp::agent_channel`]).
pub type AgentSender = Sender<(Cmd, Option<Reply>)>;

#[derive(Default)]
struct Automation {
    queue: VecDeque<AutoJob>,
    current: Option<(AutoJob, f64)>,
    input: VecDeque<Vec<egui::Event>>,
    rx: Option<Receiver<AutoJob>>,
    shot_requested: bool,
    /// Whether everything had loaded when the picture was asked for.
    shot_settled: bool,
    shot_done: Arc<AtomicBool>,
    shot_image: Arc<std::sync::Mutex<Option<egui::ColorImage>>>,
    /// The view to go back to after a region capture.
    restore: Option<Viewport>,
    /// Headless: a render was asked for and the driver has not delivered it.
    want_render: bool,
    /// Since when the next agent call has been held because the person
    /// paused the agent (Notes panel).
    held_since: Option<f64>,
    /// An agent's call waiting for the person to let it move the screen,
    /// and since when.
    asking: Option<(AutoJob, f64)>,
    /// Counts the questions asked.
    asked: u64,
}

impl Automation {
    fn active(&self) -> bool {
        !self.queue.is_empty() || self.current.is_some() || !self.input.is_empty()
    }
}

type AssocResult = Vec<(String, Result<Decoded, String>)>;
type StatsResult = Result<Vec<ChannelStats>, String>;

/// A newer note set found for a slide (`None`: it has none now).
type NotesFound = (String, Option<String>);

/// Seconds between checks for annotations saved elsewhere (live sync).
const SYNC_EVERY: f64 = 10.0;
/// Seconds between tries to save while the server is out of reach.
const RETRY_EVERY: f64 = 5.0;
/// Seconds a picture of the whole window waits for loading to finish: after
/// that it shows the app as it is, since a busy app is worth seeing too.
const WINDOW_SHOT_WAIT: f64 = 5.0;
/// Pictures of the window larger than this are sent as JPEG.
const PNG_MAX_BYTES: usize = 3 << 19;

/// The features of an annotation set, as saved.
fn features_of(a: &patina_core::Annotations) -> Vec<Value> {
    feature_list(&patina_core::geojson::export(a))
}

fn feature_list(fc: &Value) -> Vec<Value> {
    fc["features"].as_array().cloned().unwrap_or_default()
}

/// Ids of features changed by the other side: different in `now` from
/// `mine`, where `mine` still has them as in `base` (or does not have them).
/// What [`patina_core::Annotations::absorb`] should carry into undo steps.
fn their_ids(base: &[Value], mine: &[Value], now: &[Value]) -> Vec<String> {
    let index = |v: &[Value]| -> std::collections::HashMap<String, Value> {
        v.iter()
            .filter_map(|f| Some((f["id"].as_str()?.to_owned(), f.clone())))
            .collect()
    };
    let (b, m, n) = (index(base), index(mine), index(now));
    let mut ids: Vec<String> = m.keys().chain(n.keys()).cloned().collect();
    ids.sort();
    ids.dedup();
    ids.retain(|k| m.get(k) != n.get(k) && m.get(k) == b.get(k));
    ids
}

/// How many shapes differ between two feature lists.
fn changed_count(a: &[Value], b: &[Value]) -> usize {
    their_ids(a, a, b).len()
}

/// Take a stored FeatureCollection into `annotations` without losing this
/// window's undo history (undo keeps reversing only its own changes).
fn absorb(
    annotations: &mut patina_core::Annotations,
    base: &[Value],
    fc: &Value,
) -> Result<(), String> {
    let mine = features_of(annotations);
    let theirs = their_ids(base, &mine, &feature_list(fc));
    let (anns, classes) = patina_core::geojson::parse(fc)?;
    let selected = annotations.selected_ids().to_vec();
    annotations.absorb(anns, classes, &theirs);
    annotations.select(&selected);
    Ok(())
}

/// Merge `mine` (a FeatureCollection) with what the store has now, save
/// the result on the store's revision, and take it in. Returns what to
/// tell the person.
fn merge_and_save(
    store: &dyn patina_core::ProjectStore,
    project: &patina_core::ProjectId,
    open: &mut crate::project::OpenEntry,
    annotations: &mut patina_core::Annotations,
    mine: &Value,
    via: Option<&str>,
) -> patina_core::Result<String> {
    use patina_core::geojson;
    let unread = patina_core::PatinaError::Invalid;
    let stored = crate::loader::block_on(store.load_annotations(project, &open.slide))?;
    // Theirs in this app's own form, so unchanged features compare equal.
    let (their_anns, their_classes) = geojson::parse(&stored.features).map_err(unread)?;
    let theirs = feature_list(&geojson::to_feature_collection(&their_anns, &their_classes));
    let (merged, report) = geojson::merge(&open.saved_features, &feature_list(mine), &theirs);
    let fc = serde_json::json!({"type": "FeatureCollection", "features": merged});
    let rev = crate::loader::block_on(store.save_annotations_via(
        project,
        &open.slide,
        fc.clone(),
        stored.revision,
        via,
    ))?;
    absorb(annotations, &open.saved_features, &fc).map_err(unread)?;
    open.revision = rev;
    open.saved_generation = annotations.edits();
    open.saved_features = features_of(annotations);
    let plural = |n: usize| if n == 1 { "" } else { "s" };
    let mut note = "Annotations were also saved elsewhere; merged and saved both".to_owned();
    if report.theirs > 0 {
        note.push_str(&format!(
            " ({} shape{} from there now shown)",
            report.theirs,
            plural(report.theirs)
        ));
    }
    if report.both > 0 {
        note.push_str(&format!(
            ". {} shape{} changed in both places: both versions kept and marked as a conflict; delete the one you don't want",
            report.both,
            plural(report.both)
        ));
    }
    Ok(note)
}

/// Whether someone changed how `s` is shown, which is `now`, since `saved`.
fn display_edited(
    s: &OpenSlide,
    saved: Option<&patina_core::DisplaySettings>,
    now: Option<&patina_core::DisplaySettings>,
) -> bool {
    now.is_some_and(|now| {
        Some(now) != saved
            && (s.displays_edited
                || saved.map(|d| d.adjust) != Some(now.adjust)
                || saved.map(|d| &d.views[..]).unwrap_or_default() != &now.views[..])
    })
}

/// Annotation changes that could not be saved, and what the person was told.
struct Unsaved {
    slide: patina_core::SlideId,
    /// Goes up each time it is said, so that a page knows to say it again.
    n: u64,
    text: String,
    /// The slide was closed since: saving it later doesn't save these.
    lost: bool,
}

/// One open slide and everything loaded for it.
struct OpenSlide {
    source: Arc<dyn TileSource>,
    /// The source's details, with a project's pixel-size and channel-name
    /// edits applied.
    info: SlideInfo,
    /// Colours and ranges for multichannel slides; empty for RGB.
    displays: Vec<ChannelDisplay>,
    /// Named channel sets shown with one tap, saved with the display.
    views: Vec<patina_core::ChannelView>,
    /// Goes up on every display change; tiles on the GPU blended with an
    /// older generation are drawn until their replacements arrive.
    generation: u64,
    /// The overview needs rebuilding with new displays.
    overview_dirty: bool,
    /// Per-channel statistics from a low-resolution level.
    stats: Option<Vec<ChannelStats>>,
    stats_job: Option<Job<StatsResult>>,
    /// Displays were changed by hand or by a command, so the first Auto
    /// range is not applied over them when statistics arrive.
    displays_edited: bool,
    /// The raw tile under the cursor, and the one being read.
    readout_tile: Option<(TileKey, Tile)>,
    readout_job: Option<(TileKey, Job<Result<Tile, String>>)>,
    loader: TileLoader,
    failed: crate::loader::FailedTiles,
    /// Tiles on screen are waiting for channels that were just shown.
    channels_loading: bool,
    /// Since when, in seconds, part of the view has been coarser or in other
    /// colours than it will be ([`State::still_loading`]).
    unfinished: Option<f64>,
    /// Long enough to say so.
    unfinished_said: bool,
    viewport: Option<Viewport>,
    /// The canvas and view of the automatic fit when the slide opened.
    /// While the view is still exactly that fit, a canvas that changes size
    /// (panels settling or toggled, the window resized) fits again, so the
    /// slide stays whole and centred until the person moves it.
    auto_fit: Option<(Rect, Viewport)>,
    first_error: Option<crate::loader::TileError>,
    overview_job: Option<Job<Result<Decoded, String>>>,
    overview: Option<TextureHandle>,
    /// Red, green and blue histograms of the overview, for brightfield.
    rgb_hist: Option<[Vec<u32>; 3]>,
    assoc_job: Option<Job<AssocResult>>,
    associated: Vec<(String, TextureHandle)>,
    /// This slide's annotations, selection and undo history.
    annotations: Annotations,
    /// Detected nuclei and cells with their measurements.
    detections: Detections,
    /// First-class prediction layers (score maps and scored points).
    predictions: crate::predictions::PredictionState,
    /// Sets of cells kept beside the current ones.
    cell_sets: crate::cell_sets::KeptSets,
    /// Explore plots and density layers (view state, not saved).
    explore: patina_core::explore::ExploreState,
    blackout: crate::blackout::Blackout,
    /// Where two people's outlines differ, as last drawn.
    differ: annotate::DifferCache,
    /// Where the cells were looked for, as last drawn.
    searched: crate::searched::Searched,
    /// Agents' notes on this slide (Phase 15).
    notes: crate::notes::Notes,
    /// The mapping that knows this slide's published channel names, and
    /// whether the slide shows its clean ones.
    clean_names: Option<(
        crate::clean_names::State,
        Arc<patina_core::mapping::Mapping>,
    )>,
    /// What the slide was opened from (a file path, URL or demo URI), when
    /// known; figure panels keep it so they can read the slide again.
    uri: Option<String>,
    /// Its saved annotations could not be read: none shown is not none.
    annotations_unread: bool,
}

/// An embedding computing on a worker thread.
struct EmbedRun {
    job: Job<Result<(patina_core::explore::Matrix, Value), String>>,
    spec: patina_core::explore::EmbeddingJob,
    source: Arc<dyn TileSource>,
}

impl OpenSlide {
    /// Moves on with every change to the prediction layers and to the kept
    /// sets of cells, which the store lists together.
    #[cfg(target_arch = "wasm32")]
    fn layers_generation(&self) -> (u64, u64) {
        (self.predictions.generation, self.cell_sets.generation)
    }

    fn new(source: Arc<dyn TileSource>, ctx: &egui::Context) -> Self {
        let displays = ChannelDisplay::defaults(&source.info().channels);
        let overview_job = spawn_overview(ctx, &source, &displays);
        let stats_job = (!source.info().channels.is_rgb()).then(|| {
            let s = source.clone();
            Job::spawn_async(ctx, move || async move {
                patina_core::channel_stats(s.as_ref())
                    .await
                    .map_err(|e| e.to_string())
            })
        });
        let s2 = source.clone();
        let assoc_job = Job::spawn_async(ctx, move || async move {
            let mut out = Vec::new();
            for n in ["label", "macro"] {
                if s2.info().associated.iter().any(|a| a == n) {
                    let d = overview::associated_async(s2.as_ref(), n)
                        .await
                        .map(|d| overview::shrink(d, 512));
                    out.push((n.to_owned(), d));
                }
            }
            out
        });
        let info = source.info().clone();
        Self {
            loader: TileLoader::new(source.clone(), displays.clone(), ctx.clone()),
            source,
            displays,
            views: Vec::new(),
            annotations: Annotations::new(actions::id_seed()),
            detections: Detections::new(),
            predictions: crate::predictions::PredictionState {
                size: Some([info.width() as f64, info.height() as f64]),
                ..Default::default()
            },
            info,
            cell_sets: Default::default(),
            explore: Default::default(),
            blackout: Default::default(),
            differ: Default::default(),
            searched: Default::default(),
            notes: Default::default(),
            generation: 0,
            overview_dirty: false,
            stats: None,
            stats_job,
            displays_edited: false,
            readout_tile: None,
            readout_job: None,
            failed: Default::default(),
            channels_loading: false,
            unfinished: None,
            unfinished_said: false,
            viewport: None,
            auto_fit: None,
            first_error: None,
            overview_job: Some(overview_job),
            overview: None,
            rgb_hist: None,
            assoc_job: Some(assoc_job),
            associated: Vec::new(),
            clean_names: None,
            uri: None,
            annotations_unread: false,
        }
    }

    fn info(&self) -> &SlideInfo {
        &self.info
    }

    /// Apply a project's pixel size and channel names to the slide's
    /// details.
    fn apply_record(&mut self, slide: &patina_core::Slide, slides: &[patina_core::Slide]) {
        self.info = slide.apply_to(self.source.info());
        self.clean_names = match &self.source.info().channels {
            Channels::Multi { channels, .. } => {
                crate::clean_names::standing(channels, slide, slides)
            }
            Channels::Rgb => None,
        };
        self.follow_names();
    }

    /// Gates kept with the detections follow channels that got other names.
    fn follow_names(&mut self) {
        if let Channels::Multi { channels, .. } = &self.info.channels
            && let Some(g) = &mut self.detections.gating
        {
            g.follow_names(channels);
        }
    }

    /// Hand tiles that finished loading to the renderer, and note the ones
    /// that failed: they are tried again after a while.
    fn take_tiles(&mut self, renderer: &mut TileRenderer, ctx: &egui::Context, frame: u64) {
        self.failed.tick(ctx.input(|i| i.time));
        for (key, generation, result) in self.loader.drain() {
            match result {
                Ok(d) => {
                    self.failed.loaded(&key);
                    renderer.upload(key, &d, frame, generation);
                }
                Err(e) => {
                    log::warn!("tile {key:?}: {e}");
                    self.first_error.get_or_insert(e);
                    self.failed.failed(key);
                }
            }
        }
        if self.failed.is_empty() {
            self.first_error = None;
        } else if let Some(d) = self.failed.next_change() {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(d));
        }
    }

    /// Blend tiles with new channel displays. The renderer re-blends tiles
    /// whose channel planes it holds on the GPU at once; tiles that lack a
    /// newly visible channel show the others until the loader has read it.
    fn set_displays(&mut self, displays: Vec<ChannelDisplay>) {
        self.generation += 1;
        // One channel's failed read must not keep a tile from showing others.
        if crate::loader::visible_channels(&displays)
            != crate::loader::visible_channels(&self.displays)
        {
            self.failed.clear();
        }
        self.loader.set_displays(self.generation, displays.clone());
        self.displays = displays;
        self.overview_dirty = true;
    }

    fn pixel_type(&self) -> Option<patina_core::PixelType> {
        match &self.info().channels {
            Channels::Rgb => None,
            Channels::Multi { pixel_type, .. } => Some(*pixel_type),
        }
    }

    fn poll_jobs(&mut self, ctx: &egui::Context) {
        if let Some(r) = self.overview_job.as_mut().and_then(Job::take) {
            self.overview_job = None;
            match r {
                Ok(d) => {
                    if self.info().channels.is_rgb() {
                        self.rgb_hist = Some(rgb_histogram(d.pixels()));
                    }
                    self.overview = Some(overview::texture(ctx, "overview", &d));
                }
                Err(e) => log::warn!("no overview: {e}"),
            }
        }
        if self.overview_dirty && self.overview_job.is_none() {
            self.overview_dirty = false;
            self.overview_job = Some(spawn_overview(ctx, &self.source, &self.displays));
        }
        if let Some(r) = self.stats_job.as_mut().and_then(Job::take) {
            self.stats_job = None;
            match r {
                Ok(stats) => self.stats_arrived(stats),
                Err(e) => log::warn!("no channel statistics: {e}"),
            }
        }
        if let Some((key, r)) = self
            .readout_job
            .as_mut()
            .and_then(|(k, j)| j.take().map(|r| (*k, r)))
        {
            self.readout_job = None;
            match r {
                Ok(t) => self.readout_tile = Some((key, t)),
                Err(e) => log::warn!("pixel readout: {e}"),
            }
        }
        if let Some(list) = self.assoc_job.as_mut().and_then(Job::take) {
            self.assoc_job = None;
            for (name, r) in list {
                match r {
                    Ok(d) => {
                        let t = overview::texture(ctx, &name, &d);
                        self.associated.push((name, t));
                    }
                    Err(e) => log::warn!("associated image {name}: {e}"),
                }
            }
        }
    }

    /// Say in `stats` when the slide is one without a dark background.
    fn mark_background(&self, stats: &mut [ChannelStats]) {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(uri) = &self.uri
            && patina_catalog::is_electron_microscopy(uri)
        {
            stats.iter_mut().for_each(|s| s.no_background = true);
        }
        #[cfg(target_arch = "wasm32")]
        let _ = stats;
    }

    /// Store statistics and, unless the displays were already changed, give
    /// every channel the Auto range, as QuPath does when an image opens.
    fn stats_arrived(&mut self, mut stats: Vec<ChannelStats>) {
        self.mark_background(&mut stats);
        if !self.displays_edited
            && let Some(pt) = self.pixel_type()
        {
            let mut d = self.displays.clone();
            for (c, st) in d.iter_mut().zip(&stats) {
                c.apply_preset(RangePreset::Auto, pt, Some(st));
            }
            self.set_displays(d);
        }
        self.stats = Some(stats);
    }

    /// The pixel under `cursor` (level-0 position) at `level`. Reads the tile
    /// in the background the first time; `values` is `None` until then.
    fn readout(&mut self, ctx: &egui::Context, cursor: Vec2, level: u32) -> Option<Readout> {
        let (key, col, row) = readout::locate(self.source.as_ref(), level, cursor.x, cursor.y)?;
        let values = match &self.readout_tile {
            Some((k, t)) if *k == key => readout::sample(t, col, row),
            _ => {
                // One read at a time, and only once the pointer rests: a
                // full-resolution tile with every channel is megabytes, so
                // reading one for each tile the pointer crosses would keep
                // the network (and, read synchronously, the page) busy.
                let (resting, rest_for) = ctx.input(|i| {
                    let t = i.pointer.time_since_last_movement();
                    // The desktop reads on a worker thread from local
                    // files, at once.
                    let rested = !cfg!(target_arch = "wasm32") || t >= READOUT_REST;
                    (rested && !i.pointer.any_down(), t)
                });
                if self.readout_job.is_none() {
                    if resting {
                        let s = self.source.clone();
                        let job = Job::spawn_async(ctx, move || async move {
                            readout::read_raw_async(s.as_ref(), key).await
                        });
                        self.readout_job = Some((key, job));
                    } else {
                        ctx.request_repaint_after(std::time::Duration::from_secs_f32(
                            (READOUT_REST - rest_for).max(0.02),
                        ));
                    }
                }
                None
            }
        };
        Some(Readout {
            x: cursor.x as u64,
            y: cursor.y as u64,
            level,
            values,
        })
    }

    fn jobs_pending(&self) -> bool {
        self.overview_job.is_some()
            || self.overview_dirty
            || self.assoc_job.is_some()
            || self.stats_job.is_some()
            || self.readout_job.is_some()
    }
}

fn spawn_overview(
    ctx: &egui::Context,
    source: &Arc<dyn TileSource>,
    displays: &[ChannelDisplay],
) -> Job<Result<Decoded, String>> {
    let (s, d) = (source.clone(), displays.to_vec());
    Job::spawn_async(ctx, move || async move {
        overview::build_overview_async(s.as_ref(), &d).await
    })
}

/// Seconds that part of the view may be unfinished before it is said: most
/// tiles are there sooner, and words that flash by say nothing.
const UNFINISHED_AFTER: f64 = 0.4;

/// Seconds the pointer rests before the pixel values under it are read.
const READOUT_REST: f32 = 0.25;

/// Rolling frame-time statistics for the status bar.
#[derive(Default)]
struct FrameStats {
    dts: VecDeque<f32>,
}

impl FrameStats {
    fn push(&mut self, dt: f32) {
        if self.dts.len() == 120 {
            self.dts.pop_front();
        }
        self.dts.push_back(dt);
    }

    fn mean_ms(&self) -> f32 {
        if self.dts.is_empty() {
            return 0.0;
        }
        self.dts.iter().sum::<f32>() / self.dts.len() as f32 * 1000.0
    }
}

/// `--bench`: pan at full resolution and count frames that showed a hole.
/// On a multichannel slide it then times channel toggles (the multiplex
/// gate: a toggle redraws in under 100 ms) and pans again with every
/// channel shown.
#[derive(Default)]
struct Bench {
    start: Option<f64>,
    dir: f64,
    dts: Vec<f32>,
    hole_frames: u32,
    done: bool,
    /// Multichannel phases after the first pan.
    phase: BenchPhase,
    /// Toggles still to time: (label, channel, visible).
    toggles: std::collections::VecDeque<(&'static str, usize, bool)>,
    /// The toggle being timed: label, when it was made, and whether the
    /// screen has caught up (timed at the frame after, once it is shown).
    pending: Option<(&'static str, std::time::Instant, bool)>,
    /// Redraw times in ms, and frames drawn meanwhile, by label.
    toggle_ms: Vec<(&'static str, f64, u32)>,
    pending_frames: u32,
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum BenchPhase {
    #[default]
    Pan,
    Toggles,
    /// Waiting for every channel's tiles before the second pan.
    AllLoading,
    PanAll,
}

const BENCH_SECONDS: f64 = 8.0;

fn print_pan(label: &str, dts: &[f32], hole_frames: u32) {
    let mut sorted = dts.to_vec();
    sorted.sort_by(f32::total_cmp);
    let n = sorted.len().max(1);
    let mean = sorted.iter().sum::<f32>() / n as f32;
    let p95 = sorted
        .get((n * 95 / 100).min(n - 1))
        .copied()
        .unwrap_or(0.0);
    let worst = sorted.last().copied().unwrap_or(0.0);
    println!(
        "{label}: {n} frames in {BENCH_SECONDS} s, mean {:.1} fps, mean {:.2} ms, p95 {:.2} ms, worst {:.2} ms, frames with blank tiles: {hole_frames}",
        1.0 / mean.max(1e-6),
        mean * 1000.0,
        p95 * 1000.0,
        worst * 1000.0,
    );
}

/// The toggles `--bench` times on a multichannel slide: hide and show
/// channels already on screen (no reads), then show channels not read yet.
fn toggle_plan(d: &[ChannelDisplay]) -> std::collections::VecDeque<(&'static str, usize, bool)> {
    let shown: Vec<usize> = (0..d.len()).filter(|&i| d[i].visible).collect();
    let hidden: Vec<usize> = (0..d.len()).filter(|&i| !d[i].visible).collect();
    let mut plan = std::collections::VecDeque::new();
    for k in 0..10 {
        if let Some(&c) = shown.get(k % shown.len().max(1)) {
            plan.push_back(("hide a shown channel", c, false));
            plan.push_back(("show it again", c, true));
        }
    }
    for &c in hidden.iter().take(10) {
        plan.push_back(("show a channel not read yet", c, true));
    }
    plan
}
/// Pan speed in screen points per second.
const BENCH_SPEED: f64 = 1200.0;

/// Everything commands can reach. Kept apart from the [`Registry`] so a
/// command can borrow it mutably while the registry is borrowed.
fn e_url(server: &str, servers: &crate::servers::Servers) -> String {
    servers
        .find(server)
        .map_or_else(|| server.to_owned(), |e| e.url.clone())
}

/// Detections summed up for the layer list: by source, and by class.
type DetSummary = Vec<analysis::DetLayer>;

/// Detections being fetched for `slide`; `result` fills in when they
/// arrive (`None` inside: the slide has none).
#[cfg(target_arch = "wasm32")]
type FetchedDetectionsWithPrint = Result<Option<(Vec<u8>, Option<String>)>, String>;

#[cfg(target_arch = "wasm32")]
struct PendingDetections {
    slide: String,
    /// For a slide that shows cells already: the fingerprint of those.
    again: Option<Option<String>>,
    /// Bytes read so far, and of how many where the server says.
    read: std::rc::Rc<std::cell::Cell<(u64, Option<u64>)>>,
    result: std::rc::Rc<std::cell::RefCell<Option<FetchedDetectionsWithPrint>>>,
}

/// The stored bytes, `None` when there are none.
#[cfg(target_arch = "wasm32")]
type FetchedDetections = Result<Option<Vec<u8>>, String>;

/// The list of genes counted in the cells of `slide`, on its way. The counts
/// themselves are read gene by gene, when somebody chooses one.
#[cfg(target_arch = "wasm32")]
struct PendingGenes {
    slide: String,
    result: std::rc::Rc<std::cell::RefCell<Option<FetchedDetections>>>,
}

/// The open slide's measurements, kept back until something needs them
/// (Explore, gating, the measurement table, a selected cell, or a
/// command): a read-only project's detections arrive as outlines alone,
/// and ORION's measurements are more than half of its cell file.
#[cfg(target_arch = "wasm32")]
struct PendingMeasurements {
    slide: String,
    url: String,
    /// Fills in once fetched; `None` until a fetch starts.
    result: Option<std::rc::Rc<std::cell::RefCell<Option<FetchedDetections>>>>,
}

/// The open slide's saved prediction layers, fetched asynchronously in the
/// browser build so the slide renders without waiting for them.
#[cfg(target_arch = "wasm32")]
struct FetchedPredictions {
    /// Every layer the slide has.
    all: Vec<patina_core::PredictionSummary>,
    /// Those that are new here, with their stored fingerprints.
    new: Vec<(patina_core::PredictionLayer, String)>,
}

#[cfg(target_arch = "wasm32")]
struct PendingPredictions {
    slide: String,
    /// The generations of the layers and of the kept sets of cells here when
    /// they were asked for.
    generation: (u64, u64),
    result: std::rc::Rc<std::cell::RefCell<Option<Result<FetchedPredictions, String>>>>,
}

pub(crate) struct State {
    ctx: egui::Context,
    history: history::History,
    /// When the open project slide's changes were last saved (egui time),
    /// for the status bar's "Saved".
    saved_at: Option<f64>,
    /// Annotation changes the store didn't take, until they are saved.
    unsaved: Option<Unsaved>,
    slide: Option<OpenSlide>,
    renderer: Option<TileRenderer>,
    /// Cell outlines kept on the GPU (see `outlines`).
    outlines: Option<crate::outlines::OutlineGpu>,
    adjust: DisplayAdjust,
    hidden: HashSet<Layer>,
    /// Detection panels the person had open that a slide without
    /// detections put away; they come back with the next detections (N14).
    put_away: Vec<Layer>,
    /// Detection sources and classes switched off in the layer list.
    det_filter: analysis::DetectionFilter,
    /// The set of cells being given another name in the panel.
    renaming_set: crate::cell_sets::Renaming,
    /// Annotations coloured by person, and whose are hidden.
    people: patina_core::people::PeopleView,
    /// Whether slide QC's outlines show, once someone has chosen.
    qc_outlines: Option<bool>,
    /// The layer list's detection counts, by detections generation: a
    /// slide can hold hundreds of thousands, too many to count per frame.
    det_summary: Option<((u64, usize), DetSummary)>,
    /// The open layer details' record, and what it was computed from (layer
    /// id, detections generation and size, annotations generation).
    layer_info: Option<((String, u64, usize, u64), Value)>,
    /// Last canvas rect in points, and the display scale.
    screen: Rect,
    /// How much of the canvas's edges is covered: by a page's own panels
    /// (`view.insets`), and by the cards floating over the canvas this
    /// frame. `[left, top, right, bottom]` in points.
    insets: [f64; 4],
    /// [`Self::insets`] as given: with a series beside the slide the canvas
    /// is shared, and `insets` is the slide's part of these.
    page_insets: [f64; 4],
    cover: [f64; 4],
    /// The selected annotation's card covers this much on the right. Kept
    /// apart so that selecting a shape does not refit the slide, while
    /// going to one still lands beside the card.
    cover_details: f64,
    /// What gives way where the cards don't fit side by side.
    squeeze: workspace::Squeeze,
    /// The task chosen, for those nothing else tells apart: Look,
    /// Annotate and Cells.
    task: crate::nav::Mode,
    /// The project's slides show along the bottom.
    strip: bool,
    /// The first layout has been made: a window too narrow for the card
    /// and the slide side by side starts with the card folded.
    laid_out: bool,
    ppp: f64,
    frame: u64,
    want_open_file: bool,
    want_open_folder: bool,
    /// A series source still listing its series (a fetch in the browser).
    series_pending: Option<Box<crate::series::PendingSeries>>,
    /// Why the scan last asked for could not be opened.
    series_failed: Option<String>,
    /// How the open series shares the canvas with an open slide, and
    /// whether opening one leaves the other open (`series.open` with
    /// `show`; only in shell mode).
    series_show: crate::series::Show,
    /// The project the open series was opened from; none for one from disk.
    series_project: Option<String>,
    /// Its project's findings, where a server has them.
    #[cfg(not(target_arch = "wasm32"))]
    scan_findings: Option<scan_findings::ScanFindings>,
    series_keep: bool,
    /// What the wheel, a drag and a swipe do over any series opened here.
    series_gestures: crate::series::Gestures,
    /// How scans were left, for going back to them.
    series_left: crate::series_left::AsLeft,
    /// The window of the CT left for the next one, for it to be shown alike.
    series_greys: Option<crate::series::Greys>,
    /// Where the series and the slide were drawn last frame, for a page
    /// putting its controls beside each.
    series_rect: Option<Rect>,
    /// What scrolling over a slide does, if not left to what scrolls.
    slide_scroll: Option<patina_api::SlideScroll>,
    /// The fills picked for a hidden background.
    fills: crate::blackout::Fills,
    /// Draw the canvas alone ([`StartOptions::shell`]).
    shell: bool,
    /// A radiology series in the slice viewer, shown instead of a slide.
    series: Option<crate::series::SeriesView>,
    url_dialog: Option<String>,
    notice: Option<Notice>,
    /// Slides already said to be sent back ([`State::tell_sent_back`]).
    told_sent_back: std::collections::HashSet<String>,
    /// The active canvas tool and the shape being drawn.
    tool: Tool,
    draw: Interaction,
    /// Selection mode: drawing tools select instead of draw.
    selection_mode: bool,
    /// Tiles the wand has read during the current stroke.
    wand: WandReader,
    /// The properties dialog, when open.
    props: Option<PropsDraft>,
    want_import: bool,
    want_export: bool,
    /// Text to put on the clipboard this frame.
    clipboard: Option<String>,
    /// The last text this app put on the clipboard, for Paste where the
    /// system clipboard can't be read (the browser, Linux).
    copied: Option<String>,
    /// The Mac pasteboard's change count when `copied` was set: until it
    /// moves on, nothing newer is there.
    #[cfg(target_os = "macos")]
    copied_at: i64,
    /// Who is running the current command.
    actor: Source,
    user: String,
    log: ActionLog,
    /// What was shown, exported and done here, kept after Patina quits.
    #[cfg(not(target_arch = "wasm32"))]
    access: Option<crate::access::Access>,
    /// The channel the histogram shows: the last one changed or clicked.
    selected_channel: usize,
    /// Narrows the channel list by name, for slides with many channels.
    channel_filter: String,
    /// What `channels.clean-names` says of the open slide, while its window
    /// is open.
    names_window: Option<Value>,
    /// The pixel under the cursor, refreshed every frame.
    readout: Option<Readout>,
    /// The open project, with its browser.
    project: Option<crate::project::Session>,
    /// The other session, while a slide of the Data catalog is open by
    /// itself over a project: one of the two is `project`, by what the
    /// person is looking at, and one is here.
    aside: Option<crate::project::Session>,
    /// A project dialog to show (`new`, `open`, `add-slides`, ...).
    project_dialog: Option<String>,
    /// See [`StartOptions::config_dir`].
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    config_dir: Option<std::path::PathBuf>,
    /// Slide files opened outside a project, newest first.
    recent_slides: Vec<String>,
    /// The slide library, when there is a settings folder.
    library: Option<crate::project::Library>,
    /// The name being typed for a new project in the library.
    new_project: Option<String>,
    /// Making a project to keep patient data in.
    #[cfg(not(target_arch = "wasm32"))]
    clinical_project: Option<clinical_project::ClinicalProject>,
    /// Detectors from the registry.
    detectors: Vec<Arc<dyn Detector>>,
    /// The detection running in the background.
    analysis: Option<AnalysisRun>,
    /// The outcome of the last detection, for `analysis.status`.
    last_analysis: Value,
    /// Analysis running on the open slide's server.
    server_job: Option<crate::server_analysis::ServerJob>,
    /// A library run's automatic steps, going on in the background.
    #[cfg(not(target_arch = "wasm32"))]
    local_run: Option<crate::local_workflows::Job>,
    /// The detectors of the open project's server, by server URL.
    server_detectors: Option<(String, Vec<Arc<dyn Detector>>)>,
    /// Outlining the anatomy on a scan.
    #[cfg(not(target_arch = "wasm32"))]
    anatomy: anatomy::Anatomy,
    /// Measuring outlined structures on a scan.
    #[cfg(not(target_arch = "wasm32"))]
    features: features::Features,
    #[cfg(not(target_arch = "wasm32"))]
    methods: methods::Methods,
    /// The cell detection dialog, when open.
    analysis_dialog: Option<DetectDraft>,
    /// A detection file dialog to show (`export-csv`, ...).
    analysis_file: Option<String>,
    /// The measurement table's view options.
    table: TableUi,
    /// The model download running in the background.
    #[cfg(not(target_arch = "wasm32"))]
    download: Option<crate::models::Download>,
    /// The outcome of the last model download.
    last_download: Value,
    /// The Download models dialog, when open.
    #[cfg(not(target_arch = "wasm32"))]
    models_dialog: Option<crate::models::ModelsDraft>,
    /// Signed-in servers and `patina serve`'s.
    servers: crate::servers::Servers,
    /// The sign-in dialog, when open.
    sign_in: Option<SignInDraft>,
    /// The start screen's chosen source: `None` for this computer, else a
    /// server's URL.
    start_source: Option<String>,
    /// The Workflows section's windows.
    workflow_windows: crate::workflows_ui::Windows,
    /// The rail's place, Home and Work, and back and forward.
    nav: crate::nav::Nav,
    /// What the open project's tabs show beyond the project itself.
    project_tabs: crate::project_tabs::TabData,
    /// ⌘K: find a command.
    palette: Option<crate::palette::Palette>,
    /// The Action log window is open.
    log_open: bool,
    /// The Help panel: `Some(true)` shows Getting around, `Some(false)`
    /// the page for what is shown.
    help: Option<bool>,
    #[cfg(not(target_arch = "wasm32"))]
    pixel_dialog: Option<crate::pixels::Dialog>,
    #[cfg(not(target_arch = "wasm32"))]
    slide_qc: crate::qc_ui::SlideQc,
    #[cfg(not(target_arch = "wasm32"))]
    trident: crate::trident::Trident,
    /// Slurm clusters reached over SSH, and what runs on them.
    #[cfg(not(target_arch = "wasm32"))]
    clusters: crate::clusters::Clusters,
    #[cfg(not(target_arch = "wasm32"))]
    figures: crate::figure::Figures,
    /// The open server slide's annotations as last accepted, to undo
    /// changes the user's access does not allow.
    ann_baseline: Option<(u64, Vec<patina_core::Annotation>)>,
    /// Automation (`agent` or `script`) changed the open slide's
    /// annotations since the last save; the next save says so, and the
    /// server records it with the revision (N62).
    ann_via: Option<&'static str>,
    /// Live sync of a server slide's annotations: the check of the stored
    /// revision in flight (slide, revision), and when the last one started.
    ann_poll: Option<crate::loader::Job<Option<(String, u64)>>>,
    ann_poll_at: f64,
    /// The server said the open slide's annotations changed: look now.
    ann_pushed: bool,
    /// An agent may move the person's view, slide and place (Notes panel,
    /// "Follow"); off, where it looks only shows as its focus box.
    follow_agent: bool,
    /// Follow started off ([`StartOptions::agents_ask`]).
    agents_ask: bool,
    /// Someone is at the window ([`StartOptions::attended`]).
    attended: bool,
    /// The card asking whether an agent may move the screen.
    asking: Option<crate::ask::Ask>,
    /// The person let the agent go somewhere: how many more seconds its
    /// moves are part of getting there (infinite until it arrives).
    let_move: Option<f64>,
    /// How often an agent has opened something or gone to another place, so
    /// a page around the browser build goes along.
    agent_went: u64,
    /// Live sync of the open server slide's agent notes, like `ann_poll`:
    /// the stored note set when it is newer than ours.
    notes_poll: Option<crate::loader::Job<Option<NotesFound>>>,
    /// Who else is on the open server slide, while it is on screen.
    #[cfg(not(target_arch = "wasm32"))]
    here: Option<crate::here::Here>,
    /// While following one of them: the view shown for them, on the canvas
    /// it was made for.
    #[cfg(not(target_arch = "wasm32"))]
    follows: Option<(Viewport, Rect, Rect)>,
    notes_poll_at: f64,
    notes_pushed: bool,
    unsent_notes: crate::notes::UnsentBySlide,
    /// Phase 7: more panes, links, registrations, overlay and lens.
    compare: compare::CompareState,
    #[cfg(not(target_arch = "wasm32"))]
    alignments: alignments::Alignments,
    #[cfg(not(target_arch = "wasm32"))]
    guides: guide::Guides,
    /// The cells of a Xenium or Visium HD run on their way to its image.
    #[cfg(not(target_arch = "wasm32"))]
    xenium: Option<crate::genes::Reading>,
    /// Ask for a Xenium run's folder in the next frame.
    #[cfg(not(target_arch = "wasm32"))]
    ask_xenium: bool,
    /// Ask for a Visium HD run's folder in the next frame.
    #[cfg(not(target_arch = "wasm32"))]
    ask_visium_hd: bool,
    /// The Xenium run that the open slide is of, looked up once a slide.
    #[cfg(not(target_arch = "wasm32"))]
    xenium_run: Option<(crate::trident::Key, Option<patina_analysis::xenium::Folder>)>,
    /// The dataset and the run that the open slide is, looked up once a slide.
    #[cfg(not(target_arch = "wasm32"))]
    catalog_run: Option<(crate::trident::Key, Option<(String, String)>)>,
    /// The Visium HD run beside the open H&E slide, looked up once a slide.
    #[cfg(not(target_arch = "wasm32"))]
    visium_hd_run: Option<(
        crate::trident::Key,
        Option<patina_analysis::visium_hd::Folder>,
    )>,
    /// The transcripts shown as points.
    #[cfg(not(target_arch = "wasm32"))]
    transcripts: crate::transcripts::Shown,
    /// The compartment measurement running in the background.
    measure: Option<crate::multiplex_ui::MeasureRun>,
    /// An embedding (UMAP) running in the background: the job, what it is
    /// for (without its input matrix), and the slide it belongs to.
    embed: Option<EmbedRun>,
    /// The browser build: the open slide's detections, still on their way
    /// from the server, so the slide shows without waiting for them.
    #[cfg(target_arch = "wasm32")]
    pending_detections: Option<PendingDetections>,
    /// Cells saved elsewhere, on their way here.
    #[cfg(not(target_arch = "wasm32"))]
    cells_read: Option<cells_elsewhere::Reading>,
    #[cfg(target_arch = "wasm32")]
    pending_genes: Option<PendingGenes>,
    #[cfg(target_arch = "wasm32")]
    pending_measurements: Option<PendingMeasurements>,
    #[cfg(target_arch = "wasm32")]
    pending_predictions: Option<PendingPredictions>,
    /// When the slide's prediction layers were last looked up.
    #[cfg(target_arch = "wasm32")]
    predictions_poll_at: f64,
    /// The measure dialog, when open.
    measure_dialog: Option<crate::multiplex_ui::MeasureDraft>,
    /// The gating panel's view state.
    gating_ui: crate::multiplex_ui::GatingUi,
    explore_ui: crate::explore_ui::ExploreUi,
    spatial_ui: crate::spatial_ui::SpatialUi,
    groups_ui: crate::groups_ui::GroupsUi,
    /// The channel lens.
    lens: crate::lens::Lens,
    /// Viewer choices kept between sessions (the overview's corner).
    prefs: crate::prefs::Prefs,
    /// Messages on screen, newest last.
    toasts: crate::toasts::Toasts,
    /// The open reader study and the case being read.
    #[cfg(not(target_arch = "wasm32"))]
    study: Option<crate::study::StudySession>,
    /// The public datasets window and its resolved locks.
    #[cfg(not(target_arch = "wasm32"))]
    catalog: crate::catalog::CatalogPanel,
    /// The review queue being worked through, with the panel's note draft.
    review: Option<patina_api::ReviewSession>,
    review_note: ReviewNote,
    /// Review mode, while the person works through a workflow's cases
    /// ([`crate::review_mode`]).
    review_mode: Option<crate::review_mode::ReviewMode>,
    /// Every slide of the open case on one screen, over the slide
    /// ([`crate::case_view`]); only in review mode.
    case_view: Option<crate::case_view::CaseView>,
    /// The right-hand panel's width last frame, so messages keep clear of
    /// the decision sheet.
    side_width: f32,
    /// Where the overview map sat on the canvas last frame, if shown.
    overview_screen: Option<Rect>,
    /// Counts slides opened, so the decision sheet's sections fold afresh
    /// each time a slide opens but not while it is being answered.
    sheet_epoch: u64,
    /// The real metadata values of the open slide's PHI findings, for the
    /// person reviewing: (slide id, location -> value). Read once per slide.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    sheet_values: std::cell::RefCell<Option<(String, std::collections::BTreeMap<String, String>)>>,
    /// The frame being drawn is for an agent's picture of the window: real
    /// PHI values are masked and label and macro images covered, as in
    /// everything else an agent can read.
    for_agent: bool,
}

/// The PHI check's findings for a slide in the review panel: what it
/// found and where, masked as stored.
#[cfg(not(target_arch = "wasm32"))]
fn phi_findings(ui: &mut egui::Ui, slide: &patina_core::Slide) {
    use patina_phi::record;
    let Some(report) = record::stored_report(slide) else {
        ui.weak("Not checked for PHI (Review > Check for PHI)");
        return;
    };
    let n = report.findings.len();
    if n == 0 {
        ui.label("PHI check: nothing flagged");
        return;
    }
    let title = format!(
        "PHI check: {n} item{} to review, {} high risk",
        if n == 1 { "" } else { "s" },
        report.high()
    );
    egui::CollapsingHeader::new(title)
        .id_salt("phi-findings")
        .default_open(true)
        .show(ui, |ui| {
            const SHOWN: usize = 12;
            for f in report.findings.iter().take(SHOWN) {
                let sev = format!("{:?}", f.severity).to_lowercase();
                let colour = match f.severity {
                    patina_phi::Severity::High => crate::theme::tokens::WARNING,
                    _ => ui.visuals().text_color(),
                };
                ui.horizontal_wrapped(|ui| {
                    ui.colored_label(colour, &f.kind)
                        .on_hover_text(format!("{sev}: {}", f.location));
                    if let Some(x) = &f.excerpt {
                        ui.weak(x);
                    }
                    if f.repeats > 1 {
                        ui.weak(format!("×{}", f.repeats));
                    }
                });
            }
            if n > SHOWN {
                ui.weak(format!(
                    "and {} more (phi.report lists them all)",
                    n - SHOWN
                ));
            }
            let boxes = report.regions.iter().filter(|r| r.image == "slide").count();
            if boxes > 0 {
                ui.weak(format!(
                    "{boxes} Candidate box{} on the slide mark{} writing or ink",
                    if boxes == 1 { "" } else { "es" },
                    if boxes == 1 { "s" } else { "" }
                ));
            }
        });
}

/// An associated image (label, macro), as wide as the panel.
#[cfg(not(target_arch = "wasm32"))]
fn associated_image(ui: &mut egui::Ui, tex: &egui::TextureHandle, for_agent: bool) {
    let w = ui.available_width();
    let size = tex.size_vec2();
    slide_photo(ui, tex, size * (w / size.x.max(1.0)), for_agent);
}

/// A label or macro image at `size`; in a picture for an agent, a plain box
/// of the same size, since these can show a name or an accession number.
fn slide_photo(ui: &mut egui::Ui, tex: &egui::TextureHandle, size: egui::Vec2, for_agent: bool) {
    if !for_agent {
        ui.image((tex.id(), size));
        return;
    }
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    ui.painter()
        .rect_filled(rect, 2.0, ui.visuals().faint_bg_color);
    ui.put(
        rect,
        egui::Label::new(egui::RichText::new("Covered for agents").small().weak()),
    );
}

/// The control that withdraws a sign-off: a button, and once it is pressed
/// a field for the reason.
#[cfg(not(target_arch = "wasm32"))]
fn withdraw_controls(
    ui: &mut egui::Ui,
    slide: &patina_core::Slide,
    run: &mut Option<(&'static str, Value)>,
) {
    // The reason so far, for this sign-off only; None until asked for.
    let at = patina_core::review::pair(slide, patina_core::review::KEY_AT);
    let id = ui.make_persistent_id(("withdraw-sign-off", &slide.id, at));
    let reason: Option<String> = ui.data(|d| d.get_temp(id)).flatten();
    let Some(mut reason) = reason else {
        if ui.button("Withdraw sign-off…").clicked() {
            ui.data_mut(|d| d.insert_temp(id, Some(String::new())));
        }
        ui.weak("Changing an answer also ends the sign-off, and the record says so.");
        return;
    };
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.strong("Withdraw this sign-off?");
        ui.weak("The answers stay, and the slide waits for a new sign-off. The record keeps the sign-off, who withdrew it and the reason.");
        if has_copy(slide) {
            ui.colored_label(crate::theme::tokens::WARNING, COPY_STAYS);
        }
        let l = ui.label("Reason");
        ui.add(
            egui::TextEdit::multiline(&mut reason)
                .desired_rows(2)
                .desired_width(f32::INFINITY),
        )
        .labelled_by(l.id);
        let mut kept = Some(reason.clone());
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(!reason.trim().is_empty(), egui::Button::new("Withdraw sign-off"))
                .on_disabled_hover_text("Write the reason first")
                .clicked()
            {
                *run = Some(("review.withdraw", serde_json::json!({ "reason": reason })));
            }
            if ui.button("Keep sign-off").clicked() {
                kept = None;
            }
        });
        ui.data_mut(|d| d.insert_temp(id, kept));
    });
}

#[cfg(not(target_arch = "wasm32"))]
const COPY_STAYS: &str = "The de-identified copy already made stays in the project. Don't share it until this slide is signed off again.";

#[cfg(not(target_arch = "wasm32"))]
fn has_copy(slide: &patina_core::Slide) -> bool {
    patina_core::review::pair(slide, patina_core::review_sheet::KEY_COPY_SLIDE)
        .is_some_and(|c| !c.is_empty())
}

/// The sign-offs that were withdrawn, with the reason for each.
#[cfg(not(target_arch = "wasm32"))]
fn withdrawn_lines(
    ui: &mut egui::Ui,
    slide: &patina_core::Slide,
    sheet: &patina_core::review_sheet::Sheet,
) {
    let Some((last, earlier)) = sheet.withdrawn.split_last() else {
        return;
    };
    let open = sheet.signed_off.is_none();
    for w in earlier {
        ui.weak(format!("{} Reason: {}", w.text(), w.reason));
    }
    if open {
        ui.horizontal_wrapped(|ui| {
            ui.label(
                crate::icons::icon(crate::icons::WARNING).color(crate::theme::tokens::WARNING),
            );
            ui.colored_label(crate::theme::tokens::WARNING, "Sign-off withdrawn");
        });
        ui.label(format!("{} Reason: {}", last.text(), last.reason));
        if has_copy(slide) {
            ui.label(COPY_STAYS);
        }
    } else {
        ui.weak(format!("{} Reason: {}", last.text(), last.reason));
    }
}

/// "2026-12-14 10:00" from an RFC 3339 time.
#[cfg(not(target_arch = "wasm32"))]
fn short_time(at: &str) -> String {
    let t = at.replace('T', " ");
    t.chars().take(16).collect()
}

/// The review panel's note field, and the slide it was loaded for.
#[derive(Default)]
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
struct ReviewNote {
    slide: Option<String>,
    text: String,
}

/// The sign-in dialog's fields.
#[derive(Default, Clone)]
pub struct SignInDraft {
    pub url: String,
    pub login: String,
    pub password: String,
    pub error: Option<String>,
    /// What the server offers (`server.sign-in-methods`), for `checked`.
    pub methods: Option<Value>,
    pub checked: String,
}

/// What [`State::merge_run`] did.
struct MergedRun {
    /// How many cells were added.
    added: usize,
    /// The set they went into, as it was.
    before: patina_core::Detections,
    /// The set kept of another model's cells, if there were any.
    kept: Vec<cell_sets::SetChange>,
    /// Why the cells were not saved, if so.
    unsaved: Option<String>,
}

impl State {
    /// Open a slide of the project in the first pane, whoever the slides
    /// beside it are of.
    fn open_in_first_pane(&mut self, slide: &str) -> Result<(), String> {
        self.stop_drawing();
        self.sheet_epoch += 1;
        let p = self.project.as_ref().ok_or("no project is open")?;
        let (store, id) = (p.store.clone(), p.id.clone());
        // Where nothing is saved back, measurements can wait until wanted.
        let read_only = !p.access.allows(patina_core::Action::Annotate);
        let slide = slide.to_owned();
        let record =
            crate::loader::block_on(store.get_slide(&id, &slide)).map_err(|e| e.to_string())?;
        // Every read before any error counts, and before anything changes:
        // in the browser this runs again until all their replies are here
        // (`http::deferring`), so they are started together.
        let source = p.open_slide(&record.uri);
        let saved = crate::loader::block_on(store.load_annotations(&id, &slide));
        let display = crate::loader::block_on(store.load_display(&id, &slide)).unwrap_or(None);
        let notes = crate::loader::block_on(store.load_notes(&id, &slide));
        let source = source.map_err(|e| format!("Could not open {}: {e}", record.name))?;
        let mut unread = false;
        let saved = match saved {
            // With no edits to lose, the slide opens without them. A reply
            // still on its way is not a failure.
            Err(e) if read_only && !e.to_string().contains(patina_remote::http::WAITING) => {
                log::warn!("annotations of {}: {e}", record.name);
                unread = true;
                patina_core::AnnotationSet::empty()
            }
            saved => saved.map_err(|e| e.to_string())?,
        };
        // The browser fetches detections after the slide shows: the page
        // would otherwise wait on them with nothing drawn.
        #[cfg(target_arch = "wasm32")]
        let (later, values_url) = {
            use patina_core::DetectionPart;
            let part = if read_only {
                DetectionPart::Outlines
            } else {
                DetectionPart::All
            };
            let values = read_only
                .then(|| store.detections_url(&id, &slide, DetectionPart::Values))
                .flatten();
            (store.detections_url(&id, &slide, part), values)
        };
        #[cfg(not(target_arch = "wasm32"))]
        let later: Option<String> = None;
        let detections = match later {
            Some(_) => None,
            None => crate::loader::block_on(store.read_detections(&id, &slide))
                .map_err(|e| format!("Could not read detections: {e}"))?,
        };
        self.open_source(source);
        let s = self.slide.as_mut().expect("just opened");
        s.uri = Some(record.uri.clone());
        let others = self.project.as_ref().map_or(&[][..], |p| &p.slides);
        s.apply_record(&record, others);
        let features = &saved.features;
        if features["features"]
            .as_array()
            .is_some_and(|f| !f.is_empty())
        {
            let (anns, classes) = patina_core::geojson::parse(features)?;
            s.annotations.load(anns, classes);
        }
        if let Some(d) = detections {
            s.detections = d;
            s.follow_names();
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Ok(summaries) = crate::loader::block_on(store.list_predictions(&id, &slide)) {
            s.cell_sets.follow(&summaries);
            for sum in summaries.into_iter().filter(|s| s.kind != "cells") {
                match crate::loader::block_on(store.load_prediction(&id, &slide, &sum.id)) {
                    Ok(Some(bytes)) => match patina_core::PredictionLayer::decode(&bytes) {
                        Ok(layer) => {
                            s.predictions.absorb(layer, sum.fingerprint);
                        }
                        Err(e) => {
                            log::warn!("could not decode prediction layer {}: {e}", sum.id);
                        }
                    },
                    Ok(None) => {}
                    Err(e) => {
                        log::warn!("could not load prediction layer {}: {e}", sum.id);
                    }
                }
            }
        }
        match notes {
            Ok(Some(json)) => match patina_core::notes::NoteSet::decode(&json) {
                Ok(set) => s.notes.set = set,
                Err(e) => s.notes.unsaved = Some(format!("Could not read this slide's notes: {e}")),
            },
            Ok(None) | Err(patina_core::PatinaError::Unsupported(_)) => {}
            Err(e) => s.notes.unsaved = Some(format!("Could not read this slide's notes: {e}")),
        }
        let generation = s.annotations.edits();
        let saved_detections = s.detections.generation();
        s.annotations_unread = unread;
        // The page around the browser build says it beside its own button.
        #[cfg(not(target_arch = "wasm32"))]
        if saved.others_hidden {
            let now = self.ctx.input(|i| i.time);
            self.toasts.push(
                Notice::news(
                    "This project is read independently: others' annotations and notes on this \
                     slide are hidden until you finish it. Say that you have under Annotate or in Notes.",
                ),
                now,
            );
        }
        if unread {
            let now = self.ctx.input(|i| i.time);
            self.toasts.push(
                Notice::error(
                    "This slide's annotations could not be loaded. Open it again to retry.",
                ),
                now,
            );
        }
        self.fit_detection_panels(true);
        let restored = display.is_some();
        self.apply_display(display);
        let saved_display = self.display_settings();
        // A slide opened outside a project comes back as it was left. Say
        // so when that differs from a fresh open (channels hidden or
        // recoloured), or the image can look broken.
        if restored
            && self.project.as_ref().is_some_and(|p| p.library_view)
            && let Some(s) = &self.slide
        {
            let fresh = ChannelDisplay::defaults(&s.info().channels);
            let changed = s
                .displays
                .iter()
                .zip(&fresh)
                .any(|(a, b)| a.visible != b.visible || a.color != b.color);
            if changed {
                let now = self.ctx.input(|i| i.time);
                self.toasts.push(Notice::news("Restored this slide's channel settings from last time. View > Reset channels starts afresh."),
                    now);
            }
        }
        self.ann_via = None;
        if let Some(u) = &mut self.unsaved {
            u.lost = true;
        }
        if let Some(p) = &mut self.project {
            p.open = Some(crate::project::OpenEntry {
                slide: slide.clone(),
                revision: saved.revision,
                saved_generation: generation,
                saved_features: features_of(&self.slide.as_ref().expect("open").annotations),
                saved_detections,
                saved_display,
                dirty_since: None,
                retry_at: None,
                refused_generation: None,
                detections_fingerprint: {
                    let d = &self.slide.as_ref().expect("open").detections;
                    (p.is_remote() && !d.is_empty())
                        .then(|| patina_core::Detections::fingerprint(&d.encode()))
                },
                detections_replaced: false,
                was_here: false,
            });
            p.browser = false;
            p.selection = vec![slide.clone()];
        }
        #[cfg(target_arch = "wasm32")]
        {
            self.pending_predictions = self
                .project
                .as_ref()
                .map(|p| self.fetch_predictions(p.store.clone(), p.id.clone(), slide.clone()));
            self.pending_measurements =
                later
                    .as_ref()
                    .and(values_url)
                    .map(|url| PendingMeasurements {
                        slide: slide.clone(),
                        url,
                        result: None,
                    });
            self.pending_detections = later.map(|url| self.fetch_detections(slide, url));
        }
        #[cfg(not(target_arch = "wasm32"))]
        let _ = (later, slide);
        // For the server's home page ("Continue", "Recent slides"); a
        // failure here is not the person's problem.
        // The browser sends it in the background, as nothing waits on it.
        #[cfg(target_arch = "wasm32")]
        if let Some(p) = &self.project
            && let Some(o) = &p.open
        {
            let (store, id, slide) = (p.store.clone(), p.id.clone(), o.slide.clone());
            wasm_bindgen_futures::spawn_local(async move {
                if let Err(e) = store.slide_opened(&id, &slide).await {
                    log::debug!("could not record the open: {e}");
                }
            });
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(p) = &self.project
            && let Some(o) = &p.open
            && let Err(e) = crate::loader::block_on(p.store.slide_opened(&p.id, &o.slide))
        {
            log::debug!("could not record the open: {e}");
        }
        self.ann_baseline = None;
        self.guard_annotations();
        Ok(())
    }

    /// The open project slide, as the project lists it.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    fn open_project_slide_ref(&self) -> Option<&patina_core::Slide> {
        let p = self.project.as_ref()?;
        let id = &p.open.as_ref()?.slide;
        p.slides.iter().find(|s| &s.id == id)
    }

    /// What to call the open slide on screen: its name in the project, else
    /// the image's own, which for a slide in a bucket can be a code.
    fn open_slide_name(&self) -> Option<String> {
        self.name_on_canvas(compare::OnCanvas::Pane(0))
    }

    /// The PHI decision sheet for `slide` (the open project slide), when
    /// the PHI check has seen it and it calls for one: it is in a running
    /// review, tagged for review, flagged, or already answered. In review
    /// mode a slide still to be checked has one too, to offer the check.
    #[cfg(not(target_arch = "wasm32"))]
    fn open_sheet(&self, slide: &patina_core::Slide) -> Option<patina_core::review_sheet::Sheet> {
        use patina_core::project::{KEY_PHI_CHECK, KEY_PHI_REPORT, SOURCE_PHI};
        use patina_core::review_sheet as sheet;
        let phi = |key: &str| {
            slide
                .metadata
                .iter()
                .find(|kv| kv.source == SOURCE_PHI && kv.key == key)
                .map(|kv| kv.value.as_str())
        };
        // In review mode every checked slide of a PHI review case is signed
        // off, findings or none ("de-identified as it stands"). A slide
        // the mode holds only for another workflow (slide QC) shows that
        // workflow's check instead.
        let in_mode = |phi: bool| {
            self.review_mode.as_ref().is_some_and(|m| {
                m.cases.iter().any(|e| {
                    e.item.template.is_empty() == phi
                        && e.item.case.slides.iter().any(|s| s.id == slide.id)
                })
            })
        };
        if in_mode(false) && !in_mode(true) {
            return None;
        }
        // Not checked yet: in a PHI review case the sheet says so and
        // offers the check, as the case can't be finished without it.
        // Elsewhere there is no sheet until the slide is checked.
        if phi(KEY_PHI_REPORT).is_none()
            && (!in_mode(true) || patina_core::review::pair(slide, sheet::KEY_OUTCOME).is_some())
        {
            return None;
        }
        let wanted = self.review.is_some()
            || self.review_mode.is_some()
            || phi(KEY_PHI_CHECK) == Some("flagged")
            || slide.tags.iter().any(|t| t == crate::review::DEFAULT_TAG)
            || patina_core::review::pair(slide, sheet::KEY_ITEMS).is_some()
            || patina_core::review::pair(slide, sheet::KEY_OUTCOME).is_some()
            // A sign-off that was withdrawn or sent back, also on a slide
            // with nothing found: the reason is on the sheet.
            || patina_core::review::pair(slide, sheet::KEY_WITHDRAWN).is_some()
            || sheet::second_check_of(slide).is_some();
        if !wanted {
            return None;
        }
        // Imported Candidate boxes are marks too, and Redact shapes are
        // blacked out in a copy; the viewer holds the live set.
        let features: Vec<Value> = self
            .slide
            .as_ref()
            .map(|s| {
                s.annotations
                    .all()
                    .iter()
                    .filter(|a| {
                        a.class.as_deref().is_some_and(|c| {
                            c == crate::review::CANDIDATE_CLASS
                                || c.eq_ignore_ascii_case(patina_core::review::REDACT_CLASS)
                        })
                    })
                    // Whole, as the store has them: a copy's blackouts are
                    // read off their shapes.
                    .map(|a| patina_core::geojson::to_feature(a, s.annotations.classes()))
                    .collect()
            })
            .unwrap_or_default();
        // Out of date by the rules of the store that checks the slide.
        let rules = self.project.as_ref().and_then(|p| p.store.phi_rules());
        Some(sheet::build_under(
            slide,
            &serde_json::json!({ "features": features }),
            rules.as_ref(),
        ))
    }

    /// The real values of the slide's flagged metadata fields, by location,
    /// for the person at the desk: read from the slide's file on this
    /// computer, or asked of the server (which audits it). Agents never get
    /// these: `review.sheet` builds its sheet without them.
    #[cfg(not(target_arch = "wasm32"))]
    fn sheet_values(
        &self,
        slide: &patina_core::Slide,
    ) -> std::collections::BTreeMap<String, String> {
        if let Some((id, v)) = &*self.sheet_values.borrow()
            && id == &slide.id
        {
            return v.clone();
        }
        let mut values = std::collections::BTreeMap::new();
        let path = std::path::Path::new(&slide.uri);
        if path.exists() {
            let (_, items) = patina_phi::inventory::scan(path);
            for i in items {
                if let Some(t) = i.value.text() {
                    values.insert(i.location.clone(), t.to_owned());
                }
            }
        } else if let Some(p) = self.project.as_ref() {
            match crate::loader::block_on(p.store.phi_values(&p.id, &slide.id)) {
                Ok(v) => values = v,
                Err(e) => log::info!("PHI values for {}: {e}", slide.name),
            }
        }
        *self.sheet_values.borrow_mut() = Some((slide.id.clone(), values.clone()));
        values
    }

    /// Does the open slide show the review panel without a running review?
    #[cfg(not(target_arch = "wasm32"))]
    fn sheet_wanted(&self) -> bool {
        self.open_project_slide_ref()
            .is_some_and(|s| self.open_sheet(s).is_some())
    }

    #[cfg(target_arch = "wasm32")]
    fn sheet_wanted(&self) -> bool {
        false
    }

    /// On-slide labels for the decision sheet's marks: "4.2 Pen mark", with
    /// a tick once answered, so the slide and the panel number them alike.
    #[cfg(not(target_arch = "wasm32"))]
    fn sheet_labels(&self) -> std::collections::HashMap<String, String> {
        let Some(slide) = self.open_project_slide_ref() else {
            return Default::default();
        };
        let Some(sheet) = self.open_sheet(slide) else {
            return Default::default();
        };
        sheet
            .items
            .iter()
            .filter_map(|i| {
                let id = i.annotation.clone()?;
                let done = match i.answer {
                    Some(a) => format!(" · {}", a.short()),
                    None => String::new(),
                };
                Some((id, format!("{} {}{done}", i.number(&sheet), i.title)))
            })
            .collect()
    }

    #[cfg(target_arch = "wasm32")]
    fn sheet_labels(&self) -> std::collections::HashMap<String, String> {
        Default::default()
    }

    fn open_source(&mut self, source: Arc<dyn TileSource>) {
        self.stop_drawing();
        self.close_slide_behind();
        self.project_autosave(f64::INFINITY, true);
        if let Some(p) = &mut self.project {
            p.open = None;
            p.browser = false;
        }
        self.notice = None;
        // A slide opened from Home or Work is shown at once.
        self.nav.home = false;
        self.nav.work = false;
        if let Some(r) = &mut self.renderer {
            r.clear();
        }
        self.names_window = None;
        self.slide = Some(OpenSlide::new(source, &self.ctx));
        if !self.series_keep {
            self.series = None;
            self.series_pending = None;
        } else if self.series_show == crate::series::Show::Only {
            // The slide just opened is what to look at.
            self.show_series_as(crate::series::Show::Hidden);
        }
        self.lens.reset();
        self.selected_channel = 0;
        self.readout = None;
        self.fit_detection_panels(true);
    }

    /// The open slide, as the access log names it: its id in a project,
    /// else where it was opened from.
    #[cfg(not(target_arch = "wasm32"))]
    fn slide_shown(&self) -> Option<crate::access::Shown> {
        let s = self.slide.as_ref()?;
        let p = self.project.as_ref().filter(|p| p.open.is_some());
        Some(crate::access::Shown {
            action: "slide.view",
            server: p.and_then(|p| p.server_url.clone()),
            project: p.map(|p| p.id.clone()),
            target: match p.and_then(|p| p.open.as_ref()) {
                Some(o) => Some(o.slide.clone()),
                None => s.uri.clone().or_else(|| Some(s.info().name.clone())),
            },
        })
    }

    /// Where a command ran: on the open slide, else in the open project.
    #[cfg(not(target_arch = "wasm32"))]
    fn command_at(&self) -> crate::access::Shown {
        self.slide_shown().unwrap_or_else(|| crate::access::Shown {
            project: self.project.as_ref().map(|p| p.id.clone()),
            server: self.project_server_url(),
            ..Default::default()
        })
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn access_log_failed(&mut self, why: &str) {
        let now = self.ctx.input(|i| i.time);
        self.toasts.push(Notice::error(format!("Patina cannot write its access log, so what is opened here is not being recorded: {why}")),
            now);
    }

    /// Everything on screen the access log is about: the project, the open
    /// slide, those compared with it, and the open radiology series.
    #[cfg(not(target_arch = "wasm32"))]
    fn all_shown(&self) -> HashSet<crate::access::Shown> {
        use crate::access::Shown;
        let mut all: HashSet<Shown> = self.slide_shown().into_iter().collect();
        if let Some(p) = &self.project {
            let project = |action, target| Shown {
                action,
                server: p.server_url.clone(),
                project: Some(p.id.clone()),
                target,
            };
            all.insert(project("project.browse", None));
            let compared = self.compare.panes.iter().flatten().map(|p| &p.slide_id);
            let laid_over = self.compare.overlay.iter().map(|o| &o.slide_id);
            let pictured = self.pictured();
            all.extend(
                compared
                    .chain(laid_over)
                    .chain(&pictured)
                    .map(|s| project("slide.view", Some(s.clone()))),
            );
        }
        if let Some(v) = &self.series {
            all.insert(Shown {
                action: "dicom.view",
                target: Some(v.series().study_instance_uid.clone()),
                ..Default::default()
            });
        }
        all
    }

    /// Open a radiology series from disk in the slice viewer, closing the
    /// slide.
    #[cfg(not(target_arch = "wasm32"))]
    fn open_series(&mut self, target: &str, start: Option<usize>) -> Result<(), String> {
        let target = std::path::Path::new(target);
        let mut view = crate::series::SeriesView::open(target, &self.ctx)?;
        // A scan from the Data catalog is in a folder named by its series.
        let folder = target.file_name().map(|n| n.to_string_lossy());
        let masks = folder.map_or_else(Vec::new, |n| patina_catalog::outlines::of_scan(&n));
        view.outlines.open_published(
            masks.into_iter().map(crate::catalog::mask_shown).collect(),
            &self.ctx,
        )?;
        if let Some(i) = start {
            view.set_index(i as i64);
        }
        self.show_series(view, start.is_some());
        self.series_project = None;
        Ok(())
    }

    /// Open a study (or one series of it) from a server project's DICOM
    /// archive in the slice viewer.
    fn open_server_series(
        &mut self,
        server: Option<&str>,
        project: &str,
        study: &str,
        series: Option<&str>,
        start: Option<usize>,
    ) -> Result<(), String> {
        let (url, token) = match server {
            Some(k) => {
                let st = self.servers.store(k)?;
                (st.url().to_owned(), st.token().to_owned())
            }
            None => self.servers.first_signed_in()?,
        };
        let source = crate::series_web::DicomWebSource::new(&url, &token, project, study, series)
            .map_err(|e| e.to_string())?;
        self.open_series_source(std::sync::Arc::new(source), start)?;
        #[cfg(not(target_arch = "wasm32"))]
        self.follow_findings(&url, project, study);
        Ok(())
    }

    /// Open the series `series.open` was given: from a public source, a
    /// server's archive or files on disk.
    fn open_series_args(&mut self, args: &Value, start: Option<usize>) -> Result<(), String> {
        let text = |k: &str| args.get(k).and_then(Value::as_str);
        #[cfg(not(target_arch = "wasm32"))]
        if text("study").is_none() {
            self.scan_findings = None;
        }
        if let Some(src) = text("source") {
            let Some(mut idc) = patina_radiology::IdcSource::named(src.trim()) else {
                return Err(format!(
                    "unknown series source {src}: use idc:<CRDC series UUID>, project and study, or path"
                ));
            };
            if let Some(index) = text("index") {
                idc = idc.with_index(index);
            }
            // `fetch` lives on the page's one thread.
            #[cfg_attr(target_arch = "wasm32", allow(clippy::arc_with_non_send_sync))]
            let source = std::sync::Arc::new(idc);
            self.open_series_source(source, start)?;
        } else if let Some(study) = text("study") {
            let project = text("project").ok_or("give project with study")?;
            self.open_server_series(text("server"), project, study, text("series"), start)?;
        } else {
            let Some(path) = text("path") else {
                return Err("give path (files on disk) or project and study".into());
            };
            #[cfg(not(target_arch = "wasm32"))]
            self.open_series(path, start)?;
            #[cfg(target_arch = "wasm32")]
            return Err(format!(
                "the browser opens series from the server only (project and study), not {path}"
            ));
        }
        self.series_project = text("project").map(str::to_owned);
        Ok(())
    }

    /// Open any series source in the slice viewer: at once if it lists its
    /// series at once, else when the listing arrives.
    fn open_series_source(
        &mut self,
        source: crate::series::Source,
        start: Option<usize>,
    ) -> Result<(), String> {
        self.series_failed = None;
        match crate::series::SeriesView::open_source(source, start, &self.ctx)? {
            crate::series::Opened::Ready(view) => self.show_series(*view, start.is_some()),
            crate::series::Opened::Pending(p) => {
                self.series = None;
                self.series_pending = Some(p);
            }
        }
        Ok(())
    }

    /// `asked`: the slice it is on was asked for.
    fn show_series(&mut self, view: crate::series::SeriesView, asked: bool) {
        if self.series_keep {
            return self.put_series(view, asked);
        }
        self.project_autosave(f64::INFINITY, true);
        if let Some(p) = &mut self.project {
            p.open = None;
            p.browser = false;
        }
        self.notice = None;
        self.nav.home = false;
        self.nav.work = false;
        if let Some(r) = &mut self.renderer {
            r.clear();
        }
        self.slide = None;
        self.readout = None;
        self.put_series(view, asked);
    }

    fn put_series(&mut self, mut view: crate::series::SeriesView, asked: bool) {
        // The one before notes how it is left as it goes.
        self.series = None;
        view.come_back(&self.series_left, asked);
        if let Some(g) = self.series_greys.take() {
            view.look_alike(g);
        }
        view.gestures = self.series_gestures;
        self.series_pending = None;
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.show_kept_anatomy(&mut view);
            self.show_kept_features(&mut view);
        }
        self.series = Some(view);
        self.show_series_as(self.series_show);
    }

    /// Share the canvas with the open slide this way.
    fn show_series_as(&mut self, show: crate::series::Show) {
        self.series_show = show;
        if self.series_only() {
            // A slide's drawing tool does nothing here: put it down.
            self.set_tool(Tool::Move);
        }
        let paused = !self.series_visible();
        if let Some(v) = &mut self.series {
            v.set_paused(paused);
        }
        self.ctx.request_repaint();
    }

    /// Whether the open series is on screen: alone, or beside the slide.
    fn series_visible(&self) -> bool {
        self.series_open()
            && (self.slide.is_none() || self.series_show != crate::series::Show::Hidden)
    }

    /// Whether the open series covers the open slide.
    fn slide_covered(&self) -> bool {
        self.slide.is_some() && self.series_open() && self.series_show == crate::series::Show::Only
    }

    /// Whether an open series is the only image on screen (either alone, or
    /// covering an open slide).
    fn series_only(&self) -> bool {
        self.series_open()
            && (self.slide.is_none() || self.series_show == crate::series::Show::Only)
    }

    /// Why a command cannot run right now, allowing zoom/fit commands when an
    /// open scan is the only image on screen.
    pub(super) fn command_disabled_reason(&self, c: &patina_api::Command) -> Option<String> {
        if self.series_only() && series_zoom_args(c.id).is_some() {
            return None;
        }
        // The page around the canvas asks for itself (`publish_page_state`).
        if !self.shell
            && let Some(why) = crate::in_page::why_not_here(c.id)
        {
            return Some(why);
        }
        c.disabled_reason(self)
    }

    /// Why Find anything can't run a command now. It can be opened anywhere,
    /// so what decides on a slide needs that slide on screen.
    fn why_not_found(&self, c: &patina_api::Command) -> Option<String> {
        let decides = c.id == "review.sign-off" || c.id.starts_with("review.mark-");
        let seen = self.current_place() == crate::nav::Place::Viewer;
        self.command_disabled_reason(c)
            .or_else(|| (decides && !seen).then(|| "Go to the slide first (Viewer)".into()))
    }

    /// Why a drawing tool can't be picked now: they draw on slides, and only
    /// a scan is open.
    fn why_no_tool(&self, id: &str) -> Option<String> {
        if !self.series_only() {
            return None;
        }
        if id == "tools.selection-mode" {
            return Some("Selection mode works on slides, not on scans".into());
        }
        let mut tools = Tool::ALL.into_iter().filter(|t| *t != Tool::Move);
        let tool = tools.find(|t| t.command_id() == id)?;
        Some(crate::series::not_on_scans(tool, self.shell))
    }

    /// Why the gating panel cannot open on the current slide (only multiplex
    /// slides have marker channels to gate).
    fn why_no_gating_panel(&self) -> Option<String> {
        let Some(s) = &self.slide else {
            return Some("Gating panel needs an open multiplex slide".into());
        };
        if s.info().channels.is_rgb() {
            return Some(
                "Gating panel works on multiplex slides with marker channels, not brightfield slides"
                    .into(),
            );
        }
        None
    }

    /// The open series' name, for navigation.
    fn series_label(&self) -> Option<String> {
        self.series.as_ref().map(|v| v.series().label())
    }

    /// Whether the slice viewer has a series open.
    fn series_open(&self) -> bool {
        self.series.is_some() || self.series_pending.is_some()
    }

    /// Note whether part of the view is still to be drawn as it will be.
    fn note_unfinished(&mut self, ctx: &egui::Context, unfinished: bool) {
        let now = ctx.input(|i| i.time);
        let Some(s) = &mut self.slide else { return };
        if unfinished {
            let since = *s.unfinished.get_or_insert(now);
            s.unfinished_said = now - since >= UNFINISHED_AFTER;
            if !s.unfinished_said {
                let left = UNFINISHED_AFTER - (now - since);
                ctx.request_repaint_after(std::time::Duration::from_secs_f64(left));
            }
        } else {
            (s.unfinished, s.unfinished_said) = (None, false);
        }
    }

    /// What to say while part of the view is coarser than it will be, or
    /// lacks a channel: it can be taken for what is on the slide.
    fn still_loading(&self) -> Option<&'static str> {
        let s = self.slide.as_ref().filter(|s| s.unfinished_said)?;
        let others = self.compare.panes.iter().flatten().map(|p| &p.slide);
        let channels = std::iter::once(s)
            .chain(others)
            .any(|s| s.stats_job.is_some() || s.channels_loading);
        Some(if channels {
            "Still loading: colours can change"
        } else {
            "Still loading: parts are not sharp yet"
        })
    }

    /// Put away the detection panels (table, Explore, gating) on a slide
    /// they don't apply to, so they don't eat the canvas; bring back the
    /// ones the person had open once the slide has detections (N14).
    /// Only puts away when `put_away` (on opening a slide), so a panel the
    /// person opens again stays open.
    /// The open slide's detections are still on their way.
    fn detections_loading(&self) -> bool {
        #[cfg(target_arch = "wasm32")]
        return self.pending_detections.is_some();
        #[cfg(not(target_arch = "wasm32"))]
        false
    }

    /// How far they are: the part read, or how much where the whole isn't
    /// known.
    fn detections_read(&self) -> Option<Value> {
        #[cfg(target_arch = "wasm32")]
        return self.pending_detections.as_ref().map(|p| {
            // No finer than what is said: each change makes the page look.
            match p.read.get() {
                (read, Some(of)) => serde_json::json!({ "percent": (100 * read / of).min(100) }),
                (read, None) => serde_json::json!({ "mb": read / 1_000_000 }),
            }
        });
        #[cfg(not(target_arch = "wasm32"))]
        None
    }

    /// The open project, if any, may be annotated by whoever is here.
    pub(crate) fn may_annotate(&self) -> bool {
        self.project
            .as_ref()
            .is_none_or(|p| p.access.allows(patina_core::Action::Annotate))
    }

    /// The annotations switched off, by class and layer.
    fn hidden_shapes(&self) -> annotate::Hidden {
        let mut layers = self.det_filter.hidden_sources.clone();
        if !self.layer_visible(Layer::QcOutlines) {
            layers.insert(annotate::QC_OUTLINES.to_owned());
        }
        annotate::Hidden {
            classes: self.det_filter.hidden_classes.clone(),
            layers,
            people: self.hidden_people(),
        }
    }

    /// The two people compared, where both drew on this slide.
    fn compared(&self) -> Option<&patina_core::people::Between> {
        let between = self.people.between.as_ref()?;
        let people = annotate::people_of(&self.slide.as_ref()?.annotations);
        [&between.first, &between.second]
            .iter()
            .all(|p| people.contains_key(p.as_str()))
            .then_some(between)
    }

    /// Whose shapes are not drawn: everyone's but the two compared, or those
    /// switched off.
    fn hidden_people(&self) -> std::collections::BTreeSet<String> {
        let (Some(b), Some(s)) = (self.compared(), &self.slide) else {
            return self.people.hidden.clone();
        };
        annotate::people_of(&s.annotations)
            .into_keys()
            .filter(|p| *p != b.first && *p != b.second)
            .map(str::to_owned)
            .collect()
    }

    /// The open slide's measurements are still at the server: not asked
    /// for yet, or on their way.
    fn measurements_pending(&self) -> bool {
        #[cfg(target_arch = "wasm32")]
        return self.pending_measurements.is_some();
        #[cfg(not(target_arch = "wasm32"))]
        false
    }

    /// The open slide's measurements are on their way.
    fn measurements_loading(&self) -> bool {
        #[cfg(target_arch = "wasm32")]
        return self
            .pending_measurements
            .as_ref()
            .is_some_and(|m| m.result.is_some());
        #[cfg(not(target_arch = "wasm32"))]
        false
    }

    /// Something on screen shows measurements: the table, Explore, gating,
    /// or a selected cell's values.
    #[cfg(target_arch = "wasm32")]
    fn wants_measurements(&self) -> bool {
        [
            Layer::MeasurementPanel,
            Layer::ExplorePanel,
            Layer::GatingPanel,
        ]
        .iter()
        .any(|l| !self.hidden.contains(l))
            || self
                .slide
                .as_ref()
                .is_some_and(|s| s.detections.selected().is_some())
    }

    /// Fetch the measurements now and wait for them, for a command that
    /// reads them. Errors go to a toast; the command then runs on what
    /// there is.
    fn ensure_measurements(&mut self) {
        #[cfg(target_arch = "wasm32")]
        {
            // They are matched to the cells by id: before those are here
            // they would match none, and be lost.
            if self.pending_detections.is_some() {
                return;
            }
            let Some(m) = self.pending_measurements.take() else {
                return;
            };
            let Some(p) = &self.project else { return };
            // The command runs again when they are here.
            let waits = |r: &FetchedDetections| matches!(r, Err(e) if e.contains(patina_remote::http::WAITING));
            let r = crate::loader::block_on(p.store.load_detection_part(
                &p.id,
                &m.slide,
                patina_core::DetectionPart::Values,
            ))
            .map_err(|e| e.to_string());
            if waits(&r) {
                self.pending_measurements = Some(m);
                return;
            }
            self.take_measurements(&m.slide, r);
        }
    }

    /// Start fetching the measurements once something needs them, and take
    /// them in when they arrive.
    #[cfg(target_arch = "wasm32")]
    fn poll_measurements(&mut self) {
        if self.pending_detections.is_some() {
            return;
        }
        let wants = self.wants_measurements();
        let Some(m) = &mut self.pending_measurements else {
            return;
        };
        match &m.result {
            None if wants => {
                let result = std::rc::Rc::new(std::cell::RefCell::new(None));
                let (out, ctx, url) = (result.clone(), self.ctx.clone(), m.url.clone());
                wasm_bindgen_futures::spawn_local(async move {
                    let r = match patina_remote::http::fetch_bytes(&url).await {
                        Ok((_, bytes)) if bytes.is_empty() => Ok(None),
                        Ok((_, bytes)) => Ok(Some(bytes)),
                        Err(patina_core::PatinaError::NotFound(_)) => Ok(None),
                        Err(e) => Err(e.to_string()),
                    };
                    *out.borrow_mut() = Some(r);
                    ctx.request_repaint();
                });
                m.result = Some(result);
            }
            None => {}
            Some(result) => {
                let Some(r) = result.borrow_mut().take() else {
                    return;
                };
                let slide = m.slide.clone();
                self.pending_measurements = None;
                self.take_measurements(&slide, r);
            }
        }
    }

    /// Add fetched measurements to the open slide's detections.
    #[cfg(target_arch = "wasm32")]
    fn take_measurements(&mut self, slide: &str, r: FetchedDetections) {
        let (Some(p), Some(s)) = (&mut self.project, &mut self.slide) else {
            return;
        };
        let Some(open) = &mut p.open else { return };
        if open.slide != slide {
            return;
        }
        let r = r.and_then(|b| b.map(|b| s.detections.attach_values(&b)).transpose());
        match r {
            Ok(_) => {
                // Not an edit: nothing to save.
                if open.saved_detections + 1 == s.detections.generation() {
                    open.saved_detections = s.detections.generation();
                }
            }
            Err(e) => {
                let now = self.ctx.input(|i| i.time);
                self.toasts.push(
                    Notice::error(format!("Could not read the measurements: {e}")),
                    now,
                );
            }
        }
    }

    /// Whether `by` names a gene of the open slide's cells, or their class,
    /// so that colouring by it needs none of their measurements.
    fn is_gene(&self, args: &Value) -> bool {
        let with = args["with"].as_array().into_iter().flatten();
        std::iter::once(&args["by"])
            .chain(with)
            .all(|by| self.is_one_gene(by))
    }

    fn is_one_gene(&self, by: &Value) -> bool {
        let Some(by) = by.as_str() else { return false };
        let name = by.strip_prefix("Gene: ").unwrap_or(by);
        by.eq_ignore_ascii_case("class")
            || self
                .slide
                .as_ref()
                .and_then(|s| s.detections.genes())
                .is_some_and(|g| g.find(name).is_some())
    }

    fn fit_detection_panels(&mut self, put_away: bool) {
        let Some(s) = &self.slide else { return };
        let has = !s.detections.is_empty() || self.analysis.is_some();
        let multiplex = !s.info().channels.is_rgb();
        for l in [
            Layer::MeasurementPanel,
            Layer::ExplorePanel,
            Layer::GatingPanel,
        ] {
            let applies = has && (l != Layer::GatingPanel || multiplex);
            if put_away && !applies && !self.hidden.contains(&l) {
                self.hidden.insert(l);
                self.put_away.push(l);
            } else if applies && let Some(i) = self.put_away.iter().position(|k| *k == l) {
                self.put_away.remove(i);
                self.hidden.remove(&l);
            }
        }
    }

    /// Open a slide file or, for `http(s)://` targets, a server slide.
    fn open_target(&mut self, target: &str) {
        // A CT, MR or PET series opens in the slice viewer.
        #[cfg(not(target_arch = "wasm32"))]
        if crate::series::is_series_target(target) {
            if let Err(e) = self.open_series(target, None) {
                self.notice = Some(Notice::error(format!("Could not open {target}: {e}")));
            }
            return;
        }
        // The folder of a Xenium run: its image, with its cells.
        #[cfg(not(target_arch = "wasm32"))]
        if patina_analysis::xenium::is_run(std::path::Path::new(target)) {
            if let Err(e) = self.open_xenium_run(std::path::Path::new(target), false) {
                self.notice = Some(Notice::error(format!("Could not open {target}: {e}")));
            }
            return;
        }
        // The folder of a Space Ranger 4+ (or older) Visium HD run.
        #[cfg(not(target_arch = "wasm32"))]
        if patina_analysis::visium_hd::is_older_run(std::path::Path::new(target)) {
            let p = std::path::Path::new(target);
            match patina_analysis::visium_hd::older_run_image(p) {
                patina_analysis::visium_hd::ImageLookup::One(img) => {
                    self.open_target(&img.to_string_lossy());
                    if self.notice.as_ref().is_none_or(|n| n.kind != Kind::Error) {
                        self.notice = Some(Notice::news(
                            "This Visium HD run has no cells (needs Space Ranger 4 or later). Opened the H&E image alone.",
                        ));
                    }
                }
                _ => {
                    self.notice = Some(Notice::error(
                        "This Visium HD run has no cells (needs Space Ranger 4 or later), and no single full-size H&E image was found beside it.",
                    ));
                }
            }
            return;
        }
        #[cfg(not(target_arch = "wasm32"))]
        if patina_analysis::visium_hd::is_run(std::path::Path::new(target)) {
            if let Err(e) = self.open_visium_hd_run(std::path::Path::new(target), None, false) {
                self.notice = Some(Notice::error(format!("Could not open {target}: {e}")));
            }
            return;
        }
        // The person's project, if another slide is open in front of it.
        self.project_in_front();
        // A slide file goes into the library, so its annotations and display
        // settings are kept and it shows up there next time.
        #[cfg(not(target_arch = "wasm32"))]
        if self.library.is_some()
            && (crate::project::is_local_file(target) || crate::project::is_stream_url(target))
        {
            match self.open_by_itself(target) {
                Ok(()) => return,
                Err(e) => log::warn!("library: {e}; opening {target} without it"),
            }
        }
        match crate::project::open_uri(target) {
            Ok(source) => {
                self.open_source(source);
                self.set_slide_uri(target);
            }
            Err(e) => self.notice = Some(Notice::error(format!("Could not open {target}: {e}"))),
        }
    }

    /// The waiting message as an error, if it is one; news stays to be shown.
    fn take_error(&mut self) -> Result<(), String> {
        match self.notice.take_if(|n| n.kind == Kind::Error) {
            Some(n) => Err(n.text),
            None => Ok(()),
        }
    }

    /// Note what the open slide was opened from.
    fn set_slide_uri(&mut self, uri: &str) {
        if let Some(s) = &mut self.slide {
            s.uri = Some(uri.to_owned());
        }
    }

    /// What tells the open slide from others: its address and its size.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn slide_key(&self) -> Option<crate::trident::Key> {
        let s = self.slide.as_ref()?;
        let info = s.source.info();
        Some((s.uri.clone()?, [info.width(), info.height()]))
    }

    /// Does the open slide come from a server or a store, not from a file on
    /// this computer?
    fn slide_is_remote(&self) -> bool {
        cfg!(target_arch = "wasm32")
            || self.project.as_ref().is_some_and(|p| p.is_remote())
            || (self.slide.as_ref())
                .and_then(|s| s.uri.as_deref())
                .is_some_and(patina_core::project::is_streamed)
    }

    /// Open a slide of the Data catalog by itself.
    #[cfg(not(target_arch = "wasm32"))]
    fn open_from_catalog(&mut self, url: &str) {
        if self.library.is_none() || !crate::project::is_stream_url(url) {
            return self.open_target(url);
        }
        self.project_in_front();
        if let Err(e) = self.open_by_itself(url) {
            self.notice = Some(Notice::error(format!("Could not open {url}: {e}")));
        }
    }

    /// Open a slide file or a catalog slide in the slide library, so that
    /// annotations on it are kept, and in no project. The project that is
    /// open stays open behind it ([`State::aside`]). A file that the open
    /// project has already is opened there.
    #[cfg(not(target_arch = "wasm32"))]
    fn open_by_itself(&mut self, target: &str) -> Result<(), String> {
        let lib = self.library.clone().ok_or("no library")?;
        let streams = crate::project::is_stream_url(target);
        let uri = std::fs::canonicalize(target)
            .map_or_else(|_| target.to_owned(), |p| p.to_string_lossy().into_owned());
        if !streams
            && let Some(p) = self.project.as_ref().filter(|p| !p.library_view)
            && let Some(id) = p.slides.iter().find(|s| s.uri == uri).map(|s| s.id.clone())
        {
            self.open_project_slide(&id)?;
            self.remember_opened(target);
            return Ok(());
        }
        // What to go back to when the slide can't be opened.
        let mut before = None;
        if !self.project.as_ref().is_some_and(|p| p.library_view) {
            let mut session = lib.session(crate::project::LIBRARY_ID)?;
            session.browser = false;
            self.project_autosave(f64::INFINITY, true);
            before = Some((
                self.project.as_mut().and_then(|p| p.open.take()),
                self.review.take(),
                self.review_mode.take(),
                // Its slides were the project's.
                std::mem::take(&mut self.compare),
                self.slide.as_ref().map(|s| s.source.clone()),
            ));
            self.aside = self.project.replace(session);
        }
        let name = self.catalog.name_of(target);
        match self.add_and_open(uri, name) {
            Ok(()) => {
                let open = self.project.as_ref().and_then(|p| p.open.as_ref());
                self.catalog.opened = open.filter(|_| streams).map(|o| o.slide.to_string());
                self.remember_opened(target);
                Ok(())
            }
            Err(e) => {
                self.project_in_front();
                // The slide from before is still on screen: its project goes
                // on saving what is drawn on it.
                if let Some((open, review, review_mode, compare, was)) = before
                    && let (Some(s), Some(was)) = (&self.slide, was)
                    && Arc::ptr_eq(&s.source, &was)
                {
                    if let Some(p) = &mut self.project {
                        p.open = open;
                    }
                    (self.review, self.review_mode) = (review, review_mode);
                    self.compare = compare;
                    self.aside = None;
                }
                Err(e)
            }
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn remember_opened(&mut self, target: &str) {
        if let Some(dir) = &self.config_dir {
            self.recent_slides = crate::project::remember_slide(dir, target);
            self.name_recent();
        }
    }

    /// What the library calls the slides opened last, for the lists of them:
    /// a catalog slide's address ends in a code.
    fn name_recent(&mut self) {
        if let Some(l) = &mut self.library {
            l.name_recent(&self.recent_slides);
        }
    }

    /// The catalog slide that is open by itself.
    #[cfg(not(target_arch = "wasm32"))]
    fn catalog_slide(&self) -> bool {
        let open = self.project.as_ref().filter(|p| p.library_view);
        let open = open.and_then(|p| p.open.as_ref());
        open.is_some_and(|o| self.catalog.opened.as_deref() == Some(&*o.slide))
    }

    /// Put the project a slide was opened over by itself back in front: for
    /// Projects, and for whatever acts on the open project. The slide stays
    /// open, and [`State::slide_in_front`] goes back to it.
    fn project_in_front(&mut self) {
        if self.aside.as_ref().is_some_and(|p| !p.library_view) {
            self.swap_aside();
        }
    }

    fn slide_in_front(&mut self) {
        let behind = self.aside.as_ref();
        if behind.is_some_and(|p| p.library_view && p.open.is_some()) {
            self.swap_aside();
        }
    }

    /// The Viewer shows the slide open by itself, every other place the project,
    /// however the person or an agent got there.
    #[cfg(not(target_arch = "wasm32"))]
    fn sync_aside(&mut self) {
        if self.aside.is_none() {
        } else if self.current_place() == crate::nav::Place::Viewer {
            self.slide_in_front();
        } else {
            self.project_in_front();
        }
    }

    /// Save and let go of a slide that is open by itself behind the project,
    /// before another takes its place. Whether there was one.
    fn close_slide_behind(&mut self) -> bool {
        if self.aside.as_ref().is_none_or(|p| !p.library_view) {
            return false;
        }
        self.slide_in_front();
        self.project_in_front();
        self.aside.take().is_some_and(|p| p.open.is_some())
    }

    fn swap_aside(&mut self) {
        // Saves to the session the slide belongs to.
        self.project_autosave(f64::INFINITY, true);
        std::mem::swap(&mut self.project, &mut self.aside);
        self.ann_baseline = None;
    }

    /// A slide is open by itself, over the project that was open before.
    #[cfg(not(target_arch = "wasm32"))]
    fn slide_by_itself(&self) -> bool {
        let front = self.project.as_ref();
        self.aside.as_ref().is_some_and(|p| !p.library_view)
            && front.is_some_and(|p| p.library_view && p.open.is_some())
    }

    /// The name of the project the slide open by itself can be added to.
    #[cfg(not(target_arch = "wasm32"))]
    fn can_add_open_to(&self) -> Option<&str> {
        let p = self.aside.as_ref().filter(|_| self.slide_by_itself())?;
        (!p.is_remote() && p.access.allows(patina_core::Action::Organise))
            .then_some(p.info.name.as_str())
    }

    /// `catalog.add-open`: add the slide that is open by itself to the
    /// project that was open before it, and carry on there.
    #[cfg(not(target_arch = "wasm32"))]
    fn add_open_to_project(&mut self) -> Result<Value, String> {
        let name = self.can_add_open_to().map(str::to_owned);
        let name = name.ok_or("no slide is open by itself over a project it can be added to")?;
        let slide = self.slide.as_ref().and_then(|s| s.uri.clone());
        let uri = slide.ok_or("the open slide has no address")?;
        let called = self.open_slide_name();
        self.project_in_front();
        self.add_as_listed(&uri)?;
        self.add_and_open(uri, called)?;
        self.notice = Some(Notice::news(format!("Added to {name}.")));
        Ok(self.project_json())
    }

    /// Add a slide to the open session, unless it has it, and open it. It is
    /// `called` that, or after its file. One that is there under its file's
    /// name, from before Patina knew better, gets the name too.
    #[cfg(not(target_arch = "wasm32"))]
    fn add_and_open(&mut self, uri: String, called: Option<String>) -> Result<(), String> {
        let p = self.project.as_mut().ok_or("no project is open")?;
        let path = std::path::Path::new(&uri);
        let file = path.file_name().map(|n| n.to_string_lossy().into_owned());
        let known = called.or_else(|| patina_catalog::run_name(path));
        let name = known.clone().or_else(|| file.clone());
        let name = name.unwrap_or_else(|| uri.clone());
        let id = crate::loader::block_on(p.store.add_slide(
            &p.id,
            patina_core::NewSlide {
                name,
                uri,
                ..Default::default()
            },
        ))
        .map_err(|e| e.to_string())?;
        p.refresh();
        if let Some(known) = known
            && p.slide(&id)
                .is_some_and(|s| Some(&s.name) == file.as_ref() && s.name != known)
        {
            let update = patina_core::project::SlideUpdate {
                name: Some(known),
                ..Default::default()
            };
            crate::loader::block_on(p.store.update_slide(&p.id, &id, update))
                .map_err(|e| e.to_string())?;
            p.refresh();
        }
        self.refresh_library();
        self.open_project_slide(&id)
    }

    /// What `project.open` says about the project that is now open.
    fn opened_project_json(&self) -> Value {
        let Some(p) = &self.project else {
            return Value::Null;
        };
        serde_json::json!({
            "id": p.id,
            "name": p.info.name,
            "path": p.path,
            "library": p.in_library,
            "slides": p.slides.len(),
            "datasets": p.datasets.len(),
        })
    }

    /// Save and close the project and its slide, nothing more: opening
    /// another project does this, and review mode carries on through it.
    fn close_project_quietly(&mut self) {
        self.stop_drawing();
        self.review = None;
        let behind = self.close_slide_behind();
        self.project_autosave(f64::INFINITY, true);
        self.refresh_library();
        self.aside = None;
        if self.project.take().is_some_and(|p| p.open.is_some()) || behind {
            // The slide belonged to the project; close it too.
            self.slide = None;
            if let Some(r) = &mut self.renderer {
                r.clear();
            }
        }
    }

    /// Reload the library's project list for the start screen.
    fn refresh_library(&mut self) {
        if let Some(l) = &mut self.library {
            l.refresh();
        }
        self.name_recent();
    }

    /// The open slide's display settings.
    fn display_settings(&self) -> Option<patina_core::DisplaySettings> {
        let s = self.slide.as_ref()?;
        Some(patina_core::DisplaySettings {
            adjust: self.adjust,
            channels: s.displays.clone(),
            views: s.views.clone(),
        })
    }

    /// Apply saved display settings to the open slide. Channel settings
    /// apply only when the channel count matches.
    fn apply_display(&mut self, d: Option<patina_core::DisplaySettings>) {
        let Some(s) = &mut self.slide else { return };
        match d {
            Some(d) => {
                self.adjust = d.adjust.clamped();
                s.views = d.views;
                if !d.channels.is_empty() && d.channels.len() == s.displays.len() {
                    s.set_displays(d.channels.into_iter().map(sanitise).collect());
                    s.displays_edited = true;
                }
            }
            None => {
                self.adjust = DisplayAdjust::IDENTITY;
                s.views.clear();
                let defaults = ChannelDisplay::defaults(&s.info().channels);
                s.set_displays(defaults);
                s.displays_edited = false;
                // Auto ranges come back once statistics are read again.
                if let Some(st) = s.stats.take() {
                    s.stats_arrived(st);
                }
            }
        }
    }

    /// Save the open project slide's annotations and display settings if
    /// they changed. Changes wait `delay` seconds (so a slider drag is one
    /// save) unless `force`.
    /// On a server project, undo any annotation change the user's access
    /// does not allow (whatever made it: a tool, a command or an agent),
    /// and say why. The server would refuse the save anyway; this keeps
    /// the screen honest.
    fn guard_annotations(&mut self) {
        let Some(access) = self.project_access() else {
            self.ann_baseline = None;
            return;
        };
        let Some(s) = &mut self.slide else { return };
        let generation = s.annotations.edits();
        let Some((seen, base)) = &self.ann_baseline else {
            self.ann_baseline = Some((generation, s.annotations.all().to_vec()));
            return;
        };
        if generation == *seen {
            return;
        }
        let owner = |a: &patina_core::Annotation| a.owner.clone().or_else(|| a.author.clone());
        let current = s.annotations.all();
        let mut refusal = None;
        for a in current {
            let r = match base.iter().find(|b| b.id == a.id) {
                None => access.check(patina_core::Action::Annotate),
                Some(old) if old != a => access.check_annotation(owner(old).as_deref()),
                Some(_) => Ok(()),
            };
            if let Err(why) = r {
                refusal = Some(why);
                break;
            }
        }
        if refusal.is_none() {
            for old in base {
                if !current.iter().any(|a| a.id == old.id)
                    && let Err(why) = access.check_annotation(owner(old).as_deref())
                {
                    refusal = Some(why);
                    break;
                }
            }
        }
        match refusal {
            Some(why) => {
                let base = base.clone();
                // Put back the accepted state, selection kept where it can be.
                let selected = s.annotations.selected_ids().to_vec();
                let classes = s.annotations.classes().to_vec();
                s.annotations.load(base.clone(), classes);
                s.annotations.select(&selected);
                // The baseline may hold changes not saved yet, so the
                // next autosave writes it.
                self.ann_baseline = Some((s.annotations.edits(), base));
                self.notice = Some(Notice::error(why));
            }
            None => self.ann_baseline = Some((generation, current.to_vec())),
        }
    }

    /// Keep the note or reply being written on the open slide, or put back
    /// what was left on it before another slide was opened (#809).
    fn keep_unsent_notes(&mut self) {
        let place = match &self.project {
            Some(p) => p.open.as_ref().map(|o| {
                let at = p.server_url.as_deref().unwrap_or_default();
                format!("{at} {} {}", p.id, o.slide)
            }),
            None => None,
        };
        let who = patina_api::Viewer::actor(self);
        let Some(s) = &mut self.slide else { return };
        let Some(place) = place.or_else(|| s.uri.clone()) else {
            return;
        };
        s.notes.keep_unsent((who, place), &mut self.unsent_notes);
    }

    /// Live sync of agent notes on the open server slide: take in a newer
    /// note set when the server says so (viewer relay) or, every
    /// [`SYNC_EVERY`] seconds, when its revision has moved on.
    fn sync_notes_inner(&mut self, now: f64) {
        if let Some(job) = &mut self.notes_poll {
            let Some(found) = job.take() else { return };
            self.notes_poll = None;
            let Some((slide, json)) = found else { return };
            let open = self
                .project
                .as_ref()
                .and_then(|p| p.open.as_ref())
                .is_some_and(|o| o.slide == slide);
            if open {
                crate::notes::absorb(self, json);
            }
            return;
        }
        let Some(p) = &self.project else { return };
        if !p.is_remote() {
            return;
        }
        let Some(open) = &p.open else { return };
        let Some(have) = self.slide.as_ref().map(|s| s.notes.set.rev) else {
            return;
        };
        // As for annotations: no blocking checks in the browser for
        // someone who can only view.
        #[cfg(target_arch = "wasm32")]
        if !self.notes_pushed && !p.access.allows(patina_core::Action::Annotate) {
            return;
        }
        let pushed = std::mem::take(&mut self.notes_pushed);
        if !pushed && now - self.notes_poll_at < SYNC_EVERY {
            return;
        }
        self.notes_poll_at = now;
        let (store, project, slide) = (p.store.clone(), p.id.clone(), open.slide.clone());
        self.notes_poll = Some(crate::loader::Job::spawn(&self.ctx, move || {
            let rev = crate::loader::block_on(store.notes_rev(&project, &slide)).ok()?;
            if rev == have {
                return None;
            }
            let json = crate::loader::block_on(store.load_notes(&project, &slide)).ok()?;
            Some((slide, json))
        }));
    }

    /// Be seen on the open server slide while it is on screen, and show
    /// what the followed person sees until this one moves the view.
    #[cfg(not(target_arch = "wasm32"))]
    fn sync_here(&mut self, now: f64) {
        use crate::here::{Here, Move};
        let on = self.project.as_ref().and_then(|p| {
            let server = p.server.as_ref().filter(|s| !s.is_anonymous())?;
            Some((server.clone(), p.id.clone(), p.open.as_ref()?.slide.clone()))
        });
        let on = on.filter(|_| self.current_place() == crate::nav::Place::Viewer);
        let Some((server, project, slide)) = on else {
            self.here = None;
            self.follows = None;
            return;
        };
        if !self
            .here
            .as_ref()
            .is_some_and(|h| h.is_on(&project, &slide))
        {
            // Back on a slide that stayed open: what was saved meanwhile
            // was told to nobody.
            let open = self.project.as_mut().and_then(|p| p.open.as_mut());
            let again = open.is_some_and(|o| std::mem::replace(&mut o.was_here, true));
            self.here = Some(Here::join(&self.ctx, &server, &project, &slide, again));
            self.follows = None;
        }
        let saved = self.here.as_ref().map_or_else(Vec::new, Here::saved);
        for c in saved {
            self.cells_saved_elsewhere(&c.what, c.fingerprint);
        }
        let alone = self.compare.pane_count() == 1;
        let (canvas, clear) = (self.screen, self.clear());
        let vp = self.viewport();
        let Some(h) = &mut self.here else { return };
        if h.followed().is_some()
            && let Some((shown, on, part)) = &self.follows
        {
            if (*on, *part) != (canvas, clear) {
                h.fit_again();
            } else if !alone || vp.is_some_and(|v| v != *shown) {
                h.stop_following();
            }
        }
        match h.poll() {
            Move::Stay => {}
            Move::Show(r) => {
                if let Some(mut vp) = vp {
                    let (w, h) = ((r[2] - r[0]).max(1.0), (r[3] - r[1]).max(1.0));
                    vp.zoom = (clear.width() / w).min(clear.height() / h);
                    let mid = Vec2::new((r[0] + r[2]) / 2.0, (r[1] + r[3]) / 2.0);
                    vp.look_at(mid, canvas, clear);
                    self.set_viewport(vp);
                    let vp = self.viewport().unwrap_or(vp);
                    self.follows = Some((vp, canvas, clear));
                }
            }
            Move::Ended(why) => self.toasts.push(Notice::news(why), now),
        }
        if self.here.as_ref().is_some_and(|h| h.followed().is_none()) {
            self.follows = None;
        }
    }

    /// Live sync: pick up annotations saved elsewhere on the open server
    /// slide. The server says so over the viewer relay when it can; the
    /// stored revision is also checked every [`SYNC_EVERY`] seconds. A newer
    /// revision is loaded when nothing here is unsaved, else merged
    /// through the save (see [`merge_and_save`]).
    fn sync_annotations(&mut self, now: f64) {
        self.sync_notes_inner(now);
        #[cfg(not(target_arch = "wasm32"))]
        self.poll_cells_elsewhere();
        // Notes the server pushed about the open slide.
        let notes = match &self.project {
            Some(p) if p.is_remote() => match &p.open {
                Some(open) => crate::project::take_changed(&p.id, &open.slide),
                None => Vec::new(),
            },
            _ => Vec::new(),
        };
        for c in notes {
            match c.what.as_str() {
                "annotations" => self.ann_pushed = true,
                "notes" => self.notes_pushed = true,
                "detections" | crate::project::CHECK_CELLS => {
                    self.cells_saved_elsewhere(&c.what, c.fingerprint);
                }
                "predictions" => self.sync_predictions(),
                _ => {}
            }
        }
        if let Some(p) = &mut self.project {
            crate::together::sync(p, &self.ctx, self.ann_pushed || self.notes_pushed);
        }
        if let Some(job) = &mut self.ann_poll {
            let Some(found) = job.take() else { return };
            self.ann_poll = None;
            let Some((slide, rev)) = found else { return };
            let Some(p) = &mut self.project else { return };
            let Some(open) = &mut p.open else { return };
            let Some(s) = &mut self.slide else { return };
            if open.slide != slide || rev <= open.revision {
                return;
            }
            if s.annotations.edits() != open.saved_generation {
                // Unsaved edits here: the save meets the conflict and merges.
                open.retry_at = None;
                self.project_autosave(f64::INFINITY, true);
                return;
            }
            let stored = match crate::loader::block_on(p.store.load_annotations(&p.id, &slide)) {
                Ok(a) => a,
                Err(e) => {
                    log::warn!("annotation sync: {e}");
                    return;
                }
            };
            let before = s.annotations.all().len();
            if let Err(e) = absorb(&mut s.annotations, &open.saved_features, &stored.features) {
                log::warn!("annotation sync: {e}");
                return;
            }
            open.revision = stored.revision;
            open.saved_generation = s.annotations.edits();
            open.saved_features = features_of(&s.annotations);
            let after = s.annotations.all().len();
            self.ann_baseline = None;
            self.guard_annotations();
            self.toasts.push(
                Notice::news(format!(
                    "Annotations updated from the server ({before} → {after} shapes)"
                )),
                now,
            );
            return;
        }
        let Some(p) = &self.project else { return };
        if !p.is_remote() {
            return;
        }
        // In the browser the check is a blocking request on the page's only
        // thread, which stalls panning for a round trip every SYNC_EVERY
        // seconds. Someone who can only view (the view-only site) has no
        // edits to merge, so they get others' changes on reopening.
        #[cfg(target_arch = "wasm32")]
        if !self.ann_pushed && !p.access.allows(patina_core::Action::Annotate) {
            return;
        }
        let Some(open) = &p.open else { return };
        let pushed = std::mem::take(&mut self.ann_pushed);
        if !pushed && now - self.ann_poll_at < SYNC_EVERY {
            // Come back when the next check is due.
            self.ctx
                .request_repaint_after(std::time::Duration::from_secs_f64(SYNC_EVERY));
            return;
        }
        self.ann_poll_at = now;
        let (store, project, slide) = (p.store.clone(), p.id.clone(), open.slide.clone());
        self.ann_poll = Some(crate::loader::Job::spawn(&self.ctx, move || {
            let rev = match crate::loader::block_on(store.annotation_revisions(&project, &slide)) {
                Ok(list) => list.first().map(|r| r.revision),
                Err(_) => crate::loader::block_on(store.load_annotations(&project, &slide))
                    .ok()
                    .map(|a| a.revision),
            }?;
            Some((slide, rev))
        }));
    }

    /// Select every shape marked as in conflict.
    fn select_conflicts(&mut self) {
        if let Some(s) = &mut self.slide {
            let ids: Vec<String> = s
                .annotations
                .all()
                .iter()
                .filter(|a| a.extra.contains_key(patina_core::geojson::CONFLICT))
                .map(|a| a.id.clone())
                .collect();
            s.annotations.select(&ids);
        }
    }

    /// Where the open project slide's changes stand, for the status bar
    /// and automation: `saved`, `saving`, `offline` or `refused` (with how
    /// many shapes wait) or `conflict` (with how many shapes are marked).
    fn sync_status(&self) -> Option<Value> {
        let (p, s) = (self.project.as_ref()?, self.slide.as_ref()?);
        let open = p.open.as_ref()?;
        let conflicts = patina_core::geojson::conflicts(&s.annotations);
        let refused = open.refused_generation == Some(s.annotations.edits());
        let waiting = if open.retry_at.is_some() || refused {
            changed_count(&open.saved_features, &features_of(&s.annotations))
        } else {
            0
        };
        let state = if conflicts > 0 {
            "conflict"
        } else if open.retry_at.is_some() {
            "offline"
        } else if refused {
            "refused"
        } else if open.dirty_since.is_some() {
            "saving"
        } else {
            "saved"
        };
        Some(serde_json::json!({
            "state": state,
            "waiting": waiting,
            "conflicts": conflicts,
            "remote": p.is_remote(),
        }))
    }

    /// Say that `waiting` changes to the annotations are not saved: `refused`
    /// has why, or the server doesn't answer. Once, until that changes.
    fn say_unsaved(
        &mut self,
        slide: patina_core::SlideId,
        waiting: usize,
        refused: Option<&str>,
        now: f64,
    ) {
        let name = self.open_slide_name().unwrap_or_default();
        let (s, are, they, them) = match waiting {
            1 => ("", "is", "It is", "it"),
            _ => ("s", "are", "They are", "them"),
        };
        let what = format!(
            "{waiting} change{s} to the annotations on \u{201c}{name}\u{201d} {are} not saved"
        );
        let text = match refused {
            Some(why) => format!(
                "{what}: {}. {they} here only while this slide is open. Your next change tries again. To be sure to keep {them}, save the annotations as GeoJSON.",
                why.trim_end_matches('.')
            ),
            None => format!(
                "{what} yet: the server does not answer. Keep this slide open, and {} be saved when it does.",
                if waiting == 1 { "it will" } else { "they will" }
            ),
        };
        let before = self.unsaved.take();
        let n = before.as_ref().map_or(0, |u| u.n);
        match before {
            Some(u) if !u.lost && u.slide == slide && u.text == text => {
                self.unsaved = Some(u);
                return;
            }
            Some(u) if !u.lost && u.slide == slide => self.toasts.take_back(&u.text),
            _ => {}
        }
        log::warn!("{text}");
        if !self.shell {
            self.toasts.push(Notice::error(text.clone()), now);
        }
        self.unsaved = Some(Unsaved {
            slide,
            n: n + 1,
            text,
            lost: false,
        });
        // The messages, and what the page reads, are done for this frame.
        self.ctx.request_repaint();
    }

    fn project_autosave(&mut self, now: f64, force: bool) {
        self.save_pane_displays(now, force);
        self.guard_annotations();
        // A conflict is settled once one of its two versions is deleted;
        // the mark goes without counting as an edit of someone's shape.
        if let Some(s) = &mut self.slide {
            let settled = patina_core::geojson::settled_conflicts(&s.annotations);
            if !settled.is_empty() {
                s.annotations
                    .unmark(&settled, patina_core::geojson::CONFLICT);
                self.ann_baseline = None;
                self.guard_annotations();
            }
        }
        let display = self.display_settings();
        let clock = self.ctx.input(|i| i.time);
        let (Some(p), Some(s)) = (&mut self.project, &mut self.slide) else {
            return;
        };
        let remote = p.is_remote();
        let Some(open) = &mut p.open else { return };
        // Offline: wait for the next try, unless made to save now.
        if !force && open.retry_at.is_some_and(|t| clock < t) {
            return;
        }
        let generation = s.annotations.edits();
        // What the server refused is sent again after the next change, or
        // when made to save now.
        let waits = !force && open.refused_generation == Some(generation);
        let unchanged =
            |open: &crate::project::OpenEntry| waits || generation == open.saved_generation;
        let display_changed = display_edited(s, open.saved_display.as_ref(), display.as_ref());
        let det_generation = s.detections.generation();
        if unchanged(open) && !display_changed && det_generation == open.saved_detections {
            open.dirty_since = None;
            return;
        }
        // Where the user may not annotate (a read-only group, a view-only
        // site) there is nothing to save: the annotation guard already put
        // back any change, so what moved is only selection and the like.
        if !unchanged(open) && !p.access.allows(patina_core::Action::Annotate) {
            open.saved_generation = generation;
            if !display_changed && det_generation == open.saved_detections {
                open.dirty_since = None;
                return;
            }
        }
        // Likewise detections and display settings this user may not save:
        // they are not waiting to be saved, so the status bar must not say
        // "Saving…" for them (it did for ever on the view-only site).
        let may_annotate = p.access.allows(patina_core::Action::Annotate);
        let may_organise = p.access.allows(patina_core::Action::Organise);
        if !may_annotate {
            open.saved_detections = det_generation;
        }
        if (!may_organise || !display_changed)
            && unchanged(open)
            && det_generation == open.saved_detections
        {
            open.dirty_since = None;
            return;
        }
        let since = *open.dirty_since.get_or_insert(now);
        if !force && now - since < 1.0 {
            return;
        }
        let mut error = None;
        let mut refused = None;
        let mut merged_note = None;
        let mut offline = None;
        let mut replaced_note = None;
        if !unchanged(open) {
            let features = patina_core::geojson::export(&s.annotations);
            let saved = match crate::loader::block_on(p.store.save_annotations_via(
                &p.id,
                &open.slide,
                features.clone(),
                open.revision,
                self.ann_via,
            )) {
                Ok(rev) => {
                    open.revision = rev;
                    open.saved_generation = generation;
                    open.saved_features = feature_list(&features);
                    Ok(None)
                }
                // Someone else saved since this slide was loaded (N56):
                // merge their changes with ours and save again, rather
                // than drop ours.
                Err(patina_core::PatinaError::Conflict { .. }) => merge_and_save(
                    p.store.as_ref(),
                    &p.id,
                    open,
                    &mut s.annotations,
                    &features,
                    self.ann_via,
                )
                .map(Some),
                Err(e) => Err(e),
            };
            match saved {
                Ok(note) => {
                    merged_note = note;
                    self.ann_via = None;
                    p.stale.push(open.slide.clone());
                    self.unsaved.take_if(|u| {
                        let saved = !u.lost && u.slide == open.slide;
                        if saved {
                            self.toasts.take_back(&u.text);
                            self.ctx.request_repaint();
                        }
                        saved
                    });
                }
                Err(
                    patina_core::PatinaError::Forbidden(why)
                    | patina_core::PatinaError::Invalid(why),
                ) => refused = Some(why),
                // The server is out of reach: keep the changes and try
                // again shortly, rather than count them as saved.
                Err(
                    e @ (patina_core::PatinaError::Backend(_) | patina_core::PatinaError::Io(_)),
                ) if remote => offline = Some(e.to_string()),
                Err(e) => refused = Some(e.to_string()),
            }
            open.refused_generation = refused.is_some().then_some(generation);
        }
        let slide = open.slide.clone();
        let mut waiting = 0;
        if refused.is_some() || offline.is_some() {
            waiting = changed_count(&open.saved_features, &features_of(&s.annotations));
        }
        // Only the selection moved: there is nothing to lose.
        if refused.is_some() && waiting == 0 {
            refused = None;
            open.refused_generation = None;
            open.saved_generation = generation;
        }
        // Detections are kept only where the user may annotate.
        if det_generation != open.saved_detections && p.access.allows(patina_core::Action::Annotate)
        {
            // A server tells every window whose detections were saved, by
            // their fingerprint. A project on this computer has no use for
            // one, so its detections go to the file bit by bit.
            let (saved, fingerprint) = if remote || s.detections.is_empty() {
                let data = (!s.detections.is_empty()).then(|| s.detections.encode());
                let print = data.as_deref().map(patina_core::Detections::fingerprint);
                (p.store.save_detections(&p.id, &open.slide, data), print)
            } else {
                let saved = p.store.write_detections(&p.id, &open.slide, &s.detections);
                (saved, None)
            };
            match crate::loader::block_on(saved) {
                Ok(()) => {
                    open.saved_detections = det_generation;
                    open.detections_fingerprint = fingerprint;
                    if std::mem::take(&mut open.detections_replaced) {
                        replaced_note = Some(
                            "These detections replaced a run saved elsewhere since this slide opened (the newest run wins)"
                                .to_owned(),
                        );
                    }
                    p.stale.push(open.slide.clone());
                }
                Err(e) => {
                    open.saved_detections = det_generation;
                    error = Some(format!("Could not save detections: {e}"));
                }
            }
        }
        let display_changed = display_changed && p.access.allows(patina_core::Action::Organise);
        if display_changed {
            match crate::loader::block_on(p.store.save_display(
                &p.id,
                std::slice::from_ref(&open.slide),
                display.as_ref(),
            )) {
                Ok(()) => open.saved_display = display,
                Err(e) => error = Some(format!("Could not save display settings: {e}")),
            }
        }
        let first = open.retry_at.is_none();
        if offline.is_some() {
            open.retry_at = Some(clock + RETRY_EVERY);
        }
        let was_offline = offline.is_none() && open.retry_at.take().is_some();
        if offline.is_none() {
            open.dirty_since = None;
        }
        if let Some(why) = &refused {
            self.say_unsaved(slide.clone(), waiting, Some(why), clock);
        }
        if let Some(why) = offline {
            // The page has no other sign of it; the app's window does.
            if self.shell {
                self.say_unsaved(slide, waiting, None, clock);
            } else if first {
                log::warn!("annotations not saved, will retry: {why}");
                self.toasts.push(Notice::news("Offline: the server did not answer. Your changes are kept here and saved when it does"),
                    clock);
            }
            self.saved_at = None;
            self.ctx
                .request_repaint_after(std::time::Duration::from_secs_f64(RETRY_EVERY));
            return;
        }
        if let Some(e) = error {
            self.notice = Some(Notice::error(e));
            self.saved_at = None;
        } else if refused.is_some() {
            self.saved_at = None;
        } else {
            self.saved_at = Some(clock);
            if was_offline {
                self.toasts.push(
                    Notice::news("Back online: changes made offline are saved"),
                    clock,
                );
            }
        }
        if let Some(note) = replaced_note {
            self.toasts.push(Notice::news(note), clock);
        }
        if let Some(note) = merged_note {
            // The merged set is the accepted state now.
            self.ann_baseline = None;
            self.guard_annotations();
            let now = self.ctx.input(|i| i.time);
            self.toasts.push(Notice::news(note), now);
        }
    }
    /// Change one channel's display with `f`.
    fn edit_channel(
        &mut self,
        index: usize,
        f: impl FnOnce(&mut ChannelDisplay),
    ) -> Result<(), String> {
        let mut displays = self.channel_displays();
        let d = displays
            .get_mut(index)
            .ok_or_else(|| format!("no channel {index}"))?;
        f(d);
        self.set_channel_displays(displays)
    }

    fn set_channel(&mut self, index: usize, t: Toggle) -> Result<(), String> {
        self.edit_channel(index, |d| {
            d.visible = match t {
                Toggle::On => true,
                Toggle::Off => false,
                Toggle::Flip => !d.visible,
            }
        })
    }

    fn brightfield(&self) -> bool {
        let s = self.slide.as_ref();
        s.is_some_and(|s| s.info().channels.is_rgb())
    }

    /// Put what the open brightfield slide is stained with into analysis
    /// parameters that don't say. True when nobody said, so that H&E is
    /// assumed.
    fn know_stain(&self, params: &mut Value) -> bool {
        if !self.brightfield() {
            return false;
        }
        patina_core::stain::fill(params, self.slide_stain());
        params["stain"].is_null()
    }

    /// The view as JSON, for automation clients.
    fn channel_names(&self) -> Vec<String> {
        match self.slide.as_ref().map(|s| &s.info().channels) {
            Some(Channels::Multi { channels, .. }) => {
                channels.iter().map(|c| c.name.clone()).collect()
            }
            _ => Vec::new(),
        }
    }

    /// Collect a finished detection run, putting its objects on the slide
    /// it ran on.
    /// Pick up models installed since start (downloads, a new data
    /// folder): a detector for each new card, replacing any with its id.
    #[cfg(not(target_arch = "wasm32"))]
    fn rescan_models(&mut self) {
        self.rescan_models_with(None);
    }

    /// Rescan the model folders, plus `extra` (the folder a download just
    /// filled, which the data folder setting may no longer name by the
    /// time it finishes).
    #[cfg(not(target_arch = "wasm32"))]
    fn rescan_models_with(&mut self, extra: Option<&std::path::Path>) {
        let mut dirs = patina_analysis::model_dirs();
        if let Some(x) = extra
            && !dirs.iter().any(|d| d == x)
        {
            dirs.push(x.to_path_buf());
        }
        for d in patina_analysis::detectors_in(&dirs) {
            match self.detectors.iter_mut().find(|x| x.id() == d.id()) {
                Some(x) => *x = d,
                None => self.detectors.push(d),
            }
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn poll_download(&mut self) {
        let Some(d) = &mut self.download else {
            return;
        };
        let Some(result) = d.job.take() else {
            self.ctx
                .request_repaint_after(std::time::Duration::from_millis(100));
            return;
        };
        let d = self.download.take().expect("checked");
        let secs = d.started.elapsed().as_secs_f64();
        self.last_download = match result {
            Ok(offers) => {
                let names: Vec<&str> = offers.iter().map(|o| o.name.as_str()).collect();
                self.notice = Some(Notice::news(format!(
                    "Installed models: {}",
                    names.join(", ")
                )));
                self.rescan_models_with(Some(&d.dest));
                serde_json::json!({
                    "state": "done", "models": names, "folder": d.dest.display().to_string(),
                    "source": d.source, "seconds": secs,
                })
            }
            Err(e) => {
                let cancelled = e == patina_core::analysis::CANCELLED;
                self.notice = Some(if cancelled {
                    Notice::news("Model download cancelled")
                } else {
                    Notice::error(format!("Model download failed: {e}"))
                });
                serde_json::json!({
                    "state": if cancelled { "cancelled" } else { "failed" },
                    "error": if cancelled { Value::Null } else { Value::String(e) },
                    "source": d.source, "seconds": secs,
                })
            }
        };
    }

    /// The open project's server, by name, when the open slide is on one.
    fn server_name(&self) -> Option<String> {
        let p = self.project.as_ref()?;
        p.open.as_ref()?;
        p.server.as_ref()?;
        Some(p.source.clone())
    }

    /// Follow a job on the server; when it finishes, reload the slide's
    /// detections the server stored.
    fn poll_server_job(&mut self) {
        let Some(job) = &mut self.server_job else {
            return;
        };
        let now = self.ctx.input(|i| i.time);
        if !job.poll(now) {
            self.ctx
                .request_repaint_after(std::time::Duration::from_secs_f64(
                    crate::server_analysis::poll_secs(job.status.seconds),
                ));
            return;
        }
        let mut job = self.server_job.take().expect("checked");
        self.notice = Some(job.notice());
        let mut status = job.json();
        let same = self.project.as_ref().is_some_and(|p| {
            p.id == job.project && p.open.as_ref().is_some_and(|o| o.slide == job.slide)
        });
        if job.status.state == "done" {
            if same {
                let before = self.slide.as_ref().map(|s| s.detections.clone());
                let had_fp = self
                    .project
                    .as_ref()
                    .and_then(|p| p.open.as_ref())
                    .and_then(|o| o.detections_fingerprint.clone());
                match self.reload_detections() {
                    Ok(()) => {
                        let had = before.map(|cells| (had_fp, cells));
                        let before = had.and_then(|had| self.cells_before_job(&mut job, had));
                        if before.is_none() {
                            let text = "Undo can't take back this run: someone else changed the cells on this slide at the same time";
                            let now = self.ctx.input(|i| i.time);
                            self.toasts.push(Notice::news(text), now);
                        }
                        if let (Some(before), Some(s)) = (before, &self.slide) {
                            let label = if job.status.kind == "detect" {
                                "Find cells".to_owned()
                            } else {
                                format!("Measure {}", history::cells(s.detections.len()))
                            };
                            let lost = history::classes_lost(&before, &s.detections);
                            self.remember_swapped(label, before);
                            // Those kept as a set have their classes there.
                            if job.status.result["kept"].is_null() {
                                self.say_classes_lost(lost);
                            }
                        }
                        self.hidden.remove(&Layer::Detections);
                        if let Some(name) = job.status.result["kept"]["name"].as_str() {
                            self.sync_predictions();
                            self.notify(format!("The cells from before are kept as {name}"));
                        }
                        if job.status.kind == "detect" {
                            self.hidden.remove(&Layer::MeasurementPanel);
                        }
                    }
                    Err(e) => {
                        self.notice = Some(Notice::error(format!(
                            "Could not load the server's results: {e}"
                        )));
                        status["error"] = Value::String(e);
                    }
                }
            } else {
                // Stored on the server with its slide; shown when it opens.
                status["state"] = Value::String("stored".into());
            }
            self.log.push(
                self.actor,
                "analysis.finished",
                &serde_json::json!({ "on": "server", "job": job.status.id }),
                &Ok(job.status.result.clone()),
                actions::now_rfc3339(),
            );
        }
        self.last_analysis = status;
    }

    /// Replace the open slide's detections with the project's stored ones.
    fn reload_detections(&mut self) -> Result<(), String> {
        let (Some(p), Some(s)) = (&mut self.project, &mut self.slide) else {
            return Err("no slide open".into());
        };
        let remote = p.is_remote();
        let Some(open) = &mut p.open else {
            return Err("no slide open".into());
        };
        let (stored, fingerprint) = if remote {
            let bytes = crate::loader::block_on(p.store.load_detections(&p.id, &open.slide))
                .map_err(|e| e.to_string())?;
            let print = bytes.as_deref().map(patina_core::Detections::fingerprint);
            let read = bytes.as_deref().map(patina_core::Detections::decode);
            (read.transpose()?, print)
        } else {
            let read = p.store.read_detections(&p.id, &open.slide);
            let read = crate::loader::block_on(read).map_err(|e| e.to_string())?;
            (read, None)
        };
        open.detections_fingerprint = fingerprint;
        open.detections_replaced = false;
        let mut d = stored.unwrap_or_default();
        d.bump_generation_past(s.detections.generation());
        d.keep_class_order(s.detections.seen_classes());
        s.detections = d;
        s.follow_names();
        // This is what the server has: nothing to save back.
        open.saved_detections = s.detections.generation();
        Ok(())
    }

    /// Save `next` as the open slide's detections for a finished run, Undo or
    /// Redo on a server project, refusing when another device saved different
    /// detections since (#753).
    fn save_detections_over(
        &mut self,
        next: &patina_core::Detections,
    ) -> Result<(), history::UndoDetectionsError> {
        let Some(p) = self.project.as_mut() else {
            return Ok(());
        };
        if !p.is_remote() || !p.access.allows(patina_core::Action::Annotate) {
            return Ok(());
        }
        let Some(open) = p.open.as_mut() else {
            return Ok(());
        };
        let data = (!next.is_empty()).then(|| next.encode());
        let next_fp = data.as_deref().map(patina_core::Detections::fingerprint);
        let expected = open.detections_fingerprint.clone();
        match crate::loader::block_on(p.store.save_detections_if_match(
            &p.id,
            &open.slide,
            data,
            expected.as_deref(),
        )) {
            Ok(()) => {
                open.detections_fingerprint = next_fp;
                open.detections_replaced = false;
                p.stale.push(open.slide.clone());
                Ok(())
            }
            Err(patina_core::PatinaError::Conflict { .. }) => match self.reload_detections() {
                Ok(()) => Err(history::UndoDetectionsError::Conflict),
                Err(e) => Err(history::UndoDetectionsError::Other(e)),
            },
            Err(e) => Err(history::UndoDetectionsError::Other(e.to_string())),
        }
    }

    /// Put a finished run's cells into the open slide's, and on a server
    /// project save them at once: only over the set this window has. When
    /// someone else saved cells meanwhile, the run goes into theirs instead,
    /// so that it takes the place of cells in its own area only (#813).
    /// Another model's cells in that set are kept first.
    fn merge_run(
        &mut self,
        region: &patina_core::analysis::Region,
        out: patina_core::analysis::DetectorOutput,
    ) -> MergedRun {
        let shared = self.project.as_ref().is_some_and(|p| {
            p.is_remote() && p.open.is_some() && p.access.allows(patina_core::Action::Annotate)
        });
        let mut tries = 0;
        loop {
            tries += 1;
            let kept = self.keep_before_run(region, &out.run);
            let s = self.slide.as_mut().expect("a slide is open");
            let before = s.detections.clone();
            let added = analysis::apply(&mut s.detections, region, out.clone());
            let done = |unsaved| MergedRun {
                added,
                before,
                kept,
                unsaved,
            };
            if !shared {
                return done(None);
            }
            let next = s.detections.clone();
            match self.save_detections_over(&next) {
                Ok(()) => {
                    self.mark_detections_saved();
                    return done(None);
                }
                // The other set is in the window now, and nothing of it is
                // lost yet.
                Err(history::UndoDetectionsError::Conflict) => {
                    self.unkeep(&done(None).kept);
                    if tries < 5 {
                        continue;
                    }
                    let s = self.slide.as_ref().expect("a slide is open");
                    let why = "others keep saving cells on this slide. Run it again".to_owned();
                    return MergedRun {
                        added: 0,
                        before: s.detections.clone(),
                        kept: Vec::new(),
                        unsaved: Some(why),
                    };
                }
                Err(history::UndoDetectionsError::Other(e)) => {
                    self.mark_detections_saved();
                    return done(Some(e));
                }
            }
        }
    }

    /// Record that the open slide's current detections are already saved on
    /// the server, so autosave does not upload them again.
    fn mark_detections_saved(&mut self) {
        let (Some(p), Some(s)) = (&mut self.project, &self.slide) else {
            return;
        };
        if !p.is_remote() || !p.access.allows(patina_core::Action::Annotate) {
            return;
        }
        if let Some(open) = &mut p.open {
            open.saved_detections = s.detections.generation();
        }
    }

    /// Start fetching `slide`'s detections from `url`.
    #[cfg(target_arch = "wasm32")]
    fn fetch_detections(&self, slide: String, url: String) -> PendingDetections {
        let result = std::rc::Rc::new(std::cell::RefCell::new(None));
        let read = std::rc::Rc::new(std::cell::Cell::new((0, None)));
        let (out, ctx) = (result.clone(), self.ctx.clone());
        let far = read.clone();
        wasm_bindgen_futures::spawn_local(async move {
            let r = match patina_remote::http::fetch_bytes_with_header(
                &url,
                Some(patina_remote::http::FINGERPRINT_HEADER),
                |n, of| {
                    far.set((n, of));
                    ctx.request_repaint();
                },
            )
            .await
            {
                Ok((_, _, bytes)) if bytes.is_empty() => Ok(None),
                Ok((_, fp, bytes)) => Ok(Some((bytes, fp))),
                // Older servers answer 404 for none.
                Err(patina_core::PatinaError::NotFound(_)) => Ok(None),
                Err(e) => Err(e.to_string()),
            };
            *out.borrow_mut() = Some(r);
            ctx.request_repaint();
        });
        PendingDetections {
            slide,
            again: None,
            read,
            result,
        }
    }

    /// Start fetching the list of genes that were counted in the open
    /// slide's cells, if any were.
    #[cfg(target_arch = "wasm32")]
    fn fetch_genes(&mut self) {
        let (Some(p), Some(s)) = (&self.project, &self.slide) else {
            return;
        };
        let Some(open) = &p.open else { return };
        let counted = s.detections.runs.iter().any(|r| r["genes"].is_string());
        if !counted || s.detections.genes().is_some() {
            return;
        }
        let (store, id, slide) = (p.store.clone(), p.id.clone(), open.slide.clone());
        let result = std::rc::Rc::new(std::cell::RefCell::new(None));
        self.pending_genes = Some(PendingGenes {
            slide: slide.clone(),
            result: result.clone(),
        });
        let ctx = self.ctx.clone();
        wasm_bindgen_futures::spawn_local(async move {
            let r = store.load_gene_list(&id, &slide).await;
            *result.borrow_mut() = Some(r.map_err(|e| e.to_string()));
            ctx.request_repaint();
        });
    }

    /// Take in the list of genes once it is here.
    #[cfg(target_arch = "wasm32")]
    fn poll_genes(&mut self) {
        let Some(pending) = &self.pending_genes else {
            return;
        };
        let Some(result) = pending.result.borrow_mut().take() else {
            return;
        };
        let slide = pending.slide.clone();
        self.pending_genes = None;
        if self.open_project_slide_id() != Some(slide) {
            return;
        }
        let Some(s) = &mut self.slide else { return };
        let read = result.and_then(|b| {
            b.map(|b| patina_core::genes::Genes::decode_list(&b))
                .transpose()
        });
        match read {
            Ok(Some(genes)) => {
                s.detections.set_genes(Arc::new(genes));
            }
            Ok(None) => {}
            Err(e) => {
                let now = self.ctx.input(|i| i.time);
                self.toasts.push(
                    Notice::error(format!("Could not read this slide's genes: {e}")),
                    now,
                );
            }
        }
    }

    /// Take in detections that have arrived for the open slide.
    #[cfg(target_arch = "wasm32")]
    fn poll_detections(&mut self) {
        let Some(pending) = &self.pending_detections else {
            return;
        };
        let Some(result) = pending.result.borrow_mut().take() else {
            return;
        };
        let slide = pending.slide.clone();
        let again = pending.again.clone();
        self.pending_detections = None;
        if let Some(had) = again {
            return self.cells_fetched_again(slide, had, result);
        }
        let outcome = {
            let (Some(p), Some(s)) = (&mut self.project, &mut self.slide) else {
                return;
            };
            let Some(open) = &mut p.open else { return };
            // Another slide is open now, or detections were made here
            // meanwhile (those are newer than the stored ones).
            if open.slide != slide || s.detections.generation() != open.saved_detections {
                return;
            }
            // Where nothing is saved back, no save of ours can come back
            // to tell apart; hashing every byte would only hold up the page.
            let read_only = !p.access.allows(patina_core::Action::Annotate);
            match result.and_then(|b| {
                b.map(|(b, header_fp)| {
                    patina_core::Detections::decode(&b).map(|d| {
                        let fp = header_fp.or_else(|| {
                            (!read_only).then(|| patina_core::Detections::fingerprint(&b))
                        });
                        (d, fp)
                    })
                })
                .transpose()
            }) {
                Ok(Some((mut d, fingerprint))) => {
                    d.bump_generation_past(s.detections.generation());
                    d.keep_class_order(s.detections.seen_classes());
                    s.detections = d;
                    s.follow_names();
                    open.saved_detections = s.detections.generation();
                    open.detections_fingerprint = fingerprint;
                    Ok(true)
                }
                Ok(None) => Ok(false),
                Err(e) => Err(e),
            }
        };
        if !matches!(outcome, Ok(true)) {
            self.pending_measurements = None;
        }
        match outcome {
            Ok(true) => {
                self.fit_detection_panels(false);
                self.fetch_genes();
            }
            Ok(false) => {}
            Err(e) => {
                let now = self.ctx.input(|i| i.time);
                self.toasts.push(
                    Notice::error(format!("Could not read detections: {e}")),
                    now,
                );
            }
        }
    }

    /// Start fetching `slide`'s saved prediction layers in the browser build.
    #[cfg(target_arch = "wasm32")]
    fn fetch_predictions(
        &self,
        store: Arc<dyn patina_core::ProjectStore>,
        project: patina_core::ProjectId,
        slide: String,
    ) -> PendingPredictions {
        let result = std::rc::Rc::new(std::cell::RefCell::new(None));
        let (out, ctx, slide_id) = (result.clone(), self.ctx.clone(), slide.clone());
        let open = self.open_project_slide_id().as_ref() == Some(&slide);
        let here = self.slide.as_ref().filter(|_| open);
        let have = here.map_or_else(Vec::new, |s| s.predictions.stored());
        let generation = here.map_or((0, 0), OpenSlide::layers_generation);
        wasm_bindgen_futures::spawn_local(async move {
            let loaded: Result<FetchedPredictions, String> = async {
                let all = match store.list_predictions(&project, &slide_id).await {
                    Ok(list) => list,
                    Err(patina_core::PatinaError::NotFound(_))
                    | Err(patina_core::PatinaError::Unsupported(_)) => Vec::new(),
                    Err(e) => return Err(e.to_string()),
                };
                let mut new = Vec::new();
                for s in all.iter().filter(|s| s.kind != "cells") {
                    if have.contains(&s.fingerprint) {
                        continue;
                    }
                    match store.load_prediction(&project, &slide_id, &s.id).await {
                        Ok(Some(bytes)) => match patina_core::PredictionLayer::decode(&bytes) {
                            Ok(layer) => new.push((layer, s.fingerprint.clone())),
                            Err(e) => log::warn!("could not decode prediction {}: {e}", s.id),
                        },
                        Ok(None) => {}
                        Err(e) => log::warn!("could not load prediction {}: {e}", s.id),
                    }
                }
                Ok(FetchedPredictions { all, new })
            }
            .await;
            *out.borrow_mut() = Some(loaded);
            ctx.request_repaint();
        });
        PendingPredictions {
            slide,
            generation,
            result,
        }
    }

    /// Take in prediction layers that have arrived for the open slide.
    #[cfg(target_arch = "wasm32")]
    fn poll_predictions(&mut self) {
        let Some(pending) = &self.pending_predictions else {
            return;
        };
        let Some(result) = pending.result.borrow_mut().take() else {
            return;
        };
        let (slide, generation) = (pending.slide.clone(), pending.generation);
        self.pending_predictions = None;
        if self.open_project_slide_id() != Some(slide) {
            return;
        }
        // Something changed here while they were on their way: ask again.
        let now = self.slide.as_ref().map(OpenSlide::layers_generation);
        if result.is_ok() && now != Some(generation) {
            self.sync_predictions();
            return;
        }
        let Some(s) = &mut self.slide else { return };
        match result {
            Ok(found) => {
                s.predictions.keep(&found.all);
                s.cell_sets.follow(&found.all);
                for (layer, stored) in found.new {
                    s.predictions.absorb(layer, stored);
                }
            }
            Err(e) => {
                log::warn!("could not read prediction layers: {e}");
            }
        }
    }

    /// Refuse to go on if layer `id` was saved elsewhere since this window
    /// read it: what is shown here is no longer what would be lost.
    fn prediction_as_shown(&self, id: &str) -> Result<(), String> {
        let shown = self.slide.as_ref().and_then(|s| s.predictions.get(id));
        self.prediction_is(id, shown.map(|e| &e.layer))
    }

    /// Refuse to go on unless the store has layer `id` as `expect`.
    pub(super) fn prediction_is(
        &self,
        id: &str,
        expect: Option<&patina_core::PredictionLayer>,
    ) -> Result<(), String> {
        let Some(p) = &self.project else {
            return Ok(());
        };
        let Some(open) = &p.open else {
            return Ok(());
        };
        let there = crate::loader::block_on(p.store.list_predictions(&p.id, &open.slide))
            .map_err(|e| format!("Could not read prediction layer {id:?}: {e}"))?;
        let there = there.into_iter().find(|l| l.id == id).map(|l| l.content);
        if there == expect.map(patina_core::PredictionLayer::content_fingerprint) {
            Ok(())
        } else {
            Err("The prediction layer was changed elsewhere in the meantime".into())
        }
    }

    /// The open slide's prediction layers changed on the server: read the
    /// ones that are new here, and take away those that are gone.
    #[cfg(not(target_arch = "wasm32"))]
    fn sync_predictions(&mut self) {
        let Some(p) = &self.project else { return };
        let Some(open) = &p.open else { return };
        let Some(s) = &mut self.slide else { return };
        let list = match crate::loader::block_on(p.store.list_predictions(&p.id, &open.slide)) {
            Ok(list) => list,
            Err(e) => return log::warn!("prediction layers: {e}"),
        };
        s.predictions.keep(&list);
        s.cell_sets.follow(&list);
        for sum in list.into_iter().filter(|s| s.kind != "cells") {
            if s.predictions.has(&sum) {
                continue;
            }
            match crate::loader::block_on(p.store.load_prediction(&p.id, &open.slide, &sum.id)) {
                Ok(Some(bytes)) => match patina_core::PredictionLayer::decode(&bytes) {
                    Ok(layer) => {
                        s.predictions.absorb(layer, sum.fingerprint);
                    }
                    Err(e) => log::warn!("prediction layer {}: {e}", sum.id),
                },
                Ok(None) => {}
                Err(e) => log::warn!("prediction layer {}: {e}", sum.id),
            }
        }
    }

    /// A tab hears of what others save only once it joined the viewer relay,
    /// so it also looks every [`SYNC_EVERY`] seconds, as for annotations.
    #[cfg(target_arch = "wasm32")]
    fn poll_saved_predictions(&mut self, now: f64) {
        let may = |p: &crate::project::Session| {
            p.is_remote() && p.access.allows(patina_core::Action::Annotate)
        };
        if self.pending_predictions.is_some()
            || now - self.predictions_poll_at < SYNC_EVERY
            || !self.project.as_ref().is_some_and(may)
        {
            return;
        }
        self.predictions_poll_at = now;
        self.sync_predictions();
        self.ctx
            .request_repaint_after(std::time::Duration::from_secs_f64(SYNC_EVERY));
    }

    /// The same in the browser, where they are fetched while the page goes on.
    #[cfg(target_arch = "wasm32")]
    fn sync_predictions(&mut self) {
        self.pending_predictions = self.project.as_ref().and_then(|p| {
            let slide = p.open.as_ref()?.slide.clone();
            Some(self.fetch_predictions(p.store.clone(), p.id.clone(), slide))
        });
    }

    /// Persist a prediction layer (or remove it when `layer` is `None`) to the
    /// open project slide's store, if the slide belongs to a project.
    pub(super) fn save_prediction_to_store(
        &self,
        layer_id: &str,
        layer: Option<&patina_core::PredictionLayer>,
    ) -> Result<(), String> {
        let Some(p) = &self.project else {
            return Ok(());
        };
        let Some(open) = &p.open else {
            return Ok(());
        };
        let data = layer.map(patina_core::PredictionLayer::encode);
        crate::loader::block_on(p.store.save_prediction(&p.id, &open.slide, layer_id, data))
            .map_err(|e| format!("Could not save prediction layer {layer_id:?}: {e}"))
    }

    fn poll_embed(&mut self) {
        let Some(run) = &mut self.embed else {
            return;
        };
        let Some(result) = run.job.take() else {
            self.ctx
                .request_repaint_after(std::time::Duration::from_millis(100));
            return;
        };
        let run = self.embed.take().expect("checked");
        let now = self.now();
        self.last_analysis = match result {
            Ok((y, params)) => match self
                .slide
                .as_mut()
                .filter(|s| Arc::ptr_eq(&s.source, &run.source))
            {
                Some(s) => {
                    let out = crate::explore::finish_embedding(
                        &mut s.detections,
                        &mut s.explore,
                        &run.spec,
                        &y,
                        params,
                        now,
                    );
                    if run.spec.plot {
                        self.hidden.remove(&Layer::ExplorePanel);
                    }
                    self.notice = Some(Notice::news(format!(
                        "{} of {} cells done",
                        run.spec.method.to_uppercase(),
                        out["cells"]
                    )));
                    out
                }
                None => serde_json::json!({"state": "dropped", "task": "embedding"}),
            },
            Err(e) => {
                self.notice = Some(Notice::error(format!("Embedding failed: {e}")));
                serde_json::json!({"state": "failed", "task": "embedding", "error": e})
            }
        };
    }

    /// Open the image of a Xenium run, unless it is open, and start reading
    /// its cells, unless they are on it.
    #[cfg(not(target_arch = "wasm32"))]
    fn open_xenium_run(&mut self, path: &std::path::Path, again: bool) -> Result<Value, String> {
        use patina_analysis::xenium::{Folder, TAG};
        if self.xenium.is_some() {
            return Err("another spatial run is still being read".into());
        }
        let mut run = Folder::around(path).ok_or_else(|| {
            format!(
                "{} is not the folder of a Xenium run: it has neither experiment.xenium nor the image and the cells under the names a run gives them",
                path.display()
            )
        })?;
        let image = run.image()?;
        let full = |p: &std::path::Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_owned());
        let shown = |s: &Self| {
            let uri = s.slide.as_ref().and_then(|s| s.uri.clone());
            uri.is_some_and(|u| full(std::path::Path::new(&u)) == full(&image))
        };
        if !shown(self) {
            self.open_target(&image.to_string_lossy());
            self.take_error()?;
        }
        let name = image.to_string_lossy().into_owned();
        let s = self.slide.as_ref().ok_or("the image did not open")?;
        let has_cells = s.detections.runs.iter().any(|r| r["catalogLayer"] == TAG);
        let has_genes = s.detections.genes().is_some();
        if has_cells && has_genes && !again {
            return Ok(
                serde_json::json!({ "image": name, "state": "done", "cells": s.detections.len() }),
            );
        }
        if !self.may_annotate() {
            return Err("the image is open, but this project can only be looked at, so its cells can't be added".into());
        }
        let restore_genes_only = has_cells && !has_genes && !again;
        let source = s.source.clone();
        run.set_pixel(source.info().microns_per_pixel);
        let job = crate::loader::Job::spawn(&self.ctx, move || {
            run.read().map(crate::genes::SpatialCells::Xenium)
        });
        self.xenium = Some(crate::genes::Reading {
            task: "xenium",
            label: "Xenium",
            source,
            started: std::time::Instant::now(),
            restore_genes_only,
            job,
        });
        self.notice = Some(Notice::progress(if restore_genes_only {
            "Reading the gene counts of the Xenium run…"
        } else {
            "Reading the cells of the Xenium run…"
        }));
        Ok(serde_json::json!({ "image": name, "state": "running" }))
    }

    /// Open the full-size H&E image of a Space Ranger 4+ Visium HD run, unless
    /// it is already open, and start reading Space Ranger's cells and gene
    /// counts in the background.
    #[cfg(not(target_arch = "wasm32"))]
    fn open_visium_hd_run(
        &mut self,
        path: &std::path::Path,
        explicit_image: Option<&std::path::Path>,
        again: bool,
    ) -> Result<Value, String> {
        use patina_analysis::visium_hd::{Folder, ImageLookup, TAG};
        if self.xenium.is_some() {
            return Err("another spatial run is still being read".into());
        }
        if patina_analysis::visium_hd::is_older_run(path) {
            let fallback = explicit_image
                .map(std::path::Path::to_path_buf)
                .or_else(|| match patina_analysis::visium_hd::older_run_image(path) {
                    ImageLookup::One(p) => Some(p),
                    _ => None,
                });
            if let Some(img) = fallback {
                self.open_target(&img.to_string_lossy());
                self.take_error()?;
                return Err(
                    "this Visium HD run has no cells: Space Ranger 4 or later is needed for cell outlines (opened the H&E image alone)".into(),
                );
            }
            return Err(
                "this Visium HD run has no cells: Space Ranger 4 or later is needed for cell outlines".into(),
            );
        }
        let mut run = Folder::open(path)?;
        let image = match explicit_image {
            Some(p) => {
                if !p.exists() {
                    return Err(format!("H&E image not found: {}", p.display()));
                }
                p.to_path_buf()
            }
            None => match run.image() {
                ImageLookup::One(p) => p,
                ImageLookup::None => {
                    return Err(format!(
                        "no full-size H&E image was found beside {} — pass image or choose it with File > Open Visium HD run…",
                        run.dir().display()
                    ));
                }
                ImageLookup::Multiple(paths) => {
                    let names: Vec<String> = paths
                        .iter()
                        .filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
                        .collect();
                    return Err(format!(
                        "more than one slide image was found beside {} ({}) — pass image to choose the matching full-size H&E",
                        run.dir().display(),
                        names.join(", ")
                    ));
                }
            },
        };
        let full = |p: &std::path::Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_owned());
        let shown = |s: &Self| {
            let uri = s.slide.as_ref().and_then(|s| s.uri.clone());
            uri.is_some_and(|u| full(std::path::Path::new(&u)) == full(&image))
        };
        if !shown(self) {
            self.open_target(&image.to_string_lossy());
            self.take_error()?;
        }
        let name = image.to_string_lossy().into_owned();
        let s = self.slide.as_ref().ok_or("the image did not open")?;
        let has_cells = s.detections.runs.iter().any(|r| r["catalogLayer"] == TAG);
        let has_genes = s.detections.genes().is_some();
        if has_cells && has_genes && !again {
            return Ok(
                serde_json::json!({ "image": name, "state": "done", "cells": s.detections.len() }),
            );
        }
        if !self.may_annotate() {
            return Err("the image is open, but this project can only be looked at, so its cells can't be added".into());
        }
        let restore_genes_only = has_cells && !has_genes && !again;
        let source = s.source.clone();
        let info = source.info();
        let level0 = info.levels.first().ok_or("the image has no levels")?;
        // Strict pixel-size priority: OME-XML / trusted scanner metadata first,
        // then scalefactors_json.json; never plain-TIFF XResolution alone
        // (neither OmeTiffSlide's "TIFF" nor wsi-rs's "generic-tiff").
        let plain_tiff = info.vendor.as_deref().is_some_and(|v| {
            v.eq_ignore_ascii_case("tiff") || v.eq_ignore_ascii_case("generic-tiff")
        });
        let trusted_mpp = (!plain_tiff).then_some(info.microns_per_pixel).flatten();
        run.set_image(level0.width, level0.height, trusted_mpp);
        // Propagate scalefactors_json.json pixel size to the open slide when the
        // image itself lacks OME-XML/scanner MPP, so scale bar, areas, and
        // densities per mm² all follow the same priority order.
        if trusted_mpp.is_none()
            && let Some(sf_mpp) = run.pixel_size_um()
            && let Some(s) = self.slide.as_mut()
        {
            s.info.microns_per_pixel = Some(f64::from(sf_mpp));
        }
        let job = crate::loader::Job::spawn(&self.ctx, move || {
            run.read().map(crate::genes::SpatialCells::VisiumHd)
        });
        self.xenium = Some(crate::genes::Reading {
            task: "visium-hd",
            label: "Visium HD",
            source,
            started: std::time::Instant::now(),
            restore_genes_only,
            job,
        });
        self.notice = Some(Notice::progress(if restore_genes_only {
            "Reading the gene counts of the Visium HD run…"
        } else {
            "Reading the cells of the Visium HD run…"
        }));
        Ok(serde_json::json!({ "image": name, "state": "running" }))
    }

    /// Whether the bottom-left status pill ("Saving…", "Saved", loading, etc.)
    /// is currently visible above the scale bar, so legends lift clear of it.
    fn status_shown(&self, now: f64) -> bool {
        let Some(s) = &self.slide else { return false };
        let sync = self.sync_status();
        let kind = sync
            .as_ref()
            .and_then(|v| v["state"].as_str().map(str::to_owned));
        let saved = self.saved_at.filter(|t| now - t < 4.0);
        let row = self.still_loading().is_some()
            || saved.is_some()
            || matches!(
                kind.as_deref(),
                Some("conflict" | "offline" | "refused" | "saving")
            )
            || self.analysis.is_some()
            || (s.detections.is_empty() && self.detections_loading())
            || self.measurements_loading()
            || self.readout.is_some();
        #[cfg(not(target_arch = "wasm32"))]
        let row = row || self.compare.job.is_some();
        row || s.first_error.is_some()
    }

    /// The Xenium run the open slide is of.
    #[cfg(not(target_arch = "wasm32"))]
    fn run_of_slide(&mut self) -> Option<&patina_analysis::xenium::Folder> {
        let key = self.slide_key()?;
        if self.xenium_run.as_ref().map(|r| &r.0) != Some(&key) {
            let run = patina_analysis::xenium::Folder::around(std::path::Path::new(&key.0));
            // Its own image, not one that was put beside it.
            let mut run = run.filter(|r| r.is_image(std::path::Path::new(&key.0)));
            if let (Some(run), Some(s)) = (&mut run, &self.slide) {
                run.set_pixel(s.source.info().microns_per_pixel);
            }
            self.xenium_run = Some((key, run));
        }
        self.xenium_run.as_ref()?.1.as_ref()
    }

    /// The Space Ranger 4+ Visium HD run beside the open H&E slide, if any.
    #[cfg(not(target_arch = "wasm32"))]
    fn visium_hd_run_of_slide(&mut self) -> Option<&patina_analysis::visium_hd::Folder> {
        let key = self.slide_key()?;
        if self.visium_hd_run.as_ref().map(|r| &r.0) != Some(&key) {
            let path = std::path::Path::new(&key.0);
            let run = patina_analysis::visium_hd::Folder::around(path).filter(|r| r.is_image(path));
            self.visium_hd_run = Some((key, run));
        }
        self.visium_hd_run.as_ref()?.1.as_ref()
    }

    /// Are the cells of its Xenium run on the open slide?
    #[cfg(not(target_arch = "wasm32"))]
    fn has_xenium_cells(&self) -> bool {
        let runs = self.slide.as_ref().map(|s| &s.detections.runs);
        let tag = patina_analysis::xenium::TAG;
        runs.is_some_and(|r| r.iter().any(|r| r["catalogLayer"] == tag))
    }

    /// Are the cells of its Visium HD run on the open slide?
    #[cfg(not(target_arch = "wasm32"))]
    fn has_visium_hd_cells(&self) -> bool {
        let runs = self.slide.as_ref().map(|s| &s.detections.runs);
        let tag = patina_analysis::visium_hd::TAG;
        runs.is_some_and(|r| r.iter().any(|r| r["catalogLayer"] == tag))
    }

    /// Offer to add the cells of a Xenium or Visium HD run beside the open
    /// slide, while its cells or gene counts are not yet on the slide and may
    /// be added.
    #[cfg(not(target_arch = "wasm32"))]
    fn xenium_offer(&mut self) -> Option<crate::genes::RunOffer> {
        if self.xenium.is_some() || !self.may_annotate() {
            return None;
        }
        let has_genes = self
            .slide
            .as_ref()
            .is_some_and(|s| s.detections.genes().is_some());
        if (!self.has_xenium_cells() || !has_genes)
            && let Some(dir) = self
                .run_of_slide()
                .map(|r| r.dir().to_string_lossy().into_owned())
        {
            let (note, action) = if self.has_xenium_cells() {
                (
                    "The gene counts for this Xenium run are not in the project. Read the run again to restore them.",
                    "Restore gene counts",
                )
            } else {
                (
                    "This image has cells and gene counts beside it, from the Xenium software.",
                    "Add its cells and genes",
                )
            };
            return Some(crate::genes::RunOffer {
                title: "Xenium run",
                note,
                action,
                command: "file.open-xenium",
                args: serde_json::json!({ "path": dir }),
            });
        }
        if (!self.has_visium_hd_cells() || !has_genes)
            && let Some(dir) = self
                .visium_hd_run_of_slide()
                .map(|r| r.dir().to_string_lossy().into_owned())
            && let Some(slide) = self.slide_key().map(|k| k.0)
        {
            let (note, action) = if self.has_visium_hd_cells() {
                (
                    "The gene counts for this Visium HD run are not in the project. Read the run again to restore them.",
                    "Restore gene counts",
                )
            } else {
                (
                    "This image has cells and gene counts beside it, from Space Ranger.",
                    "Add its cells and genes",
                )
            };
            return Some(crate::genes::RunOffer {
                title: "Visium HD run",
                note,
                action,
                command: "file.open-visium-hd",
                args: serde_json::json!({ "path": dir, "image": slide }),
            });
        }
        None
    }

    /// Take in the transcripts that have been read.
    #[cfg(not(target_arch = "wasm32"))]
    fn poll_transcripts(&mut self) {
        let mut shown = std::mem::take(&mut self.transcripts);
        shown.follow(self.slide_key());
        if shown.busy() {
            let ctx = self.ctx.clone();
            if let Some(e) = shown.poll(self.run_of_slide(), &ctx) {
                let text = format!("Could not read the transcripts: {e}");
                self.notice = Some(Notice::error(text));
            }
        }
        self.transcripts = shown;
    }

    /// Put a Xenium or Visium HD run's cells on its image once they are read.
    #[cfg(not(target_arch = "wasm32"))]
    fn poll_xenium(&mut self) {
        let Some(run) = &mut self.xenium else { return };
        let Some(result) = run.job.take() else {
            self.ctx
                .request_repaint_after(std::time::Duration::from_millis(100));
            return;
        };
        let run = self.xenium.take().expect("checked");
        let secs = run.started.elapsed().as_secs_f64();
        let same = |s: &&mut OpenSlide| Arc::ptr_eq(&s.source, &run.source);
        self.last_analysis = match (result, self.slide.as_mut().filter(same)) {
            (Ok(cells), Some(s)) if run.restore_genes_only => {
                let before = s.detections.clone();
                let left_out = cells.without_outline();
                let uncounted = cells.uncounted_outlines();
                match cells.attach_genes_to(&mut s.detections) {
                    Ok(n) => {
                        let genes = s
                            .detections
                            .genes()
                            .map_or(0, |g| g.features().iter().filter(|f| f.is_gene()).count());
                        self.remember_swapped(
                            format!("Restore gene counts for {}", history::cells(n)),
                            before,
                        );
                        let mut text = format!(
                            "Restored counts of {} genes for {} (cell classes and measurements kept). Choose a gene under \"Colour by\"",
                            annotate::thousands(genes),
                            history::cells(n)
                        );
                        if self.project.as_ref().is_some_and(|p| p.is_remote()) {
                            text += ". A server keeps the cells and the genes you colour by, not the other counts";
                        }
                        self.notice = Some(Notice::news(text));
                        let mut status = serde_json::json!({
                            "state": "done", "task": run.task, "cells": n, "genes": genes,
                            "restored_genes": true,
                            "cells_without_outline": left_out, "seconds": secs,
                        });
                        if run.task == "visium-hd" || uncounted > 0 {
                            status["outlines_without_counts"] = serde_json::json!(uncounted);
                        }
                        status
                    }
                    Err(e) => {
                        self.notice = Some(Notice::error(format!(
                            "Could not restore the {} run's gene counts: {e}",
                            run.label
                        )));
                        serde_json::json!({ "state": "failed", "task": run.task, "error": e, "seconds": secs })
                    }
                }
            }
            (Ok(cells), Some(s)) => {
                let before = s.detections.clone();
                let left_out = cells.without_outline();
                let uncounted = cells.uncounted_outlines();
                let time = actions::now_rfc3339().unwrap_or_default();
                let n = cells.add_to(&mut s.detections, &time);
                let genes = s
                    .detections
                    .genes()
                    .map_or(0, |g| g.features().iter().filter(|f| f.is_gene()).count());
                self.remember_swapped(format!("Add {}", history::cells(n)), before);
                let mut text = if uncounted > 0 {
                    format!(
                        "Added {} ({} with no counts) with counts of {} genes. Choose a gene under \"Colour by\"",
                        history::cells(n),
                        annotate::thousands(uncounted),
                        annotate::thousands(genes)
                    )
                } else {
                    format!(
                        "Added {} with counts of {} genes. Choose a gene under \"Colour by\"",
                        history::cells(n),
                        annotate::thousands(genes)
                    )
                };
                if left_out > 0 {
                    text += &format!(". {} without an outline left out", history::cells(left_out));
                }
                if self.project.as_ref().is_some_and(|p| p.is_remote()) {
                    text += ". A server keeps the cells and the genes you colour by, not the other counts";
                }
                self.notice = Some(Notice::news(text));
                self.hidden.remove(&Layer::Detections);
                let mut status = serde_json::json!({
                    "state": "done", "task": run.task, "cells": n, "genes": genes,
                    "cells_without_outline": left_out, "seconds": secs,
                });
                if run.task == "visium-hd" || uncounted > 0 {
                    status["outlines_without_counts"] = serde_json::json!(uncounted);
                }
                status
            }
            (Ok(_), None) => {
                serde_json::json!({ "state": "dropped", "task": run.task, "seconds": secs })
            }
            (Err(e), _) => {
                self.notice = Some(Notice::error(format!(
                    "Could not read the {} run's cells: {e}",
                    run.label
                )));
                serde_json::json!({ "state": "failed", "task": run.task, "error": e, "seconds": secs })
            }
        };
    }

    fn poll_measure(&mut self) {
        let Some(run) = &mut self.measure else {
            return;
        };
        let Some(result) = run.job.take() else {
            self.ctx
                .request_repaint_after(std::time::Duration::from_millis(100));
            return;
        };
        let run = self.measure.take().expect("checked");
        let secs = run.started.elapsed().as_secs_f64();
        self.last_analysis = match result {
            Ok(out) => match self
                .slide
                .as_mut()
                .filter(|s| Arc::ptr_eq(&s.source, &run.source))
            {
                Some(s) => {
                    let before = s.detections.clone();
                    let (cells, columns) =
                        crate::multiplex_ui::MeasureRun::finish(&run.ids, &mut s.detections, out);
                    self.remember_swapped(format!("Measure {}", history::cells(cells)), before);
                    self.notice = Some(Notice::news(format!(
                        "Measured {columns} values in {cells} cells in {secs:.1} s"
                    )));
                    serde_json::json!({"state": "done", "task": "measure", "cells": cells, "columns": columns, "seconds": secs})
                }
                None => serde_json::json!({"state": "dropped", "task": "measure", "seconds": secs}),
            },
            Err(e) => {
                let cancelled = e == "cancelled";
                self.notice = Some(if cancelled {
                    Notice::news("Measuring cancelled")
                } else {
                    Notice::error(format!("Measuring failed: {e}"))
                });
                serde_json::json!({
                    "state": if cancelled { "cancelled" } else { "failed" },
                    "task": "measure",
                    "error": if cancelled { Value::Null } else { Value::String(e) },
                    "seconds": secs,
                })
            }
        };
    }

    fn poll_analysis(&mut self) {
        let Some(run) = &mut self.analysis else {
            return;
        };
        let Some(result) = run.job.take() else {
            self.ctx
                .request_repaint_after(std::time::Duration::from_millis(100));
            return;
        };
        let run = self.analysis.take().expect("checked");
        let secs = run.started.elapsed().as_secs_f64();
        match result {
            Ok(out) => {
                let same = self
                    .slide
                    .as_ref()
                    .is_some_and(|s| Arc::ptr_eq(&s.source, &run.source));
                let summary = out.run.clone();
                if same {
                    let done = self.merge_run(&run.region, out);
                    let n = done.added;
                    let mut news = format!("{}: {n} objects in {secs:.1} s", run.label);
                    if let Some(l) = done.kept.first().and_then(|k| k.now.as_ref()) {
                        news += &format!(". The cells from before are kept as {}", l.name);
                    }
                    let s = self.slide.as_ref().expect("checked");
                    if n > 0 || s.detections.len() != done.before.len() {
                        let label = format!("Find {}", history::cells(n));
                        let lost = history::classes_lost(&done.before, &s.detections);
                        let lost = if done.kept.is_empty() { lost } else { 0 };
                        let cells = Some((done.before, s.detections.marks()));
                        self.remember_sets(label, done.kept, cells);
                        self.say_classes_lost(lost);
                    }
                    self.notice = Some(match done.unsaved {
                        None => Notice::news(news),
                        Some(e) => Notice::error(format!("Could not save detections: {e}")),
                    });
                    self.hidden.remove(&Layer::Detections);
                    self.hidden.remove(&Layer::MeasurementPanel);
                    self.log.push(
                        self.actor,
                        "analysis.finished",
                        &serde_json::json!({ "detector": run.detector }),
                        &Ok(serde_json::json!({ "objects": n, "seconds": secs })),
                        actions::now_rfc3339(),
                    );
                } else {
                    self.notice = Some(Notice::news(format!(
                        "{} finished after the slide was closed; results dropped",
                        run.label
                    )));
                }
                self.last_analysis = serde_json::json!({
                    "state": if same { "done" } else { "dropped" },
                    "detector": run.detector,
                    "region": run.region.bounds,
                    "parent": run.region.parent,
                    "seconds": secs,
                    "run": summary,
                });
            }
            Err(e) => {
                let cancelled = e == patina_core::analysis::CANCELLED;
                self.notice = Some(if cancelled {
                    Notice::news(format!("{} cancelled", run.label))
                } else {
                    Notice::error(format!("{} failed: {e}", run.label))
                });
                self.last_analysis = serde_json::json!({
                    "state": if cancelled { "cancelled" } else { "failed" },
                    "detector": run.detector,
                    "error": if cancelled { Value::Null } else { Value::String(e) },
                    "seconds": secs,
                });
            }
        }
    }

    fn state_json(&self) -> serde_json::Value {
        let Some(s) = &self.slide else {
            if let Some(view) = &self.series {
                return serde_json::json!({
                    "slide": null,
                    "series": view.state_json(),
                    "project": self.project_json(),
                });
            }
            return serde_json::json!({ "slide": null, "project": self.project_json(), "undo": self.label_of_undo(), "redo": self.label_of_redo() });
        };
        let info = s.info();
        let vp = s.viewport;
        let channels: Vec<_> = match &info.channels {
            Channels::Rgb => Vec::new(),
            Channels::Multi { channels, .. } => channels
                .iter()
                .zip(&s.displays)
                .map(|(c, d)| {
                    let [r, g, b] = d.color;
                    serde_json::json!({
                        "name": c.name,
                        "visible": d.visible,
                        "color": format!("{r:02x}{g:02x}{b:02x}"),
                        "min": d.min,
                        "max": d.max,
                    })
                })
                .collect(),
        };
        let stats = s.stats.as_ref().map(|st| {
            st.iter()
                .map(|c| {
                    serde_json::json!({
                        "min": c.min, "max": c.max, "mean": c.mean, "std_dev": c.std_dev,
                    })
                })
                .collect::<Vec<_>>()
        });
        let cursor = self.readout.as_ref().map(
            |r| serde_json::json!({ "x": r.x, "y": r.y, "level": r.level, "values": r.values }),
        );
        let mut state = serde_json::json!({
            "slide": info.name,
            "width": info.width(),
            "height": info.height(),
            "levels": info.levels.len(),
            "center": vp.map(|v| [v.center.x, v.center.y]),
            "zoom": vp.map(|v| v.zoom),
            "level": vp.map(|v| v.level(info, self.ppp)),
            "visible_rect": vp.map(|v| {
                let r = v.visible_slide_rect(self.screen);
                [r.min.x, r.min.y, r.max.x, r.max.y]
            }),
            "canvas": [self.screen.min.x, self.screen.min.y, self.screen.max.x, self.screen.max.y],
            "overview_rect": self.overview_screen.map(|r| [r.min.x, r.min.y, r.max.x, r.max.y]),
            "adjust": [self.adjust.brightness, self.adjust.contrast, self.adjust.gamma],
            "channels": channels,
            "selected_channel": self.selected_channel,
            "channel_stats": stats,
            "tiles_read": s.loader.tiles_read(),
            "tiles_loading": s.loader.busy(),
            "detections_loading": self.detections_loading(),
            "measurements_pending": self.measurements_pending(),
            "gpu_blends": self.renderer.as_ref().map(|r| r.blends()),
            "gpu_channel_bytes": self.renderer.as_ref().map(|r| r.raw_bytes()),
            "cursor": cursor,
            "hidden_layers": self.hidden.iter().map(|l| format!("{l:?}")).collect::<Vec<_>>(),
            "microns_per_pixel": info.microns_per_pixel,
            "tool": self.tool.name(),
            "selection_mode": self.selection_mode,
            "annotations": s.annotations.len(),
            "sync": self.sync_status(),
            "selected": s.annotations.selected_ids(),
            "undo": self.label_of_undo(),
            "redo": self.label_of_redo(),
            "gpu_tiles": self.renderer.as_ref().map_or(0, TileRenderer::len),
            "tile_errors": s.failed.len(),
            "detections": s.detections.len(),
            "selected_detection": s.detections.selected(),
            "selected_cells": s.detections.cell_selection().count(),
            "populations": s.detections.explore.populations.len(),
            "plots": s.explore.plots.len(),
            "density_maps": s.explore.densities.len(),
            "analysis": self.analysis_status()["state"],
            "project": self.project_json(),
            "compare": if self.compare.active() || !self.compare.registrations.is_empty() {
                self.compare_json()
            } else {
                serde_json::Value::Null
            },
        });
        state["still_loading"] = serde_json::json!(self.still_loading());
        state["predictions"] = serde_json::json!(s.predictions.list_json());
        // The part of the canvas no card or page panel covers.
        let r = self.clear();
        state["clear"] = serde_json::json!([r.min.x, r.min.y, r.max.x, r.max.y]);
        if let Some(view) = &self.series {
            state["series"] = view.state_json();
            state["series"]["show"] = self.series_show.name().into();
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            state["stack"] = self.stack_json();
        }
        state
    }

    fn project_json(&self) -> serde_json::Value {
        let Some(p) = &self.project else {
            return serde_json::Value::Null;
        };
        serde_json::json!({
            "id": p.id,
            "name": p.info.name,
            "path": p.path,
            "slides": p.slides.len(),
            "datasets": p.datasets.len(),
            "tags": p.tags.len(),
            "shown": p.visible.len(),
            "selected": p.selection,
            "open_slide": p.open.as_ref().map(|o| &o.slide),
            "browser": p.browser,
            "query": p.query,
            "reading": p.busy(),
            "library": p.library_view,
            "in_library": p.in_library,
            "review": self
                .review
                .as_ref()
                .map(|r| serde_json::json!({ "tag": r.tag, "blind": r.blind })),
        })
    }

    /// The part of `canvas` nothing covers.
    fn clear_of(&self, canvas: Rect) -> Rect {
        canvas.inset(std::array::from_fn(|i| self.insets[i].max(self.cover[i])))
    }

    /// The uncovered part of the open slide's own canvas. With compare
    /// panes the panes already keep clear of what covers the window.
    fn clear(&self) -> Rect {
        if self.compare.pane_count() > 1 {
            self.screen
        } else {
            self.clear_of(self.screen)
        }
    }

    fn with_viewport(&mut self, f: impl FnOnce(&mut Viewport, &SlideInfo, Rect, f64)) {
        if let Some(compare::OnCanvas::Pane(k)) = self.compare.target
            && self.compare.pane_count() > 1
        {
            self.with_pane_viewport(k, f);
            return;
        }
        let (screen, ppp, clear) = (self.screen, self.ppp, self.clear());
        if let Some(s) = &mut self.slide {
            let info = s.info().clone();
            let vp = s
                .viewport
                .get_or_insert_with(|| Viewport::fit_clear(&info, screen, clear));
            f(vp, &info, screen, ppp);
            vp.clamp_clear(&info, screen, clear);
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl crate::study::StudyHost for State {
    fn study_slot(&mut self) -> &mut Option<crate::study::StudySession> {
        &mut self.study
    }

    fn study_slot_ref(&self) -> Option<&crate::study::StudySession> {
        self.study.as_ref()
    }

    fn study_store(&self, server: &str) -> Result<Arc<patina_remote::ServerStore>, String> {
        self.servers.store(server)
    }

    fn open_study_source(&mut self, source: Arc<dyn TileSource>) {
        self.close_project();
        self.open_source(source);
    }
}

impl State {
    /// Whether an agent may move the screen now.
    fn agent_moves(&self) -> bool {
        self.follow_agent || self.let_move.is_some()
    }
}

impl crate::notes::NotesHost for State {
    fn notes_slot(&mut self) -> Option<&mut crate::notes::Notes> {
        self.slide.as_mut().map(|s| &mut s.notes)
    }

    fn notes_ref(&self) -> Option<&crate::notes::Notes> {
        self.slide.as_ref().map(|s| &s.notes)
    }

    fn store_notes(
        &mut self,
        op: &patina_core::notes::Op,
        who: &patina_core::notes::Author,
        now: Option<String>,
    ) -> crate::notes::Stored {
        use crate::notes::Stored;
        use patina_core::PatinaError;
        const KEPT: &str = "Kept until this slide closes";
        let (Some(p), Some(open)) = (
            &self.project,
            self.project.as_ref().and_then(|p| p.open.as_ref()),
        ) else {
            return Stored::NotKept(format!(
                "{KEPT}: open the slide from a project to save notes"
            ));
        };
        match crate::loader::block_on(p.store.apply_notes(&p.id, &open.slide, op, who, now)) {
            Ok((made, json)) => Stored::Saved(made, json),
            Err(PatinaError::Unsupported(_)) => Stored::NotKept(format!(
                "{KEPT}: this project's store does not keep notes yet"
            )),
            // The notes' own rules (an agent reviewing, a frozen finding).
            Err(PatinaError::Forbidden(m) | PatinaError::Invalid(m)) => Stored::Failed(m),
            Err(e) => Stored::Failed(format!("could not save the note: {e}")),
        }
    }

    fn agent_user(&self) -> String {
        match self.project_access() {
            Some(a) => a.user,
            None => Source::Agent.name().to_owned(),
        }
    }

    fn follow(&self) -> bool {
        self.follow_agent
    }

    fn set_follow(&mut self, on: bool) {
        self.follow_agent = on;
    }

    fn ask_slot(&mut self) -> &mut Option<crate::ask::Ask> {
        &mut self.asking
    }

    fn add_annotation(&mut self, args: &serde_json::Value) -> Result<String, String> {
        let v = crate::objects::add(self, args)?;
        Ok(v["id"].as_str().unwrap_or_default().to_owned())
    }

    fn agent_views(&self) -> Result<Option<serde_json::Value>, String> {
        let Some((p, server)) = self
            .project
            .as_ref()
            .and_then(|p| Some((p, p.server.as_ref()?)))
        else {
            return Ok(None);
        };
        let Some(open) = &p.open else { return Ok(None) };
        server
            .slide_views(&p.id, &open.slide, crate::notes::LOOKED_CELLS)
            .map(Some)
            .map_err(|e| e.to_string())
    }

    fn request_notes_file(&mut self, kind: &'static str) {
        self.analysis_file = Some(kind.to_owned());
    }

    fn visible_region(&self) -> Option<([f64; 4], f64)> {
        let vp = self.slide.as_ref()?.viewport?;
        let r = vp.slide_rect_under(self.clear(), self.screen);
        Some(([r.min.x, r.min.y, r.max.x, r.max.y], vp.zoom))
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl crate::pixels::PixelHost for State {
    fn pixel_dir(&self) -> Option<std::path::PathBuf> {
        self.config_dir.clone()
    }

    fn pixel_dialog(&mut self) -> &mut Option<crate::pixels::Dialog> {
        &mut self.pixel_dialog
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl crate::figure::FigureHost for State {
    fn figures(&mut self) -> &mut crate::figure::Figures {
        &mut self.figures
    }

    fn figures_ref(&self) -> &crate::figure::Figures {
        &self.figures
    }

    fn figure_dir(&self) -> Option<std::path::PathBuf> {
        self.config_dir.as_deref().map(crate::figure::folder)
    }

    fn figure_project(&self) -> Option<String> {
        self.project
            .as_ref()
            .filter(|p| !p.library_view)
            .map(|p| p.id.to_string())
    }

    fn figure_phi_states(&self) -> std::collections::HashMap<String, String> {
        let Some(p) = &self.project else {
            return Default::default();
        };
        match crate::loader::block_on(p.store.phi_states(&p.id)) {
            Ok(all) => all.into_iter().map(|s| (s.slide, s.phi)).collect(),
            // The slides' own pairs say most of it.
            Err(e) => {
                log::warn!("PHI states for the figure: {e}");
                Default::default()
            }
        }
    }

    fn figure_slide_phi(
        &self,
        slide: &patina_figure::SlideRef,
        states: &std::collections::HashMap<String, String>,
    ) -> Option<patina_core::phi_standing::PhiStanding> {
        let p = self.project.as_ref()?;
        let own = match &slide.id {
            Some(id) => p.slide(id),
            None => p.slides.iter().find(|s| s.uri == slide.uri),
        }?;
        let state = states.get(&own.id).map(String::as_str);
        Some(patina_core::phi_standing::PhiStanding::of(own, state))
    }

    fn open_slide_source(&self) -> Option<(Option<String>, Arc<dyn TileSource>)> {
        self.slide
            .as_ref()
            .map(|s| (s.uri.clone(), s.source.clone()))
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl crate::catalog::CatalogHost for State {
    fn catalog_panel(&mut self) -> &mut crate::catalog::CatalogPanel {
        &mut self.catalog
    }

    fn catalog_config_dir(&self) -> Option<std::path::PathBuf> {
        self.config_dir.clone()
    }

    fn open_public(&mut self, url: &str) -> Result<(), String> {
        self.notice = None;
        self.catalog.open = false;
        self.open_from_catalog(url);
        self.take_error()
    }

    fn library_project(
        &mut self,
        name: &str,
    ) -> Result<(Arc<dyn patina_core::ProjectStore>, String, String), String> {
        let lib = self
            .library
            .as_ref()
            .ok_or("no slide library on this computer")?;
        let id = match lib.store.find_project(name).map_err(|e| e.to_string())? {
            Some(id) => id,
            None => lib.create(name)?,
        };
        let actual_name = lib
            .store
            .projects()
            .ok()
            .and_then(|all| all.into_iter().find(|p| p.id == id).map(|p| p.name))
            .unwrap_or_else(|| name.to_owned());
        Ok((lib.store.clone(), id, actual_name))
    }

    fn refresh_library(&mut self) {
        State::refresh_library(self);
        if let Some(p) = self.project.as_mut()
            && p.in_library
        {
            p.dirty = true;
        }
    }
}

impl Viewer for State {
    fn compare(&mut self) -> Option<&mut dyn patina_api::Compare> {
        Some(self)
    }

    fn compare_ref(&self) -> Option<&dyn patina_api::Compare> {
        Some(self)
    }

    fn why_not(&self, id: &str) -> Option<String> {
        if let Some(why) = self.why_no_tool(id) {
            return Some(why);
        }
        if id == "multiplex.panel" {
            return self.why_no_gating_panel();
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            match id {
                "catalog.next-section" => return self.why_no_section(true),
                "catalog.previous-section" => return self.why_no_section(false),
                _ => {}
            }
            match id.strip_prefix("features.") {
                Some(op) => self.why_no_features(op),
                None => self.why_no_anatomy(id.strip_prefix("anatomy.")?),
            }
        }
        #[cfg(target_arch = "wasm32")]
        None
    }

    fn series_op(&mut self, op: &str, args: &Value) -> patina_api::CommandResult {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(op) = op.strip_prefix("anatomy-") {
            return self.anatomy_op(op, args);
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(op) = op.strip_prefix("features-") {
            return self.features_op(op, args);
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(op) = op.strip_prefix("findings-") {
            return self.findings_op(op, args);
        }
        #[cfg(not(target_arch = "wasm32"))]
        if op == "scans-list" {
            return self.scans_list();
        }
        let text = |k: &str| args.get(k).and_then(Value::as_str);
        let start = args
            .get("slice")
            .and_then(Value::as_u64)
            .map(|k| k as usize);
        let show = match text(if op == "show" { "mode" } else { "show" }) {
            Some(_) if !self.shell => {
                return Err(
                    "showing a series with a slide works in the web viewer only for now".into(),
                );
            }
            Some(m) if matches!(op, "open" | "show") => Some(crate::series::Show::parse(m)?),
            _ => None,
        };
        match op {
            "show" => {
                let show = show.ok_or("give mode: only, beside or hidden")?;
                if !self.series_open() {
                    return Err("no series is open; use series.open first".into());
                }
                // Keep both from here on, however the series was opened.
                self.series_keep = true;
                self.show_series_as(show);
                return Ok(serde_json::json!({ "show": show.name() }));
            }
            "gestures" => {
                // For the series opened next too, and before there is one.
                self.series_gestures = self.series_gestures.with(args)?;
                if let Some(v) = &mut self.series {
                    v.gestures = self.series_gestures;
                }
                return Ok(self.series_gestures.json());
            }
            "open" => {
                let was = (self.series_keep, self.series_show);
                self.series_keep = show.is_some();
                self.series_show = show.unwrap_or_default();
                let opened = self.open_series_args(args, start);
                if opened.is_err() {
                    (self.series_keep, self.series_show) = was;
                }
                opened?;
            }
            "close" => {
                self.series = None;
                self.series_pending = None;
                self.series_keep = false;
                self.series_left = Default::default();
                #[cfg(not(target_arch = "wasm32"))]
                self.leave_scan();
                return Ok(serde_json::json!({ "series": null }));
            }
            _ => {}
        }
        if let (None, Some(p)) = (&self.series, &self.series_pending) {
            return if matches!(op, "open" | "state") {
                Ok(serde_json::json!({ "opening": p.name }))
            } else {
                Err("the series is still being listed; try again in a moment".into())
            };
        }
        let op = match op {
            "open" => "state",
            // The page shows the project's findings as the person.
            "marks" if !self.by_person() => "marks-by-agent",
            _ => op,
        };
        let r = match &mut self.series {
            Some(view) => view.op(op, args),
            None => return Err("no series is open; use series.open first".into()),
        };
        if op == "touch-window"
            && let Some(v) = &self.series
        {
            self.series_gestures = v.gestures;
        }
        r
    }

    fn has_slide(&self) -> bool {
        self.slide.is_some()
    }

    fn slide_info(&self) -> Option<&SlideInfo> {
        self.on_canvas(self.target()).map(OpenSlide::info)
    }

    fn slide_name(&self) -> Option<String> {
        self.open_slide_name()
    }

    fn slide_stain(&self) -> Option<patina_core::stain::Stain> {
        use patina_core::stain::Stain;
        if !self.brightfield() {
            return None;
        }
        // The slide's own Stain value, else what someone said before its
        // cells were last measured.
        let said = self.open_project_slide_ref().and_then(Stain::of_slide);
        said.or_else(|| {
            let d = &self.slide.as_ref()?.detections;
            let dab = |c: &String| c.contains("DAB OD");
            if d.columns().iter().any(dab) {
                return Some(Stain::HDab);
            }
            let mut runs = d.runs.iter().rev();
            runs.find(|r| r["stain"].is_string() && r["stain_assumed"] != true)
                .and_then(|r| Stain::from_params(r).ok()?)
        })
    }

    fn viewport(&self) -> Option<Viewport> {
        self.slide.as_ref().and_then(|s| s.viewport)
    }

    fn set_viewport(&mut self, viewport: Viewport) {
        self.with_viewport(|vp, _, _, _| *vp = viewport);
    }

    fn zoom_by(&mut self, factor: f64) {
        let mid = self
            .target_screen()
            .unwrap_or_else(|| self.clear())
            .center();
        self.with_viewport(|vp, info, screen, _| vp.zoom_at(mid, factor, info, screen));
    }

    fn zoom_to_fit(&mut self) {
        let clear = self.target_screen().unwrap_or_else(|| self.clear());
        self.with_viewport(|vp, info, screen, _| {
            *vp = Viewport::fit_clear(info, screen, clear);
        });
        // Fitted on purpose: stay fitted while the canvas changes size,
        // until the view is moved. Only the main slide does this.
        if matches!(self.target(), compare::OnCanvas::Pane(k) if k > 0) {
            return;
        }
        if let Some(s) = &mut self.slide {
            s.auto_fit = s.viewport.map(|vp| (clear, vp));
        }
    }

    fn zoom_to_native(&mut self) {
        let mid = self
            .target_screen()
            .unwrap_or_else(|| self.clear())
            .center();
        self.with_viewport(|vp, info, screen, ppp| {
            let factor = (1.0 / ppp) / vp.zoom;
            vp.zoom_at(mid, factor, info, screen);
        });
    }

    fn pan_by_fraction(&mut self, fx: f64, fy: f64) {
        let screen = self.target_screen().unwrap_or(self.screen);
        let d = self.turned_delta(Vec2::new(-fx * screen.width(), -fy * screen.height()));
        self.with_viewport(|vp, _, _, _| vp.pan_by_screen(d));
    }

    fn display_adjust(&self) -> DisplayAdjust {
        self.shown_adjust(self.target())
    }

    fn set_display_adjust(&mut self, adjust: DisplayAdjust) {
        let adjust = adjust.clamped();
        if self.shown_adjust(self.target()) != adjust {
            let before = self.target_look();
            self.set_target_adjust(adjust);
            self.remember_look(before);
        }
    }

    fn drawing_class(&self) -> Option<String> {
        self.draw.picked_class.clone()
    }

    fn set_drawing_class(&mut self, class: Option<String>) {
        self.draw.picked_class = class;
    }

    fn hidden_cell_classes(&self) -> Vec<String> {
        self.det_filter.hidden_classes.iter().cloned().collect()
    }

    fn set_cell_class_shown(&mut self, class: &str, shown: bool) {
        if shown {
            self.det_filter.hidden_classes.remove(class);
        } else {
            self.det_filter.hidden_classes.insert(class.to_owned());
        }
    }

    fn people_view(&self) -> patina_core::people::PeopleView {
        self.people.clone()
    }

    fn set_people_view(&mut self, view: patina_core::people::PeopleView) {
        self.people = view;
    }

    fn layer_visible(&self, layer: Layer) -> bool {
        if layer == Layer::QcOutlines {
            return self.qc_outlines.unwrap_or_else(|| self.may_annotate());
        }
        !self.hidden.contains(&layer)
    }

    fn set_layer_visible(&mut self, layer: Layer, visible: bool) {
        if layer == Layer::QcOutlines {
            self.qc_outlines = Some(visible);
            return;
        }
        if visible {
            self.hidden.remove(&layer);
        } else {
            self.hidden.insert(layer);
        }
        if layer == Layer::Overview {
            self.prefs.set_overview_visible(visible);
        }
    }

    fn open_demo(&mut self) {
        self.open_source(Arc::new(SyntheticSource::demo()));
        self.set_slide_uri(crate::project::DEMO_URI);
    }

    fn open_demo_multiplex(&mut self) {
        self.open_source(Arc::new(SyntheticSource::demo_multiplex()));
        self.set_slide_uri(crate::project::DEMO_MULTIPLEX_URI);
    }

    fn request_open_file(&mut self) {
        self.want_open_file = true;
    }

    fn request_open_folder(&mut self) {
        self.want_open_folder = true;
    }

    fn request_open_url(&mut self) {
        // A server that is there, or nothing: a made-up address only fails.
        let of_project = self.project.as_ref().and_then(|p| p.server_url.clone());
        let known = || self.servers.first_signed_in().ok().map(|(url, _)| url);
        let url = of_project.or_else(known).unwrap_or_default();
        self.url_dialog.get_or_insert(url);
    }

    fn notify_error(&mut self, message: String) {
        self.notice = Some(Notice::error(message));
    }

    fn notify(&mut self, message: String) {
        self.notice = Some(Notice::news(message));
    }

    fn open(&mut self, target: &str) -> Result<(), String> {
        self.notice = None;
        self.open_target(target);
        self.take_error()
    }

    fn state_json(&self) -> Value {
        State::state_json(self)
    }

    fn canvas(&self) -> Rect {
        self.screen
    }

    fn clear_canvas(&self) -> Rect {
        self.clear().inset([0.0, 0.0, self.cover_details, 0.0])
    }

    fn set_insets(&mut self, insets: [f64; 4]) {
        self.insets = insets;
        self.page_insets = insets;
        self.ctx.request_repaint();
    }

    fn set_slide_scroll(&mut self, does: Option<patina_api::SlideScroll>) {
        self.slide_scroll = does;
    }

    fn background_fill(&self) -> patina_api::BackgroundFill {
        let rgb = self
            .slide
            .as_ref()
            .is_none_or(|s| s.info().channels.is_rgb());
        self.fills.of(rgb)
    }

    fn set_background_fill(&mut self, fill: patina_api::BackgroundFill) {
        if let Some(s) = &self.slide {
            self.fills.set(s.info().channels.is_rgb(), fill);
        }
    }

    fn annotations(&self) -> Option<&Annotations> {
        self.slide.as_ref().map(|s| &s.annotations)
    }

    fn annotations_mut(&mut self) -> Option<&mut Annotations> {
        self.slide.as_mut().map(|s| &mut s.annotations)
    }

    fn tool(&self) -> Tool {
        self.tool
    }

    fn set_tool(&mut self, tool: Tool) {
        self.stop_drawing();
        self.tool = tool;
    }

    fn cancel_drawing(&mut self) -> bool {
        self.stop_drawing()
    }

    fn pick_point(&mut self, point: Option<usize>) {
        let Some(s) = &self.slide else { return };
        let of = s.annotations.primary().map(|a| a.id.as_str());
        self.draw.pick_point(&s.annotations, of.zip(point));
    }

    fn picked_point(&self) -> Option<(String, usize)> {
        let (a, i) = self.draw.picked_point(&self.slide.as_ref()?.annotations)?;
        Some((a.id.clone(), i))
    }

    fn picked_point_went(&self) -> bool {
        (self.slide.as_ref()).is_some_and(|s| self.draw.picked_point_went(&s.annotations))
    }

    fn selection_mode(&self) -> bool {
        self.selection_mode
    }

    fn set_selection_mode(&mut self, on: bool) {
        self.stop_drawing();
        self.selection_mode = on;
    }

    fn wand(
        &mut self,
        x: f64,
        y: f64,
        radius: f64,
        sensitivity: Option<f64>,
    ) -> Result<Value, String> {
        let s = self.slide.as_ref().ok_or("no slide open")?;
        let sensitivity = sensitivity.unwrap_or(f64::from(self.draw.wand_sensitivity));
        // Read about 64 pixels across the radius, whatever the view.
        let downsample = (radius / 64.0).max(1.0);
        let mut reader = WandReader::default();
        let region = reader
            .region(
                s.source.as_ref(),
                &s.displays,
                downsample,
                [x, y],
                radius,
                sensitivity,
            )
            .ok_or("the wand found no region there (outside the slide?)")?;
        Ok(patina_core::geojson::geometry(&patina_api::Shape::Area(
            region,
        )))
    }

    fn by_person(&self) -> bool {
        self.actor == Source::User
    }

    fn actor(&self) -> String {
        // On a server everything is recorded as the signed-in user.
        if let Some(a) = self.project_access() {
            return a.user;
        }
        match self.actor {
            Source::User => self.user.clone(),
            other => other.name().to_owned(),
        }
    }

    fn now(&self) -> Option<String> {
        actions::now_rfc3339()
    }

    fn copy_text(&mut self, text: String) {
        self.copied = Some(text.clone());
        #[cfg(target_os = "macos")]
        {
            self.copied_at = patina_macos::pasteboard_change_count();
        }
        self.clipboard = Some(text);
    }

    fn clipboard_text(&mut self) -> Option<String> {
        // Copied text reaches the pasteboard with the next frame (and never
        // in a windowless test). Until then what is there is older.
        #[cfg(target_os = "macos")]
        if (self.copied.is_none() || patina_macos::pasteboard_change_count() != self.copied_at)
            && let Some(t) = patina_macos::pasteboard_text()
        {
            return Some(t);
        }
        self.copied.clone()
    }

    fn request_import(&mut self) {
        self.want_import = true;
    }

    fn request_export(&mut self) {
        self.want_export = true;
    }

    fn request_properties(&mut self) {
        match self.slide.as_ref().and_then(|s| s.annotations.primary()) {
            Some(a) => self.props = Some(PropsDraft::of(a)),
            None => self.notice = Some(Notice::news("Select an annotation first")),
        }
    }

    fn action_log(&self) -> Value {
        self.log.to_json()
    }
    fn project(&self) -> Option<(Arc<dyn patina_core::ProjectStore>, String)> {
        self.project
            .as_ref()
            .map(|p| (p.store.clone(), p.id.clone()))
    }

    fn recent_projects(&self) -> Value {
        match &self.library {
            Some(l) => serde_json::to_value(&l.projects).unwrap_or_default(),
            None => Value::Array(Vec::new()),
        }
    }

    fn open_project(&mut self, path: &str, create: Option<&str>) -> Result<Value, String> {
        let (session, imported) = match &self.library {
            // With a library, projects live in it: a new one is made
            // there, and a project file is imported (once) and opened.
            Some(lib) => {
                let (id, imported) = match create {
                    Some(name) => (lib.create(name)?, None),
                    None => lib.resolve(path)?,
                };
                // The project already open: go there, and close nothing.
                if create.is_none()
                    && imported.is_none()
                    && self
                        .project
                        .as_ref()
                        .is_some_and(|p| p.in_library && p.id == id)
                {
                    self.go_place(crate::nav::Place::Projects)?;
                    return Ok(self.opened_project_json());
                }
                (lib.session(&id)?, imported)
            }
            None => (
                crate::project::open_local(path, create, &self.actor())?,
                None,
            ),
        };
        self.close_project_quietly();
        self.project = Some(session);
        let mut info = self.opened_project_json();
        if let Some(r) = imported {
            info["imported"] = r;
        }
        self.refresh_library();
        Ok(info)
    }

    fn open_library(&mut self) -> Result<Value, String> {
        self.open_project(crate::project::LIBRARY_ID, None)
    }

    fn export_project(&mut self, path: &str) -> Result<Value, String> {
        let p = self.project.as_ref().ok_or("no project is open")?;
        let export = p
            .export
            .clone()
            .ok_or("only a project on this computer can be saved as a project file")?;
        self.project_autosave(f64::INFINITY, true);
        export(path)
    }

    fn review(&self) -> Option<patina_api::ReviewSession> {
        self.review.clone()
    }

    fn save_open_annotations(&mut self) {
        self.project_autosave(f64::INFINITY, true);
    }

    fn set_review(&mut self, review: Option<patina_api::ReviewSession>) {
        // A tag queue and review mode would both move on after a decision.
        if review.is_some() {
            self.review_mode = None;
        }
        self.review = review;
        self.review_note = ReviewNote::default();
    }

    /// Close the project as File > Close project does: review mode ends,
    /// and My work is read again, for the library and for the project's
    /// server, so the start screen shows where things stand.
    fn close_project(&mut self) {
        self.review_mode = None;
        let server = self.project.as_ref().and_then(|p| p.server_url.clone());
        self.close_project_quietly();
        if let Some(url) = server
            && let Err(e) = self.servers.refresh(&url)
        {
            log::debug!("could not refresh My work on {url}: {e}");
        }
    }

    fn open_project_slide(&mut self, slide: &str) -> Result<(), String> {
        self.open_in_first_pane(slide)?;
        self.part_from_other_patients();
        Ok(())
    }

    fn open_project_slide_id(&self) -> Option<String> {
        self.project
            .as_ref()?
            .open
            .as_ref()
            .map(|o| o.slide.clone())
    }

    fn project_server_url(&self) -> Option<String> {
        self.project.as_ref()?.server_url.clone()
    }

    fn project_server_own_accounts(&self) -> bool {
        let server = self.project.as_ref().and_then(|p| p.server.as_ref());
        server.is_some_and(|s| s.own_accounts())
    }

    fn remember(&mut self, label: String, back: Vec<patina_api::undo::ProjectEdit>) {
        self.remember_edits(label, back);
    }

    fn remember_final(&mut self, label: String, why: String) {
        self.remember_for_good(label, why);
    }

    fn undo_label(&self) -> Option<String> {
        self.label_of_undo()
    }

    fn redo_label(&self) -> Option<String> {
        self.label_of_redo()
    }

    fn undo(&mut self) -> Result<Option<String>, String> {
        self.go_back(false)
    }

    fn redo(&mut self) -> Result<Option<String>, String> {
        self.go_back(true)
    }

    fn project_changed(&mut self) {
        let Some(p) = &mut self.project else { return };
        p.refresh();
        if p.ui.trash.is_some() {
            p.read_trash();
        }
        self.records_changed();
    }

    fn slides_changed(&mut self, slides: &[String]) {
        let Some(p) = &mut self.project else { return };
        p.refresh_slides(slides);
        self.records_changed();
    }

    fn sync_open_detections(&mut self, slide: &str) {
        let open = self
            .project
            .as_ref()
            .and_then(|p| p.open.as_ref())
            .is_some_and(|o| o.slide == slide);
        if open && self.reload_detections().is_ok() {
            self.hidden.remove(&Layer::Detections);
        }
    }

    fn sync_open_annotations(&mut self, slide: &str) {
        let Some(p) = &mut self.project else { return };
        let Some(open) = &mut p.open else { return };
        let Some(s) = &mut self.slide else { return };
        if open.slide != slide {
            return;
        }
        let Ok(saved) = crate::loader::block_on(p.store.load_annotations(&p.id, &open.slide))
        else {
            return;
        };
        let Ok((stored, classes)) = patina_core::geojson::parse(&saved.features) else {
            return;
        };
        // The check's own boxes are `phi-<n>` Candidates; everything else
        // stays as it is in the viewer, unsaved edits included.
        // So are a catalog layer's shapes (`catalog-<dataset>-<layer>-<n>`),
        // a pixel classifier's (`px-<classifier>-<class>`) and slide QC's
        // outlines (`qc-<what>-<n>`), and what a workflow step
        // drew (`wf-<run>-<what>`).
        let ours = |a: &patina_core::Annotation| {
            (a.id.starts_with("phi-") && a.class.as_deref() == Some("Candidate"))
                || a.id.starts_with("catalog-")
                || a.id.starts_with("px-")
                || a.id.starts_with("qc-")
                || a.id.starts_with("wf-")
        };
        let clean = s.annotations.edits() == open.saved_generation;
        let old: Vec<String> = s
            .annotations
            .all()
            .iter()
            .filter(|a| ours(a))
            .map(|a| a.id.clone())
            .collect();
        if !old.is_empty() {
            s.annotations.remove(&old, true);
        }
        for c in classes {
            if !s.annotations.classes().iter().any(|k| k.name == c.name) {
                s.annotations.set_class_color(&c.name, c.color);
            }
        }
        for a in stored {
            if ours(&a) {
                s.annotations.add(a);
            } else if let Some(who) = a.extra.get("approved")
                && !a.extra.contains_key(patina_core::pixel_classifier::DRAFT)
            {
                // A draft approved since it was opened.
                let id = [a.id.clone()];
                if s.annotations
                    .unmark(&id, patina_core::pixel_classifier::DRAFT)
                    > 0
                {
                    s.annotations.mark(&a.id, "approved", who);
                }
            }
        }
        open.revision = saved.revision;
        if clean {
            open.saved_generation = s.annotations.edits();
        }
    }

    fn project_selection(&self) -> Vec<String> {
        self.project
            .as_ref()
            .map(|p| p.selection.clone())
            .unwrap_or_default()
    }

    fn set_project_selection(&mut self, ids: Vec<String>) {
        if let Some(p) = &mut self.project {
            p.selection = ids;
        }
    }

    fn project_query(&self) -> patina_core::SlideQuery {
        self.project
            .as_ref()
            .map(|p| p.query.clone())
            .unwrap_or_default()
    }

    fn set_project_query(&mut self, query: patina_core::SlideQuery) {
        if let Some(p) = &mut self.project {
            p.query = query;
            p.apply_query();
        }
    }

    fn project_browser_visible(&self) -> bool {
        self.project.as_ref().is_some_and(|p| p.browser)
    }

    fn show_project_browser(&mut self, show: bool) {
        let empty = self.slide.is_none() && !self.series_open();
        if let Some(p) = self.project.as_mut() {
            // With no slide or scan open there is nothing else to show.
            p.browser = show || empty;
        }
    }

    fn display_clipboard(&self) -> Option<patina_core::DisplaySettings> {
        self.project.as_ref()?.display_clipboard.clone()
    }

    fn set_display_clipboard(&mut self, settings: Option<patina_core::DisplaySettings>) {
        if let Some(p) = &mut self.project {
            p.display_clipboard = settings;
        }
    }

    fn current_display(&self) -> Option<patina_core::DisplaySettings> {
        self.display_settings()
    }

    fn reload_display(&mut self) {
        let Some(p) = &self.project else { return };
        let Some(o) = &p.open else { return };
        let d = crate::loader::block_on(p.store.load_display(&p.id, &o.slide)).unwrap_or(None);
        self.apply_display(d);
        let now = self.display_settings();
        if let Some(o) = self.project.as_mut().and_then(|p| p.open.as_mut()) {
            o.saved_display = now;
        }
    }

    fn reload_predictions(&mut self) {
        self.sync_predictions();
        self.ctx.request_repaint();
    }

    fn request_project_dialog(&mut self, kind: &str) {
        self.project_dialog = Some(kind.to_owned());
    }

    fn project_access(&self) -> Option<patina_core::Access> {
        self.project
            .as_ref()
            .filter(|p| !p.access.is_local())
            .map(|p| p.access.clone())
    }

    fn request_sign_in(&mut self, url: Option<&str>) {
        let home = if cfg!(target_arch = "wasm32") {
            self.servers.entries.first().map(|e| e.url.clone())
        } else {
            url.map(str::to_owned)
        };
        let d = self.sign_in.get_or_insert_with(SignInDraft::default);
        if let Some(url) = home
            && d.url != url
        {
            d.url = url;
            d.methods = None;
            d.checked.clear();
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn study(&mut self, op: &str, args: &Value) -> Result<Value, String> {
        crate::study::run(self, op, args)
    }

    fn notes(&mut self, op: &str, args: &Value) -> Result<Value, String> {
        crate::notes::run(self, op, args)
    }

    fn finish_reading(&mut self, sure: bool) -> Result<Value, String> {
        if !self.by_person() {
            return Err("only a person says that they have finished a slide".into());
        }
        let p = self.project.as_mut().ok_or("no project is open")?;
        let done = crate::together::finish(p, sure)?;
        if done {
            // What the others did is there to read now.
            self.ann_pushed = true;
            self.notes_pushed = true;
        }
        Ok(serde_json::json!({ "finished": done }))
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn catalog(&mut self, op: &str, args: &Value) -> Result<Value, String> {
        match op {
            "section" => return self.go_to_section(args),
            "add-open" => return self.add_open_to_project(),
            // These are about the open project.
            "browse" | "add" | "plan" | "add-layer" => self.project_in_front(),
            _ => {}
        }
        crate::catalog::run(self, op, args)
    }

    fn go(&mut self, place: &str) -> Result<Value, String> {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(op) = place.strip_prefix("guide/") {
            return self.guide_op(op);
        }
        if let Some(h) = place.strip_prefix("help/") {
            self.help = match h {
                "close" => None,
                "getting-around" => Some(true),
                "here" => Some(false),
                _ => match self.help {
                    Some(_) => None,
                    None => Some(false),
                },
            };
            return Ok(serde_json::json!({ "open": self.help.is_some() }));
        }
        if place == "action-log" {
            self.log_open = true;
            return Ok(serde_json::json!({ "open": true }));
        }
        if place == "palette" {
            self.palette = Some(Default::default());
            return Ok(serde_json::json!({ "open": true }));
        }
        // "mode/<mode>": the Viewer, in one of its modes.
        if let Some(m) = place.strip_prefix("mode/") {
            let m = crate::nav::Mode::parse(m).ok_or_else(|| {
                format!(
                    "no mode {m}: {}",
                    crate::nav::Mode::ALL.map(|m| m.id()).join(", ")
                )
            })?;
            return self.set_mode(m);
        }
        // "projects/<tab>": the Projects place, on one of the project's tabs.
        if let Some(tab) = place.strip_prefix("projects/") {
            let tab = crate::project_tabs::Tab::parse(tab).ok_or_else(|| {
                format!(
                    "no tab {tab}: {}",
                    crate::project_tabs::Tab::ALL.map(|t| t.id()).join(", ")
                )
            })?;
            self.go_place(crate::nav::Place::Projects)?;
            self.project_tab(tab)?;
            return Ok(self.place_json());
        }
        let to = match place {
            "back" | "forward" => {
                let mut nav = std::mem::take(&mut self.nav);
                let to = if place == "back" {
                    nav.take_back(|s, was| self.return_to(s, was))
                } else {
                    nav.take_forward(|s, was| self.return_to(s, was))
                };
                self.nav = nav;
                let to = to.ok_or_else(|| format!("nothing to go {place} to"))?;
                let shown = self.go_place(to.place)?;
                return match to.mode {
                    Some(m) if m != self.current_mode() => self.set_mode(m),
                    _ => Ok(shown),
                };
            }
            other => crate::nav::Place::parse(other).ok_or_else(|| {
                format!("no place {other}: home, projects, viewer, catalog, work, back or forward")
            })?,
        };
        self.go_place(to)
    }

    fn place(&self) -> Value {
        self.place_json()
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn check_phi_in_background(&mut self, slides: &[String]) -> Result<(), String> {
        let p = self.project.as_mut().ok_or("no project is open")?;
        p.check_in_background(slides)?;
        self.records_changed();
        Ok(())
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn slide_qc(&mut self, op: &str, args: &Value) -> Result<Value, String> {
        if op == "start" {
            let plan = crate::phi::qc_plan(self, args)?;
            return self.slide_qc.start(plan);
        }
        self.slide_qc.run(op, args)
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn open_xenium(&mut self, args: &Value) -> Result<Value, String> {
        match args["path"].as_str() {
            Some(p) => self.open_xenium_run(std::path::Path::new(p), args["again"] == true),
            None => {
                self.ask_xenium = true;
                Ok(Value::Null)
            }
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn open_visium_hd(&mut self, args: &Value) -> Result<Value, String> {
        match args["path"].as_str() {
            Some(p) => self.open_visium_hd_run(
                std::path::Path::new(p),
                args["image"].as_str().map(std::path::Path::new),
                args["again"] == true,
            ),
            None => {
                self.ask_visium_hd = true;
                Ok(Value::Null)
            }
        }
    }

    fn gene_counts(&mut self, f: usize) -> Result<Vec<u8>, String> {
        let p = self.project.as_ref().ok_or("no project is open")?;
        let open = p.open.as_ref().ok_or("no slide open")?;
        crate::loader::block_on(p.store.load_gene_counts(&p.id, &open.slide, f))
            .map_err(|e| format!("Could not read the counts of this gene: {e}"))
    }

    fn catalog_run(&mut self) -> Option<(String, String)> {
        // A project that shows a dataset of the catalog has its name, with
        // the version after a dot when there are several.
        if let Some(p) = &self.project
            && let Some(dataset) = p.id.as_str().strip_prefix("catalog.")
        {
            let dataset = dataset.split('.').next().unwrap_or(dataset).to_owned();
            return Some((dataset, self.open_slide_name()?));
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let key = self.slide_key()?;
            if self.catalog_run.as_ref().map(|r| &r.0) != Some(&key) {
                let run = patina_catalog::run_dataset(std::path::Path::new(&key.0));
                self.catalog_run = Some((key, run));
            }
            self.catalog_run.as_ref()?.1.clone()
        }
        #[cfg(target_arch = "wasm32")]
        None
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn transcripts(&mut self, args: &Value) -> Result<Value, String> {
        if self.has_visium_hd_cells() && self.run_of_slide().is_none() {
            return Err(
                "Visium HD captures transcripts on squares, not as single transcript points".into(),
            );
        }
        let names = |k: &str| -> Option<Vec<String>> {
            let all = args[k].as_array()?.iter();
            Some(all.filter_map(|g| g.as_str().map(str::to_owned)).collect())
        };
        let genes = |v: &Self, names: Vec<String>| -> Result<Vec<String>, String> {
            let d = v.slide.as_ref().map(|s| &s.detections);
            let known = d.and_then(|d| d.genes()).ok_or(
                "add the cells of the Xenium run first (file.open-xenium): they come with its list of genes",
            )?;
            let mut all: Vec<String> = Vec::new();
            for n in names {
                let f = known.find(&n).ok_or_else(|| {
                    format!("no gene of this panel is called {n:?} (genes.list has them)")
                })?;
                let name = &known.features()[f].name;
                if !all.contains(name) {
                    all.push(name.clone());
                }
            }
            Ok(all)
        };
        self.transcripts.follow(self.slide_key());
        if let Some(chosen) = names("genes") {
            let most = crate::genes::POINT_COLORS.len();
            if chosen.len() > most {
                return Err(format!("{most} genes at most can be shown at a time"));
            }
            let chosen = genes(self, chosen)?;
            let run = self.run_of_slide().cloned();
            let run = run.ok_or("the folder of the Xenium run is not beside this image")?;
            let ctx = self.ctx.clone();
            self.transcripts.choose(chosen, &run, &ctx);
        }
        if let Some(hidden) = names("hidden") {
            let hidden = genes(self, hidden)?;
            self.transcripts.hide(&hidden);
        }
        Ok(self.transcripts.status())
    }

    fn cell_sets(&mut self, op: &str, args: &Value) -> Result<Value, String> {
        State::cell_sets(self, op, args)
    }

    fn predictions(&mut self, op: &str, args: &Value) -> Result<Value, String> {
        use patina_core::prediction::{PredictionData, PredictionLayer};

        match op {
            "list" => {
                let s = self.slide.as_ref().ok_or("no slide open")?;
                Ok(serde_json::json!({
                    "layers": s.predictions.list_json(),
                    "visible": !self.hidden.contains(&Layer::Predictions),
                }))
            }
            "add" => {
                let mut layer = PredictionLayer::from_json(args, None)?;
                if matches!(layer.data, PredictionData::Cells(_)) {
                    return Err("add a set of cells with cellsets.add".into());
                }
                layer.check_new()?;
                if self
                    .slide
                    .as_ref()
                    .is_some_and(|s| s.cell_sets.has(&layer.id))
                {
                    return Err(format!(
                        "the slide has a set of cells under the id {:?}: give this layer another name",
                        layer.id
                    ));
                }
                if layer.provenance.created_by.is_empty() {
                    layer.provenance.created_by = self.actor();
                }
                if layer.provenance.created_at.is_empty()
                    && let Some(ts) = self.now()
                {
                    layer.provenance.created_at = ts;
                }
                layer.provenance.reviewed = false;
                let s = self.slide.as_ref().ok_or("no slide open")?;
                if let Some(e) = s.predictions.get(&layer.id)
                    && e.layer.name != layer.name
                {
                    return Err(format!(
                        "the slide has a prediction layer {:?} under the id {:?} already: give this one another name",
                        e.layer.name, layer.id
                    ));
                }
                self.save_prediction_to_store(&layer.id, Some(&layer))?;
                let id = layer.id.clone();
                let label = format!("Add prediction {}", layer.name);
                let after = layer.clone();
                let (before, summary) = {
                    let s = self.slide.as_mut().expect("checked");
                    let before = s.predictions.upsert(layer);
                    let summary = s
                        .predictions
                        .get(&id)
                        .expect("just inserted")
                        .summary_json();
                    (before, summary)
                };
                self.hidden.remove(&Layer::Predictions);
                self.remember_prediction(label, id, before, Some(after));
                self.ctx.request_repaint();
                Ok(summary)
            }
            "remove" => {
                let id = args["id"].as_str().ok_or("missing prediction layer id")?;
                if self
                    .slide
                    .as_ref()
                    .and_then(|s| s.predictions.get(id))
                    .is_none()
                {
                    return Err(format!("no prediction layer {id:?}"));
                }
                if args["run"] == true {
                    return self.remove_run(id);
                }
                self.prediction_as_shown(id)?;
                self.save_prediction_to_store(id, None)?;
                let before = self
                    .slide
                    .as_mut()
                    .expect("checked")
                    .predictions
                    .remove(id)
                    .expect("checked");
                let label = format!("Remove prediction {}", before.name);
                if self.project.as_ref().is_some_and(|p| p.open.is_some()) {
                    self.notify(format!("Moved {} to the trash", before.name));
                }
                self.remember_prediction(label, id.to_owned(), Some(before), None);
                self.ctx.request_repaint();
                Ok(serde_json::json!({ "removed": id }))
            }
            "set" => {
                let id = args["id"].as_str().ok_or("missing prediction layer id")?;
                let s = self.slide.as_mut().ok_or("no slide open")?;
                let entry = s
                    .predictions
                    .get_mut(id)
                    .ok_or_else(|| format!("no prediction layer {id:?}"))?;
                crate::predictions::apply_set(entry, args)?;
                let summary = entry.summary_json();
                s.predictions.bump();
                self.ctx.request_repaint();
                Ok(summary)
            }
            "top" => {
                let id = args["id"].as_str().ok_or("missing prediction layer id")?;
                let limit = args["limit"].as_u64().unwrap_or(20).clamp(1, 200) as usize;
                let jump_idx = args["index"].as_u64().map(|n| n as usize);
                let clear = self.clear();
                let s = self.slide.as_mut().ok_or("no slide open")?;
                let entry = s
                    .predictions
                    .get_mut(id)
                    .ok_or_else(|| format!("no prediction layer {id:?}"))?;
                type JumpTarget = (f64, f64, f64, f64, Value);
                if matches!(entry.layer.data, PredictionData::Cells(_)) {
                    return Err("cells have no scores".into());
                }
                let ranked = entry.ranked();
                // Where one is, and what to say about it.
                let data = &entry.layer.data;
                let place = |rank: usize| -> JumpTarget {
                    let (i, val) = ranked[rank];
                    match data {
                        PredictionData::Map(m) => {
                            let t = &m.tiles[i];
                            let [cx, cy] = t.center();
                            let info = serde_json::json!({
                                "rank": rank,
                                "index": i,
                                "value": val,
                                "x": t.x,
                                "y": t.y,
                                "w": t.w,
                                "h": t.h,
                            });
                            (cx, cy, f64::from(t.w), f64::from(t.h), info)
                        }
                        PredictionData::Points(p) => {
                            let pt = &p.points[i];
                            let side = f64::from(pt.radius.max(32.0)) * 2.0;
                            let info = serde_json::json!({
                                "rank": rank,
                                "index": i,
                                "score": val,
                                "x": pt.x,
                                "y": pt.y,
                                "class": pt.class,
                            });
                            (f64::from(pt.x), f64::from(pt.y), side, side, info)
                        }
                        PredictionData::Cells(_) => unreachable!("refused above"),
                    }
                };
                let items: Vec<Value> = (0..ranked.len().min(limit)).map(|r| place(r).4).collect();
                let rank = jump_idx.filter(|_| !ranked.is_empty());
                let rank = rank.map(|i| i.min(ranked.len() - 1));
                let target = rank.map(place);
                if rank.is_some() {
                    entry.top_index = rank;
                }
                let jumped = if let Some((cx, cy, w, h, info)) = target {
                    if let Some(vp) = &mut s.viewport {
                        vp.center = Vec2::new(cx, cy);
                        let cw = clear.width().max(200.0);
                        let ch = clear.height().max(200.0);
                        let want = (cw / (w.max(1.0) * 4.0)).min(ch / (h.max(1.0) * 4.0));
                        vp.zoom = want.clamp(0.01, 4.0);
                    }
                    s.predictions.pinned = Some([cx as f32, cy as f32]);
                    s.auto_fit = None;
                    self.ctx.request_repaint();
                    Some(info)
                } else {
                    None
                };
                Ok(serde_json::json!({
                    "id": id,
                    "items": items,
                    "jumped": jumped,
                }))
            }
            "compare" => {
                let a_id = args["a"].as_str().ok_or("missing prediction layer 'a'")?;
                let b_id = args["b"].as_str().ok_or("missing prediction layer 'b'")?;
                let mut diff = {
                    let s = self.slide.as_ref().ok_or("no slide open")?;
                    let a = s
                        .predictions
                        .get(a_id)
                        .ok_or_else(|| format!("no prediction layer {a_id:?}"))?;
                    let b = s
                        .predictions
                        .get(b_id)
                        .ok_or_else(|| format!("no prediction layer {b_id:?}"))?;
                    let ch_a = args["channel_a"]
                        .as_u64()
                        .map(|n| n as usize)
                        .unwrap_or(a.layer.display.channel);
                    let ch_b = args["channel_b"]
                        .as_u64()
                        .map(|n| n as usize)
                        .unwrap_or(b.layer.display.channel);
                    crate::predictions::build_diff_layer(
                        &a.layer,
                        &b.layer,
                        ch_a,
                        ch_b,
                        args["id"].as_str(),
                        args["name"].as_str(),
                    )?
                };
                diff.provenance.created_by = self.actor();
                if let Some(ts) = self.now() {
                    diff.provenance.created_at = ts;
                }
                self.save_prediction_to_store(&diff.id, Some(&diff))?;
                let id = diff.id.clone();
                let label = format!("Compare prediction {}", diff.name);
                let after = diff.clone();
                let (before, summary) = {
                    let s = self.slide.as_mut().expect("checked");
                    let before = s.predictions.upsert(diff);
                    let summary = s
                        .predictions
                        .get(&id)
                        .expect("just inserted")
                        .summary_json();
                    (before, summary)
                };
                self.hidden.remove(&Layer::Predictions);
                self.remember_prediction(label, id, before, Some(after));
                self.ctx.request_repaint();
                Ok(summary)
            }
            "export" => {
                let id = args["id"].as_str().ok_or("missing prediction layer id")?;
                let fmt = args["format"].as_str().unwrap_or("geojson");
                let s = self.slide.as_ref().ok_or("no slide open")?;
                let entry = s
                    .predictions
                    .get(id)
                    .ok_or_else(|| format!("no prediction layer {id:?}"))?;
                let (text, data_val) = match fmt {
                    "geojson" => {
                        let v = entry.layer.to_geojson();
                        (serde_json::to_string_pretty(&v).unwrap_or_default(), v)
                    }
                    "csv" => {
                        let c = entry.layer.to_csv();
                        (c.clone(), Value::String(c))
                    }
                    "json" => {
                        let v = entry.layer.to_json();
                        (serde_json::to_string_pretty(&v).unwrap_or_default(), v)
                    }
                    other => {
                        return Err(format!(
                            "unknown export format {other:?}; expected geojson, csv or json"
                        ));
                    }
                };
                #[cfg(not(target_arch = "wasm32"))]
                if let Some(path) = args["path"].as_str() {
                    std::fs::write(path, &text)
                        .map_err(|e| format!("could not write {path}: {e}"))?;
                    return Ok(serde_json::json!({
                        "id": id,
                        "format": fmt,
                        "path": path,
                        "bytes": text.len(),
                    }));
                }
                #[cfg(target_arch = "wasm32")]
                let _ = text;
                Ok(serde_json::json!({
                    "id": id,
                    "format": fmt,
                    "data": data_val,
                }))
            }
            other => Err(format!("unknown predictions operation {other:?}")),
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn trident(&mut self, op: &str, args: &Value) -> Result<Value, String> {
        // Out of the way, because showing one of its slides opens it here.
        let mut t = std::mem::take(&mut self.trident);
        t.follow(self.slide_key());
        let done = crate::trident::run(&mut t, self, op, args);
        self.trident = t;
        done
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn methods(&mut self, op: &str, args: &Value) -> Result<Value, String> {
        self.method_op(op, args)
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn clusters(&mut self, op: &str, args: &Value) -> Result<Value, String> {
        let ctx = self.ctx.clone();
        if op != "run" {
            return self.clusters.op(&ctx, op, args);
        }
        let p = self.project.as_ref().ok_or("no project is open")?;
        if !p.in_library {
            return Err("clusters take the slides of this computer's library".into());
        }
        let order = crate::clusters::order(self, args)?;
        let name = args["cluster"].as_str().unwrap_or_default().to_owned();
        let started = self.clusters.start(&ctx, &name, order)?;
        if self.by_person() {
            // Its window shows how it goes.
            self.clusters.op(&ctx, "dialog", &serde_json::json!({}))?;
        }
        Ok(started)
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn pixel_classifier(&mut self, op: &str, args: &Value) -> Result<Value, String> {
        // Training again replaces the classifier of that name.
        let before = (op == "train")
            .then(|| crate::pixels::kept_file(self.config_dir.as_deref()?, args["name"].as_str()?))
            .flatten();
        let out = crate::pixels::run(self, op, args)?;
        if let Some((file, before)) = before {
            let name = out["name"].as_str().unwrap_or_default();
            self.remember_classifier(format!("Train {name} again"), file, before);
        }
        Ok(out)
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn figure(&mut self, op: &str, args: &Value) -> Result<Value, String> {
        crate::figure::run(self, op, args)
    }

    fn servers(&self) -> Value {
        self.servers.to_json()
    }

    fn sign_in(&mut self, url: &str, login: &str, password: &str) -> Result<Value, String> {
        let e = self.servers.sign_in(url, login, password)?;
        let j = e.to_json();
        self.start_source = Some(e.url.clone());
        Ok(j)
    }

    fn sign_in_methods(&mut self, url: &str) -> Result<Value, String> {
        crate::servers::Servers::sign_in_methods(url)
    }

    fn open_view_only(&mut self, url: &str) -> Result<Value, String> {
        let e = self.servers.open_view_only(url)?;
        let j = e.to_json();
        self.start_source = Some(e.url.clone());
        Ok(j)
    }

    fn sign_in_guest(&mut self, url: &str) -> Result<Value, String> {
        #[cfg(target_arch = "wasm32")]
        {
            let _ = url;
            Err("use the server's sign-in page to try it as a guest".into())
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let e = self.servers.sign_in_guest(url)?;
            let j = e.to_json();
            self.start_source = Some(e.url.clone());
            Ok(j)
        }
    }

    fn sign_in_sso(&mut self, url: &str, provider: Option<&str>) -> Result<Value, String> {
        let ctx = self.ctx.clone();
        let r = self.servers.sign_in_sso(url, provider, &ctx)?;
        self.start_source = r["url"].as_str().map(str::to_owned);
        Ok(r)
    }

    fn sign_in_device(&mut self, url: &str) -> Result<Value, String> {
        #[cfg(target_arch = "wasm32")]
        {
            let _ = url;
            Err("the browser version signs in with its own page".into())
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let ctx = self.ctx.clone();
            let r = self.servers.sign_in_device(url, &ctx)?;
            self.start_source = r["url"].as_str().map(str::to_owned);
            Ok(r)
        }
    }

    fn sign_out(&mut self, server: &str) -> Result<(), String> {
        let url = self.servers.find(server).map(|e| e.url.clone());
        if url.is_some() && self.project.as_ref().and_then(|p| p.server_url.clone()) == url {
            self.close_project();
        }
        self.servers.sign_out(server)
    }

    fn accept_terms(&mut self, server: &str) -> Result<(), String> {
        self.servers.accept_terms(server)
    }

    fn server_store(&self, server: &str) -> Result<Arc<dyn patina_core::ProjectStore>, String> {
        Ok(self.servers.store(server)?)
    }

    fn server_projects(&mut self, server: &str) -> Result<Value, String> {
        let e = self.servers.refresh(server)?;
        Ok(Value::Array(
            e.projects
                .iter()
                .map(|p| crate::servers::project_json(e, p))
                .collect(),
        ))
    }

    fn create_server_project(
        &mut self,
        server: &str,
        name: &str,
        group: Option<&str>,
    ) -> Result<Value, String> {
        let store = self.servers.store(server)?;
        let p = store
            .create_project(name, "", group)
            .map_err(|e| e.to_string())?;
        let e = self.servers.refresh(server)?;
        let id = crate::project_ui::new_project_name_id(&e.url);
        self.ctx.data_mut(|d| d.remove::<String>(id));
        Ok(crate::servers::project_json(e, &p))
    }

    fn open_server_project(&mut self, server: &str, project: &str) -> Result<Value, String> {
        let e = self
            .servers
            .find(server)
            .ok_or_else(|| format!("no server {server}; sign in first"))?;
        let id = e
            .projects
            .iter()
            .find(|p| p.info.id == project)
            .or_else(|| e.projects.iter().find(|p| p.info.name == project))
            .map_or_else(|| project.to_owned(), |p| p.info.id.clone());
        let session = crate::project::open_server(e, &id)?;
        self.close_project_quietly();
        let info = serde_json::json!({
            "id": session.id,
            "name": session.info.name,
            "server": session.server_url,
            "slides": session.slides.len(),
            "datasets": session.datasets.len(),
            "access": crate::server_cmds::access_json(&session.access),
        });
        self.project = Some(session);
        self.start_source = Some(e_url(server, &self.servers));
        Ok(info)
    }

    fn work_mode(&mut self, op: &str, args: &Value) -> Result<Value, String> {
        self.work_mode_op(op, args)
    }

    fn in_work_mode(&self) -> bool {
        self.review_mode.is_some()
    }

    fn my_work(&mut self, refresh: bool) -> Result<Value, String> {
        if refresh {
            self.refresh_library();
            let urls: Vec<String> = self
                .servers
                .entries
                .iter()
                .filter(|e| e.store.is_some())
                .map(|e| e.url.clone())
                .collect();
            for u in urls {
                let _ = self.servers.refresh(&u);
            }
        }
        let local = self.library.as_ref().map(|l| serde_json::json!(l.work));
        let servers: Vec<Value> = self
            .servers
            .entries
            .iter()
            .filter(|e| e.store.is_some())
            .map(|e| serde_json::json!({ "server": e.url, "name": e.label(), "work": e.work }))
            .collect();
        Ok(serde_json::json!({ "local": local, "servers": servers }))
    }

    fn open_work(
        &mut self,
        server: Option<&str>,
        project: &str,
        slide: Option<&str>,
    ) -> Result<Value, String> {
        let mut info = match server {
            Some(s) => self.open_server_project(s, project)?,
            None => self.open_project(project, None)?,
        };
        if let Some(sl) = slide {
            self.open_project_slide(sl)?;
            info["slide"] = Value::String(sl.to_owned());
        }
        Ok(info)
    }

    fn workflow_window(
        &mut self,
        which: &str,
        show: bool,
        select: Option<&str>,
    ) -> Result<Value, String> {
        let w = &mut self.workflow_windows;
        match (which, show) {
            ("my-work", true) => {
                w.my_work = true;
                self.my_work(false)
            }
            ("my-work", false) => {
                w.my_work = false;
                Ok(serde_json::json!({ "closed": true }))
            }
            ("templates", true) => {
                let view = crate::workflows_ui::TemplatesView::new(select)?;
                let shown = view.list[view.selected].key();
                w.templates = Some(view);
                Ok(serde_json::json!({
                    "shown": shown,
                    "templates": crate::work_cmds::template_list(),
                }))
            }
            ("templates", false) => {
                w.templates = None;
                Ok(serde_json::json!({ "closed": true }))
            }
            _ => Err(format!("no workflow window {which}")),
        }
    }

    fn workflow(
        &mut self,
        server: &str,
        project: &str,
        op: &str,
        args: &Value,
    ) -> Result<Value, String> {
        #[cfg(not(target_arch = "wasm32"))]
        if server == crate::local_workflows::LOCAL {
            return self.local_workflow(project, op, args);
        }
        let store = self.servers.store(server)?;
        let project = self
            .servers
            .find(server)
            .and_then(|e| {
                e.projects
                    .iter()
                    .find(|p| p.info.id == project || p.info.name == project)
            })
            .map_or_else(|| project.to_owned(), |p| p.info.id.clone());
        let wf = || {
            args["workflow"]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "workflow is required".to_owned())
        };
        let r = match op {
            "list" => store.workflows(&project, None),
            "status" => store.workflows(
                &project,
                args["workflow"].as_str().filter(|s| !s.is_empty()),
            ),
            "create" => {
                let mut body = args.clone();
                if let Some(o) = body.as_object_mut() {
                    o.remove("server");
                    o.remove("project");
                }
                store.create_workflow(&project, body)
            }
            "assign" => {
                let cases: Vec<String> = args["cases"]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .filter_map(|c| c.as_str().map(str::to_owned))
                            .collect()
                    })
                    .unwrap_or_default();
                store.assign_cases(&project, wf()?, &cases, args["assignee"].as_str())
            }
            "distribute" => store.distribute_cases(&project, wf()?),
            "sign-off-clean" => {
                if !self.by_person() {
                    return Err("signing off PHI reviews is a person's to do".into());
                }
                let note = args["note"].as_str().map(str::to_owned);
                let r = block_on(patina_core::project::ProjectStore::sign_off_clean_phi(
                    store.as_ref(),
                    &project,
                    &str_list(&args["slides"]),
                    note,
                ));
                #[cfg(not(target_arch = "wasm32"))]
                if let Ok(r) = &r {
                    self.signed_together(&project, r);
                }
                r
            }
            "run" => {
                let mut body = serde_json::json!({});
                for k in ["step", "slides"] {
                    if !args[k].is_null() {
                        body[k] = args[k].clone();
                    }
                }
                store.run_workflow(&project, wf()?, body)
            }
            "answer" => {
                let slide = args["slide"].as_str().ok_or("slide is required")?;
                let step = args["step"].as_str().ok_or("step is required")?;
                let r = store
                    .answer_step(
                        &project,
                        wf()?,
                        slide,
                        step,
                        args["answers"].clone(),
                        args["agent"].as_bool() == Some(true),
                    )
                    .map_err(|e| e.to_string())?;
                self.project_changed();
                let _ = self.load_tasks(server, &project, slide);
                return Ok(r);
            }
            "tasks" => {
                let slide = args["slide"]
                    .as_str()
                    .map(str::to_owned)
                    .or_else(|| self.open_project_slide_id())
                    .ok_or("no slide: open one or give slide")?;
                return self.load_tasks(server, &project, &slide);
            }
            "progress" => {
                if args["close"].as_bool() == Some(true) {
                    if let Some(e) = self.servers.find_mut(server) {
                        e.progress = None;
                    }
                    return Ok(serde_json::json!({ "closed": true }));
                }
                return self.load_progress(server, &project, args["docked"].as_bool());
            }
            _ => return Err(format!("unknown workflow request {op}")),
        }
        .map_err(|e| e.to_string())?;
        let _ = self.servers.refresh(server);
        // An open progress window shows the change.
        let open = self
            .servers
            .find(server)
            .and_then(|e| e.progress.as_ref())
            .is_some_and(|p| p.project == project);
        if open {
            let _ = self.load_progress(server, &project, None);
        }
        Ok(r)
    }

    fn detections(&self) -> Option<&Detections> {
        self.slide.as_ref().map(|s| &s.detections)
    }

    fn detections_mut(&mut self) -> Option<&mut Detections> {
        self.slide.as_mut().map(|s| &mut s.detections)
    }

    fn detections_cleared(&mut self, before: Detections, removed: usize) {
        self.remember_cleared(before, removed);
    }

    fn explore(&self) -> Option<&patina_core::explore::ExploreState> {
        self.slide.as_ref().map(|s| &s.explore)
    }

    fn explore_mut(&mut self) -> Option<&mut patina_core::explore::ExploreState> {
        self.slide.as_mut().map(|s| &mut s.explore)
    }

    fn detections_and_explore(
        &mut self,
    ) -> Option<(&mut Detections, &mut patina_core::explore::ExploreState)> {
        self.slide
            .as_mut()
            .map(|s| (&mut s.detections, &mut s.explore))
    }

    fn detectors(&self) -> Vec<Arc<dyn Detector>> {
        self.detectors.clone()
    }

    fn server_detectors(&mut self) -> Option<Vec<Arc<dyn Detector>>> {
        let p = self.project.as_ref()?;
        p.open.as_ref()?;
        let store = p.server.clone()?;
        let url = store.url().to_owned();
        if let Some((u, list)) = &self.server_detectors
            && *u == url
        {
            return Some(list.clone());
        }
        let list = match crate::server_analysis::detectors(&store) {
            Ok(l) => l,
            Err(e) => {
                log::warn!("detectors of {url}: {e}");
                // An older server without analysis: offer nothing there.
                Vec::new()
            }
        };
        self.server_detectors = Some((url, list.clone()));
        Some(list)
    }

    fn start_server_analysis(&mut self, mut body: Value) -> Result<Value, String> {
        if self.server_job.is_some() {
            return Err("analysis is already running on the server; wait or cancel it".into());
        }
        if self.analysis.is_some() || self.measure.is_some() {
            return Err("analysis is running on this computer; wait or cancel it first".into());
        }
        self.know_stain(&mut body["params"]);
        // Undo has to know all that the slide had before.
        if self.detections_loading() {
            return Err("this slide's cells are still loading; try again in a moment".into());
        }
        self.ensure_measurements();
        // The server works on what it has stored: save edits first.
        self.project_autosave(f64::INFINITY, true);
        let p = self.project.as_ref().ok_or("no project is open")?;
        let store = p
            .server
            .clone()
            .ok_or("the open slide is not on a server")?;
        let slide = p.open.as_ref().ok_or("no slide open")?.slide.clone();
        let now = self.ctx.input(|i| i.time);
        let job = crate::server_analysis::ServerJob::start(store, &p.id, &slide, body, now)?;
        self.notice = Some(job.notice());
        let status = job.json();
        self.server_job = Some(job);
        self.ctx.request_repaint();
        Ok(status)
    }

    fn start_detection(
        &mut self,
        detector: Arc<dyn Detector>,
        region: Region,
        mut params: Value,
    ) -> Result<Value, String> {
        if let Some(a) = &self.analysis {
            return Err(format!(
                "{} is still running; cancel it first (analysis.cancel)",
                a.label
            ));
        }
        if self.server_job.is_some() {
            return Err("analysis is running on the server; wait or cancel it first".into());
        }
        let measures_stains = detector.params()["properties"]["stain"].is_object();
        let assumed = measures_stains && self.know_stain(&mut params);
        let s = self.slide.as_ref().ok_or("no slide open")?;
        if region.width() <= 0.0 || region.height() <= 0.0 {
            return Err("the region is empty".into());
        }
        let run = AnalysisRun::start(
            &self.ctx,
            detector,
            s.source.clone(),
            s.info().clone(),
            region,
            params,
        );
        let mut status = run.status();
        if assumed {
            status["stain_assumed"] = "H&E".into();
        }
        self.notice = Some(Notice::progress(format!("{}: starting", run.label)));
        self.analysis = Some(run);
        Ok(status)
    }

    fn analysis_status(&self) -> Value {
        if let Some(j) = &self.server_job {
            return j.json();
        }
        if let Some(m) = &self.measure {
            return m.status();
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(x) = &self.xenium {
            return serde_json::json!({
                "state": "running",
                "task": x.task,
                "seconds": x.started.elapsed().as_secs_f64(),
            });
        }
        if let Some(e) = &self.embed {
            return serde_json::json!({
                "state": "running",
                "task": "embedding",
                "method": e.spec.method,
                "cells": e.spec.ids.len(),
            });
        }
        match &self.analysis {
            Some(a) => a.status(),
            None if self.last_analysis.is_null() => json_state("idle"),
            None => self.last_analysis.clone(),
        }
    }

    fn cancel_analysis(&mut self) {
        if let Some(j) = &mut self.server_job {
            j.cancel();
        }
        if let Some(a) = &self.analysis {
            a.progress.cancel();
        }
        if let Some(m) = &self.measure {
            m.progress.cancel();
        }
    }

    fn set_channel_names(&mut self, names: Vec<String>) -> Result<(), String> {
        let s = self.slide.as_mut().ok_or("no slide open")?;
        let Channels::Multi { channels, .. } = &mut s.info.channels else {
            return Err("brightfield slides have no channel names to set".into());
        };
        if names.len() != channels.len() {
            return Err(format!(
                "{} names for {} channels",
                names.len(),
                channels.len()
            ));
        }
        for (c, n) in channels.iter_mut().zip(&names) {
            c.name.clone_from(n);
        }
        // Keep them with the project's slide record, as Edit slide does.
        #[cfg(not(target_arch = "wasm32"))]
        if let Some((store, pid)) = self.project()
            && let Some(slide) = self.open_project_slide_id()
        {
            let update = patina_core::SlideUpdate {
                channel_names: Some(names),
                ..Default::default()
            };
            block_on(store.update_slide(&pid, &slide, update)).map_err(|e| e.to_string())?;
            self.project_changed();
        }
        Ok(())
    }

    fn spawn_embedding(
        &mut self,
        job: patina_core::explore::EmbeddingJob,
    ) -> Result<Value, Box<patina_core::explore::EmbeddingJob>> {
        let Some(s) = self.slide.as_ref() else {
            return Err(Box::new(job));
        };
        if self.embed.is_some() {
            // One at a time: compute this one at once instead.
            return Err(Box::new(job));
        }
        let spec = patina_core::explore::EmbeddingJob {
            x: patina_core::explore::Matrix {
                n: 0,
                p: 0,
                data: Vec::new(),
            },
            ..job.clone()
        };
        let status = serde_json::json!({
            "state": "running",
            "task": "embedding",
            "method": job.method,
            "cells": job.ids.len(),
        });
        self.notice = Some(Notice::progress(format!(
            "Computing {} of {} cells…",
            job.method.to_uppercase(),
            job.ids.len()
        )));
        self.embed = Some(EmbedRun {
            job: Job::spawn(&self.ctx, move || job.run()),
            spec,
            source: s.source.clone(),
        });
        Ok(status)
    }

    fn start_measure(&mut self, mut params: Value) -> Result<Value, String> {
        if self.measure.is_some() {
            return Err("a measurement is still running; cancel it first (analysis.cancel)".into());
        }
        if self.server_job.is_some() {
            return Err("analysis is running on the server; wait or cancel it first".into());
        }
        if self.analysis.is_some() {
            return Err("cell detection is running; wait for it first".into());
        }
        let assumed = self.know_stain(&mut params);
        let names = self.channel_names();
        let s = self.slide.as_ref().ok_or("no slide open")?;
        let run = crate::multiplex_ui::MeasureRun::start(
            &self.ctx,
            s.source.clone(),
            names,
            &s.detections,
            &params,
        )?;
        let mut status = run.status();
        if assumed {
            status["stain_assumed"] = "H&E".into();
        }
        self.notice = Some(Notice::progress("Measuring cell compartments…"));
        self.measure = Some(run);
        Ok(status)
    }

    fn lens(&self) -> Value {
        self.lens
            .json(!self.hidden.contains(&Layer::Lens), &self.channel_names())
    }

    fn set_lens(&mut self, args: &Value) -> Result<Value, String> {
        let names = self.channel_names();
        self.lens.set(args, &names)?;
        if let Some(on) = args["on"].as_bool() {
            self.set_layer_visible(Layer::Lens, on);
        }
        Ok(self.lens())
    }

    fn request_analysis_dialog(&mut self, kind: &str) {
        if kind == "detect" || kind == "measure" {
            // Pick up models the server gained since.
            self.server_detectors = None;
            let _ = self.server_detectors();
        }
        if kind == "detect" {
            let multi = self
                .slide
                .as_ref()
                .is_some_and(|s| !s.info().channels.is_rgb());
            let names = self.channel_names();
            let mut draft = DetectDraft::new(&self.detectors, multi, &names);
            draft.stain = self.slide_stain();
            self.analysis_dialog = Some(draft);
        } else if kind == "measure" {
            self.measure_dialog = Some(crate::multiplex_ui::MeasureDraft {
                stain: self.slide_stain(),
                ..Default::default()
            });
        } else if kind == "models" {
            #[cfg(not(target_arch = "wasm32"))]
            {
                self.models_dialog = Some(crate::models::ModelsDraft::new(&self.ctx));
            }
        } else {
            self.analysis_file = Some(kind.to_owned());
        }
    }

    fn data_folder(&self) -> Value {
        #[cfg(not(target_arch = "wasm32"))]
        {
            crate::models::data_folder_json(self.config_dir.as_deref())
        }
        #[cfg(target_arch = "wasm32")]
        Value::Null
    }

    fn set_data_folder(&mut self, path: Option<String>) -> Result<Value, String> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let v = crate::models::set_data_folder(self.config_dir.as_deref(), path)?;
            self.rescan_models();
            Ok(v)
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = path;
            Err("settings are not available in the browser".into())
        }
    }

    fn start_model_download(
        &mut self,
        names: Vec<String>,
        source: Option<String>,
    ) -> Result<Value, String> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            if self.download.is_some() {
                return Err("a model download is already running".into());
            }
            let d = crate::models::Download::start(&self.ctx, names, source)?;
            let status = d.status();
            self.download = Some(d);
            Ok(status)
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = (names, source);
            Err("downloading models is not available in the browser".into())
        }
    }

    fn model_download_status(&self) -> Value {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(d) = &self.download {
            return d.status();
        }
        if self.last_download.is_null() {
            json_state("idle")
        } else {
            self.last_download.clone()
        }
    }

    fn channel_displays(&self) -> Vec<ChannelDisplay> {
        self.on_canvas(self.target())
            .map(|s| s.displays.clone())
            .unwrap_or_default()
    }

    fn channel_views(&self) -> Vec<patina_core::ChannelView> {
        self.on_canvas(self.target())
            .map(|s| s.views.clone())
            .unwrap_or_default()
    }

    fn set_channel_views(&mut self, views: Vec<patina_core::ChannelView>) -> Result<(), String> {
        let s = self.target_slide_mut().ok_or("no slide open")?;
        if s.displays.is_empty() {
            return Err("this slide has no separate channels".into());
        }
        let before = self.target_look();
        if let Some(s) = self.target_slide_mut() {
            s.views = views;
        }
        self.remember_look(before);
        Ok(())
    }

    fn clean_names(&mut self, action: &str, project: bool, panel: Option<&str>) -> CommandResult {
        let published = match self.slide.as_ref().map(|s| &s.source.info().channels) {
            Some(Channels::Multi { channels, .. }) => channels.clone(),
            _ => return Err("this slide has no separate channels".into()),
        };
        let (state, m) = self
            .slide
            .as_ref()
            .and_then(|s| s.clean_names.clone())
            .ok_or(
                "Patina has no mapping for this slide's channel names; mapping.draft makes one",
            )?;
        let m = m.as_ref();
        let p = self.project.as_ref().ok_or("no project is open")?;
        let open = p.open.as_ref().ok_or("no project slide is open")?;
        let like = p.slide(&open.slide).ok_or("the slide is not listed")?;
        let mut draft = if state == crate::clean_names::State::Panel {
            crate::clean_names::from_panel(&published, like, &p.slides)
        } else {
            Draft::of(like).filter(|d| Mapping::read(&d.text).as_ref() == Ok(m))
        };
        if let Some(d) = &mut draft
            && d.name.is_empty()
        {
            d.name = match patina_core::personal::looks_like(&p.info.name) {
                None => p.info.name.clone(),
                Some(_) => "Saved panel".into(),
            };
        }
        let mut slides = match &draft {
            Some(_) => crate::clean_names::drafted(m, &p.slides, like),
            None => crate::clean_names::covered(m, &p.slides, like),
        };
        if action == "preview" {
            let mut v =
                crate::clean_names::preview(state, m, &published, slides.len(), draft.as_ref());
            if !self.by_person() {
                let seen = crate::clean_names::seen(&p.slides, like, &published);
                patina_core::saved_panel::Veil::over(&seen).hide_all(&mut v);
            }
            return Ok(v);
        }
        if !self.by_person() {
            return Err(
                "taking or leaving clean names is a person's to do; preview shows what would change"
                    .into(),
            );
        }
        p.check(patina_core::Action::Organise)?;
        let (store, pid) = (p.store.clone(), p.id.clone());
        if !project {
            slides = vec![open.slide.clone()];
        }
        // Each slide gets the names of its own panel.
        let names: Vec<&str> = published.iter().map(|c| c.name.as_str()).collect();
        let own: Vec<(String, Mapping)> = p
            .slides
            .iter()
            .filter(|s| slides.contains(&s.id))
            .filter_map(|s| {
                let own = if s.id == open.slide {
                    m.for_names(&names)
                } else {
                    m.for_slide(s)?
                };
                Some((s.id.clone(), own))
            })
            .collect();
        if let Some(d) = &mut draft {
            let report = patina_core::mapping_draft::review_own(&d.text, None);
            if action == "apply" && !report.ok() {
                return Err(format!(
                    "the draft has mistakes: {}",
                    report.problems.join("; ")
                ));
            }
            let on = action == "apply";
            if let Some(name) = panel.map(str::trim).filter(|n| on && !n.is_empty()) {
                if let Some(kind) = patina_core::personal::looks_like(name) {
                    return Err(format!("the panel's name looks like it holds {kind}"));
                }
                name.clone_into(&mut d.name);
            }
            if on {
                d.before = None;
            }
            d.approved_by = if on { self.actor() } else { String::new() };
            d.approved_at = if on {
                crate::clean_names::clock()
            } else {
                String::new()
            };
        }
        // What is on screen is saved first: the display is read, changed
        // and read back below.
        let now = self.ctx.input(|i| i.time);
        self.project_autosave(now, true);
        self.save_pane_displays(now, true);
        crate::loader::block_on(async {
            if let Some(d) = &draft {
                d.save(store.as_ref(), &pid, &slides).await?;
            }
            if action != "apply" {
                return m.take_off(store.as_ref(), &pid, &slides).await;
            }
            for (sid, own) in &own {
                own.put_on(store.as_ref(), &pid, std::slice::from_ref(sid))
                    .await?;
            }
            Ok(())
        })
        .map_err(|e| e.to_string())?;
        patina_api::Viewer::slides_changed(self, &slides);
        patina_api::Viewer::reload_display(self);
        self.refresh_pane_names(&slides);
        let state = self.slide.as_ref().and_then(|s| s.clean_names.as_ref());
        Ok(serde_json::json!({
            "dataset": m.dataset,
            "state": state.map(|s| s.0.name()),
            "slides": slides.len(),
        }))
    }

    fn mapping(&mut self, action: &str, args: &Value) -> CommandResult {
        use patina_core::mapping_draft;
        let published = match self.slide.as_ref().map(|s| &s.source.info().channels) {
            Some(Channels::Multi { channels, .. }) => channels.clone(),
            _ => return Err("this slide has no separate channels".into()),
        };
        let p = self.project.as_ref().ok_or("no project is open")?;
        let open = p.open.as_ref().ok_or("no project slide is open")?;
        let like = p.slide(&open.slide).ok_or("the slide is not listed")?;
        let seen = crate::clean_names::seen(&p.slides, like, &published);
        let draft = Draft::of(like);
        // What goes to an agent or a script goes through the veil, and what
        // it writes comes back through it.
        let veil = match self.by_person() {
            true => patina_core::saved_panel::Veil::default(),
            false => patina_core::saved_panel::Veil::over(&seen),
        };
        let shown = match self.by_person() {
            true => seen.clone(),
            false => veil.seen(&seen),
        };
        let saved = patina_core::saved_panel::saved(&p.slides);
        let text = args["text"].as_str().map(|t| veil.show(t));
        let text = text.as_deref();
        if action == "inspect" {
            let mut v = shown.report();
            v["withheld_names"] = veil.len().into();
            v["saved_panels"] = saved
                .iter()
                .map(|s| serde_json::json!({"name": s.name(), "approved_at": s.draft.approved_at}))
                .collect();
            v["annotations"] = self.slide.as_ref().map_or(Value::Null, |s| {
                let all = s.annotations.all().iter().map(|a| a.class.as_deref());
                patina_core::saved_panel::labels(all)
            });
            v["unread_slides"] = (p.slides.len() - seen.slides.len()).into();
            v["draft"] = draft.as_ref().map_or(Value::Null, |d| {
                let r = mapping_draft::review_own(&d.text, Some(&seen));
                serde_json::json!({
                    "by": d.by, "at": d.at, "approved_by": d.approved_by,
                    "text": d.text, "check": r,
                })
            });
            veil.hide_all(&mut v["draft"]);
            return Ok(v);
        }
        if action == "check" {
            let text = text
                .or(draft.as_ref().map(|d| d.text.as_str()))
                .ok_or("there is no draft here; mapping.draft starts one")?;
            let r = mapping_draft::review_own(text, Some(&seen));
            let mut v = serde_json::json!({"ok": r.ok(), "check": r});
            veil.hide_all(&mut v);
            return Ok(v);
        }
        if action == "draft" && text.is_none() {
            let named = args["dataset"].as_str().unwrap_or("project@1");
            let d = patina_core::saved_panel::carry(named, &shown, &saved);
            return Ok(serde_json::json!({
                "saved": false,
                "text": d.text,
                "from_panel": d.from,
                "new_channels": if d.from.is_empty() { Value::Null } else { d.new.into() },
            }));
        }
        p.check(patina_core::Action::Annotate)?;
        let (store, pid) = (p.store.clone(), p.id.clone());
        let out;
        let slides: Vec<String>;
        // Slides that share the draft, and what the open one gets.
        let write = |d: &Draft, slides: &[String]| {
            let rest: Vec<String> = slides
                .iter()
                .filter(|s| **s != open.slide)
                .cloned()
                .collect();
            let mut own = d.clone();
            own.before = draft.clone().and_then(Draft::in_force).map(Box::new);
            crate::loader::block_on(async {
                own.save(store.as_ref(), &pid, std::slice::from_ref(&open.slide))
                    .await?;
                if rest.is_empty() {
                    return Ok(());
                }
                d.save(store.as_ref(), &pid, &rest).await
            })
            .map_err(|e: patina_core::PatinaError| e.to_string())
        };
        // A mapping approved on another slide stays there until a person
        // puts another in its place.
        let shared = |m: &Mapping| -> Vec<String> {
            let mut ids = crate::clean_names::drafted(m, &p.slides, like);
            ids.retain(|id| {
                *id == open.slide
                    || p.slide(id)
                        .and_then(Draft::of)
                        .and_then(Draft::in_force)
                        .is_none()
            });
            ids
        };
        if let ("draft", Some(text)) = (action, text) {
            let m = Mapping::read(text).map_err(|e| veil.hide(&e))?;
            let names: Vec<&str> = published.iter().map(|c| c.name.as_str()).collect();
            if !m.knows(&names) {
                return Err(match m.panels.is_empty() {
                    true => veil.hide(&format!(
                        "the draft has no row for {} on the open slide",
                        m.uncovered(&names).join(", ")
                    )),
                    false => "the draft has no panel with the open slide's channels".into(),
                });
            }
            let check = mapping_draft::review_own(text, Some(&seen));
            slides = shared(&m);
            let start = patina_core::saved_panel::carry(&m.dataset, &seen, &saved);
            let d = Draft {
                text: text.to_owned(),
                by: match self.actor() {
                    // A server knows only who is signed in.
                    who if !self.by_person() && who != self.actor.name() => {
                        format!("{who} ({})", self.actor.name())
                    }
                    who => who,
                },
                at: crate::clean_names::clock(),
                ..start
            };
            write(&d, &slides)?;
            let mut v = serde_json::json!({
                "saved": true, "slides": slides.len(), "ok": check.ok(), "check": check,
            });
            veil.hide_all(&mut v);
            out = v;
        } else if action == "reuse" {
            if draft.as_ref().is_some_and(|d| !d.approved()) {
                return Err("a draft waits here already; review or discard it first".into());
            }
            let names: Vec<&str> = published.iter().map(|c| c.name.as_str()).collect();
            // Every project is asked before any answer counts: the browser
            // runs this again until all of them are here.
            let read = |e: patina_core::PatinaError| e.to_string();
            let projects = crate::loader::block_on(store.list_projects()).map_err(read)?;
            let all = patina_core::SlideQuery::default();
            let answers: Vec<_> = projects
                .iter()
                // The library lists every slide on this computer; the
                // project a panel was approved in says more.
                .filter(|o| o.id != pid && o.id != crate::project::LIBRARY_ID)
                .map(|o| (o, crate::loader::block_on(store.query_slides(&o.id, &all))))
                .collect();
            let (mut found, mut unread) = (Vec::new(), 0);
            for (o, slides) in answers {
                match slides {
                    Ok(s) => found.extend(
                        patina_core::saved_panel::saved(&s)
                            .into_iter()
                            .map(|s| (o.name.clone(), s)),
                    ),
                    Err(_) => unread += 1,
                }
            }
            let panels: Vec<_> = found.iter().map(|(_, s)| s.clone()).collect();
            let Some(best) = patina_core::saved_panel::fit(&panels, &names) else {
                return Err(match (panels.len(), unread) {
                    (0, 0) => "no other project has a saved panel yet".into(),
                    (n, 0) => format!("none of the {n} saved panels knows these channels"),
                    (_, u) => format!("no saved panel found; {u} projects could not be read"),
                });
            };
            let from = found
                .iter()
                .find(|(_, s)| s.draft == best.draft)
                .map_or("", |(o, _)| o.as_str());
            // Slides with other channels start from a panel of their own.
            let mut this = seen.clone();
            this.slides.retain(|s| s.slide == open.slide);
            let d = Draft {
                by: self.actor(),
                at: crate::clean_names::clock(),
                ..patina_core::saved_panel::carry(
                    &best.mapping.dataset,
                    &this,
                    std::slice::from_ref(best),
                )
            };
            let m = Mapping::read(&d.text)?;
            slides = shared(&m);
            write(&d, &slides)?;
            let mut v = serde_json::json!({
                "panel": best.name(), "project": from, "slides": slides.len(),
                "new_channels": d.new,
            });
            veil.hide_all(&mut v);
            out = v;
            self.notice = Some(match d.new.len() {
                0 => Notice::news(format!(
                    "The panel {} fits. Review it under Channels",
                    best.name()
                )),
                n => Notice::news(format!(
                    "Started from the panel {}; {n} channels to look at. Review it under Channels",
                    best.name()
                )),
            });
        } else {
            if !self.by_person() {
                return Err("throwing a draft away is a person's to do".into());
            }
            p.check(patina_core::Action::Organise)?;
            let d = draft.clone().ok_or("there is no draft here")?;
            if d.approved() {
                return Err("these names are approved; go back to the published ones first".into());
            }
            slides = p
                .slides
                .iter()
                .filter(|s| Draft::of(s).is_some_and(|o| !o.approved() && o.text == d.text))
                .map(|s| s.id.clone())
                .collect();
            crate::loader::block_on(Draft::discard(store.as_ref(), &pid, &slides))
                .map_err(|e| e.to_string())?;
            if let Some(b) = d.in_force() {
                crate::loader::block_on(b.save(
                    store.as_ref(),
                    &pid,
                    std::slice::from_ref(&open.slide),
                ))
                .map_err(|e| e.to_string())?;
            }
            out = serde_json::json!({"discarded": slides.len()});
        }
        // The slide's record says how it stands; the display is untouched.
        let now = self.ctx.input(|i| i.time);
        self.project_autosave(now, true);
        patina_api::Viewer::slides_changed(self, &slides);
        patina_api::Viewer::reload_display(self);
        Ok(out)
    }

    fn set_channel_displays(&mut self, displays: Vec<ChannelDisplay>) -> Result<(), String> {
        let s = self.target_slide_mut().ok_or("no slide open")?;
        if s.displays.is_empty() {
            return Err("this slide has no separate channels".into());
        }
        if displays.len() != s.displays.len() {
            return Err(format!(
                "expected {} channel displays, got {}",
                s.displays.len(),
                displays.len()
            ));
        }
        let displays: Vec<_> = displays.into_iter().map(sanitise).collect();
        if let Some(i) = (0..displays.len()).find(|&i| displays[i] != s.displays[i]) {
            let before = self.target_look();
            if let Some(s) = self.target_slide_mut() {
                s.displays_edited = true;
                s.set_displays(displays);
            }
            if self.target() == compare::OnCanvas::Pane(0) {
                self.selected_channel = i;
            }
            self.remember_look(before);
        }
        Ok(())
    }

    fn channel_stats(&self) -> Option<Vec<ChannelStats>> {
        self.on_canvas(self.target()).and_then(|s| s.stats.clone())
    }

    fn apply_range_preset(
        &mut self,
        preset: RangePreset,
        channel: Option<usize>,
    ) -> Result<(), String> {
        let s = self.target_slide_mut().ok_or("no slide open")?;
        let pt = s
            .pixel_type()
            .ok_or("this slide has no separate channels")?;
        if preset != RangePreset::Full && s.stats.is_none() {
            // Not read yet: read now. It is one small level, so this is quick.
            let mut stats = block_on(patina_core::channel_stats(s.source.as_ref()))
                .map_err(|e| e.to_string())?;
            s.mark_background(&mut stats);
            s.stats_job = None;
            s.stats = Some(stats);
        }
        let n = s.displays.len();
        let targets = match channel {
            Some(i) if i < n => i..i + 1,
            Some(i) => return Err(format!("no channel {i}")),
            None => 0..n,
        };
        let mut d = s.displays.clone();
        for i in targets {
            let st = s.stats.as_ref().and_then(|st| st.get(i));
            d[i].apply_preset(preset, pt, st);
        }
        self.set_channel_displays(d)
    }

    fn pixel_values(&self, x: f64, y: f64) -> Result<Vec<f32>, String> {
        let s = self.slide.as_ref().ok_or("no slide open")?;
        readout::pixel_values(s.source.as_ref(), 0, x, y)
    }
}

/// A slide's display, for a page drawing its own Display
/// panel: brightness, contrast and gamma; each channel's colour,
/// visibility, range and gamma; the channels' statistics, which bound
/// their range sliders.
fn display_json(sl: &OpenSlide, a: DisplayAdjust) -> serde_json::Value {
    let info = sl.info();
    let names: Vec<String> = match &info.channels {
        Channels::Rgb => Vec::new(),
        Channels::Multi { channels, .. } => channels.iter().map(|c| c.name.clone()).collect(),
    };
    let about = |i: usize| match &info.channels {
        Channels::Multi { channels, .. } => channels[i].card.as_ref().map(|k| k.lines()),
        Channels::Rgb => None,
    };
    let channels: Vec<_> = names
        .iter()
        .zip(&sl.displays)
        .enumerate()
        .map(|(i, (name, d))| {
            let [r, g, b] = d.color;
            let st = sl.stats.as_ref().and_then(|s| s.get(i));
            serde_json::json!({
                "name": name,
                "visible": d.visible,
                "color": format!("#{r:02x}{g:02x}{b:02x}"),
                "min": d.min,
                "max": d.max,
                "gamma": d.gamma,
                "about": about(i),
                "stats": st.map(|c| serde_json::json!({"min": c.min, "max": c.max, "mean": c.mean})),
            })
        })
        .collect();
    serde_json::json!({
        "adjust": { "brightness": a.brightness, "contrast": a.contrast, "gamma": a.gamma },
        "channels": channels,
        // Channels just shown are still being read for the tiles on
        // screen, which show the others until then.
        "loading": sl.channels_loading,
    })
}

/// Keep a display usable: a non-empty window and a positive gamma.
fn json_state(state: &str) -> Value {
    serde_json::json!({ "state": state })
}

fn sanitise(mut d: ChannelDisplay) -> ChannelDisplay {
    if d.max.partial_cmp(&d.min) != Some(std::cmp::Ordering::Greater) {
        d.max = d.min + f32::EPSILON.max(d.min.abs() * 1e-6);
    }
    if d.gamma.partial_cmp(&0.0) != Some(std::cmp::Ordering::Greater) {
        d.gamma = 1.0;
    }
    d
}

/// Whether to start `patina serve` when no server answers on this
/// computer: for a window (not `--headless`) using the real settings
/// folder (tests use their own), unless turned off in Settings or with
/// `PATINA_NO_LOCAL_SERVER`.
fn start_local_server(options: &StartOptions, prefs: &crate::prefs::Prefs) -> bool {
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (options, prefs);
        false
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        !options.headless
            && std::env::var_os("PATINA_NO_LOCAL_SERVER").is_none()
            && prefs.local_server_autostart()
            && local_server_dir(options.config_dir.as_deref()).is_some()
    }
}

/// Whether this window may join servers' viewer relays: a window, not
/// `--headless`, and not driven by `--automation-port` (which has the
/// command queue to itself).
#[cfg(not(target_arch = "wasm32"))]
fn relay_wanted(options: &StartOptions) -> bool {
    !options.headless && options.automation_port.is_none()
}

/// The local server's data folder, when `config_dir` is Patina's real
/// settings folder.
#[cfg(not(target_arch = "wasm32"))]
fn local_server_dir(config_dir: Option<&std::path::Path>) -> Option<std::path::PathBuf> {
    let dir = config_dir?;
    (Some(dir) == crate::default_config_dir().as_deref()).then(|| dir.join("server"))
}

pub struct ViewerApp {
    registry: Registry,
    state: State,
    options: StartOptions,
    stats: FrameStats,
    bench: Bench,
    auto: Automation,
    /// Frames in a row with every visible tile loaded and nothing pending.
    idle_frames: u32,
    /// The slide source the idle frames were counted on.
    settled_sources: Vec<Option<usize>>,
    /// Commands from the canvas, toolbar and panels, run after the frame's UI.
    pending: Vec<annotate::Edit>,
    /// An opening command waiting for the server (browser only).
    deferred: Option<Deferred>,
    /// Running without a window (`--headless`): the driver renders frames.
    headless: bool,
    /// Set by the `quit` command; the headless driver stops on it.
    quit: bool,
    /// The About window is open.
    about: bool,
    /// The Settings window is open.
    settings: bool,
    /// The menu bar in the macOS menu bar, when `mac_native`.
    #[cfg(target_os = "macos")]
    native_menu: Option<crate::macos::NativeMenu>,
    /// Choices from the native menu bar, run after the frame's UI.
    #[cfg(target_os = "macos")]
    menu_actions: Vec<crate::macos::MenuAction>,
    /// Where the browser build's page reads what is open and which commands
    /// can run, as JSON; see [`ViewerApp::page_state`].
    page: Option<PageState>,
    /// Sends agents' commands to this window's queue: the viewer relay
    /// uses it (see [`crate::relay`]).
    #[cfg(not(target_arch = "wasm32"))]
    agent_tx: Option<AgentSender>,
    /// This window in Patina servers' viewer relays.
    #[cfg(not(target_arch = "wasm32"))]
    relays: crate::relay::Relays,
    /// Which AI may see slides that can hold patient data.
    #[cfg(not(target_arch = "wasm32"))]
    agents: agents::Gate,
}

/// What a web page around the viewer shows: the open project, slide and
/// view (for the address bar), and each command's state (for the
/// accessible controls). Written by the UI thread when it changes.
pub type PageState = std::sync::Arc<std::sync::Mutex<String>>;

impl ViewerApp {
    pub fn new(cc: &eframe::CreationContext<'_>, options: StartOptions) -> Self {
        crate::theme::install(&cc.egui_ctx);
        // A PHI check made under older rules counts as stale.
        #[cfg(not(target_arch = "wasm32"))]
        patina_phi::register_versions();
        #[cfg(not(target_arch = "wasm32"))]
        cc.egui_ctx.add_plugin(crate::guide::Controls::default());
        let renderer = cc.wgpu_render_state.as_ref().map(TileRenderer::new);
        let outlines = cc
            .wgpu_render_state
            .as_ref()
            .map(crate::outlines::OutlineGpu::new);
        if renderer.is_none() {
            log::error!("Patina needs the wgpu renderer; slides cannot be drawn");
        }
        let mut hidden = HashSet::new();
        // QuPath draws annotations as outlines until fill is turned on.
        hidden.insert(Layer::AnnotationFill);
        hidden.insert(Layer::DetectionFill);
        // The measurement table opens when a detection run finishes.
        hidden.insert(Layer::MeasurementPanel);
        hidden.insert(Layer::GatingPanel);
        hidden.insert(Layer::Lens);
        hidden.insert(Layer::ExplorePanel);
        // The Notes panel opens for an agent's first note on a slide.
        hidden.insert(Layer::NotesPanel);
        hidden.extend([Layer::Blackout, Layer::BlackoutFlagged]);
        if options.headless {
            // Agents read state as JSON; give the canvas the whole window.
            hidden.extend([Layer::Overview, Layer::AnnotationPanel]);
        }
        // Headless runs neither read nor change the person's choices.
        let prefs = crate::prefs::Prefs::load(if options.headless {
            None
        } else {
            options.config_dir.as_deref()
        });
        if !prefs.overview_visible() {
            hidden.insert(Layer::Overview);
        }
        if options.panels_collapsed {
            hidden.insert(Layer::SlidePanel);
        }
        if options.no_panel || options.headless || options.shell {
            hidden.insert(Layer::SlidePanel);
            hidden.insert(Layer::AdjustPanel);
            hidden.insert(Layer::AnnotationPanel);
        }
        // The data folder (where downloaded models live) before the
        // registry looks for models.
        #[cfg(not(target_arch = "wasm32"))]
        crate::models::apply_settings(options.config_dir.as_deref());
        let mut app = Self {
            registry: crate::extensions::registry(),
            state: State {
                ctx: cc.egui_ctx.clone(),
                history: history::History::default(),
                saved_at: None,
                unsaved: None,
                slide: None,
                renderer,
                outlines,
                adjust: options.adjust.unwrap_or_default().clamped(),
                hidden,
                put_away: Vec::new(),
                det_filter: Default::default(),
                renaming_set: None,
                people: Default::default(),
                qc_outlines: None,
                det_summary: None,
                layer_info: None,
                screen: Rect::from_min_size(Vec2::new(0.0, 0.0), 1280.0, 800.0),
                insets: [0.0; 4],
                page_insets: [0.0; 4],
                cover: [0.0; 4],
                cover_details: 0.0,
                squeeze: Default::default(),
                task: Default::default(),
                strip: false,
                laid_out: false,
                ppp: 1.0,
                frame: 0,
                want_open_file: false,
                want_open_folder: false,
                series_pending: None,
                series_failed: None,
                series_show: Default::default(),
                series_project: None,
                #[cfg(not(target_arch = "wasm32"))]
                scan_findings: None,
                series_keep: false,
                series_gestures: Default::default(),
                series_left: Default::default(),
                series_greys: None,
                series_rect: None,
                slide_scroll: None,
                fills: Default::default(),
                shell: options.shell,
                series: None,
                url_dialog: None,
                notice: None,
                told_sent_back: Default::default(),
                tool: Tool::Move,
                draw: Interaction::default(),
                selection_mode: false,
                wand: WandReader::default(),
                props: None,
                want_import: false,
                want_export: false,
                clipboard: None,
                copied: None,
                #[cfg(target_os = "macos")]
                copied_at: 0,
                actor: Source::User,
                user: options.user.clone().unwrap_or_else(actions::user_name),
                log: ActionLog::default(),
                #[cfg(not(target_arch = "wasm32"))]
                access: None,

                selected_channel: 0,
                channel_filter: String::new(),
                names_window: None,
                readout: None,
                project: None,
                aside: None,
                project_dialog: None,
                recent_slides: options
                    .config_dir
                    .as_deref()
                    .map(crate::project::recent_slides)
                    .unwrap_or_default(),
                library: None,
                new_project: None,
                #[cfg(not(target_arch = "wasm32"))]
                clinical_project: None,
                config_dir: options.config_dir.clone(),
                servers: crate::servers::Servers::load(
                    options.config_dir.as_deref(),
                    &cc.egui_ctx,
                    start_local_server(&options, &prefs),
                ),
                sign_in: None,
                start_source: None,
                workflow_windows: Default::default(),
                nav: Default::default(),
                project_tabs: Default::default(),
                palette: None,
                log_open: false,
                help: None,
                #[cfg(not(target_arch = "wasm32"))]
                pixel_dialog: None,
                #[cfg(not(target_arch = "wasm32"))]
                slide_qc: Default::default(),
                #[cfg(not(target_arch = "wasm32"))]
                trident: Default::default(),
                #[cfg(not(target_arch = "wasm32"))]
                xenium: None,
                #[cfg(not(target_arch = "wasm32"))]
                ask_xenium: false,
                #[cfg(not(target_arch = "wasm32"))]
                ask_visium_hd: false,
                #[cfg(not(target_arch = "wasm32"))]
                xenium_run: None,
                #[cfg(not(target_arch = "wasm32"))]
                catalog_run: None,
                #[cfg(not(target_arch = "wasm32"))]
                visium_hd_run: None,
                #[cfg(not(target_arch = "wasm32"))]
                transcripts: Default::default(),
                #[cfg(not(target_arch = "wasm32"))]
                clusters: crate::clusters::Clusters::open(
                    options.config_dir.as_deref().filter(|_| !options.bench),
                    &cc.egui_ctx,
                ),
                #[cfg(not(target_arch = "wasm32"))]
                figures: Default::default(),
                ann_baseline: None,
                ann_via: None,
                ann_poll: None,
                ann_poll_at: f64::NEG_INFINITY,
                ann_pushed: false,
                follow_agent: !options.agents_ask,
                agents_ask: options.agents_ask,
                attended: options.attended,
                asking: None,
                let_move: None,
                agent_went: 0,
                notes_poll: None,
                #[cfg(not(target_arch = "wasm32"))]
                here: None,
                #[cfg(not(target_arch = "wasm32"))]
                follows: None,
                notes_poll_at: f64::NEG_INFINITY,
                notes_pushed: false,
                unsent_notes: Default::default(),
                review: None,
                review_note: ReviewNote::default(),
                review_mode: None,
                case_view: None,
                side_width: 0.0,
                overview_screen: None,
                sheet_epoch: 0,
                sheet_values: Default::default(),
                for_agent: false,
                compare: compare::CompareState::default(),
                #[cfg(not(target_arch = "wasm32"))]
                alignments: alignments::Alignments::default(),
                #[cfg(not(target_arch = "wasm32"))]
                guides: guide::Guides::default(),
                detectors: Vec::new(),
                analysis: None,
                last_analysis: Value::Null,
                server_job: None,
                #[cfg(not(target_arch = "wasm32"))]
                local_run: None,
                server_detectors: None,
                #[cfg(not(target_arch = "wasm32"))]
                anatomy: Default::default(),
                #[cfg(not(target_arch = "wasm32"))]
                features: Default::default(),
                #[cfg(not(target_arch = "wasm32"))]
                methods: Default::default(),
                analysis_dialog: None,
                analysis_file: None,
                table: TableUi::default(),
                #[cfg(not(target_arch = "wasm32"))]
                download: None,
                last_download: Value::Null,
                #[cfg(not(target_arch = "wasm32"))]
                models_dialog: None,
                measure: None,
                embed: None,
                #[cfg(target_arch = "wasm32")]
                pending_detections: None,
                #[cfg(not(target_arch = "wasm32"))]
                cells_read: None,
                #[cfg(target_arch = "wasm32")]
                pending_genes: None,
                #[cfg(target_arch = "wasm32")]
                pending_measurements: None,
                #[cfg(target_arch = "wasm32")]
                pending_predictions: None,
                #[cfg(target_arch = "wasm32")]
                predictions_poll_at: 0.0,
                measure_dialog: None,
                gating_ui: Default::default(),
                explore_ui: Default::default(),
                spatial_ui: Default::default(),
                groups_ui: Default::default(),
                lens: crate::lens::Lens::new(cc.wgpu_render_state.as_ref().map(TileRenderer::new)),
                prefs,
                toasts: crate::toasts::Toasts::default(),
                #[cfg(not(target_arch = "wasm32"))]
                study: None,
                #[cfg(not(target_arch = "wasm32"))]
                catalog: crate::catalog::CatalogPanel::new(options.config_dir.as_deref()),
            },
            options: options.clone(),
            stats: FrameStats::default(),
            bench: Bench {
                dir: 1.0,
                ..Default::default()
            },
            auto: Automation::default(),
            idle_frames: 0,
            settled_sources: Vec::new(),
            pending: Vec::new(),
            deferred: None,
            headless: options.headless,
            quit: false,
            about: false,
            settings: false,
            #[cfg(target_os = "macos")]
            native_menu: None,
            #[cfg(target_os = "macos")]
            menu_actions: Vec::new(),
            page: None,
            #[cfg(not(target_arch = "wasm32"))]
            agent_tx: None,
            #[cfg(not(target_arch = "wasm32"))]
            relays: Default::default(),
            #[cfg(not(target_arch = "wasm32"))]
            agents: Default::default(),
        };
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(dir) = &app.options.config_dir {
            match crate::access::Access::open(dir, &app.state.user) {
                Ok(a) => app.state.access = a,
                Err(e) => app.state.access_log_failed(&e),
            }
            let (gate, why) = agents::Gate::load(dir);
            app.agents = gate;
            app.state.notice = why.map(Notice::error);
        }
        #[cfg(target_os = "macos")]
        if options.mac_native && !options.headless {
            crate::theme::use_system_look(&cc.egui_ctx);
            app.native_menu = Some(crate::macos::NativeMenu::install(
                &app.registry,
                &cc.egui_ctx,
                |id| toggled_layer(id).is_some() || crate::objects::tool_of(id).is_some(),
                menu_group,
            ));
            crate::macos::watch_opened_files(&cc.egui_ctx);
        }
        #[cfg(not(target_arch = "wasm32"))]
        for d in patina_analysis::detectors_in(&options.models) {
            app.registry.add_detector(d);
        }
        app.state.detectors = app.registry.detectors().to_vec();
        app.auto
            .queue
            .extend(options.script.iter().cloned().map(|c| (c, None)));
        if let (Some(path), false) = (&options.screenshot, options.bench) {
            app.auto
                .queue
                .push_back((Cmd::Screenshot(path.clone()), None));
            app.auto.queue.push_back((Cmd::Quit, None));
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(port) = options.automation_port {
            app.auto.rx = Some(spawn_automation_server(port, cc.egui_ctx.clone()));
        }
        #[cfg(not(target_arch = "wasm32"))]
        if options.mcp || options.mcp_http.is_some() || relay_wanted(&options) {
            // stdio and HTTP clients, and the viewer relay, share one
            // queue to the UI thread.
            let (tx, rx) = std::sync::mpsc::channel::<AutoJob>();
            if relay_wanted(&options) {
                app.agent_tx = Some(tx.clone());
            }
            let ctx = cc.egui_ctx.clone();
            let approvals = app.agents.approvals();
            let caller = move || {
                let (tx, ctx, approvals) = (tx.clone(), ctx.clone(), approvals.clone());
                move |cmd, token: &str| {
                    let from = match approvals
                        .as_ref()
                        .and_then(|a| patina_server::wait(a.approved(token)))
                    {
                        Some(id) => Approval::Here(id),
                        None => Approval::None,
                    };
                    let (rtx, rrx) = std::sync::mpsc::channel();
                    tx.send((cmd, Some(Reply::new(rtx, from))))
                        .map_err(|_| "the viewer has closed".to_owned())?;
                    ctx.request_repaint();
                    rrx.recv().map_err(|_| "the viewer has closed".to_owned())
                }
            };
            if options.mcp {
                let call = caller();
                let token = std::env::var(crate::mcp::AI_TOKEN).unwrap_or_default();
                crate::mcp::serve_stdio(app.registry_snapshot(), move |cmd| {
                    call(cmd, token.trim())
                });
            }
            if let Some(addr) = options.mcp_http {
                match start_mcp_http(
                    addr,
                    options.config_dir.as_deref(),
                    app.registry_snapshot(),
                    app.agents.approvals(),
                    caller(),
                ) {
                    Ok(()) => {}
                    Err(e) => {
                        log::error!("--mcp-http {addr}: {e}");
                        app.state.notice =
                            Some(Notice::error(format!("MCP over HTTP on {addr}: {e}")));
                    }
                }
            }
            app.auto.rx = Some(rx);
        }
        // --bench opens slides outside the library, so every run starts
        // from the default display settings and leaves no trace there.
        if let Some(dir) = options.config_dir.as_ref().filter(|_| !options.bench) {
            match crate::project::Library::open(dir, &app.state.actor()) {
                Ok((lib, imported)) => {
                    if imported.as_array().is_some_and(|a| !a.is_empty()) {
                        log::info!("library: imported {imported}");
                    }
                    app.state.library = Some(lib);
                    app.state.name_recent();
                }
                Err(e) => app.state.notice = Some(Notice::error(format!("Slide library: {e}"))),
            }
        }
        if let Some(p) = &options.project
            && let Err(e) = app.state.open_project(p, None)
        {
            app.state.notice = Some(Notice::error(e));
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(link) = (options.target.as_deref()).filter(|t| crate::links::is_link(t)) {
            app.open_link(link);
            return app;
        }
        if let Some(t) = &options.target {
            if t.ends_with(".patina") {
                if let Err(e) = app.state.open_project(t, None) {
                    app.state.notice = Some(Notice::error(e));
                }
            } else {
                app.state.open_target(t);
            }
        } else if options.demo_multiplex {
            app.state.open_demo_multiplex();
        } else if options.demo {
            app.state.open_demo();
        }
        app
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn pick_file(&mut self) {
        let exts: Vec<&str> = patina_slide::supported_extensions().to_vec();
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("Slides", &exts)
            .add_filter("All files", &["*"])
            .pick_file()
        {
            // A file picked inside an OME-Zarr folder (its zarr.json or
            // .zattrs, say) opens the whole folder.
            let path = enclosing_zarr(&path);
            self.state.open_target(&path.to_string_lossy());
        }
    }

    #[cfg(target_arch = "wasm32")]
    fn pick_file(&mut self) {
        self.state.notice = Some(Notice::error(
            "Opening local files is not available in the browser",
        ));
    }

    /// OME-Zarr images are folders, which a file dialog will not pick.
    #[cfg(not(target_arch = "wasm32"))]
    fn pick_folder(&mut self) {
        if let Some(path) = rfd::FileDialog::new()
            .set_title("Open OME-Zarr or DICOM folder")
            .pick_folder()
        {
            let path = enclosing_zarr(&path);
            self.state.open_target(&path.to_string_lossy());
        }
    }

    #[cfg(target_arch = "wasm32")]
    fn pick_folder(&mut self) {
        self.pick_file();
    }

    /// Run commands whose shortcut was pressed, unless a text field has focus
    /// now or had it when the frame began (`typing`).
    fn shortcuts(&mut self, ctx: &egui::Context, typing: bool) {
        if typing || ctx.egui_wants_keyboard_input() {
            return;
        }
        // egui matches a shortcut without Shift or Alt even when they are
        // held, so bare 3 would take Alt+3. Try ones with more modifiers
        // first so each key combination goes to its most specific command.
        let mut all: Vec<_> = self
            .registry
            .commands()
            .iter()
            .flat_map(|c| c.shortcuts.iter().map(move |sc| (c.id, sc)))
            .collect();
        let held = |m: egui::Modifiers| {
            [m.alt, m.ctrl, m.shift, m.mac_cmd, m.command]
                .iter()
                .filter(|b| **b)
                .count()
        };
        all.sort_by_key(|(_, sc)| std::cmp::Reverse(held(sc.modifiers)));
        // Keys do nothing to a slide that a series covers (or when only a
        // series is open), except those the series takes for itself.
        let series_only = self.state.series_only();
        let mut fire = Vec::new();
        for (id, sc) in all {
            if ctx.input_mut(|i| i.consume_shortcut(sc)) {
                fire.push(id);
            }
        }
        for id in fire {
            if series_only && self.registry.get(id).is_some_and(|c| c.needs_slide) {
                if let Some(zoom) = series_zoom_args(id) {
                    self.invoke_ui("series.zoom", &zoom);
                    continue;
                }
                if self.state.slide_covered() {
                    continue;
                }
            }
            // Delete is for what you see: shapes on the slide, or the slides
            // picked in the project's list. Elsewhere there is neither.
            if id == "edit.delete" {
                match self.state.current_place() {
                    crate::nav::Place::Viewer => {}
                    crate::nav::Place::Projects => {
                        if let Some(p) = &mut self.state.project {
                            p.ask_to_remove_selected();
                        }
                        continue;
                    }
                    _ => continue,
                }
            }
            self.invoke_ui(id, &Value::Object(Default::default()));
        }
    }

    /// Run a registry command, recording who ran it in the action log
    /// (unless it only reads state).
    pub fn invoke(&mut self, id: &str, args: &Value, source: Source) -> CommandResult {
        let Some(c) = self.registry.get(id) else {
            return Err(format!("no command {id}"));
        };
        if self.state.slide.is_none()
            && self.state.series_open()
            && let Some(zoom) = series_zoom_args(id)
        {
            return self.invoke("series.zoom", &zoom, source);
        }
        // A panel the person opens fetches them in the background instead
        // (poll_measurements), so the page does not stall; the page reads
        // again when they come.
        if reads_measurements(id)
            && !(source == Source::User && (id.ends_with(".panel") || page_reads_again(id)))
            && !(id == "detections.color-by" && self.state.is_gene(args))
        {
            self.state.ensure_measurements();
        }
        self.state.actor = source;
        if let Some(p) = &self.state.project {
            p.set_actor(&self.state.actor());
        }
        // Which slide and annotation state this command found, to tell an
        // edit from opening a slide.
        let seen = |st: &State| {
            st.slide.as_ref().map(|s| {
                (
                    Arc::as_ptr(&s.source) as *const () as usize,
                    s.annotations.generation(),
                )
            })
        };
        let before = seen(&self.state);
        if source == Source::Agent
            && !crate::notes::runs_while_held(id)
            && let Some((_, why)) = crate::notes::held(&self.state)
        {
            self.state.actor = Source::User;
            return Err(why);
        }
        // With Follow off, the person's slide, view and place stay.
        let staying;
        let args = if source == Source::Agent && !self.state.agent_moves() {
            use crate::notes::Moves;
            match crate::notes::moves(id, args, self.state.project.is_some()) {
                Moves::Nothing => args,
                Moves::With(extra) => {
                    let mut without = args.clone();
                    if let Some(a) = without.as_object_mut() {
                        a.insert(extra.to_owned(), false.into());
                    }
                    staying = without;
                    &staying
                }
                Moves::Screen => {
                    // Show where the agent looks instead.
                    crate::notes::agent_looked(&mut self.state, id, args);
                    self.state.actor = Source::User;
                    return Ok(crate::notes::not_moved(id));
                }
            }
        } else {
            args
        };
        // How a slide looks, in the pane named, else the one the person last
        // pressed.
        if c.on_pane {
            match self.state.display_target(args, source == Source::User) {
                Ok(w) => self.state.compare.target = Some(w),
                Err(e) => {
                    self.state.actor = Source::User;
                    return Err(e);
                }
            }
        }
        let told = (source == Source::Agent && self.state.attended && !c.read_only)
            .then(|| self.state.before_agent());
        let cells = (!c.read_only && changes_cells(id))
            .then(|| self.state.cell_marks())
            .flatten();
        // Every cell has its distances: the cells as they were come back.
        let swapped = crate::spatial::KEEPS
            .contains(&id)
            .then(|| self.state.detections().cloned())
            .flatten();
        let finding = (id == "notes.review")
            .then(|| self.state.finding_now(args["id"].as_str()?))
            .flatten();
        let counted = (source == Source::User)
            .then(|| {
                let picked = self.state.picked_point();
                crate::objects::change_to_points(self.state.annotations()?, picked, id, args)
            })
            .flatten()
            .map(|said| (said, self.state.undo_step()));
        let result = c.call(&mut self.state, args);
        self.state.compare.target = None;
        if let Some((said, step)) = counted
            && result.is_ok()
            && self.state.undo_step() != step
        {
            self.state.say_did(said);
        }
        if let Some(before) = finding {
            self.state.remember_finding(before);
        }
        if let Some(before) = cells {
            self.state.remember_cells(c.label, args, before);
            // An agent's message has Undo, and says it itself.
            if let Ok(answer) = &result
                && source != Source::Agent
            {
                self.state.say_classes_replaced(answer);
            }
        }
        if let Some(before) = swapped
            && let Some(d) = self.state.detections()
            && d.generation() != before.generation()
        {
            self.state.remember_swapped(c.label.to_owned(), before);
        }
        if source == Source::Agent && result.is_ok() {
            crate::notes::agent_looked(&mut self.state, id, args);
        }
        if let (Some(before), Ok(v)) = (told, &result) {
            self.state.tell_agent_did(c, args, before, v);
        }
        self.state.actor = Source::User;
        if source != Source::User
            && let (Some((a, g0)), Some((b, g1))) = (before, seen(&self.state))
            && a == b
            && g0 != g1
        {
            self.state.ann_via = Some(source.name());
        }
        if !c.read_only {
            let time = actions::now_rfc3339();
            self.state.log.push(source, id, args, &result, time);
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let (read_only, at) = (c.read_only, self.state.command_at());
            if let Some(a) = &mut self.state.access {
                a.ran(source, id, read_only, at, result.is_ok());
            }
        }
        result
    }

    #[cfg(not(target_arch = "wasm32"))]
    /// Draw the Data catalog screen in place of the viewer.
    fn catalog_screen(&mut self, ui: &mut egui::Ui) {
        let config = self.state.config_dir.clone();
        let targets = crate::catalog::Targets {
            project: self
                .state
                .project
                .as_ref()
                .filter(|s| !s.library_view)
                .map(|s| crate::catalog::OpenProjectChoice {
                    id: s.id.clone(),
                    name: s.info.name.clone(),
                    source: s.source.clone(),
                    server: s.server_url.clone(),
                    own_accounts: s.server.as_ref().is_some_and(|st| st.own_accounts()),
                }),
            servers: self
                .state
                .servers
                .entries
                .iter()
                .filter(|e| e.store.is_some())
                .map(|e| crate::catalog::ServerChoice {
                    url: e.url.clone(),
                    name: e.label(),
                    own_accounts: e.store.as_ref().is_some_and(|s| s.own_accounts()),
                })
                .collect(),
        };
        crate::catalog::screen(ui, &mut self.state.catalog, config.as_deref(), &targets);
    }

    /// Run a command for the person at the keyboard; errors go to the
    /// status line.
    /// Add the slides the Data catalog picked: to the slide library, to the
    /// open project (in the background when it is on a server), or to a
    /// project on a signed-in server. The outcome shows in the window.
    #[cfg(not(target_arch = "wasm32"))]
    fn catalog_add(&mut self, req: crate::catalog::AddRequest) {
        use crate::catalog::{AddTarget, OpenProject};
        // What an earlier add wrote to is not what this one's outcome is about.
        self.state.catalog.browse.opened_project = None;
        let to_library = matches!(req.target, AddTarget::Library);
        let server = match &req.target {
            AddTarget::Library => None,
            AddTarget::OpenProject {
                id,
                server: Some(url),
            } => {
                let open = self.state.project.as_ref().filter(|s| {
                    !s.library_view && s.id == *id && s.server_url.as_deref() == Some(url.as_str())
                });
                match open.and_then(|s| s.server.clone().map(|st| (st, s.info.name.clone()))) {
                    Some(pair) => Some(pair),
                    None => {
                        self.state.catalog.browse.message = Some(Err(
                            "that project is no longer open; choose where to add the slides again"
                                .to_owned(),
                        ));
                        return;
                    }
                }
            }
            AddTarget::OpenProject { id, server: None } => {
                let open = self
                    .state
                    .project
                    .as_ref()
                    .is_some_and(|s| !s.library_view && s.id == *id && s.server_url.is_none());
                if !open {
                    self.state.catalog.browse.message = Some(Err(
                        "that project is no longer open; choose where to add the slides again"
                            .to_owned(),
                    ));
                    return;
                }
                None
            }
            AddTarget::Server(url) => match self.state.servers.store(url) {
                Ok(st) => Some((st, req.project.clone())),
                Err(e) => {
                    self.state.catalog.browse.message = Some(Err(e));
                    return;
                }
            },
        };
        if let Some((store, project)) = server {
            if project.trim().is_empty() {
                self.state.catalog.browse.message =
                    Some(Err("type a project name first".to_owned()));
                return;
            }
            let Some((entry, lock, rows)) = self.state.catalog.request_rows(&req) else {
                self.state.catalog.browse.message =
                    Some(Err(format!("{} is not listed yet", req.id)));
                return;
            };
            if let Some(why) = entry.server_refusal(store.own_accounts()) {
                self.state.catalog.browse.message = Some(Err(why));
                return;
            }
            let layers = entry
                .layers
                .iter()
                .filter(|l| req.layers.contains(&l.id))
                .cloned()
                .collect();
            let files = crate::catalog::files_dir(self.state.config_dir.as_deref(), &entry.id);
            self.state.catalog.start_server_add(
                store,
                entry,
                lock,
                rows,
                project,
                (layers, files),
                req.phi_check,
            );
            return;
        }
        let args = serde_json::json!({
            "id": req.id,
            "slides": req.keys,
            "layers": req.layers,
            "phi_check": req.phi_check,
            "library": to_library,
        });
        let n = req.keys.len();
        let whence = if self
            .state
            .catalog
            .request_rows(&req)
            .is_none_or(|(e, _, _)| patina_catalog::search::loads(&e) == "streams")
        {
            "They stream from the source; nothing was copied."
        } else {
            "They open from your local copy, so keep it."
        };
        let out = self.invoke("catalog.add-to-project", &args, Source::User);
        let open_of = |v: &Value| -> Option<OpenProject> {
            let pid = v["project"]["id"].as_str()?;
            let name = v["project"]["name"].as_str()?;
            if pid.is_empty() || name.is_empty() {
                return None;
            }
            Some(OpenProject {
                server: None,
                id: pid.to_owned(),
                name: name.to_owned(),
            })
        };
        let fallback_where = if to_library {
            "the slide library".to_owned()
        } else {
            self.state
                .project
                .as_ref()
                .filter(|s| !s.library_view)
                .map_or("the slide library".to_owned(), |s| s.info.name.clone())
        };
        let said = |v: &Value| {
            let added = v["added"].as_u64().unwrap_or(n as u64);
            let existing = v["existing"].as_u64().unwrap_or(0);
            let place = match (
                v["project"]["name"].as_str().filter(|s| !s.is_empty()),
                v["project"]["library"].as_bool().unwrap_or(to_library),
            ) {
                (Some(name), true) => format!("{name} (in your slide library)"),
                (Some(name), false) => name.to_owned(),
                (None, _) => fallback_where.clone(),
            };
            crate::catalog::added_words(added, existing, &place)
        };
        let opened = out.as_ref().ok().and_then(open_of);
        // The layers' files are on their way: the bar shows the job, and its
        // outcome will say this first.
        if let (Ok(v), Some(job)) = (&out, &mut self.state.catalog.browse.job)
            && v["layers"]["background"] == true
        {
            job.before = format!("{}. ", said(v));
            job.opened = opened;
            return;
        }
        self.state.catalog.browse.opened_project = opened;
        self.state.catalog.browse.message = Some(out.map(|v| {
            let layers = v["layers"]
                .as_array()
                .map(|a| crate::catalog::layer_message(a))
                .unwrap_or_default();
            format!("{}{layers}. {whence}", said(&v))
        }));
    }

    fn invoke_ui(&mut self, id: &str, args: &Value) {
        if let Err(e) = self.invoke(id, args, Source::User) {
            self.state.notice = Some(Notice::error(e));
        }
    }

    fn menu_bar(&mut self, ui: &mut egui::Ui) {
        egui::Panel::top("menu").show(ui, |ui| {
            egui::MenuBar::new().ui(ui, |ui| {
                for menu in Menu::ALL {
                    ui.menu_button(menu.title(), |ui| {
                        in_window(ui, |ui| {
                            let mut run = None;
                            let mut run_args: Option<(&'static str, Value)> = None;
                            let mut last_group = None;
                            for c in self.registry.in_menu(menu) {
                                // A divider between groups of related commands.
                                let group = menu_group(c.id);
                                if last_group.is_some_and(|g| g != group) {
                                    ui.separator();
                                }
                                last_group = Some(group);
                                // Toggles get a tick column, as in native menus,
                                // instead of a highlighted row.
                                let on = self.command_on(c.id);
                                let undo = undo_item(&self.state, c.id, c.label);
                                let text = match on {
                                    Some(on) => crate::icons::ticked(ui, on, c.label),
                                    None => match &undo {
                                        Some(Ok(named)) => named.clone().into(),
                                        _ => c.label.into(),
                                    },
                                };
                                let mut b = egui::Button::new(text);
                                if let Some(sc) = c.shortcuts.first() {
                                    b = b.shortcut_text(ui.ctx().format_shortcut(sc));
                                }
                                let why = self
                                    .state
                                    .command_disabled_reason(c)
                                    .or_else(|| undo.and_then(Result::err));
                                let r = ui.add_enabled(why.is_none(), b);
                                // What the command does, from its description:
                                // the same words agents read.
                                let r = match &why {
                                    Some(w) => r.on_disabled_hover_text(w),
                                    None if !c.description.is_empty() => {
                                        r.on_hover_text(first_sentence(c.description))
                                    }
                                    None => r,
                                };
                                if r.clicked() {
                                    run = Some(c.id);
                                    ui.close();
                                }
                                if c.id == "file.open" {
                                    let recent = self.state.recent_menu();
                                    ui.menu_button("Open Recent", |ui| {
                                        if recent.is_empty() {
                                            ui.add_enabled(
                                                false,
                                                egui::Button::new("No recent items"),
                                            );
                                        }
                                        for it in recent {
                                            if ui.button(&it.label).clicked() {
                                                run_args = Some((it.command, it.args));
                                                ui.close();
                                            }
                                        }
                                    });
                                }
                            }
                            if menu == Menu::File && !self.headless {
                                ui.separator();
                                if ui.button("Settings…").clicked() {
                                    self.settings = true;
                                    ui.close();
                                }
                                // A browser tab is closed by the browser, not
                                // the page.
                                #[cfg(not(target_arch = "wasm32"))]
                                {
                                    let quit = egui::KeyboardShortcut::new(
                                        egui::Modifiers::COMMAND,
                                        egui::Key::Q,
                                    );
                                    if ui
                                        .add(
                                            egui::Button::new("Quit Patina")
                                                .shortcut_text(ui.ctx().format_shortcut(&quit)),
                                        )
                                        .clicked()
                                    {
                                        ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                                    }
                                }
                            }
                            if let Some(id) = run {
                                self.invoke_ui(id, &Value::Object(Default::default()));
                            }
                            if let Some((id, args)) = run_args {
                                self.invoke_ui(id, &args);
                            }
                        });
                    });
                }
                ui.menu_button("Help", |ui| {
                    let why = crate::in_page::why_not_here("guide.open");
                    if ui
                        .add_enabled(why.is_none(), egui::Button::new("Guided demos…"))
                        .on_disabled_hover_text(why.unwrap_or_default())
                        .clicked()
                    {
                        self.invoke_ui("guide.open", &serde_json::json!({}));
                        ui.close();
                    }
                    if ui.button("About Patina").clicked() {
                        self.about = true;
                        ui.close();
                    }
                });
                ui.separator();
                self.place_and_search(ui);
            });
        });
    }

    /// Run the choices made in the native menu bar, open files sent from
    /// Finder, and bring the menu items' enabled and ticked states up to
    /// date.
    #[cfg(target_os = "macos")]
    fn native_menu_frame(&mut self, ctx: &egui::Context) {
        use crate::macos::MenuAction;
        if self.native_menu.is_none() {
            return;
        }
        let opened: Vec<String> = crate::macos::take_opened_files()
            .into_iter()
            .map(|p| enclosing_zarr(&p).to_string_lossy().into_owned())
            .collect();
        self.open_paths(opened);
        for a in std::mem::take(&mut self.menu_actions) {
            match a {
                MenuAction::Command(id) => {
                    if let Some(id) = self.registry.get(&id).map(|c| c.id) {
                        self.invoke_ui(id, &Value::Object(Default::default()));
                    }
                }
                MenuAction::About => self.about = true,
                MenuAction::Settings => self.settings = true,
                MenuAction::Help => {
                    if let Err(e) = webbrowser::open(HELP_URL) {
                        self.state.notice =
                            Some(Notice::error(format!("Could not open the help pages: {e}")));
                    }
                }
                MenuAction::Run(id, args) => {
                    if let Some(id) = self.registry.get(&id).map(|c| c.id) {
                        self.invoke_ui(id, &args);
                    }
                }
                MenuAction::Quit | MenuAction::CloseWindow => {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close)
                }
            }
        }
        let recent = self.state.recent_menu();
        if let Some(m) = &mut self.native_menu {
            m.set_recent(recent);
        }
        let (registry, state) = (&self.registry, &self.state);
        if let Some(m) = &mut self.native_menu {
            m.sync(|id| {
                let Some(c) = registry.get(id) else {
                    return (false, false);
                };
                let on = toggled_layer(id)
                    .map(|layer| state.layer_visible(layer))
                    .or_else(|| crate::objects::tool_of(id).map(|t| state.tool == t))
                    .unwrap_or(false);
                (state.command_disabled_reason(c).is_none(), on)
            });
            m.rename("edit.undo", "Undo", state.label_of_undo());
            m.rename("edit.redo", "Redo", state.label_of_redo());
        }
    }

    /// Back, forward and the breadcrumb, and the search at the right, which
    /// always keeps its place: the breadcrumb shortens first.
    fn place_and_search(&mut self, ui: &mut egui::Ui) {
        // What lies beside them takes the room it took last frame.
        let id = egui::Id::unique("beside-breadcrumb");
        let beside: f32 = ui.data(|d| d.get_temp(id)).unwrap_or(0.0);
        let room = ui.available_width() - beside - crate::nav::FIND_ROOM;
        let crumbs = self.state.crumbs();
        crate::nav::breadcrumb(
            ui,
            &crumbs,
            room,
            self.state.nav.can_go_back(),
            self.state.nav.can_go_forward(),
            &mut self.pending,
        );
        let before = ui.min_rect().right();
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(project) = self.state.can_add_open_to() {
            crate::nav::add_to_project(ui, project, &mut self.pending);
        }
        let mut now_beside = ui.min_rect().right() - before;
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let compact = ui.available_width() < 190.0;
            crate::nav::find_anything(ui, compact, &mut self.pending);
            let find = ui.min_rect().left();
            self.agent_badge(ui);
            now_beside += find - ui.min_rect().left();
        });
        if (now_beside - beside).abs() > 0.5 {
            ui.data_mut(|d| d.insert_temp(id, now_beside));
            ui.ctx().request_repaint();
        }
    }

    /// The Mac layout's title bar, in place of the menu bar and toolbar:
    /// one 52 pt band, as in Finder or Preview, under the window's
    /// transparent native title bar. The traffic lights sit at its left,
    /// then back, forward and the breadcrumb; the search is at the right. Dragging its background moves the window
    /// and a double-click zooms it, as on a native title bar.
    fn title_bar(&mut self, ui: &mut egui::Ui, frame: &eframe::Frame) {
        /// Unified toolbar height (Finder, Mail, Preview).
        const HEIGHT: f32 = 52.0;
        /// The close button's distance from the window's left edge.
        const LIGHTS_LEFT: f32 = 20.0;
        /// Room kept for the three buttons.
        const LIGHTS_ROOM: f32 = 78.0;
        let ctx = ui.ctx().clone();
        let fullscreen = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
        frame.set_traffic_lights_position(&ctx, egui::Rangef::new(0.0, HEIGHT), LIGHTS_LEFT);
        let panel_frame = egui::Frame::new()
            .fill(ui.visuals().panel_fill)
            .inner_margin(egui::Margin::symmetric(10, 0));
        egui::Panel::top("titlebar")
            .exact_size(HEIGHT)
            .resizable(false)
            .frame(panel_frame)
            .show(ui, |ui| {
                // The background first, so the controls on it win clicks.
                let bg = ui.interact(
                    ui.max_rect(),
                    ui.scope_id().with("titlebar-background"),
                    egui::Sense::click_and_drag(),
                );
                if bg.double_clicked() {
                    let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
                } else if bg.drag_started_by(egui::PointerButton::Primary) {
                    ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
                }
                ui.horizontal_centered(|ui| {
                    if !fullscreen {
                        ui.add_space(LIGHTS_ROOM - 10.0);
                    }
                    self.place_and_search(ui);
                });
            });
    }

    /// ⌘K: find a command and run it.
    fn palette(&mut self, ctx: &egui::Context) {
        let Some(mut p) = self.state.palette.take() else {
            return;
        };
        let st = &self.state;
        let (run, close) =
            crate::palette::window(ctx, &mut p, &self.registry, &|c| st.why_not_found(c));
        if !close {
            self.state.palette = Some(p);
        }
        if let Some(id) = run {
            self.run_found(id);
        }
    }

    /// Run a command picked in Find anything. The search closes whatever
    /// happens, so where nothing else on screen tells, a message does (#1005).
    /// Returns whether there is a message.
    pub fn run_found(&mut self, id: &'static str) -> bool {
        let seen = |app: &Self| {
            let st = &app.state;
            let mut s = st.state_json();
            if let Some(s) = s.as_object_mut() {
                s.remove("cursor");
                s.remove("tiles_read");
            }
            let open = (st.log_open, st.help, st.place());
            (s, open)
        };
        let (before, was_on) = (seen(self), self.command_on(id));
        let step = self.state.undo_step();
        self.state.notice = None;
        self.invoke_ui(id, &Value::Object(Default::default()));
        if self.state.notice.is_some() {
            return true;
        }
        let label = self.registry.get(id).map_or(id, |c| c.label);
        // What it changed may be on another tab: name it, with Undo beside.
        if id.starts_with("project.")
            && self.state.undo_step() != step
            && let Some(did) = self.state.label_of_undo()
        {
            self.state.say_did(format!("Done: {did}"));
            return true;
        }
        // "…" opens a window, or asks for a file.
        if label.ends_with('…') || seen(self) != before {
            return false;
        }
        self.state.notice = Some(Notice::news(match self.command_on(id) {
            Some(on) if was_on != Some(on) => {
                format!("“{label}” is now {}.", if on { "on" } else { "off" })
            }
            _ if STATE_TELLS.contains(&id) => format!("{label}: there was nothing to do."),
            _ => format!(
                "Ran “{label}”. If nothing looks different, it had nothing to change or is still working."
            ),
        }));
        true
    }

    /// Settings (⌘, on the Mac): the viewer preferences kept between
    /// sessions.
    fn settings_dialog(&mut self, ctx: &egui::Context) {
        if !self.settings {
            return;
        }
        let mut open = !crate::dialog::escape(ctx);
        let prefs = &mut self.state.prefs;
        let mut overview = prefs.overview_visible();
        let mut corner = prefs.overview_corner();
        crate::dialog::window("Settings", ctx)
            .resizable(false)
            .open(&mut open)
            .show(ctx, |ui| {
                ui.strong("Overview");
                ui.checkbox(&mut overview, "Show the overview of the whole slide");
                ui.add_enabled_ui(overview, |ui| {
                    egui::ComboBox::from_label("Corner")
                        .selected_text(corner.label())
                        .show_ui(ui, |ui| {
                            for c in crate::prefs::Corner::ALL {
                                ui.selectable_value(&mut corner, c, c.label());
                            }
                        });
                });
                #[cfg(not(target_arch = "wasm32"))]
                local_server_settings(
                    ui,
                    prefs,
                    &self.state.servers,
                    self.state.config_dir.as_deref(),
                );
                #[cfg(not(target_arch = "wasm32"))]
                if self.agent_tx.is_some() {
                    relay_settings(ui, prefs, &self.state.servers, &self.relays);
                }
                #[cfg(target_arch = "wasm32")]
                tab_relay_settings(ui);
            });
        if overview != prefs.overview_visible() {
            self.pending
                .push(("view.overview", Value::Object(Default::default())));
        }
        if corner != prefs.overview_corner() {
            prefs.set_overview_corner(corner);
        }
        self.settings = open;
    }

    /// Review mode's case bar across the top, and its summary when it is
    /// asked for or nothing is left ([`crate::review_mode`]).
    fn case_bar(&mut self, ui: &mut egui::Ui) {
        let st = &self.state;
        let Some(m) = &st.review_mode else { return };
        let open = st
            .project
            .as_ref()
            .and_then(|p| Some((p.id.clone(), p.open.as_ref()?.slide.clone())));
        let auto = st.prefs.review_auto_advance();
        let notes = st
            .slide
            .as_ref()
            .map(|s| crate::review_mode::AgentNotes::of(&s.notes.set))
            .unwrap_or_default();
        egui::Panel::top("case-bar")
            .frame(
                egui::Frame::side_top_panel(ui.style())
                    .inner_margin(egui::Margin::symmetric(10, 4)),
            )
            .show(ui, |ui| {
                crate::review_mode::bar(
                    ui,
                    m,
                    open.as_ref().map(|(p, s)| (p.as_str(), s.as_str())),
                    auto,
                    st.case_view.is_some(),
                    &notes,
                    &mut self.pending,
                );
            });
        crate::review_mode::summary_window(ui.ctx(), m, &mut self.pending);
    }

    /// The open case's slides side by side, in place of the slide.
    fn case_view(&mut self, ui: &mut egui::Ui) {
        let st = &mut self.state;
        let (Some(v), Some(m), Some(p)) = (&mut st.case_view, &mut st.review_mode, &mut st.project)
        else {
            return;
        };
        let loading = v.poll(ui.ctx(), p);
        let mut shown = Vec::new();
        if let Some(e) = m.entry(&v.project, &v.case) {
            egui::CentralPanel::default().show(ui, |ui| {
                shown = crate::case_view::show(ui, v, e, p, &mut self.pending);
            });
        }
        let project = &v.project;
        m.seen
            .extend(shown.into_iter().map(|s| (project.clone(), s)));
        if loading {
            self.idle_frames = 0;
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(50));
        } else {
            self.idle_frames = self.idle_frames.saturating_add(1);
        }
    }

    fn adjust_section(&mut self, ui: &mut egui::Ui) {
        self.channel_section(ui);
        // Brightfield: the slide's colour histogram, from the overview,
        // as QuPath shows above its sliders.
        let target = self.state.target();
        if let Some(h) = self
            .state
            .on_canvas(target)
            .and_then(|s| s.rgb_hist.as_ref())
        {
            draw_rgb_histogram(ui, h);
        }
        let mut a = self.state.display_adjust();
        egui::Grid::new("adjust").num_columns(2).show(ui, |ui| {
            // Name each slider after its row label, for screen readers.
            let l = ui.label("Brightness");
            ui.add(egui::Slider::new(
                &mut a.brightness,
                DisplayAdjust::BRIGHTNESS_RANGE,
            ))
            .labelled_by(l.id);
            ui.end_row();
            let l = ui.label("Contrast");
            ui.add(egui::Slider::new(
                &mut a.contrast,
                DisplayAdjust::CONTRAST_RANGE,
            ))
            .labelled_by(l.id);
            ui.end_row();
            let l = ui.label("Gamma");
            ui.add(egui::Slider::new(&mut a.gamma, DisplayAdjust::GAMMA_RANGE).logarithmic(true))
                .labelled_by(l.id);
            ui.end_row();
        });
        // QuPath flags a gamma other than 1: it bends every intensity, so
        // an image can look stained when it is not.
        if (a.gamma - 1.0).abs() > 1e-3 {
            ui.horizontal_wrapped(|ui| {
                ui.label(crate::icons::icon(crate::icons::WARNING).color(ui.visuals().warn_fg_color));
                ui.weak("Gamma is not 1, so mid-tones look lighter or darker than they are. Measurements use the raw pixels.");
            });
        }
        if ui
            .add_enabled(!a.is_identity(), egui::Button::new("Reset"))
            .clicked()
        {
            a = DisplayAdjust::IDENTITY;
        }
        self.state.set_display_adjust(a);
    }

    /// Per-channel rows for multichannel slides; nothing for RGB. Like
    /// [`Self::adjust_section`], for the slide the card's section is about
    /// ([`State::target`]).
    fn channel_section(&mut self, ui: &mut egui::Ui) {
        let st = &mut self.state;
        let main = st.target() == compare::OnCanvas::Pane(0);
        let mut filter = std::mem::take(st.target_filter());
        let Some(s) = st.on_canvas(st.target()) else {
            return;
        };
        let Channels::Multi {
            pixel_type,
            channels,
        } = &s.info().channels
        else {
            return;
        };
        let infos = channels.clone();
        let mut displays = s.displays.clone();
        let stats = s.stats.clone();
        let mut selected = if main { st.selected_channel } else { 0 };
        let names: Vec<String> = infos.iter().map(|c| c.name.clone()).collect();
        let views: Vec<patina_core::ChannelView> =
            s.views.iter().filter(|v| v.fits(&names)).cloned().collect();
        let shown_view = crate::channel_views::current(&views, &names, &displays);
        let mut view_pick = None;
        // Offered for the main slide, which the command is about.
        let clean = s.clean_names.as_ref().filter(|_| main).map(|c| c.0);
        let may_change = st
            .project
            .as_ref()
            .is_some_and(|p| p.access.allows(patina_core::Action::Organise));
        let mut names_window = None;
        let mut discard_names = false;
        // An offer stands above the channels; once taken, a quiet line below.
        let mut clean_line = |ui: &mut egui::Ui, text: &str, button: &str| {
            ui.horizontal_wrapped(|ui| {
                ui.weak(text);
                if ui
                    .small_button(button)
                    .on_hover_text("Published and clean names side by side")
                    .clicked()
                {
                    names_window = Some(("preview", false, String::new()));
                }
            });
            ui.add_space(4.0);
        };
        match clean {
            Some(crate::clean_names::State::Offered) if may_change => {
                clean_line(ui, "Cleaner names are available.", "Review…");
            }
            Some(crate::clean_names::State::Update) if may_change => {
                clean_line(ui, "Newer names are available.", "Review…");
            }
            Some(crate::clean_names::State::Draft) if may_change => {
                clean_line(ui, "A draft of cleaner names is ready.", "Review…");
            }
            Some(crate::clean_names::State::Panel) if may_change => {
                clean_line(ui, "A saved panel fits these channels.", "Review…");
            }
            _ => {}
        }
        let preset = crate::channels_ui::show(
            ui,
            crate::channels_ui::Panel {
                infos: &infos,
                pixel_type: *pixel_type,
                stats: stats.as_deref(),
                stats_loading: s.stats_job.is_some(),
                displays: &mut displays,
                selected: &mut selected,
                filter: &mut filter,
                views: &views,
                shown_view: shown_view.as_deref(),
                view_pick: &mut view_pick,
            },
        );
        if clean == Some(crate::clean_names::State::On) {
            clean_line(ui, "Clean names, with sources.", "Details");
        }
        if main && let Some(p) = &st.names_window {
            match crate::clean_names::window(ui.ctx(), p, may_change) {
                Some(crate::clean_names::Pick::Close) => st.names_window = None,
                Some(crate::clean_names::Pick::Discard) => {
                    st.names_window = None;
                    discard_names = true;
                }
                Some(crate::clean_names::Pick::Run(a, all, name)) => {
                    st.names_window = None;
                    names_window = Some((a, all, name));
                }
                None => {}
            }
        }
        if main {
            st.selected_channel = selected;
        }
        *st.target_filter() = filter;
        if let Err(e) = st.set_channel_displays(displays) {
            st.notice = Some(Notice::error(e));
        }
        // A view button runs the same command agents use.
        if let Some(name) = view_pick
            && let Err(e) = self.registry.call(
                "channels.view",
                &mut self.state,
                &serde_json::json!({"name": name}),
            )
        {
            self.state.notice = Some(Notice::error(e));
        }
        if discard_names
            && let Err(e) = self
                .registry
                .call("mapping.discard", &mut self.state, &Value::Null)
        {
            self.state.notice = Some(Notice::error(e));
        }
        if let Some((action, all, name)) = names_window {
            let args = serde_json::json!({
                "action": action, "slides": if all { "project" } else { "open" }, "panel": name
            });
            match self
                .registry
                .call("channels.clean-names", &mut self.state, &args)
            {
                Ok(p) if action == "preview" => self.state.names_window = Some(p),
                Ok(_) => {}
                Err(e) => self.state.notice = Some(Notice::error(e)),
            }
        }
        // The buttons run the same commands agents and menus use.
        if let Some(p) = preset {
            let id = match p {
                RangePreset::Auto => "image.auto-range",
                RangePreset::MinMax => "image.min-max-range",
                RangePreset::Full => "image.full-range",
            };
            self.registry.run(id, &mut self.state);
        }
        ui.separator();
    }

    /// The review panel. While a queue runs: progress and the queue's
    /// controls. On a slide the PHI check has seen: the decision sheet,
    /// one question per finding, the outcome and the sign-off. On other
    /// queue slides: the four slide-level decisions. Every button runs a
    /// `review.*` command.
    #[cfg(not(target_arch = "wasm32"))]
    fn review_section(&mut self, ui: &mut egui::Ui) {
        use crate::review::{self, Decision, DecisionKeys};
        let Some(p) = self.state.project.as_ref() else {
            return;
        };
        let open = p.open.as_ref().map(|o| o.slide.clone());
        let r = self.state.review.clone();
        let current: Option<patina_core::Slide> = open
            .as_deref()
            .and_then(|o| p.slides.iter().find(|s| s.id == o))
            .cloned();
        if self.state.review_note.slide != open {
            self.state.review_note = ReviewNote {
                slide: open.clone(),
                text: current
                    .as_ref()
                    .and_then(|s| review::pair(s, review::KEY_NOTE))
                    .unwrap_or_default()
                    .to_owned(),
            };
        }
        let mut run: Option<(&'static str, Value)> = None;
        let mut in_queue = false;
        let mut now = None;

        if let Some(r) = &r {
            let q = review::queue(&p.slides, &r.tag);
            let sum = review::summary(&q, open.as_deref(), r);
            let total = q.len();
            in_queue = open.as_deref().is_some_and(|o| q.iter().any(|s| s.id == o));
            drop(q);
            let decided = sum["decided"].as_u64().unwrap_or(0);
            now = current.as_ref().and_then(review::decision);
            ui.heading("Review");
            ui.add(
                egui::ProgressBar::new(if total == 0 {
                    0.0
                } else {
                    decided as f32 / total as f32
                })
                .text(format!("{decided} of {total} slides done")),
            );
            match sum["position"].as_u64() {
                Some(i) => {
                    let name = match (&current, r.blind) {
                        (Some(s), false) => format!(": {}", s.name),
                        _ => String::new(),
                    };
                    ui.label(format!("Slide {i} of {total}{name}"));
                }
                None => {
                    ui.weak(format!("The open slide is not tagged {}", r.tag));
                }
            }
            ui.horizontal(|ui| {
                if ui.button("Previous").clicked() {
                    run = Some(("review.previous", serde_json::json!({})));
                }
                if ui.button("Next").clicked() {
                    run = Some(("review.next", serde_json::json!({})));
                }
                if ui.button("Next undecided").clicked() {
                    run = Some(("review.next-undecided", serde_json::json!({})));
                }
            });
            ui.separator();
        }

        let sheet = current.as_ref().and_then(|s| self.state.open_sheet(s));
        match (&sheet, &current) {
            (Some(sheet), Some(slide)) => {
                if let Some(x) = self.decision_sheet(ui, slide, sheet) {
                    run = Some(x);
                }
            }
            _ => {
                if let Some(s) = &current {
                    phi_findings(ui, s);
                }
                ui.label(match now {
                    Some(d) => format!("Decision: {}", d.label()),
                    None => "No decision yet".to_owned(),
                });
                self.associated_images(ui);
                ui.add_space(4.0);
                let l = ui.label("Note");
                ui.add(
                    egui::TextEdit::multiline(&mut self.state.review_note.text)
                        .desired_rows(2)
                        .desired_width(f32::INFINITY),
                )
                .labelled_by(l.id);
                let note = self.state.review_note.text.clone();
                egui::Grid::new("review-decisions")
                    .num_columns(2)
                    .show(ui, |ui| {
                        for (i, d) in Decision::ALL.into_iter().enumerate() {
                            let sc =
                                egui::KeyboardShortcut::new(review::SHORTCUT_MODIFIERS, d.key());
                            let b = egui::Button::new(d.label())
                                .selected(now == Some(d))
                                .shortcut_text(ui.ctx().format_shortcut(&sc));
                            if ui.add_enabled(in_queue, b).clicked() {
                                run = Some((
                                    "review.decide",
                                    serde_json::json!({ "decision": d.id(), "note": note }),
                                ));
                            }
                            if i % 2 == 1 {
                                ui.end_row();
                            }
                        }
                    });
                ui.weak(format!(
                    "Draw {} regions over writing to redact.",
                    review::REDACT_CLASS
                ));
            }
        }

        if r.is_some() {
            ui.separator();
            ui.horizontal(|ui| {
                if ui.button("Export decisions…").clicked()
                    && let Some(path) = rfd::FileDialog::new()
                        .set_file_name("review-decisions.csv")
                        .add_filter("CSV", &["csv"])
                        .save_file()
                {
                    let gj = path.with_extension("redactions.geojson");
                    run = Some((
                        "review.export",
                        serde_json::json!({
                            "path": path.to_string_lossy(),
                            "redactions": gj.to_string_lossy(),
                        }),
                    ));
                }
                if ui.button("Stop review").clicked() {
                    run = Some(("review.stop", serde_json::json!({})));
                }
            });
        }
        if let Some((id, args)) = run {
            self.invoke_ui(id, &args);
        }
    }

    /// The slide's label and macro images, as wide as the panel.
    #[cfg(not(target_arch = "wasm32"))]
    fn associated_images(&self, ui: &mut egui::Ui) {
        if let Some(s) = &self.state.slide {
            for (name, tex) in &s.associated {
                ui.add_space(4.0);
                ui.strong(capitalise(name));
                associated_image(ui, tex, self.state.for_agent);
            }
            if s.assoc_job.is_some() {
                ui.spinner();
            } else if s.associated.is_empty() {
                ui.weak("This slide has no label or macro image");
            }
        }
    }

    /// The case's other slides nobody has marked to black out, by name,
    /// when the open `slide` has something to black out.
    #[cfg(not(target_arch = "wasm32"))]
    fn same_glass(
        &self,
        slide: &patina_core::Slide,
        sheet: &patina_core::review_sheet::Sheet,
    ) -> Vec<String> {
        use patina_core::review_sheet::{Answer, redacted_marks, related_unredacted};
        let Some(p) = &self.state.project else {
            return Vec::new();
        };
        // Marks answered redact; drawn Redact regions are known only for
        // the slide that is open.
        let here = sheet.items.iter().any(|i| i.answer == Some(Answer::Redact))
            || self.state.slide.as_ref().is_some_and(|s| {
                let redact = Some(patina_core::review::REDACT_CLASS);
                s.annotations
                    .all()
                    .iter()
                    .any(|a| a.class.as_deref() == redact)
            });
        related_unredacted(slide, &p.slides, |s| {
            if s.id == slide.id {
                here
            } else {
                !redacted_marks(s).is_empty()
            }
        })
        .into_iter()
        .map(|s| s.name.clone())
        .collect()
    }

    /// The PHI decision sheet ([`patina_core::review_sheet`]): sections in
    /// working order, each with its question, guidance and items; then the
    /// outcome, a note and sign-off. Returns the command a button asked
    /// for.
    #[cfg(not(target_arch = "wasm32"))]
    fn decision_sheet(
        &mut self,
        ui: &mut egui::Ui,
        slide: &patina_core::Slide,
        sheet: &patina_core::review_sheet::Sheet,
    ) -> Option<(&'static str, Value)> {
        use crate::theme::tokens::{ACCENT, SUCCESS, WARNING};
        use patina_core::review_sheet::{Answer, Section};
        let mut run = None;
        let o = sheet.outcome();
        // The workflow's guidance, as its owner wrote it, above the sheet.
        if let Some((name, protocol)) = self.state.open_guidance() {
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.label(crate::icons::icon(crate::icons::INFO).color(ACCENT));
                    ui.strong(format!("Guidance: {name}"));
                });
                ui.label(
                    egui::RichText::new(&protocol).color(crate::theme::tokens::TEXT_SECONDARY),
                );
            });
            ui.add_space(4.0);
        }
        ui.horizontal(|ui| {
            ui.heading("PHI review");
            if !self.state.guides.running() {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    crate::guide::show_me(ui, "PHI review", &mut self.pending);
                });
            }
        });
        // First of all: a copy that must not be shared (#1222).
        let out_of_date = patina_core::review_sheet::copy_out_of_date(slide);
        if let Some(why) = out_of_date {
            ui.horizontal_wrapped(|ui| {
                ui.label(crate::icons::icon(crate::icons::WARNING).color(WARNING));
                ui.colored_label(WARNING, "Out of date, don't share");
            });
            ui.label(format!("This is a de-identified copy. {why}"));
            ui.add_space(4.0);
        }
        // What an agent's triage said, before the check's own findings. In
        // review mode the case's line is in the case bar.
        let call = patina_core::review_triage::of(slide);
        let case =
            patina_core::review_triage::case_on(slide).filter(|_| self.state.review_mode.is_none());
        if call.is_some() || case.is_some() {
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.set_width(ui.available_width());
                if let Some(c) = &call {
                    ui.colored_label(
                        crate::review_mode::tier_colour(c.tier),
                        format!("Agent's triage: {}", c.tier.label()),
                    );
                    ui.label(&c.why);
                }
                if let Some(c) = &case {
                    ui.label(format!("Case: {}", c.summary));
                }
                if let Some(a) = call
                    .as_ref()
                    .map(|c| &c.author)
                    .or(case.as_ref().map(|c| &c.author))
                {
                    ui.weak(format!("{}, {}", a.describe(), short_time(&a.at)));
                }
                ui.weak("A suggestion only: it answers nothing below.");
                // A server records where agents looked; a library doesn't.
                if self.state.project.as_ref().is_some_and(|p| p.is_remote()) {
                    let mut on = self
                        .state
                        .slide
                        .as_ref()
                        .is_some_and(|s| s.notes.show_trail);
                    let steps: Vec<String> = crate::notes::LOOKED_STEPS
                        .iter()
                        .map(|s| s.2.to_owned())
                        .collect();
                    if ui
                        .checkbox(&mut on, "Show where agents looked")
                        .on_hover_text(format!(
                            "Shades every part of the slide an agent has seen, darkest where it zoomed in most ({}). No shade: nobody looked.",
                            steps.join("; ")
                        ))
                        .changed()
                    {
                        run = Some(("notes.trail", serde_json::json!({ "on": on })));
                    }
                }
            });
            ui.add_space(4.0);
        }
        // Writing can be in one channel only, and a slide opens with some
        // switched off.
        let hidden = self.state.slide.as_ref().map_or_else(Vec::new, |s| {
            patina_core::hidden_channels(&s.info.channels, &s.displays)
        });
        if let Some(note) = patina_core::hidden_note(&hidden) {
            ui.horizontal_wrapped(|ui| {
                ui.label(crate::icons::icon(crate::icons::WARNING).color(WARNING));
                ui.colored_label(WARNING, note).on_hover_text(format!(
                    "Writing in a channel that is switched off can't be seen. Not shown: {}",
                    hidden.join(", ")
                ));
                if ui.button("Show every channel").clicked() {
                    run = Some(("image.show-all-channels", serde_json::json!({})));
                }
            });
            ui.add_space(4.0);
        }
        if !sheet.checked {
            ui.label("This slide has not been checked for PHI yet. Check it first; then answer what the check finds and sign it off here.");
            match self.state.recheck_command() {
                Some(cmd) => {
                    let on_server = cmd.0 == "workflow.run";
                    let b = ui.add(crate::theme::primary_button("Check for PHI"));
                    let b = if on_server {
                        b.on_hover_text("The server checks this slide in the background; it comes to review when done")
                    } else {
                        b
                    };
                    if b.clicked() {
                        run = Some(cmd);
                    }
                }
                None => {
                    ui.weak("Ask the project's owner to run its automatic steps (Run automatic steps in Progress…).");
                }
            }
            return run;
        }
        if let Some(at) = &sheet.checked_at {
            ui.weak(format!("Checked by Patina {}", short_time(at)));
        }
        // Checked under older rules: check again before answering. The
        // answers given so far stay.
        let stale = sheet.outdated.clone();
        if let Some(why) = &stale {
            egui::Frame::group(ui.style())
                .stroke(egui::Stroke::new(1.0, WARNING))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        ui.label(crate::icons::icon(crate::icons::WARNING).color(WARNING));
                        ui.colored_label(WARNING, "Check out of date");
                    });
                    ui.label(format!(
                        "This slide was {why}. Check it again before answering: the findings below may be ones the current rules no longer make. Your answers so far are kept."
                    ));
                    match self.state.recheck_command() {
                        Some(cmd) => {
                            let on_server = cmd.0 == "workflow.run";
                            let b = ui.add(crate::theme::primary_button("Check again"));
                            let b = if on_server {
                                b.on_hover_text("The server checks this slide again in the background; it comes back to review when done")
                            } else {
                                b
                            };
                            if b.clicked() {
                                run = Some(cmd);
                            }
                        }
                        None => {
                            ui.weak("Ask the project's owner to run its automatic steps (Run automatic steps in Progress…).");
                        }
                    }
                });
        }
        ui.add(
            egui::ProgressBar::new(if o.total == 0 {
                1.0
            } else {
                o.answered as f32 / o.total as f32
            })
            .text(patina_core::review_sheet::Sheet::progress(&sheet.items)),
        );
        if let Some(who) = sheet.filled_in_by() {
            ui.weak(who);
        }
        let copied = sheet.copy.as_ref().filter(|c| !c.signed_itself);
        if let Some(origin) = copied
            && sheet.signed_off.is_some()
        {
            // Nobody answered or signed anything here: say whose it is.
            ui.label(origin.text());
            ui.weak("Nobody has signed off the copy itself.");
        } else if let Some(done) = &sheet.signed_off {
            let what = if done.outcome == "contains_phi" {
                "contains PHI, needs a de-identified copy"
            } else {
                "de-identified as it stands"
            };
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(SUCCESS, "Signed off:");
                ui.label(what);
                if let Some(by) = &done.by {
                    ui.weak(format!("by {by}"));
                }
            });
        }
        if sheet.signed_off.is_some() && copied.is_none() {
            withdraw_controls(ui, slide, &mut run);
        }
        withdrawn_lines(ui, slide, sheet);
        // A copy with something blacked out waits for a second person.
        let blackouts = patina_core::review_sheet::copy_blackouts(slide);
        // A second checker's verdict, or the controls to give one.
        let second = patina_core::review_sheet::second_check_of(slide);
        if let Some((v, by, at, note)) = second {
            use patina_core::review_sheet::Verdict;
            let (colour, what) = match v {
                // Nothing to be glad of on a copy that is out of date.
                Verdict::Confirm if out_of_date.is_some() => (
                    crate::theme::tokens::TEXT_SECONDARY,
                    "Second check: confirmed",
                ),
                Verdict::Confirm => (SUCCESS, "Second check: confirmed"),
                Verdict::SendBack => (WARNING, "Sent back for changes"),
            };
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(colour, what);
                if let Some(by) = by {
                    ui.weak(format!("by {by}"));
                }
                if let Some(at) = at {
                    ui.weak(short_time(at));
                }
            });
            if let Some(n) = note.filter(|n| !n.trim().is_empty()) {
                ui.label(format!("Note: {n}"));
            }
        }
        let signer = patina_core::review::pair(slide, patina_core::review::KEY_BY);
        let me = patina_api::Viewer::actor(&self.state);
        if sheet.signed_off.is_some()
            && out_of_date.is_none()
            && !matches!(
                second,
                Some((patina_core::review_sheet::Verdict::Confirm, ..))
            )
            && signer.is_some_and(|s| s != me)
        {
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.strong("Second check");
                ui.weak(if blackouts > 0 {
                    "Look at every blacked-out area and around it, up close, in each channel with its contrast stretched, then over the rest of the image. Confirm that no writing is left, or send it back with a note saying what to change."
                } else {
                    "Look over the answers below. Confirm them, or send the slide back to its reviewer with a note saying what to change."
                });
                let id = ui.scope_id().with(("second-check-note", &slide.id));
                let mut note: String = ui.data_mut(|d| d.get_temp(id).unwrap_or_default());
                let l = ui.label("Note for the reviewer");
                ui.add(
                    egui::TextEdit::multiline(&mut note)
                        .desired_rows(2)
                        .desired_width(f32::INFINITY),
                )
                .labelled_by(l.id);
                ui.data_mut(|d| d.insert_temp(id, note.clone()));
                // A check covers every question, as a sign-off does.
                let waits = patina_core::review_sheet::unconfirmable(sheet);
                if let Some(why) = &waits {
                    ui.colored_label(WARNING, format!("Before you can confirm: {why}."));
                }
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(
                            waits.is_none(),
                            egui::Button::new("Confirm sign-off").selected(true),
                        )
                        .on_disabled_hover_text(waits.as_deref().unwrap_or_default())
                        .clicked()
                    {
                        run = Some((
                            "review.second-check",
                            serde_json::json!({ "verdict": "confirm", "note": note }),
                        ));
                    }
                    if ui
                        .add_enabled(!note.trim().is_empty(), egui::Button::new("Send back"))
                        .on_disabled_hover_text("Write in the note what the reviewer should change")
                        .clicked()
                    {
                        run = Some((
                            "review.second-check",
                            serde_json::json!({ "verdict": "send_back", "note": note }),
                        ));
                    }
                });
            });
        }
        let second_look = sheet.signed_off.is_none()
            && patina_core::review::decision(slide) == Some(patina_core::review::Decision::Unsure);
        if second_look {
            ui.horizontal_wrapped(|ui| {
                ui.label(crate::icons::icon(crate::icons::WARNING).color(WARNING));
                ui.colored_label(WARNING, "Sent for a second look");
                if let Some(by) = patina_core::review::pair(slide, patina_core::review::KEY_BY) {
                    ui.weak(format!("by {by}"));
                }
                if let Some(at) = patina_core::review::pair(slide, patina_core::review::KEY_AT) {
                    ui.weak(short_time(at));
                }
            });
            if let Some(n) = patina_core::review::pair(slide, patina_core::review::KEY_NOTE)
                .filter(|n| !n.trim().is_empty())
            {
                ui.weak(format!("Note: {n}"));
            }
        }
        if sheet.signed_off.is_none() {
            ui.weak("Each answer is saved as you click it; come back any time to finish.");
        }
        let mut values = self.state.sheet_values(slide);
        if self.state.for_agent {
            for v in values.values_mut() {
                *v = patina_phi::detect::mask(v);
            }
        }
        let open_key = sheet.next_open().map(|i| i.key.clone());
        // Answered one: the next question comes into sight.
        let next_id = ui.make_persistent_id(("sheet-next", slide.id.as_str()));
        let next_moved = ui
            .data(|d| d.get_temp::<Option<String>>(next_id))
            .is_none_or(|k| k != open_key);
        ui.data_mut(|d| d.insert_temp(next_id, open_key.clone()));
        let textures: Vec<(String, egui::TextureHandle)> = self
            .state
            .slide
            .as_ref()
            .map(|s| s.associated.clone())
            .unwrap_or_default();
        // The questions scroll on their own, so the outcome, the note and
        // Sign off stay in sight below them, however short the window is.
        // Signed off, there is nothing to press: the whole sheet scrolls.
        let foot_id = ui.make_persistent_id("sheet-foot");
        let foot: f32 = ui.data(|d| d.get_temp(foot_id)).unwrap_or(170.0);
        let room = if sheet.signed_off.is_none() {
            (ui.clip_rect().bottom() - ui.cursor().top() - foot - 10.0).max(130.0)
        } else {
            f32::INFINITY
        };
        egui::ScrollArea::vertical()
            .id_salt(("sheet-items", slide.id.as_str()))
            .max_height(room)
            .auto_shrink([false, true])
            .show(ui, |ui| {
        for section in Section::ALL {
            let items: Vec<_> = sheet.section(section).collect();
            let open_n = items.iter().filter(|i| i.answer.is_none()).count();
            let unsure = items
                .iter()
                .filter(|i| i.answer == Some(Answer::Unsure))
                .count();
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if items.is_empty() || open_n == 0 && unsure == 0 {
                    ui.label(crate::icons::icon(crate::icons::CHECK).color(SUCCESS));
                } else if unsure > 0 && open_n == 0 {
                    ui.label(crate::icons::icon(crate::icons::WARNING).color(WARNING));
                } else {
                    ui.colored_label(
                        ACCENT,
                        egui::RichText::new(section.number().to_string()).strong(),
                    );
                }
                ui.strong(match items.len() {
                    0 => section.title().to_owned(),
                    n => format!("{} · {n}", section.title()),
                });
                if !items.is_empty() && open_n == 0 {
                    // What was answered, once the section folds away.
                    let mut counts: Vec<(Answer, usize)> = Vec::new();
                    for a in items.iter().filter_map(|i| i.answer) {
                        match counts.iter_mut().find(|(x, _)| *x == a) {
                            Some((_, n)) => *n += 1,
                            None => counts.push((a, 1)),
                        }
                    }
                    let text = counts
                        .iter()
                        .map(|(a, n)| format!("{n} {}", a.short()))
                        .collect::<Vec<_>>()
                        .join(", ");
                    ui.weak(text);
                }
            });
            if items.is_empty() {
                ui.weak(section.empty());
                continue;
            }
            let active = open_n > 0;
            // Open when the slide is shown if anything is left to answer.
            // Answering the last item does not fold it away: what is below
            // would jump under the pointer. It folds the next time the
            // slide opens.
            let id = ui.make_persistent_id((
                "sheet-section",
                section.number(),
                slide.id.as_str(),
                self.state.sheet_epoch,
            ));
            let mut fold = egui::collapsing_header::CollapsingState::load_with_default_open(
                ui.ctx(),
                id,
                active,
            );
            // Not a CollapsingHeader: its title never wraps, and a long
            // question would push the sheet past the edge of its card.
            let head = ui.horizontal_top(|ui| {
                let caret = if fold.is_open() {
                    crate::icons::CARET_DOWN
                } else {
                    crate::icons::CARET_RIGHT
                };
                let caret = egui::Label::new(crate::icons::icon(caret));
                let caret = ui.add(caret.sense(egui::Sense::click()));
                let title = egui::Label::new(section.question()).wrap();
                caret | ui.add(title.sense(egui::Sense::click()))
            });
            if head.inner.clicked() {
                fold.toggle(ui);
            }
            fold.show_body_indented(&head.response, ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(crate::icons::icon(crate::icons::INFO).color(ACCENT));
                        ui.label(egui::RichText::new(section.guidance()).small().color(ACCENT));
                    });
                    for item in &items {
                        let current = open_key.as_deref() == Some(item.key.as_str());
                        let frame = egui::Frame::group(ui.style()).stroke(egui::Stroke::new(
                            if current { 1.5 } else { 1.0 },
                            if current {
                                ACCENT
                            } else {
                                ui.visuals().widgets.noninteractive.bg_stroke.color
                            },
                        ));
                        let shown = frame.show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal_wrapped(|ui| {
                                ui.strong(item.number(sheet));
                                ui.label(&item.title).on_hover_text(&item.details);
                                let found: Vec<&str> = item
                                    .locations()
                                    .iter()
                                    .filter_map(|l| values.get(*l).map(String::as_str))
                                    .collect();
                                let joined = found.join(" · ");
                                let real = (!found.is_empty()).then_some(&joined);
                                match (real, &item.excerpt) {
                                    (Some(v), _) => {
                                        let short: String = v.chars().take(160).collect();
                                        let r = ui.add(
                                            egui::Label::new(egui::RichText::new(&short).monospace())
                                                .selectable(true),
                                        );
                                        if short.len() < v.len() {
                                            r.on_hover_text(v.as_str());
                                        }
                                    }
                                    (None, Some(x)) => {
                                        ui.monospace(x).on_hover_text(
                                            "Masked: the slide's file could not be read here to show the real value",
                                        );
                                    }
                                    (None, None) => {}
                                }
                            });
                            ui.weak(&item.reason);
                            let epoch = self.state.sheet_epoch;
                            steady(ui, ("suggestion", slide.id.as_str(), item.key.as_str(), epoch), |ui| {
                            if let Some(sug) = &item.suggestion
                                && item.answer.is_none()
                            {
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(
                                        egui::RichText::new(format!(
                                            "Suggested: {}",
                                            sug.answer.label(section)
                                        ))
                                        .color(ACCENT),
                                    )
                                    .on_hover_text(format!(
                                        "Suggested by {}; it is not an answer until you accept it or answer yourself",
                                        if sug.by.is_empty() { "an agent" } else { sug.by.as_str() }
                                    ));
                                    if !sug.why.is_empty() {
                                        ui.weak(&sug.why);
                                    }
                                    if ui.small_button("Accept").clicked() {
                                        run = Some((
                                            "review.accept-suggestions",
                                            serde_json::json!({ "keys": [item.key] }),
                                        ));
                                    }
                                });
                            }
                            });
                            if let Some(name) = item.key.strip_prefix("image:")
                                && let Some((_, tex)) = textures.iter().find(|(n, _)| n == name)
                            {
                                associated_image(ui, tex, self.state.for_agent);
                            }
                            ui.horizontal_wrapped(|ui| {
                                for &a in &item.choices {
                                    let picked = item.answer == Some(a);
                                    if ui.selectable_label(picked, a.label(section)).clicked() {
                                        run = Some((
                                            "review.answer",
                                            serde_json::json!({
                                                "key": item.key,
                                                "answer": if picked { Value::Null } else { a.id().into() },
                                            }),
                                        ));
                                    }
                                }
                                if item.annotation.is_some()
                                    && ui.small_button("Show").on_hover_text("Zoom to this box").clicked()
                                {
                                    run = Some((
                                        "review.show-item",
                                        serde_json::json!({ "key": item.key }),
                                    ));
                                }
                            });
                            if let Some(from) = item.answer.and(item.answer_from) {
                                ui.weak(from.text());
                            }
                        });
                        if current && next_moved {
                            // Just far enough to be whole, if it is not.
                            ui.scroll_to_rect(shown.response.rect.expand(6.0), None);
                        }
                    }
                    // How far the section is, where the last answer is
                    // clicked: its heading may be scrolled out of sight. One
                    // line, always there, so finishing moves nothing.
                    ui.horizontal(|ui| {
                        let count = patina_core::review_sheet::Sheet::progress(items.iter().copied());
                        if open_n > 0 {
                            ui.weak(count);
                        } else if unsure > 0 {
                            ui.label(crate::icons::icon(crate::icons::WARNING).color(WARNING));
                            ui.colored_label(WARNING, format!("{count}, {unsure} unsure"));
                        } else {
                            ui.label(crate::icons::icon(crate::icons::CHECK).color(SUCCESS));
                            ui.colored_label(SUCCESS, format!("Done: {count}"));
                            if let Some(next) = sheet.next_open() {
                                ui.weak(format!("Next: section {}", next.section.number()));
                            } else if sheet.signed_off.is_none() && o.unsure == 0 && stale.is_none() {
                                ui.weak("Next: Sign off");
                            }
                        }
                    });
                });
        }
            });
        // Whether it was still open when last drawn.
        let open_id = ui.make_persistent_id(("sheet-open", slide.id.as_str()));
        let open_now = sheet.signed_off.is_none();
        let was_open = ui.data(|d| d.get_temp(open_id)).unwrap_or(open_now);
        ui.data_mut(|d| d.insert_temp(open_id, open_now));
        let foot_top = ui.cursor().top();
        ui.separator();
        // Lines that come and go as items are answered keep their height
        // until the slide is opened again, so Sign off does not move under
        // the pointer (and the panel's scroll does not jump) as the last
        // answer clears them.
        let epoch = self.state.sheet_epoch;
        steady(ui, ("suggested", slide.id.as_str(), epoch), |ui| {
            if o.suggested > 0 && sheet.signed_off.is_none() {
                ui.horizontal_wrapped(|ui| {
                let label = format!(
                    "Accept {} suggested answer{}",
                    o.suggested,
                    if o.suggested == 1 { "" } else { "s" }
                );
                if ui
                    .button(label)
                    .on_hover_text("Take the suggestions on every item you have not answered as your answers; yours stay. You still sign off.")
                    .clicked()
                {
                    run = Some(("review.accept-suggestions", serde_json::json!({})));
                }
            });
            }
        });
        ui.scope(|ui| {
            // Two lines of room even for a short outcome, so the longer one
            // the last answer brings does not push Sign off down.
            let line = ui.text_style_height(&egui::TextStyle::Body);
            ui.set_min_height(2.0 * line + ui.spacing().item_spacing.y);
            ui.horizontal_wrapped(|ui| {
                ui.strong(if sheet.signed_off.is_some() {
                    "Outcome:"
                } else {
                    "Outcome so far:"
                });
                ui.label(&o.summary);
            });
        });
        // The same glass can be in another image of the case.
        let related = self.same_glass(slide, sheet);
        if !related.is_empty() {
            ui.horizontal_wrapped(|ui| {
                ui.label(crate::icons::icon(crate::icons::WARNING).color(WARNING));
                ui.colored_label(WARNING, "Check this case's other images");
            });
            ui.label(format!(
                "Something here is to be blacked out. An image of the same slide can show the same writing: {}.",
                related.join(", ")
            ));
        }
        if sheet.signed_off.is_some() {
            // Signed off: nothing more to decide here (a second checker
            // uses the box above). What is left is the shared copy.
            use patina_core::review::pair;
            let is_copy = pair(slide, "review.copy_profile").is_some();
            let sent_back = pair(slide, patina_core::review_sheet::KEY_SECOND)
                == Some(patina_core::review_sheet::Verdict::SendBack.id());
            if is_copy {
                ui.add_space(6.0);
                // One that is out of date says so at the top.
                if out_of_date.is_none() {
                    ui.colored_label(SUCCESS, "This is a de-identified copy");
                }
                ui.weak("Made from a signed-off slide's answers and checked again. It doesn't say which slide that was.");
                if out_of_date.is_none() && patina_core::review_sheet::blackouts_unchecked(slide) {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(crate::icons::icon(crate::icons::WARNING).color(WARNING));
                        ui.colored_label(WARNING, "Needs a second check before it is shared");
                    });
                    ui.label(format!(
                        "{blackouts} area{} blacked out. Someone other than the person who made the copy looks at it and confirms it.",
                        if blackouts == 1 { " is" } else { "s are" }
                    ));
                }
            } else if !sent_back
                // A server slide's address here is the server's; only a
                // library slide's says where the file is.
                && self.state.project.as_ref().is_some_and(|p| p.server_url.is_none())
                && patina_core::project::is_streamed(&slide.uri)
            {
                ui.add_space(6.0);
                ui.strong("Shared copy");
                ui.horizontal_wrapped(|ui| {
                    ui.label(crate::icons::icon(crate::icons::INFO).color(ACCENT));
                    ui.colored_label(ACCENT, "Not made here");
                });
                ui.weak(crate::review::streamed_copy_reason(&slide.name));
            } else if !sent_back {
                ui.add_space(6.0);
                ui.strong("Shared copy");
                let copy = pair(slide, patina_core::review_sheet::KEY_COPY_SLIDE)
                    .filter(|c| !c.is_empty())
                    .map(str::to_owned);
                // Signed off again since: the copy there is has other answers.
                let old = pair(slide, patina_core::review_sheet::KEY_COPY) != Some("made");
                if let Some(c) = &copy {
                    ui.horizontal_wrapped(|ui| {
                        if old {
                            ui.label(crate::icons::icon(crate::icons::WARNING).color(WARNING));
                            ui.colored_label(WARNING, "The copy there is was made from an earlier sign-off. Don't share it; make a new one");
                        } else {
                            ui.colored_label(SUCCESS, "De-identified copy made");
                        }
                        if ui.button("Open copy").clicked() {
                            run = Some(("project.open-slide", serde_json::json!({ "slide": c })));
                        }
                    });
                } else {
                    ui.weak("Make a copy to share: what you answered strip, drop or redact is left out, the label and macro are left out unless kept, and the copy is checked again. The original is not changed.");
                }
                if let Some(why) = &sheet.sign_again {
                    // A copy would not be what was signed.
                    ui.horizontal_wrapped(|ui| {
                        ui.label(crate::icons::icon(crate::icons::WARNING).color(WARNING));
                        ui.colored_label(WARNING, "Sign off again before a copy");
                    });
                    ui.label(format!("No copy can be made: {why}."));
                    if ui.button("Sign off again").clicked() {
                        run = Some(("review.sign-off", serde_json::json!({})));
                    }
                    return run;
                }
                let label = if copy.is_some() && old {
                    "Make a new copy"
                } else if copy.is_some() {
                    "Make another copy"
                } else {
                    "Make de-identified copy"
                };
                let b = ui.button(label);
                // Just signed off: this is what comes next, below all the
                // answers.
                if was_open {
                    b.scroll_to_me(None);
                }
                if b.clicked() {
                    run = Some(("review.make-copy", serde_json::json!({})));
                }
            }
            return run;
        }
        let l = ui.label("Note");
        let edit = ui
            .add(
                egui::TextEdit::multiline(&mut self.state.review_note.text)
                    .desired_rows(2)
                    .desired_width(f32::INFINITY),
            )
            .labelled_by(l.id);
        let note = self.state.review_note.text.clone();
        let saved = patina_core::review::pair(slide, patina_core::review::KEY_NOTE).unwrap_or("");
        if edit.lost_focus() && note.trim() != saved.trim() {
            run = Some(("review.note", serde_json::json!({ "note": note })));
        }
        let ready = o.answered == o.total && o.unsure == 0 && stale.is_none();
        ui.horizontal_wrapped(|ui| {
            let b = ui
                .add_enabled(ready, egui::Button::new("Sign off").selected(ready))
                .on_disabled_hover_text(if stale.is_some() {
                    "Check the slide again first: its check is out of date"
                } else if o.unsure > 0 && second_look {
                    "Some items are unsure, and the slide is with a second look"
                } else if o.unsure > 0 {
                    "Some items are unsure: send the slide for a second look"
                } else {
                    "Answer every item to sign off"
                });
            if b.clicked() {
                run = Some(("review.sign-off", serde_json::json!({ "note": note })));
            }
            if ui
                .add_enabled(
                    !second_look || note.trim() != saved.trim(),
                    egui::Button::new(if second_look {
                        "Update second-look note"
                    } else {
                        "Send for a second look"
                    }),
                )
                .on_hover_text("Mark the slide unsure, with your note; its PHI status stays")
                .on_disabled_hover_text("Already sent for a second look")
                .clicked()
            {
                run = Some(("review.second-look", serde_json::json!({ "note": note })));
            }
        });
        steady(ui, ("blockers", slide.id.as_str(), epoch), |ui| {
            if !ready && sheet.signed_off.is_none() {
                // Say exactly what stands in the way, by item number.
                let list = |unsure: bool| {
                    sheet
                        .items
                        .iter()
                        .filter(|i| {
                            if unsure {
                                i.answer == Some(Answer::Unsure)
                            } else {
                                i.answer.is_none()
                            }
                        })
                        .map(|i| i.number(sheet))
                        .collect::<Vec<_>>()
                        .join(", ")
                };
                let open = o.total - o.answered;
                if open > 0 {
                    ui.colored_label(
                        WARNING,
                        format!(
                            "Sign off needs every item answered: {} left ({}).",
                            open,
                            list(false)
                        ),
                    );
                }
                if o.unsure > 0 {
                    ui.colored_label(
                    WARNING,
                    if second_look {
                        format!(
                            "Unsure: {}. Sent for a second look; change those answers to sign off.",
                            list(true)
                        )
                    } else {
                        format!(
                            "Unsure: {}. Change those answers to sign off, or send the slide for a second look.",
                            list(true)
                        )
                    },
                );
                }
            }
        });
        let foot = ui.cursor().top() - foot_top;
        ui.data_mut(|d| d.insert_temp(foot_id, foot));
        run
    }

    #[cfg(target_arch = "wasm32")]
    fn review_section(&mut self, _ui: &mut egui::Ui) {}

    fn slide_section(&mut self, ui: &mut egui::Ui) {
        let Some(s) = &self.state.slide else { return };
        let info = s.info();
        let blind = self.state.review.as_ref().is_some_and(|r| r.blind);
        egui::Grid::new("slide-info").num_columns(2).show(ui, |ui| {
            ui.label("Name");
            if blind {
                ui.weak("hidden (blind review)");
            } else {
                let name = self.state.open_slide_name();
                let name = name.unwrap_or_else(|| info.name.clone());
                ui.add(egui::Label::new(name).truncate());
            }
            ui.end_row();
            ui.label("Size");
            ui.label(format!("{} × {} px", info.width(), info.height()));
            ui.end_row();
            if let Some(mpp) = info.microns_per_pixel {
                ui.label("Pixel size");
                ui.label(format!("{mpp:.4} µm"));
                ui.end_row();
                ui.label("Area");
                ui.label(format!(
                    "{:.1} × {:.1} mm",
                    info.width() as f64 * mpp / 1000.0,
                    info.height() as f64 * mpp / 1000.0
                ));
                ui.end_row();
            }
            if let Some(v) = &info.vendor {
                ui.label("Vendor");
                ui.label(v);
                ui.end_row();
            }
            ui.label("Levels");
            ui.label(info.levels.len().to_string());
            ui.end_row();
            ui.label("Channels");
            ui.label(match &info.channels {
                Channels::Rgb => "RGB brightfield".to_owned(),
                Channels::Multi {
                    pixel_type,
                    channels,
                } => format!("{} × {pixel_type:?}", channels.len()),
            });
            ui.end_row();
        });
        egui::CollapsingHeader::new("Pyramid levels")
            .default_open(false)
            .show(ui, |ui| {
                egui::Grid::new("levels").striped(true).show(ui, |ui| {
                    for (i, l) in info.levels.iter().enumerate() {
                        ui.label(i.to_string());
                        ui.label(format!("{} × {}", l.width, l.height));
                        ui.label(format!("{:.2}×", l.downsample));
                        ui.end_row();
                    }
                });
            });
        for (name, tex) in &s.associated {
            ui.add_space(6.0);
            ui.strong(capitalise(name));
            // Fit within 260 × 180 points: tall macro images would
            // otherwise push the rest of the panel out of sight.
            let w = ui.available_width().min(260.0);
            let size = tex.size_vec2();
            let scale = (w / size.x.max(1.0)).min(180.0 / size.y.max(1.0));
            slide_photo(ui, tex, size * scale, self.state.for_agent);
        }
        if s.assoc_job.is_some() {
            ui.spinner();
        }
    }

    /// The start screen: what this computer or a server holds. Its title
    /// switches between them.
    fn start_screen(&mut self, ui: &mut egui::Ui) {
        // The browser build has one source: the server the page came from.
        #[cfg(target_arch = "wasm32")]
        if let Some(server) = self.state.servers.entries.first() {
            egui::CentralPanel::default().show(ui, |ui| {
                crate::home_ui::server_projects(ui, server, None, &mut self.pending);
            });
            self.idle_frames = self.idle_frames.saturating_add(1);
            return;
        }
        {
            let st = &mut self.state;
            let mut choose = None;
            let places = crate::home_ui::Places {
                servers: &st.servers,
                current: st.start_source.as_deref(),
            };
            if let Some(server) = places.current.and_then(|u| st.servers.find(u)) {
                egui::CentralPanel::default().show(ui, |ui| {
                    choose = crate::home_ui::server_projects(
                        ui,
                        server,
                        Some(places),
                        &mut self.pending,
                    );
                });
                if let Some(c) = choose {
                    st.start_source = c;
                    crate::home_ui::forget_covers_underway();
                }
                self.idle_frames = self.idle_frames.saturating_add(1);
                return;
            }
        }
        let mut choose = None;
        egui::CentralPanel::default().show(ui, |ui| {
            let st = &self.state;
            let open = st.slide.as_ref().map(|s| {
                let name = if st.review.as_ref().is_some_and(|r| r.blind) {
                    "the open slide".to_owned()
                } else {
                    st.open_slide_name().unwrap_or_default()
                };
                (name, s.overview.clone())
            });
            choose = crate::home_ui::start_screen(
                ui,
                crate::home_ui::Places {
                    servers: &st.servers,
                    current: None,
                },
                st.library.as_ref(),
                &st.recent_slides,
                open,
                &mut self.pending,
            );
        });
        if let Some(c) = choose {
            self.state.start_source = c;
            crate::home_ui::forget_covers_underway();
        }
        self.idle_frames = self.idle_frames.saturating_add(1);
    }

    /// The name of a new project in the library.
    fn new_project_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut name) = self.state.new_project.take() else {
            return;
        };
        let mut keep = !crate::dialog::escape(ctx);
        crate::dialog::window("New project", ctx)
            .resizable(false)
            .show(ctx, |ui| {
                ui.weak("The project is kept in the slide library. Use Save project as file… to share it.");
                let r = ui.add(egui::TextEdit::singleline(&mut name).hint_text("Project name")).accessible_name("Project name");
                // Enter takes the keyboard away from the field.
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                r.request_focus();
                ui.horizontal(|ui| {
                    let ok = !name.trim().is_empty();
                    if (ui.add_enabled(ok, crate::theme::primary_button("Create")).clicked() || enter) && ok {
                        self.pending.push((
                            "project.new",
                            serde_json::json!({ "name": name.trim() }),
                        ));
                        keep = false;
                    }
                    if ui.button("Cancel").clicked() {
                        keep = false;
                    }
                });
            });
        if keep {
            self.state.new_project = Some(name);
        }
    }

    fn sign_in_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.state.sign_in.take() else {
            return;
        };
        let mut open = !crate::dialog::escape(ctx);
        let mut go = false;
        let mut check = false;
        let mut sso: Option<String> = None;
        let mut device = false;
        // Ask the server what it offers once its address is known.
        if d.methods.is_none() && !d.url.trim().is_empty() && d.checked.is_empty() {
            check = true;
        }
        let providers: Vec<(String, String)> = d
            .methods
            .as_ref()
            .and_then(|m| m["providers"].as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|p| {
                        Some((
                            p["id"].as_str()?.to_owned(),
                            p["label"].as_str()?.to_owned(),
                        ))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let passwords = d.methods.as_ref().is_none_or(|m| {
            m["sign_in"]
                .as_array()
                .is_some_and(|a| a.iter().any(|x| x == "password"))
        });
        let guests = !cfg!(target_arch = "wasm32")
            && d.methods.as_ref().is_some_and(|m| {
                m["sign_in"]
                    .as_array()
                    .is_some_and(|a| a.iter().any(|x| x == "guest"))
            });
        let view_only = d
            .methods
            .as_ref()
            .is_some_and(|m| m["anonymous"].as_bool() == Some(true));
        // A view-only site has nothing to sign in with.
        let passwords = passwords && !view_only;
        let mut guest = false;
        let mut look = false;
        crate::dialog::window("Sign in to a server", ctx)
            .resizable(false)
            .anchor(egui::Align2::CENTER_TOP, [0.0, 120.0])
            .open(&mut open)
            .show(ctx, |ui| {
                egui::Grid::new("sign-in-server")
                    .num_columns(2)
                    .show(ui, |ui| {
                        let l = ui.label("Server");
                        let r = ui
                            .add(
                                egui::TextEdit::singleline(&mut d.url)
                                    .hint_text("https://patina.example.org")
                                    .desired_width(280.0),
                            )
                            .labelled_by(l.id);
                        if r.changed() {
                            d.methods = None;
                            d.checked.clear();
                        }
                        if r.lost_focus() && d.checked != d.url && !d.url.trim().is_empty() {
                            check = true;
                        }
                        ui.end_row();
                    });
                if !providers.is_empty() {
                    ui.add_space(8.0);
                    for (id, label) in &providers {
                        let b = crate::theme::primary_button(label.as_str())
                            .min_size(egui::vec2(ui.available_width(), 28.0));
                        if ui.add(b).clicked() {
                            sso = Some(id.clone());
                        }
                    }
                    if !cfg!(target_arch = "wasm32")
                        && ui
                            .small_button("No browser here? Sign in with a code instead")
                            .on_hover_text(
                                "Shows a short code to type into a browser on another device",
                            )
                            .clicked()
                    {
                        device = true;
                    }
                    if passwords {
                        ui.add_space(6.0);
                        ui.vertical_centered(|ui| ui.weak("or with a password"));
                    }
                }
                if passwords {
                    ui.add_space(4.0);
                    egui::Grid::new("sign-in").num_columns(2).show(ui, |ui| {
                        let l = ui.label("Login");
                        ui.add(egui::TextEdit::singleline(&mut d.login).desired_width(280.0))
                            .labelled_by(l.id);
                        ui.end_row();
                        let l = ui.label("Password");
                        let r = ui
                            .add(
                                egui::TextEdit::singleline(&mut d.password)
                                    .password(true)
                                    .desired_width(280.0),
                            )
                            .labelled_by(l.id);
                        if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            go = true;
                        }
                        ui.end_row();
                    });
                }
                if view_only {
                    ui.add_space(6.0);
                    ui.weak("This site is view-only: anyone may look, nobody signs in.");
                    let b = crate::theme::primary_button("Open")
                        .min_size(egui::vec2(ui.available_width(), 28.0));
                    if ui.add(b).clicked() {
                        look = true;
                    }
                }
                if guests {
                    ui.add_space(6.0);
                    ui.vertical_centered(|ui| ui.weak("or without an account"));
                    if ui
                        .add(
                            egui::Button::new("Try it as a guest")
                                .min_size(egui::vec2(ui.available_width(), 28.0)),
                        )
                        .on_hover_text(
                            "A new account with no password, for as long as this sign-in lasts",
                        )
                        .clicked()
                    {
                        guest = true;
                    }
                }
                if let Some(e) = &d.error {
                    ui.colored_label(crate::theme::tokens::ERROR, e);
                }
                if passwords {
                    #[cfg(not(target_arch = "wasm32"))]
                    ui.weak("The server is remembered; your password is not.");
                    #[cfg(target_arch = "wasm32")]
                    ui.weak(
                        "Started with `patina serve`? Its account has no password: run \
                         `patina serve` again on that computer and open the link it prints.",
                    );
                    let row = egui::vec2(ui.available_width(), 28.0);
                    let rtl = egui::Layout::right_to_left(egui::Align::Center);
                    ui.allocate_ui_with_layout(row, rtl, |ui| {
                        let b = if providers.is_empty() {
                            crate::theme::primary_button("Sign in")
                        } else {
                            egui::Button::new("Sign in")
                        };
                        if ui.add(b).clicked() {
                            go = true;
                        }
                    });
                }
            });
        if check {
            d.checked = d.url.clone();
            let args = serde_json::json!({ "url": d.url });
            match self.invoke("server.sign-in-methods", &args, Source::User) {
                Ok(m) => {
                    d.methods = Some(m);
                    d.error = None;
                }
                Err(e) => d.error = Some(e),
            }
        }
        if let Some(provider) = sso {
            let args = serde_json::json!({ "url": d.url, "provider": provider });
            match self.invoke("server.sign-in-sso", &args, Source::User) {
                Ok(_) => return,
                Err(e) => d.error = Some(e),
            }
        }
        if device {
            let args = serde_json::json!({ "url": d.url });
            match self.invoke("server.sign-in-device", &args, Source::User) {
                Ok(_) => return,
                Err(e) => d.error = Some(e),
            }
        }
        if look {
            let args = serde_json::json!({ "url": d.url });
            match self.invoke("server.open-view-only", &args, Source::User) {
                Ok(_) => return,
                Err(e) => d.error = Some(e),
            }
        }
        if guest {
            let args = serde_json::json!({ "url": d.url });
            match self.invoke("server.sign-in-guest", &args, Source::User) {
                Ok(_) => return,
                Err(e) => d.error = Some(e),
            }
        }
        if go {
            let args =
                serde_json::json!({ "url": d.url, "login": d.login, "password": d.password });
            match self.invoke("server.sign-in", &args, Source::User) {
                Ok(_) => return,
                Err(e) => d.error = Some(e),
            }
        }
        if open {
            self.state.sign_in = Some(d);
        }
    }

    fn about_dialog(&mut self, ctx: &egui::Context) {
        if !self.about {
            return;
        }
        let mut open = !crate::dialog::escape(ctx);
        crate::dialog::window("About Patina", ctx)
            .resizable(false)
            .open(&mut open)
            .show(ctx, |ui| {
                if let Some(icon) = app_icon(ui.ctx()) {
                    ui.add(
                        egui::Image::new(&icon)
                            .fit_to_exact_size(egui::Vec2::splat(96.0))
                            .alt_text("Patina logo"),
                    );
                }
                ui.label(egui::RichText::new("Patina").size(22.0).strong());
                ui.label(format!("Version {}", env!("CARGO_PKG_VERSION")));
                ui.add_space(6.0);
                ui.label("Cancer imaging: pathology slides and radiology scans. MIT licence.");
                ui.weak("Inter typeface: SIL Open Font License 1.1. Phosphor icons: MIT.");
                ui.hyperlink("https://github.com/jim-bo/patina");
            });
        self.about = open;
    }

    /// My work and Templates, when open (Workflows menu).
    fn workflow_windows(&mut self, ctx: &egui::Context) {
        let shell = self.options.shell;
        let st = &mut self.state;
        if st.workflow_windows.my_work {
            let local = st.library.as_ref().map(|l| &l.work);
            let servers: Vec<(String, String, Option<&patina_core::work::MyWork>)> = st
                .servers
                .entries
                .iter()
                .filter(|e| e.store.is_some())
                .map(|e| (e.url.clone(), e.label(), e.work.as_ref()))
                .collect();
            crate::workflows_ui::my_work_window(ctx, local, &servers, &mut self.pending);
        }
        if let Some(view) = &mut st.workflow_windows.templates {
            crate::workflows_ui::templates_window(ctx, view, &mut self.pending);
        }
        if let Some(p) = &st.workflow_windows.local_progress {
            crate::work_ui::progress_window(ctx, "local", p, &mut self.pending);
        }
        #[cfg(not(target_arch = "wasm32"))]
        crate::pixels::dialog(ctx, &mut st.pixel_dialog, &mut self.pending);
        #[cfg(not(target_arch = "wasm32"))]
        {
            let done = st.slide_qc.poll();
            crate::qc_ui::take_in(st, &done);
            let targets = match st.project_selection().len() {
                0 => usize::from(st.open_project_slide_id().is_some()),
                n => n,
            };
            // The switch is for the slide on the canvas, once QC has read it.
            let blackout = st
                .slide
                .as_ref()
                .is_some_and(|s| crate::blackout::ready(&s.annotations))
                .then(|| (!st.hidden.contains(&Layer::Blackout), st.background_fill()));
            let pending = &mut self.pending;
            let learn = !st.guides.running();
            let clusters: Vec<String> = st.clusters.places().into_iter().map(|p| p.name).collect();
            crate::qc_ui::dialog(
                ctx,
                &mut st.slide_qc,
                targets,
                blackout,
                learn,
                &clusters,
                pending,
            );
            st.poll_clusters();
            crate::clusters::dialog(ctx, &mut st.clusters, targets, pending);
            if st.trident.is_open() {
                st.trident.follow(st.slide_key());
                let (outlined, may) = (crate::trident::outlined(st), st.may_annotate());
                let um = st.slide_info().and_then(|i| i.microns_per_pixel);
                crate::trident::window(ctx, &mut st.trident, outlined, may, um, pending);
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        st.alignments_window(ctx, &mut self.pending);
        #[cfg(not(target_arch = "wasm32"))]
        {
            let phi = crate::figure::phi_issues(st);
            crate::figure::window(ctx, &mut st.figures, phi, &mut self.pending);
        }
        st.tell_sent_back();
        // The open slide's workflow tasks, on a server or in a library
        // project with runs: load them when another slide opens.
        let open = st.project.as_ref().and_then(|p| {
            let server = match &p.server_url {
                Some(u) => u.clone(),
                None if p.in_library && !p.library_view => "local".to_owned(),
                None => return None,
            };
            Some((server, p.id.to_string(), p.open.as_ref()?.slide.to_string()))
        });
        // A library project without runs has no tasks to load: note the
        // slide as seen, so the library is asked once per slide.
        #[cfg(not(target_arch = "wasm32"))]
        if let Some((server, project, slide)) = &open
            && server == "local"
            && st.workflow_windows.tasks.slide.as_deref() != Some(slide.as_str())
        {
            let runs = st.library.as_ref().is_some_and(|l| {
                l.store.workflow_runs(Some(project)).is_ok_and(|r| {
                    r.iter()
                        .any(|w| w.template != patina_core::workflow::PHI_REVIEW)
                })
            });
            if !runs {
                st.workflow_windows.tasks = crate::workflows_ui::Tasks {
                    slide: Some(slide.clone()),
                    ..Default::default()
                };
            }
        }
        match open {
            // The page round the canvas shows them (`SlideCheck.svelte`).
            _ if shell => {}
            Some((server, project, slide))
                if st.slide.is_some()
                    && st.workflow_windows.tasks.slide.as_deref() != Some(slide.as_str()) =>
            {
                st.workflow_windows.tasks.slide = Some(slide.clone());
                self.pending.push((
                    "workflow.tasks",
                    serde_json::json!({ "server": server, "project": project, "slide": slide }),
                ));
            }
            Some(_) if st.slide.is_some() => {
                if let Some(s) = &st.slide {
                    st.workflow_windows.tasks.look_at(&s.annotations);
                }
                // Beside the slide it is about, not over a project page or
                // My work.
                if st.current_place() == crate::nav::Place::Viewer {
                    crate::workflows_ui::tasks_window(
                        ctx,
                        &mut st.workflow_windows.tasks,
                        st.side_width,
                        &mut self.pending,
                    );
                }
            }
            _ => {
                st.workflow_windows.tasks = Default::default();
            }
        }
    }

    fn url_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut url) = self.state.url_dialog.take() else {
            return;
        };
        let mut open = !crate::dialog::escape(ctx);
        let mut go = false;
        crate::dialog::window("Open from server", ctx)
            .resizable(false)
            .open(&mut open)
            .show(ctx, |ui| {
                let l = ui.label("Server or slide URL, from patina-server:");
                let r = ui
                    .add(
                        egui::TextEdit::singleline(&mut url)
                            .hint_text("https://patina.example.org")
                            .desired_width(360.0),
                    )
                    .labelled_by(l.id);
                // Enter takes the keyboard away from the field.
                let left = r.lost_focus();
                r.request_focus();
                if left && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    go = true;
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let some = !url.trim().is_empty();
                    let r = ui.add_enabled(some, crate::theme::primary_button("Open"));
                    if r.on_disabled_hover_text("Type an address first").clicked() {
                        go = true;
                    }
                });
            });
        if go && !url.trim().is_empty() {
            self.state.open_target(url.trim());
        } else if open {
            self.state.url_dialog = Some(url);
        }
    }

    fn canvas(&mut self, ui: &mut egui::Ui) {
        let shell = self.options.shell;
        let ctx = ui.ctx().clone();
        // With several panes the main slide is pane 0, the first cell.
        let multi = self.state.compare.pane_count() > 1;
        let sense = if multi {
            Sense::hover()
        } else {
            Sense::click_and_drag()
        };
        let (full_response, painter) = ui.allocate_painter(ui.available_size(), sense);
        painter.rect_filled(full_response.rect, 0.0, crate::theme::tokens::BG_CANVAS);
        // Panes sit side by side in the uncovered part; one slide alone
        // fills the canvas, under whatever floats over it.
        let clear_e = to_erect(self.state.clear_of(to_rect(full_response.rect)));
        let pane_rects = self.compare_layout(if multi { clear_e } else { full_response.rect });
        let response = if multi {
            ui.interact(
                pane_rects[0],
                ui.scope_id().with("compare-pane-0"),
                Sense::click_and_drag(),
            )
        } else {
            full_response
        };
        let screen_e = pane_rects[0];
        let painter = painter.with_clip_rect(screen_e.union(pane_rects[pane_rects.len() - 1]));
        let st = &mut self.state;
        let screen = to_rect(screen_e);
        if st.screen != screen {
            // The page around the canvas is told at the start of a frame:
            // without another it would keep the size from before.
            ctx.request_repaint();
        }
        let me = patina_api::Viewer::actor(st);
        st.screen = screen;
        st.ppp = f64::from(ctx.pixels_per_point());
        st.frame += 1;
        let (frame, screen, ppp) = (st.frame, st.screen, st.ppp);
        let clear = st.clear();
        let map_room = st.map_room(to_erect(clear));
        let (hidden, read_only) = (st.hidden_shapes(), !st.may_annotate());
        let compared = st.compared().cloned();

        let Some(s) = &mut st.slide else {
            self.idle_frames = self.idle_frames.saturating_add(1);
            painter.text(
                screen_e.center(),
                egui::Align2::CENTER_CENTER,
                "Open a slide or a scan, drop one here, or try the demo slide (File menu).",
                egui::FontId::proportional(18.0),
                Color32::from_gray(180),
            );
            return;
        };
        let Some(renderer) = &mut st.renderer else {
            painter.text(
                screen_e.center(),
                egui::Align2::CENTER_CENTER,
                "No wgpu renderer: Patina cannot draw slides on this system.",
                egui::FontId::proportional(18.0),
                crate::theme::tokens::ERROR,
            );
            return;
        };
        s.poll_jobs(&ctx);

        // Re-blend multichannel tiles on the GPU after a display change,
        // then upload tiles that finished loading.
        renderer.set_displays(s.generation, &s.displays);
        s.take_tiles(renderer, &ctx, frame);

        let info = s.info().clone();
        let mut fresh = false;
        let mut vp = *s.viewport.get_or_insert_with(|| {
            let mut v = Viewport::fit_clear(&info, screen, clear);
            if let Some(z) = self.options.zoom.take() {
                v.zoom *= z;
            } else {
                fresh = true;
            }
            v
        });
        if fresh {
            s.auto_fit = Some((clear, vp));
        }
        // A page that hides the canvas, as the browser does while another of
        // its pages is open, leaves it no size: the view stays as it is.
        let unseen = screen.width() <= 0.0 || screen.height() <= 0.0;
        // Still the opening fit, on a canvas of another size: fit again.
        // Any other view (panned, zoomed, set by a command) ends it.
        match s.auto_fit {
            Some((_, fit)) if vp != fit => s.auto_fit = None,
            Some((r, _)) if r != clear && !unseen => {
                vp = Viewport::fit_clear(&info, screen, clear);
                vp.clamp_clear(&info, screen, clear);
                s.auto_fit = Some((clear, vp));
            }
            _ => {}
        }

        // The overview takes clicks before the canvas does. A page drawing
        // its own HTML around the canvas draws its own overview.
        let overview_rect = s
            .overview
            .as_ref()
            .filter(|_| !st.hidden.contains(&Layer::Overview) && !shell)
            .zip(map_room)
            .map(|(t, room)| {
                let bar = !st.hidden.contains(&Layer::ScaleBar) && info.microns_per_pixel.is_some();
                overview_rect(
                    room,
                    t.size_vec2(),
                    st.prefs.overview_corner(),
                    bar,
                    st.compare.pane_count() == 1,
                )
            });
        st.overview_screen = overview_rect.map(to_rect);
        let mut overview_dragging = false;
        if let Some(r) = overview_rect {
            let resp = ui
                .interact(r, ui.scope_id().with("overview"), Sense::click_and_drag())
                .on_hover_text("Click or drag to move the view. Right-click to move or hide the overview (Shift+O).");
            let mut hide = false;
            resp.context_menu(|ui| {
                ui.label(egui::RichText::new("Overview corner").weak());
                let now = st.prefs.overview_corner();
                for c in crate::prefs::Corner::ALL {
                    if ui.radio(now == c, c.label()).clicked() {
                        st.prefs.set_overview_corner(c);
                        ui.close();
                    }
                }
                ui.separator();
                if ui
                    .add(egui::Button::new("Hide overview").shortcut_text("Shift+O"))
                    .clicked()
                {
                    hide = true;
                    ui.close();
                }
            });
            if hide {
                st.hidden.insert(Layer::Overview);
                st.prefs.set_overview_visible(false);
            }
            if let Some(p) = resp
                .interact_pointer_pos()
                .filter(|_| resp.is_pointer_button_down_on())
            {
                vp.center = Vec2::new(
                    f64::from((p.x - r.min.x) / r.width()) * info.width() as f64,
                    f64::from((p.y - r.min.y) / r.height()) * info.height() as f64,
                );
                overview_dragging = true;
            }
        }

        // Annotation tools take the primary button; the middle and
        // secondary buttons always pan.
        let tools = if overview_dragging {
            annotate::Outcome {
                pan: false,
                double_click_zoom: false,
                edits: Vec::new(),
                said: None,
            }
        } else {
            let (source, displays, wand) = (&s.source, &s.displays, &mut st.wand);
            let downsample = 1.0 / vp.zoom;
            let mut grow =
                |p, r, sens| wand.region(source.as_ref(), displays, downsample, p, r, sens);
            st.draw.read_only = read_only;
            st.draw.hidden = hidden.clone();
            st.draw.me.clone_from(&me);
            let out = annotate::input(
                &mut st.draw,
                st.tool,
                st.selection_mode,
                &response,
                &ctx,
                &vp,
                screen,
                &s.annotations,
                &mut grow,
            );
            if !st.draw.stroking() {
                st.wand.clear();
            }
            out
        };
        // From here on someone works on what is under the pointer, so a card
        // that opens doesn't fit the slide again.
        if !tools.edits.is_empty() || st.draw.under_way() {
            s.auto_fit = None;
        }
        if let Some(why) = tools.said {
            st.notice = Some(Notice::news(why));
        }
        // A click on a note's pin opens the note, and picks nothing under it.
        let pin = response
            .interact_pointer_pos()
            .filter(|_| {
                response.clicked() && st.tool == Tool::Move && !st.hidden.contains(&Layer::Notes)
            })
            .and_then(|p| {
                let to_screen = |p: [f64; 2]| {
                    let q = vp.slide_to_screen(Vec2::new(p[0], p[1]), screen);
                    Pos2::new(q.x as f32, q.y as f32)
                };
                // A finger is less exact than a mouse.
                let reach = if ctx.input(|i| i.any_touches() || i.has_touch_screen()) {
                    22.0
                } else {
                    12.0
                };
                s.notes.pin_under(&to_screen, p, reach)
            });
        let on_pin = pin.is_some();
        if let Some(id) = pin {
            s.notes.pick(id);
            // In the browser the page shows the note.
            if !shell {
                st.hidden.remove(&Layer::NotesPanel);
            }
        } else {
            self.pending.extend(tools.edits);
        }
        // A click on a detection (and no annotation) selects it in the
        // measurement table, as in QuPath.
        if response.clicked()
            && !on_pin
            && st.tool == Tool::Move
            && !st.hidden.contains(&Layer::Detections)
            && !s.detections.is_empty()
            && let Some(p) = response.interact_pointer_pos()
        {
            let q = vp.screen_to_slide(to_vec(p), screen);
            let tol = 4.0 / vp.zoom;
            let on_screen = |a: &patina_core::annotation::Annotation| hidden.shows(a);
            if s.annotations
                .hit_test_where([q.x, q.y], tol, on_screen)
                .is_none()
            {
                let hit = s.detections.hit_test([q.x as f32, q.y as f32]);
                let shift = ctx.input(|i| i.modifiers.shift);
                if let Some(i) = hit {
                    // The cell joins the shared selection, so the plots
                    // and the table show it too; Shift adds to it.
                    self.pending.push((
                        "selection.set",
                        serde_json::json!({"indices": [i], "op": if shift { "add" } else { "set" }}),
                    ));
                } else if hit != s.detections.selected() {
                    s.detections.select(hit);
                }
            }
        }
        if response.hovered() && st.tool != Tool::Move {
            ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
        }

        // Input: drag to pan, scroll or pinch to zoom at the pointer.
        let pan_drag = response.dragged_by(egui::PointerButton::Middle)
            || response.dragged_by(egui::PointerButton::Secondary)
            || (response.dragged_by(egui::PointerButton::Primary) && tools.pan);
        if pan_drag && !overview_dragging {
            let d = response.drag_delta();
            vp.pan_by_screen(Vec2::new(f64::from(d.x), f64::from(d.y)));
        }
        let held = (tools.pan && !overview_dragging)
            .then(|| still_held(&ctx, &response))
            .flatten();
        if let Some(d) = held {
            vp.pan_by_screen(Vec2::new(f64::from(d.x), f64::from(d.y)));
        }
        if response.hovered() || held.is_some() {
            let (scroll, pinch, pointer, source) = ctx.input(|i| {
                (
                    i.smooth_scroll_delta(),
                    i.zoom_delta(),
                    i.pointer.hover_pos(),
                    last_wheel_source(&i.events),
                )
            });
            // A trackpad pans, as in Maps and Preview: two fingers move the
            // slide and pinching zooms. A mouse wheel zooms. egui eases
            // scrolling out over a few frames, so what drove it is kept
            // until the next scroll event.
            let source_id = egui::Id::unique("canvas-scroll-source");
            if let Some(src) = source {
                ctx.data_mut(|d| d.insert_temp(source_id, src));
            }
            let moves = st.slide_scroll.map_or_else(
                || {
                    matches!(
                        ctx.data(|d| d.get_temp::<egui::MouseWheelSource>(source_id)),
                        Some(egui::MouseWheelSource::Trackpad | egui::MouseWheelSource::Momentum)
                    )
                },
                |does| does == patina_api::SlideScroll::Move,
            );
            let scroll = if moves {
                if scroll != egui::Vec2::ZERO {
                    vp.pan_by_screen(Vec2::new(f64::from(scroll.x), f64::from(scroll.y)));
                }
                0.0
            } else {
                scroll.y
            };
            let factor = (f64::from(scroll) * 0.002).exp() * f64::from(pinch);
            if (factor - 1.0).abs() > 1e-6 {
                let anchor = pointer.map_or(screen.center(), to_vec);
                vp.zoom_at(anchor, factor, &info, screen);
            }
        }
        if response.double_clicked() && tools.double_click_zoom {
            let anchor = response
                .interact_pointer_pos()
                .map_or(screen.center(), to_vec);
            vp.zoom_at(anchor, 2.0, &info, screen);
        }

        // --bench drives the view itself once the first screen has loaded.
        let bench_on = self.options.bench
            && self.bench.start.is_some()
            && !self.bench.done
            && matches!(self.bench.phase, BenchPhase::Pan | BenchPhase::PanAll);
        if bench_on {
            let dt = f64::from(ctx.input(|i| i.stable_dt)).min(0.1);
            vp.pan_by_screen(Vec2::new(-self.bench.dir * BENCH_SPEED * dt, 0.0));
            let half_w = screen.width() / 2.0 / vp.zoom;
            if vp.center.x + half_w >= info.width() as f64 {
                self.bench.dir = -1.0;
            } else if vp.center.x - half_w <= 0.0 {
                self.bench.dir = 1.0;
            }
        }
        if !unseen {
            vp.clamp_clear(&info, screen, clear);
        }
        s.viewport = Some(vp);
        if fresh && let Some(a) = &mut s.auto_fit {
            a.1 = vp;
        }

        // Draw from the coarsest level down to the target level, so coarse
        // tiles show underneath while sharper ones load.
        let target = vp.level(&info, ppp);
        let coarsest = info.coarsest_level();
        let mut quads = Vec::new();
        let mut missing_target = Vec::new();
        let mut missing_coarse = Vec::new();
        let mut holes = 0usize;
        let mut shown = 0;
        let generation = s.generation;
        for level in (target..=coarsest).rev() {
            for t in vp.visible_tiles(&info, level, screen) {
                shown += 1;
                if renderer.touch(&t.key, frame) {
                    quads.push((t.key, to_erect(t.screen_rect)));
                    if renderer.is_current(&t.key, generation) {
                        continue;
                    }
                    // Blended with old channel settings: keep drawing it,
                    // but load it again.
                } else if level == target
                    && !(target + 1..=coarsest).any(|l| {
                        Viewport::parent_at(&info, t.key, l).is_some_and(|p| renderer.contains(&p))
                    })
                {
                    holes += 1;
                }
                if s.failed.waiting(&t.key) {
                    continue;
                }
                if level == target {
                    missing_target.push(t.key);
                } else if level == coarsest {
                    missing_coarse.push(t.key);
                }
            }
        }
        // The coarsest level is tiny and is the fallback for everything else,
        // so load it first, then the screen, then the prefetch ring.
        let all_loaded = missing_coarse.is_empty() && missing_target.is_empty();
        s.channels_loading = missing_target
            .iter()
            .any(|k| renderer.missing_channels(k).is_some());
        if s.stats_job.is_some() {
            // Multichannel slides wait for statistics, which set the first
            // display ranges, rather than blend every tile twice.
            s.loader.set_wanted(Vec::new());
        } else {
            let mut wanted = missing_coarse;
            wanted.extend(missing_target);
            let ahead = vp.prefetch_tiles(&info, target, screen, PREFETCH_MARGIN);
            wanted.extend(
                renderer
                    .prefetch(ahead, shown, MAX_TEXTURES, frame)
                    .into_iter()
                    .filter(|k| !renderer.is_current(k, generation) && !s.failed.waiting(k)),
            );
            // A tile whose planes lack a newly shown channel reads only that.
            let wanted = wanted
                .into_iter()
                .map(|k| (k, renderer.missing_channels(&k)))
                .collect();
            s.loader.set_wanted_partial(wanted);
        }

        // The pixel under the cursor, at the level on screen.
        st.readout = response
            .hover_pos()
            .filter(|p| screen_e.contains(*p))
            .and_then(|p| s.readout(&ctx, vp.screen_to_slide(to_vec(p), screen), target));
        renderer.evict(MAX_TEXTURES, |k| k.level == coarsest);

        painter.add(renderer.paint_callback(screen_e, &quads, st.adjust));
        // Nothing to draw yet: say so, rather than show a black canvas.
        // A canvas still showing this is not settled, even when no tile is
        // wanted yet (the first frames after a slide opens).
        let drew_nothing = quads.is_empty() && s.failed.is_empty();
        if quads.is_empty() {
            let text = if !s.failed.is_empty() && shell {
                // The page says why, wherever it has room (`problem`).
                "This slide can't be shown."
            } else if !s.failed.is_empty() {
                "This slide can't be shown. The message at the bottom left says why."
            } else if s.stats_job.is_some() {
                "Reading the channels…"
            } else {
                "Loading the slide…"
            };
            painter.text(
                screen_e.center(),
                egui::Align2::CENTER_CENTER,
                text,
                egui::FontId::proportional(18.0),
                Color32::from_gray(180),
            );
        }
        let overlay_loaded = self.compare_paint_overlay(&painter, screen_e);
        let labels = self.state.sheet_labels();
        let st = &mut self.state;
        let (hidden, read_only) = (st.hidden_shapes(), !st.may_annotate());
        let fill = st.background_fill();
        // A model's scale starts below the words that say whose slide it is.
        let mut below = to_erect(clear);
        if let Some(y) = compare::header_bottom(st, &painter, screen_e) {
            below.min.y = below.min.y.max(y - 6.0);
        }
        let status_up = st.status_shown(ctx.input(|i| i.time));
        let Some(s) = &mut st.slide else { return };

        let painter = painter.with_clip_rect(screen_e);
        let blackout =
            !st.hidden.contains(&Layer::Blackout) && crate::blackout::ready(&s.annotations);
        let flagged = !st.hidden.contains(&Layer::BlackoutFlagged);
        if blackout {
            let size = [info.width() as f64, info.height() as f64];
            let at = |x: f64, y: f64| {
                let p = vp.slide_to_screen(Vec2::new(x, y), screen);
                Pos2::new(p.x as f32, p.y as f32)
            };
            let slide = ERect::from_min_max(at(0.0, 0.0), at(size[0], size[1]));
            let set = &s.annotations;
            let look = (fill, flagged);
            crate::blackout::paint(&painter, &mut s.blackout, set, size, slide, look);
        }
        let opts = annotate::PaintOptions {
            show: !st.hidden.contains(&Layer::Annotations),
            // Only the differences are filled while two people are compared.
            fill: !st.hidden.contains(&Layer::AnnotationFill) && compared.is_none(),
            names: !st.hidden.contains(&Layer::AnnotationNames),
            labels,
            hidden,
            read_only,
            people: annotate::people_colors(
                &s.annotations,
                st.people.by_person || compared.is_some(),
            ),
        };
        let cells_shown = !st.hidden.contains(&Layer::Detections);
        let size = [info.width() as f64, info.height() as f64];
        (s.searched).look(&s.detections, &s.annotations, size, cells_shown);
        s.searched.paint(&painter, &vp, screen);
        if cells_shown {
            s.cell_sets.paint(&painter, &vp, screen, st.draw.opacity);
            analysis::paint(
                &painter,
                &s.detections,
                s.annotations.classes(),
                &vp,
                screen,
                !st.hidden.contains(&Layer::DetectionFill),
                info.channels.is_rgb(),
                st.draw.opacity,
                &st.det_filter,
                st.outlines.as_mut(),
            );
        }
        #[cfg(not(target_arch = "wasm32"))]
        st.transcripts.paint(&painter, &vp, screen);
        let maps = !st.hidden.contains(&Layer::DensityMaps)
            && s.explore.densities.iter().any(|l| l.visible);
        if !st.hidden.contains(&Layer::Detections)
            && let Some((by, _)) = s.detections.colored_by()
        {
            crate::genes::legend(&painter, by, to_erect(clear), maps, status_up);
        }
        if !st.hidden.contains(&Layer::DensityMaps) && !s.explore.densities.is_empty() {
            crate::explore_ui::paint_densities(
                &painter,
                &ctx,
                &s.explore,
                &mut st.explore_ui,
                &vp,
                screen,
                screen_e,
            );
        }
        #[cfg(not(target_arch = "wasm32"))]
        st.trident.paint(&painter, &vp, screen);
        let hover = ctx.input(|i| i.pointer.hover_pos());
        if !st.hidden.contains(&Layer::Predictions) && !s.predictions.is_empty() {
            crate::predictions::paint(
                &painter,
                &ctx,
                &mut s.predictions,
                &vp,
                screen,
                screen_e,
                below,
                hover,
            );
        }
        if let Some(between) = compared.filter(|_| opts.show) {
            let d = s.differ.of(&s.annotations, &between);
            let alpha = 0.55 * st.draw.opacity;
            annotate::paint_differences(&painter, d, &between, &opts, alpha, &vp, screen);
        }
        annotate::paint(
            &painter,
            &s.annotations,
            &st.draw,
            st.tool,
            &vp,
            screen,
            hover,
            &opts,
        );
        if !st.hidden.contains(&Layer::Notes)
            && (!s.notes.set.notes.is_empty() || s.notes.focus.is_some() || s.notes.show_trail)
        {
            let to_screen = |p: [f64; 2]| {
                let q = vp.slide_to_screen(Vec2::new(p[0], p[1]), screen);
                egui::Pos2::new(q.x as f32, q.y as f32)
            };
            let now = ctx.input(|i| i.time);
            if crate::notes::paint(&painter, &mut s.notes, &to_screen, hover, now) {
                ctx.request_repaint_after(std::time::Duration::from_millis(200));
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(h) = &mut st.here {
            let to_screen = |p: [f64; 2]| {
                let q = vp.slide_to_screen(Vec2::new(p[0], p[1]), screen);
                Pos2::new(q.x as f32, q.y as f32)
            };
            let to_slide = |p: Pos2| {
                let q = vp.screen_to_slide(Vec2::new(p.x.into(), p.y.into()), screen);
                [q.x, q.y]
            };
            let part = to_erect(clear);
            let (a, b) = (to_slide(part.min), to_slide(part.max));
            // With panes to compare, only the face shows.
            let alone = st.compare.pane_count() == 1;
            let now = ctx.input(|i| i.time);
            let waits = h.look(
                alone.then_some([a[0], a[1], b[0], b[1]]),
                response.hover_pos().filter(|_| alone).map(to_slide),
                st.prefs.show_my_pointer(),
                now,
            );
            if waits {
                ctx.request_repaint_after(std::time::Duration::from_secs(1));
            }
            if alone {
                crate::here::paint(&painter, h, &to_screen, screen_e);
            }
        }
        if blackout {
            crate::blackout::label(&painter, to_erect(clear), flagged);
        }
        let mut lens_busy = false;
        if !st.hidden.contains(&Layer::Lens) {
            let names = match &info.channels {
                Channels::Multi { channels, .. } => {
                    channels.iter().map(|c| c.name.clone()).collect()
                }
                Channels::Rgb => Vec::new(),
            };
            let dets = (!st.hidden.contains(&Layer::Detections))
                .then_some((&s.detections, s.annotations.classes()));
            lens_busy = st.lens.paint(
                &painter,
                &s.source,
                &info,
                &s.displays,
                st.adjust,
                &vp,
                screen,
                screen_e,
                hover,
                ppp,
                frame,
                &ctx,
                dets,
                &names,
            );
        }
        let bar = (!st.hidden.contains(&Layer::ScaleBar))
            .then(|| draw_scale_bar(&painter, to_erect(clear), &info, &vp))
            .flatten();
        self.compare_paint_pane0_extras(&painter, screen_e);
        let st = &mut self.state;
        let Some(s) = &mut st.slide else { return };
        if let (Some(r), Some(t)) = (overview_rect, &s.overview) {
            draw_overview(&painter, r, t, &info, &vp, screen);
        }

        let loading = s.loader.busy()
            || s.jobs_pending()
            || st.analysis.is_some()
            || st.measure.is_some()
            || st.embed.is_some()
            || lens_busy;
        #[cfg(not(target_arch = "wasm32"))]
        let loading = loading || st.xenium.is_some() || st.transcripts.busy();
        let panes = if st.compare.active() {
            self.compare_paint_panes(ui, &pane_rects, &response, bar)
        } else {
            compare::PanesFrame { loaded: true }
        };
        // What failed is said elsewhere, and so is an empty canvas.
        let finished = drew_nothing || (all_loaded && overlay_loaded && panes.loaded);
        self.state.note_unfinished(&ctx, !finished);
        let all_loaded = all_loaded && !drew_nothing && overlay_loaded && panes.loaded;
        let dt = ctx.input(|i| i.unstable_dt);
        if self.options.bench {
            self.bench_frame(&ctx, all_loaded, holes, dt);
        }
        if all_loaded && !loading {
            self.idle_frames = self.idle_frames.saturating_add(1);
        } else {
            self.idle_frames = 0;
        }
    }

    /// True when every visible tile, the overview and the associated images
    /// have loaded and stayed so for a few frames. Tests and automation wait
    /// on this.
    pub fn is_settled(&self) -> bool {
        if self.state.servers.busy() || self.state.server_job.is_some() {
            return false;
        }
        #[cfg(not(target_arch = "wasm32"))]
        if self.state.download.is_some()
            || self.state.compare.job.is_some()
            || self.state.slide_qc.running()
            || self.state.guides.fetching()
            || self.state.alignments.busy()
            || self.state.local_run.is_some()
            || self.state.anatomy.running()
            || self.state.features.running()
            || (self.state.scan_findings.as_ref()).is_some_and(scan_findings::ScanFindings::busy)
            || self.state.methods.running()
            || self.state.xenium.is_some()
            || self.state.transcripts.busy()
            || (self.state.series.as_ref()).is_some_and(|v| v.outlines.reading_kept())
        {
            return false;
        }
        // Slides just added are still being read, and their thumbnails made.
        if self.state.project.as_ref().is_some_and(|p| p.busy()) {
            return false;
        }
        let home = self.state.current_place() == crate::nav::Place::Home;
        self.idle_frames >= 3 && !(home && crate::home_ui::covers_busy())
    }

    /// The current view, for tests.
    pub fn viewport(&self) -> Option<Viewport> {
        self.state.viewport()
    }

    /// The view as JSON, as the automation `state` command reports it.
    pub fn state_json(&self) -> serde_json::Value {
        self.state.state_json()
    }

    /// Queue an automation command, as a script line would.
    pub fn automate(&mut self, cmd: Cmd) {
        self.auto.queue.push_back((cmd, None));
    }

    /// True while the Data catalog lists a dataset or runs a job.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn catalog_busy(&self) -> bool {
        self.state.catalog.busy() || self.state.catalog.browse.job.is_some()
    }

    /// The outcome the Data catalog shows in its action bar.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn catalog_message(&self) -> Option<String> {
        self.state
            .catalog
            .browse
            .message
            .clone()
            .map(|m| m.unwrap_or_else(|e| e))
    }

    /// True while automation commands are queued or running.
    pub fn automation_busy(&self) -> bool {
        self.auto.active()
    }

    /// Every command as JSON (id, label, description, params...), for the
    /// MCP tool list.
    pub fn registry_snapshot(&self) -> Vec<serde_json::Value> {
        self.registry
            .commands()
            .iter()
            .map(patina_api::Command::describe_json)
            .collect()
    }

    /// A way for an embedding, such as the browser build's `window.patina`
    /// and WebMCP tools, to run automation commands on the UI thread. Each
    /// command comes with a channel for its one-line JSON reply, and counts
    /// as an agent's in the undo history and action log. Replaces any
    /// earlier channel.
    pub fn page_state(&mut self) -> PageState {
        let page = PageState::default();
        self.page = Some(page.clone());
        page
    }

    /// Whether a toggle command is on: a layer shown or a tool picked.
    /// `None` for commands that are not toggles.
    fn command_on(&self, id: &str) -> Option<bool> {
        if id == "multiplex.panel" && self.state.why_no_gating_panel().is_some() {
            return Some(false);
        }
        toggled_layer(id)
            .map(|layer| self.state.layer_visible(layer))
            .or_else(|| crate::objects::tool_of(id).map(|t| self.state.tool == t))
            .or_else(|| (id == "tools.selection-mode").then_some(self.state.selection_mode))
    }

    /// Refresh [`Self::page_state`], if an embedding asked for it.
    /// The frame in shell mode: the canvas alone, and the annotation
    /// dialogs it opens (class picker, rename). Everything else is HTML.
    fn shell_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        self.state.side_width = 0.0;
        self.state.overview_screen = None;
        self.annotation_dialogs(ctx);
        self.state.insets = self.state.page_insets;
        self.state.series_rect = None;
        let slide = self.state.slide.is_some();
        if self.state.series_visible() {
            let full = ui.max_rect();
            if slide && self.state.series_show == crate::series::Show::Beside {
                self.beside(ui, full);
            } else {
                self.state.series_rect = Some(to_rect(full));
                self.series_screen(ui);
            }
        } else if slide {
            egui::CentralPanel::no_frame().show(ui, |ui| self.canvas(ui));
        } else {
            egui::CentralPanel::no_frame().show(ui, |_| {});
            self.idle_frames = self.idle_frames.saturating_add(1);
        }
    }

    /// The series and the slide side by side, or the series above the slide
    /// where the canvas is taller than wide. Each has half of what the page
    /// around the canvas leaves uncovered, and moves on its own.
    fn beside(&mut self, ui: &mut egui::Ui, full: egui::Rect) {
        const GAP: f32 = 2.0;
        let page = self.state.page_insets;
        let clear = to_erect(to_rect(full).inset(page));
        let stacked = clear.height() > clear.width();
        let (mut a, mut b) = (full, full);
        let (mut series, mut slide) = (page, page);
        if stacked {
            a.max.y = (clear.center().y - GAP / 2.0).round();
            b.min.y = a.max.y + GAP;
            (series[3], slide[1]) = (0.0, 0.0);
        } else {
            a.max.x = (clear.center().x - GAP / 2.0).round();
            b.min.x = a.max.x + GAP;
            (series[2], slide[0]) = (0.0, 0.0);
        }
        let part = |ui: &mut egui::Ui, id: &str, r: egui::Rect| {
            let mut child = ui.new_child(egui::UiBuilder::new().id_salt(id).max_rect(r));
            child.set_clip_rect(r);
            child
        };
        ui.painter()
            .rect_filled(full, 0.0, crate::theme::tokens::BORDER);
        self.state.series_rect = Some(to_rect(a));
        self.state.insets = series;
        self.series_screen(&mut part(ui, "beside-series", a));
        let loading = self.idle_frames == 0;
        self.state.insets = slide;
        self.canvas(&mut part(ui, "beside-slide", b));
        if loading {
            self.idle_frames = 0;
        }
    }

    /// The radiology slice viewer, in place of the slide canvas or in its
    /// part of it.
    fn series_screen(&mut self, ui: &mut egui::Ui) {
        let insets = if self.options.shell {
            self.state.insets.map(|x| x as f32)
        } else {
            [0.0; 4]
        };
        if let Some(p) = &mut self.state.series_pending {
            match p.poll(ui.ctx()) {
                Some(Ok(view)) => {
                    let asked = p.asked();
                    self.state.show_series(view, asked);
                }
                Some(Err(e)) => {
                    let why = format!("Could not open {}: {e}", p.name);
                    // The page says it in the scan's place, not over the
                    // image from before.
                    if !self.options.shell {
                        self.state.notice = Some(Notice::error(why.clone()));
                    }
                    self.state.series_failed = Some(why);
                    self.state.series_pending = None;
                }
                None => {
                    if !p.ui(ui, insets) {
                        egui::CentralPanel::default().show(ui, |ui| {
                            ui.centered_and_justified(|ui| ui.label("Loading series…"));
                        });
                    }
                    self.idle_frames = 0;
                    return;
                }
            }
        }
        // In shell mode the page draws the series' controls, floating over
        // the canvas's edges (`view.insets`).
        if let Some(v) = &mut self.state.series {
            v.toolbar = !self.options.shell;
            v.keys_on_hover =
                self.state.series_show == crate::series::Show::Beside && self.state.slide.is_some();
            v.insets = insets;
            v.slide_tool = Some(self.state.tool).filter(|t| *t != Tool::Move);
        }
        // Keep the scan and its list clear of a guided demo's card.
        #[cfg(not(target_arch = "wasm32"))]
        if self.state.guides.reserved() > 0.0 {
            egui::Panel::bottom("series-guide-room")
                .exact_size(self.state.guides.reserved() as f32)
                .resizable(false)
                .show_separator_line(false)
                .show(ui, |_| {});
        }
        #[cfg(not(target_arch = "wasm32"))]
        if self.state.anatomy.running() {
            egui::Panel::bottom("series-status").show(ui, |ui| {
                ui.horizontal(|ui| self.state.anatomy.progress_ui(ui, &mut self.pending));
            });
        }
        #[cfg(not(target_arch = "wasm32"))]
        if self.state.features.running() {
            egui::Panel::bottom("series-measuring").show(ui, |ui| {
                ui.horizontal(|ui| self.state.features.progress_ui(ui, &mut self.pending));
            });
        }
        #[cfg(not(target_arch = "wasm32"))]
        if !self.options.shell {
            let asked = self.state.scan_findings_ui(ui);
            self.pending.extend(asked);
        }
        let asked = self.state.series.as_mut().map(|v| v.ui(ui));
        let asked = asked.unwrap_or_default();
        self.pending.extend(asked.run);
        let refused = (self.state.series.as_mut())
            .and_then(|v| v.marks.take_refused().or_else(|| v.tell.take()));
        if let Some(why) = refused {
            self.state.notice = Some(Notice::news(why));
        }
        let loading = self.state.series.as_ref().is_some_and(|v| !v.done());
        if asked.close {
            self.state.series = None;
            self.state.series_left = Default::default();
            // Back to the list it was opened from.
            #[cfg(not(target_arch = "wasm32"))]
            if self.state.leave_scan() {
                self.pending
                    .push(("go.projects", serde_json::json!({ "tab": "scans" })));
            }
        }
        // Settled (for `wait` and screenshots) once every slice has loaded.
        self.idle_frames = if loading {
            0
        } else {
            self.idle_frames.saturating_add(1)
        };
    }

    fn publish_page_state(&self) {
        let Some(page) = &self.page else { return };
        let commands: Vec<serde_json::Value> = self
            .registry
            .commands()
            .iter()
            .filter(|c| !c.hidden)
            .map(|c| {
                let here = self.options.shell.then(|| crate::in_page::of(c.id));
                let mut j = serde_json::json!({
                    "id": c.id,
                    "reason": match here {
                        Some(InPage::MacApp) => Some(crate::in_page::NEEDS_APP.into()),
                        _ => self.state.command_disabled_reason(c),
                    },
                    "on": self.command_on(c.id),
                });
                // Find anything lists the others.
                if here == Some(InPage::Own) {
                    j["listed"] = false.into();
                }
                j
            })
            .collect();
        let s = &self.state;
        let project = s.project.as_ref();
        let place = serde_json::json!({
            "server": project.and_then(|p| p.server_url.clone()),
            "project": project.map(|p| p.id.to_string()),
            "slide": project.and_then(|p| p.open.as_ref().map(|o| o.slide.to_string())),
            "slide_name": s.open_slide_name(),
            "browser": project.is_some_and(|p| p.browser),
            "view": s.slide.as_ref().and_then(|sl| sl.viewport).map(|v| [v.center.x, v.center.y, v.zoom]),
        });
        // What a page drawing its own panels needs to know has changed,
        // so it re-reads annotations or the tool only then.
        let slide = s.slide.as_ref().map(|sl| {
            let mut display = display_json(sl, s.adjust);
            display["selected_channel"] = s.selected_channel.into();
            // Clean names from the dataset's mapping: offered, update, on.
            display["clean_names"] = sl.clean_names.as_ref().map_or(Value::Null, |c| {
                serde_json::json!({
                    "state": c.0.name(),
                    "may_change": project.is_some_and(|p| {
                        p.access.allows(patina_core::Action::Organise)
                    }),
                })
            });
            let mut slide = serde_json::json!({
                "tool": s.tool.name(),
                // The drawing tools select instead of draw.
                "selecting": s.selection_mode,
                "annotations": sl.annotations.len(),
                // Bumped when one is added, changed or taken away.
                "annotations_rev": sl.annotations.edits(),
                "annotations_unread": sl.annotations_unread,
                // Tiles that can't be shown: what to do, and the technical words.
                "problem": sl.first_error.as_ref().map(|e| serde_json::json!({
                    "advice": e.advice(s.slide_is_remote()),
                    "detail": e.detail,
                })),
                "selected": sl.annotations.selected_ids(),
                "undo": s.label_of_undo(),
                "redo": s.label_of_redo(),
                "detections": sl.detections.len(),
                // They are tiles, such as a model's scores, not cells.
                "tiles": sl.detections.are_tiles(),
                // A dashed line shows where they were looked for.
                "searched_edge": sl.searched.shown(),
                "detections_loading": s.detections_loading(),
                // Part of the view is not as sharp as it will be, or lacks a
                // channel: what to say about it.
                "still_loading": s.still_loading(),
                // They come once something shows them (the Cells task).
                "measurements_pending": s.measurements_pending(),
                // Bumped when cells are added, removed or re-classified,
                // so a cell table or gating panel knows to re-read.
                "cells_rev": sl.detections.generation(),
                // The measurement the cells are coloured by, with the ends
                // of its scale, and how many genes were counted in them.
                "color_by": sl.detections.colored_by().map(|b| b.0),
                // The colours that the numbers of genes shown at once stand for.
                "gene_colors": crate::genes::GENE_COLORS,
                "genes": sl.detections.genes().map(|g| {
                    g.features().iter().filter(|f| f.is_gene()).count()
                }),
                "cell": sl.detections.selected(),
                "cells_selected": sl.detections.cell_selection().count(),
                // Agent notes: bumped on every change, and the count.
                "notes_rev": sl.notes.generation,
                "notes": sl.notes.set.notes.len(),
                // The note whose pin was pressed last; `n` goes up each time.
                "note_picked": sl.notes.picked.as_ref().map(|(id, n)| {
                    serde_json::json!({ "id": id, "n": n })
                }),
                // Prediction layers (score maps and scored points).
                "predictions": sl.predictions.list_json(),
                "predictions_rev": sl.predictions.generation,
                // The current cells and the sets kept beside them.
                "cell_sets": sl.cell_sets.json(&sl.detections),
                "predictions_visible": !s.hidden.contains(&Layer::Predictions),
                "size": [sl.info().width(), sl.info().height()],
                // The part no card covers, as the notes take it.
                "in_view": crate::notes::NotesHost::visible_region(s).map(|(r, _)| r),
                "mpp": sl.info().microns_per_pixel,
                "hidden_cells": s.det_filter.hidden_classes,
                // Annotations by person, and whose are hidden.
                "by_person": s.people.by_person,
                "hidden_people": s.people.hidden,
                // The two whose differences are filled in.
                "differ": s.compared().map(|b| serde_json::json!({
                    "first": b.first, "second": b.second, "class": b.class,
                })),
                "draw_class": s.draw.picked_class,
                "background_fill": s.background_fill().name(),
                "scroll": match s.slide_scroll {
                    None => "auto",
                    Some(patina_api::SlideScroll::Zoom) => "zoom",
                    Some(patina_api::SlideScroll::Move) => "move",
                },
                "display": display,
            });
            // The corners of the outline being clicked.
            slide["corners"] = s.draw.corners().into();
            // How far the cells are that are on their way.
            slide["detections_read"] = s.detections_read().into();
            // The point picked by itself, counted from 1.
            let point = s.draw.picked_point(&sl.annotations);
            slide["point"] = point.map(|(_, i)| i + 1).into();
            slide
        });
        // The other slides on the canvas, each with a display of its own.
        let panes: Vec<_> = s
            .shown_slides()
            .into_iter()
            .filter(|(w, _)| *w != compare::OnCanvas::Pane(0))
            .filter_map(|(w, place)| {
                let sl = s.on_canvas(w)?;
                Some(serde_json::json!({
                    "pane": match w {
                        compare::OnCanvas::Pane(k) => serde_json::json!(k),
                        compare::OnCanvas::Overlay => serde_json::json!("overlay"),
                    },
                    "slide": match w {
                        compare::OnCanvas::Pane(k) => s.pane_slide_id(k),
                        compare::OnCanvas::Overlay => None,
                    },
                    "place": place,
                    "view": match w {
                        compare::OnCanvas::Pane(k) => s.pane_viewport(k).map(|v| [v.center.x, v.center.y, v.zoom]),
                        compare::OnCanvas::Overlay => None,
                    },
                    "name": s.name_on_canvas(w),
                    "display": display_json(sl, s.shown_adjust(w)),
                }))
            })
            .collect();
        // The slice viewer: what a page's series controls show.
        let series = match (&s.series, &s.series_pending) {
            (Some(v), _) => {
                let mut j = v.page_json();
                j["show"] = if s.slide.is_none() {
                    "only".into()
                } else {
                    s.series_show.name().into()
                };
                Some(j)
            }
            (None, Some(p)) => Some(serde_json::json!({
                "opening": p.name,
                // One slice of it is on screen already.
                "one_slice": p.has_slice(),
            })),
            _ => None,
        };
        let text = serde_json::json!({
            "place": place,
            "mode": s.current_mode().id(),
            "agent_went": s.agent_went,
            "at": s.current_place().id(),
            "follow": s.follow_agent,
            // Annotation changes that could not be saved, to be said.
            "unsaved": s.unsaved.as_ref().map(|u| serde_json::json!({
                "n": u.n,
                "text": u.text,
                "lost": u.lost,
            })),
            "ask": s.asking.as_ref().map(crate::ask::Ask::page_json),
            // In shell mode the page shows them, clear of its own cards.
            "messages": s.toasts.page_json(s.undo_step()),
            "slide": slide,
            "panes": panes,
            // How they move together.
            "link": s.compare.link.name(),
            // Going to Compare brings back the slides it had.
            "compare_kept": s.compare_is_kept(),
            // The pane last pressed: the zoom and the overview map are its.
            "active": s.active_pane_json(),
            "main_place": s.shown_slides().first().map(|(_, place)| place.clone()),
            "series": series,
            "series_failed": s.series_failed,
            // Where each is on the canvas, [left, top, right, bottom].
            "parts": {
                "series": s.series_rect.map(corners),
                // The slice's details, written on the scan.
                "details": (s.series.as_ref()).and_then(|v| v.details).map(|r| corners(to_rect(r))),
                "heading": (s.series.as_ref()).and_then(|v| v.heading).map(|r| corners(to_rect(r))),
                "names": (s.series.as_ref()).map(|v| v.names.iter().map(|r| corners(to_rect(*r))).collect::<Vec<_>>()),
                "notice": (s.series.as_ref()).and_then(|v| v.notice).map(|r| corners(to_rect(r))),
                "slide": (s.slide.is_some() && !s.slide_covered()).then(|| corners(s.screen)),
            },
            "commands": commands,
        })
        .to_string();
        let changed = match page.lock() {
            Ok(mut p) if *p != text => {
                *p = text;
                true
            }
            _ => false,
        };
        #[cfg(target_arch = "wasm32")]
        if changed {
            crate::web::page_changed();
        }
        #[cfg(not(target_arch = "wasm32"))]
        let _ = changed;
    }

    pub fn agent_channel(&mut self) -> AgentSender {
        let (tx, rx) = std::sync::mpsc::channel::<AutoJob>();
        self.auto.rx = Some(rx);
        tx
    }

    /// The last message shown, if any, for tests.
    pub fn notice(&self) -> Option<&str> {
        let waiting = self.state.notice.as_ref().map(|n| n.text.as_str());
        waiting.or(self.state.toasts.last())
    }

    /// The annotations of the open slide, for tests.
    pub fn annotations(&self) -> Option<&Annotations> {
        self.state.annotations()
    }

    /// What Find anything can offer: ids, and why one is greyed now. For
    /// tests.
    pub fn found_by_search(&self) -> Vec<(&'static str, Option<String>)> {
        let all = self.registry.commands().iter();
        all.filter(|c| crate::palette::runnable(c))
            .map(|c| (c.id, self.state.why_not_found(c)))
            .collect()
    }

    /// What a command is called, for tests.
    pub fn command_label(&self, id: &str) -> &'static str {
        self.registry.get(id).map_or("", |c| c.label)
    }

    /// The active tool, for tests.
    pub fn tool(&self) -> Tool {
        self.state.tool
    }

    /// Headless: true when a screenshot is waiting for the driver to render.
    pub fn wants_render(&self) -> bool {
        self.auto.want_render
    }

    /// Headless: hand over the frame the driver rendered.
    pub fn deliver_render(&mut self, image: egui::ColorImage) {
        self.auto.want_render = false;
        *self.auto.shot_image.lock().expect("shot lock") = Some(image);
        self.auto.shot_done.store(true, Ordering::Relaxed);
    }

    /// The next frame's injected input (automation `key`, `click`, `drag`
    /// and so on), if any.
    pub fn take_input_frame(&mut self) -> Option<Vec<egui::Event>> {
        self.auto.input.pop_front()
    }

    /// Headless: free the memory of uploads, as drawing the frame would.
    #[cfg(feature = "headless")]
    pub fn flush_gpu(&self) {
        if let Some(r) = &self.state.renderer {
            r.flush();
        }
    }

    /// True once `quit` has run (or a script failed).
    pub fn quit_requested(&self) -> bool {
        self.quit
    }

    /// Crop a window image to the canvas (unless `window`), shrink it to
    /// `max_size` on its long edge and return it as base64 with the slide
    /// region it shows.
    fn encode_capture(
        &self,
        img: &egui::ColorImage,
        max_size: u32,
        window: bool,
    ) -> Result<serde_json::Value, String> {
        use base64::Engine;
        let [w, h] = img.size;
        let bytes: Vec<u8> = img.pixels.iter().flat_map(|c| c.to_array()).collect();
        let full = image::RgbaImage::from_raw(w as u32, h as u32, bytes)
            .ok_or("screenshot buffer has the wrong size")?;
        // The image may be in physical pixels; scale the canvas rect to it.
        let k = w as f64 / self.state.ctx.content_rect().width().max(1.0) as f64;
        // The uncovered part: cards floating over the canvas hide the slide.
        let c = self.state.clear();
        let x0 = ((c.min.x * k).max(0.0) as u32).min(w as u32 - 1);
        let y0 = ((c.min.y * k).max(0.0) as u32).min(h as u32 - 1);
        let cw = ((c.width() * k) as u32).clamp(1, w as u32 - x0);
        let ch = ((c.height() * k) as u32).clamp(1, h as u32 - y0);
        let mut out = if window {
            full
        } else {
            image::imageops::crop_imm(&full, x0, y0, cw, ch).to_image()
        };
        let (ow, oh) = out.dimensions();
        let long = ow.max(oh);
        let mut shrink = 1.0;
        if max_size > 0 && long > max_size {
            shrink = f64::from(max_size) / f64::from(long);
            out = image::imageops::resize(
                &out,
                ((f64::from(ow) * shrink) as u32).max(1),
                ((f64::from(oh) * shrink) as u32).max(1),
                image::imageops::FilterType::Triangle,
            );
        }
        let mut mime = "image/png";
        let mut data = Vec::new();
        out.write_to(
            &mut std::io::Cursor::new(&mut data),
            image::ImageFormat::Png,
        )
        .map_err(|e| e.to_string())?;
        // A window full of tissue makes a PNG too big for some clients.
        if window && data.len() > PNG_MAX_BYTES {
            data.clear();
            mime = "image/jpeg";
            let rgb = image::DynamicImage::ImageRgba8(out.clone()).to_rgb8();
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut data, 90)
                .encode_image(&rgb)
                .map_err(|e| e.to_string())?;
        }
        let region = self.state.viewport().map(|vp| {
            let r = vp.slide_rect_under(self.state.clear(), self.state.screen);
            [r.min.x, r.min.y, r.max.x, r.max.y]
        });
        // A slide can be open behind Home, My work or the project's slides.
        let covered = window
            && !self.options.shell
            && self.state.current_place() != crate::nav::Place::Viewer;
        let region = region.filter(|_| !covered);
        let mut v = serde_json::json!({
            "mime_type": mime,
            "data": base64::engine::general_purpose::STANDARD.encode(&data),
            "width": out.width(),
            "height": out.height(),
            "region": region,
        });
        if window {
            v["scale"] = (k * shrink).into();
            v["settled"] = self.auto.shot_settled.into();
            // Where the slide is in the picture, when one shows.
            v["canvas"] = serde_json::json!(region.map(|_| {
                [x0, y0, x0 + cw, y0 + ch].map(|p| (f64::from(p) * shrink).round() as u32)
            }));
        }
        Ok(v)
    }

    /// Compare's list of the project's slides: drag one onto a pane, or
    /// click it to fill the first empty pane or, if it is on the canvas
    /// already, to make its pane the active one.
    fn slides_list(&mut self, ui: &mut egui::Ui) {
        let st = &mut self.state;
        let shown: Vec<Option<String>> = (0..st.compare.pane_count())
            .map(|k| st.pane_slide_id(k))
            .collect();
        let Some(p) = &mut st.project else {
            ui.weak("Open a project to compare its slides.");
            return;
        };
        // With one pane, a click makes room for a second beside it.
        let empty = match st.compare.panes.iter().position(Option::is_none) {
            Some(i) => Some(i + 1),
            None => (st.compare.pane_count() < 2).then_some(1),
        };
        let pending = &mut self.pending;
        let ctx = ui.ctx().clone();
        ui.strong("Slides");
        ui.weak(match empty {
            Some(_) => "Click to open in the next empty pane, or drag onto a pane.",
            None => "The panes are full: drag a slide onto the pane it should replace.",
        });
        let slides: Vec<_> = p.visible.iter().map(|&i| p.slides[i].clone()).collect();
        let row = 40.0;
        let mut budget = 2;
        egui::ScrollArea::vertical()
            .id_salt("compare-slides")
            .max_height(280.0)
            .show_rows(ui, row, slides.len(), |ui, range| {
                for s in &slides[range] {
                    let payload = crate::nav::DraggedSlide {
                        id: s.id.to_string(),
                    };
                    let tex = p.thumbnail(&ctx, s, &mut budget);
                    let r = ui.add_sized(
                        [ui.available_width(), row],
                        egui::Button::selectable(false, "").sense(egui::Sense::click_and_drag()),
                    );
                    r.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::accesskit::Role::Button, true, &s.name)
                    });
                    let pic = ERect::from_min_size(
                        r.rect.min + EVec2::new(4.0, 4.0),
                        EVec2::new(42.0, row - 8.0),
                    );
                    match &tex {
                        Some(t) => {
                            let size = t.size_vec2();
                            let k = (pic.width() / size.x).min(pic.height() / size.y);
                            let at = ERect::from_center_size(pic.center(), size * k);
                            egui::Image::new((t.id(), size))
                                .corner_radius(3.0)
                                .paint_at(ui, at);
                        }
                        None => {
                            ui.painter()
                                .rect_filled(pic, 4.0, crate::theme::tokens::BG_SUNKEN);
                        }
                    }
                    // Painted, not a label: the button has the name already.
                    let left = pic.right() + 8.0;
                    let galley = egui::WidgetText::from(s.name.as_str()).into_galley(
                        ui,
                        Some(egui::TextWrapMode::Truncate),
                        r.rect.right() - 6.0 - left,
                        egui::TextStyle::Button,
                    );
                    let at = Pos2::new(left, r.rect.center().y - galley.size().y / 2.0);
                    ui.painter().galley(at, galley, ui.visuals().text_color());
                    if r.drag_started() {
                        r.dnd_set_drag_payload(payload);
                    }
                    let pane = shown.iter().position(|id| id.as_deref() == Some(&*s.id));
                    if r.clicked() {
                        // A click never takes a slide off the canvas.
                        match (pane, empty) {
                            (Some(k), _) => pending
                                .push(("compare.select-pane", serde_json::json!({ "pane": k }))),
                            (None, Some(k)) => pending.push((
                                "compare.open",
                                serde_json::json!({ "pane": k, "slide": s.id.to_string() }),
                            )),
                            (None, None) => {
                                st.notice = Some(Notice::news(format!(
                                    "The panes are full. Drag {} onto the one it should replace.",
                                    s.name
                                )));
                            }
                        }
                    }
                    r.on_hover_text(match (pane, empty) {
                        (Some(_), _) => {
                            format!("{}: click to make its pane the active one", s.name)
                        }
                        (None, Some(_)) => {
                            format!(
                                "{}: click to open it in the empty pane, or drag it onto one",
                                s.name
                            )
                        }
                        (None, None) => {
                            format!("{}: drag it onto the pane it should replace", s.name)
                        }
                    });
                }
            });
        if budget == 0 {
            ctx.request_repaint();
        }
    }

    /// The sets of cells kept beside the current ones, in the Cells card.
    fn kept_cell_sets(&mut self, ui: &mut egui::Ui) {
        let st = &mut self.state;
        let Some(s) = &st.slide else { return };
        let access = st.project.as_ref().map(|p| &p.access);
        let editable = access.is_none_or(|a| a.allows(patina_core::Action::Annotate));
        self.pending.extend(crate::cell_sets::panel_section(
            ui,
            &s.cell_sets,
            &s.detections,
            &mut st.renaming_set,
            editable,
        ));
    }

    /// The slide's layers, each with its legend, in the task card.
    fn layer_cards(&mut self, ui: &mut egui::Ui, show: annotate::Show) {
        let st = &mut self.state;
        let qc_shown = st.layer_visible(Layer::QcOutlines);
        let pending_values = st.measurements_pending();
        #[cfg(not(target_arch = "wasm32"))]
        let offer = st.xenium_offer();
        #[cfg(target_arch = "wasm32")]
        let offer = None;
        #[cfg(not(target_arch = "wasm32"))]
        let transcripts = {
            let can = st.has_xenium_cells() && st.run_of_slide().is_some();
            can.then(|| st.transcripts.card())
        };
        #[cfg(target_arch = "wasm32")]
        let transcripts = None;
        let compared = st.compared().cloned();
        let genes = st.slide.as_ref().and_then(|s| s.detections.genes());
        let run = genes.is_some();
        let run = run.then(|| st.catalog_run()).flatten();
        let Some(s) = &mut st.slide else { return };
        let coloring = crate::genes::Coloring {
            run,
            by: s.detections.colored_by().map(|b| b.0.clone()),
            genes: s.detections.genes().cloned(),
            columns: s.detections.columns().to_vec(),
            offer,
            brightfield: s.info().channels.is_rgb(),
        };
        let generation = (s.detections.generation(), s.detections.len());
        if st.det_summary.as_ref().map(|d| d.0) != Some(generation) {
            let layers = analysis::detection_layers(&s.detections, s.annotations.classes());
            st.det_summary = Some((generation, layers));
        }
        let detections = st
            .det_summary
            .as_ref()
            .map(|d| d.1.clone())
            .unwrap_or_default();
        let info = st.draw.info_layer.clone().and_then(|id| {
            let key = (
                id.clone(),
                generation.0,
                generation.1,
                s.annotations.generation(),
            );
            if st.layer_info.as_ref().map(|l| &l.0) != Some(&key) {
                let rec = crate::layer_info::record(
                    Some(&s.annotations),
                    Some(&s.detections),
                    s.annotations.classes(),
                    &id,
                )?;
                st.layer_info = Some((key, rec));
            }
            st.layer_info.as_ref().map(|l| l.1.clone())
        });
        let mpp = s.info().microns_per_pixel;
        let differ = compared.map(|b| {
            let d = s.differ.of(&s.annotations, &b);
            annotate::differences_text(d, &b, mpp)
        });
        let mut layers = annotate::LayerList {
            qc_shown,
            hidden: &mut st.hidden,
            filter: &mut st.det_filter,
            people: &mut st.people,
            differ,
            detections,
            has_measurements: !s.detections.columns().is_empty() || pending_values,
            multiplex: !s.info().channels.is_rgb(),
            info,
            #[cfg(not(target_arch = "wasm32"))]
            patches: st.trident.card(),
            #[cfg(target_arch = "wasm32")]
            patches: None,
            coloring,
            transcripts,
        };
        let edits = annotate::layers(ui, &s.annotations, &mut st.draw, &mut layers, show);
        self.pending.extend(edits);
        let editable = st
            .project
            .as_ref()
            .is_none_or(|p| p.access.allows(patina_core::Action::Annotate));
        if !s.predictions.is_empty() {
            let all_on = !st.hidden.contains(&Layer::Predictions);
            for act in crate::predictions::panel_section(ui, &s.predictions, all_on, editable) {
                match act {
                    crate::predictions::PredictionAction::ToggleAll => {
                        self.pending
                            .push(("view.predictions", serde_json::json!({})));
                    }
                    crate::predictions::PredictionAction::Set { id, mut args } => {
                        args["id"] = serde_json::json!(id);
                        self.pending.push(("predictions.set", args));
                    }
                    crate::predictions::PredictionAction::JumpTop { id, index } => {
                        self.pending.push((
                            "predictions.top",
                            serde_json::json!({ "id": id, "index": index }),
                        ));
                    }
                    crate::predictions::PredictionAction::Compare { a, b } => {
                        self.pending
                            .push(("predictions.compare", serde_json::json!({ "a": a, "b": b })));
                    }
                    crate::predictions::PredictionAction::Remove { id, run } => {
                        let args = serde_json::json!({ "id": id, "run": run });
                        self.pending.push(("predictions.remove", args));
                    }
                }
            }
        }
    }

    /// Markers, gates and phenotypes, in the Cells card.
    fn gating_section(&mut self, ui: &mut egui::Ui) {
        let st = &mut self.state;
        let names = st.channel_names();
        let measuring = st.measure.as_ref().map(|m| m.progress.fraction());
        let Some(s) = &st.slide else { return };
        let edits =
            crate::multiplex_ui::panel(ui, &s.detections, &names, &mut st.gating_ui, measuring);
        self.pending.extend(edits);
    }

    /// Selections, populations and plots, in the Cells card.
    fn explore_section(&mut self, ui: &mut egui::Ui) {
        let name = self.state.open_slide_name().unwrap_or_default();
        let st = &mut self.state;
        let Some(s) = &st.slide else { return };
        let view_rect = s.viewport.map(|vp| {
            let r = vp.slide_rect_under(st.clear(), st.screen);
            [r.min.x, r.min.y, r.max.x, r.max.y]
        });
        let edits = crate::explore_ui::panel(
            ui,
            &s.detections,
            &s.explore,
            s.annotations.classes(),
            &mut st.explore_ui,
            view_rect,
        );
        self.pending.extend(edits);
        let may = st
            .project
            .as_ref()
            .is_none_or(|p| p.access.allows(patina_core::Action::Annotate));
        let (d, anns) = (&s.detections, &s.annotations);
        let mut every = None;
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(p) = &st.project
            && p.access.allows(patina_core::Action::Organise)
            && p.slides.len() > 1
        {
            every = Some(None);
        }
        let edits = crate::spatial_ui::section(ui, d, anns, may, &mut every, &mut st.spatial_ui);
        self.pending.extend(edits);
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(p) = &st.project
            && !d.is_empty()
            && st.groups_ui.wants_shared(&name)
        {
            let models = crate::clinical_cmds::group_models(p);
            st.groups_ui.share(&name, models);
        }
        let edits =
            crate::groups_ui::section(ui, d, anns, &name, may, &mut every, &mut st.groups_ui);
        self.pending.extend(edits);
        #[cfg(not(target_arch = "wasm32"))]
        if let (Some(p), Some(Some(what))) = (&mut st.project, every) {
            p.ui.cell_count = Some(crate::slide_cells_ui::CellCount::of(what));
        }
    }

    /// The measurement table, under the canvas.
    fn measurement_panel(&mut self, ui: &mut egui::Ui) {
        let st = &mut self.state;
        if st.hidden.contains(&Layer::MeasurementPanel) {
            return;
        }
        let Some(s) = &st.slide else { return };
        egui::Panel::bottom("measurements")
            .resizable(true)
            .default_size(200.0)
            .min_size(80.0)
            .show(ui, |ui| {
                let edits = analysis::panel(
                    ui,
                    s.uri.as_deref().unwrap_or(&s.info.name),
                    &s.detections,
                    &mut st.table,
                );
                self.pending.extend(edits);
            });
    }

    /// The cell detection dialog and the detection file dialogs.
    fn analysis_dialogs(&mut self, ctx: &egui::Context) {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(d) = self.state.models_dialog.take() {
            let folder = crate::models::data_folder_json(self.state.config_dir.as_deref());
            let status = self
                .state
                .download
                .as_ref()
                .map(crate::models::Download::status);
            let (keep, run) =
                crate::models::dialog(ctx, d, &folder, status.as_ref(), &self.state.last_download);
            self.state.models_dialog = keep;
            self.pending.extend(run);
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.pending.extend(self.state.anatomy_dialogs(ctx));
            self.pending.extend(self.state.features_dialogs(ctx));
            self.pending.extend(self.state.methods_dialog(ctx));
        }
        if let Some(d) = self.state.measure_dialog.take() {
            let cells = self.state.slide.as_ref().map_or(0, |s| s.detections.len());
            let channels = self.state.channel_names().len().max(2);
            let rgb = self.state.brightfield();
            let server = self.state.server_name();
            let (keep, run) = crate::multiplex_ui::measure_dialog(
                ctx,
                d,
                cells,
                channels,
                rgb,
                server.as_deref(),
            );
            self.state.measure_dialog = keep;
            self.pending.extend(run);
        }
        if let Some(d) = self.state.analysis_dialog.take() {
            let names = self.state.channel_names();
            let region = analysis::region_name(&self.state);
            let mpp = (self.state.slide.as_ref()).and_then(|s| s.info().microns_per_pixel);
            let server = self.state.server_name();
            let remote = self
                .state
                .server_detectors
                .as_ref()
                .map(|x| x.1.clone())
                .unwrap_or_default();
            #[cfg(not(target_arch = "wasm32"))]
            let clusters: Vec<analysis::ClusterChoice> = if server.is_none() {
                let all = self.state.clusters.places().into_iter();
                all.map(|p| (p.name, p.known.then_some(p.detectors)))
                    .collect()
            } else {
                Vec::new()
            };
            #[cfg(target_arch = "wasm32")]
            let clusters: Vec<analysis::ClusterChoice> = Vec::new();
            let selected = self.state.project_selection().len();
            let (keep, run) = analysis::dialog(
                ctx,
                d,
                &self.state.detectors,
                server.as_deref().map(|n| (n, &remote[..])),
                (&clusters, selected),
                (&names, self.state.brightfield(), mpp),
                region,
            );
            self.state.analysis_dialog = keep;
            self.pending.extend(run);
        }
        #[cfg(target_arch = "wasm32")]
        if self.state.analysis_file.take().is_some() {
            let why = "Opening and saving files is not available in the browser";
            self.state.notice = Some(Notice::error(why));
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(kind) = self.state.analysis_file.take() {
            let stem = self
                .state
                .slide
                .as_ref()
                .map(|s| {
                    std::path::Path::new(&s.info().name)
                        .file_stem()
                        .map_or_else(|| "slide".to_owned(), |x| x.to_string_lossy().into_owned())
                })
                .unwrap_or_else(|| "slide".into());
            let picked = match kind.as_str() {
                "export-csv" => rfd::FileDialog::new()
                    .add_filter("CSV", &["csv"])
                    .set_file_name(format!("{stem}-measurements.csv"))
                    .save_file()
                    .map(|p| ("detections.export-csv", p)),
                "export-geojson" => rfd::FileDialog::new()
                    .add_filter("GeoJSON", &["geojson"])
                    .set_file_name(format!("{stem}-cells.geojson"))
                    .save_file()
                    .map(|p| ("detections.export-geojson", p)),
                "import-geojson" => rfd::FileDialog::new()
                    .add_filter("GeoJSON", &["geojson", "json"])
                    .pick_file()
                    .map(|p| ("detections.import-geojson", p)),
                "export-positivity" => rfd::FileDialog::new()
                    .add_filter("CSV", &["csv"])
                    .set_file_name(format!("{stem}-positivity.csv"))
                    .save_file()
                    .map(|p| ("multiplex.export-positivity", p)),
                "export-counts" => rfd::FileDialog::new()
                    .add_filter("CSV", &["csv"])
                    .set_file_name(format!("{stem}-phenotype-counts.csv"))
                    .save_file()
                    .map(|p| ("multiplex.export-counts", p)),
                "export-spatial" => rfd::FileDialog::new()
                    .add_filter("CSV", &["csv"])
                    .set_file_name(format!("{stem}-distances.csv"))
                    .save_file()
                    .map(|p| ("spatial.export", p)),
                "export-groups" => rfd::FileDialog::new()
                    .add_filter("CSV", &["csv"])
                    .set_file_name(format!("{stem}-neighbourhoods.csv"))
                    .save_file()
                    .map(|p| ("spatial.export-groups", p)),
                "save-gating" => rfd::FileDialog::new()
                    .add_filter("Gating", &["json"])
                    .set_file_name(format!("{stem}.gating.json"))
                    .save_file()
                    .map(|p| ("multiplex.save-gating", p)),
                "load-gating" => rfd::FileDialog::new()
                    .add_filter("Gating", &["json"])
                    .pick_file()
                    .map(|p| ("multiplex.set-gating", p)),
                "export-notes" => rfd::FileDialog::new()
                    .add_filter("Markdown report", &["md"])
                    .add_filter("GeoJSON", &["geojson"])
                    .set_file_name(format!("{stem}-agent-notes.md"))
                    .save_file()
                    .map(|p| ("file.export-notes", p)),
                "import-notes" => rfd::FileDialog::new()
                    .add_filter("GeoJSON", &["geojson", "json"])
                    .pick_file()
                    .map(|p| ("file.import-notes", p)),
                "load-markers" => rfd::FileDialog::new()
                    .add_filter("Markers", &["csv", "txt", "tsv"])
                    .pick_file()
                    .map(|p| ("multiplex.set-channel-names", p)),
                _ => None,
            };
            if let Some((id, p)) = picked {
                let key = if id == "multiplex.set-channel-names" {
                    "markers_csv"
                } else {
                    "path"
                };
                self.pending
                    .push((id, serde_json::json!({ key: p.to_string_lossy() })));
            }
        }
    }

    /// The properties dialog and the import and export file dialogs.
    fn annotation_dialogs(&mut self, ctx: &egui::Context) {
        if let Some(d) = self.state.props.take() {
            let classes = self
                .state
                .annotations()
                .map(|a| a.classes().to_vec())
                .unwrap_or_default();
            let (keep, edit) = annotate::properties_window(ctx, d, &classes);
            self.state.props = keep;
            self.pending.extend(edit);
        }
        if let Some(text) = self.state.clipboard.take() {
            ctx.copy_text(text);
            self.state.notice = Some(Notice::news("Copied the selected annotations as GeoJSON"));
        }
        // Pasting GeoJSON onto the canvas imports it, as in QuPath. Copy
        // and Cut reach egui as events, not key presses, outside the Mac
        // menu bar: they act on the selected annotations.
        if !ctx.egui_wants_keyboard_input() && self.state.has_slide() {
            let (pasted, copy, cut) = ctx.input(|i| {
                let mut out = (None, false, false);
                for e in &i.events {
                    match e {
                        egui::Event::Paste(t) if t.trim_start().starts_with(['{', '[']) => {
                            out.0 = Some(t.clone());
                        }
                        egui::Event::Copy => out.1 = true,
                        egui::Event::Cut => out.2 = true,
                        _ => {}
                    }
                }
                out
            });
            if let Some(t) = pasted {
                self.pending
                    .push(("objects.import", serde_json::json!({ "geojson": t })));
            }
            let selected = self
                .state
                .slide
                .as_ref()
                .is_some_and(|s| !s.annotations.selected_ids().is_empty());
            if selected && cut {
                self.pending.push(("edit.cut", serde_json::json!({})));
            } else if selected && copy {
                self.pending.push(("edit.copy", serde_json::json!({})));
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            if std::mem::take(&mut self.state.want_import)
                && let Some(p) = rfd::FileDialog::new()
                    .add_filter("GeoJSON", &["geojson", "json"])
                    .pick_file()
            {
                let args = serde_json::json!({ "path": p.to_string_lossy() });
                self.pending.push(("file.import-annotations", args));
            }
            if std::mem::take(&mut self.state.want_export)
                && let Some(p) = rfd::FileDialog::new()
                    .add_filter("GeoJSON", &["geojson"])
                    .set_file_name("annotations.geojson")
                    .save_file()
            {
                let args = serde_json::json!({ "path": p.to_string_lossy() });
                self.pending.push(("file.export-annotations", args));
            }
        }
    }

    /// What a `notes_ask` or `notes_wait` in progress has to report, once
    /// it has something: the answer, or what the person did.
    fn notes_await_found(&self, cmd: &Cmd) -> Option<serde_json::Value> {
        let Cmd::NotesAwait {
            ask, since, posted, ..
        } = cmd
        else {
            return None;
        };
        if *ask {
            let id = posted.as_ref()?["id"].as_str()?;
            crate::notes::answer(&self.state, id).or_else(|| {
                crate::notes::changes(&self.state, *since)
                    .filter(|c| c["sessions"].as_array().is_some_and(|s| !s.is_empty()))
            })
        } else {
            crate::notes::changes(&self.state, *since)
        }
    }

    fn notes_await_timeout(&self, cmd: &Cmd) -> f64 {
        match cmd {
            Cmd::NotesAwait { timeout, .. } => *timeout,
            _ => 0.0,
        }
    }

    fn notes_await_result(&self, cmd: &Cmd, waited: f64) -> serde_json::Value {
        let Cmd::NotesAwait {
            ask, since, posted, ..
        } = cmd
        else {
            return serde_json::Value::Null;
        };
        let waited = (waited * 10.0).round() / 10.0;
        let found = self.notes_await_found(cmd);
        if *ask {
            let mut out = posted.clone().unwrap_or_default();
            match found {
                Some(f) if f.get("answer").is_some() => {
                    out["answer"] = f["answer"].clone();
                    out["answered_by"] = f["answered_by"].clone();
                }
                Some(f) => out["sessions"] = f["sessions"].clone(),
                None => out["answer"] = serde_json::Value::Null,
            }
            out["rev"] = serde_json::json!(crate::notes::rev(&self.state));
            out["waited"] = serde_json::json!(waited);
            out
        } else {
            let mut out = found.unwrap_or_else(|| {
                serde_json::json!({
                    "rev": crate::notes::rev(&self.state).max(*since),
                    "notes": [], "sessions": [], "timed_out": true,
                })
            });
            out["waited"] = serde_json::json!(waited);
            out
        }
    }

    /// Run queued automation commands; called at the start of every frame.
    fn step_automation(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.auto.rx {
            self.auto.queue.extend(rx.try_iter());
        }
        if !self.poll_deferred(ctx) {
            return;
        }
        if let Some(left) = &mut self.state.let_move {
            // A slow step (opening a slide) is one long frame, which must
            // not use up the time for the next step.
            *left -= f64::from(ctx.input(|i| i.unstable_dt)).min(0.25);
            if *left < 0.0 {
                self.state.let_move = None;
            } else {
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
            }
        }
        loop {
            // While an agent's call waits for the person, what they do on
            // the page around the browser build still runs: it may be the
            // answer.
            let waits = self.auto.asking.is_some()
                || matches!(self.auto.current, Some(((Cmd::NotesAwait { .. }, _), _)))
                || crate::notes::held(&self.state).is_some();
            if waits
                && let Some(i) = (self.auto.queue.iter())
                    .position(|(cmd, _)| matches!(cmd, Cmd::RunAsPerson(..)))
                && let Some((cmd, reply)) = self.auto.queue.remove(i)
            {
                #[cfg(not(target_arch = "wasm32"))]
                if let Some(r) = &reply
                    && let Err(e) = self.may(&cmd, &r.from)
                {
                    self.refuse(&cmd, reply, e);
                    continue;
                }
                if !self.run_one(ctx, cmd, reply) {
                    break;
                }
                continue;
            }
            if let Some((_, since)) = &self.auto.asking {
                let late = ctx.input(|i| i.time) - since >= crate::ask::WAIT;
                if !self.poll_ask(ctx, late) {
                    break;
                }
                continue;
            }
            if let Some(((cmd, _), started)) = &self.auto.current {
                let now = ctx.input(|i| i.time);
                let done = match cmd {
                    Cmd::Wait => self.is_settled(),
                    Cmd::NotesAwait { .. } => {
                        let found = self.notes_await_found(cmd).is_some();
                        if !found {
                            ctx.request_repaint_after(std::time::Duration::from_millis(250));
                        }
                        found || now - started >= self.notes_await_timeout(cmd)
                    }
                    Cmd::Sleep(ms) => (now - started) * 1000.0 >= *ms,
                    Cmd::Screenshot(_) | Cmd::Capture { .. } => {
                        let window = matches!(cmd, Cmd::Capture { window: true, .. });
                        let settled = self.is_settled();
                        let late = window && now - started >= WINDOW_SHOT_WAIT;
                        if window && !settled {
                            ctx.request_repaint_after(std::time::Duration::from_millis(250));
                        }
                        if !self.auto.shot_requested && (settled || late) {
                            self.auto.shot_requested = true;
                            self.auto.shot_settled = settled;
                            // From this frame until the picture arrives.
                            self.state.for_agent = window;
                            self.auto.shot_done.store(false, Ordering::Relaxed);
                            if self.headless {
                                // The headless driver renders and delivers.
                                self.auto.want_render = true;
                            } else {
                                let (done, slot) =
                                    (self.auto.shot_done.clone(), self.auto.shot_image.clone());
                                ctx.request_screenshot(move |image| {
                                    *slot.lock().expect("shot lock") = Some((*image).clone());
                                    done.store(true, Ordering::Relaxed);
                                });
                            }
                        }
                        self.auto.shot_requested && self.auto.shot_done.load(Ordering::Relaxed)
                    }
                    _ => self.auto.input.is_empty(),
                };
                if !done {
                    break;
                }
                let ((cmd, reply), started) = self.auto.current.take().expect("current command");
                let mut result = Ok(serde_json::Value::Null);
                if matches!(cmd, Cmd::NotesAwait { .. }) {
                    result = Ok(self.notes_await_result(&cmd, now - started));
                }
                if matches!(cmd, Cmd::Screenshot(_) | Cmd::Capture { .. }) {
                    self.auto.shot_requested = false;
                    if std::mem::take(&mut self.state.for_agent) {
                        ctx.request_repaint();
                    }
                    let image = self.auto.shot_image.lock().expect("lock").take();
                    result = match (&cmd, image) {
                        (_, None) => Err("no screenshot arrived".to_owned()),
                        (Cmd::Screenshot(path), Some(img)) => {
                            save_screenshot(path, &img).map(|()| serde_json::Value::Null)
                        }
                        (
                            Cmd::Capture {
                                max_size, window, ..
                            },
                            Some(img),
                        ) => self.encode_capture(&img, *max_size, *window),
                        _ => unreachable!(),
                    };
                    if let Some(vp) = self.auto.restore.take() {
                        self.state.set_viewport(vp);
                    }
                }
                self.finish(ctx, &cmd, reply, result);
                continue;
            }
            // A person paused or stopped the agent (Notes panel): hold its
            // calls while paused, refuse them once stopped.
            if let Some((cmd, reply)) = self.auto.queue.front()
                && reply.is_some()
                && !runs_while_held(cmd)
                && let Some((paused, why)) = crate::notes::held(&self.state)
            {
                let now = ctx.input(|i| i.time);
                let since = *self.auto.held_since.get_or_insert(now);
                if paused && now - since < crate::notes::WAIT_MAX {
                    ctx.request_repaint_after(std::time::Duration::from_millis(250));
                    break;
                }
                self.auto.held_since = None;
                let (cmd, reply) = self.auto.queue.pop_front().expect("front");
                self.finish(ctx, &cmd, reply, Err(why));
                continue;
            }
            self.auto.held_since = None;
            let Some((cmd, reply)) = self.auto.queue.pop_front() else {
                break;
            };
            #[cfg(not(target_arch = "wasm32"))]
            if let Some(r) = &reply
                && let Err(e) = self.may(&cmd, &r.from)
            {
                self.refuse(&cmd, reply, e);
                continue;
            }
            self.idle_frames = 0;
            let frames = automation::input_frames(&cmd);
            if !frames.is_empty() {
                self.auto.input.extend(frames);
            }
            match cmd {
                Cmd::NotesAwait { .. } if !self.state.has_slide() => {
                    self.finish(ctx, &cmd, reply, Err("no slide open".into()));
                }
                Cmd::NotesAwait {
                    ask, args, timeout, ..
                } => {
                    let now = ctx.input(|i| i.time);
                    let (since, posted) = if ask {
                        match self.invoke("notes.ask", &args, Source::Agent) {
                            Ok(v) => (v["rev"].as_u64().unwrap_or(0), Some(v)),
                            Err(e) => {
                                let cmd = Cmd::NotesAwait {
                                    ask,
                                    args,
                                    timeout,
                                    since: 0,
                                    posted: None,
                                };
                                self.finish(ctx, &cmd, reply, Err(e));
                                continue;
                            }
                        }
                    } else {
                        let since = args["since"]
                            .as_u64()
                            .unwrap_or_else(|| crate::notes::rev(&self.state));
                        (since, None)
                    };
                    let cmd = Cmd::NotesAwait {
                        ask,
                        args,
                        timeout,
                        since,
                        posted,
                    };
                    self.auto.current = Some(((cmd, reply), now));
                }
                Cmd::Capture { window: false, .. } if !self.state.has_slide() => {
                    self.finish(ctx, &cmd, reply, Err("no slide open".into()));
                }
                Cmd::Wait | Cmd::Sleep(_) | Cmd::Screenshot(_) | Cmd::Capture { .. } => {
                    if let Cmd::Capture {
                        region: Some(r), ..
                    } = &cmd
                    {
                        self.auto.restore = self.state.viewport();
                        let args = serde_json::json!({ "region": r });
                        let _ = self.registry.call("view.set", &mut self.state, &args);
                    }
                    let now = ctx.input(|i| i.time);
                    self.auto.current = Some(((cmd, reply), now));
                }
                Cmd::Key(..)
                | Cmd::Click(..)
                | Cmd::Drag(..)
                | Cmd::Scroll(..)
                | Cmd::Hover(..) => {
                    self.auto.current = Some(((cmd, reply), 0.0));
                }
                cmd => {
                    if reply.is_some()
                        && let Cmd::Run(id, args) = &cmd
                        && let Some(wish) = self.asks_for(id, args)
                    {
                        let now = ctx.input(|i| i.time);
                        self.auto.asked += 1;
                        self.state.asking = Some(crate::ask::Ask {
                            id: self.auto.asked,
                            agent: crate::notes::agent_name(&self.state),
                            wish,
                            answer: None,
                        });
                        self.auto.asking = Some(((cmd, reply), now));
                        continue;
                    }
                    if !self.run_one(ctx, cmd, reply) {
                        break;
                    }
                }
            }
        }
        if self.auto.active() {
            ctx.request_repaint();
        }
    }

    /// Run a command that finishes in one step and send its reply. False
    /// while it waits for a server's replies ([`Self::poll_deferred`]).
    fn run_one(&mut self, ctx: &egui::Context, cmd: Cmd, reply: Option<Reply>) -> bool {
        let (cmd, source) = match cmd {
            Cmd::RunAsPerson(id, args) => (Cmd::Run(id, args), Source::User),
            cmd if reply.is_some() => (cmd, Source::Agent),
            cmd => (cmd, Source::Script),
        };
        if let Cmd::Run(id, _) = &cmd
            && defers(id)
        {
            let (result, missed) = patina_remote::http::deferring(|| self.execute(&cmd, source));
            if missed {
                self.deferred = Some(Deferred::Auto((cmd, reply), source));
                return false;
            }
            patina_remote::http::forget();
            self.count_went(&cmd, source, &result);
            self.finish(ctx, &cmd, reply, result);
            return true;
        }
        let result = self.execute(&cmd, source);
        self.count_went(&cmd, source, &result);
        self.finish(ctx, &cmd, reply, result);
        true
    }

    /// Count it if an agent's command took the screen somewhere.
    fn count_went(
        &mut self,
        cmd: &Cmd,
        source: Source,
        result: &Result<serde_json::Value, String>,
    ) {
        if source == Source::Agent
            && let (Cmd::Run(id, args), Ok(v)) = (cmd, result)
            && v["moved"] != false
            && crate::notes::moves(id, args, true) == crate::notes::Moves::Screen
            && crate::ask::what(id, "", args, |_| None).is_some()
        {
            self.state.agent_went += 1;
        }
    }

    /// What an agent's command would do, if the person has to be asked
    /// first.
    fn asks_for(&mut self, id: &str, args: &serde_json::Value) -> Option<crate::ask::Wish> {
        use crate::ask::Wish;
        use crate::notes::{Moves, moves};
        if self.state.attended
            && let Some(c) = self.registry.get(id)
            && c.disabled_reason(&self.state).is_none()
            && let Some(p) = self.state.permanent(c.id, args)
        {
            return Some(Wish::Permanent(p));
        }
        let project = self.state.project.as_ref();
        if self.state.agent_moves() || moves(id, args, project.is_some()) != Moves::Screen {
            return None;
        }
        let c = self.registry.get(id)?;
        // One that cannot run now says why without a question.
        if c.disabled_reason(&self.state).is_some() {
            return None;
        }
        if id == "server.open-project" {
            let named = args["project"].as_str();
            match named.and_then(|p| self.state.servers.project_name(p)) {
                Some(name) => {
                    let what = format!("open the project {}", crate::ask::quoted(name));
                    return Some(Wish::Move(what));
                }
                None if project.is_none() => return Some(Wish::Move("open a project".into())),
                None => {}
            }
        }
        crate::ask::what(id, c.label, args, |slide| {
            let known = project?.slides.iter().find(|s| s.id == slide)?;
            Some(known.name.clone())
        })
        .map(Wish::Move)
    }

    /// Go on with the call that waits for the person's answer. False while
    /// it still waits, or waits for a server.
    fn poll_ask(&mut self, ctx: &egui::Context, late: bool) -> bool {
        use crate::ask::{Answer, Wish};
        let held = crate::notes::held(&self.state);
        let answer = match self.state.asking.as_ref().and_then(|a| a.answer) {
            // Follow was turned on somewhere else.
            None if self.state.follow_agent
                && matches!(&self.state.asking, Some(a) if matches!(a.wish, Wish::Move(_))) =>
            {
                Some(Answer::Follow)
            }
            a => a,
        };
        if answer.is_none() && held.is_none() && !late {
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
            return false;
        }
        let asked = self.state.asking.take();
        let Some(((cmd, reply), _)) = self.auto.asking.take() else {
            return true;
        };
        // Pausing or stopping the agent answers too.
        if let Some((_, why)) = held {
            self.finish(ctx, &cmd, reply, Err(why));
            return true;
        }
        if let Some(crate::ask::Ask {
            wish: wish @ Wish::Permanent(_),
            ..
        }) = asked
        {
            if answer != Some(Answer::Go) {
                self.finish(ctx, &cmd, reply, Ok(crate::ask::refused(answer)));
                return true;
            }
            // They said yes to what the card said. It may have become
            // something else meanwhile: another slide is open, say.
            if let Cmd::Run(id, args) = &cmd
                && self.asks_for(id, args) != Some(wish)
            {
                let why = "What this would do changed while the person was asked, so nothing was done. Look at the state again, and call again if you still want it.";
                self.finish(ctx, &cmd, reply, Err(why.into()));
                return true;
            }
            return self.run_one(ctx, cmd, reply);
        }
        match answer {
            Some(Answer::Go) => self.state.let_move = Some(f64::INFINITY),
            Some(Answer::Follow) => self.state.follow_agent = true,
            Some(Answer::Stay) | None => {
                self.finish(ctx, &cmd, reply, Ok(crate::ask::stayed(answer)));
                return true;
            }
        }
        self.run_one(ctx, cmd, reply)
    }

    /// Run the waiting opening command again once its replies are here.
    /// True when nothing is waiting any more, so other commands may run.
    fn poll_deferred(&mut self, ctx: &egui::Context) -> bool {
        if self.deferred.is_none() {
            return true;
        }
        if patina_remote::http::in_flight() > 0 {
            ctx.request_repaint_after(std::time::Duration::from_millis(16));
            return false;
        }
        match self.deferred.take().expect("checked") {
            Deferred::Auto((cmd, reply), source) => {
                let (result, missed) =
                    patina_remote::http::deferring(|| self.execute(&cmd, source));
                if missed {
                    self.deferred = Some(Deferred::Auto((cmd, reply), source));
                    ctx.request_repaint();
                    return false;
                }
                patina_remote::http::forget();
                self.count_went(&cmd, source, &result);
                self.finish(ctx, &cmd, reply, result);
            }
            Deferred::Ui((id, args)) => {
                let (r, missed) =
                    patina_remote::http::deferring(|| self.invoke(id, &args, Source::User));
                if missed {
                    self.deferred = Some(Deferred::Ui((id, args)));
                    ctx.request_repaint();
                    return false;
                }
                patina_remote::http::forget();
                if let Err(e) = r {
                    self.state.notice = Some(Notice::error(e));
                }
            }
        }
        true
    }

    /// Write what has come on screen since the last call to the access log.
    #[cfg(not(target_arch = "wasm32"))]
    fn log_shown(&mut self, source: Source) {
        if self.state.access.is_none() {
            return;
        }
        let (now, waiting) = (self.state.all_shown(), self.state.series_pending.is_some());
        let Some(a) = &mut self.state.access else {
            return;
        };
        a.shown(now, waiting, source);
        if let Some(e) = a.take_failure() {
            self.state.access_log_failed(&e);
        }
    }

    fn finish(
        &mut self,
        ctx: &egui::Context,
        cmd: &Cmd,
        reply: Option<Reply>,
        result: Result<serde_json::Value, String>,
    ) {
        // It got there: what follows at once is part of it.
        if self.state.let_move == Some(f64::INFINITY) {
            self.state.let_move = Some(crate::ask::ARRIVE);
            ctx.request_repaint();
        }
        #[cfg(not(target_arch = "wasm32"))]
        let result = match &reply {
            Some(r) => match self.may_tell(cmd, &r.from, result) {
                Ok(result) => result,
                Err(e) => {
                    self.log_shown(Source::Agent);
                    return self.refuse(cmd, reply, e);
                }
            },
            None => result,
        };
        #[cfg(not(target_arch = "wasm32"))]
        {
            // Before the answer goes out: what the agent opened, then the
            // picture it is about to get.
            let agent = reply.is_some();
            self.log_shown(if agent { Source::Agent } else { Source::Script });
            if agent
                && result.is_ok()
                && let Cmd::Capture { region, window, .. } = cmd
            {
                let at = self.state.command_at();
                if let Some(a) = &mut self.state.access {
                    a.picture(at, *region, *window);
                }
            }
        }
        if let Err(e) = &result {
            log::error!("automation: {cmd:?}: {e}");
            if reply.is_none() {
                // A failed script stops: later steps would test the wrong thing.
                AUTOMATION_FAILED.store(true, Ordering::Relaxed);
                self.auto.queue.clear();
                self.quit = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        } else if let (Cmd::State | Cmd::Commands | Cmd::Run(..) | Cmd::Pixel(..), None, Ok(v)) =
            (cmd, &reply, &result)
        {
            // Scripts print reads and command results on stdout.
            if !v.is_null() {
                println!("{v}");
            }
        }
        if let Some(tx) = reply {
            let _ = tx.send(automation::reply(result));
        }
        if matches!(cmd, Cmd::Quit) {
            self.quit = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    /// Commands that finish in one step. Socket and MCP clients (with a
    /// reply channel) count as agents in the action log; scripts as scripts.
    fn execute(&mut self, cmd: &Cmd, source: Source) -> Result<serde_json::Value, String> {
        if source == Source::Agent
            && !self.state.agent_moves()
            && matches!(
                cmd,
                Cmd::Open(_)
                    | Cmd::Demo
                    | Cmd::DemoMultiplex
                    | Cmd::Fit
                    | Cmd::ZoomNative
                    | Cmd::Zoom(_)
                    | Cmd::ZoomBy(_)
                    | Cmd::Center(..)
                    | Cmd::Pan(..)
            )
        {
            return Ok(crate::notes::not_moved("automation"));
        }
        let st = &mut self.state;
        let need = |st: &State| {
            if st.has_slide() {
                Ok(())
            } else {
                Err("no slide open".to_owned())
            }
        };
        match cmd {
            Cmd::Open(t) => {
                st.notice = None;
                st.open_target(t);
                if let Some(n) = st.notice.as_ref().filter(|n| n.kind == Kind::Error) {
                    return Err(n.text.clone());
                }
            }
            Cmd::Demo => st.open_demo(),
            Cmd::DemoMultiplex => st.open_demo_multiplex(),
            Cmd::Fit => {
                need(st)?;
                st.zoom_to_fit();
            }
            Cmd::ZoomNative => {
                need(st)?;
                st.zoom_to_native();
            }
            Cmd::Zoom(f) => {
                need(st)?;
                let (f, clear) = (*f, st.clear());
                st.with_viewport(|vp, info, _, _| {
                    vp.zoom = Viewport::fit(info, clear).zoom * f;
                });
            }
            Cmd::ZoomBy(f) => {
                need(st)?;
                st.zoom_by(*f);
            }
            Cmd::Center(x, y) => {
                need(st)?;
                let (x, y) = (*x, *y);
                st.with_viewport(|vp, _, _, _| vp.center = Vec2::new(x, y));
            }
            Cmd::Pan(dx, dy) => {
                need(st)?;
                let (dx, dy) = (*dx, *dy);
                let d = st.turned_delta(Vec2::new(-dx, -dy));
                st.with_viewport(|vp, _, _, _| vp.pan_by_screen(d));
            }
            Cmd::Adjust(b, c, g) => st.set_display_adjust(DisplayAdjust {
                brightness: *b,
                contrast: *c,
                gamma: *g,
            }),
            Cmd::Channel(i, t) => st.set_channel(*i, *t)?,
            Cmd::ChannelRange(i, lo, hi) => {
                let (lo, hi) = (*lo, *hi);
                if hi <= lo {
                    return Err(format!("max {hi} must be above min {lo}"));
                }
                st.edit_channel(*i, |d| (d.min, d.max) = (lo, hi))?;
            }
            Cmd::ChannelColor(i, c) => st.edit_channel(*i, |d| d.color = *c)?,
            Cmd::Range(p, ch) => st.apply_range_preset(*p, *ch)?,
            Cmd::Pixel(x, y) => {
                need(st)?;
                let v = st.pixel_values(*x, *y)?;
                return Ok(serde_json::json!(v));
            }
            Cmd::Layer(l, on) => st.set_layer_visible(*l, *on),
            Cmd::Run(id, args) => {
                return self.invoke(id, args, source);
            }
            Cmd::RunAsPerson(id, args) => {
                return self.invoke(id, args, Source::User);
            }
            Cmd::State => return Ok(st.state_json()),
            Cmd::Commands => {
                let list: Vec<_> = self
                    .registry
                    .commands()
                    .iter()
                    .map(|c| {
                        let mut v = c.describe_json();
                        v["shortcuts"] = c
                            .shortcuts
                            .iter()
                            .map(|s| self.state.ctx.format_shortcut(s))
                            .collect::<Vec<_>>()
                            .into();
                        v["enabled"] = c.enabled(&self.state).into();
                        v
                    })
                    .collect();
                return Ok(serde_json::Value::Array(list));
            }
            Cmd::Quit => {}
            Cmd::Window(w, h) => {
                if self.options.headless {
                    return Err("a headless run has no window; use --size".to_owned());
                }
                st.ctx
                    .send_viewport_cmd(egui::ViewportCommand::InnerSize(EVec2::new(*w, *h)));
            }
            Cmd::Wait
            | Cmd::Sleep(_)
            | Cmd::Screenshot(_)
            | Cmd::Capture { .. }
            | Cmd::Key(..)
            | Cmd::Click(..)
            | Cmd::Drag(..)
            | Cmd::Scroll(..)
            | Cmd::Hover(..)
            | Cmd::NotesAwait { .. } => unreachable!("multi-frame command"),
        }
        Ok(serde_json::Value::Null)
    }

    fn bench_frame(&mut self, ctx: &egui::Context, all_loaded: bool, holes: usize, dt: f32) {
        ctx.request_repaint();
        let now = ctx.input(|i| i.time);
        let b = &mut self.bench;
        match b.start {
            None if all_loaded => {
                b.start = Some(now);
                self.state.zoom_to_native();
            }
            None => {}
            Some(t0) if !b.done => match b.phase {
                BenchPhase::Pan | BenchPhase::PanAll => {
                    b.dts.push(dt);
                    if holes > 0 {
                        b.hole_frames += 1;
                    }
                    if now - t0 >= BENCH_SECONDS {
                        let label = if b.phase == BenchPhase::Pan {
                            "bench"
                        } else {
                            "bench (every channel shown)"
                        };
                        print_pan(label, &b.dts, b.hole_frames);
                        let channels = self.state.channel_displays();
                        if b.phase == BenchPhase::Pan && channels.len() > 1 {
                            b.phase = BenchPhase::Toggles;
                            b.toggles = toggle_plan(&channels);
                        } else {
                            self.bench_finish();
                        }
                    }
                }
                BenchPhase::Toggles => self.bench_toggle(all_loaded),
                BenchPhase::AllLoading => {
                    if self.bench_toggle_step(all_loaded) {
                        let b = &mut self.bench;
                        b.phase = BenchPhase::PanAll;
                        b.start = Some(now);
                        b.dts.clear();
                        b.hole_frames = 0;
                    }
                }
            },
            Some(_) => {}
        }
    }

    /// Time the toggle under way; when the screen has caught up, make the
    /// next one. After the last, show every channel and pan again.
    fn bench_toggle(&mut self, all_loaded: bool) {
        if !self.bench_toggle_step(all_loaded) {
            return;
        }
        let Some((label, ch, visible)) = self.bench.toggles.pop_front() else {
            let mut by: Vec<&'static str> = Vec::new();
            for (l, _, _) in &self.bench.toggle_ms {
                if !by.contains(l) {
                    by.push(l);
                }
            }
            for l in by {
                let mut ms: Vec<(f64, u32)> = self
                    .bench
                    .toggle_ms
                    .iter()
                    .filter(|(x, _, _)| *x == l)
                    .map(|(_, v, f)| (*v, *f))
                    .collect();
                ms.sort_by(|a, b| a.0.total_cmp(&b.0));
                let n = ms.len();
                println!(
                    "bench toggle: {l}: {n} toggles, median {:.1} ms ({} frames), worst {:.1} ms ({} frames)",
                    ms[n / 2].0,
                    ms[n / 2].1,
                    ms[n - 1].0,
                    ms[n - 1].1
                );
            }
            // Every channel on, timed like a toggle, then the second pan.
            let mut d = self.state.channel_displays();
            d.iter_mut().for_each(|c| c.visible = true);
            let _ = self.state.set_channel_displays(d);
            self.bench.pending = Some(("show every channel", std::time::Instant::now(), false));
            self.bench.phase = BenchPhase::AllLoading;
            return;
        };
        let mut d = self.state.channel_displays();
        if let Some(c) = d.get_mut(ch) {
            c.visible = visible;
        }
        let _ = self.state.set_channel_displays(d);
        self.bench.pending = Some((label, std::time::Instant::now(), false));
    }

    /// Advance the timed toggle. True when none is pending any more.
    fn bench_toggle_step(&mut self, all_loaded: bool) -> bool {
        let b = &mut self.bench;
        if b.pending.is_some() {
            b.pending_frames += 1;
        }
        match b.pending {
            None => true,
            // The frame after the screen caught up has been presented.
            Some((label, t, true)) => {
                let ms = t.elapsed().as_secs_f64() * 1000.0;
                if label == "show every channel" {
                    println!(
                        "bench toggle: {label}: {ms:.1} ms ({} frames)",
                        b.pending_frames
                    );
                } else {
                    b.toggle_ms.push((label, ms, b.pending_frames));
                }
                b.pending = None;
                b.pending_frames = 0;
                true
            }
            Some((label, t, false)) => {
                if all_loaded {
                    b.pending = Some((label, t, true));
                }
                false
            }
        }
    }

    fn bench_finish(&mut self) {
        self.bench.done = true;
        if let Some(path) = &self.options.screenshot {
            self.auto
                .queue
                .push_back((Cmd::Screenshot(path.clone()), None));
        }
        self.auto.queue.push_back((Cmd::Quit, None));
    }

    fn handle_drops(&mut self, ctx: &egui::Context) {
        let dropped: Vec<String> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .filter(|p| !p.as_os_str().is_empty())
                .map(|p| enclosing_zarr(&p).to_string_lossy().into_owned())
                .collect()
        });
        self.open_paths(dropped);
    }

    /// Show what a `patina://` link names, and nothing more.
    #[cfg(not(target_arch = "wasm32"))]
    fn open_link(&mut self, link: &str) {
        let Some(id) = crate::links::dataset(link) else {
            self.state.notice = Some(Notice::error(crate::links::UNKNOWN));
            return;
        };
        if self
            .state
            .catalog
            .lists(id, self.options.config_dir.as_deref())
        {
            self.invoke_ui("catalog.browse", &serde_json::json!({ "id": id }));
        } else {
            self.state.notice = Some(Notice::error(format!(
                "This version of Patina doesn't list the dataset \"{id}\". Get the newest version, then open the link again."
            )));
        }
    }

    /// Open files dropped on the window or opened from Finder: a project
    /// file opens the project, a QuPath project is imported into the open
    /// one, slides go into the project browser when it shows and otherwise
    /// the first one opens.
    fn open_paths(&mut self, dropped: Vec<String>) {
        let Some(first) = dropped.first().cloned() else {
            return;
        };
        #[cfg(not(target_arch = "wasm32"))]
        if crate::links::is_link(&first) {
            return self.open_link(&first);
        }
        if first.ends_with(".patina") {
            self.invoke_ui("project.open", &serde_json::json!({ "path": first }));
        } else if first.ends_with(".qpproj") {
            if self.state.project.is_some() {
                self.invoke_ui(
                    "project.import-qupath",
                    &serde_json::json!({ "qpproj": first }),
                );
            } else {
                self.state.notice = Some(Notice::news(
                    "Create or open a project first, then drop the QuPath project on it",
                ));
            }
        } else if self.state.project_browser_visible() {
            // Dropped on the browser: add to the project.
            self.invoke_ui(
                "project.add-slides",
                &serde_json::json!({ "paths": dropped }),
            );
        } else {
            self.state.open_target(&first);
        }
    }

    /// The files in one of the open server project's slide folders (or
    /// the folders themselves, for `None`).
    fn server_files(&self, dir: Option<&str>) -> Result<Vec<crate::project::FileEntryUi>, String> {
        let url = self
            .state
            .project
            .as_ref()
            .and_then(|p| p.server_url.clone())
            .ok_or("this project is not on a server")?;
        let store = self.state.servers.store(&url)?;
        let entries = store.list_files(dir).map_err(|e| e.to_string())?;
        Ok(entries
            .into_iter()
            .map(|e| crate::project::FileEntryUi {
                name: e.name,
                path: e.path,
                dir: e.dir,
            })
            .collect())
    }

    /// Pick slides from the server's slide folders; "Add" goes on to the
    /// usual add-slides dialog (dataset and tags).
    fn server_files_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut f) = self
            .state
            .project
            .as_mut()
            .and_then(|p| p.ui.server_files.take())
        else {
            return;
        };
        let mut open = !crate::dialog::escape(ctx);
        let mut go_to: Option<Option<String>> = None;
        let mut up = false;
        let mut add = false;
        #[cfg_attr(target_arch = "wasm32", allow(unused_mut))]
        let mut catalog = false;
        crate::dialog::window("Add slides from the server", ctx)
            .default_width(460.0)
            .open(&mut open)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if !f.back.is_empty() && ui.button("Up").clicked() {
                        up = true;
                    }
                    ui.label(f.dir.as_deref().unwrap_or("Slide folders"));
                });
                if let Some(e) = &f.error {
                    ui.colored_label(crate::theme::tokens::ERROR, e);
                }
                ui.separator();
                egui::ScrollArea::vertical()
                    .max_height(320.0)
                    .show(ui, |ui| {
                        if f.entries.is_empty() && f.error.is_none() && f.dir.is_none() {
                            // A public server takes slides from public
                            // datasets only, and has no folders to show.
                            ui.label(
                                "This server has no slide folders to add from. \
                                 Add slides from public datasets instead.",
                            );
                            #[cfg(not(target_arch = "wasm32"))]
                            if ui.button("Data catalog…").clicked() {
                                catalog = true;
                            }
                        } else if f.entries.is_empty() && f.error.is_none() {
                            ui.weak("Nothing here.");
                        }
                        for e in &f.entries {
                            if e.dir {
                                if ui.selectable_label(false, format!("{}/", e.name)).clicked() {
                                    go_to = Some(Some(e.path.clone()));
                                }
                            } else {
                                let mut on = f.chosen.contains(&e.path);
                                if ui.checkbox(&mut on, &e.name).changed() {
                                    if on {
                                        f.chosen.push(e.path.clone());
                                    } else {
                                        f.chosen.retain(|c| c != &e.path);
                                    }
                                }
                            }
                        }
                    });
                ui.separator();
                ui.horizontal(|ui| {
                    let files: Vec<String> = f
                        .entries
                        .iter()
                        .filter(|e| !e.dir)
                        .map(|e| e.path.clone())
                        .collect();
                    if !files.is_empty() && ui.button("Tick all here").clicked() {
                        for p in files {
                            if !f.chosen.contains(&p) {
                                f.chosen.push(p);
                            }
                        }
                    }
                    add = ui
                        .add_enabled(
                            !f.chosen.is_empty(),
                            egui::Button::new(format!("Add {} slides…", f.chosen.len())),
                        )
                        .clicked();
                });
            });
        if catalog {
            self.invoke_ui("catalog.browse", &serde_json::json!({}));
            return;
        }
        if up {
            go_to = f.back.last().cloned();
        }
        if let Some(dir) = go_to {
            match self.server_files(dir.as_deref()) {
                Ok(e) => {
                    f.entries = e;
                    if up {
                        f.back.pop();
                    } else {
                        f.back.push(f.dir.take());
                    }
                    f.dir = dir;
                    f.error = None;
                }
                Err(e) => f.error = Some(e),
            }
        }
        let Some(p) = &mut self.state.project else {
            return;
        };
        if add {
            p.ui.add_dialog = Some(crate::project::AddDialog {
                paths: std::mem::take(&mut f.chosen),
                scan_files: 0,
                dataset: match &p.query.filter.scope {
                    patina_core::Scope::Dataset(d) => d.clone(),
                    _ => String::new(),
                },
                new_dataset: String::new(),
                tags: String::new(),
            });
        } else if open {
            p.ui.server_files = Some(f);
        }
    }

    /// Native file dialogs for project actions; each ends in a command.
    #[cfg(not(target_arch = "wasm32"))]
    fn project_dialog(&mut self, kind: &str) {
        let patina = [patina_project::EXTENSION];
        // Adding slides with nothing open adds them to the library.
        if matches!(kind, "add-slides" | "add-folder")
            && self.state.project.is_none()
            && self.state.library.is_some()
            && let Err(e) = self.state.open_library()
        {
            self.state.notice = Some(Notice::error(e));
            return;
        }
        match kind {
            "new" if self.state.library.is_some() => {
                self.state.new_project = Some(String::new());
            }
            "export" => {
                let name = self
                    .state
                    .project
                    .as_ref()
                    .map_or("project".to_owned(), |p| p.info.name.clone());
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter("Patina project", &patina)
                    .set_title("Save project as file")
                    .set_file_name(format!("{name}.patina"))
                    .save_file()
                {
                    let path = path.with_extension(patina_project::EXTENSION);
                    self.invoke_ui("project.export", &serde_json::json!({ "path": path }));
                }
            }
            "add-folder" => {
                if let Some(dir) = rfd::FileDialog::new()
                    .set_title("Add every slide in a folder and its subfolders")
                    .pick_folder()
                {
                    // A folder picked inside an OME-Zarr image adds the image.
                    let dir = enclosing_zarr(&dir);
                    let found =
                        crate::project::expand_slide_paths(&[dir.to_string_lossy().into_owned()]);
                    if let Err(e) = found.check() {
                        self.state.notice = Some(Notice::error(e));
                    } else if found.slides.is_empty() {
                        let place = dir.display().to_string();
                        self.state.notice = Some(Notice::error(found.why_none(&place)));
                    } else if let Some(p) = &mut self.state.project {
                        p.ui.add_dialog = Some(crate::project::AddDialog {
                            paths: found.slides,
                            scan_files: found.scan_files,
                            dataset: match &p.query.filter.scope {
                                patina_core::Scope::Dataset(d) => d.clone(),
                                _ => String::new(),
                            },
                            new_dataset: String::new(),
                            tags: String::new(),
                        });
                    }
                }
            }
            "new" => {
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter("Patina project", &patina)
                    .set_file_name("project.patina")
                    .save_file()
                {
                    let path = path.with_extension(patina_project::EXTENSION);
                    self.invoke_ui("project.new", &serde_json::json!({ "path": path }));
                }
            }
            "open" => {
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter("Patina project", &patina)
                    .pick_file()
                {
                    self.invoke_ui("project.open", &serde_json::json!({ "path": path }));
                }
            }
            "add-slides" if self.state.project.as_ref().is_some_and(|p| p.is_remote()) => {
                let files = self.server_files(None);
                if let Some(p) = &mut self.state.project {
                    let mut f = crate::project::ServerFiles::default();
                    match files {
                        Ok(e) => f.entries = e,
                        Err(e) => f.error = Some(e),
                    }
                    p.ui.server_files = Some(f);
                }
            }
            "add-slides" => {
                let exts: Vec<&str> = patina_slide::supported_extensions().to_vec();
                let files = rfd::FileDialog::new()
                    .add_filter("Slides", &exts)
                    .add_filter("All files", &["*"])
                    .set_title(
                        "Add slides (for a folder or an OME-Zarr image, use Add folder of slides)",
                    )
                    .pick_files()
                    .unwrap_or_default();
                // A file picked inside an OME-Zarr image (its zarr.json or
                // .zattrs) adds the whole image.
                let mut paths: Vec<String> = Vec::new();
                for f in &files {
                    let p = enclosing_zarr(f).to_string_lossy().into_owned();
                    if !paths.contains(&p) {
                        paths.push(p);
                    }
                }
                if let (false, Some(p)) = (paths.is_empty(), &mut self.state.project) {
                    p.ui.add_dialog = Some(crate::project::AddDialog {
                        paths,
                        scan_files: 0,
                        dataset: match &p.query.filter.scope {
                            patina_core::Scope::Dataset(d) => d.clone(),
                            _ => String::new(),
                        },
                        new_dataset: String::new(),
                        tags: String::new(),
                    });
                }
            }
            "import-csv" => {
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter("CSV", &["csv", "tsv", "txt"])
                    .pick_file()
                {
                    let path = path.to_string_lossy().into_owned();
                    self.preview_csv(path, None);
                }
            }
            "export-clinical" => {
                let Some(p) = self.state.project.as_ref() else {
                    return;
                };
                let mut args = p.ui.patients.listed();
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter("CSV", &["csv"])
                    .set_title("Save patients as a table")
                    .set_file_name("patients.csv")
                    .save_file()
                {
                    args["path"] = path.to_string_lossy().into();
                    self.invoke_ui("clinical.export", &args);
                }
            }
            "import-clinical" => {
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter("Table", &["csv", "tsv", "txt", "xlsx"])
                    .pick_file()
                {
                    self.preview_patients(&path);
                }
            }
            "count-cells" => {
                // The open slide's last cells and outlines count too.
                self.state.project_autosave(f64::INFINITY, true);
                if let Some(p) = &mut self.state.project {
                    p.ui.cell_count.get_or_insert_default();
                }
            }
            "published-clinical" if self.state.ask_clinical_project() => {}
            "published-clinical" => self.plan_clinical(ClinicalDialog::new(None)),
            "import-qupath" => {
                if let Some(qp) = rfd::FileDialog::new()
                    .add_filter("QuPath project", &["qpproj"])
                    .pick_file()
                {
                    if self.state.project.is_some() {
                        self.invoke_ui(
                            "project.import-qupath",
                            &serde_json::json!({ "qpproj": qp }),
                        );
                    } else if let Some(path) = rfd::FileDialog::new()
                        .add_filter("Patina project", &patina)
                        .set_title("Save the new Patina project as")
                        .set_file_name("project.patina")
                        .save_file()
                    {
                        let path = path.with_extension(patina_project::EXTENSION);
                        self.invoke_ui(
                            "project.import-qupath",
                            &serde_json::json!({ "qpproj": qp, "path": path }),
                        );
                    }
                }
            }
            "relink" => {
                if let Some(p) = &mut self.state.project {
                    let from = p
                        .slides
                        .iter()
                        .find(|s| p.unreadable.contains_key(&s.id))
                        .and_then(|s| std::path::Path::new(&s.uri).parent())
                        .map(|d| d.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    p.ui.relink_dialog = Some((from.clone(), from));
                }
            }
            _ => {}
        }
    }

    #[cfg(target_arch = "wasm32")]
    fn project_dialog(&mut self, kind: &str) {
        // Home has the field for a new project's name.
        if kind == "new" {
            self.invoke_ui("go.home", &serde_json::json!({}));
            return;
        }
        self.state.notice = Some(Notice::error("This is not available in the browser yet"));
    }

    /// Show what a file of patient data would add, to import it from there.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn preview_patients(&mut self, file: &std::path::Path) {
        let path = file.to_string_lossy().into_owned();
        self.plan_clinical(ClinicalDialog::new(Some(path)));
    }

    /// Work out what an import of patient data would add, and show it.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn plan_clinical(&mut self, mut d: ClinicalDialog) {
        let (id, args) = d.question();
        d.answer(self.invoke(id, &args, Source::User));
        if let Some(p) = &mut self.state.project {
            p.ui.clinical_dialog = Some(d);
        }
    }

    /// The window that counts cells, and storing what it counted.
    #[cfg(not(target_arch = "wasm32"))]
    fn count_cells(&mut self, ctx: &egui::Context) {
        let Some(p) = &mut self.state.project else {
            return;
        };
        if let Some(m) = crate::slide_cells_ui::dialog(ctx, p) {
            let like = serde_json::json!({ "like": m });
            self.pending.push(("spatial.group", like));
        }
        let Some(p) = &mut self.state.project else {
            return;
        };
        let Some(work) = p.ui.cell_count.as_mut().and_then(|c| c.finished()) else {
            return;
        };
        let outcome = crate::clinical_cmds::keep_cells(&mut self.state, work);
        self.state.groups_ui.reread();
        if let Some(c) = self
            .state
            .project
            .as_mut()
            .and_then(|p| p.ui.cell_count.as_mut())
        {
            c.end(outcome);
        }
    }

    /// Dry-run a CSV import and show the preview.
    pub(crate) fn preview_csv(&mut self, path: String, column: Option<String>) {
        let mut args = serde_json::json!({ "path": path, "dry_run": true });
        if let Some(c) = &column {
            args["column"] = c.clone().into();
        }
        let plan = self.invoke("project.import-csv", &args, Source::User);
        let headers = std::fs::read_to_string(&path)
            .ok()
            .and_then(|t| patina_core::metadata_csv::parse(&t).ok())
            .map(|c| c.headers)
            .unwrap_or_default();
        if let Some(p) = &mut self.state.project {
            p.ui.csv_dialog = Some(crate::project::CsvDialog {
                path,
                column,
                headers,
                plan,
                refresh: false,
            });
        }
    }
}

/// The nearest `.zarr` folder holding `path` (or `path` itself), so picking
/// or dropping any file or sub-folder of an OME-Zarr image opens the image.
/// An image folder without the `.zarr` name is found by its Zarr metadata
/// (`.zattrs`, `.zgroup` or `zarr.json`): the topmost folder of the run
/// that has it. Other paths come back unchanged.
pub fn enclosing_zarr(path: &std::path::Path) -> std::path::PathBuf {
    if let Some(z) = path.ancestors().find(|p| {
        p.extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("zarr"))
    }) {
        return z.to_path_buf();
    }
    let has_meta = |p: &std::path::Path| {
        p.is_dir()
            && [".zattrs", ".zgroup", "zarr.json"]
                .iter()
                .any(|f| p.join(f).is_file())
    };
    let mut top = None;
    for a in path.ancestors() {
        if has_meta(a) {
            top = Some(a);
        } else if top.is_some() {
            break;
        }
    }
    top.unwrap_or(path).to_path_buf()
}

/// Channels named in the status bar readout; the rest are in `state`.
const READOUT_CHANNELS: usize = 12;

/// The pixel under the cursor: position, then each visible channel's value
/// in its colour (R, G, B for brightfield), like OMERO.iviewer's readout.
fn readout_line(ui: &mut egui::Ui, r: &Readout, s: &OpenSlide) {
    let info = s.info();
    let mut pos = format!("x {}, y {}", r.x, r.y);
    if let Some(mpp) = info.microns_per_pixel {
        pos += &format!(" ({:.1}, {:.1} µm)", r.x as f64 * mpp, r.y as f64 * mpp);
    }
    ui.label(pos);
    if r.level > 0 {
        ui.weak(format!("level {}", r.level))
            .on_hover_text("Values come from the pyramid level on screen");
    }
    ui.separator();
    let Some(values) = &r.values else {
        ui.weak("…");
        return;
    };
    match &info.channels {
        Channels::Rgb => {
            let v: Vec<_> = values.iter().map(|v| readout::format_value(*v)).collect();
            ui.label(format!("RGB {}", v.join(", ")));
        }
        Channels::Multi { channels, .. } => {
            // A dot of each visible channel's colour, then its name and
            // value in plain text (coloured text is unreadable for yellow
            // or cyan on a light ground, and dim for blue on dark). Every
            // channel, shown or not, is in a table on hover.
            let dot = |ui: &mut egui::Ui, c: [u8; 3]| {
                let (r, _) = ui.allocate_exact_size(egui::vec2(8.0, 8.0), Sense::hover());
                ui.painter()
                    .circle_filled(r.center(), 4.0, Color32::from_rgb(c[0], c[1], c[2]));
            };
            let mut shown = 0;
            for (i, ((c, d), v)) in channels.iter().zip(&s.displays).zip(values).enumerate() {
                if !d.visible {
                    continue;
                }
                if shown == READOUT_CHANNELS {
                    ui.weak("…");
                    break;
                }
                shown += 1;
                dot(ui, d.color);
                ui.label(format!("{} {}", c.label(i), readout::format_value(*v)));
            }
            ui.weak(format!("All {}", channels.len()))
                .on_hover_ui(|ui| {
                    egui::Grid::new("readout-all")
                        .num_columns(3)
                        .striped(true)
                        .show(ui, |ui| {
                            for (i, ((c, d), v)) in
                                channels.iter().zip(&s.displays).zip(values).enumerate()
                            {
                                dot(ui, d.color);
                                if d.visible {
                                    ui.label(c.label(i));
                                } else {
                                    ui.weak(format!("{} (hidden)", c.label(i)));
                                }
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        ui.label(readout::format_value(*v));
                                    },
                                );
                                ui.end_row();
                            }
                        });
                });
        }
    }
}

fn capitalise(s: &str) -> String {
    let mut c = s.chars();
    c.next()
        .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
        .unwrap_or_default()
}

/// 64-bin histograms of the red, green and blue values of RGBA pixels,
/// skipping fully transparent ones.
fn rgb_histogram(rgba: &[u8]) -> [Vec<u32>; 3] {
    let mut h = [vec![0u32; 64], vec![0u32; 64], vec![0u32; 64]];
    for px in rgba.as_chunks::<4>().0 {
        if px[3] == 0 {
            continue;
        }
        for (c, bins) in h.iter_mut().enumerate() {
            bins[usize::from(px[c] >> 2)] += 1;
        }
    }
    h
}

/// The three histograms as red, green and blue lines on a log scale.
fn draw_rgb_histogram(ui: &mut egui::Ui, h: &[Vec<u32>; 3]) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 56.0), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 3.0, ui.visuals().extreme_bg_color);
    let peak = h.iter().flatten().copied().max().unwrap_or(1).max(1) as f32;
    let norm = (1.0 + peak).ln();
    let colours = [
        Color32::from_rgb(235, 90, 90),
        Color32::from_rgb(90, 200, 110),
        Color32::from_rgb(100, 150, 255),
    ];
    for (bins, c) in h.iter().zip(colours) {
        let n = bins.len() as f32;
        let pts: Vec<Pos2> = bins
            .iter()
            .enumerate()
            .map(|(i, &v)| {
                let x = rect.left() + (i as f32 + 0.5) / n * rect.width();
                let y = rect.bottom() - 2.0 - (1.0 + v as f32).ln() / norm * (rect.height() - 4.0);
                Pos2::new(x, y)
            })
            .collect();
        painter.add(egui::Shape::line(pts, egui::Stroke::new(1.5, c)));
    }
}

/// Commands whose every effect is in [`State::state_json`]: when that is as
/// it was, there was nothing for them to do.
const STATE_TELLS: &[&str] = &[
    "analysis.cancel",
    "compare.link-off",
    "detections.clear",
    "edit.delete",
    "edit.select-all",
    "selection.clear",
    "series.close",
];

/// Undo and Redo in a menu: with the change they are about, or why they
/// can't run. `None` for other commands.
fn undo_item(st: &State, id: &str, label: &str) -> Option<Result<String, String>> {
    let (change, what) = match id {
        "edit.undo" => (st.label_of_undo(), "undo"),
        "edit.redo" => (st.label_of_redo(), "redo"),
        _ => return None,
    };
    Some(match change {
        Some(c) => Ok(format!("{label} {c}")),
        None => Err(format!("There is nothing to {what}")),
    })
}

/// Whether a command may change gates, phenotypes, populations or classes.
fn changes_cells(id: &str) -> bool {
    id.starts_with("multiplex.")
        || id.starts_with("population.")
        || matches!(id, "detections.classify" | "detections.color-by")
}

/// Which group a menu command belongs to, for dividers: its id's prefix,
/// with file import and export apart from opening.
/// One entry of File > Open Recent: what it shows and the command that
/// opens it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct RecentItem {
    pub label: String,
    pub command: &'static str,
    pub args: Value,
}

const RECENT_PROJECTS: usize = 5;
const RECENT_SLIDES: usize = 10;

fn menu_group(id: &str) -> &str {
    let prefix = id.split('.').next().unwrap_or(id);
    if prefix == "file" && (id.contains("import") || id.contains("export")) {
        "file-io"
    } else if prefix == "file" && id.contains("demo") {
        "file-demo"
    } else if matches!(id, "edit.undo" | "edit.redo") {
        "edit-undo"
    } else {
        prefix
    }
}

/// `[left, top, right, bottom]` in whole points.
fn corners(r: Rect) -> [f64; 4] {
    [r.min.x, r.min.y, r.max.x, r.max.y].map(f64::round)
}

/// How far a finger that began on `r` moved, where egui has let go of it: a
/// finger held still for a while is a long press to egui, also while another
/// one moves, and after it nothing is hovered or dragged until it is lifted.
fn still_held(ctx: &egui::Context, r: &egui::Response) -> Option<egui::Vec2> {
    let (touched, began, moved) = ctx.input(|i| {
        let p = &i.pointer;
        (
            i.any_touches() && p.primary_down(),
            p.press_origin(),
            p.delta(),
        )
    });
    (touched
        && !r.hovered()
        && r.contains_pointer()
        && ctx.dragged_id().is_none()
        && began.is_some_and(|p| ctx.layer_id_at(p) == Some(r.layer_id)))
    .then_some(moved)
}

/// What drove the last scroll event this frame (a wheel, a trackpad, its
/// momentum), if there was one. Scrolling with Command or Control held is
/// zoom, which egui reports as such, so it is left out.
fn last_wheel_source(events: &[egui::Event]) -> Option<egui::MouseWheelSource> {
    events.iter().rev().find_map(|e| match e {
        egui::Event::MouseWheel {
            source, modifiers, ..
        } if !modifiers.command && !modifiers.ctrl => Some(*source),
        _ => None,
    })
}

/// A magnification for the status bar: whole numbers from 10×, one
/// decimal below.
/// Settings: the local server (`patina serve`) and how to add it to
/// Claude Code.
#[cfg(not(target_arch = "wasm32"))]
fn local_server_settings(
    ui: &mut egui::Ui,
    prefs: &mut crate::prefs::Prefs,
    servers: &crate::servers::Servers,
    config_dir: Option<&std::path::Path>,
) {
    let Some(data) = local_server_dir(config_dir) else {
        return;
    };
    ui.separator();
    ui.strong("This computer's server");
    ui.label(
        "Patina runs a server on this computer, so AI agents such as Claude use one \
         connection (patina-server) for your projects and your open windows.",
    );
    let mut autostart = prefs.local_server_autostart();
    if ui
        .checkbox(
            &mut autostart,
            "Start it with Patina when it is not running",
        )
        .changed()
    {
        prefs.set_local_server_autostart(autostart);
    }
    let mut stop = prefs.local_server_stop_on_quit();
    if ui
        .checkbox(&mut stop, "Stop it when I quit Patina")
        .on_hover_text("Left running, agents can reach your projects with no window open.")
        .changed()
    {
        prefs.set_local_server_stop_on_quit(stop);
    }
    if let Some(e) = servers.entries.iter().find(|e| e.local) {
        match (&e.store, &e.error) {
            (Some(_), _) => ui.label(format!("Running on {}.", e.url)),
            (None, Some(err)) => ui.colored_label(ui.visuals().warn_fg_color, err.as_str()),
            (None, None) => ui.label("Starting…"),
        };
    }
    ui.label("To use it from Claude Code, run this once in a terminal:");
    let cmd = patina_server::local::mcp_command(&data, patina_server::local::addr_for(&data));
    ui.horizontal(|ui| {
        ui.add(egui::Label::new(egui::RichText::new(&cmd).monospace().small()).wrap());
        if ui.button("Copy").clicked() {
            ui.ctx().copy_text(cmd.clone());
        }
    });
}

/// Settings in the browser: whether agents may drive this tab. Off until
/// ticked, for this tab only.
#[cfg(target_arch = "wasm32")]
fn tab_relay_settings(ui: &mut egui::Ui) {
    ui.separator();
    ui.strong("Agents");
    let status = crate::web::relay_status();
    let mut on = status != "off";
    if ui
        .checkbox(&mut on, "Let AI agents drive this tab")
        .on_hover_text(
            "An agent connected to this server's MCP (patina-server), signed in as you, can then \
             move the view, take screenshots, annotate and build figures in this tab. Patina asks you before one writes a file or deletes what Undo can't bring back.",
        )
        .changed()
    {
        crate::web::set_relay(on);
    }
    if on {
        let shown = match status.split_once(' ') {
            Some(("retrying", why)) => format!("not connected: {why}"),
            _ if status.starts_with("connected") || status.starts_with("busy") => {
                "connected".into()
            }
            _ => "connecting…".into(),
        };
        ui.weak(shown);
    }
}

#[cfg(target_arch = "wasm32")]
impl ViewerApp {
    /// "Agents connected" in the bar while this tab is in the relay.
    fn agent_badge(&mut self, ui: &mut egui::Ui) {
        let status = crate::web::relay_status();
        let busy = status
            .strip_prefix("busy ")
            .and_then(|t| t.parse::<f64>().ok())
            .is_some_and(|t| js_sys::Date::now() - t < 5000.0);
        let text = if busy {
            "Agent working…"
        } else if status.starts_with("connected") || status.starts_with("busy") {
            "Agents connected"
        } else {
            return;
        };
        if busy {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_secs(1));
        }
        if ui
            .add(egui::Button::new(egui::RichText::new(text).small()).frame(false))
            .on_hover_text(
                "AI agents using this server's MCP can drive this tab. Settings turns this off.",
            )
            .clicked()
        {
            self.settings = true;
        }
    }
}

/// A menu's items, scrolling when they are longer than the window.
fn in_window<R>(ui: &mut egui::Ui, items: impl FnOnce(&mut egui::Ui) -> R) -> R {
    /// The menu's own edge, and a little air.
    const BELOW: f32 = 14.0;
    let bottom = ui.ctx().content_rect().bottom() - BELOW;
    // Always in sight when there is more, so that it can be found.
    ui.spacing_mut().scroll = egui::style::ScrollStyle::thin();
    let height = (bottom - ui.cursor().top()).max(80.0);
    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
    // A popup would stop it at a height of its own.
    ui.set_max_height(height);
    egui::ScrollArea::vertical()
        .max_height(height)
        .show(ui, items)
        .inner
}

/// Settings: which servers' agents may drive this window.
#[cfg(not(target_arch = "wasm32"))]
fn relay_settings(
    ui: &mut egui::Ui,
    prefs: &mut crate::prefs::Prefs,
    servers: &crate::servers::Servers,
    relays: &crate::relay::Relays,
) {
    ui.separator();
    ui.strong("Agents");
    let mut on = prefs.relay_enabled();
    if ui
        .checkbox(&mut on, "Let AI agents drive this window through Patina servers")
        .on_hover_text(
            "An agent connected to a server's MCP (patina-server), signed in as you, can then \
             move the view, take screenshots, annotate and build figures here. Patina asks you before one writes a file or deletes what Undo can't bring back.",
        )
        .changed()
    {
        prefs.set_relay_enabled(on);
    }
    if !on {
        return;
    }
    for e in &servers.entries {
        let name = if e.name.is_empty() { &e.url } else { &e.name };
        let (saved, files_saved) = prefs.relay_server(&e.url);
        let mut server_on = saved.unwrap_or(e.local);
        ui.horizontal(|ui| {
            if ui.checkbox(&mut server_on, name.as_str()).changed() {
                prefs.set_relay_server(&e.url, server_on, files_saved);
            }
            if server_on && !e.local {
                let mut files = files_saved;
                if ui
                    .checkbox(&mut files, "with access to this computer's files")
                    .on_hover_text("Lets agents on that server open files by path and export here.")
                    .changed()
                {
                    prefs.set_relay_server(&e.url, true, files);
                }
            }
            let status = relays
                .iter()
                .find(|r| r.target.url == e.url)
                .map(|r| r.status());
            match status {
                Some(crate::relay::Status::Connected(_)) => {
                    ui.weak("connected");
                }
                Some(crate::relay::Status::Retrying(err)) => {
                    ui.weak("not connected").on_hover_text(err);
                }
                Some(crate::relay::Status::Connecting) => {
                    ui.weak("connecting…");
                }
                None => {}
            }
        });
    }
}

fn format_mag(m: f64) -> String {
    if m >= 9.95 {
        format!("{m:.0}")
    } else {
        format!("{m:.1}")
    }
}

/// Where the overview sits: in the chosen corner, at most 220 points on its
/// long edge, and above the scale bar when both are at the bottom left.
fn overview_rect(
    screen: ERect,
    image: EVec2,
    corner: crate::prefs::Corner,
    scale_bar: bool,
    zoom_bar: bool,
) -> ERect {
    use crate::prefs::Corner;
    const MARGIN: f32 = 12.0;
    // At most 220 points along its long side, and never more than a
    // quarter of a narrow or short canvas, so it cannot hide the slide.
    let s = (220.0 / image.x.max(image.y).max(1.0))
        .min(0.25 * screen.width() / image.x.max(1.0))
        .min(0.25 * screen.height() / image.y.max(1.0));
    let size = image * s;
    let x = match corner {
        Corner::TopLeft | Corner::BottomLeft => screen.min.x + MARGIN,
        Corner::TopRight | Corner::BottomRight => screen.max.x - size.x - MARGIN,
    };
    let y = match corner {
        Corner::TopLeft | Corner::TopRight => screen.min.y + MARGIN,
        Corner::BottomLeft if scale_bar => screen.max.y - size.y - MARGIN - 48.0,
        Corner::BottomLeft => screen.max.y - size.y - MARGIN,
        Corner::BottomRight if !zoom_bar => screen.max.y - size.y - MARGIN,
        Corner::BottomRight => screen.max.y - size.y - MARGIN - 4.0 - workspace::ZOOM_ROOM,
    };
    ERect::from_min_size(Pos2::new(x, y), size)
}

fn draw_overview(
    painter: &egui::Painter,
    r: ERect,
    tex: &TextureHandle,
    info: &SlideInfo,
    vp: &Viewport,
    screen: Rect,
) {
    painter.rect_filled(r.expand(4.0), 4.0, Color32::from_black_alpha(160));
    let uv = ERect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
    painter.image(tex.id(), r, uv, Color32::WHITE);
    let vis = vp.visible_slide_rect(screen);
    let (w, h) = (info.width() as f64, info.height() as f64);
    let map = |v: Vec2| {
        Pos2::new(
            r.min.x + (v.x / w) as f32 * r.width(),
            r.min.y + (v.y / h) as f32 * r.height(),
        )
    };
    let view = ERect::from_min_max(map(vis.min), map(vis.max)).intersect(r);
    painter.rect_stroke(
        view,
        0.0,
        egui::Stroke::new(1.5, Color32::from_rgb(255, 200, 0)),
        egui::StrokeKind::Middle,
    );
}

fn save_screenshot(path: &std::path::Path, image: &egui::ColorImage) -> Result<(), String> {
    let [w, h] = image.size;
    let bytes: Vec<u8> = image.pixels.iter().flat_map(|c| c.to_array()).collect();
    let img = image::RgbaImage::from_raw(w as u32, h as u32, bytes)
        .ok_or("screenshot buffer has the wrong size")?;
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    img.save(path)
        .map_err(|e| format!("could not save {}: {e}", path.display()))?;
    log::info!("saved screenshot to {}", path.display());
    Ok(())
}

/// Accept automation commands on 127.0.0.1:`port`, one per line, replying
/// with one line of JSON each.
#[cfg(not(target_arch = "wasm32"))]
fn spawn_automation_server(port: u16, ctx: egui::Context) -> Receiver<AutoJob> {
    use std::io::{BufRead, BufReader, Write};
    let (tx, rx) = std::sync::mpsc::channel::<AutoJob>();
    std::thread::spawn(move || {
        let listener = match std::net::TcpListener::bind(("127.0.0.1", port)) {
            Ok(l) => l,
            Err(e) => {
                log::error!("automation port {port}: {e}");
                return;
            }
        };
        log::info!("automation listening on 127.0.0.1:{port}");
        for stream in listener.incoming().flatten() {
            let (tx, ctx) = (tx.clone(), ctx.clone());
            std::thread::spawn(move || {
                let Ok(read) = stream.try_clone() else { return };
                let mut out = stream;
                for line in BufReader::new(read).lines() {
                    let Ok(line) = line else { break };
                    let answer = match automation::parse(&line) {
                        Ok(None) => continue,
                        Err(e) => automation::reply(Err(e)),
                        Ok(Some(cmd)) => {
                            let (rtx, rrx) = std::sync::mpsc::channel();
                            if tx.send((cmd, Some(rtx.into()))).is_err() {
                                break;
                            }
                            ctx.request_repaint();
                            match rrx.recv() {
                                Ok(r) => r,
                                Err(_) => break,
                            }
                        }
                    };
                    if writeln!(out, "{answer}").is_err() {
                        break;
                    }
                }
            });
        }
    });
    rx
}

/// A scale bar in the bottom-left corner, when the slide's pixel size is
/// known. Returns where it is.
fn draw_scale_bar(
    painter: &egui::Painter,
    screen: ERect,
    info: &SlideInfo,
    vp: &Viewport,
) -> Option<ERect> {
    let mpp = info.microns_per_pixel?;
    let (len, label) = scale_bar_length(mpp / vp.zoom, 120.0);
    let px = (len / (mpp / vp.zoom)) as f32;
    let origin = screen.left_bottom() + EVec2::new(16.0, -16.0);
    let bg = ERect::from_min_max(
        origin + EVec2::new(-8.0, -28.0),
        origin + EVec2::new(px + 8.0, 8.0),
    );
    painter.rect_filled(bg, 4.0, Color32::from_black_alpha(140));
    painter.line_segment(
        [origin, origin + EVec2::new(px, 0.0)],
        egui::Stroke::new(3.0, Color32::WHITE),
    );
    painter.text(
        origin + EVec2::new(px / 2.0, -6.0),
        egui::Align2::CENTER_BOTTOM,
        label,
        egui::FontId::proportional(13.0),
        Color32::WHITE,
    );
    Some(bg)
}

/// A round length (1, 2 or 5 times a power of ten) in microns that is at
/// most `target_pts` points long, with its label.
pub fn scale_bar_length(um_per_pt: f64, target_pts: f64) -> (f64, String) {
    let target = target_pts * um_per_pt;
    let base = 10f64.powf(target.log10().floor());
    let mut len = base;
    for step in [2.0, 5.0] {
        if base * step <= target {
            len = base * step;
        }
    }
    let label = if len >= 1000.0 {
        format!("{} mm", len / 1000.0)
    } else if len >= 1.0 {
        format!("{len} µm")
    } else {
        format!("{} nm", (len * 1000.0).round())
    };
    (len, label)
}

fn to_vec(p: Pos2) -> Vec2 {
    Vec2::new(f64::from(p.x), f64::from(p.y))
}

fn to_rect(r: ERect) -> Rect {
    Rect::from_min_max(to_vec(r.min), to_vec(r.max))
}

#[cfg(not(target_arch = "wasm32"))]
impl ViewerApp {
    /// Keep this window in the relay of each connected server it may
    /// join: this computer's server unless turned off, others only once
    /// allowed in Settings.
    fn sync_relays(&mut self, ctx: &egui::Context) {
        let Some(agent) = &self.agent_tx else { return };
        let prefs = &self.state.prefs;
        let mut wanted = Vec::new();
        if prefs.relay_enabled() {
            for e in &self.state.servers.entries {
                let Some(store) = &e.store else { continue };
                let (saved, files) = prefs.relay_server(&e.url);
                let (on, files) = if e.local {
                    (saved.unwrap_or(true), true)
                } else {
                    (saved.unwrap_or(false), files)
                };
                if on {
                    wanted.push(crate::relay::Target {
                        url: e.url.clone(),
                        token: store.token().to_owned(),
                        files,
                        name: window_name(),
                    });
                }
            }
        }
        let registry = &self.registry;
        self.relays.sync(
            wanted,
            || {
                registry
                    .commands()
                    .iter()
                    .map(patina_api::Command::describe_json)
                    .collect()
            },
            agent,
            ctx,
        );
        if self.relays.busy() {
            ctx.request_repaint_after(std::time::Duration::from_secs(1));
        }
    }

    /// A small note in the bar while agents may drive this window; a
    /// click opens Settings.
    fn agent_badge(&mut self, ui: &mut egui::Ui) {
        if let Some(p) = profile_name() {
            ui.label(
                egui::RichText::new(format!("Profile: {p}"))
                    .small()
                    .strong(),
            )
            .on_hover_text(
                "Patina is using another settings folder (PATINA_CONFIG_DIR): its own \
                     projects, server and agents.",
            );
        }
        let connected: Vec<String> = self
            .relays
            .iter()
            .filter(|r| matches!(r.status(), crate::relay::Status::Connected(_)))
            .map(|r| r.target.url.clone())
            .collect();
        if connected.is_empty() {
            return;
        }
        let text = if self.relays.busy() {
            "Agent working…"
        } else {
            "Agents connected"
        };
        let r = ui
            .add(egui::Button::new(egui::RichText::new(text).small()).frame(false))
            .on_hover_text(format!(
                "AI agents using these servers' MCP can drive this window: {}. Patina asks you before one writes a file or deletes what Undo can't bring back. Settings turns this off.",
                connected.join(", ")
            ));
        if r.clicked() {
            self.settings = true;
        }
    }
}

/// The name servers list this window under.
#[cfg(not(target_arch = "wasm32"))]
fn window_name() -> String {
    let host = std::env::var("HOSTNAME")
        .ok()
        .filter(|h| !h.is_empty())
        .map(|h| h.trim_end_matches(".local").to_owned());
    let name = match host {
        Some(h) => format!("Patina on {h}"),
        None => "Patina on this computer".into(),
    };
    match profile_name() {
        Some(p) => format!("{name} ({p})"),
        None => name,
    }
}

/// The settings folder's name when Patina runs with another one than
/// usual (`PATINA_CONFIG_DIR`), such as `Patina-open`: a second profile
/// with its own projects, server and agents.
#[cfg(not(target_arch = "wasm32"))]
pub fn profile_name() -> Option<String> {
    let dir = std::path::PathBuf::from(std::env::var_os("PATINA_CONFIG_DIR")?);
    if Some(&dir) == patina_server::local::platform_config_dir().as_ref() {
        return None;
    }
    dir.file_name().map(|n| n.to_string_lossy().into_owned())
}

fn to_erect(r: Rect) -> ERect {
    ERect::from_min_max(
        Pos2::new(r.min.x as f32, r.min.y as f32),
        Pos2::new(r.max.x as f32, r.max.y as f32),
    )
}

#[cfg(target_arch = "wasm32")]
impl ViewerApp {
    /// The page is closed or loaded again: see [`State::send_unsaved`].
    pub(crate) fn send_unsaved(&mut self, try_only: bool) -> bool {
        self.run_asked();
        self.state.send_unsaved(try_only)
    }

    /// The page is out of sight, where it draws nothing and may be thrown
    /// away: save now.
    pub(crate) fn save_now(&mut self) {
        self.run_asked();
        self.state.project_autosave(f64::INFINITY, true);
    }
}

impl eframe::App for ViewerApp {
    /// For the page to reach the viewer between two frames
    /// (`eframe::WebRunner::app_mut`).
    #[cfg(target_arch = "wasm32")]
    fn as_any_mut(&mut self) -> Option<&mut dyn std::any::Any> {
        Some(self)
    }

    /// Save the open project slide before the window closes.
    fn on_exit(&mut self) {
        self.state.project_autosave(f64::INFINITY, true);
        #[cfg(not(target_arch = "wasm32"))]
        self.state.clusters.close();
        #[cfg(not(target_arch = "wasm32"))]
        if !self.headless
            && self.state.prefs.local_server_stop_on_quit()
            && let Some(data) = local_server_dir(self.state.config_dir.as_deref())
            && let Err(e) = patina_server::local::stop(&data, patina_server::local::addr_for(&data))
        {
            log::warn!("could not stop this computer's server: {e}");
        }
    }

    /// Feed injected automation input to egui, one batch per frame. The
    /// headless driver has no eframe loop to call this, so it takes the
    /// batches with [`ViewerApp::take_input_frame`] instead.
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        if let Some(events) = self.take_input_frame() {
            raw_input.events.extend(events);
        }
        // Choices in the native menu bar. Those for text editing go to the
        // focused text field as egui events; the rest run after the UI.
        #[cfg(target_os = "macos")]
        if let Some(m) = &mut self.native_menu {
            let text_focus = ctx.egui_wants_keyboard_input();
            let actions = m.take(text_focus, &mut raw_input.events);
            self.menu_actions.extend(actions);
        }
        let _ = ctx;
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        #[cfg(target_arch = "wasm32")]
        crate::web::fit_backing_store(&ctx);
        // A text field that had focus as the frame began may give it up while
        // the UI is built (Enter submits and leaves a single-line field); the
        // key it took must not also run a shortcut.
        let typing = ctx.egui_wants_keyboard_input();
        // Time spent building and drawing the last frame, without the idle
        // wait between frames.
        if let Some(cpu) = frame.info().cpu_usage {
            self.stats.push(cpu);
        }
        // On every screen, not only while slides are compared.
        #[cfg(not(target_arch = "wasm32"))]
        {
            let now = ctx.input(|i| i.time);
            self.state.poll_registration(now);
        }
        // What the person opened in the last frame, before agents act.
        #[cfg(not(target_arch = "wasm32"))]
        self.log_shown(Source::User);
        self.step_automation(&ctx);
        self.publish_page_state();
        self.handle_drops(&ctx);
        if std::mem::take(&mut self.state.want_open_file) {
            self.pick_file();
        }
        if std::mem::take(&mut self.state.want_open_folder) {
            self.pick_folder();
        }
        #[cfg(not(target_arch = "wasm32"))]
        if std::mem::take(&mut self.state.ask_xenium)
            && let Some(path) = rfd::FileDialog::new()
                .set_title("Open the output folder of a Xenium run")
                .pick_folder()
        {
            let path = serde_json::json!({ "path": path.to_string_lossy() });
            self.pending.push(("file.open-xenium", path));
        }
        #[cfg(not(target_arch = "wasm32"))]
        if std::mem::take(&mut self.state.ask_visium_hd)
            && let Some(path) = rfd::FileDialog::new()
                .set_title("Open the output folder of a Visium HD run")
                .pick_folder()
        {
            let mut args = serde_json::json!({ "path": path.to_string_lossy() });
            let needs_image = patina_analysis::visium_hd::Folder::open(&path)
                .ok()
                .is_some_and(|f| {
                    !matches!(f.image(), patina_analysis::visium_hd::ImageLookup::One(_))
                });
            if needs_image {
                if let Some(image) = rfd::FileDialog::new()
                    .set_title("Choose the full-size H&E image for this Visium HD run")
                    .set_directory(&path)
                    .pick_file()
                {
                    args["image"] = serde_json::json!(image.to_string_lossy());
                    self.pending.push(("file.open-visium-hd", args));
                }
            } else {
                self.pending.push(("file.open-visium-hd", args));
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        if std::mem::take(&mut self.state.trident.ask)
            && let Some(path) = rfd::FileDialog::new()
                .set_title("Open the folder given to Trident as --job_dir")
                .pick_folder()
        {
            let path = serde_json::json!({ "path": path.to_string_lossy() });
            self.pending.push(("trident.open", path));
        }
        if let Some(kind) = self.state.project_dialog.take() {
            if kind == "trash" {
                if let Some(p) = &mut self.state.project {
                    p.read_trash();
                }
            } else if kind == "share" {
                if let Some(p) = &mut self.state.project
                    && let Err(e) = crate::share_ui::open(p, &ctx)
                {
                    self.state.notice = Some(Notice::error(e));
                }
            } else {
                self.project_dialog(&kind);
            }
        }
        if self.state.servers.busy() {
            self.state.servers.poll();
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        #[cfg(not(target_arch = "wasm32"))]
        self.sync_relays(&ctx);
        let empty = self.state.slide.is_none() && !self.state.series_open();
        if let Some(p) = &mut self.state.project {
            let annotated = p.poll(&ctx);
            let checked = std::mem::take(&mut p.checks_ended);
            if p.browser || empty {
                p.browser = true;
            }
            if let Some(o) = self.state.open_project_slide_id()
                && annotated.contains(&o)
            {
                self.state.sync_open_annotations(&o);
            }
            if checked {
                self.state.records_changed();
            }
        }
        // Opening something anywhere leaves Home and Work for it.
        let shown = self.state.shown();
        self.state.nav.follow(shown);
        let stop = self.state.current_stop();
        let place = stop.place;
        let canvas = self.state.canvas_at(place);
        self.state.nav.observe(stop, canvas);
        if self.options.shell {
            self.shell_ui(ui, &ctx);
        } else {
            if self.options.mac_chrome {
                self.title_bar(ui, frame);
            } else {
                self.menu_bar(ui);
            }
            {
                use crate::nav::Place;
                let st = &self.state;
                let rail = crate::nav::RailState {
                    place,
                    blocked: Place::ALL
                        .into_iter()
                        .filter_map(|p| st.place_blocked(p).map(|why| (p, why)))
                        .collect(),
                    #[cfg(target_arch = "wasm32")]
                    absent: vec![Place::Catalog],
                    #[cfg(not(target_arch = "wasm32"))]
                    absent: Vec::new(),
                    waiting: st.work_waiting(),
                    help: st.help.is_some(),
                };
                if let Some(crate::nav::RailAction::Settings) =
                    crate::nav::rail(ui, &rail, &mut self.pending)
                {
                    self.settings = true;
                }
            }
            if let Some(around) = self.state.help {
                let page = if around {
                    crate::help::getting_around()
                } else {
                    crate::help::page(self.state.current_place(), self.state.current_mode())
                };
                if crate::help::panel(ui, &page, &mut self.pending) {
                    self.state.help = None;
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            let catalog_open = self.state.catalog.open;
            #[cfg(target_arch = "wasm32")]
            let catalog_open = false;
            if !catalog_open {
                self.case_bar(ui);
            }
            self.state.side_width = 0.0;
            self.state.overview_screen = None;
            #[cfg(not(target_arch = "wasm32"))]
            if !catalog_open {
                crate::catalog::job_strip(ui, &mut self.state.catalog);
            }
            #[cfg(not(target_arch = "wasm32"))]
            if let Some(crate::catalog::FinishedLayers {
                touched,
                detections,
                part_failed,
            }) = self.state.catalog.finished_layers.take()
            {
                if let Some(Ok(m) | Err(m)) = self.state.catalog.browse.message.clone() {
                    self.state.notice = Some(match part_failed {
                        true => Notice::error(m),
                        false => Notice::news(m),
                    });
                }
                if let Some(open) = self.state.open_project_slide_id()
                    && touched.contains(&open)
                {
                    self.state.sync_open_annotations(&open);
                    if detections {
                        self.state.sync_open_detections(&open);
                    }
                }
                if let Some(p) = self.state.project.as_mut() {
                    p.dirty = true;
                }
            }
            if catalog_open {
                // The Data catalog takes the whole window until closed.
                #[cfg(not(target_arch = "wasm32"))]
                {
                    self.catalog_screen(ui);
                    // Settled once the dataset is listed, whatever goes on
                    // downloading: automation waits on this.
                    self.idle_frames = if self.state.catalog.busy() {
                        0
                    } else {
                        self.idle_frames.saturating_add(1)
                    };
                }
            } else if place == crate::nav::Place::Home && self.state.slide.is_some()
                || self.state.nav.home
            {
                // Home over an open slide or project, which stay open.
                self.start_screen(ui);
                self.idle_frames = self.idle_frames.saturating_add(1);
            } else if place == crate::nav::Place::Work {
                let st = &self.state;
                let local = st.library.as_ref().map(|l| &l.work);
                let servers: Vec<(String, String, Option<&patina_core::work::MyWork>)> = st
                    .servers
                    .entries
                    .iter()
                    .filter(|e| e.store.is_some())
                    .map(|e| (e.url.clone(), e.label(), e.work.as_ref()))
                    .collect();
                crate::workflows_ui::work_page(ui, local, &servers, &mut self.pending);
                self.idle_frames = self.idle_frames.saturating_add(1);
            } else if self.state.case_view_open() {
                self.case_view(ui);
            } else if self.state.project_browser_visible() {
                let st = &mut self.state;
                if let Some(p) = &mut st.project {
                    let url = p.server_url.clone();
                    let progress = match &url {
                        Some(u) => st
                            .servers
                            .find(u)
                            .and_then(|e| e.progress.as_ref())
                            .map(|g| (u.as_str(), g)),
                        None => st
                            .workflow_windows
                            .local_progress
                            .as_ref()
                            .map(|g| ("local", g)),
                    };
                    crate::project_ui::browser(
                        ui,
                        p,
                        &st.project_tabs,
                        progress,
                        &mut self.pending,
                    );
                }
                let busy = self
                    .state
                    .project
                    .as_ref()
                    .is_some_and(|p| p.busy() || p.dirty);
                self.idle_frames = if busy {
                    0
                } else {
                    self.idle_frames.saturating_add(1)
                };
                if busy {
                    ctx.request_repaint_after(std::time::Duration::from_millis(50));
                }
            } else if self.state.series_open() {
                self.series_screen(ui);
            } else {
                self.measurement_panel(ui);
                #[cfg(not(target_arch = "wasm32"))]
                if let Some(sess) = &self.state.study {
                    crate::study_ui::panel(ui, sess, &mut self.pending);
                }
                self.annotation_dialogs(&ctx);
                if self.state.slide.is_none() {
                    self.start_screen(ui);
                    self.idle_frames = self.idle_frames.saturating_add(1);
                } else {
                    // The slide, and the cards floating over it.
                    egui::CentralPanel::no_frame().show(ui, |ui| {
                        let full = ui.max_rect();
                        self.state.plan_cover(self.options.headless, full.width());
                        self.canvas(ui);
                        self.cards(ui, full);
                    });
                }
            }
        }
        self.url_dialog(&ctx);
        self.workflow_windows(&ctx);
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.state.sync_aside();
            if let Some(url) = self.state.catalog.want_open.take() {
                // Show the slide: leave the catalog screen.
                self.state.catalog.open = false;
                self.state.open_from_catalog(&url);
            }
            if let Some(args) = self.state.catalog.want_add.take() {
                self.invoke_ui("catalog.add-to-project", &args);
            }
            if let Some(req) = self.state.catalog.browse.want_add_to.take() {
                self.catalog_add(req);
            }
            if let Some(open) = self.state.catalog.browse.want_open_project.take() {
                self.state.catalog.open = false;
                match open.server {
                    Some(server) => self.invoke_ui(
                        "server.open-project",
                        &serde_json::json!({ "server": server, "project": open.id }),
                    ),
                    None => self.invoke_ui("project.open", &serde_json::json!({ "path": open.id })),
                }
            }
            if let Some(url) = self.state.catalog.browse.want_projects.take()
                && let Err(e) = self.state.servers.refresh(&url)
            {
                log::debug!("could not list the projects of {url}: {e}");
            }
            if std::mem::take(&mut self.state.catalog.browse.want_reload)
                && let Some(s) = self.state.project.as_mut()
            {
                s.dirty = true;
            }
        }
        self.about_dialog(&ctx);
        self.palette(&ctx);
        self.action_log_window(&ctx);
        self.settings_dialog(&ctx);
        self.sign_in_dialog(&ctx);
        self.new_project_dialog(&ctx);
        #[cfg(not(target_arch = "wasm32"))]
        self.clinical_project_dialog(&ctx);
        self.server_files_dialog(&ctx);
        self.state.poll_analysis();
        self.state.poll_measure();
        #[cfg(not(target_arch = "wasm32"))]
        self.state.poll_xenium();
        #[cfg(not(target_arch = "wasm32"))]
        self.state.poll_transcripts();
        self.state.poll_server_job();
        #[cfg(not(target_arch = "wasm32"))]
        self.state.poll_local_run();
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.state.poll_anatomy();
            self.state.poll_features();
            self.state.poll_scan_findings();
            self.state.poll_methods();
        }
        self.state.poll_embed();
        #[cfg(target_arch = "wasm32")]
        self.state.poll_detections();
        #[cfg(target_arch = "wasm32")]
        self.state.poll_genes();
        #[cfg(target_arch = "wasm32")]
        self.state.poll_measurements();
        #[cfg(target_arch = "wasm32")]
        self.state.poll_predictions();
        #[cfg(not(target_arch = "wasm32"))]
        if self
            .state
            .study
            .as_ref()
            .is_some_and(|s| s.current.is_some())
        {
            crate::study::tick(&mut self.state);
            // The panel's clock.
            ctx.request_repaint_after(std::time::Duration::from_secs(1));
        }
        #[cfg(not(target_arch = "wasm32"))]
        self.state.poll_download();
        self.analysis_dialogs(&ctx);
        if let Some(p) = &mut self.state.project {
            crate::project_ui::dialogs(&ctx, p, &mut self.pending);
            crate::together::dialog(&ctx, p, &mut self.pending);
            crate::share_ui::dialog(&ctx, p, &mut self.pending);
            #[cfg(not(target_arch = "wasm32"))]
            crate::clinical_ui::dialogs(&ctx, p, &mut self.pending);
            if let Some(d) = p.ui.csv_dialog.as_ref().filter(|d| d.refresh) {
                let (path, column) = (d.path.clone(), d.column.clone());
                self.preview_csv(path, column);
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(p) = &mut self.state.project
            && let Some(d) = p.ui.clinical_dialog.take_if(|d| d.stale())
        {
            self.plan_clinical(d);
        }
        #[cfg(not(target_arch = "wasm32"))]
        self.count_cells(&ctx);
        #[cfg(not(target_arch = "wasm32"))]
        self.guide_frame(&ctx);
        // Keyboard shortcuts after the canvas and dialogs, so a polygon being
        // drawn takes Enter and an open dialog takes Escape first.
        self.shortcuts(&ctx, typing);
        #[cfg(target_os = "macos")]
        self.native_menu_frame(&ctx);
        if self.poll_deferred(&ctx) {
            let mut list = std::mem::take(&mut self.pending).into_iter();
            while let Some((id, args)) = list.next() {
                if !defers(id) {
                    let step = self.state.undo_step();
                    self.invoke_ui(id, &args);
                    // Only a drag on the slide queues this, and one that was
                    // meant to move the slide does too.
                    if id == "objects.translate" && self.state.undo_step() != step {
                        self.state.say_moved();
                    }
                    continue;
                }
                let (r, missed) =
                    patina_remote::http::deferring(|| self.invoke(id, &args, Source::User));
                if missed {
                    // The rest wait their turn behind it.
                    self.deferred = Some(Deferred::Ui((id, args)));
                    self.pending.extend(list);
                    break;
                }
                patina_remote::http::forget();
                if let Err(e) = r {
                    self.state.notice = Some(Notice::error(e));
                }
            }
        }
        // A slide opened by a command this frame (the menus queue theirs
        // until here) has not drawn yet, so the frames counted on the start
        // screen don't make it settled.
        let sources: Vec<_> = (0..self.state.compare.pane_count())
            .map(|k| {
                let s = self.state.on_canvas(compare::OnCanvas::Pane(k))?;
                Some(Arc::as_ptr(&s.source).cast::<()>() as usize)
            })
            .collect();
        if sources != self.settled_sources {
            self.settled_sources = sources;
            self.idle_frames = 0;
        }
        let now = ctx.input(|i| i.time);
        if let Some(n) = self.state.notice.take() {
            self.state.toasts.push(n, now);
            if self.options.shell {
                // The page has them from the next frame on.
                ctx.request_repaint();
            }
        }
        // Clear of the right-hand panel, where the decision sheet's Note
        // and Sign off are.
        #[cfg(not(target_arch = "wasm32"))]
        let below = self.state.guides.taken();
        #[cfg(target_arch = "wasm32")]
        let below = 0.0;
        let side = self.state.side_width;
        // And above the overview map, which stays usable under an error.
        let window = to_rect(ctx.content_rect());
        let below = match self.state.overview_screen {
            Some(r) if r.center().x > window.center().x && r.center().y > window.center().y => {
                ((window.max.y - r.min.y) as f32 - 32.0).max(below)
            }
            _ => below,
        };
        // And above the window and zoom in the corner of a scan.
        let scan = self
            .state
            .series
            .as_ref()
            .filter(|_| self.state.series_visible());
        let below = match scan.and_then(|v| v.readout) {
            Some(r) => (window.max.y as f32 - r.min.y - 36.0).max(below),
            None => below,
        };
        let undo = self.state.undo_step();
        if self.options.shell {
            if self.state.toasts.pass(&ctx, now, undo) {
                ctx.request_repaint();
            }
        } else if self.state.toasts.show(&ctx, now, [side, below], undo) {
            self.invoke_ui("edit.undo", &serde_json::json!({}));
        }
        // In shell mode the page draws it.
        if !self.options.shell
            && let Some(ask) = &mut self.state.asking
            && let Some(a) = crate::ask::card(&ctx, ask)
        {
            ask.answer = Some(a);
            ctx.request_repaint();
        }
        self.state.project_autosave(now, false);
        if !self.state.put_away.is_empty() {
            self.state.fit_detection_panels(false);
        }
        self.state.sync_annotations(now);
        self.state.keep_unsent_notes();
        #[cfg(target_arch = "wasm32")]
        self.state.poll_saved_predictions(now);
        #[cfg(not(target_arch = "wasm32"))]
        self.state.sync_here(now);
        if self
            .state
            .project
            .as_ref()
            .and_then(|p| p.open.as_ref())
            .is_some_and(|o| o.dirty_since.is_some())
        {
            ctx.request_repaint_after(std::time::Duration::from_millis(500));
        }
    }
}

impl State {
    /// After the open project's records were read again: what else shows
    /// them follows.
    fn records_changed(&mut self) {
        let Some(p) = &self.project else { return };
        // My work counts the library projects' cases: keep it current
        // (bug 44, N28).
        #[cfg(not(target_arch = "wasm32"))]
        if !p.is_remote()
            && let Some(l) = &mut self.library
        {
            l.refresh_work();
        }
        // Pixel size or channel names of the open slide may have changed.
        if let (Some(o), Some(s)) = (&p.open, &mut self.slide)
            && let Some(rec) = p.slides.iter().find(|r| r.id == o.slide)
        {
            s.apply_record(rec, &p.slides);
        }
    }

    /// Say when a workflow other than PHI review sends a slide back to the
    /// person (a gate found it outside the run's limits), once per slide,
    /// from My work as last read on this computer and each server. Not about
    /// the slide that is open: its check, beside it, says so.
    fn tell_sent_back(&mut self) {
        let open = self
            .project
            .as_ref()
            .and_then(|p| Some((p.server_url.clone(), p.open.as_ref()?.slide.to_string())));
        // The page asks for a slide first: until it is open, whether the
        // news is about it isn't known.
        if self.shell && open.is_none() {
            return;
        }
        let mut now: Vec<(String, String, String)> = Vec::new();
        let mut add = |store: &str, w: &patina_core::work::MyWork| {
            for i in w.items.iter().filter(|i| !i.template.is_empty()) {
                for s in &i.case.slides {
                    if s.stage == patina_core::work::Stage::SentBack {
                        now.push((
                            format!("{store} {} {}", i.workflow, s.id),
                            s.name.clone(),
                            i.workflow_name.clone(),
                        ));
                    }
                }
            }
        };
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(l) = &self.library {
            add("local", &l.work);
        }
        for e in &self.servers.entries {
            if let Some(w) = &e.work {
                add(&e.url, w);
            }
        }
        if let Some((server, slide)) = open {
            let (store, slide) = (
                format!("{} ", server.as_deref().unwrap_or("local")),
                format!(" {slide}"),
            );
            let here = now.iter().map(|(k, ..)| k);
            let here = here.filter(|k| k.starts_with(&store) && k.ends_with(&slide));
            self.told_sent_back.extend(here.cloned());
        }
        let fresh: Vec<&(String, String, String)> = now
            .iter()
            .filter(|(k, ..)| !self.told_sent_back.contains(k))
            .collect();
        if fresh.is_empty() {
            return;
        }
        let names: Vec<&str> = fresh.iter().map(|(_, n, _)| n.as_str()).collect();
        let n = names.len();
        self.notice = Some(Notice::news(format!(
            "{n} slide{} sent back to you by {}, outside its limits: {}. {} lists {}.",
            if n == 1 { "" } else { "s" },
            fresh[0].2,
            names.join(", "),
            if self.shell { "Work" } else { "My work" },
            if n == 1 { "it" } else { "them" },
        )));
        self.told_sent_back
            .extend(fresh.into_iter().map(|(k, ..)| k.clone()));
    }

    /// Slides of `project` were signed off together, perhaps not the open
    /// one's: only that one's changes are the next that Undo takes back.
    #[cfg(not(target_arch = "wasm32"))]
    fn signed_together(&mut self, project: &str, done: &Value) {
        let open = self.project.as_ref().is_some_and(|p| p.id == project);
        if open && done["signed"].as_u64().unwrap_or(0) > 0 {
            crate::review::signed(self, None);
        }
    }

    /// The person steps of a server project's workflows (other than PHI
    /// review, which has its own panel) on `slide`, shown beside it.
    /// `workflow.<op>` on a library project.
    #[cfg(not(target_arch = "wasm32"))]
    fn local_workflow(&mut self, project: &str, op: &str, args: &Value) -> Result<Value, String> {
        use crate::local_workflows::{self as lw, LOCAL};
        let store = self
            .library
            .as_ref()
            .ok_or("no slide library")?
            .store
            .clone();
        let (project, _) = lw::project(&store, project)?;
        let r = match op {
            "tasks" => {
                let slide = args["slide"]
                    .as_str()
                    .map(str::to_owned)
                    .or_else(|| self.open_project_slide_id())
                    .ok_or("no slide: open one or give slide")?;
                return self.load_tasks(LOCAL, &project, &slide);
            }
            "progress" => {
                if args["close"].as_bool() == Some(true) {
                    self.workflow_windows.local_progress = None;
                    return Ok(serde_json::json!({ "closed": true }));
                }
                return self.load_progress(LOCAL, &project, args["docked"].as_bool());
            }
            "sign-off-clean" => {
                if !self.by_person() {
                    return Err("signing off PHI reviews is a person's to do".into());
                }
                let note = args["note"].as_str().map(str::to_owned);
                let r = block_on(patina_core::project::ProjectStore::sign_off_clean_phi(
                    store.as_ref(),
                    &project,
                    &str_list(&args["slides"]),
                    note,
                ))
                .map_err(|e| e.to_string())?;
                self.signed_together(&project, &r);
                self.project_changed();
                self.refresh_library();
                return Ok(r);
            }
            _ => {
                // The runs read the open slide's annotations and gating
                // from the library.
                self.project_autosave(f64::INFINITY, true);
                let tools = lw::Tools {
                    detectors: self.detectors.clone(),
                    classifiers: self.config_dir.as_deref().map(crate::pixels::folder),
                };
                if op == "run" {
                    if self.local_run.is_some() {
                        return Err("the automatic steps are running already".into());
                    }
                    // An agent waits for the answer; a person's window
                    // stays usable.
                    if self.by_person() {
                        self.local_run =
                            Some(lw::Job::start(store, tools, &project, args, &self.ctx));
                        self.notice = Some(Notice::progress("Running the automatic steps…"));
                        return Ok(serde_json::json!({ "running": true }));
                    }
                }
                lw::request(&store, &tools, &project, op, args)?
            }
        };
        self.after_local_workflow(&project, op);
        Ok(r)
    }

    /// When the automatic steps a person started are over, say what they
    /// did and show it.
    #[cfg(not(target_arch = "wasm32"))]
    fn poll_local_run(&mut self) {
        let Some(r) = self.local_run.as_ref().and_then(|j| j.poll()) else {
            return;
        };
        let Some(job) = self.local_run.take() else {
            return;
        };
        self.notice = Some(match &r {
            Ok(v) => crate::local_workflows::told(v),
            Err(e) => Notice::error(e),
        });
        self.after_local_workflow(&job.project, "run");
        self.log.push(
            self.actor,
            "workflow.finished",
            &serde_json::json!({ "project": job.project }),
            &r,
            actions::now_rfc3339(),
        );
    }

    /// Put what clusters sent back on its slide, and tell of runs that ended.
    #[cfg(not(target_arch = "wasm32"))]
    fn poll_clusters(&mut self) {
        // Results wait as files until there is somewhere to put them.
        if self.library.is_none() {
            return;
        }
        let before = self.clusters.states();
        if let Some(ready) = self.clusters.poll() {
            let open = self.open_project_slide_id().as_ref() == Some(&ready.slide)
                && self.project.as_ref().is_some_and(|p| p.in_library);
            if open {
                // What is only on screen yet is part of what is there.
                self.project_autosave(f64::INFINITY, true);
            }
            let kept = match &self.library {
                Some(l) => crate::clusters::keep(l.store.as_ref(), &ready, &l.store.actor()),
                None => Err("the slide library is not open".into()),
            };
            if kept.is_ok() {
                if open {
                    self.sync_open_annotations(&ready.slide);
                }
                if let Ok((_, Some(cells))) = &kept
                    && open
                {
                    self.sync_open_detections(&ready.slide);
                    self.sync_predictions();
                    self.remember_swapped("Find cells".to_owned(), cells.clone());
                }
                self.project_changed();
            }
            self.clusters.kept(&ready, kept.map(|(says, _)| says));
        }
        for r in self.clusters.ended(&before) {
            let what = format!("{} on {}", r.label, r.cluster.name);
            self.notice = match r.state {
                patina_server::cluster::runs::State::Done => Some(Notice::news(format!(
                    "{what}: {}",
                    r.message.to_lowercase()
                ))),
                patina_server::cluster::runs::State::Failed => {
                    Some(Notice::error(format!("{what} failed: {}", r.message)))
                }
                _ => None,
            }
            .or(self.notice.take());
        }
    }

    /// Read again what `workflow.<op>` on a library project changed.
    #[cfg(not(target_arch = "wasm32"))]
    fn after_local_workflow(&mut self, project: &str, op: &str) {
        use crate::local_workflows::LOCAL;
        if matches!(op, "create" | "delete") {
            // The open slide's checks change with the runs.
            self.workflow_windows.tasks = Default::default();
        }
        if matches!(op, "run" | "answer") {
            self.project_changed();
            if let Some(o) = self.open_project_slide_id() {
                self.sync_open_annotations(&o);
                self.sync_open_detections(&o);
                let _ = self.load_tasks(LOCAL, project, &o);
            }
        }
        if !matches!(op, "list" | "status") {
            self.refresh_library();
            let open = self
                .workflow_windows
                .local_progress
                .as_ref()
                .is_some_and(|p| p.project == project);
            if open {
                let _ = self.load_progress(LOCAL, project, None);
            }
        }
    }

    /// A project's workflow runs in full and its slides, from a server or
    /// the library. For the checks of `one` slide: only the runs other than
    /// PHI review, and from a server only that slide.
    fn workflow_runs(
        &self,
        server: &str,
        project: &str,
        one: Option<&str>,
    ) -> Result<(Vec<Value>, Vec<patina_core::Slide>, String), String> {
        #[cfg(not(target_arch = "wasm32"))]
        if server == crate::local_workflows::LOCAL {
            let l = self.library.as_ref().ok_or("no slide library")?;
            let (mut full, slides, name) = crate::local_workflows::full(&l.store, project)?;
            if one.is_some() {
                full.retain(|w| w["template"] != patina_core::workflow::PHI_REVIEW);
            }
            return Ok((full, slides, name));
        }
        let store = self.servers.store(server)?;
        let list = match one {
            // Every slide opened asks this: no progress counts.
            Some(_) => store.workflows_brief(project),
            None => store.workflows(project, None),
        }
        .map_err(|e| e.to_string())?;
        let mut full = Vec::new();
        for w in list.as_array().into_iter().flatten() {
            if one.is_some() && w["template"] == patina_core::workflow::PHI_REVIEW {
                continue;
            }
            if let Some(id) = w["id"].as_str() {
                full.push(
                    store
                        .workflows(project, Some(id))
                        .map_err(|e| e.to_string())?,
                );
            }
        }
        let pid = project.to_owned();
        let found = one.and_then(|s| {
            let id = s.to_owned();
            let read = patina_core::ProjectStore::get_slide(store.as_ref(), &pid, &id);
            crate::loader::block_on(read).ok()
        });
        let slides = match found {
            Some(s) => vec![s],
            // Every slide, or one asked for by its name.
            None => crate::loader::block_on(patina_core::ProjectStore::query_slides(
                store.as_ref(),
                &pid,
                &Default::default(),
            ))
            .map_err(|e| e.to_string())?,
        };
        let name = self
            .servers
            .find(server)
            .and_then(|e| e.projects.iter().find(|p| p.info.id == project))
            .map_or_else(|| project.to_owned(), |p| p.info.name.clone());
        Ok((full, slides, name))
    }

    fn load_tasks(&mut self, server: &str, project: &str, slide: &str) -> Result<Value, String> {
        let (full, slides, _) = self.workflow_runs(server, project, Some(slide))?;
        let s = slides
            .iter()
            .find(|s| s.id == slide || s.name == slide)
            .ok_or_else(|| format!("no slide {slide}"))?;
        let tasks = crate::workflows_ui::Tasks::of(server, project, s, &full);
        let out: Vec<Value> = tasks
            .list
            .iter()
            .map(|t| {
                serde_json::json!({
                    "workflow": t.workflow, "step": t.step, "name": t.step_name,
                    "state": t.state, "items": t.items, "answers": t.answers,
                })
            })
            .collect();
        self.workflow_windows.tasks = tasks;
        Ok(serde_json::json!({ "slide": s.id, "tasks": out }))
    }

    /// Fetch every workflow of a server project in full and show them in
    /// its progress window.
    /// `docked` shows it in the project's Workflows tab instead of a
    /// window; `None` keeps where it was shown.
    fn load_progress(
        &mut self,
        server: &str,
        project: &str,
        docked: Option<bool>,
    ) -> Result<Value, String> {
        let (full, _, name) = self.workflow_runs(server, project, None)?;
        let mut p = crate::work_ui::Progress::new(project, &name, &full);
        let out = serde_json::json!({ "project": project, "workflows": full });
        let slot = if server == "local" {
            &mut self.workflow_windows.local_progress
        } else {
            &mut self
                .servers
                .find_mut(server)
                .ok_or_else(|| format!("no server {server}"))?
                .progress
        };
        let was = slot
            .as_ref()
            .is_some_and(|o| o.docked && o.project == project);
        p.docked = docked.unwrap_or(was);
        *slot = Some(p);
        Ok(out)
    }
}

/// Getting around: the rail's places ([`crate::nav`]).
impl State {
    /// The place shown: the Data catalog, Home or Work when chosen, the
    /// project browser, the slide, or Home when nothing is open.
    fn current_place(&self) -> crate::nav::Place {
        use crate::nav::Place;
        #[cfg(not(target_arch = "wasm32"))]
        if self.catalog.open {
            return Place::Catalog;
        }
        if self.nav.home {
            Place::Home
        } else if self.nav.work {
            Place::Work
        } else if self.project_browser_visible() {
            Place::Projects
        } else if self.slide.is_some() || self.series_open() {
            Place::Viewer
        } else {
            Place::Home
        }
    }

    /// What is open, beside Home and Work.
    fn shown(&self) -> crate::nav::Shown {
        crate::nav::Shown {
            slide: self
                .slide
                .as_ref()
                .map(|s| s.info().name.clone())
                .or_else(|| self.series_label()),
            project: self.project.as_ref().map(|p| p.id.to_string()),
            browser: self.project_browser_visible(),
            #[cfg(not(target_arch = "wasm32"))]
            catalog: self.catalog.open,
            #[cfg(target_arch = "wasm32")]
            catalog: false,
        }
    }

    /// Why a place cannot be gone to now, if it cannot.
    fn place_blocked(&self, p: crate::nav::Place) -> Option<&'static str> {
        use crate::nav::Place;
        match p {
            Place::Viewer if self.slide.is_none() && !self.series_open() => {
                Some("No slide is open")
            }
            Place::Projects if self.project.is_none() && self.library.is_none() => {
                Some("Open a project from Home first")
            }
            #[cfg(target_arch = "wasm32")]
            Place::Catalog => Some("The Data catalog is in the desktop app"),
            _ => None,
        }
    }

    fn close_catalog(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.catalog.open = false;
        }
    }

    fn go_place(&mut self, p: crate::nav::Place) -> Result<Value, String> {
        use crate::nav::Place;
        if let Some(why) = self.place_blocked(p) {
            return Err(why.into());
        }
        if p != Place::Viewer {
            // Before the place is noted, or this would count as opening
            // something, which leaves Home and Work.
            self.project_in_front();
        }
        match p {
            Place::Home => {
                self.close_catalog();
                self.nav.work = false;
                self.nav.home = true;
                // The cards count what was added to a project since.
                self.refresh_library();
            }
            Place::Work => {
                self.close_catalog();
                self.nav.home = false;
                self.nav.work = true;
            }
            Place::Projects => {
                self.close_catalog();
                self.nav.home = false;
                self.nav.work = false;
                if self.project.is_some() {
                    self.show_project_browser(true);
                } else {
                    self.open_library()?;
                }
                // A tab that lists what lives outside the project (figures,
                // studies, workflow progress) is read again on the way in.
                let tab = self.project.as_ref().map(|p| p.ui.tab);
                if let Some(t) = tab.filter(|t| *t != crate::project_tabs::Tab::Slides) {
                    self.project_tab(t)?;
                }
            }
            Place::Viewer => {
                self.slide_in_front();
                self.close_catalog();
                self.nav.home = false;
                self.nav.work = false;
                self.show_project_browser(false);
            }
            Place::Catalog => {
                self.nav.home = false;
                self.nav.work = false;
                self.catalog("browse", &serde_json::json!({}))?;
            }
        }
        self.nav.shown = Some(self.shown());
        Ok(self.place_json())
    }

    /// The Viewer's mode, read from what is open.
    fn current_mode(&self) -> crate::nav::Mode {
        use crate::nav::Mode;
        #[cfg(not(target_arch = "wasm32"))]
        let figure = self.figures.open;
        #[cfg(target_arch = "wasm32")]
        let figure = false;
        if self.review_mode.is_some() {
            Mode::Review
        } else if figure {
            Mode::Figure
        } else if self.compare.pane_count() > 1 {
            Mode::Compare
        } else if !self.hidden.contains(&Layer::ExplorePanel)
            || !self.hidden.contains(&Layer::GatingPanel)
        {
            Mode::Explore
        } else {
            self.task
        }
    }

    /// The place shown and, with a slide in the Viewer, its task.
    fn current_stop(&self) -> crate::nav::Stop {
        let place = self.current_place();
        let tasks = place == crate::nav::Place::Viewer && self.slide.is_some();
        crate::nav::Stop {
            place,
            mode: tasks.then(|| self.current_mode()),
            open: self.open_at(place),
        }
    }

    /// A stop in the history as it can be gone to now, or None if it can't.
    fn open_stop(&self, s: &crate::nav::Stop) -> Option<crate::nav::Stop> {
        if self.place_blocked(s.place).is_some() {
            return None;
        }
        let mut mode = None;
        if s.place == crate::nav::Place::Viewer && self.slide.is_some() {
            let now = self.current_mode();
            let m = s.mode.unwrap_or(now);
            if m != now && self.mode_blocked(m).is_some() {
                return None;
            }
            mode = Some(m);
        }
        Some(crate::nav::Stop {
            place: s.place,
            mode,
            open: self.open_at(s.place),
        })
    }

    /// Why a mode can't be chosen now.
    fn mode_blocked(&self, m: crate::nav::Mode) -> Option<&'static str> {
        use crate::nav::Mode;
        if self.slide.is_none() {
            return Some("No slide is open");
        }
        match m {
            Mode::Figure if cfg!(target_arch = "wasm32") => {
                Some("Figures are made in the desktop app")
            }
            Mode::Review if self.project.is_none() => {
                Some("Review mode works through cases in a project: open one from Home or Work")
            }
            Mode::Review
                if self.library.is_none()
                    && self
                        .project
                        .as_ref()
                        .is_some_and(|p| p.server_url.is_none()) =>
            {
                Some("Review works through cases in your slide library or on a server")
            }
            _ => None,
        }
    }

    /// Leave the current task and enter `m`, showing its card.
    fn set_mode(&mut self, m: crate::nav::Mode) -> Result<Value, String> {
        use crate::nav::Mode;
        if let Some(why) = self.mode_blocked(m) {
            return Err(why.into());
        }
        if self.current_place() != crate::nav::Place::Viewer {
            self.go_place(crate::nav::Place::Viewer)?;
        }
        let was = self.current_mode();
        // Picking a task is asking for its card.
        self.hidden.remove(&Layer::AnnotationPanel);
        self.squeeze.ask(m != Mode::Review);
        if was != m {
            match was {
                // Only "Back to My work" closes the slide (#835).
                Mode::Review => self.put_review_away(),
                Mode::Compare => {
                    self.leave_compare()?;
                }
                #[cfg(not(target_arch = "wasm32"))]
                Mode::Figure => {
                    crate::figure::run(self, "mode", &serde_json::json!({"close": true}))?;
                }
                // Leaving Annotate puts the tool down.
                Mode::Annotate => self.set_tool(Tool::Move),
                _ => {}
            }
        }
        self.task = match m {
            Mode::Annotate | Mode::Explore => m,
            _ => Mode::Slide,
        };
        for l in [Layer::ExplorePanel, Layer::GatingPanel] {
            self.hidden.insert(l);
        }
        match m {
            Mode::Slide | Mode::Annotate => {}
            Mode::Compare => {
                if self.compare.pane_count() < 2 {
                    self.enter_compare()?;
                }
            }
            Mode::Explore => {
                self.hidden.remove(&Layer::ExplorePanel);
            }
            #[cfg(not(target_arch = "wasm32"))]
            Mode::Figure => {
                crate::figure::run(self, "mode", &serde_json::json!({}))?;
            }
            #[cfg(target_arch = "wasm32")]
            Mode::Figure => {}
            Mode::Review => {
                if was != Mode::Review {
                    self.work_mode("enter", &self.review_from_here())?;
                }
            }
        }
        Ok(self.place_json())
    }

    /// Show one of the open project's tabs, loading what it lists.
    fn project_tab(&mut self, tab: crate::project_tabs::Tab) -> Result<(), String> {
        use crate::project_tabs::{Tab, TabData};
        let p = self.project.as_mut().ok_or("no project is open")?;
        if !Tab::of(p).contains(&tab) {
            return Err(format!("the slide library has no {} tab", tab.id()));
        }
        p.ui.tab = tab;
        let id = p.id.to_string();
        let server = match &p.server_url {
            Some(u) => Some(u.clone()),
            None if p.in_library && !p.library_view => Some("local".to_owned()),
            None => None,
        };
        if self.project_tabs.project != id {
            self.project_tabs = TabData {
                project: id.clone(),
                ..Default::default()
            };
        }
        match tab {
            #[cfg(not(target_arch = "wasm32"))]
            Tab::Figures => {
                let rows = match self.config_dir.as_deref() {
                    Some(dir) => {
                        let kept = crate::figure::kept(&crate::figure::folder(dir));
                        let p = self.project.as_ref().ok_or("no project is open")?;
                        Ok(crate::project_tabs::figures_of(kept, &id, &p.slides))
                    }
                    None => Err("figures are not kept here".to_owned()),
                };
                self.project_tabs.figures = Some(rows);
            }
            #[cfg(not(target_arch = "wasm32"))]
            Tab::Studies => {
                if let Some(url) = server.as_deref().filter(|s| *s != "local") {
                    let list = self
                        .servers
                        .store(url)
                        .and_then(|st| st.studies().map_err(|e| e.to_string()))
                        .map(|l| crate::project_tabs::studies_of(l, &id));
                    self.project_tabs.studies = Some(list);
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            Tab::Scans => {
                if let Some(url) = server.as_deref().filter(|s| *s != "local") {
                    let list = self.servers.store(url);
                    let list = list.and_then(|st| scan_findings::scans_of(&st, &id));
                    self.project_tabs.scans = Some(list);
                }
            }
            Tab::Workflows => {
                if let Some(server) = server {
                    self.project_tabs.workflows_error =
                        self.load_progress(&server, &id, Some(true)).err();
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn place_json(&self) -> Value {
        let now = self.current_place();
        let mut v = crate::nav::where_json(now, |p| self.place_blocked(p).is_none(), &self.nav);
        if now == crate::nav::Place::Viewer {
            v["mode"] = Value::from(self.current_mode().id());
        }
        if now == crate::nav::Place::Projects
            && let Some(p) = &self.project
        {
            v["tab"] = Value::from(p.ui.tab.id());
            v["tabs"] = crate::project_tabs::Tab::of(p)
                .iter()
                .map(|t| t.id())
                .collect::<Vec<_>>()
                .into();
        }
        v
    }

    /// File > Open Recent: the library's last opened projects, then the
    /// slides last opened outside a project. Built every frame for the Mac
    /// menu bar, so it doesn't look at the files (a slow network share
    /// would stall the frame); a missing one says so when chosen.
    fn recent_menu(&self) -> Vec<RecentItem> {
        let mut out = Vec::new();
        if let Some(lib) = &self.library {
            for p in lib.projects.iter().take(RECENT_PROJECTS) {
                out.push(RecentItem {
                    label: p.name.clone(),
                    command: "project.open",
                    args: serde_json::json!({ "path": p.id }),
                });
            }
        }
        for path in self.recent_slides.iter().take(RECENT_SLIDES) {
            let name = crate::project::recent_name(self.library.as_ref(), path);
            out.push(RecentItem {
                label: name,
                command: "file.open-path",
                args: serde_json::json!({ "target": path }),
            });
        }
        out
    }

    /// The breadcrumb for the place shown.
    fn crumbs(&self) -> Vec<crate::nav::Crumb> {
        use crate::nav::{Crumb, Place};
        let crumb = |text: &str, go: Option<&'static str>| Crumb {
            text: text.to_owned(),
            go,
        };
        let project = self.project.as_ref().map(|p| {
            if p.library_view {
                "Slide library".to_owned()
            } else {
                p.info.name.clone()
            }
        });
        // The rail shows the place; the breadcrumb adds the project and
        // slide, which only the Viewer needs.
        match self.current_place() {
            Place::Home | Place::Work | Place::Catalog => Vec::new(),
            // Where the project lives, then the project: the library is
            // one click up from a library project.
            Place::Projects => match &self.project {
                Some(p) if p.library_view => vec![crumb("Slide library", None)],
                Some(p) => {
                    let up = if p.is_remote() {
                        crumb(&p.source, None)
                    } else if p.in_library {
                        crumb("Slide library", Some("library.open"))
                    } else {
                        crumb("Project file", None)
                    };
                    vec![up, crumb(&p.info.name, None)]
                }
                None => Vec::new(),
            },
            Place::Viewer => {
                let mut v = Vec::new();
                // A scan by itself: its project is the one it came from, not
                // whichever is open.
                if self.slide.is_none()
                    && let Some(s) = &self.series
                {
                    let of = self.series_project.as_deref();
                    if let Some(p) = &self.project
                        && of == Some(p.id.to_string().as_str())
                    {
                        v.push(crumb(&p.info.name, Some("go.projects")));
                    }
                    v.push(crumb(&s.series().label(), None));
                    return v;
                }
                #[cfg(not(target_arch = "wasm32"))]
                let from_catalog = self.catalog_slide();
                #[cfg(target_arch = "wasm32")]
                let from_catalog = false;
                // A slide by itself is of no project, whichever is open.
                let of_project = self.slide.is_none()
                    || self.project.as_ref().is_some_and(|p| {
                        p.open.is_some() && !(p.library_view && self.aside.is_some())
                    });
                if from_catalog {
                    v.push(crumb("Catalog", Some("go.catalog")));
                } else if let Some(p) = project.filter(|_| of_project) {
                    v.push(crumb(&p, Some("go.projects")));
                }
                let blind = self.review.as_ref().is_some_and(|r| r.blind);
                let name = if blind {
                    "Slide".to_owned()
                } else {
                    self.open_slide_name()
                        .unwrap_or_else(|| "Viewer".to_owned())
                };
                v.push(crumb(&name, None));
                v
            }
        }
    }

    /// Cases waiting in My work, here and on the servers.
    fn work_waiting(&self) -> usize {
        // Finished cases stay listed but wait for nothing. A step whose
        // case is listed is counted with its case.
        let count = |w: &patina_core::work::MyWork| {
            w.counts.open_cases
                + w.tasks
                    .iter()
                    .filter(|t| {
                        !w.items.iter().any(|i| {
                            i.workflow == t.workflow
                                && i.project == t.project
                                && i.case.slides.iter().any(|s| s.id == t.slide)
                        })
                    })
                    .count()
        };
        self.library.as_ref().map_or(0, |l| count(&l.work))
            + self
                .servers
                .entries
                .iter()
                .filter_map(|e| e.work.as_ref())
                .map(count)
                .sum::<usize>()
    }
}

/// A command description's first sentence, for a menu item's hover tip.
fn first_sentence(d: &str) -> &str {
    match d.find(". ") {
        Some(i) => &d[..=i],
        None => d,
    }
}

/// Draw `add` at least as tall as it has been drawn under `key`: lines
/// that come and go (what still stands in the way of a sign-off) then do
/// not move what is below them, nor shorten a scroll area scrolled to its
/// end, which would move everything above.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
fn steady<R>(
    ui: &mut egui::Ui,
    key: impl std::hash::Hash + std::fmt::Debug,
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    let id = ui.make_persistent_id(("steady", key));
    let min: f32 = ui.data(|d| d.get_temp(id)).unwrap_or(0.0);
    let r = ui.vertical(|ui| {
        ui.set_min_height(min);
        add(ui)
    });
    let h = r.response.rect.height();
    if h > min {
        ui.data_mut(|d| d.insert_temp(id, h));
    }
    r.inner
}

/// Arguments for `series.zoom` matching the slide view's zoom and fit commands.
fn series_zoom_args(id: &str) -> Option<Value> {
    match id {
        "view.zoom-in" => Some(serde_json::json!({ "factor": 1.25 })),
        "view.zoom-out" => Some(serde_json::json!({ "factor": 0.8 })),
        "view.fit" => Some(serde_json::json!({ "fit": true })),
        _ => None,
    }
}

/// Commands that read detection measurements, so a read-only slide's
/// measurements (fetched only when wanted) are in before they run.
fn reads_measurements(id: &str) -> bool {
    ["detections.", "explore.", "multiplex.", "cells."]
        .iter()
        .any(|p| id.starts_with(p))
        || crate::spatial::KEEPS.contains(&id)
        || matches!(id, "layers.describe" | "objects.get" | "objects.properties")
}

/// What the HTML page around the browser's canvas reads by itself, and again
/// whenever the slide's cells change (`cells_rev`), as they do when their
/// measurements arrive.
fn page_reads_again(id: &str) -> bool {
    matches!(
        id,
        "objects.get"
            | "detections.summary"
            | "detections.table"
            | "multiplex.markers"
            | "multiplex.gating"
    )
}

/// The app icon for About, decoded the first time and then kept.
fn app_icon(ctx: &egui::Context) -> Option<egui::TextureHandle> {
    let id = egui::Id::unique("app-icon");
    if let Some(t) = ctx.data(|d| d.get_temp(id)) {
        return Some(t);
    }
    let img = image::load_from_memory(crate::APP_ICON).ok()?;
    // At most 96 points, so 256 pixels is sharp on every screen.
    let img = img.thumbnail(256, 256).to_rgba8();
    let size = [img.width() as usize, img.height() as usize];
    let t = ctx.load_texture(
        "app-icon",
        egui::ColorImage::from_rgba_unmultiplied(size, &img),
        egui::TextureOptions::LINEAR,
    );
    ctx.data_mut(|d| d.insert_temp(id, t.clone()));
    Some(t)
}

#[cfg(test)]
mod tests {
    use super::{enclosing_zarr, scale_bar_length};
    use std::path::Path;

    #[test]
    fn files_inside_a_zarr_open_the_zarr() {
        let z = Path::new("/data/cycif.ome.zarr");
        assert_eq!(enclosing_zarr(&z.join("zarr.json")), z);
        assert_eq!(enclosing_zarr(&z.join("0/c/0/0/0")), z);
        assert_eq!(enclosing_zarr(z), z);
        let svs = Path::new("/data/CMU-1.svs");
        assert_eq!(enclosing_zarr(svs), svs);
    }

    #[test]
    fn scale_bar_picks_round_lengths() {
        // 0.5 µm per point: 120 points is 60 µm, so 50 µm.
        assert_eq!(scale_bar_length(0.5, 120.0), (50.0, "50 µm".into()));
        // 20 µm per point: 2400 µm, so 2 mm.
        assert_eq!(scale_bar_length(20.0, 120.0), (2000.0, "2 mm".into()));
        assert_eq!(scale_bar_length(0.004, 120.0).1, "200 nm");
    }
}
