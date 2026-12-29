//! Configurable workflows: templates of steps that a project runs on its
//! cases.
//!
//! A [`Template`] is a small TOML file (`workflows/*.toml` in the
//! repository for the built-in ones): a list of steps, each one
//! automated (`auto`: a registry command run as a job), done by a person
//! (`human`: a task with a sheet), a rule that routes (`gate`) or a second
//! look at another step (`review`). Steps say what they run on (a slide,
//! a case or a batch), which steps they need first and when they apply.
//!
//! A run of a template is a [`Workflow`](crate::work::Workflow) row, as
//! PHI review has always been. Progress is not stored: each step's
//! [`TaskState`] on a slide is read from what the step wrote (the PHI
//! check's pairs, the decision sheet's answers, a de-identified copy), or
//! for steps with no reader of their own from a step record kept in the
//! slide's pairs under source [`SOURCE`]. So a slide finished in the
//! desktop viewer, on the server or over MCP counts the same everywhere.
//!
//! PHI review is the built-in template `phi-review`, version 1; the other
//! built-in templates describe workflows whose commands are not built yet
//! ([`Template::missing`]) and cannot be run until they are. See
//! `docs/workflows.md`.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::project::{KEY_PHI_CHECK, KEY_PHI_REPORT, SOURCE_PHI, Slide};
use crate::multiplex_qc;
use crate::review;
use crate::review_sheet;
use crate::work::{self, Assignment, Stage, Workflow};

/// The template every run without one is a run of.
pub const PHI_REVIEW: &str = "phi-review";

/// Pairs source of step records written by the engine.
pub const SOURCE: &str = "workflow";

/// The built-in templates, as shipped in `workflows/`.
const BUILTIN: [(&str, &str); 10] = [
    (
        "phi-review",
        include_str!("../../../workflows/phi-review.toml"),
    ),
    ("slide-qc", include_str!("../../../workflows/slide-qc.toml")),
    (
        "he-tumour",
        include_str!("../../../workflows/he-tumour.toml"),
    ),
    (
        "tissue-teach",
        include_str!("../../../workflows/tissue-teach.toml"),
    ),
    (
        "mif-immunoprofile",
        include_str!("../../../workflows/mif-immunoprofile.toml"),
    ),
    (
        "cyclic-multiplex",
        include_str!("../../../workflows/cyclic-multiplex.toml"),
    ),
    (
        "debris-cleanup",
        include_str!("../../../workflows/debris-cleanup.toml"),
    ),
    (
        "ct-anatomy",
        include_str!("../../../workflows/ct-anatomy.toml"),
    ),
    ("mxif-qc", include_str!("../../../workflows/mxif-qc.toml")),
    (
        "mxif-qc-check",
        include_str!("../../../workflows/mxif-qc-check.toml"),
    ),
];

/// Commands a step may run today, with what they do. A step naming any
/// other command is a step of a workflow that cannot run yet.
pub const STEP_COMMANDS: [(&str, &str); 18] = [
    ("qc.tissue", "Find the tissue and measure it (slide QC)"),
    (
        "qc.metrics",
        "Focus, folds, pen, brightness and stain (slide QC)",
    ),
    (
        QC_MULTIPLEX,
        "Flag areas of a multiplex slide that can't be trusted, marker by marker",
    ),
    (
        "phi.check",
        "Check a slide for PHI (metadata, label, overview)",
    ),
    ("review.make-copy", "Make a de-identified OME-TIFF copy"),
    (
        "classify.pixels",
        "Classify tissue with a trained pixel classifier",
    ),
    (
        "classify.train",
        "Train a tissue classifier on the run's approved example areas",
    ),
    (
        "analysis.detect",
        "Detect cells (StarDist, Cellpose or by haematoxylin)",
    ),
    (
        "multiplex.measure",
        "Measure cells per channel and compartment",
    ),
    ("registration.run", "Register one slide onto another"),
    (
        "multiplex.score",
        "Densities of gated cells in the slide's ROIs, with Patina's estimates of PD-L1 TPS and CPS (its CPS counts every PD-L1+ cell)",
    ),
    ("report.case", "Write the case's results as a CSV report"),
    (
        "multiplex.phenotype",
        "Call each cell's phenotype from the slide's gating",
    ),
    (
        "detections.remove-flagged",
        "Remove cells in artefacts or outside the DNA, area and cycle cut-offs",
    ),
    ("detections.export-csv", "Export detections as CSV"),
    ("multiplex.export-counts", "Export phenotype counts"),
    (
        "anatomy.outline",
        "Outline organs, bones, muscles and vessels on a CT series with a model",
    ),
    (
        "features.measure",
        "Measure size, shape, attenuation and texture of outlined structures on a CT series",
    ),
];

/// What to say wherever `multiplex.score`'s PD-L1 scores are shown. The
/// clinical CPS counts only tumour cells, lymphocytes and macrophages.
pub const PD_L1_NOTE: &str = "PD-L1 TPS and CPS are Patina's estimates from the marker thresholds inside the ROIs, not clinical scores. CPS counts every PD-L1+ cell, whatever its type.";

/// Do a step's outputs hold a PD-L1 score, so that [`PD_L1_NOTE`] belongs
/// beside them?
pub fn has_pd_l1_scores(outputs: &BTreeMap<String, Value>) -> bool {
    outputs.contains_key("pd_l1_tps") || outputs.contains_key("pd_l1_cps")
}

/// A whole number with thousands separators, others as they are: 3,906.
fn figure(v: &Value) -> String {
    let Some(x) = v.as_f64().filter(|x| x.fract() == 0.0 && x.abs() < 1e15) else {
        return match v {
            Value::String(s) => s.clone(),
            v => v.to_string(),
        };
    };
    let digits = format!("{:.0}", x.abs());
    let mut out = String::from(if x < 0.0 { "-" } else { "" });
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// A part of an output's name as a person writes it: `cytotoxic_t` is
/// "Cytotoxic T".
fn words(key: &str) -> String {
    let mut out: Vec<String> = key
        .split('_')
        .filter(|w| !w.is_empty())
        .map(|w| match w {
            "t" | "b" | "nk" => w.to_uppercase(),
            w => w.to_owned(),
        })
        .collect();
    if let Some(first) = out.first_mut() {
        let mut c = first.chars();
        *first = c
            .next()
            .map(|f| f.to_uppercase().chain(c).collect())
            .unwrap_or_default();
    }
    out.join(" ")
}

/// The marker an output's name was made from: `pd_1` is PD-1.
fn marker_name(key: &str) -> String {
    let same = |s: &str| {
        s.chars()
            .map(|c| match c.is_ascii_alphanumeric() {
                true => c.to_ascii_lowercase(),
                false => '_',
            })
            .eq(key.chars())
    };
    crate::mapping::markers()
        .iter()
        .find(|m| same(&m.label) || m.aliases.iter().any(|a| same(a)))
        .map_or_else(|| key.to_uppercase().replace('_', "-"), |m| m.label.clone())
}

/// What an automatic step found, in the words and units of a report:
/// `cd8_per_mm2` 977 is "CD8+ cells: 977 per mm²". The reports' columns
/// keep the names in `outputs`.
pub fn output_lines(outputs: &BTreeMap<String, Value>) -> Vec<String> {
    let mut lines = Vec::new();
    for (k, v) in outputs {
        // Its own bookkeeping, nothing to read; and the tumour class's area
        // is there under its own name too.
        if k.starts_with('_') || (k == "tumor_mm2" && outputs.contains_key("tumour_mm2")) {
            continue;
        }
        let n = figure(v);
        lines.push(match k.as_str() {
            "cells_per_mm2" => format!("Cells: {n} per mm²"),
            "cd8_pd_1_per_mm2" => format!("CD8+ PD-1+ cells: {n} per mm²"),
            "pd_l1_tps" => format!("PD-L1 TPS: {n}%"),
            "pd_l1_cps" => format!("PD-L1 CPS: {n}"),
            "roi_mm2" => format!("ROI area: {n} mm²"),
            "region_mm2" => format!("Area searched for cells: {n} mm²"),
            "detector" => format!(
                "Cell detector: {}",
                match n.as_str() {
                    "nuclei-threshold" => "Nuclei by threshold",
                    "stardist-he" => "StarDist H&E nuclei",
                    "stardist-fluo" => "StarDist fluorescence nuclei",
                    "kongnet-he" => "KongNet H&E cell types",
                    "cellpose-sam" => "Cellpose-SAM whole cells",
                    other => other,
                }
            ),
            "classifier" => format!("Tissue classifier: {n}"),
            "trained_at" => format!("Trained: {n}"),
            "held_out_dice" => format!("Dice on held-out slides: {n}"),
            "slides" => format!("Slides: {n}"),
            "columns" => format!("Measurements per cell: {n}"),
            "phenotypes" => format!("Phenotypes: {n}"),
            "report" => format!("Report: {n}"),
            "kept" => format!("Cells kept: {n}"),
            "removed" => format!("Cells removed: {n}"),
            "in_artefacts" => format!("Removed in artefact regions: {n}"),
            "dna_cutoff" => format!("Removed by the DNA cut-offs: {n}"),
            "area_cutoff" => format!("Removed by the nucleus area cut-offs: {n}"),
            "cycle_loss" => format!("Removed for DNA lost between cycles: {n}"),
            k => {
                if let Some(m) = k.strip_suffix("_per_mm2") {
                    format!("{}+ cells: {n} per mm²", marker_name(m))
                } else if let Some(class) = k.strip_suffix("_mm2") {
                    format!("{} area: {n} mm²", words(class))
                } else if let Some(p) = k.strip_suffix("_cells") {
                    // A phenotype called "T cell" is `t_cell_cells`.
                    let p = p.strip_suffix("_cells").unwrap_or(p);
                    let p = p.strip_suffix("_cell").unwrap_or(p);
                    format!("{} cells: {n}", words(p))
                } else {
                    format!("{}: {n}", words(k))
                }
            }
        });
    }
    lines
}

/// Is `command` one a step can run today?
pub fn command_known(command: &str) -> bool {
    STEP_COMMANDS.iter().any(|(c, _)| *c == command)
}

/// What a step runs on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Unit {
    #[default]
    Slide,
    Case,
    Batch,
    /// A CT series in the DICOM archive of a server's project. The step
    /// functions take it as a [`Slide`] record that stands for the series;
    /// its step records are kept in the run ([`Workflow::records`]).
    Scan,
}

impl Unit {
    pub fn id(self) -> &'static str {
        match self {
            Unit::Slide => "slide",
            Unit::Case => "case",
            Unit::Batch => "batch",
            Unit::Scan => "scan",
        }
    }
}

/// What kind of work a step is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepKind {
    /// A registry command run as a job.
    Auto,
    /// A task for a person, with a sheet.
    Human,
    /// A rule that lets a case through or stops it.
    Gate,
    /// Someone else looks again at another step's work.
    Review,
}

impl StepKind {
    pub fn id(self) -> &'static str {
        match self {
            StepKind::Auto => "auto",
            StepKind::Human => "human",
            StepKind::Gate => "gate",
            StepKind::Review => "review",
        }
    }
}

/// Who may finish a human step. Review steps are always a person's.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SignOff {
    /// Only a person, and finishing it is a signed sign-off.
    #[default]
    Person,
    /// Anyone with the role, an agent included (over MCP); the record says
    /// an agent answered.
    Any,
}

impl Step {
    /// Whether an agent may answer this step: a human step marked
    /// `sign_off = "any"`. Sign-offs and reviews stay a person's.
    pub fn agent_may_answer(&self) -> Result<(), String> {
        match (self.kind, self.sign_off) {
            (StepKind::Human, SignOff::Any) => Ok(()),
            (StepKind::Review, _) => Err(format!(
                "{} is a review; a person approves or sends back, agents can read it",
                self.title()
            )),
            _ => Err(format!(
                "{} is a sign-off; a person answers it in Patina, agents can read it",
                self.title()
            )),
        }
    }
}

/// Where an automated step may run.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunsOn {
    #[default]
    Any,
    Server,
    Desktop,
}

/// When results that went stale run again.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Rerun {
    #[default]
    Auto,
    Ask,
    Never,
    /// The step is stale, and due again, once what it was done from
    /// changes. For results no person edits: running again replaces them.
    Changed,
}

/// A sampled second look at a human step by someone with another role.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewPolicy {
    /// The role that does it.
    pub by: String,
    /// 0, 1 or n (one in n), or `settings.<name>` for the run's setting.
    #[serde(default)]
    pub rate: Value,
}

/// A published source a template follows.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceRef {
    pub title: String,
    #[serde(default)]
    pub url: String,
}

/// One step of a template.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Step {
    pub id: String,
    /// Shown on My work and in progress; the id when left out.
    #[serde(default)]
    pub name: String,
    /// Guidance for whoever does the step.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub help: String,
    pub kind: StepKind,
    #[serde(default)]
    pub on: Unit,
    /// Steps that must be done (or skipped) first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub needs: Vec<String>,
    /// A condition such as `decide.outcome == 'contains_phi'`; false skips
    /// the step.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub when: Option<String>,
    /// For `auto`: the registry command.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub args: Value,
    #[serde(default)]
    pub runs_on: RunsOn,
    /// For `human` and `review`: the role handed the task.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    /// For `human`: a built-in sheet kind (`phi-decision`) or an inline
    /// sheet (`items`, `outcome`).
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub sheet: Value,
    #[serde(default)]
    pub sign_off: SignOff,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<ReviewPolicy>,
    /// For `review`: the step looked at again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviews: Option<String>,
    /// For `gate`: `stop` (default) or `send_back:<step>`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_fail: Option<String>,
    #[serde(default)]
    pub rerun: Rerun,
    /// What the step writes, for later steps and staleness:
    /// `pairs:<source>`, `annotations:<layer>`, `detections`, `image:<name>`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub outputs: Vec<String>,
    /// Where the step comes from: `sourced` (a published workflow states
    /// it), `assumed` (Patina's reading) or `patina` (Patina's own).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub basis: String,
    /// What the source says, for a sourced step.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub cite: String,
}

impl Step {
    pub fn title(&self) -> &str {
        if self.name.is_empty() {
            &self.id
        } else {
            &self.name
        }
    }
}

/// A workflow template.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Template {
    pub id: String,
    pub version: u32,
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// What My work lists.
    #[serde(default)]
    pub unit: Unit,
    #[serde(default)]
    pub roles: Vec<String>,
    /// Asked for when a run is started.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub settings: BTreeMap<String, Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<SourceRef>,
    #[serde(rename = "step", default)]
    pub steps: Vec<Step>,
}

/// Something wrong with a template, or a command it needs that is not
/// built yet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Problem {
    /// The step it is about, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<String>,
    pub message: String,
    /// `error` (the template is wrong) or `missing` (it names a command
    /// Patina does not have yet).
    pub level: String,
}

impl Problem {
    fn error(step: Option<&str>, message: impl Into<String>) -> Self {
        Self {
            step: step.map(str::to_owned),
            message: message.into(),
            level: "error".into(),
        }
    }

    fn missing(step: &str, command: &str) -> Self {
        Self {
            step: Some(step.to_owned()),
            message: format!("needs {command}, which Patina does not have yet"),
            level: "missing".into(),
        }
    }
}

