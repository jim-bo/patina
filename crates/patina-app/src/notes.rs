//! Agent notes in the app (Phase 15, N1; see `docs/notes.md`): the
//! `notes.*` commands, the Notes panel on the right, and the pins, outlines
//! and the agent's focus box on the canvas.
//!
//! An agent posts notes with the commands (so they are MCP tools on
//! `patina-desktop` and through the viewer relay on `patina-server`); a
//! person reads them in the panel, answers questions and accepts or
//! rejects findings. A project slide's notes are saved with the slide in
//! the project; elsewhere they last until the slide is closed.

use crate::ask::{Answer, Ask};
use crate::together::{Draft, NoteBox, Wrote, note_box};
use patina_api::{Command, Extension, Layer, Menu, Registry, Viewer};
use patina_core::notes::{
    self, Anchor, AnchorArg, Applied, Author, Confidence, Control, Decision, Kind, NoteSet, Op,
    Post, SessionStatus,
};
use serde_json::{Value, json};

/// A slide's notes as the app keeps them.
#[derive(Default)]
pub struct Notes {
    pub set: NoteSet,
    /// Why the notes are not saved, when they are not.
    pub unsaved: Option<String>,
    /// Where the agent is looking now.
    pub focus: Option<Focus>,
    /// The name the agent gave in `notes.start`, for its later notes.
    pub agent_name: Option<String>,
    /// Goes up on every change.
    pub generation: u64,
    /// The panel has been opened for this slide's first agent note.
    pub shown: bool,
    /// Where the agent has looked on this slide while taking notes, oldest
    /// first (not saved).
    pub trail: Vec<[f64; 4]>,
    /// Draw the trail on the slide.
    pub show_trail: bool,
    /// The note whose pin was pressed last, with a number that goes up on
    /// every press, for the page around the browser's canvas.
    pub picked: Option<(String, u64)>,
    /// On a server, everywhere agents have looked, by the finest zoom:
    /// drawn with the trail.
    pub looked: Option<Looked>,
    pub ui: PanelUi,
}

/// Where agents have looked on a server's slide.
pub struct Looked {
    image: egui::ColorImage,
    texture: Option<egui::TextureHandle>,
    /// The slide area the image covers, in level-0 pixels.
    size: [f64; 2],
}

/// Cells along the slide's long edge in [`Looked`].
pub const LOOKED_CELLS: usize = 256;

/// How finely a cell was seen: (at most this many µm per pixel, how strong
/// the shade is, in words). Writing can be read from about 4 µm per pixel.
pub const LOOKED_STEPS: [(f64, f32, &str); 3] = [
    (4.0, 0.55, "4 µm per pixel or finer"),
    (16.0, 0.38, "4 to 16"),
    (f64::INFINITY, 0.22, "coarser"),
];

impl Looked {
    /// From the server's `views?grid=` reply. Where the slide's pixel size
    /// is not known, 0.5 µm is assumed. `None` when nobody has looked.
    pub fn from_views(v: &Value) -> Option<Self> {
        let g = &v["grid"];
        let (cols, rows) = (g["cols"].as_u64()? as usize, g["rows"].as_u64()? as usize);
        let cells = g["downsample"].as_array()?;
        let (w, h) = (
            v["slide"]["width"].as_f64()?,
            v["slide"]["height"].as_f64()?,
        );
        if cells.len() != cols * rows || cells.iter().all(Value::is_null) {
            return None;
        }
        let um = v["scan_um_per_px"].as_f64().unwrap_or(0.5);
        let shade = |c: &Value| {
            let Some(ds) = c.as_f64() else {
                return egui::Color32::TRANSPARENT;
            };
            let strength = LOOKED_STEPS
                .iter()
                .find(|s| ds * um <= s.0 * 1.001)
                .map_or(0.0, |s| s.1);
            AI.gamma_multiply(strength)
        };
        let cell = (w.max(h) / LOOKED_CELLS as f64).max(1.0);
        Some(Self {
            image: egui::ColorImage::new([cols, rows], cells.iter().map(shade).collect()),
            texture: None,
            size: [cols as f64 * cell, rows as f64 * cell],
        })
    }
}

/// The most regions a trail keeps.
const TRAIL_MAX: usize = 500;

/// Longest a `notes_wait` or `notes_ask` waits, in seconds: under the
/// viewer relay's two-minute limit on one call.
pub const WAIT_MAX: f64 = 100.0;
/// What they wait without a `timeout`.
pub const WAIT_DEFAULT: f64 = 50.0;

/// The agent's live focus box.
pub struct Focus {
    pub rect: [f64; 4],
    pub label: String,
    /// Canvas time when first drawn; the box fades 10 s later.
    pub since: Option<f64>,
}

/// Seconds a focus box stays before it fades.
pub const FOCUS_SECS: f64 = 10.0;

enum Sent {
    Note,
    Reply,
}

#[derive(Default)]
pub struct PanelUi {
    /// Reply text being typed, by question id.
    pub replies: std::collections::HashMap<String, String>,
    /// The note being written, and the reply, with the note it answers.
    writing: Draft,
    replying: Option<(String, Draft)>,
    /// What was sent and the notes' generation then: the words go once they
    /// are kept, and stay when they could not be.
    sent: Option<(Sent, u64)>,
    /// Resolved notes that were opened again to read.
    opened: std::collections::HashSet<String>,
    /// The note to bring into view in the panel.
    scroll_to: Option<String>,
    /// The finding being amended and its text so far.
    pub amending: Option<(String, String)>,
    /// What was left unsent on the slide before has been put back.
    drafts_back: bool,
}

/// What a person has written on a slide and not sent.
#[derive(Default, Clone)]
pub struct Unsent {
    replies: std::collections::HashMap<String, String>,
    writing: Draft,
    replying: Option<(String, Draft)>,
    amending: Option<(String, String)>,
}

/// Unsent text of the slides that were open, by whose it is and on which.
pub type UnsentBySlide = std::collections::HashMap<(String, String), Unsent>;

impl Notes {
    fn unsent(&self) -> Option<Unsent> {
        let ui = &self.ui;
        // What was sent goes from the box when that is drawn next.
        let kept = |k: fn(&Sent) -> bool| {
            let sent = ui.sent.as_ref();
            sent.is_some_and(|(what, at)| k(what) && *at != self.generation)
        };
        let mut u = Unsent {
            replies: ui.replies.clone(),
            writing: ui.writing.clone(),
            replying: ui.replying.clone(),
            amending: ui.amending.clone(),
        };
        u.replies.retain(|_, t| !t.trim().is_empty());
        if kept(|s| matches!(s, Sent::Note)) {
            u.writing = Draft::default();
        }
        if kept(|s| matches!(s, Sent::Reply)) {
            u.replying = None;
        }
        u.replying.take_if(|(_, d)| d.text.trim().is_empty());
        let any = !u.writing.text.trim().is_empty()
            || u.replying.is_some()
            || u.amending.is_some()
            || !u.replies.is_empty();
        any.then_some(u)
    }

    /// Keep what is being written on the slide `on`, for when it is opened
    /// again; just opened, it gets back what was left there.
    pub fn keep_unsent(&mut self, on: (String, String), all: &mut UnsentBySlide) {
        if !std::mem::replace(&mut self.ui.drafts_back, true)
            && let Some(u) = all.get(&on)
            && self.unsent().is_none()
        {
            let u = u.clone();
            self.ui.replies = u.replies;
            self.ui.writing = u.writing;
            self.ui.replying = u.replying;
            self.ui.amending = u.amending;
        }
        match self.unsent() {
            Some(u) => all.insert(on, u),
            None => all.remove(&on),
        };
    }
}

/// How a change to the notes went where the project keeps them.
pub enum Stored {
    /// Made and saved: what it made, and the notes as they now stand.
    Saved(Applied, String),
    /// Nowhere keeps notes for this slide; the reason, for the person.
    NotKept(String),
    /// The change was refused, or could not be saved.
    Failed(String),
}

