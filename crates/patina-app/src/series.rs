//! The radiology slice viewer (R0 in the radiology plan): a CT, MR or PET
//! series one slice at a time, from DICOM files on disk (desktop) or from a
//! Patina server's DICOM archive over DICOMweb (desktop and browser).
//!
//! Controls follow the OHIF viewer that the Imaging Data Commons runs, so
//! they feel familiar to radiology users: the mouse wheel moves through
//! slices, a left drag sets window/level (right and left for width, up and
//! down for level), a right drag zooms, a middle drag (or Shift and left
//! drag) pans. On a touch screen one finger swipes through slices (or sets
//! window/level with the W/L tool on), and two fingers pinch to zoom and
//! move the image. Window presets are the OHIF ones. Corner text shows
//! where you are and the window, never patient details.
//!
//! Slices load through a [`SeriesSource`], several at a time, always the
//! not-yet-loaded slice nearest the one on screen first, so a fast scroll
//! shows each slice it lands on as soon as possible and the rest fill in
//! around it. Over a network the slices beside the one shown are followed
//! by every eighth, before the gaps are filled: a scroll faster than the
//! connection then shows a slice close to the one it is on, marked as
//! another slice, until that one arrives. A source that takes long to list
//! a series may give one slice before that ([`Early`]): it is shown, marked
//! as one from near the middle, until there is a series to scroll through.
//! Decoded slices are kept up to a memory budget (smaller in the
//! browser); the farthest from the one shown go first. Each command is in
//! [`SeriesCommands`] so scripts and agents (over MCP) drive the same view.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use egui::{Color32, Pos2, Rect, Vec2};
use patina_api::{Command, CommandResult, Extension, Menu, Registry, Value, Viewer, json};

use crate::series_left::{AsLeft, Left};
use crate::series_marks::{Marks, Shape};
use crate::series_outlines::Outlines;
use patina_radiology::{
    Early, Found, Plane, Series, SeriesSource, Window, auto_window, decode_pixels, presets, render,
};

/// Over a network, every this many slices load before those between them.
const SPREAD: usize = 8;

/// The furthest an image is zoomed in, 1 being the whole of it.
const MOST_ZOOM: f32 = 32.0;

/// The Auto window is worked out from this many slices, spread over the
/// series, so it is the same whichever slice is on screen.
const AUTO_SLICES: usize = 9;

/// The most values taken from each of them.
const AUTO_VALUES: usize = 20_000;

/// Scroll distance, in points, for one slice: about one mouse-wheel notch.
const SCROLL_PER_SLICE: f32 = 40.0;

/// Swipe distance, in points, for one slice on a touch screen.
const SWIPE_PER_SLICE: f32 = 12.0;

/// Memory for decoded slices: CT slices of 512 × 512 take 0.5 MB each, so
/// the browser keeps about 500 and the desktop about 4,000.
#[cfg(target_arch = "wasm32")]
const BUDGET_BYTES: usize = 256 << 20;
#[cfg(not(target_arch = "wasm32"))]
const BUDGET_BYTES: usize = 2 << 30;

/// Where the open series' slices come from.
#[cfg(not(target_arch = "wasm32"))]
pub type Source = Arc<dyn SeriesSource + Send + Sync>;
#[cfg(target_arch = "wasm32")]
pub type Source = Arc<dyn SeriesSource>;

/// Whether `target` is a local DICOM file or folder of radiology images
/// (not whole-slide microscopy, which opens as a slide).
#[cfg(not(target_arch = "wasm32"))]
pub fn is_series_target(target: &str) -> bool {
    let p = std::path::Path::new(target);
    p.exists() && patina_radiology::is_radiology(p)
}

/// How an open series and an open slide share the canvas. With no slide
/// open the series has the canvas whichever this is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Show {
    /// The series alone; a slide open under it stays as it was.
    #[default]
    Only,
    /// Both: side by side, or the series above the slide on a tall canvas.
    Beside,
    /// The slide alone; the series stays as it was.
    Hidden,
}

impl Show {
    pub fn name(self) -> &'static str {
        match self {
            Self::Only => "only",
            Self::Beside => "beside",
            Self::Hidden => "hidden",
        }
    }

    pub fn parse(s: &str) -> Result<Self, String> {
        [Self::Only, Self::Beside, Self::Hidden]
            .into_iter()
            .find(|m| m.name() == s)
            .ok_or_else(|| format!("unknown mode {s:?}: use only, beside or hidden"))
    }
}

/// What the wheel does over a series.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Scroll {
    #[default]
    Slices,
    Zoom,
}

/// What a left drag, or one finger, does over a series.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Drag {
    Slices,
    Contrast,
    Move,
}

/// What the wheel, a left drag and one finger do. The defaults are those of
/// radiology viewers; people who come from slides can have them zoom and
/// move instead (`series.gestures`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Gestures {
    pub scroll: Scroll,
    /// With Shift held a drag does the other of contrast and move.
    pub drag: Drag,
    pub swipe: Drag,
}

impl Default for Gestures {
    fn default() -> Self {
        Self {
            scroll: Scroll::Slices,
            drag: Drag::Contrast,
            swipe: Drag::Slices,
        }
    }
}

impl Scroll {
    fn name(self) -> &'static str {
        match self {
            Self::Slices => "slices",
            Self::Zoom => "zoom",
        }
    }
}

impl Drag {
    fn name(self) -> &'static str {
        match self {
            Self::Slices => "slices",
            Self::Contrast => "contrast",
            Self::Move => "move",
        }
    }
}

impl Gestures {
    pub fn json(self) -> Value {
        json!({
            "scroll": self.scroll.name(),
            "drag": self.drag.name(),
            "swipe": self.swipe.name(),
        })
    }

    /// `self` with what `args` names changed; nothing changes on an error.
    pub fn with(mut self, args: &Value) -> Result<Self, String> {
        let text = |k: &str| match &args[k] {
            Value::Null => Ok(None),
            Value::String(s) => Ok(Some(s.as_str())),
            _ => Err(format!("{k} must be a word")),
        };
        if let Some(s) = text("scroll")? {
            self.scroll = [Scroll::Slices, Scroll::Zoom]
                .into_iter()
                .find(|x| x.name() == s)
                .ok_or_else(|| format!("unknown scroll {s:?}: use slices or zoom"))?;
        }
        if let Some(s) = text("drag")? {
            self.drag = [Drag::Contrast, Drag::Move]
                .into_iter()
                .find(|x| x.name() == s)
                .ok_or_else(|| format!("unknown drag {s:?}: use contrast or move"))?;
        }
        if let Some(s) = text("swipe")? {
            self.swipe = [Drag::Slices, Drag::Contrast, Drag::Move]
                .into_iter()
                .find(|x| x.name() == s)
                .ok_or_else(|| format!("unknown swipe {s:?}: use slices, contrast or move"))?;
        }
        Ok(self)
    }
}

type Listed = Result<Found, String>;
#[cfg(not(target_arch = "wasm32"))]
type Listing = std::pin::Pin<Box<dyn std::future::Future<Output = Listed> + Send>>;
#[cfg(target_arch = "wasm32")]
type Listing = std::pin::Pin<Box<dyn std::future::Future<Output = Listed>>>;

/// A series source still listing its series (a fetch in the browser).
pub struct PendingSeries {
    pub name: String,
    source: Source,
    start: Option<usize>,
    result: Arc<Mutex<Option<Listed>>>,
    early: Arc<Mutex<Option<Early>>>,
    picture: Option<(Series, egui::TextureHandle)>,
}

/// What opening a source gives: the view, or a listing on its way.
pub enum Opened {
    Ready(Box<SeriesView>),
    Pending(Box<PendingSeries>),
}

impl PendingSeries {
    /// The view, once the listing is here.
    pub fn poll(&self, ctx: &egui::Context) -> Option<Result<SeriesView, String>> {
        let r = self.result.lock().ok()?.take()?;
        let early = self.early.lock().ok().and_then(|mut e| e.take());
        let source = self.source.clone();
        Some(r.and_then(|all| SeriesView::from_listed(source, all, early, self.start, ctx)))
    }

    /// Whether a slice was asked for.
    pub fn asked(&self) -> bool {
        self.start.is_some()
    }

    /// Whether there is a slice to show while the rest is listed.
    pub fn has_slice(&self) -> bool {
        self.early.lock().is_ok_and(|e| e.is_some())
    }

    /// Draw that slice where the series will be, inside `insets` as
    /// [`SeriesView::insets`] has them. Whether there was one.
    pub fn ui(&mut self, ui: &egui::Ui, insets: [f32; 4]) -> bool {
        if self.picture.is_none() {
            let Some((series, plane)) = self
                .early
                .lock()
                .ok()
                .and_then(|e| e.as_ref().map(|e| (e.series.clone(), e.plane.clone())))
            else {
                return false;
            };
            let window = series
                .default_window()
                .unwrap_or_else(|| plane.auto_window());
            let img = grey_image(&plane, window, series.inverted);
            let t = ui
                .ctx()
                .load_texture("series-early", img, egui::TextureOptions::LINEAR);
            self.picture = Some((series, t));
        }
        let Some((series, picture)) = &self.picture else {
            return false;
        };
        let full = ui.available_rect_before_wrap();
        let (view, clear) = areas(full, insets);
        let painter = ui.painter_at(full);
        painter.rect_filled(full, 0.0, Color32::BLACK);
        painter.with_clip_rect(view).image(
            picture.id(),
            fit(series, clear, 1.0, Vec2::ZERO),
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            Color32::WHITE,
        );
        say_which(
            &painter,
            clear,
            clear.min.y,
            "One slice from near the middle, loading the rest",
        );
        not_for_diagnosis(&painter, clear);
        true
    }
}

/// `plane` as it is drawn.
fn grey_image(plane: &Plane, window: Window, invert: bool) -> egui::ColorImage {
    let size = [plane.width as usize, plane.height as usize];
    egui::ColorImage::from_gray(size, &render(plane, window, invert))
}

/// The width of the scrollbar beside the image.
const BAR: f32 = 14.0;

/// Of a view's rectangle, the part beside the scrollbar, and the part of
/// that which no page control covers.
fn areas(full: Rect, [l, t, r, b]: [f32; 4]) -> (Rect, Rect) {
    let view = Rect::from_min_max(full.min, Pos2::new(full.max.x - BAR, full.max.y));
    let clear = Rect::from_min_max(view.min + Vec2::new(l, t), view.max - Vec2::new(r, b));
    if clear.width() > 50.0 && clear.height() > 50.0 {
        (view, clear)
    } else {
        (view, view)
    }
}

/// Where the images of `s` go in `view`.
fn fit(s: &Series, view: Rect, zoom: f32, pan: Vec2) -> Rect {
    let w = s.cols as f32 * s.pixel_aspect() as f32;
    let h = s.rows as f32;
    let fit = (view.width() / w).min(view.height() / h);
    Rect::from_center_size(view.center() + pan, Vec2::new(w, h) * fit * zoom)
}

/// How far a plate reaches past its text.
const PLATE: Vec2 = Vec2::new(6.0, 2.0);

/// Write over a scan on a dark plate, so it reads over bone and a white
/// window alike. Returns the plate, with nothing in it if there is no text.
fn on_plate(
    painter: &egui::Painter,
    at: Pos2,
    align: egui::Align2,
    size: f32,
    text: String,
) -> Rect {
    let color = Color32::from_gray(225);
    let galley = painter.layout_no_wrap(text, egui::FontId::proportional(size), color);
    let r = align.anchor_size(at, galley.size());
    if galley.is_empty() {
        return Rect::from_min_size(r.min, Vec2::ZERO);
    }
    let plate = r.expand2(PLATE);
    painter.rect_filled(plate, 3.0, Color32::from_black_alpha(190));
    painter.galley(r.min, galley, color);
    plate
}

/// Said on every picture of a scan, inside `view`.
fn not_for_diagnosis(painter: &egui::Painter, view: Rect) {
    let (at, align) = notice_at(view);
    on_plate(painter, at, align, NOTICE_SIZE, NOTICE.to_owned());
}

const NOTICE: &str = "Research use only, not for diagnosis";
const NOTICE_SIZE: f32 = 11.0;

/// The plate that [`not_for_diagnosis`] writes on, for what keeps off it.
fn notice_rect(painter: &egui::Painter, view: Rect) -> Rect {
    let (at, align) = notice_at(view);
    let font = egui::FontId::proportional(NOTICE_SIZE);
    let size = (painter.layout_no_wrap(NOTICE.to_owned(), font, Color32::WHITE)).size();
    align.anchor_size(at, size).expand2(PLATE)
}

