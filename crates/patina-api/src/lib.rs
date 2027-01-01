//! The extension surface of Patina.
//!
//! Patina has no runtime plugin system. To add a feature you write a normal
//! Rust crate against this one, implement [`Extension`], and list it in
//! `patina-app` behind a Cargo feature. The app's own built-in commands
//! register through the same [`Registry`], so they double as examples.
//!
//! This crate is kept small on purpose; changes here are deliberate. Commands
//! can take JSON arguments and return JSON results ([`Command::with_args`]),
//! which is how scripts and agents pass coordinates, ids and file paths.
//! Analysis joins through [`Detector`] ([`Registry::add_detector`]): work
//! that reads tiles and returns detections with measurements. Panels and
//! importers join in later phases. See `EXTENDING.md` at the repository
//! root for a walk-through.
//!
//! The registry is also how agents and scripts drive the app: every action
//! should be a command here, never UI-only, so the `--automation` protocol
//! and the planned MCP server (`patina --mcp`) can list and run it. Give
//! each command a [`Command::describe`] sentence; it becomes the tool
//! description agents read.
//!
//! ```
//! use patina_api::{Command, Extension, Menu, Registry, Viewer};
//!
//! struct ZoomTwice;
//!
//! impl Extension for ZoomTwice {
//!     fn name(&self) -> &'static str {
//!         "zoom-twice"
//!     }
//!     fn register(&self, registry: &mut Registry) {
//!         registry.add(
//!             Command::new("example.zoom-4x", "Zoom in 4×", Menu::View, |v: &mut dyn Viewer| {
//!                 v.zoom_by(4.0)
//!             })
//!             .needs_slide(),
//!         );
//!     }
//! }
//!
//! let mut registry = Registry::default();
//! ZoomTwice.register(&mut registry);
//! assert!(registry.get("example.zoom-4x").is_some());
//! ```

use std::fmt;
use std::sync::Arc;

pub mod undo;

pub use egui::{Key, KeyboardShortcut, Modifiers};
pub use patina_core::analysis::CANCELLED;
pub use patina_core::detection;
pub use patina_core::project::{DisplaySettings, ProjectId, ProjectStore, SlideQuery};
pub use patina_core::{
    Annotation, Annotations, ChannelDisplay, ChannelStats, Detection, Detections, Detector,
    DetectorOutput, DisplayAdjust, PathClass, PixelType, Progress, RangePreset, Rect, Region,
    Shape, SlideInfo, TileSource, Viewport,
};
pub use serde_json::{Value, json};

/// What an argument-taking command returns: a JSON result, or an error
/// message for the person or agent that called it.
pub type CommandResult = Result<Value, String>;

/// A review queue: the project's slides with one tag, worked through one at
/// a time with a decision recorded on each (see `docs/review.md`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewSession {
    /// Slides with this tag are in the queue.
    pub tag: String,
    /// Hide slide names in the review panel and title bar; the queue is in a
    /// shuffled order fixed when the review started.
    pub blind: bool,
}

/// The canvas tools, as in QuPath's toolbar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Tool {
    /// Pan; click to select, drag a selected annotation to move it.
    #[default]
    Move,
    Rectangle,
    Ellipse,
    Line,
    /// Click vertices and double-click to finish, or drag freehand.
    Polygon,
    /// As polygon, but open.
    Polyline,
    /// Paint an area with a round brush that scales with zoom. Alt erases.
    Brush,
    /// Like the brush, but grows into nearby pixels of similar colour, so it
    /// snaps to tissue edges. Alt erases.
    Wand,
    /// Click to add points to a points annotation.
    Points,
}

impl Tool {
    pub const ALL: [Tool; 9] = [
        Tool::Move,
        Tool::Rectangle,
        Tool::Ellipse,
        Tool::Line,
        Tool::Polygon,
        Tool::Polyline,
        Tool::Brush,
        Tool::Wand,
        Tool::Points,
    ];

    /// Lowercase name, used in command ids and JSON.
    pub fn name(self) -> &'static str {
        match self {
            Tool::Move => "move",
            Tool::Rectangle => "rectangle",
            Tool::Ellipse => "ellipse",
            Tool::Line => "line",
            Tool::Polygon => "polygon",
            Tool::Polyline => "polyline",
            Tool::Brush => "brush",
            Tool::Wand => "wand",
            Tool::Points => "points",
        }
    }

    /// The id of the command that selects this tool, such as `tools.brush`.
    pub fn command_id(self) -> &'static str {
        match self {
            Tool::Move => "tools.move",
            Tool::Rectangle => "tools.rectangle",
            Tool::Ellipse => "tools.ellipse",
            Tool::Line => "tools.line",
            Tool::Polygon => "tools.polygon",
            Tool::Polyline => "tools.polyline",
            Tool::Brush => "tools.brush",
            Tool::Wand => "tools.wand",
            Tool::Points => "tools.points",
        }
    }

    pub fn from_name(name: &str) -> Option<Tool> {
        Tool::ALL.into_iter().find(|t| t.name() == name)
    }
}

/// Optional parts of the viewer that commands can show or hide.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Layer {
    /// The thumbnail map in the corner of the canvas.
    Overview,
    /// The scale bar in the corner of the canvas.
    ScaleBar,
    /// The side panel with slide details, label and macro images.
    SlidePanel,
    /// The side panel with channel display ranges, brightness, contrast and
    /// gamma.
    AdjustPanel,
    /// The left panel with the annotation and class lists.
    AnnotationPanel,
    /// Annotations drawn over the slide.
    Annotations,
    /// Annotations filled with a translucent colour.
    AnnotationFill,
    /// Annotation names drawn on the slide.
    AnnotationNames,
    /// Detected nuclei and cells drawn over the slide.
    Detections,
    /// Detections filled with their class colour.
    DetectionFill,
    /// The measurement table of the detections.
    MeasurementPanel,
    /// The multiplex gating panel: marker thresholds and phenotypes.
    GatingPanel,
    /// The channel lens: a magnifier showing other channels of the image.
    Lens,
    /// The Explore panel: cell selection, populations, linked plots,
    /// embeddings and density maps.
    ExplorePanel,
    /// Density maps drawn over the slide.
    DensityMaps,
    /// Agent notes' pins and outlines, and the agent's focus box.
    Notes,
    /// The Notes panel: agents' notes, findings and questions.
    NotesPanel,
    /// Everything outside the tissue slide QC outlined, covered in
    /// [`Viewer::background_fill`].
    Blackout,
    /// Grey over what slide QC flagged too, while [`Layer::Blackout`] is on.
    BlackoutFlagged,
    /// What slide QC outlined. Until someone chooses, shown where the
    /// project may be annotated and hidden where it can only be looked at.
    QcOutlines,
    /// First-class prediction layers (PredictionMap and ScoredPoints) drawn over the slide.
    Predictions,
}

/// The viewer as commands see it.
///
/// What scrolling over a slide does, when a person has chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlideScroll {
    Zoom,
    Move,
}

/// What covers the background of a slide while it is hidden
/// ([`Layer::Blackout`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackgroundFill {
    /// As the empty glass of a brightfield slide.
    White,
    /// As fluorescence with no signal.
    Black,
}

