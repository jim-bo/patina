//! Agent notes (Phase 15): short notes an agent posts about a slide while it
//! reads it, each optionally pinned to a place on the image, grouped into
//! sessions. People see them live in the Notes panel and as pins on the
//! canvas, and review the findings. See `docs/notes.md`.
//!
//! A note is what the agent chooses to say (narration, an observation, a
//! finding, a summary, a question), never its hidden reasoning. Notes are
//! text-first and time-ordered, kept apart from annotations, which are
//! geometry-first; a finding can be turned into an annotation.
//!
//! This module is the data model and its rules: the store keeps a slide's
//! [`NoteSet`] as JSON ([`NoteSet::encode`]), the app and the server apply
//! the commands.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The longest note text, in bytes.
pub const MAX_TEXT: usize = 4096;
/// The most notes one session may post.
pub const MAX_PER_SESSION: usize = 2000;
/// The most notes a slide keeps.
pub const MAX_PER_SLIDE: usize = 10_000;
/// The most options a question may offer.
pub const MAX_OPTIONS: usize = 8;

/// What a note is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// What the agent is doing now ("scanning the sinus at 10x").
    Narration,
    /// Something it sees, not a claim to check.
    Observation,
    /// A claim a person should check: proposed until reviewed.
    Finding,
    /// The slide-level read.
    Summary,
    /// A question for the person.
    Question,
    /// An answer to a question or a comment on a note.
    Reply,
}

impl Kind {
    pub const ALL: [Kind; 6] = [
        Kind::Narration,
        Kind::Observation,
        Kind::Finding,
        Kind::Summary,
        Kind::Question,
        Kind::Reply,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Kind::Narration => "narration",
            Kind::Observation => "observation",
            Kind::Finding => "finding",
            Kind::Summary => "summary",
            Kind::Question => "question",
            Kind::Reply => "reply",
        }
    }

    pub fn parse(s: &str) -> Result<Kind, String> {
        Kind::ALL
            .into_iter()
            .find(|k| k.name() == s)
            .ok_or_else(|| {
                format!(
                    "unknown kind {s:?}: use one of {}",
                    Kind::ALL.map(Kind::name).join(", ")
                )
            })
    }

    /// Whether the note gets a numbered pin when it has an anchor.
    pub fn pinned(self) -> bool {
        matches!(self, Kind::Finding | Kind::Question | Kind::Observation)
    }
}

/// How sure the agent says it is. Words, not numbers: a model's stated
/// probabilities are poorly calibrated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Confidence {
    Low,
    Medium,
    High,
}

impl Confidence {
    pub fn parse(s: &str) -> Result<Confidence, String> {
        match s {
            "low" => Ok(Confidence::Low),
            "medium" => Ok(Confidence::Medium),
            "high" => Ok(Confidence::High),
            _ => Err(format!("unknown confidence {s:?}: use low, medium or high")),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Confidence::Low => "low",
            Confidence::Medium => "medium",
            Confidence::High => "high",
        }
    }
}

/// Where on the image a note points. Level-0 slide pixels.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Anchor {
    /// A rectangle `[x0, y0, x1, y1]`.
    Region { rect: [f64; 4] },
    /// One point.
    Point { at: [f64; 2] },
    /// A closed outline.
    Polygon { points: Vec<[f64; 2]> },
    /// Annotations by id, with their bounds when posted.
    Annotations { ids: Vec<String>, rect: [f64; 4] },
    /// The view the agent was looking at: its visible region and zoom.
    View { rect: [f64; 4], zoom: f64 },
}

impl Anchor {
    /// The anchor's bounds `[x0, y0, x1, y1]`.
    pub fn rect(&self) -> [f64; 4] {
        match self {
            Anchor::Region { rect }
            | Anchor::Annotations { rect, .. }
            | Anchor::View { rect, .. } => *rect,
            Anchor::Point { at } => [at[0], at[1], at[0], at[1]],
            Anchor::Polygon { points } => bounds(points),
        }
    }

    /// A short description for a chip: "Region, 1.9 × 1.5 mm".
    pub fn describe(&self, mpp: Option<f64>) -> String {
        let r = self.rect();
        let size = |w: f64, h: f64| match mpp {
            Some(m) if m > 0.0 => {
                let (w, h) = (w * m, h * m);
                if w.max(h) >= 1000.0 {
                    format!("{:.1} × {:.1} mm", w / 1000.0, h / 1000.0)
                } else {
                    format!("{w:.0} × {h:.0} µm")
                }
            }
            _ => format!("{w:.0} × {h:.0} px"),
        };
        match self {
            Anchor::Point { .. } => "Point".into(),
            Anchor::Region { .. } => format!("Region, {}", size(r[2] - r[0], r[3] - r[1])),
            Anchor::Polygon { .. } => format!("Outline, {}", size(r[2] - r[0], r[3] - r[1])),
            Anchor::Annotations { ids, .. } => match ids.len() {
                1 => "1 annotation".into(),
                n => format!("{n} annotations"),
            },
            Anchor::View { .. } => format!("View, {}", size(r[2] - r[0], r[3] - r[1])),
        }
    }

