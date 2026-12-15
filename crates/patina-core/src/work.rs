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

use crate::project::{KEY_PHI_CHECK, KEY_PHI_REPORT, SOURCE_PHI, Slide};
use crate::review::{self, Decision};
use crate::review_sheet;
use crate::setup::CASE_KEY;

/// The one workflow kind so far.
pub const KIND_PHI_REVIEW: &str = "phi_review";

/// A review workflow on a project.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Workflow {
    pub id: String,
    pub project: String,
    /// What is reviewed: [`KIND_PHI_REVIEW`].
    #[serde(default = "phi_review")]
    pub kind: String,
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
    #[serde(default)]
    pub created_by: String,
    #[serde(default)]
    pub created_at: String,
}

fn phi_review() -> String {
    KIND_PHI_REVIEW.to_owned()
}

impl Workflow {
    /// Tidy the definition and say what is wrong with it.
    pub fn normalise(&mut self) -> Result<(), String> {
        self.name = self.name.trim().to_owned();
        if self.name.is_empty() {
            return Err("a workflow needs a name".into());
        }
        if self.kind != KIND_PHI_REVIEW {
            return Err(format!(
                "kind is {KIND_PHI_REVIEW} (the only workflow kind so far)"
            ));
        }
        for r in &mut self.reviewers {
            *r = r.trim().to_owned();
        }
        self.reviewers.retain(|r| !r.is_empty());
        let mut seen = std::collections::HashSet::new();
        self.reviewers.retain(|r| seen.insert(r.clone()));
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

    /// Does the workflow cover `case`?
    pub fn covers(&self, case: &str) -> bool {
        self.cases
            .as_ref()
            .is_none_or(|c| c.iter().any(|x| x == case))
    }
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

/// Where one slide is in a PHI review.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    /// Waiting for Patina's PHI check.
    Check,
    /// Checked; a person has to go through the decision sheet.
    Review,
    /// Someone was unsure and asked for a second look.
    SecondLook,
    /// A person signed it off.
    SignedOff,
}

impl Stage {
    pub const ALL: [Stage; 4] = [
        Stage::Check,
        Stage::Review,
        Stage::SecondLook,
        Stage::SignedOff,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Stage::Check => "check",
            Stage::Review => "review",
            Stage::SecondLook => "second_look",
            Stage::SignedOff => "signed_off",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Stage::Check => "Waiting for the PHI check",
            Stage::Review => "To review",
            Stage::SecondLook => "Second look",
            Stage::SignedOff => "Signed off",
        }
    }

    /// Does this slide still need its reviewer?
    pub fn open(self) -> bool {
        matches!(self, Stage::Review | Stage::SecondLook)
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
    if review::decision(slide) == Some(Decision::Unsure) {
        return Stage::SecondLook;
    }
    if phi_pair(slide, KEY_PHI_REPORT).is_none() && phi_pair(slide, KEY_PHI_CHECK).is_none() {
        return Stage::Check;
    }
    Stage::Review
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

/// One slide of a case, as the lists show it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SlideRow {
    pub id: String,
    pub name: String,
    pub stage: Stage,
    pub findings: usize,
}

/// One case of a workflow: its slides, who has it and how far it has got.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CaseRow {
    pub case: String,
    #[serde(default)]
    pub assignee: Option<String>,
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
    let mut by_case: BTreeMap<String, Vec<&Slide>> = BTreeMap::new();
    for s in slides {
        let c = case_of(s);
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
                .map(|s| SlideRow {
                    id: s.id.clone(),
                    name: s.name.clone(),
                    stage: slide_stage(s),
                    findings: findings(s),
                })
                .collect();
            let mut counts = BTreeMap::new();
            for s in &slides {
                *counts.entry(s.stage).or_insert(0) += 1;
            }
            let done = counts.get(&Stage::SignedOff).copied().unwrap_or(0);
            let stage = [Stage::SecondLook, Stage::Review, Stage::Check]
                .into_iter()
                .find(|s| counts.contains_key(s))
                .unwrap_or(Stage::SignedOff);
            let next = slides
                .iter()
                .find(|s| s.stage == Stage::SecondLook)
                .or_else(|| slides.iter().find(|s| s.stage == Stage::Review))
                .cloned();
            CaseRow {
                assignee: who
                    .get(case.as_str())
                    .map(|s| (*s).to_owned())
                    .or_else(|| default.map(str::to_owned)),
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
    #[serde(flatten)]
    pub case: CaseRow,
}

/// What the top of My work counts.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Counts {
    /// Slides waiting for the person's decision sheet.
    pub to_review: usize,
    /// Slides someone asked a second look at.
    pub second_look: usize,
    /// Slides still waiting for the PHI check.
    pub waiting: usize,
    /// Slides signed off.
    pub done: usize,
    /// Cases with anything left to do.
    pub open_cases: usize,
}

/// A person's whole list, as the start screen and `GET /api/v1/my-work`
/// give it: open cases first (second looks, then the most left to do),
/// finished ones after.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MyWork {
    pub login: String,
    pub counts: Counts,
    pub items: Vec<WorkItem>,
}

