//! A server project's findings on the scan that is open: the list beside
//! it, outlining one, and looking for one on the patient's next CT.
//!
//! The findings are the server's (`/api/v1/projects/{p}/findings`), the same
//! ones the browser shows. Every request runs in the background, one at a
//! time, and ends by reading them again.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use egui::{RichText, Ui};
use patina_api::{Command, Extension, Menu, Registry};
use patina_remote::ServerStore;
use serde::Deserialize;
use serde_json::{Value, json};

use super::State;
use crate::annotate::Edit;
use crate::icons;
use crate::loader::Job;
use crate::scans::{self, Scan};
use crate::series_marks::Shape;
use crate::theme::tokens;
use crate::toasts::Notice;

/// Given to findings in turn, as in the browser.
const COLORS: [&str; 6] = [
    "#ffb224", "#7cc7ff", "#ff8fab", "#b9e769", "#c8a2ff", "#ff9f6b",
];
const SHAPES: [(Shape, &str, &str); 4] = [
    (Shape::Ellipse, icons::CIRCLE, "Ellipse"),
    (Shape::Rectangle, icons::RECTANGLE, "Box"),
    (Shape::Freehand, icons::PATH, "Freehand"),
    (Shape::Line, icons::LINE_SEGMENT, "Ruler"),
];

#[derive(Debug, Clone, Deserialize)]
struct Finding {
    id: String,
    name: String,
    color: String,
    /// As the server gives them, so that nothing it knows is lost.
    marks: Vec<Value>,
    editable: bool,
    revision: u64,
}

#[derive(Debug, Default, Deserialize)]
struct Listed {
    findings: Vec<Finding>,
    can_add: bool,
    /// Servers from before this could be done don't say.
    #[serde(default)]
    can_carry: bool,
}

/// What a request came to.
struct Done {
    listed: Result<Listed, String>,
    scans: Option<Vec<Scan>>,
    said: Option<Notice>,
    /// The finding to pick.
    pick: Option<String>,
}

/// An outline being drawn.
struct Drawing {
    /// Of this finding, or of a new one.
    of: Option<String>,
    /// The proposed place it takes the place of.
    instead: Option<Value>,
    /// How many shapes were drawn before.
    before: u64,
}

struct Looking {
    finding: String,
    message: Arc<Mutex<String>>,
    stop: Arc<AtomicBool>,
    job: Job<Done>,
}

/// What Delete asks about.
#[derive(Clone)]
enum Ask {
    Finding(String),
    Mark(String, usize),
}

pub(super) struct ScanFindings {
    store: Arc<ServerStore>,
    project: String,
    study: String,
    /// All the project's scans.
    scans: Vec<Scan>,
    listed: Option<Listed>,
    picked: Option<String>,
    shape: Shape,
    /// The shape last used that goes round something.
    round: Shape,
    drawing: Option<Drawing>,
    job: Option<Job<Done>>,
    looking: Option<Looking>,
    /// The mark to go to once its scan is open.
    go_to: Option<(String, usize)>,
    /// The marks on the view are not these.
    stale: bool,
    /// The last click on the scan that was heeded.
    heard: u64,
    ask: Option<Ask>,
    /// The CT chosen to look on, by its study.
    target: Option<String>,
    /// The name being typed, and whose.
    name: Option<(String, String)>,
    error: Option<String>,
}

/// What the person pressed.
enum Act {
    Pick(Option<String>),
    Go(String, usize),
    Draw(Option<String>, Option<Value>),
    Shape(Shape),
    Stop,
    Change(String, Value),
    Carry(String, usize, String),
    StopLooking,
    Ask(Ask),
    Delete(String),
    Again,
}

fn is_scan(m: &Value) -> bool {
    m["on"] == "scan"
}
fn study_of(m: &Value) -> Option<&str> {
    m["scan"].as_str()?.strip_prefix("study:")
}
/// A place a program proposed that nobody has looked at.
fn unchecked(m: &Value) -> bool {
    m["carried"].is_object() && m["carried"]["checked"] != true
}
/// An outline a person drew on a CT, which a search can start from.
fn can_start(m: &Value) -> bool {
    is_scan(m) && study_of(m).is_some() && m["slide"].is_null() && m["carried"].is_null()
}
fn size_of(m: &Value) -> Option<(&'static str, String)> {
    let points: Vec<[f64; 2]> = serde_json::from_value(m["points"].clone()).ok()?;
    let spacing: [f64; 2] = serde_json::from_value(m["spacing"].clone()).ok()?;
    Some(scans::size(&points, m["closed"] == true, spacing))
}
/// What its button says of a mark.
fn sized(m: &Value) -> String {
    if unchecked(m) {
        "to check".into()
    } else if m["carried"].is_object() {
        "place only".into()
    } else {
        size_of(m).map_or_else(|| "no size".into(), |(what, n)| format!("{n} {what}"))
    }
}
fn body(f: &Finding) -> Value {
    json!({ "name": f.name, "color": f.color, "marks": f.marks })
}