impl BackgroundFill {
    pub fn name(self) -> &'static str {
        match self {
            BackgroundFill::White => "white",
            BackgroundFill::Black => "black",
        }
    }

    pub fn other(self) -> Self {
        match self {
            BackgroundFill::White => BackgroundFill::Black,
            BackgroundFill::Black => BackgroundFill::White,
        }
    }
}

/// The app implements this; commands get `&mut dyn Viewer` and never touch
/// egui state directly, so they are easy to test with a mock.
pub trait Viewer {
    fn has_slide(&self) -> bool;
    /// Why command `id` can't run now, where only the app knows.
    fn why_not(&self, _id: &str) -> Option<String> {
        None
    }
    fn slide_info(&self) -> Option<&SlideInfo>;
    /// What to call the open slide: its name in the project, if it has one.
    fn slide_name(&self) -> Option<String> {
        self.slide_info().map(|i| i.name.clone())
    }
    /// What the open brightfield slide is stained with, when that is known.
    fn slide_stain(&self) -> Option<patina_core::stain::Stain> {
        None
    }
    fn viewport(&self) -> Option<Viewport>;
    fn set_viewport(&mut self, viewport: Viewport);

    /// Zoom about the centre of the canvas.
    fn zoom_by(&mut self, factor: f64);
    /// Show the whole slide.
    fn zoom_to_fit(&mut self);
    /// One level-0 slide pixel per physical screen pixel.
    fn zoom_to_native(&mut self);
    /// Pan by a fraction of the canvas size; `(0.5, 0.0)` moves half a
    /// screen to the right.
    fn pan_by_fraction(&mut self, fx: f64, fy: f64);

    fn display_adjust(&self) -> DisplayAdjust;
    fn set_display_adjust(&mut self, adjust: DisplayAdjust);

    fn layer_visible(&self, layer: Layer) -> bool;
    fn set_layer_visible(&mut self, layer: Layer, visible: bool);

    /// The class new shapes get, if one is picked.
    fn drawing_class(&self) -> Option<String> {
        None
    }
    fn set_drawing_class(&mut self, _class: Option<String>) {}
    /// Detection classes hidden on the slide (`""` is cells with no class).
    fn hidden_cell_classes(&self) -> Vec<String> {
        Vec::new()
    }
    fn set_cell_class_shown(&mut self, _class: &str, _shown: bool) {}
    /// Whether annotations are coloured by person, and whose are hidden.
    fn people_view(&self) -> patina_core::people::PeopleView {
        Default::default()
    }
    fn set_people_view(&mut self, _view: patina_core::people::PeopleView) {}

    /// Open the generated demo slide.
    fn open_demo(&mut self);
    /// Open the generated multiplex demo slide (6 channels, 16-bit).
    fn open_demo_multiplex(&mut self);
    /// Ask the app to show its open-file dialog.
    fn request_open_file(&mut self);
    /// Ask the app to show its open-URL dialog.
    fn request_open_url(&mut self);
    /// Ask the app to show a folder dialog, for OME-Zarr folders.
    fn request_open_folder(&mut self) {}
    /// Say what a command did, or what to do instead: a short message that
    /// goes by itself.
    fn notify(&mut self, message: String);
    /// Say that something failed: this message stays until it is closed.
    fn notify_error(&mut self, message: String);

    /// How each channel of a multichannel slide is shown, in channel order.
    /// Empty for RGB slides and when no slide is open.
    fn channel_displays(&self) -> Vec<ChannelDisplay>;
    /// Replace the channel displays. Must have one entry per channel;
    /// returns an error otherwise or when no multichannel slide is open.
    fn set_channel_displays(&mut self, displays: Vec<ChannelDisplay>) -> Result<(), String>;
    /// The open slide's channel views (named channel sets, such as
    /// "Immune 1"), saved with its display settings.
    fn channel_views(&self) -> Vec<patina_core::ChannelView> {
        Vec::new()
    }
    /// Replace the open slide's channel views.
    fn set_channel_views(&mut self, _views: Vec<patina_core::ChannelView>) -> Result<(), String> {
        Err("channel views are not available here".into())
    }
    /// Clean channel names from the dataset's mapping: `preview`, `apply` or
    /// `remove`, on the open slide or the project's like it. `panel` names
    /// the saved panel an approved draft becomes.
    fn clean_names(
        &mut self,
        _action: &str,
        _project: bool,
        _panel: Option<&str>,
    ) -> CommandResult {
        Err("clean channel names are not available here".into())
    }
    /// The project's own mapping of channel names: `inspect`, `draft`,
    /// `reuse`, `check` or `discard`. Approving one is `clean_names("apply")`.
    fn mapping(&mut self, _action: &str, _args: &Value) -> CommandResult {
        Err("channel name drafts are not available here".into())
    }
    /// Intensity statistics per channel, once they have been read from a
    /// low-resolution level. `None` while loading and for RGB slides.
    fn channel_stats(&self) -> Option<Vec<ChannelStats>>;
    /// Set the display range of one channel, or every channel for `None`,
    /// from a preset. Auto and Min/Max read statistics first if needed.
    fn apply_range_preset(
        &mut self,
        preset: RangePreset,
        channel: Option<usize>,
    ) -> Result<(), String>;
    /// Raw values at level-0 pixel (`x`, `y`), one per channel (R, G, B for
    /// RGB slides), read from the full-resolution level.
    fn pixel_values(&self, x: f64, y: f64) -> Result<Vec<f32>, String>;

    // ---- Phase 2: opening by name, annotations and tools ----

    /// Open a slide file or server URL.
    fn open(&mut self, target: &str) -> Result<(), String> {
        let _ = target;
        Err("opening by path is not available here".into())
    }

    /// The view as JSON: slide, viewport, channels, layers, tool, selection.
    fn state_json(&self) -> Value {
        Value::Null
    }

    /// The canvas in screen points.
    fn canvas(&self) -> Rect {
        Rect::from_min_size(patina_core::Vec2::new(0.0, 0.0), 1024.0, 768.0)
    }

    /// The part of the canvas that no card covers: where fitting the slide
    /// or going to a region or a cell puts it.
    fn clear_canvas(&self) -> Rect {
        self.canvas()
    }

    /// The slide region a person sees: what the uncovered part of the
    /// canvas shows, in level-0 pixels.
    fn seen_region(&self) -> Option<Rect> {
        self.viewport()
            .map(|vp| vp.slide_rect_under(self.clear_canvas(), self.canvas()))
    }

    /// Bring a slide point to the middle of the uncovered canvas.
    fn look_at(&mut self, p: patina_core::Vec2) {
        if let Some(mut vp) = self.viewport() {
            vp.look_at(p, self.canvas(), self.clear_canvas());
            self.set_viewport(vp);
        }
    }

    /// Say how much of the canvas's edges, `[left, top, right, bottom]` in
    /// screen points, something outside the viewer covers (a web page's
    /// own panels).
    fn set_insets(&mut self, _insets: [f64; 4]) {}

    /// What scrolling over a slide does; `None` leaves it to what scrolls
    /// (a mouse wheel zooms, a trackpad moves the slide).
    fn set_slide_scroll(&mut self, _does: Option<SlideScroll>) {}

