//! The viewer's layout: the slide fills the window and everything else
//! floats over it. Task tabs at the top decide what the one card on the
//! left holds; the selected annotation, the decision sheet and agents'
//! notes float on the right; the overview map and zoom sit bottom right.
//!
//! The cards are drawn in the canvas's own layer, after the slide, so the
//! dialogs and menus stay above them. Each puts down a surface that takes
//! clicks, drags and hovers before its contents, or the slide would pan
//! under them. What they cover ([`State::cover`]) is known before the slide
//! is drawn, so it fits and centres in the part left over.

use egui::{Align, Align2, Layout, RichText, UiBuilder};
use serde_json::json;

use super::*;
use crate::icons as ic;
use crate::nav::Mode;
use crate::theme::tokens;

/// Space between a card and the window's edge, or another card.
const GAP: f32 = 12.0;
/// The task card, on the left.
const CARD: f32 = 304.0;
/// The decision sheet and the notes, on the right.
const SIDE: f32 = 340.0;
/// The selected annotation, on the right.
const DETAILS: f32 = 272.0;
/// The task tabs' height, and the zoom bar's.
const BAR: f32 = 42.0;
/// Left free under a card for the scale bar.
const FOOT: f32 = 58.0;
/// Too narrow for a card and a slide side by side.
const NARROW: f32 = 660.0;

/// Left between the cards on either side when both are there.
const STRIP: f32 = 120.0;

/// Which cards give way where there is no room for all of them, such as in a
/// small window or beside the Help panel. What the person has to decide on
/// stays; the task card folds to its button, which puts it in front until it
/// is folded again.
#[derive(Default)]
pub(super) struct Squeeze {
    /// The task card and what is on the right don't fit side by side.
    tight: bool,
    /// The person asked for the task card.
    card_first: bool,
    /// The notes lie where the decision sheet would be.
    notes_only: bool,
    /// What was on the right, and the slide: when it changes, it is in front
    /// again.
    right: (bool, bool, Option<String>),
}

impl Squeeze {
    /// The person asked for the task card, or for what is on the right.
    pub(super) fn ask(&mut self, card: bool) {
        self.card_first = card;
    }
}

/// Where the task tabs go: between `left` and `right`, `half` to either
/// side of `mid`.
struct TabsPlace {
    left: f32,
    right: f32,
    mid: f32,
    half: f32,
    compact: bool,
}

impl TabsPlace {
    /// Where the drawing tools go, `need` wide: centred under the tabs when
    /// they fit there, else anywhere beside the card.
    fn tools(&self, need: f32) -> egui::Rangef {
        let right = self.right.max(self.left + 200.0);
        let half = (self.mid - self.left).min(right - self.mid);
        if need / 2.0 <= half {
            egui::Rangef::new(self.mid - half, self.mid + half)
        } else {
            egui::Rangef::new(self.left, right)
        }
    }
}

/// The room the zoom bar takes under an overview in its corner.
pub(super) const ZOOM_ROOM: f32 = BAR + 8.0;

/// A surface floating over the slide, `width` wide (as wide as its
/// contents when `None`), at `anchor` of `within`. Its size comes from the
/// frame before, so it is not drawn on its first. Returns where it is.
fn float(
    ui: &mut egui::Ui,
    name: &'static str,
    within: ERect,
    anchor: Align2,
    width: Option<f32>,
    pad: i8,
    add: impl FnOnce(&mut egui::Ui),
) -> ERect {
    let id = egui::Id::unique(("float", name));
    let last: Option<EVec2> = ui.data(|d| d.get_temp(id));
    let size = last.unwrap_or(EVec2::new(width.unwrap_or(120.0), 40.0));
    let rect = anchor.align_size_within_rect(size, within);
    ui.interact(rect, id.with("surface"), Sense::click_and_drag());
    let room = ERect::from_min_max(
        rect.min,
        Pos2::new(
            width.map_or(within.max.x.max(rect.max.x), |w| rect.min.x + w),
            if anchor.y() == Align::Min {
                within.max.y
            } else {
                rect.max.y.max(within.max.y)
            },
        ),
    );
    let mut b = UiBuilder::new()
        .id_salt(id)
        .max_rect(room)
        .layout(Layout::top_down(Align::Min));
    if last.is_none() {
        b = b.invisible();
    }
    let mut child = ui.new_child(b);
    let out = egui::Frame::new()
        .fill(tokens::BG_APP.gamma_multiply(0.965))
        .stroke(egui::Stroke::new(1.0, Color32::from_white_alpha(18)))
        .corner_radius(tokens::RADIUS_CARD)
        .inner_margin(pad)
        .shadow(egui::epaint::Shadow {
            offset: [0, 3],
            blur: 14,
            spread: 0,
            color: Color32::from_black_alpha(110),
        })
        .show(&mut child, |ui| {
            if let Some(w) = width {
                ui.set_width(w - 2.0 * f32::from(pad));
            }
            add(ui);
        });
    let mut now = out.response.rect.size();
    if let Some(w) = width {
        now.x = w;
    }
    if last.is_none_or(|l| (l - now).abs().max_elem() > 0.5) {
        ui.data_mut(|d| d.insert_temp(id, now));
        // Once more at the new size.
        ui.ctx().request_repaint();
    }
    ERect::from_min_size(rect.min, now)
}

/// A section of a card: its title folds and unfolds it. True on a click.
fn section(ui: &mut egui::Ui, title: &str, count: &str, open: bool) -> bool {
    let code = if open {
        ic::CARET_DOWN
    } else {
        ic::CARET_RIGHT
    };
    let mut clicked = false;
    ui.horizontal(|ui| {
        let r = ui.add(
            egui::Button::new(ic::with_label(ui, code, title))
                .frame_when_inactive(false)
                .min_size(EVec2::new(0.0, 28.0)),
        );
        r.widget_info(|| {
            egui::WidgetInfo::selected(egui::accesskit::Role::Button, true, open, title)
        });
        clicked = r.clicked();
        ui.weak(count);
    });
    clicked
}