fn list(store: &ServerStore, project: &str) -> Result<Listed, String> {
    let found = store.findings(project).map_err(|e| e.to_string())?;
    serde_json::from_value(found).map_err(|e| e.to_string())
}

impl ScanFindings {
    fn finding(&self, id: &str) -> Option<&Finding> {
        self.all().iter().find(|f| f.id == id)
    }

    fn all(&self) -> &[Finding] {
        self.listed.as_ref().map_or(&[], |l| &l.findings)
    }

    fn scan(&self, study: &str) -> Option<&Scan> {
        self.scans.iter().find(|s| s.study == study)
    }

    /// The scans of the patient on screen.
    fn patient(&self) -> Vec<Scan> {
        let Some(now) = self.scan(&self.study) else {
            return Vec::new();
        };
        let same =
            |s: &&Scan| s.study == now.study || (s.patient == now.patient && !s.patient.is_empty());
        self.scans.iter().filter(same).cloned().collect()
    }

    /// The findings of the patient on screen.
    fn mine(&self) -> Vec<Finding> {
        let scans = self.patient();
        let here = |m: &Value| {
            study_of(m).is_some_and(|u| u == self.study || scans.iter().any(|s| s.study == u))
        };
        let of = |f: &&Finding| f.marks.iter().any(here);
        self.all().iter().filter(of).cloned().collect()
    }

    fn next_name(&self, mine: &[Finding]) -> String {
        (mine.len() + 1..)
            .map(|n| format!("Finding {n}"))
            .find(|n| !mine.iter().any(|f| f.name == *n))
            .unwrap_or_default()
    }

    /// Do something on the server, then read the findings again.
    fn run(
        &mut self,
        ctx: &egui::Context,
        pick: Option<String>,
        act: impl FnOnce(&ServerStore, &str) -> Result<Option<String>, String> + Send + 'static,
    ) {
        let (store, project) = (self.store.clone(), self.project.clone());
        self.job = Some(Job::spawn(ctx, move || {
            let did = act(&store, &project);
            let (pick, said) = match did {
                Ok(made) => (made.or(pick), None),
                Err(e) => (pick, Some(Notice::error(e))),
            };
            Done {
                listed: list(&store, &project),
                scans: None,
                said,
                pick,
            }
        }));
    }

    fn change(&mut self, ctx: &egui::Context, id: String, body: Value) {
        let Some(revision) = self.finding(&id).map(|f| f.revision) else {
            return;
        };
        self.run(ctx, None, move |s, p| {
            let changed = s.change_finding(p, &id, revision, body);
            changed.map(|_| None).map_err(|e| e.to_string())
        });
    }

    /// The marks for the view to draw.
    fn marks(&self) -> Value {
        let mut out = Vec::new();
        for f in self.all() {
            for (i, m) in f.marks.iter().enumerate() {
                if !is_scan(m) || study_of(m) != Some(&*self.study) {
                    continue;
                }
                let name = if unchecked(m) {
                    format!("{}? (software)", f.name)
                } else if m["closed"] == true {
                    f.name.clone()
                } else {
                    let size = size_of(m).map_or_else(String::new, |s| s.1);
                    format!("{} {size}", f.name).trim_end().to_owned()
                };
                out.push(json!({
                    "id": format!("{}/{i}", f.id),
                    "series": m["series"], "instance": m["instance"],
                    "points": m["points"], "closed": m["closed"],
                    "name": name, "color": f.color, "dashed": unchecked(m),
                    "selected": self.picked.as_deref() == Some(&*f.id),
                }));
            }
        }
        json!({ "marks": out })
    }

    /// Where to look for `f` from: its outline on the scan on screen, or
    /// else its last one; and the CTs it isn't on yet.
    fn following(&self, f: &Finding) -> Option<(usize, Vec<Scan>)> {
        if !self.listed.as_ref()?.can_carry {
            return None;
        }
        let waits = |m: &Value| unchecked(m) && study_of(m) == Some(&*self.study);
        if f.marks.iter().any(waits) {
            return None;
        }
        let starts = || f.marks.iter().enumerate().filter(|(_, m)| can_start(m));
        let here = starts().find(|(_, m)| study_of(m) == Some(&*self.study));
        let (i, m) = here.or(starts().next_back())?;
        let patient = self.patient();
        let from = patient.iter().find(|s| study_of(m) == Some(&*s.study))?;
        let marked: Vec<&str> = f.marks.iter().filter_map(study_of).collect();
        let to = scans::targets(from, &patient, &marked);
        (!to.is_empty()).then(|| (i, to.into_iter().cloned().collect()))
    }

