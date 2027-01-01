//! Undo for everything but the shapes, which keep their own steps
//! ([`Annotations::undo`](patina_core::annotation::Annotations::undo)):
//! how a slide is shown, what its cells were made into, and changes to the
//! open project. All steps are numbered from one count
//! ([`next_step`]), so ⌘Z takes back whichever change came last.

use std::sync::{Arc, Weak};

use patina_api::undo::ProjectEdit;
use patina_core::annotation::next_step;
use patina_core::detection::Marks;
use patina_core::{ChannelDisplay, Detections, DisplaySettings, PatinaError, TileSource};
use serde_json::Value;

use super::cell_sets::SetChange;
use super::compare::OnCanvas;
use super::{OpenSlide, State};
use crate::loader::block_on;
use crate::notes::{Verdict, restore_verdict, verdict, verdict_label};
use crate::viewer::Viewer;

/// Outcome of saving undone/redone detections to a remote server (#753).
pub(super) enum UndoDetectionsError {
    /// Another device saved different detections since.
    Conflict,
    /// The server could not be reached or refused for another reason.
    Other(String),
}

/// Most steps kept, and most of those with a class for every cell.
const STEPS: usize = 100;
const CELL_STEPS: usize = 20;
/// Most of those that keep other cells, with their outlines and
/// measurements.
const SWAPPED_STEPS: usize = 3;
/// Most memory that the prediction layers in the steps may take.
const LAYER_BYTES: usize = 256 << 20;

/// Changes with the same name less than this many seconds apart, or while
/// the mouse is down, are one step: a slider moved, a colour picked.
const SAME: f64 = 1.0;

/// What Undo takes back while an outline is being clicked.
const CORNER: &str = "last corner";

struct Step {
    step: u64,
    label: String,
    /// When it was last added to, in egui's seconds.
    at: f64,
    what: What,
}

/// In each, `to` is what taking the step back brings, and `now` what it is
/// until then.
enum What {
    Look {
        slide: Weak<dyn TileSource>,
        to: DisplaySettings,
        now: DisplaySettings,
    },
    Cells {
        slide: Weak<dyn TileSource>,
        to: Box<Marks>,
        now: Box<Marks>,
    },
    /// Cells that were found, measured or taken off the slide.
    Swapped {
        slide: Weak<dyn TileSource>,
        /// What the slide had, or once undone, what it had after.
        to: Box<Detections>,
        now: Box<Marks>,
    },
    /// A person's decision on an agent's finding.
    Finding {
        slide: Weak<dyn TileSource>,
        id: String,
        to: Box<Verdict>,
        now: Box<Verdict>,
        /// The step of the shape that the finding was made into. The two
        /// go and come back together.
        shape: Option<u64>,
    },
    /// A pixel classifier that was trained again. Kept in a file of its
    /// own, whatever slide or project is open.
    #[cfg(not(target_arch = "wasm32"))]
    Classifier {
        file: std::path::PathBuf,
        /// What the file held, or none where there was no file.
        to: Option<String>,
    },
    /// The anatomy a model outlined on a scan, or the features measured on
    /// it, kept in a file of its own.
    #[cfg(not(target_arch = "wasm32"))]
    Anatomy {
        /// Series Instance UID of the scan.
        series: String,
        file: std::path::PathBuf,
        /// What the file held, or none where there was no file.
        to: Option<Vec<u8>>,
    },
    /// Prediction layers added, replaced or removed on the open slide.
    Prediction {
        slide: Weak<dyn TileSource>,
        /// Several where a method gave them together.
        layers: Vec<SetChange>,
    },
    /// Kept sets of cells that changed, and with them the current cells:
    /// what those were, or once undone, what they were after.
    Sets {
        slide: Weak<dyn TileSource>,
        sets: Vec<SetChange>,
        cells: Option<(Box<Detections>, Box<Marks>)>,
    },
    Project {
        /// Where the project is, and its id there.
        project: (String, String),
        edits: Vec<ProjectEdit>,
    },
    /// What Undo can't take back, such as signing a slide off. Undo says
    /// why, once, and leaves what came before alone.
    Final {
        project: (String, String),
        why: String,
    },
}

#[derive(Default)]
pub(super) struct History {
    done: Vec<Step>,
    undone: Vec<Step>,
}

/// Which step is next.
#[derive(Clone, Copy)]
enum Next {
    Shapes,
    Step(usize),
}

fn is(slide: &OpenSlide, w: &Weak<dyn TileSource>) -> bool {
    w.ptr_eq(&Arc::downgrade(&slide.source))
}

impl State {
    /// Where the slide of a step is shown.
    fn shown_at(&self, w: &Weak<dyn TileSource>) -> Option<OnCanvas> {
        let here = |at: &OnCanvas| self.on_canvas(*at).is_some_and(|s| is(s, w));
        (0..self.compare.pane_count())
            .map(OnCanvas::Pane)
            .find(here)
            .or_else(|| Some(OnCanvas::Overlay).filter(here))
    }

    fn this_project(&self) -> Option<(String, String)> {
        let p = self.project.as_ref()?;
        Some((p.source.clone(), p.id.clone()))
    }

