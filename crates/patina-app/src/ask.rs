//! An agent asks before it moves the person's screen, and before it does
//! what Undo can't take back (rules AI-4 and AI-6 in `docs/design.md`). Its
//! call waits, and a small card says what it wants.
//!
//! - While Follow is off, for a call that opens a slide or goes to another
//!   place: **Go there** lets it do that once, **Keep following** turns
//!   Follow on, and **Stay here** refuses.
//! - Whether Follow is on or off, for a call that is [`permanent`]: a button
//!   that says what it does, and one that refuses.
//!
//! The agent's call then returns what came of it. The page around the
//! browser build draws the same card in HTML, from `ask` in its page state,
//! and answers with `notes.let-move`.

use egui::{Align2, RichText};
use serde_json::{Value, json};

use crate::nav::Mode;
use crate::notes::{AI, badge};

/// How long the agent's call waits for an answer, in seconds. Most MCP
/// clients give a call at least a minute.
pub const WAIT: f64 = 50.0;
/// After **Go there**, what the agent does within this many seconds is part
/// of getting there: opening a project, then its slide, then the region.
pub const ARRIVE: f64 = 5.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    Go,
    Follow,
    Stay,
}

impl Answer {
    pub const NAMES: [&'static str; 3] = ["go", "follow", "stay"];

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "go" => Self::Go,
            "follow" => Self::Follow,
            "stay" => Self::Stay,
            _ => return None,
        })
    }
}

/// What the agent wants to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Wish {
    /// Move the screen: what for, after "wants to".
    Move(String),
    /// Do something that Undo can't take back.
    Permanent(Permanent),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Permanent {
    /// What, after "wants to".
    pub what: String,
    /// What else to know before saying yes.
    pub note: String,
    /// The button that lets it, and the one that doesn't.
    pub yes: &'static str,
    pub no: &'static str,
}

/// The question on screen.
#[derive(Debug, Clone)]
pub struct Ask {
    pub id: u64,
    pub agent: String,
    pub wish: Wish,
    pub answer: Option<Answer>,
}

impl Ask {
    fn what(&self) -> &str {
        match &self.wish {
            Wish::Move(what) => what,
            Wish::Permanent(p) => &p.what,
        }
    }

    fn note(&self) -> &str {
        match &self.wish {
            Wish::Move(_) => "",
            Wish::Permanent(p) => &p.note,
        }
    }

    /// The answers the card offers, each with its button and tooltip.
    pub fn buttons(&self) -> Vec<(Answer, &'static str, &'static str)> {
        match &self.wish {
            Wish::Move(_) => vec![
                (Answer::Go, "Go there", "Let it do this once"),
                (
                    Answer::Follow,
                    "Keep following",
                    "Let it move your screen from now on. Follow in the Notes panel turns this off.",
                ),
                (
                    Answer::Stay,
                    "Stay here",
                    "Nothing moves, and it is told so",
                ),
            ],
            Wish::Permanent(p) => vec![
                (Answer::Go, p.yes, "Let it do this once"),
                (Answer::Stay, p.no, "Nothing changes, and it is told so"),
            ],
        }
    }

    pub fn page_json(&self) -> Value {
        let buttons = self.buttons().into_iter().map(|(a, label, hint)| {
            let a = match a {
                Answer::Go => "go",
                Answer::Follow => "follow",
                Answer::Stay => "stay",
            };
            json!({ "answer": a, "label": label, "hint": hint })
        });
        json!({
            "id": self.id,
            "agent": self.agent,
            "what": self.what(),
            "note": self.note(),
            "buttons": buttons.collect::<Vec<_>>(),
        })
    }
}

