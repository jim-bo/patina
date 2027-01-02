//! Workflow review mode: working through the cases a workflow hands a
//! person, one after another, without leaving the slide.
//!
//! The reviewer enters it from My work (Continue, Check) or with
//! `work.enter`. While it lasts a case bar stays across the top of the
//! window: the workflow's name, one mark per case coloured by stage (the
//! open case outlined), "case 3 of 10", counts by stage and a progress bar,
//! the open case's slides, and a way back to My work. Clicking a case opens
//! it in place, in another project if need be. After a sign-off, a send
//! for a second look or a second check, the next slide that needs the
//! person opens by itself: the case's next slide, then the next case.
//!
//! This module holds the mode's state and the rules for where to go next,
//! kept apart from the viewer so they can be tested on their own, and
//! draws the bar and the end-of-workflow summary. The viewer's side (opening
//! slides, refreshing My work) is in `viewer/work_mode.rs`; the commands are
//! the `work.*` ones in `work_cmds.rs`. See `docs/review-mode.md`.

use egui::{Color32, RichText, Ui};
use patina_api::{Value, json};
use patina_core::work::{CaseRow, MyWork, Role, SlideRow, Stage, WorkItem};

use crate::annotate::Edit;
use crate::theme::tokens;
use crate::work_ui::stage_colour;

/// One case in the bar: the same case can be someone's to review and
/// another person's to second-check, so the role is part of it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CaseKey {
    pub project: String,
    pub case: String,
    pub role: Role,
}

impl CaseKey {
    fn of(i: &WorkItem) -> Self {
        Self {
            project: i.project.clone(),
            case: i.case.case.clone(),
            role: i.role,
        }
    }
}

/// What moving on after a sign-off did, so the bar can say it and offer a
/// way back.
#[derive(Debug, Clone, PartialEq)]
pub struct Moved {
    pub text: String,
    /// The slide left behind: (project, slide id, slide name).
    pub from: (String, String, String),
}

/// One case of the mode, as last read: `gone` once the store stopped
/// listing it (a second check confirmed, a case taken back).
#[derive(Debug, Clone)]
pub struct Entry {
    pub key: CaseKey,
    pub item: WorkItem,
    pub gone: bool,
}

/// The review mode while it lasts.
#[derive(Debug, Clone)]
pub struct ReviewMode {
    /// The server's URL, or `None` for this computer's library.
    pub server: Option<String>,
    /// The workflow's id; `None` takes every case on the store (a library's
    /// projects each have their own implicit PHI review).
    pub workflow: Option<String>,
    pub name: String,
    pub protocol: String,
    pub login: String,
    /// The cases in the bar's order, fixed when the mode starts (or the
    /// person changes it) so marks do not jump about as stages change;
    /// cases handed out later go last.
    pub cases: Vec<Entry>,
    /// Slides that have been on the person's screen, as (project, slide):
    /// opened, or shown in the case view. Approving a case needs them all.
    pub seen: std::collections::HashSet<(String, String)>,
    /// Riskiest first, rather than by project and case.
    pub risk_first: bool,
    pub moved: Option<Moved>,
    /// What the last action said, for the bar ("Signed off … · opened …").
    pub message: Option<String>,
    /// The slides that line calls signed off, as (project, slide). Once one
    /// of them isn't, the line goes.
    signed: Vec<(String, String)>,
    /// The end-of-workflow summary is showing.
    pub summary_open: bool,
}

/// Does this slide still need the person, in this role? A second look is
/// the reviewer's too, but comes after the first pass ([`first_pass`]). A
/// check made under older rules is the reviewer's to check again (Check
/// again on the sheet), and so is a first check that only they can start; a
/// slide waiting for a server's check is not.
pub fn needs_me(role: Role, s: &SlideRow) -> bool {
    match role {
        Role::Review => {
            s.stale
                || s.unchecked
                || matches!(s.stage, Stage::Review | Stage::SentBack | Stage::SecondLook)
        }
        Role::SecondCheck => s.stage == Stage::SecondCheck,
    }
}

/// Does the slide need the person on the first pass: everything but a
/// second look, which waits until the rest is done.
pub fn first_pass(role: Role, s: &SlideRow) -> bool {
    needs_me(role, s) && s.stage != Stage::SecondLook
}

/// Is the case finished, as far as the person is concerned? Every slide
/// signed off (or waiting only for someone else's second check).
pub fn case_done(e: &Entry) -> bool {
    if e.gone {
        return true;
    }
    match e.key.role {
        Role::Review => e
            .item
            .case
            .slides
            .iter()
            .all(|s| matches!(s.stage, Stage::SignedOff | Stage::SecondCheck)),
        Role::SecondCheck => !e
            .item
            .case
            .slides
            .iter()
            .any(|s| s.stage == Stage::SecondCheck),
    }
}

/// The colour a case's mark is drawn in.
pub fn case_colour(e: &Entry) -> Color32 {
    if case_done(e) {
        return tokens::SUCCESS;
    }
    match e.key.role {
        Role::SecondCheck => tokens::TEXT_SECONDARY,
        Role::Review => stage_colour(e.item.case.stage),
    }
}

/// A case's stage in words, for the bar's tooltips.
fn case_label(e: &Entry) -> String {
    if e.gone {
        return "Done".into();
    }
    let c = &e.item.case;
    match e.key.role {
        Role::SecondCheck => format!(
            "Second check for {}",
            c.assignee.as_deref().unwrap_or("a reviewer")
        ),
        Role::Review if case_done(e) && e.item.template.is_empty() => "Signed off".into(),
        Role::Review if case_done(e) => "Done".into(),
        Role::Review => crate::work_ui::stage_label(&e.item, c.stage).to_owned(),
    }
}

impl ReviewMode {
    /// Are all the mode's cases PHI review ones? Its words are the
    /// decision sheet's then (sign off, PHI check); other workflows' cases
    /// are checked and done.
    pub fn phi(&self) -> bool {
        self.cases.iter().all(|e| e.item.template.is_empty())
    }

    /// A mode over `work`'s cases (those of `workflow` when given).
    pub fn new(
        server: Option<&str>,
        workflow: Option<&str>,
        work: &MyWork,
        local_name: &str,
    ) -> Self {
        let items: Vec<&WorkItem> = work
            .items
            .iter()
            .filter(|i| workflow.is_none_or(|w| i.workflow == w))
            .collect();
        let first = items.first();
        let name = match (workflow, first) {
            (Some(_), Some(i)) => i.workflow_name.clone(),
            (None, _) if server.is_none() => local_name.to_owned(),
            _ => "My work".to_owned(),
        };
        let protocol = match workflow {
            Some(_) => first.map(|i| i.protocol.clone()).unwrap_or_default(),
            None => String::new(),
        };
        let mut m = Self {
            server: server.map(str::to_owned),
            workflow: workflow.map(str::to_owned),
            name,
            protocol,
            login: work.login.clone(),
            cases: Vec::new(),
            risk_first: false,
            seen: std::collections::HashSet::new(),
            moved: None,
            message: None,
            signed: Vec::new(),
            summary_open: false,
        };
        m.cases = items
            .into_iter()
            .map(|i| Entry {
                key: CaseKey::of(i),
                item: i.clone(),
                gone: false,
            })
            .collect();
        m.order(false);
        m
    }

