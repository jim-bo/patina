//! Short messages in the bottom-right corner of the window: what a command
//! did, or why it could not. They replace the red text that used to sit in
//! the menu bar. News fades on its own, pauses while the pointer is on it and
//! closes on a click. An error, and a result to check, stay until their close
//! button is pressed.

use egui::{Align2, Stroke};

/// Most news, and most messages that stay, on screen at once. Older news
/// goes; older errors wait until the ones over them are closed.
const MAX: usize = 4;
const INFO_SECS: f64 = 5.0;
/// What the person may not have meant or expected stays longer: what an agent
/// did, or a drag that moved a shape.
const AGENT_SECS: f64 = 10.0;

/// What a message is. Whoever sends it says so; its words are never read to
/// find out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// What was done, or what to do instead.
    News,
    /// A step under way: over once any later message comes.
    Progress,
    /// It worked, but the person has to check it: stays until closed, since
    /// what it ends may have run while they looked away.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    Check,
    /// Something failed.
    Error,
}

impl Kind {
    /// Stays until the person closes it.
    fn stays(self) -> bool {
        matches!(self, Kind::Check | Kind::Error)
    }
}

/// A message on its way to the corner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub text: String,
    pub kind: Kind,
}

impl Notice {
    pub fn news(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            kind: Kind::News,
        }
    }

    pub fn progress(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            kind: Kind::Progress,
        }
    }

    pub fn error(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            kind: Kind::Error,
        }
    }
}

#[derive(Debug, Clone)]
struct Toast {
    text: String,
    kind: Kind,
    /// When it went up (or the pointer last left it), in egui seconds.
    since: f64,
    id: u64,
    by: Option<By>,
    /// The step in the undo history that it is about, if it can be undone.
    step: Option<u64>,
    /// The step that Undo took back next when it was said.
    at: Option<u64>,
}

/// The agent whose doing a message is about.
#[derive(Debug, Clone)]
struct By {
    agent: String,
}

impl Toast {
    fn over(&self, now: f64) -> bool {
        let secs = if self.by.is_some() || self.step.is_some() {
            AGENT_SECS
        } else {
            INFO_SECS
        };
        !self.kind.stays() && now - self.since >= secs
    }

    /// Something was changed or taken back since it was said of a change, as
    /// `undo`, the step Undo takes back next, shows: without its button it is
    /// only in the way, and a tap meant for that lands on the slide (#1110).
    /// What an agent did is said all the same.
    fn passed(&self, undo: Option<u64>) -> bool {
        self.by.is_none() && self.step.is_some() && self.at != undo
    }
}

#[derive(Debug, Clone, Default)]
pub struct Toasts {
    items: Vec<Toast>,
    last: Option<String>,
    next_id: u64,
}

impl Toasts {
    pub fn push(&mut self, Notice { text, kind }: Notice, now: f64) {
        // The same message again restarts its timer rather than stacking.
        self.items.retain(|t| t.text != text);
        // A step under way ("Measuring cell compartments…", "Detect:
        // starting") is over once any later message comes: it would
        // otherwise sit over the result for its whole life (N15).
        self.items.retain(|t| t.kind != Kind::Progress);
        self.items.push(Toast {
            kind,
            text: text.clone(),
            since: now,
            id: self.next_id,
            by: None,
            step: None,
            at: None,
        });
        self.trim();
        self.last = Some(text);
    }

    /// Say what `step` did that may not have been meant, with Undo for it
    /// while `at`, the step Undo takes back next, is that one. Only the last
    /// is up.
    pub fn did(&mut self, did: String, step: Option<u64>, at: Option<u64>, now: f64) {
        self.items.retain(|t| t.by.is_some() || t.step.is_none());
        self.push(Notice::news(did), now);
        if let Some(t) = self.items.last_mut() {
            t.step = step;
            t.at = at;
        }
    }

    /// The last change was taken back or made again, so what was said of one
    /// is over.
    pub fn undid(&mut self) {
        self.items.retain(|t| t.by.is_some() || t.step.is_none());
    }

    /// Take a message off that no longer holds.
    pub fn take_back(&mut self, text: &str) {
        self.items.retain(|t| t.text != text);
    }