    fn check(&self) -> Result<(), String> {
        let finite = |v: &[f64]| v.iter().all(|x| x.is_finite());
        let ok = match self {
            Anchor::Region { rect }
            | Anchor::Annotations { rect, .. }
            | Anchor::View { rect, .. } => finite(rect) && rect[2] >= rect[0] && rect[3] >= rect[1],
            Anchor::Point { at } => finite(at),
            Anchor::Polygon { points } => {
                (3..=10_000).contains(&points.len()) && points.iter().all(|p| finite(p))
            }
        };
        if ok {
            Ok(())
        } else {
            Err("anchor: coordinates must be finite, regions [x0, y0, x1, y1] with x1 >= x0 and y1 >= y0, outlines 3 to 10,000 points".into())
        }
    }
}

fn bounds(points: &[[f64; 2]]) -> [f64; 4] {
    let mut r = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
    for p in points {
        r = [
            r[0].min(p[0]),
            r[1].min(p[1]),
            r[2].max(p[0]),
            r[3].max(p[1]),
        ];
    }
    if points.is_empty() { [0.0; 4] } else { r }
}

fn rect4(v: &Value) -> Option<[f64; 4]> {
    let a = v.as_array().filter(|a| a.len() == 4)?;
    let mut r = [0.0; 4];
    for (i, x) in a.iter().enumerate() {
        r[i] = x.as_f64()?;
    }
    Some(r)
}

fn pt(v: &Value) -> Option<[f64; 2]> {
    let a = v.as_array().filter(|a| a.len() == 2)?;
    Some([a[0].as_f64()?, a[1].as_f64()?])
}

/// What an `anchor` argument asks for before the app resolves the parts
/// that need its state (the current view, the selection, annotation ids).
#[derive(Debug, Clone, PartialEq)]
pub enum AnchorArg {
    Exact(Anchor),
    /// `"view"`: the current view.
    View,
    /// `"selection"`: the selected annotations.
    Selection,
    /// `{"annotations": [...]}`: these annotations.
    Annotations(Vec<String>),
}

/// Read an `anchor` argument: `"view"`, `"selection"`, `{"region": [x0,
/// y0, x1, y1]}`, `{"point": [x, y]}`, `{"polygon": [[x, y], ...]}` or
/// `{"annotations": [id, ...]}`.
pub fn parse_anchor(v: &Value) -> Result<AnchorArg, String> {
    const HELP: &str = "anchor must be \"view\", \"selection\", {\"region\": [x0, y0, x1, y1]}, {\"point\": [x, y]}, {\"polygon\": [[x, y], ...]} or {\"annotations\": [id, ...]}, in level-0 slide pixels";
    let a = match v {
        Value::String(s) if s == "view" => return Ok(AnchorArg::View),
        Value::String(s) if s == "selection" => return Ok(AnchorArg::Selection),
        Value::Object(o) if o.len() == 1 => {
            let (k, x) = o.iter().next().expect("one key");
            match k.as_str() {
                "region" => Anchor::Region {
                    rect: rect4(x).ok_or(HELP)?,
                },
                "point" => Anchor::Point {
                    at: pt(x).ok_or(HELP)?,
                },
                "polygon" => Anchor::Polygon {
                    points: x
                        .as_array()
                        .ok_or(HELP)?
                        .iter()
                        .map(pt)
                        .collect::<Option<Vec<_>>>()
                        .ok_or(HELP)?,
                },
                "annotations" => {
                    let ids = x
                        .as_array()
                        .ok_or(HELP)?
                        .iter()
                        .map(|i| i.as_str().map(str::to_owned))
                        .collect::<Option<Vec<_>>>()
                        .filter(|v| !v.is_empty())
                        .ok_or(HELP)?;
                    return Ok(AnchorArg::Annotations(ids));
                }
                _ => return Err(HELP.into()),
            }
        }
        _ => return Err(HELP.into()),
    };
    // Region corners in either order are the same region.
    let a = match a {
        Anchor::Region { rect } => Anchor::Region {
            rect: [
                rect[0].min(rect[2]),
                rect[1].min(rect[3]),
                rect[0].max(rect[2]),
                rect[1].max(rect[3]),
            ],
        },
        a => a,
    };
    a.check()?;
    Ok(AnchorArg::Exact(a))
}

/// A person's decision on a finding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    Accepted,
    Rejected,
    /// Turned into an annotation.
    Promoted,
}

impl Decision {
    pub fn parse(s: &str) -> Result<Decision, String> {
        match s {
            "accept" | "accepted" => Ok(Decision::Accepted),
            "reject" | "rejected" => Ok(Decision::Rejected),
            "promote" | "promoted" => Ok(Decision::Promoted),
            _ => Err(format!(
                "unknown decision {s:?}: use accept, reject or promote"
            )),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Decision::Accepted => "accepted",
            Decision::Rejected => "rejected",
            Decision::Promoted => "promoted",
        }
    }
}