/// What the app gives this file.
pub trait NotesHost: Viewer {
    fn notes_slot(&mut self) -> Option<&mut Notes>;
    fn notes_ref(&self) -> Option<&Notes>;
    /// Make one change where the open slide's project keeps its notes (on
    /// a server, the server makes it).
    fn store_notes(&mut self, op: &Op, who: &Author, now: Option<String>) -> Stored;
    /// The visible slide region `[x0, y0, x1, y1]` and the zoom.
    fn visible_region(&self) -> Option<([f64; 4], f64)>;
    /// The account an agent's notes in this window are recorded under,
    /// whoever is acting now.
    fn agent_user(&self) -> String;
    /// Whether an agent's view changes move the person's view.
    fn follow(&self) -> bool;
    fn set_follow(&mut self, on: bool);
    /// The agent's question whether it may move the screen, while one is up.
    fn ask_slot(&mut self) -> &mut Option<Ask>;
    /// Add an annotation as `objects.add` does; its id.
    fn add_annotation(&mut self, args: &Value) -> Result<String, String>;
    /// Everywhere agents have looked on the open slide, when it is on a
    /// server, which keeps that ([`Looked::from_views`]).
    fn agent_views(&self) -> Result<Option<Value>, String> {
        Ok(None)
    }
    /// Open a file dialog for `kind`: "export-notes" or "import-notes".
    fn request_notes_file(&mut self, kind: &'static str);
}

fn author<H: NotesHost + ?Sized>(h: &H) -> Author {
    let user = h.actor();
    if h.by_person() {
        Author {
            name: user.clone(),
            by_person: true,
            user,
            source: "person".into(),
        }
    } else {
        let name = h
            .notes_ref()
            .and_then(|n| n.agent_name.clone())
            .unwrap_or_else(|| "agent".into());
        Author {
            name,
            by_person: false,
            user,
            source: "mcp".into(),
        }
    }
}

fn mpp<H: NotesHost + ?Sized>(h: &H) -> Option<f64> {
    h.slide_info().and_then(|i| i.microns_per_pixel)
}

/// Resolve an `anchor` argument against the open slide.
fn anchor<H: NotesHost + ?Sized>(h: &H, v: &Value) -> Result<Option<Anchor>, String> {
    if v.is_null() {
        return Ok(None);
    }
    let bounds_of = |ids: &[String]| -> Result<[f64; 4], String> {
        let set = h.annotations().ok_or("no slide open")?;
        let mut r = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
        for id in ids {
            let a = set
                .get(id)
                .ok_or_else(|| format!("anchor: no annotation {id} on this slide"))?;
            let b = a.shape.bounds();
            r = [
                r[0].min(b[0]),
                r[1].min(b[1]),
                r[2].max(b[2]),
                r[3].max(b[3]),
            ];
        }
        Ok(r)
    };
    Ok(Some(match notes::parse_anchor(v)? {
        AnchorArg::Exact(a) => a,
        AnchorArg::View => {
            let (rect, zoom) = h.visible_region().ok_or("anchor: no view yet")?;
            Anchor::View { rect, zoom }
        }
        AnchorArg::Selection => {
            let ids: Vec<String> = h
                .annotations()
                .map(|a| a.selected_ids().to_vec())
                .unwrap_or_default();
            if ids.is_empty() {
                return Err("anchor: nothing is selected".into());
            }
            let rect = bounds_of(&ids)?;
            Anchor::Annotations { ids, rect }
        }
        AnchorArg::Annotations(ids) => {
            let rect = bounds_of(&ids)?;
            Anchor::Annotations { ids, rect }
        }
    }))
}

fn opt_str(args: &Value, key: &str) -> Result<Option<String>, String> {
    match &args[key] {
        Value::Null => Ok(None),
        Value::String(s) => Ok(Some(s.clone())),
        _ => Err(format!("{key} must be a string")),
    }
}

/// Make one change to the slide's notes where they are kept, or here
/// only when nowhere keeps them. Returns what it made and, when the notes
/// are not saved, why.
fn change<H: NotesHost + ?Sized>(h: &mut H, op: Op) -> Result<(Applied, Option<String>), String> {
    h.notes_ref().ok_or("no slide open")?;
    let who = author(h);
    let now = h.now();
    let (out, warning) = match h.store_notes(&op, &who, now.clone()) {
        Stored::Saved(out, json) => {
            let set = NoteSet::decode(&json)?;
            let n = h.notes_slot().ok_or("no slide open")?;
            n.set = set;
            (out, None)
        }
        Stored::NotKept(why) => {
            let n = h.notes_slot().ok_or("no slide open")?;
            (n.set.apply(op, &who, now)?, Some(why))
        }
        Stored::Failed(e) => return Err(e),
    };
    let n = h.notes_slot().ok_or("no slide open")?;
    n.generation += 1;
    n.unsaved = warning.clone();
    Ok((out, warning))
}

/// Take in notes saved elsewhere (another window, the server's own MCP).
pub fn absorb<H: NotesHost + ?Sized>(h: &mut H, json: Option<String>) {
    let set = match json.as_deref().map(NoteSet::decode) {
        Some(Ok(s)) => s,
        Some(Err(e)) => {
            log::warn!("notes sync: {e}");
            return;
        }
        None => NoteSet::new(),
    };
    let Some(n) = h.notes_slot() else { return };
    if n.set == set {
        return;
    }
    let first_agent_note = !n.shown && set.notes.iter().any(|x| !x.by_person);
    n.set = set;
    n.generation += 1;
    if first_agent_note {
        n.shown = true;
        h.set_layer_visible(Layer::NotesPanel, true);
    }
}

fn with_warning(mut v: Value, warning: Option<String>) -> Value {
    if let Some(w) = warning {
        v["not_saved"] = json!(w);
    }
    v
}

fn start<H: NotesHost + ?Sized>(h: &mut H, args: &Value) -> Result<Value, String> {
    let title =
        opt_str(args, "title")?.ok_or("title: name the session, such as \"Metastasis screen\"")?;
    let goal = opt_str(args, "goal")?.unwrap_or_default();
    let model = opt_str(args, "model")?;
    if !h.by_person()
        && let Some(name) = opt_str(args, "agent")?
    {
        let name = name.trim();
        if name.is_empty() || name.len() > 60 {
            return Err("agent: 1 to 60 characters".into());
        }
        h.notes_slot().ok_or("no slide open")?.agent_name = Some(name.to_owned());
    }
    let who = author(h);
    let (made, warn) = change(h, Op::Start { title, goal, model })?;
    Ok(with_warning(
        json!({ "session": made.id, "agent": who.name }),
        warn,
    ))
}

fn post<H: NotesHost + ?Sized>(h: &mut H, args: &Value) -> Result<Value, String> {
    let text = opt_str(args, "text")?.ok_or("text: what the note says")?;
    let kind = opt_str(args, "kind")?
        .map(|k| Kind::parse(&k))
        .transpose()?;
    let confidence = opt_str(args, "confidence")?
        .map(|c| Confidence::parse(&c))
        .transpose()?;
    let anchor = anchor(h, &args["anchor"])?;
    let options = match &args["options"] {
        Value::Null => Vec::new(),
        Value::Array(a) => a
            .iter()
            .map(|o| o.as_str().map(str::to_owned).ok_or("options: strings"))
            .collect::<Result<_, _>>()?,
        _ => return Err("options must be an array of strings".into()),
    };
    let evidence = match &args["evidence"] {
        Value::Null => Vec::new(),
        Value::Array(a) => a
            .iter()
            .map(|o| o.as_u64().ok_or("evidence: action-log seq numbers"))
            .collect::<Result<_, _>>()?,
        _ => return Err("evidence must be an array of action-log seq numbers".into()),
    };
    // Who they are by name comes from the slide's server.
    let mentions = match &args["mentions"] {
        Value::Null => Vec::new(),
        Value::Array(a) => a
            .iter()
            .map(|o| {
                let login = o.as_str().ok_or("mentions: logins")?.to_owned();
                Ok(notes::Mention {
                    name: login.clone(),
                    login,
                })
            })
            .collect::<Result<_, &str>>()?,
        _ => return Err("mentions must be an array of logins".into()),
    };
    let p = Post {
        session: opt_str(args, "session")?,
        kind,
        text,
        anchor,
        confidence,
        class: opt_str(args, "class")?,
        options,
        evidence,
        reply_to: opt_str(args, "reply_to")?,
        mentions,
    };
    let agent = !h.by_person();
    let (made, warn) = change(h, Op::Post(p))?;
    let id = made.id.ok_or("the note was not made")?;
    let mpp = mpp(h);
    let n = h.notes_slot().ok_or("no slide open")?;
    // The panel opens for the first note an agent posts on a slide.
    let open_panel = agent && !std::mem::replace(&mut n.shown, true);
    let note = n.set.note(&id).expect("just posted");
    let mut out = json!({ "id": id, "session": note.session });
    if let Some(p) = n.set.pin_of(&id) {
        out["pin"] = json!(p);
    }
    if let Some(a) = &note.anchor {
        out["anchor_label"] = json!(a.describe(mpp));
    }
    if open_panel {
        h.set_layer_visible(Layer::NotesPanel, true);
    }
    Ok(with_warning(out, warn))
}

fn update<H: NotesHost + ?Sized>(h: &mut H, args: &Value) -> Result<Value, String> {
    let id = opt_str(args, "id")?.ok_or("id: the note to change")?;
    let text = opt_str(args, "text")?;
    let anchor = match &args["anchor"] {
        Value::Null if args.get("anchor").is_none() => None,
        v => Some(anchor(h, v)?),
    };
    let confidence = match &args["confidence"] {
        Value::Null if args.get("confidence").is_none() => None,
        Value::Null => Some(None),
        Value::String(c) => Some(Some(Confidence::parse(c)?)),
        _ => return Err("confidence must be low, medium, high or null".into()),
    };
    let class = match &args["class"] {
        Value::Null if args.get("class").is_none() => None,
        Value::Null => Some(None),
        Value::String(c) => Some(Some(c.clone())),
        _ => return Err("class must be a string or null".into()),
    };
    let (_, warn) = change(
        h,
        Op::Update {
            id: id.clone(),
            text,
            anchor,
            confidence,
            class,
        },
    )?;
    let mpp = mpp(h);
    let n = h.notes_ref().ok_or("no slide open")?;
    let note = n.set.note(&id).expect("just changed");
    Ok(with_warning(notes::note_json(&n.set, note, mpp), warn))
}

fn list<H: NotesHost + ?Sized>(h: &mut H, args: &Value) -> Result<Value, String> {
    let kind = opt_str(args, "kind")?
        .map(|k| Kind::parse(&k))
        .transpose()?;
    let session = opt_str(args, "session")?;
    let status = opt_str(args, "status")?;
    let after = opt_str(args, "after")?;
    let limit = args["limit"].as_u64().unwrap_or(200).clamp(1, 2000) as usize;
    let mpp = mpp(h);
    let n = h.notes_ref().ok_or("no slide open")?;
    let set = &n.set;
    // Ids are n1, n2, ...: "after" keeps the newer ones.
    let num = |id: &str| {
        id.trim_start_matches(['n', 's'])
            .parse::<u64>()
            .unwrap_or(0)
    };
    let after = after.as_deref().map(num);
    let picked: Vec<Value> = set
        .notes
        .iter()
        .filter(|x| kind.is_none_or(|k| x.kind == k))
        .filter(|x| session.as_deref().is_none_or(|s| x.session == s))
        .filter(|x| after.is_none_or(|a| num(&x.id) > a))
        .filter(|x| match status.as_deref() {
            None => true,
            Some("proposed") => x.proposed(),
            Some(s) => x.review.as_ref().is_some_and(|r| r.decision.name() == s),
        })
        .map(|x| notes::note_json(set, x, mpp))
        .collect();
    let total = picked.len();
    let notes: Vec<Value> = picked.into_iter().rev().take(limit).rev().collect();
    let sessions: Vec<Value> = set
        .sessions
        .iter()
        .map(|s| {
            let mut v = serde_json::to_value(s).expect("session serialises");
            v["notes"] = json!(set.notes.iter().filter(|x| x.session == s.id).count());
            v
        })
        .collect();
    Ok(json!({
        "sessions": sessions,
        "notes": notes,
        "count": total,
        "shown": notes.len(),
        "proposed_findings": set.proposed(),
        "open_questions": set.open_questions(),
        "saved": n.unsaved.is_none(),
        "rev": set.rev,
        "follow": h.follow(),
    }))
}

fn focus<H: NotesHost + ?Sized>(h: &mut H, args: &Value) -> Result<Value, String> {
    if args["clear"].as_bool() == Some(true) {
        h.notes_slot().ok_or("no slide open")?.focus = None;
        return Ok(json!({ "focus": null }));
    }
    let rect = if args["region"].is_null() && args["point"].is_null() {
        h.visible_region().ok_or("no view yet")?.0
    } else {
        let key = if args["region"].is_null() {
            "point"
        } else {
            "region"
        };
        match anchor(h, &json!({ key: args[key].clone() }))? {
            Some(a) => a.rect(),
            None => unreachable!("non-null anchor"),
        }
    };
    let who = author(h);
    let label = match opt_str(args, "label")? {
        Some(l) if l.len() > 120 => return Err("label: at most 120 characters".into()),
        Some(l) => format!("{}: {l}", who.name),
        None => who.name.clone(),
    };
    h.notes_slot().ok_or("no slide open")?.focus = Some(Focus {
        rect,
        label,
        since: None,
    });
    Ok(json!({ "focus": rect }))
}

fn end<H: NotesHost + ?Sized>(h: &mut H, args: &Value) -> Result<Value, String> {
    let who = author(h);
    let session = match opt_str(args, "session")? {
        Some(s) => s,
        None => h
            .notes_ref()
            .ok_or("no slide open")?
            .set
            .current(&who)
            .map(|s| s.id.clone())
            .ok_or("session: you have no live session on this slide")?,
    };
    let summary = opt_str(args, "summary")?;
    let (made, warn) = change(
        h,
        Op::End {
            session: Some(session.clone()),
            summary,
        },
    )?;
    let summary_id = made.id;
    if let Some(n) = h.notes_slot() {
        n.focus = None;
    }
    Ok(with_warning(
        json!({ "session": session, "status": "done", "summary": summary_id }),
        warn,
    ))
}

fn review<H: NotesHost + ?Sized>(h: &mut H, args: &Value) -> Result<Value, String> {
    if !h.by_person() {
        return Err(
            "only a person reviews findings: ask them to accept or reject it in the Notes panel"
                .into(),
        );
    }
    let id = opt_str(args, "id")?.ok_or("id: the finding")?;
    let decision = match opt_str(args, "decision")?.as_deref() {
        None | Some("clear") => None,
        Some(d) => Some(Decision::parse(d)?),
    };
    let mut amend = None;
    if decision == Some(Decision::Amended) {
        let anchor = match args.get("anchor") {
            None => None,
            Some(v) => anchor(h, v)?,
        };
        amend = Some(notes::Amend {
            text: opt_str(args, "text")?,
            class: opt_str(args, "class")?,
            anchor,
        });
    } else if ["text", "class", "anchor"]
        .iter()
        .any(|k| args.get(*k).is_some())
    {
        return Err("text, class and anchor go with the decision amend".into());
    }
    let annotation = if decision == Some(Decision::Promoted) {
        Some(promote(h, &id)?)
    } else {
        None
    };
    let (_, warn) = change(
        h,
        Op::Review {
            id: id.clone(),
            decision,
            amend,
            annotation,
        },
    )?;
    let mpp = mpp(h);
    let n = h.notes_ref().ok_or("no slide open")?;
    let note = n.set.note(&id).expect("just reviewed");
    Ok(with_warning(notes::note_json(&n.set, note, mpp), warn))
}

/// Close the thread a note starts, or open it again.
fn resolve<H: NotesHost + ?Sized>(h: &mut H, args: &Value) -> Result<Value, String> {
    if !h.by_person() {
        return Err("only a person resolves a note: ask them to in the Notes panel".into());
    }
    let id = opt_str(args, "id")?.ok_or("id: the note")?;
    let resolved = args["resolved"].as_bool().unwrap_or(true);
    let (_, warn) = change(
        h,
        Op::Resolve {
            id: id.clone(),
            resolved,
        },
    )?;
    let mpp = mpp(h);
    let n = h.notes_ref().ok_or("no slide open")?;
    let note = n.set.note(&id).expect("just resolved");
    Ok(with_warning(notes::note_json(&n.set, note, mpp), warn))
}

/// What a person decided about a finding, and how it then reads: what undo
/// goes back to.
#[derive(Debug, Clone, PartialEq)]
pub struct Verdict {
    decision: Option<Decision>,
    annotation: Option<String>,
    text: String,
    class: Option<String>,
    anchor: Option<Anchor>,
}

/// The decision on finding `id` as it stands.
pub fn verdict<H: NotesHost + ?Sized>(h: &H, id: &str) -> Option<Verdict> {
    let n = h.notes_ref()?.set.note(id)?;
    let r = n.review.as_ref();
    Some(Verdict {
        decision: r.map(|r| r.decision),
        annotation: r.and_then(|r| r.annotation.clone()),
        text: n.text.clone(),
        class: n.class.clone(),
        anchor: n.anchor.clone(),
    })
}

/// What `now` did to finding `id`, for the Undo menu.
pub fn verdict_label<H: NotesHost + ?Sized>(h: &H, id: &str, now: &Verdict) -> String {
    let pin = h.notes_ref().and_then(|n| n.set.pin_of(id));
    let finding = pin.map_or_else(|| "a finding".to_owned(), |p| format!("finding {p}"));
    match now.decision {
        Some(Decision::Accepted) => format!("Accept {finding}"),
        Some(Decision::Amended) => format!("Edit {finding}"),
        Some(Decision::Rejected) => format!("Reject {finding}"),
        Some(Decision::Promoted) => format!("Make {finding} an annotation"),
        None => format!("Take back the decision on {finding}"),
    }
}

/// Decide finding `id` as `v` has it. Only a person may.
pub fn restore_verdict<H: NotesHost + ?Sized>(
    h: &mut H,
    id: &str,
    v: &Verdict,
) -> Result<(), String> {
    if !h.by_person() {
        return Err("only a person can change a decision on a finding".into());
    }
    let was = verdict(h, id).and_then(|v| v.decision);
    let mut decide = |decision, amend| {
        let op = Op::Review {
            id: id.to_owned(),
            decision,
            amend,
            annotation: v.annotation.clone().filter(|_| decision.is_some()),
        };
        change(h, op).map(|_| ())
    };
    if v.decision != Some(Decision::Amended) {
        return decide(v.decision, None);
    }
    // From the agent's own words, not from a later amendment.
    if was == Some(Decision::Amended) {
        decide(None, None)?;
    }
    let amend = notes::Amend {
        text: Some(v.text.clone()),
        class: Some(v.class.clone().unwrap_or_default()),
        anchor: v.anchor.clone(),
    };
    decide(v.decision, Some(amend))
}

/// Turn finding `id` into an annotation where it is anchored, with its
/// class and its text as the description; the annotation's id.
fn promote<H: NotesHost + ?Sized>(h: &mut H, id: &str) -> Result<String, String> {
    let n = h.notes_ref().ok_or("no slide open")?;
    let note = n
        .set
        .note(id)
        .ok_or_else(|| format!("no note {id} on this slide"))?;
    if note.kind != Kind::Finding {
        return Err(format!(
            "note {id} is a {}, not a finding",
            note.kind.name()
        ));
    }
    let mut args = match &note.anchor {
        None => {
            return Err(format!(
                "finding {id} has no place on the slide to make an annotation of"
            ));
        }
        Some(Anchor::Point { at }) => {
            json!({ "geometry": {"type": "Point", "coordinates": at} })
        }
        Some(Anchor::Polygon { points }) => {
            let mut ring = points.clone();
            if let Some(f) = ring.first().copied()
                && ring.last() != Some(&f)
            {
                ring.push(f);
            }
            json!({ "geometry": {"type": "Polygon", "coordinates": [ring]} })
        }
        Some(a) => {
            let r = a.rect();
            json!({ "rectangle": [r[0], r[1], r[2] - r[0], r[3] - r[1]] })
        }
    };
    let pin = n.set.pin_of(id);
    args["name"] = json!(match pin {
        Some(p) => format!("Finding {p}"),
        None => "Finding".to_owned(),
    });
    args["description"] = json!(format!("{} (from {}'s notes)", note.text, note.author));
    if let Some(c) = &note.class {
        // Only a class the project knows; otherwise it stays in the text.
        if h.annotations()
            .is_some_and(|a| a.classes().iter().any(|k| k.name.eq_ignore_ascii_case(c)))
        {
            args["class"] = json!(c);
        }
    }
    args["select"] = json!(false);
    h.add_annotation(&args)
}

/// The slide's notes as a markdown report.
fn report<H: NotesHost + ?Sized>(h: &H) -> Result<String, String> {
    let n = h.notes_ref().ok_or("no slide open")?;
    let title = h
        .slide_info()
        .map_or_else(|| "slide".to_owned(), |i| i.name.clone());
    Ok(notes::report_markdown(&n.set, &title, mpp(h)))
}

fn export<H: NotesHost + ?Sized>(h: &mut H, args: &Value) -> Result<Value, String> {
    let Some(path) = opt_str(args, "path")? else {
        h.request_notes_file("export-notes");
        return Ok(Value::Null);
    };
    let geojson = match opt_str(args, "format")?.as_deref() {
        Some("geojson") => true,
        Some("markdown") => false,
        Some(f) => return Err(format!("unknown format {f:?}: use markdown or geojson")),
        None => path.ends_with(".geojson") || path.ends_with(".json"),
    };
    let n = h.notes_ref().ok_or("no slide open")?;
    let count = n.set.notes.len();
    let text = if geojson {
        serde_json::to_string_pretty(&notes::to_geojson(&n.set)).expect("json")
    } else {
        report(h)?
    };
    crate::objects::write_file(&path, &text)?;
    Ok(
        json!({ "path": path, "format": if geojson { "geojson" } else { "markdown" }, "notes": count }),
    )
}

fn import<H: NotesHost + ?Sized>(h: &mut H, args: &Value) -> Result<Value, String> {
    if !h.by_person() {
        return Err("only a person imports notes".into());
    }
    let Some(path) = opt_str(args, "path")? else {
        h.request_notes_file("import-notes");
        return Ok(Value::Null);
    };
    let text = crate::objects::read_file(&path)?;
    let v: Value = serde_json::from_str(&text).map_err(|e| format!("{path}: {e}"))?;
    let set = notes::from_geojson(&v)?;
    let offered = set.notes.len();
    let (made, warn) = change(h, Op::Import { set })?;
    let added: usize = made.id.as_deref().and_then(|x| x.parse().ok()).unwrap_or(0);
    Ok(with_warning(
        json!({ "path": path, "added": added, "skipped": offered - added }),
        warn,
    ))
}

fn control<H: NotesHost + ?Sized>(h: &mut H, args: &Value) -> Result<Value, String> {
    if !h.by_person() {
        return Err("only a person pauses, resumes or stops an agent".into());
    }
    let state = Control::parse(&opt_str(args, "state")?.ok_or("state: pause, resume or stop")?)?;
    let session = match opt_str(args, "session")? {
        Some(s) => s,
        // The newest agent session that can take this.
        None => {
            let set = &h.notes_ref().ok_or("no slide open")?.set;
            set.sessions
                .iter()
                .rev()
                .find(|s| {
                    s.source != "person"
                        && match state {
                            Control::Resume => {
                                matches!(s.status, SessionStatus::Paused | SessionStatus::Stopped)
                            }
                            _ => matches!(s.status, SessionStatus::Live | SessionStatus::Paused),
                        }
                })
                .map(|s| s.id.clone())
                .ok_or("session: no agent session on this slide to do that to")?
        }
    };
    let (_, warn) = change(
        h,
        Op::Control {
            session: session.clone(),
            state,
        },
    )?;
    let n = h.notes_ref().ok_or("no slide open")?;
    let status = n.set.session(&session).map(|s| s.status.name());
    Ok(with_warning(
        json!({ "session": session, "status": status }),
        warn,
    ))
}

/// The name of the window's agent, for the card it asks on.
pub fn agent_name<H: NotesHost + ?Sized>(h: &H) -> String {
    let name = h.notes_ref().and_then(|n| n.agent_name.clone());
    name.unwrap_or_else(|| "An agent".into())
}

/// The agent the window's calls come from, as its notes name it.
fn window_agent<H: NotesHost + ?Sized>(h: &H) -> Author {
    let name = h
        .notes_ref()
        .and_then(|n| n.agent_name.clone())
        .unwrap_or_else(|| "agent".into());
    Author {
        name,
        by_person: false,
        user: h.agent_user(),
        source: "mcp".into(),
    }
}

/// Why the window's agent may not go on, if a person paused or stopped
/// its session on the open slide: `(paused, why)`.
pub fn held<H: NotesHost + ?Sized>(h: &H) -> Option<(bool, String)> {
    let who = window_agent(h);
    let s = h.notes_ref()?.set.held(&who)?;
    Some((s.status == SessionStatus::Paused, notes::held_error(s)))
}

/// Commands an agent may still run while held: reading notes and state,
/// and waiting.
pub fn runs_while_held(id: &str) -> bool {
    matches!(id, "notes.list" | "notes.wait" | "state.get")
}

/// `notes.wait` as one look: what changed after revision `since` that the
/// agent did not do. `None` when nothing has.
pub fn changes<H: NotesHost + ?Sized>(h: &H, since: u64) -> Option<Value> {
    let who = window_agent(h);
    let mpp = mpp(h);
    let n = h.notes_ref()?;
    let (notes_, sessions) = n.set.changes_since(since, &who);
    if notes_.is_empty() && sessions.is_empty() {
        return None;
    }
    Some(json!({
        "rev": n.set.rev,
        "notes": notes_.iter().map(|x| notes::note_json(&n.set, x, mpp)).collect::<Vec<_>>(),
        "sessions": sessions.iter().map(|s| json!({
            "id": s.id, "status": s.status.name(), "held_by": s.held_by,
        })).collect::<Vec<_>>(),
    }))
}

/// The notes' revision now: where a wait starts.
pub fn rev<H: NotesHost + ?Sized>(h: &H) -> u64 {
    h.notes_ref().map_or(0, |n| n.set.rev)
}

/// The answer to question `id`: a reply a person gave after `since`.
pub fn answer<H: NotesHost + ?Sized>(h: &H, id: &str) -> Option<Value> {
    let n = h.notes_ref()?;
    let r = n
        .set
        .notes
        .iter()
        .find(|x| x.reply_to.as_deref() == Some(id) && x.by_person)?;
    Some(json!({ "id": id, "answer": r.text, "answered_by": r.author, "reply": r.id }))
}

fn wait<H: NotesHost + ?Sized>(h: &mut H, args: &Value) -> Result<Value, String> {
    h.notes_ref().ok_or("no slide open")?;
    let since = args["since"].as_u64().unwrap_or_else(|| rev(h));
    Ok(changes(h, since).unwrap_or_else(
        || json!({ "rev": rev(h), "notes": [], "sessions": [], "timed_out": true }),
    ))
}

fn ask<H: NotesHost + ?Sized>(h: &mut H, args: &Value) -> Result<Value, String> {
    let mut a = args.clone();
    if let Some(o) = a.as_object_mut() {
        o.remove("timeout");
        o.insert("kind".into(), json!("question"));
    }
    let mut out = post(h, &a)?;
    let id = out["id"].as_str().unwrap_or_default().to_owned();
    out["rev"] = json!(rev(h));
    out["answer"] = answer(h, &id).map_or(Value::Null, |v| v["answer"].clone());
    Ok(out)
}

/// Whether the window's agent may move the person's view.
pub fn follow_args(args: &Value, now: bool) -> bool {
    args["on"].as_bool().unwrap_or(!now)
}

pub fn run<H: NotesHost + ?Sized>(h: &mut H, op: &str, args: &Value) -> Result<Value, String> {
    match op {
        "start" => start(h, args),
        "post" => post(h, args),
        "update" => update(h, args),
        "list" => list(h, args),
        "focus" => focus(h, args),
        "end" => end(h, args),
        "review" => review(h, args),
        "resolve" => resolve(h, args),
        "report" => Ok(json!({ "markdown": report(h)? })),
        "export" => export(h, args),
        "import" => import(h, args),
        "control" => control(h, args),
        "wait" => wait(h, args),
        "ask" => ask(h, args),
        "follow" => {
            if !h.by_person() {
                return Err("only the person decides whether your view changes move theirs".into());
            }
            let on = follow_args(args, h.follow());
            h.set_follow(on);
            Ok(json!({ "on": on }))
        }
        "let-move" => {
            if !h.by_person() {
                return Err("only the person answers what you ask on their screen".into());
            }
            let answer = args["answer"].as_str().and_then(Answer::parse);
            let answer = answer.ok_or("answer is go, follow or stay")?;
            let ask = h.ask_slot().as_mut().ok_or("no agent is asking")?;
            // A page may answer a question that was replaced meanwhile.
            if args["ask"].as_u64().is_some_and(|id| id != ask.id) {
                return Err("the agent is asking something else now".into());
            }
            if !ask.buttons().iter().any(|(a, ..)| *a == answer) {
                return Err("this can't be undone, so the answer is go or stay".into());
            }
            ask.answer = Some(answer);
            Ok(Value::Null)
        }
        "trail" => {
            let on = args["on"]
                .as_bool()
                .unwrap_or(!h.notes_ref().ok_or("no slide open")?.show_trail);
            // Read again each time it is turned on: agents may have looked
            // since.
            let views = if on { h.agent_views()? } else { None };
            let n = h.notes_slot().ok_or("no slide open")?;
            n.show_trail = on;
            n.looked = views.as_ref().and_then(Looked::from_views);
            let mut out = json!({ "on": on, "regions": n.trail.len() });
            if let Some(v) = views {
                out["views"] = v["total"].clone();
                out["coverage"] = v["coverage"].clone();
            }
            Ok(out)
        }
        "panel" => {
            let on = match args["open"].as_bool() {
                Some(b) => b,
                None => !h.layer_visible(Layer::NotesPanel),
            };
            h.set_layer_visible(Layer::NotesPanel, on);
            Ok(json!({ "open": on }))
        }
        _ => Err(format!("no notes operation {op}")),
    }
}

/// What a command does to the window of someone with Follow off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Moves {
    /// It leaves the slide, the view and the place alone.
    Nothing,
    /// It moves them only as an extra, which this argument turns off.
    With(&'static str),
    /// Moving them is what it is for.
    Screen,
}

/// Whether a command opens or closes a slide or project, moves the view or
/// goes to another place or task (rule AI-4 in `docs/design.md`). A new
/// command that does belongs here; `follow_off_keeps_the_screen` in
/// `tests/notes.rs` runs every command to find those that are missing.
/// Dialogs, layers and colours are not covered.
pub fn moves(id: &str, args: &Value, project_open: bool) -> Moves {
    let screen = match id {
        "review.decide" => return Moves::With("advance"),
        "embedding.compute" => return Moves::With("plot"),
        "detections.select" | "selection.set" if args["center"] == true => {
            return Moves::With("center");
        }
        // With no project open, these open the slide library.
        "project.add-slides" | "project.add-folder" | "catalog.add-to-project" => !project_open,
        "project.import-qupath" => !args["path"].is_null(),
        "compare.link" => !args["mode"].is_null(),
        "go.where" | "go.find-command" => false,
        "file.open-path"
        | "file.open-xenium"
        | "file.demo"
        | "file.demo-multiplex"
        | "catalog.browse"
        | "catalog.open"
        | "catalog.section"
        | "catalog.next-section"
        | "catalog.previous-section"
        | "catalog.add-open"
        | "library.open"
        | "project.new"
        | "project.open"
        | "project.close"
        | "project.browser"
        | "project.open-slide"
        | "project.filter"
        | "server.new-project"
        | "server.open-project"
        | "server.open-view-only"
        | "server.sign-out"
        | "server.sign-out-menu"
        | "series.open"
        | "series.close"
        | "series.choose"
        | "series.show"
        | "series.show-mark"
        | "series.slice"
        | "series.zoom"
        | "compare.open"
        | "compare.close"
        | "compare.layout"
        | "compare.layout-1x1"
        | "compare.layout-1x2"
        | "compare.layout-2x2"
        | "compare.select-pane"
        | "compare.view"
        | "compare.nudge"
        | "compare.link-screen"
        | "compare.link-physical"
        | "compare.link-offset"
        | "compare.link-registered"
        | "registration.show"
        | "review.start"
        | "review.next"
        | "review.previous"
        | "review.next-undecided"
        | "review.mark-pen"
        | "review.mark-text"
        | "review.mark-clear"
        | "review.mark-unsure"
        | "review.show-item"
        | "study.open"
        | "study.start"
        | "study.next"
        | "study.close"
        | "work.open"
        | "work.enter"
        | "work.leave"
        | "work.stay"
        | "work.open-case"
        | "work.next-case"
        | "work.previous-case"
        | "work.next-slide"
        | "work.previous-slide"
        | "work.case-view"
        | "guide.start"
        | "guide.next"
        | "guide.do-step"
        | "guide.close"
        | "figure.mode"
        | "figure.new"
        | "figure.open"
        | "explore.panel"
        | "multiplex.panel"
        | "stats.open-plot"
        | "view.set"
        | "view.mode"
        | "view.fit"
        | "view.native"
        | "view.zoom-in"
        | "view.zoom-out"
        | "view.pan-left"
        | "view.pan-right"
        | "view.pan-up"
        | "view.pan-down" => true,
        _ => id.starts_with("go."),
    };
    if screen {
        Moves::Screen
    } else {
        Moves::Nothing
    }
}

/// What an agent is told instead of command `id` moving the screen.
pub fn not_moved(id: &str) -> Value {
    let why = if id == "view.set" {
        "Follow is off, so your view changes show as a box on their slide and don't move their view. screenshot with region looks at a region without moving it."
    } else {
        "Follow is off, so you can't switch their slide, view or place. This command did nothing, and your other calls still act on the slide that was open before it. Ask the person to do it, or to turn Follow on in the Notes panel."
    };
    json!({ "moved": false, "why": why })
}

/// Note when an agent looks somewhere: its view or a region screenshot
/// moves the focus box, while it has a live notes session on the slide.
pub fn agent_looked<H: NotesHost + ?Sized>(h: &mut H, command: &str, args: &Value) {
    let rect = match command {
        "view.set" | "screenshot" => {
            match notes::parse_anchor(&json!({ "region": args["region"].clone() })) {
                Ok(AnchorArg::Exact(a)) => Some(a.rect()),
                _ if command == "view.set" => h.visible_region().map(|r| r.0),
                _ => None,
            }
        }
        _ => None,
    };
    let Some(rect) = rect else { return };
    // Only an agent that is taking notes here shows where it looks; other
    // agent calls (scripts, tests, a quick view_set) draw nothing.
    let who = author(h);
    if !h.notes_ref().is_some_and(|n| n.set.current(&who).is_some()) {
        return;
    }
    let label = who.name;
    if let Some(n) = h.notes_slot() {
        if n.trail.last() != Some(&rect) {
            n.trail.push(rect);
            if n.trail.len() > TRAIL_MAX {
                n.trail.remove(0);
            }
        }
        n.focus = Some(Focus {
            rect,
            label,
            since: None,
        });
    }
}

// ---- commands ----

pub struct NotesCommands;

/// What to fit in the view to show where a note points. A point has no size
/// of its own, so the tissue around it comes with it.
fn to_show(a: &Anchor, mpp: Option<f64>) -> [f64; 4] {
    const AROUND_UM: f64 = 150.0;
    let [x0, y0, x1, y1] = a.rect();
    if !matches!(a, Anchor::Point { .. }) {
        return [x0, y0, x1, y1];
    }
    let r = mpp.filter(|m| *m > 0.0).map_or(300.0, |m| AROUND_UM / m);
    [x0 - r, y0 - r, x1 + r, y1 + r]
}

const ANCHOR: &str = "Where on the image: \"view\" (what you are looking at now), \"selection\" (the selected annotations), {\"region\": [x0, y0, x1, y1]}, {\"point\": [x, y]}, {\"polygon\": [[x, y], ...]} or {\"annotations\": [id, ...]}. Level-0 slide pixels.";

impl Extension for NotesCommands {
    fn name(&self) -> &'static str {
        "notes"
    }