impl Template {
    /// Read a template from TOML. Errors name the line.
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut t: Template = toml::from_str(text).map_err(|e| e.to_string())?;
        for s in &mut t.steps {
            if s.name.trim().is_empty() {
                s.name = s.id.clone();
            }
        }
        Ok(t)
    }

    /// `id@version`, as runs name their template.
    /// A setting's default, from `[settings]` (`{ default = ... }` or a
    /// bare value).
    pub fn setting_default(&self, name: &str) -> Option<Value> {
        let v = self.settings.get(name)?;
        match v.get("default") {
            Some(d) => Some(d.clone()),
            None if v.is_object() => None,
            None => Some(v.clone()),
        }
    }

    pub fn key(&self) -> String {
        format!("{}@{}", self.id, self.version)
    }

    pub fn step(&self, id: &str) -> Option<&Step> {
        self.steps.iter().find(|s| s.id == id)
    }

    /// Everything wrong with the template, then every command it needs
    /// that is not built yet. `known` says whether a command exists.
    pub fn check(&self, known: &dyn Fn(&str) -> bool) -> Vec<Problem> {
        let mut out = Vec::new();
        if !valid_id(&self.id) {
            out.push(Problem::error(
                None,
                format!(
                    "id {:?} must be lower-case letters, digits and dashes",
                    self.id
                ),
            ));
        }
        if self.version == 0 {
            out.push(Problem::error(None, "version starts at 1"));
        }
        if self.name.trim().is_empty() {
            out.push(Problem::error(None, "a template needs a name"));
        }
        if self.steps.is_empty() {
            out.push(Problem::error(None, "a template needs at least one step"));
        }
        let mut seen = HashSet::new();
        for s in &self.steps {
            if !valid_id(&s.id) {
                out.push(Problem::error(
                    Some(&s.id),
                    "step ids are lower-case letters, digits and dashes",
                ));
            }
            if !seen.insert(s.id.as_str()) {
                out.push(Problem::error(Some(&s.id), "two steps have this id"));
            }
        }
        let ids: HashSet<&str> = self.steps.iter().map(|s| s.id.as_str()).collect();
        for s in &self.steps {
            let at = Some(s.id.as_str());
            for n in &s.needs {
                if !ids.contains(n.as_str()) {
                    out.push(Problem::error(
                        at,
                        format!("needs {n}, which is not a step"),
                    ));
                } else if n == &s.id {
                    out.push(Problem::error(at, "a step cannot need itself"));
                }
            }
            match s.kind {
                StepKind::Auto => {
                    if s.command.as_deref().is_none_or(str::is_empty) {
                        out.push(Problem::error(at, "an auto step needs a command"));
                    }
                }
                StepKind::Human => {
                    if s.sheet.is_null() {
                        out.push(Problem::error(at, "a human step needs a sheet"));
                    } else if let Err(e) = check_sheet(&s.sheet) {
                        out.push(Problem::error(at, e));
                    }
                }
                StepKind::Gate => {
                    if s.when.is_none() {
                        out.push(Problem::error(at, "a gate needs a when rule"));
                    }
                    if let Some(f) = &s.on_fail
                        && f != "stop"
                    {
                        match f.strip_prefix("send_back:") {
                            Some(t) if ids.contains(t) => {}
                            _ => out.push(Problem::error(
                                at,
                                format!("on_fail is stop or send_back:<step>, not {f:?}"),
                            )),
                        }
                    }
                }
                StepKind::Review => match &s.reviews {
                    Some(r) if ids.contains(r.as_str()) => {}
                    Some(r) => out.push(Problem::error(
                        at,
                        format!("reviews {r}, which is not a step"),
                    )),
                    None => out.push(Problem::error(
                        at,
                        "a review step names the step it reviews",
                    )),
                },
            }
            if s.kind == StepKind::Review && s.sign_off == SignOff::Any {
                out.push(Problem::error(
                    at,
                    "a review is always a person's: leave sign_off out",
                ));
            }
            if matches!(s.kind, StepKind::Human | StepKind::Review) {
                match &s.role {
                    None => out.push(Problem::error(at, "a step for a person needs a role")),
                    Some(r) if !self.roles.contains(r) => out.push(Problem::error(
                        at,
                        format!("role {r} is not one of the template's roles"),
                    )),
                    _ => {}
                }
            }
            if let Some(p) = &s.review
                && !self.roles.contains(&p.by)
            {
                out.push(Problem::error(
                    at,
                    format!(
                        "review by {}, which is not one of the template's roles",
                        p.by
                    ),
                ));
            }
            if let Some(w) = &s.when
                && let Err(e) = Condition::parse(w)
            {
                out.push(Problem::error(at, format!("when: {e}")));
            }
            if !matches!(s.basis.as_str(), "" | "sourced" | "assumed" | "patina") {
                out.push(Problem::error(at, "basis is sourced, assumed or patina"));
            }
        }
        if let Some(c) = self.cycle() {
            out.push(Problem::error(
                Some(&c),
                "the steps' needs go round in a loop",
            ));
        }
        for s in &self.steps {
            if let Some(c) = &s.command
                && !c.is_empty()
                && !known(c)
            {
                out.push(Problem::missing(&s.id, c));
            }
        }
        out
    }

    /// Commands the template needs that Patina does not have yet.
    pub fn missing(&self) -> Vec<String> {
        let mut m: Vec<String> = self
            .steps
            .iter()
            .filter_map(|s| s.command.clone())
            .filter(|c| !command_known(c))
            .collect();
        m.dedup();
        m
    }

    /// Can a run of it start? Its definition is right and every command
    /// exists.
    pub fn runnable(&self) -> bool {
        self.check(&command_known).is_empty()
    }

    /// A step on a loop of needs, if any.
    fn cycle(&self) -> Option<String> {
        let mut state: HashMap<&str, u8> = HashMap::new();
        fn visit<'a>(t: &'a Template, id: &'a str, state: &mut HashMap<&'a str, u8>) -> bool {
            match state.get(id) {
                Some(1) => return true,
                Some(2) => return false,
                _ => {}
            }
            state.insert(id, 1);
            if let Some(s) = t.step(id) {
                for n in &s.needs {
                    if t.step(n).is_some() && visit(t, n, state) {
                        return true;
                    }
                }
            }
            state.insert(id, 2);
            false
        }
        self.steps
            .iter()
            .find(|s| visit(self, &s.id, &mut state))
            .map(|s| s.id.clone())
    }

    /// The steps in an order where each comes after what it needs (file
    /// order where that already holds).
    pub fn ordered(&self) -> Vec<&Step> {
        let mut done: HashSet<&str> = HashSet::new();
        let mut out = Vec::new();
        while out.len() < self.steps.len() {
            let before = out.len();
            for s in &self.steps {
                if !done.contains(s.id.as_str())
                    && s.needs.iter().all(|n| done.contains(n.as_str()))
                {
                    done.insert(&s.id);
                    out.push(s);
                }
            }
            if out.len() == before {
                // A loop: the rest in file order.
                out.extend(self.steps.iter().filter(|s| !done.contains(s.id.as_str())));
                break;
            }
        }
        out
    }
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

fn check_sheet(sheet: &Value) -> Result<(), String> {
    match sheet {
        Value::String(k) => {
            if SHEET_KINDS.contains(&k.as_str()) {
                Ok(())
            } else {
                Err(format!(
                    "sheet {k:?} is not a built-in sheet ({})",
                    SHEET_KINDS.join(", ")
                ))
            }
        }
        Value::Object(o) => {
            let items = o
                .get("items")
                .and_then(Value::as_array)
                .ok_or("an inline sheet has items")?;
            let mut ids = HashSet::new();
            for i in items {
                let id = i["id"].as_str().unwrap_or("");
                let ty = i["type"].as_str().unwrap_or("");
                if !ITEM_TYPES.contains(&ty) {
                    return Err(format!(
                        "sheet item {id:?} has type {ty:?}; types are {}",
                        ITEM_TYPES.join(", ")
                    ));
                }
                if id.is_empty() {
                    return Err(format!("a {ty} item needs an id"));
                }
                if !ids.insert(id) {
                    return Err(format!("two sheet items have id {id}"));
                }
            }
            if let Some(from) = o.get("outcome").and_then(|v| v["from"].as_str())
                && !ids.contains(from)
            {
                return Err(format!("outcome comes from {from}, which is not an item"));
            }
            Ok(())
        }
        _ => Err("sheet is a built-in sheet's name or a table of items".into()),
    }
}

/// The command that checks a multiplex slide.
pub const QC_MULTIPLEX: &str = "qc.multiplex";
/// The template of a lab's own check of it, and the one that uses what was
/// checked.
pub const MULTIPLEX_CHECK: &str = "mxif-qc-check";
pub const MULTIPLEX_QC: &str = "mxif-qc";

/// The pair source slide QC writes ([`QC_KEYS`]).
pub const QC_SOURCE: &str = "qc";

/// Slide QC's pairs and the step outputs they become: the first is
/// `qc.tissue`'s, all of them `qc.metrics`'s.
pub const QC_KEYS: [(&str, &str); 10] = [
    ("QC tissue mm2", "tissue_mm2"),
    ("QC blur", "blur"),
    ("QC brightness", "brightness"),
    ("QC contrast", "contrast"),
    ("QC pen marks", "pen_marks"),
    ("QC stain", "stain"),
    ("QC fold", "fold"),
    ("QC pen", "pen"),
    ("QC usable mm2", "usable_mm2"),
    ("QC ignored mm2", "ignored_mm2"),
];

