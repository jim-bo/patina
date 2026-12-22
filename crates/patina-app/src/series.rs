//! The radiology slice viewer (R0 in the radiology plan): a CT, MR or PET
//! series from DICOM files on disk, one slice at a time.
//!
//! Controls follow the OHIF viewer that the Imaging Data Commons runs, so
//! they feel familiar to radiology users: the mouse wheel moves through
//! slices, a left drag sets window/level (right and left for width, up and
//! down for level), a right drag zooms, a middle drag (or Shift and left
//! drag) pans. Window presets are the OHIF ones. Corner text shows where
//! you are and the window, never patient details.
//!
//! Slices decode on a worker thread from the middle outwards, so the first
//! picture shows while the rest load. Each command is in [`SeriesCommands`]
//! so scripts and agents (over MCP) drive the same view.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use egui::{Color32, Pos2, Rect, Vec2};
use patina_api::{Command, CommandResult, Extension, Menu, Registry, Value, Viewer, json};
use patina_radiology::{Plane, Series, Window, decode_slice, presets, render};

/// Scroll distance, in points, for one slice: about one mouse-wheel notch.
const SCROLL_PER_SLICE: f32 = 40.0;

/// Whether `target` is a local DICOM file or folder of radiology images
/// (not whole-slide microscopy, which opens as a slide).
pub fn is_series_target(target: &str) -> bool {
    let p = Path::new(target);
    p.exists() && patina_radiology::is_radiology(p)
}

type Slot = Option<Result<Arc<Plane>, String>>;

/// Decoded slices, filled in by the loader thread.
struct Loaded {
    slots: Mutex<Vec<Slot>>,
    cancel: AtomicBool,
}

/// Decode order: the middle slice first, then outwards, so the first
/// picture shown is ready soonest.
fn middle_out(n: usize, from: usize) -> Vec<usize> {
    let mut v = Vec::with_capacity(n);
    if n == 0 {
        return v;
    }
    let from = from.min(n - 1);
    v.push(from);
    for d in 1..n {
        if from + d < n {
            v.push(from + d);
        }
        if d <= from {
            v.push(from - d);
        }
    }
    v
}

fn spawn_loader(series: Arc<Series>, start: usize, ctx: egui::Context) -> Arc<Loaded> {
    let loaded = Arc::new(Loaded {
        slots: Mutex::new(vec![None; series.slices.len()]),
        cancel: AtomicBool::new(false),
    });
    let l = loaded.clone();
    let spawned = std::thread::Builder::new()
        .name("series-loader".into())
        .spawn(move || {
            for k in middle_out(series.slices.len(), start) {
                if l.cancel.load(Ordering::Relaxed) {
                    return;
                }
                let r = decode_slice(&series, k)
                    .map(Arc::new)
                    .map_err(|e| e.to_string());
                if let Ok(mut s) = l.slots.lock() {
                    s[k] = Some(r);
                }
                ctx.request_repaint();
            }
        });
    if let Err(e) = spawned {
        log::warn!("series loader: {e}");
    }
    loaded
}

/// An open series and how it is shown.
pub struct SeriesView {
    pub path: PathBuf,
    /// Every series found at `path`; `current` is the one shown.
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
    loaded: Arc<Loaded>,
    texture: Option<(usize, Window, bool, egui::TextureHandle)>,
    scroll: f32,
    /// Cursor position in image pixels and its value, while hovering.
    hover: Option<(u32, u32, f32)>,
    /// The view's rectangle last frame, for commands and screenshots.
    pub canvas: Rect,
    ctx: egui::Context,
}

impl Drop for SeriesView {
    fn drop(&mut self) {
        self.loaded.cancel.store(true, Ordering::Relaxed);
    }
}

