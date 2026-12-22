//! The case view: every slide of review mode's open case on one screen, so
//! a person can look at the whole case, then approve it or open the slide
//! that needs a closer look.
//!
//! Each tile shows the slide's overview, the boxes on it (the PHI check's
//! and an agent's), the agent's tier and reason, and whether the slide is
//! signed off, ready to approve, or in the way and why. Tiles fill in as
//! they load, a few at a time: first the stored thumbnail, then a sharper
//! overview. The viewer's side is in `viewer/work_mode.rs`
//! (`work.case-view`, `work.approve-case`); see `docs/review-mode.md`.

use std::sync::Arc;

use egui::{Color32, Rect, RichText, Ui};
use patina_api::{Value, json};
use patina_core::project::{ProjectStore, Slide, SlideId};
use patina_core::review_triage::{self, SlideTriage};
use patina_core::work::Stage;
use patina_core::{Channels, TileSource, case_approval, review_sheet};

use crate::annotate::Edit;
use crate::decode::Decoded;
use crate::loader::Job;
use crate::overview;
use crate::project::Session;
use crate::review_mode::{Entry, SUMMARY_CHARS, tier_colour};
use crate::theme::tokens;
use crate::work_ui::stage_colour;

/// Longest edge of a tile's picture, in pixels.
const TILE_PX: u32 = 800;

/// Slides read at once, so a case of whole slides doesn't swamp the disk or
/// the server.
const AT_ONCE: usize = 4;

/// A box on a slide, in full-resolution pixels.
#[derive(Debug, Clone, PartialEq)]
struct Mark {
    rect: Rect,
    redact: bool,
}

/// What a tile says about its slide's sheet.
#[derive(Debug, Clone, PartialEq)]
struct Facts {
    marks: Vec<Mark>,
    /// Suggestions approving would take as answers.
    suggested: usize,
    /// Why approving the case would be refused because of this slide.
    blocked: Option<String>,
    triage: Option<SlideTriage>,
}

struct Picture {
    texture: egui::TextureHandle,
    /// The slide's full-resolution size.
    size: egui::Vec2,
    left_out: LeftOut,
}

/// What a picture leaves out of a multichannel slide.
struct LeftOut {
    /// Channels it does not show, by name.
    hidden: Vec<String>,
    /// The slide opens with some channels switched off, so showing every
    /// channel makes another picture.
    differs: bool,
}

/// The pixels, the slide's full-resolution size and the channels left out.
type Read = Result<(Decoded, egui::Vec2, LeftOut), String>;

struct Tile {
    slide: SlideId,
    name: String,
    uri: String,
    facts: Option<Result<Facts, String>>,
    facts_job: Option<Job<Result<Facts, String>>>,
    picture: Option<Result<Picture, String>>,
    picture_job: Option<Job<Read>>,
}

pub struct CaseView {
    pub project: String,
    pub case: String,
    /// Draw every channel, also those a slide opens with switched off.
    all_channels: bool,
    tiles: Vec<Tile>,
}

/// Annotation boxes a reviewer should see: `Candidate` (the PHI check's, a
/// detector's, or an agent's) and `Redact`.
fn marks(features: &Value) -> Vec<Mark> {
    let list = features["features"].as_array().into_iter().flatten();
    list.filter_map(|f| {
        let redact = match f["properties"]["classification"]["name"].as_str()? {
            "Candidate" => false,
            "Redact" => true,
            _ => return None,
        };
        let mut rect = Rect::NOTHING;
        extend(&mut rect, &f["geometry"]["coordinates"]);
        rect.is_finite().then_some(Mark { rect, redact })
    })
    .collect()
}

/// Grow `rect` to hold every point in nested GeoJSON coordinates.
fn extend(rect: &mut Rect, v: &Value) {
    let Some(a) = v.as_array() else { return };
    match (
        a.first().and_then(Value::as_f64),
        a.get(1).and_then(Value::as_f64),
    ) {
        (Some(x), Some(y)) => rect.extend_with(egui::pos2(x as f32, y as f32)),
        _ => a.iter().for_each(|x| extend(rect, x)),
    }
}

