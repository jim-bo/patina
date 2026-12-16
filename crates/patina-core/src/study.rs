//! Reader studies: the study definition, reads, case assignment and the
//! blinding rules.
//!
//! A study is study > arm > case list > task form > read > reference:
//!
//! - a [`Study`] has a protocol, readers, a frozen case list, a task form
//!   and one or more [`Arm`]s, each a reading condition ([`Mode`]);
//! - each [`Read`] is one reader's answers to the form for one case in one
//!   arm, with the time spent, the viewport trail and every AI event;
//! - the reference is a read by [`REFERENCE`], set by the coordinator.
//!
//! These rules live here, not in the server, so the server enforces them
//! and the app and tests use the same code to explain them. The server is
//! the only place that applies them to real data: a reader's client is
//! never sent what the rules hide.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use patina_stats::{Rng, seed_of};

/// The reader name of the reference answers.
pub const REFERENCE: &str = "reference";
/// Prefix of the reader name of an AI model's reads, as `ai:<model>`.
pub const AI_PREFIX: &str = "ai:";

/// Is this reader name an AI model?
pub fn is_ai(reader: &str) -> bool {
    reader.starts_with(AI_PREFIX)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum StudyStatus {
    /// Being set up; only the coordinator sees it.
    #[default]
    Draft,
    /// Readers read; the case list and form are frozen.
    Open,
    /// No more reads; results and exports are available.
    Locked,
}

/// How an arm uses AI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// No AI output.
    #[default]
    Unaided,
    /// The model reads the case through the same task form; no humans.
    AiReader,
    /// The reader answers, then the AI output is revealed and they may
    /// revise; both answers are kept.
    SecondRead,
    /// AI output is shown from the start.
    Concurrent,
    /// AI shapes and cells are the starting point the reader edits.
    PreAnnotation,
}

impl Mode {
    pub const ALL: [Mode; 5] = [
        Mode::Unaided,
        Mode::AiReader,
        Mode::SecondRead,
        Mode::Concurrent,
        Mode::PreAnnotation,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Mode::Unaided => "unaided",
            Mode::AiReader => "ai_reader",
            Mode::SecondRead => "second_read",
            Mode::Concurrent => "concurrent",
            Mode::PreAnnotation => "pre_annotation",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Mode::Unaided => "Unaided",
            Mode::AiReader => "AI as reader",
            Mode::SecondRead => "Second read",
            Mode::Concurrent => "Concurrent AI",
            Mode::PreAnnotation => "Pre-annotation",
        }
    }

    pub fn parse(s: &str) -> Option<Mode> {
        Mode::ALL.into_iter().find(|m| m.name() == s)
    }

    /// Do human readers read in this arm?
    pub fn human(self) -> bool {
        self != Mode::AiReader
    }

    /// May a reader see the AI output for a case in this arm, given
    /// whether they have already submitted their first answers?
    pub fn ai_visible(self, first_answers_locked: bool) -> bool {
        match self {
            Mode::Unaided | Mode::AiReader => false,
            Mode::SecondRead => first_answers_locked,
            Mode::Concurrent | Mode::PreAnnotation => true,
        }
    }
}

/// One reading condition.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Arm {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub mode: Mode,
}

/// One case: a slide, optionally a region of it, under a blinded id.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Case {
    /// The blinded id readers see, such as `C007`.
    pub id: String,
    /// The project slide id. Never sent to readers.
    pub slide: String,
    /// The region to read, `[x, y, w, h]` in level-0 pixels.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region: Option<[f64; 4]>,
    /// A practice case: feedback against the reference, kept out of the
    /// analysis.
    #[serde(default)]
    pub training: bool,
    /// Show the seeded (deliberately wrong) AI read on this case, to
    /// measure automation bias. Recorded in the protocol and export.
    #[serde(default)]
    pub seeded_ai_error: bool,
}