    /// Put the cases in the bar's order: by project, then case, so it reads
    /// like a list; or the riskiest first. Second checks come after the
    /// person's own cases either way.
    pub fn order(&mut self, risk_first: bool) {
        self.risk_first = risk_first;
        self.cases.sort_by(|a, b| {
            let (x, y) = (&a.item, &b.item);
            let risk = |i: &WorkItem| match (risk_first, i.case.risk) {
                (false, _) => (false, None),
                // No PHI risk to go by: after those with one.
                (true, r) => (r.is_none(), r),
            };
            (x.role == Role::SecondCheck)
                .cmp(&(y.role == Role::SecondCheck))
                .then_with(|| risk(x).cmp(&risk(y)))
                .then_with(|| x.project_name.cmp(&y.project_name))
                .then_with(|| x.case.case.cmp(&y.case.case))
        });
    }

    /// Take in a fresh read of My work: known cases are updated in place,
    /// new ones go last, ones no longer listed are kept as done.
    pub fn update(&mut self, work: &MyWork) {
        let items: Vec<&WorkItem> = work
            .items
            .iter()
            .filter(|i| self.workflow.as_deref().is_none_or(|w| i.workflow == w))
            .collect();
        let mut fresh: std::collections::HashMap<CaseKey, &WorkItem> =
            std::collections::HashMap::with_capacity(items.len());
        for i in &items {
            fresh.entry(CaseKey::of(i)).or_insert(i);
        }
        for e in &mut self.cases {
            match fresh.get(&e.key) {
                Some(i) => {
                    e.item = (*i).clone();
                    e.gone = false;
                }
                None => e.gone = true,
            }
        }
        for e in &self.cases {
            fresh.remove(&e.key);
        }
        // What is left is new.
        for i in items {
            if let Some(i) = fresh.remove(&CaseKey::of(i)) {
                self.cases.push(Entry {
                    key: CaseKey::of(i),
                    item: i.clone(),
                    gone: false,
                });
            }
        }
        // A sign-off ends when an answer changes or someone withdraws it.
        if self.signed.iter().any(|(p, s)| !self.signed_off(p, s)) {
            self.say_nothing();
        }
    }

    /// Forget what the last action said.
    pub fn say_nothing(&mut self) {
        self.moved = None;
        self.message = None;
        self.signed.clear();
    }

    /// The line in the bar is about these slides of `project`. Those that
    /// are signed off now have to stay so for the line to stay.
    pub fn said_of(&mut self, project: &str, slides: &[String]) {
        let pairs = slides.iter().map(|s| (project.to_owned(), s.clone()));
        self.signed = pairs.filter(|(p, s)| self.signed_off(p, s)).collect();
    }

    /// Whether the slide is signed off (waiting for a second check or not),
    /// as its review has it, or the second check where that is the person's.
    fn signed_off(&self, project: &str, slide: &str) -> bool {
        self.position(project, slide).is_some_and(|i| {
            let row = self.cases[i]
                .item
                .case
                .slides
                .iter()
                .find(|s| s.id == slide);
            row.is_some_and(|s| matches!(s.stage, Stage::SecondCheck | Stage::SignedOff))
        })
    }

    /// The case holding the open slide, by its place in the bar. A case the
    /// person reviews wins over one they second-check.
    pub fn position(&self, project: &str, slide: &str) -> Option<usize> {
        let has = |e: &Entry| {
            e.key.project == project && e.item.case.slides.iter().any(|s| s.id == slide)
        };
        self.cases
            .iter()
            .position(|e| has(e) && e.key.role == Role::Review)
            .or_else(|| self.cases.iter().position(has))
    }

    /// Where to open a case: the first slide that needs the person, else
    /// the first slide.
    pub fn case_target(&self, i: usize) -> Option<(String, String)> {
        let e = self.cases.get(i)?;
        let c: &CaseRow = &e.item.case;
        let s = c
            .slides
            .iter()
            .find(|s| first_pass(e.key.role, s))
            .or_else(|| c.slides.iter().find(|s| needs_me(e.key.role, s)))
            .or(c.slides.first())?;
        Some((e.key.project.clone(), s.id.clone()))
    }

    /// The next slide that needs the person after `slide` (in `project`):
    /// the case's later slides, then its earlier ones, then the following
    /// cases in bar order, wrapping round; first the slides to review,
    /// then, once none is left, the second looks. `slide` itself is never
    /// the answer.
    pub fn next_after(&self, project: &str, slide: &str) -> Option<(usize, String)> {
        self.next_where(project, slide, first_pass)
            .or_else(|| self.next_where(project, slide, needs_me))
    }

    fn next_where(
        &self,
        project: &str,
        slide: &str,
        needs_me: fn(Role, &SlideRow) -> bool,
    ) -> Option<(usize, String)> {
        let n = self.cases.len();
        if n == 0 {
            return None;
        }
        let here = self.position(project, slide);
        if let Some(i) = here {
            let e = &self.cases[i];
            let slides = &e.item.case.slides;
            let at = slides.iter().position(|s| s.id == slide).unwrap_or(0);
            let k = slides.len();
            for d in 1..k {
                let s = &slides[(at + d) % k];
                if needs_me(e.key.role, s) {
                    return Some((i, s.id.clone()));
                }
            }
        }
        let start = here.map_or(0, |i| i + 1);
        for d in 0..n {
            let i = (start + d) % n;
            if Some(i) == here {
                continue;
            }
            let e = &self.cases[i];
            if e.gone {
                continue;
            }
            if let Some(s) = e
                .item
                .case
                .slides
                .iter()
                .find(|s| needs_me(e.key.role, s) && s.id != slide)
            {
                return Some((i, s.id.clone()));
            }
        }
        None
    }

    /// Slides of `e` not signed off yet that have not been on screen.
    pub fn unseen(&self, e: &Entry) -> usize {
        e.item
            .case
            .slides
            .iter()
            .filter(|s| !matches!(s.stage, Stage::SignedOff | Stage::SecondCheck))
            .filter(|s| !self.seen.contains(&(e.key.project.clone(), s.id.clone())))
            .count()
    }

