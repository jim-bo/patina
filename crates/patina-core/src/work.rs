//! Review workflows and the work they hand out: who reviews which case,
//! how far each case has got, and each person's *My work* list.
//!
//! A [`Workflow`] belongs to a project. It names its reviewers and the
//! cases it covers (every case in the project when none are listed). A case
//! is the set of slides with the same `Case` key-value pair (a slide
//! without one is a case of its own), and it is the unit people are
//! handed: a case's slides share a label style and a patient, and are
//! released together.
//!
//! Assignments are kept apart from the workflow ([`Assignment`]), one per
//! case. Progress is not stored at all: each slide's [`Stage`] is read from
//! the pairs the PHI check and the decision sheet already write, so a
//! slide signed off in the desktop viewer, on the server or over MCP counts
//! the same everywhere.
//!
//! A desktop library has no server tables; it gets one implicit workflow
//! per project with the person at the desk as the only reviewer
//! ([`local_items`]). The server keeps workflows and assignments in its
//! database. Both build their lists with [`case_rows`] and [`my_items`],
//! so the desktop start screen and the server's `my-work` route agree.
//! See `docs/workflows.md`.

use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};

use crate::project::{
    KEY_PHI_CHECK, KEY_PHI_REPORT, KEY_PHI_WAITING, SOURCE_PHI, Slide, is_streamed,
};
use crate::review::{self, Decision};
use crate::review_sheet;
use crate::review_triage::{self, Tier};
use crate::setup::CASE_KEY;

/// A review workflow on a project.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Workflow {
    pub id: String,
    pub project: String,
    pub name: String,
    /// What the project owner wants reviewers to know, shown above the
    /// decision sheet ("our IRB treats scanner serials as identifiers").
    #[serde(default)]
    pub protocol: String,
    /// A due date, `YYYY-MM-DD`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub due: Option<String>,
    /// Logins of the people who review.
    #[serde(default)]
    pub reviewers: Vec<String>,
    /// The cases covered; `None` covers every case in the project, new ones
    /// included.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cases: Option<Vec<String>>,
    /// Second check of signed-off slides by someone else: 0 off, 1 every
    /// slide, `n` about one slide in `n` (the same slides every time).
    #[serde(default)]
    pub second_check: u32,
    /// Who does second checks; empty means the other reviewers.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub second_checkers: Vec<String>,
    #[serde(default)]
    pub created_by: String,
    #[serde(default)]
    pub created_at: String,
    /// The template this run follows ([`crate::workflow`]); runs saved
    /// before templates existed are PHI reviews.
    #[serde(default = "phi_template")]
    pub template: String,
    #[serde(default = "one")]
    pub template_version: u32,
    /// Values for the template's settings, beyond the ones that have
    /// their own field (`second_check`, `protocol`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub settings: BTreeMap<String, serde_json::Value>,
    /// The step records of a run over scans, by scan and step: a scan has
    /// no record of its own in the project to keep them with, as a slide has.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub records: BTreeMap<String, BTreeMap<String, crate::workflow::StepRecord>>,
    /// The version a lab checked and signed: on the check itself, and on the
    /// runs set up from it ([`crate::multiplex_qc`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lock: Option<crate::multiplex_qc::Lock>,
}

fn phi_template() -> String {
    crate::workflow::PHI_REVIEW.to_owned()
}

fn one() -> u32 {
    1
}

impl Workflow {
    /// An unnamed PHI review run on `project` with nobody on it yet.
    pub fn phi(project: &str) -> Self {
        Workflow {
            id: String::new(),
            project: project.to_owned(),
            name: "PHI review".into(),
            protocol: String::new(),
            due: None,
            reviewers: Vec::new(),
            cases: None,
            second_check: 0,
            second_checkers: Vec::new(),
            created_by: String::new(),
            created_at: String::new(),
            template: phi_template(),
            template_version: 1,
            settings: BTreeMap::new(),
            records: BTreeMap::new(),
            lock: None,
        }
    }

    /// Tidy the definition and say what is wrong with it.
    pub fn normalise(&mut self) -> Result<(), String> {
        self.name = self.name.trim().to_owned();
        if self.name.is_empty() {
            return Err("a workflow needs a name".into());
        }
        self.template = self.template.trim().to_owned();
        if self.template.is_empty() {
            self.template = phi_template();
        }
        match crate::workflow::find(&self.template, Some(self.template_version)) {
            None => {
                return Err(format!(
                    "no template {}@{}",
                    self.template, self.template_version
                ));
            }
            Some(t) if !t.runnable() => {
                return Err(format!(
                    "template {} can't be run yet: it needs {}",
                    t.key(),
                    t.missing().join(", ")
                ));
            }
            // A setting that can't be read is said now, not on every slide.
            Some(t) => {
                if t.steps
                    .iter()
                    .any(|s| s.command.as_deref() == Some(crate::workflow::QC_MULTIPLEX))
                {
                    crate::multiplex_qc::Settings::of_run(&t, self)?;
                }
            }
        }
        for r in &mut self.reviewers {
            *r = r.trim().to_owned();
        }
        self.reviewers.retain(|r| !r.is_empty());
        let mut seen = std::collections::HashSet::new();
        self.reviewers.retain(|r| seen.insert(r.clone()));
        for r in &mut self.second_checkers {
            *r = r.trim().to_owned();
        }
        self.second_checkers.retain(|r| !r.is_empty());
        let mut seen2 = std::collections::HashSet::new();
        self.second_checkers.retain(|r| seen2.insert(r.clone()));
        if let Some(cases) = &mut self.cases {
            for c in cases.iter_mut() {
                *c = c.trim().to_owned();
            }
            cases.retain(|c| !c.is_empty());
            let mut seen = std::collections::HashSet::new();
            cases.retain(|c| seen.insert(c.clone()));
        }
        if let Some(d) = &self.due
            && !valid_date(d)
        {
            return Err(format!("due is a date such as 2027-01-31, not {d:?}"));
        }
        Ok(())
    }

    /// Does a signed-off slide get a second check? The same slides every
    /// time, so the sample does not shift as slides are signed off.
    pub fn samples(&self, slide: &str) -> bool {
        match self.second_check {
            0 => false,
            1 => true,
            n => fnv(&format!("{}/{slide}", self.id)).is_multiple_of(u64::from(n)),
        }
    }

    /// Who second-checks `case`: one of the second checkers (or of the
    /// other reviewers), never its own reviewer, spread by case name.
    pub fn second_checker(&self, case: &str, assignee: Option<&str>) -> Option<String> {
        if self.second_check == 0 {
            return None;
        }
        self.other_checker(case, &Vec::from_iter(assignee))
    }

    /// Someone other than `not` to look at `case`, whether or not the
    /// workflow samples it: a blacked-out copy always needs one.
    fn other_checker(&self, case: &str, not: &[&str]) -> Option<String> {
        let pool: Vec<&String> = if self.second_checkers.is_empty() {
            &self.reviewers
        } else {
            &self.second_checkers
        }
        .iter()
        .filter(|r| !not.contains(&r.as_str()))
        .collect();
        if pool.is_empty() {
            return None;
        }
        Some(pool[(fnv(case) % pool.len() as u64) as usize].clone())
    }