    /// Whether what a step changed is still here.
    fn reachable(&self, s: &Step) -> bool {
        match &s.what {
            What::Look { slide, .. } => self.shown_at(slide).is_some(),
            What::Cells { slide, .. }
            | What::Swapped { slide, .. }
            | What::Finding { slide, .. }
            | What::Sets { slide, .. }
            | What::Prediction { slide, .. } => self.slide.as_ref().is_some_and(|s| is(s, slide)),
            #[cfg(not(target_arch = "wasm32"))]
            What::Classifier { .. } => true,
            #[cfg(not(target_arch = "wasm32"))]
            What::Anatomy { series, .. } => self.has_series(series),
            What::Project { project, .. } | What::Final { project, .. } => {
                self.this_project().as_ref() == Some(project)
            }
        }
    }

    fn last(&self, steps: &[Step]) -> Option<usize> {
        steps.iter().rposition(|s| self.reachable(s))
    }

    /// Whether Undo and Redo are about the corners of an outline that a person
    /// is clicking. An agent's leave those alone.
    fn on_corners(&self) -> bool {
        self.draw.corners().is_some() && self.actor != crate::Source::Agent
    }

    /// Put away the shape being drawn; false when there is none. An outline
    /// that was clicked and has corners enough is kept, and a message says so.
    pub(super) fn stop_drawing(&mut self) -> bool {
        let clicked = self.draw.corners().is_some();
        if !clicked || self.selection_mode {
            return self.draw.cancel();
        }
        let what = self.tool.name();
        if let Some(args) = self.draw.stop() {
            // It is the person's, also where an agent's command ended it.
            let actor = std::mem::replace(&mut self.actor, crate::Source::User);
            let result = crate::objects::add(self, &args);
            match &result {
                Ok(_) => self.say_did(format!("Kept the {what} you were drawing")),
                Err(e) => {
                    self.notice = Some(crate::toasts::Notice::error(format!(
                        "The {what} was not kept: {e}"
                    )));
                }
            }
            let time = crate::actions::now_rfc3339();
            self.log
                .push(self.actor, "objects.add", &args, &result, time);
            self.actor = actor;
        }
        true
    }

    /// Say that finding cells took the classes of `n` of those it replaced.
    pub(super) fn say_classes_lost(&mut self, n: usize) {
        if n > 0 {
            let had = if n == 1 { "a class" } else { "classes" };
            self.say_did(format!(
                "Finding cells replaced {} that had {had}. The new ones have none until you classify them again",
                cells(n)
            ));
        }
    }

    /// Say how many cells lost their class when they were classified by one
    /// measurement, which its answer has.
    pub(super) fn say_classes_replaced(&mut self, answer: &Value) {
        if let Some(did) = classes_replaced(answer) {
            self.say_did(did);
        }
    }

    fn next_undo(&self) -> Option<(u64, Next)> {
        let steps = &self.history.done;
        let shapes = self.slide.as_ref().and_then(|s| s.annotations.undo_step());
        let shapes = shapes.map(|n| (n, Next::Shapes));
        let step = self.last(steps).map(|i| (steps[i].step, Next::Step(i)));
        shapes.into_iter().chain(step).max_by_key(|(n, _)| *n)
    }

    fn next_redo(&self) -> Option<(u64, Next)> {
        let steps = &self.history.undone;
        let shapes = self.slide.as_ref().and_then(|s| s.annotations.redo_step());
        let shapes = shapes.map(|n| (n, Next::Shapes));
        let step = self.last(steps).map(|i| (steps[i].step, Next::Step(i)));
        let mut next = shapes.into_iter().chain(step).min_by_key(|(n, _)| *n)?;
        // A shape made from a finding comes back with the decision.
        if matches!(next.1, Next::Shapes)
            && let Some(i) = steps.iter().rposition(
                |s| matches!(s.what, What::Finding { shape, .. } if shape == Some(next.0)),
            )
        {
            next.1 = Next::Step(i);
        }
        // After another change there is nothing to do again.
        let changed = self.next_undo().is_some_and(|(n, _)| n > next.0);
        (!changed).then_some(next)
    }

    /// The step that Undo takes back next.
    pub(super) fn undo_step(&self) -> Option<u64> {
        // No message is about a corner, so none offers Undo meanwhile.
        if self.on_corners() {
            return None;
        }
        Some(self.next_undo()?.0)
    }

    /// Say that a drag moved a shape, with Undo beside it.
    pub(super) fn say_moved(&mut self) {
        if let Some(s) = &self.slide {
            self.say_did(crate::objects::moved(&s.annotations));
        }
    }

    /// Say what the last change was, with Undo beside it.
    pub(super) fn say_did(&mut self, did: String) {
        let (step, now) = (self.undo_step(), self.ctx.input(|i| i.time));
        self.toasts.did(did, step, step, now);
        self.ctx.request_repaint();
    }

    pub(super) fn label_of_undo(&self) -> Option<String> {
        if self.on_corners() {
            return Some(CORNER.to_owned());
        }
        let a = || self.slide.as_ref()?.annotations.undo_label();
        match self.next_undo()?.1 {
            Next::Shapes => a().map(str::to_owned),
            Next::Step(i) => Some(self.history.done[i].label.clone()),
        }
    }

    pub(super) fn label_of_redo(&self) -> Option<String> {
        if self.on_corners() {
            return self.draw.corner_undone().then(|| CORNER.to_owned());
        }
        let a = || self.slide.as_ref()?.annotations.redo_label();
        match self.next_redo()?.1 {
            Next::Shapes => a().map(str::to_owned),
            Next::Step(i) => Some(self.history.undone[i].label.clone()),
        }
    }