    fn register(&self, r: &mut Registry) {
        let mut add = |id: &'static str,
                       title: &'static str,
                       props: Value,
                       req: &[&str],
                       read_only: bool,
                       describe: &'static str| {
            let op = id.trim_start_matches("notes.");
            let mut c = Command::with_args(
                id,
                title,
                Menu::View,
                json!({"type": "object", "properties": props, "required": req}),
                move |v: &mut dyn Viewer, args: &Value| v.notes(op, args),
            )
            .describe(describe);
            // An agent can ask to open a slide while none is.
            if !matches!(id, "notes.follow" | "notes.let-move") {
                c = c.needs_slide();
            }
            if read_only {
                c = c.read_only();
            }
            if id != "notes.panel" {
                c = c.hidden();
            }
            r.add(c);
        };
        add(
            "notes.start",
            "Start notes session",
            json!({
                "title": {"type": "string", "description": "What you are doing, such as \"Metastasis screen\"."},
                "goal": {"type": "string", "description": "What the person asked for, in their words."},
                "agent": {"type": "string", "description": "Your name as the person should see it, such as \"Claude Code\"."},
                "model": {"type": "string", "description": "The model you run on, if you know it."}
            }),
            &["title"],
            false,
            "Start a notes session on the open slide, so the person sees your notes grouped under your name and goal in Patina's Notes panel. Optional: notes.post starts one for you.",
        );
        add(
            "notes.post",
            "Post a note",
            json!({
                "text": {"type": "string", "description": "What you want the person to read, up to 4 KB. Plain text; **bold** and lists are fine."},
                "kind": {"type": "string", "enum": ["narration", "observation", "finding", "summary", "question", "reply"], "description": "narration: what you are doing now; observation: something you see; finding: a claim the person should check (they accept or reject it); summary: your slide-level read; question: something you want the person to answer; reply: an answer to a note (with reply_to). Default observation."},
                "anchor": {"description": ANCHOR},
                "confidence": {"type": "string", "enum": ["low", "medium", "high"]},
                "class": {"type": "string", "description": "A classification such as Tumor, from the project's classes."},
                "options": {"type": "array", "items": {"type": "string"}, "description": "For a question: up to 8 answers the person can pick."},
                "evidence": {"type": "array", "items": {"type": "integer"}, "description": "seq numbers from state.action-log whose results back this note, so numbers come from tools."},
                "reply_to": {"type": "string", "description": "The note this answers."},
                "mentions": {"type": "array", "items": {"type": "string"}, "description": "On a server, the logins of people this is meant for: it waits in their Work until they answer. A person only."},
                "session": {"type": "string", "description": "Your session; default your latest live one on this slide."}
            }),
            &["text"],
            false,
            "Post a note about the open slide to Patina's Notes panel, where the person watching sees it live; anchored findings, questions and observations also get a numbered pin on the slide. Say what you see and why, anchor claims to where you saw them, and post findings for anything the person should check. Returns the note id and its pin number.",
        );
        add(
            "notes.update",
            "Change a note",
            json!({
                "id": {"type": "string"},
                "text": {"type": "string"},
                "anchor": {"description": ANCHOR},
                "confidence": {"type": ["string", "null"], "enum": ["low", "medium", "high", null]},
                "class": {"type": ["string", "null"]}
            }),
            &["id"],
            false,
            "Change one of your notes. A finding a person has accepted or rejected can no longer be changed.",
        );
        add(
            "notes.list",
            "List notes",
            json!({
                "kind": {"type": "string", "enum": ["narration", "observation", "finding", "summary", "question", "reply"]},
                "session": {"type": "string"},
                "status": {"type": "string", "enum": ["proposed", "accepted", "rejected"], "description": "Findings by review status."},
                "after": {"type": "string", "description": "Only notes newer than this note id, to see what arrived since."},
                "limit": {"type": "integer", "minimum": 1, "maximum": 2000, "description": "The newest this many (default 200)."}
            }),
            &[],
            true,
            "The open slide's notes and sessions: earlier sessions' findings, the person's replies to your questions, and which findings they accepted or rejected.",
        );
        add(
            "notes.focus",
            "Show where the agent is looking",
            json!({
                "region": {"type": "array", "items": {"type": "number"}, "minItems": 4, "maxItems": 4, "description": "[x0, y0, x1, y1]; default the current view."},
                "point": {"type": "array", "items": {"type": "number"}, "minItems": 2, "maxItems": 2},
                "label": {"type": "string", "description": "A few words: \"sinus, lower pole\"."},
                "clear": {"type": "boolean"}
            }),
            &[],
            false,
            "Draw a labelled box on the slide where you are looking now, without moving the person's view. It fades after 10 seconds; nothing is saved.",
        );
        add(
            "notes.end",
            "End notes session",
            json!({
                "session": {"type": "string", "description": "Default your latest live one on this slide."},
                "summary": {"type": "string", "description": "Your slide-level read, posted as a summary note."}
            }),
            &[],
            false,
            "End your notes session on the open slide, with a closing summary.",
        );
        add(
            "notes.review",
            "Review a finding",
            json!({
                "id": {"type": "string"},
                "decision": {"type": "string", "enum": ["accept", "amend", "reject", "promote", "clear"], "description": "promote: make an annotation of it where it is anchored. clear: undo a decision (and an amendment)."},
                "text": {"type": "string", "description": "amend: the finding as the person would put it."},
                "class": {"type": "string", "description": "amend: its class; empty clears it."},
                "anchor": {"description": "amend: where it is instead. Same forms as in notes.post."}
            }),
            &["id", "decision"],
            false,
            "Accept, amend, reject or make an annotation of an agent's finding (a person only).",
        );
        add(
            "notes.resolve",
            "Resolve a note",
            json!({
                "id": {"type": "string", "description": "The note that starts the thread."},
                "resolved": {"type": "boolean", "description": "false opens it again. Default true."}
            }),
            &["id"],
            false,
            "Close the thread a note starts, or open it again (a person only). Nobody it mentions is waited for any more. A reply opens it again.",
        );
        add(
            "notes.report",
            "Agent notes report",
            json!({}),
            &[],
            true,
            "The open slide's notes as a markdown report: each session's summary, findings with their review, and questions with answers.",
        );
        add(
            "notes.ask",
            "Ask the person",
            json!({
                "text": {"type": "string", "description": "The question, up to 4 KB."},
                "options": {"type": "array", "items": {"type": "string"}, "description": "Up to 8 answers the person can pick with one click."},
                "anchor": {"description": ANCHOR},
                "confidence": {"type": "string", "enum": ["low", "medium", "high"]},
                "session": {"type": "string"},
                "timeout": {"type": "number", "minimum": 0, "maximum": WAIT_MAX, "description": "Seconds to wait for the answer (default 50, at most 100). 0: don't wait."}
            }),
            &["text"],
            false,
            "Ask the person watching a question in the Notes panel (with a pin when anchored) and wait for their answer: returns answer (their words, or null if they have not answered within timeout; ask again later with notes_wait or notes_list). Ask when the answer changes what you do next, not for things you can check yourself.",
        );
        add(
            "notes.wait",
            "Wait for the person",
            json!({
                "since": {"type": "integer", "minimum": 0, "description": "The rev an earlier notes_wait or notes_ask returned; default: now."},
                "timeout": {"type": "number", "minimum": 0, "maximum": WAIT_MAX, "description": "Seconds to wait (default 50, at most 100)."}
            }),
            &[],
            true,
            "Wait until the person does something on this slide's notes: replies or asks you something (notes), accepts or rejects one of your findings (notes with review), or pauses, resumes or stops your session (sessions). Returns what changed and rev to pass as since next time; timed_out when nothing did. To stay on a slide when asked to, call it again in a loop; stop when they stop your session or after 30 idle minutes.",
        );
        add(
            "notes.control",
            "Pause or stop an agent",
            json!({
                "state": {"type": "string", "enum": ["pause", "resume", "stop"]},
                "session": {"type": "string", "description": "Default the newest agent session that can take it."}
            }),
            &["state"],
            false,
            "Pause, resume or stop an agent's notes session on this slide (a person only). While paused or stopped, that agent's calls to this window are held or refused.",
        );
        add(
            "notes.follow",
            "Follow the agent's view",
            json!({"on": {"type": "boolean", "description": "Default: toggle."}}),
            &[],
            false,
            "Whether an agent can move your view, switch your slide and go to another place without asking (a person only). Off when Patina starts: a box on the slide shows where it looks, and a card asks before it opens a slide or goes to another place.",
        );
        add(
            "notes.let-move",
            "Answer an agent that asks first",
            json!({
                "answer": {"type": "string", "enum": Answer::NAMES, "description": "go: let it, this once; follow: turn Follow on (only when it wants to move the screen); stay: no"},
                "ask": {"type": "integer", "description": "The question's id; default: the one on screen"}
            }),
            &["answer"],
            false,
            "Answer the card an agent's call puts up before it moves the screen with Follow off, or does what can't be undone (a person only).",
        );
        add(
            "notes.trail",
            "Show the agent's trail",
            json!({"on": {"type": "boolean", "description": "Default: toggle."}}),
            &[],
            true,
            "Show or hide where agents have looked on this slide: outlines of where one looked while taking notes, and on a server a shade over every region agents have seen, stronger the finer the zoom. Off until asked for. On a server it returns the number of views and the coverage at each zoom.",
        );
        add(
            "notes.panel",
            "Notes panel",
            json!({"open": {"type": "boolean", "description": "Default: toggle."}}),
            &[],
            false,
            "Show or hide the Notes panel.",
        );
        for (id, title, props, describe) in [
            (
                "file.export-notes",
                "Export agent notes…",
                json!({
                    "path": {"type": "string", "description": "Where to write: .md for a markdown report, .geojson for the notes as GeoJSON (anchored notes as features, which Import agent notes reads back). Without it, a file dialog opens."},
                    "format": {"type": "string", "enum": ["markdown", "geojson"], "description": "Default: from the file's extension."}
                }),
                "Export the open slide's agent notes as a markdown report or as GeoJSON.",
            ),
            (
                "file.import-notes",
                "Import agent notes…",
                json!({"path": {"type": "string", "description": "A GeoJSON file from Export agent notes. Without it, a file dialog opens."}}),
                "Bring agent notes exported from another slide or computer into the open slide's notes; notes already here are skipped.",
            ),
        ] {
            let op = if id == "file.export-notes" {
                "export"
            } else {
                "import"
            };
            r.add(
                Command::with_args(
                    id,
                    title,
                    Menu::File,
                    json!({"type": "object", "properties": props}),
                    move |v: &mut dyn Viewer, args: &Value| v.notes(op, args),
                )
                .needs_slide()
                .describe(describe),
            );
        }
    }
}