    /// Does the workflow cover `case`?
    pub fn covers(&self, case: &str) -> bool {
        self.cases
            .as_ref()
            .is_none_or(|c| c.iter().any(|x| x == case))
    }
}

/// FNV-1a: a small stable hash, the same on every platform and build.
fn fnv(s: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

fn valid_date(d: &str) -> bool {
    let b = d.as_bytes();
    b.len() == 10
        && b[4] == b'-'
        && b[7] == b'-'
        && b.iter()
            .enumerate()
            .all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit())
}

/// Who reviews one case of a workflow.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Assignment {
    pub case: String,
    pub assignee: String,
    #[serde(default)]
    pub assigned_by: String,
    #[serde(default)]
    pub assigned_at: String,
}

/// Where one slide is in a run. A PHI review reads it from the check and
/// the decision sheet, any other run from its template's steps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub enum Stage {
    /// Waiting for automatic steps: Patina's PHI check in a PHI review, the
    /// template's own (tissue, metrics) in any other run.
    Check,
    /// A person has to go through it: the decision sheet of a PHI review,
    /// the open step of any other run.
    Review,
    /// A second checker sent it back to its reviewer, with a note.
    SentBack,
    /// Someone was unsure and asked for a second look.
    SecondLook,
    /// Signed off, and waiting for a second checker.
    SecondCheck,
    /// A person signed it off (and any second check confirmed it).
    SignedOff,
}

impl Stage {
    pub const ALL: [Stage; 6] = [
        Stage::Check,
        Stage::Review,
        Stage::SentBack,
        Stage::SecondLook,
        Stage::SecondCheck,
        Stage::SignedOff,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Stage::Check => "check",
            Stage::Review => "review",
            Stage::SentBack => "sent_back",
            Stage::SecondLook => "second_look",
            Stage::SecondCheck => "second_check",
            Stage::SignedOff => "signed_off",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Stage::Check => "Waiting for the PHI check",
            Stage::Review => "To review",
            Stage::SentBack => "Sent back",
            Stage::SecondLook => "Second look",
            Stage::SecondCheck => "Second check",
            Stage::SignedOff => "Signed off",
        }
    }

    /// Does this slide still need its reviewer?
    pub fn open(self) -> bool {
        matches!(self, Stage::Review | Stage::SecondLook | Stage::SentBack)
    }
}

fn phi_pair<'a>(slide: &'a Slide, key: &str) -> Option<&'a str> {
    slide
        .metadata
        .iter()
        .find(|kv| kv.source == SOURCE_PHI && kv.key == key)
        .map(|kv| kv.value.as_str())
}

/// The slide's stage, from the pairs the PHI check and the decision sheet
/// write.
pub fn slide_stage(slide: &Slide) -> Stage {
    if review::pair(slide, review_sheet::KEY_OUTCOME).is_some() {
        return Stage::SignedOff;
    }
    // Checked under older rules: the check runs again before anyone
    // reviews it. Answers given so far stay on the slide.
    if crate::phi_rules::outdated(slide).is_some() {
        return Stage::Check;
    }
    if review::pair(slide, review_sheet::KEY_SECOND) == Some("sent_back") {
        return Stage::SentBack;
    }
    if review::decision(slide) == Some(Decision::Unsure) {
        return Stage::SecondLook;
    }
    if phi_pair(slide, KEY_PHI_REPORT).is_none() && phi_pair(slide, KEY_PHI_CHECK).is_none() {
        return Stage::Check;
    }
    Stage::Review
}

/// The slide's stage in `wf`: a signed-off slide the workflow samples
/// waits for its second check until someone confirms it. So does every
/// de-identified copy with something blacked out, whatever `wf` samples.
pub fn stage_in(wf: &Workflow, slide: &Slide) -> Stage {
    let s = slide_stage(slide);
    if s == Stage::SignedOff
        && (review_sheet::blackouts_unchecked(slide)
            || wf.samples(&slide.id)
                && review::pair(slide, review_sheet::KEY_SECOND) != Some("confirmed"))
    {
        return Stage::SecondCheck;
    }
    s
}

/// The slide's case: its `Case` pair, or its name when it has none.
pub fn case_of(slide: &Slide) -> String {
    slide
        .metadata
        .iter()
        .find(|kv| kv.key == CASE_KEY && !kv.value.trim().is_empty())
        .map_or_else(|| slide.name.clone(), |kv| kv.value.trim().to_owned())
}

/// How many PHI findings the check made on the slide.
fn findings(slide: &Slide) -> usize {
    phi_pair(slide, "PHI findings")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0)
}

/// The pair a de-identified copy carries: the copy profile it was made
/// with. Only copies have it.
pub const KEY_COPY_PROFILE: &str = "review.copy_profile";

/// Is the slide a de-identified copy made by `review.make-copy`?
pub fn is_copy(slide: &Slide) -> bool {
    review::pair(slide, KEY_COPY_PROFILE).is_some()
}

/// The ids of the de-identified copies the slides' originals name, each
/// with its original's case.
fn copies(slides: &[Slide]) -> HashMap<&str, String> {
    slides
        .iter()
        .filter_map(|s| Some((review::pair(s, review_sheet::KEY_COPY_SLIDE)?, case_of(s))))
        .filter(|(c, _)| !c.is_empty())
        .collect()
}

/// The case a slide is reviewed in. A de-identified copy is what a case's
/// review produced, not more work, so it has none. Unless something is
/// blacked out in it: then a second person looks at it, in its original's
/// case.
fn review_case(slide: &Slide, copies: &HashMap<&str, String>) -> Option<String> {
    // Nobody is to share it, so nobody has to look at it.
    if review_sheet::copy_out_of_date(slide).is_some() {
        return None;
    }
    match copies.get(slide.id.as_str()) {
        Some(case) => (review_sheet::copy_blackouts(slide) > 0).then(|| case.clone()),
        None => (!is_copy(slide)).then(|| case_of(slide)),
    }
}

/// The slides a PHI review shows in `case`, as [`case_rows`] lists them.
pub fn review_slides(mut slides: Vec<Slide>, case: &str) -> Vec<Slide> {
    let copies = copies(&slides);
    let keep: Vec<bool> = slides
        .iter()
        .map(|s| review_case(s, &copies).as_deref() == Some(case))
        .collect();
    let mut keep = keep.into_iter();
    slides.retain(|_| keep.next() == Some(true));
    slides
}

/// Whether a de-identified copy has been made for this slide's current sign-off.
pub(crate) fn has_copy(slide: &Slide) -> bool {
    match review::pair(slide, review_sheet::KEY_COPY) {
        Some("made") => true,
        Some("needed") => false,
        _ => review::pair(slide, review_sheet::KEY_COPY_SLIDE).is_some_and(|c| !c.is_empty()),
    }
}