/// Who decided a finding, and when.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Review {
    pub decision: Decision,
    pub by: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    /// The annotation a promoted finding became.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub annotation: Option<String>,
}

/// A session's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionStatus {
    Live,
    /// A person paused it: the agent's notes and window calls wait.
    Paused,
    /// A person stopped it: the agent may not go on on this slide until
    /// they resume it.
    Stopped,
    Done,
}

impl SessionStatus {
    pub fn name(self) -> &'static str {
        match self {
            SessionStatus::Live => "live",
            SessionStatus::Paused => "paused",
            SessionStatus::Stopped => "stopped",
            SessionStatus::Done => "done",
        }
    }
}

/// What a person does to an agent's session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Control {
    Pause,
    Resume,
    Stop,
}

impl Control {
    pub fn parse(s: &str) -> Result<Control, String> {
        match s {
            "pause" => Ok(Control::Pause),
            "resume" => Ok(Control::Resume),
            "stop" => Ok(Control::Stop),
            _ => Err(format!("unknown control {s:?}: use pause, resume or stop")),
        }
    }
}

/// One agent run: the notes it posted belong to it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Session {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub goal: String,
    /// The agent's name as it gives it ("Claude Code"), else "agent".
    pub agent: String,
    /// `mcp` (an external agent), `assistant` (built in), `workflow`,
    /// `study` or `person`.
    pub source: String,
    /// The account the agent acts for.
    pub user: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub status: SessionStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<String>,
    /// The person who paused or stopped it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held_by: Option<String>,
    /// The note set's [`NoteSet::rev`] when it last changed.
    #[serde(default)]
    pub changed: u64,
}

/// One note.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Note {
    pub id: String,
    pub session: String,
    pub kind: Kind,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor: Option<Anchor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confidence: Option<Confidence>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub class: Option<String>,
    /// A question's answers to pick from.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<String>,
    /// Action-log entries (their `seq`) whose results back the note, so
    /// numbers come from tools rather than the model's text.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence: Vec<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<String>,
    /// Who wrote it: the agent's name, or a person's.
    pub author: String,
    /// True when a person wrote it.
    #[serde(default)]
    pub by_person: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<Review>,
    #[serde(default)]
    pub revision: u32,
    /// The note set's [`NoteSet::rev`] when it last changed (posted,
    /// edited or reviewed): `notes.wait` reports what changed since.
    #[serde(default)]
    pub changed: u64,
}

impl Note {
    /// A finding nobody has decided yet.
    pub fn proposed(&self) -> bool {
        self.kind == Kind::Finding && self.review.is_none()
    }
}

/// What a post asks for, after the app has resolved the anchor.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Post {
    pub session: Option<String>,
    pub kind: Option<Kind>,
    pub text: String,
    pub anchor: Option<Anchor>,
    pub confidence: Option<Confidence>,
    pub class: Option<String>,
    pub options: Vec<String>,
    pub evidence: Vec<u64>,
    pub reply_to: Option<String>,
}

/// Who is posting.
#[derive(Debug, Clone)]
pub struct Author {
    /// A person's name, or the agent's.
    pub name: String,
    pub by_person: bool,
    /// The account (a person's own name, or whom the agent acts for).
    pub user: String,
    pub source: String,
}

/// A slide's notes and their sessions.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct NoteSet {
    #[serde(default)]
    pub sessions: Vec<Session>,
    #[serde(default)]
    pub notes: Vec<Note>,
    /// The last number given to a session or note id.
    #[serde(default)]
    pub seq: u64,
    /// Goes up on every change made through [`NoteSet::apply`], so a
    /// window can tell cheaply whether it has the latest notes.
    #[serde(default)]
    pub rev: u64,
}

/// One change to a slide's notes. The app resolves anchors first
/// ("view", "selection"), so an op carries only exact anchors and can be
/// sent to the slide's server, which applies it to its own copy as the
/// signed-in user (see [`NoteSet::apply`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Op {
    Start {
        title: String,
        #[serde(default)]
        goal: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
    },
    Post(Post),
    /// A field left out stays as it is; `null` clears it.
    Update {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
        #[serde(
            default,
            deserialize_with = "present",
            skip_serializing_if = "Option::is_none"
        )]
        anchor: Option<Option<Anchor>>,
        #[serde(
            default,
            deserialize_with = "present",
            skip_serializing_if = "Option::is_none"
        )]
        confidence: Option<Option<Confidence>>,
        #[serde(
            default,
            deserialize_with = "present",
            skip_serializing_if = "Option::is_none"
        )]
        class: Option<Option<String>>,
    },
    /// `decision: null` clears a person's decision.
    Review {
        id: String,
        decision: Option<Decision>,
    },
    /// A person pauses, resumes or stops an agent's session.
    Control {
        session: String,
        state: Control,
    },
    /// Ends `session`, or the author's latest live one, after posting the
    /// summary when there is one.
    End {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        summary: Option<String>,
    },
}