fn notice_at(view: Rect) -> (Pos2, egui::Align2) {
    let pad = 8.0;
    if view.width() < 560.0 {
        (
            view.center_top() + Vec2::new(0.0, pad + 40.0),
            egui::Align2::CENTER_TOP,
        )
    } else {
        (
            view.center_bottom() - Vec2::new(0.0, pad),
            egui::Align2::CENTER_BOTTOM,
        )
    }
}

/// Say over the picture that it is of another slice than the one asked for.
fn say_which(painter: &egui::Painter, clear: Rect, below: f32, text: &str) {
    // Below the corner text, which leaves no room beside it on a phone.
    let top = (clear.min.y + 84.0).max(below + 14.0);
    let at = Pos2::new(clear.center().x, top);
    let font = egui::FontId::proportional(14.0);
    let g = painter.layout_no_wrap(text.to_owned(), font, Color32::from_rgb(255, 214, 120));
    let r = Rect::from_center_size(at + Vec2::new(0.0, 6.0), g.size() + Vec2::new(16.0, 8.0));
    painter.rect_filled(r, 6.0, Color32::from_black_alpha(200));
    painter.galley(r.min + Vec2::new(8.0, 4.0), g, Color32::WHITE);
}

/// Say, for as long as the scan is open, what is wrong with its slices.
/// Returns how far down it reaches.
fn warn_of_spacing(painter: &egui::Painter, clear: Rect, text: &str) -> f32 {
    // Between the texts in the top corners, or below them on a narrow view.
    let (top, wide) = if clear.width() < 720.0 {
        (80.0, clear.width() - 32.0)
    } else {
        (8.0, (clear.width() - 440.0).min(440.0))
    };
    let color = Color32::from_rgb(255, 214, 120);
    let font = egui::FontId::proportional(13.0);
    let mut job = egui::text::LayoutJob::simple(text.to_owned(), font, color, wide.max(120.0));
    job.halign = egui::Align::Center;
    let g = painter.layout_job(job);
    let mid = Pos2::new(clear.center().x, clear.min.y + top + 4.0);
    let r = g.rect.translate(mid.to_vec2()).expand2(Vec2::new(8.0, 4.0));
    painter.rect_filled(r, 6.0, Color32::from_black_alpha(200));
    painter.galley(mid, g, color);
    r.max.y
}

fn finish_listing(mut f: Listing, slot: Arc<Mutex<Option<Listed>>>, ctx: egui::Context) {
    #[cfg(not(target_arch = "wasm32"))]
    crate::awake::spawn(move || {
        let r = pollster::block_on(f.as_mut());
        if let Ok(mut s) = slot.lock() {
            *s = Some(r);
        }
        ctx.request_repaint();
    });
    #[cfg(target_arch = "wasm32")]
    wasm_bindgen_futures::spawn_local(async move {
        let r = f.as_mut().await;
        if let Ok(mut s) = slot.lock() {
            *s = Some(r);
        }
        ctx.request_repaint();
    });
}

#[derive(Clone)]
enum Slot {
    Empty,
    Loading,
    Done(Result<Arc<Plane>, String>),
}

/// The Auto window of a series, while the slices it comes from arrive.
#[derive(Default)]
struct Auto {
    asked: bool,
    /// Slices still to come.
    left: Vec<usize>,
    values: Vec<f32>,
    /// None until they are all here, or if none could be read.
    window: Option<Window>,
}

impl Auto {
    fn add(&mut self, k: usize, r: &Result<Arc<Plane>, String>) {
        let Some(i) = self.left.iter().position(|x| *x == k) else {
            return;
        };
        self.left.remove(i);
        if let Ok(p) = r {
            self.values.extend(p.sample(AUTO_VALUES));
        }
        if self.left.is_empty() && !self.values.is_empty() {
            self.window = Some(auto_window(std::mem::take(&mut self.values)));
        }
    }
}

/// Decoded slices, filled in by the loaders.
struct Loaded {
    slots: Mutex<Vec<Slot>>,
    /// Locked after `slots`, where both are.
    auto: Mutex<Auto>,
    /// The slice on screen: loaders take the nearest empty slot to it.
    want: AtomicUsize,
    /// Most slices kept decoded at once.
    cap: usize,
    /// Loaders running now, and the most there may be.
    active: AtomicUsize,
    workers: usize,
    /// Load every [`SPREAD`]th slice before the rest.
    spread: bool,
    cancel: AtomicBool,
    /// Take no more slices for now: the series is out of sight.
    paused: AtomicBool,
    /// Slices fetched and decoded since the series opened, for the
    /// performance checks (a slice fetched twice, after it was dropped to
    /// stay in budget, counts twice).
    fetched: AtomicUsize,
}

impl Loaded {
    fn new(series: &Series, start: usize, (workers, spread): (usize, bool)) -> Self {
        let n = series.slices.len();
        let per = (series.rows as usize * series.cols as usize * 2).max(1);
        Self {
            slots: Mutex::new(vec![Slot::Empty; n]),
            auto: Mutex::default(),
            want: AtomicUsize::new(start),
            cap: (BUDGET_BYTES / per).clamp(16, n.max(16)),
            active: AtomicUsize::new(0),
            workers,
            spread,
            cancel: AtomicBool::new(false),
            paused: AtomicBool::new(false),
            fetched: AtomicUsize::new(0),
        }
    }

    /// Have the slices that the Auto window comes from loaded, if they
    /// weren't.
    fn ask_auto(&self) {
        let (Ok(s), Ok(mut a)) = (self.slots.lock(), self.auto.lock()) else {
            return;
        };
        if std::mem::replace(&mut a.asked, true) {
            return;
        }
        let n = s.len();
        a.left = (0..AUTO_SLICES)
            .map(|i| (2 * i + 1) * n / (2 * AUTO_SLICES))
            .filter(|k| *k < n)
            .collect();
        a.left.dedup();
        for k in a.left.clone() {
            if let Slot::Done(r) = &s[k] {
                a.add(k, r);
            }
        }
    }

    /// The Auto window, once every slice it comes from was tried; None
    /// inside if none of them could be read.
    fn auto_window(&self) -> Option<Option<Window>> {
        let a = self.auto.lock().ok()?;
        (a.asked && a.left.is_empty()).then_some(a.window)
    }

    /// A slice the Auto window waits for that no loader has taken.
    fn for_auto(&self, slots: &[Slot]) -> Option<usize> {
        let a = self.auto.lock().ok()?;
        let mut left = a.left.iter().copied();
        left.find(|&k| matches!(slots[k], Slot::Empty))
    }

    /// Claim the empty slot nearest the slice on screen, within the budget
    /// around it. Those the Auto window waits for come right after the one on
    /// screen. With `spread`, those next to it come first, then every
    /// [`SPREAD`]th, then the rest.
    fn next(&self) -> Option<usize> {
        if self.cancel.load(Ordering::Relaxed) || self.paused.load(Ordering::Relaxed) {
            return None;
        }
        let want = self.want.load(Ordering::Relaxed);
        let mut s = self.slots.lock().ok()?;
        let n = s.len();
        let radius = self.radius(n);
        let nearest = |to: usize, every: usize| {
            around(want, n)
                .take_while(|k| k.abs_diff(want) <= to)
                .find(|&k| k % every == 0 && matches!(s[k], Slot::Empty))
        };
        let k = if let Some(k) = nearest(0, 1).or_else(|| self.for_auto(&s)) {
            Some(k)
        } else if self.spread {
            nearest(radius.min(2), 1).or_else(|| nearest(radius, SPREAD))
        } else {
            None
        }
        .or_else(|| nearest(radius, 1))?;
        s[k] = Slot::Loading;
        Some(k)
    }

    /// The decoded slice nearest `k`, and its pixels.
    fn nearest_done(&self, k: usize) -> Option<(usize, Arc<Plane>)> {
        let s = self.slots.lock().ok()?;
        around(k, s.len()).find_map(|i| match &s[i] {
            Slot::Done(Ok(p)) => Some((i, p.clone())),
            _ => None,
        })
    }

    /// Keep a slice that was read before the series was listed, if it is one
    /// of `series`.
    fn keep_early(&self, series: &Series, early: Early) {
        let key = &early.series.slices[early.index].key;
        let k = (series.slices.iter()).position(|s| s.key == *key);
        if let Some(k) = k
            && (early.plane.width, early.plane.height) == (series.cols, series.rows)
        {
            self.put(k, Ok(Arc::new(early.plane)));
        }
    }

    fn put(&self, k: usize, r: Result<Arc<Plane>, String>) {
        self.fetched.fetch_add(1, Ordering::Relaxed);
        let Ok(mut s) = self.slots.lock() else { return };
        if let Ok(mut a) = self.auto.lock() {
            a.add(k, &r);
        }
        s[k] = Slot::Done(r);
        // Over budget: drop the decoded slices farthest from the one shown.
        let want = self.want.load(Ordering::Relaxed);
        let mut kept: Vec<usize> = (0..s.len())
            .filter(|&i| matches!(s[i], Slot::Done(Ok(_))))
            .collect();
        if kept.len() > self.cap {
            kept.sort_by_key(|&i| std::cmp::Reverse(i.abs_diff(want)));
            for &i in &kept[..kept.len() - self.cap] {
                s[i] = Slot::Empty;
            }
        }
    }

    /// Start loaders while there is something to load and room for them.
    fn pump(self: &Arc<Self>, source: &Source, series: &Arc<Series>, ctx: &egui::Context) {
        while !self.paused.load(Ordering::Relaxed)
            && self.active.load(Ordering::Relaxed) < self.workers
            && self.has_work()
        {
            self.active.fetch_add(1, Ordering::Relaxed);
            spawn_loader(self.clone(), source.clone(), series.clone(), ctx.clone());
        }
    }

    /// How far from the slice shown loaders go: everywhere if the whole
    /// series fits the budget, else just under half the budget each way (so
    /// what they load always fits, and nothing they load is dropped again).
    fn radius(&self, n: usize) -> usize {
        if n <= self.cap { n } else { (self.cap - 1) / 2 }
    }

    fn has_work(&self) -> bool {
        if self.cancel.load(Ordering::Relaxed) {
            return false;
        }
        let want = self.want.load(Ordering::Relaxed);
        self.slots.lock().is_ok_and(|s| {
            let radius = self.radius(s.len());
            let lo = want.saturating_sub(radius);
            let hi = (want + radius + 1).min(s.len());
            s[lo.min(hi)..hi].iter().any(|x| matches!(x, Slot::Empty))
                || self.for_auto(&s).is_some()
        })
    }
}

/// Every slice of `n`, nearest `k` first.
fn around(k: usize, n: usize) -> impl Iterator<Item = usize> {
    (0..n.max(k + 1))
        .flat_map(move |d| [k.checked_add(d), k.checked_sub(d).filter(|_| d > 0)])
        .flatten()
        .filter(move |&i| i < n)
}

async fn load_one(source: &Source, series: &Series, k: usize) -> Result<Arc<Plane>, String> {
    let px = source.pixels(series, k).await.map_err(|e| e.to_string())?;
    decode_pixels(series, k, px)
        .map(Arc::new)
        .map_err(|e| e.to_string())
}

/// One loader: takes the nearest empty slice until there are none.
#[cfg(not(target_arch = "wasm32"))]
fn spawn_loader(l: Arc<Loaded>, source: Source, series: Arc<Series>, ctx: egui::Context) {
    let l2 = l.clone();
    let spawned = std::thread::Builder::new()
        .name("series-loader".into())
        .spawn(move || {
            let _work = crate::awake::working();
            while let Some(k) = l.next() {
                let r = pollster::block_on(load_one(&source, &series, k));
                l.put(k, r);
                ctx.request_repaint();
            }
            l.active.fetch_sub(1, Ordering::Relaxed);
        });
    if let Err(e) = spawned {
        l2.active.fetch_sub(1, Ordering::Relaxed);
        log::warn!("series loader: {e}");
    }
}

/// In the browser a loader is a task on the page's thread: it waits on
/// `fetch` and decodes between frames.
#[cfg(target_arch = "wasm32")]
fn spawn_loader(l: Arc<Loaded>, source: Source, series: Arc<Series>, ctx: egui::Context) {
    wasm_bindgen_futures::spawn_local(async move {
        while let Some(k) = l.next() {
            let r = load_one(&source, &series, k).await;
            l.put(k, r);
            ctx.request_repaint();
        }
        l.active.fetch_sub(1, Ordering::Relaxed);
    });
}

