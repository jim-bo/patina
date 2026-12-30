//! ⌘K: find any command by what it does (navigation slice 4).
//!
//! Every command a person can run without filling in arguments is listed:
//! menu items and the hidden ones too, so a command that has no menu item
//! is still one search away. Words match the label, the menu, the id and
//! the description; label matches rank first.

use egui::{Key, RichText};
use patina_api::{Command, Registry, Value};

use crate::theme::tokens;

/// The open palette.
#[derive(Default)]
pub struct Palette {
    pub query: String,
    pub selected: usize,
    focused: bool,
}

/// Hidden commands that only read, yet put something on the screen.
const SHOWS: &[&str] = &["notes.trail"];

/// These take what to do as arguments. None is required, but without any
/// they do nothing, or far more than a person meant: every model on offer is
/// gigabytes, and "Download models…" asks which.
const NOTHING_ALONE: &[&str] = &[
    "analysis.download-models",
    "compare.link",
    "compare.view",
    "detections.select",
    "edit.escape",
    "figure.set",
    "genes.transcripts",
    "image.adjust",
    "lens.set",
    "notes.focus",
    "qc.status",
    "series.gestures",
    "tools.class",
    "view.insets",
    "view.set",
];

/// A command a person can run from the palette: no required arguments, and
/// not one that only answers an agent and shows nothing (#700, #1005).
pub fn runnable(c: &Command) -> bool {
    if NOTHING_ALONE.contains(&c.id) || (c.hidden && c.read_only && !SHOWS.contains(&c.id)) {
        return false;
    }
    c.params
        .as_ref()
        .and_then(|p| p.get("required"))
        .and_then(Value::as_array)
        .is_none_or(|r| r.is_empty())
}

/// Score `c` against the query's words; `None` when a word is missing.
pub fn score(c: &Command, query: &str) -> Option<u32> {
    let label = c.label.to_lowercase();
    let menu = c.menu.title().to_lowercase();
    let rest = format!("{} {}", c.id, c.description).to_lowercase();
    let mut total = 0;
    for w in query.split_whitespace() {
        let w = w.to_lowercase();
        total += if label.starts_with(&w) {
            100
        } else if label
            .split(|ch: char| !ch.is_alphanumeric())
            .any(|x| x.starts_with(&w))
        {
            60
        } else if label.contains(&w) {
            40
        } else if menu.starts_with(&w) {
            20
        } else if rest.contains(&w) {
            5
        } else {
            return None;
        };
    }
    // Menu items before hidden commands at equal scores.
    Some(total * 2 + u32::from(!c.hidden))
}

/// The commands matching `query`, best first. An empty query lists the
/// menu items in menu order.
pub fn matches<'a>(r: &'a Registry, query: &str) -> Vec<&'a Command> {
    let mut v: Vec<(u32, &Command)> = r
        .commands()
        .iter()
        .filter(|c| runnable(c))
        .filter(|c| !query.trim().is_empty() || !c.hidden)
        .filter_map(|c| score(c, query).map(|s| (s, c)))
        .collect();
    v.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.menu.cmp(&b.1.menu)));
    v.into_iter().map(|(_, c)| c).take(60).collect()
}

/// Draw the palette. Returns the command to run, and whether it closed.
pub fn window(
    ctx: &egui::Context,
    p: &mut Palette,
    r: &Registry,
    disabled: &dyn Fn(&Command) -> Option<String>,
) -> (Option<&'static str>, bool) {
    let mut run = None;
    let mut close = ctx.input(|i| i.key_pressed(Key::Escape));
    let found = matches(r, &p.query);
    let (down, up, enter) = ctx.input(|i| {
        (
            i.key_pressed(Key::ArrowDown),
            i.key_pressed(Key::ArrowUp),
            i.key_pressed(Key::Enter),
        )
    });
    if down {
        p.selected = (p.selected + 1).min(found.len().saturating_sub(1));
    }
    if up {
        p.selected = p.selected.saturating_sub(1);
    }
    p.selected = p.selected.min(found.len().saturating_sub(1));
    let screen = ctx.content_rect();
    egui::Window::new("Find anything")
        .title_bar(false)
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_TOP, [0.0, 70.0])
        .min_width(560.0_f32.min(screen.width() - 40.0))
        .max_width(560.0_f32.min(screen.width() - 40.0))
        .show(ctx, |ui| {
            let title = ui.weak("Find anything");
            let edit = ui
                .add(
                    egui::TextEdit::singleline(&mut p.query)
                        .hint_text("zoom, detect cells, export…")
                        .desired_width(f32::INFINITY),
                )
                .labelled_by(title.id);
            if !p.focused {
                edit.request_focus();
                p.focused = true;
            }
            if edit.changed() {
                p.selected = 0;
            }
            ui.add_space(4.0);
            if found.is_empty() {
                ui.weak("No command matches. Try fewer words.");
            }
            egui::ScrollArea::vertical()
                .max_height((screen.height() - 220.0).clamp(160.0, 420.0))
                .show(ui, |ui| {
                    for (i, c) in found.iter().enumerate() {
                        let why = disabled(c);
                        let on = i == p.selected;
                        let shortcut = c
                            .shortcuts
                            .first()
                            .map(|s| ctx.format_shortcut(s))
                            .unwrap_or_default();
                        let r = ui
                            .horizontal(|ui| {
                                let mut label = RichText::new(c.label);
                                if why.is_some() {
                                    label = label.color(tokens::TEXT_WEAK);
                                }
                                let r = ui.add(egui::Button::selectable(on, label));
                                ui.weak(c.menu.title());
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| ui.weak(shortcut),
                                );
                                r
                            })
                            .inner;
                        let hover = match &why {
                            Some(w) => w.clone(),
                            None => c.description.to_owned(),
                        };
                        let r = r.on_hover_text(hover);
                        if on && (down || up) {
                            r.scroll_to_me(None);
                        }
                        if (r.clicked() || (on && enter)) && why.is_none() {
                            run = Some(c.id);
                        }
                    }
                });
        });
    if run.is_some() {
        close = true;
    }
    (run, close)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn label_words_rank_first_and_every_word_must_match() {
        let r = Registry::with(&crate::extensions::builtin_extensions());
        let zoom = matches(&r, "zoom in");
        assert_eq!(zoom[0].id, "view.zoom-in");
        assert!(matches(&r, "zoom qqqq").is_empty());
        // A command with no menu item is still found by what it does.
        assert!(matches(&r, "trail").iter().any(|c| c.id == "notes.trail"));
        // Unless it only answers an agent.
        assert!(!matches(&r, "where").iter().any(|c| c.id == "go.where"));
        for id in SHOWS.iter().chain(NOTHING_ALONE) {
            assert!(r.get(id).is_some(), "there is no command {id}");
        }
        // The log a person sees, not the one an agent reads.
        let log: Vec<_> = matches(&r, "action log").iter().map(|c| c.id).collect();
        assert_eq!(log[0], "view.action-log");
        assert!(!log.contains(&"state.action-log"), "{log:?}");
        // Commands that need arguments are left out.
        assert!(
            !matches(&r, "compare open")
                .iter()
                .any(|c| c.id == "compare.open")
        );
    }
}
