//! Clean channel names: `channels.clean-names`, and the window that shows
//! what a dataset's mapping (see [`patina_core::mapping`]) changes before
//! anyone takes it, and the way back to the published names.
//!
//! A project can also have a mapping of its own, drafted by an agent or a
//! person for slides no shipped mapping knows (`mapping.*`, see
//! [`patina_core::mapping_draft`]). It goes through the same window: a draft
//! changes nothing until a person approves it there.

use std::sync::Arc;

use patina_api::{Command, Menu, Registry, Viewer};
use patina_core::mapping::{Applied, Mapping};
use patina_core::mapping_draft::{self, Draft, Seen, SeenSlide};
use patina_core::{ChannelInfo, Slide};
use serde_json::{Value, json};

/// How a slide stands with the mapping that knows its channels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// Published names on screen; clean ones can be had.
    Offered,
    /// Clean names on, from an older or different mapping.
    Update,
    /// A draft written in this project waits for a person.
    Draft,
    On,
}

impl State {
    pub fn name(self) -> &'static str {
        match self {
            State::Offered => "offered",
            State::Update => "update",
            State::Draft => "draft",
            State::On => "on",
        }
    }
}

/// The mapping for a slide whose file names its channels `published`, and
/// how the slide stands with it. The project's own comes before the one
/// Patina ships.
pub fn standing(published: &[ChannelInfo], slide: &Slide) -> Option<(State, Arc<Mapping>)> {
    let names: Vec<&str> = published.iter().map(|c| c.name.as_str()).collect();
    let on = Applied::of(slide);
    if let Some(d) = Draft::of(slide)
        && let Ok(m) = Mapping::read(&d.text)
        && m.knows(&names)
    {
        let taken = d.approved() && on == Some(m.for_names(&names).applied());
        return Some((if taken { State::On } else { State::Draft }, Arc::new(m)));
    }
    let m = patina_core::mapping::for_channels(&names)?;
    let state = match on {
        None => State::Offered,
        Some(a) if a == m.for_names(&names).applied() => State::On,
        Some(_) => State::Update,
    };
    Some((state, Arc::new(m.clone())))
}

/// The channel names of a project's slides: as stored with each, and as the
/// file says for the open one. Slides nobody has read yet have none.
pub fn seen(slides: &[Slide], open: &Slide, published: &[ChannelInfo]) -> Seen {
    let slides = slides
        .iter()
        .filter_map(|s| {
            let channels = if s.id == open.id {
                published.to_vec()
            } else if s.channel_names.is_empty() {
                return None;
            } else {
                let named = |n: &String| {
                    // The open file's record of the same channel is all
                    // there is to know about how it was stained.
                    let same = published.iter().find(|c| &c.name == n);
                    ChannelInfo {
                        name: n.clone(),
                        stain: same.and_then(|c| c.stain.clone()),
                        ..Default::default()
                    }
                };
                s.channel_names.iter().map(named).collect()
            };
            Some(SeenSlide {
                slide: s.name.clone(),
                channels,
            })
        })
        .collect();
    Seen { slides }
}

/// When a draft is written or approved, as RFC 3339.
pub fn clock() -> String {
    #[cfg(target_arch = "wasm32")]
    let secs = Some((js_sys::Date::now() / 1000.0) as i64);
    #[cfg(not(target_arch = "wasm32"))]
    let secs = patina_core::time::now_secs();
    secs.map(patina_core::time::rfc3339).unwrap_or_default()
}

/// The slides a draft is for: those with channels it knows, the open one
/// among them.
pub fn drafted(m: &Mapping, slides: &[Slide], open: &Slide) -> Vec<String> {
    slides
        .iter()
        .filter(|s| s.id == open.id || (!s.channel_names.is_empty() && m.knows(&s.channel_names)))
        .map(|s| s.id.clone())
        .collect()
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
                here.is_some() && stain(s) == here && m.for_slide(s).is_some()
            } else {
                s.channel_names.len() >= 3 && m.knows(&s.channel_names)
            }
        })
        .map(|s| s.id.clone())
        .collect()
}

/// What the mapping says, for people and agents to read before taking it.
pub fn preview(
    state: State,
    m: &Mapping,
    published: &[ChannelInfo],
    slides: usize,
    draft: Option<&Draft>,
) -> Value {
    let names: Vec<&str> = published.iter().map(|c| c.name.as_str()).collect();
    let report = draft
        .map(|d| mapping_draft::review(&d.text, None))
        .unwrap_or_default();
    let mut v = mapping_draft::sheet(m, &names, &report);
    v["state"] = state.name().into();
    v["slides"] = slides.into();
    if let Some(d) = draft {
        v["draft"] = json!({
            "by": d.by, "at": d.at,
            "approved_by": d.approved_by, "approved_at": d.approved_at,
        });
    }
    v
}

