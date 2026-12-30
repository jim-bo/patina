//! First-class prediction layers (`PredictionMap` and `ScoredPoints`) in the
//! viewer: GPU/canvas rendering, hover readouts, "Top tiles" / "Top points"
//! navigation, Layers panel controls, and `predictions.*` commands.

use egui::{
    Color32, ColorImage, Pos2, Rect as ERect, TextureHandle, TextureOptions, Vec2 as EVec2,
};
use patina_api::{Command, CommandResult, Extension, Layer, Menu, Registry, Viewer, json};
use patina_core::prediction::{
    ColorMap, GridLayout, PredictionData, PredictionLayer, PredictionMap, PredictionProvenance,
    PredictionSummary, ScoredPoints, class_rgb, colormap_rgb, fingerprint, slugify_layer_id,
    validate_layer_id,
};
use patina_core::prediction_fit::{Outside, check_range};
use patina_core::{Rect, Vec2, Viewport};
use serde_json::Value;

use crate::theme::tokens;

/// The method that a comparison made here is saved with.
const COMPARE: &str = "compare";

/// One loaded prediction layer on the open slide with its interactive view state.
///
/// How it is shown here (`layer.display`, `visible`) is this window's own: a
/// change is not saved, so it can never carry old values back to the store.
pub struct PredictionEntry {
    pub layer: PredictionLayer,
    pub visible: bool,
    /// Hidden because another map took its place, not by a person.
    made_way: bool,
    /// Which of the "Top tiles" / "Top points" was gone to last, from 0.
    pub top_index: Option<usize>,
    /// The fingerprint of the layer as stored, once it has been read back.
    pub stored: Option<String>,
    /// Worked out once, because a large layer takes a while.
    fingerprint: String,
    /// What lies outside the slide, and how many tiles or points.
    outside: Option<(Outside, usize)>,
    /// The lowest and highest value of each channel, or of the points' scores.
    ranges: Vec<[f32; 2]>,
    grid: Option<GridLayout>,
    /// Cached GPU texture for grid-aligned [`PredictionMap`] layers.
    texture: Option<(u64, TextureHandle)>,
}

impl PredictionEntry {
    /// `size` is the slide's, in level-0 pixels.
    pub fn new(layer: PredictionLayer, size: Option<[f64; 2]>) -> Self {
        let (ranges, grid) = match &layer.data {
            PredictionData::Map(m) => (m.channel_ranges(), m.grid_layout()),
            PredictionData::Points(p) => (vec![p.score_range()], None),
            // Kept with the cells: see cell_sets.rs.
            PredictionData::Cells(_) => (Vec::new(), None),
        };
        Self {
            fingerprint: layer.content_fingerprint(),
            outside: size.and_then(|s| layer.outside(s)),
            ranges,
            grid,
            layer,
            visible: true,
            made_way: false,
            top_index: None,
            stored: None,
            texture: None,
        }
    }

    /// The lowest and highest value of the channel that is shown.
    pub fn value_range(&self) -> [f32; 2] {
        let ch = self.layer.display.channel;
        let ch = ch.min(self.ranges.len().saturating_sub(1));
        self.ranges.get(ch).copied().unwrap_or([0.0, 1.0])
    }

    fn is_map(&self) -> bool {
        matches!(self.layer.data, PredictionData::Map(_))
    }

    /// Whether another layer can be compared with this one: a map that isn't
    /// a comparison itself.
    fn comparable(&self) -> bool {
        self.is_map() && self.layer.provenance.method != COMPARE
    }

    /// The tiles or points that are shown, with the ones to look at first in
    /// front: the highest, or in a difference the largest either way.
    pub fn ranked(&self) -> Vec<(usize, f32)> {
        let d = &self.layer.display;
        let mut all = match &self.layer.data {
            PredictionData::Map(m) => {
                let ch = d.channel.min(m.channels.len().saturating_sub(1));
                m.top_tiles(ch, usize::MAX)
            }
            PredictionData::Points(p) => p.top_points(usize::MAX),
            PredictionData::Cells(_) => Vec::new(),
        };
        all.retain(|&(_, v)| v.is_finite() && d.threshold.is_none_or(|th| v >= th));
        if d.colormap == ColorMap::Diverging {
            all.sort_by(|a, b| b.1.abs().total_cmp(&a.1.abs()).then(a.0.cmp(&b.0)));
        }
        all
    }

    /// How many tiles or points the cut-off leaves.
    fn shown(&self) -> usize {
        let count = match &self.layer.data {
            PredictionData::Map(m) => m.tiles.len(),
            PredictionData::Points(p) => p.points.len(),
            PredictionData::Cells(c) => c.0.len(),
        };
        match self.layer.display.threshold {
            Some(_) => self.ranked().len(),
            None => count,
        }
    }

    pub fn summary_json(&self) -> Value {
        let (kind, count, channels) = match &self.layer.data {
            PredictionData::Map(m) => ("map", m.tiles.len(), m.channels.as_slice()),
            PredictionData::Points(p) => ("points", p.points.len(), [].as_slice()),
            PredictionData::Cells(c) => ("cells", c.0.len(), [].as_slice()),
        };
        json!({
            "id": self.layer.id,
            "name": self.layer.name,
            "kind": kind,
            "count": count,
            "shown": self.shown(),
            "channels": channels,
            "provenance": self.layer.provenance,
            "display": self.layer.display,
            "value_range": self.value_range(),
            "fingerprint": self.fingerprint,
            "visible": self.visible,
            "top_index": self.top_index,
            "outside": self.outside.map(|o| o.0),
            "outside_count": self.outside.map_or(0, |o| o.1),
        })
    }

    /// What to say about the part of it that nobody can see.
    fn outside_words(&self) -> Option<String> {
        let (how, n) = self.outside?;
        let what = if self.is_map() { "tile" } else { "point" };
        Some(match how {
            Outside::Wholly if n == 1 => format!("Its {what} lies outside the slide"),
            Outside::Wholly => format!("All {n} {what}s lie outside the slide"),
            Outside::Partly if n == 1 => format!("1 {what} lies outside the slide"),
            Outside::Partly => format!("{n} {what}s lie outside the slide"),
        })
    }
}

/// All prediction layers loaded on the open slide.
#[derive(Default)]
pub struct PredictionState {
    pub entries: Vec<PredictionEntry>,
    /// Bumped whenever a layer or its display settings change so GPU textures rebuild.
    pub generation: u64,
    /// The place whose score is shown while no pointer is on the slide: where
    /// a finger tapped, or the last "Top tile". In slide pixels.
    pub pinned: Option<[f32; 2]>,
    /// The width and height of the slide in level-0 pixels.
    pub size: Option<[f64; 2]>,
    /// The layers removed here, by `id`: what each held, and which maps were
    /// showing. One that comes back finds the view as it was.
    pub(crate) removed: std::collections::BTreeMap<String, (String, Vec<String>)>,
}

impl PredictionState {
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn get(&self, id: &str) -> Option<&PredictionEntry> {
        self.entries.iter().find(|e| e.layer.id == id)
    }