    fn add_step(&mut self, label: String, what: What) {
        let (at, held) = self.ctx.input(|i| (i.time, i.pointer.any_down()));
        let shapes = self.slide.as_ref().and_then(|s| s.annotations.undo_step());
        let h = &mut self.history;
        h.undone.clear();
        if let Some(last) = h.done.last_mut()
            && last.label == label
            && shapes.is_none_or(|n| n < last.step)
            && (held || at - last.at < SAME)
        {
            let joined = match (&mut last.what, &what) {
                (
                    What::Look { slide, to, now },
                    What::Look {
                        slide: s, now: n, ..
                    },
                ) if slide.ptr_eq(s) => {
                    now.clone_from(n);
                    Some(to == now)
                }
                (
                    What::Cells { slide, to, now },
                    What::Cells {
                        slide: s, now: n, ..
                    },
                ) if slide.ptr_eq(s) => {
                    now.clone_from(n);
                    Some(to == now)
                }
                _ => None,
            };
            if let Some(nothing) = joined {
                last.at = at;
                if nothing {
                    h.done.pop();
                }
                return;
            }
        }
        h.done.push(Step {
            step: next_step(),
            label,
            at,
            what,
        });
        // A slide that was closed never comes back as the same one.
        h.done.retain(|s| match &s.what {
            What::Look { slide, .. }
            | What::Cells { slide, .. }
            | What::Swapped { slide, .. }
            | What::Finding { slide, .. }
            | What::Sets { slide, .. }
            | What::Prediction { slide, .. } => slide.strong_count() > 0,
            #[cfg(not(target_arch = "wasm32"))]
            What::Classifier { .. } | What::Anatomy { .. } => true,
            What::Project { .. } | What::Final { .. } => true,
        });
        #[cfg(not(target_arch = "wasm32"))]
        keep(&mut h.done, SWAPPED_STEPS, |w| {
            matches!(w, What::Anatomy { .. })
        });
        keep(&mut h.done, 10, |w| matches!(w, What::Prediction { .. }));
        keep_layers(&mut h.done, LAYER_BYTES);
        keep(&mut h.done, CELL_STEPS, |w| matches!(w, What::Cells { .. }));
        keep_swapped(&mut h.done);
        if h.done.len() > STEPS {
            h.done.remove(0);
        }
    }

    /// How the slide that display commands change is shown.
    pub(super) fn target_look(&self) -> Option<DisplaySettings> {
        let at = self.target();
        let s = self.on_canvas(at)?;
        Some(DisplaySettings {
            adjust: self.shown_adjust(at),
            channels: s.displays.clone(),
            views: s.views.clone(),
        })
    }

    /// Someone changed how the target slide is shown; it was `before`.
    pub(super) fn remember_look(&mut self, before: Option<DisplaySettings>) {
        let (Some(to), Some(now)) = (before, self.target_look()) else {
            return;
        };
        if to == now {
            return;
        }
        let Some(s) = self.on_canvas(self.target()) else {
            return;
        };
        let names = match &s.info().channels {
            patina_core::Channels::Multi { channels, .. } => {
                channels.iter().map(|c| c.name.clone()).collect()
            }
            patina_core::Channels::Rgb => Vec::new(),
        };
        let slide = Arc::downgrade(&s.source);
        self.add_step(look_label(&to, &now, &names), What::Look { slide, to, now });
    }

    /// What is said about the open slide's cells, before a command that may
    /// change it.
    pub(super) fn cell_marks(&self) -> Option<(Weak<dyn TileSource>, u64, Marks)> {
        let s = self.slide.as_ref().filter(|s| !s.detections.is_empty())?;
        let d = &s.detections;
        Some((Arc::downgrade(&s.source), d.generation(), d.marks()))
    }

    /// The command `label` ran with these arguments, on cells that were
    /// `before`.
    pub(super) fn remember_cells(
        &mut self,
        label: &str,
        args: &Value,
        before: (Weak<dyn TileSource>, u64, Marks),
    ) {
        let (slide, generation, to) = before;
        let Some(s) = self.slide.as_ref().filter(|s| is(s, &slide)) else {
            return;
        };
        if s.detections.generation() == generation {
            return;
        }
        let now = s.detections.marks();
        if now == to || !now.same_cells(&to) {
            return;
        }
        let of = args["marker"].as_str().or(args["name"].as_str());
        let of = of.or(args["by"].as_str());
        let label = match of {
            Some(n) => format!("{label} {n}"),
            None => label.to_owned(),
        };
        // Each gene added to others is a step of its own.
        let with = args["with"].as_array().into_iter().flatten();
        let label = with.filter_map(Value::as_str).fold(label, |l, n| {
            format!("{l}, {}", n.trim_start_matches("Gene: "))
        });
        self.add_step(
            label,
            What::Cells {
                slide,
                to: Box::new(to),
                now: Box::new(now),
            },
        );
    }

    /// `removed` of the open slide's cells were taken off it; they were
    /// `before`.
    pub(super) fn remember_cleared(&mut self, before: Detections, removed: usize) {
        self.remember_swapped(format!("Clear {}", cells(removed)), before);
    }

    /// The open slide got other cells, or other measurements; it had
    /// `before`.
    pub(super) fn remember_swapped(&mut self, label: String, before: Detections) {
        let Some(s) = &self.slide else { return };
        let what = What::Swapped {
            slide: Arc::downgrade(&s.source),
            to: Box::new(before),
            now: Box::new(s.detections.marks()),
        };
        self.add_step(label, what);
    }