/// A person's answers to a step's inline sheet, checked against its
/// items: a choice is one of its options, a checklist some of them, a
/// number a number; items not marked optional must be answered. Returns
/// the step record to keep (state done, the answers as outputs).
pub fn answer(
    t: &Template,
    step: &str,
    answers: &Value,
    by: &str,
    at: &str,
) -> Result<StepRecord, String> {
    let s = t
        .step(step)
        .ok_or_else(|| format!("{} has no step {step}", t.key()))?;
    let review;
    let items = match s.kind {
        StepKind::Human => s.sheet["items"]
            .as_array()
            .ok_or_else(|| format!("step {step} has no sheet to answer here"))?,
        StepKind::Review => {
            review = review_items();
            if answers["verdict"] == SEND_BACK
                && answers["note"].as_str().is_none_or(|n| n.trim().is_empty())
            {
                return Err("say why it goes back, in the note".into());
            }
            &review
        }
        _ => return Err(format!("step {step} is not a person's step")),
    };
    let given = answers
        .as_object()
        .ok_or("answers map item ids to values")?;
    for k in given.keys() {
        if !items.iter().any(|i| i["id"] == k.as_str()) {
            return Err(format!("the sheet has no item {k}"));
        }
    }
    let mut outputs = BTreeMap::new();
    for i in items {
        let id = i["id"].as_str().unwrap_or_default();
        let options: Vec<&str> = i["options"]
            .as_array()
            .map(|a| a.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        // A list of thresholds is given even when empty: it says which
        // are missing.
        let listed = i["type"] == "thresholds";
        let v = given.get(id).filter(|v| match v {
            Value::Null => false,
            Value::String(x) => !x.trim().is_empty(),
            Value::Array(a) => listed || !a.is_empty(),
            _ => true,
        });
        let Some(v) = v else {
            if i["optional"].as_bool() != Some(true) {
                let q = i["question"].as_str().unwrap_or(id);
                return Err(format!("answer {q:?} first"));
            }
            continue;
        };
        match i["type"].as_str().unwrap_or_default() {
            // How many annotations of the item's class the slide has, as
            // the caller counted them.
            "annotations" => {
                let n = v.as_f64().ok_or_else(|| format!("{id} is a count"))?;
                let (lo, hi) = (i["min"].as_f64(), i["max"].as_f64());
                if lo.is_some_and(|lo| n < lo) || hi.is_some_and(|hi| n > hi) {
                    let class = i["class"].as_str().unwrap_or("area");
                    let want = match (lo, hi) {
                        (Some(lo), Some(hi)) => format!("{lo} to {hi}"),
                        (Some(lo), None) => format!("at least {lo}"),
                        (None, Some(hi)) => format!("at most {hi}"),
                        _ => unreachable!(),
                    };
                    return Err(format!(
                        "draw {want} {class} annotations on the slide (it has {n})"
                    ));
                }
            }
            // The slide's example areas, as the caller described them
            // ([`examples_of`]).
            "examples" => {
                if !v.is_object() {
                    return Err(format!("{id} is read from the slide"));
                }
            }
            // The markers with a threshold, as the caller found them.
            "thresholds" => {
                let have: Vec<&str> = v
                    .as_array()
                    .map(|a| a.iter().filter_map(Value::as_str).collect())
                    .ok_or_else(|| format!("{id} is a list of markers"))?;
                let missing: Vec<&str> = i["markers"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .filter(|m| !have.iter().any(|h| h.eq_ignore_ascii_case(m)))
                    .collect();
                if !missing.is_empty() {
                    return Err(format!(
                        "set a threshold for {} (Gating panel)",
                        missing.join(", ")
                    ));
                }
                let named = i["markers"].as_array().is_some_and(|a| !a.is_empty());
                if !named && have.is_empty() {
                    return Err("set a threshold for at least one marker (Gating panel)".into());
                }
            }
            // A word on each area of the slide's sample; [`answer_on`] has
            // checked them against the slide.
            "areas" => {
                if !v.is_array() {
                    return Err(format!("{id} is a list of judged areas"));
                }
            }
            // Objects drawn by an earlier step that the person accepts as
            // they are or after editing them on the slide.
            "accept-objects" => {
                let x = v.as_str().unwrap_or_default();
                let allowed = if options.is_empty() {
                    ACCEPT_OBJECTS.to_vec()
                } else {
                    options.clone()
                };
                if !allowed.contains(&x) {
                    return Err(format!("{id} is one of {}", allowed.join(", ")));
                }
            }
            "choice" => {
                let x = v.as_str().unwrap_or_default();
                if !options.contains(&x) {
                    return Err(format!("{id} is one of {}", options.join(", ")));
                }
            }
            "checklist" => {
                let ok = v.as_array().is_some_and(|a| {
                    a.iter()
                        .all(|x| x.as_str().is_some_and(|x| options.contains(&x)))
                });
                if !ok {
                    return Err(format!("{id} is a list of {}", options.join(", ")));
                }
            }
            "number" => {
                if v.as_f64().is_none() {
                    return Err(format!("{id} is a number"));
                }
            }
            "text" => {
                if !v.is_string() {
                    return Err(format!("{id} is text"));
                }
            }
            other => return Err(format!("{other} items can't be answered here yet")),
        }
        outputs.insert(id.to_owned(), v.clone());
    }
    Ok(StepRecord {
        state: TaskState::Done,
        by: by.to_owned(),
        at: at.to_owned(),
        template: t.key(),
        outputs,
        note: String::new(),
        inputs: String::new(),
        agent: false,
    })
}

/// A person's answers to `step` on one slide of a run: refused while the
/// step is not open there yet (waiting, skipped); stale and finished
/// answers may be given again. The record carries what it was given from,
/// so a later change makes it stale. Who may answer is the caller's rule.
///
/// `agent` says an agent (or a script) answers, not a person: only steps
/// that [`Step::agent_may_answer`] take it, and the record says so.
#[allow(clippy::too_many_arguments)]
pub fn answer_on(
    t: &Template,
    wf: &Workflow,
    slide: &Slide,
    step: &str,
    answers: &Value,
    by: &str,
    at: &str,
    agent: bool,
) -> Result<StepRecord, String> {
    if agent {
        t.step(step)
            .ok_or_else(|| format!("{} has no step {step}", t.key()))?
            .agent_may_answer()?;
    }
    let state = slide_states(t, wf, slide)
        .into_iter()
        .find(|(i, _)| i == step)
        .map(|(_, x)| x);
    if matches!(state, None | Some(TaskState::Waiting | TaskState::Skipped)) {
        return Err(format!("step {step} is not open on this slide yet"));
    }
    let mut resolved = t.clone();
    if let Some(s) = resolved.steps.iter_mut().find(|s| s.id == step)
        && let Some(items) = s.sheet.get_mut("items")
        && let Some(list) = items.as_array()
    {
        let list = resolve_items(t, wf, list);
        for i in list.iter().filter(|i| i["type"] == "areas") {
            let id = i["id"].as_str().unwrap_or_default();
            let s = areas_of(wf, slide, i).ok_or("the slide has no areas to judge yet")?;
            multiplex_qc::read_judged(&s, areas_asked(i), &answers[id])?;
        }
        *items = Value::Array(list);
    }
    let mut rec = answer(&resolved, step, answers, by, at)?;
    rec.inputs = inputs_of(t, wf, slide, step);
    rec.agent = agent;
    Ok(rec)
}

/// What the step that an `areas` item names measured on the slide.
fn areas_of(wf: &Workflow, slide: &Slide, item: &Value) -> Option<multiplex_qc::Summary> {
    let r = record(slide, &wf.id, item["from"].as_str()?)?;
    multiplex_qc::Summary::of_outputs(&r.outputs)
}

/// How many areas of a slide an `areas` item asks about.
fn areas_asked(item: &Value) -> usize {
    let n = item["count"].as_f64().unwrap_or(20.0);
    (n as usize).clamp(2, multiplex_qc::SAMPLE)
}

/// An `areas` item with the areas to judge, the slide's markers and the
/// faults to name. What the rules said of them stays out: a person who knows
/// it can't check it.
fn with_areas(wf: &Workflow, slide: &Slide, mut item: Value) -> Value {
    if let Some(s) = areas_of(wf, slide, &item) {
        let areas = s.to_judge(areas_asked(&item));
        let areas: Vec<Value> = areas
            .iter()
            .map(|(i, p)| serde_json::json!({ "area": i, "x": p.x, "y": p.y }))
            .collect();
        item["areas"] = serde_json::json!(areas);
        item["side"] = serde_json::json!(s.side);
        item["markers"] = serde_json::json!(s.usable.keys().collect::<Vec<_>>());
        let faults = multiplex_qc::FAULTS.iter();
        item["faults"] = faults
            .map(|f| serde_json::json!({ "key": f.key, "name": f.name }))
            .collect();
    }
    item
}

/// How the rules did in a lab's check ([`MULTIPLEX_CHECK`]), on the slides
/// its people have judged; `None` for other runs.
pub fn check_tally(t: &Template, wf: &Workflow, slides: &[Slide]) -> Option<multiplex_qc::Tally> {
    let step = t.steps.iter().find(|s| s.kind == StepKind::Human)?;
    let item = step.sheet["items"]
        .as_array()?
        .iter()
        .find(|i| i["type"] == "areas")?;
    let id = item["id"].as_str()?;
    let mine: Vec<&Slide> = slides
        .iter()
        .filter(|s| wf.covers(&work::case_of(s)) && !work::is_copy(s))
        .collect();
    let judged: Vec<_> = mine
        .iter()
        .filter_map(|s| {
            let states = slide_states(t, wf, s);
            let done = states
                .iter()
                .any(|(i, x)| *i == step.id && *x == TaskState::Done);
            let r = record(s, &wf.id, &step.id).filter(|_| done)?;
            let of: Vec<multiplex_qc::Judged> =
                serde_json::from_value(r.outputs.get(id)?.clone()).ok()?;
            Some((areas_of(wf, s, item)?, of, r.by))
        })
        .collect();
    Some(multiplex_qc::tally(&judged, mine.len()))
}

/// What a lab's check must reach, from its settings.
pub fn check_limits(t: &Template, wf: &Workflow) -> multiplex_qc::Limits {
    let n = |k: &str| setting(t, wf, k).as_f64().unwrap_or(0.0);
    multiplex_qc::Limits {
        min_slides: n("min_slides").max(0.0) as usize,
        min_caught: n("min_caught"),
        max_false_alarms: n("max_false_alarms"),
    }
}

/// Fill in the items of a step's sheet that the slide itself answers, so
/// nobody (person or agent) asserts them: `annotations` items get how many
/// area annotations of the item's class the slide has, `thresholds` items
/// the markers its gating sets.
pub async fn count_items(
    store: &dyn crate::project::ProjectStore,
    t: &Template,
    w: &Workflow,
    project: &str,
    slide: &Slide,
    step: &str,
    answers: &mut Value,
) -> Result<(), String> {
    let Some(items) = t.step(step).and_then(|s| s.sheet["items"].as_array()) else {
        return Ok(());
    };
    let items = resolve_items(t, w, items);
    if !answers.is_object() {
        *answers = serde_json::json!({});
    }
    let p = project.to_owned();
    for i in &items {
        let id = i["id"].as_str().unwrap_or_default();
        match i["type"].as_str() {
            Some("annotations") => {
                let class = i["class"].as_str().unwrap_or_default();
                let saved = store
                    .load_annotations(&p, &slide.id)
                    .await
                    .map_err(|e| e.to_string())?;
                let (anns, _) = crate::geojson::parse(&saved.features)?;
                let n = anns
                    .iter()
                    .filter(|a| a.shape.is_area())
                    .filter(|a| {
                        a.class
                            .as_deref()
                            .is_some_and(|c| c.eq_ignore_ascii_case(class))
                    })
                    .count();
                answers[id] = serde_json::json!(n);
            }
            Some("examples") => {
                let saved = store
                    .load_annotations(&p, &slide.id)
                    .await
                    .map_err(|e| e.to_string())?;
                answers[id] = examples_of(&saved.features, &class_list(&i["classes"]));
            }
            Some("thresholds") => {
                let dets = store
                    .read_detections(&p, &slide.id)
                    .await
                    .map_err(|e| e.to_string())?
                    .unwrap_or_default();
                let gated: Vec<String> = dets
                    .gating
                    .map(|g| g.markers.into_iter().map(|m| m.marker).collect())
                    .unwrap_or_default();
                answers[id] = serde_json::json!(gated);
            }
            _ => {}
        }
    }
    Ok(())
}

/// Class names from a list, or from text separated by commas (a run's
/// setting).
pub fn class_list(v: &Value) -> Vec<String> {
    let names: Vec<&str> = match v {
        Value::String(s) => s.split(',').collect(),
        Value::Array(a) => a.iter().filter_map(Value::as_str).collect(),
        _ => Vec::new(),
    };
    names
        .into_iter()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .collect()
}

/// A slide's example areas of `classes`: how many of each, and a digest of
/// their shapes that changes when one is added, removed, reshaped or given
/// another class. A pixel classifier's own areas are not examples.
pub fn examples_of(features: &Value, classes: &[String]) -> Value {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut shapes = Vec::new();
    for f in features["features"].as_array().into_iter().flatten() {
        if crate::pixel_classifier::is_classifier_feature(f, None) {
            continue;
        }
        let Ok((a, _)) = crate::geojson::from_feature(f) else {
            continue;
        };
        if let Some(c) = a.class.filter(|c| classes.contains(c))
            && a.shape.is_area()
        {
            shapes.push(format!("{c} {}", f["geometry"]));
            *counts.entry(c).or_default() += 1;
        }
    }
    shapes.sort();
    serde_json::json!({ "areas": counts, "digest": digest(&shapes.join("\n")) })
}

/// Once a person has answered a step whose sheet asks about example areas
/// (and did not leave the slide out), approve the areas an agent drafted
/// there. Returns how many there were.
pub async fn approve_examples(
    store: &dyn crate::project::ProjectStore,
    t: &Template,
    project: &str,
    slide: &Slide,
    step: &str,
    rec: &StepRecord,
) -> Result<usize, String> {
    let Some(s) = t.step(step) else { return Ok(0) };
    let asks = s.sheet["items"]
        .as_array()
        .is_some_and(|a| a.iter().any(|i| i["type"] == "examples"));
    let out = s.sheet["outcome"]["from"]
        .as_str()
        .and_then(|from| rec.outputs.get(from))
        .is_some_and(|v| {
            s.sheet["outcome"]["stop_on"]
                .as_array()
                .is_some_and(|a| a.contains(v))
        });
    if !asks || out || rec.agent || rec.state != TaskState::Done {
        return Ok(0);
    }
    let p = project.to_owned();
    let saved = store
        .load_annotations(&p, &slide.id)
        .await
        .map_err(|e| e.to_string())?;
    let mut all = saved.features;
    let n = all["features"].as_array_mut().map_or(0, |a| {
        crate::pixel_classifier::approve_drafts(a, &rec.by, &rec.at)
    });
    if n > 0 {
        store
            .save_annotations(&p, &slide.id, all, saved.revision)
            .await
            .map_err(|e| e.to_string())?;
    }
    Ok(n)
}

/// The verdicts of a review step, which checks an earlier step's work.
pub const APPROVE: &str = "approve";
pub const SEND_BACK: &str = "send back";

/// A review step's sheet: approve or send back, with a note.
pub fn review_items() -> Vec<Value> {
    vec![
        serde_json::json!({ "id": "verdict", "type": "choice", "question": "Is it right?", "options": [APPROVE, SEND_BACK] }),
        serde_json::json!({ "id": "note", "type": "text", "question": "Note (needed to send it back)", "optional": true }),
    ]
}

/// A step's sheet items with `settings.<name>` values (an item's class or
/// markers) replaced by the run's setting.
pub fn resolve_items(t: &Template, wf: &Workflow, items: &[Value]) -> Vec<Value> {
    let setting = |v: &Value| -> Option<Value> {
        let name = v.as_str()?.strip_prefix("settings.")?;
        wf.settings
            .get(name)
            .cloned()
            .or_else(|| t.setting_default(name))
    };
    items
        .iter()
        .map(|i| {
            let mut i = i.clone();
            if let Some(o) = i.as_object_mut() {
                for v in o.values_mut() {
                    if let Some(x) = setting(v) {
                        *v = x;
                    }
                }
            }
            i
        })
        .collect()
}

/// What a review's answer does to the step it reviews: sent back, that
/// step's record (kept, with the note, as sent back) to write in place of
/// the review's own, which is not kept.
pub fn sent_back(
    t: &Template,
    wf: &Workflow,
    slide: &Slide,
    step: &str,
    rec: &StepRecord,
) -> Option<(String, StepRecord)> {
    let s = t.step(step)?;
    if s.kind != StepKind::Review || rec.outputs.get("verdict")? != SEND_BACK {
        return None;
    }
    let target = s.reviews.clone()?;
    let mut back = record(slide, &wf.id, &target).unwrap_or(StepRecord {
        state: TaskState::SentBack,
        by: String::new(),
        at: String::new(),
        template: t.key(),
        outputs: BTreeMap::new(),
        note: String::new(),
        inputs: String::new(),
        agent: false,
    });
    back.state = TaskState::SentBack;
    back.note = format!(
        "Sent back by {}: {}",
        rec.by,
        rec.outputs
            .get("note")
            .and_then(Value::as_str)
            .unwrap_or_default()
    );
    Some((target, back))
}

/// Why [`due_runs`] refused.
#[derive(Debug, Clone, PartialEq)]
pub enum RunError {
    /// The template has no such automatic step.
    NoStep(String),
    /// A slide asked for is not in the run.
    NotInRun(String),
}

impl std::fmt::Display for RunError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RunError::NoStep(m) => f.write_str(m),
            RunError::NotInRun(s) => write!(f, "slide {s} in this run"),
        }
    }
}

/// What running a run's automatic steps would do now: for each slide (of
/// `only`, or every slide in the run) whose automatic step (`step`, or
/// each) is ready or stale and has one of `runs_here`'s commands, the
/// slide's (id, uri) under the job that does it. Slide QC's steps are one
/// pass, `qc`; other commands go under their own name.
pub fn due_runs(
    t: &Template,
    wf: &Workflow,
    slides: &[Slide],
    assignments: &[Assignment],
    step: Option<&str>,
    only: &[String],
    runs_here: &[&str],
) -> Result<BTreeMap<String, Vec<(String, String)>>, RunError> {
    let steps: Vec<&Step> = t
        .steps
        .iter()
        .filter(|s| s.kind == StepKind::Auto)
        .filter(|s| step.is_none_or(|x| x == s.id))
        .collect();
    if let Some(x) = step
        && steps.is_empty()
    {
        return Err(RunError::NoStep(format!(
            "{} has no automatic step {x}",
            t.key()
        )));
    }
    let grid = run_grid(t, wf, slides, assignments);
    let in_run: HashSet<&str> = grid
        .cases
        .iter()
        .flat_map(|c| c.slides.iter().map(|s| s.id.as_str()))
        .collect();
    if let Some(x) = only.iter().find(|x| !in_run.contains(x.as_str())) {
        return Err(RunError::NotInRun(x.clone()));
    }
    let mut out: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
    for s in slides.iter().filter(|s| in_run.contains(s.id.as_str())) {
        if !only.is_empty() && !only.contains(&s.id) {
            continue;
        }
        let states = slide_states(t, wf, s);
        for st in &steps {
            let now = states.iter().find(|(i, _)| *i == st.id).map(|(_, x)| *x);
            if !matches!(now, Some(TaskState::Ready | TaskState::Stale)) {
                continue;
            }
            let Some(cmd) = st.command.as_deref().filter(|c| runs_here.contains(c)) else {
                continue;
            };
            let job = match cmd {
                "qc.tissue" | "qc.metrics" => "qc",
                other => other,
            };
            let entry = (s.id.clone(), s.uri.clone());
            let list = out.entry(job.to_owned()).or_default();
            if !list.contains(&entry) {
                list.push(entry);
            }
        }
    }
    Ok(out)
}

/// A digest of what `step` is done from on a slide: the outputs of the
/// steps it needs (and theirs), and the run's settings. Kept in a person's
/// step record; when it no longer matches, their answer is stale.
pub fn inputs_of(t: &Template, wf: &Workflow, slide: &Slide, step: &str) -> String {
    let (_, outputs) = states_and_outputs(t, wf, slide);
    inputs_digest(t, wf, &outputs, step)
}

fn inputs_digest(
    t: &Template,
    wf: &Workflow,
    outputs: &HashMap<String, Value>,
    step: &str,
) -> String {
    // Every step this one needs, directly or not.
    let mut need: Vec<&str> = Vec::new();
    let mut todo = vec![step];
    while let Some(s) = todo.pop() {
        for n in t.step(s).map(|x| x.needs.as_slice()).unwrap_or_default() {
            if !need.contains(&n.as_str()) {
                need.push(n);
                todo.push(n);
            }
        }
    }
    let mut keys: Vec<(&String, &Value)> = outputs
        .iter()
        .filter(|(k, _)| k.split_once('.').is_some_and(|(s, _)| need.contains(&s)))
        .collect();
    keys.sort_by(|a, b| a.0.cmp(b.0));
    let text = serde_json::json!({
        "outputs": keys,
        "settings": wf.settings,
    })
    .to_string();
    digest(&text)
}