    /// What the hidden background of the open slide is covered with: white
    /// on brightfield and black on fluorescence, until someone switches it.
    fn background_fill(&self) -> BackgroundFill {
        BackgroundFill::White
    }
    /// Switch it, for slides of the same kind as the open one.
    fn set_background_fill(&mut self, _fill: BackgroundFill) {}

    /// The open slide's annotations; `None` with no slide open.
    fn annotations(&self) -> Option<&Annotations> {
        None
    }

    fn annotations_mut(&mut self) -> Option<&mut Annotations> {
        None
    }

    fn tool(&self) -> Tool {
        Tool::Move
    }

    fn set_tool(&mut self, tool: Tool) {
        let _ = tool;
    }

    /// End the shape being drawn or dragged; false when there is none. An
    /// outline that was clicked and has corners enough is kept.
    fn cancel_drawing(&mut self) -> bool {
        false
    }

    /// Pick one point of the selected set of points by itself, or none. One
    /// past the last says that the point picked was removed.
    fn pick_point(&mut self, _point: Option<usize>) {}

    /// The point picked by itself: its set and which one it is.
    fn picked_point(&self) -> Option<(String, usize)> {
        None
    }

    /// Whether the last thing done to the selected set of points was to
    /// remove the one picked. A second press of Delete must not take the rest.
    fn picked_point_went(&self) -> bool {
        false
    }

    /// Selection mode: the drawing tools select the annotations inside the
    /// shape instead of making a new one, as in QuPath.
    fn selection_mode(&self) -> bool {
        false
    }

    fn set_selection_mode(&mut self, on: bool) {
        let _ = on;
    }

    /// The wand region grown from level-0 point (`x`, `y`) inside a circle
    /// of `radius` level-0 pixels, as a GeoJSON geometry, read from the
    /// displayed colours. `sensitivity` defaults to the app's setting.
    fn wand(
        &mut self,
        x: f64,
        y: f64,
        radius: f64,
        sensitivity: Option<f64>,
    ) -> Result<Value, String> {
        let _ = (x, y, radius, sensitivity);
        Err("the wand is not available here".into())
    }

    /// Who is acting right now: the user's name, `agent` (MCP) or `script`
    /// (automation). New annotations record it as their author.
    fn actor(&self) -> String {
        "user".into()
    }

    /// True while a person is acting (menus, shortcuts, the canvas), false
    /// for an agent or a script. Some changes, such as clearing a slide's
    /// PHI status, are a person's to make.
    fn by_person(&self) -> bool {
        true
    }

    /// The current time as RFC 3339, if the platform knows it.
    fn now(&self) -> Option<String> {
        None
    }

    /// Put text on the system clipboard.
    fn copy_text(&mut self, text: String) {
        let _ = text;
    }

    /// The text on the clipboard, where the app can read it: the system
    /// pasteboard on the Mac, otherwise the last text this app copied.
    fn clipboard_text(&mut self) -> Option<String> {
        None
    }

    /// Ask the app to show a file dialog to import annotations.
    fn request_import(&mut self) {}

    /// Ask the app to show a file dialog to export annotations.
    fn request_export(&mut self) {}

    /// Open the properties dialog for the selected annotation.
    fn request_properties(&mut self) {}

    /// Recent actions as JSON, oldest first.
    fn action_log(&self) -> Value {
        Value::Array(Vec::new())
    }

    // ---- Phase 3: projects ----

    /// The open project: its store and id.
    fn project(&self) -> Option<(Arc<dyn ProjectStore>, ProjectId)> {
        None
    }

    /// Open a project, or create one named `create`. With the slide
    /// library, `path` is a project in it (id or name) or a project file to
    /// import, and new projects are made in the library; without it,
    /// `path` is a project file, created at `path` with `create`.
    /// Returns the project's details as JSON.
    fn open_project(&mut self, path: &str, create: Option<&str>) -> Result<Value, String> {
        let _ = (path, create);
        Err("projects are not available here".into())
    }

    /// Open the whole slide library in the browser.
    fn open_library(&mut self) -> Result<Value, String> {
        Err("the slide library is not available here".into())
    }

    /// Write the open project to a standalone project file at `path`.
    fn export_project(&mut self, path: &str) -> Result<Value, String> {
        let _ = path;
        Err("projects are not available here".into())
    }

    /// Close the open project, saving first.
    fn close_project(&mut self) {}

    /// The library's projects, last opened first, as JSON.
    fn recent_projects(&self) -> Value {
        Value::Array(Vec::new())
    }

    /// Open one of the project's slides in the viewer, with its saved
    /// annotations and display settings.
    fn open_project_slide(&mut self, slide: &str) -> Result<(), String> {
        let _ = slide;
        Err("projects are not available here".into())
    }

    /// The project slide open in the viewer, if any.
    fn open_project_slide_id(&self) -> Option<String> {
        None
    }

    /// The server the open project is on; `None` for a project on this
    /// computer (or none open).
    fn project_server_url(&self) -> Option<String> {
        None
    }

    /// The open project's server takes slides that each person opens with
    /// their own Hugging Face account.
    fn project_server_own_accounts(&self) -> bool {
        false
    }

    /// A command changed the open project: `back` takes the change back, in
    /// this order. `label` names the change in Undo ("Add tag Rescan").
    fn remember(&mut self, _label: String, _back: Vec<undo::ProjectEdit>) {}
    /// The person did something to the open project that Undo can't take
    /// back. Undo then says `why`, once, instead of undoing what came before.
    fn remember_final(&mut self, _label: String, _why: String) {}
    /// What Undo would take back and Redo would do again.
    fn undo_label(&self) -> Option<String> {
        None
    }
    fn redo_label(&self) -> Option<String> {
        None
    }
    /// Take back the last change, of any kind. Its label, or `None` when
    /// there is nothing to undo.
    fn undo(&mut self) -> Result<Option<String>, String> {
        Ok(None)
    }
    fn redo(&mut self) -> Result<Option<String>, String> {
        Ok(None)
    }

    /// Project data changed: views reload, and new slides get their
    /// thumbnails and file details read in the background.
    fn project_changed(&mut self) {}

    /// Only these slides' own records changed (their answers, sign-off,
    /// metadata): reads those again rather than the whole project, which
    /// takes seconds with tens of thousands of slides.
    fn slides_changed(&mut self, _slides: &[String]) {
        self.project_changed();
    }

    /// Save the open project slide's annotation edits now, if any wait for
    /// the next autosave.
    fn save_open_annotations(&mut self) {}

    /// Something other than the viewer (the PHI check, a catalog layer)
    /// changed the stored annotations of `slide`. If it is open, the
    /// check's candidate boxes and catalog layer shapes are taken from the
    /// store, keeping the viewer's own unsaved edits.
    fn sync_open_annotations(&mut self, _slide: &str) {}

    /// Something other than the viewer (a catalog detection layer) replaced
    /// the stored detections of `slide`. If it is open, they are reloaded.
    fn sync_open_detections(&mut self, _slide: &str) {}

    /// Slides selected in the project browser, by id.
    fn project_selection(&self) -> Vec<String> {
        Vec::new()
    }

    fn set_project_selection(&mut self, ids: Vec<String>) {
        let _ = ids;
    }

