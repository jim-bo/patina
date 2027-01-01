//! What an agent has to ask about because Undo can't take it back, and what
//! the person is told about the rest (rule AI-6 in `docs/design.md`).

use patina_api::{Command, Viewer};
use serde_json::Value;

use super::State;
use crate::ask::{EXPORTS, Permanent, delete, export, permanent, quoted};
use crate::notes::{Moves, moves};
use crate::toasts::Kind;

/// What the undo history looked like before an agent's command.
pub(super) struct Before {
    step: Option<u64>,
    /// The change that edit.undo or edit.redo is about to make.
    undo: Option<String>,
    redo: Option<String>,
}

impl State {
    /// The question to ask before an agent runs command `id`, if it is one
    /// that can't be undone. `None` too when it would do nothing yet.
    pub(super) fn permanent(&mut self, id: &str, args: &Value) -> Option<Permanent> {
        if !permanent(id) {
            return None;
        }
        // It writes where the folder that is open says.
        #[cfg(not(target_arch = "wasm32"))]
        if id == "trident.export-outlines" {
            let path = self.trident.export_path()?;
            return Some(export("the tissue outlines", &path.to_string_lossy(), None));
        }
        if let Some((_, what)) = EXPORTS.iter().find(|(e, _)| *e == id) {
            let path = args["path"].as_str()?;
            // The first calls only start drawing it.
            #[cfg(not(target_arch = "wasm32"))]
            if id == "registration.picture" && !self.picture_drawn(&args["registration"]) {
                return None;
            }
            return Some(export(what, path, args["redactions"].as_str()));
        }
        let index = || args["index"].as_u64().map_or(0, |i| i.saturating_add(1));
        Some(match id {
            "detections.clear" => {
                let inside = args["in_selected"] == true;
                let n = self.cells_to_clear(inside)?;
                let cells = match n {
                    1 => "1 cell".to_owned(),
                    n => format!("{n} cells"),
                };
                let of = quoted(&self.open_slide_name()?);
                let what = if inside {
                    format!("clear the {cells} inside the selected area of {of}")
                } else {
                    format!("clear all {cells} of {of}")
                };
                let mut p = delete(what, "Clear the cells", "Keep them");
                p.note = "You can undo it until this slide is closed.".into();
                p
            }
            "classify.delete" => {
                let name = quoted(args["name"].as_str()?);
                let what = format!("delete the pixel classifier {name}");
                delete(what, "Delete the classifier", "Keep it")
            }
            "cluster.run" => {
                let cluster = quoted(args["cluster"].as_str()?);
                #[cfg(not(target_arch = "wasm32"))]
                let n = crate::clusters::order(self, args).ok()?.slides.len();
                #[cfg(target_arch = "wasm32")]
                let n = 0;
                let slides = match n {
                    1 => "1 slide".to_owned(),
                    n => format!("{n} slides"),
                };
                Permanent {
                    what: format!("run a job over {slides} on the cluster {cluster}"),
                    note: "Slides the cluster does not see yet are copied there, and removed \
                           when the job is over."
                        .into(),
                    yes: "Run it there",
                    no: "Don't run it",
                }
            }
            "density.remove" => {
                let id = args["id"].as_u64()?;
                let maps = &self.explore()?.densities;
                let map = maps.iter().find(|l| u64::from(l.id) == id)?;
                let what = format!("remove the density map {}", quoted(&map.name));
                delete(what, "Remove the map", "Keep it")
            }
            #[cfg(not(target_arch = "wasm32"))]
            "figure.remove" => {
                let f = self.figures.figure.as_ref()?;
                let panel = f.letter(patina_figure::edit::panel_index(f, args).ok()?);
                let what = format!("remove panel {panel} from the figure {}", quoted(&f.name));
                delete(what, "Remove the panel", "Keep it")
            }
            "registration.delete" => {
                let of = self.registered(&args["registration"]);
                let what = format!("delete the registration {of}");
                delete(what, "Delete the registration", "Keep it")
            }
            "registration.remove-landmark" => {
                let of = self.registered(&args["registration"]);
                let what = format!("remove landmark {} from the registration {of}", index());
                delete(what, "Remove the landmark", "Keep it")
            }
            _ => {
                let what = format!("remove check point {} between two slides", index());
                delete(what, "Remove the check point", "Keep it")
            }
        })
    }

