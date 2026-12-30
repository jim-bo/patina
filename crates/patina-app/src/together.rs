//! Working on a server's project with other people: who can be mentioned in
//! a note, the box that notes and replies are written in, and reading a
//! project independently (see `docs/notes.md` and `docs/server.md`).

use egui::text::{CCursor, CCursorRange};
use patina_api::{Command, Extension, Menu, Registry, Viewer};
use patina_remote::{Person, Reading, ServerStore};
use serde_json::{Value, json};

use crate::loader::Job;
use crate::project::Session;

/// What the server says about the people on the open project.
#[derive(Default)]
pub struct Together {
    /// Everyone but the person at the window.
    pub people: Vec<Person>,
    me: String,
    reading: Option<Reading>,
    /// The slide it was read for.
    slide: Option<String>,
    job: Option<Job<Loaded>>,
    /// The question whether they have finished, while it is up.
    sure: bool,
    /// The Share dialog, while it is open.
    pub share: Option<crate::share_ui::ShareBox>,
}

impl Together {
    /// What the Share dialog has learnt.
    pub fn learn(&mut self, me: &str, all: Vec<Person>, reading: Option<Reading>) {
        self.me = me.to_owned();
        self.people = all;
        self.people.retain(|p| p.login != me);
        self.reading = reading;
    }
}

type Loaded = (Option<Vec<Person>>, Option<Reading>);

fn load(s: &ServerStore, project: &str) -> Loaded {
    // Older servers know neither, and nothing is said then.
    let people = s.sharing(project).ok().map(|s| s.people());
    (people, s.reading(project).ok())
}

/// Read it when a slide opens, and again when its annotations or notes
/// changed elsewhere (`changed`), which finishing it does too.
pub fn sync(p: &mut Session, ctx: &egui::Context, changed: bool) {
    let t = &mut p.together;
    if let Some(job) = &mut t.job {
        let Some((people, reading)) = job.take() else {
            return;
        };
        t.job = None;
        if let Some(mut all) = people {
            all.retain(|p| p.login != t.me);
            t.people = all;
        }
        t.reading = reading;
        return;
    }
    // The page around the browser build does this itself.
    if cfg!(target_arch = "wasm32") {
        return;
    }
    let (Some(server), Some(open)) = (&p.server, &p.open) else {
        return;
    };
    let reads = t.reading.as_ref().is_some_and(|r| r.on);
    if server.is_anonymous() || (t.slide.as_ref() == Some(&open.slide) && !(changed && reads)) {
        return;
    }
    t.slide = Some(open.slide.clone());
    t.me = server.login_name().to_owned();
    let (server, project) = (server.clone(), p.id.clone());
    t.job = Some(Job::spawn(ctx, move || load(&server, &project)));
}

// ---- reading independently ----

/// "Ann Archer", "Ann Archer and Ben Boyd", "Ann, Ben and Cem".
fn listed(names: &[&str]) -> String {
    match names {
        [] => String::new(),
        [one] => (*one).to_owned(),
        [most @ .., last] => format!("{} and {last}", most.join(", ")),
    }
}

/// How the person stands on the open slide of a project they read
/// independently: whether they have finished it, and who else has.
struct Standing {
    done: bool,
    /// "Ann Archer and Ben Boyd have", or empty.
    others: String,
}

fn standing(p: &Session) -> Option<Standing> {
    let t = &p.together;
    let r = t.reading.as_ref().filter(|r| r.on && r.reads)?;
    let by = r.finished.get(&p.open.as_ref()?.slide);
    let by = by.map_or(&[][..], |v| v.as_slice());
    let others: Vec<&str> = by
        .iter()
        .filter(|f| f.user.login != t.me)
        .map(|f| f.user.name())
        .collect();
    let have = if others.len() == 1 { "has" } else { "have" };
    Some(Standing {
        done: by.iter().any(|f| f.user.login == t.me),
        others: match others.len() {
            0 => String::new(),
            _ => format!("{} {have}", listed(&others)),
        },
    })
}