// ---- the panel ----

pub(crate) const AI: egui::Color32 = egui::Color32::from_rgb(0xb8, 0x92, 0xff);
const ATTENTION: egui::Color32 = egui::Color32::from_rgb(0xff, 0x5a, 0x5a);
const PERSON: egui::Color32 = egui::Color32::from_rgb(0x4c, 0x8d, 0xff);
const ACCEPTED: egui::Color32 = egui::Color32::from_rgb(0x5f, 0xd3, 0x8d);
const REJECTED: egui::Color32 = egui::Color32::from_rgb(0x80, 0x87, 0x91);

/// A note's colour on the canvas and in the panel: purple for what an agent
/// says until a person has decided on it, whatever kind of note it is. The
/// card says the kind in words.
pub fn colour(n: &notes::Note) -> egui::Color32 {
    match n.review.as_ref().map(|r| r.decision) {
        Some(Decision::Accepted | Decision::Amended | Decision::Promoted) => ACCEPTED,
        Some(Decision::Rejected) => REJECTED,
        None if n.by_person => PERSON,
        None => AI,
    }
}

/// "14:05" from an RFC 3339 time.
fn clock(t: &Option<String>) -> String {
    t.as_deref()
        .and_then(|t| t.get(11..16))
        .unwrap_or("")
        .to_owned()
}