/// A short digest of `text`.
pub fn digest(text: &str) -> String {
    // FNV-1a: stable across builds and platforms.
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in text.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x100_0000_01b3);
    }
    format!("{h:016x}")
}

/// Built-in sheets.
pub const SHEET_KINDS: [&str; 1] = ["phi-decision"];

/// The answers to an `accept-objects` item that names no options.
pub const ACCEPT_OBJECTS: [&str; 2] = ["accepted", "edited"];

/// Item types of an inline sheet.
pub const ITEM_TYPES: [&str; 10] = [
    "choice",
    "checklist",
    "number",
    "text",
    "annotations",
    "examples",
    "accept-objects",
    "thresholds",
    "table",
    "areas",
];

/// The built-in templates.
pub fn builtin() -> Vec<Template> {
    BUILTIN
        .iter()
        .map(|(id, text)| {
            Template::parse(text).unwrap_or_else(|e| panic!("built-in template {id}: {e}"))
        })
        .collect()
}

/// Templates shown to people without the experimental switch: only those
/// tested end to end on real slides. A new one stays out until it has been
/// (runs set up with it keep working).
pub const RELEASED: [&str; 10] = [
    PHI_REVIEW,
    "slide-qc",
    "he-tumour",
    "tissue-teach",
    "mif-immunoprofile",
    "cyclic-multiplex",
    "debris-cleanup",
    "ct-anatomy",
    MULTIPLEX_QC,
    MULTIPLEX_CHECK,
];

/// Those with automatic steps that a server can't run yet: they are offered
/// for library projects only.
pub const LIBRARY_ONLY: [&str; 5] = [
    "he-tumour",
    "tissue-teach",
    "mif-immunoprofile",
    "cyclic-multiplex",
    "debris-cleanup",
];

/// Those that need a server: they work on the scans of a project's DICOM
/// archive, which a library project does not have, or its people judge areas
/// in the browser.
pub const SERVER_ONLY: [&str; 2] = ["ct-anatomy", MULTIPLEX_CHECK];

static EXPERIMENTAL: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// Whether untested templates are offered too: set with
/// [`set_experimental`], or the environment variable
/// `PATINA_EXPERIMENTAL_WORKFLOWS=1` (desktop and server).
pub fn experimental() -> bool {
    use std::sync::atomic::Ordering;
    match EXPERIMENTAL.load(Ordering::Relaxed) {
        1 => false,
        2 => true,
        _ => {
            #[cfg(not(target_arch = "wasm32"))]
            let on = std::env::var("PATINA_EXPERIMENTAL_WORKFLOWS")
                .is_ok_and(|v| matches!(v.trim(), "1" | "true" | "yes"));
            #[cfg(target_arch = "wasm32")]
            let on = false;
            EXPERIMENTAL.store(if on { 2 } else { 1 }, Ordering::Relaxed);
            on
        }
    }
}

/// Offer untested templates too (or stop offering them).
pub fn set_experimental(on: bool) {
    EXPERIMENTAL.store(if on { 2 } else { 1 }, std::sync::atomic::Ordering::Relaxed);
}

/// Whether a template is offered: released, or experimental is on.
pub fn offered_id(id: &str, experimental: bool) -> bool {
    let id = id.split('@').next().unwrap_or(id);
    experimental || RELEASED.contains(&id)
}

/// The same for a server's projects, without the [`LIBRARY_ONLY`] ones.
pub fn offered_on_server(id: &str, experimental: bool) -> bool {
    let name = id.split('@').next().unwrap_or(id);
    offered_id(id, experimental) && (experimental || !LIBRARY_ONLY.contains(&name))
}

/// The same for a library project, without the [`SERVER_ONLY`] ones and
/// PHI review, which the library does without a run.
pub fn offered_in_library(id: &str, experimental: bool) -> bool {
    let name = id.split('@').next().unwrap_or(id);
    offered_id(id, experimental) && name != PHI_REVIEW && !SERVER_ONLY.contains(&name)
}

/// The built-in templates people may pick: [`RELEASED`] ones, or every
/// one when [`experimental`] is on.
pub fn offered() -> Vec<Template> {
    let on = experimental();
    builtin()
        .into_iter()
        .filter(|t| offered_id(&t.id, on))
        .collect()
}

/// A built-in template's TOML source.
pub fn builtin_source(id: &str) -> Option<&'static str> {
    BUILTIN.iter().find(|(i, _)| *i == id).map(|(_, t)| *t)
}

/// A built-in template by id (and version, when given).
pub fn find(id: &str, version: Option<u32>) -> Option<Template> {
    builtin()
        .into_iter()
        .find(|t| t.id == id && version.is_none_or(|v| v == t.version))
}

/// Whether a template's steps work on scans rather than slides.
pub fn on_scans(t: &Template) -> bool {
    t.steps.iter().any(|s| s.on == Unit::Scan)
}

/// The template a run follows: `phi-review@1` for every run so far.
pub fn template_of(wf: &Workflow) -> Option<Template> {
    find(&wf.template, Some(wf.template_version))
}

/// One template in a list: what it is and whether it can run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct TemplateSummary {
    pub id: String,
    pub version: u32,
    pub name: String,
    pub description: String,
    pub unit: String,
    pub steps: usize,
    /// Steps a person does.
    pub human: usize,
    /// Built into Patina (as against added to a server or project).
    pub builtin: bool,
    pub runnable: bool,
    /// Commands it needs that Patina does not have yet.
    pub missing: Vec<String>,
}

impl TemplateSummary {
    pub fn of(t: &Template, builtin: bool) -> Self {
        Self {
            id: t.id.clone(),
            version: t.version,
            name: t.name.clone(),
            description: t.description.clone(),
            unit: t.unit.id().into(),
            steps: t.steps.len(),
            human: t
                .steps
                .iter()
                .filter(|s| matches!(s.kind, StepKind::Human | StepKind::Review))
                .count(),
            builtin,
            runnable: t.runnable(),
            missing: t.missing(),
        }
    }
}

/// One template in full, as the server's template route and the
/// `workflow.template` command show it: the template, its summary, the
/// run order, its problems and its TOML text. `key` is `id` or
/// `id@version`.
pub fn detail(key: &str) -> Result<Value, String> {
    let (name, version) = match key.split_once('@') {
        Some((n, v)) => (
            n,
            Some(
                v.parse::<u32>()
                    .map_err(|_| format!("version {v:?} is not a number"))?,
            ),
        ),
        None => (key, None),
    };
    let t = find(name, version)
        .filter(|t| offered_id(&t.id, experimental()))
        .ok_or_else(|| format!("no template {key}"))?;
    let mut v = serde_json::json!(t);
    v["summary"] = serde_json::json!(TemplateSummary::of(&t, true));
    v["problems"] = serde_json::json!(t.check(&command_known));
    v["order"] = serde_json::json!(t.ordered().iter().map(|s| &s.id).collect::<Vec<_>>());
    v["toml"] = serde_json::json!(builtin_source(&t.id).unwrap_or_default());
    Ok(v)
}

/// Check a template's TOML text: `ok` (it loads), `runnable` (every
/// command exists), its summary and its problems.
pub fn check_text(text: &str) -> Value {
    match Template::parse(text) {
        Err(e) => serde_json::json!({
            "ok": false,
            "runnable": false,
            "problems": [Problem { step: None, message: e, level: "error".into() }],
        }),
        Ok(t) => {
            let problems = t.check(&command_known);
            serde_json::json!({
                "ok": problems.iter().all(|p| p.level != "error"),
                "runnable": t.runnable(),
                "summary": TemplateSummary::of(&t, false),
                "problems": problems,
            })
        }
    }
}

/// Where one step is for one slide.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub enum TaskState {
    /// A step it needs is not done yet.
    Waiting,
    /// Can start: queued for a job, or on someone's My work.
    Ready,
    /// A job is running, or a person has started.
    Running,
    /// Someone asked for a second look.
    Unsure,
    /// Sent back with a note.
    SentBack,
    /// Done, and waiting for a sampled second check.
    Checking,
    /// Finished.
    Done,
    /// A `when` rule was false.
    Skipped,
    /// A job failed, or a gate stopped the case.
    Failed,
    /// An input changed after it was done.
    Stale,
    /// Can't be done where the run is kept: a de-identified copy of a
    /// slide streamed from elsewhere, which is not a file to copy. Counts as
    /// finished so the run can complete; the reason is shown beside it.
    NotHere,
}

impl TaskState {
    pub const ALL: [TaskState; 11] = [
        TaskState::Waiting,
        TaskState::Ready,
        TaskState::Running,
        TaskState::Unsure,
        TaskState::SentBack,
        TaskState::Checking,
        TaskState::Done,
        TaskState::Skipped,
        TaskState::Failed,
        TaskState::Stale,
        TaskState::NotHere,
    ];

    pub fn id(self) -> &'static str {
        match self {
            TaskState::Waiting => "waiting",
            TaskState::Ready => "ready",
            TaskState::Running => "running",
            TaskState::Unsure => "unsure",
            TaskState::SentBack => "sent_back",
            TaskState::Checking => "checking",
            TaskState::Done => "done",
            TaskState::Skipped => "skipped",
            TaskState::Failed => "failed",
            TaskState::Stale => "stale",
            TaskState::NotHere => "not_here",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            TaskState::Waiting => "Waiting",
            TaskState::Ready => "Ready",
            TaskState::Running => "Running",
            TaskState::Unsure => "Unsure",
            TaskState::SentBack => "Sent back",
            TaskState::Checking => "Second check",
            TaskState::Done => "Done",
            TaskState::Skipped => "Skipped",
            TaskState::Failed => "Stopped",
            TaskState::Stale => "Stale",
            TaskState::NotHere => "Not here",
        }
    }

    /// Lets the steps that need it go ahead.
    pub fn finished(self) -> bool {
        matches!(
            self,
            TaskState::Done | TaskState::Checking | TaskState::Skipped | TaskState::NotHere
        )
    }

    /// The PHI review stage a decision-sheet task stands for.
    pub fn of_stage(s: Stage) -> Self {
        match s {
            Stage::Check => TaskState::Waiting,
            Stage::Review => TaskState::Ready,
            Stage::SentBack => TaskState::SentBack,
            Stage::SecondLook => TaskState::Unsure,
            Stage::SecondCheck => TaskState::Checking,
            Stage::SignedOff => TaskState::Done,
        }
    }
}

/// A step record: what a step that has no reader of its own did on a
/// slide. Kept as the JSON value of the pair `step:<run>:<step>` under
/// source [`SOURCE`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StepRecord {
    pub state: TaskState,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub by: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub at: String,
    /// `id@version` of the template.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub template: String,
    /// What it produced that later steps' `when` rules may read.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub outputs: BTreeMap<String, Value>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
    /// A digest of what the step was done from (earlier steps' outputs and
    /// the run's settings); when they change the step is stale.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub inputs: String,
    /// An agent answered it, not a person (`by` is the account it used).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub agent: bool,
}

/// The id of a CT series in a run over scans ([`Unit::Scan`]).
pub fn scan_id(study: &str, series: &str) -> String {
    format!("study:{study}/{series}")
}

/// The Study and Series Instance UIDs of a [`scan_id`]; `None` for a slide.
pub fn scan_parts(id: &str) -> Option<(&str, &str)> {
    id.strip_prefix("study:")?.split_once('/')
}

/// The pair key of a step record.
pub fn record_key(run: &str, step: &str) -> String {
    format!("step:{run}:{step}")
}

/// The step record on a slide, if any.
pub fn record(slide: &Slide, run: &str, step: &str) -> Option<StepRecord> {
    let key = record_key(run, step);
    slide
        .metadata
        .iter()
        .find(|kv| kv.source == SOURCE && kv.key == key)
        .and_then(|kv| serde_json::from_str(&kv.value).ok())
}

/// A `when` rule: `<value> <op> <value>`, where a value is a quoted string,
/// a number, `true`/`false`, or a reference such as `decide.outcome`,
/// `settings.min_tissue_mm2`, `slide.name` or `pairs['Stain']`.
#[derive(Debug, Clone, PartialEq)]
pub struct Condition {
    left: Operand,
    op: Op,
    right: Operand,
}

#[derive(Debug, Clone, PartialEq)]
enum Operand {
    Ref(String),
    Lit(Value),
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Op {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

impl Condition {
    pub fn parse(text: &str) -> Result<Self, String> {
        let ops = [
            ("==", Op::Eq),
            ("!=", Op::Ne),
            ("<=", Op::Le),
            (">=", Op::Ge),
            ("<", Op::Lt),
            (">", Op::Gt),
        ];
        // Find the operator outside quotes.
        let mut in_q: Option<char> = None;
        let b = text.as_bytes();
        let mut i = 0;
        while i < b.len() {
            let c = b[i] as char;
            match in_q {
                Some(q) if c == q => in_q = None,
                Some(_) => {}
                None if c == '\'' || c == '"' => in_q = Some(c),
                None => {
                    for (s, op) in ops {
                        if text[i..].starts_with(s) {
                            let left = operand(&text[..i])?;
                            let right = operand(&text[i + s.len()..])?;
                            return Ok(Self { left, op, right });
                        }
                    }
                }
            }
            i += 1;
        }
        Err(format!(
            "{text:?} is not a rule such as decide.outcome == 'contains_phi'"
        ))
    }

    /// The rule's value, looking references up with `get`. A reference to
    /// something not there yet compares as missing: only `!=` holds.
    pub fn eval(&self, get: &dyn Fn(&str) -> Option<Value>) -> bool {
        let val = |o: &Operand| match o {
            Operand::Lit(v) => Some(v.clone()),
            Operand::Ref(r) => get(r),
        };
        let (Some(l), Some(r)) = (val(&self.left), val(&self.right)) else {
            return self.op == Op::Ne;
        };
        let num = |v: &Value| match v {
            Value::Number(n) => n.as_f64(),
            Value::String(s) => s.trim().parse().ok(),
            _ => None,
        };
        match self.op {
            Op::Eq => same(&l, &r),
            Op::Ne => !same(&l, &r),
            op => match (num(&l), num(&r)) {
                (Some(a), Some(b)) => match op {
                    Op::Lt => a < b,
                    Op::Le => a <= b,
                    Op::Gt => a > b,
                    _ => a >= b,
                },
                _ => false,
            },
        }
    }

    /// The references it reads.
    pub fn refs(&self) -> Vec<&str> {
        [&self.left, &self.right]
            .into_iter()
            .filter_map(|o| match o {
                Operand::Ref(r) => Some(r.as_str()),
                Operand::Lit(_) => None,
            })
            .collect()
    }

    /// For a rule such as `metrics.blur <= settings.max_blur`: the output
    /// it reads and the bound it is held to, in words.
    fn bound(&self, get: &dyn Fn(&str) -> Option<Value>) -> Option<(&str, &'static str, Value)> {
        let Operand::Ref(left) = &self.left else {
            return None;
        };
        let word = match self.op {
            Op::Ge => "at least",
            Op::Gt => "more than",
            Op::Le => "at most",
            Op::Lt => "less than",
            Op::Eq | Op::Ne => return None,
        };
        let bound = match &self.right {
            Operand::Lit(v) => v.clone(),
            Operand::Ref(r) => get(r)?,
        };
        Some((left, word, bound))
    }
}

fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::String(x), Value::String(y)) => x == y,
        (Value::String(s), Value::Number(n)) | (Value::Number(n), Value::String(s)) => {
            s.trim().parse::<f64>().ok() == n.as_f64()
        }
        (Value::Number(x), Value::Number(y)) => x.as_f64() == y.as_f64(),
        _ => a == b,
    }
}