/// That others' work is hidden, or that it no longer is, with the button to
/// finish the slide. Nothing in a project that isn't read independently.
pub fn reading_row(ui: &mut egui::Ui, p: &Session, pending: &mut Vec<(&'static str, Value)>) {
    let Some(s) = standing(p) else { return };
    let (title, text) = match (s.done, s.others.as_str()) {
        (true, "") => (
            "You have finished this slide.",
            "When someone else has too, you will see each other's outlines and notes.".to_owned(),
        ),
        (true, o) => (
            "You have finished this slide.",
            format!("{o} too, so you see each other's outlines and notes."),
        ),
        (false, o) => (
            "You are reading independently.",
            format!(
                "What others outline and write on this slide is hidden until you finish.{}",
                if o.is_empty() {
                    String::new()
                } else {
                    format!(" {o} finished.")
                }
            ),
        ),
    };
    ui.label(egui::RichText::new(title).strong());
    ui.label(text);
    if !s.done && ui.button("I've finished this slide").clicked() {
        pending.push(("project.finish-reading", json!({})));
    }
    ui.add_space(8.0);
}

/// Say that the open slide is finished, or, unless they are `sure`, ask
/// first. True once it is said.
pub fn finish(p: &mut Session, sure: bool) -> Result<bool, String> {
    let s = standing(p).ok_or("this project isn't read independently")?;
    if s.done {
        return Err("you have finished this slide already".into());
    }
    if !sure {
        p.together.sure = true;
        return Ok(false);
    }
    let (Some(server), Some(open)) = (&p.server, &p.open) else {
        return Err("no slide of a project is open".into());
    };
    let now = server
        .finish_reading(&p.id, &open.slide)
        .map_err(|e| e.to_string())?;
    p.together.reading = Some(now);
    Ok(true)
}

/// Asks before a slide is finished, which can't be taken back.
pub fn dialog(ctx: &egui::Context, p: &mut Session, pending: &mut Vec<(&'static str, Value)>) {
    if !p.together.sure {
        return;
    }
    let mut close = crate::dialog::escape(ctx) || p.open.is_none();
    crate::dialog::window("Finished with this slide?", ctx)
        .resizable(false)
        .show(ctx, |ui| {
            ui.label("You will see the outlines and notes of everyone else who has finished, and they will see yours. This can't be taken back.");
            ui.label("You can still change your own outlines afterwards.");
            let row = egui::vec2(ui.available_width(), 32.0);
            let right = egui::Layout::right_to_left(egui::Align::Center);
            ui.allocate_ui_with_layout(row, right, |ui| {
                if ui.add(crate::theme::primary_button("I've finished")).clicked() {
                    pending.push(("project.finish-reading", json!({ "sure": true })));
                    close = true;
                }
                if ui.button("Keep reading").clicked() {
                    close = true;
                }
            });
        });
    if close {
        p.together.sure = false;
    }
}

pub struct TogetherCommands;

impl Extension for TogetherCommands {
    fn name(&self) -> &'static str {
        "together"
    }

    fn register(&self, r: &mut Registry) {
        r.add(
            Command::with_args("project.share", "Share project…", Menu::File, json!({"type": "object"}), |v, _| {
                if !v.by_person() {
                    return Err("only a person decides who can open a project".into());
                }
                v.request_project_dialog("share");
                Ok(Value::Null)
            })
            .needs_project()
            .describe("Show who can open the open project of a server, and share it with people and groups. A person only."),
        );
        r.add(
            Command::with_args(
                "project.finish-reading",
                "I've finished this slide…",
                Menu::Review,
                json!({"type": "object", "properties": {
                    "sure": {"type": "boolean", "description": "Finish it without asking first."}
                }}),
                |v: &mut dyn Viewer, args: &Value| v.finish_reading(args["sure"] == true),
            )
            .needs_slide()
            .needs_project()
            .describe("In a project read independently: the person has finished the open slide, so they and everyone else who has see each other's outlines and notes. It can't be taken back. A person only."),
        );
    }
}

// ---- writing a note ----

/// A note or reply being written.
#[derive(Default, Clone)]
pub struct Draft {
    pub text: String,
    /// The person the arrow keys are on.
    at: usize,
    /// The text for which the list of people was put away.
    dismissed: Option<String>,
    /// Put the cursor in the box when it is next drawn.
    focus: bool,
}

impl Draft {
    /// An empty one, for a box that opens because the person asked for it:
    /// what they type next goes there.
    pub fn asked_for() -> Self {
        Self {
            focus: true,
            ..Self::default()
        }
    }
}

/// What was asked of the box.
#[derive(Debug, PartialEq)]
pub enum Wrote {
    /// Send this, for these logins to see.
    Send(String, Vec<String>),
    Cancel,
}

/// What follows the @ being typed at the end of `before`.
fn asked(before: &str) -> Option<&str> {
    let (head, q) = before.rsplit_once('@')?;
    let starts = head
        .chars()
        .next_back()
        .is_none_or(|c| c.is_whitespace() || c == '(');
    (starts && !q.contains('\n') && q.chars().count() <= 40).then_some(q)
}

fn fits(p: &Person, q: &str) -> bool {
    let q = q.to_lowercase();
    let name = p.name();
    std::iter::once(p.login.as_str())
        .chain(std::iter::once(name))
        .chain(name.split_whitespace())
        .any(|w| w.to_lowercase().starts_with(&q))
}

/// The logins of whose name is still in the text: the longest first, so
/// that "@Ann Lee" is not also "@Ann".
fn mentioned(text: &str, people: &[Person]) -> Vec<String> {
    let mut by_length: Vec<&Person> = people.iter().collect();
    by_length.sort_by_key(|p| std::cmp::Reverse(p.name().len()));
    let mut rest = text.to_owned();
    let mut out = Vec::new();
    for p in by_length {
        let at = format!("@{}", p.name());
        if rest.contains(&at) {
            out.push(p.login.clone());
            rest = rest.replace(&at, "\n");
        }
    }
    out
}

/// How [`note_box`] reads.
pub struct NoteBox<'a> {
    pub label: &'a str,
    pub hint: &'a str,
    pub send: &'a str,
    /// What the note is about.
    pub about: &'a str,
    pub cancel: bool,
}