    /// The person's own case `case` of `project`, else the one they check.
    pub fn entry(&self, project: &str, case: &str) -> Option<&Entry> {
        self.cases
            .iter()
            .filter(|e| e.key.project == project && e.key.case == case)
            .min_by_key(|e| e.key.role == Role::SecondCheck)
    }

    /// Nothing is left for the person: no slide needs them, second looks
    /// included. A slide waiting for the PHI check or for someone else's
    /// second check is not theirs to do now.
    pub fn finished(&self) -> bool {
        !self
            .cases
            .iter()
            .any(|e| !e.gone && e.item.case.slides.iter().any(|s| needs_me(e.key.role, s)))
    }

    /// Slides per stage across the mode's cases, as the bar counts them.
    pub fn counts(&self) -> Value {
        let (mut review, mut sent_back, mut second_look, mut to_check) = (0, 0, 0, 0);
        let (mut waiting, mut signed_off, mut checking, mut stale) = (0, 0, 0, 0);
        let mut unchecked = 0;
        for e in &self.cases {
            for s in &e.item.case.slides {
                match (e.key.role, s.stage) {
                    (Role::SecondCheck, Stage::SecondCheck) if !e.gone => to_check += 1,
                    (Role::SecondCheck, _) => {}
                    (_, Stage::Check) if s.stale => stale += 1,
                    (_, Stage::Check) if s.unchecked => unchecked += 1,
                    (_, Stage::Review) => review += 1,
                    (_, Stage::SentBack) => sent_back += 1,
                    (_, Stage::SecondLook) => second_look += 1,
                    (_, Stage::Check) => waiting += 1,
                    (_, Stage::SecondCheck) => checking += 1,
                    // De-identified copies ride along in their original's case only to have
                    // their blackouts second-checked; once confirmed they are not an extra
                    // signed-off slide.
                    (_, Stage::SignedOff) if !s.is_copy => signed_off += 1,
                    (_, Stage::SignedOff) => {}
                }
            }
        }
        json!({
            "to_review": review,
            "sent_back": sent_back,
            "second_look": second_look,
            "to_second_check": to_check,
            "waiting_for_check": waiting,
            "check_again": stale,
            "not_checked": unchecked,
            "waiting_for_second_check": checking,
            "signed_off": signed_off,
        })
    }

    /// The end-of-workflow summary: what happened to the person's slides.
    pub fn summary(&self) -> Value {
        let mine = || {
            self.cases
                .iter()
                .filter(|e| e.key.role == Role::Review)
                .flat_map(|e| &e.item.case.slides)
        };
        // De-identified copies that stayed in the case for blackout second-checking
        // are not separate slides to count as signed off or de-identified as they stand.
        let originals = || mine().filter(|s| !s.is_copy);
        let signed = |s: &&SlideRow| matches!(s.stage, Stage::SignedOff | Stage::SecondCheck);
        json!({
            "workflow": self.name,
            "cases": self.cases.iter().filter(|e| e.key.role == Role::Review).count(),
            "slides": originals().count(),
            "signed_off": originals().filter(signed).count(),
            "contains_phi": originals()
                .filter(|s| signed(s) && s.outcome.as_deref() == Some("contains_phi") && !s.copy_made)
                .count(),
            "copied": originals()
                .filter(|s| signed(s) && s.outcome.as_deref() == Some("contains_phi") && s.copy_made)
                .count(),
            "deidentified": originals()
                .filter(|s| signed(s) && s.outcome.as_deref() == Some("deidentified"))
                .count(),
            "second_looks": originals().filter(|s| s.stage == Stage::SecondLook).count(),
            "sent_back": mine().filter(|s| s.stage == Stage::SentBack).count(),
            "waiting_for_check": originals().filter(|s| s.stage == Stage::Check && !s.stale && !s.unchecked).count(),
            "not_checked": originals().filter(|s| s.unchecked).count(),
            "check_again": originals().filter(|s| s.stale).count(),
            "second_checks": self.cases.iter().filter(|e| e.key.role == Role::SecondCheck).count(),
            "finished": self.finished(),
        })
    }

    /// The mode as `work.position` returns it, with the open slide.
    pub fn to_json(&self, open: Option<(&str, &str)>, auto_advance: bool) -> Value {
        let at = open.and_then(|(p, s)| self.position(p, s));
        let done = self.cases.iter().filter(|e| case_done(e)).count();
        let total = self.cases.len();
        let cases: Vec<Value> = self
            .cases
            .iter()
            .enumerate()
            .map(|(i, e)| {
                json!({
                    "case": e.key.case,
                    "project": e.key.project,
                    "project_name": e.item.project_name,
                    "role": e.key.role,
                    "stage": if e.gone { "done" } else { e.item.case.stage.id() },
                    "done": e.item.case.done,
                    "total": e.item.case.total,
                    "finished": case_done(e),
                    "current": Some(i) == at,
                })
            })
            .collect();
        let current = at.map(|i| {
            let e = &self.cases[i];
            json!({
                "index": i + 1,
                "of": total,
                "case": e.key.case,
                "project": e.key.project,
                "project_name": e.item.project_name,
                "role": e.key.role,
                "tier": e.item.case.tier,
                "risk": e.item.case.risk,
                "triage_summary": e.item.case.triage_summary,
                "slides": e.item.case.slides.iter().map(|s| json!({
                    "id": s.id,
                    "name": s.name,
                    "stage": s.stage,
                    "tier": s.tier,
                    "outcome": s.outcome,
                    "open": open.is_some_and(|(_, o)| o == s.id),
                    "needs_me": needs_me(e.key.role, s),
                })).collect::<Vec<_>>(),
            })
        });
        json!({
            "active": true,
            "server": self.server,
            "workflow": self.workflow,
            "name": self.name,
            "login": self.login,
            "protocol": self.protocol,
            "current": current,
            "cases": cases,
            "counts": self.counts(),
            "cases_done": done,
            "cases_total": total,
            "progress": if total == 0 { 1.0 } else { done as f64 / total as f64 },
            "finished": self.finished(),
            "auto_advance": auto_advance,
            "risk_first": self.risk_first,
            "message": self.message,
            "moved": self.moved.as_ref().map(|m| json!({
                "text": m.text,
                "from": {"project": m.from.0, "slide": m.from.1, "name": m.from.2},
            })),
        })
    }
}

/// The case bar, along the top of the window while the mode lasts. Every
/// control pushes a `work.*` command.
/// The open slide's agent findings waiting for review, for the case bar.
pub struct OpenFinding {
    pub id: String,
    pub pin: Option<usize>,
    pub text: String,
    pub rect: Option<[f64; 4]>,
}

