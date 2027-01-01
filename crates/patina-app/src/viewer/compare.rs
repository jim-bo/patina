//! Phase 7, Compare: several panes side by side, links between them,
//! registrations between slides, registered overlays and the
//! registered-image lens.
//!
//! The main slide is pane 0, so every existing command keeps acting on it
//! (annotations, channels, analysis). Panes 1 and up show other slides of
//! the project. A link group moves the panes together: by the same screen
//! movement, by physical position, with a hand-set offset, or through a
//! registration. Registrations live in the project (`registration` table)
//! and come from landmarks, from automatic alignment (`patina-register`,
//! after VALIS) or from a file.
//!
//! This is a child module of `viewer` so it can reuse `OpenSlide` and the
//! viewer state without widening their visibility.

use std::collections::HashMap;
use std::sync::Weak;

use patina_api::{Compare, json};
use patina_core::Transform;
#[cfg(not(target_arch = "wasm32"))]
use patina_core::project::CheckResult;
use patina_core::project::{CheckPoints, RegistrationRecord, RegistrationStatus};
use patina_core::transform::PointPair;

use super::*;
use crate::render::{MeshClip, MeshTile};

/// How panes in the link group follow the driving pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum LinkMode {
    #[default]
    Off,
    /// The same screen movement in every pane (QuPath's synchronise).
    Screen,
    /// The same position and scale in microns.
    Physical,
    /// Physical, plus each pane's hand-set offset (unlock, nudge, relock).
    Offset,
    /// Through the project's registrations, falling back to physical where
    /// two slides have none.
    Registered,
}

impl LinkMode {
    fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "off" | "none" => Self::Off,
            "screen" | "screen_relative" => Self::Screen,
            "physical" => Self::Physical,
            "offset" => Self::Offset,
            "registered" => Self::Registered,
            _ => return None,
        })
    }

    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Screen => "screen",
            Self::Physical => "physical",
            Self::Offset => "offset",
            Self::Registered => "registered",
        }
    }
}

/// What the lens shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LensMode {
    /// The registered overlay slide, inside the circle.
    Registered,
    /// Right half of the circle the registered slide, left half the pane's
    /// own (Scope2Screen's split-screen lens).
    Split,
    /// The pane's own slide, magnified.
    Magnifier,
}

impl LensMode {
    fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "registered" => Self::Registered,
            "split" => Self::Split,
            "magnifier" | "magnify" => Self::Magnifier,
            _ => return None,
        })
    }

    fn name(self) -> &'static str {
        match self {
            Self::Registered => "registered",
            Self::Split => "split",
            Self::Magnifier => "magnifier",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(super) struct Lens {
    pub mode: LensMode,
    /// Radius in screen points.
    pub radius: f32,
    /// For the magnifier.
    pub magnification: f64,
    /// Pinned in this pane, at this level-0 position of its slide; follows
    /// the pointer from pane to pane when `None`.
    pub pinned: Option<(usize, Vec2)>,
}

/// A slide on the canvas with a display of its own: one in a pane (0 is
/// the main slide), or the one laid over pane 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum OnCanvas {
    Pane(usize),
    Overlay,
}

/// Another slide in a pane.
pub(super) struct Pane {
    pub slide_id: String,
    pub slide: OpenSlide,
    pub renderer: TileRenderer,
    /// Hand-set offset in microns (offset mode, and a nudge on top of a
    /// registration).
    pub offset_um: [f64; 2],
    /// Brightness, contrast and gamma, this pane's own.
    pub adjust: DisplayAdjust,
    /// The project the slide is from, and its display settings there as
    /// last loaded or saved.
    pub project: String,
    pub saved: Option<patina_core::DisplaySettings>,
    /// When a display change started waiting to be saved.
    pub dirty_since: Option<f64>,
    /// What the pane's channel list is narrowed to.
    pub filter: String,
    /// Its display section in the card is unfolded.
    pub unfolded: bool,
}

impl Pane {
    fn display_settings(&self) -> patina_core::DisplaySettings {
        patina_core::DisplaySettings {
            adjust: self.adjust,
            channels: self.slide.displays.clone(),
            views: self.slide.views.clone(),
        }
    }

    /// How it is shown, where that was changed since it was saved.
    pub(super) fn display_to_save(&self) -> Option<patina_core::DisplaySettings> {
        let d = self.display_settings();
        let saved = self.saved.as_ref();
        let adjusted = saved.map_or(DisplayAdjust::IDENTITY, |s| s.adjust);
        let views = saved.map(|s| &s.views[..]).unwrap_or_default();
        let edited = self.slide.displays_edited || d.adjust != adjusted || d.views != views;
        (Some(&d) != saved && edited).then_some(d)
    }
}

/// Another slide drawn over pane 0 through a registration.
pub(super) struct Overlay {
    pub slide_id: String,
    pub slide: OpenSlide,
    pub renderer: TileRenderer,
    /// Maps the overlay slide's pixels onto pane 0's slide.
    map: SlideMap,
    pub registration: Option<String>,
    pub opacity: f32,
    pub visible: bool,
    /// Its own display, while no pane shows the same slide; else that
    /// pane's.
    pub adjust: DisplayAdjust,
    pub filter: String,
    pub unfolded: bool,
}

/// A registration running in the background.
#[cfg(not(target_arch = "wasm32"))]
pub(super) struct RegJob {
    /// The project it was started in, where its result goes.
    pub store: Arc<dyn patina_core::project::ProjectStore>,
    pub project: String,
    pub fixed: String,
    pub moving: String,
    pub method: patina_register::Method,
    pub job: Job<Result<patina_register::Registration, String>>,
    pub progress: Arc<patina_core::Progress>,
    pub started: f64,
}

#[cfg(not(target_arch = "wasm32"))]
impl RegJob {
    /// The work under way, in the words of the button that starts it.
    pub fn doing(&self) -> &'static str {
        if self.method == patina_register::Method::NonRigid {
            "Running deformable registration…"
        } else {
            "Registering…"
        }
    }
}

/// Compare as the person left it for another task, to come back to.
struct Left {
    /// The main slide: with another one open there is nothing to come back to.
    main: Weak<dyn TileSource>,
    beside: Beside,
}

/// Which slides are beside the main one, and where.
#[derive(Clone)]
struct Beside {
    rows: usize,
    cols: usize,
    link: LinkMode,
    active: usize,
    offset0_um: [f64; 2],
    /// Panes 1..
    panes: Vec<Option<LeftPane>>,
}

/// What is on the canvas at a stop of the history (#1026).
#[derive(Clone)]
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub(crate) struct Canvas {
    /// The main slide's view, unless it is still the opening fit.
    view: Option<Viewport>,
    beside: Option<Beside>,
}

/// The slide a pane had, its view and its offset.
#[derive(Clone)]
struct LeftPane {
    slide: String,
    view: Option<Viewport>,
    offset_um: [f64; 2],
}

#[derive(Default)]
pub(super) struct CompareState {
    pub rows: usize,
    pub cols: usize,
    /// Panes 1.. (pane 0 is the main slide). `None` is an empty pane.
    pub panes: Vec<Option<Pane>>,
    pub link: LinkMode,
    pub shared_cursor: bool,
    /// Pane 0's offset, for offset mode.
    pub offset0_um: [f64; 2],
    /// The pane last pressed: display keys and menu commands act on it.
    pub active: usize,
    /// The slide a display command or the card's controls are changing
    /// right now; pane 0 when `None`.
    pub target: Option<OnCanvas>,
    /// The pane that drove the last link update.
    pub driver: usize,
    /// Viewports the last frame ended with, for screen-relative links.
    last: HashMap<usize, Viewport>,
    pub overlay: Option<Overlay>,
    pub lens: Option<Lens>,
    /// The project's registrations, as last read.
    pub registrations: Vec<RegistrationRecord>,
    /// Registrations made elsewhere, with the project each is for: used like
    /// the project's own, and never saved.
    given: Vec<(String, RegistrationRecord)>,
    /// Points placed to check alignments, one set for each two slides.
    pub check_points: Vec<CheckPoints>,
    #[cfg(not(target_arch = "wasm32"))]
    pub job: Option<RegJob>,
    pub last_run: Value,
    /// Landmark mode: clicks add pairs; the pending fixed point waits for
    /// its moving partner.
    pub landmarks: bool,
    /// In landmark mode, the pairs clicked are check points: they measure
    /// alignments and are never fitted to.
    pub checks: bool,
    pub pending_fixed: Option<Vec2>,
    /// The cursor in pane 0's slide space, mapped to the panes.
    hover: Option<(usize, Vec2)>,
    /// Screen rect of each pane last frame.
    pub rects: Vec<ERect>,
    /// Panels folded away to make room for more than one pane, opened
    /// again when the layout goes back to one.
    pub folded: Vec<Layer>,
    left: Option<Left>,
}

impl CompareState {
    /// Where pane `k` is, in words.
    fn place(&self, k: usize) -> String {
        match ((self.rows, self.cols), k) {
            ((1, 2), 0) => "Left".to_owned(),
            ((1, 2), _) => "Right".to_owned(),
            ((2, 1), 0) => "Top".to_owned(),
            ((2, 1), _) => "Bottom".to_owned(),
            (_, 0) => "Main slide".to_owned(),
            _ => format!("Slide {}", k + 1),
        }
    }

    pub fn pane_count(&self) -> usize {
        (self.rows * self.cols).max(1)
    }

    /// Whether the card shows the controls of a slide other than the main
    /// one, whose section is a panel of its own.
    pub fn unfolded(&mut self, w: OnCanvas) -> Option<&mut bool> {
        match w {
            OnCanvas::Pane(0) => None,
            OnCanvas::Pane(k) => Some(&mut self.panes.get_mut(k - 1)?.as_mut()?.unfolded),
            OnCanvas::Overlay => Some(&mut self.overlay.as_mut()?.unfolded),
        }
    }

    pub fn active(&self) -> bool {
        self.pane_count() > 1 || self.overlay.is_some() || self.lens.is_some()
    }

    /// Pane rectangles in a `rows` x `cols` grid, row by row.
    pub fn layout(&self, full: ERect) -> Vec<ERect> {
        let (rows, cols) = (self.rows.max(1), self.cols.max(1));
        let gap = if rows * cols > 1 { 2.0 } else { 0.0 };
        let w = (full.width() - gap * (cols - 1) as f32) / cols as f32;
        let h = (full.height() - gap * (rows - 1) as f32) / rows as f32;
        let mut out = Vec::with_capacity(rows * cols);
        for r in 0..rows {
            for c in 0..cols {
                let min = full.min + EVec2::new(c as f32 * (w + gap), r as f32 * (h + gap));
                out.push(ERect::from_min_size(min, EVec2::new(w, h)));
            }
        }
        out
    }

    pub fn busy(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        if self.job.is_some() {
            return true;
        }
        let pane_busy = self
            .panes
            .iter()
            .flatten()
            .any(|p| p.slide.loader.busy() || p.slide.stats_job.is_some());
        let ov_busy = self
            .overlay
            .as_ref()
            .is_some_and(|o| o.slide.loader.busy() || o.slide.stats_job.is_some());
        pane_busy || ov_busy
    }

    pub(super) fn registration(&self, id: &str) -> Option<&RegistrationRecord> {
        self.registrations.iter().find(|r| r.id == id)
    }

    /// The registration to use between two slides, as a map from `from`'s
    /// pixels to `to`'s: direct, inverted, or through a shared fixed slide,
    /// the newest of each. One that failed is used only when there is no
    /// other.
    fn path(&self, from: &str, to: &str) -> Option<RegPath> {
        if from == to {
            return Some(RegPath::Same);
        }
        let failed = |r: &RegistrationRecord| r.status() == RegistrationStatus::Failed;
        let best = |f: &dyn Fn(&RegistrationRecord) -> bool| {
            self.registrations
                .iter()
                .filter(|r| f(r))
                .max_by(|a, b| preference(a).cmp(&preference(b)))
                .cloned()
        };
        let mut found = Vec::new();
        if let Some(r) = best(&|r| r.moving == from && r.fixed == to) {
            found.push(RegPath::Forward(Box::new(r)));
        }
        if let Some(r) = best(&|r| r.moving == to && r.fixed == from) {
            found.push(RegPath::Inverse(Box::new(r)));
        }
        for a in self.registrations.iter().filter(|r| r.moving == from) {
            if let Some(b) = best(&|r| r.moving == to && r.fixed == a.fixed) {
                found.push(RegPath::Via(Box::new(a.clone()), Box::new(b)));
            }
        }
        let good = found.iter().position(|p| !p.records().any(failed));
        (!found.is_empty()).then(|| found.swap_remove(good.unwrap_or(0)))
    }
}

/// Which of several alignments of two slides is used: the greatest. The
/// newest, but one that failed only when there is no other.
pub(super) fn preference(r: &RegistrationRecord) -> (bool, &str) {
    (r.status() != RegistrationStatus::Failed, &r.updated_at)
}

/// A chain of registrations from one slide to another.
#[derive(Clone)]
enum RegPath {
    Same,
    Forward(Box<RegistrationRecord>),
    Inverse(Box<RegistrationRecord>),
    /// `from` → shared fixed slide (first), then back out to `to` (second).
    Via(Box<RegistrationRecord>, Box<RegistrationRecord>),
}

impl RegPath {
    fn map(&self, p: Vec2) -> Option<Vec2> {
        match self {
            Self::Same => Some(p),
            Self::Forward(r) => Some(r.transform.forward(p)),
            Self::Inverse(r) => r.transform.inverse(p),
            Self::Via(a, b) => b.transform.inverse(a.transform.forward(p)),
        }
    }

    fn ids(&self) -> Vec<String> {
        match self {
            Self::Same => Vec::new(),
            Self::Forward(r) | Self::Inverse(r) => vec![r.id.clone()],
            Self::Via(a, b) => vec![a.id.clone(), b.id.clone()],
        }
    }

    fn records(&self) -> impl Iterator<Item = &RegistrationRecord> {
        let (a, b) = match self {
            Self::Same => (None, None),
            Self::Forward(r) | Self::Inverse(r) => (Some(r), None),
            Self::Via(a, b) => (Some(a), Some(b)),
        };
        a.into_iter().chain(b).map(Box::as_ref)
    }

    /// The least trusted of its registrations' statuses.
    fn status(&self) -> RegistrationStatus {
        let all: Vec<_> = self.records().map(RegistrationRecord::status).collect();
        [RegistrationStatus::Failed, RegistrationStatus::NotVerified]
            .into_iter()
            .find(|s| all.contains(s))
            .unwrap_or(RegistrationStatus::Verified)
    }

    /// The median error, when every registration on the way was checked.
    fn error_um(&self) -> Option<f64> {
        match self {
            Self::Same => Some(0.0),
            Self::Forward(r) | Self::Inverse(r) => Some(r.verified_error_um()?.0),
            Self::Via(a, b) => Some(a.verified_error_um()?.0.max(b.verified_error_um()?.0) * 1.4),
        }
    }

    /// That the slide is registered and how far to trust it, or that
    /// registering it failed: never both (#1027).
    fn says(&self) -> String {
        let trust = self.trust();
        if self.status() != RegistrationStatus::Failed {
            return format!("Registered, {trust}");
        }
        let mut c = trust.chars();
        let first = c.next().map(|f| f.to_uppercase().to_string());
        first.unwrap_or_default() + c.as_str()
    }

    /// How far to trust it, in words.
    fn trust(&self) -> String {
        match self {
            Self::Same => "the same slide".into(),
            Self::Forward(r) | Self::Inverse(r) => r.trust(),
            Self::Via(a, b) => match (self.error_um(), self.status()) {
                (Some(e), _) => format!("±{e:.1} µm, through a third slide"),
                (None, RegistrationStatus::Failed) => {
                    "registration failed on the way through a third slide".into()
                }
                // The first that is not verified says why.
                _ if a.status() == RegistrationStatus::NotVerified => a.trust(),
                _ => b.trust(),
            },
        }
    }

    /// [`Self::map`] the other way: `to`'s pixels back to `from`'s.
    fn unmap(&self, q: Vec2) -> Option<Vec2> {
        match self {
            Self::Same => Some(q),
            Self::Forward(r) => r.transform.inverse(q),
            Self::Inverse(r) => Some(r.transform.forward(q)),
            Self::Via(a, b) => a.transform.inverse(b.transform.forward(q)),
        }
    }

    /// The path from `to` to `from`.
    fn reversed(self) -> Self {
        match self {
            Self::Same => Self::Same,
            Self::Forward(r) => Self::Inverse(r),
            Self::Inverse(r) => Self::Forward(r),
            Self::Via(a, b) => Self::Via(b, a),
        }
    }

    fn records_mut(&mut self) -> Vec<&mut RegistrationRecord> {
        match self {
            Self::Same => Vec::new(),
            Self::Forward(r) | Self::Inverse(r) => vec![r],
            Self::Via(a, b) => vec![a, b],
        }
    }

    fn is_non_rigid(&self) -> bool {
        match self {
            Self::Same => false,
            Self::Forward(r) | Self::Inverse(r) => r.transform.is_non_rigid(),
            Self::Via(a, b) => a.transform.is_non_rigid() || b.transform.is_non_rigid(),
        }
    }
}