pub(crate) fn badge(ui: &mut egui::Ui, text: &str, fill: egui::Color32) {
    egui::Frame::new()
        .fill(fill.gamma_multiply(0.25))
        .corner_radius(4)
        .inner_margin(egui::Margin::symmetric(5, 1))
        .show(ui, |ui| {
            ui.label(egui::RichText::new(text).small().color(fill));
        });
}

/// What the panel goes by besides the notes.
pub struct Around<'a> {
    pub mpp: Option<f64>,
    pub follow: bool,
    /// Whether agents ask in this window: then the switch is always here.
    pub asks: bool,
    pub project: Option<&'a crate::project::Session>,
    /// How many annotations are selected, for someone who may write notes.
    pub writing: Option<usize>,
}

impl Around<'_> {
    /// Who can be mentioned.
    fn people(&self) -> &[patina_remote::Person] {
        self.project.map_or(&[], |p| &p.together.people)
    }
}

/// The Notes panel's contents. Clicks become commands in `pending`.
pub fn panel(
    ui: &mut egui::Ui,
    n: &mut Notes,
    around: &Around<'_>,
    pending: &mut Vec<(&'static str, Value)>,
) {
    let (follow, asks) = (around.follow, around.asks);
    if let Some((what, at)) = n.ui.sent.take()
        && at != n.generation
    {
        match what {
            Sent::Note => n.ui.writing = Draft::default(),
            Sent::Reply => n.ui.replying = None,
        }
    }
    let set = &n.set;
    ui.horizontal(|ui| {
        ui.heading("Notes");
        let p = set.proposed();
        if p > 0 {
            badge(ui, &format!("{p} to review"), ATTENTION);
        }
        let q = set.open_questions();
        if q > 0 {
            badge(ui, &format!("{q} open"), AI);
        }
    });
    if let Some(w) = &n.unsaved {
        ui.label(egui::RichText::new(w).small().weak());
    }
    // Off, it holds agents back on every slide, so it is always in reach.
    if asks || !follow || set.sessions.iter().any(|s| s.source != "person") || !n.trail.is_empty() {
        ui.horizontal_wrapped(|ui| {
            let mut f = follow;
            if ui
                .checkbox(&mut f, "Follow")
                .on_hover_text("Let the agent move your view, switch slides and go to other places. Off: where it looks shows as a box, and it asks before it opens something.")
                .changed()
            {
                pending.push(("notes.follow", json!({ "on": f })));
            }
            let mut t = n.show_trail;
            if ui
                .checkbox(&mut t, "Trail")
                .on_hover_text("Show where the agent has looked on this slide")
                .changed()
            {
                pending.push(("notes.trail", json!({ "on": t })));
            }
        });
    }
    if let Some(p) = around.project {
        crate::together::reading_row(ui, p, pending);
    }
    if let Some(picked) = around.writing {
        let about = match picked {
            0 => "About the part of the slide in view".to_owned(),
            1 => "About the selected annotation".to_owned(),
            k => format!("About the {k} selected annotations"),
        };
        let say = NoteBox {
            label: "Write a note",
            hint: "Write a note",
            send: "Add note",
            about: &about,
            cancel: false,
        };
        if let Some(Wrote::Send(text, mentions)) =
            note_box(ui, "new", &mut n.ui.writing, around.people(), &say)
        {
            let anchor = if picked > 0 { "selection" } else { "view" };
            pending.push((
                "notes.post",
                json!({ "text": text, "mentions": mentions, "anchor": anchor }),
            ));
            n.ui.sent = Some((Sent::Note, n.generation));
        }
    }
    if set.notes.is_empty() {
        ui.add_space(8.0);
        ui.label(
            egui::RichText::new(
                "No notes on this slide yet. What you write here, everyone who can open the project can read. When an agent reads the slide through Patina's MCP tools, what it says and finds shows here too, with numbered pins on the slide.",
            )
            .weak(),
        );
        return;
    }
    egui::ScrollArea::vertical()
        .auto_shrink([false, true])
        .stick_to_bottom(true)
        .show(ui, |ui| {
            for s in &set.sessions {
                let in_session: Vec<&notes::Note> = set
                    .notes
                    .iter()
                    .filter(|x| x.session == s.id && x.reply_to.is_none())
                    .collect();
                if in_session.is_empty()
                    && (s.status != SessionStatus::Live || s.source == "person")
                {
                    continue;
                }
                ui.separator();
                ui.horizontal_wrapped(|ui| {
                    if s.status == SessionStatus::Live && s.source != "person" {
                        ui.label(egui::RichText::new("●").color(ATTENTION))
                            .on_hover_text("Live");
                    }
                    ui.label(egui::RichText::new(&s.agent).strong());
                    if s.source != "person" {
                        badge(ui, "AI", AI);
                        ui.label(egui::RichText::new(&s.title).weak());
                    }
                    match s.status {
                        SessionStatus::Done => {
                            ui.label(egui::RichText::new("done").small().weak());
                        }
                        SessionStatus::Paused | SessionStatus::Stopped => {
                            let what = s.status.name();
                            let text = match &s.held_by {
                                Some(by) => format!("{what} by {by}"),
                                None => what.to_owned(),
                            };
                            badge(ui, &text, ATTENTION);
                        }
                        SessionStatus::Live => {}
                    }
                });
                if s.source != "person" && s.status != SessionStatus::Done {
                    ui.horizontal(|ui| {
                        let mut act = |ui: &mut egui::Ui, label: &str, state: &str, tip: &str| {
                            if ui.small_button(label).on_hover_text(tip).clicked() {
                                pending.push((
                                    "notes.control",
                                    json!({ "session": s.id, "state": state }),
                                ));
                            }
                        };
                        match s.status {
                            SessionStatus::Live => {
                                act(ui, "Pause", "pause", "Hold the agent's next calls to this window until you resume it");
                                act(ui, "Stop", "stop", "Refuse the agent's calls to this window and its notes on this slide");
                            }
                            SessionStatus::Paused => {
                                act(ui, "Resume", "resume", "Let the agent go on");
                                act(ui, "Stop", "stop", "Refuse the agent's calls to this window and its notes on this slide");
                            }
                            _ => act(ui, "Resume", "resume", "Let the agent go on"),
                        }
                    });
                }
                if !s.goal.is_empty() {
                    ui.label(
                        egui::RichText::new(format!("Goal: {}", s.goal))
                            .small()
                            .weak(),
                    );
                }
                for note in in_session {
                    let card = ui.scope(|ui| {
                        note_card(ui, set, note, around, n.generation, &mut n.ui, pending);
                    });
                    if n.ui.scroll_to.as_ref() == Some(&note.id) {
                        n.ui.scroll_to = None;
                        card.response.scroll_to_me(Some(egui::Align::Center));
                    }
                }
            }
        });
}

/// A note's text, with the names of who it mentions standing out.
fn words(ui: &egui::Ui, n: &notes::Note) -> egui::text::LayoutJob {
    let font = egui::TextStyle::Body.resolve(ui.style());
    let plain = egui::TextFormat::simple(font.clone(), ui.visuals().text_color());
    let name = egui::TextFormat::simple(font, ui.visuals().hyperlink_color);
    let mut job = egui::text::LayoutJob::default();
    let mut rest = n.text.as_str();
    while let Some((at, m)) = n
        .mentions
        .iter()
        .map(|m| format!("@{}", m.name))
        .filter_map(|m| Some((rest.find(&m)?, m)))
        .min_by_key(|(at, m)| (*at, std::cmp::Reverse(m.len())))
    {
        job.append(&rest[..at], 0.0, plain.clone());
        job.append(&m, 0.0, name.clone());
        rest = &rest[at + m.len()..];
    }
    job.append(rest, 0.0, plain);
    job
}

fn note_card(
    ui: &mut egui::Ui,
    set: &NoteSet,
    note: &notes::Note,
    around: &Around<'_>,
    generation: u64,
    st: &mut PanelUi,
    pending: &mut Vec<(&'static str, Value)>,
) {
    let time = clock(&note.created);
    if note.kind == Kind::Narration {
        ui.horizontal_wrapped(|ui| {
            ui.label(egui::RichText::new(&time).small().weak().monospace());
            ui.label(egui::RichText::new(&note.text).weak());
            if let Some(a) = &note.anchor
                && ui.small_button("Show").clicked()
            {
                pending.push(("view.set", json!({ "region": to_show(a, around.mpp) })));
            }
        });
        return;
    }
    let may_write = around.writing.is_some();
    if let Some(r) = &note.resolved
        && !st.opened.contains(&note.id)
    {
        // Folded away: its first words, and who closed it.
        egui::Frame::group(ui.style())
            .corner_radius(6)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.add(egui::Label::new(egui::RichText::new(&note.text).weak()).truncate());
                ui.horizontal(|ui| {
                    let by = format!("Resolved by {}", r.by);
                    ui.label(egui::RichText::new(by).small().weak());
                    let show = ui
                        .small_button("Show")
                        .on_hover_text("Show the resolved note");
                    if show.clicked() {
                        st.opened.insert(note.id.clone());
                    }
                });
            });
        return;
    }
    let c = colour(note);
    egui::Frame::group(ui.style())
        .stroke(egui::Stroke::new(1.0, c.gamma_multiply(0.6)))
        .corner_radius(6)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                if let Some(p) = set.pin_of(&note.id) {
                    badge(ui, &p.to_string(), c);
                }
                let kind = match note.kind {
                    Kind::Finding => "Finding",
                    Kind::Question => "Question for you",
                    Kind::Summary => "Summary",
                    Kind::Observation if note.by_person => "Note",
                    Kind::Observation => "Observation",
                    Kind::Reply => "Reply",
                    Kind::Narration => "",
                };
                ui.label(egui::RichText::new(kind).strong());
                if let Some(cl) = &note.class {
                    badge(ui, cl, c);
                }
                if let Some(conf) = note.confidence {
                    ui.label(
                        egui::RichText::new(format!("{} confidence", conf.name()))
                            .small()
                            .weak(),
                    );
                }
                ui.label(egui::RichText::new(&time).small().weak());
            });
            let editing = st.amending.as_ref().is_some_and(|(id, _)| *id == note.id);
            if editing {
                let mut save = false;
                let mut cancel = false;
                if let Some((_, text)) = &mut st.amending {
                    ui.add(
                        egui::TextEdit::multiline(text)
                            .desired_rows(2)
                            .desired_width(f32::INFINITY),
                    )
                    .accessible_name("Note");
                    ui.horizontal(|ui| {
                        save = ui.button("Save").clicked();
                        cancel = ui.button("Cancel").clicked();
                    });
                    if save && !text.trim().is_empty() {
                        pending.push((
                            "notes.review",
                            json!({"id": note.id, "decision": "amend", "text": text.trim()}),
                        ));
                    }
                }
                if save || cancel {
                    st.amending = None;
                }
            } else {
                ui.label(words(ui, note));
            }
            if let Some(o) = note.review.as_ref().and_then(|r| r.original.as_ref()) {
                ui.label(
                    egui::RichText::new(format!("The agent wrote: {}", o.text))
                        .small()
                        .weak(),
                );
            }
            if let Some(a) = &note.anchor {
                ui.horizontal(|ui| {
                    if ui
                        .small_button(format!("Show {}", a.describe(around.mpp)))
                        .on_hover_text("Fit this place in the view")
                        .clicked()
                    {
                        pending.push(("view.set", json!({ "region": to_show(a, around.mpp) })));
                    }
                });
            }
            if note.kind == Kind::Finding {
                ui.horizontal_wrapped(|ui| match &note.review {
                    None => {
                        ui.label(egui::RichText::new("Proposed").small().weak());
                        if ui.button("Accept").clicked() {
                            pending.push((
                                "notes.review",
                                json!({"id": note.id, "decision": "accept"}),
                            ));
                        }
                        if ui.button("Reject").clicked() {
                            pending.push((
                                "notes.review",
                                json!({"id": note.id, "decision": "reject"}),
                            ));
                        }
                        if !editing
                            && ui
                                .button("Edit")
                                .on_hover_text(
                                    "Accept it in your own words; the agent's stay on record",
                                )
                                .clicked()
                        {
                            st.amending = Some((note.id.clone(), note.text.clone()));
                        }
                        if note.anchor.is_some()
                            && ui
                                .button("Make annotation")
                                .on_hover_text(
                                    "Accept it and draw it as an annotation, with its class",
                                )
                                .clicked()
                        {
                            pending.push((
                                "notes.review",
                                json!({"id": note.id, "decision": "promote"}),
                            ));
                        }
                    }
                    Some(r) => {
                        let word = match r.decision {
                            Decision::Accepted => "Accepted",
                            Decision::Amended => "Amended",
                            Decision::Rejected => "Rejected",
                            Decision::Promoted => "Made an annotation",
                        };
                        ui.label(
                            egui::RichText::new(format!("{word} by {}", r.by))
                                .small()
                                .color(c),
                        );
                        if ui.small_button("Undo").clicked() {
                            pending.push((
                                "notes.review",
                                json!({"id": note.id, "decision": "clear"}),
                            ));
                        }
                    }
                });
            }
            // Replies, oldest first.
            for r in set
                .notes
                .iter()
                .filter(|r| r.reply_to.as_deref() == Some(note.id.as_str()))
            {
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        egui::RichText::new(format!("{}:", r.author))
                            .small()
                            .strong(),
                    );
                    if !r.by_person {
                        badge(ui, "AI", AI);
                    }
                    ui.label(words(ui, r));
                });
            }
            let answered = set
                .notes
                .iter()
                .any(|r| r.reply_to.as_deref() == Some(note.id.as_str()) && r.by_person);
            if note.kind == Kind::Question && !answered && note.resolved.is_none() && may_write {
                if !note.options.is_empty() {
                    ui.horizontal_wrapped(|ui| {
                        for o in &note.options {
                            if ui.button(o).clicked() {
                                pending.push((
                                    "notes.post",
                                    json!({"kind": "reply", "reply_to": note.id, "text": o}),
                                ));
                            }
                        }
                    });
                }
                let draft = st.replies.entry(note.id.clone()).or_default();
                ui.horizontal(|ui| {
                    let edit = ui
                        .add(
                            egui::TextEdit::singleline(draft)
                                .hint_text("Reply…")
                                .desired_width(ui.available_width() - 60.0),
                        )
                        .accessible_name("Reply");
                    let send = ui.button("Send").clicked()
                        || (edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)));
                    if send && !draft.trim().is_empty() {
                        pending.push((
                            "notes.post",
                            json!({"kind": "reply", "reply_to": note.id, "text": draft.trim()}),
                        ));
                        draft.clear();
                    }
                });
            } else if st.replying.as_ref().is_some_and(|(id, _)| *id == note.id) {
                let say = NoteBox {
                    label: "Write a reply",
                    hint: "Reply",
                    send: "Reply",
                    about: "",
                    cancel: true,
                };
                let people = around.people();
                let wrote = st
                    .replying
                    .as_mut()
                    .and_then(|(_, d)| note_box(ui, &note.id, d, people, &say));
                match wrote {
                    Some(Wrote::Send(text, mentions)) => {
                        pending.push((
                            "notes.post",
                            json!({"kind": "reply", "reply_to": note.id, "text": text, "mentions": mentions}),
                        ));
                        st.sent = Some((Sent::Reply, generation));
                    }
                    Some(Wrote::Cancel) => st.replying = None,
                    None => {}
                }
            } else if may_write {
                ui.horizontal_wrapped(|ui| {
                    if let Some(r) = &note.resolved {
                        let by = format!("Resolved by {}", r.by);
                        ui.label(egui::RichText::new(by).small().weak());
                    }
                    if ui.small_button("Reply").clicked() {
                        st.replying = Some((note.id.clone(), Draft::asked_for()));
                    }
                    let mut resolve = |ui: &mut egui::Ui, label: &str, tip: &str, on: bool| {
                        if ui.small_button(label).on_hover_text(tip).clicked() {
                            st.opened.remove(&note.id);
                            let args = json!({ "id": note.id, "resolved": on });
                            pending.push(("notes.resolve", args));
                        }
                    };
                    let replied = set
                        .notes
                        .iter()
                        .any(|r| r.reply_to.as_deref() == Some(note.id.as_str()));
                    if note.resolved.is_some() {
                        resolve(ui, "Reopen", "Take the note up again", false);
                    } else if note.kind != Kind::Finding || replied {
                        let tip = "Close this note: it folds away, and nobody it mentions is waited for";
                        resolve(ui, "Resolve", tip, true);
                    }
                });
            }
        });
}

