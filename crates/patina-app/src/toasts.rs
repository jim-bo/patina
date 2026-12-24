//! Short messages in the bottom-right corner of the window: what a command
//! did, or why it could not. They replace the red text that used to sit in
//! the menu bar. News fades on its own, pauses while the pointer is on it and
//! closes on a click. An error stays until its close button is pressed.

use egui::{Align2, Stroke};

/// Most news, and most errors, on screen at once. Older news goes; older
/// errors wait until the ones over them are closed.
const MAX: usize = 4;
const INFO_SECS: f64 = 5.0;

/// What a message is. Whoever sends it says so; its words are never read to
/// find out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// What was done, or what to do instead.
    News,
    /// A step under way: over once any later message comes.
    Progress,
    /// Something failed.
    Error,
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
        });
        self.next_id += 1;
        if self.passing() > MAX
            && let Some(i) = self.items.iter().position(|t| t.kind != Kind::Error)
        {
            self.items.remove(i);
        }
        self.last = Some(text);
    }

    /// The most recent message, shown or not.
    pub fn last(&self) -> Option<&str> {
        self.last.as_deref()
    }

    /// How many go by themselves.
    fn passing(&self) -> usize {
        self.items.iter().filter(|t| t.kind != Kind::Error).count()
    }

    /// Show the messages in the bottom-right corner, `right` points in
    /// from the edge so they keep clear of a panel there.
    pub fn show(&mut self, ctx: &egui::Context, now: f64, [right, below]: [f32; 2]) {
        self.items
            .retain(|t| t.kind == Kind::Error || now - t.since < INFO_SECS);
        if self.items.is_empty() {
            return;
        }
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
                    if t.kind == Kind::Error {
                        errors += 1;
                        if errors > MAX {
                            continue;
                        }
                    }
                    let accent = match t.kind {
                        Kind::News | Kind::Progress => crate::theme::accent(),
                        Kind::Error => crate::theme::tokens::ERROR,
                    };
                    let frame = egui::Frame::popup(ui.style())
                        .stroke(Stroke::new(1.0, accent.gamma_multiply(0.7)))
                        .inner_margin(egui::Margin::symmetric(12, 8));
                    let r = frame
                        .show(ui, |ui| {
                            if t.kind == Kind::Error {
                                ui.set_width(350.0);
                            }
                            ui.horizontal(|ui| {
                                let icon = match t.kind {
                                    Kind::News | Kind::Progress => crate::icons::INFO,
                                    Kind::Error => crate::icons::WARNING,
                                };
                                ui.label(crate::icons::icon(icon).color(accent));
                                if t.kind != Kind::Error {
                                    ui.add(egui::Label::new(&t.text).wrap());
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
                    if t.kind == Kind::Error {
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
        if let Some(id) = close {
            self.items.retain(|t| t.id != id);
        }
        // Wake up to fade the oldest one out.
        if self.passing() > 0 {
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