/// Commands that write a file, and what the card calls it. They ask only
/// when the agent names the file: without a path the person picks one, or
/// the text goes back in the reply.
pub const EXPORTS: &[(&str, &str)] = &[
    ("anatomy.export", "the anatomy outlines"),
    ("anatomy.export-volumes", "the anatomy volumes"),
    ("clinical.export", "the patients and their data"),
    ("detections.export-csv", "the measurements"),
    ("detections.export-geojson", "the detections"),
    ("features.export", "the features"),
    ("figure.export", "the figure"),
    ("file.export-annotations", "the annotations"),
    ("file.export-notes", "the agent notes"),
    ("multiplex.export-counts", "the phenotype counts"),
    ("multiplex.export-positivity", "every cell's marker calls"),
    ("multiplex.save-gating", "the gating"),
    ("predictions.export", "the prediction layer"),
    ("project.export", "the project"),
    ("registration.export", "a registration"),
    ("registration.picture", "a picture of a registration"),
    ("review.export", "the review decisions"),
    ("spatial.export", "the distances between cells"),
    ("spatial.export-groups", "the neighbourhood groups"),
    ("study.export", "the study's results"),
    ("trident.export-outlines", "the tissue outlines"),
];

/// Commands that take away what neither Undo nor the trash brings back, or,
/// for a slide's cells, Undo only until the slide is closed.
pub const DELETES: &[&str] = &[
    "classify.delete",
    "density.remove",
    "detections.clear",
    "figure.remove",
    "registration.delete",
    "registration.remove-check-point",
    "registration.remove-landmark",
];

/// Commands that send slides to another computer, which nothing takes back.
pub const SENDS: &[&str] = &["cluster.run"];

/// Whether what command `id` does can't be taken back, so that an agent has
/// to ask first. `a_new_command_is_undoable_or_asks` finds one that belongs
/// here by its name.
pub fn permanent(id: &str) -> bool {
    DELETES.contains(&id) || SENDS.contains(&id) || EXPORTS.iter().any(|(e, _)| *e == id)
}

/// The question about writing `what` to `path`, and to `also`.
pub fn export(what: &str, path: &str, also: Option<&str>) -> Permanent {
    let (folder, name) = match path.rfind(['/', '\\']) {
        Some(i) => (&path[..i], &path[i + 1..]),
        None => ("", path),
    };
    let mut note = match folder {
        "" => String::new(),
        f => format!("In the folder {}.", quoted(f)),
    };
    let mut add = |s: &str| {
        if !note.is_empty() {
            note.push(' ');
        }
        note.push_str(s);
    };
    if let Some(also) = also {
        add(&format!("It also writes {}.", quoted(also)));
    }
    let there = |p: &str| std::path::Path::new(p).exists();
    if there(path) || also.is_some_and(there) {
        add("It replaces the file that is there now.");
    }
    Permanent {
        what: format!("write {what} to the file {}", quoted(name)),
        note,
        yes: "Write the file",
        no: "Don't write it",
    }
}

/// The question about deleting something.
pub fn delete(what: String, yes: &'static str, no: &'static str) -> Permanent {
    Permanent {
        what,
        note: "This can't be undone.".into(),
        yes,
        no,
    }
}

/// A name as the card quotes it: one line, not too long. It may come from
/// the agent.
pub fn quoted(name: &str) -> String {
    const MOST: usize = 60;
    let clean: String = name
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let mut short: String = clean.trim().chars().take(MOST).collect();
    if clean.trim().chars().count() > MOST {
        short.push('…');
    }
    format!("“{short}”")
}