/// One slide of a case, as the lists show it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SlideRow {
    pub id: String,
    pub name: String,
    pub stage: Stage,
    pub findings: usize,
    /// `contains_phi` or `deidentified` once signed off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<String>,
    /// Why a second checker sent it back, or their note on confirming.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// Checked under older PHI rules and not signed off: the stage is
    /// `check`, but unlike a slide waiting for its first check it is the
    /// reviewer's to check again (Check again on the sheet).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stale: bool,
    /// Never checked for PHI, and nothing will check it by itself: a file in
    /// a desktop library, the reviewer's to check (Check for PHI on the
    /// sheet). The stage is `check`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unchecked: bool,
    /// How risky an agent's triage found it ([`crate::review_triage`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tier: Option<Tier>,
    /// True when this row is a de-identified copy riding along in its
    /// original's case for a blackout second check, not an original slide.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_copy: bool,
    /// True when a de-identified copy has been made for this slide's current
    /// sign-off.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub copy_made: bool,
    /// Its sign-off was withdrawn and nobody has signed it off since: it is
    /// looked at on its own, not signed off with the clean ones.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub withdrawn: bool,
    /// Why the last automatic step failed, when it did and nothing has run
    /// since: the slide waits (`check`) for a person, not for a job. Jobs are
    /// the server's, so [`case_rows`] leaves it out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}

/// One case of a workflow: its slides, who has it and how far it has got.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CaseRow {
    pub case: String,
    #[serde(default)]
    pub assignee: Option<String>,
    /// Who second-checks it, when the workflow has second checks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub second_checker: Option<String>,
    pub slides: Vec<SlideRow>,
    /// Slides per stage.
    pub counts: BTreeMap<Stage, usize>,
    /// Signed-off slides.
    pub done: usize,
    pub total: usize,
    /// The case as a whole: the earliest stage of any slide that is not
    /// signed off (second look before review before check), or signed off.
    pub stage: Stage,
    /// The first slide that needs its reviewer, if any.
    #[serde(default)]
    pub next: Option<SlideRow>,
    /// PHI findings across the case's slides.
    pub findings: usize,
    /// The riskiest tier an agent's triage gave the case or its slides.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tier: Option<Tier>,
    /// The agent's line on the case.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub triage_summary: Option<String>,
    /// How risky the case looks, by the PHI check and the agent's triage
    /// together ([`crate::phi_triage`]); PHI reviews only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub risk: Option<crate::phi_triage::Bucket>,
}

impl CaseRow {
    /// The slides of the case whose last automatic step failed.
    pub fn failed(&self) -> impl Iterator<Item = &SlideRow> {
        self.slides.iter().filter(|s| s.problem.is_some())
    }
}

/// The workflow's cases in case order, with their assignees. `default`
/// stands in for cases nobody was assigned (a desktop library's only
/// reviewer).
pub fn case_rows(
    wf: &Workflow,
    slides: &[Slide],
    assignments: &[Assignment],
    default: Option<&str>,
) -> Vec<CaseRow> {
    // A run other than PHI review reads each slide's place from its
    // template's steps ([`crate::workflow::run_stage`]).
    let template = (wf.template != crate::workflow::PHI_REVIEW)
        .then(|| crate::workflow::template_of(wf))
        .flatten();
    let copies = copies(slides);
    let mut by_case: BTreeMap<String, Vec<&Slide>> = BTreeMap::new();
    for s in slides {
        let Some(c) = review_case(s, &copies) else {
            continue;
        };
        // Only a PHI review has a second person look at a copy.
        if template.is_some() && copies.contains_key(s.id.as_str()) {
            continue;
        }
        if wf.covers(&c) {
            by_case.entry(c).or_default().push(s);
        }
    }
    let who: HashMap<&str, &str> = assignments
        .iter()
        .map(|a| (a.case.as_str(), a.assignee.as_str()))
        .collect();
    by_case
        .into_iter()
        .map(|(case, mut list)| {
            list.sort_by(|a, b| a.name.cmp(&b.name));
            let slides: Vec<SlideRow> = list
                .iter()
                .map(|s| {
                    if let Some(t) = &template {
                        let r = crate::workflow::run_stage(t, wf, s);
                        return SlideRow {
                            id: s.id.clone(),
                            name: s.name.clone(),
                            stage: r.stage,
                            findings: 0,
                            outcome: r.outcome,
                            note: r.note,
                            stale: r.stale,
                            unchecked: false,
                            tier: None,
                            is_copy: false,
                            copy_made: false,
                            withdrawn: false,
                            problem: None,
                        };
                    }
                    let stage = stage_in(wf, s);
                    let copy = is_copy(s);
                    SlideRow {
                        id: s.id.clone(),
                        name: s.name.clone(),
                        stage,
                        findings: findings(s),
                        outcome: review::pair(s, review_sheet::KEY_OUTCOME).map(str::to_owned),
                        note: review::pair(s, review_sheet::KEY_SECOND_NOTE)
                            .filter(|n| !n.is_empty())
                            .map(str::to_owned),
                        stale: stage == Stage::Check && crate::phi_rules::outdated(s).is_some(),
                        unchecked: false,
                        tier: review_triage::of(s).map(|t| t.tier),
                        is_copy: copy,
                        copy_made: !copy && has_copy(s),
                        withdrawn: review::pair(s, review_sheet::KEY_OUTCOME).is_none()
                            && !review_sheet::withdrawals(s).is_empty(),
                        problem: None,
                    }
                })
                .collect();
            let mut counts = BTreeMap::new();
            for s in &slides {
                *counts.entry(s.stage).or_insert(0) += 1;
            }
            let done = counts.get(&Stage::SignedOff).copied().unwrap_or(0);
            let stage = [
                Stage::SentBack,
                Stage::SecondLook,
                Stage::Review,
                Stage::Check,
                Stage::SecondCheck,
            ]
            .into_iter()
            .find(|s| counts.contains_key(s))
            .unwrap_or(Stage::SignedOff);
            let next = slides
                .iter()
                .find(|s| s.stage == Stage::SentBack)
                .or_else(|| slides.iter().find(|s| s.stage == Stage::SecondLook))
                .or_else(|| slides.iter().find(|s| s.stage == Stage::Review))
                .cloned();
            let assignee = who
                .get(case.as_str())
                .map(|s| (*s).to_owned())
                .or_else(|| default.map(str::to_owned));
            let call = template
                .is_none()
                .then(|| review_triage::case_call(list.iter().copied()))
                .flatten();
            CaseRow {
                tier: review_triage::case_tier(call.as_ref(), slides.iter().filter_map(|s| s.tier)),
                triage_summary: call.map(|c| c.summary),
                risk: template
                    .is_none()
                    .then(|| crate::phi_triage::case_bucket(list.iter().copied()))
                    .flatten(),
                second_checker: {
                    let mut copies = list
                        .iter()
                        .filter(|s| review_sheet::blackouts_unchecked(s))
                        .peekable();
                    if copies.peek().is_some() {
                        // Never a copy's maker. The case's own reviewer
                        // may, when there is nobody else.
                        let makers: Vec<&str> = copies
                            .filter_map(|s| review::pair(s, review::KEY_BY))
                            .collect();
                        let mut not = makers.clone();
                        not.extend(assignee.as_deref());
                        wf.other_checker(&case, &not)
                            .or_else(|| wf.other_checker(&case, &makers))
                    } else {
                        wf.second_checker(&case, assignee.as_deref())
                    }
                },
                assignee,
                findings: slides.iter().map(|s| s.findings).sum(),
                total: slides.len(),
                case,
                slides,
                counts,
                done,
                stage,
                next,
            }
        })
        .collect()
}