    pub fn get_mut(&mut self, id: &str) -> Option<&mut PredictionEntry> {
        self.entries.iter_mut().find(|e| e.layer.id == id)
    }

    /// Insert or replace a layer by `id`, returning the previous layer if one existed.
    /// A new map takes the place of the maps that were showing.
    pub fn upsert(&mut self, layer: PredictionLayer) -> Option<PredictionLayer> {
        self.generation = self.generation.wrapping_add(1);
        if let Some(slot) = self.entries.iter_mut().find(|e| e.layer.id == layer.id) {
            let new = PredictionEntry {
                visible: slot.visible,
                made_way: slot.made_way,
                ..PredictionEntry::new(layer, self.size)
            };
            Some(std::mem::replace(slot, new).layer)
        } else {
            let new = PredictionEntry::new(layer, self.size);
            // Two maps on top of each other have colours that neither has.
            if new.is_map() {
                for e in self.entries.iter_mut().filter(|e| e.is_map() && e.visible) {
                    e.visible = false;
                    e.made_way = true;
                }
            }
            self.entries.push(new);
            self.entries.sort_by(|a, b| a.layer.id.cmp(&b.layer.id));
            None
        }
    }

    /// Remove a layer by `id`, returning it for Undo.
    pub fn remove(&mut self, id: &str) -> Option<PredictionLayer> {
        let idx = self.entries.iter().position(|e| e.layer.id == id)?;
        self.generation = self.generation.wrapping_add(1);
        let showing = self.showing();
        let gone = self.entries.remove(idx);
        self.removed
            .insert(gone.layer.id.clone(), (gone.fingerprint.clone(), showing));
        if gone.is_map() && gone.visible {
            self.show_a_map();
        }
        Some(gone.layer)
    }

    /// The maps that are showing.
    fn showing(&self) -> Vec<String> {
        let maps = self.entries.iter().filter(|e| e.is_map() && e.visible);
        maps.map(|e| e.layer.id.clone()).collect()
    }

    /// Bring back a layer that was removed here, and with it the maps that
    /// were showing then. Any other layer is added as [`Self::upsert`] does.
    pub fn put_back(&mut self, layer: PredictionLayer) {
        let id = layer.id.clone();
        let new = self.get(&id).is_none();
        self.upsert(layer);
        let was = self.removed.remove(&id);
        let same = |held: &str| self.get(&id).is_some_and(|e| e.fingerprint == held);
        let showing = match was {
            Some((held, showing)) if new && same(&held) => showing,
            _ => return,
        };
        for e in self.entries.iter_mut().filter(|e| e.is_map()) {
            e.visible = showing.contains(&e.layer.id);
            // Those that show again have not made way for anything.
            e.made_way &= !e.visible;
        }
    }

    /// Show a map that had made way for the one that is gone, if none is
    /// showing. One that a person hid stays hidden.
    fn show_a_map(&mut self) {
        let mut maps = self.entries.iter_mut().filter(|e| e.is_map());
        if maps.any(|e| e.visible) {
            return;
        }
        let mut maps = self.entries.iter_mut().filter(|e| e.is_map());
        if let Some(e) = maps.find(|e| e.made_way) {
            e.visible = true;
            e.made_way = false;
        }
    }

    /// The layers of the run of an outside method that made `id`, `id` among
    /// them. Only itself for any other layer.
    pub fn same_run(&self, id: &str) -> Vec<String> {
        let run = |id: &str| {
            let (run, _) = id.strip_prefix("method:")?.rsplit_once('.')?;
            Some(run.to_owned())
        };
        let one = run(id);
        let all = self.entries.iter().map(|e| &e.layer.id);
        all.filter(|x| *x == id || (one.is_some() && run(x) == one))
            .cloned()
            .collect()
    }

    pub fn bump(&mut self) {
        self.generation = self.generation.wrapping_add(1);
    }

    /// Take in a layer as the store has it. Only a layer that says something
    /// new changes how it is shown here. Says whether it was news.
    pub fn absorb(&mut self, layer: PredictionLayer, stored: String) -> bool {
        let id = layer.id.clone();
        let same = |e: &PredictionEntry| e.fingerprint == layer.content_fingerprint();
        let news = !self.get(&id).is_some_and(same);
        if news {
            // One that arrives by itself doesn't replace what someone looks
            // at. One removed here and back from the trash is as it was.
            let showing = self.showing();
            let fingerprint = layer.content_fingerprint();
            let back = self.get(&id).is_none()
                && self.removed.get(&id).is_some_and(|r| r.0 == fingerprint);
            self.put_back(layer);
            if !back && !showing.is_empty() {
                for e in self.entries.iter_mut().filter(|e| e.is_map()) {
                    e.visible = showing.contains(&e.layer.id);
                    e.made_way = !e.visible && (e.made_way || e.layer.id == id);
                }
            }
        } else if let Some(e) = self.get_mut(&id) {
            e.layer.provenance = layer.provenance;
        }
        if let Some(e) = self.get_mut(&id) {
            e.stored = Some(stored);
        }
        news
    }

    /// The fingerprints of the layers as they are stored.
    #[cfg(target_arch = "wasm32")]
    pub fn stored(&self) -> Vec<String> {
        let all = self.entries.iter();
        all.filter_map(|e| e.stored.clone()).collect()
    }

    /// Whether the layer is here as it is stored.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn has(&self, s: &PredictionSummary) -> bool {
        let here = self.get(&s.id);
        here.is_some_and(|e| e.stored.as_ref() == Some(&s.fingerprint))
    }

    /// Take away the layers that are no longer stored.
    pub fn keep(&mut self, stored: &[PredictionSummary]) {
        let before = self.entries.len();
        self.entries
            .retain(|e| stored.iter().any(|s| s.id == e.layer.id));
        if self.entries.len() != before {
            self.bump();
        }
    }

    pub fn list_json(&self) -> Vec<Value> {
        self.entries
            .iter()
            .map(PredictionEntry::summary_json)
            .collect()
    }
}

/// Actions requested by the desktop Layers panel UI, applied by the viewer so
/// persistence, Undo and viewport navigation go through one path.
pub enum PredictionAction {
    ToggleAll,
    Set { id: String, args: Value },
    JumpTop { id: String, index: usize },
    Compare { a: String, b: String },
    Remove { id: String, run: bool },
}

// ---- GPU & canvas rendering ----

/// The most tiles drawn one by one, for a map that isn't a regular grid.
const MOST_BOXES: usize = 50_000;

/// Rasterize a grid-aligned [`PredictionMap`] into an RGBA `ColorImage` (1 texel
/// per patch) for fast GPU rendering.
fn map_grid_image(
    map: &PredictionMap,
    grid: patina_core::prediction::GridLayout,
    display: &patina_core::PredictionDisplay,
) -> ColorImage {
    let ch = display.channel.min(map.channels.len().saturating_sub(1));
    let range = display.range.unwrap_or_else(|| map.value_range(ch));
    let mut rgba = vec![0u8; grid.cols * grid.rows * 4];
    for (i, t) in map.tiles.iter().enumerate() {
        let Some(v) = map.value(i, ch) else { continue };
        if let Some(th) = display.threshold
            && v < th
        {
            continue;
        }
        let col = ((t.x - grid.origin_x) / grid.step_x).round() as usize;
        let row = ((t.y - grid.origin_y) / grid.step_y).round() as usize;
        if col >= grid.cols || row >= grid.rows {
            continue;
        }
        let rgb = colormap_rgb(display.colormap, v, range, &map.class_colors);
        let at = (row * grid.cols + col) * 4;
        rgba[at] = rgb[0];
        rgba[at + 1] = rgb[1];
        rgba[at + 2] = rgb[2];
        rgba[at + 3] = 255;
    }
    ColorImage::from_rgba_unmultiplied([grid.cols, grid.rows], &rgba)
}