    /// What to call the CT `to`, one of `among`, seen from the scan shown.
    fn called(&self, to: &Scan, among: &[Scan]) -> String {
        if to.study == self.study {
            return "CT on screen".into();
        }
        let when = |s: &Scan| scans::interval(self.scan(&self.study)?, s);
        match when(to) {
            Some(w)
                if among
                    .iter()
                    .filter(|s| when(s).as_ref() == Some(&w))
                    .count()
                    == 1 =>
            {
                format!("CT {w}")
            }
            Some(w) => format!("CT “{}”, {w}", to.name),
            None => format!("CT “{}”", to.name),
        }
    }

    fn look(
        &mut self,
        ctx: &egui::Context,
        id: &str,
        mark: usize,
        study: &str,
    ) -> Result<(), String> {
        if self.looking.is_some() {
            return Err("a finding is being looked for already".into());
        }
        let f = self.finding(id).ok_or_else(|| format!("no finding {id}"))?;
        let name = f.name.clone();
        let patient = self.patient();
        let when = match self.scan(study) {
            Some(s) => self.called(s, &patient),
            None => "other CT".into(),
        };
        let message = Arc::new(Mutex::new("Waiting to start…".to_owned()));
        let stop = Arc::new(AtomicBool::new(false));
        let (store, project) = (self.store.clone(), self.project.clone());
        let (finding, body) = (id.to_owned(), json!({ "mark": mark, "study": study }));
        let (say, asked) = (message.clone(), stop.clone());
        let screen = ctx.clone();
        let job = Job::spawn(ctx, move || {
            let went = (|| {
                let mut s = store.carry_finding(&project, &finding, body)?;
                let mut told = false;
                let mut lost = 0;
                while !s.finished() {
                    if asked.load(Ordering::Relaxed) && !told {
                        told = true;
                        store.cancel_job(&s.id)?;
                    }
                    if !s.message.is_empty()
                        && let Ok(mut m) = say.lock()
                    {
                        *m = s.message.clone();
                        screen.request_repaint();
                    }
                    std::thread::sleep(Duration::from_millis(500));
                    // The server works on while the network is away.
                    match store.job(&s.id) {
                        Ok(now) => (s, lost) = (now, 0),
                        Err(e) if lost >= 10 => return Err(e),
                        Err(_) => lost += 1,
                    }
                }
                Ok(s)
            })();
            let said = match went {
                Ok(s) if s.state == "done" => Some(Notice::news(format!(
                    "{name}: place marked on the {when}. Nobody has checked it."
                ))),
                Ok(s) if s.state == "failed" => Some(Notice::error(format!(
                    "No place was found for {name}: {}. You can outline it there yourself.",
                    s.error.unwrap_or_default()
                ))),
                Ok(_) => None,
                Err(e) => Some(Notice::error(e.to_string())),
            };
            Done {
                listed: list(&store, &project),
                scans: None,
                said,
                pick: None,
            }
        });
        self.looking = Some(Looking {
            finding: id.to_owned(),
            message,
            stop,
            job,
        });
        Ok(())
    }

    fn take(&mut self, done: Done) -> Option<Notice> {
        match done.listed {
            Ok(l) => {
                self.listed = Some(l);
                self.error = None;
            }
            Err(e) => self.error = Some(e),
        }
        if let Some(s) = done.scans {
            self.scans = s;
        }
        if done.pick.is_some() {
            self.picked = done.pick;
        }
        self.name = None;
        self.stale = true;
        done.said
    }

    pub(super) fn busy(&self) -> bool {
        self.job.is_some() || self.looking.is_some()
    }
}

/// The scans of the open server project, for its Scans tab.
pub(super) fn scans_of(store: &ServerStore, project: &str) -> Result<Vec<Scan>, String> {
    let found = store.scan_studies(project).map_err(|e| e.to_string())?;
    Ok(scans::read(&found))
}

impl State {
    /// A study of a server project was opened: show its findings.
    pub(super) fn follow_findings(&mut self, url: &str, project: &str, study: &str) {
        if let Some(f) = &mut self.scan_findings
            && f.project == project
            && f.store.url() == url
        {
            study.clone_into(&mut f.study);
            (f.drawing, f.target, f.stale) = (None, None, true);
            return;
        }
        self.scan_findings = None;
        // Inside the page the page lists them.
        let Ok(store) = self.servers.store(url) else {
            return;
        };
        if self.shell {
            return;
        }
        let (s, p) = (store.clone(), project.to_owned());
        let job = Job::spawn(&self.ctx, move || Done {
            listed: list(&s, &p),
            scans: scans_of(&s, &p).ok(),
            said: None,
            pick: None,
        });
        self.scan_findings = Some(ScanFindings {
            store,
            project: project.to_owned(),
            study: study.to_owned(),
            scans: Vec::new(),
            listed: None,
            picked: None,
            shape: Shape::Ellipse,
            round: Shape::Ellipse,
            drawing: None,
            job: Some(job),
            looking: None,
            go_to: None,
            stale: true,
            heard: 0,
            ask: None,
            target: None,
            name: None,
            error: None,
        });
    }

