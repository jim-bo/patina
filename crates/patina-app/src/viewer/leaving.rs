//! A browser page that is closed, loaded again or put out of sight with
//! changes it has yet to save: they are saved a second after they are made
//! ([`State::project_autosave`]).

use patina_core::Action;
use patina_remote::http::parting;

use super::{State, ViewerApp, defers};
use crate::automation::Cmd;
use crate::loader::block_on;

impl State {
    /// Send off what is not saved yet, from a page that won't be there for
    /// the answer. Returns whether that keeps everything: not what is too
    /// large to send so, nor what the server doesn't take or answer. Nothing
    /// here counts as saved, so a page that stays saves it as usual.
    /// `try_only`: send nothing, only say that.
    pub(crate) fn send_unsaved(&mut self, try_only: bool) -> bool {
        self.guard_annotations();
        let told = self.unsaved.as_ref().is_some_and(|u| !u.lost);
        let now = self.display_settings();
        let Some(p) = &self.project else { return true };
        let whole = parting(try_only, || {
            let organise = p.access.allows(Action::Organise);
            if let (Some(open), Some(s)) = (&p.open, &self.slide) {
                let annotate = p.access.allows(Action::Annotate);
                // The person's own work first: what is left out is said.
                if annotate && s.annotations.edits() != open.saved_generation {
                    let _ = block_on(p.store.save_annotations_via(
                        &p.id,
                        &open.slide,
                        patina_core::geojson::export(&s.annotations),
                        open.revision,
                        self.ann_via,
                    ));
                }
                if organise && super::display_edited(s, open.saved_display.as_ref(), now.as_ref()) {
                    let slide = std::slice::from_ref(&open.slide);
                    let _ = block_on(p.store.save_display(&p.id, slide, now.as_ref()));
                }
                if annotate && s.detections.generation() != open.saved_detections {
                    let data = (!s.detections.is_empty()).then(|| s.detections.encode());
                    let _ = block_on(p.store.save_detections(&p.id, &open.slide, data));
                }
            }
            for pane in self.compare.panes.iter().flatten() {
                if !organise || pane.project != p.id {
                    continue;
                }
                if let Some(d) = pane.display_to_save() {
                    let slide = std::slice::from_ref(&pane.slide_id);
                    let _ = block_on(p.store.save_display(&p.id, slide, Some(&d)));
                }
            }
        });
        whole && !told
    }
}

impl ViewerApp {
    /// Do what the page around the viewer just asked for as the person, such
    /// as taking the name being typed as the page goes: no frame comes to do
    /// it any more.
    pub(super) fn run_asked(&mut self) {
        if let Some(rx) = &self.auto.rx {
            self.auto.queue.extend(rx.try_iter());
        }
        let ctx = self.state.ctx.clone();
        while self.deferred.is_none()
            && let Some(i) = (self.auto.queue.iter())
                .position(|(cmd, _)| matches!(cmd, Cmd::RunAsPerson(..)))
            // What waits for the server is too late now, and so is what
            // was asked for after it.
            && !matches!(&self.auto.queue[i].0, Cmd::RunAsPerson(id, _) if defers(id))
            && let Some((cmd, reply)) = self.auto.queue.remove(i)
        {
            self.run_one(&ctx, cmd, reply);
        }
    }
}