// ---- the canvas ----

/// The pin's radius on screen, in points.
const PIN: f32 = 11.0;

/// Where on screen a note's pin is, given its anchor's rectangle there.
fn pin_at(a: &Anchor, r: egui::Rect) -> egui::Pos2 {
    if matches!(a, Anchor::Point { .. }) || r.width() < 8.0 {
        r.center() - egui::vec2(0.0, 14.0)
    } else {
        r.right_top() + egui::vec2(0.0, -2.0)
    }
}

impl Notes {
    /// The note whose pin is at `at` on screen, the nearest within `reach`.
    pub fn pin_under(
        &self,
        to_screen: &dyn Fn([f64; 2]) -> egui::Pos2,
        at: egui::Pos2,
        reach: f32,
    ) -> Option<String> {
        self.set
            .pins()
            .into_iter()
            .filter_map(|(note, _)| {
                let a = note.anchor.as_ref()?;
                let r = a.rect();
                let r = egui::Rect::from_two_pos(to_screen([r[0], r[1]]), to_screen([r[2], r[3]]));
                Some((pin_at(a, r).distance(at), note))
            })
            .filter(|(d, _)| *d <= reach)
            // An open note's pin is drawn over a resolved one's.
            .min_by(|(a, x), (b, y)| {
                let closed = |n: &notes::Note| n.resolved.is_some();
                closed(x).cmp(&closed(y)).then(a.total_cmp(b))
            })
            .map(|(_, note)| note.id.clone())
    }