    /// The scan was closed: whether it is of the project that is open, whose
    /// list it goes back to.
    pub(super) fn leave_scan(&mut self) -> bool {
        let Some(f) = self.scan_findings.take() else {
            return false;
        };
        (self.project.as_ref()).is_some_and(|p| p.is_remote() && *p.id.to_string() == f.project)
    }

    /// `scans.list`.
    pub(super) fn scans_list(&mut self) -> patina_api::CommandResult {
        let p = self.project.as_ref().ok_or("no project is open")?;
        let url = p
            .server_url
            .as_ref()
            .ok_or("only a server's project holds scans")?;
        let (store, id) = (self.servers.store(url)?, p.id.to_string());
        let all = scans_of(&store, &id)?;
        let first = |s: &Scan| {
            all.iter()
                .find(|x| x.patient == s.patient && !s.patient.is_empty())
                .map(|x| x.study.clone())
        };
        let one = |s: &Scan| {
            json!({ "study": s.study, "kind": s.label, "name": s.name, "detail": s.detail,
                    "same_patient_as": first(s).filter(|f| *f != s.study) })
        };
        Ok(
            json!({ "server": url, "project": id, "scans": all.iter().map(one).collect::<Vec<_>>() }),
        )
    }

    /// Take what the background brought, and what was drawn or clicked.
    pub(super) fn poll_scan_findings(&mut self) {
        let Some(f) = &mut self.scan_findings else {
            return;
        };
        let mut said = None;
        if let Some(d) = f.job.as_mut().and_then(Job::take) {
            f.job = None;
            said = f.take(d);
        }
        if let Some(d) = f.looking.as_mut().and_then(|l| l.job.take()) {
            f.looking = None;
            said = f.take(d).or(said);
        }
        if said.is_some() {
            self.notice = said;
        }
        let Some(view) = &mut self.series else { return };
        if view.series().study_instance_uid != f.study {
            return;
        }
        if f.stale {
            f.stale = false;
            if let Err(e) = view.marks.set(&f.marks()) {
                log::warn!("showing findings: {e}");
            }
        }
        // Not before its scan is the one on screen.
        let there = (f.go_to.as_ref()).is_some_and(|(id, i)| {
            let m = f.finding(id).and_then(|x| x.marks.get(*i));
            m.and_then(study_of) == Some(&*f.study)
        });
        if there
            && let Some((id, i)) = f.go_to.take()
            && let Err(e) = view.op("show-mark", &json!({ "id": format!("{id}/{i}") }))
        {
            self.notice = Some(Notice::error(e));
        }
        let now = view.marks.json();
        let n = |k: &str| now[k]["n"].as_u64().unwrap_or(0);
        if n("picked") > f.heard {
            f.heard = n("picked");
            let of = now["picked"]["id"]
                .as_str()
                .and_then(|id| id.rsplit_once('/'));
            f.picked = of.map(|(id, _)| id.to_owned());
            f.stale = true;
        }
        if let Some(d) = f.drawing.take_if(|d| n("drawn") > d.before) {
            let mut mark = now["drawn"].clone();
            if let Some(m) = mark.as_object_mut() {
                m.remove("n");
            }
            mark["on"] = "scan".into();
            mark["scan"] = format!("study:{}", f.study).into();
            let ctx = self.ctx.clone();
            match d.of.as_deref().and_then(|id| f.finding(id)).cloned() {
                Some(mut of) => {
                    let at = (of.marks.iter()).position(|m| d.instead.as_ref() == Some(m));
                    match at {
                        Some(i) => of.marks[i] = mark,
                        None => of.marks.push(mark),
                    }
                    f.change(&ctx, of.id.clone(), body(&of));
                }
                None => {
                    let mine = f.mine();
                    let new = json!({
                        "name": f.next_name(&mine),
                        // One that no finding here has, while there is one.
                        "color": (COLORS.iter())
                            .find(|c| !mine.iter().any(|f| f.color == **c))
                            .unwrap_or(&COLORS[mine.len() % COLORS.len()]),
                        "marks": [mark],
                    });
                    f.run(&ctx, None, move |s, p| {
                        let made = s.add_finding(p, new).map_err(|e| e.to_string())?;
                        Ok(made["id"].as_str().map(str::to_owned))
                    });
                }
            }
        }
    }

    /// Put the shape being drawn away.
    pub(super) fn stop_outlining(&mut self) -> bool {
        let Some(f) = &mut self.scan_findings else {
            return false;
        };
        let was = f.drawing.take().is_some();
        if was && let Some(v) = &mut self.series {
            v.marks.draw(None);
        }
        was
    }