    /// The project browser's current tree node, filters and order.
    fn project_query(&self) -> SlideQuery {
        SlideQuery::default()
    }

    fn set_project_query(&mut self, query: SlideQuery) {
        let _ = query;
    }

    fn project_browser_visible(&self) -> bool {
        false
    }

    /// Show the project browser in place of the slide, or go back.
    fn show_project_browser(&mut self, show: bool) {
        let _ = show;
    }

    /// Display settings copied with "Copy display settings".
    fn display_clipboard(&self) -> Option<DisplaySettings> {
        None
    }

    fn set_display_clipboard(&mut self, settings: Option<DisplaySettings>) {
        let _ = settings;
    }

    /// The open slide's display settings as they are now.
    fn current_display(&self) -> Option<DisplaySettings> {
        None
    }

    /// Re-read the open slide's display settings from the project, after
    /// they were changed there.
    fn reload_display(&mut self) {}

    /// Read the open slide's prediction layers from its project again, after
    /// a command changed them there.
    fn reload_predictions(&mut self) {}

    /// Ask the app to show a project dialog: `new`, `open`, `add-slides`,
    /// `add-folder`, `export`, `import-csv`, `import-clinical`,
    /// `published-clinical`, `import-qupath` or `relink`.
    fn request_project_dialog(&mut self, kind: &str) {
        let _ = kind;
    }

    /// The review queue being worked through, if one is running.
    fn review(&self) -> Option<ReviewSession> {
        None
    }

    /// Start (`Some`) or stop (`None`) a review queue; the app shows the
    /// review panel while one runs.
    fn set_review(&mut self, review: Option<ReviewSession>) {
        let _ = review;
    }

    // ---- Phase 5: servers ----

    /// What the user may do in the open project. `None` for a local
    /// project (or none), where everything is allowed.
    fn project_access(&self) -> Option<patina_core::Access> {
        None
    }

    /// The servers the app knows, with their sign-in state, as JSON.
    fn servers(&self) -> Value {
        Value::Array(Vec::new())
    }

    /// Sign in to a server and remember it. Returns the server as JSON.
    fn sign_in(&mut self, url: &str, login: &str, password: &str) -> Result<Value, String> {
        let _ = (url, login, password);
        Err("servers are not available here".into())
    }

    /// Open a view-only site, which has no sign-in. Returns the server as
    /// JSON.
    fn open_view_only(&mut self, url: &str) -> Result<Value, String> {
        let _ = url;
        Err("servers are not available here".into())
    }

    /// Try a server as a guest (one with `[guests]`): a new account with no
    /// password. Returns the server as JSON.
    fn sign_in_guest(&mut self, url: &str) -> Result<Value, String> {
        let _ = url;
        Err("servers are not available here".into())
    }

    /// What a server offers for signing in (methods and single sign-on
    /// providers), without signing in.
    fn sign_in_methods(&mut self, url: &str) -> Result<Value, String> {
        let _ = url;
        Err("servers are not available here".into())
    }

    /// Start single sign-on through the system browser with `provider` (or
    /// the server's only one). Returns at once; the server connects when
    /// the browser comes back.
    fn sign_in_sso(&mut self, url: &str, provider: Option<&str>) -> Result<Value, String> {
        let _ = (url, provider);
        Err("servers are not available here".into())
    }

    /// Start single sign-on with a device code to type into any browser.
    /// Returns the code and where to type it.
    fn sign_in_device(&mut self, url: &str) -> Result<Value, String> {
        let _ = url;
        Err("servers are not available here".into())
    }

    /// Accept a signed-in server's terms of use, as shown to the person.
    fn accept_terms(&mut self, server: &str) -> Result<(), String> {
        let _ = server;
        Err("servers are not available here".into())
    }

    /// Sign out of a server and forget its token.
    fn sign_out(&mut self, server: &str) -> Result<(), String> {
        let _ = server;
        Err("servers are not available here".into())
    }

    /// A signed-in server's store, by URL or name.
    fn server_store(&self, server: &str) -> Result<Arc<dyn ProjectStore>, String> {
        let _ = server;
        Err("servers are not available here".into())
    }

    /// The projects on a server, with group, owner and access, as JSON.
    fn server_projects(&mut self, server: &str) -> Result<Value, String> {
        let _ = server;
        Err("servers are not available here".into())
    }

    /// Create a project on a server, in `group` or the user's only group.
    fn create_server_project(
        &mut self,
        server: &str,
        name: &str,
        group: Option<&str>,
    ) -> Result<Value, String> {
        let _ = (server, name, group);
        Err("servers are not available here".into())
    }

    /// Open a server project, as `open_project` opens a file.
    fn open_server_project(&mut self, server: &str, project: &str) -> Result<Value, String> {
        let _ = (server, project);
        Err("servers are not available here".into())
    }

    /// My work: this computer's review cases and each signed-in server's,
    /// as `{local, servers: [{server, name, work}]}`. `refresh` reloads
    /// them first.
    fn my_work(&mut self, refresh: bool) -> Result<Value, String> {
        let _ = refresh;
        Err("My work is not available here".into())
    }

    /// Open a case's slide from My work: the project (on `server`, or in
    /// the library) and then the slide, whose decision sheet opens with it.
    fn open_work(
        &mut self,
        server: Option<&str>,
        project: &str,
        slide: Option<&str>,
    ) -> Result<Value, String> {
        let _ = (server, project, slide);
        Err("My work is not available here".into())
    }

    /// A review-workflow request to a server project: `op` is `list`,
    /// `status`, `create`, `assign` or `distribute`, with `args` as the
    /// `workflow.*` commands take them.
    fn workflow(
        &mut self,
        server: &str,
        project: &str,
        op: &str,
        args: &Value,
    ) -> Result<Value, String> {
        let _ = (server, project, op, args);
        Err("servers are not available here".into())
    }

    /// Review mode, working through the cases a workflow hands the person:
    /// `op` is `enter`, `position`, `next-case`, `previous-case`,
    /// `next-slide`, `previous-slide`, `open-case`, `stay`, `summary`,
    /// `auto-advance`, `leave` (the `work.*` commands), or `after-done`,
    /// which a sign-off, a second look or a second check calls to move on.
    fn work_mode(&mut self, op: &str, args: &Value) -> Result<Value, String> {
        let _ = (op, args);
        Err("review mode is not available here".into())
    }

    /// Is review mode on?
    fn in_work_mode(&self) -> bool {
        false
    }

    /// Show or close one of the Workflows section's windows: `my-work` or
    /// `templates` (with `select`, the template shown first).
    fn workflow_window(
        &mut self,
        which: &str,
        show: bool,
        select: Option<&str>,
    ) -> Result<Value, String> {
        let _ = (which, show, select);
        Err("windows are not available here".into())
    }

    /// Ask the app to show its sign-in dialog, with `url` filled in.
    fn request_sign_in(&mut self, url: Option<&str>) {
        let _ = url;
    }

    // ---- Phase 6: reader studies ----

    /// Run a reader-study operation (`open`, `start`, `answer`, `submit`,
    /// ...; see the `study.*` commands) on the app's study session.
    fn study(&mut self, op: &str, args: &Value) -> Result<Value, String> {
        let _ = (op, args);
        Err("reader studies are not available here".into())
    }