fn operand(text: &str) -> Result<Operand, String> {
    let t = text.trim();
    if t.is_empty() {
        return Err("a rule compares two values".into());
    }
    let quoted = |q: char| t.len() >= 2 && t.starts_with(q) && t.ends_with(q);
    if quoted('\'') || quoted('"') {
        return Ok(Operand::Lit(Value::String(t[1..t.len() - 1].to_owned())));
    }
    if let Ok(n) = t.parse::<f64>() {
        return Ok(Operand::Lit(serde_json::json!(n)));
    }
    if t == "true" || t == "false" {
        return Ok(Operand::Lit(Value::Bool(t == "true")));
    }
    let ok = t.chars().all(|c| {
        c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '[' | ']' | '\'' | '"' | ' ')
    }) && t.contains(['.', '[']);
    if ok {
        Ok(Operand::Ref(t.to_owned()))
    } else {
        Err(format!(
            "{t:?} is not a value or a reference such as step.output"
        ))
    }
}

/// A run's setting, or the template's default; null when it has neither.
pub fn setting(t: &Template, wf: &Workflow, name: &str) -> Value {
    wf.settings
        .get(name)
        .cloned()
        .or_else(|| t.setting_default(name))
        .unwrap_or_default()
}

/// What a run's rules can look up about a slide: the slide itself, its
/// pairs, the run's settings and earlier steps' outputs.
fn lookup(
    t: &Template,
    wf: &Workflow,
    slide: &Slide,
    outputs: &HashMap<String, Value>,
    r: &str,
) -> Option<Value> {
    if let Some(k) = r
        .strip_prefix("pairs[")
        .and_then(|s| s.strip_suffix(']'))
        .map(|s| s.trim_matches(['\'', '"']))
    {
        return slide
            .metadata
            .iter()
            .find(|kv| kv.key == k)
            .map(|kv| Value::String(kv.value.clone()));
    }
    let (head, rest) = r.split_once('.')?;
    match head {
        "slide" => match rest {
            "name" => Some(Value::String(slide.name.clone())),
            "id" => Some(Value::String(slide.id.clone())),
            "case" => Some(Value::String(work::case_of(slide))),
            _ => None,
        },
        "settings" => match rest {
            "second_check" => Some(serde_json::json!(wf.second_check)),
            "protocol" => Some(Value::String(wf.protocol.clone())),
            _ => Some(setting(t, wf, rest)).filter(|v| !v.is_null()),
        },
        _ => outputs.get(r).cloned(),
    }
}

/// The state of each step of `t` on one slide of run `wf`, in the
/// template's step order, with the outputs the readers found.
pub fn slide_states(t: &Template, wf: &Workflow, slide: &Slide) -> Vec<(String, TaskState)> {
    states_and_outputs(t, wf, slide).0
}

/// [`slide_states`], with the outputs the steps' readers found.
fn states_and_outputs(
    t: &Template,
    wf: &Workflow,
    slide: &Slide,
) -> (Vec<(String, TaskState)>, HashMap<String, Value>) {
    let mut states: HashMap<&str, TaskState> = HashMap::new();
    let mut outputs: HashMap<String, Value> = HashMap::new();
    let mut out = Vec::new();
    // Steps a failed gate sent the slide back to, and whether a person's
    // outcome stopped the slide (a rescan, an exclusion).
    let mut sent_back: HashSet<&str> = HashSet::new();
    let mut stopped = false;
    for s in t.ordered() {
        let back = sent_back.contains(s.id.as_str());
        let blocked = s.needs.iter().any(|n| {
            let st = states.get(n.as_str()).copied();
            let to_me = st == Some(TaskState::Failed)
                && t.step(n)
                    .and_then(|g| g.on_fail.as_deref())
                    .and_then(|f| f.strip_prefix("send_back:"))
                    == Some(s.id.as_str());
            !(to_me || st.is_some_and(|st| st.finished()))
        });
        let mut read = read_step(s, wf, slide, &mut outputs);
        // Rules that have changed since are run again.
        if s.command.as_deref() == Some(QC_MULTIPLEX)
            && read == Some(TaskState::Done)
            && let Ok(now) = multiplex_qc::Settings::of_run(t, wf)
            && outputs
                .get(&format!("{}._multiplex_qc", s.id))
                .is_none_or(|v| v["made_with"] != now.fingerprint().as_str())
        {
            read = Some(TaskState::Stale);
        }
        let st = if stopped {
            match read {
                Some(TaskState::Done) => TaskState::Done,
                _ => TaskState::Skipped,
            }
        } else if blocked {
            // Work already done stays visible even when an earlier step
            // is not finished (a slide signed off before its PHI check
            // ran, a sent-back sheet whose check is reopened).
            match read {
                None | Some(TaskState::Ready | TaskState::NotHere) => TaskState::Waiting,
                Some(other) => other,
            }
        } else if let Some(w) = &s.when
            && let Ok(c) = Condition::parse(w)
            && !c.eval(&|r| lookup(t, wf, slide, &outputs, r))
        {
            if s.kind == StepKind::Gate {
                if let Some(to) = s
                    .on_fail
                    .as_deref()
                    .and_then(|f| f.strip_prefix("send_back:"))
                {
                    sent_back.insert(to);
                }
                TaskState::Failed
            } else {
                TaskState::Skipped
            }
        } else if s.kind == StepKind::Gate {
            TaskState::Done
        } else {
            match read {
                None if back => TaskState::SentBack,
                None => TaskState::Ready,
                Some(r) => r,
            }
        };
        // A person's answer given from other inputs is stale, and so is
        // the work of an automatic step that asks for it.
        let st = if st == TaskState::Done
            && (matches!(s.kind, StepKind::Human | StepKind::Review)
                || (s.kind == StepKind::Auto && s.rerun == Rerun::Changed))
            && let Some(r) = record(slide, &wf.id, &s.id)
            && !r.inputs.is_empty()
            && r.inputs != inputs_digest(t, wf, &outputs, &s.id)
        {
            // An automatic step waits for the ones before it to run again.
            if s.kind == StepKind::Auto && blocked {
                TaskState::Waiting
            } else {
                TaskState::Stale
            }
        } else {
            st
        };
        if st == TaskState::Done
            && let Some(o) = s.sheet.get("outcome")
            && let Some(from) = o["from"].as_str()
            && let Some(v) = outputs.get(&format!("{}.{from}", s.id))
            && o["stop_on"]
                .as_array()
                .is_some_and(|a| a.iter().any(|x| same(x, v)))
        {
            stopped = true;
        }
        states.insert(&s.id, st);
        out.push((s.id.clone(), st));
    }
    // Back in the template's own order.
    let pos: HashMap<&str, usize> = t
        .steps
        .iter()
        .enumerate()
        .map(|(i, s)| (s.id.as_str(), i))
        .collect();
    out.sort_by_key(|(id, _)| pos.get(id.as_str()).copied().unwrap_or(usize::MAX));
    (out, outputs)
}

/// What a step has done on a slide, from what it wrote. `None` when there
/// is nothing yet.
fn read_step(
    s: &Step,
    wf: &Workflow,
    slide: &Slide,
    outputs: &mut HashMap<String, Value>,
) -> Option<TaskState> {
    let phi = |k: &str| {
        slide
            .metadata
            .iter()
            .any(|kv| kv.source == SOURCE_PHI && kv.key == k)
    };
    if s.command.as_deref() == Some("phi.check") {
        if !(phi(KEY_PHI_CHECK) || phi(KEY_PHI_REPORT)) {
            return None;
        }
        // Checked under older rules and not signed off yet: check again
        // before the sheet is answered. A sign-off stands as it was made.
        let signed = review::pair(slide, review_sheet::KEY_OUTCOME).is_some();
        if !signed && crate::phi_rules::outdated(slide).is_some() {
            return Some(TaskState::Stale);
        }
        return Some(TaskState::Done);
    }
    if s.sheet.as_str() == Some("phi-decision") {
        if let Some(o) = review::pair(slide, review_sheet::KEY_OUTCOME) {
            outputs.insert(format!("{}.outcome", s.id), Value::String(o.to_owned()));
        }
        return match work::stage_in(wf, slide) {
            Stage::Check | Stage::Review => {
                let started = review::pair(slide, review_sheet::KEY_ITEMS).is_some();
                started.then_some(TaskState::Running)
            }
            st => Some(TaskState::of_stage(st)),
        };
    }
    if s.command.as_deref() == Some("review.make-copy") {
        if review::pair(slide, review_sheet::KEY_COPY_SLIDE).is_some() {
            return Some(TaskState::Done);
        }
        // A slide streamed from elsewhere is not a file to copy.
        return crate::project::is_streamed(&slide.uri).then_some(TaskState::NotHere);
    }
    if let Some(c @ ("qc.tissue" | "qc.metrics")) = s.command.as_deref() {
        let qc = |k: &str| {
            slide
                .metadata
                .iter()
                .find(|kv| kv.source == QC_SOURCE && kv.key == k)
                .map(|kv| kv.value.clone())
        };
        let want = if c == "qc.tissue" {
            &QC_KEYS[..1]
        } else {
            &QC_KEYS[..]
        };
        let mut any = false;
        for (key, out) in want {
            if let Some(v) = qc(key) {
                any = true;
                let v = v
                    .parse::<f64>()
                    .map(|n| serde_json::json!(n))
                    .unwrap_or(Value::String(v));
                outputs.insert(format!("{}.{out}", s.id), v);
            }
        }
        return any.then_some(TaskState::Done);
    }
    let r = record(slide, &wf.id, &s.id)?;
    for (k, v) in &r.outputs {
        outputs.insert(format!("{}.{k}", s.id), v.clone());
    }
    Some(r.state)
}

/// Where one slide stands in a run other than PHI review, in the stages
/// My work, review mode and a run's totals count by.
#[derive(Debug, Clone, PartialEq)]
pub struct RunStage {
    pub stage: Stage,
    /// A person's answer was given from other measurements.
    pub stale: bool,
    /// The person's outcome, when a step's sheet names one (`accept`).
    pub outcome: Option<String>,
    /// Why the slide came back to its reviewer.
    pub note: Option<String>,
}

/// [`RunStage`] of `slide` in run `wf`, from its steps: a person step sent
/// back is `sent_back`; one waiting on the person (ready, stale, started)
/// is `review`, an unsure one `second_look`, a second check `second_check`.
/// Otherwise the slide is finished (`signed_off`) once every step is
/// finished or a gate stopped it, and waits (`check`) for its automatic
/// steps until then.
pub fn run_stage(t: &Template, wf: &Workflow, slide: &Slide) -> RunStage {
    let (states, outputs) = states_and_outputs(t, wf, slide);
    let person = |id: &str| {
        t.step(id)
            .is_some_and(|s| matches!(s.kind, StepKind::Human | StepKind::Review))
    };
    let has = |want: &[TaskState]| {
        states
            .iter()
            .any(|(id, st)| person(id) && want.contains(st))
    };
    let stale = has(&[TaskState::Stale]);
    let stage = if has(&[TaskState::SentBack]) {
        Stage::SentBack
    } else if has(&[TaskState::Unsure]) {
        Stage::SecondLook
    } else if stale || has(&[TaskState::Ready, TaskState::Running]) {
        Stage::Review
    } else if has(&[TaskState::Checking]) {
        Stage::SecondCheck
    } else if states
        .iter()
        .all(|(_, st)| st.finished() || *st == TaskState::Failed)
        || states.iter().any(|(id, st)| {
            // A gate that stopped the slide without sending it to anyone.
            *st == TaskState::Failed && t.step(id).is_some_and(|s| s.on_fail.is_none())
        })
    {
        Stage::SignedOff
    } else {
        Stage::Check
    };
    let outcome = t
        .steps
        .iter()
        .filter(|s| matches!(s.kind, StepKind::Human | StepKind::Review))
        .filter_map(|s| {
            let from = s.sheet.get("outcome")?["from"].as_str()?;
            match outputs.get(&format!("{}.{from}", s.id))? {
                Value::String(v) => Some(v.clone()),
                v => Some(v.to_string()),
            }
        })
        .next_back();
    let note = states
        .iter()
        .filter(|(id, st)| person(id) && *st == TaskState::SentBack)
        .find_map(|(id, _)| record(slide, &wf.id, id))
        .map(|r| r.note)
        .filter(|n| !n.is_empty());
    RunStage {
        stage,
        stale,
        outcome,
        note,
    }
}

/// A person's step on one slide, as My work lists it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct TaskItem {
    pub project: String,
    pub project_name: String,
    pub workflow: String,
    pub workflow_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub due: Option<String>,
    pub case: String,
    pub slide: String,
    pub slide_name: String,
    pub step: String,
    pub step_name: String,
    pub state: TaskState,
}

/// The person steps of run `wf` waiting on `login`: on the cases assigned
/// to them, and on unassigned cases when they are one of its reviewers.
/// Ready, sent back and stale steps; sent back first.
pub fn my_tasks(
    login: &str,
    t: &Template,
    wf: &Workflow,
    project_name: &str,
    slides: &[Slide],
    assignments: &[Assignment],
) -> Vec<TaskItem> {
    let by_id: HashMap<&str, &Slide> = slides.iter().map(|s| (s.id.as_str(), s)).collect();
    let mut out = Vec::new();
    for c in work::case_rows(wf, slides, assignments, None) {
        let mine = match &c.assignee {
            Some(a) => a == login,
            None => wf.reviewers.iter().any(|r| r == login),
        };
        if !mine {
            continue;
        }
        for r in &c.slides {
            let Some(s) = by_id.get(r.id.as_str()) else {
                continue;
            };
            for (step, st) in slide_states(t, wf, s) {
                let Some(def) = t.step(&step) else { continue };
                if def.kind != StepKind::Human
                    || !matches!(
                        st,
                        TaskState::Ready | TaskState::SentBack | TaskState::Stale
                    )
                {
                    continue;
                }
                out.push(TaskItem {
                    project: wf.project.clone(),
                    project_name: project_name.to_owned(),
                    workflow: wf.id.clone(),
                    workflow_name: wf.name.clone(),
                    due: wf.due.clone(),
                    case: c.case.clone(),
                    slide: s.id.clone(),
                    slide_name: s.name.clone(),
                    step: step.clone(),
                    step_name: def.title().to_owned(),
                    state: st,
                });
            }
        }
    }
    let rank = |s: TaskState| match s {
        TaskState::SentBack => 0,
        TaskState::Stale => 1,
        _ => 2,
    };
    out.sort_by(|a, b| {
        rank(a.state)
            .cmp(&rank(b.state))
            .then_with(|| a.due.cmp(&b.due))
            .then_with(|| a.case.cmp(&b.case))
            .then_with(|| a.slide_name.cmp(&b.slide_name))
    });
    out
}

/// What slide QC measured, in the order a person reads it: the output of
/// `qc.metrics`, what it is called, and what it is a number of. Brightness,
/// contrast and the mean stain colour are left out: they have no scale that
/// a person could judge them by.
const QC_LINES: [(&str, &str, &str); 7] = [
    ("tissue_mm2", "Tissue", " mm²"),
    ("usable_mm2", "Usable tissue", " mm²"),
    ("blur", "Out of focus", "%"),
    ("fold", "Folds", "%"),
    ("pen", "Under pen", "%"),
    ("pen_marks", "Pen marks", ""),
    ("ignored_mm2", "Pieces too small to measure", " mm²"),
];