/// Hand each unassigned case to the reviewer with the fewest slides so far
/// (counting what they already have), biggest cases first, ties to the
/// earlier reviewer in the list, as CVAT's "distribute among users" does.
/// Returns `(case, reviewer)` for each new assignment.
pub fn distribute(rows: &[CaseRow], reviewers: &[String]) -> Vec<(String, String)> {
    if reviewers.is_empty() {
        return Vec::new();
    }
    let mut load: Vec<usize> = reviewers
        .iter()
        .map(|r| {
            rows.iter()
                .filter(|c| c.assignee.as_deref() == Some(r.as_str()))
                .map(|c| c.total)
                .sum()
        })
        .collect();
    let mut open: Vec<&CaseRow> = rows.iter().filter(|c| c.assignee.is_none()).collect();
    open.sort_by(|a, b| b.total.cmp(&a.total).then_with(|| a.case.cmp(&b.case)));
    open.into_iter()
        .map(|c| {
            let i = (0..reviewers.len())
                .min_by_key(|&i| (load[i], i))
                .unwrap_or(0);
            load[i] += c.total;
            (c.case.clone(), reviewers[i].clone())
        })
        .collect()
}

/// One workflow's totals, for lists of workflows.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Summary {
    pub cases: usize,
    pub unassigned: usize,
    pub slides: usize,
    pub counts: BTreeMap<Stage, usize>,
    pub done: usize,
}

pub fn summary(rows: &[CaseRow]) -> Summary {
    let mut s = Summary {
        cases: rows.len(),
        ..Default::default()
    };
    for r in rows {
        if r.assignee.is_none() {
            s.unassigned += 1;
        }
        s.slides += r.total;
        s.done += r.done;
        for (k, n) in &r.counts {
            *s.counts.entry(*k).or_insert(0) += n;
        }
    }
    s
}

/// Each reviewer's share of a workflow: cases and slides assigned, and
/// slides signed off.
pub fn reviewer_rows(wf: &Workflow, rows: &[CaseRow]) -> Vec<serde_json::Value> {
    let mut names: Vec<String> = wf.reviewers.clone();
    for r in rows {
        if let Some(a) = &r.assignee
            && !names.contains(a)
        {
            names.push(a.clone());
        }
    }
    names
        .into_iter()
        .map(|n| {
            let mine: Vec<&CaseRow> = rows
                .iter()
                .filter(|r| r.assignee.as_deref() == Some(n.as_str()))
                .collect();
            serde_json::json!({
                "login": n,
                "reviewer": wf.reviewers.contains(&n),
                "cases": mine.len(),
                "slides": mine.iter().map(|r| r.total).sum::<usize>(),
                "done": mine.iter().map(|r| r.done).sum::<usize>(),
            })
        })
        .collect()
}

/// One line of a person's My work list: a case of theirs in one workflow.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct WorkItem {
    pub project: String,
    pub project_name: String,
    /// The workflow's id; empty for a desktop library's implicit one.
    #[serde(default)]
    pub workflow: String,
    pub workflow_name: String,
    #[serde(default)]
    pub due: Option<String>,
    #[serde(default)]
    pub protocol: String,
    /// Whether the person reviews this case or second-checks it.
    #[serde(default)]
    pub role: Role,
    /// The template of a run other than PHI review (`slide-qc`, ...);
    /// empty for PHI review, whose stages are the decision sheet's.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub template: String,
    #[serde(flatten)]
    pub case: CaseRow,
}

/// A person's part in a case.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub enum Role {
    #[default]
    Review,
    SecondCheck,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

/// What the top of My work counts.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Counts {
    /// Slides waiting for the person's decision sheet or step.
    pub to_review: usize,
    /// Slides someone asked a second look at.
    pub second_look: usize,
    /// Slides still waiting for automatic steps (the PHI check in a PHI
    /// review).
    pub waiting: usize,
    /// Slides never checked for PHI that are the person's to check
    /// ([`SlideRow::unchecked`]); not among `waiting`.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub unchecked: usize,
    /// Slides a second checker sent back to the person.
    #[serde(default)]
    pub sent_back: usize,
    /// Slides waiting for the person's second check.
    #[serde(default)]
    pub to_check: usize,
    /// Slides signed off.
    pub done: usize,
    /// Cases with anything left to do.
    pub open_cases: usize,
}

/// A person's whole list, as the start screen and `GET /api/v1/my-work`
/// give it: open cases first (second looks, then the most left to do),
/// finished ones after.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct MyWork {
    pub login: String,
    pub counts: Counts,
    pub items: Vec<WorkItem>,
    /// Person steps of other workflows (slide QC, ...) waiting on this
    /// person, one per slide and step ([`crate::workflow::my_tasks`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tasks: Vec<crate::workflow::TaskItem>,
    /// Slides with agent findings to review or questions to answer
    /// ([`notes_items`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<NotesItem>,
    /// Slides of a desktop library's PHI reviews that nobody has checked
    /// for PHI, by project ([`unchecked`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unchecked: Vec<Unchecked>,
    /// Notes that mention this person and wait for their answer.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mentions: Vec<MentionItem>,
}

impl MyWork {
    /// Nothing to show.
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
            && self.tasks.is_empty()
            && self.notes.is_empty()
            && self.mentions.is_empty()
    }
}

/// A slide whose agent notes wait for the person: findings to review or
/// questions to answer (Phase 15).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct NotesItem {
    pub project: String,
    pub project_name: String,
    pub slide: String,
    pub slide_name: String,
    /// The slide's case, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub case: Option<String>,
    pub notes: crate::notes::Tally,
}

/// A note that mentions the person, who has not answered it yet.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct MentionItem {
    pub project: String,
    pub project_name: String,
    pub slide: String,
    pub slide_name: String,
    /// The slide's case, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub case: Option<String>,
    /// The note, and the one that starts its thread (the same when it is not
    /// a reply).
    pub note: String,
    pub thread: String,
    /// Who wrote it.
    pub by: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
}

/// The notes of `slide` that mention `login` and wait for them.
pub fn mention_items(
    login: &str,
    project: &str,
    project_name: &str,
    slide: &Slide,
    set: &crate::notes::NoteSet,
) -> Vec<MentionItem> {
    set.waiting_for(login)
        .into_iter()
        .map(|n| MentionItem {
            project: project.to_owned(),
            project_name: project_name.to_owned(),
            slide: slide.id.clone(),
            slide_name: slide.name.clone(),
            case: slide.value(CASE_KEY).map(str::to_owned),
            note: n.id.clone(),
            thread: set
                .thread_of(&n.id)
                .map_or_else(|| n.id.clone(), |t| t.id.clone()),
            by: n.author.clone(),
            text: n.text.clone(),
            at: n.created.clone(),
        })
        .collect()
}