/// How far the Auto window is, while that preset is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AutoState {
    /// Nothing drawn with it yet.
    Due,
    /// Worked out from one slice until the others are here.
    FromOne,
    Settled,
}

/// The smallest step in value worth showing or setting on `s`, whose values
/// span about `width`: 1, or less where they all lie close together.
fn step_of(s: &Series, width: f64) -> f64 {
    if s.fractional() && width > 0.0 && width < 100.0 {
        10f64.powi(width.log10().floor() as i32 - 2)
    } else {
        1.0
    }
}

/// A window, the preset it is, and whether it is inverted.
pub type Greys = (Window, Option<String>, bool);

/// An open series and how it is shown.
pub struct SeriesView {
    /// Where the series came from: a path, or a server's study.
    pub name: String,
    source: Source,
    /// Every series the source offers; `current` is the one shown.
    pub all: Vec<Arc<Series>>,
    pub current: usize,
    pub index: usize,
    pub window: Window,
    /// The preset `window` came from, if it still matches one.
    pub preset: Option<String>,
    pub invert: bool,
    /// 1 fits the image to the view; 2 is twice that.
    pub zoom: f32,
    /// Offset of the image centre from the view centre, in points.
    pub pan: Vec2,
    /// Corner text (where you are, the window) drawn over the image.
    pub overlay: bool,
    /// What the wheel, a left drag and one finger do.
    pub gestures: Gestures,
    /// The keyboard drives this view only while the pointer is over it:
    /// a slide beside it wants the same keys.
    pub keys_on_hover: bool,
    /// Draw the toolbar above the image (off when an HTML page around the
    /// canvas has its own).
    pub toolbar: bool,
    /// How much of the view's edges a page's own controls cover, `[left,
    /// top, right, bottom]` in points: the image fits and the corner text
    /// sits inside the rest.
    pub insets: [f32; 4],
    /// Outlines of findings, and the one being drawn.
    pub marks: Marks,
    /// The tool picked for drawing on a slide beside this, which does
    /// nothing here.
    pub slide_tool: Option<patina_api::Tool>,
    /// Something the person should be told, once.
    pub tell: Option<String>,
    /// Masks stored with this scan, and those others have published for it.
    pub outlines: Outlines,
    /// What was measured in them.
    #[cfg(not(target_arch = "wasm32"))]
    pub features: crate::features::Kept,
    loaded: Arc<Loaded>,
    texture: Option<(usize, Window, bool, egui::TextureHandle)>,
    auto: AutoState,
    /// See [`step_of`].
    step: f64,
    scroll: f32,
    /// Cursor position in image pixels and its value, while hovering.
    hover: Option<(u32, u32, f32)>,
    /// The view's rectangle last frame, for commands and screenshots.
    pub canvas: Rect,
    /// The part of it that no card covers.
    clear: Rect,
    /// Where the slice's details were written last frame, if they were.
    pub details: Option<Rect>,
    /// The same for the text above them, with the scan's kind and name.
    pub heading: Option<Rect>,
    /// Where the outlines' names were, and the notice they keep off.
    pub names: Vec<Rect>,
    pub notice: Option<Rect>,
    /// And its window and zoom, where they have a corner of their own.
    pub readout: Option<Rect>,
    /// How this series and others were left ([`Self::come_back`]).
    left: AsLeft,
    ctx: egui::Context,
}

impl Drop for SeriesView {
    fn drop(&mut self) {
        self.leave();
        self.loaded.cancel.store(true, Ordering::Relaxed);
    }
}

/// How many loaders `source` gets, and whether they spread out.
fn loaders(source: &Source) -> (usize, bool) {
    // Remote sources wait on the network: six requests at once, a
    // browser's limit per server over HTTP/1.1. Files on disk wait on the
    // decoder: one per core, up to four.
    let remote = cfg!(target_arch = "wasm32") || !std::path::Path::new(&source.name()).exists();
    if remote {
        (6, true)
    } else {
        let cores = std::thread::available_parallelism().map_or(2, |n| n.get().clamp(1, 4));
        (cores, false)
    }
}

/// Why a drawing tool for slides does nothing on a scan, and in the browser
/// (`page`) what does.
pub fn not_on_scans(tool: patina_api::Tool, page: bool) -> String {
    let name = tool.name();
    let name = name[..1].to_uppercase() + &name[1..];
    let instead = if page {
        ". To outline something on the scan, choose Look, then New finding"
    } else {
        ""
    };
    format!("{name} draws on slides, not on scans{instead}")
}

/// What was clicked in the view that it can't do itself.
#[derive(Default)]
pub struct Asked {
    pub close: bool,
    /// A command and its arguments.
    pub run: Option<(&'static str, Value)>,
}

impl SeriesView {
    /// Find the series in a DICOM file or folder and start loading the
    /// largest, or the one the file belongs to.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn open(path: &std::path::Path, ctx: &egui::Context) -> Result<Self, String> {
        let source: Source = Arc::new(patina_radiology::DiskSource {
            path: path.to_path_buf(),
        });
        let all = pollster::block_on(source.find()).map_err(|e| e.to_string())?;
        Self::from_listed(source, all, None, None, ctx)
    }