fn facts_of(slide: &Slide, features: &Value) -> Facts {
    let sheet = review_sheet::build(slide, features);
    Facts {
        marks: marks(features),
        suggested: sheet.outcome().suggested,
        blocked: case_approval::blocker(slide, &sheet),
        triage: review_triage::of(slide),
    }
}

async fn read_facts(
    store: Arc<dyn ProjectStore>,
    project: String,
    slide: SlideId,
) -> Result<Facts, String> {
    let e = |e: patina_core::PatinaError| e.to_string();
    let s = store.get_slide(&project, &slide).await.map_err(e)?;
    let set = store.load_annotations(&project, &slide).await.map_err(e)?;
    Ok(facts_of(&s, &set.features))
}

async fn read_picture(source: Result<Arc<dyn TileSource>, String>, all_channels: bool) -> Read {
    let source = source?;
    let info = source.info();
    let mut displays = patina_core::ChannelDisplay::defaults(&info.channels);
    // Fluorescence uses Auto ranges, as the viewer does on open.
    if let Channels::Multi { pixel_type, .. } = &info.channels
        && let Ok(stats) = patina_core::channel_stats(source.as_ref()).await
    {
        for (c, st) in displays.iter_mut().zip(&stats) {
            c.apply_preset(patina_core::RangePreset::Auto, *pixel_type, Some(st));
        }
    }
    let differs = displays.iter().any(|d| !d.visible);
    if all_channels {
        displays.iter_mut().for_each(|d| d.visible = true);
    }
    let hidden = patina_core::hidden_channels(&info.channels, &displays);
    let size = egui::vec2(info.width() as f32, info.height() as f32);
    let d = overview::build_overview_at(source.as_ref(), &displays, TILE_PX).await?;
    Ok((d, size, LeftOut { hidden, differs }))
}

impl CaseView {
    /// The view of `e`'s case, keeping the pictures `old` has of the same
    /// slides; what the tiles say is read afresh.
    pub fn new(e: &Entry, project: &Session, old: Option<CaseView>) -> Self {
        let all_channels = old.as_ref().is_some_and(|o| o.all_channels);
        let mut old = old
            .filter(|o| o.project == e.key.project)
            .map(|o| o.tiles)
            .unwrap_or_default();
        let tiles = e
            .item
            .case
            .slides
            .iter()
            .map(|s| {
                let kept = old
                    .iter()
                    .position(|t| t.slide == s.id)
                    .map(|i| old.swap_remove(i));
                let (picture, picture_job) =
                    kept.map_or((None, None), |t| (t.picture, t.picture_job));
                Tile {
                    slide: s.id.clone(),
                    name: s.name.clone(),
                    uri: project
                        .slide(&s.id)
                        .map(|x| x.uri.clone())
                        .unwrap_or_default(),
                    facts: None,
                    facts_job: None,
                    picture,
                    picture_job,
                }
            })
            .collect();
        Self {
            project: e.key.project.clone(),
            case: e.key.case.clone(),
            all_channels,
            tiles,
        }
    }

    /// Draw every channel of each slide, or only those it opens with.
    /// Pictures that would differ are read again.
    pub fn set_all_channels(&mut self, on: bool) {
        if self.all_channels == on {
            return;
        }
        self.all_channels = on;
        for t in &mut self.tiles {
            if !matches!(&t.picture, Some(Ok(p)) if !p.left_out.differs) {
                t.picture = None;
                t.picture_job = None;
            }
        }
    }

    /// Slides whose picture leaves channels out.
    fn with_hidden(&self) -> usize {
        self.tiles.iter().filter(|t| !t.hidden().is_empty()).count()
    }