/// Draw every visible prediction layer on the canvas, with a colour bar legend
/// for the topmost visible continuous map and a hover tooltip showing exact
/// values under the pointer. `clear` is the part of the canvas no panel covers.
#[allow(clippy::too_many_arguments)]
pub fn paint(
    painter: &egui::Painter,
    ctx: &egui::Context,
    state: &mut PredictionState,
    vp: &Viewport,
    screen: Rect,
    canvas: ERect,
    clear: ERect,
    hover: Option<Pos2>,
) {
    let generation = state.generation;
    let vis = vp.visible_slide_rect(screen);
    let to_slide = |p: Pos2| {
        let s = vp.screen_to_slide(Vec2::new(f64::from(p.x), f64::from(p.y)), screen);
        [s.x as f32, s.y as f32]
    };
    if let Some(p) = finger_tap(ctx).filter(|p| canvas.contains(*p)) {
        state.pinned = Some(to_slide(p));
    }
    let hover = hover.filter(|p| canvas.contains(*p));
    let pinned = state.pinned.filter(|_| hover.is_none());
    let hover_slide = hover.map(to_slide).or(pinned);
    let hover = hover.or_else(|| {
        let [x, y] = pinned?;
        let p = vp.slide_to_screen(Vec2::new(f64::from(x), f64::from(y)), screen);
        let p = Pos2::new(p.x as f32, p.y as f32);
        canvas.contains(p).then_some(p)
    });

    let mut legend: Option<(String, ColorMap, [f32; 2])> = None;
    let mut maps_shown = 0;
    // Something drawn that nobody has checked.
    let mut unreviewed = false;
    let mut tooltip_lines: Vec<String> = Vec::new();

    for entry in &mut state.entries {
        if !entry.visible {
            continue;
        }
        let own_range = entry.value_range();
        let off_slide = matches!(entry.outside, Some((Outside::Wholly, _)));
        let alpha = entry.layer.display.opacity.clamp(0.0, 1.0);
        if alpha <= 0.0 {
            continue;
        }
        match &entry.layer.data {
            PredictionData::Cells(_) => {}
            PredictionData::Map(map) => {
                if map.tiles.is_empty() || map.channels.is_empty() {
                    continue;
                }
                unreviewed |= !entry.layer.provenance.reviewed;
                let ch = entry
                    .layer
                    .display
                    .channel
                    .min(map.channels.len().saturating_sub(1));
                let range = entry.layer.display.range.unwrap_or(own_range);
                let mut cut = false;

                if let Some(grid) = entry.grid {
                    let stale = entry.texture.as_ref().is_none_or(|(g, _)| *g != generation);
                    if stale {
                        let img = map_grid_image(map, grid, &entry.layer.display);
                        let tex = ctx.load_texture(
                            format!("pred-map-{}", entry.layer.id),
                            img,
                            TextureOptions::NEAREST,
                        );
                        entry.texture = Some((generation, tex));
                    }
                    if let Some((_, tex)) = &entry.texture {
                        let a = vp.slide_to_screen(
                            Vec2::new(f64::from(grid.origin_x), f64::from(grid.origin_y)),
                            screen,
                        );
                        let b = vp.slide_to_screen(
                            Vec2::new(
                                f64::from(grid.origin_x)
                                    + grid.cols as f64 * f64::from(grid.step_x),
                                f64::from(grid.origin_y)
                                    + grid.rows as f64 * f64::from(grid.step_y),
                            ),
                            screen,
                        );
                        let rect = ERect::from_min_max(
                            Pos2::new(a.x as f32, a.y as f32),
                            Pos2::new(b.x as f32, b.y as f32),
                        );
                        painter.image(
                            tex.id(),
                            rect,
                            ERect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                            Color32::WHITE.gamma_multiply(alpha),
                        );
                    }
                } else {
                    // Arbitrary non-grid boxes: viewport-culled filled rectangles.
                    let a_u8 = (alpha * 255.0).round() as u8;
                    let mut drawn = 0usize;
                    for (i, t) in map.tiles.iter().enumerate() {
                        if f64::from(t.x + t.w) < vis.min.x
                            || f64::from(t.x) > vis.max.x
                            || f64::from(t.y + t.h) < vis.min.y
                            || f64::from(t.y) > vis.max.y
                        {
                            continue;
                        }
                        let Some(v) = map.value(i, ch) else { continue };
                        if let Some(th) = entry.layer.display.threshold
                            && v < th
                        {
                            continue;
                        }
                        let p0 =
                            vp.slide_to_screen(Vec2::new(f64::from(t.x), f64::from(t.y)), screen);
                        let p1 = vp.slide_to_screen(
                            Vec2::new(f64::from(t.x + t.w), f64::from(t.y + t.h)),
                            screen,
                        );
                        let rect = ERect::from_min_max(
                            Pos2::new(p0.x as f32, p0.y as f32),
                            Pos2::new(p1.x as f32, p1.y as f32),
                        );
                        let [r, g, b] =
                            colormap_rgb(entry.layer.display.colormap, v, range, &map.class_colors);
                        painter.rect_filled(
                            rect,
                            0.0,
                            Color32::from_rgba_unmultiplied(r, g, b, a_u8),
                        );
                        drawn += 1;
                        if drawn >= MOST_BOXES {
                            cut = true;
                            break;
                        }
                    }
                }

                if entry.layer.display.colormap != ColorMap::Categorical {
                    let title = if map.channels.len() > 1 {
                        format!("{} · {}", entry.layer.name, map.channels[ch])
                    } else {
                        entry.layer.name.clone()
                    };
                    let title = if cut {
                        format!("{title} (zoom in to see every tile)")
                    } else {
                        title
                    };
                    // The colours on the slide are never this one's.
                    if !off_slide {
                        legend = Some((title, entry.layer.display.colormap, range));
                    }
                }
                maps_shown += usize::from(!off_slide);

                if let Some([hx, hy]) = hover_slide
                    && let Some(ti) = map.tile_at(hx, hy)
                    && let Some(v) = map.value(ti, ch)
                    && entry.layer.display.threshold.is_none_or(|th| v >= th)
                {
                    if pinned.is_some() {
                        let t = map.tiles[ti];
                        let at = |x: f32, y: f32| {
                            let p = Vec2::new(f64::from(x), f64::from(y));
                            let p = vp.slide_to_screen(p, screen);
                            Pos2::new(p.x as f32, p.y as f32)
                        };
                        let r = ERect::from_two_pos(at(t.x, t.y), at(t.x + t.w, t.y + t.h));
                        let line = egui::Stroke::new(1.5, Color32::WHITE);
                        painter.rect_stroke(r, 0.0, line, egui::StrokeKind::Inside);
                    }
                    if map.channels.len() == 1 {
                        tooltip_lines.push(format!("{}: {}", entry.layer.name, fmt_val(v)));
                    } else {
                        let vals: Vec<String> = map
                            .channels
                            .iter()
                            .enumerate()
                            .filter_map(|(ci, cname)| {
                                map.value(ti, ci)
                                    .map(|cv| format!("{cname}={}", fmt_val(cv)))
                            })
                            .collect();
                        tooltip_lines.push(format!("{}: {}", entry.layer.name, vals.join(", ")));
                    }
                }
            }
            PredictionData::Points(pts) => {
                unreviewed |= !pts.points.is_empty() && !entry.layer.provenance.reviewed;
                paint_points(
                    painter,
                    &entry.layer,
                    pts,
                    vp,
                    screen,
                    vis,
                    alpha,
                    hover_slide,
                    &mut tooltip_lines,
                );
            }
        }
    }

    let at = clear.left_top() + EVec2::new(12.0, 12.0);
    let most = (clear.width() - 40.0).clamp(148.0, 320.0);
    if let Some((mut title, cmap, range)) = legend {
        if maps_shown > 1 {
            title += &format!(" (top one of {maps_shown} maps)");
        }
        // At the top, because the cells' colour bar is at the bottom.
        paint_color_bar(painter, at, most, &title, cmap, range, unreviewed);
    } else if unreviewed {
        // Points and classes have no scale to say it on.
        let font = egui::FontId::proportional(11.0);
        let text = painter.layout(UNREVIEWED.to_owned(), font, UNREVIEWED_INK, most);
        let bg = ERect::from_min_size(at, text.size() + EVec2::new(16.0, 12.0));
        painter.rect_filled(bg, 4.0, tokens::BG_RAISED.gamma_multiply(0.92));
        painter.galley(at + EVec2::new(8.0, 6.0), text, UNREVIEWED_INK);
    }

    if !tooltip_lines.is_empty()
        && let Some(mut pos) = hover
    {
        if pinned.is_some() {
            // Below the ring in the middle, not over what it points at.
            pos.y += ((f64::from(POINT_RADIUS) * vp.zoom) as f32).min(80.0);
        }
        paint_tooltip(painter, canvas, pos, &tooltip_lines);
    }
}

