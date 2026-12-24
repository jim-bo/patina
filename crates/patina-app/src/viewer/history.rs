//! Undo for everything but the shapes, which keep their own steps
//! ([`Annotations::undo`](patina_core::annotation::Annotations::undo)):
//! how a slide is shown, what its cells were made into, and changes to the
//! open project. All steps are numbered from one count
//! ([`next_step`]), so ⌘Z takes back whichever change came last.

use std::sync::{Arc, Weak};

use patina_api::undo::ProjectEdit;
use patina_core::annotation::next_step;
use patina_core::detection::Marks;
use patina_core::{ChannelDisplay, DisplaySettings, PatinaError, TileSource};
use serde_json::Value;

use super::compare::OnCanvas;
use super::{OpenSlide, State};
use crate::loader::block_on;
use crate::viewer::Viewer;

/// Most steps kept, and most of those with a class for every cell.
const STEPS: usize = 100;
const CELL_STEPS: usize = 20;

/// Changes with the same name less than this many seconds apart, or while
/// the mouse is down, are one step: a slider moved, a colour picked.
const SAME: f64 = 1.0;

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
    Project {
        /// Where the project is, and its id there.
        project: (String, String),
        edits: Vec<ProjectEdit>,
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
            What::Cells { slide, .. } => self.slide.as_ref().is_some_and(|s| is(s, slide)),
            What::Project { project, .. } => self.this_project().as_ref() == Some(project),
        }
    }

    fn last(&self, steps: &[Step]) -> Option<usize> {
        steps.iter().rposition(|s| self.reachable(s))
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
        let next = shapes.into_iter().chain(step).min_by_key(|(n, _)| *n)?;
        // After another change there is nothing to do again.
        let changed = self.next_undo().is_some_and(|(n, _)| n > next.0);
        (!changed).then_some(next)
    }

    /// The step that Undo takes back next.
    pub(super) fn undo_step(&self) -> Option<u64> {
        Some(self.next_undo()?.0)
    }

    pub(super) fn label_of_undo(&self) -> Option<String> {
        let a = || self.slide.as_ref()?.annotations.undo_label();
        match self.next_undo()?.1 {
            Next::Shapes => a().map(str::to_owned),
            Next::Step(i) => Some(self.history.done[i].label.clone()),
        }
    }

    pub(super) fn label_of_redo(&self) -> Option<String> {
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
            What::Look { slide, .. } | What::Cells { slide, .. } => slide.strong_count() > 0,
            What::Project { .. } => true,
        });
        let cells = |s: &Step| matches!(s.what, What::Cells { .. });
        if h.done.iter().filter(|s| cells(s)).count() > CELL_STEPS
            && let Some(i) = h.done.iter().position(cells)
        {
            h.done.remove(i);
        }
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
        let label = match of {
            Some(n) => format!("{label} {n}"),
            None => label.to_owned(),
        };
        self.add_step(
            label,
            What::Cells {
                slide,
                to: Box::new(to),
                now: Box::new(now),
            },
        );
    }

    /// A command changed the open project.
    pub(super) fn remember_edits(&mut self, label: String, edits: Vec<ProjectEdit>) {
        if let Some(project) = self.this_project()
            && !edits.is_empty()
        {
            self.add_step(label, What::Project { project, edits });
        }
    }

    /// Undo the last change, or with `again` redo the last one undone.
    pub(super) fn go_back(&mut self, again: bool) -> Result<Option<String>, String> {
        let next = if again {
            self.next_redo()
        } else {
            self.next_undo()
        };
        let Some((_, next)) = next else {
            return Ok(None);
        };
        let Next::Step(i) = next else {
            self.check_may_annotate()?;
            let Some(s) = &mut self.slide else {
                return Ok(None);
            };
            return Ok(if again {
                s.annotations.redo()
            } else {
                s.annotations.undo()
            });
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
            What::Cells { slide: _, to, now } => self.check_may_annotate().and_then(|()| {
                let d = self.slide.as_mut().map(|s| &mut s.detections);
                let d = d.ok_or("no slide is open")?;
                // Someone else's change, or a new detection, stays.
                if d.marks() != **now || !d.set_marks(to) {
                    return Err(format!(
                        "The cells have changed since, so \"{label}\" can't be {verb}"
                    ));
                }
                std::mem::swap(to, now);
                Ok(())
            }),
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
                    back.insert(0, made.back);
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
        let mut text = format!("{}{}: {label}", verb[..1].to_uppercase(), &verb[1..]);
        for s in said {
            text.push_str(". ");
            text.push_str(s.trim_end_matches('.'));
        }
        self.notify(text);
        Ok(back)
    }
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