    /// The findings, beside the scan.
    pub(super) fn scan_findings_ui(&mut self, ui: &mut Ui) -> Option<Edit> {
        let shown = self
            .series
            .as_ref()
            .map(|v| v.series().study_instance_uid.clone());
        let f = self.scan_findings.as_mut()?;
        if shown.as_deref() != Some(&*f.study) {
            return None;
        }
        if f.drawing.is_some() && crate::dialog::escape(ui.ctx()) {
            self.stop_outlining();
        }
        let f = self.scan_findings.as_mut()?;
        let mut act = egui::Panel::right("scan-findings")
            .resizable(true)
            .default_size(330.0)
            .show(ui, |ui| {
                ui.add_space(6.0);
                egui::ScrollArea::vertical()
                    .auto_shrink(false)
                    .show(ui, |ui| f.ui(ui))
                    .inner
            })
            .inner;
        act = f.ask_ui(ui.ctx()).or(act);
        self.scan_findings_act(act?)
    }

    fn scan_findings_act(&mut self, act: Act) -> Option<Edit> {
        let ctx = self.ctx.clone();
        let f = self.scan_findings.as_mut()?;
        match act {
            Act::Pick(id) => {
                f.picked = id;
                f.target = None;
                f.stale = true;
            }
            Act::Go(id, i) => {
                let m = f.finding(&id)?.marks.get(i)?.clone();
                f.picked = Some(id.clone());
                f.go_to = Some((id, i));
                f.stale = true;
                let study = study_of(&m)?;
                if study != f.study {
                    self.series_greys = self.series.as_ref().and_then(|s| s.greys());
                    return Some((
                        "series.open",
                        json!({ "server": f.store.url(), "project": f.project, "study": study }),
                    ));
                }
            }
            Act::Shape(s) => {
                f.shape = s;
                if s != Shape::Line {
                    f.round = s;
                }
                if f.drawing.is_some() {
                    self.series.as_mut()?.marks.draw(Some(s));
                }
            }
            Act::Draw(of, instead) => {
                if let Some(of) = &of {
                    // What was measured with a line is measured with one again.
                    let last = f.finding(of)?.marks.iter().rev();
                    let line = last
                        .clone()
                        .find(|m| can_start(m))
                        .is_some_and(|m| m["closed"] == false);
                    f.shape = if line { Shape::Line } else { f.round };
                }
                let view = self.series.as_mut()?;
                let before = view.marks.json()["drawn"]["n"].as_u64().unwrap_or(0);
                view.marks.draw(Some(f.shape));
                f.drawing = Some(Drawing {
                    of,
                    instead,
                    before,
                });
            }
            Act::Stop => {
                self.stop_outlining();
            }
            Act::Change(id, body) => f.change(&ctx, id, body),
            Act::Carry(id, mark, study) => {
                if let Err(e) = f.look(&ctx, &id, mark, &study) {
                    self.notice = Some(Notice::error(e));
                }
            }
            Act::StopLooking => {
                if let Some(l) = &f.looking {
                    l.stop.store(true, Ordering::Relaxed);
                }
            }
            Act::Ask(a) => f.ask = Some(a),
            Act::Delete(id) => f.run(&ctx, None, move |s, p| {
                let gone = s.delete_finding(p, &id);
                gone.map(|()| None).map_err(|e| e.to_string())
            }),
            Act::Again => f.run(&ctx, None, |_, _| Ok(None)),
        }
        None
    }

    /// `findings.*` commands.
    pub(super) fn findings_op(&mut self, op: &str, args: &Value) -> patina_api::CommandResult {
        let ctx = self.ctx.clone();
        let Some(f) = &mut self.scan_findings else {
            return Err("open a scan of a server's project first: see scans.list".into());
        };
        if f.listed.is_none() {
            return Err(match &f.error {
                Some(e) => e.clone(),
                None => "the findings are still being read; try again in a moment".into(),
            });
        }
        let mine = f.mine();
        match op {
            "list" => {
                let looking = f.looking.as_ref().map(|l| {
                    json!({ "finding": l.finding, "message": l.message.lock().map(|m| m.clone()).unwrap_or_default() })
                });
                let all = mine.iter().map(|x| {
                    let mut v = body(x);
                    v["id"] = x.id.clone().into();
                    v["editable"] = x.editable.into();
                    for (m, of) in v["marks"]
                        .as_array_mut()
                        .into_iter()
                        .flatten()
                        .zip(&x.marks)
                    {
                        m["size"] = size_of(of).map(|(what, n)| format!("{what} {n}")).into();
                    }
                    v
                });
                Ok(
                    json!({ "study": f.study, "looking": looking, "findings": all.collect::<Vec<_>>() }),
                )
            }
            "find-next" => {
                let id = args["finding"].as_str().ok_or("give finding: its id")?;
                let x = mine
                    .iter()
                    .find(|x| x.id == id)
                    .ok_or_else(|| format!("no finding {id} here"))?;
                let (mark, to) = (f.following(x)).ok_or(
                    "it has no outline on a CT to start from, or is on all of the patient's CTs",
                )?;
                let study = match args["study"].as_str() {
                    Some(s) => to
                        .iter()
                        .find(|t| t.study == s)
                        .ok_or("it can't be looked for on that study")?,
                    None => &to[0],
                };
                let study = study.study.clone();
                f.look(&ctx, id, mark, &study)?;
                Ok(json!({ "looking_on": study }))
            }
            _ => Err(format!("there is no command findings.{op}")),
        }
    }
}