    /// The classifier kept in `file` was trained again; the file held
    /// `before`.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn remember_classifier(
        &mut self,
        label: String,
        file: std::path::PathBuf,
        before: String,
    ) {
        let to = Some(before);
        if std::fs::read_to_string(&file).ok() != to {
            self.add_step(label, What::Classifier { file, to });
        }
    }

    /// The anatomy outlined on `series` is kept in `file`, which held
    /// `before`.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn remember_anatomy(
        &mut self,
        label: &str,
        series: String,
        file: std::path::PathBuf,
        before: Option<Vec<u8>>,
    ) {
        let to = before;
        self.add_step(label.to_owned(), What::Anatomy { series, file, to });
    }

    /// The decision on finding `id` before a command that may change it.
    pub(super) fn finding_now(&self, id: &str) -> Option<FindingBefore> {
        Some(FindingBefore {
            slide: Arc::downgrade(&self.slide.as_ref()?.source),
            verdict: verdict(self, id)?,
            id: id.to_owned(),
            shapes: self.shapes_step(),
        })
    }

    /// A command ran that may have changed the decision on a finding.
    pub(super) fn remember_finding(&mut self, before: FindingBefore) {
        let FindingBefore {
            slide,
            id,
            verdict: to,
            shapes,
        } = before;
        let Some(now) = verdict(self, &id).filter(|now| *now != to) else {
            return;
        };
        let what = What::Finding {
            slide,
            to: Box::new(to),
            shape: self.shapes_step().filter(|n| Some(*n) != shapes),
            now: Box::new(now.clone()),
            id: id.clone(),
        };
        self.add_step(verdict_label(self, &id, &now), what);
    }

    fn shapes_step(&self) -> Option<u64> {
        self.slide.as_ref()?.annotations.undo_step()
    }

    /// Bring a finding from the decision `now` back to `to`, with the shape
    /// it was made into.
    fn go_back_on_finding(
        &mut self,
        id: &str,
        to: &Verdict,
        shape: Option<u64>,
        again: bool,
    ) -> Result<(), String> {
        let shapes = |s: &mut Self, again: bool| {
            let Some(a) = s.slide.as_mut().map(|s| &mut s.annotations) else {
                return false;
            };
            let next = if again { a.redo_step() } else { a.undo_step() };
            if shape.is_none() || next != shape {
                return false;
            }
            if again { a.redo() } else { a.undo() }.is_some()
        };
        // The decision names the shape, so the shape is there while it holds.
        let back = again && shapes(self, true);
        let done = restore_verdict(self, id, to);
        if done.is_err() && back {
            shapes(self, false);
        }
        done?;
        if !again {
            shapes(self, false);
        }
        Ok(())
    }

    /// A command changed the open project.
    pub(super) fn remember_edits(&mut self, label: String, edits: Vec<ProjectEdit>) {
        if let Some(project) = self.this_project()
            && !edits.is_empty()
        {
            self.add_step(label, What::Project { project, edits });
        }
    }

    /// A person did what Undo can't take back.
    pub(super) fn remember_for_good(&mut self, label: String, why: String) {
        if let Some(project) = self.this_project() {
            self.add_step(label, What::Final { project, why });
        }
    }

    /// The same for a project that may not be the open one any more.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn remember_edits_of(
        &mut self,
        project: (String, String),
        label: String,
        edits: Vec<ProjectEdit>,
    ) {
        if !edits.is_empty() {
            self.add_step(label, What::Project { project, edits });
        }
    }

    /// A prediction layer was added, replaced or removed on the open slide.
    pub(super) fn remember_prediction(
        &mut self,
        label: impl Into<String>,
        layer_id: String,
        before: Option<patina_core::PredictionLayer>,
        after: Option<patina_core::PredictionLayer>,
    ) {
        let change = SetChange {
            id: layer_id,
            to: before,
            now: after,
        };
        self.remember_predictions(label.into(), vec![change]);
    }

    /// The same for several that belong together: one step takes them back.
    pub(super) fn remember_predictions(&mut self, label: String, layers: Vec<SetChange>) {
        let Some(s) = &self.slide else { return };
        let slide = Arc::downgrade(&s.source);
        self.add_step(label, What::Prediction { slide, layers });
    }

    /// Bring every layer from `to` to `now`, in the project and on screen:
    /// all of them or none. Refused if one was saved elsewhere since.
    pub(super) fn put_predictions(&mut self, layers: &[SetChange]) -> Result<(), String> {
        for c in layers {
            self.prediction_is(&c.id, c.to.as_ref())?;
        }
        for (k, c) in layers.iter().enumerate() {
            if let Err(e) = self.save_prediction_to_store(&c.id, c.now.as_ref()) {
                for c in &layers[..k] {
                    if let Err(e) = self.save_prediction_to_store(&c.id, c.to.as_ref()) {
                        log::warn!("{e}");
                    }
                }
                return Err(e);
            }
        }
        self.show_predictions(layers);
        Ok(())
    }

    /// Bring every layer to `now` on screen.
    fn show_predictions(&mut self, layers: &[SetChange]) {
        let Some(s) = &mut self.slide else { return };
        for c in layers.iter().filter(|c| c.now.is_none()) {
            s.predictions.remove(&c.id);
        }
        // Last gone, first back: each finds the view it left.
        for layer in layers.iter().rev().filter_map(|c| c.now.as_ref()) {
            s.predictions.put_back(layer.clone());
        }
    }

    /// Take away every layer of the run that made `id`, as one step.
    pub(super) fn remove_run(&mut self, id: &str) -> Result<Value, String> {
        let s = self.slide.as_ref().ok_or("no slide open")?;
        let ids = s.predictions.same_run(id);
        let gone = |id: &String| SetChange {
            id: id.clone(),
            to: s.predictions.get(id).map(|e| e.layer.clone()),
            now: None,
        };
        let changes: Vec<SetChange> = ids.iter().map(gone).collect();
        let name = s.predictions.get(id).map(|e| e.layer.name.clone());
        self.put_predictions(&changes)?;
        let name = name.unwrap_or_default();
        if self.project.as_ref().is_some_and(|p| p.open.is_some()) {
            self.notify(format!("Moved the run of {name} to the trash"));
        }
        let label = format!("Remove the run of {name}");
        self.remember_predictions(label, changes);
        self.ctx.request_repaint();
        Ok(serde_json::json!({ "removed": ids }))
    }

    /// Sets of cells were changed, and with them the open slide's cells if
    /// `cells` says what those were.
    pub(super) fn remember_sets(
        &mut self,
        label: String,
        sets: Vec<SetChange>,
        cells: Option<(Detections, Marks)>,
    ) {
        let Some(s) = &self.slide else { return };
        let what = What::Sets {
            slide: Arc::downgrade(&s.source),
            sets,
            cells: cells.map(|(to, now)| (Box::new(to), Box::new(now))),
        };
        self.add_step(label, what);
    }

    /// Undo the last change, or with `again` redo the last one undone.
    pub(super) fn go_back(&mut self, again: bool) -> Result<Option<String>, String> {
        if self.on_corners() {
            return Ok(self.draw.step_corner(again).then(|| CORNER.to_owned()));
        }
        let next = if again {
            self.next_redo()
        } else {
            self.next_undo()
        };
        let Some((step, next)) = next else {
            return Ok(None);
        };
        let Next::Step(i) = next else {
            self.check_may_annotate()?;
            let Some(s) = &mut self.slide else {
                return Ok(None);
            };
            let locked = |a: &&patina_core::Annotation| a.locked;
            let ids = s.annotations.all().iter().filter(locked);
            let ids: Vec<String> = ids.map(|a| a.id.clone()).collect();
            let label = if again {
                s.annotations.redo()
            } else {
                s.annotations.undo()
            };
            self.toasts.undid();
            // A lock was there to keep the shape safe, and only a small
            // padlock shows that it has gone.
            if let Some(said) = crate::objects::unlocked(&s.annotations, &ids, again) {
                let (at, now) = (self.undo_step(), self.ctx.input(|i| i.time));
                self.toasts.did(said, step.into(), at, now);
            }
            return Ok(label);
        };
        let h = &mut self.history;
        let mut s = if again { &mut h.undone } else { &mut h.done }.remove(i);
        let label = s.label.clone();
        let verb = if again { "redone" } else { "undone" };
        let result = match &mut s.what {
            What::Look { slide, to, now } => {
                std::mem::swap(to, now);
                if let Some(at) = self.shown_at(slide) {
                    self.show_as(at, now.clone());
                }
                Ok(())
            }
            // Colouring the cells by a gene is one of these. It needs no
            // right to save: without it neither the change nor this is saved.
            What::Cells { slide: _, to, now } => {
                let Some(d) = self.slide.as_ref().map(|s| &s.detections) else {
                    return Err("no slide is open".to_owned());
                };
                // Someone else's change, or a new detection, stays.
                if d.marks() != **now {
                    return Err(changed_since(&label, verb));
                }
                let mut next = d.clone();
                if !next.set_marks(to) {
                    return Err(changed_since(&label, verb));
                }
                match self.save_detections_over(&next) {
                    Ok(()) => {
                        let d = &mut self.slide.as_mut().expect("checked").detections;
                        d.set_marks(to);
                        std::mem::swap(to, now);
                        self.mark_detections_saved();
                        Ok(())
                    }
                    Err(UndoDetectionsError::Conflict) => Err(changed_since(&label, verb)),
                    Err(UndoDetectionsError::Other(e)) => {
                        let h = &mut self.history;
                        if again { &mut h.undone } else { &mut h.done }.insert(i, s);
                        return Err(format!("\"{label}\" could not be {verb}: {e}"));
                    }
                }
            }
            // Like clearing them, this needs no right to save: without it
            // neither is saved.
            What::Swapped { slide: _, to, now } => {
                let Some(d) = self.slide.as_ref().map(|s| &s.detections) else {
                    return Err("no slide is open".to_owned());
                };
                if d.marks() != **now {
                    return Err(changed_since(&label, verb));
                }
                match self.save_detections_over(to) {
                    Ok(()) => {
                        let d = &mut self.slide.as_mut().expect("checked").detections;
                        let was = d.exchange(std::mem::take(&mut **to));
                        **now = d.marks();
                        **to = was;
                        self.mark_detections_saved();
                        Ok(())
                    }
                    Err(UndoDetectionsError::Conflict) => Err(changed_since(&label, verb)),
                    Err(UndoDetectionsError::Other(e)) => {
                        let h = &mut self.history;
                        if again { &mut h.undone } else { &mut h.done }.insert(i, s);
                        return Err(format!("\"{label}\" could not be {verb}: {e}"));
                    }
                }
            }
            What::Finding {
                id, to, now, shape, ..
            } => {
                if verdict(self, id).as_ref() != Some(&**now) {
                    return Err(format!(
                        "The finding has changed since, so \"{label}\" can't be {verb}"
                    ));
                }
                if let Err(e) = self.go_back_on_finding(id, to, *shape, again) {
                    // A server that can't be reached may be back, and what
                    // an agent may not do a person may.
                    let h = &mut self.history;
                    if again { &mut h.undone } else { &mut h.done }.insert(i, s);
                    return Err(format!("\"{label}\" could not be {verb}: {e}"));
                }
                std::mem::swap(to, now);
                // The note may be out of sight.
                self.notify(done_again(&label, verb));
                Ok(())
            }
            #[cfg(not(target_arch = "wasm32"))]
            What::Classifier { file, to } => {
                // It may have been scored or trained elsewhere since: what
                // is there now is kept for the way back.
                let now = std::fs::read_to_string(&*file).ok();
                let put = match &*to {
                    Some(text) => std::fs::write(&*file, text),
                    None => std::fs::remove_file(&*file),
                };
                if let Err(e) = put {
                    let h = &mut self.history;
                    if again { &mut h.undone } else { &mut h.done }.insert(i, s);
                    return Err(format!("\"{label}\" could not be {verb}: {e}"));
                }
                *to = now;
                crate::pixels::refresh(self);
                self.notify(done_again(&label, verb));
                Ok(())
            }
            #[cfg(not(target_arch = "wasm32"))]
            What::Anatomy { file, to, .. } => {
                let now = std::fs::read(&*file).ok();
                if let Err(e) = super::anatomy::put(file, to.as_deref()) {
                    let h = &mut self.history;
                    if again { &mut h.undone } else { &mut h.done }.insert(i, s);
                    return Err(format!("\"{label}\" could not be {verb}: {e}"));
                }
                *to = now;
                if let Some(v) = &mut self.series {
                    if file.extension().is_some_and(|e| e == "json") {
                        v.features.keep(file);
                    } else {
                        v.outlines.keep(file, &self.ctx);
                    }
                }
                self.notify(done_again(&label, verb));
                Ok(())
            }
            What::Prediction { slide: _, layers } => {
                self.check_may_annotate()?;
                let turn = |layers: &mut Vec<SetChange>| {
                    for c in layers {
                        std::mem::swap(&mut c.to, &mut c.now);
                    }
                };
                // Put back from the trash already: there is nothing left to do.
                let there = |c: &SetChange| self.prediction_is(&c.id, c.to.as_ref()).is_ok();
                if layers.iter().all(there) {
                    turn(layers);
                    self.show_predictions(layers);
                    self.notify(done_again(&label, verb));
                } else {
                    // Someone saved a layer since: putting the old one back
                    // would lose theirs, so this step is over.
                    for c in &*layers {
                        if let Err(e) = self.prediction_is(&c.id, c.now.as_ref()) {
                            return Err(format!("\"{label}\" could not be {verb}: {e}"));
                        }
                    }
                    turn(layers);
                    if let Err(e) = self.put_predictions(layers) {
                        turn(layers);
                        let h = &mut self.history;
                        if again { &mut h.undone } else { &mut h.done }.insert(i, s);
                        return Err(format!("\"{label}\" could not be {verb}: {e}"));
                    }
                    self.notify(done_again(&label, verb));
                }
                Ok(())
            }
            What::Sets { sets, cells, .. } => {
                self.check_may_annotate()?;
                let d = self.slide.as_ref().map(|s| &s.detections);
                if let Some((_, now)) = cells
                    && d.is_none_or(|d| d.marks() != **now)
                {
                    return Err(changed_since(&label, verb));
                }
                let turn = |sets: &mut Vec<SetChange>| {
                    for c in sets {
                        std::mem::swap(&mut c.to, &mut c.now);
                    }
                };
                turn(sets);
                let to = cells.as_ref().map(|(to, _)| (**to).clone());
                match self.put_sets(sets, to) {
                    Ok(was) => {
                        *cells = was.map(|(to, now)| (Box::new(to), Box::new(now)));
                        self.notify(done_again(&label, verb));
                        Ok(())
                    }
                    Err(UndoDetectionsError::Conflict) => Err(changed_since(&label, verb)),
                    Err(UndoDetectionsError::Other(e)) => {
                        turn(sets);
                        let h = &mut self.history;
                        if again { &mut h.undone } else { &mut h.done }.insert(i, s);
                        return Err(format!("\"{label}\" could not be {verb}: {e}"));
                    }
                }
            }
            What::Final { why, .. } => {
                let why = why.clone();
                // It is for the person to read; an agent's Undo stops here.
                if self.actor == crate::Source::Agent {
                    self.history.done.insert(i, s);
                }
                return Err(why);
            }
            What::Project { edits, .. } => {
                let taken = std::mem::take(edits);
                match self.make_edits(taken, &label, verb) {
                    Ok(back) => {
                        *edits = back;
                        Ok(())
                    }
                    Err((e, left)) => {
                        if !left.is_empty() {
                            *edits = left;
                            let h = &mut self.history;
                            if again { &mut h.undone } else { &mut h.done }.insert(i, s);
                        }
                        return Err(e);
                    }
                }
            }
        };
        result?;
        let h = &mut self.history;
        if again { &mut h.done } else { &mut h.undone }.push(s);
        Ok(Some(label))
    }

    fn check_may_annotate(&self) -> Result<(), String> {
        match self.project.as_ref().filter(|p| !p.access.is_local()) {
            Some(p) => p.access.check(patina_core::Action::Annotate),
            None => Ok(()),
        }
    }

    /// Show the slide at `at` as `d`.
    fn show_as(&mut self, at: OnCanvas, d: DisplaySettings) {
        let before = self.compare.target.replace(at);
        self.set_target_adjust(d.adjust);
        if let Some(s) = self.target_slide_mut() {
            s.views = d.views;
            if s.displays.len() == d.channels.len() && s.displays != d.channels {
                s.displays_edited = true;
                s.set_displays(d.channels);
            }
        }
        self.compare.target = before;
    }

    /// Make edits to the open project, and give those that take them back.
    /// An error comes with the edits worth trying again.
    fn make_edits(
        &mut self,
        edits: Vec<ProjectEdit>,
        label: &str,
        verb: &str,
    ) -> Result<Vec<ProjectEdit>, (String, Vec<ProjectEdit>)> {
        let open = self.open_project_slide_id();
        for e in &edits {
            if open.as_ref().is_some_and(|o| e.removes().contains(o)) {
                let why = "close the slide before removing it from the project";
                return Err((why.into(), edits));
            }
            if let ProjectEdit::Restore(entries) = e {
                for (entry, _) in entries {
                    if let Err(why) = crate::project_cmds::fits_open_slide(self, entry) {
                        return Err((why, edits));
                    }
                }
            }
        }
        let Some((store, id)) = self.project() else {
            return Err(("no project is open".into(), edits));
        };
        let (mut back, mut said) = (Vec::new(), Vec::new());
        let mut failed = None;
        let mut edits = std::collections::VecDeque::from(edits);
        while let Some(e) = edits.pop_front() {
            match block_on(e.make(store.as_ref(), &id)) {
                Ok(made) => {
                    for (before, after) in &made.renamed {
                        let h = &mut self.history;
                        let steps = h.done.iter_mut().chain(&mut h.undone);
                        let kept = steps.filter_map(|s| match &mut s.what {
                            What::Project { project, edits } if project.1 == id => Some(edits),
                            _ => None,
                        });
                        kept.flatten()
                            .chain(&mut back)
                            .chain(&mut edits)
                            .for_each(|e: &mut ProjectEdit| e.rename(before, after));
                    }
                    if let ProjectEdit::Displays(d) = &e
                        && d.iter().any(|(i, ..)| Some(i) == open.as_ref())
                    {
                        self.reload_display();
                    }
                    if let ProjectEdit::Predictions(l) = &e
                        && l.iter().any(|l| Some(&l.slide) == open.as_ref())
                    {
                        self.sync_predictions();
                    }
                    let nothing = matches!(&made.back, ProjectEdit::Predictions(l) if l.is_empty());
                    if !nothing {
                        back.insert(0, made.back);
                    }
                    said.extend(made.left_out);
                }
                Err(e2) => {
                    // What is gone or not allowed stays so; a server that
                    // can't be reached may be back.
                    if matches!(
                        e2,
                        PatinaError::Backend(_) | PatinaError::Io(_) | PatinaError::Unauthorized(_)
                    ) {
                        edits.push_front(e);
                    } else {
                        edits.clear();
                    }
                    failed = Some((
                        format!("\"{label}\" could not be {verb}: {e2}"),
                        Vec::from(edits),
                    ));
                    break;
                }
            }
        }
        self.project_changed();
        if let Some(f) = failed {
            return Err(f);
        }
        // The change may be out of sight.
        let mut text = done_again(label, verb);
        for s in said {
            text.push_str(". ");
            text.push_str(s.trim_end_matches('.'));
        }
        self.notify(text);
        Ok(back)
    }
}