/// `slides` whose agent notes wait for a person. With `login`, only those
/// whose agents acted for that account (a server); without, all (the
/// person at a desktop, where agents act as "agent").
pub fn notes_items(
    login: Option<&str>,
    project: &str,
    project_name: &str,
    slides: &[Slide],
) -> Vec<NotesItem> {
    slides
        .iter()
        .filter(|s| s.notes.to_review())
        .filter(|s| login.is_none_or(|l| s.notes.users.iter().any(|u| u == l)))
        .map(|s| NotesItem {
            project: project.to_owned(),
            project_name: project_name.to_owned(),
            slide: s.id.clone(),
            slide_name: s.name.clone(),
            case: s.value(CASE_KEY).map(str::to_owned),
            notes: s.notes.clone(),
        })
        .collect()
}

/// The cases of `rows` assigned to `login`, as work items.
pub fn my_items(
    login: &str,
    wf: &Workflow,
    project_name: &str,
    rows: Vec<CaseRow>,
) -> Vec<WorkItem> {
    let other = wf.template != crate::workflow::PHI_REVIEW;
    let item = |case: CaseRow, role: Role| WorkItem {
        project: wf.project.clone(),
        project_name: project_name.to_owned(),
        workflow: wf.id.clone(),
        workflow_name: wf.name.clone(),
        due: wf.due.clone(),
        protocol: wf.protocol.clone(),
        role,
        template: if other {
            wf.template.clone()
        } else {
            String::new()
        },
        case,
    };
    let mut out = Vec::new();
    for r in rows {
        // Slides of someone else's case waiting for my second check.
        if r.second_checker.as_deref() == Some(login) && r.counts.contains_key(&Stage::SecondCheck)
        {
            let mut c = r.clone();
            c.stage = Stage::SecondCheck;
            c.next = c
                .slides
                .iter()
                .find(|s| s.stage == Stage::SecondCheck)
                .cloned();
            out.push(item(c, Role::SecondCheck));
        }
        // Other runs hand a case nobody has yet to each of the run's
        // people, as their steps do ([`crate::workflow::my_tasks`]).
        let unassigned_mine =
            other && r.assignee.is_none() && wf.reviewers.iter().any(|x| x == login);
        if r.assignee.as_deref() == Some(login) || unassigned_mine {
            out.push(item(r, Role::Review));
        }
    }
    out
}

/// Gather items into a list: counted, open cases first.
pub fn my_work(login: &str, mut items: Vec<WorkItem>) -> MyWork {
    let mut counts = Counts::default();
    for i in &items {
        let c = &i.case.counts;
        let n = |s| c.get(&s).copied().unwrap_or(0);
        if i.role == Role::SecondCheck {
            counts.to_check += n(Stage::SecondCheck);
            counts.open_cases += 1;
            continue;
        }
        counts.to_review += n(Stage::Review);
        counts.second_look += n(Stage::SecondLook);
        counts.sent_back += n(Stage::SentBack);
        let unchecked = i.case.slides.iter().filter(|s| s.unchecked).count();
        counts.unchecked += unchecked;
        counts.waiting += n(Stage::Check) - unchecked;
        counts.done += i
            .case
            .slides
            .iter()
            .filter(|s| !s.is_copy && matches!(s.stage, Stage::SignedOff | Stage::SecondCheck))
            .count();
        if i.case.stage.open() || i.case.stage == Stage::Check {
            counts.open_cases += 1;
        }
    }
    let rank = |i: &WorkItem| match (i.role, i.case.stage) {
        (_, Stage::SentBack) => 0,
        (_, Stage::SecondLook) => 1,
        (Role::SecondCheck, _) => 2,
        (_, Stage::Review) => 3,
        // It waits for someone, not for a job.
        (_, Stage::Check) if i.case.failed().next().is_some() => 3,
        (_, Stage::Check) => 4,
        (_, Stage::SecondCheck) => 5,
        (_, Stage::SignedOff) => 6,
    };
    // A case already started stays near the top of its group, so a
    // half-done case is not lost below untouched ones.
    let started = |i: &WorkItem| i.case.done > 0 && i.case.done < i.case.total;
    items.sort_by(|a, b| {
        rank(a)
            .cmp(&rank(b))
            .then_with(|| started(b).cmp(&started(a)))
            .then_with(|| a.due.is_none().cmp(&b.due.is_none()))
            .then_with(|| a.due.cmp(&b.due))
            .then_with(|| (b.case.total - b.case.done).cmp(&(a.case.total - a.case.done)))
            .then_with(|| a.project_name.cmp(&b.project_name))
            .then_with(|| a.case.case.cmp(&b.case.case))
    });
    MyWork {
        login: login.to_owned(),
        counts,
        items,
        tasks: Vec::new(),
        notes: Vec::new(),
        unchecked: Vec::new(),
        mentions: Vec::new(),
    }
}

/// A project's slides that nobody has checked for PHI.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Unchecked {
    pub project: String,
    pub project_name: String,
    /// The ids of those that are files, which the desktop app can check.
    pub files: Vec<String>,
    /// The ids of those streamed from elsewhere, which it can't.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub streamed: Vec<String>,
}

