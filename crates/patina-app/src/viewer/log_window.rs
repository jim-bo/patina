//! View > Action log: what was done in this window, by whom, and what could
//! not be done (#700). Agents read the same with `state.action-log`.

use super::*;
use crate::theme::tokens;
use egui::RichText;
use patina_api::{Command, Extension, Menu, Registry};

/// The most entries drawn: the log keeps a thousand.
const SHOWN: usize = 300;

/// How long ago an entry was made. Its time is in UTC, which few people's
/// clocks show.
fn ago(time: &str) -> String {
    use patina_core::time::{now_secs, parse_rfc3339};
    let Some((now, then)) = now_secs().zip(parse_rfc3339(time)) else {
        return String::new();
    };
    match (now - then).max(0) {
        s if s < 60 => "just now".into(),
        s if s < 3600 => format!("{} min ago", s / 60),
        s => format!("{} h {} min ago", s / 3600, s % 3600 / 60),
    }
}

/// Who ran a command, as a person reads it.
fn who(source: &str) -> (&'static str, Color32) {
    match source {
        "agent" => ("Agent", crate::notes::AI),
        "script" => ("Script", tokens::TEXT_SECONDARY),
        _ => ("You", tokens::TEXT),
    }
}

impl ViewerApp {
    pub(super) fn action_log_window(&mut self, ctx: &egui::Context) {
        if !self.state.log_open {
            return;
        }
        let mut open = !crate::dialog::escape(ctx);
        let log = self.state.log.to_json();
        let entries = log.as_array().map(Vec::as_slice).unwrap_or_default();
        let room = crate::dialog::room(ctx).size();
        crate::dialog::window("Action log", ctx)
            .open(&mut open)
            .default_width(520.0_f32.min(room.x - 40.0))
            .show(ctx, |ui| {
                if entries.is_empty() {
                    ui.weak("Nothing has been done since this window opened.");
                    return;
                }
                ui.weak(
                    "Newest first, since this window opened. Looking around is not listed. Rest \
                     on a line for its details.",
                );
                ui.add_space(4.0);
                egui::ScrollArea::vertical()
                    .auto_shrink([false, true])
                    .max_height((room.y - 200.0).clamp(120.0, 460.0))
                    .show(ui, |ui| {
                        for e in entries.iter().rev().take(SHOWN) {
                            self.log_line(ui, e);
                        }
                        if entries.len() > SHOWN {
                            ui.weak(format!("and {} earlier", entries.len() - SHOWN));
                        }
                    });
            });
        self.state.log_open = open;
    }

    fn log_line(&self, ui: &mut egui::Ui, e: &Value) {
        let text = |k: &str| e[k].as_str().unwrap_or_default();
        let id = text("command");
        let label = self.registry.get(id).map_or(id, |c| c.label);
        let (name, colour) = who(text("source"));
        let line = ui.horizontal(|ui| {
            ui.weak(ago(text("time")));
            ui.label(RichText::new(name).color(colour).strong());
            ui.add(egui::Label::new(label.trim_end_matches('…')).truncate());
        });
        let mut more = id.to_owned();
        if !e["args"].is_null() {
            // Shapes can have thousands of points.
            let args: String = e["args"].to_string().chars().take(400).collect();
            more += &format!("\n{args}");
        }
        line.response.on_hover_text(more);
        if let Some(why) = e["error"].as_str() {
            let why = RichText::new(format!("Not done: {why}")).color(tokens::ERROR);
            ui.add(egui::Label::new(why.small()).wrap());
        }
    }
}

/// The menu item that opens the window. A set of its own, so that it comes
/// at the end of the View menu and pushes nothing out of sight.
pub(crate) struct LogCommands;

impl Extension for LogCommands {
    fn name(&self) -> &'static str {
        "action-log"
    }

    fn register(&self, r: &mut Registry) {
        r.add(
            Command::new("view.action-log", "Action log", Menu::View, |v| {
                let _ = v.go("action-log");
            })
            .describe("Show what was done in this window since it opened, newest first: by you, by a script or by an agent, and what could not be done."),
        );
    }
}