/// Why a held agent may not go on.
pub fn held_error(s: &Session) -> String {
    let by = s.held_by.as_deref().unwrap_or("a person");
    match s.status {
        SessionStatus::Paused => format!(
            "{by} paused your session {} on this slide: wait (notes_wait returns when they resume it) and do nothing else here until then",
            s.id
        ),
        _ => format!(
            "{by} stopped your session {} on this slide: stop working on it, and tell your user",
            s.id
        ),
    }
}

/// A field that is present, even as `null`.
fn present<'de, T, D>(d: D) -> Result<Option<T>, D::Error>
where
    T: Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    T::deserialize(d).map(Some)
}

/// What [`NoteSet::apply`] made: the new session's or note's id (`End`
/// gives its session and the summary note).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Applied {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
}

impl NoteSet {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.notes.is_empty() && self.sessions.is_empty()
    }

    pub fn encode(&self) -> String {
        serde_json::to_string(self).expect("notes serialise")
    }

    pub fn decode(s: &str) -> Result<NoteSet, String> {
        serde_json::from_str(s).map_err(|e| format!("notes: {e}"))
    }

    /// Make one change as `who`, with every rule the methods below keep,
    /// and count it in [`NoteSet::rev`]. Nothing changes on an error.
    pub fn apply(&mut self, op: Op, who: &Author, now: Option<String>) -> Result<Applied, String> {
        let mut next = self.clone();
        let out = match op {
            Op::Start { title, goal, model } => {
                let id = next.start(&title, &goal, who, model, now)?;
                Applied {
                    session: Some(id.clone()),
                    id: Some(id),
                }
            }
            Op::Post(p) => {
                let id = next.post(p, who, now)?;
                let session = next.note(&id).map(|n| n.session.clone());
                Applied {
                    id: Some(id),
                    session,
                }
            }
            Op::Update {
                id,
                text,
                anchor,
                confidence,
                class,
            } => {
                next.update(&id, who, text, anchor, confidence, class)?;
                Applied {
                    id: Some(id),
                    session: None,
                }
            }
            Op::Review { id, decision } => {
                next.review(&id, decision, who, now, None)?;
                Applied {
                    id: Some(id),
                    session: None,
                }
            }
            Op::Control { session, state } => {
                next.control(&session, state, who, now)?;
                Applied {
                    id: None,
                    session: Some(session),
                }
            }
            Op::End { session, summary } => {
                let session = match session {
                    Some(s) => s,
                    None => next
                        .current(who)
                        .map(|s| s.id.clone())
                        .ok_or("session: you have no live session on this slide")?,
                };
                let id = match summary {
                    Some(text) => Some(next.post(
                        Post {
                            session: Some(session.clone()),
                            kind: Some(Kind::Summary),
                            text,
                            ..Default::default()
                        },
                        who,
                        now.clone(),
                    )?),
                    None => None,
                };
                next.end(&session, who, now)?;
                Applied {
                    id,
                    session: Some(session),
                }
            }
        };
        next.rev += 1;
        // Stamp what this change touched. Notes and sessions are only ever
        // added at the end, so the old ones line up by position.
        let rev = next.rev;
        for (i, n) in next.notes.iter_mut().enumerate() {
            if self.notes.get(i) != Some(n) {
                n.changed = rev;
            }
        }
        for (i, x) in next.sessions.iter_mut().enumerate() {
            if self.sessions.get(i) != Some(x) {
                x.changed = rev;
            }
        }
        *self = next;
        Ok(out)
    }

    fn next(&mut self, prefix: &str) -> String {
        self.seq += 1;
        format!("{prefix}{}", self.seq)
    }

    pub fn session(&self, id: &str) -> Option<&Session> {
        self.sessions.iter().find(|s| s.id == id)
    }

    pub fn note(&self, id: &str) -> Option<&Note> {
        self.notes.iter().find(|n| n.id == id)
    }

    /// Start a session and return its id.
    pub fn start(
        &mut self,
        title: &str,
        goal: &str,
        agent: &Author,
        model: Option<String>,
        now: Option<String>,
    ) -> Result<String, String> {
        if let Some(h) = self.held(agent) {
            return Err(held_error(h));
        }
        let title = title.trim();
        if title.is_empty() || title.len() > 200 {
            return Err("title: 1 to 200 characters".into());
        }
        if goal.len() > MAX_TEXT {
            return Err(format!("goal: at most {MAX_TEXT} bytes"));
        }
        let id = self.next("s");
        self.sessions.push(Session {
            id: id.clone(),
            title: title.to_owned(),
            goal: goal.trim().to_owned(),
            agent: agent.name.clone(),
            source: agent.source.clone(),
            user: agent.user.clone(),
            model,
            status: SessionStatus::Live,
            started: now,
            ended: None,
            held_by: None,
            changed: 0,
        });
        Ok(id)
    }

    /// The live session an author's notes go to when they name none: their
    /// latest live one.
    pub fn current(&self, author: &Author) -> Option<&Session> {
        self.sessions.iter().rev().find(|s| {
            s.status == SessionStatus::Live && s.agent == author.name && s.user == author.user
        })
    }

    /// The author's latest session a person has paused or stopped, if
    /// that is where they stand on this slide: an agent so held may not
    /// post or start another session here until the person resumes it.
    pub fn held(&self, author: &Author) -> Option<&Session> {
        if author.by_person {
            return None;
        }
        self.sessions
            .iter()
            .rev()
            .find(|s| s.agent == author.name && s.user == author.user)
            .filter(|s| matches!(s.status, SessionStatus::Paused | SessionStatus::Stopped))
    }

    /// A person pauses, resumes or stops an agent's session.
    pub fn control(
        &mut self,
        id: &str,
        state: Control,
        by: &Author,
        now: Option<String>,
    ) -> Result<(), String> {
        if !by.by_person {
            return Err("only a person pauses, resumes or stops a session".into());
        }
        let s = self
            .sessions
            .iter_mut()
            .find(|s| s.id == id)
            .ok_or_else(|| format!("no session {id} on this slide"))?;
        match (state, s.status) {
            (_, SessionStatus::Done) => return Err(format!("session {id} has ended")),
            (Control::Pause, SessionStatus::Live) => {
                s.status = SessionStatus::Paused;
                s.held_by = Some(by.name.clone());
            }
            (Control::Stop, SessionStatus::Live | SessionStatus::Paused) => {
                s.status = SessionStatus::Stopped;
                s.held_by = Some(by.name.clone());
                s.ended = now;
            }
            (Control::Resume, SessionStatus::Paused | SessionStatus::Stopped) => {
                s.status = SessionStatus::Live;
                s.held_by = None;
                s.ended = None;
            }
            (state, status) => {
                return Err(format!(
                    "session {id} is {}; it can't {}",
                    status.name(),
                    match state {
                        Control::Pause => "be paused",
                        Control::Resume => "be resumed",
                        Control::Stop => "be stopped",
                    }
                ));
            }
        }
        Ok(())
    }

    /// What changed after revision `since` that `me` did not do: others'
    /// notes (people's replies and requests, other agents' posts), reviews
    /// of my findings, and my sessions (paused, resumed or stopped).
    pub fn changes_since(&self, since: u64, me: &Author) -> (Vec<&Note>, Vec<&Session>) {
        let mine = |n: &Note| n.author == me.name && n.by_person == me.by_person;
        let notes = self
            .notes
            .iter()
            .filter(|n| n.changed > since)
            .filter(|n| !mine(n) || n.review.is_some())
            .collect();
        let sessions = self
            .sessions
            .iter()
            .filter(|s| s.changed > since && s.agent == me.name && s.user == me.user)
            .collect();
        (notes, sessions)
    }

    /// Add a note; starts a session for the author when there is none.
    /// Returns the note's id.
    pub fn post(
        &mut self,
        p: Post,
        author: &Author,
        now: Option<String>,
    ) -> Result<String, String> {
        if let Some(h) = self.held(author) {
            return Err(held_error(h));
        }
        let text = p.text.trim();
        if text.is_empty() {
            return Err("text: say something".into());
        }
        if text.len() > MAX_TEXT {
            return Err(format!(
                "text: at most {MAX_TEXT} bytes (this is {}); split it into several notes",
                text.len()
            ));
        }
        if self.notes.len() >= MAX_PER_SLIDE {
            return Err(format!("this slide already has {MAX_PER_SLIDE} notes"));
        }
        if let Some(a) = &p.anchor {
            a.check()?;
        }
        if p.options.len() > MAX_OPTIONS
            || p.options
                .iter()
                .any(|o| o.trim().is_empty() || o.len() > 80)
        {
            return Err(format!(
                "options: at most {MAX_OPTIONS}, each 1 to 80 characters"
            ));
        }
        let kind = match (p.kind, &p.reply_to) {
            (Some(k), _) => k,
            (None, Some(_)) => Kind::Reply,
            (None, None) => Kind::Observation,
        };
        if !p.options.is_empty() && kind != Kind::Question {
            return Err("options: only a question offers options".into());
        }
        if let Some(r) = &p.reply_to
            && self.note(r).is_none()
        {
            return Err(format!("reply_to: no note {r} on this slide"));
        }
        if let Some(c) = &p.class
            && (c.trim().is_empty() || c.len() > 80)
        {
            return Err("class: 1 to 80 characters".into());
        }
        let session = match &p.session {
            Some(id) => {
                let s = self.session(id).ok_or_else(|| {
                    format!("session: no session {id} on this slide (notes.start begins one)")
                })?;
                if !author.by_person && (s.agent != author.name || s.user != author.user) {
                    return Err(format!("session {id} belongs to {}", s.agent));
                }
                if s.status != SessionStatus::Live && !author.by_person {
                    return Err(format!(
                        "session {id} has ended; notes.start begins a new one"
                    ));
                }
                id.clone()
            }
            None => match self.current(author) {
                Some(s) => s.id.clone(),
                None if author.by_person => self.start("Notes", "", author, None, now.clone())?,
                None => {
                    let title = format!("{} on this slide", author.name);
                    self.start(&title, "", author, None, now.clone())?
                }
            },
        };
        let in_session = self.notes.iter().filter(|n| n.session == session).count();
        if in_session >= MAX_PER_SESSION {
            return Err(format!(
                "session {session} has {MAX_PER_SESSION} notes, the most one session may post"
            ));
        }
        let id = self.next("n");
        self.notes.push(Note {
            id: id.clone(),
            session,
            kind,
            text: text.to_owned(),
            anchor: p.anchor,
            confidence: p.confidence,
            class: p.class.map(|c| c.trim().to_owned()),
            options: p.options.into_iter().map(|o| o.trim().to_owned()).collect(),
            evidence: p.evidence,
            reply_to: p.reply_to,
            author: author.name.clone(),
            by_person: author.by_person,
            created: now,
            review: None,
            revision: 0,
            changed: 0,
        });
        Ok(id)
    }

    /// Change a note's text, anchor, confidence or class. Agents change
    /// only their own notes, and not once a person has decided them.
    pub fn update(
        &mut self,
        id: &str,
        author: &Author,
        text: Option<String>,
        anchor: Option<Option<Anchor>>,
        confidence: Option<Option<Confidence>>,
        class: Option<Option<String>>,
    ) -> Result<(), String> {
        if let Some(h) = self.held(author) {
            return Err(held_error(h));
        }
        let n = self
            .notes
            .iter_mut()
            .find(|n| n.id == id)
            .ok_or_else(|| format!("no note {id} on this slide"))?;
        if n.by_person != author.by_person || n.author != author.name {
            return Err(format!(
                "note {id} is {}'s; only its author may change it",
                n.author
            ));
        }
        if n.review.is_some() && !author.by_person {
            return Err(format!(
                "note {id} has been reviewed by a person and is frozen"
            ));
        }
        if let Some(t) = text {
            let t = t.trim();
            if t.is_empty() || t.len() > MAX_TEXT {
                return Err(format!("text: 1 to {MAX_TEXT} bytes"));
            }
            n.text = t.to_owned();
        }
        if let Some(a) = anchor {
            if let Some(a) = &a {
                a.check()?;
            }
            n.anchor = a;
        }
        if let Some(c) = confidence {
            n.confidence = c;
        }
        if let Some(c) = class {
            n.class = c;
        }
        n.revision += 1;
        Ok(())
    }

    /// A person's decision on a finding (`None` takes it back).
    pub fn review(
        &mut self,
        id: &str,
        decision: Option<Decision>,
        by: &Author,
        now: Option<String>,
        annotation: Option<String>,
    ) -> Result<(), String> {
        if !by.by_person {
            return Err("only a person reviews findings".into());
        }
        let n = self
            .notes
            .iter_mut()
            .find(|n| n.id == id)
            .ok_or_else(|| format!("no note {id} on this slide"))?;
        if n.kind != Kind::Finding {
            return Err(format!("note {id} is a {}, not a finding", n.kind.name()));
        }
        n.review = decision.map(|decision| Review {
            decision,
            by: by.name.clone(),
            at: now,
            annotation,
        });
        n.revision += 1;
        Ok(())
    }

    /// End a session.
    pub fn end(&mut self, id: &str, author: &Author, now: Option<String>) -> Result<(), String> {
        let s = self
            .sessions
            .iter_mut()
            .find(|s| s.id == id)
            .ok_or_else(|| format!("no session {id} on this slide"))?;
        if !author.by_person && (s.agent != author.name || s.user != author.user) {
            return Err(format!("session {id} belongs to {}", s.agent));
        }
        if !author.by_person && matches!(s.status, SessionStatus::Paused | SessionStatus::Stopped) {
            return Err(held_error(s));
        }
        s.status = SessionStatus::Done;
        s.ended = now;
        Ok(())
    }

    /// The pin number of each anchored finding, question or observation,
    /// in posting order: 1, 2, 3, ...
    pub fn pins(&self) -> Vec<(&Note, usize)> {
        self.notes
            .iter()
            .filter(|n| n.anchor.is_some() && n.kind.pinned())
            .enumerate()
            .map(|(i, n)| (n, i + 1))
            .collect()
    }

    /// The pin number of one note.
    pub fn pin_of(&self, id: &str) -> Option<usize> {
        self.pins()
            .into_iter()
            .find(|(n, _)| n.id == id)
            .map(|(_, i)| i)
    }

    /// Findings nobody has decided yet.
    pub fn proposed(&self) -> usize {
        self.notes.iter().filter(|n| n.proposed()).count()
    }

    /// Questions without a reply.
    pub fn open_questions(&self) -> usize {
        self.notes
            .iter()
            .filter(|q| {
                q.kind == Kind::Question
                    && !self
                        .notes
                        .iter()
                        .any(|r| r.reply_to.as_deref() == Some(q.id.as_str()) && r.by_person)
            })
            .count()
    }
}