impl SeriesView {
    /// Find the series at `path` (a DICOM file or folder) and start
    /// loading the largest, or the one the file belongs to.
    pub fn open(path: &Path, ctx: &egui::Context) -> Result<Self, String> {
        let all: Vec<Arc<Series>> = patina_radiology::scan(path)
            .map_err(|e| e.to_string())?
            .into_iter()
            .map(Arc::new)
            .collect();
        let series = all[0].clone();
        let index = series.slices.len() / 2;
        let loaded = spawn_loader(series.clone(), index, ctx.clone());
        let mut v = Self {
            path: path.to_path_buf(),
            all,
            current: 0,
            index,
            window: Window::new(400.0, 40.0),
            preset: None,
            invert: series.inverted,
            zoom: 1.0,
            pan: Vec2::ZERO,
            loaded,
            texture: None,
            scroll: 0.0,
            hover: None,
            canvas: Rect::NOTHING,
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
        self.loaded.cancel.store(true, Ordering::Relaxed);
        self.current = i;
        let s = self.all[i].clone();
        self.index = s.slices.len() / 2;
        self.invert = s.inverted;
        self.loaded = spawn_loader(s, self.index, self.ctx.clone());
        self.texture = None;
        self.zoom = 1.0;
        self.pan = Vec2::ZERO;
        self.reset_window();
        Ok(())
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
                self.window = w;
            }
            None => {
                // No window in the file and no presets (MR, PET): work one
                // out from the first slice that decodes.
                self.preset = Some("Auto".to_owned());
            }
        }
    }

    fn plane(&self, k: usize) -> Option<Result<Arc<Plane>, String>> {
        self.loaded
            .slots
            .lock()
            .ok()
            .and_then(|s| s.get(k).cloned().flatten())
    }

    /// Slices decoded so far.
    pub fn loaded_count(&self) -> usize {
        self.loaded
            .slots
            .lock()
            .map(|s| s.iter().filter(|x| matches!(x, Some(Ok(_)))).count())
            .unwrap_or(0)
    }

    /// Every slice has been tried, whether it decoded or not.
    pub fn done(&self) -> bool {
        self.loaded
            .slots
            .lock()
            .is_ok_and(|s| s.iter().all(Option::is_some))
    }

    /// Why the slice on screen could not be read, if it could not.
    fn failed(&self) -> Option<String> {
        self.loaded
            .slots
            .lock()
            .ok()
            .and_then(|s| match s.get(self.index) {
                Some(Some(Err(e))) => Some(e.clone()),
                _ => None,
            })
    }

    pub fn set_index(&mut self, k: i64) {
        let n = self.len() as i64;
        self.index = k.clamp(0, (n - 1).max(0)) as usize;
    }

    pub fn set_window(&mut self, w: Window) {
        self.window = Window::new(w.width.max(1.0), w.center);
        self.preset = presets(&self.series().modality)
            .iter()
            .find(|(_, p)| *p == self.window)
            .map(|(n, _)| (*n).to_owned());
    }

    /// Apply a named preset: one of [`presets`], `Default` (the file's
    /// own window) or `Auto` (1st to 99th percentile of this slice).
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
            match self.plane(self.index) {
                Some(Ok(p)) => {
                    self.window = p.auto_window();
                    self.preset = Some("Auto".to_owned());
                    Ok(())
                }
                _ => Err("this slice has not loaded yet".into()),
            }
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
        let s = self.series();
        let w = s.cols as f32 * s.pixel_aspect() as f32;
        let h = s.rows as f32;
        let fit = (view.width() / w).min(view.height() / h);
        let size = Vec2::new(w, h) * fit * self.zoom;
        Rect::from_center_size(view.center() + self.pan, size)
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
            "path": self.path.display().to_string(),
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
            "slices": s.slices.len(),
            "skipped": s.skipped,
            "loaded": self.loaded_count(),
            "slice": self.index,
            "location_mm": slice.map(|x| x.location),
            "sop_instance_uid": slice.map(|x| x.sop_instance_uid.clone()),
            "window": {"width": self.window.width, "center": self.window.center},
            "preset": self.preset,
            "presets": presets(&s.modality).iter().map(|p| p.0).collect::<Vec<_>>(),
            "invert": self.invert,
            "zoom": self.zoom,
            "error": self.failed(),
        })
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
                        .min_by(|a, b| {
                            (a.1.location - mm)
                                .abs()
                                .total_cmp(&(b.1.location - mm).abs())
                        })
                        .map_or(0, |(k, _)| k);
                    self.index = k;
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
                    self.zoom = (z as f32).clamp(0.1, 32.0);
                } else if let Some(f) = args.get("factor").and_then(Value::as_f64) {
                    self.zoom = (self.zoom * f as f32).clamp(0.1, 32.0);
                } else {
                    return Err("give fit, zoom or factor".into());
                }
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
                            "unit": if self.series().modality == "CT" { "HU" } else { "" }})),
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

    /// Draw the series: a toolbar above, the image with corner text, and a
    /// slice scrollbar on the right. Returns true if the view asked to close.
    pub fn ui(&mut self, ui: &mut egui::Ui) -> bool {
        let mut close = false;
        egui::Panel::top("series-toolbar").show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                close = self.toolbar(ui);
            });
        });
        egui::CentralPanel::no_frame().show(ui, |ui| self.canvas_ui(ui));
        close
    }

    fn toolbar(&mut self, ui: &mut egui::Ui) -> bool {
        let mut close = false;
        if self.all.len() > 1 {
            let mut pick = self.current;
            egui::ComboBox::from_id_salt("series-pick")
                .selected_text(self.series().label())
                .show_ui(ui, |ui| {
                    for (i, s) in self.all.iter().enumerate() {
                        ui.selectable_value(&mut pick, i, s.label());
                    }
                });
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
        if ui
            .button("Fit")
            .on_hover_text("Fit the image to the view")
            .clicked()
        {
            self.zoom = 1.0;
            self.pan = Vec2::ZERO;
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button("Close").clicked() {
                close = true;
            }
        });
        close
    }

    fn texture_for(&mut self, ctx: &egui::Context) -> Option<egui::TextureId> {
        if let Some((k, w, inv, t)) = &self.texture
            && *k == self.index
            && *w == self.window
            && *inv == self.invert
        {
            return Some(t.id());
        }
        let plane = match self.plane(self.index) {
            Some(Ok(p)) => p,
            _ => return self.texture.as_ref().map(|t| t.3.id()),
        };
        if self.preset.as_deref() == Some("Auto") && self.texture.is_none() {
            self.window = plane.auto_window();
        }
        let grey = render(&plane, self.window, self.invert);
        let img = egui::ColorImage::from_gray([plane.width as usize, plane.height as usize], &grey);
        let opts = egui::TextureOptions::LINEAR;
        match &mut self.texture {
            Some((k, w, inv, t)) => {
                t.set(img, opts);
                *k = self.index;
                *w = self.window;
                *inv = self.invert;
            }
            None => {
                let t = ctx.load_texture("series-slice", img, opts);
                self.texture = Some((self.index, self.window, self.invert, t));
            }
        }
        self.texture.as_ref().map(|t| t.3.id())
    }

    fn canvas_ui(&mut self, ui: &mut egui::Ui) {
        let full = ui.available_rect_before_wrap();
        let bar_w = 14.0;
        let view = Rect::from_min_max(full.min, Pos2::new(full.max.x - bar_w, full.max.y));
        let bar = Rect::from_min_max(Pos2::new(view.max.x, full.min.y), full.max);
        self.canvas = view;
        let resp = ui.interact(
            view,
            ui.scope_id().with("series-canvas"),
            egui::Sense::click_and_drag(),
        );
        let painter = ui.painter_at(full);
        painter.rect_filled(view, 0.0, Color32::BLACK);

        // Input: wheel for slices, Ctrl/Cmd+wheel or right drag to zoom,
        // left drag for window/level, middle or Shift+left drag to pan.
        let n = self.len();
        // Keys work wherever the pointer is (just after a click on a window
        // preset, say), unless something else has the keyboard.
        if ui.ctx().memory(|m| m.focused().is_none()) {
            let keys = ui.input(|i| {
                let k = |key| i.key_pressed(key);
                (
                    k(egui::Key::ArrowUp) || k(egui::Key::PageUp),
                    k(egui::Key::ArrowDown) || k(egui::Key::PageDown),
                    k(egui::Key::Home),
                    k(egui::Key::End),
                )
            });
            if keys.0 {
                self.set_index(self.index as i64 - 1);
            }
            if keys.1 {
                self.set_index(self.index as i64 + 1);
            }
            if keys.2 {
                self.index = 0;
            }
            if keys.3 {
                self.set_index(n as i64 - 1);
            }
        }
        if resp.hovered() {
            let (scroll, zoom, cmd) = ui.input(|i| {
                (
                    i.smooth_scroll_delta().y,
                    i.zoom_delta(),
                    i.modifiers.command,
                )
            });
            if zoom != 1.0 {
                self.zoom = (self.zoom * zoom).clamp(0.1, 32.0);
            } else if !cmd && scroll != 0.0 {
                self.scroll += scroll;
                while self.scroll >= SCROLL_PER_SLICE {
                    self.scroll -= SCROLL_PER_SLICE;
                    self.set_index(self.index as i64 - 1);
                }
                while self.scroll <= -SCROLL_PER_SLICE {
                    self.scroll += SCROLL_PER_SLICE;
                    self.set_index(self.index as i64 + 1);
                }
            }
        }
        let shift = ui.input(|i| i.modifiers.shift);
        let d = resp.drag_delta();
        if resp.dragged_by(egui::PointerButton::Middle)
            || (shift && resp.dragged_by(egui::PointerButton::Primary))
        {
            self.pan += d;
        } else if resp.dragged_by(egui::PointerButton::Primary) {
            // OHIF scales window/level drags by the current width, so a
            // narrow brain window moves finely and a bone window quickly.
            let k = (self.window.width / 400.0).clamp(0.25, 8.0);
            let w = self.window.width + f64::from(d.x) * 2.0 * k;
            let c = self.window.center + f64::from(d.y) * k;
            if d != Vec2::ZERO {
                self.set_window(Window::new(w, c));
            }
        } else if resp.dragged_by(egui::PointerButton::Secondary) {
            self.zoom = (self.zoom * (1.0 + d.y * 0.01)).clamp(0.1, 32.0);
        }
        if resp.double_clicked() {
            self.zoom = 1.0;
            self.pan = Vec2::ZERO;
        }

        let img = self.image_rect(view);
        let tex = self.texture_for(ui.ctx());
        if let Some(t) = tex {
            painter.with_clip_rect(view).image(
                t,
                img,
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                Color32::WHITE,
            );
        }
        self.hover = resp.hover_pos().and_then(|p| {
            let (x, y) = self.to_pixel(img, p)?;
            let v = match self.plane(self.index) {
                Some(Ok(pl)) => pl.get(x, y)?,
                _ => return None,
            };
            Some((x, y, v))
        });

        self.corner_text(&painter, view, tex.is_none());
        self.scrollbar(ui, bar, n);
    }

    fn corner_text(&self, painter: &egui::Painter, view: Rect, waiting: bool) {
        let s = self.series();
        let font = egui::FontId::proportional(13.0);
        let col = Color32::from_gray(225);
        let pad = 8.0;
        let put = |pos: Pos2, align: egui::Align2, text: String| {
            // A dark halo so the text reads over bright bone.
            for o in [Vec2::new(1.0, 1.0), Vec2::new(-1.0, -1.0)] {
                painter.text(
                    pos + o,
                    align,
                    &text,
                    font.clone(),
                    Color32::from_black_alpha(200),
                );
            }
            painter.text(pos, align, text, font.clone(), col);
        };
        let mut tl = vec![s.modality.clone()];
        if !s.description.is_empty() {
            tl.push(s.description.clone());
        }
        if s.several {
            tl.push(s.plane().to_owned());
        }
        if !s.body_part.is_empty() {
            tl.push(s.body_part.clone());
        }
        put(
            view.left_top() + Vec2::splat(pad),
            egui::Align2::LEFT_TOP,
            tl.join("\n"),
        );

        let slice = s.slices.get(self.index);
        let mut bl = vec![format!("Im: {} / {}", self.index + 1, s.slices.len())];
        if let Some(sl) = slice {
            bl.push(format!("Loc: {:.1} mm", sl.location));
        }
        if let Some(t) = s.slice_thickness {
            bl.push(format!("Thick: {t:.1} mm"));
        }
        bl.push(format!("{} × {}", s.cols, s.rows));
        if s.skipped > 0 {
            bl.push(format!("{} other images not shown", s.skipped));
        }
        put(
            view.left_bottom() + Vec2::new(pad, -pad),
            egui::Align2::LEFT_BOTTOM,
            bl.join("\n"),
        );

        let mut br = vec![format!(
            "W: {:.0} L: {:.0}{}",
            self.window.width,
            self.window.center,
            self.preset
                .as_deref()
                .map(|p| format!(" ({p})"))
                .unwrap_or_default()
        )];
        br.push(format!("Zoom: {:.0}%", self.zoom * 100.0));
        put(
            view.right_bottom() - Vec2::splat(pad),
            egui::Align2::RIGHT_BOTTOM,
            br.join("\n"),
        );

        let loaded = self.loaded_count();
        let mut tr = Vec::new();
        if let Some((x, y, v)) = self.hover {
            let unit = if s.modality == "CT" { " HU" } else { "" };
            tr.push(format!("{v:.0}{unit}  ({x}, {y})"));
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

        painter.text(
            view.center_bottom() - Vec2::new(0.0, pad),
            egui::Align2::CENTER_BOTTOM,
            "Research use only, not for diagnosis",
            egui::FontId::proportional(11.0),
            Color32::from_gray(140),
        );

        if waiting {
            let msg = match self.failed() {
                Some(e) => format!("Could not show this slice:\n{e}"),
                None => "Loading…".to_owned(),
            };
            put(view.center(), egui::Align2::CENTER_CENTER, msg);
        }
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
                json!({"path": {"type": "string", "description": "A DICOM file or a folder of them (CT, MR, PET); searched four folders deep"}}),
                &["path"],
            ),
            "Open a radiology series from DICOM files on disk in the slice viewer. Returns the series found and the view.",
        ));
        r.add(
            with_args(
                "series.state",
                "Series view",
                "state",
                obj(json!({}), &[]),
                "The open series: modality, size, spacing, slice shown, window, loading progress.",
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
                json!({"preset": {"type": "string", "description": "CT: Soft tissue, Lung, Liver, Bone, Brain; any series: Default (the file's), Auto (1st to 99th percentile)"},
                       "width": {"type": "number", "minimum": 1}, "center": {"type": "number"}}),
                &[],
            ),
            "Set the display window by preset or by width and centre (level), in modality units (HU for CT).",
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
                "The value at a pixel (column x, row y) of a slice: Hounsfield units for CT.",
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

    #[test]
    fn middle_out_visits_every_slice_once() {
        for n in [0, 1, 2, 5, 10] {
            for from in 0..n.max(1) {
                let mut v = middle_out(n, from);
                if n > 0 {
                    assert_eq!(v[0], from);
                }
                v.sort();
                assert_eq!(v, (0..n).collect::<Vec<_>>());
            }
        }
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
}