/// What a question asks for.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum QuestionKind {
    /// One of several unordered options.
    Category { options: Vec<String> },
    /// One of several ordered levels, lowest first (a grade).
    Ordinal { levels: Vec<String> },
    /// A percentage, 0 to 100. With `marker`, the percentage of cells
    /// positive for that marker, filled in from the reader's cell calls.
    Percentage {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        marker: Option<String>,
    },
    /// A whole number, such as a mitosis count.
    Count,
    /// Points, such as mitoses; matched within `radius` pixels.
    Points {
        #[serde(default = "default_radius")]
        radius: f64,
    },
    /// One or more areas, such as the tumour region.
    Region {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        class: Option<String>,
    },
    /// Cell outlines, each with a positive or negative call per marker:
    /// cell segmentation and marker positivity in one answer.
    Cells {
        #[serde(default)]
        markers: Vec<String>,
    },
}

fn default_radius() -> f64 {
    12.0
}

impl QuestionKind {
    pub fn name(&self) -> &'static str {
        match self {
            QuestionKind::Category { .. } => "category",
            QuestionKind::Ordinal { .. } => "ordinal",
            QuestionKind::Percentage { .. } => "percentage",
            QuestionKind::Count => "count",
            QuestionKind::Points { .. } => "points",
            QuestionKind::Region { .. } => "region",
            QuestionKind::Cells { .. } => "cells",
        }
    }

    /// Is the answer drawn on the slide (GeoJSON) rather than typed?
    pub fn is_shape(&self) -> bool {
        matches!(
            self,
            QuestionKind::Points { .. } | QuestionKind::Region { .. } | QuestionKind::Cells { .. }
        )
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Question {
    pub id: String,
    pub label: String,
    #[serde(flatten)]
    pub kind: QuestionKind,
    #[serde(default = "yes")]
    pub required: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub help: String,
}

fn yes() -> bool {
    true
}

/// Randomisation and crossover.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Design {
    /// Seed for per-reader case order; stored so the order can be
    /// reproduced. Hidden from readers.
    #[serde(default)]
    pub seed: String,
    /// Shuffle cases per reader and arm.
    #[serde(default = "yes")]
    pub randomise: bool,
    /// Balance arm order across readers (half start in each arm).
    #[serde(default = "yes")]
    pub crossover: bool,
    /// Minimum days between a reader's reads of the same case in two arms.
    #[serde(default)]
    pub washout_days: f64,
    /// Non-inferiority margin for AI-assisted against unaided weighted
    /// kappa (AIM-NASH used 0.1).
    #[serde(default = "default_margin")]
    pub margin: f64,
    /// Matching threshold for cells, as IoU.
    #[serde(default = "default_iou")]
    pub cell_iou: f64,
}

fn default_margin() -> f64 {
    0.1
}
fn default_iou() -> f64 {
    0.5
}

impl Default for Design {
    fn default() -> Self {
        Design {
            seed: String::new(),
            randomise: true,
            crossover: true,
            washout_days: 0.0,
            margin: default_margin(),
            cell_iou: default_iou(),
        }
    }
}

/// What readers are kept from seeing. The server always hides other
/// readers' reads from readers; these add to that.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Blinding {
    /// Replace slide names with case ids and hide slide metadata.
    #[serde(default = "yes")]
    pub hide_slide_names: bool,
    /// Hide label and macro images, which can carry names and numbers.
    #[serde(default = "yes")]
    pub hide_label_images: bool,
    /// The coordinator sees progress counts but no answers until the study
    /// is locked.
    #[serde(default = "yes")]
    pub coordinator_blind: bool,
}

impl Default for Blinding {
    fn default() -> Self {
        Blinding {
            hide_slide_names: true,
            hide_label_images: true,
            coordinator_blind: true,
        }
    }
}

/// The AI model used for AI arms.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AiModel {
    pub model: String,
    #[serde(default)]
    pub version: String,
}