/// The outputs of [`QC_MULTIPLEX`] that a gate can hold a slide to.
const MULTIPLEX_LINES: [(&str, &str, &str); 2] = [
    ("flagged", "Areas flagged", "%"),
    ("least_usable", "Least usable marker", "%"),
];

/// A QC value with its unit; a share is kept as a fraction and read as a
/// percentage. Words, such as "no pixel size", stay as they are.
fn qc_value(v: &Value, unit: &str) -> String {
    match (v.as_f64(), unit) {
        (None, _) => figure(v),
        (Some(0.0), "%") => "none found".to_owned(),
        (Some(x), "%") if x > 0.0 && x < 0.001 => "under 0.1%".to_owned(),
        (Some(x), "%") => format!("{}%", (x * 1000.0).round() / 10.0),
        (Some(_), unit) => format!("{}{unit}", figure(v)),
    }
}

/// Why gate `s` sent the slide to a person: "Out of focus: 41% of the
/// tissue. This run allows at most 30%."
fn outside(s: &Step, get: &dyn Fn(&str) -> Option<Value>) -> String {
    let said = || {
        let c = Condition::parse(s.when.as_deref()?).ok()?;
        let (left, word, bound) = c.bound(get)?;
        let output = left.split_once('.')?.1;
        let (_, name, unit) = QC_LINES
            .iter()
            .chain(&MULTIPLEX_LINES)
            .find(|(k, ..)| *k == output)?;
        let bound = qc_value(&bound, unit);
        Some(match get(left) {
            Some(v) if v.is_number() => {
                let of = if *unit == "%" { " of the tissue" } else { "" };
                format!(
                    "{name}: {}{of}. This run asks for {word} {bound}.",
                    qc_value(&v, unit)
                )
            }
            Some(v) => format!(
                "{name}: {}, so it can't be held to this run's limit of {word} {bound}.",
                figure(&v)
            ),
            None => return None,
        })
    };
    said().unwrap_or_else(|| format!("Outside this run's limit \u{201c}{}\u{201d}.", s.title()))
}

/// A person's step of a run on one slide, with all that its sheet shows.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PersonStep {
    pub workflow: String,
    pub workflow_name: String,
    pub step: String,
    pub step_name: String,
    pub help: String,
    /// `ready`, `sent_back`, `stale` or `done`.
    pub state: TaskState,
    /// The sheet's questions, as the template lists them.
    #[cfg_attr(feature = "openapi", schema(value_type = Vec<Object>))]
    pub items: Vec<Value>,
    /// The answers so far, by the item's id.
    #[cfg_attr(feature = "openapi", schema(value_type = Object))]
    pub answers: BTreeMap<String, Value>,
    /// Who answered, if anyone has.
    pub by: String,
    /// It was an agent, using that account.
    pub agent: bool,
    /// Why a reviewer sent it back.
    pub note: String,
    /// The limits of the run that this slide is outside of, in words.
    pub outside: Vec<String>,
    /// The run holds its slides to limits, and this one is inside them all.
    #[serde(default)]
    pub within: bool,
    /// What the automatic steps before it found: a step's name with a
    /// colon, then a line for each result ("Tissue: 132 mm²").
    pub facts: Vec<String>,
    /// The automatic step waiting to be run on this slide.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub due: Option<String>,
}

/// The person's steps of run `wf` on `slide` that have an inline sheet and
/// are open (ready, sent back, stale) or done. Done ones are left out while
/// another is open.
pub fn person_steps(t: &Template, wf: &Workflow, slide: &Slide) -> Vec<PersonStep> {
    let (states, outputs) = states_and_outputs(t, wf, slide);
    let get = |r: &str| lookup(t, wf, slide, &outputs, r);
    let state_of = |id: &str| states.iter().find(|(i, _)| i == id).map(|(_, st)| *st);
    let due = states
        .iter()
        .filter(|(_, st)| matches!(st, TaskState::Ready | TaskState::Stale))
        .filter_map(|(i, _)| t.step(i))
        .find(|s| s.kind == StepKind::Auto)
        .map(|s| s.title().to_owned());
    let mut out = Vec::new();
    for (id, state) in &states {
        let Some(s) = t.step(id) else { continue };
        let items = match s.kind {
            StepKind::Human => match s.sheet["items"].as_array() {
                Some(i) => resolve_items(t, wf, i)
                    .into_iter()
                    .map(|i| match i["type"].as_str() {
                        Some("areas") => with_areas(wf, slide, i),
                        _ => i,
                    })
                    .collect(),
                None => continue,
            },
            StepKind::Review => review_items(),
            _ => continue,
        };
        if !matches!(
            state,
            TaskState::Ready | TaskState::SentBack | TaskState::Stale | TaskState::Done
        ) {
            continue;
        }
        let rec = record(slide, &wf.id, id);
        // Whoever judges the areas is not told what was found on them.
        let blind = items.iter().any(|i: &Value| i["type"] == "areas");
        let mut facts: Vec<String> = t
            .steps
            .iter()
            .take_while(|x| x.id != *id && !blind)
            .filter(|x| x.kind == StepKind::Auto)
            .flat_map(|x| found(x, wf, slide, &get))
            .collect();
        if wf.template == MULTIPLEX_QC
            && let Ok(now) = multiplex_qc::Settings::of_run(t, wf)
        {
            facts.push(multiplex_qc::standing(&now, wf.lock.as_ref()).1);
        }
        let back = format!("send_back:{id}");
        let gates: Vec<&Step> = t
            .steps
            .iter()
            .filter(|g| g.kind == StepKind::Gate && g.on_fail.as_deref() == Some(&*back))
            .collect();
        let within = !gates.is_empty()
            && gates
                .iter()
                .all(|g| state_of(&g.id) == Some(TaskState::Done));
        let outside = gates
            .iter()
            .filter(|g| state_of(&g.id) == Some(TaskState::Failed))
            .map(|g| outside(g, &get))
            .collect();
        out.push(PersonStep {
            workflow: wf.id.clone(),
            workflow_name: wf.name.clone(),
            step: id.clone(),
            step_name: s.title().to_owned(),
            help: s.help.clone(),
            state: *state,
            items,
            note: rec
                .as_ref()
                .filter(|r| r.state == TaskState::SentBack)
                .map(|r| r.note.clone())
                .unwrap_or_default(),
            agent: rec.as_ref().is_some_and(|r| r.agent),
            by: rec.as_ref().map(|r| r.by.clone()).unwrap_or_default(),
            answers: rec.map(|r| r.outputs).unwrap_or_default(),
            outside,
            within,
            facts,
            due: due.clone(),
        });
    }
    if out.iter().any(|s| s.state != TaskState::Done) {
        out.retain(|s| s.state != TaskState::Done);
    }
    out
}

/// What automatic step `s` found on the slide, under its name.
fn found(
    s: &Step,
    wf: &Workflow,
    slide: &Slide,
    get: &dyn Fn(&str) -> Option<Value>,
) -> Vec<String> {
    let mut lines: Vec<String> = match s.command.as_deref() {
        // One pass with `qc.metrics`, which has it all.
        Some("qc.tissue") => return Vec::new(),
        Some("qc.metrics") => QC_LINES
            .iter()
            .filter_map(|(k, name, unit)| {
                let v = get(&format!("{}.{k}", s.id))?;
                // Mostly none, and then not worth a line.
                if matches!(*k, "pen_marks" | "ignored_mm2") && v.as_f64() == Some(0.0) {
                    return None;
                }
                let of = if *unit == "%" && v.as_f64().is_some_and(|x| x != 0.0) {
                    " of the tissue"
                } else {
                    ""
                };
                Some(format!("{name}: {}{of}", qc_value(&v, unit)))
            })
            .collect(),
        _ => {
            let Some(r) = record(slide, &wf.id, &s.id) else {
                return Vec::new();
            };
            if let Some(q) = multiplex_qc::Summary::of_outputs(&r.outputs) {
                let mut lines = q.lines();
                lines.insert(0, format!("{}:", s.title()));
                return lines;
            }
            let mut lines = output_lines(&r.outputs);
            if has_pd_l1_scores(&r.outputs) {
                lines.push(PD_L1_NOTE.to_owned());
            }
            lines
        }
    };
    if !lines.is_empty() {
        lines.insert(0, format!("{}:", s.title()));
    }
    lines
}

/// One step as a run's progress shows it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct StepHead {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub on: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    /// Slides per state.
    pub counts: BTreeMap<TaskState, usize>,
}

/// One slide's row in a run's grid.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct GridSlide {
    pub id: String,
    pub name: String,
    /// One per step, in the template's order.
    pub states: Vec<TaskState>,
}

/// One case of a run's grid.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct GridCase {
    pub case: String,
    #[serde(default)]
    pub assignee: Option<String>,
    pub slides: Vec<GridSlide>,
}

/// A run's progress: every case and slide against every step.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct RunGrid {
    /// `id@version` of the template.
    pub template: String,
    pub steps: Vec<StepHead>,
    pub cases: Vec<GridCase>,
}