/// What command `id` would do to the screen, in the person's words. `slide`
/// gives a project slide's name from its id. `None` for moves within the
/// slide on screen: those show as a box and are not worth a question.
pub fn what(
    id: &str,
    label: &str,
    args: &Value,
    slide: impl Fn(&str) -> Option<String>,
) -> Option<String> {
    let text = |k: &str| args[k].as_str().filter(|s| !s.trim().is_empty());
    let named = |what: &str, name: Option<&str>| match name {
        Some(n) => format!("{what} {}", quoted(n)),
        None => what.to_owned(),
    };
    let slide_name = || text("slide").map(|s| slide(s).unwrap_or_else(|| s.to_owned()));
    Some(match id {
        "view.mode" => {
            let mode = text("mode").and_then(Mode::parse);
            format!("switch to {}", mode.map_or("another task", Mode::label))
        }
        _ if id.starts_with("view.") => return None,
        "compare.view"
        | "compare.nudge"
        | "compare.select-pane"
        | "compare.link"
        | "compare.link-screen"
        | "compare.link-physical"
        | "compare.link-offset"
        | "compare.link-registered"
        | "series.slice"
        | "series.zoom"
        | "series.show-mark"
        | "review.show-item" => return None,
        "project.open-slide" => named("open the slide", slide_name().as_deref()),
        "compare.open" if args["pane"].as_u64() == Some(0) => {
            named("open the slide", slide_name().as_deref())
        }
        "compare.open" => format!(
            "{} beside your slide",
            named("show", slide_name().as_deref())
        ),
        "file.open-path" | "file.open-xenium" | "file.open-visium-hd" => {
            let file = text("target")
                .or(text("path"))
                .map(|t| t.trim_end_matches(['/', '\\']));
            named("open", file.and_then(|t| t.rsplit(['/', '\\']).next()))
        }
        "file.demo" | "file.demo-multiplex" => "open a demo slide".into(),
        "catalog.open" => "open a slide from the Catalog".into(),
        "catalog.section" | "catalog.next-section" | "catalog.previous-section" => {
            "go to another section of the stack".into()
        }
        "series.open" => "open a scan".into(),
        "project.open" | "server.open-project" => "open another project".into(),
        "project.new" | "server.new-project" => named("start the project", text("name")),
        "project.close" => "close your project".into(),
        "library.open" => "open the slide library".into(),
        "go.home" => "go to Home".into(),
        "go.projects" | "project.browser" | "project.filter" => "go to Projects".into(),
        "go.catalog" | "catalog.browse" => "go to the Catalog".into(),
        "go.work" => "go to Work".into(),
        "go.viewer" => "go to the Viewer".into(),
        "go.back" => "go back".into(),
        "go.forward" => "go forward".into(),
        _ => named("use", Some(label.trim_end_matches('…'))),
    })
}

/// What the agent hears when the person chose to stay, or (`None`) did not
/// answer in time.
pub fn stayed(answer: Option<Answer>) -> Value {
    let (answer, why) = match answer {
        Some(_) => (
            Value::from("stay"),
            "The person chose to stay where they are, so nothing moved. Don't ask for this again unless they want it.",
        ),
        None => (
            Value::Null,
            "The person didn't answer in time, so nothing moved and the question is gone from their screen. Ask them in your chat before you try again.",
        ),
    };
    json!({ "moved": false, "answer": answer, "why": format!("{why} Your other calls still act on the slide that is open now.") })
}

/// What the agent hears when the person said no to something permanent, or
/// (`None`) did not answer in time.
pub fn refused(answer: Option<Answer>) -> Value {
    let (answer, why) = match answer {
        Some(_) => (
            Value::from("no"),
            "The person said no, so nothing was done. Don't ask for this again unless they want it.",
        ),
        None => (
            Value::Null,
            "The person didn't answer in time, so nothing was done and the question is gone from their screen. Ask them in your chat before you try again.",
        ),
    };
    json!({ "done": false, "answer": answer, "why": why })
}