/// Where a note or a reply is written. Typing @ offers `people`; who is
/// picked gets the note in their Work.
pub fn note_box(
    ui: &mut egui::Ui,
    key: &str,
    d: &mut Draft,
    people: &[Person],
    say: &NoteBox<'_>,
) -> Option<Wrote> {
    use egui::{Key, Modifiers};
    const NONE: Modifiers = Modifiers::NONE;
    let id = egui::Id::unique(("note-box", key));
    let cursor = egui::TextEdit::load_state(ui.ctx(), id)
        .and_then(|s| s.cursor.char_range())
        .map_or(0, |r| r.primary.index.0);
    let before: String = d.text.chars().take(cursor).collect();
    let offered: Vec<&Person> = match asked(&before) {
        Some(q) if d.dismissed.as_ref() != Some(&d.text) => {
            people.iter().filter(|p| fits(p, q)).take(6).collect()
        }
        _ => Vec::new(),
    };
    d.at = d.at.min(offered.len().saturating_sub(1));
    let focused = ui.memory(|m| m.has_focus(id));
    let mut pick = None;
    let mut send = false;
    if focused {
        // Before the text takes them.
        ui.input_mut(|i| {
            if offered.is_empty() {
                send = i.consume_key(Modifiers::COMMAND, Key::Enter);
                return;
            }
            let n = offered.len();
            if i.consume_key(NONE, Key::ArrowDown) {
                d.at = (d.at + 1) % n;
            }
            if i.consume_key(NONE, Key::ArrowUp) {
                d.at = (d.at + n - 1) % n;
            }
            if i.consume_key(NONE, Key::Enter) || i.consume_key(NONE, Key::Tab) {
                pick = Some(d.at);
            }
            if i.consume_key(NONE, Key::Escape) {
                d.dismissed = Some(d.text.clone());
            }
        });
    }
    let hint = match people.is_empty() {
        true => say.hint.to_owned(),
        false => format!("{}, @ to mention someone", say.hint),
    };
    let edit = ui.add(
        egui::TextEdit::multiline(&mut d.text)
            .id(id)
            .desired_rows(2)
            .desired_width(f32::INFINITY)
            // Tab picks a person while some are offered.
            .lock_focus(!offered.is_empty())
            .hint_text(hint),
    );
    if std::mem::take(&mut d.focus) {
        edit.request_focus();
    }
    edit.accessible_name(say.label);
    if !offered.is_empty() {
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.set_width(ui.available_width());
            for (i, p) in offered.iter().enumerate() {
                if ui.selectable_label(i == d.at, p.name()).clicked() {
                    pick = Some(i);
                }
            }
        });
    }
    if let Some(p) = pick.and_then(|i| offered.get(i)) {
        let after: String = d.text.chars().skip(cursor).collect();
        let head = before.rsplit_once('@').map_or("", |(h, _)| h);
        let start = format!("{head}@{} ", p.name());
        let mut st = egui::TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
        let end = CCursor::new(start.chars().count());
        st.cursor.set_char_range(Some(CCursorRange::one(end)));
        egui::TextEdit::store_state(ui.ctx(), id, st);
        d.text = start + &after;
        d.at = 0;
        ui.memory_mut(|m| m.request_focus(id));
    }
    let mut out = None;
    let ready = !d.text.trim().is_empty();
    if !say.about.is_empty() {
        ui.label(egui::RichText::new(say.about).small().weak());
    }
    ui.horizontal(|ui| {
        send |= ui.add_enabled(ready, egui::Button::new(say.send)).clicked();
        if say.cancel && ui.button("Cancel").clicked() {
            out = Some(Wrote::Cancel);
        }
    });
    if send && ready {
        out = Some(Wrote::Send(
            d.text.trim().to_owned(),
            mentioned(&d.text, people),
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn person(login: &str, name: &str) -> Person {
        Person {
            login: login.into(),
            display_name: name.into(),
        }
    }

    #[test]
    fn an_at_sign_asks_for_people() {
        assert_eq!(asked("See @an"), Some("an"));
        assert_eq!(asked("(@"), Some(""));
        assert_eq!(asked("me@example"), None);
        assert_eq!(asked("@ann\nnext"), None);
        assert_eq!(asked("nobody"), None);
        let p = person("alee", "Ann Lee");
        for q in ["", "ann", "LEE", "al", "Ann L"] {
            assert!(fits(&p, q), "{q}");
        }
        assert!(!fits(&p, "nn"));
    }

    #[test]
    fn who_is_still_in_the_text_is_mentioned() {
        let people = [
            person("ann", "Ann"),
            person("alee", "Ann Lee"),
            person("bo", ""),
        ];
        assert_eq!(mentioned("@Ann Lee see this", &people), ["alee"]);
        assert_eq!(
            mentioned("@Ann Lee and @Ann, @bo", &people),
            ["alee", "ann", "bo"]
        );
        assert!(mentioned("Ann Lee said so", &people).is_empty());
    }

    #[test]
    fn names_are_listed_in_words() {
        assert_eq!(listed(&["Ann"]), "Ann");
        assert_eq!(listed(&["Ann", "Ben", "Cem"]), "Ann, Ben and Cem");
    }
}