/// Where a finger tapped in this frame. A finger leaves no pointer behind, so
/// what it pointed at has to be remembered.
fn finger_tap(ctx: &egui::Context) -> Option<Pos2> {
    ctx.input(|i| {
        let touch = |e: &egui::Event| matches!(e, egui::Event::Touch { .. });
        if !i.pointer.primary_clicked() || !i.events.iter().any(touch) {
            return None;
        }
        i.events.iter().rev().find_map(|e| match e {
            egui::Event::PointerButton {
                pos,
                pressed: false,
                ..
            } => Some(*pos),
            _ => None,
        })
    })
}

/// The radius drawn for a point without one of its own, in slide pixels.
const POINT_RADIUS: f32 = 16.0;

#[allow(clippy::too_many_arguments)]
fn paint_points(
    painter: &egui::Painter,
    layer: &PredictionLayer,
    pts: &ScoredPoints,
    vp: &Viewport,
    screen: Rect,
    vis: Rect,
    alpha: f32,
    hover_slide: Option<[f32; 2]>,
    tooltip_lines: &mut Vec<String>,
) {
    let range = layer.display.range.unwrap_or_else(|| pts.score_range());
    let a_ring = (alpha * 255.0).round() as u8;
    let mut class_idx: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    let mut next_cls = 0usize;
    let mut drawn = 0usize;

    for pt in &pts.points {
        if let Some(th) = layer.display.threshold
            && (!pt.score.is_finite() || pt.score < th)
        {
            continue;
        }
        let pad = f64::from(pt.radius.max(32.0));
        if f64::from(pt.x) < vis.min.x - pad
            || f64::from(pt.x) > vis.max.x + pad
            || f64::from(pt.y) < vis.min.y - pad
            || f64::from(pt.y) > vis.max.y + pad
        {
            continue;
        }
        let s = vp.slide_to_screen(Vec2::new(f64::from(pt.x), f64::from(pt.y)), screen);
        let center = Pos2::new(s.x as f32, s.y as f32);
        let radius = if pt.radius > 0.0 {
            pt.radius
        } else {
            POINT_RADIUS
        };
        let r_px = ((f64::from(radius) * vp.zoom) as f32).max(4.0);
        let rgb = if !pt.class.is_empty() && layer.display.colormap == ColorMap::Categorical {
            pts.class_colors
                .iter()
                .find(|(c, _)| c == &pt.class)
                .map(|(_, rgb)| *rgb)
                .unwrap_or_else(|| {
                    let i = *class_idx.entry(pt.class.as_str()).or_insert_with(|| {
                        let k = next_cls;
                        next_cls += 1;
                        k
                    });
                    class_rgb(i, &[])
                })
        } else {
            colormap_rgb(layer.display.colormap, pt.score, range, &[])
        };
        // A ring, so that the nucleus inside it can be seen.
        let ink = Color32::from_rgba_unmultiplied(15, 17, 22, a_ring);
        painter.circle_stroke(center, r_px, egui::Stroke::new(4.0, ink));
        let colour = Color32::from_rgba_unmultiplied(rgb[0], rgb[1], rgb[2], a_ring);
        painter.circle_stroke(center, r_px, egui::Stroke::new(2.25, colour));
        drawn += 1;
        if drawn >= 50_000 {
            break;
        }
    }

    if let Some([hx, hy]) = hover_slide {
        let pick_r = (14.0 / vp.zoom.max(1e-6)) as f32;
        if let Some(idx) = pts.point_near(hx, hy, pick_r, layer.display.threshold) {
            let pt = &pts.points[idx];
            if pt.class.is_empty() {
                tooltip_lines.push(format!("{}: {}", layer.name, fmt_val(pt.score)));
            } else {
                tooltip_lines.push(format!(
                    "{}: model says {}, score {}",
                    layer.name,
                    pt.class,
                    fmt_val(pt.score)
                ));
            }
        }
    }
}

/// Said wherever a model's scores show that nobody has checked.
const UNREVIEWED: &str = "Unreviewed model output";
const UNREVIEWED_INK: Color32 = Color32::from_rgb(230, 170, 70);