    /// Take what has loaded and start the next reads. True while any is
    /// still to come.
    pub fn poll(&mut self, ctx: &egui::Context, project: &Session) -> bool {
        for t in &mut self.tiles {
            if let Some(r) = t.facts_job.as_mut().and_then(Job::take) {
                t.facts_job = None;
                t.facts = Some(r);
            }
            if let Some(r) = t.picture_job.as_mut().and_then(Job::take) {
                t.picture_job = None;
                t.picture = Some(r.map(|(d, size, left_out)| Picture {
                    texture: overview::texture(ctx, &format!("case-{}", t.slide), &d),
                    size,
                    left_out,
                }));
            }
        }
        let mut free = AT_ONCE.saturating_sub(
            self.tiles
                .iter()
                .filter(|t| t.facts_job.is_some() || t.picture_job.is_some())
                .count(),
        );
        // What each tile says first: it is quick, and what approving needs.
        for t in &mut self.tiles {
            if free > 0 && t.facts.is_none() && t.facts_job.is_none() {
                let (store, p, s) = (project.store.clone(), project.id.clone(), t.slide.clone());
                t.facts_job = Some(Job::spawn_async(ctx, move || read_facts(store, p, s)));
                free -= 1;
            }
        }
        let all = self.all_channels;
        for t in &mut self.tiles {
            if free > 0 && t.picture.is_none() && t.picture_job.is_none() {
                let (opener, uri) = (project.opener.clone(), t.uri.clone());
                t.picture_job = Some(Job::spawn_async(ctx, move || async move {
                    let source = match &opener {
                        Some(f) => f(&uri),
                        None => crate::project::open_uri(&uri),
                    };
                    read_picture(source, all).await
                }));
                free -= 1;
            }
        }
        self.loading()
    }

    fn loading(&self) -> bool {
        self.tiles
            .iter()
            .any(|t| t.facts.is_none() || t.picture.is_none())
    }

    /// How the case stands for approving, in one line, and whether nothing
    /// is in the way.
    fn readiness(&self, e: &Entry) -> (String, bool) {
        let open = |t: &&Tile| {
            e.item
                .case
                .slides
                .iter()
                .any(|s| s.id == t.slide && !signed(s.stage))
        };
        let left: Vec<&Tile> = self.tiles.iter().filter(open).collect();
        if left.is_empty() {
            return ("Every slide is signed off".into(), false);
        }
        if left.iter().any(|t| t.facts.is_none()) {
            return ("Reading the case…".into(), false);
        }
        let facts = || left.iter().filter_map(|t| t.facts.as_ref());
        let stuck = facts()
            .filter(|f| f.as_ref().map_or(true, |f| f.blocked.is_some()))
            .count();
        if stuck > 0 {
            return (
                format!(
                    "{stuck} slide{} to sign off on {} own first",
                    if stuck == 1 { "" } else { "s" },
                    if stuck == 1 { "its" } else { "their" }
                ),
                false,
            );
        }
        let n: usize = facts().flatten().map(|f| f.suggested).sum();
        let text = match n {
            0 => "Ready to approve".to_owned(),
            1 => "Ready to approve: 1 suggestion becomes your answer".to_owned(),
            n => format!("Ready to approve: {n} suggestions become your answers"),
        };
        (text, true)
    }

    pub fn to_json(&self, e: &Entry) -> Value {
        let (text, ready) = self.readiness(e);
        json!({
            "case": self.case,
            "project": self.project,
            "ready": ready,
            "message": text,
            "loading": self.loading(),
            "all_channels": self.all_channels,
            "slides": self.tiles.iter().map(|t| {
                let f = t.facts.as_ref().and_then(|f| f.as_ref().ok());
                json!({
                    "id": t.slide,
                    "name": t.name,
                    "boxes": f.map(|f| f.marks.len()),
                    "suggested": f.map(|f| f.suggested),
                    "blocked": f.and_then(|f| f.blocked.clone()),
                    "tier": f.and_then(|f| f.triage.as_ref()).map(|t| t.tier),
                    "picture": matches!(t.picture, Some(Ok(_))),
                    "channels_not_shown": t.hidden(),
                    "error": match (&t.facts, &t.picture) {
                        (Some(Err(e)), _) | (_, Some(Err(e))) => Some(e),
                        _ => None,
                    },
                })
            }).collect::<Vec<_>>(),
        })
    }
}

impl Tile {
    /// Channels its picture leaves out, by name.
    fn hidden(&self) -> &[String] {
        match &self.picture {
            Some(Ok(p)) => &p.left_out.hidden,
            _ => &[],
        }
    }
}