/// A note as commands return it.
pub fn note_json(set: &NoteSet, n: &Note, mpp: Option<f64>) -> Value {
    let mut v = serde_json::to_value(n).expect("note serialises");
    if let Some(p) = set.pin_of(&n.id) {
        v["pin"] = json!(p);
    }
    if let Some(a) = &n.anchor {
        v["anchor_label"] = json!(a.describe(mpp));
    }
    if n.kind == Kind::Finding {
        v["status"] = json!(n.review.as_ref().map_or("proposed", |r| r.decision.name()));
    }
    let replies: Vec<&str> = set
        .notes
        .iter()
        .filter(|r| r.reply_to.as_deref() == Some(n.id.as_str()))
        .map(|r| r.id.as_str())
        .collect();
    if !replies.is_empty() {
        v["replies"] = json!(replies);
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent() -> Author {
        Author {
            name: "Claude Code".into(),
            by_person: false,
            user: "jim".into(),
            source: "mcp".into(),
        }
    }

    fn person() -> Author {
        Author {
            name: "jim".into(),
            by_person: true,
            user: "jim".into(),
            source: "person".into(),
        }
    }

    fn post(text: &str, kind: Kind) -> Post {
        Post {
            text: text.into(),
            kind: Some(kind),
            ..Default::default()
        }
    }

    #[test]
    fn a_post_starts_a_session_and_numbers_pins() {
        let mut s = NoteSet::new();
        let a = agent();
        let n1 = s
            .post(post("Scanning the capsule", Kind::Narration), &a, None)
            .unwrap();
        let mut f = post("Atypical cluster", Kind::Finding);
        f.anchor = Some(Anchor::Region {
            rect: [0.0, 0.0, 10.0, 10.0],
        });
        let n2 = s.post(f, &a, None).unwrap();
        assert_eq!(s.sessions.len(), 1);
        assert_eq!(s.note(&n1).unwrap().session, s.sessions[0].id);
        assert_eq!(s.pin_of(&n1), None);
        assert_eq!(s.pin_of(&n2), Some(1));
        assert_eq!(s.proposed(), 1);
        // A second post goes to the same live session.
        s.post(post("More", Kind::Observation), &a, None).unwrap();
        assert_eq!(s.sessions.len(), 1);
        let back = NoteSet::decode(&s.encode()).unwrap();
        assert_eq!(back, s);
    }

    #[test]
    fn rules() {
        let mut s = NoteSet::new();
        let a = agent();
        assert!(s.post(post("  ", Kind::Finding), &a, None).is_err());
        assert!(
            s.post(post(&"x".repeat(MAX_TEXT + 1), Kind::Finding), &a, None)
                .is_err()
        );
        let mut q = post("Tumour?", Kind::Finding);
        q.options = vec!["Yes".into()];
        assert!(s.post(q, &a, None).unwrap_err().contains("only a question"));
        let id = s.post(post("A finding", Kind::Finding), &a, None).unwrap();
        // Only a person reviews, and then the agent can't change it.
        assert!(
            s.review(&id, Some(Decision::Accepted), &a, None, None)
                .is_err()
        );
        s.review(&id, Some(Decision::Accepted), &person(), None, None)
            .unwrap();
        assert!(
            s.update(&id, &a, Some("changed".into()), None, None, None)
                .unwrap_err()
                .contains("frozen")
        );
        // Someone else's note.
        let other = Author {
            name: "Other".into(),
            ..agent()
        };
        let id2 = s.post(post("mine", Kind::Observation), &a, None).unwrap();
        assert!(
            s.update(&id2, &other, Some("x".into()), None, None, None)
                .is_err()
        );
        // An ended session takes no more agent notes.
        let sid = s.sessions[0].id.clone();
        s.end(&sid, &a, None).unwrap();
        let mut p = post("late", Kind::Observation);
        p.session = Some(sid);
        assert!(s.post(p, &a, None).unwrap_err().contains("ended"));
    }

    #[test]
    fn anchors_parse() {
        assert_eq!(parse_anchor(&json!("view")).unwrap(), AnchorArg::View);
        assert_eq!(
            parse_anchor(&json!({"region": [10, 20, 0, 5]})).unwrap(),
            AnchorArg::Exact(Anchor::Region {
                rect: [0.0, 5.0, 10.0, 20.0]
            })
        );
        assert!(parse_anchor(&json!({"point": [1]})).is_err());
        assert!(parse_anchor(&json!({"polygon": [[0, 0], [1, 1]]})).is_err());
        assert!(parse_anchor(&json!({"region": [0, 0, 1, 1], "point": [0, 0]})).is_err());
        assert_eq!(
            parse_anchor(&json!({"annotations": ["a"]})).unwrap(),
            AnchorArg::Annotations(vec!["a".into()])
        );
        let a = Anchor::Region {
            rect: [0.0, 0.0, 4000.0, 3000.0],
        };
        assert_eq!(a.describe(Some(0.5)), "Region, 2.0 × 1.5 mm");
    }

    #[test]
    fn open_questions_need_a_persons_reply() {
        let mut s = NoteSet::new();
        let q = s
            .post(post("Tumour or reactive?", Kind::Question), &agent(), None)
            .unwrap();
        assert_eq!(s.open_questions(), 1);
        let mut r = post("Reactive", Kind::Reply);
        r.reply_to = Some(q);
        s.post(r, &person(), None).unwrap();
        assert_eq!(s.open_questions(), 0);
    }

    #[test]
    fn ops_travel_as_json_and_count_revisions() {
        let mut s = NoteSet::new();
        let a = agent();
        let op: Op = serde_json::from_value(json!({"op": "post", "text": "Look here", "kind": "finding", "anchor": {"type": "point", "at": [1.0, 2.0]}})).unwrap();
        let made = s.apply(op, &a, None).unwrap();
        let id = made.id.unwrap();
        assert_eq!(s.rev, 1);
        assert_eq!(made.session.as_deref(), Some(s.sessions[0].id.as_str()));
        // A field left out stays; null clears.
        let op: Op =
            serde_json::from_value(json!({"op": "update", "id": id, "confidence": "high"}))
                .unwrap();
        s.apply(op, &a, None).unwrap();
        let op: Op =
            serde_json::from_value(json!({"op": "update", "id": id, "confidence": null})).unwrap();
        assert_eq!(
            op,
            Op::Update {
                id: id.clone(),
                text: None,
                anchor: None,
                confidence: Some(None),
                class: None
            }
        );
        s.apply(op.clone(), &a, None).unwrap();
        assert_eq!(s.note(&id).unwrap().confidence, None);
        assert!(s.note(&id).unwrap().anchor.is_some());
        // Round trip.
        let back: Op = serde_json::from_value(serde_json::to_value(&op).unwrap()).unwrap();
        assert_eq!(back, op);
        // A refused op changes nothing, not even rev.
        let before = s.clone();
        let op = Op::End {
            session: None,
            summary: Some("  ".into()),
        };
        assert!(s.apply(op, &a, None).is_err());
        assert_eq!(s, before);
        let made = s
            .apply(
                Op::End {
                    session: None,
                    summary: Some("Done".into()),
                },
                &a,
                None,
            )
            .unwrap();
        assert!(made.id.is_some());
        assert_eq!(s.sessions[0].status, SessionStatus::Done);
        assert_eq!(s.rev, 4);
    }

    #[test]
    fn people_pause_and_stop_agents_and_agents_see_what_changed() {
        let mut s = NoteSet::new();
        let a = agent();
        let p = person();
        let made = s
            .apply(Op::Post(post("first", Kind::Finding)), &a, None)
            .unwrap();
        let (finding, session) = (made.id.unwrap(), made.session.unwrap());
        let since = s.rev;
        // Only a person controls a session.
        let pause = Op::Control {
            session: session.clone(),
            state: Control::Pause,
        };
        assert!(s.apply(pause.clone(), &a, None).is_err());
        s.apply(pause, &p, None).unwrap();
        // A paused agent may not post, start afresh, change or end.
        assert!(
            s.apply(Op::Post(post("more", Kind::Observation)), &a, None)
                .unwrap_err()
                .contains("paused")
        );
        assert!(
            s.apply(
                Op::Start {
                    title: "again".into(),
                    goal: String::new(),
                    model: None
                },
                &a,
                None
            )
            .is_err()
        );
        assert!(
            s.apply(
                Op::End {
                    session: Some(session.clone()),
                    summary: None
                },
                &a,
                None
            )
            .is_err()
        );
        // What changed since, as the agent sees it: its session, held.
        let (notes, sessions) = s.changes_since(since, &a);
        assert!(notes.is_empty());
        assert_eq!(sessions[0].status, SessionStatus::Paused);
        assert_eq!(sessions[0].held_by.as_deref(), Some(p.name.as_str()));
        // A person's review shows; the agent's own post does not.
        s.apply(
            Op::Control {
                session: session.clone(),
                state: Control::Resume,
            },
            &p,
            None,
        )
        .unwrap();
        let since = s.rev;
        s.apply(Op::Post(post("mine", Kind::Observation)), &a, None)
            .unwrap();
        assert_eq!(s.changes_since(since, &a), (vec![], vec![]));
        s.apply(
            Op::Review {
                id: finding.clone(),
                decision: Some(Decision::Accepted),
            },
            &p,
            None,
        )
        .unwrap();
        let (notes, _) = s.changes_since(since, &a);
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].id, finding);
        // Stopped, and a done session can't be resumed.
        s.apply(
            Op::Control {
                session: session.clone(),
                state: Control::Stop,
            },
            &p,
            None,
        )
        .unwrap();
        assert!(
            s.apply(Op::Post(post("x", Kind::Observation)), &a, None)
                .unwrap_err()
                .contains("stopped")
        );
        s.apply(
            Op::End {
                session: Some(session.clone()),
                summary: None,
            },
            &p,
            None,
        )
        .unwrap();
        assert!(
            s.apply(
                Op::Control {
                    session,
                    state: Control::Resume
                },
                &p,
                None
            )
            .is_err()
        );
        // Ended by a person: the agent may start again.
        s.apply(Op::Post(post("back", Kind::Observation)), &a, None)
            .unwrap();
    }
}