    /// List the series `source` offers and start loading the first. A
    /// source that answers at once (files on disk, a server on the
    /// desktop) gives the view; one that fetches gives a pending listing.
    /// `start` is the slice to show first (from 0, in patient order), the
    /// middle one if not given; loading works outwards from it.
    pub fn open_source(
        source: Source,
        start: Option<usize>,
        ctx: &egui::Context,
    ) -> Result<Opened, String> {
        let src = source.clone();
        let early = Arc::new(Mutex::new(None));
        let (slot, repaint) = (early.clone(), ctx.clone());
        let mut f: Listing = Box::pin(async move {
            let show = move |slice: Early| {
                if let Ok(mut s) = slot.lock() {
                    *s = Some(slice);
                }
                repaint.request_repaint();
            };
            let found = match start {
                None => src.find_showing(&show).await,
                // Another slice first would only be in the way.
                Some(_) => src.find().await,
            };
            found.map_err(|e| e.to_string())
        });
        let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
        match f.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(r) => {
                let early = early.lock().ok().and_then(|mut e| e.take());
                let view = Self::from_listed(source, r?, early, start, ctx)?;
                Ok(Opened::Ready(Box::new(view)))
            }
            std::task::Poll::Pending => {
                let result = Arc::new(Mutex::new(None));
                finish_listing(f, result.clone(), ctx.clone());
                Ok(Opened::Pending(Box::new(PendingSeries {
                    name: source.name(),
                    source,
                    start,
                    result,
                    early,
                    picture: None,
                })))
            }
        }
    }

    /// The view of series already listed, loading the first. `early` is the
    /// slice shown while they were.
    pub fn from_listed(
        source: Source,
        found: Found,
        early: Option<Early>,
        start: Option<usize>,
        ctx: &egui::Context,
    ) -> Result<Self, String> {
        let all: Vec<Arc<Series>> = found.series.into_iter().map(Arc::new).collect();
        let Some(series) = all.first().cloned() else {
            return Err(format!("no CT, MRI or PET series in {}", source.name()));
        };
        let n = series.slices.len();
        let index = start.map_or(n / 2, |k| k.min(n.saturating_sub(1)));
        let loaded = Arc::new(Loaded::new(&series, index, loaders(&source)));
        if let Some(early) = early {
            loaded.keep_early(&series, early);
        }
        if series.default_window().is_none() {
            loaded.ask_auto();
        }
        loaded.pump(&source, &series, ctx);
        let outlines = Outlines::stored(&source, found.outlines, ctx);
        let mut v = Self {
            name: source.name(),
            source,
            all,
            current: 0,
            index,
            window: Window::new(400.0, 40.0),
            preset: None,
            invert: series.inverted,
            zoom: 1.0,
            pan: Vec2::ZERO,
            overlay: true,
            gestures: Gestures::default(),
            keys_on_hover: false,
            toolbar: true,
            insets: [0.0; 4],
            marks: Marks::default(),
            slide_tool: None,
            tell: None,
            outlines,
            #[cfg(not(target_arch = "wasm32"))]
            features: Default::default(),
            loaded,
            texture: None,
            auto: AutoState::Settled,
            step: 1.0,
            scroll: 0.0,
            hover: None,
            canvas: Rect::NOTHING,
            clear: Rect::NOTHING,
            details: None,
            heading: None,
            names: Vec::new(),
            notice: None,
            readout: None,
            left: AsLeft::default(),
            ctx: ctx.clone(),
        };
        v.reset_window();
        Ok(v)
    }

    pub fn series(&self) -> &Series {
        &self.all[self.current]
    }

    pub fn len(&self) -> usize {
        self.series().slices.len()
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn source(&self) -> &Source {
        &self.source
    }

    /// Show another series found at the same path.
    pub fn choose(&mut self, i: usize) -> Result<(), String> {
        if i >= self.all.len() {
            return Err(format!(
                "there are {} series here; {i} is out of range",
                self.all.len()
            ));
        }
        if i == self.current {
            return Ok(());
        }
        self.leave();
        self.loaded.cancel.store(true, Ordering::Relaxed);
        let paused = self.loaded.paused.load(Ordering::Relaxed);
        self.current = i;
        let s = self.all[i].clone();
        self.index = s.slices.len() / 2;
        self.invert = s.inverted;
        self.loaded = Arc::new(Loaded::new(&s, self.index, loaders(&self.source)));
        self.loaded.paused.store(paused, Ordering::Relaxed);
        if s.default_window().is_none() {
            self.loaded.ask_auto();
        }
        self.loaded.pump(&self.source, &s, &self.ctx);
        self.texture = None;
        self.zoom = 1.0;
        self.pan = Vec2::ZERO;
        self.reset_window();
        self.as_left(false);
        Ok(())
    }

    /// Note how the series shown is left.
    fn leave(&self) {
        let left = Left {
            index: self.index,
            window: self.window,
            step: self.step,
            preset: self.preset.clone(),
            invert: self.invert,
            zoom: self.zoom,
            pan: self.pan,
        };
        let uid = &self.series().series_instance_uid;
        self.left.keep(&self.name, uid, left);
    }

    /// Keep how series are left in `all`, and show this one as it was left
    /// there, if it was; on the slice it is on now if that was `asked` for.
    pub fn come_back(&mut self, all: &AsLeft, asked: bool) {
        let last = all.last(&self.name).filter(|_| !asked);
        let at = last.and_then(|uid| {
            let mut series = self.all.iter();
            series.position(|s| s.series_instance_uid == uid)
        });
        if let Some(i) = at {
            // Before `all` hears of the one it opened on, not looked at yet.
            let _ = self.choose(i);
        }
        self.left = all.clone();
        self.as_left(asked);
    }

    fn as_left(&mut self, stay: bool) {
        let Some(l) = self.left.get(&self.series().series_instance_uid) else {
            return;
        };
        self.invert = l.invert;
        self.zoom = l.zoom;
        self.pan = l.pan;
        if !stay {
            self.set_index(l.index as i64);
        }
        if l.preset.as_deref() == Some("Auto") {
            self.auto_preset();
        } else {
            self.auto = AutoState::Settled;
            self.step = l.step;
            self.window = l.window;
            self.preset = l.preset;
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    /// The window a CT is looked at with, which means the same on another.
    pub fn greys(&self) -> Option<Greys> {
        (self.series().modality == "CT" && self.preset.as_deref() != Some("Auto"))
            .then(|| (self.window, self.preset.clone(), self.invert))
    }

    /// Look at a CT not looked at before with the window of the one before it.
    pub fn look_alike(&mut self, (window, preset, invert): Greys) {
        let new = self.left.get(&self.series().series_instance_uid).is_none();
        if new && self.series().modality == "CT" && preset.as_deref() != Some("Default") {
            self.auto = AutoState::Settled;
            self.step = step_of(self.series(), window.width);
            (self.window, self.preset, self.invert) = (window, preset, invert);
        }
    }

    fn reset_window(&mut self) {
        let s = self.series();
        match s.default_window() {
            Some(w) => {
                self.preset = presets(&s.modality)
                    .iter()
                    .find(|(_, p)| *p == w)
                    .map(|(n, _)| (*n).to_owned())
                    .or_else(|| Some("Default".to_owned()));
                self.step = step_of(self.series(), w.width);
                self.window = w;
            }
            // No window in the file and no presets (MR, PET).
            None => self.auto_preset(),
        }
    }

    /// Put the Auto window on: one for the whole series.
    fn auto_preset(&mut self) {
        self.preset = Some("Auto".to_owned());
        self.auto = AutoState::Due;
        self.loaded.ask_auto();
        self.follow();
        let shown = self.plane(self.index).and_then(Result::ok);
        self.settle_auto(shown.as_deref());
    }

    /// Set the Auto window if it is on and its slices are here, or until
    /// then one worked out from `shown`.
    fn settle_auto(&mut self, shown: Option<&Plane>) {
        if self.auto == AutoState::Settled {
            return;
        }
        if self.preset.as_deref() != Some("Auto") {
            self.auto = AutoState::Settled;
            return;
        }
        let ready = self.loaded.auto_window();
        let window = match ready {
            Some(Some(w)) => Some(w),
            // Once: scrolling meanwhile doesn't change it.
            _ if self.auto == AutoState::Due => shown.map(Plane::auto_window),
            _ => None,
        };
        if let Some(w) = window {
            self.step = step_of(self.series(), w.width);
            self.window = w;
            self.auto = AutoState::FromOne;
        }
        if matches!(ready, Some(Some(_))) || (ready.is_some() && self.auto != AutoState::Due) {
            self.auto = AutoState::Settled;
        }
    }

    /// `v` with as many decimals as say something on this series.
    fn number(&self, v: f64) -> String {
        let decimals = (-self.step.log10()).round().max(0.0) as usize;
        format!("{v:.decimals$}")
    }

    fn plane(&self, k: usize) -> Option<Result<Arc<Plane>, String>> {
        self.loaded.slots.lock().ok().and_then(|s| match s.get(k) {
            Some(Slot::Done(r)) => Some(r.clone()),
            _ => None,
        })
    }

    /// Slices decoded and kept now.
    pub fn loaded_count(&self) -> usize {
        self.loaded
            .slots
            .lock()
            .map(|s| s.iter().filter(|x| matches!(x, Slot::Done(Ok(_)))).count())
            .unwrap_or(0)
    }

    /// Nothing more to load around the slice shown: every slice within the
    /// memory budget has been tried, whether it decoded or not.
    pub fn done(&self) -> bool {
        self.loaded.active.load(Ordering::Relaxed) == 0 && !self.loaded.has_work()
    }

    /// Why the slice on screen could not be read, if it could not.
    fn failed(&self) -> Option<String> {
        match self.loaded.slots.lock().ok()?.get(self.index) {
            Some(Slot::Done(Err(e))) => Some(e.clone()),
            _ => None,
        }
    }

    pub fn set_index(&mut self, k: i64) {
        let n = self.len() as i64;
        self.index = k.clamp(0, (n - 1).max(0)) as usize;
        self.follow();
    }

    /// Stop fetching slices while the series is out of sight, or go on.
    pub fn set_paused(&mut self, paused: bool) {
        if self.loaded.paused.swap(paused, Ordering::Relaxed) && !paused {
            self.follow();
        }
    }

    /// Zoom by `f`, keeping what is `at` this far from the middle of the
    /// view in place.
    fn zoom_about(&mut self, f: f32, at: Vec2) {
        let zoom = (self.zoom * f).clamp(0.1, MOST_ZOOM);
        self.pan = at - (at - self.pan) * (zoom / self.zoom);
        self.zoom = zoom;
    }

    /// Point the loaders at the slice shown, and start more if needed.
    fn follow(&self) {
        self.loaded.want.store(self.index, Ordering::Relaxed);
        let s = self.all[self.current].clone();
        self.loaded.pump(&self.source, &s, &self.ctx);
    }

    pub fn set_window(&mut self, w: Window) {
        self.window = Window::new(w.width.max(self.step), w.center);
        self.preset = presets(&self.series().modality)
            .iter()
            .find(|(_, p)| *p == self.window)
            .map(|(n, _)| (*n).to_owned());
    }

    /// Apply a named preset: one of [`presets`], `Default` (the file's
    /// own window) or `Auto` (1st to 99th percentile of the series).
    pub fn apply_preset(&mut self, name: &str) -> Result<(), String> {
        let s = self.series();
        if let Some((n, w)) = presets(&s.modality)
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
        {
            self.window = *w;
            self.preset = Some((*n).to_owned());
            return Ok(());
        }
        if name.eq_ignore_ascii_case("default") {
            let mid = s.slices.get(self.index).and_then(|x| x.window);
            match mid.or_else(|| s.default_window()) {
                Some(w) => self.window = w,
                None => return self.apply_preset("auto"),
            }
            self.preset = Some("Default".to_owned());
            return Ok(());
        }
        if name.eq_ignore_ascii_case("auto") {
            self.auto_preset();
            Ok(())
        } else {
            let names: Vec<&str> = presets(&s.modality).iter().map(|p| p.0).collect();
            Err(format!(
                "no window preset {name:?}; try {}Default or Auto",
                names.iter().map(|n| format!("{n}, ")).collect::<String>()
            ))
        }
    }

    /// The image rectangle on screen inside `view`, with zoom and pan.
    fn image_rect(&self, view: Rect) -> Rect {
        fit(self.series(), view, self.zoom, self.pan)
    }

    fn to_pixel(&self, img: Rect, p: Pos2) -> Option<(u32, u32)> {
        let s = self.series();
        let u = (p.x - img.min.x) / img.width();
        let v = (p.y - img.min.y) / img.height();
        if !(0.0..1.0).contains(&u) || !(0.0..1.0).contains(&v) {
            return None;
        }
        Some(((u * s.cols as f32) as u32, (v * s.rows as f32) as u32))
    }

    /// The JSON agents and scripts see (in the viewer's state and from
    /// `series.state`).
    pub fn state_json(&self) -> Value {
        let s = self.series();
        let slice = s.slices.get(self.index);
        json!({
            "path": self.name,
            "series": self.all.iter().enumerate().map(|(i, x)| json!({
                "index": i,
                "label": x.label(),
                "modality": x.modality,
                "description": x.description,
                "plane": x.plane(),
                "slices": x.slices.len(),
                "series_instance_uid": x.series_instance_uid,
            })).collect::<Vec<_>>(),
            "current": self.current,
            "modality": s.modality,
            "description": s.description,
            "body_part": s.body_part,
            "study_instance_uid": s.study_instance_uid,
            "series_instance_uid": s.series_instance_uid,
            "size": [s.cols, s.rows],
            "pixel_spacing_mm": s.pixel_spacing,
            "slice_spacing_mm": s.slice_spacing,
            "slice_thickness_mm": s.slice_thickness,
            // Slices missing or unevenly spaced, as said over the picture.
            "spacing_note": s.spacing_note(),
            "unit": s.unit(),
            "unit_note": s.unit_note(),
            "slices": s.slices.len(),
            "skipped": s.skipped,
            "loaded": self.loaded_count(),
            "fetched": self.loaded.fetched.load(Ordering::Relaxed),
            "kept_at_most": self.loaded.cap,
            "done": self.done(),
            "shown": self.texture.as_ref().is_some_and(|t| t.0 == self.index),
            "overlay": self.overlay,
            "touch_window": self.gestures.swipe == Drag::Contrast,
            "gestures": self.gestures.json(),
            "slice": self.index,
            "location_mm": slice.and_then(|x| x.location),
            "sop_instance_uid": slice.map(|x| x.sop_instance_uid.clone()),
            "window": {"width": self.window.width, "center": self.window.center},
            "preset": self.preset,
            // The Auto window is not final: slices it comes from are loading.
            "window_settling": self.settling(),
            "presets": presets(&s.modality).iter().map(|p| p.0).collect::<Vec<_>>(),
            "invert": self.invert,
            "zoom": self.zoom,
            "marks": self.marks.json(),
            "outlines": self.outlines.json(s),
            // Stored with the scan, but too many to show.
            "outlines_left_out": self.outlines.left_out,
            "error": self.failed(),
        })
    }

    /// Whether the window may still change by itself.
    fn settling(&self) -> bool {
        self.auto != AutoState::Settled && self.preset.as_deref() == Some("Auto")
    }

    /// The short state a page around the canvas draws its controls from
    /// (in `window.patina.page()`): it changes as you scroll and as slices
    /// load, so the page hears of each change.
    pub fn page_json(&self) -> Value {
        let s = self.series();
        json!({
            "series": self.all.iter().map(|x| x.label()).collect::<Vec<_>>(),
            "uids": self.all.iter().map(|x| &x.series_instance_uid).collect::<Vec<_>>(),
            "current": self.current,
            "modality": s.modality,
            "slice": self.index,
            "slices": s.slices.len(),
            // Whether outlines on it can be measured.
            "pixel_size": s.pixel_spacing.is_some(),
            "loaded": self.loaded_count(),
            "fetched": self.loaded.fetched.load(Ordering::Relaxed),
            "done": self.done(),
            // The slice on screen is the one asked for (not an older one
            // still showing while it loads).
            "shown": self.texture.as_ref().is_some_and(|t| t.0 == self.index),
            // The slice the picture is of, while another loads.
            "showing": self.texture.as_ref().map(|t| t.0),
            "window": [self.window.width, self.window.center],
            // As the corner of the picture has it, and the step to set it in.
            "window_text": [self.number(self.window.width), self.number(self.window.center)],
            "window_step": self.step,
            "spacing_note": s.spacing_note(),
            "preset": self.preset,
            "presets": presets(&s.modality).iter().map(|p| p.0).chain(["Default", "Auto"]).collect::<Vec<_>>(),
            "invert": self.invert,
            "overlay": self.overlay,
            "touch_window": self.gestures.swipe == Drag::Contrast,
            "gestures": self.gestures.json(),
            "zoom": self.zoom,
            "marks": self.marks.json(),
            "outlines": self.outlines.json(s),
            // Stored with the scan, but too many to show.
            "outlines_left_out": self.outlines.left_out,
            "error": self.failed(),
        })
    }

    /// Go to a mark's slice, in whichever series it is, and fit the image
    /// if the mark would be out of view.
    /// With `fill`, zoom so it takes up that share of the view instead.
    fn show_mark(&mut self, id: &str, fill: Option<f32>) -> Result<(), String> {
        let (i, k, agent) = self
            .marks
            .find(id, &self.all)
            .ok_or_else(|| format!("no mark {id} on this scan"))?;
        self.marks.select_agent(agent.then_some(id));
        self.choose(i)?;
        self.set_index(k as i64);
        if let Some(fill) = fill
            && let Some((mid, size)) = self.marks.bounds(id)
            && self.clear.is_positive()
        {
            self.zoom = 1.0;
            self.pan = Vec2::ZERO;
            let (img, s) = (self.image_rect(self.clear), self.series());
            let px = img.size() / Vec2::new(s.cols as f32, s.rows as f32);
            let v = |p: [f64; 2]| Vec2::new(p[0] as f32, p[1] as f32) * px;
            let share = (v(size) / self.clear.size()).max_elem().max(1e-6);
            // Short of the most, where any mark in the middle fills it.
            self.zoom = (fill.clamp(0.05, 1.0) / share).clamp(1.0, MOST_ZOOM / 2.0);
            self.pan = (img.size() / 2.0 - v(mid)) * self.zoom;
            // Until it is drawn again, which waits while it is out of sight.
            self.marks.look_away();
        } else if self.zoom > 1.0 {
            self.zoom = 1.0;
            self.pan = Vec2::ZERO;
        }
        Ok(())
    }

    /// One `series.*` command: `op` is the part after `series.`.
    pub fn op(&mut self, op: &str, args: &Value) -> CommandResult {
        match op {
            "state" => {}
            "slice" => {
                if let Some(k) = args.get("index").and_then(Value::as_i64) {
                    self.set_index(k);
                } else if let Some(d) = args.get("delta").and_then(Value::as_i64) {
                    self.set_index(self.index as i64 + d);
                } else if let Some(mm) = args.get("location_mm").and_then(Value::as_f64) {
                    let k = self
                        .series()
                        .slices
                        .iter()
                        .enumerate()
                        .filter_map(|(k, s)| Some((k, (s.location? - mm).abs())))
                        .min_by(|a, b| a.1.total_cmp(&b.1))
                        .map(|(k, _)| k)
                        .ok_or("this scan doesn't say where its slices are: give index or delta")?;
                    self.set_index(k as i64);
                } else {
                    return Err("give index, delta or location_mm".into());
                }
            }
            "window" => {
                if let Some(p) = args.get("preset").and_then(Value::as_str) {
                    self.apply_preset(p)?;
                } else {
                    let w = args
                        .get("width")
                        .and_then(Value::as_f64)
                        .unwrap_or(self.window.width);
                    let c = args
                        .get("center")
                        .and_then(Value::as_f64)
                        .unwrap_or(self.window.center);
                    self.set_window(Window::new(w, c));
                }
            }
            "invert" => {
                self.invert = args
                    .get("on")
                    .and_then(Value::as_bool)
                    .unwrap_or(!self.invert);
            }
            "zoom" => {
                if args.get("fit").and_then(Value::as_bool) == Some(true) {
                    self.zoom = 1.0;
                    self.pan = Vec2::ZERO;
                } else if let Some(z) = args.get("zoom").and_then(Value::as_f64) {
                    self.zoom = (z as f32).clamp(0.1, MOST_ZOOM);
                } else if let Some(f) = args.get("factor").and_then(Value::as_f64) {
                    // About the middle of the view, as the slide's buttons do.
                    self.zoom_about(f as f32, Vec2::ZERO);
                } else {
                    return Err("give fit, zoom or factor".into());
                }
            }
            "overlay" => {
                self.overlay = args
                    .get("on")
                    .and_then(Value::as_bool)
                    .unwrap_or(!self.overlay);
            }
            "touch-window" => {
                let on = args
                    .get("on")
                    .and_then(Value::as_bool)
                    .unwrap_or(self.gestures.swipe != Drag::Contrast);
                self.gestures.swipe = if on { Drag::Contrast } else { Drag::Slices };
            }
            "gestures" => self.gestures = self.gestures.with(args)?,
            "marks" => {
                self.marks.set(args)?;
                self.ctx.request_repaint();
                return Ok(self.marks.json());
            }
            // The same command from an agent: its outlines are its own.
            "marks-by-agent" => {
                self.marks.set_agent(args, &self.all)?;
                self.ctx.request_repaint();
                return Ok(self.marks.agent_json(&self.all));
            }
            "agent-marks" => {
                self.marks.change_agent(args)?;
                self.ctx.request_repaint();
                return Ok(self.marks.agent_json(&self.all));
            }
            "draw" => {
                let shape = args
                    .get("shape")
                    .and_then(Value::as_str)
                    .ok_or("give shape")?;
                match Shape::parse(shape)? {
                    Some(Shape::Place) => {
                        let mm = args["size_mm"].as_array().and_then(|a| {
                            let [w, h] = a.as_slice() else { return None };
                            Some([w.as_f64()?, h.as_f64()?])
                        });
                        let mm = mm
                            .filter(|m| m.iter().all(|v| v.is_finite() && *v > 0.0))
                            .ok_or("give size_mm, the box's width and height")?;
                        // Row then column.
                        let [row, col] = self
                            .series()
                            .pixel_spacing
                            .ok_or("this series gives no pixel size")?;
                        self.marks.place([mm[0] / col, mm[1] / row]);
                    }
                    shape => self.marks.draw(shape),
                }
                self.ctx.request_repaint();
                return Ok(self.marks.json());
            }
            "show-mark" => {
                let id = args.get("id").and_then(Value::as_str).ok_or("give id")?;
                let id = id.to_owned();
                let fill = args.get("fill").and_then(Value::as_f64);
                self.show_mark(&id, fill.map(|f| f as f32))?;
            }
            "outlines" => {
                self.outlines.open(args, &self.ctx)?;
                self.outlines.arrived(&self.all);
                self.ctx.request_repaint();
                return Ok(self.outlines.json(self.series()));
            }
            "structure" => {
                if let Some((uid, k)) = self.outlines.structure(args, &self.ctx)? {
                    let mut all = self.all.iter();
                    if uid != self.series().series_instance_uid
                        && let Some(i) = all.position(|s| s.series_instance_uid == uid)
                    {
                        self.choose(i)?;
                    }
                    self.set_index(k as i64);
                }
                self.ctx.request_repaint();
                return Ok(self.outlines.json(self.series()));
            }
            "rendered" => {
                let k = args
                    .get("slice")
                    .and_then(Value::as_u64)
                    .map_or(self.index, |k| k as usize);
                return match self.plane(k) {
                    Some(Ok(p)) => {
                        let grey = render(&p, self.window, self.invert);
                        let mut out = json!({
                            "slice": k,
                            "width": p.width,
                            "height": p.height,
                            "window": {"width": self.window.width, "center": self.window.center},
                            "invert": self.invert,
                            "fnv1a": format!("{:016x}", fnv1a(&grey)),
                        });
                        if args.get("png").and_then(Value::as_bool) == Some(true) {
                            out["png"] = Value::String(grey_png(p.width, p.height, &grey)?);
                        }
                        Ok(out)
                    }
                    Some(Err(e)) => Err(e),
                    None if k >= self.len() => Err(format!("no slice {k}")),
                    None => Err(format!("slice {k} has not loaded yet")),
                };
            }
            "choose" => {
                let i = args
                    .get("index")
                    .and_then(Value::as_u64)
                    .ok_or("give index")?;
                self.choose(i as usize)?;
            }
            "probe" => {
                let x = args.get("x").and_then(Value::as_u64).ok_or("give x")? as u32;
                let y = args.get("y").and_then(Value::as_u64).ok_or("give y")? as u32;
                let k = args
                    .get("slice")
                    .and_then(Value::as_u64)
                    .map_or(self.index, |k| k as usize);
                return match self.plane(k) {
                    Some(Ok(p)) => match p.get(x, y) {
                        Some(v) => Ok(json!({"slice": k, "x": x, "y": y, "value": v,
                            "unit": self.unit_text()})),
                        None => Err(format!(
                            "({x}, {y}) is outside the {}×{} image",
                            p.width, p.height
                        )),
                    },
                    Some(Err(e)) => Err(e),
                    None if k >= self.len() => Err(format!("no slice {k}")),
                    None => Err(format!("slice {k} has not loaded yet")),
                };
            }
            other => return Err(format!("unknown series command {other}")),
        }
        Ok(self.state_json())
    }

    /// The unit of a value. PET says so if the files don't state one; MR has
    /// none to state.
    fn unit_text(&self) -> &str {
        let s = self.series();
        s.unit().unwrap_or(if s.modality == "PT" {
            "unit not stated"
        } else {
            ""
        })
    }

    /// Draw the series: a toolbar above, the image with corner text, and a
    /// slice scrollbar on the right.
    pub fn ui(&mut self, ui: &mut egui::Ui) -> Asked {
        let mut out = Asked::default();
        if self.toolbar {
            egui::Panel::top("series-toolbar").show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    out = self.toolbar(ui);
                });
            });
        }
        if self.toolbar && !self.outlines.is_empty() {
            let asked = egui::Panel::left("series-outlines")
                .default_size(260.0)
                .show(ui, |ui| {
                    ui.add_space(6.0);
                    egui::ScrollArea::vertical()
                        .auto_shrink(false)
                        .show(ui, |ui| {
                            let on = &self.all[self.current];
                            let asked = crate::series_outlines::list_ui(ui, &self.outlines, on);
                            #[cfg(not(target_arch = "wasm32"))]
                            let asked = self.features.ui(ui, &self.outlines, on).or(asked);
                            asked
                        })
                        .inner
                })
                .inner;
            match asked {
                Some(("outlines", _)) => self.outlines.again(&self.ctx),
                Some((id, args)) if id.contains('.') => out.run = Some((id, args)),
                Some((op, args)) => {
                    if let Err(e) = self.op(op, &args) {
                        log::warn!("{e}");
                    }
                }
                None => {}
            }
        }
        egui::CentralPanel::no_frame().show(ui, |ui| self.canvas_ui(ui));
        out
    }

    fn toolbar(&mut self, ui: &mut egui::Ui) -> Asked {
        let mut out = Asked::default();
        if self.all.len() > 1 {
            let mut pick = self.current;
            egui::ComboBox::from_id_salt("series-pick")
                .selected_text(self.series().label())
                .show_ui(ui, |ui| {
                    for (i, s) in self.all.iter().enumerate() {
                        ui.selectable_value(&mut pick, i, s.label());
                    }
                })
                .response
                .accessible_name("Series");
            if pick != self.current
                && let Err(e) = self.choose(pick)
            {
                log::warn!("{e}");
            }
        } else {
            ui.strong(self.series().label());
        }
        ui.separator();
        ui.label("Window:");
        let modality = self.series().modality.clone();
        let mut names: Vec<&str> = presets(&modality).iter().map(|p| p.0).collect();
        names.extend(["Default", "Auto"]);
        for n in names {
            let on = self.preset.as_deref() == Some(n);
            if ui.selectable_label(on, n).clicked()
                && let Err(e) = self.apply_preset(n)
            {
                log::info!("{e}");
            }
        }
        ui.separator();
        ui.toggle_value(&mut self.invert, "Invert");
        ui.toggle_value(&mut self.overlay, "Overlay text")
            .on_hover_text("Slice, location and window in the corners of the image");
        let mut touch_window = self.gestures.swipe == Drag::Contrast;
        if (ui.input(|i| i.any_touches()) || touch_window)
            && ui
                .toggle_value(&mut touch_window, "W/L")
                .on_hover_text("One finger sets window/level instead of moving through slices")
                .changed()
        {
            self.gestures.swipe = if touch_window {
                Drag::Contrast
            } else {
                Drag::Slices
            };
        }
        if ui
            .button("Fit")
            .on_hover_text("Fit the image to the view")
            .clicked()
        {
            self.zoom = 1.0;
            self.pan = Vec2::ZERO;
        }
        #[cfg(not(target_arch = "wasm32"))]
        if modality == "CT"
            && ui
                .button("Outline anatomy…")
                .on_hover_text("Have a model outline organs, bones, muscles and vessels")
                .clicked()
        {
            out.run = Some(("anatomy.dialog", json!({})));
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button("Close").clicked() {
                out.close = true;
            }
        });
        out
    }

    /// The picture for the slice shown or, while it loads, of the loaded
    /// slice nearest it ([`Self::stand_in`] says which); none if the slice
    /// could not be read.
    fn texture_for(&mut self, ctx: &egui::Context) -> Option<egui::TextureId> {
        let (k, plane) = match self.plane(self.index) {
            Some(Ok(p)) => (self.index, p),
            Some(Err(_)) => return None,
            None => self.loaded.nearest_done(self.index)?,
        };
        self.settle_auto(Some(&plane));
        if let Some((shown, w, inv, t)) = &self.texture
            && *shown == k
            && *w == self.window
            && *inv == self.invert
        {
            return Some(t.id());
        }
        let img = grey_image(&plane, self.window, self.invert);
        let opts = egui::TextureOptions::LINEAR;
        match &mut self.texture {
            Some((shown, w, inv, t)) => {
                t.set(img, opts);
                *shown = k;
                *w = self.window;
                *inv = self.invert;
            }
            None => {
                let t = ctx.load_texture("series-slice", img, opts);
                self.texture = Some((k, self.window, self.invert, t));
            }
        }
        self.texture.as_ref().map(|t| t.3.id())
    }

    /// The slice drawn in place of the one asked for, which is loading.
    fn stand_in(&self) -> Option<usize> {
        let k = self.texture.as_ref()?.0;
        (k != self.index && self.failed().is_none()).then_some(k)
    }

    fn canvas_ui(&mut self, ui: &mut egui::Ui) {
        let full = ui.available_rect_before_wrap();
        // The image fits in `clear`, and the corner text and scrollbar stay
        // inside it.
        let (view, clear) = areas(full, self.insets);
        let bar = Rect::from_min_max(
            Pos2::new(view.max.x, clear.min.y),
            Pos2::new(full.max.x, clear.max.y),
        );
        self.canvas = view;
        self.clear = clear;
        let resp = ui.interact(
            view,
            ui.scope_id().with("series-canvas"),
            egui::Sense::click_and_drag(),
        );
        let painter = ui.painter_at(full);
        painter.rect_filled(full, 0.0, Color32::BLACK);

        // Input: wheel for slices, Ctrl/Cmd+wheel or right drag to zoom,
        // left drag for window/level, middle or Shift+left drag to pan.
        let n = self.len();
        // Keys work wherever the pointer is (just after a click on a window
        // preset, say), unless something else has the keyboard.
        // They are taken from the frame's input, so the slide viewer's
        // arrow-key panning shortcuts do not also run.
        if !ui.ctx().egui_wants_keyboard_input() && (resp.hovered() || !self.keys_on_hover) {
            let keys = ui.input_mut(|i| {
                // Every press counts, also of several since the last frame.
                let mut k = |key| i.count_and_consume_key(egui::Modifiers::NONE, key) as i64;
                (
                    k(egui::Key::ArrowDown) + k(egui::Key::PageDown)
                        - k(egui::Key::ArrowUp)
                        - k(egui::Key::PageUp),
                    k(egui::Key::Home) > 0,
                    k(egui::Key::End) > 0,
                )
            });
            if keys.0 != 0 {
                self.set_index(self.index as i64 + keys.0);
            }
            if keys.1 {
                self.set_index(0);
            }
            if keys.2 {
                self.set_index(n as i64 - 1);
            }
        }
        // Two fingers: pinch to zoom, move to pan.
        let touch = ui.input(|i| i.multi_touch());
        let touching = ui.input(|i| i.any_touches());
        let from_middle = |p: Pos2| p - clear.center();
        if let Some(t) = touch
            && resp.contains_pointer()
        {
            self.zoom_about(t.zoom_delta, from_middle(t.center_pos));
            self.pan += t.translation_delta;
        } else if resp.hovered() {
            let (scroll, zoom, cmd, pointer) = ui.input(|i| {
                (
                    i.smooth_scroll_delta().y,
                    i.zoom_delta(),
                    i.modifiers.command,
                    i.pointer.hover_pos(),
                )
            });
            let at = pointer.map_or(Vec2::ZERO, from_middle);
            if zoom != 1.0 {
                self.zoom_about(zoom, at);
            } else if !cmd && scroll != 0.0 {
                match self.gestures.scroll {
                    Scroll::Slices => self.scroll_slices(scroll, SCROLL_PER_SLICE),
                    // As fast as a slide zooms.
                    Scroll::Zoom => self.zoom_about((scroll * 0.002).exp(), at),
                }
            }
        }
        let shift = ui.input(|i| i.modifiers.shift);
        let d = resp.drag_delta();
        if resp.hovered() {
            if self.marks.shape.is_some() {
                ui.set_cursor_icon(egui::CursorIcon::Crosshair);
            } else if self.slide_tool.is_some() {
                ui.set_cursor_icon(egui::CursorIcon::NotAllowed);
            }
        }
        // Outlines go on the slice asked for, once it is the one in view.
        let in_view = self.texture.as_ref().is_some_and(|t| t.0 == self.index);
        if touch.is_some() {
            // Handled above.
            self.marks.cancel();
        } else if in_view && self.input_marks(&resp, clear) {
            // Drawing.
        } else if let Some(tool) = self.slide_tool
            && (resp.clicked() || resp.dragged_by(egui::PointerButton::Primary))
        {
            // It would change the window, or the slice, in place of drawing.
            if resp.clicked() || resp.drag_started() {
                self.tell = Some(not_on_scans(tool, true));
            }
        } else if resp.dragged_by(egui::PointerButton::Middle) {
            self.pan += d;
        } else if resp.dragged_by(egui::PointerButton::Primary) {
            let does = match (touching, self.gestures.drag, shift) {
                (true, ..) => self.gestures.swipe,
                (_, does, false) => does,
                (_, Drag::Move, true) => Drag::Contrast,
                (.., true) => Drag::Move,
            };
            match does {
                // Swipe up for the next slice, as on a phone's list.
                Drag::Slices => self.scroll_slices(d.y, SWIPE_PER_SLICE),
                Drag::Move => self.pan += d,
                Drag::Contrast if d != Vec2::ZERO => {
                    // OHIF scales window/level drags by the current width, so
                    // a narrow brain window moves finely and a bone window
                    // quickly.
                    let k = (self.window.width / 400.0).clamp(0.25 * self.step, 8.0);
                    let w = self.window.width + f64::from(d.x) * 2.0 * k;
                    let c = self.window.center + f64::from(d.y) * k;
                    self.set_window(Window::new(w, c));
                }
                Drag::Contrast => {}
            }
        } else if resp.dragged_by(egui::PointerButton::Secondary) {
            self.zoom = (self.zoom * (1.0 + d.y * 0.01)).clamp(0.1, MOST_ZOOM);
        }
        if resp.double_clicked() {
            self.zoom = 1.0;
            self.pan = Vec2::ZERO;
        }

        let img = self.image_rect(clear);
        let tex = self.texture_for(ui.ctx());
        if let Some(t) = tex {
            painter.with_clip_rect(view).image(
                t,
                img,
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                Color32::WHITE,
            );
        }
        self.outlines.arrived(&self.all);
        let notice = notice_rect(&painter, clear);
        self.notice = Some(notice);
        self.names.clear();
        if in_view && tex.is_some() {
            let s = &self.all[self.current];
            // Findings go on top: they are the reader's own.
            let over = painter.with_clip_rect(view);
            let published = self.outlines.paint(&over, s, self.index, img);
            let marks = self.marks.paint(&over, s, self.index, img);
            self.names =
                crate::series_names::paint(&over, marks.into_iter().chain(published), notice);
            let most = self.zoom >= MOST_ZOOM;
            self.marks.look_inside(s, self.index, img, clear, most);
        }
        self.hover = resp.hover_pos().and_then(|p| {
            let (x, y) = self.to_pixel(img, p)?;
            let v = match self.plane(self.index) {
                Some(Ok(pl)) => pl.get(x, y)?,
                _ => return None,
            };
            Some((x, y, v))
        });

        // Whether or not the corner text is on: the picture looks complete.
        let below = match self.series().spacing_note() {
            Some(text) => warn_of_spacing(&painter, clear, &text),
            None => clear.min.y,
        };
        // Whatever the corner text says, another slice's picture is marked.
        if let Some(k) = self.stand_in().filter(|_| tex.is_some()) {
            let text = format!("Loading slice {}, showing {}", self.index + 1, k + 1);
            say_which(&painter, clear, below, &text);
        }
        (self.details, self.heading, self.readout) = (None, None, None);
        if self.overlay {
            let ([details, heading], readout) = self.corner_text(&painter, clear, tex.is_none());
            (self.details, self.heading, self.readout) = (Some(details), Some(heading), readout);
        } else if tex.is_none() {
            let msg = match self.failed() {
                Some(e) => format!("Could not show this slice:\n{e}"),
                None => "Loading…".to_owned(),
            };
            painter.text(
                clear.center(),
                egui::Align2::CENTER_CENTER,
                msg,
                egui::FontId::proportional(13.0),
                Color32::from_gray(225),
            );
        }
        // Whether or not the corner text is on. Under the top corner text on
        // a narrow view, where the bottom corners leave no room between them.
        not_for_diagnosis(&painter, clear);
        self.scrollbar(ui, bar, n);
    }

    fn input_marks(&mut self, resp: &egui::Response, clear: Rect) -> bool {
        let img = self.image_rect(clear);
        let s = &self.all[self.current];
        self.marks.input(resp, s, self.index, img)
    }

    /// Move through slices as a scroll or swipe of `d` points adds up, one
    /// for every `per`.
    fn scroll_slices(&mut self, d: f32, per: f32) {
        self.scroll += d;
        let n = (self.scroll / per).trunc();
        if n != 0.0 {
            self.scroll -= n * per;
            self.set_index(self.index as i64 - n as i64);
        }
    }

    /// Returns where the left corners, the lower one first, and then the lower
    /// right one are written on.
    fn corner_text(
        &self,
        painter: &egui::Painter,
        view: Rect,
        waiting: bool,
    ) -> ([Rect; 2], Option<Rect>) {
        let s = self.series();
        let pad = 8.0;
        let put = |pos: Pos2, align, text| on_plate(painter, pos, align, 13.0, text);
        let mut tl = vec![s.modality.clone()];
        if !s.description.is_empty() {
            tl.push(s.description.clone());
        }
        if let Some(p) = s.plane().filter(|_| s.several) {
            tl.push(p.to_owned());
        }
        if !s.body_part.is_empty() {
            tl.push(s.body_part.clone());
        }
        let top = put(
            view.left_top() + Vec2::splat(pad),
            egui::Align2::LEFT_TOP,
            tl.join("\n"),
        );

        let window = format!(
            "W: {} L: {}{}",
            self.number(self.window.width),
            self.number(self.window.center),
            self.preset
                .as_deref()
                .map(|p| format!(" ({p})"))
                .unwrap_or_default()
        );
        let slice = s.slices.get(self.index);
        let mut bl = vec![format!("Im: {} / {}", self.index + 1, s.slices.len())];
        if let Some(mm) = slice.and_then(|s| s.location) {
            bl.push(format!("Loc: {mm:.1} mm"));
        }
        if let Some(t) = s.slice_thickness {
            bl.push(format!("Thick: {t:.1} mm"));
        }
        bl.push(format!("{} × {}", s.cols, s.rows));
        bl.extend(s.unit_note());
        if s.pixel_spacing.is_none() {
            bl.push("Scan gives no pixel size".to_owned());
        }
        if s.skipped > 0 {
            bl.push(format!("{} other images not shown", s.skipped));
        }
        // The page around the canvas has its zoom buttons in the other corner.
        if !self.toolbar {
            bl.push(window.clone());
        }
        // On a view as low as a phone's held sideways, fewer and longer lines:
        // the texts in the two left corners would lie over each other.
        let room = view.max.y - pad - PLATE.y - top.max.y - 4.0;
        let fits = |text: &String| {
            let font = egui::FontId::proportional(13.0);
            let g = painter.layout_no_wrap(text.clone(), font, Color32::WHITE);
            g.size().y + PLATE.y <= room
        };
        let mut lines = (1..=bl.len()).map(|n| {
            let line = |c: &[String]| c.join(" \u{b7} ");
            bl.chunks(n).map(line).collect::<Vec<_>>().join("\n")
        });
        let bl_text = lines.find(fits).unwrap_or_else(|| bl.join(" \u{b7} "));
        let details = put(
            view.left_bottom() + Vec2::new(pad, -pad),
            egui::Align2::LEFT_BOTTOM,
            bl_text,
        );

        let readout = self.toolbar.then(|| {
            put(
                view.right_bottom() - Vec2::splat(pad),
                egui::Align2::RIGHT_BOTTOM,
                format!("{window}\nZoom: {:.0}%", self.zoom * 100.0),
            )
        });

        let loaded = self.loaded_count();
        let mut tr = Vec::new();
        if let Some((x, y, v)) = self.hover {
            let v = format!("{} {}", self.number(v.into()), self.unit_text());
            tr.push(format!("{}  ({x}, {y})", v.trim_end()));
        }
        if !self.done() {
            tr.push(format!("Loading {loaded} / {}", s.slices.len()));
        } else if loaded < s.slices.len() {
            tr.push(format!(
                "{} of {} slices could not be read",
                s.slices.len() - loaded,
                s.slices.len()
            ));
        }
        put(
            view.right_top() + Vec2::new(-pad, pad),
            egui::Align2::RIGHT_TOP,
            tr.join("\n"),
        );

        if waiting {
            let msg = match self.failed() {
                Some(e) => format!("Could not show this slice:\n{e}"),
                None => "Loading…".to_owned(),
            };
            put(view.center(), egui::Align2::CENTER_CENTER, msg);
        }
        ([details, top], readout)
    }

    fn scrollbar(&mut self, ui: &mut egui::Ui, bar: Rect, n: usize) {
        let painter = ui.painter_at(bar);
        painter.rect_filled(bar, 0.0, Color32::from_gray(30));
        if n == 0 {
            return;
        }
        let resp = ui.interact(
            bar,
            ui.scope_id().with("series-bar"),
            egui::Sense::click_and_drag(),
        );
        if (resp.dragged() || resp.clicked())
            && let Some(p) = resp.interact_pointer_pos()
        {
            let f = ((p.y - bar.min.y) / bar.height()).clamp(0.0, 1.0);
            self.set_index((f * (n as f32 - 1.0)).round() as i64);
        }
        // Where the published outlines are, down the bar's left edge.
        for (i, (slices, color)) in self
            .outlines
            .slices(&self.all[self.current])
            .into_iter()
            .enumerate()
        {
            let x = bar.min.x + 1.0 + 3.0 * i as f32;
            if x + 2.0 > bar.max.x {
                break;
            }
            for k in slices {
                let y = |k: usize| bar.min.y + k as f32 / n as f32 * bar.height();
                let r = Rect::from_min_max(Pos2::new(x, y(k)), Pos2::new(x + 2.0, y(k + 1)));
                painter.rect_filled(r, 0.0, color);
            }
        }
        // Where the outlines are, to scroll to.
        for (k, color) in self.marks.slices(&self.all[self.current]) {
            let y = bar.min.y + (k as f32 + 0.5) / n as f32 * bar.height();
            let tick = Rect::from_center_size(
                Pos2::new(bar.center().x, y),
                Vec2::new(bar.width() - 2.0, 3.0),
            );
            painter.rect_filled(tick, 1.0, color);
        }
        let h = (bar.height() / n as f32).max(12.0);
        let f = if n > 1 {
            self.index as f32 / (n as f32 - 1.0)
        } else {
            0.0
        };
        let y = bar.min.y + f * (bar.height() - h);
        let thumb = Rect::from_min_size(
            Pos2::new(bar.min.x + 2.0, y),
            Vec2::new(bar.width() - 4.0, h),
        );
        painter.rect_filled(thumb, 3.0, Color32::from_gray(150));
    }
}