fn weak(ui: &mut Ui, text: &str) {
    ui.add(egui::Label::new(RichText::new(text).color(tokens::TEXT_SECONDARY)).wrap());
}

impl ScanFindings {
    fn ui(&mut self, ui: &mut Ui) -> Option<Act> {
        let mut act = None;
        ui.horizontal(|ui| {
            ui.strong("Findings");
            if self.job.is_some() {
                ui.spinner();
            }
        });
        if let Some(e) = &self.error {
            ui.colored_label(tokens::ERROR, e);
            if ui.button("Try again").clicked() {
                act = Some(Act::Again);
            }
        }
        let Some(listed) = &self.listed else {
            return act;
        };
        let can_add = listed.can_add;
        if let Some(s) = self.scan(&self.study) {
            weak(ui, &format!("On screen: {} · {}", s.label, s.name));
        }
        if let Some(d) = &self.drawing {
            let of = d.of.as_deref().and_then(|id| self.finding(id));
            let of = of.map_or("a new finding", |f| &f.name);
            let shape = SHAPES
                .iter()
                .find(|s| s.0 == self.shape)
                .map_or("", |s| s.2);
            egui::Frame::new()
                .fill(tokens::ACCENT_BG)
                .corner_radius(tokens::RADIUS)
                .inner_margin(8.0)
                .show(ui, |ui| {
                    ui.add(egui::Label::new(format!("{shape}: {of}. Drag over the scan.")).wrap());
                    if ui.button("Stop (Esc)").clicked() {
                        act = Some(Act::Stop);
                    }
                });
        }
        let mine = self.mine();
        if mine.is_empty() {
            weak(ui, "Nothing marked yet on this patient's scans.");
        }
        for f in &mine {
            act = self.one(ui, f).or(act);
        }
        if can_add {
            ui.separator();
            ui.horizontal(|ui| {
                for (s, icon, name) in SHAPES {
                    let b = ui.selectable_label(self.shape == s, icons::icon(icon).size(18.0));
                    b.clone().on_hover_text(name).accessible_name(name);
                    if b.clicked() {
                        act = Some(Act::Shape(s));
                    }
                }
            });
            let free = self.drawing.is_none() && self.job.is_none();
            if ui
                .add_enabled(free, egui::Button::new("New finding on this scan"))
                .clicked()
            {
                act = Some(Act::Draw(None, None));
            }
        }
        act
    }