/// What agents left on the open slide (Phase 15): findings to review and
/// how many questions wait.
#[derive(Default)]
pub struct AgentNotes {
    pub findings: Vec<OpenFinding>,
    pub questions: usize,
}

impl AgentNotes {
    pub fn of(set: &patina_core::notes::NoteSet) -> Self {
        AgentNotes {
            findings: set
                .notes
                .iter()
                .filter(|n| n.proposed())
                .map(|n| OpenFinding {
                    id: n.id.clone(),
                    pin: set.pin_of(&n.id),
                    text: n.text.clone(),
                    rect: n.anchor.as_ref().map(|a| a.rect()),
                })
                .collect(),
            questions: set.tally().questions,
        }
    }
}

/// Agent findings in the case bar: a button that lists them with Show,
/// Accept and Reject, so a reviewer decides them while stepping through.
fn agent_notes(ui: &mut Ui, notes: &AgentNotes, pending: &mut Vec<Edit>) {
    if notes.findings.is_empty() && notes.questions == 0 {
        return;
    }
    let tally = patina_core::notes::Tally {
        proposed: notes.findings.len(),
        questions: notes.questions,
        ..Default::default()
    };
    let label = RichText::new(format!("AI: {}", tally.describe()))
        .small()
        .strong()
        .color(AGENT_NOTES);
    ui.menu_button(label, |ui| {
        ui.set_max_width(380.0);
        for f in &notes.findings {
            ui.horizontal_wrapped(|ui| {
                if let Some(p) = f.pin {
                    ui.label(RichText::new(format!("{p}.")).strong());
                }
                ui.label(patina_core::review_triage::shorten(&f.text, 80));
            });
            ui.horizontal(|ui| {
                if let Some(r) = f.rect
                    && ui.small_button("Show").clicked()
                {
                    pending.push(("view.set", json!({ "region": r })));
                }
                if ui.small_button("Accept").clicked() {
                    pending.push(("notes.review", json!({ "id": f.id, "decision": "accept" })));
                }
                if ui.small_button("Reject").clicked() {
                    pending.push(("notes.review", json!({ "id": f.id, "decision": "reject" })));
                }
            });
            ui.separator();
        }
        if ui.button("Open the Notes panel").clicked() {
            pending.push(("notes.panel", json!({ "open": true })));
            ui.close();
        }
    })
    .response
    .on_hover_text(
        "An agent's findings on this slide wait for your review. Suggestions only; you decide.",
    );
    ui.add_space(10.0);
}

const AGENT_NOTES: egui::Color32 = egui::Color32::from_rgb(0xb8, 0x92, 0xff);

/// The least room for the bar's names beside its buttons. With less they
/// have a line of their own.
const NAMES_WIDTH: f32 = 240.0;

/// What is reviewed: the workflow, the case and its project, each cut short
/// where there is no room for it, with the whole name on hover.
fn names(ui: &mut Ui, m: &ReviewMode, at: Option<usize>) {
    let total = m.cases.len();
    let cut = |ui: &mut Ui, text: RichText, share: f32| {
        let room = ui.available_width() * share;
        ui.scope(|ui| {
            ui.set_max_width(room);
            ui.add(egui::Label::new(text).truncate());
        });
    };
    let title = RichText::new(&m.name).strong().size(tokens::HEADING_SIZE);
    cut(ui, title, 0.4);
    let Some(i) = at else {
        let none = format!("{total} cases · the open slide is not one of them");
        cut(ui, RichText::new(none).weak(), 1.0);
        return;
    };
    let e = &m.cases[i];
    ui.label(format!("Case {} of {total}", i + 1));
    let project = m.workflow.is_none() || e.key.role == Role::SecondCheck;
    let case = RichText::new(&e.key.case).strong().color(tokens::ACCENT);
    cut(ui, case, if project { 0.6 } else { 1.0 });
    if project {
        let name = match e.key.role {
            Role::SecondCheck => format!("{} · second check", e.item.project_name),
            Role::Review => e.item.project_name.clone(),
        };
        cut(ui, RichText::new(name).weak(), 1.0);
    }
}

/// The case bar's buttons, from left to right.
#[derive(Clone, Copy)]
enum BarButton {
    CaseView,
    Approve,
    Previous,
    Next,
    Summary,
    Leave,
}

impl BarButton {
    const ALL: [Self; 6] = [
        Self::CaseView,
        Self::Approve,
        Self::Previous,
        Self::Next,
        Self::Summary,
        Self::Leave,
    ];
}

/// One button of the bar, where it applies. Returns the width it takes, with
/// the space beside it.
fn bar_button(
    ui: &mut Ui,
    which: BarButton,
    m: &ReviewMode,
    at: Option<usize>,
    case_view: bool,
    pending: &mut Vec<Edit>,
) -> f32 {
    let many = m.cases.len() > 1;
    let r = match which {
        BarButton::CaseView => {
            if at.is_none() {
                return 0.0;
            }
            let mut grid = case_view;
            let r = ui
                .toggle_value(&mut grid, "Case view")
                .on_hover_text(format!(
                    "Every slide of the case on one screen ({})",
                    shortcut(ui, GRID_KEY)
                ));
            if r.changed() {
                pending.push(("work.case-view", json!({ "show": grid })));
            }
            r
        }
        BarButton::Approve => {
            let own = at
                .map(|i| &m.cases[i])
                .filter(|e| e.key.role == Role::Review && e.item.template.is_empty());
            let Some(e) = own else { return 0.0 };
            let b = egui::Button::new("Approve case").shortcut_text(shortcut(ui, APPROVE_KEY));
            let r = ui
                .add_enabled(!case_done(e), b)
                .on_hover_text("Sign off every slide of this case as it stands, taking the suggested answers as yours, then open the next case. Nothing is signed off if any slide still needs an answer, a second look or something removed, was flagged by an agent, or has not been on screen yet.");
            if r.clicked() {
                pending.push(("work.approve-case", json!({})));
            }
            r
        }
        BarButton::Previous => {
            let b = egui::Button::new("‹ Previous").shortcut_text(shortcut(ui, egui::Key::ArrowUp));
            let r = ui.add_enabled(many, b);
            if r.clicked() {
                pending.push(("work.previous-case", json!({})));
            }
            r
        }
        BarButton::Next => {
            let b =
                egui::Button::new("Next case ›").shortcut_text(shortcut(ui, egui::Key::ArrowDown));
            let r = ui.add_enabled(many, b);
            if r.clicked() {
                pending.push(("work.next-case", json!({})));
            }
            r
        }
        BarButton::Summary => {
            let r = ui
                .button("Summary")
                .on_hover_text("What has been done so far");
            if r.clicked() {
                pending.push(("work.summary", json!({ "show": true })));
            }
            r
        }
        BarButton::Leave => {
            let r = ui
                .button("Back to My work")
                .on_hover_text("Leave review mode and show My work, refreshed");
            if r.clicked() {
                pending.push(("work.leave", json!({})));
            }
            r
        }
    };
    r.rect.width() + ui.spacing().item_spacing.x
}

