//! Checking many alignments at once (Compare > Check alignments…): the
//! project's pairs in the order they need looking at, and one picture for
//! each ([`patina_register::picture`]) to judge it by.
//!
//! Pictures are drawn on a thread of their own, the one on show first and
//! then the next few down the list, so going through it does not wait.

use std::collections::HashMap;

use patina_core::project::{RegistrationRecord, RegistrationStatus};
use patina_register::picture::{self, CELL, HEADER, Picture};

use super::compare::preference;
use super::*;
use crate::annotate::Edit;
use crate::theme::tokens;
use serde_json::json;

/// Pictures drawn ahead of the one on show, and most kept (3 MB each).
const AHEAD: usize = 3;
const KEEP: usize = 40;

/// Width of the list.
const LIST: f32 = 300.0;

/// A picture belongs to one revision of an alignment.
type Key = (String, u64);

#[derive(Default)]
pub(super) struct Alignments {
    open: bool,
    /// The alignment on show.
    selected: Option<String>,
    /// Oldest first.
    pictures: Vec<(Key, Result<Picture, String>)>,
    job: Option<(Key, Job<Result<Picture, String>>)>,
    texture: Option<(Key, egui::TextureHandle)>,
    /// Slides whose picture was just written to a file, and when.
    written: Option<(f64, [String; 2])>,
}

impl Alignments {
    pub fn busy(&self) -> bool {
        self.job.is_some()
    }

    /// Show this one when the window opens.
    pub fn choose(&mut self, id: String) {
        self.selected = Some(id);
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    fn picture(&self, key: &Key) -> Option<&Result<Picture, String>> {
        self.pictures.iter().find(|(k, _)| k == key).map(|(_, p)| p)
    }

    fn poll(&mut self) {
        if let Some((_, job)) = &mut self.job
            && let Some(done) = job.take()
        {
            let (key, _) = self.job.take().expect("a job");
            self.pictures.push((key, done));
            if self.pictures.len() > KEEP {
                drop(self.pictures.remove(0));
            }
        }
    }
}

fn key(r: &RegistrationRecord) -> Key {
    (r.id.clone(), r.revision)
}

/// A pair of slides, by the alignment in use.
struct Case<'a> {
    record: &'a RegistrationRecord,
    /// Other alignments of the two, not in use.
    others: usize,
}

/// Every aligned pair once, in the order to check them: failed ones, then
/// unverified ones with the least evidence first, then verified ones: those
/// where part of the tissue could not be matched, then the largest error
/// first.
fn worklist(all: &[RegistrationRecord]) -> Vec<Case<'_>> {
    let mut pairs: HashMap<[&str; 2], Vec<&RegistrationRecord>> = HashMap::new();
    for r in all {
        let mut pair = [r.fixed.as_str(), r.moving.as_str()];
        pair.sort_unstable();
        pairs.entry(pair).or_default().push(r);
    }
    let mut cases: Vec<Case> = pairs
        .into_values()
        .filter_map(|of| {
            let record = of.iter().max_by(|a, b| preference(a).cmp(&preference(b)))?;
            Some(Case {
                record,
                others: of.len() - 1,
            })
        })
        .collect();
    // Small numbers first.
    let urgency = |r: &RegistrationRecord| match r.status() {
        RegistrationStatus::Failed => (0, 0.0),
        RegistrationStatus::NotVerified => {
            let n = |k: &str| r.details[k].as_f64();
            let share = n("places_matched").zip(n("places_checked"));
            (1, share.map_or(0.0, |(m, of)| m / of.max(1.0)))
        }
        RegistrationStatus::Verified => match r.verified_error_um() {
            Some((e, Some(_))) => (3, -e),
            // Too much of the tissue matched nowhere: torn, or missing.
            e => (2, -e.map_or(0.0, |e| e.0)),
        },
    };
    cases.sort_by(|a, b| {
        let (x, y) = (urgency(a.record), urgency(b.record));
        x.0.cmp(&y.0)
            .then(x.1.total_cmp(&y.1))
            .then_with(|| a.record.created_at.cmp(&b.record.created_at))
            .then_with(|| a.record.id.cmp(&b.record.id))
    });
    cases
}