    /// Say what an agent did. Only its last deed is up: one that draws a
    /// hundred shapes must not fill the corner.
    pub fn agent_did(&mut self, agent: String, did: String, step: Option<u64>, now: f64) {
        self.items.retain(|t| t.by.is_none());
        self.last = Some(format!("{agent}: {did}"));
        self.items.push(Toast {
            text: did,
            kind: Kind::News,
            since: now,
            id: self.next_id,
            by: Some(By { agent }),
            step,
            at: step,
        });
        self.trim();
    }

    fn trim(&mut self) {
        self.next_id += 1;
        if self.passing() > MAX
            && let Some(i) = self.items.iter().position(|t| !t.kind.stays())
        {
            self.items.remove(i);
        }
    }

    /// The most recent message, shown or not.
    pub fn last(&self) -> Option<&str> {
        self.last.as_deref()
    }

    /// How many go by themselves.
    fn passing(&self) -> usize {
        self.items.iter().filter(|t| !t.kind.stays()).count()
    }

    /// Let go of the news whose time is up, and of what was said of a change
    /// that is no longer the last ([`Toast::passed`]), where a page shows the
    /// messages ([`Self::page_json`]). True when some went.
    pub fn pass(&mut self, ctx: &egui::Context, now: f64, undo: Option<u64>) -> bool {
        let before = self.items.len();
        self.items.retain(|t| !t.over(now) && !t.passed(undo));
        if self.passing() > 0 {
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
        }
        self.items.len() < before
    }

    /// The messages for a page that draws them itself, oldest first. `undo`
    /// is as for [`Self::show`].
    pub fn page_json(&self, undo: Option<u64>) -> serde_json::Value {
        let one = |t: &Toast| {
            let by = t.by.as_ref();
            serde_json::json!({
                "id": t.id,
                "text": t.text,
                "error": t.kind.stays(),
                "agent": by.map(|b| &b.agent),
                "undo": t.step.is_some() && t.step == undo,
            })
        };
        (self.items.iter().filter(|t| !t.passed(undo)))
            .map(one)
            .collect()
    }