/// `most` is the widest the title may be; a longer one takes more lines.
fn paint_color_bar(
    painter: &egui::Painter,
    o: Pos2,
    most: f32,
    title: &str,
    cmap: ColorMap,
    range: [f32; 2],
    unreviewed: bool,
) {
    let w: f32 = 148.0;
    let font = egui::FontId::proportional(11.0);
    let mut words =
        egui::text::LayoutJob::simple(title.to_owned(), font.clone(), tokens::TEXT, most);
    if unreviewed {
        let format = egui::TextFormat::simple(font.clone(), UNREVIEWED_INK);
        words.append(&format!("\n{UNREVIEWED}"), 0.0, format);
    }
    let title_g = painter.layout_job(words);
    let below = 9.0 + title_g.size().y;
    let width = w.max(title_g.size().x) + 16.0;
    let bg = ERect::from_min_size(o, EVec2::new(width, below + 24.0));
    painter.rect_filled(bg, 4.0, tokens::BG_RAISED.gamma_multiply(0.92));
    painter.galley(o + EVec2::new(8.0, 6.0), title_g, tokens::TEXT);
    let bar = ERect::from_min_size(o + EVec2::new(8.0, below), EVec2::new(w, 8.0));
    let steps = 24usize;
    let sw = bar.width() / steps as f32;
    for i in 0..steps {
        let t = (i as f32 + 0.5) / steps as f32;
        let v = range[0] + (range[1] - range[0]) * t;
        let [r, g, b] = colormap_rgb(cmap, v, range, &[]);
        let seg = ERect::from_min_size(
            Pos2::new(bar.left() + i as f32 * sw, bar.top()),
            EVec2::new(sw + 0.5, bar.height()),
        );
        painter.rect_filled(seg, 0.0, Color32::from_rgb(r, g, b));
    }
    let lo = fmt_val(range[0]);
    let hi = fmt_val(range[1]);
    painter.text(
        bar.left_bottom() + EVec2::new(0.0, 2.0),
        egui::Align2::LEFT_TOP,
        lo,
        font.clone(),
        tokens::TEXT_SECONDARY,
    );
    painter.text(
        bar.right_bottom() + EVec2::new(0.0, 2.0),
        egui::Align2::RIGHT_TOP,
        hi,
        font,
        tokens::TEXT_SECONDARY,
    );
}

fn paint_tooltip(painter: &egui::Painter, canvas: ERect, pos: Pos2, lines: &[String]) {
    let font = egui::FontId::proportional(12.0);
    let text = lines.join("\n");
    let most = (canvas.width() - 30.0).clamp(100.0, 420.0);
    let galley = painter.layout(text, font, tokens::TEXT, most);
    let size = galley.size() + EVec2::new(14.0, 10.0);
    let mut origin = pos + EVec2::new(14.0, 14.0);
    if origin.x + size.x > canvas.right() - 8.0 {
        origin.x = (pos.x - size.x - 10.0).max(canvas.left() + 8.0);
    }
    if origin.y + size.y > canvas.bottom() - 8.0 {
        origin.y = (pos.y - size.y - 10.0).max(canvas.top() + 8.0);
    }
    let bg = ERect::from_min_size(origin, size);
    painter.rect_filled(bg, 4.0, tokens::BG_RAISED.gamma_multiply(0.95));
    painter.galley(origin + EVec2::new(7.0, 5.0), galley, tokens::TEXT);
}

fn fmt_val(v: f32) -> String {
    if !v.is_finite() {
        "–".into()
    } else if v.abs() >= 100.0 {
        format!("{v:.0}")
    } else if v.abs() >= 10.0 {
        format!("{v:.1}")
    } else {
        format!("{v:.3}")
    }
}

// ---- Desktop Layers panel UI ----

/// What an outside method was run with, and the numbers it gave.
fn run_details(ui: &mut egui::Ui, id: &str, run: &Value) {
    let list = |key: &str| run[key].as_array().map_or(&[][..], Vec::as_slice);
    let (numbers, settings) = (list("numbers"), list("settings"));
    if let Some(l) = run["limits"].as_str().filter(|l| !l.is_empty()) {
        ui.label(l);
    }
    if numbers.is_empty() && settings.is_empty() {
        return;
    }
    egui::CollapsingHeader::new("Numbers and settings")
        .id_salt(("pred-run", id))
        .show(ui, |ui| {
            for n in numbers {
                ui.label(number_words(n));
            }
            for s in settings.iter().filter_map(Value::as_str) {
                ui.weak(s);
            }
            if run["area"].is_array() {
                ui.weak("On one outlined area");
            }
        });
}

/// A number a method gave, with its unit, what it is out of and its area.
pub fn number_words(n: &Value) -> String {
    let text = |key: &str| n[key].as_str().unwrap_or_default().trim();
    let value = n["value"].as_f64().map_or("no value".into(), |v| {
        if v.fract() == 0.0 && v.abs() < 1e15 {
            format!("{v:.0}")
        } else {
            format!("{v:.4}")
        }
    });
    let mut out = format!("{}: {value}", text("name"));
    if !text("unit").is_empty() {
        out += &format!(" {}", text("unit"));
    }
    if !text("denominator").is_empty() {
        out += &format!(" ({})", text("denominator"));
    }
    if let Some(a) = n["area_mm2"].as_f64() {
        out += &format!(", in {a:.2} mm²");
    }
    out
}