pub fn bar(
    ui: &mut Ui,
    m: &ReviewMode,
    open: Option<(&str, &str)>,
    auto_advance: bool,
    case_view: bool,
    notes: &AgentNotes,
    pending: &mut Vec<Edit>,
) {
    let at = open.and_then(|(p, s)| m.position(p, s));
    let total = m.cases.len();
    let done = m.cases.iter().filter(|e| case_done(e)).count();
    ui.add_space(3.0);
    // The buttons' width doesn't depend on where they go, so the frame
    // before says whether they fit in one row.
    let id = egui::Id::unique("case-bar-buttons");
    let last: f32 = ui.data(|d| d.get_temp(id)).unwrap_or(0.0);
    let mut width = 0.0;
    if last > ui.available_width() {
        ui.horizontal(|ui| names(ui, m, at));
        ui.horizontal_wrapped(|ui| {
            for b in BarButton::ALL {
                width += bar_button(ui, b, m, at, case_view, pending);
            }
        });
    } else {
        let mut named = true;
        ui.horizontal(|ui| {
            // The buttons first: the names get the room they leave.
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                for b in BarButton::ALL.into_iter().rev() {
                    width += bar_button(ui, b, m, at, case_view, pending);
                }
                ui.add_space(8.0);
                named = ui.available_width() >= NAMES_WIDTH;
                if named {
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        names(ui, m, at);
                    });
                }
            });
        });
        if !named {
            ui.horizontal(|ui| names(ui, m, at));
        }
    }
    if (width - last).abs() > 0.5 {
        ui.data_mut(|d| d.insert_temp(id, width));
        ui.ctx().request_repaint();
    }
    // One mark per case, the open one outlined; the counts and progress.
    ui.horizontal_wrapped(|ui| {
        let w = (total as f32 * 22.0).min(ui.available_width() * 0.55);
        egui::ScrollArea::horizontal()
            .id_salt("case-bar-marks")
            // A click that moves a pixel must still open the case.
            .scroll_source(egui::containers::scroll_area::ScrollSource {
                drag: egui::containers::scroll_area::DragScroll::Never,
                ..egui::containers::scroll_area::ScrollSource::ALL
            })
            .max_width(w.max(60.0))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    for (i, e) in m.cases.iter().enumerate() {
                        if mark(ui, e, Some(i) == at, i).clicked() {
                            pending.push((
                                "work.open-case",
                                json!({ "case": e.key.case, "project": e.key.project, "role": e.key.role }),
                            ));
                        }
                    }
                });
            });
        ui.add_space(8.0);
        let c = m.counts();
        let n = |k: &str| c[k].as_u64().unwrap_or(0);
        let chip = |ui: &mut Ui, v: u64, label: &str, colour: Color32| {
            if v > 0 {
                ui.label(RichText::new(format!("{v} {label}")).small().color(colour));
            }
        };
        chip(ui, n("to_review") + n("sent_back"), "to review", tokens::ACCENT);
        chip(ui, n("second_look"), "second look", tokens::WARNING);
        chip(ui, n("to_second_check") + n("waiting_for_second_check"), "second check", tokens::TEXT_SECONDARY);
        chip(ui, n("check_again"), "to check again", tokens::WARNING);
        chip(ui, n("not_checked"), "not checked for PHI", tokens::WARNING);
        let phi = m.phi();
        chip(
            ui,
            n("waiting_for_check"),
            if phi {
                "waiting for the check"
            } else {
                "waiting for automatic steps"
            },
            tokens::TEXT_WEAK,
        );
        chip(ui, n("signed_off"), if phi { "signed off" } else { "done" }, tokens::SUCCESS);
        let mut on = auto_advance;
        let (label, hover) = if m.phi() {
            (
                "Move on after sign-off",
                "After Sign off or Send for a second look, open the next slide that needs you",
            )
        } else {
            (
                "Move on when done",
                "After you save a slide's check, open the next slide that needs you",
            )
        };
        if ui.checkbox(&mut on, label).on_hover_text(hover).changed() {
            pending.push(("work.auto-advance", json!({ "on": on })));
        }
        // Only worth offering when the cases differ in risk.
        let mut risks = m.cases.iter().filter_map(|e| e.item.case.risk);
        let first = risks.next();
        if m.risk_first || risks.any(|r| Some(r) != first) {
            let mut on = m.risk_first;
            if ui
                .checkbox(&mut on, "Riskiest first")
                .on_hover_text("Order the cases by what the PHI check and an agent's triage saw, riskiest first. Off, by project and case")
                .changed()
            {
                pending.push(("work.risk-first", json!({ "on": on })));
            }
        }
        let frac = if total == 0 { 1.0 } else { done as f32 / total as f32 };
        ui.add(
            egui::ProgressBar::new(frac)
                .desired_width(ui.available_width().clamp(80.0, 220.0))
                .text(format!("{done} of {total} cases done")),
        );
    });
    // The open case's slides, and what moving on just did.
    ui.horizontal_wrapped(|ui| {
        // Always this tall, so the slide below does not shift as the
        // line comes and goes.
        ui.set_min_height(20.0);
        if let Some(i) = at {
            let e = &m.cases[i];
            agent_notes(ui, notes, pending);
            if let Some(t) = e.item.case.tier {
                ui.label(
                    RichText::new(format!("Agent: {}", t.label()))
                        .small()
                        .strong()
                        .color(tier_colour(t)),
                )
                .on_hover_text(
                    "How risky an agent's triage found this case: the riskiest of its slides. A suggestion only; you decide.",
                );
                if let Some(s) = &e.item.case.triage_summary {
                    // One line, so a long summary doesn't push the slide
                    // down; the rest is on hover.
                    let short = patina_core::review_triage::shorten(s, SUMMARY_CHARS);
                    let l = ui.label(RichText::new(&short).small());
                    if short != *s {
                        l.on_hover_text(s);
                    }
                }
                ui.add_space(10.0);
            }
            // The case view has a tile for each.
            if e.item.case.slides.len() > 1 && !case_view {
                ui.weak("Slides:");
                for s in &e.item.case.slides {
                    let here = open.is_some_and(|(_, o)| o == s.id);
                    let text = RichText::new(&s.name).small().color(stage_colour(s.stage));
                    let r = ui
                        .selectable_label(here, text)
                        .on_hover_text(match s.tier {
                            Some(t) => format!("{} · agent: {}", s.stage.label(), t.label()),
                            None => s.stage.label().to_owned(),
                        });
                    if r.clicked() && !here {
                        pending.push((
                            "work.open-case",
                            json!({ "case": e.key.case, "project": e.key.project, "role": e.key.role, "slide": s.id }),
                        ));
                    }
                }
                ui.add_space(10.0);
            }
        }
        if let Some(mv) = &m.moved {
            ui.label(RichText::new(&mv.text).small().color(tokens::SUCCESS));
            if ui
                .small_button(format!("Stay on {}", mv.from.2))
                .on_hover_text("Go back to the slide you just finished")
                .clicked()
            {
                pending.push(("work.stay", json!({})));
            }
        } else if let Some(msg) = &m.message {
            ui.label(RichText::new(msg).small().color(tokens::TEXT_SECONDARY));
        }
    });
    ui.add_space(2.0);
}