pub fn register(r: &mut Registry) {
    r.add(
        Command::with_args(
            "channels.clean-names",
            "Clean channel names",
            Menu::View,
            json!({"type": "object", "properties": {
                "action": {"type": "string", "enum": ["preview", "apply", "remove"], "description": "preview (default) shows what would change; apply takes the clean names, which approves a draft; remove goes back to the published ones. Only a person applies or removes"},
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
             shows and the sources. For slides Patina ships none for, the project's own mapping, \
             drafted with mapping.draft. The file and its own names never change.",
        ),
    );
    r.add(
        Command::with_args(
            "mapping.inspect",
            "Inspect channel names",
            Menu::View,
            json!({"type": "object", "properties": {}}),
            |v: &mut dyn Viewer, _: &Value| v.mapping("inspect", &Value::Null),
        )
        .needs_slide()
        .needs_project()
        .hidden()
        .describe(
            "The channel names of the project's slides, to draft a mapping from: each name with \
             how many slides have it, the marker it most likely is, what the open file records \
             about its antibody, and what to look at twice; the panels (sets of channels) and \
             their slides; and how a draft stands. Names and labels only, no pixels.",
        ),
    );
    r.add(
        Command::with_args(
            "mapping.draft",
            "Draft clean channel names",
            Menu::View,
            json!({"type": "object", "properties": {
                "text": {"type": "string", "description": "The whole mapping file (TOML, as docs/reference/mappings.md describes). Left out: returns one to start from, filled in from the marker list and the files, and saves nothing"},
                "dataset": {"type": "string", "description": "<id>@<version> to put in the starting draft"}
            }}),
            |v: &mut dyn Viewer, args: &Value| v.mapping("draft", args),
        )
        .needs_slide()
        .needs_project()
        .hidden()
        .describe(
            "Write a project's own mapping: clean names, dyes, antibodies, purposes and groups \
             for its channels. Without text it returns a starting draft. With text it checks it \
             and keeps it with the slides it knows, in place of an earlier draft. Cite a source \
             (a table, figure or page, with a link) on the row for every fact; what no source \
             supports goes in the row's question, for a person. A draft changes nothing on \
             screen until a person approves it in the Channel names window.",
        ),
    );
    r.add(
        Command::with_args(
            "mapping.check",
            "Check a channel name draft",
            Menu::View,
            json!({"type": "object", "properties": {
                "text": {"type": "string", "description": "A mapping file to check without saving it; the project's draft when left out"}
            }}),
            |v: &mut dyn Viewer, args: &Value| v.mapping("check", args),
        )
        .needs_slide()
        .needs_project()
        .hidden()
        .describe(
            "Check a mapping draft against the project's slides: names it does not cover, unknown \
             markers, two channels with one name, facts without a source, antibodies that differ \
             from the file's record. Lists what waits for a person.",
        ),
    );
    r.add(
        Command::with_args(
            "mapping.discard",
            "Discard a channel name draft",
            Menu::View,
            json!({"type": "object", "properties": {}}),
            |v: &mut dyn Viewer, _: &Value| v.mapping("discard", &Value::Null),
        )
        .needs_slide()
        .needs_project()
        .hidden()
        .describe(
            "Throw away the project's draft of clean channel names. Only a person does this. \
             Names already approved stay on the slides.",
        ),
    );
}

/// The window's buttons.
pub enum Pick {
    Close,
    /// Throw the draft away.
    Discard,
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
                } else if state == "draft" {
                    "A draft for you to review. Nothing changes until you approve it. The file \
                     keeps its own names, and you can go back."
                } else {
                    "Clean names for this dataset. The file keeps its own, and you can go back."
                })
                .wrap(),
            );
            let open_rows = list(&p["channels"])
                .iter()
                .filter(|c| c["question"].is_string())
                .count();
            if let Some(by) = p["draft"]["by"].as_str() {
                let at: String = text(&p["draft"]["at"]).chars().take(10).collect();
                let mut line = format!("Drafted by {by}, {at}.");
                match text(&p["draft"]["approved_by"]) {
                    a if a.is_empty() => {}
                    a => line += &format!(" Approved by {a}."),
                }
                if open_rows > 0 {
                    line += &format!(
                        " {open_rows} {} not settled and {} the published name.",
                        if open_rows == 1 {
                            "channel is"
                        } else {
                            "channels are"
                        },
                        if open_rows == 1 { "keeps" } else { "keep" },
                    );
                }
                ui.weak(line);
            }
            let problems = list(&p["problems"]);
            if !problems.is_empty() {
                ui.colored_label(
                    ui.visuals().warn_fg_color,
                    "The draft has mistakes and cannot be approved yet:",
                );
                for q in &problems {
                    ui.add(egui::Label::new(text(q)).wrap());
                }
            }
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
                                if let Some(q) = c["question"].as_str() {
                                    ui.weak("not changed");
                                    ui.label("");
                                    ui.add(egui::Label::new(q).truncate()).on_hover_text(q);
                                    ui.end_row();
                                    continue;
                                }
                                ui.label(text(&c["label"])).on_hover_text(lines.join("\n"));
                                ui.label(text(&c["dye"]));
                                let shows = match text(&c["note"]) {
                                    n if n.is_empty() => text(&c["shows"]),
                                    n => format!("Note: {n}"),
                                };
                                ui.add(egui::Label::new(shows).truncate())
                                    .on_hover_text(lines.join("\n"));
                                ui.end_row();
                            }
                        });
                    ui.add_space(8.0);
                    if !list(&p["groups"]).is_empty() {
                        ui.strong("Views");
                    }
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
                        match text(&s["url"]) {
                            u if u.is_empty() => ui.label(text(&s["text"])),
                            u => ui.hyperlink_to(text(&s["text"]), u),
                        };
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
                } else if state == "draft" {
                    (
                        "apply",
                        "Approve for this slide",
                        format!("Approve for {slides} slides"),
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
                let ready = state != "draft" || problems.is_empty();
                if state == "draft" && ui.button("Discard draft").clicked() {
                    pick = Some(Pick::Discard);
                }
                if ui.add_enabled(ready, b).clicked() {
                    pick = Some(Pick::Run(action, false));
                }
                if slides > 1 && ui.add_enabled(ready, egui::Button::new(all)).clicked() {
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