/// The grid of run `wf` over the project's slides.
pub fn run_grid(
    t: &Template,
    wf: &Workflow,
    slides: &[Slide],
    assignments: &[Assignment],
) -> RunGrid {
    let by_id: HashMap<&str, &Slide> = slides.iter().map(|s| (s.id.as_str(), s)).collect();
    let mut steps: Vec<StepHead> = t
        .steps
        .iter()
        .map(|s| StepHead {
            id: s.id.clone(),
            name: s.title().to_owned(),
            kind: s.kind.id().into(),
            on: s.on.id().into(),
            role: s.role.clone(),
            counts: BTreeMap::new(),
        })
        .collect();
    let cases = work::case_rows(wf, slides, assignments, None)
        .into_iter()
        .map(|c| GridCase {
            slides: c
                .slides
                .iter()
                .filter_map(|r| by_id.get(r.id.as_str()))
                .map(|s| {
                    let states: Vec<TaskState> = slide_states(t, wf, s)
                        .into_iter()
                        .map(|(_, st)| st)
                        .collect();
                    for (h, st) in steps.iter_mut().zip(&states) {
                        *h.counts.entry(*st).or_insert(0) += 1;
                    }
                    GridSlide {
                        id: s.id.clone(),
                        name: s.name.clone(),
                        states,
                    }
                })
                .collect(),
            case: c.case,
            assignee: c.assignee,
        })
        .collect();
    RunGrid {
        template: t.key(),
        steps,
        cases,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::KeyValue;

    fn kv(source: &str, key: &str, value: &str) -> KeyValue {
        KeyValue {
            key: key.into(),
            value: value.into(),
            source: source.into(),
        }
    }

    fn slide(id: &str, pairs: &[(&str, &str, &str)]) -> Slide {
        Slide {
            id: id.into(),
            name: format!("{id}.svs"),
            metadata: pairs.iter().map(|(s, k, v)| kv(s, k, v)).collect(),
            ..Default::default()
        }
    }

    fn run() -> Workflow {
        Workflow {
            id: "w1".into(),
            project: "p".into(),
            name: "PHI".into(),
            reviewers: vec!["ann".into(), "bob".into()],
            ..Workflow::phi("p")
        }
    }

    #[test]
    fn a_steps_results_read_as_a_report_writes_them() {
        let lines = |v: Value| output_lines(&serde_json::from_value(v).unwrap());
        assert_eq!(
            lines(serde_json::json!({
                "cd8_per_mm2": 977.0, "cd8_pd_1_per_mm2": 488.0, "foxp3_per_mm2": 488.0,
                "pd_1_per_mm2": 1200.0, "pd_l1_cps": 25.0, "pd_l1_tps": 25.5, "roi_mm2": 0.197,
                "tumour_cells": 1384, "xyz_2_per_mm2": 3.0,
            })),
            [
                "CD8+ PD-1+ cells: 488 per mm²",
                "CD8+ cells: 977 per mm²",
                "FOXP3+ cells: 488 per mm²",
                "PD-1+ cells: 1,200 per mm²",
                "PD-L1 CPS: 25",
                "PD-L1 TPS: 25.5%",
                "ROI area: 0.197 mm²",
                "Tumour cells: 1,384",
                "XYZ-2+ cells: 3 per mm²",
            ]
        );
        assert_eq!(
            lines(serde_json::json!({
                "_examples": "ab", "cells": 640, "cells_per_mm2": 3906.0, "cytotoxic_t_cells": 64,
                "detector": "nuclei-threshold", "immune cells_mm2": 0.1, "t_cell_cells": 128,
                "tumor_mm2": 0.672, "tumour_mm2": 0.672,
            })),
            [
                "Cells: 640",
                "Cells: 3,906 per mm²",
                "Cytotoxic T cells: 64",
                "Cell detector: Nuclei by threshold",
                "Immune cells area: 0.1 mm²",
                "T cells: 128",
                "Tumour area: 0.672 mm²",
            ]
        );
    }

    #[test]
    fn a_persons_step_says_what_was_measured_and_which_limit_it_is_outside() {
        let t = find("slide-qc", Some(1)).unwrap();
        let mut wf = Workflow::phi("p");
        (wf.id, wf.name) = ("q1".into(), "QC".into());
        (wf.template, wf.template_version) = ("slide-qc".into(), 1);
        let of = |pairs: &[(&str, &str)]| {
            let pairs: Vec<_> = pairs.iter().map(|(k, v)| (QC_SOURCE, *k, *v)).collect();
            person_steps(&t, &wf, &slide("s", &pairs))
        };
        // Nothing to ask before the slide is measured.
        assert!(of(&[]).is_empty());
        let blurred = of(&[
            ("QC tissue mm2", "1234.5"),
            ("QC usable mm2", "700"),
            ("QC blur", "0.412"),
            ("QC fold", "0.0004"),
            ("QC pen", "not measured"),
            ("QC pen marks", "0"),
        ]);
        let [s] = &blurred[..] else {
            panic!("{blurred:?}")
        };
        assert_eq!((s.step.as_str(), s.state), ("review", TaskState::SentBack));
        assert_eq!(
            s.facts,
            [
                "Focus, fold, pen and stain metrics:",
                "Tissue: 1234.5 mm²",
                "Usable tissue: 700 mm²",
                "Out of focus: 41.2% of the tissue",
                "Folds: under 0.1% of the tissue",
                "Under pen: not measured",
            ]
        );
        assert_eq!(
            s.outside,
            ["Out of focus: 41.2% of the tissue. This run asks for at most 30%."]
        );
        let unscaled = of(&[("QC tissue mm2", "no pixel size"), ("QC blur", "0")]);
        assert_eq!(
            unscaled[0].outside,
            ["Tissue: no pixel size, so it can't be held to this run's limit of at least 1 mm²."]
        );
        let good = of(&[("QC tissue mm2", "12"), ("QC blur", "0.1")]);
        assert_eq!(good[0].state, TaskState::Ready);
        assert!(good[0].outside.is_empty());
    }

    #[test]
    fn slide_qc_gates_on_tissue_and_a_person_decides() {
        let t = find("slide-qc", Some(1)).unwrap();
        assert!(t.runnable(), "{:?}", t.check(&command_known));
        assert_eq!(
            t.setting_default("min_tissue_mm2"),
            Some(serde_json::json!(1.0))
        );
        let wf = Workflow {
            id: "q1".into(),
            template: "slide-qc".into(),
            ..Workflow::phi("p")
        };
        let ids = |v: Vec<(String, TaskState)>| v.into_iter().map(|(_, s)| s).collect::<Vec<_>>();
        use TaskState::*;
        // Nothing measured yet.
        let a = slide("a", &[]);
        assert_eq!(
            ids(slide_states(&t, &wf, &a)),
            [Ready, Waiting, Waiting, Waiting, Waiting]
        );
        // Enough tissue: the gate passes and the review is ready.
        fn metrics(mm2: &str) -> Vec<(&str, &str, &str)> {
            vec![
                (QC_SOURCE, "QC tissue mm2", mm2),
                (QC_SOURCE, "QC blur", "0.1"),
            ]
        }
        let b = slide("b", &metrics("12.5"));
        assert_eq!(
            ids(slide_states(&t, &wf, &b)),
            [Done, Done, Done, Done, Ready]
        );
        // Too little tissue: the gate stops it and sends it to the reviewer.
        let c = slide("c", &metrics("0.2"));
        assert_eq!(
            ids(slide_states(&t, &wf, &c)),
            [Done, Done, Failed, Done, SentBack]
        );
        // Enough tissue, but too much of it out of focus.
        let blurred = slide(
            "d",
            &[
                (QC_SOURCE, "QC tissue mm2", "12.5"),
                (QC_SOURCE, "QC blur", "0.4"),
            ],
        );
        assert_eq!(
            ids(slide_states(&t, &wf, &blurred)),
            [Done, Done, Done, Failed, SentBack]
        );
        // The run's own limit wins over the template's default.
        let mut strict = wf.clone();
        strict
            .settings
            .insert("min_tissue_mm2".into(), serde_json::json!(20));
        assert_eq!(ids(slide_states(&t, &strict, &b))[2], Failed);

        // Answers are checked against the sheet.
        assert!(answer(&t, "review", &serde_json::json!({}), "ann", "").is_err());
        let e = answer(
            &t,
            "review",
            &serde_json::json!({"verdict": "maybe"}),
            "ann",
            "",
        )
        .unwrap_err();
        assert!(e.contains("accept"), "{e}");
        assert!(
            answer(
                &t,
                "review",
                &serde_json::json!({"verdict": "accept", "reasons": ["wet"]}),
                "ann",
                ""
            )
            .is_err()
        );
        assert!(answer(&t, "masks", &serde_json::json!({}), "ann", "").is_err());
        let r = answer(
            &t,
            "review",
            &serde_json::json!({"verdict": "rescan", "reasons": ["out of focus"], "note": ""}),
            "ann",
            "2026-12-16",
        )
        .unwrap();
        assert_eq!(r.state, Done);
        assert!(!r.outputs.contains_key("note"));
        let mut pairs = metrics("0.2");
        let rec = serde_json::to_string(&r).unwrap();
        let key = record_key("q1", "review");
        pairs.push((SOURCE, &key, &rec));
        let c = slide("c", &pairs);
        assert_eq!(
            ids(slide_states(&t, &wf, &c)),
            [Done, Done, Failed, Done, Done]
        );
    }

    /// N81, N82: a QC run's cases are counted by its own steps, so its
    /// totals, My work and review mode see finished slides as done and a
    /// slide the gate sent back as sent back.
    #[test]
    fn slide_qc_cases_are_staged_by_their_steps() {
        let t = find("slide-qc", Some(1)).unwrap();
        let wf = Workflow {
            id: "q1".into(),
            name: "Slide QC".into(),
            template: "slide-qc".into(),
            reviewers: vec!["ann".into()],
            ..Workflow::phi("p")
        };
        let metrics = |mm2: &'static str| {
            vec![
                (QC_SOURCE, "QC tissue mm2", mm2),
                (QC_SOURCE, "QC blur", "0.1"),
            ]
        };
        let answered = |id: &str, mm2: &'static str, verdict: &str| {
            let r = answer(
                &t,
                "review",
                &serde_json::json!({"verdict": verdict}),
                "ann",
                "2026-12-19",
            )
            .unwrap();
            let mut s = slide(id, &metrics(mm2));
            let mut r = r;
            r.inputs = inputs_of(&t, &wf, &s, "review");
            s.metadata.push(kv(
                SOURCE,
                &record_key("q1", "review"),
                &serde_json::to_string(&r).unwrap(),
            ));
            s
        };
        let slides = vec![
            slide("a", &[]),                 // not measured yet
            slide("b", &metrics("12.5")),    // ready for its check
            slide("c", &metrics("0.2")),     // sent back by the gate
            answered("d", "12.5", "accept"), // done
            answered("e", "0.2", "exclude"), // sent back, then done
        ];
        let stage = |id: &str| {
            let s = slides.iter().find(|s| s.id == id).unwrap();
            run_stage(&t, &wf, s)
        };
        assert_eq!(stage("a").stage, Stage::Check);
        assert_eq!(stage("b").stage, Stage::Review);
        assert_eq!(stage("c").stage, Stage::SentBack);
        assert_eq!(stage("d").stage, Stage::SignedOff);
        assert_eq!(stage("d").outcome.as_deref(), Some("accept"));
        assert_eq!(stage("e").stage, Stage::SignedOff);
        assert_eq!(stage("e").outcome.as_deref(), Some("exclude"));

        // The run's totals: 2 of 5 done, not PHI stages.
        let rows = work::case_rows(&wf, &slides, &[], None);
        let sum = work::summary(&rows);
        assert_eq!(sum.done, 2, "{sum:?}");
        assert_eq!(sum.counts.get(&Stage::SentBack), Some(&1));
        assert_eq!(sum.counts.get(&Stage::Review), Some(&1));
        assert_eq!(sum.counts.get(&Stage::Check), Some(&1));

        // My work: unassigned cases go to the run's people, as its steps
        // do; the sent-back one comes first.
        let items = work::my_items("ann", &wf, "P", rows.clone());
        assert_eq!(items.len(), 5);
        assert!(items.iter().all(|i| i.template == "slide-qc"));
        let w = work::my_work("ann", items);
        assert_eq!(w.items[0].case.case, "c.svs");
        assert_eq!(w.counts.sent_back, 1);
        assert_eq!(w.counts.to_review, 1);
        assert_eq!(w.counts.done, 2);
        assert!(work::my_items("bob", &wf, "P", rows).is_empty());
        // Assigned to someone else: not ann's.
        let a = vec![Assignment {
            case: "b.svs".into(),
            assignee: "bob".into(),
            assigned_by: String::new(),
            assigned_at: String::new(),
        }];
        let rows = work::case_rows(&wf, &slides, &a, None);
        let mine = work::my_items("ann", &wf, "P", rows);
        assert!(!mine.iter().any(|i| i.case.case == "b.svs"));
    }

    #[test]
    fn only_released_templates_are_offered_by_default() {
        assert!(offered_id("phi-review", false));
        assert!(offered_id("phi-review@1", false));
        assert!(!offered_id("new-one", false));
        assert!(offered_id("new-one", true));
        for id in RELEASED {
            assert!(find(id, None).is_some_and(|t| t.runnable()), "{id}");
        }
        // A server offers what it can run.
        assert!(offered_on_server("phi-review", false));
        assert!(offered_on_server("slide-qc@1", false));
        for id in LIBRARY_ONLY {
            assert!(offered_id(id, false), "{id}");
            assert!(!offered_on_server(id, false), "{id}");
            assert!(offered_on_server(id, true), "{id}");
        }
    }

    #[test]
    fn agents_answer_only_steps_opened_to_them() {
        let wf = |t: &str| Workflow {
            id: "a1".into(),
            template: t.into(),
            ..Workflow::phi("p")
        };
        // The cyclic channel check is open to agents; the record says so.
        let t = find("cyclic-multiplex", Some(1)).unwrap();
        let s = slide("s", &[]);
        let w = wf("cyclic-multiplex");
        let ans = serde_json::json!({"aligned": "yes"});
        let r = answer_on(&t, &w, &s, "channels", &ans, "bot", "t", true).unwrap();
        assert!(r.agent);
        assert!(
            serde_json::to_string(&r)
                .unwrap()
                .contains("\"agent\":true")
        );
        let r = answer_on(&t, &w, &s, "channels", &ans, "ann", "t", false).unwrap();
        assert!(!r.agent);
        assert!(!serde_json::to_string(&r).unwrap().contains("agent"));
        // Sign-offs and reviews are a person's.
        assert!(t.step("verify").unwrap().agent_may_answer().is_err());
        let qc = find("slide-qc", Some(1)).unwrap();
        let e = qc.step("review").unwrap().agent_may_answer().unwrap_err();
        assert!(e.contains("sign-off"), "{e}");
        let mif = find("mif-immunoprofile", Some(1)).unwrap();
        for step in ["he", "approve-rois", "sign-out"] {
            assert!(
                mif.step(step).unwrap().agent_may_answer().is_err(),
                "{step}"
            );
        }
        for step in ["rois", "train"] {
            assert!(mif.step(step).unwrap().agent_may_answer().is_ok(), "{step}");
        }
        assert!(
            find("phi-review", Some(1))
                .unwrap()
                .step("decide")
                .unwrap()
                .agent_may_answer()
                .is_err()
        );
        // A review marked open to agents does not load.
        let mut bad = mif.clone();
        bad.steps
            .iter_mut()
            .find(|s| s.id == "approve-rois")
            .unwrap()
            .sign_off = SignOff::Any;
        assert!(
            bad.check(&command_known)
                .iter()
                .any(|p| p.message.contains("always a person's")),
        );
    }

    #[test]
    fn he_tumour_gates_on_tumour_area_and_accepts_the_region() {
        let t = find("he-tumour", Some(1)).unwrap();
        assert!(t.runnable(), "{:?}", t.check(&command_known));
        let wf = Workflow {
            id: "h1".into(),
            template: "he-tumour".into(),
            ..Workflow::phi("p")
        };
        use TaskState::*;
        let ids = |v: Vec<(String, TaskState)>| v.into_iter().map(|(_, s)| s).collect::<Vec<_>>();
        fn auto(run: &str, step: &str, outputs: serde_json::Value) -> (String, String) {
            let r = StepRecord {
                state: TaskState::Done,
                by: "patina".into(),
                at: String::new(),
                template: "he-tumour@1".into(),
                outputs: serde_json::from_value(outputs).unwrap(),
                note: String::new(),
                inputs: String::new(),
                agent: false,
            };
            (record_key(run, step), serde_json::to_string(&r).unwrap())
        }
        let qc = (QC_SOURCE, "QC tissue mm2", "4");
        let (k, v) = auto("h1", "classify", serde_json::json!({"tumour_mm2": 2.0}));
        let a = slide("a", &[qc, (SOURCE, &k, &v)]);
        assert_eq!(
            ids(slide_states(&t, &wf, &a)),
            [Done, Done, Done, Ready, Waiting, Waiting]
        );
        // Too little tumour: the region check gets it, flagged.
        let (k2, v2) = auto("h1", "classify", serde_json::json!({"tumour_mm2": 0.1}));
        let b = slide("b", &[qc, (SOURCE, &k2, &v2)]);
        assert_eq!(ids(slide_states(&t, &wf, &b))[2..4], [Failed, SentBack]);
        // The region is accepted or edited, nothing else.
        let bad = answer(
            &t,
            "region",
            &serde_json::json!({"tumour": "fine", "adequate": "yes"}),
            "ann",
            "",
        )
        .unwrap_err();
        assert!(bad.contains("edited"), "{bad}");
        let r = answer(
            &t,
            "region",
            &serde_json::json!({"tumour": "edited", "adequate": "yes"}),
            "ann",
            "",
        )
        .unwrap();
        let (k3, v3) = (
            record_key("h1", "region"),
            serde_json::to_string(&r).unwrap(),
        );
        let a = slide("a", &[qc, (SOURCE, &k, &v), (SOURCE, &k3, &v3)]);
        assert_eq!(ids(slide_states(&t, &wf, &a))[3..], [Done, Ready, Waiting]);
    }

    #[test]
    fn tissue_teach_trains_again_when_examples_change() {
        use TaskState::*;
        let t = find("tissue-teach", Some(1)).unwrap();
        assert!(t.runnable(), "{:?}", t.check(&command_known));
        let wf = Workflow {
            id: "t1".into(),
            template: "tissue-teach".into(),
            ..Workflow::phi("p")
        };
        let states = |s: &Slide| -> Vec<TaskState> {
            slide_states(&t, &wf, s)
                .into_iter()
                .map(|(_, x)| x)
                .collect()
        };
        // Keeps a step's record on the slide, given from what is there.
        let put = |s: &mut Slide, step: &str, state: TaskState, out: serde_json::Value| {
            let r = StepRecord {
                state,
                by: "ann".into(),
                at: String::new(),
                template: t.key(),
                outputs: serde_json::from_value(out).unwrap(),
                note: String::new(),
                inputs: inputs_of(&t, &wf, s, step),
                agent: false,
            };
            let v = serde_json::to_string(&r).unwrap();
            let k = record_key("t1", step);
            let kept: Vec<(String, String, String)> = s
                .metadata
                .iter()
                .filter(|kv| kv.key != k)
                .map(|kv| (kv.source.clone(), kv.key.clone(), kv.value.clone()))
                .chain([(SOURCE.to_owned(), k.clone(), v)])
                .collect();
            let refs: Vec<(&str, &str, &str)> = kept
                .iter()
                .map(|(a, b, c)| (a.as_str(), b.as_str(), c.as_str()))
                .collect();
            *s = slide("a", &refs);
        };
        let areas = |d: &str| serde_json::json!({"areas": {"digest": d}, "use": "yes"});
        let mut s = slide("a", &[]);
        assert_eq!(states(&s), [Ready, Waiting, Waiting, Waiting]);
        put(&mut s, "examples", Done, areas("1"));
        assert_eq!(states(&s), [Done, Ready, Waiting, Waiting]);
        put(
            &mut s,
            "learn",
            Done,
            serde_json::json!({"trained_at": "1"}),
        );
        put(&mut s, "map", Done, serde_json::json!({"tumor_mm2": 1.0}));
        assert_eq!(states(&s), [Done, Done, Done, Ready]);
        // Sent back: the examples are open again and the map waits.
        put(&mut s, "examples", SentBack, areas("1"));
        assert_eq!(states(&s), [SentBack, Done, Done, Waiting]);
        // Corrected: train again before anyone checks the old map, then
        // map again.
        put(&mut s, "examples", Done, areas("2"));
        assert_eq!(states(&s), [Done, Stale, Waiting, Waiting]);
        put(
            &mut s,
            "learn",
            Done,
            serde_json::json!({"trained_at": "2"}),
        );
        assert_eq!(states(&s)[1..], [Done, Stale, Waiting]);
        put(&mut s, "map", Done, serde_json::json!({"tumor_mm2": 1.2}));
        put(
            &mut s,
            "check",
            Done,
            serde_json::json!({"verdict": "approve"}),
        );
        assert_eq!(states(&s), [Done; 4]);
        // A held-out slide has nothing to do.
        let held = slide("h", &[("study", "Classifier use", "held out")]);
        assert_eq!(states(&held), [Skipped; 4]);
        // Left out, a slide is finished.
        let mut out = slide("a", &[]);
        let leave = serde_json::json!({"areas": {}, "use": "leave this slide out"});
        put(&mut out, "examples", Done, leave);
        assert_eq!(states(&out), [Done, Skipped, Skipped, Skipped]);
    }

    #[test]
    fn example_areas_are_counted_with_a_digest_of_their_shapes() {
        let f = |id: &str, class: &str, x: f64, extra: serde_json::Value| {
            let mut p =
                serde_json::json!({"objectType": "annotation", "classification": {"name": class}});
            for (k, v) in extra.as_object().unwrap() {
                p[k] = v.clone();
            }
            serde_json::json!({"type": "Feature", "id": id, "properties": p, "geometry": {
                "type": "Polygon", "coordinates": [[[x, 0.0], [x + 9.0, 0.0], [x + 9.0, 9.0], [x, 0.0]]]}})
        };
        let none = serde_json::json!({});
        let draft = serde_json::json!({"draft": {"by": "agent"}});
        let of = |list: Vec<serde_json::Value>| {
            examples_of(
                &serde_json::json!({ "features": list }),
                &class_list(&serde_json::json!("Tumor, Stroma")),
            )
        };
        let a = of(vec![
            f("1", "Tumor", 0.0, draft),
            f("2", "Stroma", 20.0, none.clone()),
            f("3", "Other", 40.0, none.clone()),
            f(
                "4",
                "Tumor",
                0.0,
                serde_json::json!({"pixelClassifier": "x"}),
            ),
        ]);
        assert_eq!(a["areas"], serde_json::json!({"Tumor": 1, "Stroma": 1}));
        // Approving a draft does not change what is taught; moving it does.
        let approved = of(vec![
            f("2", "Stroma", 20.0, none.clone()),
            f("1", "Tumor", 0.0, none.clone()),
        ]);
        assert_eq!(a, approved);
        let moved = of(vec![
            f("1", "Tumor", 1.0, none.clone()),
            f("2", "Stroma", 20.0, none),
        ]);
        assert_ne!(a["digest"], moved["digest"]);
    }

    #[test]
    fn answers_go_stale_and_my_tasks_list_open_steps() {
        let t = find("slide-qc", Some(1)).unwrap();
        let wf = Workflow {
            id: "q1".into(),
            template: "slide-qc".into(),
            reviewers: vec!["ann".into()],
            ..Workflow::phi("p")
        };
        let qc = |mm2: &str| -> Vec<(String, String, String)> {
            vec![
                (QC_SOURCE.into(), "QC tissue mm2".into(), mm2.into()),
                (QC_SOURCE.into(), "QC blur".into(), "0.1".into()),
            ]
        };
        let mk = |pairs: &[(String, String, String)]| {
            let p: Vec<(&str, &str, &str)> = pairs
                .iter()
                .map(|(a, b, c)| (a.as_str(), b.as_str(), c.as_str()))
                .collect();
            let mut s = slide("a", &p);
            s.metadata.push(KeyValue {
                key: crate::setup::CASE_KEY.into(),
                value: "C1".into(),
                source: "user".into(),
            });
            s
        };
        let before = mk(&qc("5"));
        let mut rec = answer(
            &t,
            "review",
            &serde_json::json!({"verdict": "accept"}),
            "ann",
            "",
        )
        .unwrap();
        rec.inputs = inputs_of(&t, &wf, &before, "review");
        assert!(!rec.inputs.is_empty());
        let key = record_key("q1", "review");
        let answered = |mm2: &str| {
            let mut p = qc(mm2);
            p.push((
                SOURCE.into(),
                key.clone(),
                serde_json::to_string(&rec).unwrap(),
            ));
            mk(&p)
        };
        // Same measurements: done. Measured again with other numbers:
        // the answer is stale.
        assert_eq!(slide_states(&t, &wf, &answered("5"))[4].1, TaskState::Done);
        assert_eq!(slide_states(&t, &wf, &answered("7"))[4].1, TaskState::Stale);
        // A change to the run's limits makes it stale too.
        let mut strict = wf.clone();
        strict
            .settings
            .insert("min_tissue_mm2".into(), serde_json::json!(2));
        assert_eq!(
            slide_states(&t, &strict, &answered("5"))[4].1,
            TaskState::Stale
        );

        // My work: ann is a reviewer of the unassigned case.
        let open = my_tasks("ann", &t, &wf, "P", std::slice::from_ref(&before), &[]);
        assert_eq!(open.len(), 1);
        assert_eq!(
            (open[0].step.as_str(), open[0].state),
            ("review", TaskState::Ready)
        );
        assert!(my_tasks("bob", &t, &wf, "P", &[before], &[]).is_empty());
        let stale = my_tasks("ann", &t, &wf, "P", &[answered("7")], &[]);
        assert_eq!(stale[0].state, TaskState::Stale);
        assert!(my_tasks("ann", &t, &wf, "P", &[answered("5")], &[]).is_empty());
    }

    #[test]
    fn builtins_parse_and_the_runnable_ones_run() {
        let all = builtin();
        assert_eq!(all.len(), 10);
        for t in &all {
            let errors: Vec<_> = t
                .check(&command_known)
                .into_iter()
                .filter(|p| p.level == "error")
                .collect();
            assert!(errors.is_empty(), "{}: {errors:?}", t.id);
            assert!(builtin_source(&t.id).is_some());
        }
        let phi = find(PHI_REVIEW, Some(1)).unwrap();
        assert!(phi.runnable());
        let runnable: Vec<&str> = all
            .iter()
            .filter(|t| t.runnable())
            .map(|t| t.id.as_str())
            .collect();
        // Every built-in template runs.
        assert_eq!(runnable.len(), all.len(), "{runnable:?}");
        assert_eq!(phi.steps.len(), 3);
        // A step naming a command Patina does not have makes a draft.
        let draft = Template::parse(
            "id = \"d\"\nversion = 1\nname = \"D\"\nroles = [\"a\"]\n[[step]]\nid = \"u\"\nkind = \"auto\"\ncommand = \"image.unmix\"\n",
        )
        .unwrap();
        assert!(!draft.runnable());
        assert_eq!(draft.missing(), ["image.unmix"]);
        let mif = find("mif-immunoprofile", None).unwrap();
        // Every step of the published workflow says where it comes from.
        assert!(mif.steps.iter().all(|s| !s.basis.is_empty()));
        assert!(mif.steps.iter().filter(|s| s.basis == "sourced").count() >= 7);
    }

    #[test]
    fn check_finds_what_is_wrong() {
        let t = Template::parse(
            r#"
id = "Bad id"
version = 1
name = "x"
roles = ["a"]
[[step]]
id = "one"
kind = "auto"
needs = ["two", "nope"]
[[step]]
id = "two"
kind = "human"
needs = ["one"]
role = "b"
sheet = { items = [{ id = "q", type = "dance" }] }
[[step]]
id = "g"
kind = "gate"
when = "nothing here"
"#,
        )
        .unwrap();
        let msgs: Vec<String> = t
            .check(&command_known)
            .into_iter()
            .map(|p| p.message)
            .collect();
        let has = |s: &str| msgs.iter().any(|m| m.contains(s));
        assert!(has("lower-case"), "{msgs:?}");
        assert!(has("needs nope"));
        assert!(has("needs a command"));
        assert!(has("role b"));
        assert!(has("type \"dance\""));
        assert!(has("when:"));
        assert!(has("loop"));
        // Unknown keys are refused with the line.
        let e = Template::parse("id = \"x\"\nversion = 1\nname = \"x\"\ncolour = 3\n").unwrap_err();
        assert!(e.contains("colour") && e.contains('4'), "{e}");
    }

    #[test]
    fn conditions_compare_strings_numbers_and_refs() {
        let c = Condition::parse("decide.outcome == 'contains_phi'").unwrap();
        let get = |r: &str| (r == "decide.outcome").then(|| Value::String("contains_phi".into()));
        assert!(c.eval(&get));
        assert!(!c.eval(&|_| None));
        let c = Condition::parse("qc.tissue_mm2 >= settings.min").unwrap();
        assert_eq!(c.refs(), ["qc.tissue_mm2", "settings.min"]);
        let get = |r: &str| match r {
            "qc.tissue_mm2" => Some(serde_json::json!("2.5")),
            "settings.min" => Some(serde_json::json!(1.0)),
            _ => None,
        };
        assert!(c.eval(&get));
        assert!(Condition::parse("a.b != 'x == y'").unwrap().eval(&|_| None));
        assert!(Condition::parse("nothing").is_err());
        assert!(Condition::parse("a.b == ").is_err());
    }

    #[test]
    fn phi_review_states_follow_the_stages() {
        let t = find(PHI_REVIEW, None).unwrap();
        let wf = run();
        let checked = (SOURCE_PHI, KEY_PHI_CHECK, "flagged");
        let states = |s: &Slide| -> Vec<TaskState> {
            slide_states(&t, &wf, s)
                .into_iter()
                .map(|(_, x)| x)
                .collect()
        };
        use TaskState::*;
        assert_eq!(states(&slide("a", &[])), [Ready, Waiting, Waiting]);
        assert_eq!(states(&slide("a", &[checked])), [Done, Ready, Waiting]);
        let unsure = slide(
            "a",
            &[checked, (review::SOURCE, review::KEY_DECISION, "unsure")],
        );
        assert_eq!(states(&unsure), [Done, Unsure, Waiting]);
        let clean = slide(
            "a",
            &[
                checked,
                (review::SOURCE, review_sheet::KEY_OUTCOME, "deidentified"),
            ],
        );
        assert_eq!(states(&clean), [Done, Done, Skipped]);
        let phi = slide(
            "a",
            &[
                checked,
                (review::SOURCE, review_sheet::KEY_OUTCOME, "contains_phi"),
            ],
        );
        assert_eq!(states(&phi), [Done, Done, Ready]);
        let copied = slide(
            "a",
            &[
                checked,
                (review::SOURCE, review_sheet::KEY_OUTCOME, "contains_phi"),
                (review::SOURCE, review_sheet::KEY_COPY_SLIDE, "deid-x"),
            ],
        );
        assert_eq!(states(&copied), [Done, Done, Done]);
        // A streamed slide is not a file to copy: its copy step is Not
        // here, which counts as finished, so the run can complete.
        let mut streamed = phi.clone();
        streamed.uri = "https://api.gdc.cancer.gov/data/abc".into();
        assert_eq!(states(&streamed), [Done, Done, NotHere]);
        assert!(NotHere.finished());
        let mut streamed_open = slide("a", &[checked]);
        streamed_open.uri = streamed.uri.clone();
        assert_eq!(states(&streamed_open), [Done, Ready, Waiting]);
        let sent = slide(
            "a",
            &[
                checked,
                (review::SOURCE, review_sheet::KEY_SECOND, "sent_back"),
            ],
        );
        assert_eq!(states(&sent), [Done, SentBack, Waiting]);

        // Every PHI stage maps onto the decision step's state.
        for (s, want) in [
            (slide("a", &[checked]), Stage::Review),
            (unsure, Stage::SecondLook),
            (sent, Stage::SentBack),
            (clean, Stage::SignedOff),
        ] {
            assert_eq!(work::stage_in(&wf, &s), want);
            assert_eq!(states(&s)[1], TaskState::of_stage(want));
        }
        // A sampled sign-off waits for its second check, and the copy step
        // can still go ahead.
        let mut sampled = run();
        sampled.second_check = 1;
        assert_eq!(
            slide_states(&t, &sampled, &phi)
                .into_iter()
                .map(|(_, x)| x)
                .collect::<Vec<_>>(),
            [Done, Checking, Ready]
        );
    }

    #[test]
    fn a_check_under_older_rules_is_stale_until_signed_off() {
        crate::phi_rules::set_current("2026-12-15.1", "2026-12-15: x");
        let t = find(PHI_REVIEW, None).unwrap();
        let wf = run();
        let old = [
            (SOURCE_PHI, KEY_PHI_CHECK, "flagged"),
            (SOURCE_PHI, crate::phi_rules::KEY_RULES, "2026-12-13.2"),
            (
                review::SOURCE,
                review_sheet::KEY_ITEMS,
                "{\"image:label\":\"keep\"}",
            ),
        ];
        let states = |s: &Slide| -> Vec<TaskState> {
            slide_states(&t, &wf, s)
                .into_iter()
                .map(|(_, x)| x)
                .collect()
        };
        use TaskState::*;
        // Started under the old rules: the check runs again first, and
        // the sheet waits (still showing it was started).
        assert_eq!(states(&slide("a", &old)), [Stale, Running, Waiting]);
        assert_eq!(work::stage_in(&wf, &slide("a", &old)), Stage::Check);
        let due = due_runs(
            &t,
            &wf,
            &[slide("a", &old)],
            &[],
            Some("check"),
            &[],
            &["phi.check"],
        )
        .unwrap();
        assert_eq!(due["phi.check"].len(), 1);
        // A sign-off made under the old rules stands.
        let mut signed = old.to_vec();
        signed.push((review::SOURCE, review_sheet::KEY_OUTCOME, "deidentified"));
        assert_eq!(states(&slide("a", &signed)), [Done, Done, Skipped]);
        // Checked again under today's rules: on to the sheet.
        let mut fresh = old.to_vec();
        fresh[1].2 = "2026-12-15.1";
        assert_eq!(states(&slide("a", &fresh))[0], Done);
        assert_eq!(work::stage_in(&wf, &slide("a", &fresh)), Stage::Review);
    }

    #[test]
    fn grid_counts_states_per_step_and_reads_step_records() {
        let t = find(PHI_REVIEW, None).unwrap();
        let wf = run();
        let checked = (SOURCE_PHI, KEY_PHI_CHECK, "flagged");
        let mut s1 = slide("s1", &[checked]);
        s1.metadata.push(kv("user", crate::setup::CASE_KEY, "C"));
        let mut s2 = slide("s2", &[]);
        s2.metadata.push(kv("user", crate::setup::CASE_KEY, "C"));
        let g = run_grid(&t, &wf, &[s1, s2], &[]);
        assert_eq!(g.template, "phi-review@1");
        assert_eq!(g.cases.len(), 1);
        assert_eq!(g.cases[0].slides.len(), 2);
        assert_eq!(g.steps[0].counts.get(&TaskState::Done), Some(&1));
        assert_eq!(g.steps[0].counts.get(&TaskState::Ready), Some(&1));
        let v = serde_json::to_value(&g).unwrap();
        assert_eq!(v["cases"][0]["slides"][0]["states"][1], "ready");

        // A step with no reader of its own reads its step record.
        let mut t2 = t.clone();
        t2.steps.push(Step {
            id: "extra".into(),
            name: "Extra".into(),
            kind: StepKind::Auto,
            command: Some("analysis.detect".into()),
            needs: vec!["check".into()],
            ..t.steps[0].clone()
        });
        let rec = StepRecord {
            state: TaskState::Failed,
            by: "server".into(),
            at: String::new(),
            template: t2.key(),
            outputs: BTreeMap::new(),
            note: "no tissue".into(),
            inputs: String::new(),
            agent: false,
        };
        let s = slide(
            "s",
            &[
                checked,
                (
                    SOURCE,
                    &record_key("w1", "extra"),
                    &serde_json::to_string(&rec).unwrap(),
                ),
            ],
        );
        let st = slide_states(&t2, &wf, &s);
        assert_eq!(st.last().unwrap(), &("extra".to_owned(), TaskState::Failed));
    }
}