impl Unchecked {
    pub fn len(&self) -> usize {
        self.files.len() + self.streamed.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Was this slide never checked for PHI, by the check or by a person? A
/// de-identified copy and Patina's own demo slides need no check.
pub fn never_checked(slide: &Slide) -> bool {
    !slide.uri.is_empty()
        && !slide.uri.starts_with("patina:")
        && !is_copy(slide)
        && slide_stage(slide) == Stage::Check
        && crate::phi_rules::outdated(slide).is_none()
}

/// Is the slide's check asked for and not done yet ([`KEY_PHI_WAITING`])?
pub fn check_waiting(slide: &Slide) -> bool {
    phi_pair(slide, KEY_PHI_WAITING).is_some()
}

/// Is a PHI review of a desktop project under way: has the check seen any of
/// its slides, was it asked to, or is a slide tagged for review?
fn under_review(slides: &[Slide]) -> bool {
    slides.iter().any(|s| wanted(s) || check_waiting(s))
}

fn wanted(s: &Slide) -> bool {
    slide_stage(s) != Stage::Check || s.tags.iter().any(|t| t == review::DEFAULT_TAG)
}

/// The slides of a desktop project that nobody has checked for PHI.
/// `public` gives the ids of the slides from public datasets, which need no
/// check; it is asked only when a streamed slide would count. Those streamed
/// from elsewhere count only while the project is under review, as nothing
/// can be done about them here.
pub fn unchecked(
    project: &str,
    project_name: &str,
    slides: &[Slide],
    public: impl FnOnce() -> std::collections::HashSet<String>,
) -> Unchecked {
    let (streamed, files): (Vec<&Slide>, Vec<&Slide>) = slides
        .iter()
        .filter(|s| never_checked(s))
        .partition(|s| is_streamed(&s.uri));
    let ids = |v: Vec<&Slide>| v.into_iter().map(|s| s.id.clone()).collect::<Vec<_>>();
    let mut streamed = ids(streamed);
    if !streamed.is_empty() {
        if under_review(slides) {
            let public = public();
            streamed.retain(|s| !public.contains(s));
        } else {
            streamed.clear();
        }
    }
    Unchecked {
        project: project.to_owned(),
        project_name: project_name.to_owned(),
        files: ids(files),
        streamed,
    }
}

/// The implicit workflow of a desktop project: the person at the desk is
/// the only reviewer. Only cases with a slide the PHI check has seen, or
/// that is tagged for review, count (with all their slides): a library of
/// slides nobody has checked is not work. Once there is such a case, the
/// project's `unchecked` slides count too, or the list would say that all is
/// done.
pub fn local_items(
    login: &str,
    project: &str,
    project_name: &str,
    slides: &[Slide],
    unchecked: &Unchecked,
) -> Vec<WorkItem> {
    if !under_review(slides) {
        return Vec::new();
    }
    let wf = Workflow {
        reviewers: vec![login.to_owned()],
        ..Workflow::phi(project)
    };
    // Cases with a slide the check has seen or that is tagged for review,
    // with all their slides.
    let wanted: Vec<String> = slides
        .iter()
        .filter(|s| {
            wanted(s) || unchecked.files.contains(&s.id) || unchecked.streamed.contains(&s.id)
        })
        .map(case_of)
        .collect();
    if wanted.is_empty() {
        return Vec::new();
    }
    let wf = Workflow {
        cases: Some(wanted),
        ..wf
    };
    let mut rows = case_rows(&wf, slides, &[], Some(login));
    for case in &mut rows {
        for s in &mut case.slides {
            s.unchecked = unchecked.files.contains(&s.id);
        }
        if case.next.is_none() {
            case.next = case.slides.iter().find(|s| s.unchecked).cloned();
        }
    }
    my_items(login, &wf, project_name, rows)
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

    fn slide(id: &str, case: Option<&str>, pairs: &[(&str, &str, &str)]) -> Slide {
        let mut metadata: Vec<KeyValue> = pairs.iter().map(|(s, k, v)| kv(s, k, v)).collect();
        if let Some(c) = case {
            metadata.push(kv("user", CASE_KEY, c));
        }
        Slide {
            id: id.into(),
            name: format!("{id}.svs"),
            metadata,
            ..Default::default()
        }
    }

    fn checked() -> (&'static str, &'static str, &'static str) {
        (SOURCE_PHI, KEY_PHI_CHECK, "flagged")
    }

    fn wf() -> Workflow {
        Workflow {
            id: "w1".into(),
            reviewers: vec!["ann".into(), "bob".into()],
            created_by: "owner".into(),
            ..Workflow::phi("p")
        }
    }

    #[test]
    fn stages_come_from_check_and_sheet_pairs() {
        assert_eq!(slide_stage(&slide("a", None, &[])), Stage::Check);
        assert_eq!(slide_stage(&slide("a", None, &[checked()])), Stage::Review);
        let unsure = slide(
            "a",
            None,
            &[checked(), (review::SOURCE, review::KEY_DECISION, "unsure")],
        );
        assert_eq!(slide_stage(&unsure), Stage::SecondLook);
        let done = slide(
            "a",
            None,
            &[
                checked(),
                (review::SOURCE, review_sheet::KEY_OUTCOME, "deidentified"),
            ],
        );
        assert_eq!(slide_stage(&done), Stage::SignedOff);
        assert_eq!(case_of(&slide("x", Some(" C1 "), &[])), "C1");
        assert_eq!(case_of(&slide("x", None, &[])), "x.svs");
    }

    #[test]
    fn cases_roll_up_and_distribute_evenly() {
        let slides = vec![
            slide("a1", Some("A"), &[checked()]),
            slide(
                "a2",
                Some("A"),
                &[checked(), (review::SOURCE, review_sheet::KEY_OUTCOME, "x")],
            ),
            slide("b1", Some("B"), &[checked()]),
            slide("b2", Some("B"), &[]),
            slide("b3", Some("B"), &[checked()]),
            slide("c1", Some("C"), &[checked()]),
            slide("d1", Some("D"), &[checked()]),
        ];
        let assigned = vec![Assignment {
            case: "D".into(),
            assignee: "bob".into(),
            assigned_by: "owner".into(),
            assigned_at: String::new(),
        }];
        let rows = case_rows(&wf(), &slides, &assigned, None);
        assert_eq!(rows.len(), 4);
        let a = &rows[0];
        assert_eq!((a.case.as_str(), a.done, a.total), ("A", 1, 2));
        assert_eq!(a.stage, Stage::Review);
        assert_eq!(a.next.as_ref().map(|s| s.id.as_str()), Some("a1"));
        assert_eq!(rows[1].counts.get(&Stage::Check), Some(&1));
        assert_eq!(rows[3].assignee.as_deref(), Some("bob"));

        // B (3 slides) goes first to ann; then A (2) to bob, who has D (1)
        // already, 3 against ann's 3; then C (1) to the first of the tied.
        let d = distribute(&rows, &wf().reviewers);
        assert_eq!(
            d,
            vec![
                ("B".to_owned(), "ann".to_owned()),
                ("A".to_owned(), "bob".to_owned()),
                ("C".to_owned(), "ann".to_owned()),
            ]
        );

        let s = summary(&rows);
        assert_eq!((s.cases, s.unassigned, s.slides, s.done), (4, 3, 7, 1));
    }

    #[test]
    fn my_work_lists_my_open_cases_first() {
        let slides = vec![
            slide(
                "a1",
                Some("A"),
                &[checked(), (review::SOURCE, review_sheet::KEY_OUTCOME, "x")],
            ),
            slide("b1", Some("B"), &[checked()]),
            slide(
                "c1",
                Some("C"),
                &[checked(), (review::SOURCE, review::KEY_DECISION, "unsure")],
            ),
            slide("z1", Some("Z"), &[checked()]),
        ];
        let assigned: Vec<Assignment> = ["A", "B", "C"]
            .iter()
            .map(|c| Assignment {
                case: (*c).into(),
                assignee: "ann".into(),
                assigned_by: String::new(),
                assigned_at: String::new(),
            })
            .collect();
        let rows = case_rows(&wf(), &slides, &assigned, None);
        let w = my_work("ann", my_items("ann", &wf(), "Study", rows));
        let order: Vec<&str> = w.items.iter().map(|i| i.case.case.as_str()).collect();
        assert_eq!(order, ["C", "B", "A"]);
        assert_eq!(
            w.counts,
            Counts {
                to_review: 1,
                second_look: 1,
                waiting: 0,
                done: 1,
                open_cases: 2,
                ..Default::default()
            }
        );
        let v = serde_json::to_value(&w.items[0]).unwrap();
        assert_eq!(v["case"], "C");
        assert_eq!(v["stage"], "second_look");
    }

    #[test]
    fn a_half_done_case_stays_above_untouched_ones() {
        let done = |id: &str, case: &str| {
            slide(
                id,
                Some(case),
                &[checked(), (review::SOURCE, review_sheet::KEY_OUTCOME, "x")],
            )
        };
        let slides = vec![
            slide("a1", Some("A"), &[checked()]),
            slide("a2", Some("A"), &[checked()]),
            slide("a3", Some("A"), &[checked()]),
            done("m1", "M"),
            slide("m2", Some("M"), &[checked()]),
        ];
        let assigned: Vec<Assignment> = ["A", "M"]
            .iter()
            .map(|c| Assignment {
                case: (*c).into(),
                assignee: "ann".into(),
                assigned_by: String::new(),
                assigned_at: String::new(),
            })
            .collect();
        let rows = case_rows(&wf(), &slides, &assigned, None);
        let w = my_work("ann", my_items("ann", &wf(), "P", rows));
        let order: Vec<&str> = w.items.iter().map(|i| i.case.case.as_str()).collect();
        assert_eq!(order, ["M", "A"]);
    }

    #[test]
    fn local_work_skips_unchecked_untagged_slides() {
        let mut tagged = slide("t", Some("T"), &[]);
        tagged.tags.push(review::DEFAULT_TAG.into());
        let slides = vec![
            slide("u", Some("U"), &[]),
            slide("k", Some("K"), &[checked()]),
            slide("k2", Some("K"), &[]),
            tagged,
        ];
        let items = local_items(
            "me",
            "lib-p",
            "Library project",
            &slides,
            &Unchecked::default(),
        );
        let cases: Vec<&str> = items.iter().map(|i| i.case.case.as_str()).collect();
        assert_eq!(cases, ["K", "T"]);
        assert_eq!(items[0].case.total, 2);
        assert!(
            items
                .iter()
                .all(|i| i.case.assignee.as_deref() == Some("me"))
        );
    }

    #[test]
    fn second_checks_go_to_someone_else_and_send_backs_return() {
        let mut w = wf();
        w.second_check = 1;
        let signed = |id: &str, extra: &[(&'static str, &'static str, &'static str)]| {
            let mut p = vec![
                checked(),
                (review::SOURCE, review_sheet::KEY_OUTCOME, "deidentified"),
                (review::SOURCE, review::KEY_BY, "ann"),
            ];
            p.extend_from_slice(extra);
            slide(id, Some("A"), &p)
        };
        let slides = vec![
            signed("a1", &[]),
            signed(
                "a2",
                &[(review::SOURCE, review_sheet::KEY_SECOND, "confirmed")],
            ),
            slide(
                "a3",
                Some("A"),
                &[
                    checked(),
                    (review::SOURCE, review_sheet::KEY_SECOND, "sent_back"),
                    (
                        review::SOURCE,
                        review_sheet::KEY_SECOND_NOTE,
                        "label has a name",
                    ),
                ],
            ),
        ];
        let assigned = vec![Assignment {
            case: "A".into(),
            assignee: "ann".into(),
            assigned_by: String::new(),
            assigned_at: String::new(),
        }];
        let rows = case_rows(&w, &slides, &assigned, None);
        let a = &rows[0];
        assert_eq!(a.second_checker.as_deref(), Some("bob"));
        let stages: Vec<Stage> = a.slides.iter().map(|s| s.stage).collect();
        assert_eq!(
            stages,
            [Stage::SecondCheck, Stage::SignedOff, Stage::SentBack]
        );
        assert_eq!(a.stage, Stage::SentBack);
        assert_eq!(
            a.next.as_ref().unwrap().note.as_deref(),
            Some("label has a name")
        );

        let ann = my_work("ann", my_items("ann", &w, "P", rows.clone()));
        assert_eq!(ann.items.len(), 1);
        assert_eq!(ann.counts.sent_back, 1);
        let bob = my_work("bob", my_items("bob", &w, "P", rows));
        assert_eq!(bob.items.len(), 1);
        assert_eq!(bob.items[0].role, Role::SecondCheck);
        assert_eq!(bob.items[0].case.next.as_ref().unwrap().id, "a1");
        assert_eq!(bob.counts.to_check, 1);

        // A sample of one in n is stable and roughly that size.
        w.second_check = 4;
        let n = (0..400).filter(|i| w.samples(&i.to_string())).count();
        assert!((60..140).contains(&n), "{n}");
        assert_eq!(w.samples("17"), w.samples("17"));
        // Nobody else to check: no second checker.
        w.reviewers = vec!["ann".into()];
        assert_eq!(w.second_checker("A", Some("ann")), None);
    }

    /// N78: a de-identified copy is not another case of the run, though it
    /// is signed off and has no Case of its own.
    #[test]
    fn de_identified_copies_stay_out_of_the_cases() {
        let signed = |id: &str, copy: Option<&str>| {
            let mut pairs = vec![
                checked(),
                (review::SOURCE, review_sheet::KEY_OUTCOME, "deidentified"),
            ];
            if let Some(c) = copy {
                pairs.push((review::SOURCE, review_sheet::KEY_COPY_SLIDE, c));
            }
            slide(id, Some("C1"), &pairs)
        };
        let copy = slide(
            "9",
            None,
            &[
                checked(),
                (review::SOURCE, review_sheet::KEY_OUTCOME, "deidentified"),
                (review::SOURCE, KEY_COPY_PROFILE, "default"),
            ],
        );
        let wf = Workflow {
            id: "w".into(),
            reviewers: vec!["ann".into()],
            ..Workflow::phi("p")
        };
        let slides = vec![signed("1", Some("9")), signed("2", None), copy.clone()];
        let rows = case_rows(&wf, &slides, &[], None);
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(rows[0].total, 2);
        assert_eq!(summary(&rows).done, 2);
        assert_eq!(review_slides(slides.clone(), "C1").len(), 2);
        // A copy whose original is gone is still a copy.
        let rows = case_rows(&wf, &[signed("2", None), copy], &[], None);
        assert_eq!(summary(&rows).slides, 1);
        // Nor does the library's own review list it.
        let items = local_items("ann", "p", "P", &slides, &Unchecked::default());
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].case.total, 2);
    }

    /// A copy with something blacked out is the exception: someone else
    /// looks at it, in its original's case, even when the run samples none.
    #[test]
    fn a_blacked_out_copy_waits_for_someone_else() {
        let original = slide(
            "1",
            Some("C1"),
            &[
                checked(),
                (review::SOURCE, review_sheet::KEY_OUTCOME, "contains_phi"),
                (review::SOURCE, review_sheet::KEY_COPY_SLIDE, "9"),
            ],
        );
        let copy = |more: &[(&str, &str, &str)]| {
            let mut pairs = vec![
                checked(),
                (review::SOURCE, KEY_COPY_PROFILE, "default"),
                (review::SOURCE, review_sheet::KEY_COPY_BLACKOUTS, "2"),
            ];
            pairs.extend_from_slice(more);
            slide("9", None, &pairs)
        };
        let signed = (review::SOURCE, review_sheet::KEY_OUTCOME, "deidentified");
        let mut wf = Workflow {
            id: "w".into(),
            reviewers: vec!["ann".into(), "bob".into()],
            ..Workflow::phi("p")
        };
        wf.second_check = 0;
        let to = [Assignment {
            case: "C1".into(),
            assignee: "ann".into(),
            assigned_by: String::new(),
            assigned_at: String::new(),
        }];
        let rows = |c: Slide| case_rows(&wf, &[original.clone(), c], &to, None);

        let r = rows(copy(&[signed]));
        assert_eq!(r.len(), 1, "{r:?}");
        assert_eq!((r[0].total, r[0].done), (2, 1));
        let orig_row = r[0].slides.iter().find(|s| s.id == "1").unwrap();
        let copy_row = r[0].slides.iter().find(|s| s.id == "9").unwrap();
        assert!(!orig_row.is_copy && orig_row.copy_made);
        assert!(copy_row.is_copy && !copy_row.copy_made);
        // Re-signing sets review.copy = "needed", so the original needs a fresh copy again.
        let mut resigned = original.clone();
        resigned.metadata.push(KeyValue {
            key: review_sheet::KEY_COPY.into(),
            value: "needed".into(),
            source: review::SOURCE.into(),
        });
        let r_resigned = case_rows(&wf, &[resigned, copy(&[signed])], &to, None);
        assert!(
            !r_resigned[0]
                .slides
                .iter()
                .find(|s| s.id == "1")
                .unwrap()
                .copy_made
        );
        // Approving the case goes by the same slides.
        let all = vec![original.clone(), copy(&[signed])];
        assert_eq!(review_slides(all, "C1").len(), 2);
        assert_eq!(r[0].second_checker.as_deref(), Some("bob"));
        let bob = my_items("bob", &wf, "P", r);
        assert_eq!(bob.len(), 1);
        assert_eq!(bob[0].role, Role::SecondCheck);
        assert_eq!(bob[0].case.next.as_ref().unwrap().id, "9");

        // #773: never its maker, so ann checks the copy bob made of the
        // slide she signed off.
        let made = (review::SOURCE, review::KEY_BY, "bob");
        let r = rows(copy(&[signed, made]));
        assert_eq!(r[0].second_checker.as_deref(), Some("ann"));
        let ann = my_items("ann", &wf, "P", r.clone());
        assert!(ann.iter().any(|i| i.role == Role::SecondCheck), "{ann:?}");
        assert!(my_items("bob", &wf, "P", r).is_empty());

        let confirmed = (review::SOURCE, review_sheet::KEY_SECOND, "confirmed");
        let r = rows(copy(&[signed, confirmed]));
        assert_eq!(r[0].stage, Stage::SignedOff);
        assert_eq!(r[0].second_checker, None);

        // Sent back: its maker's again.
        let back = (review::SOURCE, review_sheet::KEY_SECOND, "sent_back");
        let r = rows(copy(&[back]));
        assert_eq!(r[0].stage, Stage::SentBack);
        assert_eq!(r[0].next.as_ref().unwrap().id, "9");
    }

    #[test]
    fn workflow_checks_its_fields() {
        let mut w = wf();
        w.reviewers = vec![" ann ".into(), "ann".into(), "".into()];
        w.due = Some("2027-01-31".into());
        w.normalise().unwrap();
        assert_eq!(w.reviewers, ["ann"]);
        w.due = Some("next week".into());
        assert!(w.normalise().is_err());
        w.due = None;
        w.template = "no-such-template".into();
        assert!(w.normalise().is_err());
    }
    #[test]
    fn slides_with_agent_findings_are_work_for_the_person_they_were_for() {
        use crate::notes::Tally;
        let mut a = slide("s1", Some("A"), &[]);
        a.notes = Tally {
            notes: 3,
            findings: 2,
            proposed: 1,
            users: vec!["jim".into()],
            ..Default::default()
        };
        let mut done = slide("s2", None, &[]);
        done.notes = Tally {
            notes: 1,
            findings: 1,
            ..Default::default()
        };
        let slides = [a, done, slide("s3", None, &[])];
        let all = notes_items(None, "p", "Nodes", &slides);
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].case.as_deref(), Some("A"));
        assert_eq!(notes_items(Some("jim"), "p", "Nodes", &slides).len(), 1);
        assert!(notes_items(Some("ann"), "p", "Nodes", &slides).is_empty());
    }

    /// #1142: a slide whose check was cut short was missing from My work,
    /// which then said that all was done.
    #[test]
    fn a_slide_never_checked_counts_once_others_are() {
        let file = |mut s: Slide, uri: &str| {
            s.uri = uri.into();
            s
        };
        let signed = (review::SOURCE, review_sheet::KEY_OUTCOME, "deidentified");
        let none = std::collections::HashSet::new;
        let new = file(slide("b", None, &[]), "/slides/b.svs");
        let list = |slides: &[Slide]| {
            let u = unchecked("p", "Demo", slides, none);
            let items = local_items("ann", "p", "Demo", slides, &u);
            (u, my_work("ann", items))
        };

        // Slides nobody has checked are not work by themselves.
        let (u, w) = list(std::slice::from_ref(&new));
        assert_eq!((u.len(), w.items.len()), (1, 0));

        let done = file(slide("a", None, &[checked(), signed]), "/slides/a.svs");
        let far = file(slide("c", None, &[]), "s3://lab/c.svs");
        let (u, w) = list(&[done.clone(), new.clone(), far.clone()]);
        assert_eq!((u.files, u.streamed), (vec!["b".into()], vec!["c".into()]));
        assert_eq!(
            (w.counts.done, w.counts.unchecked, w.counts.waiting),
            (1, 1, 1)
        );
        let b = w.items.iter().find(|i| i.case.case == "b.svs").unwrap();
        assert_eq!(b.case.next.as_ref().unwrap().id, "b");

        // One whose check was asked for counts alone: it was cut short.
        let mut cut = new;
        cut.metadata.push(kv(SOURCE_PHI, KEY_PHI_WAITING, "x"));
        assert_eq!(list(&[cut]).1.counts.unchecked, 1);

        // A public dataset's slide needs no check.
        let public = || ["c".to_owned()].into();
        assert!(unchecked("p", "Demo", &[done, far], public).is_empty());
    }

    /// #1143: nobody has to look at a copy that is not to be shared.
    #[test]
    fn an_out_of_date_copy_waits_for_nobody() {
        let signed = (review::SOURCE, review_sheet::KEY_OUTCOME, "deidentified");
        let pairs = |more: &[(&'static str, &'static str, &'static str)]| {
            let mut v = vec![
                checked(),
                signed,
                (review::SOURCE, KEY_COPY_PROFILE, "default"),
                (review::SOURCE, review_sheet::KEY_COPY_BLACKOUTS, "1"),
            ];
            v.extend(more);
            v
        };
        let original = slide(
            "a",
            Some("C"),
            &[
                checked(),
                signed,
                (review::SOURCE, review_sheet::KEY_COPY_SLIDE, "c"),
            ],
        );
        let count = |copy: Slide| review_slides(vec![original.clone(), copy], "C").len();
        assert_eq!(count(slide("c", None, &pairs(&[]))), 2);
        let old = (
            review::SOURCE,
            review_sheet::KEY_COPY_OUT_OF_DATE,
            review_sheet::COPY_ENDED,
        );
        assert_eq!(count(slide("c", None, &pairs(&[old]))), 1);
    }
}