/// The cases of `rows` assigned to `login`, as work items.
pub fn my_items(
    login: &str,
    wf: &Workflow,
    project_name: &str,
    rows: Vec<CaseRow>,
) -> Vec<WorkItem> {
    rows.into_iter()
        .filter(|r| r.assignee.as_deref() == Some(login))
        .map(|case| WorkItem {
            project: wf.project.clone(),
            project_name: project_name.to_owned(),
            workflow: wf.id.clone(),
            workflow_name: wf.name.clone(),
            due: wf.due.clone(),
            protocol: wf.protocol.clone(),
            case,
        })
        .collect()
}

/// Gather items into a list: counted, open cases first.
pub fn my_work(login: &str, mut items: Vec<WorkItem>) -> MyWork {
    let mut counts = Counts::default();
    for i in &items {
        let c = &i.case.counts;
        let n = |s| c.get(&s).copied().unwrap_or(0);
        counts.to_review += n(Stage::Review);
        counts.second_look += n(Stage::SecondLook);
        counts.waiting += n(Stage::Check);
        counts.done += n(Stage::SignedOff);
        if i.case.stage != Stage::SignedOff {
            counts.open_cases += 1;
        }
    }
    let rank = |i: &WorkItem| match i.case.stage {
        Stage::SecondLook => 0,
        Stage::Review => 1,
        Stage::Check => 2,
        Stage::SignedOff => 3,
    };
    items.sort_by(|a, b| {
        rank(a)
            .cmp(&rank(b))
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
    }
}

/// The implicit workflow of a desktop project: the person at the desk is
/// the only reviewer. Only cases with a slide the PHI check has seen, or
/// that is tagged for review, count (with all their slides): a library of
/// slides nobody has checked is not work.
pub fn local_items(
    login: &str,
    project: &str,
    project_name: &str,
    slides: &[Slide],
) -> Vec<WorkItem> {
    let wf = Workflow {
        id: String::new(),
        project: project.to_owned(),
        kind: KIND_PHI_REVIEW.to_owned(),
        name: "PHI review".into(),
        protocol: String::new(),
        due: None,
        reviewers: vec![login.to_owned()],
        cases: None,
        created_by: String::new(),
        created_at: String::new(),
    };
    // Cases with a slide the check has seen or that is tagged for review,
    // with all their slides.
    let wanted: Vec<String> = slides
        .iter()
        .filter(|s| {
            slide_stage(s) != Stage::Check || s.tags.iter().any(|t| t == review::DEFAULT_TAG)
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
    my_items(
        login,
        &wf,
        project_name,
        case_rows(&wf, slides, &[], Some(login)),
    )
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
            project: "p".into(),
            kind: KIND_PHI_REVIEW.into(),
            name: "PHI review".into(),
            protocol: String::new(),
            due: None,
            reviewers: vec!["ann".into(), "bob".into()],
            cases: None,
            created_by: "owner".into(),
            created_at: String::new(),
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
            }
        );
        let v = serde_json::to_value(&w.items[0]).unwrap();
        assert_eq!(v["case"], "C");
        assert_eq!(v["stage"], "second_look");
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
        let items = local_items("me", "lib-p", "Library project", &slides);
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
    fn workflow_checks_its_fields() {
        let mut w = wf();
        w.reviewers = vec![" ann ".into(), "ann".into(), "".into()];
        w.due = Some("2027-01-31".into());
        w.normalise().unwrap();
        assert_eq!(w.reviewers, ["ann"]);
        w.due = Some("next week".into());
        assert!(w.normalise().is_err());
        w.due = None;
        w.kind = "qc".into();
        assert!(w.normalise().is_err());
    }
}
