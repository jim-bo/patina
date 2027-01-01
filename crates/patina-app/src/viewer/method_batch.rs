//! Running an outside method on many slides of a project, one after another.
//! What a slide got is saved when it is there; the table of all of them and
//! the step for Undo are made at the end, however it ends.

use std::collections::{BTreeSet, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;

use patina_api::undo::{LayerEdit, ProjectEdit, Values};
use patina_api::{Layer, Viewer};
use patina_core::Action;
use patina_core::phi_standing::PhiStanding;
use patina_core::prediction::PredictionLayer;
use patina_core::project::{ProjectId, ProjectStore, Slide};
use patina_core::slide_cells::{self, Entry, Numbered};
use patina_methods::{
    Failure, Method, Planned, Progress, Request, Results, Run, Scope, outlines_digest,
};
use serde_json::{Map, Value, json};

use super::State;
use super::methods::{allowed, input_of, outlines, pixel_size, reads};
use crate::actions;
use crate::loader::{Job, block_on};
use crate::toasts::Notice;

/// Slides named in an answer.
const NAMED: usize = 200;
/// So many slides in a row that fail in the same words end the run: the
/// method is broken, not the slides.
const SAME_FAILURES: usize = 3;

/// A slide that is waiting: its id and name.
type Waiting = (String, String);

/// A slide with its results.
struct Done {
    slide: String,
    name: String,
    numbers: Value,
    /// It had them from an earlier run.
    had: bool,
    reviewed: bool,
}

/// A slide without, and why.
struct Not {
    slide: String,
    name: String,
    why: String,
}

enum Stage {
    /// Its file is being opened, for its size and kind.
    Opening(Job<Result<patina_core::SlideInfo, String>>),
    Running(Run),
}

struct Current {
    slide: Slide,
    standing: PhiStanding,
    path: PathBuf,
    /// Those the method asks for.
    outlines: Option<Value>,
    stage: Stage,
}

/// Which slides an outside method can have, and why not the others.
pub(super) struct Choice {
    can: Vec<Waiting>,
    cannot: Vec<Not>,
}

impl Choice {
    pub fn count(&self) -> usize {
        self.can.len()
    }

    /// Each with its slide's name.
    pub fn left_out(&self) -> impl ExactSizeIterator<Item = (&str, &str)> {
        self.cannot.iter().map(|n| (&*n.name, &*n.why))
    }
}

pub(super) struct Batch {
    pub method: Method,
    planned: Planned,
    params: Map<String, Value>,
    store: Arc<dyn ProjectStore>,
    project: ProjectId,
    source: String,
    by: String,
    total: usize,
    waiting: VecDeque<Waiting>,
    now: Option<Current>,
    done: Vec<Done>,
    failed: Vec<Not>,
    left_out: Vec<Not>,
    layers: Vec<LayerEdit>,
    values: Vec<Values>,
    pub cancelled: bool,
    /// Why it ended before the last slide.
    stopped: Option<String>,
}

impl Batch {
    fn at(&self) -> usize {
        (self.total - self.waiting.len()).max(1)
    }

    pub fn progress(&self) -> Progress {
        match self.now.as_ref().map(|n| &n.stage) {
            Some(Stage::Running(r)) => r.progress(),
            _ => Progress::default(),
        }
    }

    /// How far all of it is, from 0 to 1.
    pub fn part(&self) -> f32 {
        let p = self.progress();
        let one = match p.total > 0.0 {
            true => (p.done / p.total).clamp(0.0, 1.0),
            false => 0.0,
        };
        let before = self.at() - 1;
        ((before as f64 + one) / self.total.max(1) as f64) as f32
    }

    pub fn words(&self) -> String {
        let (name, at, total) = (&self.method.name, self.at(), self.total);
        if self.cancelled {
            return format!("{name}: stopping");
        }
        let on = self.now.as_ref().map_or("", |n| &n.slide.name);
        format!("{name}: slide {at} of {total}, {on}")
    }

    pub fn status(&self) -> Value {
        let p = self.progress();
        json!({
            "state": if self.cancelled { "cancelling" } else { "running" },
            "method": self.method.id,
            "slide": self.now.as_ref().map(|n| &n.slide.id),
            "slides": {
                "asked": self.total,
                "waiting": self.waiting.len(),
                "done": self.done.len(),
                "failed": self.failed.len(),
                "left_out": self.left_out.len(),
            },
            "done": p.done,
            "total": p.total,
            "message": p.message,
        })
    }

    pub fn cancel(&mut self) {
        self.cancelled = true;
        if let Some(Current {
            stage: Stage::Running(r),
            ..
        }) = &self.now
        {
            r.cancel();
        }
    }

    fn fail(&mut self, slide: &Slide, why: String) {
        self.failed.push(Not {
            slide: slide.id.clone(),
            name: slide.name.clone(),
            why,
        });
        let last = self.failed.iter().rev().take(SAME_FAILURES);
        let same = last.filter(|f| f.why == self.failed[self.failed.len() - 1].why);
        if self.done.iter().all(|d| d.had)
            && same.count() == SAME_FAILURES
            && !self.waiting.is_empty()
        {
            self.stopped = Some(format!(
                "Stopped, because {SAME_FAILURES} slides in a row failed in the same way."
            ));
        }
    }

    fn leave_out(&mut self, (slide, name): Waiting, why: String) {
        self.left_out.push(Not { slide, name, why });
    }

    /// The numbers of the results the slide has from this very method,
    /// command, settings, pixel size and outlines, if it has them all.
    fn earlier(&self, slide: &Slide, outlines: Option<&Value>) -> Option<(Value, bool)> {
        if self.planned.layers.is_empty() {
            return None;
        }
        let outlines = json!(outlines.map(outlines_digest));
        let had = block_on(self.store.list_predictions(&self.project, &slide.id)).ok()?;
        let find = |id: &String| had.iter().find(|l| l.id == *id);
        let all: Option<Vec<_>> = self.planned.layers.iter().map(find).collect();
        let size = pixel_size(slide);
        let same = |run: &Value| {
            let was = run["um_per_px"].as_f64();
            let sized = size.is_none_or(|s| was.is_some_and(|w| (w - s).abs() <= s * 1e-9));
            sized && run["outlines"] == outlines
        };
        let all = all.filter(|a| a.iter().all(|l| same(&l.provenance.run)))?;
        let reviewed = all.iter().all(|l| l.provenance.reviewed);
        Some((all[0].provenance.run["numbers"].clone(), reviewed))
    }

    /// Whether the method may still start another slide: outside methods
    /// are still on, this method is still allowed, and its files have not
    /// changed.
    fn may_start(
        &self,
        consent: Result<patina_methods::Consent, String>,
    ) -> Result<patina_methods::Consent, String> {
        let c = consent?;
        let m = Method::load(&self.method.dir)?;
        if !c.enabled() {
            return Err("Outside methods were switched off.".to_owned());
        }
        c.check(&m)?;
        if m.digest != self.method.digest {
            return Err(format!("{} was changed while it was running.", m.name));
        }
        Ok(c)
    }

    /// Take the next slide. Everything that may have changed since the
    /// window listed it is looked at again.
    fn next(&mut self, consent: Result<patina_methods::Consent, String>, ctx: &egui::Context) {
        let Some(w) = self.waiting.pop_front() else {
            return;
        };
        // Someone may have switched methods off, or changed this one.
        if let Err(e) = self.may_start(consent) {
            self.waiting.push_front(w);
            self.stopped = Some(e);
            return;
        }
        let slide = match block_on(self.store.get_slide(&self.project, &w.0)) {
            Ok(s) => s,
            Err(e) => return self.leave_out(w, format!("Could not read it: {e}")),
        };
        let states = match block_on(self.store.phi_states(&self.project)) {
            Ok(s) => s,
            Err(e) => return self.leave_out(w, format!("Could not read where it stands: {e}")),
        };
        let state = states.into_iter().find(|x| x.slide == w.0).map(|x| x.phi);
        let (standing, path) = match allowed(&slide, state.as_deref()) {
            Ok(x) => x,
            Err(e) => return self.leave_out(w, e),
        };
        let outlines = match saved_outlines(self, &slide) {
            Ok(o) => o,
            Err(e) => return self.fail(&slide, e),
        };
        if let Some((numbers, reviewed)) = self.earlier(&slide, outlines.as_ref()) {
            self.keep_values(&slide, &numbers);
            self.done.push(Done {
                slide: w.0,
                name: w.1,
                numbers,
                had: true,
                reviewed,
            });
            return;
        }
        let file = path.clone();
        let job = Job::spawn(ctx, move || {
            let open = || patina_slide::open(&file).map(|s| s.info().clone());
            match std::panic::catch_unwind(open) {
                Ok(r) => r.map_err(|e| format!("Could not open it: {e}")),
                Err(_) => Err("Could not open it.".into()),
            }
        });
        self.now = Some(Current {
            slide,
            standing,
            path,
            outlines,
            stage: Stage::Opening(job),
        });
    }

    /// Put the numbers where the project shows results, one value each.
    fn keep_values(&mut self, slide: &Slide, numbers: &Value) {
        let source = source(&self.method);
        let changed = match &*self.planned.changed {
            "" => String::new(),
            c => format!(" [{c}]"),
        };
        let mut keys: Vec<(String, Option<String>, Option<String>)> = Vec::new();
        for e in entries(numbers) {
            let unit = e.unit.as_deref().unwrap_or_default();
            let unit = match unit {
                "" => String::new(),
                u => format!(" ({u})"),
            };
            let key = format!("{}{unit}{changed}", e.column);
            let had = slide.metadata.iter();
            let had = had
                .filter(|kv| kv.source == source && kv.key == key)
                .map(|kv| kv.value.clone())
                .next();
            if had.as_ref() != Some(&e.value) && keys.iter().all(|(k, ..)| *k != key) {
                keys.push((key, Some(e.value), had));
            }
        }
        if keys.is_empty() {
            return;
        }
        let pairs: Vec<(String, String)> = keys
            .iter()
            .filter_map(|(k, to, _)| Some((k.clone(), to.clone()?)))
            .collect();
        let ids = [slide.id.clone()];
        match block_on(
            self.store
                .set_metadata(&self.project, &ids, &source, &pairs),
        ) {
            // As the edit that takes it back.
            Ok(()) => self.values.push(Values {
                slides: ids.into(),
                source,
                keys: keys.into_iter().map(|(k, to, had)| (k, had, to)).collect(),
            }),
            Err(e) => log::warn!("the numbers of {}: {e}", slide.name),
        }
    }

    /// Save a slide's layers, all or none.
    fn keep_layers(&mut self, slide: &Slide, out: &Results, at: &str) -> Result<(), String> {
        let (store, p) = (self.store.clone(), &self.project);
        let mut edits: Vec<LayerEdit> = Vec::new();
        let mut all = Vec::new();
        for l in &out.layers {
            let mut layer = PredictionLayer::from_json(&l.json, None)?;
            layer.provenance.created_by.clone_from(&self.by);
            layer.provenance.created_at = at.to_owned();
            all.push(layer);
        }
        for layer in all {
            let save = async {
                let had = store.load_prediction(p, &slide.id, &layer.id).await?;
                store
                    .save_prediction(p, &slide.id, &layer.id, Some(layer.encode()))
                    .await?;
                Ok::<_, patina_core::PatinaError>(had)
            };
            match block_on(save) {
                Ok(had) => edits.push(LayerEdit {
                    slide: slide.id.clone(),
                    name: slide.name.clone(),
                    id: layer.id.clone(),
                    to: had,
                    now: Some(layer.content_fingerprint()),
                }),
                Err(e) => {
                    for l in edits {
                        let back = store.save_prediction(p, &l.slide, &l.id, l.to);
                        if let Err(e) = block_on(back) {
                            log::warn!("{e}");
                        }
                    }
                    return Err(format!("Could not keep the results: {e}"));
                }
            }
        }
        self.layers.extend(edits);
        Ok(())
    }

    /// The numbers of the slides that belong to a patient, beside what else
    /// is known about them. Gives the table's id and, if it changed, the edit
    /// that takes that back.
    fn table(&self) -> Result<Option<(String, Option<ProjectEdit>)>, String> {
        let slides = self.done.iter().filter(|d| !entries(&d.numbers).is_empty());
        let mut numbers = Vec::new();
        for d in slides {
            let slide = block_on(self.store.get_slide(&self.project, &d.slide));
            let Ok(slide) = slide else { continue };
            let Some(patient) = patina_core::clinical::case_of(&slide) else {
                continue;
            };
            numbers.push(Numbered {
                patient: patient.to_owned(),
                slide: d.slide.clone(),
                found_by: format!("{} {}", self.method.name, self.method.version),
                checked: if d.reviewed { "yes" } else { "no" }.into(),
                values: entries(&d.numbers),
            });
        }
        if numbers.is_empty() {
            return Ok(None);
        }
        let m = &self.method;
        let id = format!("method-{}-{}", m.id, self.planned.key);
        let name = match &*self.planned.changed {
            "" => format!("{} {}", m.name, m.version),
            c => format!("{} {} ({c})", m.name, m.version),
        };
        let read = block_on(self.store.list_clinical(&self.project)).map_err(|e| e.to_string())?;
        let old = read.into_iter().find(|t| t.id == id);
        let asked: BTreeSet<String> = numbers.iter().map(|n| n.slide.clone()).collect();
        let by = (&*m.name, &*m.version);
        let t = slide_cells::method_table(old.as_ref(), &asked, numbers, (id.clone(), name), by);
        if let Some(old) = &old {
            // When it was written doesn't count.
            if t.stored(Some(old), "", &old.updated_at) == *old {
                return Ok(Some((id, None)));
            }
        }
        block_on(self.store.save_clinical(&self.project, &t)).map_err(|e| e.to_string())?;
        Ok(Some((
            id.clone(),
            Some(ProjectEdit::Clinical(vec![(id, old)])),
        )))
    }
}

/// Where the values of a method come from, as the project lists sources.
fn source(m: &Method) -> String {
    format!("method:{}", m.id)
}

/// A method's numbers as columns. What a number is out of differs from slide
/// to slide, so it has a column of its own, and so has the area it is about.
fn entries(numbers: &Value) -> Vec<Entry> {
    let mut out: Vec<Entry> = Vec::new();
    for n in numbers.as_array().into_iter().flatten() {
        let text = |key: &str| n[key].as_str().unwrap_or_default().trim().to_owned();
        let (name, of) = (text("name"), text("denominator"));
        let Some(value) = n["value"].as_f64() else {
            continue;
        };
        let mut put = |column: String, unit: Option<String>, value: String| {
            if out.iter().all(|e| e.column != column) {
                out.push(Entry {
                    column,
                    unit,
                    value,
                });
            }
        };
        put(name.clone(), Some(text("unit")), value.to_string());
        if !of.is_empty() {
            let of = of.strip_prefix("of ").unwrap_or(&of).to_owned();
            put(format!("{name}: out of"), None, of);
        }
        if let Some(a) = n["area_mm2"].as_f64() {
            put(
                format!("{name}: area looked at"),
                Some("mm²".into()),
                a.to_string(),
            );
        }
    }
    out
}

fn slides(n: usize) -> String {
    format!("{n} slide{}", if n == 1 { "" } else { "s" })
}

impl State {
    /// Which of these slides of the project a method can have, all of them
    /// where `ids` is none.
    pub(super) fn method_choice(&self, ids: Option<&[String]>) -> Result<Choice, String> {
        // The slide library counts as a project too, with the slides of all.
        let p = self.project.as_ref().filter(|p| !p.library_view);
        let p = p.ok_or("Open a project first: a method runs on the slides of one project.")?;
        for action in [Action::Annotate, Action::Organise] {
            p.access.check(action)?;
        }
        let states = block_on(p.store.phi_states(&p.id))
            .map_err(|e| format!("Could not read where the slides stand: {e}"))?;
        let states: std::collections::HashMap<_, _> =
            states.into_iter().map(|s| (s.slide, s.phi)).collect();
        let mut out = Choice {
            can: Vec::new(),
            cannot: Vec::new(),
        };
        let mut found = 0;
        for s in &p.slides {
            if ids.is_some_and(|ids| !ids.contains(&s.id)) {
                continue;
            }
            found += 1;
            let (slide, name) = (s.id.clone(), s.name.clone());
            match allowed(s, states.get(&s.id).map(String::as_str)) {
                Ok(_) => out.can.push((slide, name)),
                Err(why) => out.cannot.push(Not { slide, name, why }),
            }
        }
        let asked: Option<BTreeSet<&String>> = ids.map(|ids| ids.iter().collect());
        if asked.is_some_and(|a| a.len() > found) {
            return Err("some of these slides are not in the project".into());
        }
        Ok(out)
    }

    pub(super) fn run_on_many(
        &mut self,
        method: Method,
        params: Map<String, Value>,
        ids: Option<&[String]>,
    ) -> Result<Value, String> {
        if method.scope == Scope::Roi {
            return Err(format!(
                "{} works on one outlined area, so it runs on one slide at a time.",
                method.name
            ));
        }
        let planned = method.planned(&params)?;
        // The outlines of the open slide may be newer than what is saved.
        self.save_open_annotations();
        let choice = self.method_choice(ids)?;
        if choice.can.is_empty() {
            let why = choice.cannot.first().map(|n| &*n.why);
            return Err(format!(
                "None of these slides can be used. {}",
                why.unwrap_or("There are none.")
            ));
        }
        let p = self.project.as_ref().expect("checked");
        let batch = Batch {
            planned,
            params,
            store: p.store.clone(),
            project: p.id.clone(),
            source: p.source.clone(),
            by: self.actor(),
            total: choice.can.len(),
            waiting: choice.can.into(),
            now: None,
            done: Vec::new(),
            failed: Vec::new(),
            left_out: choice.cannot,
            layers: Vec::new(),
            values: Vec::new(),
            cancelled: false,
            stopped: None,
            method,
        };
        let status = batch.status();
        self.methods.batch = Some(batch);
        self.ctx.request_repaint();
        Ok(status)
    }

    /// Whether the batch's project is the open one.
    fn is_here(&self, b: &Batch) -> bool {
        let p = self.project.as_ref();
        p.is_some_and(|p| p.id == b.project && p.source == b.source)
    }

    /// One step of the run on many slides.
    pub(super) fn poll_batch(&mut self) {
        let Some(mut b) = self.methods.batch.take() else {
            return;
        };
        self.ctx
            .request_repaint_after(std::time::Duration::from_millis(100));
        let changed = self.advance(&mut b);
        if let Some(id) = changed.filter(|_| self.is_here(&b)) {
            self.slides_changed(std::slice::from_ref(&id));
            if self.open_project_slide_id().as_ref() == Some(&id) {
                self.sync_predictions();
                self.hidden.remove(&Layer::Predictions);
            }
        }
        let over = b.waiting.is_empty() || b.cancelled || b.stopped.is_some();
        if b.now.is_none() && over {
            return self.end_batch(b);
        }
        if !self.methods.window() {
            self.notice = Some(Notice::progress(b.words()));
        }
        self.methods.batch = Some(b);
    }

    /// Gives the slide that has results now.
    fn advance(&mut self, b: &mut Batch) -> Option<String> {
        let Some(mut now) = b.now.take() else {
            if b.cancelled || b.stopped.is_some() {
                return None;
            }
            let next = b.waiting.front().map(|w| w.0.clone());
            b.next(self.consent(), &self.ctx);
            return next.filter(|_| b.now.is_none());
        };
        let result = match &mut now.stage {
            Stage::Opening(job) => {
                let Some(info) = job.take() else {
                    b.now = Some(now);
                    return None;
                };
                if b.cancelled {
                    b.waiting.push_front((now.slide.id, now.slide.name));
                    return None;
                }
                let info = match info {
                    Ok(i) => now.slide.apply_to(&i),
                    Err(e) => {
                        b.fail(&now.slide, e);
                        return None;
                    }
                };
                let input = input_of(now.path.clone(), &info, &now.slide);
                if let Err(e) = reads(&b.method, input.modality) {
                    b.leave_out((now.slide.id, now.slide.name), e);
                    return None;
                }
                let consent = match b.may_start(self.consent()) {
                    Ok(c) => c,
                    Err(e) => {
                        b.waiting.push_front((now.slide.id, now.slide.name));
                        b.stopped = Some(e);
                        return None;
                    }
                };
                let request = Request {
                    slide: input,
                    standing: now.standing,
                    roi: None,
                    params: b.params.clone(),
                    annotations: now.outlines.take(),
                };
                match Run::start(&b.method, &consent, request) {
                    Ok(run) => {
                        now.stage = Stage::Running(run);
                        b.now = Some(now);
                    }
                    Err(e) => b.fail(&now.slide, e),
                }
                return None;
            }
            Stage::Running(run) => run.poll(),
        };
        let Some(result) = result else {
            b.now = Some(now);
            return None;
        };
        let slide = now.slide;
        let at = self.now().unwrap_or_default();
        let kept = result.and_then(|out| {
            b.keep_layers(&slide, &out, &at).map_err(Failure::Failed)?;
            Ok(json!(out.summary))
        });
        match kept {
            Ok(numbers) => {
                b.keep_values(&slide, &numbers);
                b.done.push(Done {
                    slide: slide.id.clone(),
                    name: slide.name,
                    numbers,
                    had: false,
                    reviewed: false,
                });
                return Some(slide.id);
            }
            Err(Failure::Cancelled) => b.waiting.push_front((slide.id, slide.name)),
            Err(Failure::Failed(e)) => b.fail(&slide, e),
        }
        None
    }

    fn end_batch(&mut self, mut b: Batch) {
        let (table, mut table_error) = match b.table() {
            Ok(t) => (t, None),
            Err(e) => (None, Some(e)),
        };
        let new = b.done.iter().filter(|d| !d.had).count();
        let mut edits = Vec::new();
        if !b.layers.is_empty() {
            edits.push(ProjectEdit::Predictions(std::mem::take(&mut b.layers)));
        }
        if !b.values.is_empty() {
            edits.push(ProjectEdit::Values(std::mem::take(&mut b.values)));
        }
        let table = table.map(|(id, edit)| {
            edits.extend(edit);
            id
        });
        // A run that went on takes back only what it added.
        let label = match new {
            0 => format!("Collect the numbers of {}", b.method.name),
            n => format!("Run {} on {}", b.method.name, slides(n)),
        };
        self.remember_edits_of((b.source.clone(), b.project.clone()), label, edits);
        if self.is_here(&b) {
            self.project_changed();
        }
        let state = match () {
            () if b.cancelled => "cancelled",
            () if b.done.is_empty() && (!b.failed.is_empty() || b.stopped.is_some()) => "failed",
            () => "done",
        };
        let not = |list: &[Not]| -> Vec<Value> {
            let one = |n: &Not| json!({ "slide": n.slide, "slide_name": n.name, "why": n.why });
            list.iter().take(NAMED).map(one).collect()
        };
        let done: Vec<Value> = b
            .done
            .iter()
            .take(NAMED)
            .map(|d| {
                json!({ "slide": d.slide, "slide_name": d.name,
                        "numbers": d.numbers, "from_an_earlier_run": d.had })
            })
            .collect();
        let mut last = json!({
            "state": state,
            "method": b.method.id,
            "name": b.method.name,
            "project": b.project,
            "settings": b.planned.changed,
            "limits": b.method.limits,
            "slides": {
                "asked": b.total,
                "waiting": b.waiting.len(),
                "done": b.done.len(),
                "from_an_earlier_run": b.done.len() - new,
                "failed": b.failed.len(),
                "left_out": b.left_out.len(),
            },
            "results": done,
            "failed": not(&b.failed),
            "left_out": not(&b.left_out),
            "table": table,
            "layers": b.planned.layers,
        });
        if let Some(e) = b.stopped.take() {
            last["stopped"] = json!(e);
        }
        if let Some(e) = table_error.take() {
            last["table_error"] = json!(e);
        }
        let mut words = format!("{}: {} done", b.method.name, slides(b.done.len()));
        if !b.failed.is_empty() {
            words += &format!(", {} failed", b.failed.len());
        }
        if !b.waiting.is_empty() {
            words += &format!(", {} not run", b.waiting.len());
        }
        // An open window says so itself, and the notice would cover it.
        let window = self.methods.window();
        self.notice = (!window).then(|| match state {
            "failed" => Notice::error(words),
            _ => Notice::news(words),
        });
        self.log.push(
            self.actor,
            "method.finished",
            &json!({ "method": b.method.id }),
            &Ok(last.clone()),
            actions::now_rfc3339(),
        );
        self.methods.ended(last);
        self.ctx.request_repaint();
    }
}

/// The outlines a method asks for, from the project.
fn saved_outlines(b: &Batch, slide: &Slide) -> Result<Option<Value>, String> {
    let classes = b.method.annotation_classes();
    if classes.is_empty() {
        return Ok(None);
    }
    let saved = block_on(b.store.load_annotations(&b.project, &slide.id))
        .map_err(|e| format!("Could not read its outlines: {e}"))?;
    let all = patina_core::geojson::parse(&saved.features)?.0;
    Ok(Some(outlines(classes, &all)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn undo_leaves_a_layer_that_was_changed_since() {
        let store = patina_core::project::MemoryStore::new();
        store.add_project("p", "P");
        let p = "p".to_owned();
        let layer = |score: f64| {
            let v = json!({ "id": "method:x:1.points", "name": "X", "kind": "points",
                            "points": [{ "x": 1, "y": 1, "score": score }] });
            PredictionLayer::from_json(&v, None).unwrap()
        };
        let edit = |slide: &str| LayerEdit {
            slide: slide.into(),
            name: format!("Slide {slide}"),
            id: "method:x:1.points".into(),
            to: None,
            now: Some(layer(0.5).content_fingerprint()),
        };
        let there = |slide: &str| block_on(store.list_predictions(&p, &slide.to_owned())).unwrap();
        for (slide, score) in [("a", 0.5), ("b", 0.9)] {
            let l = layer(score);
            block_on(store.save_prediction(&p, &slide.into(), &l.id, Some(l.encode()))).unwrap();
        }
        let undo = ProjectEdit::Predictions(vec![edit("a"), edit("b")]);
        let made = block_on(undo.make(&store, &p)).unwrap();
        assert!(there("a").is_empty());
        assert_eq!(there("b").len(), 1);
        assert_eq!(
            made.left_out,
            ["A layer on Slide b was changed since and stays"]
        );
        block_on(made.back.make(&store, &p)).unwrap();
        assert_eq!(there("a").len(), 1);
    }

    #[test]
    fn what_a_number_is_out_of_does_not_name_its_column() {
        let n = json!([
            { "name": "Share", "value": 12.5, "unit": "%", "denominator": "of 80 patches",
              "area_mm2": 2.0 },
            { "name": "Highest score", "value": 0.9 },
        ]);
        let all = entries(&n);
        let shown: Vec<(&str, Option<&str>, &str)> = all
            .iter()
            .map(|e| (&*e.column, e.unit.as_deref(), &*e.value))
            .collect();
        assert_eq!(
            shown,
            [
                ("Share", Some("%"), "12.5"),
                ("Share: out of", None, "80 patches"),
                ("Share: area looked at", Some("mm²"), "2"),
                ("Highest score", Some(""), "0.9"),
            ]
        );
    }
}