/// An agent's tier, in the colour it shows in.
pub fn tier_colour(t: patina_core::review_triage::Tier) -> Color32 {
    use patina_core::review_triage::Tier;
    match t {
        Tier::None => tokens::TEXT_SECONDARY,
        Tier::Pen => tokens::ACCENT,
        Tier::Look => tokens::WARNING,
        Tier::Text => tokens::ERROR,
    }
}

/// A case shortcut as this platform writes it (⌥↓ on a Mac).
fn shortcut(ui: &Ui, key: egui::Key) -> String {
    ui.ctx()
        .format_shortcut(&egui::KeyboardShortcut::new(CASE_MODIFIERS, key))
}

/// The modifier for moving between cases and slides: Alt (Option on a
/// Mac), as for the review queue.
pub const CASE_MODIFIERS: egui::Modifiers = egui::Modifiers::ALT;

/// Most of an agent's line on a case that the bar shows.
pub const SUMMARY_CHARS: usize = 90;

/// Approves the open case, with [`CASE_MODIFIERS`].
pub const APPROVE_KEY: egui::Key = egui::Key::Enter;

/// Shows the open case's slides together, or goes back to the slide, with
/// [`CASE_MODIFIERS`].
pub const GRID_KEY: egui::Key = egui::Key::G;

/// One case's mark: a small square in its stage's colour, outlined when
/// it is the open case. Labelled with the case name for screen readers
/// and tests.
fn mark(ui: &mut Ui, e: &Entry, current: bool, i: usize) -> egui::Response {
    let size = egui::vec2(18.0, 18.0);
    let (rect, r) = ui.allocate_exact_size(size, egui::Sense::click());
    let p = ui.painter_at(rect.expand(2.0));
    let fill = case_colour(e);
    let inner = rect.shrink(3.0);
    if case_done(e) {
        p.rect_filled(inner, 3.0, fill);
    } else {
        p.rect_filled(inner, 3.0, fill.gamma_multiply(0.35));
        p.rect_stroke(
            inner,
            3.0,
            egui::Stroke::new(1.5, fill),
            egui::StrokeKind::Inside,
        );
    }
    if current {
        p.rect_stroke(
            rect,
            4.0,
            egui::Stroke::new(2.0, ui.visuals().strong_text_color()),
            egui::StrokeKind::Outside,
        );
    }
    let label = format!("Case {} {}: {}", i + 1, e.key.case, case_label(e));
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &label));
    r.on_hover_ui(|ui| {
        ui.strong(&e.key.case);
        ui.label(&e.item.project_name);
        ui.colored_label(case_colour(e), case_label(e));
        ui.weak(format!(
            "{} of {} slides {}",
            e.item.case.done,
            e.item.case.total,
            if e.item.template.is_empty() {
                "signed off"
            } else {
                "done"
            }
        ));
    })
}