fn signed(s: Stage) -> bool {
    matches!(s, Stage::SignedOff | Stage::SecondCheck)
}

/// Columns and tile size that show `n` tiles in `area` as large as they
/// go without scrolling, never smaller than is any use.
fn layout(n: usize, area: egui::Vec2, gap: f32) -> (usize, egui::Vec2) {
    let mut best = (1, egui::Vec2::ZERO);
    for cols in 1..=n.max(1) {
        let rows = n.max(1).div_ceil(cols);
        let w = (area.x - gap * (cols as f32 - 1.0)) / cols as f32;
        let h = (area.y - gap * (rows as f32 - 1.0)) / rows as f32;
        // Room for the two lines under the picture.
        let side = w.min(h - CAPTION);
        if side > best.1.x.min(best.1.y - CAPTION) {
            best = (cols, egui::vec2(w, h));
        }
    }
    let (cols, size) = best;
    if size.x >= MIN_TILE && size.y >= MIN_TILE + CAPTION {
        return (cols, size);
    }
    // Too many to fit: a scrolling grid.
    let cols = (((area.x + gap) / (MIN_TILE + gap)) as usize).max(1);
    let w = (area.x - gap * (cols as f32 - 1.0)) / cols as f32;
    (cols, egui::vec2(w, w + CAPTION))
}

/// Height under a tile's picture for its name and what it says.
const CAPTION: f32 = 40.0;

/// The narrowest useful tile, in points.
const MIN_TILE: f32 = 170.0;

/// Draw the view in the space left for the slide. A click opens a slide.
/// Returns the slides whose sharp picture was wholly on screen.
pub fn show(
    ui: &mut Ui,
    v: &CaseView,
    e: &Entry,
    project: &mut Session,
    pending: &mut Vec<Edit>,
) -> Vec<SlideId> {
    let mut shown = Vec::new();
    ui.horizontal(|ui| {
        ui.label(RichText::new(&v.case).strong().size(tokens::HEADING_SIZE));
        ui.weak(format!(
            "{} slide{}",
            v.tiles.len(),
            if v.tiles.len() == 1 { "" } else { "s" }
        ));
        let (text, ready) = v.readiness(e);
        ui.label(RichText::new(text).color(if ready {
            tokens::SUCCESS
        } else {
            tokens::TEXT_SECONDARY
        }));
        // Writing can be in one channel only, so say what is left out.
        let n = v.with_hidden();
        if n > 0 || v.all_channels {
            ui.separator();
            let mut on = v.all_channels;
            let r = ui.checkbox(&mut on, "Show every channel").on_hover_text(
                "Draws each slide with all its channels on, also background channels such as AF1. Writing can be in one channel only.",
            );
            if r.changed() {
                pending.push(("work.case-view", json!({ "show": true, "all_channels": on })));
            }
            if n > 0 {
                ui.colored_label(
                    tokens::WARNING,
                    format!(
                        "{n} slide{} with channels not shown",
                        if n == 1 { "" } else { "s" }
                    ),
                );
            }
        }
    });
    // The case bar has the agent's line; the whole of a long one is here.
    if let Some(s) = &e.item.case.triage_summary
        && review_triage::shorten(s, SUMMARY_CHARS) != *s
    {
        ui.label(format!("Agent: {s}"));
    }
    ui.add_space(4.0);
    let gap = 10.0;
    let (cols, size) = layout(v.tiles.len(), ui.available_size(), gap);
    let mut budget = 4;
    egui::ScrollArea::vertical()
        .auto_shrink(false)
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing = egui::vec2(gap, gap);
            for row in v.tiles.chunks(cols) {
                ui.horizontal(|ui| {
                    for t in row {
                        let stage = e.item.case.slides.iter().find(|s| s.id == t.slide);
                        let stage = stage.map_or(Stage::Review, |s| s.stage);
                        let r = tile(ui, t, stage, size, project, &mut budget);
                        // Half a point of rounding is not scrolled away.
                        if matches!(t.picture, Some(Ok(_)))
                            && ui.clip_rect().expand(1.0).contains_rect(r.rect)
                        {
                            shown.push(t.slide.clone());
                        }
                        if r.clicked() {
                            pending.push((
                                "work.open-case",
                                json!({ "case": e.key.case, "project": e.key.project, "role": e.key.role, "slide": t.slide }),
                            ));
                        }
                    }
                });
            }
        });
    shown
}