    /// How many cells `detections.clear` would take, if any.
    fn cells_to_clear(&self, inside: bool) -> Option<usize> {
        let d = self.detections()?;
        let n = if inside {
            let r = crate::analysis::region_arg(self, &serde_json::json!({})).ok()?;
            let at = (0..d.len()).map(|i| d.centroid(i));
            at.filter(|c| r.contains([f64::from(c[0]), f64::from(c[1])]))
                .count()
        } else {
            d.len()
        };
        (n > 0).then_some(n)
    }

    /// "of “A” and “B”", or the id of one that isn't known.
    fn registered(&self, id: &Value) -> String {
        let id = id.as_str().unwrap_or_default();
        let pair = || {
            let r = self.compare.registration(id)?;
            let p = self.project.as_ref()?;
            let name = |s: &str| Some(quoted(&p.slide(s)?.name));
            Some(format!("of {} and {}", name(&r.fixed)?, name(&r.moving)?))
        };
        pair().unwrap_or_else(|| quoted(id))
    }

    pub(super) fn before_agent(&self) -> Before {
        Before {
            step: self.undo_step(),
            undo: self.label_of_undo(),
            redo: self.label_of_redo(),
        }
    }

    /// Tell the person what an agent's command `c` did, with Undo when it
    /// made a step that can be undone.
    pub(super) fn tell_agent_did(
        &mut self,
        c: &Command,
        args: &Value,
        before: Before,
        result: &Value,
    ) {
        // A slide or project that opens brings its own history.
        if moves(c.id, args, self.project.is_some()) == Moves::Screen {
            return;
        }
        let step = self.undo_step().filter(|s| before.step < Some(*s));
        let said = |s: &Self| {
            let n = s.notice.as_ref().filter(|n| n.kind == Kind::News)?;
            Some(n.text.clone())
        };
        let did = match c.id {
            "edit.undo" if !result.is_null() => before.undo.map(|l| format!("Undo: {l}")),
            "edit.redo" if !result.is_null() => before.redo.map(|l| format!("Redo: {l}")),
            "detections.classify" if step.is_some() => {
                super::history::classes_replaced(result).or_else(|| self.label_of_undo())
            }
            _ if step.is_some() => said(self).or_else(|| self.label_of_undo()),
            _ if changes_work(c.id) => {
                said(self).or_else(|| Some(c.label.trim_end_matches('…').to_owned()))
            }
            _ => None,
        };
        let Some(did) = did else { return };
        if said(self).is_some() {
            self.notice = None;
        }
        let now = self.ctx.input(|i| i.time);
        let agent = crate::notes::agent_name(self);
        self.toasts.agent_did(agent, did, step, now);
    }
}

/// Whether a command that makes no undo step changes the person's work,
/// rather than what is selected or shown. What an agent does with these is
/// told without Undo.
fn changes_work(id: &str) -> bool {
    permanent(id)
        || matches!(
            id,
            "anatomy.outline"
                | "catalog.add-layer"
                | "catalog.add-to-project"
                | "classify.approve-drafts"
                | "classify.pixels"
                | "classify.train"
                | "detections.import-geojson"
                | "embedding.import"
                | "features.measure"
                | "figure.add"
                | "figure.inset"
                | "figure.mark"
                | "figure.move"
                | "figure.panel"
                | "figure.set"
                | "file.open-visium-hd"
                | "file.open-xenium"
                | "mapping.draft"
                | "mapping.reuse"
                | "phi.check"
                | "phi.set"
                | "project.add-folder"
                | "project.add-slides"
                | "project.import-csv"
                | "project.import-qupath"
                | "project.register-slides"
                | "project.relink"
                | "project.restore"
                | "qc.check"
                | "registration.add-check-point"
                | "registration.add-landmark"
                | "registration.import"
                | "registration.run"
                | "registration.run-non-rigid"
                | "registration.run-similarity"
                | "review.decide"
                | "review.import-candidates"
                | "review.make-copy"
                | "review.note"
                | "review.suggest"
                | "review.triage"
                | "study.create"
                | "study.lock"
                | "study.publish"
                | "study.reference"
                | "study.update"
                | "workflow.answer"
                | "workflow.assign"
                | "workflow.create"
                | "workflow.distribute"
                | "workflow.run"
        )
}