/// The card, in the top middle of the window. The answer, once pressed.
pub fn card(ctx: &egui::Context, ask: &Ask) -> Option<Answer> {
    let mut answer = None;
    egui::Area::new(egui::Id::unique("agent-ask"))
        .anchor(Align2::CENTER_TOP, [0.0, 96.0])
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            egui::Frame::popup(ui.style())
                .stroke(egui::Stroke::new(1.0, AI))
                .inner_margin(12)
                .show(ui, |ui| {
                    ui.set_max_width(420.0);
                    ui.horizontal_wrapped(|ui| {
                        badge(ui, "AI", AI);
                        ui.label(RichText::new(&ask.agent).strong());
                        ui.label(format!("wants to {}", ask.what()));
                    });
                    if !ask.note().is_empty() {
                        ui.add_space(4.0);
                        ui.label(ask.note());
                    }
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        for (a, label, hint) in ask.buttons() {
                            if ui.button(label).on_hover_text(hint).clicked() {
                                answer = Some(a);
                            }
                        }
                    });
                });
        });
    answer
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A command that by its name deletes or exports something is one an
    /// agent asks about, or is listed here with the reason it need not.
    #[test]
    fn a_new_command_is_undoable_or_asks() {
        let undone = [
            "anatomy.remove",
            "channels.delete-view",
            "channels.save-view",
            "clinical.remove",
            "edit.delete",
            "features.remove",
            "multiplex.remove-gate",
            "multiplex.remove-phenotype",
            "objects.remove-point",
            "population.delete",
            "population.save",
            "predictions.remove",
            "cellsets.remove",
            "project.delete-dataset",
            "project.delete-tag",
            "project.remove-metadata",
            "project.remove-slides",
            "spatial.remove",
            "spatial.remove-groups",
        ];
        let nothing_lost = [
            // Empties the selection, not the cells.
            "selection.clear",
            // Only a person can.
            "cluster.remove",
            "mapping.discard",
            // Records a decision, or keeps answers.
            "review.mark-clear",
            "study.save",
        ];
        let registry = crate::extensions::registry();
        let ids: Vec<&str> = registry.commands().iter().map(|c| c.id).collect();
        let words = ["clear", "delete", "discard", "export", "remove", "save"];
        for id in &ids {
            let named = id.split(['.', '-']).any(|w| words.contains(&w));
            assert!(
                !named || permanent(id) || undone.contains(id) || nothing_lost.contains(id),
                "{id}: can Undo take it back? If not, add it to EXPORTS or DELETES"
            );
        }
        let listed = EXPORTS.iter().map(|(e, _)| e).chain(DELETES).chain(SENDS);
        for id in listed.chain(&undone).chain(&nothing_lost) {
            assert!(ids.contains(id), "there is no command {id}");
        }
    }

    #[test]
    fn the_card_says_where_a_file_goes_and_what_it_replaces() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.csv").to_string_lossy().into_owned();
        let p = export("the gating", &path, None);
        assert_eq!(p.what, "write the gating to the file “a.csv”");
        assert!(p.note.starts_with("In the folder “"), "{}", p.note);
        assert!(!p.note.contains("replaces"), "{}", p.note);
        std::fs::write(&path, "x").unwrap();
        let p = export("the gating", &path, None);
        assert!(p.note.ends_with("It replaces the file that is there now."));
    }

    #[test]
    fn the_card_says_what_and_which() {
        let name = |s: &str| (s == "7").then(|| "Case 12 HE".to_owned());
        let say = |id: &str, args: Value| what(id, "Next case…", &args, name);
        let open = say("project.open-slide", json!({ "slide": "7" }));
        assert_eq!(open.unwrap(), "open the slide “Case 12 HE”");
        let path = say("file.open-path", json!({ "target": "/data/a b.svs" }));
        assert_eq!(path.unwrap(), "open “a b.svs”");
        let mode = say("view.mode", json!({ "mode": "explore" }));
        assert_eq!(mode.unwrap(), "switch to Cells");
        let other = say("work.next-case", json!({}));
        assert_eq!(other.unwrap(), "use “Next case”");
        // Text from an agent stays short and on one line.
        let long = format!("a\n{}", "x".repeat(200));
        let new = say("project.new", json!({ "name": long })).unwrap();
        assert!(new.chars().count() < 90 && !new.contains('\n'), "{new}");
        // Moves within the slide show as a box instead.
        assert_eq!(say("view.set", json!({})), None);
        assert_eq!(say("view.fit", json!({})), None);
    }
}