    /// One finding: its name and outlines, and when picked what can be done.
    fn one(&mut self, ui: &mut Ui, f: &Finding) -> Option<Act> {
        let mut act = None;
        let on = self.picked.as_deref() == Some(&*f.id);
        let color = egui::Color32::from_hex(&f.color).unwrap_or(tokens::ACCENT);
        ui.push_id(&f.id, |ui| {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(egui::Vec2::splat(12.0), egui::Sense::hover());
                ui.painter().circle_filled(r.center(), 5.0, color);
                if ui
                    .add(egui::Button::selectable(on, RichText::new(&f.name).strong()).truncate())
                    .clicked()
                {
                    act = Some(Act::Pick((!on).then(|| f.id.clone())));
                }
            });
            for (i, m) in f.marks.iter().enumerate() {
                if let Some(a) = self.spot(ui, f, i, m, on) {
                    act = Some(a);
                }
            }
            if on && f.editable {
                act = self.more(ui, f).or(act.take());
            }
        });
        act
    }

    /// The button that goes to one outline.
    fn spot(&self, ui: &mut Ui, f: &Finding, i: usize, m: &Value, on: bool) -> Option<Act> {
        let mut act = None;
        if !is_scan(m) {
            ui.weak("Also outlined on a slide");
            return None;
        }
        let here = study_of(m) == Some(&*self.study);
        let scan = study_of(m).and_then(|s| self.scan(s));
        let label = scan.map_or("Scan", |s| &s.label);
        let place = match scan {
            Some(s) if here => format!("{}, on screen", s.name),
            Some(s) => {
                let when = self
                    .scan(&self.study)
                    .and_then(|now| scans::interval(now, s));
                [Some(s.name.clone()), when]
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>()
                    .join(", ")
            }
            None => "a scan that is not in the project any more".into(),
        };
        ui.horizontal(|ui| {
            ui.add_space(20.0);
            let slice = m["slice"].as_u64().map_or(0, |n| n + 1);
            let text = format!("{label}: {}, slice {slice}\n{place}", sized(m));
            let removable = on && f.editable && f.marks.len() > 1;
            let width = ui.available_width() - if removable { 48.0 } else { 8.0 };
            let b = ui
                .allocate_ui_with_layout(
                    egui::vec2(width, 0.0),
                    egui::Layout::top_down_justified(egui::Align::Min),
                    |ui| {
                        ui.add_enabled(
                            scan.is_some(),
                            egui::Button::new(text).selected(here).wrap(),
                        )
                    },
                )
                .inner
                .on_hover_text(match size_of(m) {
                    _ if unchecked(m) => "A place a program proposed, not checked".to_owned(),
                    Some((what, n)) => format!("Go to it. {what}: {n}"),
                    None => "Go to it. The place only, without a size".into(),
                });
            if b.clicked() {
                act = Some(Act::Go(f.id.clone(), i));
            }
            if removable {
                let b = ui
                    .button(icons::icon(icons::CLOSE).size(12.0))
                    .on_hover_text("Take this outline off the finding");
                if b.clicked() {
                    act = Some(Act::Ask(Ask::Mark(f.id.clone(), i)));
                }
            }
        });
        act
    }

    fn more(&mut self, ui: &mut Ui, f: &Finding) -> Option<Act> {
        let mut act = None;
        let free = self.job.is_none() && self.drawing.is_none();
        let with = |change: &dyn Fn(&mut Finding)| {
            let mut f = f.clone();
            change(&mut f);
            Some(Act::Change(f.id.clone(), body(&f)))
        };
        let by_line = (f.marks.iter().rev())
            .find(|m| can_start(m))
            .is_some_and(|m| m["closed"] == false);
        let here = |m: &&Value| study_of(m) == Some(&*self.study);
        let place = f.marks.iter().position(|m| unchecked(m) && here(&m));
        ui.add_enabled_ui(free, |ui| {
            if let Some(i) = place {
                weak(ui, &format!(
                    "A program put the dashed circle here by laying the two CTs on each other. Look for {} in and around it, on the slices above and below too, where the circle is not drawn. It may have changed or gone.",
                    f.name
                ));
                if f.marks[i]["carried"]["sure"] == false {
                    ui.add(egui::Label::new(RichText::new("The surroundings look different on the two scans, so the place is less certain.").color(tokens::WARNING)).wrap());
                }
                if ui.button(if by_line { "Measure it here" } else { "Outline it here" }).clicked() {
                    act = Some(Act::Draw(Some(f.id.clone()), Some(f.marks[i].clone())));
                }
                if ui.button("It is here, don't outline").on_hover_text("Keep the place without an outline. It has no size.").clicked() {
                    act = with(&|f| f.marks[i]["carried"]["checked"] = true.into());
                }
                if ui.button("Take the circle off").clicked() {
                    act = with(&|f| { f.marks.remove(i); });
                }
            } else if !f.marks.iter().any(|m| here(&m))
                && ui.button("Outline it on this scan").clicked()
            {
                act = Some(Act::Draw(Some(f.id.clone()), None));
            }
            ui.horizontal(|ui| {
                let mut name = match &self.name {
                    Some((id, n)) if *id == f.id => n.clone(),
                    _ => f.name.clone(),
                };
                let r = ui.add(egui::TextEdit::singleline(&mut name).desired_width(ui.available_width() - 52.0).char_limit(200));
                let r = r.accessible_name("Finding's name");
                if r.changed() {
                    self.name = Some((f.id.clone(), name.clone()));
                }
                let new = name.trim().to_owned();
                if r.lost_focus() && !new.is_empty() && new != f.name {
                    act = with(&|f| f.name.clone_from(&new));
                }
                if ui.button(icons::icon(icons::TRASH).size(15.0)).on_hover_text("Delete the finding").clicked() {
                    act = Some(Act::Ask(Ask::Finding(f.id.clone())));
                }
            });
        });
        if let Some(l) = &self.looking {
            if l.finding == f.id {
                let stopping = l.stop.load(Ordering::Relaxed);
                ui.horizontal_wrapped(|ui| {
                    ui.spinner();
                    let m = l.message.lock().map(|m| m.clone()).unwrap_or_default();
                    ui.label(if stopping { "Stopping…".into() } else { m });
                    if ui
                        .add_enabled(!stopping, egui::Button::new("Stop"))
                        .clicked()
                    {
                        act = Some(Act::StopLooking);
                    }
                });
            }
        } else if let Some((mark, to)) = self.following(f) {
            let mut i = (to.iter())
                .position(|t| Some(&t.study) == self.target.as_ref())
                .unwrap_or(0);
            if to.len() > 1 {
                let r = egui::ComboBox::from_id_salt("find-on")
                    .width(ui.available_width() - 24.0)
                    .selected_text(self.called(&to[i], &to))
                    .show_ui(ui, |ui| {
                        for (k, t) in to.iter().enumerate() {
                            ui.selectable_value(&mut i, k, self.called(t, &to));
                        }
                    });
                r.response
                    .accessible_name(format!("CT to find {} on", f.name));
                self.target = Some(to[i].study.clone());
            }
            let on = if to.len() > 1 {
                "CT chosen".into()
            } else {
                self.called(&to[i], &to)
            };
            let b = ui
                .add_enabled(free, egui::Button::new(format!("Find it on the {on}")))
                .on_hover_text("Lays the two CTs on each other and marks where to look. You then check the place.");
            if b.clicked() {
                act = Some(Act::Carry(f.id.clone(), mark, to[i].study.clone()));
            }
        }
        act
    }

    /// Nothing brings a finding back, nor an outline on a scan.
    fn ask_ui(&mut self, ctx: &egui::Context) -> Option<Act> {
        let ask = self.ask.clone()?;
        let (Ask::Finding(id) | Ask::Mark(id, _)) = &ask;
        let Some(f) = self.finding(id).cloned() else {
            self.ask = None;
            return None;
        };
        let (title, text, button) = match &ask {
            Ask::Finding(_) => (
                format!("Delete “{}”?", f.name),
                "Its outlines on scans are deleted too. Those on slides stay as annotations. You can't undo this.",
                "Delete finding",
            ),
            Ask::Mark(..) => (
                format!("Take one outline off “{}”?", f.name),
                "The finding and its other outlines stay. You can't undo this.",
                "Delete outline",
            ),
        };
        let (mut go, mut close) = (false, crate::dialog::escape(ctx));
        crate::dialog::window(title, ctx)
            .resizable(false)
            .show(ctx, |ui| {
                ui.set_max_width(360.0);
                if let Ask::Mark(_, i) = &ask
                    && let Some(m) = f.marks.get(*i)
                {
                    let on = study_of(m).and_then(|s| self.scan(s));
                    let on = on.map_or("a scan", |s| &s.name);
                    ui.label(format!("{on}: {}", sized(m)));
                }
                ui.label(text);
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    close |= ui.button("Cancel").clicked();
                    go = ui
                        .button(RichText::new(button).color(tokens::ERROR))
                        .clicked();
                });
            });
        if go || close {
            self.ask = None;
        }
        if !go {
            return None;
        }
        Some(match ask {
            Ask::Finding(id) => Act::Delete(id),
            Ask::Mark(id, i) => {
                let mut f = f;
                if i < f.marks.len() {
                    f.marks.remove(i);
                }
                Act::Change(id, body(&f))
            }
        })
    }
}