impl AiModel {
    /// Its reader name, `ai:<model>`.
    pub fn reader(&self) -> String {
        format!("{AI_PREFIX}{}", self.model)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Study {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub protocol: String,
    /// The server project the slides are in.
    #[serde(default)]
    pub project: String,
    #[serde(default)]
    pub status: StudyStatus,
    /// The login of the coordinator who made it.
    #[serde(default)]
    pub coordinator: String,
    #[serde(default)]
    pub arms: Vec<Arm>,
    /// Logins of the human readers.
    #[serde(default)]
    pub readers: Vec<String>,
    #[serde(default)]
    pub cases: Vec<Case>,
    #[serde(default)]
    pub form: Vec<Question>,
    #[serde(default)]
    pub design: Design,
    #[serde(default)]
    pub blinding: Blinding,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ai: Option<AiModel>,
    #[serde(default)]
    pub created: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opened: Option<String>,
}

impl Study {
    pub fn arm(&self, id: &str) -> Option<&Arm> {
        self.arms.iter().find(|a| a.id == id)
    }

    pub fn case(&self, id: &str) -> Option<&Case> {
        self.cases.iter().find(|c| c.id == id)
    }

    pub fn question(&self, id: &str) -> Option<&Question> {
        self.form.iter().find(|q| q.id == id)
    }

    /// Arms humans read in.
    pub fn human_arms(&self) -> Vec<&Arm> {
        self.arms.iter().filter(|a| a.mode.human()).collect()
    }

    /// Fill in what a new study leaves out: arm and question ids, blinded
    /// case ids (`C001`, ...) and a seed.
    pub fn normalise(&mut self) {
        for (i, a) in self.arms.iter_mut().enumerate() {
            if a.id.trim().is_empty() {
                a.id = format!("arm{}", i + 1);
            }
            if a.name.trim().is_empty() {
                a.name = a.mode.title().to_owned();
            }
        }
        for (i, q) in self.form.iter_mut().enumerate() {
            if q.id.trim().is_empty() {
                q.id = format!("q{}", i + 1);
            }
        }
        for (i, c) in self.cases.iter_mut().enumerate() {
            if c.id.trim().is_empty() {
                c.id = format!("C{:03}", i + 1);
            }
        }
        if self.design.seed.is_empty() {
            self.design.seed = format!("{}", seed_of(&format!("{}{}", self.id, self.created)));
        }
        self.readers.retain(|r| !r.trim().is_empty());
        self.readers.dedup();
    }

    /// Problems that stop the study from opening.
    pub fn validate(&self) -> Result<(), String> {
        fn unique<'a>(what: &str, ids: impl Iterator<Item = &'a str>) -> Result<(), String> {
            let mut seen = std::collections::BTreeSet::new();
            for id in ids {
                if id.trim().is_empty() {
                    return Err(format!("a {what} has no id"));
                }
                if !seen.insert(id) {
                    return Err(format!("two {what}s share the id {id:?}"));
                }
            }
            Ok(())
        }
        if self.title.trim().is_empty() {
            return Err("the study needs a title".into());
        }
        if self.arms.is_empty() {
            return Err("the study needs at least one arm".into());
        }
        if self.cases.is_empty() {
            return Err("the study needs at least one case".into());
        }
        if self.form.is_empty() {
            return Err("the task form needs at least one question".into());
        }
        unique("arm", self.arms.iter().map(|a| a.id.as_str()))?;
        unique("case", self.cases.iter().map(|c| c.id.as_str()))?;
        unique("question", self.form.iter().map(|q| q.id.as_str()))?;
        if self.arms.iter().any(|a| a.id == REFERENCE) {
            return Err(format!("{REFERENCE:?} is reserved; pick another arm id"));
        }
        if self.human_arms().is_empty() {
            return Err("at least one arm must be read by people".into());
        }
        if self.readers.is_empty() {
            return Err("add at least one reader".into());
        }
        if self.readers.iter().any(|r| r == REFERENCE || is_ai(r)) {
            return Err(format!(
                "reader names {REFERENCE:?} and \"ai:...\" are reserved"
            ));
        }
        let needs_ai = self.arms.iter().any(|a| a.mode != Mode::Unaided);
        if needs_ai && self.ai.as_ref().is_none_or(|m| m.model.trim().is_empty()) {
            return Err("an AI arm needs an AI model (ai.model)".into());
        }
        for q in &self.form {
            match &q.kind {
                QuestionKind::Category { options } if options.len() < 2 => {
                    return Err(format!("question {:?} needs at least two options", q.id));
                }
                QuestionKind::Ordinal { levels } if levels.len() < 2 => {
                    return Err(format!("question {:?} needs at least two levels", q.id));
                }
                QuestionKind::Points { radius } if radius.is_nan() || *radius <= 0.0 => {
                    return Err(format!("question {:?} needs a positive radius", q.id));
                }
                _ => {}
            }
        }
        if self.design.washout_days.is_nan() || self.design.washout_days < 0.0 {
            return Err("the washout cannot be negative".into());
        }
        Ok(())
    }

    /// The order this reader reads (arm, case) in. Training cases come
    /// first in each arm. With crossover, reader `i` starts in human arm
    /// `i mod arms`, so arm order is balanced across readers; with
    /// randomisation, cases are shuffled per reader and arm from the
    /// stored seed, so the order is the same every time it is asked for.
    pub fn worklist(&self, reader: &str) -> Vec<(String, String)> {
        let Some(ri) = self.readers.iter().position(|r| r == reader) else {
            return Vec::new();
        };
        let mut arms = self.human_arms();
        if self.design.crossover && !arms.is_empty() {
            let k = ri % arms.len();
            arms.rotate_left(k);
        }
        let mut out = Vec::new();
        for arm in arms {
            let mut train: Vec<&Case> = self.cases.iter().filter(|c| c.training).collect();
            let mut main: Vec<&Case> = self.cases.iter().filter(|c| !c.training).collect();
            if self.design.randomise {
                let mut rng = Rng::new(seed_of(&format!(
                    "{}/{}/{}",
                    self.design.seed, reader, arm.id
                )));
                rng.shuffle(&mut train);
                rng.shuffle(&mut main);
            }
            out.extend(
                train
                    .into_iter()
                    .chain(main)
                    .map(|c| (arm.id.clone(), c.id.clone())),
            );
        }
        out
    }

    /// When this reader may start (arm, case): `None` if now, otherwise the
    /// UTC time (seconds) the washout ends, counted from their last
    /// submitted read of the same case in another arm.
    pub fn washout_until(
        &self,
        reads: &[ReadSummary],
        reader: &str,
        arm: &str,
        case: &str,
    ) -> Option<i64> {
        if self.design.washout_days <= 0.0 {
            return None;
        }
        let gap = (self.design.washout_days * 86_400.0) as i64;
        let last = reads
            .iter()
            .filter(|r| r.reader == reader && r.case == case && r.arm != arm)
            .filter_map(|r| r.submitted.as_deref())
            .filter_map(crate::time::parse_rfc3339)
            .max()?;
        let until = last + gap;
        let now = crate::time::now_rfc3339()
            .as_deref()
            .and_then(crate::time::parse_rfc3339)
            .unwrap_or(0);
        (until > now).then_some(until)
    }

    /// The study as a reader sees it: no slide ids, readers, seed or
    /// seeded-error flags.
    pub fn reader_view(&self) -> Value {
        json!({
            "id": self.id,
            "title": self.title,
            "protocol": self.protocol,
            "status": self.status,
            "arms": self.arms.iter().filter(|a| a.mode.human()).map(|a| json!({"id": a.id, "name": a.name, "mode": a.mode})).collect::<Vec<_>>(),
            "form": self.form,
            "cases": self.cases.iter().map(|c| json!({"id": c.id, "training": c.training, "region": c.region})).collect::<Vec<_>>(),
            "role": "reader",
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum ReadStatus {
    #[default]
    Draft,
    Submitted,
}

/// A point in a reader's viewport trail.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct TrailStep {
    /// Seconds since the read started.
    pub t: f64,
    /// Visible region, level-0 pixels.
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// Something that happened during a read: `ai_shown`, `ai_hidden`,
/// `ai_revealed` (second read), `ai_accept`, `ai_reject`, `ai_edit`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ReadEvent {
    pub t: f64,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub detail: Value,
}

/// One reader's read of one case in one arm.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Read {
    pub reader: String,
    pub arm: String,
    pub case: String,
    /// Question id → answer: a string (category, ordinal), a number
    /// (percentage, count) or a GeoJSON FeatureCollection (shapes).
    #[serde(default)]
    pub answers: Map<String, Value>,
    /// In a second-read arm, the answers submitted before the AI output was
    /// revealed. Kept whatever the reader does next.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_answers: Option<Map<String, Value>>,
    #[serde(default)]
    pub status: ReadStatus,
    #[serde(default)]
    pub started: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub submitted: Option<String>,
    /// Active reading time in seconds.
    #[serde(default)]
    pub seconds: f64,
    /// Bumped on each save after submission, which the server audits.
    #[serde(default)]
    pub revision: u32,
    #[serde(default)]
    pub trail: Vec<TrailStep>,
    #[serde(default)]
    pub events: Vec<ReadEvent>,
    /// For AI reads: the model version, and whether this is the seeded
    /// (deliberately wrong) read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_version: Option<String>,
    #[serde(default)]
    pub seeded: bool,
}

impl Read {
    /// The answer to a question, as given after any AI reveal.
    pub fn answer(&self, q: &str) -> Option<&Value> {
        self.answers.get(q).filter(|v| !v.is_null())
    }

    pub fn summary(&self) -> ReadSummary {
        ReadSummary {
            reader: self.reader.clone(),
            arm: self.arm.clone(),
            case: self.case.clone(),
            status: self.status,
            submitted: self.submitted.clone(),
            seconds: self.seconds,
            revision: self.revision,
        }
    }

    /// Check the answers against the form: types, options and ranges, and
    /// with `submit`, that required questions are answered.
    pub fn check(&self, form: &[Question], submit: bool) -> Result<(), String> {
        for (k, v) in &self.answers {
            let q = form
                .iter()
                .find(|q| &q.id == k)
                .ok_or_else(|| format!("the form has no question {k:?}"))?;
            if v.is_null() {
                continue;
            }
            let bad = |what: &str| Err(format!("{}: {what}", q.label));
            match &q.kind {
                QuestionKind::Category { options } => match v.as_str() {
                    Some(s) if options.iter().any(|o| o == s) => {}
                    _ => return bad(&format!("pick one of {}", options.join(", "))),
                },
                QuestionKind::Ordinal { levels } => match v.as_str() {
                    Some(s) if levels.iter().any(|o| o == s) => {}
                    _ => return bad(&format!("pick one of {}", levels.join(", "))),
                },
                QuestionKind::Percentage { .. } => match v.as_f64() {
                    Some(x) if (0.0..=100.0).contains(&x) => {}
                    _ => return bad("give a percentage from 0 to 100"),
                },
                QuestionKind::Count => match v.as_u64() {
                    Some(_) => {}
                    None => return bad("give a whole number"),
                },
                QuestionKind::Points { .. }
                | QuestionKind::Region { .. }
                | QuestionKind::Cells { .. } => {
                    if v["type"] != "FeatureCollection" || !v["features"].is_array() {
                        return bad("expected a GeoJSON FeatureCollection");
                    }
                }
            }
        }
        if submit {
            for q in form.iter().filter(|q| q.required) {
                if self.answer(&q.id).is_none() {
                    return Err(format!("{} is not answered yet", q.label));
                }
            }
        }
        Ok(())
    }
}

/// A read without its answers: what the progress view shows.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReadSummary {
    pub reader: String,
    pub arm: String,
    pub case: String,
    pub status: ReadStatus,
    #[serde(default)]
    pub submitted: Option<String>,
    #[serde(default)]
    pub seconds: f64,
    #[serde(default)]
    pub revision: u32,
}

/// Reads done per reader and arm, with no answers: what a blinded
/// coordinator sees.
pub fn progress(study: &Study, reads: &[ReadSummary]) -> Value {
    let mut rows = Vec::new();
    for r in &study.readers {
        for a in study.human_arms() {
            let mine: Vec<&ReadSummary> = reads
                .iter()
                .filter(|x| &x.reader == r && x.arm == a.id)
                .collect();
            let done = mine
                .iter()
                .filter(|x| x.status == ReadStatus::Submitted)
                .count();
            rows.push(json!({
                "reader": r,
                "arm": a.id,
                "submitted": done,
                "drafts": mine.len() - done,
                "cases": study.cases.len(),
                "minutes": (mine.iter().map(|x| x.seconds).sum::<f64>() / 60.0 * 10.0).round() / 10.0,
            }));
        }
    }
    let ai: BTreeMap<String, usize> =
        reads
            .iter()
            .filter(|x| is_ai(&x.reader))
            .fold(BTreeMap::new(), |mut m, x| {
                *m.entry(x.reader.clone()).or_insert(0) += 1;
                m
            });
    json!({
        "status": study.status,
        "readers": rows,
        "ai_reads": ai,
        "reference_cases": reads.iter().filter(|x| x.reader == REFERENCE).count(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn demo_study() -> Study {
        let mut s = Study {
            id: "s1".into(),
            title: "Marker positivity".into(),
            readers: vec!["ann".into(), "bob".into(), "cy".into()],
            arms: vec![
                Arm {
                    id: "u".into(),
                    name: String::new(),
                    mode: Mode::Unaided,
                },
                Arm {
                    id: "sr".into(),
                    name: String::new(),
                    mode: Mode::SecondRead,
                },
                Arm {
                    id: "ai".into(),
                    name: String::new(),
                    mode: Mode::AiReader,
                },
            ],
            cases: (0..6)
                .map(|i| Case {
                    id: String::new(),
                    slide: format!("slide{i}"),
                    region: None,
                    training: i == 0,
                    seeded_ai_error: false,
                })
                .collect(),
            form: vec![Question {
                id: "grade".into(),
                label: "Grade".into(),
                kind: QuestionKind::Ordinal {
                    levels: vec!["0".into(), "1+".into(), "2+".into()],
                },
                required: true,
                help: String::new(),
            }],
            ai: Some(AiModel {
                model: "stardist".into(),
                version: "1".into(),
            }),
            ..Default::default()
        };
        s.normalise();
        s
    }

    #[test]
    fn normalise_and_validate() {
        let s = demo_study();
        assert_eq!(s.cases[0].id, "C001");
        assert_eq!(s.arms[0].name, "Unaided");
        assert!(!s.design.seed.is_empty());
        s.validate().unwrap();
        let mut bad = s.clone();
        bad.ai = None;
        assert!(bad.validate().unwrap_err().contains("AI model"));
        let mut bad = s.clone();
        bad.readers.push("ai:x".into());
        assert!(bad.validate().is_err());
    }

    #[test]
    fn worklists_are_balanced_and_reproducible() {
        let s = demo_study();
        let a = s.worklist("ann");
        let b = s.worklist("bob");
        assert_eq!(a.len(), 12, "two human arms of six cases");
        assert_eq!(a, s.worklist("ann"));
        assert_eq!(a[0].0, "u");
        assert_eq!(
            b[0].0, "sr",
            "crossover: the second reader starts in the other arm"
        );
        assert_eq!(a[0].1, "C001", "training first");
        assert!(s.worklist("mallory").is_empty());
        let order: Vec<&String> = a.iter().take(6).map(|x| &x.1).collect();
        let order_b: Vec<&String> = b.iter().skip(6).map(|x| &x.1).collect();
        assert_ne!(order, order_b, "case order differs per reader");
    }

    #[test]
    fn ai_visibility_by_mode() {
        assert!(!Mode::Unaided.ai_visible(true));
        assert!(!Mode::SecondRead.ai_visible(false));
        assert!(Mode::SecondRead.ai_visible(true));
        assert!(Mode::Concurrent.ai_visible(false));
        assert!(Mode::PreAnnotation.ai_visible(false));
    }

    #[test]
    fn washout_blocks_the_other_arm() {
        let mut s = demo_study();
        s.design.washout_days = 28.0;
        let now = crate::time::now_rfc3339().unwrap();
        let reads = vec![ReadSummary {
            reader: "ann".into(),
            arm: "u".into(),
            case: "C002".into(),
            status: ReadStatus::Submitted,
            submitted: Some(now),
            seconds: 30.0,
            revision: 0,
        }];
        assert!(s.washout_until(&reads, "ann", "sr", "C002").is_some());
        assert!(s.washout_until(&reads, "ann", "u", "C002").is_none());
        assert!(s.washout_until(&reads, "bob", "sr", "C002").is_none());
    }

    #[test]
    fn checks_answers() {
        let s = demo_study();
        let mut r = Read {
            reader: "ann".into(),
            arm: "u".into(),
            case: "C002".into(),
            ..Default::default()
        };
        assert!(r.check(&s.form, true).unwrap_err().contains("not answered"));
        r.answers.insert("grade".into(), json!("3+"));
        assert!(r.check(&s.form, false).is_err());
        r.answers.insert("grade".into(), json!("2+"));
        r.check(&s.form, true).unwrap();
        let view = s.reader_view();
        assert!(
            view.to_string().find("slide0").is_none(),
            "no slide ids for readers"
        );
        assert!(view.to_string().find(&s.design.seed).is_none());
    }
}