    // ---- Phase 15: agent notes ----

    /// Run an agent-notes operation (`start`, `post`, `update`, `list`,
    /// `focus`, `end`, `review`, `panel`; see the `notes.*` commands) on
    /// the open slide's notes.
    fn notes(&mut self, op: &str, args: &Value) -> Result<Value, String> {
        let _ = (op, args);
        Err("agent notes are not available here".into())
    }

    /// Run a prediction-layer operation (`list`, `add`, `remove`, `set`,
    /// `top`, `compare`, `export`; see the `predictions.*` commands) on the
    /// open slide's prediction layers.
    fn predictions(&mut self, op: &str, args: &Value) -> Result<Value, String> {
        let _ = (op, args);
        Err("prediction layers are not available here".into())
    }

    /// Run an operation on the open slide's kept sets of cells (see the
    /// `cellsets.*` commands).
    fn cell_sets(&mut self, op: &str, args: &Value) -> Result<Value, String> {
        let _ = (op, args);
        Err("sets of cells are not available here".into())
    }

    /// Run an operation on outside methods (`dialog`, `list`, `run`,
    /// `status`, `cancel`; see the `method.*` commands). None of them
    /// switches outside methods on or allows one: a person does that in the
    /// window.
    fn methods(&mut self, op: &str, args: &Value) -> Result<Value, String> {
        let _ = (op, args);
        Err("outside methods run in the desktop app only".into())
    }

    /// The person has finished reading the open slide of a project read
    /// independently. Without `sure` the app asks them first.
    fn finish_reading(&mut self, sure: bool) -> Result<Value, String> {
        let _ = sure;
        Err("this project isn't read independently".into())
    }

    // ---- Phase 13: public datasets ----

    /// Go to one of the rail's places (`home`, `projects`, `viewer`,
    /// `catalog`, `work`), or `back` or `forward` through the places
    /// visited. Returns where the app is now, as [`Viewer::place`] does.
    fn go(&mut self, place: &str) -> Result<Value, String> {
        let _ = place;
        Err("this viewer has no places to go to".into())
    }

    /// Where the app is: the place shown, the places it can go to, and
    /// whether back and forward lead anywhere.
    fn place(&self) -> Value {
        Value::Null
    }

    /// Run a public-dataset operation (`browse`, `list`, `show`,
    /// `resolve`, `slides`, `open`; see the `catalog.*` commands).
    fn catalog(&mut self, op: &str, args: &Value) -> Result<Value, String> {
        let _ = (op, args);
        Err("public datasets are not available here".into())
    }

    /// Slide QC beside the viewer: `dialog` opens or closes its dialog,
    /// `start` measures in the background and `status` tells how that goes
    /// (see `qc.dialog`, `qc.check` and `qc.status`).
    fn slide_qc(&mut self, op: &str, args: &Value) -> Result<Value, String> {
        let _ = (op, args);
        Err("slide QC is not available here".into())
    }

    /// Check these slides of the open project for PHI, one after another in
    /// the background (`phi.check` with `background`).
    fn check_phi_in_background(&mut self, slides: &[String]) -> Result<(), String> {
        let _ = slides;
        Err("PHI checks are not available here".into())
    }

    /// The output folder of Trident: `open`, `show`, `status`, `export` and
    /// `close` (see the `trident.*` commands).
    fn trident(&mut self, op: &str, args: &Value) -> Result<Value, String> {
        let _ = (op, args);
        Err("Trident folders are not available here".into())
    }

    /// Open the folder of a Xenium run: its image, with its cells and gene
    /// counts (see `file.open-xenium`).
    fn open_xenium(&mut self, args: &Value) -> Result<Value, String> {
        let _ = args;
        Err("Xenium runs are not available here".into())
    }

    /// Open the folder of a Space Ranger 4+ Visium HD run: its full-size H&E
    /// image, with Space Ranger's cells and gene counts (see `file.open-visium-hd`).
    fn open_visium_hd(&mut self, args: &Value) -> Result<Value, String> {
        let _ = args;
        Err("Visium HD runs are not available here".into())
    }

    /// The counts of gene `f` of the open slide's cells, when only the list
    /// of genes came with them
    /// ([`patina_core::genes::Genes::listed_only`]).
    fn gene_counts(&mut self, f: usize) -> Result<Vec<u8>, String> {
        let _ = f;
        Err("the counts of this gene are not available here".into())
    }

    /// The dataset in the catalog that the open spatial run is from, and its
    /// name there, when it came from the catalog.
    fn catalog_run(&mut self) -> Option<(String, String)> {
        None
    }

    /// Show single transcripts of the open Xenium run as points (see
    /// `genes.transcripts`).
    fn transcripts(&mut self, args: &Value) -> Result<Value, String> {
        let _ = args;
        Err("Xenium runs are not available here".into())
    }

    /// Slurm clusters reached over SSH, and what runs on them (see the
    /// `cluster.*` commands).
    fn clusters(&mut self, op: &str, args: &Value) -> Result<Value, String> {
        let _ = (op, args);
        Err("clusters are not available here".into())
    }

    /// Run a pixel classifier operation (`dialog`, `train`, `apply`,
    /// `list`, `delete`; see the `classify.*` commands).
    fn pixel_classifier(&mut self, op: &str, args: &Value) -> Result<Value, String> {
        let _ = (op, args);
        Err("pixel classifiers are not available here".into())
    }

    /// Run a Figure mode operation (`mode`, `add`, `inset`, `export`, ...;
    /// see the `figure.*` commands).
    fn figure(&mut self, op: &str, args: &Value) -> Result<Value, String> {
        let _ = (op, args);
        Err("figures are not available here".into())
    }

    // ---- Phase 4: analysis ----

    /// The open slide's detections; `None` with no slide open.
    fn detections(&self) -> Option<&Detections> {
        None
    }

    /// The Explore plots and density layers of the open slide.
    fn explore(&self) -> Option<&patina_core::explore::ExploreState> {
        None
    }

    fn explore_mut(&mut self) -> Option<&mut patina_core::explore::ExploreState> {
        None
    }

    /// Both at once: the detections and the Explore state of the open
    /// slide, for commands that read one and change the other.
    fn detections_and_explore(
        &mut self,
    ) -> Option<(&mut Detections, &mut patina_core::explore::ExploreState)> {
        None
    }

    /// Start an embedding on a worker thread. A viewer that cannot hands
    /// the job back, and the command computes it at once.
    fn spawn_embedding(
        &mut self,
        job: patina_core::explore::EmbeddingJob,
    ) -> Result<Value, Box<patina_core::explore::EmbeddingJob>> {
        Err(Box::new(job))
    }

    fn detections_mut(&mut self) -> Option<&mut Detections> {
        None
    }

    /// `removed` of the slide's detections were just taken away; they were
    /// `before`. A viewer with an undo history can bring them back.
    fn detections_cleared(&mut self, _before: Detections, _removed: usize) {}

    /// The detectors extensions registered, in registration order.
    fn detectors(&self) -> Vec<Arc<dyn Detector>> {
        Vec::new()
    }