/// Keep the last `most` steps of a kind. One is added at a time.
fn keep(steps: &mut Vec<Step>, most: usize, kind: fn(&What) -> bool) {
    if steps.iter().filter(|s| kind(&s.what)).count() > most
        && let Some(i) = steps.iter().position(|s| kind(&s.what))
    {
        steps.remove(i);
    }
}

/// Forget the oldest steps on prediction layers until what the others hold
/// fits in `most` bytes. The last one always stays, however large.
fn keep_layers(steps: &mut Vec<Step>, most: usize) {
    let size = |s: &Step| match &s.what {
        What::Prediction { layers: sets, .. } | What::Sets { sets, .. } => {
            let layers = sets.iter().flat_map(|c| [&c.to, &c.now]).flatten();
            Some(layers.map(|l| l.size()).sum::<usize>())
        }
        _ => None,
    };
    let mut held: usize = steps.iter().filter_map(size).sum();
    let mut left = steps.iter().filter_map(size).count();
    steps.retain(|s| match size(s) {
        Some(n) if held > most && left > 1 => {
            held -= n;
            left -= 1;
            false
        }
        _ => true,
    });
}

/// Keep the last few steps that hold other cells. What was done to the
/// cells before the oldest can't be taken back once that is gone.
fn keep_swapped(steps: &mut Vec<Step>) {
    let swapped = |s: &Step| match &s.what {
        What::Swapped { slide, .. }
        | What::Sets {
            slide,
            cells: Some(_),
            ..
        } => Some(slide.clone()),
        _ => None,
    };
    if steps.iter().filter_map(swapped).count() <= SWAPPED_STEPS {
        return;
    }
    let Some((i, of)) = steps
        .iter()
        .enumerate()
        .find_map(|(i, s)| Some((i, swapped(s)?)))
    else {
        return;
    };
    let mut at = 0;
    steps.retain(|s| {
        at += 1;
        let on_cells = match &s.what {
            What::Cells { slide, .. }
            | What::Swapped { slide, .. }
            | What::Sets {
                slide,
                cells: Some(_),
                ..
            } => slide.ptr_eq(&of),
            _ => false,
        };
        at > i + 1 || !on_cells
    });
}