/// How a pane's slide is turned on screen, so that its tissue lies as on
/// the main slide: a rotation about the pane's middle, mirrored first when
/// one of the two was scanned face down.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Turn([[f64; 2]; 2]);

impl Turn {
    /// The turn in `map` around `c`, measured over `reach` pixels; none when
    /// the slides already lie the same way.
    fn of(map: impl Fn(Vec2) -> Option<Vec2>, c: Vec2, reach: f64) -> Option<Self> {
        let across = |dx: f64, dy: f64| {
            let a = map(Vec2::new(c.x - dx, c.y - dy))?;
            let b = map(Vec2::new(c.x + dx, c.y + dy))?;
            Some([b.x - a.x, b.y - a.y])
        };
        let (x, y) = (across(reach, 0.0)?, across(0.0, reach)?);
        let mirrored = x[0] * y[1] - x[1] * y[0] < 0.0;
        // The nearest pure turn, so stretch and shear change nothing.
        let s = if mirrored { -1.0 } else { 1.0 };
        let (sin, cos) = (x[1] - s * y[0]).atan2(x[0] + s * y[1]).sin_cos();
        let still = !mirrored && sin.abs() < 1e-6 && cos > 0.0;
        (!still && sin.is_finite()).then_some(Self([[cos, -s * sin], [sin, s * cos]]))
    }

    /// A direction or a slide position, turned.
    fn apply(&self, p: Vec2) -> Vec2 {
        let [a, b] = self.0;
        Vec2::new(a[0] * p.x + a[1] * p.y, b[0] * p.x + b[1] * p.y)
    }

    fn degrees(self) -> f64 {
        let d = self.0[1][0].atan2(self.0[0][0]).to_degrees();
        (d * 10.0).round() / 10.0
    }

    fn undo(&self, p: Vec2) -> Vec2 {
        let [a, b] = self.0;
        Vec2::new(a[0] * p.x + b[0] * p.y, a[1] * p.x + b[1] * p.y)
    }

    /// The view in which the slide's pixels, turned, land where the turned
    /// pane shows them.
    fn view(&self, vp: &Viewport) -> Viewport {
        Viewport {
            center: self.apply(vp.center),
            zoom: vp.zoom,
        }
    }
}

/// A position in a pane, as [`Viewport`] lays it out, on the turned pane.
fn turned(turn: Option<Turn>, p: Vec2, screen: Rect) -> Vec2 {
    let c = screen.center();
    turn.map_or(p, |t| {
        let d = t.apply(Vec2::new(p.x - c.x, p.y - c.y));
        Vec2::new(c.x + d.x, c.y + d.y)
    })
}

/// The reverse: where a pointer over a turned pane is for its [`Viewport`].
fn unturned(turn: Option<Turn>, p: Vec2, screen: Rect) -> Vec2 {
    let c = screen.center();
    turn.map_or(p, |t| {
        let d = t.undo(Vec2::new(p.x - c.x, p.y - c.y));
        Vec2::new(c.x + d.x, c.y + d.y)
    })
}

/// How one slide's level-0 pixels land on another's, for drawing the one
/// over the other. Exact both ways, also through a warp.
#[derive(Clone)]
enum SlideMap {
    /// No registration: the same position in microns.
    Physical(f64),
    Path(RegPath),
    /// The first, then the turn of the pane it is drawn in.
    Turned(Box<SlideMap>, Turn),
}

impl SlideMap {
    fn forward(&self, p: Vec2) -> Option<Vec2> {
        match self {
            Self::Physical(k) => Some(Vec2::new(p.x * k, p.y * k)),
            Self::Path(r) => r.map(p),
            Self::Turned(m, t) => m.forward(p).map(|q| t.apply(q)),
        }
    }

    fn turned(self, turn: Option<Turn>) -> Self {
        match turn {
            Some(t) => Self::Turned(Box::new(self), t),
            None => self,
        }
    }

    fn inverse(&self, q: Vec2) -> Option<Vec2> {
        match self {
            Self::Physical(k) => Some(Vec2::new(q.x / k, q.y / k)),
            Self::Path(r) => r.unmap(q),
            Self::Turned(m, t) => m.inverse(t.undo(q)),
        }
    }

    fn reversed(self) -> Self {
        match self {
            Self::Physical(k) => Self::Physical(1.0 / k),
            Self::Path(r) => Self::Path(r.reversed()),
            // Only a drawn map is turned, and those are not reversed.
            Self::Turned(m, _) => m.reversed(),
        }
    }

    fn is_non_rigid(&self) -> bool {
        match self {
            Self::Physical(_) => false,
            Self::Path(r) => r.is_non_rigid(),
            Self::Turned(m, _) => m.is_non_rigid(),
        }
    }

    fn kind(&self) -> &'static str {
        match self {
            Self::Physical(_) => "affine",
            Self::Turned(m, _) => m.kind(),
            Self::Path(RegPath::Same) => "identity",
            Self::Path(RegPath::Forward(r) | RegPath::Inverse(r)) => r.transform.kind(),
            Self::Path(RegPath::Via(..)) if self.is_non_rigid() => "chain",
            Self::Path(RegPath::Via(..)) => "affine",
        }
    }

    /// How far to trust it, in words.
    fn trust(&self) -> String {
        match self {
            Self::Physical(_) => "not registered, same position on the glass".into(),
            Self::Path(p) => p.trust(),
            Self::Turned(m, _) => m.trust(),
        }
    }

    fn failed(&self) -> bool {
        matches!(self, Self::Path(p) if p.status() == RegistrationStatus::Failed)
    }

    /// The scale of the map around `p`.
    fn scale_at(&self, p: Vec2) -> f64 {
        const H: f64 = 4.0;
        let at = |dx: f64, dy: f64| self.forward(Vec2::new(p.x + dx, p.y + dy));
        let (Some(x0), Some(x1), Some(y0), Some(y1)) =
            (at(-H, 0.0), at(H, 0.0), at(0.0, -H), at(0.0, H))
        else {
            return 1.0;
        };
        let (ax, ay) = (x1.x - x0.x, x1.y - x0.y);
        let (bx, by) = (y1.x - y0.x, y1.y - y0.y);
        ((ax * by - ay * bx).abs().sqrt() / (2.0 * H)).max(1e-6)
    }
}

/// Microns per pixel, or 1 when the slide has none.
fn mpp(info: &SlideInfo) -> f64 {
    info.microns_per_pixel.filter(|m| *m > 0.0).unwrap_or(1.0)
}

/// Tiles from the coarsest level down to the one `vp` needs, in drawing
/// order, and the keys still to load. `virtual_screen` is the screen rect
/// the viewport is laid out in.
struct Plan {
    draw: Vec<(TileKey, Rect)>,
    wanted: Vec<TileKey>,
    loaded: bool,
}