fn status_look(s: RegistrationStatus) -> (Color32, &'static str) {
    match s {
        RegistrationStatus::Failed => (tokens::ERROR, "Failed"),
        RegistrationStatus::NotVerified => (tokens::WARNING, "Not verified"),
        RegistrationStatus::Verified => (tokens::SUCCESS, "Verified"),
    }
}

/// How far off one place is, for its caption.
fn place_words(p: &picture::Place, in_um: bool) -> String {
    let unit = if in_um { "µm" } else { "px" };
    match p.check {
        None => "no match found".into(),
        Some(c) if c.error <= c.resolution => format!("within {:.1} {unit}", c.resolution),
        Some(c) if c.error < 10.0 => format!("{:.1} {unit} off", c.error),
        Some(c) => format!("{:.0} {unit} off", c.error),
    }
}

/// How the places checked came out, in the colours of their dots.
fn counts_words(n: picture::Counts, in_um: bool) -> String {
    let (of, none) = (n.checked(), n.unmatched);
    if !in_um {
        return format!(
            "Of {of} places checked, {} found a match (blue dots) and {none} found none (rings). \
             The slides have no pixel size, so how far off the matches are is not known in microns.",
            n.matched()
        );
    }
    format!(
        "Of {of} places checked, {} are within {} µm (blue dots), {} within {} µm (yellow), {} \
         further off (red), and {none} found no match (rings).",
        n.close,
        picture::CLOSE,
        n.near,
        picture::NEAR,
        n.far
    )
}

/// Text on a picture, cut to `width` pixels, on a dark backing.
fn write(p: &mut Picture, (x, y): (usize, usize), text: &str, width: usize, colour: [u8; 3]) {
    use patina_figure::text;
    const EM: f32 = 13.0;
    let mut line = text.to_owned();
    while text::measure(&line, EM).width > width as f32 && line.chars().count() > 2 {
        line.pop();
        line.pop();
        line.push('…');
    }
    let m = text::measure(&line, EM);
    let (w, h) = (p.width, p.height);
    for by in y..(y + 18).min(h) {
        for bx in x..(x + m.width as usize + 8).min(w) {
            let i = (by * w + bx) * 3;
            for v in &mut p.rgb[i..i + 3] {
                *v /= 4;
            }
        }
    }
    let base = y as f32 + 13.0;
    text::rasterize(&line, x as f32 + 4.0, base, EM, true, |px, py, cover| {
        if px < 0 || py < 0 || px as usize >= w || py as usize >= h {
            return;
        }
        let i = (py as usize * w + px as usize) * 3;
        for (v, c) in p.rgb[i..i + 3].iter_mut().zip(colour) {
            let d = f32::from(*v);
            *v = (d + (f32::from(c) - d) * cover.clamp(0.0, 1.0)) as u8;
        }
    });
}

/// Say on the picture what is what, so it stands on its own as a file.
fn caption(p: &mut Picture, fixed: &str, moving: &str) {
    const WHITE: [u8; 3] = [240, 240, 240];
    const MAGENTA: [u8; 3] = [255, 130, 255];
    const GREEN: [u8; 3] = [110, 255, 110];
    write(p, (2, 3), &format!("1st: {fixed}"), CELL - 12, MAGENTA);
    let second = format!("2nd, moved onto it: {moving}");
    write(p, (CELL + 4, 3), &second, CELL - 12, GREEN);
    let below = |c, r| {
        let (x, y) = Picture::corner(c, r);
        (x + 2, y + CELL - 20)
    };
    for (n, place) in p.places.clone().iter().enumerate() {
        let (x, _) = Picture::corner(2 + n, 0);
        let first = if n == 0 && place.check.is_some() {
            "worst match, "
        } else {
            ""
        };
        let words = format!("{}: {first}{}", n + 1, place_words(place, p.in_um));
        write(p, (x, 3), &words, CELL - 10, WHITE);
        let [x, y, ..] = place.frame;
        let y = if y >= HEADER + 20 { y - 19 } else { y + 2 };
        write(p, (x, y), &(n + 1).to_string(), 20, WHITE);
    }
    write(p, below(0, 2), "1st, places checked", CELL, WHITE);
    write(p, below(1, 2), "2nd", CELL, WHITE);
    if !p.places.is_empty() {
        write(p, below(2, 0), "1st", CELL, MAGENTA);
        write(p, below(2, 1), "2nd", CELL, GREEN);
        write(p, below(2, 2), "nuclei of both", CELL, WHITE);
    }
}