pub struct ScanFindingCommands;

fn command(
    id: &'static str,
    op: &'static str,
    label: &'static str,
    params: Value,
    about: &'static str,
) -> Command {
    let params = json!({ "type": "object", "properties": params });
    Command::with_args(id, label, Menu::Analyze, params, move |v, args| {
        v.series_op(op, args)
    })
    .describe(about)
}

impl Extension for ScanFindingCommands {
    fn name(&self) -> &'static str {
        "scan-findings"
    }

    fn register(&self, r: &mut Registry) {
        r.add(
            command(
                "scans.list",
                "scans-list",
                "Scans of the project",
                json!({}),
                "The scans (DICOM studies) in the open server project's archive, each patient's in \
                 the order they were taken. Open one with series.open, giving server, project and \
                 study.",
            )
            .read_only()
            .hidden(),
        );
        r.add(
            command(
                "findings.list",
                "findings-list",
                "Findings on the scan",
                json!({}),
                "The findings of the patient whose scan is open from a server project, with each \
                 outline and its size. A mark with carried is a place a program proposed; until \
                 checked is true nobody has looked at it, so don't call it the lesion.",
            )
            .read_only()
            .hidden(),
        );
        r.add(
            command(
                "findings.find-next",
                "findings-find-next",
                "Find a finding on the next CT",
                json!({
                    "finding": { "type": "string", "description": "Its id, from findings.list" },
                    "study": { "type": "string", "description":
                        "Study Instance UID of the CT to look on; the patient's next by date when left out" }
                }),
                "Look for a finding outlined on one CT on another CT of the same patient: the \
                 server lays the two scans on each other and adds a dashed circle to look in. It \
                 runs in the background: ask findings.list until looking is null. Only a person \
                 says whether the finding is there.",
            )
            .hidden(),
        );
    }
}