    /// Start `detector` on `region` of the open slide in the background.
    /// When it finishes, detections whose centroid is in the region are
    /// replaced by the new ones. Returns what was started as JSON.
    fn start_detection(
        &mut self,
        detector: Arc<dyn Detector>,
        region: Region,
        params: Value,
    ) -> Result<Value, String> {
        let _ = (detector, region, params);
        Err("analysis is not available here".into())
    }

    /// The detectors of the server the open slide is on, when it is on
    /// one (the server runs them); `None` for a slide on this computer.
    fn server_detectors(&mut self) -> Option<Vec<Arc<dyn Detector>>> {
        None
    }

    /// Start analysis of the open slide on its server: `body` is what the
    /// server's `POST .../analysis` takes (`kind` detect or measure). The
    /// server stores the results with the slide, and the viewer reloads
    /// them when the job finishes. Progress shows in `analysis_status`.
    fn start_server_analysis(&mut self, body: Value) -> Result<Value, String> {
        let _ = body;
        Err("the open slide is not on a server".into())
    }

    /// The running or last analysis: detector, progress, outcome.
    fn analysis_status(&self) -> Value {
        Value::Null
    }

    /// Stop the running analysis, if any.
    fn cancel_analysis(&mut self) {}

    /// Ask the app to show the analysis dialog for a detector, or a file
    /// dialog to export or import detections: `detect`, `export-csv`,
    /// `export-geojson` or `import-geojson`.
    fn request_analysis_dialog(&mut self, kind: &str) {
        let _ = kind;
    }

    /// The data folder (where downloaded models go): its path, where the
    /// choice came from (`env`, `settings` or `default`) and the model
    /// folders searched.
    fn data_folder(&self) -> Value {
        Value::Null
    }

    /// Choose the data folder (kept in the settings); `None` goes back to
    /// the default.
    fn set_data_folder(&mut self, path: Option<String>) -> Result<Value, String> {
        let _ = path;
        Err("settings are not available here".into())
    }

    /// Start downloading models (`names`, or all on offer) from `source`
    /// (a URL or folder; default the Patina models release) into the
    /// model folder, in the background.
    fn start_model_download(
        &mut self,
        names: Vec<String>,
        source: Option<String>,
    ) -> Result<Value, String> {
        let _ = (names, source);
        Err("downloading models is not available here".into())
    }

    /// The running or last model download.
    fn model_download_status(&self) -> Value {
        Value::Null
    }

    // ---- multiplex ----

    /// Rename the open slide's channels (saved with the project when one
    /// is open). `names` has one name per channel.
    fn set_channel_names(&mut self, names: Vec<String>) -> Result<(), String> {
        let _ = names;
        Err("channel names cannot be changed here".into())
    }

    /// Start measuring the detections' compartments in the background;
    /// progress shows in `analysis_status`.
    fn start_measure(&mut self, params: Value) -> Result<Value, String> {
        let _ = params;
        Err("measuring is not available here".into())
    }

    /// The channel lens's settings and the slide region under it.
    fn lens(&self) -> Value {
        Value::Null
    }

    /// Change the channel lens (see the `lens.set` command for the
    /// arguments).
    fn set_lens(&mut self, args: &Value) -> Result<Value, String> {
        let _ = args;
        Err("the lens is not available here".into())
    }

    // ---- Phase 7: comparing slides ----

    /// Panes, links, registrations, overlays and the lens, where the
    /// viewer supports them.
    fn compare(&mut self) -> Option<&mut dyn Compare> {
        None
    }

    fn compare_ref(&self) -> Option<&dyn Compare> {
        None
    }

    // ---- Radiology: the slice viewer ----

    /// One `series.*` command (`op` is the part after `series.`): open a
    /// DICOM series from disk, move through slices, set the window.
    fn series_op(&mut self, _op: &str, _args: &Value) -> CommandResult {
        Err("the radiology slice viewer is not available here".into())
    }
}

/// Comparing slides (Phase 7): several panes, links between them,
/// registrations, registered overlays and the registered-image lens.
///
/// One entry point keeps this crate small: `op` names the operation (the
/// part of the command id after its namespace, such as `layout`, `open`,
/// `link`, `run`, `landmark-add`, `overlay`, `lens`) and `args` is the
/// command's JSON arguments. See `patina-app`'s `compare_cmds` for the
/// list and their schemas.
pub trait Compare {
    /// Layout, panes, link, overlays, lens and registrations as JSON.
    fn compare_state(&self) -> Value;
    fn compare_op(&mut self, op: &str, args: &Value) -> CommandResult;
}

/// Top-level menus a command can appear in, grouped by task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Menu {
    /// Slides, projects, servers and the data catalog: opening, adding,
    /// importing and exporting.
    File,
    Edit,
    /// The canvas, its overlays and panels, and the image display.
    View,
    /// The places of the rail (Home, Projects, Viewer, Catalog, Work),
    /// back and forward.
    Go,
    /// Drawing tools and what to do with shapes.
    Annotate,
    /// Detection, classification, measurement, gating and slide QC.
    Analyze,
    /// Panes, linking, lenses and registration.
    Compare,
    /// PHI checks, review queues, workflows and review mode.
    Review,
}

impl Menu {
    pub const ALL: [Menu; 8] = [
        Menu::File,
        Menu::Edit,
        Menu::View,
        Menu::Go,
        Menu::Annotate,
        Menu::Analyze,
        Menu::Compare,
        Menu::Review,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Menu::File => "File",
            Menu::Edit => "Edit",
            Menu::View => "View",
            Menu::Go => "Go",
            Menu::Annotate => "Annotate",
            Menu::Analyze => "Analyze",
            Menu::Compare => "Compare",
            Menu::Review => "Review",
        }
    }
}

type PlainAction = Box<dyn Fn(&mut dyn Viewer) + Send + Sync>;
type ArgsAction = Box<dyn Fn(&mut dyn Viewer, &Value) -> CommandResult + Send + Sync>;

enum Action {
    Plain(PlainAction),
    Args(ArgsAction),
}

/// An action with a menu entry and an optional keyboard shortcut.
pub struct Command {
    pub id: &'static str,
    pub label: &'static str,
    /// One sentence on what the command does, for agents and tooltips.
    pub description: &'static str,
    pub menu: Menu,
    /// Keyboard shortcuts; the first is shown in menus.
    pub shortcuts: Vec<KeyboardShortcut>,
    /// Disabled while no slide is open.
    pub needs_slide: bool,
    /// Disabled while no project is open.
    pub needs_project: bool,
    /// Disabled outside review mode ([`Viewer::in_work_mode`]).
    pub needs_work_mode: bool,
    /// On a server, disabled unless the user's access allows this.
    pub requires: Option<patina_core::Action>,
    /// Left out of menus (still reachable by shortcut).
    pub hidden: bool,
    /// Only reads state; never logged or undone.
    pub read_only: bool,
    /// JSON Schema of the arguments object, for commands made with
    /// [`Command::with_args`]. Agents see it as the MCP tool's input schema.
    pub params: Option<Value>,
    /// Changes how a slide looks ([`Command::on_pane`]): takes `pane`.
    pub on_pane: bool,
    action: Action,
}