/// Render the **Predictions** section inside the desktop Layers ("On this slide")
/// panel. Returns any user actions for the viewer to execute.
pub fn panel_section(
    ui: &mut egui::Ui,
    state: &PredictionState,
    all_visible: bool,
    editable: bool,
) -> Vec<PredictionAction> {
    let mut actions = Vec::new();
    if state.entries.is_empty() {
        return actions;
    }
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.strong(format!("Predictions ({})", state.entries.len()));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let label = if all_visible { "Hide all" } else { "Show all" };
            if ui.small_button(label).clicked() {
                actions.push(PredictionAction::ToggleAll);
            }
        });
    });

    let map_ids: Vec<(String, String)> = state
        .entries
        .iter()
        .filter(|e| e.comparable())
        .map(|e| (e.layer.id.clone(), e.layer.name.clone()))
        .collect();

    for entry in &state.entries {
        let layer = &entry.layer;
        let id = &layer.id;
        egui::Frame::group(ui.style())
            .inner_margin(egui::Margin::same(6))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let mut vis = entry.visible && all_visible;
                    if ui.checkbox(&mut vis, "").changed() {
                        actions.push(PredictionAction::Set {
                            id: id.clone(),
                            args: json!({ "visible": vis }),
                        });
                    }
                    let (count, what) = match &layer.data {
                        PredictionData::Map(m) => (m.tiles.len(), "tiles"),
                        PredictionData::Points(p) => (p.points.len(), "points"),
                        PredictionData::Cells(c) => (c.0.len(), "cells"),
                    };
                    let count_text = match entry.shown() {
                        n if n < count => format!("{n} of {count} {what}"),
                        _ => format!("{count} {what}"),
                    };
                    let right = egui::Layout::right_to_left(egui::Align::Center);
                    ui.with_layout(right, |ui| {
                        ui.weak(count_text);
                        let left = egui::Layout::left_to_right(egui::Align::Center);
                        ui.with_layout(left, |ui| {
                            let name = egui::RichText::new(&layer.name).strong();
                            ui.add(egui::Label::new(name).wrap());
                        });
                    });
                });

                // Provenance & unreviewed badge.
                ui.horizontal_wrapped(|ui| {
                    if !layer.provenance.reviewed {
                        ui.colored_label(UNREVIEWED_INK, UNREVIEWED);
                    }
                    let mut parts = Vec::new();
                    if !layer.provenance.method.is_empty() {
                        parts.push(layer.provenance.method.clone());
                    }
                    if !layer.provenance.version.is_empty() {
                        parts.push(layer.provenance.version.clone());
                    }
                    if !layer.provenance.created_at.is_empty() {
                        let date = layer
                            .provenance
                            .created_at
                            .split('T')
                            .next()
                            .unwrap_or(&layer.provenance.created_at);
                        parts.push(date.to_owned());
                    }
                    if !parts.is_empty() {
                        ui.weak(parts.join(" · "));
                    }
                });

                if let Some(words) = entry.outside_words() {
                    ui.colored_label(tokens::WARNING, words).on_hover_text(
                        "Coordinates are in pixels of the slide at its full resolution. \
                         A layer made at another level or in µm lands elsewhere.",
                    );
                }

                run_details(ui, id, &layer.provenance.run);

                // Opacity slider.
                let mut opacity = layer.display.opacity;
                ui.horizontal(|ui| {
                    ui.label("Opacity");
                    if ui
                        .add(egui::Slider::new(&mut opacity, 0.0..=1.0).show_value(false))
                        .changed()
                    {
                        actions.push(PredictionAction::Set {
                            id: id.clone(),
                            args: json!({ "opacity": opacity }),
                        });
                    }
                    ui.weak(format!("{}%", (opacity * 100.0).round() as i32));
                });

                // Channel picker (multi-channel PredictionMap).
                if let PredictionData::Map(m) = &layer.data
                    && m.channels.len() > 1
                {
                    let cur = layer.display.channel.min(m.channels.len() - 1);
                    ui.horizontal(|ui| {
                        ui.label("Channel");
                        egui::ComboBox::from_id_salt(format!("pred-ch-{id}"))
                            .selected_text(&m.channels[cur])
                            .show_ui(ui, |ui| {
                                for (ci, cname) in m.channels.iter().enumerate() {
                                    if ui.selectable_label(ci == cur, cname).clicked() {
                                        actions.push(PredictionAction::Set {
                                            id: id.clone(),
                                            args: json!({ "channel": ci }),
                                        });
                                    }
                                }
                            });
                    });
                }

                // Colourmap picker.
                ui.horizontal(|ui| {
                    ui.label("Colours");
                    egui::ComboBox::from_id_salt(format!("pred-cm-{id}"))
                        .selected_text(layer.display.colormap.label())
                        .show_ui(ui, |ui| {
                            for cm in ColorMap::ALL {
                                if ui
                                    .selectable_label(cm == layer.display.colormap, cm.label())
                                    .clicked()
                                {
                                    actions.push(PredictionAction::Set {
                                        id: id.clone(),
                                        args: json!({ "colormap": cm.as_str() }),
                                    });
                                }
                            }
                        });
                });

                // Threshold cut-off slider.
                let range = layer.display.range.unwrap_or(entry.value_range());
                if range[1] > range[0] {
                    // Finer than the steps of the slider, which rounds: the
                    // lowest value has to stay the lowest.
                    let span = f64::from(range[1] - range[0]);
                    let decimals = (3.0 - span.log10().floor()).clamp(0.0, 9.0) as usize;
                    let least = 10f32.powi(-(decimals as i32));
                    let was = layer.display.threshold.unwrap_or(range[0]);
                    let mut th = was;
                    ui.horizontal(|ui| {
                        ui.label("Cut-off");
                        let slider = egui::Slider::new(&mut th, range[0]..=range[1]);
                        let moved = ui.add(slider.max_decimals(decimals)).changed();
                        if moved && (th - was).abs() >= least {
                            let val = if (th - range[0]).abs() < least {
                                Value::Null
                            } else {
                                json!(th)
                            };
                            actions.push(PredictionAction::Set {
                                id: id.clone(),
                                args: json!({ "threshold": val }),
                            });
                        }
                    });
                }

                // "Top tiles" / "Top points" navigator + Remove.
                let total = entry.shown();
                ui.horizontal(|ui| {
                    if total > 0 {
                        let what = match &layer.data {
                            PredictionData::Map(_) => "Top tile",
                            PredictionData::Points(_) => "Top point",
                            PredictionData::Cells(_) => "Top cell",
                        };
                        if ui.small_button(format!("{what} ◀")).clicked() {
                            let next = entry.top_index.map_or(0, |i| i.saturating_sub(1));
                            actions.push(PredictionAction::JumpTop {
                                id: id.clone(),
                                index: next,
                            });
                        }
                        if ui.small_button("▶").clicked() {
                            let next = entry.top_index.map_or(0, |i| i + 1).min(total - 1);
                            actions.push(PredictionAction::JumpTop {
                                id: id.clone(),
                                index: next,
                            });
                        }
                        if let Some(i) = entry.top_index {
                            ui.weak(format!("#{}", i + 1));
                        }
                    }
                    if editable {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let mut remove = |run| {
                                let id = id.clone();
                                actions.push(PredictionAction::Remove { id, run });
                            };
                            let of_run = state.same_run(id).len();
                            if of_run < 2 {
                                if ui.small_button("Remove").clicked() {
                                    remove(false);
                                }
                                return;
                            }
                            ui.menu_button("Remove", |ui| {
                                if ui.button("This layer").clicked() {
                                    remove(false);
                                }
                                let all = format!("The whole run ({of_run} layers)");
                                if ui.button(all).clicked() {
                                    remove(true);
                                }
                            });
                        });
                    }
                });
            });
    }

    // Quick A - B comparison button when 2+ prediction maps exist.
    if editable && map_ids.len() >= 2 {
        ui.horizontal(|ui| {
            let (id_a, name_a) = &map_ids[0];
            let (id_b, name_b) = &map_ids[1];
            // Cut short, or a long name makes the whole panel wider.
            let button = egui::Button::new(format!("Compare {name_a} − {name_b}"));
            if ui
                .add(button.small().truncate())
                .on_hover_text(format!(
                    "Make a map of the differences, {name_a} − {name_b}, where both have a tile"
                ))
                .clicked()
            {
                actions.push(PredictionAction::Compare {
                    a: id_a.clone(),
                    b: id_b.clone(),
                });
            }
        });
    }

    actions
}

// ---- Viewer command helpers ----