/// The summary at the end (or when asked): what was signed off, sent for a
/// second look, found to contain PHI; a way back to My work.
pub fn summary_window(ctx: &egui::Context, m: &ReviewMode, pending: &mut Vec<Edit>) {
    if !m.summary_open {
        return;
    }
    let s = m.summary();
    let n = |k: &str| s[k].as_u64().unwrap_or(0);
    let finished = s["finished"].as_bool() == Some(true);
    // Closing it is its own command; leaving the mode closes it too, so
    // Back to My work sends only that.
    let mut close = crate::dialog::escape(ctx);
    let title = if finished {
        format!("{}: all done", m.name)
    } else {
        format!("{}: so far", m.name)
    };
    crate::dialog::window(title, ctx)
        .resizable(false)
        .show(ctx, |ui| {
            if finished {
                ui.label("Nothing is left for you to review in this workflow.");
                let waiting = n("second_looks") + n("waiting_for_check");
                if waiting > 0 {
                    ui.weak(format!(
                        "{waiting} slide{} still with a second look or waiting for {}.",
                        if waiting == 1 { " is" } else { "s are" },
                        if m.phi() {
                            "the PHI check"
                        } else {
                            "automatic steps"
                        }
                    ));
                }
            } else {
                ui.weak("Some cases still need you; the bar shows which.");
            }
            ui.add_space(6.0);
            egui::Grid::new("review-summary")
                .num_columns(2)
                .spacing([18.0, 4.0])
                .show(ui, |ui| {
                    let mut row = |label: &str, v: u64, colour: Color32| {
                        ui.label(label);
                        ui.label(RichText::new(v.to_string()).strong().color(colour));
                        ui.end_row();
                    };
                    row("Cases", n("cases"), tokens::TEXT_SECONDARY);
                    if !m.phi() {
                        row("Slides done", n("signed_off"), tokens::SUCCESS);
                        if n("sent_back") > 0 {
                            row("Sent back to you", n("sent_back"), tokens::WARNING);
                        }
                        if n("waiting_for_check") > 0 {
                            row(
                                "Waiting for automatic steps",
                                n("waiting_for_check"),
                                tokens::TEXT_WEAK,
                            );
                        }
                        return;
                    }
                    row("Slides signed off", n("signed_off"), tokens::SUCCESS);
                    row(
                        "  contain PHI (need a de-identified copy)",
                        n("contains_phi"),
                        tokens::WARNING,
                    );
                    if n("copied") > 0 {
                        row(
                            "  contain PHI (de-identified copy made)",
                            n("copied"),
                            tokens::SUCCESS,
                        );
                    }
                    row(
                        "  de-identified as they stand",
                        n("deidentified"),
                        tokens::SUCCESS,
                    );
                    row("Sent for a second look", n("second_looks"), tokens::WARNING);
                    if n("sent_back") > 0 {
                        row("Sent back to you", n("sent_back"), tokens::WARNING);
                    }
                    if n("not_checked") > 0 {
                        row("Not checked for PHI", n("not_checked"), tokens::WARNING);
                    }
                    if n("check_again") > 0 {
                        row(
                            "To check again (older PHI rules)",
                            n("check_again"),
                            tokens::WARNING,
                        );
                    }
                    if n("waiting_for_check") > 0 {
                        row(
                            "Waiting for the PHI check",
                            n("waiting_for_check"),
                            tokens::TEXT_WEAK,
                        );
                    }
                    if n("second_checks") > 0 {
                        row("Second checks", n("second_checks"), tokens::TEXT_SECONDARY);
                    }
                });
            ui.add_space(8.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add(crate::theme::primary_button("Back to My work"))
                    .clicked()
                {
                    pending.push(("work.leave", json!({})));
                }
                if ui.button("Keep looking").clicked() {
                    close = true;
                }
            });
        });
    if close {
        pending.push(("work.summary", json!({ "show": false })));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn row(id: &str, stage: Stage) -> SlideRow {
        SlideRow {
            id: id.into(),
            name: format!("{id}.svs"),
            stage,
            findings: 0,
            outcome: (stage == Stage::SignedOff).then(|| "deidentified".to_owned()),
            note: None,
            stale: false,
            unchecked: false,
            tier: None,
            is_copy: false,
            copy_made: false,
            withdrawn: false,
            problem: None,
        }
    }

    fn item(project: &str, case: &str, slides: Vec<SlideRow>, role: Role) -> WorkItem {
        let mut counts = BTreeMap::new();
        for s in &slides {
            *counts.entry(s.stage).or_insert(0) += 1;
        }
        let done = counts.get(&Stage::SignedOff).copied().unwrap_or(0);
        WorkItem {
            project: project.into(),
            project_name: project.to_uppercase(),
            workflow: "w".into(),
            workflow_name: "PHI review".into(),
            due: None,
            protocol: "Scanner serials are identifiers".into(),
            role,
            template: String::new(),
            case: CaseRow {
                case: case.into(),
                assignee: Some("ann".into()),
                second_checker: None,
                total: slides.len(),
                stage: slides
                    .iter()
                    .map(|s| s.stage)
                    .find(|s| *s != Stage::SignedOff)
                    .unwrap_or(Stage::SignedOff),
                next: None,
                tier: None,
                triage_summary: None,
                risk: None,
                findings: 0,
                done,
                counts,
                slides,
            },
        }
    }

    fn work(items: Vec<WorkItem>) -> MyWork {
        MyWork {
            login: "ann".into(),
            items,
            ..Default::default()
        }
    }

    #[test]
    fn a_fresh_read_updates_adds_and_retires_cases() {
        let one = |case: &str, stage| {
            item(
                "p",
                case,
                vec![row(&case.to_lowercase(), stage)],
                Role::Review,
            )
        };
        // The same case in two workflows is listed twice.
        let mut twice = one("A", Stage::Review);
        twice.workflow = "w2".into();
        let w = work(vec![
            one("A", Stage::Review),
            twice.clone(),
            one("B", Stage::Review),
        ]);
        let mut m = ReviewMode::new(None, None, &w, "PHI review");
        m.update(&work(vec![
            one("A", Stage::SignedOff),
            twice,
            one("C", Stage::Review),
        ]));
        let now: Vec<_> = m
            .cases
            .iter()
            .map(|e| (e.key.case.as_str(), e.item.case.stage, e.gone))
            .collect();
        assert_eq!(
            now,
            [
                ("A", Stage::SignedOff, false),
                ("A", Stage::SignedOff, false),
                ("B", Stage::Review, true),
                ("C", Stage::Review, false),
            ]
        );
    }

    #[test]
    fn moves_through_the_case_then_the_next_case() {
        let w = work(vec![
            item("p", "B", vec![row("b1", Stage::Review)], Role::Review),
            item(
                "p",
                "A",
                vec![row("a1", Stage::Review), row("a2", Stage::Review)],
                Role::Review,
            ),
            item("q", "C", vec![row("c1", Stage::SignedOff)], Role::Review),
        ]);
        let m = ReviewMode::new(None, Some("w"), &w, "PHI review");
        let order: Vec<&str> = m.cases.iter().map(|e| e.key.case.as_str()).collect();
        assert_eq!(order, ["A", "B", "C"]);
        assert_eq!(m.protocol, "Scanner serials are identifiers");
        assert_eq!(m.next_after("p", "a1"), Some((0, "a2".into())));
        assert_eq!(m.next_after("p", "a2"), Some((0, "a1".into())));
        assert_eq!(m.next_after("p", "b1"), Some((0, "a1".into())));
        assert_eq!(m.position("q", "c1"), Some(2));
        assert_eq!(m.case_target(2), Some(("q".into(), "c1".into())));
        assert!(!m.finished());
    }

    #[test]
    fn second_looks_come_after_the_first_pass() {
        let m = ReviewMode::new(
            None,
            None,
            &work(vec![
                item("p", "A", vec![row("a1", Stage::SecondLook)], Role::Review),
                item("p", "B", vec![row("b1", Stage::Review)], Role::Review),
                item("p", "C", vec![row("c1", Stage::Review)], Role::Review),
            ]),
            "PHI review",
        );
        // From B: C first (to review), not A's second look.
        assert_eq!(m.next_after("p", "b1"), Some((2, "c1".into())));
        // Once only second looks are left, they come up.
        let mut m2 = m.clone();
        for e in &mut m2.cases[1..] {
            e.item.case.slides[0].stage = Stage::SignedOff;
        }
        assert_eq!(m2.next_after("p", "c1"), Some((0, "a1".into())));
    }

    #[test]
    fn sign_offs_and_second_looks_are_not_offered_again() {
        let mut m = ReviewMode::new(
            None,
            None,
            &work(vec![item(
                "p",
                "A",
                vec![row("a1", Stage::Review), row("a2", Stage::Review)],
                Role::Review,
            )]),
            "PHI review",
        );
        m.update(&work(vec![item(
            "p",
            "A",
            vec![row("a1", Stage::SignedOff), row("a2", Stage::SecondLook)],
            Role::Review,
        )]));
        assert_eq!(m.next_after("p", "a2"), None);
        // A second look still counts against the case, and is left to do.
        assert!(!case_done(&m.cases[0]));
        assert!(!m.finished());
        let s = m.summary();
        assert_eq!(s["signed_off"], 1);
        assert_eq!(s["second_looks"], 1);
        assert_eq!(s["deidentified"], 1);
    }

    #[test]
    fn a_second_checker_sees_their_checks_and_the_case_goes_when_done() {
        let w = work(vec![item(
            "p",
            "A",
            vec![row("a1", Stage::SecondCheck)],
            Role::SecondCheck,
        )]);
        let mut m = ReviewMode::new(Some("http://s"), Some("w"), &w, "x");
        assert_eq!(m.case_target(0), Some(("p".into(), "a1".into())));
        assert!(!m.finished());
        // Confirmed: the store stops listing it.
        m.update(&work(vec![]));
        assert!(m.cases[0].gone);
        assert!(m.finished());
        assert_eq!(m.next_after("p", "a1"), None);
    }

    #[test]
    fn a_check_out_of_date_is_not_skipped() {
        // a2 was checked under older rules; a3 waits for its first check.
        let mut stale = row("a2", Stage::Check);
        stale.stale = true;
        let w = work(vec![item(
            "p",
            "A",
            vec![row("a1", Stage::Review), stale, row("a3", Stage::Check)],
            Role::Review,
        )]);
        let m = ReviewMode::new(None, None, &w, "x");
        assert_eq!(m.next_after("p", "a1"), Some((0, "a2".into())));
        assert_eq!(m.next_after("p", "a2"), Some((0, "a1".into())));
        assert!(!m.finished());
        let s = m.summary();
        assert_eq!(s["check_again"], 1);
        assert_eq!(s["waiting_for_check"], 1);
    }

    #[test]
    fn riskiest_cases_can_go_first() {
        use patina_core::phi_triage::Bucket;
        let mut items = vec![
            item("p", "A", vec![row("a1", Stage::Review)], Role::Review),
            item("p", "B", vec![row("b1", Stage::Review)], Role::Review),
            item("p", "C", vec![row("c1", Stage::Review)], Role::Review),
            item(
                "p",
                "0",
                vec![row("z1", Stage::SecondCheck)],
                Role::SecondCheck,
            ),
        ];
        items[0].case.risk = Some(Bucket::Clean);
        items[1].case.risk = Some(Bucket::Look);
        items[3].case.risk = Some(Bucket::Writing);
        let mut m = ReviewMode::new(None, None, &work(items), "x");
        let order =
            |m: &ReviewMode| -> String { m.cases.iter().map(|e| e.key.case.as_str()).collect() };
        assert_eq!(order(&m), "ABC0");
        m.order(true);
        assert_eq!(order(&m), "BAC0");
        assert_eq!(m.next_after("p", "b1"), Some((1, "a1".into())));
        m.order(false);
        assert_eq!(order(&m), "ABC0");
    }

    #[test]
    fn copies_are_not_counted_as_signed_off_slides() {
        use patina_core::project::{KeyValue, Slide};
        use patina_core::{review, review_sheet, work as core_work};

        let kv = |source: &str, key: &str, value: &str| KeyValue {
            key: key.into(),
            value: value.into(),
            source: source.into(),
        };
        let slide = |id: &str, name: &str, pairs: &[(&str, &str, &str)]| Slide {
            id: id.into(),
            name: name.into(),
            uri: format!("file:///{name}"),
            metadata: pairs.iter().map(|(s, k, v)| kv(s, k, v)).collect(),
            ..Default::default()
        };
        let checked = ("phi-check", "phi.check", "flagged");

        // Exact #861 flow: two original slides signed off (one with PHI + blacked-out copy,
        // one de-identified as it stands + non-blacked-out copy).
        let orig_phi = slide(
            "s2",
            "demo-slide-2.svs",
            &[
                checked,
                (review::SOURCE, review_sheet::KEY_OUTCOME, "contains_phi"),
                (review::SOURCE, review_sheet::KEY_COPY, "made"),
                (review::SOURCE, review_sheet::KEY_COPY_SLIDE, "c2"),
            ],
        );
        let copy_phi = slide(
            "c2",
            "demo-slide-2-deid.svs",
            &[
                checked,
                (review::SOURCE, "review.copy_profile", "default"),
                (review::SOURCE, review_sheet::KEY_COPY_BLACKOUTS, "1"),
                (review::SOURCE, review_sheet::KEY_OUTCOME, "deidentified"),
            ],
        );
        let orig_clean = slide(
            "s1",
            "demo-slide-1.svs",
            &[
                checked,
                (review::SOURCE, review_sheet::KEY_OUTCOME, "deidentified"),
                (review::SOURCE, review_sheet::KEY_COPY, "made"),
                (review::SOURCE, review_sheet::KEY_COPY_SLIDE, "c1"),
            ],
        );
        let copy_clean = slide(
            "c1",
            "demo-slide-1-deid.svs",
            &[
                checked,
                (review::SOURCE, "review.copy_profile", "default"),
                (review::SOURCE, review_sheet::KEY_OUTCOME, "deidentified"),
            ],
        );

        let slides = vec![
            orig_phi.clone(),
            copy_phi.clone(),
            orig_clean.clone(),
            copy_clean.clone(),
        ];
        let items = core_work::local_items("ann", "p", "Demo", &slides, &Default::default());
        let w = core_work::my_work("ann", items);
        assert_eq!(w.counts.done, 2, "My work should not count the copy");

        let m = ReviewMode::new(None, None, &w, "PHI review");
        let c = m.counts();
        let s = m.summary();
        assert_eq!(c["signed_off"], 2, "{c}");
        assert_eq!(c["waiting_for_second_check"], 1, "{c}");
        assert_eq!(s["slides"], 2, "{s}");
        assert_eq!(s["signed_off"], 2, "{s}");
        assert_eq!(s["contains_phi"], 0, "{s}");
        assert_eq!(s["copied"], 1, "{s}");
        assert_eq!(s["deidentified"], 1, "{s}");

        // Once the blacked-out copy is confirmed by a second checker it reaches Stage::SignedOff;
        // bar and summary must still count only the 2 original slides.
        let mut copy_confirmed = copy_phi;
        copy_confirmed
            .metadata
            .push(kv(review::SOURCE, review_sheet::KEY_SECOND, "confirmed"));
        let confirmed_slides = vec![orig_phi, copy_confirmed, orig_clean, copy_clean];
        let w2 = core_work::my_work(
            "ann",
            core_work::local_items("ann", "p", "Demo", &confirmed_slides, &Default::default()),
        );
        assert_eq!(w2.counts.done, 2);
        let m2 = ReviewMode::new(None, None, &w2, "PHI review");
        assert_eq!(m2.counts()["signed_off"], 2);
        assert_eq!(m2.counts()["waiting_for_second_check"], 0);
        assert_eq!(m2.summary()["signed_off"], 2);
        assert_eq!(m2.summary()["contains_phi"], 0);
        assert_eq!(m2.summary()["copied"], 1);
        assert_eq!(m2.summary()["deidentified"], 1);
    }
}