impl State {
    fn case(&self, id: &str) -> Result<RegistrationRecord, String> {
        let all = &self.compare.registrations;
        let r = all.iter().find(|r| r.id == id);
        r.cloned().ok_or(format!("no registration {id}"))
    }

    /// Slides shown by the window's picture, or by one just written, for
    /// the access log and what agents may see.
    pub(super) fn pictured(&self) -> Vec<String> {
        let a = &self.alignments;
        let mut out = Vec::new();
        if let Some((k, _)) = a.texture.as_ref().filter(|_| a.open)
            && let Ok(r) = self.case(&k.0)
        {
            out.extend([r.fixed, r.moving]);
        }
        if let Some((_, pair)) = &a.written {
            out.extend(pair.clone());
        }
        out
    }

    /// Whether the picture of a registration is there to be written.
    pub(super) fn picture_drawn(&mut self, id: &Value) -> bool {
        self.alignments.poll();
        let Some(Ok(r)) = id.as_str().map(|id| self.case(id)) else {
            return false;
        };
        matches!(self.alignments.picture(&key(&r)), Some(Ok(_)))
    }

    /// Start drawing `r` unless something else is being drawn.
    fn draw_alignment(&mut self, r: &RegistrationRecord) -> Result<(), String> {
        if self.alignments.busy() {
            return Ok(());
        }
        let p = self.project.as_ref().ok_or("no project is open")?;
        let uri = |id: &str| {
            let s = p.slide(id).ok_or("one of its slides is not in the project");
            s.map(|s| s.uri.clone())
        };
        let (fixed, moving) = (
            p.open_slide(&uri(&r.fixed)?)?,
            p.open_slide(&uri(&r.moving)?)?,
        );
        let names = [self.slide_name(&r.fixed), self.slide_name(&r.moving)];
        let transform = r.transform.clone();
        let job = Job::spawn(&self.ctx, move || {
            let mut p = picture::picture(fixed, moving, &transform).map_err(|e| e.to_string())?;
            caption(&mut p, &names[0], &names[1]);
            Ok(p)
        });
        self.alignments.job = Some((key(r), job));
        Ok(())
    }