    /// A pin was pressed: its note opens, unfolded and in view.
    pub fn pick(&mut self, id: String) {
        static PRESSES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let n = PRESSES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.ui.opened.insert(id.clone());
        self.ui.scroll_to = Some(id.clone());
        self.picked = Some((id, n));
    }
}

/// How strongly a resolved note is drawn beside an open one.
const RESOLVED: f32 = 0.45;

/// The pins in the order to draw them: resolved notes first, so that they
/// never cover one that still waits for an answer.
fn drawn(set: &notes::NoteSet) -> Vec<(&notes::Note, usize)> {
    let mut pins: Vec<_> = set.pins().into_iter().collect();
    pins.sort_by_key(|(note, _)| note.resolved.is_none());
    pins
}

/// Draw pins, outlines and the focus box. `to_screen` maps level-0 slide
/// pixels to the canvas.
pub fn paint(
    painter: &egui::Painter,
    n: &mut Notes,
    to_screen: &dyn Fn([f64; 2]) -> egui::Pos2,
    hover: Option<egui::Pos2>,
    now: f64,
) -> bool {
    let rect_of =
        |r: [f64; 4]| egui::Rect::from_two_pos(to_screen([r[0], r[1]]), to_screen([r[2], r[3]]));
    let clip = painter.clip_rect();
    if n.show_trail
        && let Some(l) = &mut n.looked
    {
        let t = l.texture.get_or_insert_with(|| {
            painter.ctx().load_texture(
                "agent-looked",
                l.image.clone(),
                egui::TextureOptions::NEAREST,
            )
        });
        let uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
        let at = rect_of([0.0, 0.0, l.size[0], l.size[1]]);
        painter.image(t.id(), at, uv, egui::Color32::WHITE);
    }
    if n.show_trail {
        let last = n.trail.len();
        for (i, r) in n.trail.iter().enumerate() {
            let r = rect_of(*r);
            if !clip.intersects(r) {
                continue;
            }
            // Older regions fade.
            let a = 0.15 + 0.5 * (i + 1) as f32 / last as f32;
            painter.rect_stroke(
                r,
                0.0,
                egui::Stroke::new(1.0, AI.gamma_multiply(a)),
                egui::StrokeKind::Inside,
            );
        }
    }
    let mut hovered: Option<(&notes::Note, egui::Pos2)> = None;
    for (note, pin) in drawn(&n.set) {
        let Some(a) = &note.anchor else { continue };
        let strength = if note.resolved.is_some() {
            RESOLVED
        } else {
            1.0
        };
        let c = colour(note).gamma_multiply(strength);
        let white = egui::Color32::WHITE.gamma_multiply(strength);
        let r = rect_of(a.rect());
        if !clip.expand(40.0).intersects(r.expand(1.0)) {
            continue;
        }
        match a {
            Anchor::Point { .. } => {}
            Anchor::Polygon { points } => {
                let pts: Vec<egui::Pos2> = points.iter().map(|p| to_screen(*p)).collect();
                let mut closed = pts.clone();
                closed.push(pts[0]);
                painter.extend(egui::Shape::dashed_line(
                    &closed,
                    egui::Stroke::new(2.0, c),
                    6.0,
                    4.0,
                ));
            }
            _ if r.width() > 4.0 || r.height() > 4.0 => {
                let pts = [
                    r.left_top(),
                    r.right_top(),
                    r.right_bottom(),
                    r.left_bottom(),
                    r.left_top(),
                ];
                painter.extend(egui::Shape::dashed_line(
                    &pts,
                    egui::Stroke::new(2.0, c),
                    6.0,
                    4.0,
                ));
            }
            _ => {}
        }
        let at = pin_at(a, r);
        painter.circle(at, PIN, c, egui::Stroke::new(1.5, white));
        painter.text(
            at,
            egui::Align2::CENTER_CENTER,
            pin.to_string(),
            egui::FontId::proportional(12.0),
            white,
        );
        if hover.is_some_and(|h| h.distance(at) < 12.0) {
            hovered = Some((note, at));
        }
    }
    let mut animating = false;
    if let Some(f) = &mut n.focus {
        let since = *f.since.get_or_insert(now);
        let age = now - since;
        if age > FOCUS_SECS + 1.0 {
            n.focus = None;
        } else {
            let alpha = if age < FOCUS_SECS {
                1.0
            } else {
                (FOCUS_SECS + 1.0 - age) as f32
            };
            let c = AI.gamma_multiply(alpha);
            let r = rect_of(f.rect);
            painter.rect_stroke(r, 4.0, egui::Stroke::new(2.0, c), egui::StrokeKind::Outside);
            let galley = painter.layout_no_wrap(
                f.label.clone(),
                egui::FontId::proportional(12.0),
                egui::Color32::from_rgb(0x1a, 0x0f, 0x33).gamma_multiply(alpha),
            );
            let pos = r.left_top() + egui::vec2(-2.0, -galley.size().y - 6.0);
            let bg = egui::Rect::from_min_size(pos, galley.size() + egui::vec2(12.0, 6.0));
            painter.rect_filled(bg, 4.0, c);
            painter.galley(pos + egui::vec2(6.0, 3.0), galley, egui::Color32::WHITE);
            animating = true;
        }
    }
    if let Some((note, at)) = hovered {
        let galley = painter.layout(
            note.text.clone(),
            egui::FontId::proportional(13.0),
            egui::Color32::from_gray(235),
            320.0,
        );
        let pos = at + egui::vec2(16.0, -8.0);
        let bg = egui::Rect::from_min_size(pos, galley.size() + egui::vec2(16.0, 12.0));
        painter.rect_filled(
            bg,
            6.0,
            egui::Color32::from_rgba_unmultiplied(22, 25, 29, 240),
        );
        painter.galley(pos + egui::vec2(8.0, 6.0), galley, egui::Color32::WHITE);
    }
    animating
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #791: two notes at one place, the second resolved.
    #[test]
    fn a_resolved_notes_pin_is_behind_the_open_ones() {
        let note = |id: &str, resolved: bool| {
            json!({
                "id": id, "session": "s1", "kind": "observation", "text": "Fold", "by_person": true,
                "author": "A", "anchor": { "type": "point", "at": [100.0, 100.0] },
                "resolved": resolved.then(|| json!({ "by": "someone" })),
            })
        };
        let set = json!({ "notes": [note("open", false), note("closed", true)] });
        let set: notes::NoteSet = serde_json::from_value(set).expect("notes");
        let ids: Vec<_> = drawn(&set)
            .iter()
            .map(|(n, k)| (n.id.clone(), *k))
            .collect();
        assert_eq!(ids, [("closed".to_owned(), 2), ("open".to_owned(), 1)]);
        let n = Notes {
            set,
            ..Default::default()
        };
        // Nearer the resolved one's pin, but both are under the finger.
        let at = egui::pos2(100.0, 86.0);
        let on = |p: [f64; 2]| egui::pos2(p[0] as f32, p[1] as f32);
        assert_eq!(n.pin_under(&on, at, 20.0).as_deref(), Some("open"));
    }

    #[test]
    fn what_an_agent_says_is_purple_until_a_person_decides() {
        let note = |kind: &str, by_person: bool, decision: Option<&str>| -> egui::Color32 {
            let review = decision.map(|d| json!({ "decision": d, "by": "someone" }));
            let n = json!({
                "id": "n1", "session": "s1", "kind": kind, "text": "Mitosis",
                "author": "Agent", "by_person": by_person, "review": review,
            });
            colour(&serde_json::from_value(n).expect("a note"))
        };
        for kind in ["finding", "question", "observation", "summary"] {
            assert_eq!(note(kind, false, None), AI, "{kind}");
        }
        assert_eq!(note("finding", false, Some("accepted")), ACCEPTED);
        assert_eq!(note("finding", false, Some("rejected")), REJECTED);
        assert_ne!(note("observation", true, None), AI);
    }
}
