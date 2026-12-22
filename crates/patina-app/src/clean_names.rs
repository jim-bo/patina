//! Clean channel names: `channels.clean-names`, and the window that shows
//! what a dataset's mapping (see [`patina_core::mapping`]) changes before
//! anyone takes it, and the way back to the published names.

use patina_api::{Command, Menu, Registry, Viewer};
use patina_core::mapping::{Applied, Mapping};
use patina_core::{ChannelInfo, Slide};
use serde_json::{Value, json};

/// How a slide stands with the mapping that knows its channels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// Published names on screen; clean ones can be had.
    Offered,
    /// Clean names on, from an older or different mapping.
    Update,
    On,
}

impl State {
    pub fn name(self) -> &'static str {
        match self {
            State::Offered => "offered",
            State::Update => "update",
            State::On => "on",
        }
    }
}

/// The mapping for a slide whose file names its channels `published`, and
/// how the slide stands with it.
pub fn standing(published: &[ChannelInfo], slide: &Slide) -> Option<(State, &'static Mapping)> {
    let names: Vec<&str> = published.iter().map(|c| c.name.as_str()).collect();
    let m = patina_core::mapping::for_channels(&names)?;
    let state = match Applied::of(slide) {
        None => State::Offered,
        Some(a) if a == m.applied() => State::On,
        Some(_) => State::Update,
    };
    Some((state, m))
}

/// The project slides `m` is for: those whose stored channel names it
/// knows, and those not read yet that came from the same dataset with the
/// same stain as `like`.
pub fn covered(m: &Mapping, slides: &[Slide], like: &Slide) -> Vec<String> {
    let stain = |s: &Slide| {
        let from = format!(
            "catalog:{}",
            m.dataset.split('@').next().unwrap_or_default()
        );
        s.metadata
            .iter()
            .find(|kv| kv.source == from && kv.key == "Stain")
            .map(|kv| kv.value.clone())
    };
    let here = stain(like);
    slides
        .iter()
        .filter(|s| {
            if s.id == like.id {
                return true;
            }
            if s.channel_names.is_empty() {
                here.is_some() && stain(s) == here
            } else {
                s.channel_names.len() >= 3 && m.uncovered(&s.channel_names).is_empty()
            }
        })
        .map(|s| s.id.clone())
        .collect()
}