/// A 64-bit FNV-1a hash: rendered slices compared across builds (desktop
/// against the browser) without sending the pixels.
fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, &b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    })
}

fn grey_png(w: u32, h: u32, grey: &[u8]) -> Result<String, String> {
    use base64::Engine;
    use image::ImageEncoder;
    let mut out = Vec::new();
    image::codecs::png::PngEncoder::new(&mut out)
        .write_image(grey, w, h, image::ExtendedColorType::L8)
        .map_err(|e| e.to_string())?;
    Ok(base64::engine::general_purpose::STANDARD.encode(out))
}

// ---------------------------------------------------------------------------
// Commands

pub struct SeriesCommands;

fn op(v: &mut dyn Viewer, name: &str, args: &Value) -> CommandResult {
    v.series_op(name, args)
}

fn obj(props: Value, required: &[&str]) -> Value {
    json!({"type": "object", "properties": props, "required": required})
}

fn with_args(
    id: &'static str,
    label: &'static str,
    name: &'static str,
    params: Value,
    description: &'static str,
) -> Command {
    Command::with_args(id, label, Menu::View, params, move |v, args| {
        op(v, name, args)
    })
    .describe(description)
    .hidden()
}

impl Extension for SeriesCommands {
    fn name(&self) -> &'static str {
        "series"
    }

    fn register(&self, r: &mut Registry) {
        r.add(with_args(
            "series.open",
            "Open DICOM series",
            "open",
            obj(
                json!({"path": {"type": "string", "description": "Desktop: a DICOM file or a folder of them (CT, MRI, PET); searched four folders deep"},
                       "project": {"type": "string", "description": "With study: the server project whose DICOM archive holds it"},
                       "study": {"type": "string", "description": "A Study Instance UID in that project's archive"},
                       "series": {"type": "string", "description": "Only this Series Instance UID of the study"},
                       "server": {"type": "string", "description": "Which signed-in server (default: the first; in the browser, this page's)"},
                       "source": {"type": "string", "description": "Another series source: idc:<CRDC series UUID> reads one series straight from the Imaging Data Commons' public bucket (idc-nc:<UUID> if the licence is CC BY-NC, idc-2:<UUID> for its second bucket)"},
                       "index": {"type": "string", "description": "With source idc:...: a URL of the series' slice headers (JSON) that a site keeps, for a faster first slice"},
                       "slice": {"type": "integer", "minimum": 0, "description": "The slice to show first, from 0 in patient order (default: the middle)"},
                       "show": {"type": "string", "enum": ["only", "beside", "hidden"], "description": "Web viewer: keep the open slide, and show the series alone over it, beside it, or not yet (see series.show). Left out, the slide closes"}}),
                &[],
            ),
            "Open a radiology series in the slice viewer: from DICOM files on disk (path), a study in a server project's DICOM archive (project and study), or a public IDC series (source idc:<uuid>). Returns the series found and the view, or {opening} while a fetched listing is on its way.",
        ));
        r.add(
            with_args(
                "series.state",
                "Series view",
                "state",
                obj(json!({}), &[]),
                "The open series: modality, size, spacing, what is wrong with it (spacing_note: slices missing or unevenly spaced), unit of its values, slice shown, window, loading progress.",
            )
            .read_only(),
        );
        r.add(with_args(
            "series.slice",
            "Go to slice",
            "slice",
            obj(
                json!({"index": {"type": "integer", "minimum": 0, "description": "Slice number from 0, in patient order"},
                       "delta": {"type": "integer", "description": "Move this many slices"},
                       "location_mm": {"type": "number", "description": "The slice nearest this position along the series normal"}}),
                &[],
            ),
            "Show another slice by number, by a step, or by position in mm.",
        ));
        r.add(with_args(
            "series.window",
            "Set window/level",
            "window",
            obj(
                json!({"preset": {"type": "string", "description": "CT: Soft tissue, Lung, Liver, Bone, Brain; any series: Default (the file's), Auto (1st to 99th percentile of the whole series; window_settling in the answer says that slices it needs are still loading)"},
                       "width": {"type": "number", "exclusiveMinimum": 0, "description": "At least 1, or less on a PET series whose values lie close together"}, "center": {"type": "number"}}),
                &[],
            ),
            "Set the display window by preset or by width and centre (level), in the series' own unit (HU for CT; unit in series.state).",
        ));
        r.add(with_args(
            "series.invert",
            "Invert series",
            "invert",
            obj(
                json!({"on": {"type": "boolean", "description": "Default: toggle"}}),
                &[],
            ),
            "Show the series black on white, or back.",
        ));
        r.add(with_args(
            "series.zoom",
            "Zoom series",
            "zoom",
            obj(
                json!({"fit": {"type": "boolean"}, "zoom": {"type": "number", "description": "1 fits the view"},
                       "factor": {"type": "number"}}),
                &[],
            ),
            "Zoom the slice view: fit it, set a zoom (1 = fit) or multiply by a factor.",
        ));
        r.add(with_args(
            "series.overlay",
            "Series overlay",
            "overlay",
            obj(
                json!({"on": {"type": "boolean", "description": "Default: toggle"}}),
                &[],
            ),
            "Show or hide the corner text (slice, location, window) over the image.",
        ));
        r.add(with_args(
            "series.show",
            "Show series with slide",
            "show",
            obj(
                json!({"mode": {"type": "string", "enum": ["only", "beside", "hidden"], "description": "only: the series; beside: the series and the slide side by side (one above the other on a tall screen); hidden: the slide"}}),
                &["mode"],
            ),
            "Web viewer: which of the open series and the open slide is on screen. Both stay open where they were, each with its own place, zoom and contrast. Side by side they move on their own: the scan and the slide are not registered.",
        ));
        r.add(with_args(
            "series.gestures",
            "Series mouse and touch",
            "gestures",
            obj(
                json!({"scroll": {"type": "string", "enum": ["slices", "zoom"], "description": "The mouse wheel (default: slices)"},
                       "drag": {"type": "string", "enum": ["contrast", "move"], "description": "A left drag (default: contrast, that is window/level); Shift does the other"},
                       "swipe": {"type": "string", "enum": ["slices", "contrast", "move"], "description": "One finger on a touch screen (default: slices)"}}),
                &[],
            ),
            "What scrolling, dragging and swiping do over a series, for every series opened in this window: as in a radiology viewer (the default), or as on a slide (zoom and move). What is left out stays as it is.",
        ));
        r.add(with_args(
            "series.marks",
            "Show marks on series",
            "marks",
            obj(
                json!({"marks": {"type": "array", "description": "Replaces those you gave before; empty for none",
                    "items": {"type": "object", "required": ["id", "series", "instance", "points"], "properties": {
                        "id": {"type": "string"},
                        "series": {"type": "string", "description": "Series Instance UID"},
                        "instance": {"type": "string", "description": "SOP Instance UID of the slice"},
                        "points": {"type": "array", "description": "[column, row] in the slice's pixels", "items": {"type": "array", "items": {"type": "number"}}},
                        "closed": {"type": "boolean", "description": "Default true; false for a line"},
                        "name": {"type": "string"},
                        "color": {"type": "string", "description": "#rrggbb"},
                        "selected": {"type": "boolean"},
                        "opens": {"type": "boolean", "description": "Say in the page state (marks.inside) when it fills the view"},
                        "dashed": {"type": "boolean", "description": "Draw it in dashes: a program placed it and nobody has checked it"}}}}}),
                &["marks"],
            ),
            "Outline things on the open series, each on its own slice, with its name and a tick on the slice scrollbar. Give each a name; the person sees them on the scan and, in the browser, in a list beside it. They are not saved: they go when the scan is closed. The project's findings, also shown this way, stay as they are.",
        ));
        r.add(with_args(
            "series.agent-marks",
            "Agent's marks on series",
            "agent-marks",
            obj(
                json!({"visible": {"type": "boolean", "description": "Hide them, or show them again"},
                       "remove": {"type": "array", "items": {"type": "string"}, "description": "Ids of marks to take off"}}),
                &[],
            ),
            "The outlines an agent put on the open series with series.marks: each with its slice, points and pixel spacing in mm (row, column). Can hide them or take some off.",
        ));
        r.add(with_args(
            "series.draw",
            "Draw on series",
            "draw",
            obj(
                json!({"shape": {"type": "string", "enum": ["ellipse", "rectangle", "freehand", "line", "place", "none"], "description": "place: a box of size_mm put down with a click; none: stop drawing"},
                    "size_mm": {"type": "array", "items": {"type": "number"}, "description": "For place: width and height"}}),
                &["shape"],
            ),
            "Web viewer: let the person draw one outline or line on the slice shown with the next drag. The page keeps it as a finding.",
        ));
        r.add(with_args(
            "series.show-mark",
            "Go to mark",
            "show-mark",
            obj(
                json!({"id": {"type": "string"},
                    "fill": {"type": "number", "description": "Zoom until the mark takes up this share of the view (0 to 1)"}}),
                &["id"],
            ),
            "Go to the slice a mark given to series.marks is on.",
        ));
        r.add(with_args(
            "series.outlines",
            "Show published outlines",
            "outlines",
            obj(
                json!({"sources": {"type": "array", "items": {"type": "string"}, "description": "idc:<CRDC series UUID> of a mask or radiotherapy contours in the Imaging Data Commons' public bucket (idc-nc:<UUID> if the licence is CC BY-NC) or, on the desktop, the path of a DICOM Segmentation or RTSTRUCT file. Replaces those shown before; empty for none"},
                       "listed": {"type": "boolean", "description": "A public list has these down for the open scan: one that names no published scan is then placed by its frame of reference"},
                       "software": {"type": "array", "items": {"type": "array", "items": {"type": "string"}}, "description": "Every mask of that list that only software made, shown or not, as [source, name]: they are drawn dashed, and keep their colours whichever are shown"}}),
                &["sources"],
            ),
            "Outlines stored with the scan (in its folder, or its study in the project's DICOM archive) show by themselves and are listed by series.state with stored: true; this keeps them. It adds what others have marked on the open series, from their published masks (DICOM Segmentation) and radiotherapy contours (RTSTRUCT). A file shows only on the scan it was drawn on. Returns each one's structures and the slices they are on; status is loading until it has been fetched. On a scan opened from the desktop's data catalog, outlines that only software made (only_software: true) are listed with status waiting and read when series.structure turns them on; nobody drew or corrected them, so say so whenever you report them. Nothing is measured, and nothing is saved.",
        ));
        r.add(with_args(
            "series.structure",
            "Show or go to structure",
            "structure",
            obj(
                json!({"source": {"type": "string", "description": "The source of one of the outlines in series.state"},
                       "number": {"type": "integer", "minimum": 1, "description": "The structure's number in that file (default: all of them)"},
                       "numbers": {"type": "array", "items": {"type": "integer", "minimum": 1}, "description": "Several of them"},
                       "on": {"type": "boolean", "description": "Show or hide it. For outlines with status waiting, true reads them, all structures at once"},
                       "go": {"type": "boolean", "description": "Go to the slice that shows most of it, and show it"}}),
                &["source"],
            ),
            "Show or hide one structure of the outlines on the scan, published or stored with it, or go to the slice that shows most of it, on whichever series of the study that is.",
        ));
        r.add(with_args(
            "series.touch-window",
            "Touch window/level",
            "touch-window",
            obj(
                json!({"on": {"type": "boolean", "description": "Default: toggle"}}),
                &[],
            ),
            "On a touch screen, make one finger set window/level (on) or move through slices (off, the default).",
        ));
        r.add(
            with_args(
                "series.rendered",
                "Rendered slice",
                "rendered",
                obj(
                    json!({"slice": {"type": "integer", "minimum": 0, "description": "Default: the slice shown"},
                           "png": {"type": "boolean", "description": "Also return the 8-bit slice as a base64 PNG"}}),
                    &[],
                ),
                "A slice as shown with the current window and invert, at its own size: a hash of its 8-bit pixels (to compare builds) and optionally a PNG.",
            )
            .read_only(),
        );
        r.add(with_args(
            "series.choose",
            "Choose series",
            "choose",
            obj(
                json!({"index": {"type": "integer", "minimum": 0}}),
                &["index"],
            ),
            "Show another series found at the opened path (see the state's series list).",
        ));
        r.add(
            with_args(
                "series.probe",
                "Pixel value",
                "probe",
                obj(
                    json!({"x": {"type": "integer", "minimum": 0}, "y": {"type": "integer", "minimum": 0},
                           "slice": {"type": "integer", "minimum": 0, "description": "Default: the slice shown"}}),
                    &["x", "y"],
                ),
                "The value at a pixel (column x, row y) of a slice, with its unit: HU for CT, the files' own for PET, which Patina does not turn into SUV.",
            )
            .read_only(),
        );
        r.add(with_args(
            "series.close",
            "Close series",
            "close",
            obj(json!({}), &[]),
            "Close the slice viewer.",
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn series(n: usize) -> Series {
        let dir = tempfile::tempdir().unwrap();
        let p = patina_radiology::testing::Phantom {
            slices: n,
            ..Default::default()
        };
        patina_radiology::testing::write_phantom(dir.path(), &p).unwrap();
        patina_radiology::scan(dir.path()).unwrap().remove(0)
    }

    #[test]
    fn loaders_take_the_nearest_slice_first_and_follow_the_view() {
        let s = series(10);
        let l = Loaded::new(&s, 4, (1, false));
        let mut order = Vec::new();
        while let Some(k) = l.next() {
            order.push(k);
            if order.len() == 3 {
                // A jump to the end while loading: the rest start there.
                l.want.store(9, Ordering::Relaxed);
            }
        }
        assert_eq!(&order[..3], &[4, 5, 3]);
        assert_eq!(&order[3..6], &[9, 8, 7]);
        let mut all = order.clone();
        all.sort();
        assert_eq!(all, (0..10).collect::<Vec<_>>(), "each slice once");
    }

    #[test]
    fn over_a_network_every_eighth_slice_comes_before_the_gaps() {
        let s = series(40);
        let l = Loaded::new(&s, 20, (1, true));
        let order: Vec<usize> = std::iter::from_fn(|| l.next()).collect();
        assert_eq!(&order[..5], &[20, 21, 19, 22, 18]);
        assert_eq!(&order[5..10], &[24, 16, 32, 8, 0]);
        assert_eq!(&order[10..12], &[23, 17]);
        let mut all = order.clone();
        all.sort();
        assert_eq!(all, (0..40).collect::<Vec<_>>(), "each slice once");
        // What stands in for a slice not loaded yet.
        l.put(16, Ok(Arc::new(decode_pixels_for_test(&s))));
        l.put(24, Ok(Arc::new(decode_pixels_for_test(&s))));
        assert_eq!(l.nearest_done(18).map(|n| n.0), Some(16));
        assert_eq!(l.nearest_done(39).map(|n| n.0), Some(24));
    }

    #[test]
    fn loaders_keep_to_the_budget_around_the_view() {
        let s = series(40);
        let mut l = Loaded::new(&s, 0, (1, false));
        l.cap = 16;
        let plane = || Ok(Arc::new(decode_pixels_for_test(&s)));
        // Only slices within half the budget of the view are fetched.
        let mut got = Vec::new();
        while let Some(k) = l.next() {
            got.push(k);
            l.put(k, plane());
        }
        assert_eq!(got, (0..=7).collect::<Vec<_>>());
        // Moving on fetches more and drops the farthest to stay in budget.
        l.want.store(30, Ordering::Relaxed);
        while let Some(k) = l.next() {
            l.put(k, plane());
        }
        let s = l.slots.lock().unwrap();
        let kept: Vec<usize> = (0..40)
            .filter(|&i| matches!(s[i], Slot::Done(Ok(_))))
            .collect();
        assert_eq!(kept.len(), 16);
        assert!(
            kept.iter().filter(|&&k| k.abs_diff(30) <= 7).count() == 15,
            "{kept:?}"
        );
    }

    fn decode_pixels_for_test(s: &Series) -> Plane {
        Plane {
            width: s.cols,
            height: s.rows,
            values: patina_radiology::Values::I16(vec![0; (s.cols * s.rows) as usize]),
        }
    }

    /// Gives slice 7 early, then the whole series the next time it is asked.
    struct Slow(Series);

    #[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
    impl SeriesSource for Slow {
        fn name(&self) -> String {
            "slow".into()
        }
        async fn find(&self) -> patina_radiology::Result<Found> {
            Ok(Found {
                series: vec![self.0.clone()],
                outlines: Vec::new(),
            })
        }
        async fn find_showing(
            &self,
            early: &(dyn Fn(Early) + Send + Sync),
        ) -> patina_radiology::Result<Found> {
            let mut series = self.0.clone();
            series.slices = series.slices.split_off(6);
            early(Early {
                series,
                index: 1,
                plane: decode_pixels_for_test(&self.0),
            });
            let mut asked = false;
            std::future::poll_fn(|cx| {
                cx.waker().wake_by_ref();
                match std::mem::replace(&mut asked, true) {
                    true => std::task::Poll::Ready(()),
                    false => std::task::Poll::Pending,
                }
            })
            .await;
            self.find().await
        }
        async fn pixels(
            &self,
            _: &Series,
            k: usize,
        ) -> patina_radiology::Result<patina_radiology::SlicePixels> {
            Err(patina_radiology::Error::Unsupported(format!("slice {k}")))
        }
    }

    #[test]
    fn a_slice_read_early_is_shown_and_then_stands_in() {
        let ctx = egui::Context::default();
        let source: Source = Arc::new(Slow(series(10)));
        let opened = SeriesView::open_source(source.clone(), None, &ctx).unwrap();
        let Opened::Pending(mut p) = opened else {
            panic!("the listing takes a while");
        };
        assert!(p.has_slice());
        let mut drawn = false;
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            drawn = p.ui(ui, [0.0; 4]);
        });
        out.textures_delta.clear();
        assert!(drawn);
        let view = (0..500)
            .find_map(|_| {
                std::thread::sleep(std::time::Duration::from_millis(5));
                p.poll(&ctx)
            })
            .unwrap()
            .unwrap();
        assert_eq!((view.len(), view.index), (10, 5), "opens in the middle");
        assert_eq!(view.loaded.nearest_done(5).map(|n| n.0), Some(7));

        // A link to a slice waits for that slice.
        let opened = SeriesView::open_source(source, Some(2), &ctx).unwrap();
        let Opened::Ready(view) = opened else {
            panic!("nothing shown first");
        };
        assert_eq!(view.index, 2);
        assert!(view.loaded.nearest_done(2).is_none());
    }

    #[test]
    fn view_scrolls_windows_and_probes() {
        let dir = tempfile::tempdir().unwrap();
        let p = patina_radiology::testing::Phantom::default();
        patina_radiology::testing::write_phantom(dir.path(), &p).unwrap();
        let ctx = egui::Context::default();
        let mut v = SeriesView::open(dir.path(), &ctx).unwrap();
        assert_eq!(v.len(), p.slices);
        assert_eq!(v.index, p.slices / 2);
        assert_eq!(v.preset.as_deref(), Some("Soft tissue"));
        for _ in 0..500 {
            if v.loaded_count() == p.slices {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(v.loaded_count(), p.slices);
        v.op("slice", &json!({"index": 0})).unwrap();
        let r = v.op("probe", &json!({"x": 0, "y": 0})).unwrap();
        assert_eq!(r["value"], json!(-1000.0));
        assert_eq!(r["unit"], "HU");
        let s = v.op("window", &json!({"preset": "lung"})).unwrap();
        assert_eq!(s["window"], json!({"width": 1500.0, "center": -600.0}));
        assert_eq!(s["preset"], "Lung");
        let s = v.op("slice", &json!({"delta": -5})).unwrap();
        assert_eq!(s["slice"], 0, "clamped");
        let s = v.op("slice", &json!({"location_mm": 1000.0})).unwrap();
        assert_eq!(s["slice"], p.slices - 1);
        assert!(v.op("window", &json!({"preset": "nope"})).is_err());
        assert!(v.op("probe", &json!({"x": 999, "y": 0})).is_err());
    }

    /// A phantom written as PET, each slice with a scale of its own.
    fn pet(dir: &std::path::Path, slope: f64, units: Option<&str>) {
        let p = patina_radiology::testing::Phantom {
            slices: 40,
            modality: "PT".into(),
            pet_slope: Some(slope),
            units: units.map(Into::into),
            ..Default::default()
        };
        patina_radiology::testing::write_phantom(dir, &p).unwrap();
    }

    /// The series in `dir` opened at `slice`, once its window is final.
    fn opened(dir: &std::path::Path, slice: usize) -> SeriesView {
        let ctx = egui::Context::default();
        let source: Source = Arc::new(patina_radiology::DiskSource { path: dir.into() });
        let Ok(Opened::Ready(mut v)) = SeriesView::open_source(source, Some(slice), &ctx) else {
            panic!("a folder opens at once");
        };
        for _ in 0..2000 {
            let _ = v.texture_for(&ctx);
            if v.done() && !v.settling() {
                return *v;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("the window did not settle");
    }

    #[test]
    fn a_series_opens_with_one_auto_window_at_any_slice() {
        let dir = tempfile::tempdir().unwrap();
        pet(dir.path(), 0.4, Some("BQML"));
        let first = opened(dir.path(), 0);
        assert_eq!(first.preset.as_deref(), Some("Auto"));
        for k in [7, 20, 39] {
            let mut v = opened(dir.path(), k);
            assert_eq!(v.window, first.window, "opened at slice {k}");
            // Nor does asking for it change it.
            v.op("window", &json!({"width": 50, "center": 20})).unwrap();
            let s = v.op("window", &json!({"preset": "Auto"})).unwrap();
            assert_eq!(s["window_settling"], false);
            assert_eq!(v.window, first.window, "asked for on slice {k}");
        }
    }

    #[test]
    fn the_auto_window_waits_for_slices_past_the_budget() {
        let dir = tempfile::tempdir().unwrap();
        pet(dir.path(), 0.4, None);
        let s = patina_radiology::scan(dir.path()).unwrap().remove(0);
        let mut l = Loaded::new(&s, 0, (1, false));
        l.cap = 16;
        l.ask_auto();
        let mut got = Vec::new();
        while let Some(k) = l.next() {
            got.push(k);
            l.put(
                k,
                patina_radiology::decode_slice(&s, k)
                    .map(Arc::new)
                    .map_err(|e| e.to_string()),
            );
        }
        assert_eq!(&got[..10], &[0, 2, 6, 11, 15, 20, 24, 28, 33, 37]);
        assert!(l.auto_window().unwrap().is_some());
        assert!(!l.has_work(), "none of them is fetched again");
    }

    #[test]
    fn pet_with_tiny_values_opens_readable_and_one_level_is_shown() {
        // As uncorrected PET is stored: values around 0.0005.
        let dir = tempfile::tempdir().unwrap();
        pet(dir.path(), 4e-8, Some("PROPCPS"));
        let mut v = opened(dir.path(), 20);
        assert!(v.window.width < 0.01, "{:?}", v.window);
        let Some(Ok(p)) = v.plane(20) else {
            panic!("loaded")
        };
        let grey = render(&p, v.window, false);
        let at = |x: usize, y: usize| grey[y * 64 + x];
        assert_eq!(at(0, 0), 0, "air");
        assert!((40..215).contains(&at(32, 12)), "body: {}", at(32, 12));
        let page = v.page_json();
        let text = page["window_text"][1].as_str().unwrap();
        assert!(text.parse::<f64>().unwrap() > 0.0, "level {text}");
        assert!(page["window_step"].as_f64().unwrap() < 1e-4);
        // It can be set as finely.
        let s = v
            .op("window", &json!({"width": 0.002, "center": 0.001}))
            .unwrap();
        assert_eq!(s["window"]["width"], 0.002);
    }

    #[test]
    fn pet_values_carry_the_files_unit() {
        for (code, unit, note) in [
            (Some("BQML"), "Bq/mL", "Values: Bq/mL, not SUV"),
            (Some("GML"), "g/mL", "Values: SUV, g/mL"),
            (None, "unit not stated", "Values: unit not stated"),
        ] {
            let dir = tempfile::tempdir().unwrap();
            pet(dir.path(), 0.4, code);
            let mut v = opened(dir.path(), 3);
            let r = v.op("probe", &json!({"x": 32, "y": 12})).unwrap();
            assert_eq!(r["unit"], unit);
            assert_eq!(v.state_json()["unit_note"], note);
        }
    }
}