fn thousands(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

impl State {
    /// The decision sheet or a review queue has something to show.
    fn reviewing(&self) -> bool {
        self.review.is_some() || self.sheet_wanted()
    }

    /// The same, and it has the room.
    fn sheet_shown(&self) -> bool {
        let q = &self.squeeze;
        self.reviewing() && !q.notes_only && !(q.tight && q.card_first)
    }

    fn card_wanted(&self) -> bool {
        !self.hidden.contains(&Layer::AnnotationPanel)
    }

    /// The task card shows: it is wanted, and has the room.
    fn card_open(&self) -> bool {
        self.card_wanted() && (!self.squeeze.tight || self.squeeze.card_first)
    }

    fn notes_shown(&self) -> bool {
        self.notes_open() && !(self.squeeze.tight && self.squeeze.card_first)
    }

    /// Where in `clear` the overview map may go: not under a card that lies
    /// over the slide, and nowhere if that leaves it no room.
    pub(super) fn map_room(&self, clear: ERect) -> Option<ERect> {
        let mut room = clear;
        if room.width() < NARROW && self.cover[2] == 0.0 {
            let cards = [self.sheet_shown(), self.notes_shown()];
            let cards = cards.into_iter().filter(|c| *c).count();
            room.max.x -= cards as f32 * (SIDE + GAP);
        }
        (room.width() == clear.width() || room.width() > 160.0).then_some(room)
    }

    /// Work out which cards fit in `width`.
    fn squeeze(&mut self, width: f32) {
        let (sheet, notes) = (self.reviewing(), self.notes_open());
        let slide = self.slide.as_ref().and_then(|s| s.uri.clone());
        let notes_only = sheet && notes && width < 2.0 * SIDE + 3.0 * GAP;
        let right = match (sheet, notes) {
            (false, false) => 0.0,
            (true, true) if !notes_only => 2.0 * (SIDE + GAP),
            _ => SIDE + GAP,
        };
        let tight = right > 0.0 && self.card_wanted() && width < CARD + 2.0 * GAP + STRIP + right;
        let q = &mut self.squeeze;
        let now = (sheet, notes, slide);
        if !tight || (q.tight && q.right != now) {
            q.card_first = false;
        }
        (q.tight, q.notes_only, q.right) = (tight, notes_only, now);
    }

    /// The Compare card is open, with the project's slides to put in a pane.
    pub(super) fn slides_listed(&self) -> bool {
        self.card_open() && self.current_mode() == Mode::Compare
    }

    fn notes_open(&self) -> bool {
        !self.hidden.contains(&Layer::NotesPanel)
    }

    /// The selected annotation gets a card of its own, unless something
    /// else is on the right or there are panes to see.
    fn details_float(&self) -> bool {
        !self.reviewing()
            && !self.notes_open()
            && self.compare.pane_count() == 1
            && self
                .slide
                .as_ref()
                .is_some_and(|s| s.annotations.primary().is_some())
    }

    /// Work out what the cards will cover, before the slide is drawn.
    pub(super) fn plan_cover(&mut self, headless: bool, width: f32) {
        let step = |on: bool, w: f32| if on { f64::from(w + GAP) } else { 0.0 };
        // On a narrow window the cards lie over the slide: there is no
        // part beside them worth fitting it into.
        let wide = width >= NARROW;
        if !self.laid_out {
            self.laid_out = true;
            if !wide {
                self.hidden.insert(Layer::AnnotationPanel);
            }
        }
        self.squeeze(width);
        self.cover = [
            step(self.card_open() && wide, CARD),
            if headless { 0.0 } else { f64::from(BAR + GAP) },
            step(self.sheet_shown() && wide, SIDE) + step(self.notes_shown() && wide, SIDE),
            #[cfg(not(target_arch = "wasm32"))]
            self.guides.reserved(),
            #[cfg(target_arch = "wasm32")]
            0.0,
        ];
        self.cover_details = step(self.details_float() && wide, DETAILS);
    }
}

impl ViewerApp {
    /// Everything that floats over the slide, in `full`, the canvas.
    pub(super) fn cards(&mut self, ui: &mut egui::Ui, full: ERect) {
        let headless = self.options.headless;
        if let Some(s) = &self.state.slide {
            annotate::class_keys(ui.ctx(), &mut self.state.draw, s.annotations.classes());
        }
        let inner = full.shrink(GAP);
        let clear = to_erect(self.state.clear_of(to_rect(full)));
        self.state.side_width = full.right() - clear.right();
        // Under the tabs, and the drawing tools, where they reach a card.
        let narrow = full.width() < NARROW;
        let t = self.tabs_place(full, clear);
        let size = |name| ui.data(|d| d.get_temp::<EVec2>(egui::Id::unique(("float", name))));
        let half = size("tabs").map_or(t.half, |s| s.x / 2.0);
        let tools = self.tools_shown();
        let (mut from, mut to) = (t.mid - half, t.mid + half);
        if tools {
            let need = size("tools").map_or(0.0, |s| s.x);
            let mid = t.tools(need).center();
            from = from.min(mid - need / 2.0);
            to = to.max(mid + need / 2.0);
        }
        let under = match (headless, tools) {
            (true, _) => 0.0,
            (_, true) => 2.0 * (BAR + GAP),
            _ => BAR + GAP,
        };
        if self.state.card_open() {
            let mut at = inner;
            // In a narrow window it makes room itself.
            if !narrow && from < at.left() + CARD {
                at.min.y += under;
            }
            self.task_card(ui, at);
        } else if !headless {
            self.folded_card(ui, inner);
        }
        let mut right = inner;
        let cards = [self.state.sheet_shown(), self.state.notes_shown()];
        let cards = cards.into_iter().filter(|c| *c).count();
        if cards > 0 && to > right.right() - cards as f32 * (SIDE + GAP) + GAP {
            right.min.y += under;
        }
        if cards > 0 && narrow && !headless {
            // The zoom buttons are under it.
            right.max.y -= FOOT;
        }
        if self.state.sheet_shown() {
            float(
                ui,
                "review",
                right,
                Align2::RIGHT_TOP,
                Some(SIDE.min(right.width())),
                12,
                |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt("review-card")
                        .show(ui, |ui| self.review_section(ui));
                },
            );
            right.max.x -= SIDE + GAP;
        }
        // The faces go left of what is on the right.
        #[cfg(not(target_arch = "wasm32"))]
        let mut edge = right.right();
        #[cfg(not(target_arch = "wasm32"))]
        if self.state.notes_shown() {
            edge -= SIDE + GAP;
        } else if self.state.details_float() {
            edge -= DETAILS + GAP;
        }
        if self.state.notes_shown() {
            self.notes_card(ui, right);
        } else if self.state.details_float() {
            // Under the tabs, and the drawing tools, where they reach it.
            let t = self.tabs_place(full, clear);
            let edge = right.right() - DETAILS - GAP;
            if t.mid + t.half > edge {
                right.min.y += BAR + GAP;
            }
            let tools = ui
                .data(|d| d.get_temp::<EVec2>(egui::Id::unique(("float", "tools"))))
                .map_or(0.0, |s| s.x);
            if self.tools_shown() && t.mid + tools / 2.0 > edge {
                right.min.y = full.top() + 2.0 * (BAR + GAP);
            }
            self.details_card(ui, right);
        }
        if headless {
            return;
        }
        self.tabs(ui, full, clear);
        #[cfg(not(target_arch = "wasm32"))]
        self.here_card(ui, full, clear, edge);
        self.zoom_bar(ui, clear.shrink(GAP));
        self.slide_strip(ui, clear.shrink(GAP));
        #[cfg(not(target_arch = "wasm32"))]
        self.section_bar(ui, clear.shrink(GAP));
        self.status(ui, clear.shrink(GAP));
    }

    /// Who else is on the slide, at the top right, and whom the person
    /// follows, under the tabs.
    #[cfg(not(target_arch = "wasm32"))]
    fn here_card(&mut self, ui: &mut egui::Ui, full: ERect, clear: ERect, edge: f32) {
        use crate::here::{Asked, faces};
        let tabs = self.tabs_place(full, clear);
        let tools = self.tools_shown();
        let st = &mut self.state;
        let Some(h) = &mut st.here else { return };
        let agents: Vec<String> = st.slide.as_ref().map_or_else(Vec::new, |s| {
            let live = |s: &&patina_core::notes::Session| {
                s.status == patina_core::notes::SessionStatus::Live && s.source != "person"
            };
            let all = s.notes.set.sessions.iter().filter(live);
            all.map(|s| s.agent.clone()).collect()
        });
        let mut asked = None;
        if !h.people().is_empty() {
            let width = ui
                .data(|d| d.get_temp::<EVec2>(egui::Id::unique(("float", "here"))))
                .map_or(60.0, |s| s.x);
            let mut top = full.top() + GAP;
            // Under the tabs, and the drawing tools, where they reach it.
            if tabs.mid + tabs.half > edge - width - GAP {
                top += (BAR + GAP) * if tools { 2.0 } else { 1.0 };
            }
            let at =
                ERect::from_min_max(Pos2::new(full.left(), top), Pos2::new(edge, full.bottom()));
            let shown = st.prefs.show_my_pointer();
            float(ui, "here", at, Align2::RIGHT_TOP, None, 4, |ui| {
                asked = faces(ui, h, &agents, shown);
            });
        }
        if let Some(whom) = h.followed() {
            let text = format!("Following {}", whom.name());
            let top = full.top() + GAP + (BAR + GAP) * if tools { 2.0 } else { 1.0 };
            let at = ERect::from_min_max(
                Pos2::new(tabs.mid - 200.0, top),
                Pos2::new(tabs.mid + 200.0, full.bottom()),
            );
            float(ui, "following", at, Align2::CENTER_TOP, None, 6, |ui| {
                ui.horizontal(|ui| {
                    ui.label(text);
                    if ui.button("Stop").clicked() {
                        asked = Some(Asked::Stop);
                    }
                });
            });
        }
        match asked {
            Some(Asked::Follow(w)) => h.follow(w),
            Some(Asked::Stop) => h.stop_following(),
            Some(Asked::Shown(on)) => st.prefs.set_show_my_pointer(on),
            None => {}
        }
    }

    /// Where the task tabs go: the middle of the window when the cards
    /// leave room there, else the middle of what they leave. The place does
    /// not change as the card on the left folds.
    fn tabs_place(&self, full: ERect, clear: ERect) -> TabsPlace {
        const WORDS: f32 = 440.0;
        // A card that gave way is its small button.
        let gave_way = self.state.squeeze.tight && !self.state.card_open();
        let left = if full.width() >= NARROW && !gave_way {
            full.left() + CARD + 2.0 * GAP
        } else {
            // Beside the folded card's button.
            full.left() + 2.0 * GAP + BAR
        };
        let right = clear.right() - GAP;
        let compact = right - left < WORDS;
        let half = if compact { 130.0 } else { WORDS / 2.0 };
        let (lo, hi) = (left + half, right - half);
        let mid = if lo <= hi {
            full.center().x.clamp(lo, hi)
        } else {
            (left + right) / 2.0
        };
        TabsPlace {
            left,
            right,
            mid,
            half,
            compact,
        }
    }

    fn tools_shown(&self) -> bool {
        self.state.current_mode() == Mode::Annotate
            || self.state.tool != Tool::Move
            || self.state.selection_mode
    }

    fn tabs(&mut self, ui: &mut egui::Ui, full: ERect, clear: ERect) {
        let t = self.tabs_place(full, clear);
        let (mid, compact) = (t.mid, t.compact);
        let at = ERect::from_min_max(
            Pos2::new(mid - 600.0, full.top() + GAP),
            Pos2::new(mid + 600.0, full.bottom()),
        );
        let st = &self.state;
        let now = st.current_mode();
        let pending = &mut self.pending;
        let tabs = float(ui, "tabs", at, Align2::CENTER_TOP, None, 5, |ui| {
            crate::nav::task_tabs(ui, now, compact, |m| st.mode_blocked(m), pending);
        });
        // The drawing tools, in Annotate and whenever one is in hand.
        if self.tools_shown() {
            let down = egui::Rangef::new(tabs.bottom() + 6.0, full.bottom());
            self.tool_bar(ui, &t, down);
        }
    }

    fn tool_bar(&mut self, ui: &mut egui::Ui, t: &TabsPlace, down: egui::Rangef) {
        let st = &mut self.state;
        // The Annotate card lists the classes itself.
        let picker = !(st.card_open() && st.current_mode() == Mode::Annotate);
        let Some(s) = &st.slide else { return };
        let classes = s.annotations.classes().to_vec();
        let (undo, redo) = (st.label_of_undo(), st.label_of_redo());
        let pending = &mut self.pending;
        let need = ui
            .data(|d| d.get_temp::<EVec2>(egui::Id::unique(("float", "tools"))))
            .map_or(600.0, |s| s.x);
        let at = ERect::from_x_y_ranges(t.tools(need), down);
        let room = t.tools(f32::INFINITY).span();
        float(ui, "tools", at, Align2::CENTER_TOP, None, 5, |ui| {
            ui.set_max_width(room - 10.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 3.0;
                for (label, code, name, id) in [
                    (&undo, ic::UNDO, "Undo last change", "edit.undo"),
                    (&redo, ic::REDO, "Redo last change", "edit.redo"),
                ] {
                    ui.add_enabled_ui(label.is_some(), |ui| {
                        let tip = match label {
                            Some(l) => format!("{}: {l}", name.split(' ').next().unwrap_or(name)),
                            None => name.to_owned(),
                        };
                        if ic::button(ui, code, name, &tip).clicked() {
                            pending.push((id, json!({})));
                        }
                    });
                }
                ui.separator();
                pending.extend(annotate::toolbar(
                    ui,
                    st.tool,
                    st.selection_mode,
                    &mut st.draw,
                    true,
                    &classes,
                    picker,
                ));
            });
        });
    }

    /// The folded card's button: what the card holds, with counts, so
    /// people know there is something behind it.
    fn folded_card(&mut self, ui: &mut egui::Ui, at: ERect) {
        let mode = self.state.current_mode();
        // Only the icon where there is little room.
        let narrow = at.width() + 2.0 * GAP < NARROW || self.state.squeeze.tight;
        let Some(s) = &self.state.slide else { return };
        let mut parts = Vec::new();
        match s.annotations.len() {
            0 => {}
            1 => parts.push("1 annotation".to_owned()),
            n => parts.push(format!("{} annotations", thousands(n))),
        }
        if !s.detections.is_empty() {
            parts.push(format!("{} cells", thousands(s.detections.len())));
        }
        let mut open = false;
        float(ui, "unfold", at, Align2::LEFT_TOP, None, 5, |ui| {
            ui.horizontal(|ui| {
                let r = ui
                    .add(
                        egui::Button::new(if narrow {
                            ic::icon(ic::STACK).size(17.0).into()
                        } else {
                            ic::with_label(ui, ic::STACK, mode.title())
                        })
                        .frame_when_inactive(false)
                        .min_size(EVec2::new(0.0, 32.0)),
                    )
                    .on_hover_text("Show the card");
                r.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::accesskit::Role::Button, true, "Show the card")
                });
                open = r.clicked();
                if !parts.is_empty() && !narrow {
                    ui.weak(parts.join(", "));
                    ui.add_space(4.0);
                }
            });
        });
        if open {
            self.state.set_layer_visible(Layer::AnnotationPanel, true);
            self.state.squeeze.ask(true);
        }
    }

    /// The card on the left: what the chosen task needs.
    fn task_card(&mut self, ui: &mut egui::Ui, at: ERect) {
        let mode = self.state.current_mode();
        let narrow = at.width() + 2.0 * GAP < NARROW;
        let mut at = at;
        if narrow {
            // Under the tabs, which have the whole width.
            at.min.y += BAR + GAP;
            if self.tools_shown() {
                at.min.y += BAR;
            }
        }
        let headless = self.options.headless;
        let width = CARD.min(at.width());
        float(ui, "task", at, Align2::LEFT_TOP, Some(width), 0, |ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            let mut fold = false;
            egui::Frame::new()
                .inner_margin(egui::Margin {
                    left: 14,
                    right: 8,
                    top: 8,
                    bottom: 2,
                })
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(mode.title()).strong().size(15.0));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            fold = ic::button(ui, ic::CARET_DOUBLE_LEFT, "Fold the card", "Fold")
                                .clicked();
                        });
                    });
                });
            if fold && self.state.squeeze.tight {
                // Back to what it took the place of. With room for both it
                // shows again.
                self.state.squeeze.ask(false);
            } else if fold {
                self.state.set_layer_visible(Layer::AnnotationPanel, false);
            }
            let foot = if headless { 0.0 } else { FOOT };
            egui::ScrollArea::vertical()
                .id_salt(("task-card", mode.id()))
                .max_height((at.height() - 44.0 - foot).max(120.0))
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    egui::Frame::new()
                        .inner_margin(egui::Margin {
                            left: 12,
                            right: 12,
                            top: 0,
                            bottom: 12,
                        })
                        .show(ui, |ui| match mode {
                            Mode::Slide | Mode::Figure | Mode::Review => self.look(ui),
                            Mode::Annotate => self.annotate_body(ui),
                            Mode::Explore => self.cells_body(ui),
                            Mode::Compare => self.compare_body(ui),
                        });
                });
        });
    }

    fn look(&mut self, ui: &mut egui::Ui) {
        self.layer_cards(ui, annotate::Show::All);
        self.selected_inline(ui);
        self.display_section(ui);
        let open = self.state.layer_visible(Layer::SlidePanel);
        if section(ui, "Slide details", "", open) {
            self.state.set_layer_visible(Layer::SlidePanel, !open);
        }
        if open {
            self.slide_section(ui);
        }
    }

    /// Channels, or brightness and colour for a stained slide: a section
    /// for each slide on the canvas.
    fn display_section(&mut self, ui: &mut egui::Ui) {
        let shown = self.state.shown_slides();
        let several = shown.len() > 1;
        for (w, place) in shown {
            let st = &mut self.state;
            let name = st.name_on_canvas(w).unwrap_or_default();
            let Some(s) = st.on_canvas(w) else { continue };
            let (mut title, count) = if s.info().channels.is_rgb() {
                ("Brightness and colour".to_owned(), String::new())
            } else {
                let on = s.displays.iter().filter(|d| d.visible).count();
                (
                    "Channels".to_owned(),
                    format!("{on} of {} on", s.displays.len()),
                )
            };
            if several {
                title = format!("{place}: {}", title.to_lowercase());
            }
            let open = match w {
                compare::OnCanvas::Pane(0) => st.layer_visible(Layer::AdjustPanel),
                _ => st.compare.unfolded(w).is_some_and(|o| *o),
            };
            ui.add_space(4.0);
            if section(ui, &title, &count, open) {
                match st.compare.unfolded(w) {
                    Some(o) => *o = !open,
                    None => st.set_layer_visible(Layer::AdjustPanel, !open),
                }
            }
            if several {
                ui.horizontal(|ui| {
                    // Under the title, past the fold mark.
                    ui.add_space(20.0);
                    ui.add(egui::Label::new(RichText::new(name).weak().small()).truncate());
                });
            }
            if open {
                // The controls below, and the commands they run, act on
                // this slide.
                self.state.compare.target = Some(w);
                if several {
                    ui.push_id(("display", &place), |ui| self.adjust_section(ui));
                } else {
                    self.adjust_section(ui);
                }
                self.state.compare.target = None;
            }
        }
    }

    fn annotate_body(&mut self, ui: &mut egui::Ui) {
        let st = &mut self.state;
        if let Some(p) = &st.project {
            crate::together::reading_row(ui, p, &mut self.pending);
        }
        let Some(s) = &st.slide else { return };
        let shown = [
            !st.hidden.contains(&Layer::Annotations),
            !st.hidden.contains(&Layer::AnnotationFill),
            !st.hidden.contains(&Layer::AnnotationNames),
        ];
        ui.weak("New shapes are labelled");
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = EVec2::splat(5.0);
            let picked = st.draw.picked_class.clone();
            let chip = |ui: &mut egui::Ui, name: &str, color: Option<[u8; 3]>, on: bool| {
                let r = ui.add(
                    egui::Button::selectable(on, format!("    {name}")).frame_when_inactive(true),
                );
                r.widget_info(|| {
                    let what = format!("Draw {name}");
                    egui::WidgetInfo::selected(egui::accesskit::Role::RadioButton, true, on, &what)
                });
                let at = Pos2::new(r.rect.left() + 11.0, r.rect.center().y);
                match color {
                    Some(c) => {
                        ui.painter()
                            .circle_filled(at, 4.5, Color32::from_rgb(c[0], c[1], c[2]))
                    }
                    None => ui.painter().circle_stroke(
                        at,
                        4.0,
                        egui::Stroke::new(1.5, tokens::TEXT_WEAK),
                    ),
                };
                r.clicked()
            };
            if chip(ui, "No class", None, picked.is_none()) {
                st.draw.picked_class = None;
            }
            for c in s.annotations.classes() {
                let on = picked.as_deref() == Some(c.name.as_str());
                if chip(ui, &c.name, Some(c.color), on) {
                    st.draw.picked_class = Some(c.name.clone());
                }
            }
        });
        ui.add_space(6.0);
        annotate::look_row(ui, &mut st.draw, shown, &mut self.pending);
        ui.add_space(2.0);
        self.layer_cards(ui, annotate::Show::Drawn);
        self.selected_inline(ui);
    }

    fn cells_body(&mut self, ui: &mut egui::Ui) {
        let (any, multiplex) = {
            let Some(s) = &self.state.slide else { return };
            (!s.detections.is_empty(), !s.info().channels.is_rgb())
        };
        if any {
            self.layer_cards(ui, annotate::Show::Cells);
            ui.horizontal(|ui| {
                let on = self.state.layer_visible(Layer::MeasurementPanel);
                if ui
                    .selectable_label(on, ic::with_label(ui, ic::TABLE, "Table"))
                    .on_hover_text("The cells and their measurements, under the slide")
                    .clicked()
                {
                    self.pending.push(("view.measurements", json!({})));
                }
                if ui
                    .button("Detect cells…")
                    .on_hover_text("Find cells in another region")
                    .clicked()
                {
                    self.pending.push(("analysis.detect-dialog", json!({})));
                }
            });
            self.kept_cell_sets(ui);
        } else {
            self.kept_cell_sets(ui);
            ui.weak(
                "No cells on this slide yet. Detect them in a region you have drawn, or bring them \
                 in from another tool.",
            );
            ui.horizontal(|ui| {
                if ui
                    .add(crate::theme::primary_button("Detect cells…"))
                    .clicked()
                {
                    self.pending.push(("analysis.detect-dialog", json!({})));
                }
                #[cfg(not(target_arch = "wasm32"))]
                if ui.button("Import…").clicked() {
                    self.state.request_analysis_dialog("import-geojson");
                }
            });
        }
        if multiplex {
            let open = self.state.layer_visible(Layer::GatingPanel);
            if section(ui, "Markers and gates", "", open) {
                self.state.set_layer_visible(Layer::GatingPanel, !open);
            }
            if open {
                self.gating_section(ui);
            }
        }
        let open = self.state.layer_visible(Layer::ExplorePanel);
        if section(ui, "Select and plot", "", open) {
            self.state.set_layer_visible(Layer::ExplorePanel, !open);
        }
        if open {
            self.explore_section(ui);
        }
    }

    fn compare_body(&mut self, ui: &mut egui::Ui) {
        let st = &self.state;
        let (rows, cols, link) = (st.compare.rows, st.compare.cols, st.compare.link);
        let lens = st.compare.lens.is_some();
        let pending = &mut self.pending;
        ui.horizontal(|ui| {
            for (name, r, c) in [("Side by side", 1, 2), ("Four panes", 2, 2)] {
                if ui.selectable_label((rows, cols) == (r, c), name).clicked() {
                    pending.push(("compare.layout", json!({ "rows": r, "cols": c })));
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            if !st.guides.running() {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    crate::guide::show_me(ui, "Registration", pending);
                });
            }
        });
        const LINKS: [(compare::LinkMode, &str, &str); 5] = [
            (compare::LinkMode::Off, "Not at all", "compare.link-off"),
            (
                compare::LinkMode::Screen,
                "By the same movement",
                "compare.link-screen",
            ),
            (
                compare::LinkMode::Physical,
                "At the same position",
                "compare.link-physical",
            ),
            (
                compare::LinkMode::Offset,
                "Keeping their offset",
                "compare.link-offset",
            ),
            (
                compare::LinkMode::Registered,
                "Registered",
                "compare.link-registered",
            ),
        ];
        ui.horizontal(|ui| {
            let l = ui.weak("Move together");
            egui::ComboBox::from_id_salt("compare-link")
                .selected_text(LINKS.iter().find(|x| x.0 == link).map_or("", |x| x.1))
                .show_ui(ui, |ui| {
                    for (m, name, id) in LINKS {
                        if ui.selectable_label(m == link, name).clicked() {
                            pending.push((id, json!({})));
                        }
                    }
                })
                .response
                .labelled_by(l.id);
        });
        #[cfg(not(target_arch = "wasm32"))]
        let running = self.state.compare.job.as_ref().map(compare::RegJob::doing);
        #[cfg(target_arch = "wasm32")]
        let running: Option<&str> = None;
        if let Some(c) = self.state.patients_caution() {
            ui.colored_label(tokens::WARNING, c);
        }
        ui.horizontal_wrapped(|ui| {
            for (name, id, tip) in [
                (
                    "Register",
                    "registration.run-similarity",
                    "Bring the second slide into the first one's position by their tissue: rotation, shift and scale",
                ),
                (
                    "Deformable registration",
                    "registration.run-non-rigid",
                    "Register, then warp the second slide's image to follow local distortion of the tissue",
                ),
                (
                    "Lens",
                    if lens {
                        "compare.lens-off"
                    } else {
                        "compare.lens-registered"
                    },
                    "Show the other slide in a circle under the pointer, over either pane",
                ),
            ] {
                let why = self
                    .registry
                    .get(id)
                    .and_then(|c| self.state.command_disabled_reason(c));
                let why = why.or_else(|| {
                    (running.is_some() && id.starts_with("registration."))
                        .then(|| "A registration is already running".into())
                });
                let on = lens && name == "Lens";
                let r = ui.add_enabled(
                    why.is_none(),
                    egui::Button::selectable(on, name).frame_when_inactive(true),
                );
                let r = match why {
                    Some(w) => r.on_disabled_hover_text(w),
                    None => r.on_hover_text(tip),
                };
                if r.clicked() {
                    self.pending.push((id, json!({})));
                }
            }
        });
        if let Some(doing) = running {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(doing);
            });
        }
        #[cfg(not(target_arch = "wasm32"))]
        self.registered_as(ui);
        ui.add_space(6.0);
        self.slides_list(ui);
        self.display_section(ui);
    }

    /// Selected annotation details at the foot of the card, when its own
    /// card has no room.
    fn selected_inline(&mut self, ui: &mut egui::Ui) {
        if self.state.details_float() {
            return;
        }
        let Some(s) = &self.state.slide else { return };
        if s.annotations.primary().is_none() {
            return;
        }
        ui.add_space(6.0);
        annotate::selected(
            ui,
            &s.annotations,
            (
                s.info().microns_per_pixel,
                Some(crate::objects::slide_size(s.info())),
            ),
            &mut self.pending,
        );
    }

    fn details_card(&mut self, ui: &mut egui::Ui, at: ERect) {
        let Some(s) = &self.state.slide else { return };
        let pending = &mut self.pending;
        let width = DETAILS.min(at.width());
        float(
            ui,
            "details",
            at,
            Align2::RIGHT_TOP,
            Some(width),
            12,
            |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("details-card")
                    .max_height((at.height() - 260.0).max(160.0))
                    .show(ui, |ui| {
                        let size = crate::objects::slide_size(s.info());
                        let scale = (s.info().microns_per_pixel, Some(size));
                        annotate::selected(ui, &s.annotations, scale, pending);
                    });
            },
        );
    }

    fn notes_card(&mut self, ui: &mut egui::Ui, at: ERect) {
        let st = &mut self.state;
        let (follow, asks) = (st.follow_agent, st.agents_ask);
        let may_write = match &st.project {
            Some(p) => p.access.allows(patina_core::Action::Annotate),
            None => true,
        };
        let Some(s) = &mut st.slide else { return };
        let mpp = s.info.microns_per_pixel;
        let pending = &mut self.pending;
        let mut close = false;
        float(
            ui,
            "notes",
            at,
            Align2::RIGHT_TOP,
            Some(SIDE.min(at.width())),
            12,
            |ui| {
                let row = ui.max_rect();
                let picked = s.annotations.selected_ids().len();
                let around = crate::notes::Around {
                    mpp,
                    follow,
                    asks,
                    project: st.project.as_ref(),
                    writing: may_write.then_some(picked),
                };
                crate::notes::panel(ui, &mut s.notes, &around, pending);
                let corner = ERect::from_min_size(
                    Pos2::new(row.right() - 28.0, row.top()),
                    EVec2::splat(28.0),
                );
                close = ui
                    .put(corner, |ui: &mut egui::Ui| {
                        ic::button(ui, ic::CLOSE, "Close notes", "Close")
                    })
                    .clicked();
            },
        );
        if close {
            st.set_layer_visible(Layer::NotesPanel, false);
        }
    }

    /// Zoom, fit and the overview map, bottom right. With more than one
    /// pane it reads and moves the active one.
    fn zoom_bar(&mut self, ui: &mut egui::Ui, at: ERect) {
        let st = &self.state;
        let k = st.active_pane();
        let Some(s) = st.on_canvas(compare::OnCanvas::Pane(k)) else {
            return;
        };
        let info = s.info();
        let Some(vp) = &s.viewport else { return };
        let zoom = vp.zoom * st.ppp;
        let level = vp.level(info, st.ppp);
        let mag = match info.microns_per_pixel.filter(|m| *m > 0.0) {
            Some(mpp) => format!("{}×", format_mag(10.0 * zoom / mpp)),
            None => format!("{:.0}%", zoom * 100.0),
        };
        // What a pathologist reads first is the magnification. The
        // renderer's numbers are there for bug reports, on hover.
        let mut tip = vec![
            format!(
                "Equivalent objective magnification (40× is 0.25 µm per pixel). Zoom {:.1}%",
                zoom * 100.0
            ),
            format!("{} × {} px", info.width(), info.height()),
            format!(
                "Pyramid level {level} of {} (downsample {:.1})",
                info.levels.len(),
                info.levels[level as usize].downsample
            ),
        ];
        let shown = st.shown_slides();
        if shown.len() > 1
            && let Some((_, place)) = shown.iter().find(|(w, _)| *w == compare::OnCanvas::Pane(k))
        {
            tip.insert(0, format!("{place}, the active slide"));
        }
        let mean = self.stats.mean_ms();
        if mean > 0.0 {
            tip.push(format!(
                "{mean:.1} ms per frame (time to build and draw, idle time not counted)"
            ));
        }
        let mut tiles = format!(
            "{} tiles on GPU",
            st.renderer.as_ref().map_or(0, TileRenderer::len)
        );
        if let Some(c) = s.source.cache_stats() {
            tiles += &format!(
                ", {} cached ({:.0} of {:.0} MB)",
                c.tiles,
                c.used_bytes as f64 / 1e6,
                c.budget_bytes as f64 / 1e6
            );
        }
        tip.push(tiles);
        let map = st.layer_visible(Layer::Overview);
        let pending = &mut self.pending;
        float(ui, "zoom", at, Align2::RIGHT_BOTTOM, None, 5, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 1.0;
                let mut b = |ui: &mut egui::Ui, code: &str, name: &str, tip: &str, id| {
                    if ic::button(ui, code, name, tip).clicked() {
                        pending.push((id, json!({})));
                    }
                };
                b(
                    ui,
                    ic::MINUS,
                    "Zoom out a step",
                    "Zoom out (-)",
                    "view.zoom-out",
                );
                ui.allocate_ui_with_layout(
                    EVec2::new(52.0, 26.0),
                    Layout::centered_and_justified(egui::Direction::LeftToRight),
                    |ui| ui.label(&mag).on_hover_text(tip.join("\n")),
                );
                b(
                    ui,
                    ic::PLUS,
                    "Zoom in a step",
                    "Zoom in (+)",
                    "view.zoom-in",
                );
                b(
                    ui,
                    ic::FIT,
                    "Fit the slide",
                    "Show the whole slide (0)",
                    "view.fit",
                );
                let tip = if map {
                    "Hide the overview map (Shift+O)"
                } else {
                    "Show the overview map (Shift+O)"
                };
                b(ui, ic::MAP, "Toggle the map", tip, "view.overview");
            });
        });
    }

    /// Which section of its stack the open slide is, and a slider to the
    /// others, along the bottom above the slides.
    #[cfg(not(target_arch = "wasm32"))]
    fn section_bar(&mut self, ui: &mut egui::Ui, at: ERect) {
        if self.state.compare.pane_count() > 1 {
            return;
        }
        let Some((stack, here)) = self.state.stack() else {
            return;
        };
        let mut room = at;
        room.max.y -= if self.state.strip { 92.0 } else { BAR + 6.0 };
        // Beside the overview map, where that leaves room.
        if let Some(map) = self.state.overview_screen {
            let left = map.min.x as f32 - GAP;
            if left - room.min.x > 380.0 && map.max.y as f32 > room.max.y - BAR {
                room.max.x = room.max.x.min(left);
            }
        }
        let track = (room.width() - 290.0).clamp(80.0, 320.0);
        let last = stack.len() - 1;
        let held = egui::Id::unique("section-held");
        let pending = &mut self.pending;
        float(ui, "sections", room, Align2::CENTER_BOTTOM, None, 5, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.add_enabled_ui(here > 0, |ui| {
                    if ic::button(ui, ic::CARET_LEFT, "Previous section", "Previous section ([)")
                        .clicked()
                    {
                        pending.push(("catalog.previous-section", json!({})));
                    }
                });
                // Where the handle is held, until it is let go: each
                // section is a file to fetch.
                let mut place = ui.data(|d| d.get_temp(held)).unwrap_or(here);
                ui.spacing_mut().slider_width = track;
                let r = ui.add(egui::Slider::new(&mut place, 0..=last).show_value(false));
                r.widget_info(|| {
                    egui::WidgetInfo::slider(true, f64::from(stack.number(place)), "Section")
                });
                if r.dragged() {
                    ui.data_mut(|d| d.insert_temp(held, place));
                } else {
                    ui.data_mut(|d| d.remove::<usize>(held));
                    if place != here {
                        pending.push(("catalog.section", json!({"number": stack.number(place)})));
                    }
                }
                ui.add_enabled_ui(here < last, |ui| {
                    if ic::button(ui, ic::CARET_RIGHT, "Next section", "Next section (])").clicked()
                    {
                        pending.push(("catalog.next-section", json!({})));
                    }
                });
                let n = |x: u32| crate::annotate::thousands(x as usize);
                let mut tip = format!(
                    "Section {} of the stack {}, which has {} sections, numbered {} to {}. Each is fetched when you go to it.",
                    n(stack.number(here)),
                    stack.name,
                    crate::annotate::thousands(stack.len()),
                    n(stack.number(0)),
                    n(stack.number(last)),
                );
                if stack.has_gaps() {
                    tip += " Some numbers in between are missing at the source.";
                }
                let words = format!("Section {} of {}", n(stack.number(place)), n(stack.number(last)));
                ui.label(words).on_hover_text(tip);
            });
        });
    }

    /// The project's slides along the bottom, folded to a button until
    /// asked for.
    fn slide_strip(&mut self, ui: &mut egui::Ui, at: ERect) {
        const SHOWN: usize = 60;
        let open = self.state.strip;
        let Some(p) = &mut self.state.project else {
            return;
        };
        if p.visible.len() < 2 || self.state.compare.pane_count() > 1 {
            return;
        }
        let now = p.open.as_ref().map(|o| o.slide.clone());
        let slides: Vec<_> = p
            .visible
            .iter()
            .take(SHOWN)
            .map(|&i| p.slides[i].clone())
            .collect();
        let more = p.visible.len().saturating_sub(SHOWN);
        // Between the scale bar and the zoom bar.
        let mut room = at;
        room.min.x += 170.0;
        room.max.x -= 190.0;
        if room.width() < 120.0 {
            return;
        }
        let ctx = ui.ctx().clone();
        let pending = &mut self.pending;
        let mut flip = false;
        float(ui, "strip", room, Align2::CENTER_BOTTOM, None, 5, |ui| {
            ui.set_max_width(room.width() - 10.0);
            ui.horizontal(|ui| {
                if open {
                    let button = 56.0;
                    let want = slides.len() as f32 * 66.0;
                    egui::ScrollArea::horizontal()
                        .id_salt("slide-strip")
                        .max_width((ui.available_width() - button).min(want))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                let mut budget = 2;
                                for s in &slides {
                                    let on = now.as_ref() == Some(&s.id);
                                    let tex = p.thumbnail(&ctx, s, &mut budget);
                                    if thumb(ui, tex.as_ref(), &s.name, on).clicked() && !on {
                                        pending.push((
                                            "project.open-slide",
                                            json!({ "slide": s.id.to_string() }),
                                        ));
                                    }
                                }
                                if budget == 0 {
                                    ctx.request_repaint();
                                }
                                if more > 0 {
                                    ui.weak(format!("and {more} more in the project"));
                                }
                            });
                        });
                    flip = ic::button(ui, ic::CARET_DOWN, "Hide the slides", "Hide").clicked();
                } else {
                    let r = ui
                        .add(
                            egui::Button::new(ic::with_label(
                                ui,
                                ic::IMAGES,
                                &format!("{} slides", p.visible.len()),
                            ))
                            .frame_when_inactive(false),
                        )
                        .on_hover_text("The slides in this project");
                    r.widget_info(|| {
                        egui::WidgetInfo::labeled(
                            egui::accesskit::Role::Button,
                            true,
                            "Show the slides",
                        )
                    });
                    flip = r.clicked();
                }
            });
        });
        if flip {
            self.state.strip = !open;
        }
    }

    /// What is going on, bottom left above the scale bar: only when there
    /// is something to say.
    fn status(&mut self, ui: &mut egui::Ui, at: ERect) {
        let now = ui.input(|i| i.time);
        let st = &self.state;
        let Some(s) = &st.slide else { return };
        let sync = st.sync_status();
        let kind = sync
            .as_ref()
            .and_then(|v| v["state"].as_str().map(str::to_owned));
        let saved = st.saved_at.filter(|t| now - t < 4.0);
        let row = st.still_loading().is_some()
            || saved.is_some()
            || matches!(
                kind.as_deref(),
                Some("conflict" | "offline" | "refused" | "saving")
            )
            || st.analysis.is_some()
            || (s.detections.is_empty() && st.detections_loading())
            || st.measurements_loading()
            || st.readout.is_some();
        #[cfg(not(target_arch = "wasm32"))]
        let row = row || st.compare.job.is_some();
        if !row && s.first_error.is_none() {
            return;
        }
        let count = |k: &str| sync.as_ref().map_or(0, |v| v[k].as_u64().unwrap_or(0));
        let mut pick_conflicts = false;
        #[cfg(not(target_arch = "wasm32"))]
        let pending = &mut self.pending;
        let mut room = at;
        if !st.hidden.contains(&Layer::ScaleBar) && s.info().microns_per_pixel.is_some() {
            room.max.y -= 42.0;
        }
        room.max.x = room.max.x.min(room.min.x + (room.width() * 0.7).max(280.0));
        float(ui, "status", room, Align2::LEFT_BOTTOM, None, 7, |ui| {
            ui.set_max_width(room.width() - 14.0);
            if let Some(e) = &s.first_error {
                tile_problem(ui, e, st.slide_is_remote());
            }
            // Below a problem this line is there even when empty: the card grows
            // upwards, and would jump away from a click each time tiles are
            // tried again or the pointer leaves the slide.
            ui.horizontal_wrapped(|ui| {
                ui.set_min_height(ui.spacing().interact_size.y);
                match kind.as_deref() {
                    Some("conflict") => {
                        let n = count("conflicts");
                        let r = ui
                            .add(egui::Button::new(
                                RichText::new(format!(
                                    "{n} shape{} in conflict",
                                    if n == 1 { "" } else { "s" }
                                ))
                                .color(tokens::WARNING),
                            ).frame(false))
                            .on_hover_text(
                                "Someone else changed these shapes at the same time. Both versions are kept: delete the one you don't want, or mark them settled. Click to select them.",
                            );
                        pick_conflicts = r.clicked();
                    }
                    Some("offline") => {
                        let n = count("waiting");
                        ui.colored_label(
                            tokens::WARNING,
                            format!("Offline, {n} change{} waiting", if n == 1 { "" } else { "s" }),
                        )
                        .on_hover_text("The server did not answer. Changes are kept here and saved when it does.");
                    }
                    Some("refused") => {
                        let n = count("waiting");
                        ui.colored_label(
                            tokens::ERROR,
                            format!("{n} change{} not saved", if n == 1 { "" } else { "s" }),
                        )
                        .on_hover_text("The project did not take these changes to the annotations. They are here only while this slide is open; the next change tries again.");
                    }
                    Some("saving") => {
                        ui.weak("Saving…");
                    }
                    _ => {
                        if let Some(t) = saved {
                            ui.weak("Saved").on_hover_text("Changes are saved to the project as you work.");
                            ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(4.0 - (now - t)));
                        }
                    }
                }
                if let Some(a) = &st.analysis {
                    let (done, total) = a.progress.counts();
                    ui.add(
                        egui::ProgressBar::new(a.progress.fraction())
                            .desired_width(180.0)
                            .text(format!("{} {done}/{total} tiles", a.label)),
                    );
                    if ui.button("Cancel").clicked() {
                        a.progress.cancel();
                    }
                } else if s.detections.is_empty() && st.detections_loading() {
                    ui.weak("Loading detections…");
                }
                #[cfg(not(target_arch = "wasm32"))]
                if let Some(j) = &st.compare.job {
                    let part = j.progress.fraction();
                    ui.add(
                        egui::ProgressBar::new(part)
                            .desired_width(180.0)
                            .text(format!("Registering: {:.0}%", part * 100.0)),
                    )
                    .on_hover_text(format!("Now {}", j.progress.message()));
                    if ui.button("Cancel").clicked() {
                        pending.push(("registration.cancel", json!({})));
                    }
                }
                #[cfg(not(target_arch = "wasm32"))]
                {
                    st.anatomy.progress_ui(ui, pending);
                    st.features.progress_ui(ui, pending);
                    st.methods.progress_ui(ui, pending);
                }
                if st.measurements_loading() {
                    ui.weak("Loading measurements…");
                }
                if let Some(r) = &st.readout {
                    readout_line(ui, r, s);
                }
                if let Some(text) = st.still_loading() {
                    ui.spinner();
                    ui.weak(text);
                }
            });
        });
        if pick_conflicts {
            self.state.select_conflicts();
        }
    }
}