/// What the mapping says, for people and agents to read before taking it.
pub fn preview(state: State, m: &Mapping, published: &[ChannelInfo], slides: usize) -> Value {
    let a = m.applied();
    let channels: Vec<Value> = published
        .iter()
        .filter_map(|c| a.card(&c.name))
        .map(|k| {
            let mut v = json!(k);
            v["lines"] = json!(k.lines());
            v
        })
        .collect();
    json!({
        "state": state.name(),
        "dataset": a.dataset,
        "panel": a.panel,
        "sources": m.evidence.values().collect::<Vec<_>>(),
        "channels": channels,
        "groups": m.views().iter().map(|g| json!({
            "name": g.name,
            "published": g.published,
            "about": g.about,
            "markers": g.channels.iter().map(|c| &c.marker).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
        "slides": slides,
    })
}

pub fn register(r: &mut Registry) {
    r.add(
        Command::with_args(
            "channels.clean-names",
            "Clean channel names",
            Menu::View,
            json!({"type": "object", "properties": {
                "action": {"type": "string", "enum": ["preview", "apply", "remove"], "description": "preview (default) shows what would change; apply takes the clean names; remove goes back to the published ones. Only a person applies or removes"},
                "slides": {"type": "string", "enum": ["open", "project"], "description": "The open slide (default), or every slide of the project with the same channels"}
            }}),
            |v: &mut dyn Viewer, args: &Value| {
                let action = args["action"].as_str().unwrap_or("preview");
                let project = args["slides"].as_str() == Some("project");
                v.clean_names(action, project)
            },
        )
        .needs_slide()
        .hidden()
        .describe(
            "Clean channel names and groups for a public dataset's slide, from the mapping \
             Patina ships for it: each published name with its marker, dye, antibody, what it \
             shows and the sources. The file and its own names never change.",
        ),
    );
}

/// The window's buttons.
pub enum Pick {
    Close,
    /// Run the command: action, and whether for the whole project.
    Run(&'static str, bool),
}

/// Published names beside clean ones, the groups and the sources.
pub fn window(ctx: &egui::Context, p: &Value, may_change: bool) -> Option<Pick> {
    let mut open = !crate::dialog::escape(ctx);
    let mut pick = None;
    let text = |v: &Value| v.as_str().unwrap_or_default().to_owned();
    let list = |v: &Value| v.as_array().cloned().unwrap_or_default();
    let state = text(&p["state"]);
    let slides = p["slides"].as_u64().unwrap_or(1);
    let width = (ctx.content_rect().width() - 32.0).min(660.0);
    let height = (ctx.content_rect().height() - 230.0).clamp(120.0, 460.0);
    crate::dialog::window("Channel names", ctx)
        .resizable(false)
        .default_size([width, height + 120.0])
        .max_width(width)
        .open(&mut open)
        .show(ctx, |ui| {
            ui.add(
                egui::Label::new(if state == "on" {
                    "These slides show clean names. The file keeps its own."
                } else {
                    "Clean names for this dataset. The file keeps its own, and you can go back."
                })
                .wrap(),
            );
            ui.add_space(4.0);
            egui::ScrollArea::vertical()
                .max_height(height)
                .min_scrolled_height(height)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    egui::Grid::new("clean-names")
                        .num_columns(4)
                        .striped(true)
                        .spacing([14.0, 5.0])
                        .show(ui, |ui| {
                            for h in ["Published", "Shown as", "Dye", "Shows"] {
                                ui.strong(h);
                            }
                            ui.end_row();
                            for c in list(&p["channels"]) {
                                let lines: Vec<String> =
                                    list(&c["lines"]).iter().map(&text).collect();
                                ui.weak(text(&c["published"]));
                                ui.label(text(&c["label"])).on_hover_text(lines.join("\n"));
                                ui.label(text(&c["dye"]));
                                ui.add(egui::Label::new(text(&c["shows"])).truncate())
                                    .on_hover_text(lines.join("\n"));
                                ui.end_row();
                            }
                        });
                    ui.add_space(8.0);
                    ui.strong("Views");
                    for g in list(&p["groups"]) {
                        let markers: Vec<String> = list(&g["markers"]).iter().map(&text).collect();
                        let was = match text(&g["published"]) {
                            w if w.is_empty() => " (new)".to_owned(),
                            w if w == text(&g["name"]) => String::new(),
                            w => format!(" (was {w})"),
                        };
                        ui.add(
                            egui::Label::new(format!(
                                "{}{was}: {}",
                                text(&g["name"]),
                                markers.join(", ")
                            ))
                            .wrap(),
                        )
                        .on_hover_text(text(&g["about"]));
                    }
                    let panel = text(&p["panel"]);
                    if !panel.is_empty() {
                        ui.add_space(8.0);
                        ui.strong("Why these markers");
                        ui.add(egui::Label::new(panel).wrap());
                    }
                    ui.add_space(8.0);
                    ui.strong("Sources");
                    for s in list(&p["sources"]) {
                        ui.hyperlink_to(text(&s["text"]), text(&s["url"]));
                    }
                });
            ui.add_space(6.0);
            if !may_change {
                ui.weak("You can look at this project but not change it.");
                return;
            }
            ui.horizontal_wrapped(|ui| {
                let (action, one, all) = if state == "on" {
                    (
                        "remove",
                        "Use published names",
                        format!("Use published names on {slides} slides"),
                    )
                } else {
                    (
                        "apply",
                        "Use clean names",
                        format!("Use clean names on {slides} slides"),
                    )
                };
                let b = if state == "on" {
                    egui::Button::new(one)
                } else {
                    crate::theme::primary_button(one)
                };
                if ui.add(b).clicked() {
                    pick = Some(Pick::Run(action, false));
                }
                if slides > 1 && ui.button(all).clicked() {
                    pick = Some(Pick::Run(action, true));
                }
            });
        });
    if !open {
        pick = Some(Pick::Close);
    }
    pick
}

#[cfg(test)]
mod tests {
    use super::*;
    use patina_core::KeyValue;

    #[test]
    fn unread_slides_of_the_same_dataset_and_stain_are_covered() {
        let slide = |id: &str, dataset: &str, stain: &str| Slide {
            id: id.into(),
            metadata: vec![KeyValue {
                source: format!("catalog:{dataset}"),
                key: "Stain".into(),
                value: stain.into(),
            }],
            ..Default::default()
        };
        let all = [
            slide("if-1", "orion-crc", "IF"),
            slide("if-2", "orion-crc", "IF"),
            slide("he", "orion-crc", "H&E"),
            slide("other", "htan-ohsu", "IF"),
        ];
        let m = patina_core::mapping::for_dataset("orion-crc", "2023.1").unwrap();
        let ids = covered(m, &all, &all[0]);
        assert_eq!(ids, ["if-1", "if-2"]);
    }
}