    pub(super) fn alignments_op(&mut self, op: &str, args: &Value) -> CommandResult {
        if self.project.is_none() {
            return Err("no project is open".into());
        }
        self.refresh_registrations();
        let id = args["registration"].as_str();
        match op {
            "review" => {
                self.alignments.open = args["close"].as_bool() != Some(true);
                if let Some(id) = id {
                    self.alignments.selected = Some(self.case(id)?.id);
                }
                Ok(json!({ "open": self.alignments.open }))
            }
            "worklist" => {
                let cases = worklist(&self.compare.registrations);
                let count = |s| cases.iter().filter(|c| c.record.status() == s).count();
                let counts = json!({
                    "failed": count(RegistrationStatus::Failed),
                    "not_verified": count(RegistrationStatus::NotVerified),
                    "verified": count(RegistrationStatus::Verified),
                });
                let only = args["status"].as_str();
                let list: Vec<Value> = cases
                    .iter()
                    .filter(|c| only.is_none_or(|s| json!(c.record.status()) == s))
                    .map(|c| {
                        let r = c.record;
                        json!({
                            "registration": r.id,
                            "fixed": r.fixed,
                            "fixed_name": self.slide_name(&r.fixed),
                            "moving": r.moving,
                            "moving_name": self.slide_name(&r.moving),
                            "method": r.method,
                            "status": r.status(),
                            "trust": r.trust(),
                            "other_alignments": c.others,
                        })
                    })
                    .collect();
                Ok(json!({ "counts": counts, "pairs": list }))
            }
            "picture" => {
                let r = self.case(id.ok_or("give a registration id")?)?;
                let path = args["path"].as_str().ok_or("give a path")?;
                if !path.to_lowercase().ends_with(".png") {
                    return Err("the picture is a PNG: give a path that ends in .png".into());
                }
                self.alignments.poll();
                let Some(done) = self.alignments.picture(&key(&r)) else {
                    self.draw_alignment(&r)?;
                    return Ok(json!({ "state": "drawing" }));
                };
                let p = done.as_ref().map_err(Clone::clone)?;
                image::save_buffer(
                    path,
                    &p.rgb,
                    p.width as u32,
                    p.height as u32,
                    image::ExtendedColorType::Rgb8,
                )
                .map_err(|e| format!("{path}: {e}"))?;
                let places: Vec<Value> = p
                    .places
                    .iter()
                    .map(|q| {
                        json!({
                            "at": q.at,
                            "matched": q.check.is_some(),
                            "off": q.check.map(|c| c.error),
                            "finest": q.check.map(|c| c.resolution),
                        })
                    })
                    .collect();
                let reply = json!({
                    "state": "done",
                    "written": path,
                    "trust": r.trust(),
                    "places": places,
                    "unit": if p.in_um { "um" } else { "px" },
                    "close_up": p.close_up,
                    "places_checked": p.counts.checked(),
                    "places_matched": p.counts.matched(),
                    "within_5_um": p.in_um.then_some(p.counts.close),
                    "within_30_um": p.in_um.then_some(p.counts.near),
                    "further_off": p.in_um.then_some(p.counts.far),
                });
                let now = self.ctx.input(|i| i.time);
                self.alignments.written = Some((now, [r.fixed, r.moving]));
                Ok(reply)
            }
            "show" => {
                let r = self.case(id.ok_or("give a registration id")?)?;
                self.compare_op_inner("open", &json!({ "pane": 0, "slide": r.fixed }))?;
                self.compare_op_inner("layout", &json!({ "rows": 1, "cols": 2 }))?;
                self.compare_op_inner("open", &json!({ "pane": 1, "slide": r.moving }))?;
                self.compare_op_inner("link", &json!({ "mode": "registered" }))?;
                if args["at"].is_array() {
                    // As close as the picture shows it, or a little closer.
                    let mpp = self.pane_info(0).and_then(|i| i.microns_per_pixel);
                    let zoom = mpp.map_or(0.5, |u| (u / 0.5).min(1.0));
                    let view = json!({ "pane": 0, "center_px": args["at"], "zoom": zoom });
                    self.compare_op_inner("view", &view)?;
                }
                self.alignments.selected = Some(r.id);
                self.alignments.open = false;
                Ok(self.compare_json())
            }
            other => Err(format!("unknown registration operation {other}")),
        }
    }