/// What a tile says under its slide's name.
fn says(t: &Tile, stage: Stage) -> (String, Color32) {
    if signed(stage) {
        return (stage.label().to_owned(), stage_colour(stage));
    }
    match &t.facts {
        None => ("Reading…".into(), tokens::TEXT_WEAK),
        Some(Err(e)) => (e.clone(), tokens::ERROR),
        Some(Ok(f)) => match (&f.blocked, f.suggested) {
            (Some(why), _) => (why.clone(), tokens::WARNING),
            (None, 0) => ("Ready".into(), tokens::SUCCESS),
            (None, n) => (
                format!("Ready, {n} suggestion{}", if n == 1 { "" } else { "s" }),
                tokens::SUCCESS,
            ),
        },
    }
}

fn tile(
    ui: &mut Ui,
    t: &Tile,
    stage: Stage,
    size: egui::Vec2,
    project: &mut Session,
    budget: &mut usize,
) -> egui::Response {
    let (rect, r) = ui.allocate_exact_size(size, egui::Sense::click());
    let (text, colour) = says(t, stage);
    let facts = t.facts.as_ref().and_then(|f| f.as_ref().ok());
    let triage = facts.and_then(|f| f.triage.as_ref());
    let mut label = match triage {
        Some(a) => format!("Open {}: {text} · agent: {}", t.name, a.tier.label()),
        None => format!("Open {}: {text}", t.name),
    };
    if let Some(note) = patina_core::hidden_note(t.hidden()) {
        label += &format!(" · {note}");
    }
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &label));
    if ui.is_rect_visible(rect) {
        let p = ui.painter_at(rect);
        let frame = if r.hovered() || r.has_focus() {
            egui::Stroke::new(2.0, tokens::ACCENT)
        } else {
            egui::Stroke::new(1.0, ui.visuals().widgets.noninteractive.bg_stroke.color)
        };
        p.rect(
            rect,
            6.0,
            ui.visuals().faint_bg_color,
            frame,
            egui::StrokeKind::Inside,
        );
        let area = Rect::from_min_max(
            rect.min + egui::vec2(6.0, 6.0),
            egui::pos2(rect.max.x - 6.0, rect.max.y - CAPTION),
        );
        // The sharp picture, else the stored thumbnail until it is there.
        let sharp = t.picture.as_ref().and_then(|x| x.as_ref().ok());
        let texture = match sharp {
            Some(x) => Some(x.texture.clone()),
            None => project
                .slide(&t.slide)
                .cloned()
                .and_then(|s| project.thumbnail(ui.ctx(), &s, budget)),
        };
        if let Some(tex) = &texture {
            let s = tex.size_vec2();
            let k = (area.width() / s.x).min(area.height() / s.y);
            let at = Rect::from_center_size(area.center(), s * k);
            let uv = Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
            p.image(tex.id(), at, uv, Color32::WHITE);
            if let (Some(pic), Some(f)) = (sharp, facts) {
                for m in &f.marks {
                    // Never too small to notice on a whole slide.
                    let to = |q: egui::Pos2| at.min + q.to_vec2() / pic.size * at.size();
                    let b = Rect::from_min_max(to(m.rect.min), to(m.rect.max));
                    let b = Rect::from_center_size(b.center(), b.size().max(egui::vec2(8.0, 8.0)));
                    let c = if m.redact {
                        tokens::ERROR
                    } else {
                        tokens::WARNING
                    };
                    p.rect_stroke(b, 1.0, egui::Stroke::new(2.0, c), egui::StrokeKind::Outside);
                }
            }
        } else {
            let msg = match &t.picture {
                Some(Err(_)) => "No picture: open the slide",
                _ => "Loading…",
            };
            p.text(
                area.center(),
                egui::Align2::CENTER_CENTER,
                msg,
                egui::FontId::proportional(12.0),
                tokens::TEXT_WEAK,
            );
        }
        if let Some(a) = triage {
            let g = p.layout_no_wrap(
                a.tier.label().to_owned(),
                egui::FontId::proportional(11.0),
                tier_colour(a.tier),
            );
            let bg = Rect::from_min_size(area.min, g.size() + egui::vec2(10.0, 4.0));
            p.rect_filled(bg, 4.0, ui.visuals().panel_fill);
            p.galley(bg.min + egui::vec2(5.0, 2.0), g, Color32::WHITE);
        }
        if let Some(note) = patina_core::hidden_note(t.hidden()) {
            let mut job = egui::text::LayoutJob::simple_singleline(
                note,
                egui::FontId::proportional(11.0),
                tokens::WARNING,
            );
            job.wrap = egui::text::TextWrapping::truncate_at_width(area.width() - 10.0);
            let g = p.layout_job(job);
            let size = g.size() + egui::vec2(10.0, 4.0);
            let bg = Rect::from_min_size(area.left_bottom() - egui::vec2(0.0, size.y), size);
            p.rect_filled(bg, 4.0, ui.visuals().panel_fill);
            p.galley(bg.min + egui::vec2(5.0, 2.0), g, Color32::WHITE);
        }
        let line = |y: f32, text: &str, size: f32, c: Color32| {
            let mut job = egui::text::LayoutJob::simple_singleline(
                text.to_owned(),
                egui::FontId::proportional(size),
                c,
            );
            job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width() - 16.0);
            let g = p.layout_job(job);
            p.galley(egui::pos2(rect.min.x + 8.0, y), g, c);
        };
        line(
            rect.max.y - CAPTION + 4.0,
            &t.name,
            13.0,
            ui.visuals().text_color(),
        );
        line(rect.max.y - CAPTION + 21.0, &text, 11.0, colour);
    }
    r.on_hover_ui(|ui| {
        ui.strong(&t.name);
        ui.colored_label(colour, &text);
        if let Some(a) = triage {
            ui.label(format!("Agent: {}. {}", a.tier.label(), a.why));
        }
        if !t.hidden().is_empty() {
            ui.colored_label(
                tokens::WARNING,
                format!("Channels not shown: {}", t.hidden().join(", ")),
            );
        }
        if let Some(Err(e)) = &t.picture {
            ui.colored_label(tokens::ERROR, e);
        }
        ui.weak("Click to open it at full resolution");
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_case_fits_the_window_and_a_huge_one_scrolls() {
        let area = egui::vec2(1400.0, 800.0);
        // Two whole slides and ten regions, all on one screen.
        let (cols, size) = layout(12, area, 10.0);
        let rows = 12_usize.div_ceil(cols);
        assert!(size.x * cols as f32 <= area.x && size.y * rows as f32 <= area.y);
        assert!(size.x >= MIN_TILE, "{cols} {size:?}");
        let (cols, size) = layout(300, area, 10.0);
        assert!(cols >= 6 && size.x >= MIN_TILE, "{cols} {size:?}");
        assert_eq!(layout(0, area, 10.0).0, 1);
    }

    #[test]
    fn boxes_come_from_candidates_and_redactions() {
        let square = |c: &str, x: f64| {
            json!({"properties": {"classification": {"name": c}},
                "geometry": {"type": "Polygon", "coordinates":
                    [[[x, 0], [x + 10.0, 0], [x + 10.0, 20], [x, 20], [x, 0]]]}})
        };
        let m = marks(&json!({"features": [
            square("Candidate", 5.0), square("Redact", 50.0), square("Tumour", 90.0),
            {"properties": {}, "geometry": null}]}));
        assert_eq!(m.len(), 2);
        assert_eq!(m[0].rect.min, egui::pos2(5.0, 0.0));
        assert_eq!(m[0].rect.max, egui::pos2(15.0, 20.0));
        assert!(!m[0].redact && m[1].redact);
    }
}