/// Tiles that can't be shown: what is wrong and what to do, with the
/// technical words folded away.
fn tile_problem(ui: &mut egui::Ui, e: &crate::loader::TileError, remote: bool) {
    ui.vertical(|ui| {
        ui.set_max_width(ui.available_width().min(420.0));
        ui.colored_label(tokens::ERROR, "Part of this slide can't be shown");
        ui.label(e.advice(remote));
        egui::CollapsingHeader::new("Technical details")
            .id_salt("tile-problem-details")
            .default_open(false)
            .show(ui, |ui| {
                ui.weak(&e.detail);
            });
    });
}

/// A slide's picture in the strip, ringed when it is the open one.
fn thumb(ui: &mut egui::Ui, tex: Option<&TextureHandle>, name: &str, on: bool) -> egui::Response {
    let (rect, r) = ui.allocate_exact_size(EVec2::new(60.0, 48.0), Sense::click());
    r.widget_info(|| egui::WidgetInfo::selected(egui::accesskit::Role::Button, true, on, name));
    ui.painter().rect_filled(rect, 6.0, tokens::BG_SUNKEN);
    match tex {
        Some(t) => {
            // Fill the box, cutting what does not fit.
            let s = t.size_vec2();
            let k = (rect.width() / s.x).max(rect.height() / s.y);
            let cut = (rect.size() / (s * k)).min(EVec2::splat(1.0));
            let uv = ERect::from_center_size(Pos2::new(0.5, 0.5), cut);
            egui::Image::new((t.id(), s))
                .uv(uv)
                .corner_radius(6.0)
                .paint_at(ui, rect);
        }
        None => {
            let short: String = name.chars().take(7).collect();
            ui.painter().text(
                rect.center(),
                Align2::CENTER_CENTER,
                short,
                egui::FontId::proportional(11.0),
                tokens::TEXT_WEAK,
            );
        }
    }
    let ring = if on {
        egui::Stroke::new(2.0, crate::theme::accent())
    } else if r.hovered() {
        egui::Stroke::new(1.0, tokens::TEXT_SECONDARY)
    } else {
        egui::Stroke::NONE
    };
    ui.painter()
        .rect_stroke(rect, 6.0, ring, egui::StrokeKind::Inside);
    r.on_hover_text(name)
}