    /// The Check alignments window.
    pub(super) fn alignments_window(&mut self, ctx: &egui::Context, pending: &mut Vec<Edit>) {
        self.alignments.poll();
        let now = ctx.input(|i| i.time);
        if self
            .alignments
            .written
            .as_ref()
            .is_some_and(|w| now > w.0 + 1.0)
        {
            self.alignments.written = None;
        }
        if !self.alignments.open {
            return;
        }
        if self.project.is_none() {
            self.alignments = Alignments::default();
            return;
        }
        let all = self.compare.registrations.clone();
        let cases = worklist(&all);
        let selected = &self.alignments.selected;
        let mut at = cases
            .iter()
            .position(|c| Some(&c.record.id) == selected.as_ref())
            .unwrap_or(0);
        let by_key = !cases.is_empty() && ctx.memory(|m| m.focused().is_none());
        if by_key {
            let press = |k| ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, k));
            if press(egui::Key::ArrowDown) {
                at = (at + 1).min(cases.len() - 1);
            }
            if press(egui::Key::ArrowUp) {
                at = at.saturating_sub(1);
            }
        }
        let before = at;
        let mut open = !crate::dialog::escape(ctx);
        let room = crate::dialog::room(ctx).size() - egui::vec2(60.0, 130.0);
        crate::dialog::window("Check registrations", ctx)
            .open(&mut open)
            .resizable(false)
            .show(ctx, |ui| {
                if cases.is_empty() {
                    ui.label("No slides in this project have been registered yet.");
                    ui.weak(
                        "Open two slides side by side and press Register in the Compare panel.",
                    );
                    return;
                }
                let shape = picture::HEIGHT as f32 / picture::WIDTH as f32;
                let width = (picture::WIDTH as f32)
                    .min(room.x - LIST)
                    .min(room.y / shape)
                    .max(200.0);
                let height = width * shape;
                ui.horizontal_top(|ui| {
                    ui.allocate_ui_with_layout(
                        egui::vec2(LIST, height + 60.0),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| self.alignment_list(ui, &cases, &mut at),
                    );
                    ui.vertical(|ui| {
                        self.alignment_case(ui, &cases[at], egui::vec2(width, height), pending);
                    });
                });
            });
        let (selected, ahead) = if cases.is_empty() {
            (None, Vec::new())
        } else {
            let next = &cases[at..(at + 1 + AHEAD).min(cases.len())];
            let next = next.iter().map(|c| c.record.clone()).collect();
            (Some(cases[at].record.id.clone()), next)
        };
        self.alignments.selected = selected;
        self.alignments.open = open;
        if before != at {
            ctx.request_repaint();
        }
        // One at a time, the one on show first.
        for r in ahead {
            if self.alignments.busy() {
                break;
            }
            if self.alignments.picture(&key(&r)).is_none()
                && let Err(e) = self.draw_alignment(&r)
            {
                self.alignments.pictures.push((key(&r), Err(e)));
            }
        }
    }

    /// The registrations between the main slide and those beside it: how far
    /// each can be trusted, whether the panes go by it, and the way to look
    /// at it.
    fn registered_beside(&self) -> Vec<&RegistrationRecord> {
        let Some(main) = self.pane_slide_id(0) else {
            return Vec::new();
        };
        let mut out: Vec<&RegistrationRecord> = Vec::new();
        for k in 1..self.compare.pane_count() {
            let Some(beside) = self.pane_slide_id(k) else {
                continue;
            };
            let links = |r: &&RegistrationRecord| {
                (r.fixed == main && r.moving == beside) || (r.fixed == beside && r.moving == main)
            };
            let of = self.compare.registrations.iter().filter(links);
            if let Some(r) = of.max_by(|a, b| preference(a).cmp(&preference(b)))
                && !out.iter().any(|o| o.id == r.id)
            {
                out.push(r);
            }
        }
        out
    }

    fn alignment_list(&self, ui: &mut egui::Ui, cases: &[Case], at: &mut usize) {
        let count = |s| cases.iter().filter(|c| c.record.status() == s).count();
        ui.horizontal(|ui| {
            for s in [
                RegistrationStatus::Failed,
                RegistrationStatus::NotVerified,
                RegistrationStatus::Verified,
            ] {
                let (colour, name) = status_look(s);
                ui.colored_label(colour, format!("{} {}", count(s), name.to_lowercase()));
            }
        });
        ui.add_space(4.0);
        egui::ScrollArea::vertical()
            .id_salt("alignment-list")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_max_width(LIST - 16.0);
                for (i, c) in cases.iter().enumerate() {
                    let r = c.record;
                    let (colour, status) = status_look(r.status());
                    let mut text = egui::text::LayoutJob::default();
                    let font = egui::FontId::proportional;
                    let mut add = |t: &str, size, colour| {
                        text.append(t, 0.0, egui::TextFormat::simple(font(size), colour));
                    };
                    let names = format!(
                        "{} → {}\n",
                        self.slide_name(&r.moving),
                        self.slide_name(&r.fixed)
                    );
                    add(&names, 13.0, tokens::TEXT);
                    add(status, 11.5, colour);
                    if matches!(r.verified_error_um(), Some((_, None))) {
                        add(", some tissue unmatched", 11.5, tokens::WARNING);
                    }
                    if c.others > 0 {
                        let s = if c.others == 1 { "" } else { "s" };
                        let more = format!("  ·  {} other registration{s}", c.others);
                        add(&more, 11.5, tokens::TEXT_WEAK);
                    }
                    text.wrap.max_width = LIST - 30.0;
                    let row = ui.selectable_label(i == *at, text);
                    if row.clicked() {
                        *at = i;
                    }
                }
            });
    }

    /// The picture of one pair, and what to do with it.
    fn alignment_case(
        &mut self,
        ui: &mut egui::Ui,
        case: &Case,
        size: egui::Vec2,
        pending: &mut Vec<Edit>,
    ) {
        let r = case.record;
        let k = key(r);
        let (colour, _) = status_look(r.status());
        ui.horizontal(|ui| {
            ui.colored_label(colour, r.trust());
            let side = ui.button("Open side by side");
            if side.on_hover_text("Both slides, moving together").clicked() {
                pending.push(("registration.show", json!({ "registration": r.id })));
            }
        });
        let a = &mut self.alignments;
        if a.texture.as_ref().is_some_and(|(of, _)| *of != k) {
            a.texture = None;
        }
        let done = a.pictures.iter().find(|(of, _)| *of == k).map(|(_, p)| p);
        let p = match done {
            Some(Ok(p)) => p,
            other => {
                let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
                let mut inner = ui.new_child(egui::UiBuilder::new().max_rect(rect));
                inner.centered_and_justified(|ui| match other {
                    Some(Err(e)) => {
                        ui.label(format!("Could not draw this pair: {e}"));
                    }
                    _ => {
                        ui.horizontal_centered(|ui| {
                            ui.spinner();
                            ui.label("Drawing this pair…");
                        });
                    }
                });
                return;
            }
        };
        let (_, texture) = a.texture.get_or_insert_with(|| {
            let img = egui::ColorImage::from_rgb([p.width, p.height], &p.rgb);
            let opts = egui::TextureOptions::LINEAR;
            (k, ui.ctx().load_texture("alignment-picture", img, opts))
        });
        let image = egui::Image::new((texture.id(), size)).sense(egui::Sense::click());
        let shown = ui.add(image);
        let scale = p.width as f32 / size.x;
        let place = shown.hover_pos().and_then(|q| {
            let column = ((q.x - shown.rect.min.x) * scale) as usize / (CELL + picture::GAP);
            p.places.get(column.checked_sub(2)?)
        });
        let clicked = shown.clicked();
        if let Some(q) = place {
            shown.on_hover_text("Click to open both slides here");
            if clicked {
                let go = json!({ "registration": r.id, "at": q.at });
                pending.push(("registration.show", go));
            }
        }
        let unit = if p.in_um { "µm" } else { "px" };
        let mut words = format!(
            "White nuclei agree; magenta and green side by side are apart. Close-ups are {:.0} \
             {unit} wide{}. {}",
            p.close_up,
            if p.counts.matched() > 0 {
                " and start with the worst match"
            } else {
                ""
            },
            counts_words(p.counts, p.in_um)
        );
        if r.transform.is_non_rigid() {
            words +=
                " A deformed image matches these places too easily, so judge it by the nuclei.";
        }
        ui.add(egui::Label::new(egui::RichText::new(words).weak()).wrap());
    }
}