/// "1 cell", "1,155 cells".
pub fn cells(n: usize) -> String {
    let word = if n == 1 { "cell" } else { "cells" };
    format!("{} {word}", crate::annotate::thousands(n))
}

/// What to say of the answer of `detections.classify`, where cells lost a
/// class by it.
pub(super) fn classes_replaced(answer: &Value) -> Option<String> {
    let n = answer[crate::analysis::REPLACED].as_u64()?;
    let had = if n == 1 { "the class" } else { "the classes" };
    let cells = cells(usize::try_from(n).ok()?);
    Some(format!("Classifying replaced {had} that {cells} had"))
}

/// How many cells with a class a run took away, where it brought cells
/// without one. A detector that gives types brings classes of its own.
pub(super) fn classes_lost(before: &Detections, after: &Detections) -> usize {
    let ids = |d: &Detections| -> std::collections::HashSet<u64> {
        d.items().iter().map(|c| c.id).collect()
    };
    let classed = |c: &&patina_core::Detection| c.class.as_deref().is_some_and(|c| !c.is_empty());
    let (had, has) = (ids(before), ids(after));
    let mut new = after
        .items()
        .iter()
        .filter(|c| !had.contains(&c.id))
        .peekable();
    if new.peek().is_none() || new.any(|c| classed(&c)) {
        return 0;
    }
    let gone = before.items().iter().filter(|c| !has.contains(&c.id));
    gone.filter(classed).count()
}