fn plan_tiles(
    s: &OpenSlide,
    renderer: &mut TileRenderer,
    vp: &Viewport,
    screen: Rect,
    ppp: f64,
    frame: u64,
) -> Plan {
    let info = s.info();
    let target = vp.level(info, ppp);
    let coarsest = info.coarsest_level();
    let mut draw = Vec::new();
    let mut missing_target = Vec::new();
    let mut missing_coarse = Vec::new();
    let mut shown = 0;
    for level in (target..=coarsest).rev() {
        for t in vp.visible_tiles(info, level, screen) {
            shown += 1;
            if renderer.touch(&t.key, frame) {
                draw.push((t.key, t.screen_rect));
                if renderer.is_current(&t.key, s.generation) {
                    continue;
                }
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
    let loaded = missing_coarse.is_empty() && missing_target.is_empty();
    let mut wanted = missing_coarse;
    wanted.extend(missing_target);
    let ahead = vp.prefetch_tiles(info, target, screen, PREFETCH_MARGIN);
    wanted.extend(
        renderer
            .prefetch(ahead, shown, MAX_TEXTURES, frame)
            .into_iter()
            .filter(|k| !renderer.is_current(k, s.generation) && !s.failed.waiting(k)),
    );
    Plan {
        draw,
        wanted,
        loaded,
    }
}

/// Upload finished tiles and let the slide's background jobs progress.
fn pump(s: &mut OpenSlide, renderer: &mut TileRenderer, ctx: &egui::Context, frame: u64) {
    s.poll_jobs(ctx);
    renderer.set_displays(s.generation, &s.displays);
    s.take_tiles(renderer, ctx, frame);
}

/// Request tiles, waiting for statistics on multichannel slides as the
/// main pane does. `more` adds to what the slide's pane asked for this
/// frame instead of replacing it.
fn want(s: &OpenSlide, renderer: &TileRenderer, wanted: Vec<TileKey>, more: bool) {
    // A tile whose planes lack a newly shown channel reads only that.
    let wanted = if s.stats_job.is_some() {
        Vec::new()
    } else {
        wanted
            .into_iter()
            .map(|k| (k, renderer.missing_channels(&k)))
            .collect()
    };
    if more {
        s.loader.also_want(wanted);
    } else {
        s.loader.set_wanted_partial(wanted);
    }
}

/// A tile as an N x N grid of triangles mapped through `to_screen`.
fn tile_mesh(
    info: &SlideInfo,
    key: TileKey,
    n: usize,
    to_screen: &dyn Fn(Vec2) -> Option<Pos2>,
) -> Option<MeshTile> {
    let (x, y, w, h) = info.tile_bounds(key)?;
    let ds = info.levels[key.level as usize].downsample;
    let (x0, y0) = (x as f64 * ds, y as f64 * ds);
    let (sw, sh) = (f64::from(w) * ds, f64::from(h) * ds);
    let mut grid = Vec::with_capacity((n + 1) * (n + 1));
    for j in 0..=n {
        for i in 0..=n {
            let (u, v) = (i as f64 / n as f64, j as f64 / n as f64);
            let p = to_screen(Vec2::new(x0 + u * sw, y0 + v * sh))?;
            grid.push(([p.x, p.y], [u as f32, v as f32]));
        }
    }
    let at = |i: usize, j: usize| grid[j * (n + 1) + i];
    let mut verts = Vec::with_capacity(n * n * 6);
    for j in 0..n {
        for i in 0..n {
            let (a, b, c, d) = (at(i, j), at(i + 1, j), at(i, j + 1), at(i + 1, j + 1));
            verts.extend([a, c, b, b, c, d]);
        }
    }
    Some(MeshTile { key, verts })
}

/// Draw a slide over a pane that shows another with viewport `vp` on
/// `screen`, through `map` (from the slide's pixels to the pane's), clipped
/// by `clip`. Returns the tiles it wants and whether it has them all.
#[allow(clippy::too_many_arguments)]
fn paint_mapped(
    slide: &OpenSlide,
    renderer: &mut TileRenderer,
    map: &SlideMap,
    painter: &egui::Painter,
    screen_e: ERect,
    vp: &Viewport,
    ppp: f64,
    frame: u64,
    adjust: DisplayAdjust,
    opacity: f32,
    clip: MeshClip,
) -> (Vec<TileKey>, bool) {
    let screen = to_rect(screen_e);
    // The part of the slide under the pane, through the inverse.
    let vis = vp.visible_slide_rect(screen);
    let mut corners = Vec::new();
    for i in 0..=4 {
        for j in 0..=4 {
            let q = Vec2::new(
                vis.min.x + (vis.max.x - vis.min.x) * f64::from(i) / 4.0,
                vis.min.y + (vis.max.y - vis.min.y) * f64::from(j) / 4.0,
            );
            if let Some(p) = map.inverse(q) {
                corners.push(p);
            }
        }
    }
    if corners.is_empty() {
        return (Vec::new(), true);
    }
    let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for p in &corners {
        x0 = x0.min(p.x);
        y0 = y0.min(p.y);
        x1 = x1.max(p.x);
        y1 = y1.max(p.y);
    }
    // The slide's own zoom at the centre, from the map's scale.
    let zoom = vp.zoom * map.scale_at(map.inverse(vp.center).unwrap_or(vp.center));
    let vvp = Viewport {
        center: Vec2::new((x0 + x1) / 2.0, (y0 + y1) / 2.0),
        zoom,
    };
    let vscreen = Rect::from_min_size(
        Vec2::new(0.0, 0.0),
        ((x1 - x0) * zoom).max(1.0),
        ((y1 - y0) * zoom).max(1.0),
    );
    let plan = plan_tiles(slide, renderer, &vvp, vscreen, ppp, frame);
    let n = if map.is_non_rigid() { 8 } else { 1 };
    let info = slide.info();
    let to_screen = |p: Vec2| -> Option<Pos2> {
        let q = vp.slide_to_screen(map.forward(p)?, screen);
        Some(Pos2::new(q.x as f32, q.y as f32))
    };
    // Translucent layers add up, so once the sharpest level is loaded draw
    // only it; coarser levels fill in while it loads.
    let finest = plan.draw.iter().map(|(k, _)| k.level).min();
    let meshes: Vec<MeshTile> = plan
        .draw
        .iter()
        .filter(|(k, _)| !plan.loaded || Some(k.level) == finest)
        .filter_map(|(k, _)| tile_mesh(info, *k, n, &to_screen))
        .collect();
    painter.add(renderer.paint_mesh_callback(screen_e, &meshes, adjust, opacity, clip, ppp as f32));
    renderer.evict(MAX_TEXTURES, |k| k.level == info.coarsest_level());
    (plan.wanted, plan.loaded)
}

impl State {
    /// The slide shown at `w`.
    pub(super) fn on_canvas(&self, w: OnCanvas) -> Option<&OpenSlide> {
        match w {
            OnCanvas::Pane(0) => self.slide.as_ref(),
            OnCanvas::Pane(k) => self.compare.panes.get(k - 1)?.as_ref().map(|p| &p.slide),
            OnCanvas::Overlay => self.compare.overlay.as_ref().map(|o| &o.slide),
        }
    }

    /// What to call the slide shown at `w`: its name in the project, else the
    /// image's own, which for a slide in a bucket can be a code.
    pub(super) fn name_on_canvas(&self, w: OnCanvas) -> Option<String> {
        let own = &self.on_canvas(w)?.info().name;
        let id = match w {
            OnCanvas::Pane(k) => self.pane_slide_id(k),
            OnCanvas::Overlay => self.compare.overlay.as_ref().map(|o| o.slide_id.clone()),
        };
        let listed = self
            .project
            .as_ref()
            .zip(id)
            .and_then(|(p, id)| p.slide(&id));
        // Open by itself, behind the project that Home and Projects show.
        let behind = self.aside.as_ref().filter(|_| w == OnCanvas::Pane(0));
        let listed = listed.or_else(|| behind.and_then(|p| p.slide(&p.open.as_ref()?.slide)));
        Some(listed.map_or(own, |s| &s.name).clone())
    }

    /// The slide shown at `w`, what draws it, and its brightness, contrast
    /// and gamma.
    fn shown_parts(
        &mut self,
        w: OnCanvas,
    ) -> Option<(&mut OpenSlide, &mut TileRenderer, &mut DisplayAdjust)> {
        match w {
            OnCanvas::Pane(0) => Some((
                self.slide.as_mut()?,
                self.renderer.as_mut()?,
                &mut self.adjust,
            )),
            OnCanvas::Pane(k) => {
                let p = self.compare.panes.get_mut(k - 1)?.as_mut()?;
                Some((&mut p.slide, &mut p.renderer, &mut p.adjust))
            }
            OnCanvas::Overlay => {
                let o = self.compare.overlay.as_mut()?;
                Some((&mut o.slide, &mut o.renderer, &mut o.adjust))
            }
        }
    }

    /// The slide display commands act on now: the main one, unless a
    /// command or the card named another.
    pub(super) fn target(&self) -> OnCanvas {
        self.compare.target.unwrap_or(OnCanvas::Pane(0))
    }

    pub(super) fn target_slide_mut(&mut self) -> Option<&mut OpenSlide> {
        match self.target() {
            // Without a renderer (tests, no GPU) the main slide still has
            // its settings.
            OnCanvas::Pane(0) => self.slide.as_mut(),
            w => self.shown_parts(w).map(|(s, ..)| s),
        }
    }

    pub(super) fn shown_adjust(&self, w: OnCanvas) -> DisplayAdjust {
        match w {
            OnCanvas::Pane(0) => Some(self.adjust),
            OnCanvas::Pane(k) => self
                .compare
                .panes
                .get(k - 1)
                .and_then(Option::as_ref)
                .map(|p| p.adjust),
            OnCanvas::Overlay => self.compare.overlay.as_ref().map(|o| o.adjust),
        }
        .unwrap_or(DisplayAdjust::IDENTITY)
    }

    pub(super) fn set_target_adjust(&mut self, a: DisplayAdjust) {
        match self.target() {
            OnCanvas::Pane(0) => self.adjust = a,
            w => {
                if let Some((.., adjust)) = self.shown_parts(w) {
                    *adjust = a;
                }
            }
        }
    }

    /// What the target's channel list is narrowed to.
    pub(super) fn target_filter(&mut self) -> &mut String {
        let c = &mut self.compare;
        let own = match c.target {
            Some(OnCanvas::Pane(k)) if k > 0 => c
                .panes
                .get_mut(k - 1)
                .and_then(Option::as_mut)
                .map(|p| &mut p.filter),
            Some(OnCanvas::Overlay) => c.overlay.as_mut().map(|o| &mut o.filter),
            _ => None,
        };
        own.unwrap_or(&mut self.channel_filter)
    }

    /// The pane display keys and menu commands act on: the one last
    /// pressed, while it holds a slide.
    pub(super) fn active_pane(&self) -> usize {
        let k = self.compare.active;
        if self.on_canvas(OnCanvas::Pane(k)).is_some() {
            k
        } else {
            0
        }
    }

    /// The active pane, for a page that draws its zoom and overview map.
    pub(super) fn active_pane_json(&self) -> Option<Value> {
        let k = self.active_pane();
        let sl = self.on_canvas(OnCanvas::Pane(k))?;
        let r = self.pane_screen(k);
        Some(json!({
            "pane": k,
            "slide": self.pane_slide_id(k),
            "name": self.name_on_canvas(OnCanvas::Pane(k)),
            "view": self.pane_viewport(k).map(|v| [v.center.x, v.center.y, v.zoom]),
            "size": [sl.info().width(), sl.info().height()],
            "mpp": sl.info().microns_per_pixel,
            "part": [r.min.x, r.min.y, r.max.x, r.max.y],
        }))
    }

    /// The pane holding the overlay's slide, whose display the overlay
    /// follows.
    fn overlay_pane(&self) -> Option<usize> {
        let id = &self.compare.overlay.as_ref()?.slide_id;
        self.compare
            .panes
            .iter()
            .position(|p| p.as_ref().is_some_and(|p| &p.slide_id == id))
            .map(|i| i + 1)
    }

    /// Which slide a display command changes: the one `args` names in
    /// `pane`, else the pane the person last pressed, or the main slide for
    /// agents and scripts.
    pub(super) fn display_target(&self, args: &Value, person: bool) -> Result<OnCanvas, String> {
        let w = match &args["pane"] {
            Value::Null => OnCanvas::Pane(if person { self.active_pane() } else { 0 }),
            Value::String(s) if s == "overlay" => match self.overlay_pane() {
                Some(k) => OnCanvas::Pane(k),
                None => OnCanvas::Overlay,
            },
            v => OnCanvas::Pane(
                v.as_u64()
                    .ok_or("pane must be a pane number, or \"overlay\"")? as usize,
            ),
        };
        if w != OnCanvas::Pane(0) && self.on_canvas(w).is_none() {
            return Err(match w {
                OnCanvas::Pane(k) => format!("no slide in pane {k}"),
                OnCanvas::Overlay => "no slide is laid over this one".into(),
            });
        }
        Ok(w)
    }

    /// The slides with display controls of their own, with a name for
    /// where each is.
    pub(super) fn shown_slides(&self) -> Vec<(OnCanvas, String)> {
        let c = &self.compare;
        let mut out: Vec<_> = (0..c.pane_count())
            .filter(|&k| self.on_canvas(OnCanvas::Pane(k)).is_some())
            .map(|k| (OnCanvas::Pane(k), c.place(k)))
            .collect();
        if c.overlay.is_some() && self.overlay_pane().is_none() {
            out.push((OnCanvas::Overlay, "On top".to_owned()));
        }
        out
    }

    /// Give the overlay the display of the pane showing the same slide.
    fn sync_overlay_display(&mut self) {
        let Some(k) = self.overlay_pane() else { return };
        let c = &mut self.compare;
        let (Some(ov), Some(Some(p))) = (&mut c.overlay, c.panes.get(k - 1)) else {
            return;
        };
        ov.adjust = p.adjust;
        if ov.slide.displays != p.slide.displays {
            // Not the overlay's own first Auto range over these.
            ov.slide.displays_edited = true;
            ov.slide.set_displays(p.slide.displays.clone());
        }
    }

    /// Names and views of the slides beside or over the main one, read
    /// again after they changed in the store: a pane keeping the old views
    /// would put them back at its next save.
    pub(super) fn refresh_pane_names(&mut self, changed: &[String]) {
        let Some(p) = &self.project else { return };
        let read = |id: &String| {
            let rec = block_on(p.store.get_slide(&p.id, id)).ok()?;
            let views = block_on(p.store.load_display(&p.id, id))
                .ok()?
                .map(|d| d.views)
                .unwrap_or_default();
            Some((rec, views))
        };
        for pane in self.compare.panes.iter_mut().flatten() {
            if pane.project == p.id
                && changed.contains(&pane.slide_id)
                && let Some((rec, views)) = read(&pane.slide_id)
            {
                pane.slide.apply_record(&rec, &[]);
                pane.slide.views = views;
                pane.saved = Some(pane.display_settings());
            }
        }
        if let Some(ov) = &mut self.compare.overlay
            && changed.contains(&ov.slide_id)
            && let Some((rec, views)) = read(&ov.slide_id)
        {
            ov.slide.apply_record(&rec, &[]);
            ov.slide.views = views;
        }
    }

    /// Save display changes made to the panes' slides, a second after the
    /// last one unless `force`. The main slide's are saved with it.
    pub(super) fn save_pane_displays(&mut self, now: f64, force: bool) {
        let Some(p) = &self.project else { return };
        let main = p.open.as_ref().map(|o| o.slide.to_string());
        let may = p.access.allows(patina_core::Action::Organise);
        let mut done: Vec<String> = main.into_iter().collect();
        let mut waiting = false;
        for pane in self.compare.panes.iter_mut().flatten() {
            // One slide in several panes: the first keeps its display.
            if !may || pane.project != p.id || done.contains(&pane.slide_id) {
                continue;
            }
            done.push(pane.slide_id.clone());
            let Some(d) = pane.display_to_save() else {
                pane.dirty_since = None;
                continue;
            };
            let since = *pane.dirty_since.get_or_insert(now);
            if !force && now - since < 1.0 {
                waiting = true;
                continue;
            }
            let id = pane.slide_id.clone();
            match block_on(
                p.store
                    .save_display(&p.id, std::slice::from_ref(&id), Some(&d)),
            ) {
                // Out of reach: try again shortly.
                Err(
                    e @ (patina_core::PatinaError::Backend(_) | patina_core::PatinaError::Io(_)),
                ) => {
                    log::warn!("display settings not saved, will retry: {e}");
                    pane.dirty_since = now.is_finite().then_some(now + RETRY_EVERY);
                    waiting = true;
                }
                r => {
                    if let Err(e) = r {
                        self.notice = Some(Notice::error(format!(
                            "Could not save display settings: {e}"
                        )));
                    }
                    pane.saved = Some(d);
                    pane.dirty_since = None;
                }
            }
        }
        if waiting {
            self.ctx
                .request_repaint_after(std::time::Duration::from_millis(500));
        }
    }

    /// The best map from slide `from`'s pixels to slide `to`'s, given their
    /// details: a registration, or the same position in microns.
    fn slide_map(&self, from: (&str, &SlideInfo), to: (&str, &SlideInfo)) -> SlideMap {
        match self.compare.path(from.0, to.0) {
            Some(path) => SlideMap::Path(path),
            None => SlideMap::Physical(mpp(from.1) / mpp(to.1)),
        }
    }

    /// What a registered lens over pane `host` shows, and its map onto
    /// that pane: over the main slide the overlay's slide, or else the
    /// first other pane's; over any other pane, the main slide.
    fn lens_partner(&self, host: usize) -> Option<(OnCanvas, SlideMap)> {
        let c = &self.compare;
        let base = self.pane_slide_id(0).unwrap_or_default();
        let base = (base.as_str(), self.pane_info(0)?);
        let pane = |k: usize| {
            let p = c.panes.get(k.checked_sub(1)?)?.as_ref()?;
            Some((p.slide_id.as_str(), p.slide.info()))
        };
        if host == 0 {
            if let Some(ov) = &c.overlay {
                let w = self
                    .overlay_pane()
                    .map_or(OnCanvas::Overlay, OnCanvas::Pane);
                return Some((w, ov.map.clone()));
            }
            let k = (1..=c.panes.len()).find(|&k| pane(k).is_some())?;
            return Some((OnCanvas::Pane(k), self.slide_map(pane(k)?, base)));
        }
        let here = pane(host)?;
        let map = match &c.overlay {
            Some(ov) if ov.slide_id == here.0 => ov.map.clone().reversed(),
            _ => self.slide_map(base, here),
        };
        Some((OnCanvas::Pane(0), map))
    }

    /// With more than one pane, the sections the panes don't need fold and
    /// the measurement table goes; back to one pane, the ones folded here
    /// come back (N33).
    fn make_room_for_panes(&mut self) {
        if self.compare.pane_count() > 1 {
            for l in [
                Layer::SlidePanel,
                Layer::AdjustPanel,
                Layer::MeasurementPanel,
                Layer::ExplorePanel,
                Layer::GatingPanel,
            ] {
                if self.layer_visible(l) {
                    self.set_layer_visible(l, false);
                    self.compare.folded.push(l);
                }
            }
        } else {
            for l in std::mem::take(&mut self.compare.folded) {
                self.set_layer_visible(l, true);
            }
        }
    }

    /// Map a point on pane `from`'s slide to pane `to`'s, by the link mode.
    pub(super) fn link_map(&self, from: usize, to: usize, p: Vec2) -> Option<Vec2> {
        let (fi, ti) = (self.pane_info(from)?, self.pane_info(to)?);
        let c = &self.compare;
        let offset = |k: usize| {
            if k == 0 {
                c.offset0_um
            } else {
                c.panes
                    .get(k - 1)
                    .and_then(Option::as_ref)
                    .map_or([0.0, 0.0], |p| p.offset_um)
            }
        };
        let physical = |p: Vec2| {
            let (mf, mt) = (mpp(fi), mpp(ti));
            let (of, ot) = (offset(from), offset(to));
            Vec2::new(
                (p.x * mf + of[0] - ot[0]) / mt,
                (p.y * mf + of[1] - ot[1]) / mt,
            )
        };
        match c.link {
            LinkMode::Off | LinkMode::Screen => None,
            LinkMode::Physical => {
                let (mf, mt) = (mpp(fi), mpp(ti));
                Some(Vec2::new(p.x * mf / mt, p.y * mf / mt))
            }
            LinkMode::Offset => Some(physical(p)),
            LinkMode::Registered => {
                let (a, b) = (self.pane_slide_id(from)?, self.pane_slide_id(to)?);
                match c.path(&a, &b) {
                    Some(path) => {
                        let q = path.map(p)?;
                        // The nudge on top, in microns.
                        let (of, ot) = (offset(from), offset(to));
                        let mt = mpp(ti);
                        Some(Vec2::new(
                            q.x + (of[0] - ot[0]) / mt,
                            q.y + (of[1] - ot[1]) / mt,
                        ))
                    }
                    None => Some(physical(p)),
                }
            }
        }
    }

    /// Of pane 0 and pane `k`, linked by position: the one whose slide has
    /// nothing where the other one is. It stays at its edge, so the two show
    /// different places (#1124).
    fn ran_out(&self, k: usize) -> Option<usize> {
        let (first, its) = (self.pane_viewport(0)?, self.pane_viewport(k)?);
        let off = |pane: usize, p: Vec2| {
            let [w, h] = crate::objects::slide_size(self.pane_info(pane)?);
            Some(p.x < 0.0 || p.y < 0.0 || p.x > w || p.y > h)
        };
        let here = self.link_map(0, k, first.center)?;
        // On screen, so that rounding is no difference.
        if (here.x - its.center.x).hypot(here.y - its.center.y) * its.zoom < 2.0 {
            return None;
        }
        if off(k, here)? {
            return Some(k);
        }
        let there = self.link_map(k, 0, its.center)?;
        off(0, there)?.then_some(0)
    }

    /// Whether pane `k` has nothing where the one it is linked to is.
    fn pane_ran_out(&self, k: usize) -> bool {
        match k {
            0 => (1..self.compare.pane_count()).any(|j| self.ran_out(j) == Some(0)),
            _ => self.ran_out(k) == Some(k),
        }
    }

    /// How pane `k` is turned: while the panes move through a registration,
    /// so that its tissue lies as in pane 0 and both move the same way.
    pub(super) fn pane_turn(&self, k: usize) -> Option<Turn> {
        if k == 0 || self.compare.link != LinkMode::Registered {
            return None;
        }
        let path = self
            .compare
            .path(&self.pane_slide_id(k)?, &self.pane_slide_id(0)?)?;
        let (w, h) = self
            .pane_info(k)
            .map(|i| (i.width() as f64, i.height() as f64))?;
        // Over much of the slide: a bend here or there must not tilt it.
        Turn::of(|p| path.map(p), Vec2::new(w / 2.0, h / 2.0), w.min(h) / 4.0)
    }

    /// Where slide position `p` is in pane `k`, on the canvas.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn pane_point(&self, k: usize, p: Vec2) -> Option<Vec2> {
        let screen = self.pane_screen(k);
        let at = self.pane_viewport(k)?.slide_to_screen(p, screen);
        Some(turned(self.pane_turn(k), at, screen))
    }

    /// Move the view of the pane display commands act on by `delta` on
    /// screen.
    pub(super) fn turned_delta(&self, delta: Vec2) -> Vec2 {
        match self.compare.target {
            Some(OnCanvas::Pane(k)) => self.pane_turn(k).map_or(delta, |t| t.undo(delta)),
            _ => delta,
        }
    }

    /// Once two slides beside each other are registered they move together
    /// through it, unless the person has already said how they should move.
    fn link_once_registered(&mut self, r: &RegistrationRecord) {
        let shown = |id: &str| {
            (0..self.compare.pane_count()).any(|k| self.pane_slide_id(k).as_deref() == Some(id))
        };
        if r.status() == RegistrationStatus::Verified
            && self.compare.link == LinkMode::Off
            && shown(&r.fixed)
            && shown(&r.moving)
        {
            self.compare.link = LinkMode::Registered;
            self.compare.last.clear();
            self.sync_panes(0);
        }
    }

    pub(super) fn pane_info(&self, k: usize) -> Option<&SlideInfo> {
        if k == 0 {
            self.slide.as_ref().map(OpenSlide::info)
        } else {
            self.compare
                .panes
                .get(k - 1)?
                .as_ref()
                .map(|p| p.slide.info())
        }
    }

    /// The patient (the case) of the slide in pane `k`, when it is known.
    fn pane_case(&self, k: usize) -> Option<String> {
        let id = self.pane_slide_id(k)?;
        let slide = self.project.as_ref()?.slide(&id)?;
        let case = slide.value(patina_core::setup::CASE_KEY)?.trim();
        (!case.is_empty()).then(|| case.to_owned())
    }

    /// The patients of two slides of the project, where both are known and
    /// they are not the same.
    pub(super) fn two_patients(&self, a: &str, b: &str) -> Option<[String; 2]> {
        let p = self.project.as_ref()?;
        let case = |id: &str| {
            let case = p.slide(id)?.value(patina_core::setup::CASE_KEY)?.trim();
            (!case.is_empty()).then(|| case.to_owned())
        };
        let both = [case(a)?, case(b)?];
        (both[0] != both[1]).then_some(both)
    }

    /// What the card says before the two slides beside each other are
    /// registered, when they are of two patients.
    pub(super) fn patients_caution(&self) -> Option<String> {
        let (a, b) = (self.pane_slide_id(0)?, self.pane_slide_id(1)?);
        let [a, b] = self.two_patients(&a, &b)?;
        Some(format!(
            "These slides are of two patients, {a} and {b}. Registration is for sections of the \
             same tissue."
        ))
    }

    /// After another slide was opened: take away the panes whose slides are
    /// of another project or of another patient, so that nobody reads one
    /// patient's slide as the next one's. A slide whose patient is not known
    /// stays, as does one put beside another patient's on purpose
    /// (`compare.open`).
    pub(super) fn part_from_other_patients(&mut self) {
        let Some(project) = self.project.as_ref().map(|p| p.id.to_string()) else {
            return;
        };
        let case = self.pane_case(0);
        let away = |st: &Self, k: usize| {
            let Some(p) = &st.compare.panes[k - 1] else {
                return false;
            };
            let other = st.pane_case(k).zip(case.clone());
            p.project != project || other.is_some_and(|(a, b)| a != b)
        };
        let gone: Vec<usize> = (1..=self.compare.panes.len())
            .filter(|&k| away(self, k))
            .collect();
        if gone.is_empty() {
            return;
        }
        self.save_pane_displays(f64::INFINITY, true);
        for k in gone {
            let pane = self.compare.panes[k - 1].take();
            let over = self.compare.overlay.as_ref().map(|o| &o.slide_id);
            if pane.is_some_and(|p| Some(&p.slide_id) == over) {
                self.compare.overlay = None;
            }
        }
        if self
            .on_canvas(OnCanvas::Pane(self.compare.active))
            .is_none()
        {
            self.compare.active = 0;
        }
        if self.compare.panes.iter().all(Option::is_none) {
            self.compare.lens = None;
            let one = json!({ "rows": 1, "cols": 1 });
            if let Err(e) = self.compare_op_inner("layout", &one) {
                log::warn!("ending the comparison: {e}");
            }
        }
    }

    pub(super) fn pane_slide_id(&self, k: usize) -> Option<String> {
        if k == 0 {
            self.project
                .as_ref()?
                .open
                .as_ref()
                .map(|o| o.slide.clone())
        } else {
            self.compare
                .panes
                .get(k - 1)?
                .as_ref()
                .map(|p| p.slide_id.clone())
        }
    }

    pub(super) fn pane_viewport(&self, k: usize) -> Option<Viewport> {
        if k == 0 {
            self.slide.as_ref()?.viewport
        } else {
            self.compare.panes.get(k - 1)?.as_ref()?.slide.viewport
        }
    }

    pub(super) fn set_pane_viewport(&mut self, k: usize, vp: Viewport) {
        let slot = if k == 0 {
            self.slide.as_mut().map(|s| &mut s.viewport)
        } else {
            self.compare
                .panes
                .get_mut(k - 1)
                .and_then(Option::as_mut)
                .map(|p| &mut p.slide.viewport)
        };
        if let Some(v) = slot {
            *v = Some(vp);
        }
    }

    /// Change the view of pane `k`, and bring the linked panes along at
    /// once: the pointer may be over another pane, which drives the links
    /// from the next frame on. `f` is given the pane's own rect.
    pub(super) fn with_pane_viewport(
        &mut self,
        k: usize,
        f: impl FnOnce(&mut Viewport, &SlideInfo, Rect, f64),
    ) {
        let screen = self.pane_screen(k);
        let Some(info) = self.pane_info(k).cloned() else {
            return;
        };
        let mut vp = self
            .pane_viewport(k)
            .unwrap_or_else(|| Viewport::fit(&info, screen));
        f(&mut vp, &info, screen, self.ppp);
        vp.clamp_to_slide(&info);
        self.set_pane_viewport(k, vp);
        self.compare.driver = k;
        self.sync_panes(k);
    }

    /// Go from Compare to another task, and keep what was compared.
    pub(super) fn leave_compare(&mut self) -> Result<(), String> {
        let left = self.slide.as_ref().map(|s| Left {
            main: Arc::downgrade(&s.source),
            beside: self.beside(),
        });
        self.compare_op_inner("layout", &json!({ "rows": 1, "cols": 1 }))?;
        self.compare.left = left.filter(|l| l.beside.panes.iter().any(Option::is_some));
        Ok(())
    }

    fn beside(&self) -> Beside {
        let c = &self.compare;
        Beside {
            rows: c.rows,
            cols: c.cols,
            link: c.link,
            active: c.active,
            offset0_um: c.offset0_um,
            panes: c
                .panes
                .iter()
                .map(|p| {
                    let p = p.as_ref()?;
                    Some(LeftPane {
                        slide: p.slide_id.clone(),
                        view: p.slide.viewport,
                        offset_um: p.offset_um,
                    })
                })
                .collect(),
        }
    }

    /// What `place` has on the canvas, for the history to come back to.
    pub(super) fn canvas_at(&self, place: crate::nav::Place) -> Option<Canvas> {
        let s = self.slide.as_ref()?;
        (place == crate::nav::Place::Viewer).then(|| Canvas {
            view: s
                .viewport
                .filter(|v| s.auto_fit.is_none_or(|(_, fit)| fit != *v)),
            beside: (self.compare.panes.iter().any(Option::is_some)).then(|| self.beside()),
        })
    }

    /// The slide just opened again as it was: the part in view and, for when
    /// Compare is gone to next, the slides beside it.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn put_canvas_back(&mut self, was: &Canvas) {
        let Some(s) = &mut self.slide else { return };
        if was.view.is_some() {
            s.viewport = was.view;
        }
        let main = Arc::downgrade(&s.source);
        let Some(beside) = was.beside.clone() else {
            return;
        };
        // Whatever is beside it now belongs to the place being left.
        if self.compare.pane_count() > 1
            && let Err(e) = self.compare_op_inner("layout", &json!({ "rows": 1, "cols": 1 }))
        {
            log::warn!("closing the panes: {e}");
        }
        self.compare.left = Some(Left { main, beside });
    }

    /// Whether going to Compare brings back the slides it had.
    pub(super) fn compare_is_kept(&self) -> bool {
        self.compare.left.as_ref().is_some_and(|l| {
            let main = self.slide.as_ref().map(|s| Arc::downgrade(&s.source));
            main.is_some_and(|m| m.ptr_eq(&l.main))
        })
    }

    /// Go to Compare: as it was left, or with an empty place beside the
    /// open slide.
    pub(super) fn enter_compare(&mut self) -> Result<(), String> {
        let kept = self.compare_is_kept();
        let Some(Left { beside: l, .. }) = self.compare.left.take().filter(|_| kept) else {
            self.compare_op_inner("layout", &json!({ "rows": 1, "cols": 2 }))?;
            return Ok(());
        };
        self.compare_op_inner("layout", &json!({ "rows": l.rows, "cols": l.cols }))?;
        // Linked only once all are where they were.
        self.compare.link = LinkMode::Off;
        for (i, p) in l.panes.into_iter().enumerate() {
            let Some(LeftPane {
                slide,
                view,
                offset_um,
            }) = p
            else {
                continue;
            };
            // One that has left the project leaves its place empty.
            let open = json!({ "slide": slide, "pane": i + 1 });
            if self.compare_op_inner("open", &open).is_ok()
                && let Some(Some(p)) = self.compare.panes.get_mut(i)
            {
                p.slide.viewport = view;
                p.offset_um = offset_um;
            }
        }
        self.compare.offset0_um = l.offset0_um;
        self.compare.active = l.active;
        self.compare.link = l.link;
        Ok(())
    }

    /// Where pane `k` is on the canvas.
    fn pane_screen(&self, k: usize) -> Rect {
        self.compare
            .rects
            .get(k)
            .map_or(self.screen, |r| to_rect(*r))
    }

    /// Where the pane a zoom command acts on is, with more than one.
    pub(super) fn target_screen(&self) -> Option<Rect> {
        match self.compare.target {
            Some(OnCanvas::Pane(k)) if self.compare.pane_count() > 1 => Some(self.pane_screen(k)),
            _ => None,
        }
    }

    /// Move the other panes after `driver` moved.
    pub(super) fn sync_panes(&mut self, driver: usize) {
        let n = self.compare.pane_count();
        if self.compare.link == LinkMode::Off || n < 2 {
            self.remember_viewports();
            return;
        }
        let Some(dv) = self.pane_viewport(driver) else {
            return;
        };
        let prev = self.compare.last.get(&driver).copied();
        if prev == Some(dv) {
            return;
        }
        for k in 0..n {
            if k == driver {
                continue;
            }
            let Some(info) = self.pane_info(k).cloned() else {
                continue;
            };
            let fv = self.pane_viewport(k);
            let next = if self.compare.link == LinkMode::Screen {
                let (Some(prev), Some(mut fv)) = (prev, fv) else {
                    continue;
                };
                // Same screen movement and zoom factor.
                let dx = (dv.center.x - prev.center.x) * dv.zoom;
                let dy = (dv.center.y - prev.center.y) * dv.zoom;
                fv.zoom *= dv.zoom / prev.zoom;
                fv.center.x += dx / fv.zoom;
                fv.center.y += dy / fv.zoom;
                Some(fv)
            } else {
                let Some(c) = self.link_map(driver, k, dv.center) else {
                    continue;
                };
                // Local scale of the map, so the follower shows the same
                // physical (or registered) field of view.
                let h = 32.0 / dv.zoom;
                let px = self.link_map(driver, k, Vec2::new(dv.center.x + h, dv.center.y));
                let py = self.link_map(driver, k, Vec2::new(dv.center.x, dv.center.y + h));
                let scale = match (px, py) {
                    (Some(a), Some(b)) => {
                        let (ax, ay) = ((a.x - c.x) / h, (a.y - c.y) / h);
                        let (bx, by) = ((b.x - c.x) / h, (b.y - c.y) / h);
                        (ax * by - ay * bx).abs().sqrt().max(1e-9)
                    }
                    _ => 1.0,
                };
                Some(Viewport {
                    center: c,
                    zoom: dv.zoom / scale,
                })
            };
            if let Some(mut v) = next {
                v.clamp_to_slide(&info);
                self.set_pane_viewport(k, v);
            }
        }
        self.remember_viewports();
    }

    pub(super) fn remember_viewports(&mut self) {
        for k in 0..self.compare.pane_count() {
            if let Some(v) = self.pane_viewport(k) {
                self.compare.last.insert(k, v);
            }
        }
    }

    /// Resolve a slide named by project id, exact name or file path to its
    /// project id, adding a file to the project (or the scratch project)
    /// when needed.
    pub(super) fn resolve_slide(&mut self, target: &str) -> Result<String, String> {
        if let Some(p) = &self.project
            && let Some(s) = p.slides.iter().find(|s| s.id == target || s.name == target)
        {
            return Ok(s.id.clone());
        }
        #[cfg(not(target_arch = "wasm32"))]
        if crate::project::is_local_file(target) {
            let uri = std::fs::canonicalize(target)
                .map_or_else(|_| target.to_owned(), |p| p.to_string_lossy().into_owned());
            let p = self
                .project
                .as_mut()
                .ok_or("open a project (or a slide) first")?;
            if let Some(s) = p.slides.iter().find(|s| s.uri == uri) {
                return Ok(s.id.clone());
            }
            let name = std::path::Path::new(&uri)
                .file_name()
                .map_or_else(|| uri.clone(), |n| n.to_string_lossy().into_owned());
            let id = block_on(p.store.add_slide(
                &p.id,
                patina_core::NewSlide {
                    name,
                    uri,
                    ..Default::default()
                },
            ))
            .map_err(|e| e.to_string())?;
            p.refresh();
            return Ok(id);
        }
        Err(format!("no slide {target} in the project"))
    }

    /// Open a project slide by id as a fresh `OpenSlide` with its saved
    /// display settings, which are returned too.
    pub(super) fn load_slide(
        &self,
        id: &str,
    ) -> Result<(OpenSlide, Option<patina_core::DisplaySettings>), String> {
        let p = self.project.as_ref().ok_or("no project is open")?;
        let record =
            block_on(p.store.get_slide(&p.id, &id.to_owned())).map_err(|e| e.to_string())?;
        let source = p
            .open_slide(&record.uri)
            .map_err(|e| format!("Could not open {}: {e}", record.name))?;
        let mut s = OpenSlide::new(source, &self.ctx);
        s.apply_record(&record, &[]);
        let saved = block_on(p.store.load_display(&p.id, &id.to_owned()))
            .ok()
            .flatten();
        if let Some(d) = &saved {
            s.views.clone_from(&d.views);
            if d.channels.len() == s.displays.len() && !d.channels.is_empty() {
                s.displays_edited = true;
                s.set_displays(d.channels.iter().cloned().map(sanitise).collect());
            }
        }
        Ok((s, saved))
    }

    pub(super) fn new_renderer(&self) -> Result<TileRenderer, String> {
        self.renderer
            .as_ref()
            .map(TileRenderer::sibling)
            .ok_or_else(|| "no GPU renderer".to_owned())
    }

    /// A slide's pixel size in microns, from the project or an open pane.
    fn slide_um(&self, id: &str) -> Option<f64> {
        self.project
            .as_ref()
            .and_then(|p| p.slide(id))
            .and_then(|s| s.pixel_size)
            .map(|[x, y]| (x + y) / 2.0)
            .or_else(|| {
                (0..self.compare.pane_count())
                    .find(|&k| self.pane_slide_id(k).as_deref() == Some(id))
                    .and_then(|k| self.pane_info(k)?.microns_per_pixel)
            })
    }

    pub(super) fn refresh_registrations(&mut self) {
        let mut list = self
            .project
            .as_ref()
            .and_then(|p| block_on(p.store.list_registrations(&p.id)).ok())
            .unwrap_or_default();
        let checks = self
            .project
            .as_ref()
            .and_then(|p| block_on(p.store.list_check_points(&p.id)).ok())
            .unwrap_or_default();
        if let Some(p) = &self.project {
            let here = self.compare.given.iter();
            list.extend(here.filter(|(of, _)| *of == p.id).map(|(_, r)| r.clone()));
        }
        for r in &mut list {
            let check = checks.iter().find(|c| c.links(&r.fixed, &r.moving));
            r.measure_at(check, self.slide_um(&r.fixed));
        }
        let new = self.compare.registrations != list;
        self.compare.registrations = list;
        self.compare.check_points = checks;
        // Panes that move together through one line up by it now, not at the
        // next pan.
        if new && self.compare.link == LinkMode::Registered {
            self.compare.last.clear();
            self.sync_panes(0);
        }
        // Keep the overlay on its registration's latest transform.
        if let Some(ov) = &mut self.compare.overlay
            && let SlideMap::Path(path) = &mut ov.map
        {
            for rec in path.records_mut() {
                if let Some(r) = self.compare.registrations.iter().find(|r| r.id == rec.id) {
                    *rec = r.clone();
                }
            }
        }
    }

    pub(super) fn slide_name(&self, id: &str) -> String {
        self.project
            .as_ref()
            .and_then(|p| p.slide(id))
            .map_or_else(|| id.to_owned(), |s| s.name.clone())
    }

    pub(super) fn registration_json(&self, r: &RegistrationRecord) -> Value {
        json!({
            "id": r.id,
            "fixed": r.fixed,
            "fixed_name": self.slide_name(&r.fixed),
            "moving": r.moving,
            "moving_name": self.slide_name(&r.moving),
            "method": r.method,
            "kind": r.transform.kind(),
            "status": r.status(),
            "trust": r.trust(),
            "error_um": r.verified_error_um().map(|e| e.0),
            "error_p90_um": r.verified_error_um().and_then(|e| e.1),
            "fit_residual_um": r.fit_residual_um(),
            "updated_at": r.updated_at,
            "landmarks": r.landmarks.len(),
            "revision": r.revision,
            "details": r.details,
        })
    }

    pub(super) fn compare_json(&self) -> Value {
        let c = &self.compare;
        let panes: Vec<Value> = (0..c.pane_count())
            .map(|k| {
                let info = self.pane_info(k);
                let vp = self.pane_viewport(k);
                json!({
                    "pane": k,
                    // Where it is in the window, in points.
                    "rect": c.rects.get(k).map(|r| [r.min.x, r.min.y, r.width(), r.height()]),
                    "slide": self.pane_slide_id(k),
                    "name": self.name_on_canvas(OnCanvas::Pane(k)),
                    "center": vp.map(|v| [v.center.x, v.center.y]),
                    "zoom": vp.map(|v| v.zoom),
                    "center_um": vp.zip(info).map(|(v, i)| [v.center.x * mpp(i), v.center.y * mpp(i)]),
                    // How the picture lies on screen, in degrees clockwise.
                    "turned": self.pane_turn(k).map(Turn::degrees),
                    // Its slide ends before the position of the one it is
                    // linked to, so the two show different places.
                    "ran_out": self.pane_ran_out(k),
                    "offset_um": if k == 0 { Some(c.offset0_um) } else {
                        c.panes.get(k - 1).and_then(Option::as_ref).map(|p| p.offset_um)
                    },
                })
            })
            .collect();
        let path_errors: Vec<Value> = (1..c.pane_count())
            .map(|k| {
                let path = self
                    .pane_slide_id(0)
                    .zip(self.pane_slide_id(k))
                    .and_then(|(a, b)| c.path(&a, &b));
                json!({
                    "pane": k,
                    "registrations": path.as_ref().map(RegPath::ids),
                    "status": path.as_ref().map(RegPath::status),
                    "trust": path.as_ref().map(RegPath::trust),
                    "error_um": path.as_ref().and_then(RegPath::error_um),
                })
            })
            .collect();
        #[cfg(not(target_arch = "wasm32"))]
        let running = c
            .job
            .as_ref()
            .map(|j| json!({"fixed": j.fixed, "moving": j.moving, "method": j.method.name()}));
        #[cfg(target_arch = "wasm32")]
        let running: Option<Value> = None;
        json!({
            "layout": [c.rows.max(1), c.cols.max(1)],
            "active": self.active_pane(),
            "panes": panes,
            "link": {"mode": c.link.name(), "cursor": c.shared_cursor, "driver": c.driver, "paths": path_errors},
            "overlay": c.overlay.as_ref().map(|o| json!({
                "slide": o.slide_id,
                "name": self.name_on_canvas(OnCanvas::Overlay),
                "registration": o.registration,
                "kind": o.map.kind(),
                "opacity": o.opacity,
                "visible": o.visible,
            })),
            "lens": c.lens.map(|l| json!({
                "mode": l.mode.name(),
                "radius": l.radius,
                "magnification": l.magnification,
                "pinned": l.pinned.map(|(_, p)| [p.x, p.y]),
                "pane": l.pinned.map(|(k, _)| k),
            })),
            "registrations": c.registrations.iter().map(|r| self.registration_json(r)).collect::<Vec<_>>(),
            "running": running,
            "last_run": c.last_run,
            "landmark_mode": c.landmarks,
            "check_mode": c.landmarks && c.checks,
            "check_points": c.check_points.iter().map(|p| json!({
                "fixed": p.fixed, "moving": p.moving, "count": p.points.len(),
            })).collect::<Vec<_>>(),
            "pending_fixed": c.pending_fixed.map(|p| [p.x, p.y]),
        })
    }

    /// Poll the background registration; store its result when it ends.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn poll_registration(&mut self, now: f64) {
        let Some(j) = &mut self.compare.job else {
            return;
        };
        let Some(result) = j.job.take() else {
            return;
        };
        let j = self.compare.job.take().expect("job present");
        let seconds = now - j.started;
        match result {
            Ok(reg) => {
                let um = reg.error_unit == "um";
                let record = RegistrationRecord {
                    id: String::new(),
                    fixed: j.fixed.clone(),
                    moving: j.moving.clone(),
                    transform: reg.transform.clone(),
                    method: reg.method.name().into(),
                    landmarks: reg.landmarks.clone(),
                    error_um: reg.error.filter(|_| um),
                    error_p90_um: reg.error_p90.filter(|_| um),
                    details: json!({
                        "status": reg.status,
                        "matches": reg.matches,
                        "inliers": reg.inliers,
                        "rigid_residual": reg.rigid_residual,
                        "fit_residual": reg.fit_residual,
                        "places_checked": reg.check.sampled,
                        "places_matched": reg.check.patches.len(),
                        "resolution": reg.resolution,
                        "error": reg.error,
                        "error_before_warp": reg.error_before_warp,
                        "error_unit": reg.error_unit,
                        "correlation_before": reg.correlation_before,
                        "correlation_after": reg.correlation_after,
                        "seconds": reg.seconds,
                        "notes": reg.notes,
                        "software": "patina-register (VALIS method)",
                    }),
                    revision: 0,
                    created_by: String::new(),
                    created_at: String::new(),
                    updated_at: String::new(),
                };
                // Into the project it was started in, whichever is open now.
                let saved = match block_on(j.store.save_registration(&j.project, &record)) {
                    // A server's project has no place for one yet: it stays
                    // here, as one that is given to the app does.
                    Err(patina_core::PatinaError::Unsupported(_)) => {
                        Ok(self.keep_here(&j.project, record))
                    }
                    r => r.map_err(|e| e.to_string()),
                };
                let made = saved.as_ref().ok().cloned();
                match saved {
                    Ok(r) => {
                        let error = r.verified_error_um();
                        self.compare.last_run = json!({
                            "state": "done",
                            "registration": r.id,
                            "status": r.status(),
                            "trust": r.trust(),
                            "error_um": error.map(|e| e.0),
                            "error_p90_um": error.and_then(|e| e.1),
                            "fit_residual_um": r.fit_residual_um(),
                            "notes": reg.notes,
                            "seconds": seconds,
                        });
                        let pair = format!(
                            "{} onto {}",
                            self.slide_name(&j.moving),
                            self.slide_name(&j.fixed)
                        );
                        let mut notice = outcome(&pair, &reg);
                        if let Some([a, b]) = self.two_patients(&j.fixed, &j.moving) {
                            notice.text +=
                                &format!(". The slides are of two patients, {a} and {b}");
                            self.compare.last_run["different_patients"] = json!([a, b]);
                        }
                        let kept = r.id.starts_with(GIVEN);
                        if kept {
                            notice.text += ". It isn't saved: a project on a server can't keep \
                                            registrations yet, so it lasts until you close Patina";
                        }
                        self.compare.last_run["saved"] = (!kept).into();
                        self.notice = Some(notice);
                    }
                    Err(e) => {
                        self.notice = Some(Notice::error(format!(
                            "The slides were registered, but the result could not be saved: {e}"
                        )));
                        self.compare.last_run = json!({"state": "failed", "error": e});
                    }
                }
                self.refresh_registrations();
                let here = self.project.as_ref().is_some_and(|p| p.id == j.project);
                if let Some(r) = made.filter(|_| here) {
                    self.link_once_registered(&r);
                }
            }
            Err(e) => {
                self.compare.last_run = json!({"state": "failed", "error": e});
                self.notice = Some(Notice::error(format!("Registration failed: {e}")));
            }
        }
    }

    /// Keep a registration that no store will, in place of an earlier one of
    /// the same slides. Returns it with its id.
    fn keep_here(&mut self, project: &str, mut rec: RegistrationRecord) -> RegistrationRecord {
        rec.id = format!("{GIVEN}{}-{}", rec.fixed, rec.moving);
        self.compare.given.retain(|(_, r)| r.id != rec.id);
        self.compare.given.push((project.to_owned(), rec.clone()));
        rec
    }

    /// Fit and store a landmark registration from its pairs.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn refit_landmarks(&mut self, mut rec: RegistrationRecord) -> Result<Value, String> {
        use patina_register::fit::Model;
        let model = match rec.landmarks.len() {
            0 => return Err("no landmarks".into()),
            1 => Model::Translation,
            2 => Model::Similarity,
            _ => Model::Affine,
        };
        let (m, residuals) = patina_register::fit_landmarks(&rec.landmarks, model)?;
        let um = self
            .slide_um(&rec.fixed)
            .or_else(|| self.pane_info(0).and_then(|i| i.microns_per_pixel))
            .unwrap_or(1.0);
        let res_um: Vec<f64> = residuals.iter().map(|r| r * um).collect();
        rec.transform = Transform::affine(m);
        rec.method = "landmarks".into();
        // With exactly enough points the residuals are zero and say nothing.
        let informative = rec.landmarks.len() > model.min_points();
        // The fit was made from these very points, so how closely it follows
        // them is no measure of its error elsewhere.
        let residual = informative.then(|| patina_register::fit::median(&res_um));
        (rec.error_um, rec.error_p90_um) = (None, None);
        rec.details = json!({
            "status": RegistrationStatus::NotVerified,
            "model": model.name(),
            "fit_residual": residual,
            "residuals_um": res_um,
        });
        let p = self.project.as_ref().ok_or("no project is open")?;
        let saved = block_on(p.store.save_registration(&p.id, &rec)).map_err(|e| e.to_string())?;
        self.refresh_registrations();
        // As measured at any check points.
        let saved = self
            .compare
            .registration(&saved.id)
            .cloned()
            .unwrap_or(saved);
        Ok(json!({
            "registration": saved.id,
            "model": model.name(),
            "landmarks": saved.landmarks.len(),
            "residuals_um": res_um,
            "status": saved.status(),
            "trust": saved.trust(),
            "fit_residual_um": residual,
        }))
    }

    /// The check points between two slides, seen with `fixed` fixed.
    #[cfg(not(target_arch = "wasm32"))]
    fn checks_between(&self, fixed: &str, moving: &str) -> CheckPoints {
        self.compare
            .check_points
            .iter()
            .find(|c| c.links(fixed, moving))
            .cloned()
            .map_or_else(
                || CheckPoints {
                    fixed: fixed.to_owned(),
                    moving: moving.to_owned(),
                    points: Vec::new(),
                },
                |c| c.towards(fixed),
            )
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn save_checks(&mut self, check: &CheckPoints) -> CommandResult {
        let p = self.project.as_ref().ok_or("no project is open")?;
        block_on(p.store.save_check_points(&p.id, check)).map_err(|e| e.to_string())?;
        self.refresh_registrations();
        Ok(self.checks_json(&check.fixed, &check.moving))
    }

    /// The check points between two slides, and how far off each alignment
    /// of the two is there.
    #[cfg(not(target_arch = "wasm32"))]
    fn checks_json(&self, fixed: &str, moving: &str) -> Value {
        let check = self.checks_between(fixed, moving);
        let links = |r: &&RegistrationRecord| check.links(&r.fixed, &r.moving);
        json!({
            "fixed": fixed,
            "moving": moving,
            "points": check.points,
            "needed": CheckResult::ENOUGH,
            "registrations": self.compare.registrations.iter().filter(links).map(|r| json!({
                "id": r.id,
                "method": r.method,
                "status": r.status(),
                "trust": r.trust(),
                "at_points": r.details.get("check_points"),
            })).collect::<Vec<_>>(),
        })
    }

    pub(super) fn pane_index(args: &Value, default: usize) -> usize {
        args["pane"].as_u64().map_or(default, |p| p as usize)
    }

    /// Fixed and moving slide ids from `args`, defaulting to panes 0 and 1
    /// (or the overlay's slide).
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub(super) fn fixed_moving(&mut self, args: &Value) -> Result<(String, String), String> {
        let fixed = match args["fixed"].as_str() {
            Some(t) => self.resolve_slide(t)?,
            None => self.pane_slide_id(0).ok_or("no slide in pane 0")?,
        };
        let moving = match args["moving"].as_str() {
            Some(t) => self.resolve_slide(t)?,
            None => self
                .pane_slide_id(1)
                .or_else(|| self.compare.overlay.as_ref().map(|o| o.slide_id.clone()))
                .ok_or("name the moving slide, or open one in pane 1")?,
        };
        if fixed == moving {
            return Err("the fixed and moving slides are the same".into());
        }
        Ok((fixed, moving))
    }

    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub(super) fn landmark_registration(&self, fixed: &str, moving: &str) -> RegistrationRecord {
        self.compare
            .registrations
            .iter()
            .filter(|r| r.fixed == fixed && r.moving == moving && r.method == "landmarks")
            .max_by(|a, b| a.updated_at.cmp(&b.updated_at))
            .cloned()
            .unwrap_or_else(|| RegistrationRecord {
                id: String::new(),
                fixed: fixed.to_owned(),
                moving: moving.to_owned(),
                transform: Transform::Identity,
                method: "landmarks".into(),
                landmarks: Vec::new(),
                error_um: None,
                error_p90_um: None,
                details: Value::Null,
                revision: 0,
                created_by: String::new(),
                created_at: String::new(),
                updated_at: String::new(),
            })
    }

    pub(super) fn compare_op_inner(&mut self, op: &str, args: &Value) -> CommandResult {
        let point = |v: &Value| -> Option<Vec2> {
            Some(Vec2::new(v.get(0)?.as_f64()?, v.get(1)?.as_f64()?))
        };
        match op {
            "state" => Ok(self.compare_json()),
            "layout" => {
                let rows = args["rows"].as_u64().unwrap_or(1).clamp(1, 4) as usize;
                let cols = args["cols"].as_u64().unwrap_or(2).clamp(1, 4) as usize;
                self.save_pane_displays(f64::INFINITY, true);
                self.compare.left = None;
                self.compare.rows = rows;
                self.compare.cols = cols;
                self.compare.panes.resize_with(rows * cols - 1, || None);
                self.compare.last.clear();
                self.make_room_for_panes();
                // The slides to put in an empty pane are on the card (#832).
                // An agent opens them itself.
                if self.actor == Source::User && self.compare.panes.iter().any(Option::is_none) {
                    self.set_layer_visible(Layer::AnnotationPanel, true);
                }
                Ok(self.compare_json())
            }
            "select-pane" => {
                let k = Self::pane_index(args, 0);
                if self.on_canvas(OnCanvas::Pane(k)).is_none() {
                    return Err(format!("no slide in pane {k}"));
                }
                self.compare.active = k;
                Ok(self.compare_json())
            }
            "open" => {
                let k = Self::pane_index(args, 1);
                let target = args["slide"].as_str().ok_or("give a slide")?;
                if k == 0 {
                    let id = self.resolve_slide(target)?;
                    self.open_in_first_pane(&id)?;
                    self.refresh_registrations();
                    return Ok(self.compare_json());
                }
                if k >= self.compare.pane_count() {
                    // Grow the layout to fit.
                    let need = k + 1;
                    self.compare.cols = need.min(4);
                    self.compare.rows = need.div_ceil(4);
                    let n = self.compare.pane_count();
                    self.compare.panes.resize_with(n - 1, || None);
                    self.make_room_for_panes();
                }
                let id = self.resolve_slide(target)?;
                self.save_pane_displays(f64::INFINITY, true);
                let (slide, saved) = self.load_slide(&id)?;
                let renderer = self.new_renderer()?;
                let project = self.project.as_ref().map(|p| p.id.to_string());
                self.compare.panes[k - 1] = Some(Pane {
                    slide_id: id,
                    slide,
                    renderer,
                    offset_um: [0.0, 0.0],
                    adjust: saved
                        .as_ref()
                        .map_or(DisplayAdjust::IDENTITY, |d| d.adjust.clamped()),
                    project: project.unwrap_or_default(),
                    saved,
                    dirty_since: None,
                    filter: String::new(),
                    unfolded: true,
                });
                self.compare.last.remove(&k);
                self.refresh_registrations();
                // Line the new pane up with the driver straight away.
                let driver = self.compare.driver.min(self.compare.pane_count() - 1);
                self.compare.last.remove(&driver);
                if self.compare.link != LinkMode::Off && driver != k {
                    self.sync_panes(driver);
                }
                Ok(self.compare_json())
            }
            "close" => {
                let k = Self::pane_index(args, 1);
                if k == 0 || k > self.compare.panes.len() {
                    return Err(format!("no pane {k} to close"));
                }
                self.save_pane_displays(f64::INFINITY, true);
                self.compare.panes[k - 1] = None;
                Ok(self.compare_json())
            }
            "link" => {
                if let Some(m) = args["mode"].as_str() {
                    self.compare.link = LinkMode::parse(m).ok_or_else(|| {
                        format!("unknown link mode {m} (off, screen, physical, offset, registered)")
                    })?;
                }
                if let Some(c) = args["cursor"].as_bool() {
                    self.compare.shared_cursor = c;
                }
                self.compare.last.clear();
                let d = self.compare.driver.min(self.compare.pane_count() - 1);
                self.sync_panes(d);
                Ok(self.compare_json())
            }
            "nudge" => {
                let k = Self::pane_index(args, 1);
                let dx = args["dx_um"].as_f64().unwrap_or(0.0);
                let dy = args["dy_um"].as_f64().unwrap_or(0.0);
                if args["reset"].as_bool() == Some(true) {
                    if k == 0 {
                        self.compare.offset0_um = [0.0, 0.0];
                    } else if let Some(Some(p)) = self.compare.panes.get_mut(k - 1) {
                        p.offset_um = [0.0, 0.0];
                    }
                }
                let o = if k == 0 {
                    &mut self.compare.offset0_um
                } else {
                    &mut self
                        .compare
                        .panes
                        .get_mut(k - 1)
                        .and_then(Option::as_mut)
                        .ok_or(format!("no slide in pane {k}"))?
                        .offset_um
                };
                o[0] += dx;
                o[1] += dy;
                let d = if k == 0 { 1 } else { 0 };
                self.compare.last.clear();
                self.sync_panes(d.min(self.compare.pane_count() - 1));
                Ok(self.compare_json())
            }
            "view" => {
                let k = Self::pane_index(args, 0);
                let info = self
                    .pane_info(k)
                    .ok_or(format!("no slide in pane {k}"))?
                    .clone();
                let mut vp = self
                    .pane_viewport(k)
                    .unwrap_or_else(|| Viewport::fit(&info, self.screen));
                if let Some(c) = point(&args["center_px"]) {
                    vp.center = c;
                }
                if let Some(c) = point(&args["center_um"]) {
                    vp.center = Vec2::new(c.x / mpp(&info), c.y / mpp(&info));
                }
                if let Some(z) = args["zoom"].as_f64() {
                    vp.zoom = z.max(1e-6);
                }
                vp.clamp_to_slide(&info);
                self.set_pane_viewport(k, vp);
                self.compare.driver = k;
                self.sync_panes(k);
                Ok(self.compare_json())
            }
            "list" => {
                self.refresh_registrations();
                Ok(json!(
                    self.compare
                        .registrations
                        .iter()
                        .map(|r| self.registration_json(r))
                        .collect::<Vec<_>>()
                ))
            }
            "use" => {
                let mut rec: RegistrationRecord = serde_json::from_value(args["record"].clone())
                    .map_err(|e| format!("not a registration: {e}"))?;
                rec.fixed = self.resolve_slide(&rec.fixed)?;
                rec.moving = self.resolve_slide(&rec.moving)?;
                if rec.fixed == rec.moving {
                    return Err("the fixed and moving slides are the same".into());
                }
                let p = self.project.as_ref().ok_or("no project is open")?;
                let of = p.id.clone();
                let rec = self.keep_here(&of, rec);
                self.refresh_registrations();
                self.compare.last_run = json!({
                    "state": "done",
                    "registration": rec.id,
                    "status": rec.status(),
                    "trust": rec.trust(),
                    "error_um": rec.verified_error_um().map(|e| e.0),
                    "error_p90_um": rec.verified_error_um().and_then(|e| e.1),
                    "seconds": rec.details["seconds"],
                });
                self.link_once_registered(&rec);
                Ok(self.compare.last_run.clone())
            }
            "delete" => {
                let id = args["registration"]
                    .as_str()
                    .or(args["id"].as_str())
                    .ok_or("give a registration id")?;
                let given = self.compare.given.len();
                self.compare.given.retain(|(_, r)| r.id != id);
                if self.compare.given.len() < given {
                    self.compare.last_run = Value::Null;
                    let on = |o: &Overlay| o.registration.as_deref() == Some(id);
                    if self.compare.overlay.as_ref().is_some_and(on) {
                        self.compare.overlay = None;
                    }
                    self.refresh_registrations();
                    return Ok(json!({"deleted": id}));
                }
                let p = self.project.as_ref().ok_or("no project is open")?;
                block_on(p.store.delete_registration(&p.id, &id.to_owned()))
                    .map_err(|e| e.to_string())?;
                if self
                    .compare
                    .overlay
                    .as_ref()
                    .and_then(|o| o.registration.as_deref())
                    == Some(id)
                {
                    self.compare.overlay = None;
                }
                self.refresh_registrations();
                Ok(json!({"deleted": id}))
            }
            #[cfg(not(target_arch = "wasm32"))]
            "run" => {
                if self.compare.job.is_some() {
                    return Err("a registration is already running".into());
                }
                let (fixed, moving) = self.fixed_moving(args)?;
                let method = match args["method"].as_str() {
                    Some(m) => patina_register::Method::parse(m).ok_or_else(|| {
                        format!("unknown method {m} (rigid, similarity, affine, non_rigid)")
                    })?,
                    None => patina_register::Method::Similarity,
                };
                let p = self.project.as_ref().ok_or("no project is open")?;
                let open = |id: &str| -> Result<Arc<dyn TileSource>, String> {
                    let r = block_on(p.store.get_slide(&p.id, &id.to_owned()))
                        .map_err(|e| e.to_string())?;
                    p.open_slide(&r.uri)
                };
                let (fs, ms) = (open(&fixed)?, open(&moving)?);
                let (store, project) = (p.store.clone(), p.id.clone());
                let mut opts = patina_register::Options {
                    method,
                    continue_anyway: args["continue_anyway"].as_bool() == Some(true),
                    ..Default::default()
                };
                if let Some(d) = args["non_rigid_dim"].as_u64() {
                    opts.non_rigid_dim = (d as usize).clamp(256, 4096);
                }
                let progress = Arc::new(patina_core::Progress::new());
                let watched = progress.clone();
                let job = Job::spawn(&self.ctx, move || {
                    patina_register::register_with(fs.as_ref(), ms.as_ref(), &opts, &watched)
                        .map_err(|e| e.to_string())
                });
                let now = self.ctx.input(|i| i.time);
                self.compare.job = Some(RegJob {
                    store,
                    project,
                    fixed: fixed.clone(),
                    moving: moving.clone(),
                    method,
                    job,
                    progress,
                    started: now,
                });
                let whose = self
                    .two_patients(&fixed, &moving)
                    .map_or_else(String::new, |[a, b]| {
                        format!(" They are of two patients, {a} and {b}.")
                    });
                self.notice = Some(Notice::progress(format!(
                    "Registering {} to {}…{whose}",
                    self.slide_name(&moving),
                    self.slide_name(&fixed)
                )));
                self.compare.last_run = json!({"state": "running", "fixed": fixed, "moving": moving, "method": method.name()});
                if let Some(both) = self.two_patients(&fixed, &moving) {
                    self.compare.last_run["different_patients"] = json!(both);
                }
                Ok(self.compare.last_run.clone())
            }
            #[cfg(not(target_arch = "wasm32"))]
            "status" => {
                let mut v = self.compare.last_run.clone();
                if let Some(j) = &self.compare.job {
                    v["fraction"] = j.progress.fraction().into();
                    v["message"] = j.progress.message().into();
                }
                Ok(v)
            }
            #[cfg(not(target_arch = "wasm32"))]
            "cancel" => {
                // Its thread ends by itself at the next tile or step, and
                // nothing takes its result.
                let j = (self.compare.job.take()).ok_or("no registration is running")?;
                j.progress.cancel();
                self.notice = Some(Notice::news("Registration cancelled"));
                self.compare.last_run = json!({"state": "cancelled", "fixed": j.fixed, "moving": j.moving, "method": j.method.name()});
                Ok(self.compare.last_run.clone())
            }
            #[cfg(not(target_arch = "wasm32"))]
            "landmark-add" => {
                let (fixed, moving) = self.fixed_moving(args)?;
                let f = point(&args["fixed_px"]).ok_or("give fixed_px: [x, y]")?;
                let m = point(&args["moving_px"]).ok_or("give moving_px: [x, y]")?;
                let mut rec = match args["registration"].as_str() {
                    Some(id) => self
                        .compare
                        .registration(id)
                        .cloned()
                        .ok_or(format!("no registration {id}"))?,
                    None => self.landmark_registration(&fixed, &moving),
                };
                only_landmarks(&rec)?;
                rec.landmarks.push(PointPair {
                    moving: [m.x, m.y],
                    fixed: [f.x, f.y],
                });
                self.refit_landmarks(rec)
            }
            #[cfg(not(target_arch = "wasm32"))]
            "landmark-remove" => {
                let id = args["registration"]
                    .as_str()
                    .ok_or("give a registration id")?;
                let i = args["index"].as_u64().ok_or("give the landmark index")? as usize;
                let mut rec = self
                    .compare
                    .registration(id)
                    .cloned()
                    .ok_or(format!("no registration {id}"))?;
                only_landmarks(&rec)?;
                if i >= rec.landmarks.len() {
                    return Err(format!(
                        "registration {id} has {} landmarks",
                        rec.landmarks.len()
                    ));
                }
                rec.landmarks.remove(i);
                if rec.landmarks.is_empty() {
                    let p = self.project.as_ref().ok_or("no project is open")?;
                    block_on(p.store.delete_registration(&p.id, &rec.id))
                        .map_err(|e| e.to_string())?;
                    self.refresh_registrations();
                    return Ok(json!({"deleted": id}));
                }
                self.refit_landmarks(rec)
            }
            "landmark-mode" => {
                let checks = args["check"].as_bool() == Some(true);
                // The same command again stops; the other one switches.
                let on = !self.compare.landmarks || self.compare.checks != checks;
                self.compare.landmarks = args["on"].as_bool().unwrap_or(on);
                self.compare.checks = checks;
                self.compare.pending_fixed = None;
                Ok(json!({
                    "landmark_mode": self.compare.landmarks,
                    "check_points": self.compare.landmarks && checks,
                }))
            }
            #[cfg(not(target_arch = "wasm32"))]
            "check-list" => {
                let (fixed, moving) = self.fixed_moving(args)?;
                self.refresh_registrations();
                Ok(self.checks_json(&fixed, &moving))
            }
            #[cfg(not(target_arch = "wasm32"))]
            "check-add" => {
                let (fixed, moving) = self.fixed_moving(args)?;
                let f = point(&args["fixed_px"]).ok_or("give fixed_px: [x, y]")?;
                let m = point(&args["moving_px"]).ok_or("give moving_px: [x, y]")?;
                let mut check = self.checks_between(&fixed, &moving);
                check.points.push(PointPair {
                    moving: [m.x, m.y],
                    fixed: [f.x, f.y],
                });
                self.save_checks(&check)
            }
            #[cfg(not(target_arch = "wasm32"))]
            "check-remove" => {
                let (fixed, moving) = self.fixed_moving(args)?;
                let i = args["index"].as_u64().ok_or("give the point's index")? as usize;
                let mut check = self.checks_between(&fixed, &moving);
                if i >= check.points.len() {
                    return Err(format!(
                        "these slides have {} check points",
                        check.points.len()
                    ));
                }
                check.points.remove(i);
                self.save_checks(&check)
            }
            "map-point" => {
                let mut side = |key: &str, pane: usize| match args[key].as_str() {
                    Some(t) => self.resolve_slide(t),
                    None => self
                        .pane_slide_id(pane)
                        .ok_or(format!("give {key}: no slide in pane {pane}")),
                };
                let (from, to) = (side("from", 0)?, side("to", 1)?);
                let p = point(&args["point_px"]).ok_or("give point_px: [x, y]")?;
                self.refresh_registrations();
                let path = self
                    .compare
                    .path(&from, &to)
                    .ok_or("these slides are not registered: run registration.run first")?;
                let q = path
                    .map(p)
                    .ok_or("the registration cannot be followed there")?;
                Ok(json!({
                    "from": from,
                    "to": to,
                    "point_px": [q.x, q.y],
                    "point_um": self.slide_um(&to).map(|u| [q.x * u, q.y * u]),
                    "registrations": path.ids(),
                    "status": path.status(),
                    "trust": path.trust(),
                    "error_um": path.error_um(),
                }))
            }
            #[cfg(not(target_arch = "wasm32"))]
            "import" => {
                let path = args["path"].as_str().ok_or("give a path")?;
                let (fixed, moving) = self.fixed_moving(args)?;
                let text = std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
                let format = args["format"]
                    .as_str()
                    .unwrap_or(if path.ends_with(".csv") {
                        "csv"
                    } else {
                        "json"
                    });
                match format {
                    "csv" if args["check"].as_bool() == Some(true) => {
                        let mut check = self.checks_between(&fixed, &moving);
                        check.points.extend(parse_landmark_csv(&text)?);
                        self.save_checks(&check)
                    }
                    "csv" => {
                        let mut rec = self.landmark_registration(&fixed, &moving);
                        rec.id = String::new();
                        rec.landmarks = parse_landmark_csv(&text)?;
                        let mut out = self.refit_landmarks(rec)?;
                        out["imported"] = json!(path);
                        Ok(out)
                    }
                    "json" => {
                        let v: Value =
                            serde_json::from_str(&text).map_err(|e| format!("{path}: {e}"))?;
                        let mut rec: RegistrationRecord = if v.get("transform").is_some() {
                            serde_json::from_value(v.clone()).map_err(|e| format!("{path}: {e}"))?
                        } else {
                            let transform: Transform = serde_json::from_value(v).map_err(|e| {
                                format!("{path}: not a Patina transform or registration: {e}")
                            })?;
                            RegistrationRecord {
                                transform,
                                ..self.landmark_registration(&fixed, &moving)
                            }
                        };
                        rec.id = String::new();
                        rec.fixed = fixed;
                        rec.moving = moving;
                        if !rec.method.starts_with("import") {
                            rec.method = format!("import:{}", rec.method);
                        }
                        let p = self.project.as_ref().ok_or("no project is open")?;
                        let saved = block_on(p.store.save_registration(&p.id, &rec))
                            .map_err(|e| e.to_string())?;
                        self.refresh_registrations();
                        Ok(json!({"registration": saved.id, "kind": saved.transform.kind()}))
                    }
                    other => Err(format!("unknown format {other} (csv, json)")),
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            "export" => {
                let id = args["registration"]
                    .as_str()
                    .ok_or("give a registration id")?;
                let path = args["path"].as_str().ok_or("give a path")?;
                let rec = self
                    .compare
                    .registration(id)
                    .ok_or(format!("no registration {id}"))?;
                let text = serde_json::to_string_pretty(rec).map_err(|e| e.to_string())?;
                std::fs::write(path, text).map_err(|e| format!("{path}: {e}"))?;
                Ok(json!({"written": path}))
            }
            "overlay" => {
                if args["remove"].as_bool() == Some(true) {
                    self.compare.overlay = None;
                    return Ok(self.compare_json());
                }
                if let Some(target) = args["slide"].as_str() {
                    let id = self.resolve_slide(target)?;
                    let base = self.pane_slide_id(0).ok_or("no slide in pane 0")?;
                    let (slide, saved) = self.load_slide(&id)?;
                    let map = match args["registration"].as_str() {
                        Some(r) => {
                            let rec = self
                                .compare
                                .registration(r)
                                .ok_or(format!("no registration {r}"))?;
                            SlideMap::Path(if rec.moving == id && rec.fixed == base {
                                RegPath::Forward(Box::new(rec.clone()))
                            } else if rec.fixed == id && rec.moving == base {
                                RegPath::Inverse(Box::new(rec.clone()))
                            } else {
                                return Err(format!(
                                    "registration {r} does not link this slide to pane 0's"
                                ));
                            })
                        }
                        // Without a registration they line up physically.
                        None => self.slide_map(
                            (&id, slide.info()),
                            (&base, self.pane_info(0).ok_or("no slide in pane 0")?),
                        ),
                    };
                    let reg = match &map {
                        SlideMap::Path(p) => Some(p.ids()).filter(|i| i.len() == 1),
                        SlideMap::Physical(_) | SlideMap::Turned(..) => None,
                    }
                    .map(|mut i| i.remove(0));
                    let renderer = self.new_renderer()?;
                    self.compare.overlay = Some(Overlay {
                        slide_id: id,
                        slide,
                        renderer,
                        map,
                        registration: reg,
                        opacity: 0.5,
                        visible: true,
                        adjust: saved.map_or(DisplayAdjust::IDENTITY, |d| d.adjust.clamped()),
                        filter: String::new(),
                        unfolded: true,
                    });
                }
                let ov = self
                    .compare
                    .overlay
                    .as_mut()
                    .ok_or("no overlay: give a slide")?;
                if let Some(o) = args["opacity"].as_f64() {
                    ov.opacity = o.clamp(0.0, 1.0) as f32;
                }
                if let Some(v) = args["visible"].as_bool() {
                    ov.visible = v;
                }
                Ok(self.compare_json())
            }
            "lens" => {
                if args["off"].as_bool() == Some(true) {
                    self.compare.lens = None;
                    return Ok(self.compare_json());
                }
                let second = self.lens_partner(0).is_some();
                let mut lens = self.compare.lens.unwrap_or(Lens {
                    mode: if second {
                        LensMode::Registered
                    } else {
                        LensMode::Magnifier
                    },
                    radius: 120.0,
                    magnification: 3.0,
                    pinned: None,
                });
                if let Some(m) = args["mode"].as_str() {
                    lens.mode = LensMode::parse(m).ok_or_else(|| {
                        format!("unknown lens mode {m} (registered, split, magnifier)")
                    })?;
                }
                if matches!(lens.mode, LensMode::Registered | LensMode::Split) && !second {
                    return Err(
                        "the lens shows a second slide: open one beside this one first".into(),
                    );
                }
                if let Some(r) = args["radius"].as_f64() {
                    lens.radius = r.clamp(20.0, 600.0) as f32;
                }
                if let Some(m) = args["magnification"].as_f64() {
                    lens.magnification = m.clamp(1.0, 16.0);
                }
                if args.get("at").is_some() {
                    let k = Self::pane_index(args, 0);
                    if self.pane_info(k).is_none() {
                        return Err(format!("no slide in pane {k}"));
                    }
                    lens.pinned = point(&args["at"]).map(|p| (k, p));
                } else if args.get("pane").is_some_and(|p| !p.is_null()) {
                    return Err("pane says where `at` is: give both".into());
                }
                self.compare.lens = Some(lens);
                Ok(self.compare_json())
            }
            #[cfg(not(target_arch = "wasm32"))]
            "review" | "worklist" | "picture" | "show" => self.alignments_op(op, args),
            #[cfg(target_arch = "wasm32")]
            "run" | "status" | "review" | "worklist" | "picture" | "show" | "landmark-add"
            | "landmark-remove" | "check-list" | "check-add" | "check-remove" | "import"
            | "export" => Err("registration is not available in the browser build yet".into()),
            other => Err(format!("unknown compare operation {other}")),
        }
    }
}

/// Fitting landmarks replaces the transform, so only a landmark alignment
/// may take or lose one.
#[cfg(not(target_arch = "wasm32"))]
fn only_landmarks(r: &RegistrationRecord) -> Result<(), String> {
    if r.method == "landmarks" {
        return Ok(());
    }
    Err(format!(
        "registration {} was not made from landmarks, and fitting to them would replace its \
         transform. To measure it use registration.add-check-point; to start a landmark \
         registration leave out `registration`",
        r.id
    ))
}

/// Landmarks from `moving_x,moving_y,fixed_x,fixed_y` rows (level-0
/// pixels), with or without a header.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
fn parse_landmark_csv(text: &str) -> Result<Vec<PointPair>, String> {
    let mut out = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let v: Vec<f64> = line
            .split(',')
            .filter_map(|s| s.trim().parse().ok())
            .collect();
        match v.len() {
            4 => out.push(PointPair {
                moving: [v[0], v[1]],
                fixed: [v[2], v[3]],
            }),
            0 if i == 0 => {}
            _ if line.trim().is_empty() => {}
            _ => {
                return Err(format!(
                    "line {}: expected moving_x,moving_y,fixed_x,fixed_y",
                    i + 1
                ));
            }
        }
    }
    if out.is_empty() {
        return Err("no landmark rows".into());
    }
    Ok(out)
}

impl Compare for State {
    fn compare_state(&self) -> Value {
        let mut v = self.compare_json();
        let display = |w: OnCanvas| {
            self.on_canvas(w)
                .map(|s| display_json(s, self.shown_adjust(w)))
        };
        if let Some(panes) = v["panes"].as_array_mut() {
            for (k, p) in panes.iter_mut().enumerate() {
                p["display"] = json!(display(OnCanvas::Pane(k)));
            }
        }
        if v["overlay"].is_object() {
            v["overlay"]["display"] = json!(display(OnCanvas::Overlay));
        }
        v
    }

    fn compare_op(&mut self, op: &str, args: &Value) -> CommandResult {
        self.compare_op_inner(op, args)
    }
}

/// What the main canvas needs to know after drawing the extra panes.
pub(super) struct PanesFrame {
    pub loaded: bool,
}

impl ViewerApp {
    /// Pane 0's rect, and pane 0's input response, for the canvas.
    pub(super) fn compare_layout(&mut self, full: ERect) -> Vec<ERect> {
        let rects = self.state.compare.layout(full);
        self.state.compare.rects.clone_from(&rects);
        rects
    }

    /// Draw the registered overlay over pane 0, right after its tiles.
    pub(super) fn compare_paint_overlay(
        &mut self,
        painter: &egui::Painter,
        screen_e: ERect,
    ) -> bool {
        let st = &mut self.state;
        st.sync_overlay_display();
        let (Some(s), Some(ov)) = (&st.slide, &mut st.compare.overlay) else {
            return true;
        };
        if !ov.visible {
            return true;
        }
        let Some(vp) = s.viewport else { return true };
        pump(&mut ov.slide, &mut ov.renderer, &st.ctx, st.frame);
        let (wanted, loaded) = paint_mapped(
            &ov.slide,
            &mut ov.renderer,
            &ov.map,
            painter,
            screen_e,
            &vp,
            st.ppp,
            st.frame,
            ov.adjust,
            ov.opacity,
            MeshClip::None,
        );
        want(&ov.slide, &ov.renderer, wanted, false);
        loaded
    }

    /// The shared cursor and landmarks over pane 0, after annotations.
    pub(super) fn compare_paint_pane0_extras(&mut self, painter: &egui::Painter, screen_e: ERect) {
        let st = &mut self.state;
        let Some(vp) = st.slide.as_ref().and_then(|s| s.viewport) else {
            return;
        };
        // Landmarks of the registration between pane 0 and pane 1.
        draw_landmarks(st, painter, 0, &vp, screen_e);
        if let Some((k, q)) = st.compare.hover
            && k != 0
            && st.compare.shared_cursor
            && let Some(p) = st.link_map(k, 0, q)
        {
            let sp = vp.slide_to_screen(p, to_rect(screen_e));
            draw_cursor(painter, Pos2::new(sp.x as f32, sp.y as f32));
        }
    }

    /// Draw panes 1.. and handle their input. Runs after pane 0.
    pub(super) fn compare_paint_panes(
        &mut self,
        ui: &mut egui::Ui,
        rects: &[ERect],
        pane0_response: &egui::Response,
        pane0_bar: Option<ERect>,
    ) -> PanesFrame {
        let ctx = ui.ctx().clone();
        let mut loaded = true;
        let hover = ctx.input(|i| i.pointer.hover_pos());
        let st = &mut self.state;
        // Pane 0 drives when the pointer is over it.
        let mut driver = None;
        if pane0_response.hovered() {
            driver = Some(0);
            if let (Some(h), Some(vp)) = (hover, st.slide.as_ref().and_then(|s| s.viewport)) {
                st.compare.hover = Some((0, vp.screen_to_slide(to_vec(h), to_rect(rects[0]))));
            }
        }
        // Landmark clicks in pane 0 set the fixed point.
        if st.compare.landmarks
            && pane0_response.clicked()
            && let (Some(p), Some(vp)) = (
                pane0_response.interact_pointer_pos(),
                st.slide.as_ref().and_then(|s| s.viewport),
            )
        {
            st.compare.pending_fixed = Some(vp.screen_to_slide(to_vec(p), to_rect(rects[0])));
        }
        if rects.len() > 1 && pane0_response.is_pointer_button_down_on() {
            st.compare.active = 0;
        }
        if rects.len() > 1 {
            paint_header(st, &ui.painter_at(rects[0]), rects[0], 0);
        }
        self.pending
            .extend(dropped_slide(pane0_response, &ui.painter_at(rects[0]), 0));
        let has_project = st.project.is_some();
        let mut bars = vec![None; rects.len()];
        bars[0] = pane0_bar;
        for (k, rect) in rects.iter().enumerate().skip(1) {
            let turn = st.pane_turn(k);
            let id = ui.scope_id().with(("compare-pane", k));
            let response = ui.interact(*rect, id, Sense::click_and_drag());
            let painter = ui.painter_at(*rect);
            painter.rect_filled(*rect, 0.0, crate::theme::tokens::BG_CANVAS);
            let screen = to_rect(*rect);
            self.pending.extend(dropped_slide(&response, &painter, k));
            let Some(Some(pane)) = st.compare.panes.get_mut(k - 1) else {
                // Where the card with the slides is put away, or there is no
                // project to have any, the pane leads there.
                // The web page has its own list beside the canvas.
                let listed = st.shell || st.slides_listed();
                painter.text(
                    rect.center() - EVec2::new(0.0, if listed { 0.0 } else { 24.0 }),
                    egui::Align2::CENTER_CENTER,
                    match (has_project, listed) {
                        (true, true) if st.shell => "Drag a slide here",
                        (true, true) => "Click a slide in the list, or drag one here",
                        (true, false) => "No slide here yet",
                        _ => "Open a project to compare its slides",
                    },
                    egui::FontId::proportional(14.0),
                    crate::theme::tokens::TEXT_WEAK,
                );
                if has_project && !listed {
                    let size = EVec2::new(130.0, 28.0);
                    let at = ERect::from_center_size(rect.center() + EVec2::new(0.0, 8.0), size);
                    let button = egui::Button::new("Choose a slide…");
                    if ui.put(at, button).clicked() {
                        // Also out of Review, whose card has no slides.
                        self.pending
                            .push(("view.mode", json!({ "mode": "compare" })));
                    }
                }
                continue;
            };
            pump(&mut pane.slide, &mut pane.renderer, &ctx, st.frame);
            let info = pane.slide.info().clone();
            let mut vp = *pane
                .slide
                .viewport
                .get_or_insert_with(|| Viewport::fit(&info, screen));
            // The viewport knows nothing of the turn: what the pointer does
            // is turned back for it.
            let moved = |d: EVec2| {
                let d = Vec2::new(f64::from(d.x), f64::from(d.y));
                turn.map_or(d, |t| t.undo(d))
            };
            let under = |p: Pos2| unturned(turn, to_vec(p), screen);
            if response.dragged() {
                vp.pan_by_screen(moved(response.drag_delta()));
            }
            let held = still_held(&ctx, &response);
            if let Some(d) = held {
                vp.pan_by_screen(moved(d));
            }
            if response.hovered() || held.is_some() {
                driver = Some(k);
                let (scroll, pinch) = ctx.input(|i| (i.smooth_scroll_delta(), i.zoom_delta()));
                let scroll = if st.slide_scroll == Some(patina_api::SlideScroll::Move) {
                    vp.pan_by_screen(moved(scroll));
                    0.0
                } else {
                    scroll.y
                };
                let factor = (f64::from(scroll) * 0.002).exp() * f64::from(pinch);
                if (factor - 1.0).abs() > 1e-6 {
                    let anchor = hover.map_or(screen.center(), under);
                    vp.zoom_at(anchor, factor, &info, screen);
                }
                if let Some(h) = hover {
                    st.compare.hover = Some((k, vp.screen_to_slide(under(h), screen)));
                }
            }
            if response.double_clicked() {
                let anchor = response
                    .interact_pointer_pos()
                    .map_or(screen.center(), under);
                vp.zoom_at(anchor, 2.0, &info, screen);
            }
            vp.clamp_to_slide(&info);
            pane.slide.viewport = Some(vp);
            if response.is_pointer_button_down_on() {
                st.compare.active = k;
            }
            let (wanted, has_all) = if let Some(t) = turn {
                paint_mapped(
                    &pane.slide,
                    &mut pane.renderer,
                    &SlideMap::Path(RegPath::Same).turned(turn),
                    &painter,
                    *rect,
                    &t.view(&vp),
                    st.ppp,
                    st.frame,
                    pane.adjust,
                    1.0,
                    MeshClip::None,
                )
            } else {
                let plan = plan_tiles(
                    &pane.slide,
                    &mut pane.renderer,
                    &vp,
                    screen,
                    st.ppp,
                    st.frame,
                );
                let quads: Vec<(TileKey, ERect)> =
                    plan.draw.iter().map(|(k, r)| (*k, to_erect(*r))).collect();
                painter.add(pane.renderer.paint_callback(*rect, &quads, pane.adjust));
                pane.renderer
                    .evict(MAX_TEXTURES, |key| key.level == info.coarsest_level());
                (plan.wanted, plan.loaded)
            };
            pane.slide.channels_loading = wanted
                .iter()
                .any(|k| pane.renderer.missing_channels(k).is_some());
            want(&pane.slide, &pane.renderer, wanted, false);
            loaded &= has_all;
            // Above the zoom bar where a small pane has both along its foot.
            let mut foot = *rect;
            if k == rects.len() - 1 && rect.width() < 360.0 {
                foot.max.y -= workspace::ZOOM_ROOM;
            }
            bars[k] = draw_scale_bar(&painter, foot, &info, &vp);
            paint_header(st, &painter, *rect, k);
            // Landmark clicks here complete a pair.
            if st.compare.landmarks
                && response.clicked()
                && let Some(p) = response.interact_pointer_pos()
            {
                let mv = vp.screen_to_slide(unturned(turn, to_vec(p), screen), screen);
                match st.compare.pending_fixed.take() {
                    Some(fx) => {
                        let moving = st.pane_slide_id(k).unwrap_or_default();
                        let args = json!({
                            "moving": moving,
                            "fixed_px": [fx.x, fx.y],
                            "moving_px": [mv.x, mv.y],
                        });
                        let add = if st.compare.checks {
                            "registration.add-check-point"
                        } else {
                            "registration.add-landmark"
                        };
                        self.pending.push((add, args));
                    }
                    None => {
                        st.notice = Some(Notice::news(
                            "Click the point on the first slide, then the same point here.",
                        ));
                    }
                }
            }
            draw_landmarks(st, &painter, k, &vp, *rect);
            if let Some((h, q)) = st.compare.hover
                && h != k
                && st.compare.shared_cursor
                && let Some(p) = st.link_map(h, k, q)
            {
                let sp = turned(turn, vp.slide_to_screen(p, screen), screen);
                draw_cursor(&painter, Pos2::new(sp.x as f32, sp.y as f32));
            }
        }
        if let Some(d) = driver {
            st.compare.driver = d;
        }
        let d = st.compare.driver.min(st.compare.pane_count() - 1);
        st.sync_panes(d);
        loaded &= paint_lens(st, ui, rects, &bars, hover);
        // Which pane the display keys and menus act on.
        let active = st.active_pane();
        if st.compare.panes.iter().any(Option::is_some)
            && let Some(rect) = rects.get(active)
        {
            ui.painter_at(*rect).rect_stroke(
                *rect,
                0.0,
                egui::Stroke::new(1.5, crate::theme::tokens::ACCENT),
                egui::StrokeKind::Inside,
            );
        }
        PanesFrame {
            loaded: loaded && !st.compare.busy(),
        }
    }
}

/// The lens, over the pane it is pinned in or the one under the pointer:
/// a circle showing the other slide (or the pane's own, magnified) at the
/// matching place. Runs after every pane has asked for its tiles, so the
/// lens's come after them. Returns false while its tiles load.
///
/// `bars` are the panes' scale bars, which its caption keeps clear of.
fn paint_lens(
    st: &mut State,
    ui: &egui::Ui,
    rects: &[ERect],
    bars: &[Option<ERect>],
    hover: Option<Pos2>,
) -> bool {
    let Some(lens) = st.compare.lens else {
        return true;
    };
    let host = match lens.pinned {
        Some((k, _)) => k,
        None => match hover.and_then(|h| rects.iter().position(|r| r.contains(h))) {
            Some(k) => k,
            None => return true,
        },
    };
    let (Some(&screen_e), Some(vp)) = (rects.get(host), st.pane_viewport(host)) else {
        return true;
    };
    let screen = to_rect(screen_e);
    // Over a turned pane the lens is turned with it.
    let turn = st.pane_turn(host);
    let vp = turn.map_or(vp, |t| t.view(&vp));
    let centre = match (lens.pinned, hover) {
        (Some((_, p)), _) => {
            let sp = vp.slide_to_screen(turn.map_or(p, |t| t.apply(p)), screen);
            Pos2::new(sp.x as f32, sp.y as f32)
        }
        (None, Some(h)) => h,
        (None, None) => return true,
    };
    let painter = &ui.painter_at(screen_e);
    let radius = lens.radius;
    let circle = MeshClip::Circle {
        center: centre,
        radius,
    };
    let mut partner_label = (String::new(), String::new(), false);
    let (source, map, clip, view) = match lens.mode {
        LensMode::Registered | LensMode::Split => {
            let Some((w, map)) = st.lens_partner(host) else {
                return true;
            };
            let name = st.name_on_canvas(w);
            partner_label = (name.unwrap_or_default(), map.trust(), map.failed());
            let clip = if lens.mode == LensMode::Split {
                MeshClip::RightHalf {
                    center: centre,
                    radius,
                }
            } else {
                circle
            };
            (w, map, clip, vp)
        }
        LensMode::Magnifier => {
            // The pane's own slide, magnified about the lens's centre.
            let c = vp.screen_to_slide(to_vec(centre), screen);
            let mid = screen.center();
            let zoom = vp.zoom * lens.magnification;
            let view = Viewport {
                center: Vec2::new(
                    c.x + (mid.x - f64::from(centre.x)) / zoom,
                    c.y + (mid.y - f64::from(centre.y)) / zoom,
                ),
                zoom,
            };
            (
                OnCanvas::Pane(host),
                SlideMap::Path(RegPath::Same),
                circle,
                view,
            )
        }
    };
    if source == OnCanvas::Overlay {
        st.sync_overlay_display();
    }
    // A hidden overlay is drawn by nothing else, so its tiles are read here.
    let alone =
        source == OnCanvas::Overlay && st.compare.overlay.as_ref().is_some_and(|o| !o.visible);
    let (ctx, ppp, frame) = (st.ctx.clone(), st.ppp, st.frame);
    let Some((s, renderer, adjust)) = st.shown_parts(source) else {
        return true;
    };
    let adjust = *adjust;
    if alone {
        pump(s, renderer, &ctx, frame);
    }
    // Beyond the other slide's edge the lens is empty, not this pane's own.
    let arc: Vec<Pos2> = match clip {
        MeshClip::RightHalf { .. } => (0..=48)
            .map(|i| (i as f32 / 48.0 - 0.5) * std::f32::consts::PI)
            .map(|a| centre + radius * EVec2::angled(a))
            .collect(),
        _ => crate::render::circle_polygon(centre, radius, 96),
    };
    painter.add(egui::Shape::convex_polygon(
        arc,
        crate::theme::tokens::BG_CANVAS,
        egui::Stroke::NONE,
    ));
    let map = map.turned(turn);
    let (wanted, loaded) = paint_mapped(
        s, renderer, &map, painter, screen_e, &view, ppp, frame, adjust, 1.0, clip,
    );
    want(s, renderer, wanted, !alone);
    // Rim and label: what the lens shows and how far to trust it.
    let rim = if partner_label.2 {
        crate::theme::tokens::ERROR
    } else {
        Color32::from_rgb(255, 210, 80)
    };
    painter.circle_stroke(centre, radius, egui::Stroke::new(2.0, rim));
    if lens.mode == LensMode::Split {
        painter.line_segment(
            [
                centre - EVec2::new(0.0, radius),
                centre + EVec2::new(0.0, radius),
            ],
            egui::Stroke::new(1.5, rim),
        );
    }
    let label = match lens.mode {
        LensMode::Magnifier => format!("{:.0}×", lens.magnification),
        _ => format!("{}\n{}", partner_label.0, partner_label.1),
    };
    let pos = centre + EVec2::new(0.0, radius + 4.0);
    let width = (screen_e.width() - 14.0).max(0.0);
    let galley = painter.layout(
        label,
        egui::FontId::proportional(13.0),
        Color32::WHITE,
        width,
    );
    let mut bg = ERect::from_center_size(
        pos + EVec2::new(0.0, galley.size().y / 2.0 + 2.0),
        galley.size() + EVec2::splat(6.0),
    );
    // Keep the label inside the pane.
    let shift_x =
        (screen_e.min.x + 4.0 - bg.min.x).max(0.0) - (bg.max.x - screen_e.max.x + 4.0).max(0.0);
    let shift_y = -(bg.max.y - screen_e.max.y + 4.0).max(0.0);
    bg = bg.translate(EVec2::new(shift_x, shift_y));
    // Above the lens instead where it would cover the scale bar, or just
    // above the bar where there is no room for that.
    if let Some(bar) = bars.get(host).copied().flatten()
        && bg.intersects(bar)
    {
        let above = centre.y - radius - 6.0;
        let foot = if above - bg.height() >= screen_e.min.y + 4.0 {
            above
        } else {
            bar.min.y - 4.0
        };
        bg = bg.translate(EVec2::new(0.0, foot - bg.max.y));
    }
    painter.rect_filled(bg, 3.0, Color32::from_black_alpha(170));
    painter.galley(bg.min + EVec2::splat(3.0), galley, Color32::WHITE);
    loaded
}

/// What a finished registration tells the person. A self-check, not a
/// validation: never finer than it can measure (N31), and no distance
/// without a check that supports it. One that needs checking stays up, and
/// says where to look (#982).
#[cfg(not(target_arch = "wasm32"))]
fn outcome(pair: &str, reg: &patina_register::Registration) -> Notice {
    let unit = if reg.error_unit == "um" { "µm" } else { "px" };
    let places = format!(
        "{} of {} places in the tissue",
        reg.check.patches.len(),
        reg.check.sampled
    );
    let rigid_kept = reg.method == patina_register::Method::NonRigid
        && reg.status != RegistrationStatus::Failed
        && reg.transform.kind() != "warp";
    let bend = if rigid_kept {
        ". Deformable registration did not clearly bring the nuclei closer, so the rigid result was kept"
    } else {
        ""
    };
    let text = match (reg.status, reg.error) {
        (RegistrationStatus::Failed, _) => format!(
            "Registration failed: could not match {pair}. The result is a rough guess \
             only: see it in Compare > Check registrations…, and place landmarks to register them"
        ),
        (_, Some(e)) if e <= reg.resolution * 1.001 => format!(
            "Registered {pair}: off by at most {e:.2} {unit} in at least half the tissue, the \
             finest this check can measure ({places} matched)"
        ),
        (_, Some(e)) => format!(
            "Registered {pair}: off by at most {e:.2} {unit} in at least half the tissue{}, \
             by a self-check that matched {places}",
            reg.error_p90
                .map_or_else(String::new, |p| format!(" and {p:.2} in 90% of it"))
        ),
        // The places counted were matched before the warp, so they say
        // nothing about it.
        _ if reg.transform.kind() == "warp" => bent_notice(pair),
        _ => format!(
            "Registered {pair}, not verified: only {places} could be matched to check it. \
             Compare > Check registrations… shows how well they fit"
        ),
    };
    let kind = match reg.status {
        RegistrationStatus::Failed => Kind::Error,
        RegistrationStatus::NotVerified => Kind::Check,
        RegistrationStatus::Verified => Kind::News,
    };
    Notice {
        text: text + bend,
        kind,
    }
}

/// What a deformable result says once saved. The error before it is left
/// out: it reads as the result's own, which nothing has measured.
#[cfg(not(target_arch = "wasm32"))]
fn bent_notice(pair: &str) -> String {
    format!(
        "Registered {pair} and warped it where that brought the nuclei closer. Not verified: some \
         places may still be well off. Look it over in Compare > Check registrations…, or place \
         check points to measure it"
    )
}

/// The command for a slide let go over pane `k`, which has a frame while one
/// is held there.
fn dropped_slide(
    pane: &egui::Response,
    painter: &egui::Painter,
    k: usize,
) -> Option<(&'static str, Value)> {
    if pane
        .dnd_hover_payload::<crate::nav::DraggedSlide>()
        .is_some()
    {
        painter.rect_stroke(
            pane.rect.shrink(2.0),
            4.0,
            egui::Stroke::new(2.0, crate::theme::tokens::ACCENT),
            egui::StrokeKind::Inside,
        );
    }
    let d = pane.dnd_release_payload::<crate::nav::DraggedSlide>()?;
    Some(("compare.open", json!({ "pane": k, "slide": d.id })))
}

/// Which slide a pane shows and how it moves, in its top left corner.
fn paint_header(st: &State, painter: &egui::Painter, rect: ERect, k: usize) {
    let (bg, galley) = header(st, painter, rect, k);
    painter.rect_filled(bg, 3.0, Color32::from_black_alpha(160));
    painter.galley(bg.min + EVec2::splat(3.0), galley, Color32::WHITE);
}

/// Where the first pane's own words end, so that nothing else is drawn on
/// them. None when it is the only pane.
pub(crate) fn header_bottom(st: &State, painter: &egui::Painter, rect: ERect) -> Option<f32> {
    (st.compare.pane_count() > 1).then(|| header(st, painter, rect, 0).0.bottom())
}

fn header(
    st: &State,
    painter: &egui::Painter,
    rect: ERect,
    k: usize,
) -> (ERect, std::sync::Arc<egui::Galley>) {
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = (rect.width() - 18.0).max(0.0);
    let plain = egui::TextFormat::simple(egui::FontId::proportional(12.0), Color32::WHITE);
    // Whose slide it is stands out: two patients' slides look alike.
    let mut whose = egui::TextFormat::simple(egui::FontId::proportional(15.0), Color32::BLACK);
    whose.background = crate::theme::tokens::WARNING;
    for (i, line) in pane_header(st, k).lines().enumerate() {
        if i > 0 {
            job.append("\n", 0.0, plain.clone());
        }
        let other = line.ends_with(TWO_PATIENTS);
        job.append(line, 0.0, if other { &whose } else { &plain }.clone());
    }
    let galley = painter.layout_job(job);
    let bg = ERect::from_min_size(
        rect.min + EVec2::splat(6.0),
        galley.size() + EVec2::splat(6.0),
    );
    (bg, galley)
}

/// How the ids start of registrations that are only in the app, not in the
/// project's store.
const GIVEN: &str = "given-";

/// Ends the line that says whose slide a pane shows, when the panes show
/// slides of more than one patient.
const TWO_PATIENTS: &str = " (different patients)";

/// Said on a slide that ends before the position the linked one shows.
const NOTHING_THERE: &str = "This slide does not reach the other's position";

fn pane_header(st: &State, k: usize) -> String {
    let name = st.name_on_canvas(OnCanvas::Pane(k)).unwrap_or_default();
    let c = &st.compare;
    let mut name = format!("{}: {name}", c.place(k));
    // Slides of two patients say whose they are.
    if let Some(case) = st.pane_case(k)
        && (0..c.pane_count())
            .filter_map(|k| st.pane_case(k))
            .any(|x| x != case)
    {
        // Some catalogs have no patient, only the slide's name in its place.
        let slide = st.name_on_canvas(OnCanvas::Pane(k));
        let whose = if slide.is_some_and(|n| n.trim() == case) {
            "Another patient".to_owned()
        } else {
            format!("Patient {case}")
        };
        name = format!("{name}\n{whose}{TWO_PATIENTS}");
    }
    // How they move belongs to the others: they follow the first.
    if k == 0 {
        return match st.pane_ran_out(0) {
            true => format!("{name}\n{NOTHING_THERE}"),
            false => name,
        };
    }
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(j) = &c.job
        && st.pane_slide_id(k).as_deref() == Some(j.moving.as_str())
    {
        return format!("{name}\n{}", j.doing());
    }
    let ran_out = st.ran_out(k).map(|at| match at {
        0 if c.pane_count() > 2 => "The main slide does not reach this position",
        0 => "The other slide does not reach this position",
        _ => NOTHING_THERE,
    });
    let link = match c.link {
        LinkMode::Registered => {
            let path = st
                .pane_slide_id(0)
                .zip(st.pane_slide_id(k))
                .and_then(|(a, b)| c.path(&a, &b));
            path.as_ref().map_or_else(
                || "Not registered yet, moves by position".to_owned(),
                RegPath::says,
            )
        }
        // Said only while they do move together: the card has the rest.
        LinkMode::Off => return name,
        LinkMode::Screen => "Moves the same way".into(),
        LinkMode::Physical if ran_out.is_some() => String::new(),
        LinkMode::Physical => "Moves to the same position".into(),
        LinkMode::Offset => "Moves along, keeping its offset".into(),
    };
    let lines = [Some(&*link).filter(|l| !l.is_empty()), ran_out];
    lines
        .into_iter()
        .flatten()
        .fold(name, |all, line| format!("{all}\n{line}"))
}

fn draw_cursor(painter: &egui::Painter, p: Pos2) {
    let s = egui::Stroke::new(1.5, Color32::from_rgb(80, 220, 255));
    painter.line_segment([p - EVec2::new(10.0, 0.0), p + EVec2::new(10.0, 0.0)], s);
    painter.line_segment([p - EVec2::new(0.0, 10.0), p + EVec2::new(0.0, 10.0)], s);
}

/// Numbered landmark markers in pane `k` (pane 0 shows fixed points, the
/// others their moving points), with the pending fixed point.
fn draw_landmarks(st: &State, painter: &egui::Painter, k: usize, vp: &Viewport, rect: ERect) {
    if !st.compare.landmarks {
        return;
    }
    let screen = to_rect(rect);
    let Some(base) = st.pane_slide_id(0) else {
        return;
    };
    let turn = st.pane_turn(k);
    let colour = Color32::from_rgb(255, 120, 200);
    let check_colour = Color32::from_rgb(120, 230, 120);
    let mark = |p: [f64; 2], label: String, colour: Color32| {
        let sp = vp.slide_to_screen(Vec2::new(p[0], p[1]), screen);
        let sp = turned(turn, sp, screen);
        let c = Pos2::new(sp.x as f32, sp.y as f32);
        painter.circle_stroke(
            c,
            7.5,
            egui::Stroke::new(1.0, Color32::from_black_alpha(160)),
        );
        painter.circle_stroke(c, 6.0, egui::Stroke::new(2.0, colour));
        let text = painter.layout_no_wrap(label, egui::FontId::proportional(12.0), colour);
        // To the right of its point, or to the left near the pane's edge.
        let size = text.size() + EVec2::splat(4.0);
        let left = if c.x + 8.0 + size.x > rect.max.x {
            c.x - 8.0 - size.x
        } else {
            c.x + 8.0
        };
        let bg = ERect::from_min_size(Pos2::new(left, c.y - 6.0 - size.y), size);
        painter.rect_filled(bg, 3.0, Color32::from_black_alpha(170));
        painter.galley(bg.min + EVec2::splat(2.0), text, colour);
    };
    for r in st
        .compare
        .registrations
        .iter()
        .filter(|r| r.fixed == base && r.method == "landmarks")
    {
        let residuals = r.details["residuals_um"].as_array();
        for (i, lm) in r.landmarks.iter().enumerate() {
            let res = residuals.and_then(|a| a.get(i)).and_then(Value::as_f64);
            let label = match res {
                Some(e) => format!("{} ({e:.1} µm)", i + 1),
                None => format!("{}", i + 1),
            };
            if k == 0 {
                mark(lm.fixed, label, colour);
            } else if st.pane_slide_id(k).as_deref() == Some(r.moving.as_str()) {
                mark(lm.moving, label, colour);
            }
        }
    }
    // Check points, with how far off the alignment in use is at each.
    for c in &st.compare.check_points {
        let other = if c.fixed == base {
            &c.moving
        } else if c.moving == base {
            &c.fixed
        } else {
            continue;
        };
        if k != 0 && st.pane_slide_id(k).as_ref() != Some(other) {
            continue;
        }
        let path = st.compare.path(other, &base);
        let errors = path.as_ref().and_then(|p| match p {
            RegPath::Forward(r) | RegPath::Inverse(r) => {
                r.details["check_points"]["errors_um"].as_array()
            }
            _ => None,
        });
        for (i, p) in c.clone().towards(&base).points.iter().enumerate() {
            let label = match errors.and_then(|e| e.get(i)).and_then(Value::as_f64) {
                Some(e) => format!("Check {} ({e:.1} µm)", i + 1),
                None => format!("Check {}", i + 1),
            };
            mark(if k == 0 { p.fixed } else { p.moving }, label, check_colour);
        }
    }
    if k == 0
        && let Some(p) = st.compare.pending_fixed
    {
        let c = if st.compare.checks {
            check_colour
        } else {
            colour
        };
        mark([p.x, p.y], "?".into(), c);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A good bend used to be given with the error from before it.
    #[test]
    fn a_bent_result_says_it_is_not_verified() {
        assert!(bent_notice("a onto b").contains("Not verified"));
    }

    /// A failed run never stands in for a good one, however new it is, and
    /// whichever way round either was made.
    /// A slide turned on the glass, or scanned face down, is shown the way
    /// its registration says; one that is only moved or stretched is not
    /// turned.
    #[test]
    fn a_pane_is_turned_as_its_registration_says() {
        let of = |m: [f64; 4]| {
            Turn::of(
                move |p| {
                    Some(Vec2::new(
                        m[0] * p.x + m[1] * p.y + 70.0,
                        m[2] * p.x + m[3] * p.y,
                    ))
                },
                Vec2::new(500.0, 300.0),
                100.0,
            )
        };
        let close = |a: Vec2, x: f64, y: f64| (a.x - x).abs() < 1e-9 && (a.y - y).abs() < 1e-9;
        assert_eq!(of([2.0, 0.0, 0.0, 2.1]), None);
        let quarter = of([0.0, -0.5, 0.5, 0.0]).unwrap();
        assert!(close(quarter.apply(Vec2::new(1.0, 0.0)), 0.0, 1.0));
        assert_eq!(quarter.degrees(), 90.0);
        let mirrored = of([-1.0, 0.0, 0.0, 1.0]).unwrap();
        assert!(close(mirrored.apply(Vec2::new(3.0, 4.0)), -3.0, 4.0));
        for t in [quarter, mirrored] {
            assert!(close(t.undo(t.apply(Vec2::new(3.0, 4.0))), 3.0, 4.0));
        }
    }

    #[test]
    fn a_failed_registration_never_beats_a_good_one() {
        let reg = |id: &str, moving: &str, fixed: &str, status: &str, at: &str| {
            serde_json::from_value::<RegistrationRecord>(json!({
                "id": id, "fixed": fixed, "moving": moving, "method": "similarity",
                "transform": patina_core::Transform::affine([1.0, 0.0, 0.0, 0.0, 1.0, 0.0]),
                "error_um": 0.0, "details": {"status": status}, "updated_at": at,
            }))
            .unwrap()
        };
        let mut c = CompareState {
            registrations: vec![
                reg("old", "a", "b", "not_verified", "2026-01-01"),
                reg("new", "a", "b", "not_verified", "2026-01-02"),
                reg("bad", "a", "b", "failed", "2026-01-03"),
            ],
            ..Default::default()
        };
        let used = |c: &CompareState| {
            let p = c.path("a", "b").unwrap();
            (p.records().next().unwrap().id.clone(), p.error_um())
        };
        assert_eq!(used(&c), ("new".to_owned(), None));
        // Only the other way round is good.
        c.registrations = vec![
            reg("bad", "a", "b", "failed", "2026-01-03"),
            reg("back", "b", "a", "verified", "2026-01-01"),
        ];
        assert_eq!(used(&c).0, "back");
        // Nothing better: shown, and called what it is.
        c.registrations.truncate(1);
        assert_eq!(used(&c), ("bad".to_owned(), None));
        assert!(c.path("a", "b").unwrap().trust().contains("failed"));
        // And never registered in the same breath (#1027).
        let says = c.path("a", "b").unwrap().says();
        assert_eq!(says, "Registration failed, a rough guess only");
        c.registrations = vec![reg("new", "a", "b", "not_verified", "2026-01-02")];
        assert!(c.path("a", "b").unwrap().says().starts_with("Registered, "));
    }

    /// #982: the end of a registration says how it went, for each outcome,
    /// and one that needs checking stays up and says where to look.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn the_end_of_a_registration_is_said() {
        let end_of = |method: &str, status: &str, error: Option<f64>, before_warp: Option<f64>| {
            let reg: patina_register::Registration = serde_json::from_value(json!({
                "method": method,
                "transform": if method == "non_rigid" {
                    json!({"kind": "warp", "affine": [1.0, 0.0, 0.0, 0.0, 1.0, 0.0], "field": {
                        "cols": 1, "rows": 1, "origin": [0.0, 0.0], "spacing": [1.0, 1.0],
                        "dx": [0.0], "dy": [0.0],
                    }})
                } else {
                    json!(patina_core::Transform::Identity)
                },
                "matches": 9, "inliers": 5, "status": status,
                "rigid_residual": null, "fit_residual": null,
                "error": error, "error_p90": null, "error_before_warp": before_warp,
                "check": { "sampled": 120, "patches": [] },
                "resolution": 0.5, "error_unit": "um",
                "correlation_before": 0.1, "correlation_after": 0.2,
                "landmarks": [], "seconds": 1.0, "notes": [],
            }))
            .unwrap();
            outcome("HER2 onto H&E", &reg)
        };
        let end = |status: &str, error: Option<f64>, before_warp: Option<f64>| {
            let method = before_warp.map_or("similarity", |_| "non_rigid");
            end_of(method, status, error, before_warp)
        };
        let good = end("verified", Some(3.0), None);
        assert_eq!(good.kind, Kind::News);
        assert!(
            good.text.contains("off by at most 3.00 µm"),
            "{}",
            good.text
        );
        for (n, kind, words) in [
            (end("not_verified", None, None), Kind::Check, "not verified"),
            (
                end("not_verified", None, Some(3.0)),
                Kind::Check,
                "Not verified",
            ),
            (
                end_of("non_rigid", "not_verified", None, None),
                Kind::Check,
                "warped it",
            ),
            (end("failed", None, None), Kind::Error, "failed"),
        ] {
            assert_eq!(n.kind, kind, "{}", n.text);
            assert!(n.text.contains(words), "{}", n.text);
            assert!(n.text.contains("Check registrations…"), "{}", n.text);
        }
    }
}