    /// Show the messages in the bottom-right corner, `right` points in
    /// from the edge so they keep clear of a panel there. `undo` is the step
    /// that Undo takes back next: a message offers Undo only while that is
    /// the step it is about. True when it was pressed.
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        now: f64,
        [right, below]: [f32; 2],
        undo: Option<u64>,
    ) -> bool {
        self.items.retain(|t| !t.over(now) && !t.passed(undo));
        if self.items.is_empty() {
            return false;
        }
        let mut undone = None;
        let mut close = None;
        let mut hovered = Vec::new();
        egui::Area::new(egui::Id::unique("toasts"))
            .anchor(
                Align2::RIGHT_BOTTOM,
                [-16.0 - right.max(0.0), -44.0 - below],
            )
            .order(egui::Order::Foreground)
            .interactable(true)
            .show(ctx, |ui| {
                ui.set_max_width(380.0);
                let mut errors = 0;
                for t in self.items.iter().rev() {
                    if t.kind.stays() {
                        errors += 1;
                        if errors > MAX {
                            continue;
                        }
                    }
                    let accent = match t.kind {
                        _ if t.by.is_some() => crate::notes::AI,
                        Kind::News | Kind::Progress => crate::theme::accent(),
                        Kind::Check => crate::theme::tokens::WARNING,
                        Kind::Error => crate::theme::tokens::ERROR,
                    };
                    let undoes = |ui: &mut egui::Ui| {
                        t.step.is_some()
                            && t.step == undo
                            && ui.button("Undo").on_hover_text("Take this back").clicked()
                    };
                    let frame = egui::Frame::popup(ui.style())
                        .stroke(Stroke::new(1.0, accent.gamma_multiply(0.7)))
                        .inner_margin(egui::Margin::symmetric(12, 8));
                    let r = frame
                        .show(ui, |ui| {
                            if t.kind.stays() {
                                ui.set_width(350.0);
                            }
                            if let Some(by) = &t.by {
                                ui.horizontal(|ui| {
                                    crate::notes::badge(ui, "AI", crate::notes::AI);
                                    ui.label(egui::RichText::new(&by.agent).strong());
                                });
                                ui.add(egui::Label::new(&t.text).wrap());
                                if undoes(ui) {
                                    undone = Some(t.id);
                                }
                                return;
                            }
                            ui.horizontal(|ui| {
                                let icon = match t.kind {
                                    Kind::News | Kind::Progress => crate::icons::INFO,
                                    Kind::Check | Kind::Error => crate::icons::WARNING,
                                };
                                ui.label(crate::icons::icon(icon).color(accent));
                                if !t.kind.stays() {
                                    ui.add(egui::Label::new(&t.text).wrap());
                                    if undoes(ui) {
                                        undone = Some(t.id);
                                    }
                                    return;
                                }
                                // The text can be selected, to pass it on.
                                let width = ui.available_width() - 30.0;
                                ui.allocate_ui(egui::vec2(width, 0.0), |ui| {
                                    ui.set_width(width);
                                    ui.add(egui::Label::new(&t.text).wrap());
                                });
                                let x = crate::icons::CLOSE;
                                if crate::icons::button(ui, x, "Close message", "Close").clicked() {
                                    close = Some(t.id);
                                }
                            });
                        })
                        .response;
                    ui.add_space(6.0);
                    if t.kind.stays() {
                        continue;
                    }
                    // A click anywhere would take the one meant for Undo.
                    if t.by.is_some() || t.step.is_some() {
                        if r.contains_pointer() {
                            hovered.push(t.id);
                        }
                        continue;
                    }
                    let r = ui.interact(
                        r.rect,
                        egui::Id::unique(("toast", t.id)),
                        egui::Sense::click(),
                    );
                    if r.clicked() {
                        close = Some(t.id);
                    }
                    if r.hovered() {
                        hovered.push(t.id);
                    }
                }
                if errors > MAX {
                    ui.weak(format!("and {} more", errors - MAX));
                }
            });
        for t in &mut self.items {
            if hovered.contains(&t.id) {
                t.since = now;
            }
        }
        if let Some(id) = close.or(undone) {
            self.items.retain(|t| t.id != id);
        }
        // Wake up to fade the oldest one out.
        if self.passing() > 0 {
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
        }
        undone.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #982: what the person has to check waits for them, news does not.
    #[test]
    fn a_result_to_check_stays_until_closed() {
        let mut t = Toasts::default();
        let kind = Kind::Check;
        let text = "Not verified".into();
        t.push(Notice { text, kind }, 0.0);
        t.push(Notice::news("Copied"), 0.0);
        let ctx = egui::Context::default();
        assert!(t.pass(&ctx, 600.0, None));
        let up: Vec<_> = t.items.iter().map(|t| t.text.as_str()).collect();
        assert_eq!(up, ["Not verified"]);
    }

    /// N15: "starting" and "Measuring…" stayed up after the work was done.
    #[test]
    fn progress_messages_give_way_to_what_follows() {
        let mut t = Toasts::default();
        t.push(Notice::progress("Cell detection: starting"), 0.0);
        t.push(Notice::news("Cell detection: 120 objects in 1.2 s"), 1.0);
        t.push(Notice::progress("Measuring cell compartments…"), 2.0);
        t.push(Notice::news("Measured 120 cells"), 3.0);
        let texts: Vec<&str> = t.items.iter().map(|t| t.text.as_str()).collect();
        assert_eq!(
            texts,
            ["Cell detection: 120 objects in 1.2 s", "Measured 120 cells"]
        );
    }

    /// #333: the words used to decide, so "first" made a message red.
    #[test]
    fn the_sender_says_what_is_an_error_not_the_words() {
        let mut t = Toasts::default();
        t.push(Notice::news("Added to First errors, failed cores."), 0.0);
        t.push(Notice::error("The disk is full"), 0.0);
        let kinds: Vec<Kind> = t.items.iter().map(|t| t.kind).collect();
        assert_eq!(kinds, [Kind::News, Kind::Error]);
    }

    #[test]
    fn news_never_pushes_an_error_out() {
        let mut t = Toasts::default();
        t.push(Notice::error("Could not sign off"), 0.0);
        for i in 0..6 {
            t.push(Notice::news(format!("m{i}")), 1.0);
        }
        assert_eq!(t.items[0].text, "Could not sign off");
        assert_eq!(t.items.len(), MAX + 1);
    }

    /// AI-6: one message for all an agent does, with the step to undo.
    #[test]
    fn a_drag_offers_undo_while_it_is_the_last_change() {
        let mut t = Toasts::default();
        t.did("Moved one".into(), Some(3), Some(3), 0.0);
        t.did("Moved two".into(), Some(4), Some(4), 0.0);
        t.push(Notice::news("Copied"), 0.0);
        let page = t.page_json(Some(4));
        let said = |k: usize| (page[k]["text"].as_str().unwrap(), page[k]["undo"] == true);
        assert_eq!(page.as_array().unwrap().len(), 2);
        assert_eq!([said(0), said(1)], [("Moved two", true), ("Copied", false)]);
    }

    /// #1110: it stayed for its ten seconds, without its Undo.
    #[test]
    fn what_was_said_of_a_change_goes_with_the_next_one() {
        let ctx = egui::Context::default();
        let mut t = Toasts::default();
        t.did("Moved two".into(), Some(4), Some(4), 0.0);
        t.push(Notice::news("Copied"), 0.0);
        assert!(!t.pass(&ctx, 1.0, Some(4)));
        for next in [Some(5), None] {
            let mut t = t.clone();
            assert_eq!(t.page_json(next).as_array().unwrap().len(), 1);
            assert_eq!(t.page_json(next)[0]["text"], "Copied");
            assert!(t.pass(&ctx, 1.0, next));
            assert_eq!(t.items.len(), 1);
        }
        // What an undo did is said until the next change too.
        t.did("No longer locked".into(), Some(4), Some(3), 0.0);
        assert!(!t.pass(&ctx, 1.0, Some(3)));
        assert_eq!(t.page_json(Some(3))[1]["undo"], false);
        assert!(t.pass(&ctx, 1.0, Some(5)));
    }

    #[test]
    fn only_the_last_thing_an_agent_did_is_up() {
        let mut t = Toasts::default();
        t.push(Notice::news("Saved"), 0.0);
        for i in 0..9 {
            t.agent_did("Claude".into(), format!("Add shape {i}"), Some(i), 0.0);
        }
        let texts: Vec<&str> = t.items.iter().map(|t| t.text.as_str()).collect();
        assert_eq!(texts, ["Saved", "Add shape 8"]);
        assert_eq!(t.last(), Some("Claude: Add shape 8"));
    }

    /// #452: the page has every message, and which one Undo is for.
    #[test]
    fn a_page_gets_the_messages_until_they_pass() {
        let ctx = egui::Context::default();
        let mut t = Toasts::default();
        t.push(Notice::error("The disk is full"), 0.0);
        t.push(Notice::news("Saved"), 0.0);
        t.agent_did("Claude".into(), "Add shape".into(), Some(7), 0.0);
        let page = t.page_json(Some(7));
        assert_eq!(page[0]["error"], true);
        assert_eq!(page[1]["text"], "Saved");
        assert_eq!(page[2]["agent"], "Claude");
        assert_eq!(page[2]["undo"], true);
        assert_eq!(t.page_json(Some(8))[2]["undo"], false);
        assert!(!t.pass(&ctx, 1.0, None));
        assert!(t.pass(&ctx, INFO_SECS, None));
        assert_eq!(t.page_json(None).as_array().unwrap().len(), 2);
        assert!(t.pass(&ctx, AGENT_SECS, None));
        assert_eq!(t.page_json(None)[0]["text"], "The disk is full");
    }

    #[test]
    fn messages_expire_and_repeat_once() {
        let mut t = Toasts::default();
        t.push(Notice::news("a"), 0.0);
        t.push(Notice::news("a"), 1.0);
        assert_eq!(t.items.len(), 1);
        for i in 0..6 {
            t.push(Notice::news(format!("m{i}")), 2.0);
        }
        assert_eq!(t.items.len(), MAX);
        assert_eq!(t.last(), Some("m5"));
    }
}