/// Apply `predictions.set` arguments to a [`PredictionEntry`].
pub fn apply_set(entry: &mut PredictionEntry, args: &Value) -> Result<(), String> {
    // Another ranking starts from its first again.
    if ["colormap", "channel", "threshold"]
        .iter()
        .any(|k| args.get(k).is_some())
    {
        entry.top_index = None;
    }
    if let Some(v) = args["visible"].as_bool() {
        entry.visible = v;
        entry.made_way = false;
    }
    if let Some(op) = args["opacity"].as_f64() {
        entry.layer.display.opacity = (op as f32).clamp(0.0, 1.0);
    }
    if let Some(cm) = args["colormap"].as_str() {
        entry.layer.display.colormap = ColorMap::parse(cm).ok_or_else(|| {
            format!("unknown colormap {cm:?}; expected viridis, magma, diverging or categorical")
        })?;
    }
    if let Some(ch) = args["channel"].as_u64()
        && let PredictionData::Map(m) = &entry.layer.data
    {
        let ci = ch as usize;
        if ci >= m.channels.len() {
            return Err(format!(
                "channel index {ci} out of range (0..{})",
                m.channels.len()
            ));
        }
        entry.layer.display.channel = ci;
    }
    if let Some(th) = args.get("threshold") {
        if th.is_null() {
            entry.layer.display.threshold = None;
        } else if let Some(n) = th.as_f64() {
            entry.layer.display.threshold = Some(n as f32);
        } else {
            return Err("threshold must be a number or null".into());
        }
    }
    if let Some(r) = args.get("range") {
        if r.is_null() {
            entry.layer.display.range = None;
        } else if let Some(arr) = r.as_array()
            && arr.len() == 2
            && let (Some(a), Some(b)) = (arr[0].as_f64(), arr[1].as_f64())
        {
            let range = Some([a as f32, b as f32]);
            check_range(range)?;
            entry.layer.display.range = range;
        } else {
            return Err("range must be [min, max] or null".into());
        }
    }
    Ok(())
}

/// Build a difference [`PredictionLayer`] (`A - B`) from two existing map layers.
pub fn build_diff_layer(
    a: &PredictionLayer,
    b: &PredictionLayer,
    ch_a: usize,
    ch_b: usize,
    id: Option<&str>,
    name: Option<&str>,
) -> Result<PredictionLayer, String> {
    let (PredictionData::Map(ma), PredictionData::Map(mb)) = (&a.data, &b.data) else {
        return Err("both layers must be prediction maps to compare".into());
    };
    let name = name
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| format!("{} − {}", a.name, b.name));
    let id = match id {
        Some(s) => {
            validate_layer_id(s)?;
            s.to_owned()
        }
        None => slugify_layer_id(&format!("diff-{}-vs-{}", a.id, b.id)),
    };
    let diff_map = ma.diff(mb, ch_a, ch_b, name.clone())?;
    let range = diff_map.value_range(0);
    let max_abs = range[0].abs().max(range[1].abs()).max(1e-6);
    Ok(PredictionLayer {
        id,
        name,
        provenance: PredictionProvenance {
            method: COMPARE.into(),
            version: format!("{} - {}", a.id, b.id),
            digest: format!("{}:{}", fingerprint(&a.encode()), fingerprint(&b.encode())),
            created_at: String::new(),
            created_by: String::new(),
            reviewed: false,
            run: Value::Null,
        },
        display: patina_core::PredictionDisplay {
            colormap: ColorMap::Diverging,
            opacity: 0.7,
            channel: 0,
            range: Some([-max_abs, max_abs]),
            threshold: None,
        },
        data: PredictionData::Map(diff_map),
    })
}

// ---- Registry commands (`predictions.*` and `view.predictions`) ----

pub struct PredictionsCommands;

