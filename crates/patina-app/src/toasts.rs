//! Short messages in the bottom-right corner of the window: what a command
//! did, or why it could not. They replace the red text that used to sit in
//! the menu bar. News fades on its own, pauses while the pointer is on it and
//! closes on a click. An error stays until its close button is pressed.

use egui::{Align2, Stroke};

/// Most news, and most errors, on screen at once. Older news goes; older
/// errors wait until the ones over them are closed.
const MAX: usize = 4;
const INFO_SECS: f64 = 5.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Info,
    Error,
}

impl Kind {
    /// Commands report through one message string, so guess from its words.
    pub fn of(text: &str) -> Self {
        let t = text.to_lowercase();
        const BAD: [&str; 13] = [
            "could not",
            "couldn't",
            "cannot",
            "can't",
            "error",
            "failed",
            "not available",
            "no slide",
            "denied",
            "invalid",
            "not allowed",
            "first",
            "has no ",
        ];
        if BAD.iter().any(|w| t.contains(w)) || t.starts_with("no ") {
            Kind::Error
        } else {
            Kind::Info
        }
    }
}

/// A message about a step still under way.
fn is_progress(text: &str) -> bool {
    let t = text.trim_end();
    t.ends_with('…') || t.ends_with("...") || t.ends_with(": starting")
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
    pub fn push(&mut self, text: String, now: f64) {
        // The same message again restarts its timer rather than stacking.
        self.items.retain(|t| t.text != text);
        // A step under way ("Measuring cell compartments…", "Detect:
        // starting") is over once any later message comes: it would
        // otherwise sit over the result for its whole life (N15).
        self.items.retain(|t| !is_progress(&t.text));
        self.items.push(Toast {
            kind: Kind::of(&text),
            text: text.clone(),
            since: now,
            id: self.next_id,
        });
        self.next_id += 1;
        if self.count(Kind::Info) > MAX
            && let Some(i) = self.items.iter().position(|t| t.kind == Kind::Info)
        {
            self.items.remove(i);
        }
        self.last = Some(text);
    }

    /// The most recent message, shown or not.
    pub fn last(&self) -> Option<&str> {
        self.last.as_deref()
    }

    fn count(&self, kind: Kind) -> usize {
        self.items.iter().filter(|t| t.kind == kind).count()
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
                        Kind::Info => crate::theme::accent(),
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
                                    Kind::Info => crate::icons::INFO,
                                    Kind::Error => crate::icons::WARNING,
                                };
                                ui.label(crate::icons::icon(icon).color(accent));
                                if t.kind == Kind::Info {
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
        if self.count(Kind::Info) > 0 {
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
        t.push("Cell detection: starting".into(), 0.0);
        t.push("Cell detection: 120 objects in 1.2 s".into(), 1.0);
        t.push("Measuring cell compartments…".into(), 2.0);
        t.push("Measured 120 cells".into(), 3.0);
        let texts: Vec<&str> = t.items.iter().map(|t| t.text.as_str()).collect();
        assert_eq!(
            texts,
            ["Cell detection: 120 objects in 1.2 s", "Measured 120 cells"]
        );
    }

    #[test]
    fn errors_are_told_apart_from_news() {
        assert_eq!(Kind::of("Could not open x.svs: not found"), Kind::Error);
        assert_eq!(Kind::of("Select an annotation first"), Kind::Error);
        assert_eq!(Kind::of("No slide open"), Kind::Error);
        assert_eq!(
            Kind::of("Copied the selected annotations as GeoJSON"),
            Kind::Info
        );
        assert_eq!(Kind::of("StarDist: 1200 objects in 3.1 s"), Kind::Info);
    }

    #[test]
    fn news_never_pushes_an_error_out() {
        let mut t = Toasts::default();
        t.push("Could not sign off".into(), 0.0);
        for i in 0..6 {
            t.push(format!("m{i}"), 1.0);
        }
        assert_eq!(t.items[0].text, "Could not sign off");
        assert_eq!(t.items.len(), MAX + 1);
    }

    #[test]
    fn messages_expire_and_repeat_once() {
        let mut t = Toasts::default();
        t.push("a".into(), 0.0);
        t.push("a".into(), 1.0);
        assert_eq!(t.items.len(), 1);
        for i in 0..6 {
            t.push(format!("m{i}"), 2.0);
        }
        assert_eq!(t.items.len(), MAX);
        assert_eq!(t.last(), Some("m5"));
    }
}
