//! An agent asks before it moves the person's screen (rules AI-4 and AI-6
//! in `docs/design.md`). While Follow is off, a call that opens a slide or
//! goes to another place waits, and a small card says what the agent wants:
//! **Go there** lets it do that once, **Keep following** turns Follow on,
//! and **Stay here** refuses. The agent's call then returns what came of it.
//! The page around the browser build draws the same card in HTML, from
//! `ask` in its page state, and answers with `notes.let-move`.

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

/// The question on screen.
#[derive(Debug, Clone)]
pub struct Ask {
    pub id: u64,
    pub agent: String,
    /// What it wants, after "wants to".
    pub what: String,
    pub answer: Option<Answer>,
}

impl Ask {
    pub fn page_json(&self) -> Value {
        json!({ "id": self.id, "agent": self.agent, "what": self.what })
    }
}

/// A name as the card quotes it: one line, not too long. It may come from
/// the agent.
fn quoted(name: &str) -> String {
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
        "file.open-path" => {
            let file = text("target").map(|t| t.trim_end_matches(['/', '\\']));
            named("open", file.and_then(|t| t.rsplit(['/', '\\']).next()))
        }
        "file.demo" | "file.demo-multiplex" => "open a demo slide".into(),
        "catalog.open" => "open a slide from the Catalog".into(),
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
                        ui.label(format!("wants to {}", ask.what));
                    });
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        let buttons = [
                            (Answer::Go, "Go there", "Let it do this once"),
                            (
                                Answer::Follow,
                                "Keep following",
                                "Let it move your screen from now on. Follow in the Notes panel turns this off.",
                            ),
                            (Answer::Stay, "Stay here", "Nothing moves, and it is told so"),
                        ];
                        for (a, label, hint) in buttons {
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