impl Extension for PredictionsCommands {
    fn name(&self) -> &'static str {
        "predictions"
    }

    fn register(&self, r: &mut Registry) {
        use patina_core::Action as Permission;

        r.add(
            Command::new("view.predictions", "Show predictions", Menu::View, |v| {
                let on = v.layer_visible(Layer::Predictions);
                v.set_layer_visible(Layer::Predictions, !on);
            })
            .needs_slide()
            .describe("Show or hide all prediction layers (score maps and scored points) on the open slide."),
        );

        r.add(
            Command::with_args(
                "predictions.list",
                "List prediction layers",
                Menu::Analyze,
                json!({ "type": "object", "properties": {} }),
                |v: &mut dyn Viewer, args: &Value| -> CommandResult { v.predictions("list", args) },
            )
            .needs_slide()
            .hidden()
            .read_only()
            .describe("List every prediction layer (PredictionMap or ScoredPoints) on the open slide, with its provenance, channels, display settings and value range."),
        );

        r.add(
            Command::with_args(
                "predictions.add",
                "Add prediction layer",
                Menu::Analyze,
                json!({
                    "type": "object",
                    "required": ["name"],
                    "properties": {
                        "id": { "type": "string", "description": "Layer id (optional; derived from name)" },
                        "name": { "type": "string", "description": "Human-readable layer name" },
                        "kind": { "type": "string", "enum": ["map", "points"], "description": "map (default) or points" },
                        "channels": { "type": "array", "items": { "type": "string" } },
                        "tiles": { "type": "array", "description": "For kind=map: array of [x, y, w, h] boxes in level-0 pixels" },
                        "values": { "type": "array", "description": "For kind=map: row-major float values (tiles * channels)" },
                        "points": { "type": "array", "description": "For kind=points: array of {x, y, score, class?, radius?}" },
                        "provenance": { "type": "object" },
                        "display": { "type": "object" }
                    }
                }),
                |v: &mut dyn Viewer, args: &Value| -> CommandResult { v.predictions("add", args) },
            )
            .needs_slide()
            .hidden()
            .requires(Permission::Annotate)
            .describe("Add or replace a prediction layer (PredictionMap or ScoredPoints) on the open slide without overwriting cell detections. Refused when it can't be shown: a tile without a width or height, an opacity outside 0 to 1, a range whose min is more than its max. The answer, like predictions.list, says in outside (partly or wholly) and outside_count what lies outside the slide, which usually means coordinates at another level or in µm. Supports Undo and saves to the project."),
        );

        r.add(
            Command::with_args(
                "predictions.remove",
                "Remove prediction layer",
                Menu::Analyze,
                json!({
                    "type": "object",
                    "required": ["id"],
                    "properties": {
                        "id": { "type": "string", "description": "Prediction layer id to remove" },
                        "run": { "type": "boolean", "description": "Also remove the other layers of the same run of an outside method, as one step of Undo" }
                    }
                }),
                |v: &mut dyn Viewer, args: &Value| -> CommandResult {
                    v.predictions("remove", args)
                },
            )
            .needs_slide()
            .hidden()
            .requires(Permission::Annotate)
            .describe("Remove a prediction layer from the open slide. In a project it goes to the trash: Undo puts it back, and so does project.restore later, still saying who saved it."),
        );

        r.add(
            Command::with_args(
                "predictions.set",
                "Adjust prediction layer",
                Menu::Analyze,
                json!({
                    "type": "object",
                    "required": ["id"],
                    "properties": {
                        "id": { "type": "string", "description": "Prediction layer id" },
                        "visible": { "type": "boolean" },
                        "opacity": { "type": "number", "minimum": 0.0, "maximum": 1.0 },
                        "colormap": { "type": "string", "enum": ["viridis", "magma", "diverging", "categorical"] },
                        "channel": { "type": "integer", "minimum": 0 },
                        "threshold": { "type": ["number", "null"] },
                        "range": { "type": ["array", "null"] }
                    }
                }),
                |v: &mut dyn Viewer, args: &Value| -> CommandResult { v.predictions("set", args) },
            )
            .needs_slide()
            .hidden()
            .describe("Change how a prediction layer is shown: visibility, opacity, colourmap, channel, threshold cut-off or value range. Only in this window: the stored layer keeps the look it was saved with."),
        );

        r.add(
            Command::with_args(
                "predictions.top",
                "Top prediction tiles or points",
                Menu::Analyze,
                json!({
                    "type": "object",
                    "required": ["id"],
                    "properties": {
                        "id": { "type": "string", "description": "Prediction layer id" },
                        "limit": { "type": "integer", "minimum": 1, "description": "How many top items to return (default 20)" },
                        "index": { "type": "integer", "minimum": 0, "description": "If set, pan and zoom the viewer to this 0-based rank" }
                    }
                }),
                |v: &mut dyn Viewer, args: &Value| -> CommandResult { v.predictions("top", args) },
            )
            .needs_slide()
            .hidden()
            .describe("Return the highest-scoring tiles or points of a prediction layer that the cut-off leaves (in a difference map, the largest differences either way), and optionally jump the viewport straight to one of them."),
        );

        r.add(
            Command::with_args(
                "predictions.compare",
                "Compare two prediction maps",
                Menu::Analyze,
                json!({
                    "type": "object",
                    "required": ["a", "b"],
                    "properties": {
                        "a": { "type": "string", "description": "First prediction map id" },
                        "b": { "type": "string", "description": "Second prediction map id" },
                        "channel_a": { "type": "integer", "minimum": 0 },
                        "channel_b": { "type": "integer", "minimum": 0 },
                        "id": { "type": "string", "description": "Optional id for the new difference layer" },
                        "name": { "type": "string", "description": "Optional name for the new difference layer" }
                    }
                }),
                |v: &mut dyn Viewer, args: &Value| -> CommandResult { v.predictions("compare", args) },
            )
            .needs_slide()
            .hidden()
            .requires(Permission::Annotate)
            .describe("Create a diverging difference map (A - B) across matching tiles of two prediction maps on the open slide."),
        );

        r.add(
            Command::with_args(
                "predictions.export",
                "Export prediction layer",
                Menu::File,
                json!({
                    "type": "object",
                    "required": ["id"],
                    "properties": {
                        "id": { "type": "string", "description": "Prediction layer id" },
                        "format": { "type": "string", "enum": ["geojson", "csv", "json"], "description": "Export format (default geojson)" },
                        "path": { "type": "string", "description": "Optional output file path on desktop" }
                    }
                }),
                |v: &mut dyn Viewer, args: &Value| -> CommandResult { v.predictions("export", args) },
            )
            .needs_slide()
            .hidden()
            .describe("Export a prediction layer as GeoJSON, CSV or JSON (returned directly or saved to a file on desktop)."),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(id: &str) -> PredictionLayer {
        let v = json!({
            "id": id, "name": id, "kind": "map",
            "tiles": [[0, 0, 10, 10]], "values": [0.5],
        });
        PredictionLayer::from_json(&v, None).unwrap()
    }

    #[test]
    fn removing_a_map_shows_the_one_it_replaced_but_not_one_a_person_hid() {
        let mut s = PredictionState::default();
        s.upsert(map("a"));
        s.upsert(map("b"));
        assert!(!s.get("a").unwrap().visible);
        s.remove("b");
        assert!(s.get("a").unwrap().visible);

        s.upsert(map("b"));
        apply_set(s.get_mut("a").unwrap(), &json!({ "visible": false })).unwrap();
        s.remove("b");
        assert!(!s.get("a").unwrap().visible);
    }

    #[test]
    fn a_layer_that_comes_back_finds_the_view_as_it_was() {
        let both = |s: &PredictionState| ["a", "b"].map(|id| s.get(id).unwrap().visible);
        let start = || {
            let mut s = PredictionState::default();
            s.upsert(map("a"));
            s.upsert(map("b"));
            apply_set(s.get_mut("a").unwrap(), &json!({ "visible": true })).unwrap();
            assert_eq!(both(&s), [true, true]);
            s
        };
        // By Undo.
        let mut s = start();
        let gone = s.remove("b").unwrap();
        s.put_back(gone);
        assert_eq!(both(&s), [true, true]);
        // From the trash.
        let gone = s.remove("b").unwrap();
        s.absorb(gone, "stored".into());
        assert_eq!(both(&s), [true, true]);
        // Something else under its name arrives by itself.
        s.remove("b").unwrap();
        let mut other = map("b");
        other.name = "Another".into();
        other.data = map_of(0.9);
        s.absorb(other, "other".into());
        assert_eq!(both(&s), [true, false]);
        // Several at once: the last to go comes back first.
        let mut s = start();
        let (a, b) = (s.remove("a").unwrap(), s.remove("b").unwrap());
        s.put_back(b);
        s.put_back(a);
        assert_eq!(both(&s), [true, true]);
    }

    fn map_of(value: f64) -> PredictionData {
        let v = json!({
            "id": "x", "name": "x", "kind": "map",
            "tiles": [[0, 0, 10, 10]], "values": [value],
        });
        PredictionLayer::from_json(&v, None).unwrap().data
    }

    /// Draws the panel twice in a card of its usual width: what it asked
    /// for, and how wide it became.
    fn draw(layers: Vec<PredictionLayer>) -> (Vec<PredictionAction>, f32) {
        let mut s = PredictionState::default();
        for l in layers {
            s.upsert(l);
        }
        let ctx = egui::Context::default();
        let (mut asked, mut width) = (Vec::new(), 0.0);
        for _ in 0..2 {
            let mut out = ctx.run_ui(Default::default(), |ui| {
                ui.set_max_width(280.0);
                let r = ui.scope(|ui| asked.extend(panel_section(ui, &s, true, true)));
                width = r.response.rect.width();
            });
            out.textures_delta.clear();
        }
        (asked, width)
    }

    #[test]
    fn the_cut_off_stays_off_until_someone_moves_it() {
        let v = json!({
            "id": "p", "name": "p", "kind": "points",
            "points": [{ "x": 1, "y": 1, "score": 0.91268 }, { "x": 9, "y": 9, "score": 0.99571 }],
        });
        let (asked, _) = draw(vec![PredictionLayer::from_json(&v, None).unwrap()]);
        assert!(asked.is_empty());
    }

    #[test]
    fn two_long_names_leave_the_panel_as_wide_as_it_was() {
        let long = "a model with quite a long name: metastasis score of each patch";
        let (_, one) = draw(vec![map(&slugify_layer_id(long))]);
        let named = |id: &str| PredictionLayer {
            name: long.into(),
            ..map(id)
        };
        let (_, two) = draw(vec![named("a"), named("b")]);
        assert!(two <= one.max(280.0) + 1.0, "{two} after {one}");
    }

    #[test]
    fn a_run_is_its_own_layers_only() {
        let mut s = PredictionState::default();
        for id in [
            "method:x.y:1.map",
            "method:x.y:1.points",
            "method:x.y:2.map",
            "a.map",
            "a.b",
        ] {
            s.upsert(map(id));
        }
        assert_eq!(s.same_run("method:x.y:1.map").len(), 2);
        assert_eq!(s.same_run("method:x.y:2.map").len(), 1);
        assert_eq!(s.same_run("a.map"), ["a.map"]);
    }
}