impl ViewerApp {
    /// In the Compare card: what came of registering the slides on screen
    /// (#982). A message goes by, and the panes only show that they move
    /// together.
    pub(super) fn registered_as(&mut self, ui: &mut egui::Ui) {
        let st = &self.state;
        let beside = st.registered_beside();
        let mut look = None;
        for r in &beside {
            ui.add_space(2.0);
            if beside.len() > 1 {
                let pair = format!("{} → {}", st.slide_name(&r.moving), st.slide_name(&r.fixed));
                ui.add(egui::Label::new(egui::RichText::new(pair).weak().small()).truncate());
            }
            let (colour, _) = status_look(r.status());
            let trust = r.trust();
            let words = match r.status() {
                RegistrationStatus::Verified => format!("Verified: {trust}"),
                _ => trust[..1].to_uppercase() + &trust[1..],
            };
            ui.add(egui::Label::new(egui::RichText::new(words).color(colour)).wrap());
            if r.status() != RegistrationStatus::Verified {
                let mut next = "Check how well it fits before you rely on it.".to_owned();
                if st.compare.link == compare::LinkMode::Off {
                    next += " The slides don't move together until you choose Registered above.";
                }
                ui.add(egui::Label::new(egui::RichText::new(next).weak()).wrap());
            }
            let button = ui.button("Check registrations…");
            if button
                .on_hover_text("A picture of how well the two slides fit, and every other pair")
                .clicked()
            {
                look = Some(r.id.clone());
            }
        }
        if let Some(id) = look {
            self.state.alignments.choose(id);
            self.pending.push(("registration.review", json!({})));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(id: &str, pair: [&str; 2], details: Value, error: Option<f64>) -> RegistrationRecord {
        let p90 = error.filter(|e| *e != 1.5);
        serde_json::from_value(json!({
            "id": id, "fixed": pair[0], "moving": pair[1],
            "transform": {"kind": "identity"}, "method": "similarity",
            "error_um": error, "error_p90_um": p90, "details": details, "updated_at": id,
        }))
        .unwrap()
    }

    /// #983: "21 of 40 places matched (blue dots…)" with no blue dot.
    #[test]
    fn places_far_apart_are_not_called_close() {
        let n = picture::Counts {
            close: 0,
            near: 1,
            far: 20,
            unmatched: 19,
        };
        assert_eq!(
            counts_words(n, true),
            "Of 40 places checked, 0 are within 5 µm (blue dots), 1 within 30 µm (yellow), 20 \
             further off (red), and 19 found no match (rings)."
        );
        let px = counts_words(n, false);
        assert!(
            px.contains("21 found a match") && !px.contains(" 5 µm"),
            "{px}"
        );
    }

    /// Failed, unverified, then verified; one line to a pair, showing the
    /// alignment that is used.
    #[test]
    fn the_list_starts_with_what_needs_looking_at() {
        let ok = json!({"status": "verified"});
        let unsure =
            |n| json!({"status": "not_verified", "places_matched": n, "places_checked": 40});
        let bad = json!({"status": "failed"});
        let all = [
            record("1", ["a", "b"], ok.clone(), Some(1.0)),
            record("2", ["c", "d"], ok.clone(), Some(9.0)),
            record("3", ["e", "f"], unsure(15), None),
            record("4", ["g", "h"], bad.clone(), None),
            record("5", ["i", "j"], unsure(2), None),
            // A later run that failed does not replace a good one, whichever
            // way round it was made.
            record("6", ["b", "a"], bad, None),
            // Half the tissue matched, the rest nowhere.
            record("7", ["k", "l"], json!({"status": "verified"}), Some(1.5)),
        ];
        let list = worklist(&all);
        let ids: Vec<&str> = list.iter().map(|c| c.record.id.as_str()).collect();
        assert_eq!(ids, ["4", "5", "3", "7", "2", "1"]);
        assert_eq!(list[5].others, 1);
    }
}