impl Command {
    /// `id` should be namespaced, such as `view.zoom-in` or
    /// `my-extension.do-thing`.
    pub fn new(
        id: &'static str,
        label: &'static str,
        menu: Menu,
        action: impl Fn(&mut dyn Viewer) + Send + Sync + 'static,
    ) -> Self {
        Self {
            id,
            label,
            description: "",
            menu,
            shortcuts: Vec::new(),
            needs_slide: false,
            needs_project: false,
            needs_work_mode: false,
            requires: None,
            hidden: false,
            read_only: false,
            params: None,
            on_pane: false,
            action: Action::Plain(Box::new(action)),
        }
    }

    /// A command that takes a JSON object of arguments and returns a JSON
    /// result. `params` is the JSON Schema of the arguments, such as
    /// `json!({"type": "object", "properties": {"x": {"type": "number"}}})`.
    /// From a menu or shortcut it runs with an empty object, so commands
    /// that need arguments should be [`Command::hidden`].
    pub fn with_args(
        id: &'static str,
        label: &'static str,
        menu: Menu,
        params: Value,
        action: impl Fn(&mut dyn Viewer, &Value) -> CommandResult + Send + Sync + 'static,
    ) -> Self {
        let mut c = Self::new(id, label, menu, |_| {});
        c.params = Some(params);
        c.action = Action::Args(Box::new(action));
        c
    }

    /// Mark the command as a pure read, such as a state query.
    pub fn read_only(mut self) -> Self {
        self.read_only = true;
        self
    }

    /// Add a keyboard shortcut. Call again for alternatives.
    pub fn shortcut(mut self, modifiers: Modifiers, key: Key) -> Self {
        self.shortcuts.push(KeyboardShortcut::new(modifiers, key));
        self
    }

    /// The command changes (or reads) how a slide looks, and any slide on
    /// the canvas can be the one: adds a `pane` argument. The app points the
    /// viewer's display calls at that pane while the command runs.
    pub fn on_pane(mut self) -> Self {
        self.on_pane = true;
        let params = self
            .params
            .get_or_insert_with(|| json!({"type": "object", "properties": {}}));
        params["properties"]["pane"] = json!({
            "description": "Which slide on the canvas: a pane number (0 is the main slide, the default), or \"overlay\" for the slide laid over it",
            "oneOf": [{"type": "integer", "minimum": 0}, {"type": "string", "enum": ["overlay"]}]
        });
        self
    }

    /// Set the description agents and tooltips show.
    pub fn describe(mut self, description: &'static str) -> Self {
        self.description = description;
        self
    }

    pub fn hidden(mut self) -> Self {
        self.hidden = true;
        self
    }

    pub fn needs_slide(mut self) -> Self {
        self.needs_slide = true;
        self
    }

    pub fn needs_project(mut self) -> Self {
        self.needs_project = true;
        self
    }

    /// Only in review mode.
    pub fn needs_work_mode(mut self) -> Self {
        self.needs_work_mode = true;
        self
    }

    /// Needs the open project, if it is on a server, to allow `action`.
    /// Local projects, and slides opened with no project, allow everything.
    pub fn requires(mut self, action: patina_core::Action) -> Self {
        self.requires = Some(action);
        self
    }

    pub fn enabled(&self, viewer: &dyn Viewer) -> bool {
        self.disabled_reason(viewer).is_none()
    }

    /// Why the command cannot run now, for greyed-out menu entries. It calls
    /// the command what its menu does, never by its id.
    pub fn disabled_reason(&self, viewer: &dyn Viewer) -> Option<String> {
        let name = self.label.trim_end_matches('…');
        if self.needs_slide && !viewer.has_slide() {
            return Some(format!("{name} needs an open slide"));
        }
        if self.needs_project && viewer.project().is_none() {
            return Some(format!("{name} needs an open project"));
        }
        if self.needs_work_mode && !viewer.in_work_mode() {
            return Some(format!(
                "{name} works in review mode; enter it from My work"
            ));
        }
        if let (Some(action), Some(access)) = (self.requires, viewer.project_access()) {
            return access.check(action).err();
        }
        viewer.why_not(self.id)
    }

    /// Run the command if it is enabled. Returns whether it ran.
    pub fn run(&self, viewer: &mut dyn Viewer) -> bool {
        if !self.enabled(viewer) {
            return false;
        }
        if let Err(e) = self.call(viewer, &Value::Object(Default::default())) {
            viewer.notify_error(e);
        }
        true
    }

    /// Run with arguments and return the result. Plain commands ignore
    /// `args` and return `null`.
    pub fn call(&self, viewer: &mut dyn Viewer, args: &Value) -> CommandResult {
        if let Some(why) = self.disabled_reason(viewer) {
            return Err(why);
        }
        // A mistyped or unknown argument is an error, not ignored.
        match &self.params {
            Some(schema) => patina_core::args::check(schema, args)?,
            None => patina_core::args::none(args)?,
        }
        match &self.action {
            Action::Plain(f) => {
                f(viewer);
                Ok(Value::Null)
            }
            Action::Args(f) => f(viewer, args),
        }
    }

    /// The command as JSON, for `commands` listings and MCP.
    pub fn describe_json(&self) -> Value {
        json!({
            "id": self.id,
            "label": self.label,
            "description": self.description,
            "menu": self.menu.title(),
            "needs_slide": self.needs_slide,
            "needs_project": self.needs_project,
            "requires": self.requires,
            "read_only": self.read_only,
            "params": self.params,
        })
    }
}

impl fmt::Debug for Command {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Command")
            .field("id", &self.id)
            .field("label", &self.label)
            .field("menu", &self.menu)
            .field("shortcuts", &self.shortcuts)
            .finish_non_exhaustive()
    }
}

/// Everything extensions have registered.
#[derive(Default)]
pub struct Registry {
    commands: Vec<Command>,
    aliases: Vec<(&'static str, &'static str)>,
    detectors: Vec<Arc<dyn Detector>>,
    extensions: Vec<&'static str>,
}

impl fmt::Debug for Registry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Registry")
            .field("commands", &self.commands)
            .field("aliases", &self.aliases)
            .field(
                "detectors",
                &self
                    .detectors
                    .iter()
                    .map(|d| d.id().to_owned())
                    .collect::<Vec<_>>(),
            )
            .field("extensions", &self.extensions)
            .finish()
    }
}

impl Registry {
    /// Register every extension in `extensions`, in order.
    pub fn with(extensions: &[&dyn Extension]) -> Self {
        let mut r = Self::default();
        for e in extensions {
            r.extensions.push(e.name());
            e.register(&mut r);
        }
        r
    }

    /// Add a command. A later command with the same id replaces the earlier
    /// one, so an extension can override a built-in.
    pub fn add(&mut self, command: Command) {
        if let Some(existing) = self.commands.iter_mut().find(|c| c.id == command.id) {
            *existing = command;
        } else {
            self.commands.push(command);
        }
    }

    /// Add a detector: analysis that reads tiles and writes detections.
    /// It becomes a choice of the `analysis.detect` command, its menu
    /// dialog and the MCP tool. A later detector with the same id replaces
    /// the earlier one.
    pub fn add_detector(&mut self, detector: Arc<dyn Detector>) {
        if let Some(d) = self.detectors.iter_mut().find(|d| d.id() == detector.id()) {
            *d = detector;
        } else {
            self.detectors.push(detector);
        }
    }