/// The decision on a finding before a command ran.
pub(super) struct FindingBefore {
    slide: Weak<dyn TileSource>,
    id: String,
    verdict: Verdict,
    shapes: Option<u64>,
}

/// "Undone: Accept finding 1".
fn done_again(label: &str, verb: &str) -> String {
    format!("{}{}: {label}", verb[..1].to_uppercase(), &verb[1..])
}

fn changed_since(label: &str, verb: &str) -> String {
    format!("The cells have changed since, so \"{label}\" can't be {verb}")
}

/// What changed between two ways of showing a slide, in the words of its
/// controls.
fn look_label(a: &DisplaySettings, b: &DisplaySettings, names: &[String]) -> String {
    if a.channels.len() != b.channels.len() {
        return "Change channels".into();
    }
    let changed: Vec<usize> = (0..b.channels.len())
        .filter(|&i| a.channels[i] != b.channels[i])
        .collect();
    if let [i] = changed[..] {
        let name = names.get(i).cloned();
        let name = name.unwrap_or_else(|| format!("channel {}", i + 1));
        let (x, y): (&ChannelDisplay, &ChannelDisplay) = (&a.channels[i], &b.channels[i]);
        let what = if x.visible != y.visible {
            if y.visible { "Show" } else { "Hide" }
        } else if x.color != y.color {
            "Change colour of"
        } else {
            "Change range of"
        };
        return format!("{what} {name}");
    }
    if !changed.is_empty() {
        return "Change channels".into();
    }
    if a.views != b.views {
        return "Change channel views".into();
    }
    let (x, y) = (a.adjust, b.adjust);
    match (
        x.brightness != y.brightness,
        x.contrast != y.contrast,
        x.gamma != y.gamma,
    ) {
        (true, false, false) => "Change brightness",
        (false, true, false) => "Change contrast",
        (false, false, true) => "Change gamma",
        _ => "Change brightness and contrast",
    }
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use patina_core::prediction::{PredictionData, PredictionLayer, ScoredPoint, ScoredPoints};

    fn step(label: &str, points: usize) -> Step {
        let point = ScoredPoint {
            x: 0.0,
            y: 0.0,
            score: 1.0,
            class: String::new(),
            radius: 0.0,
        };
        let layer = PredictionLayer {
            id: "a".into(),
            name: "A".into(),
            provenance: Default::default(),
            display: Default::default(),
            data: PredictionData::Points(ScoredPoints {
                points: vec![point; points],
                class_colors: Vec::new(),
            }),
        };
        Step {
            step: 0,
            label: label.into(),
            at: 0.0,
            what: What::Prediction {
                slide: Weak::<patina_core::synthetic::SyntheticSource>::new(),
                layers: vec![SetChange {
                    id: "a".into(),
                    to: None,
                    now: Some(layer),
                }],
            },
        }
    }

    #[test]
    fn steps_on_layers_give_way_to_newer_ones() {
        let each = size_of::<ScoredPoint>();
        let labels = |most: usize| {
            let mut steps = vec![step("old", 10), step("small", 1), step("new", 10)];
            keep_layers(&mut steps, most * each);
            steps.into_iter().map(|s| s.label).collect::<Vec<_>>()
        };
        assert_eq!(labels(21), ["old", "small", "new"]);
        assert_eq!(labels(20), ["small", "new"]);
        assert_eq!(labels(10), ["new"]);
        assert_eq!(labels(1), ["new"], "the last can always be undone");
    }
}