    pub fn detectors(&self) -> &[Arc<dyn Detector>] {
        &self.detectors
    }

    pub fn detector(&self, id: &str) -> Option<&Arc<dyn Detector>> {
        self.detectors.iter().find(|d| d.id() == id)
    }

    /// The command with this id, or with the id an old id was renamed to
    /// (see [`Registry::alias`]).
    pub fn get(&self, id: &str) -> Option<&Command> {
        let id = self.resolve(id);
        self.commands.iter().find(|c| c.id == id)
    }

    /// Keep an old command id working after a rename: [`Registry::get`],
    /// [`Registry::run`] and [`Registry::call`] with `old` reach the
    /// command `new`. Command lists, menus and the MCP tool list show only
    /// `new`. A command registered under `old` itself still wins.
    pub fn alias(&mut self, old: &'static str, new: &'static str) {
        if let Some(a) = self.aliases.iter_mut().find(|(o, _)| *o == old) {
            a.1 = new;
        } else {
            self.aliases.push((old, new));
        }
    }

    /// Old command ids and the ids they were renamed to.
    pub fn aliases(&self) -> &[(&'static str, &'static str)] {
        &self.aliases
    }

    /// The current id for `id`: itself, unless it is an old id that was
    /// renamed and no command is registered under it.
    pub fn resolve<'a>(&'a self, id: &'a str) -> &'a str {
        if self.commands.iter().any(|c| c.id == id) {
            return id;
        }
        self.aliases
            .iter()
            .find(|(old, _)| *old == id)
            .map_or(id, |(_, new)| new)
    }

    pub fn commands(&self) -> &[Command] {
        &self.commands
    }

    /// Visible commands in `menu`, in registration order.
    pub fn in_menu(&self, menu: Menu) -> impl Iterator<Item = &Command> {
        self.commands
            .iter()
            .filter(move |c| c.menu == menu && !c.hidden)
    }

    /// Names of the extensions registered with [`Registry::with`].
    pub fn extensions(&self) -> &[&'static str] {
        &self.extensions
    }

    /// Run the command with this id. Returns whether it ran.
    pub fn run(&self, id: &str, viewer: &mut dyn Viewer) -> bool {
        self.get(id).is_some_and(|c| c.run(viewer))
    }

    /// Run the command with this id and arguments.
    pub fn call(&self, id: &str, viewer: &mut dyn Viewer, args: &Value) -> CommandResult {
        self.get(id)
            .ok_or_else(|| format!("no command {id}"))?
            .call(viewer, args)
    }
}

/// A compile-time extension: one function that adds to the registry.
pub trait Extension {
    fn name(&self) -> &'static str;
    fn register(&self, registry: &mut Registry);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Mock {
        slide: bool,
        zoomed: f64,
    }

    impl Viewer for Mock {
        fn has_slide(&self) -> bool {
            self.slide
        }
        fn slide_info(&self) -> Option<&SlideInfo> {
            None
        }
        fn viewport(&self) -> Option<Viewport> {
            None
        }
        fn set_viewport(&mut self, _: Viewport) {}
        fn zoom_by(&mut self, f: f64) {
            self.zoomed = f;
        }
        fn zoom_to_fit(&mut self) {}
        fn zoom_to_native(&mut self) {}
        fn pan_by_fraction(&mut self, _: f64, _: f64) {}
        fn display_adjust(&self) -> DisplayAdjust {
            DisplayAdjust::IDENTITY
        }
        fn set_display_adjust(&mut self, _: DisplayAdjust) {}
        fn layer_visible(&self, _: Layer) -> bool {
            true
        }
        fn set_layer_visible(&mut self, _: Layer, _: bool) {}
        fn open_demo(&mut self) {}
        fn open_demo_multiplex(&mut self) {}
        fn request_open_file(&mut self) {}
        fn request_open_url(&mut self) {}
        fn notify(&mut self, _: String) {}
        fn notify_error(&mut self, _: String) {}
        fn channel_displays(&self) -> Vec<ChannelDisplay> {
            Vec::new()
        }
        fn set_channel_displays(&mut self, _: Vec<ChannelDisplay>) -> Result<(), String> {
            Err("no channels".into())
        }
        fn channel_stats(&self) -> Option<Vec<ChannelStats>> {
            None
        }
        fn apply_range_preset(&mut self, _: RangePreset, _: Option<usize>) -> Result<(), String> {
            Err("no channels".into())
        }
        fn pixel_values(&self, _: f64, _: f64) -> Result<Vec<f32>, String> {
            Err("no slide".into())
        }
    }

    #[test]
    fn disabled_commands_do_not_run_and_later_ids_override() {
        let mut r = Registry::default();
        r.add(Command::new("z", "Zoom", Menu::View, |v| v.zoom_by(2.0)).needs_slide());
        let mut m = Mock::default();
        assert!(!r.run("z", &mut m));
        m.slide = true;
        assert!(r.run("z", &mut m));
        assert_eq!(m.zoomed, 2.0);

        r.add(Command::new("z", "Zoom more", Menu::View, |v| {
            v.zoom_by(3.0)
        }));
        assert_eq!(r.commands().len(), 1);
        r.run("z", &mut m);
        assert_eq!(m.zoomed, 3.0);
    }

    #[test]
    fn commands_take_arguments_and_return_results() {
        let mut r = Registry::default();
        r.add(Command::with_args(
            "z.by",
            "Zoom by",
            Menu::View,
            json!({"type": "object", "properties": {"factor": {"type": "number"}}}),
            |v, args| {
                let f = args["factor"].as_f64().ok_or("factor is required")?;
                v.zoom_by(f);
                Ok(json!({ "zoomed": f }))
            },
        ));
        let mut m = Mock::default();
        assert_eq!(
            r.call("z.by", &mut m, &json!({"factor": 4.0})).unwrap(),
            json!({"zoomed": 4.0})
        );
        assert_eq!(m.zoomed, 4.0);
        assert!(r.call("z.by", &mut m, &json!({})).is_err());
        assert!(r.call("nope", &mut m, &json!({})).is_err());
        assert!(r.get("z.by").unwrap().describe_json()["params"].is_object());
    }

    #[test]
    fn old_ids_reach_renamed_commands() {
        let mut r = Registry::default();
        r.add(Command::new("v.zoom-in", "Zoom", Menu::View, |v| {
            v.zoom_by(2.0)
        }));
        r.alias("v.in", "v.zoom-in");
        let mut m = Mock::default();
        assert!(r.run("v.in", &mut m));
        assert_eq!(m.zoomed, 2.0);
        assert_eq!(r.get("v.in").unwrap().id, "v.zoom-in");
        assert_eq!(r.resolve("v.in"), "v.zoom-in");
        assert_eq!(r.commands().len(), 1);

        // A command registered under the old id itself wins.
        r.add(Command::new("v.in", "Other", Menu::View, |v| {
            v.zoom_by(5.0)
        }));
        assert_eq!(r.resolve("v.in"), "v.in");
        r.run("v.in", &mut m);
        assert_eq!(m.zoomed, 5.0);
    }
}
