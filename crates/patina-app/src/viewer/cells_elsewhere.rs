//! Cells of the open server slide that were saved elsewhere: by someone
//! else, in another window, or by a job on the server. The server says so
//! over the connection that shows who is on the slide
//! ([`crate::here`]) and over the viewer relay; the window then reads them
//! and shows them in place of its own.

use patina_core::Detections;

use super::{Notice, State};
use crate::project::CHECK_CELLS;

/// Sets of cells kept while a job of this window runs on the server, to
/// find the one the job started from.
const HELD: usize = 4;

/// Cells on their way from the server.
#[cfg(not(target_arch = "wasm32"))]
pub(super) struct Reading {
    slide: patina_core::SlideId,
    /// The fingerprint of the cells shown when it began.
    had: Option<String>,
    job: crate::loader::Job<Result<Option<(Detections, String)>, String>>,
}

impl State {
    /// Someone saved the open slide's cells (`what` is `detections`, with
    /// the fingerprint of what is stored now), or may have while nobody
    /// could tell this window ([`CHECK_CELLS`]).
    pub(super) fn cells_saved_elsewhere(&mut self, what: &str, fingerprint: Option<String>) {
        let (Some(p), Some(s)) = (&mut self.project, &self.slide) else {
            return;
        };
        let remote = p.is_remote();
        let Some(open) = &mut p.open else { return };
        if !remote || (what != CHECK_CELLS && fingerprint == open.detections_fingerprint) {
            // This window's own save, coming back.
            return;
        }
        // The newest run wins: ours replaces theirs when saved, with a word.
        // (A run that ends goes into what is stored then: `merge_run`.)
        if s.detections.generation() != open.saved_detections {
            if what != CHECK_CELLS {
                open.detections_replaced = true;
            }
            return;
        }
        self.read_cells_again();
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn read_cells_again(&mut self) {
        let Some(p) = &self.project else { return };
        let Some(open) = &p.open else { return };
        let (store, project, slide) = (p.store.clone(), p.id.clone(), open.slide.clone());
        let (of, had) = (slide.clone(), open.detections_fingerprint.clone());
        let job = crate::loader::Job::spawn(&self.ctx, move || {
            let read = crate::loader::block_on(store.load_detections(&project, &of));
            let Some(bytes) = read.map_err(|e| e.to_string())? else {
                return Ok(None);
            };
            let print = Detections::fingerprint(&bytes);
            Ok(Some((Detections::decode(&bytes)?, print)))
        });
        // An earlier read is of an older set.
        self.cells_read = Some(Reading { slide, had, job });
    }

    /// The same in the browser, where they are fetched while the page goes
    /// on: without their measurements first where nothing is saved back.
    #[cfg(target_arch = "wasm32")]
    fn read_cells_again(&mut self) {
        let Some(p) = &self.project else { return };
        let Some(open) = &p.open else { return };
        let part = if p.access.allows(patina_core::Action::Annotate) {
            patina_core::DetectionPart::All
        } else {
            patina_core::DetectionPart::Outlines
        };
        if let Some(url) = p.store.detections_url(&p.id, &open.slide, part) {
            let had = open.detections_fingerprint.clone();
            let mut pending = self.fetch_detections(open.slide.clone(), url);
            pending.again = Some(had);
            self.pending_detections = Some(pending);
        }
    }

    /// Take in the cells that were fetched again.
    #[cfg(target_arch = "wasm32")]
    pub(super) fn cells_fetched_again(
        &mut self,
        slide: patina_core::SlideId,
        had: Option<String>,
        read: super::FetchedDetectionsWithPrint,
    ) {
        let read = read.and_then(|b| match b {
            Some((bytes, print)) => {
                let print = print.unwrap_or_else(|| Detections::fingerprint(&bytes));
                Ok(Some((Detections::decode(&bytes)?, print)))
            }
            None => Ok(None),
        });
        if !self.take_cells(&slide, had, read) {
            return;
        }
        let project = self.project.as_ref();
        let values = project.filter(|p| !p.access.allows(patina_core::Action::Annotate));
        self.pending_measurements = values
            .and_then(|p| {
                let part = patina_core::DetectionPart::Values;
                p.store.detections_url(&p.id, &slide, part)
            })
            .map(|url| super::PendingMeasurements {
                slide,
                url,
                result: None,
            });
        self.fetch_genes();
    }

    /// Take in the cells that were read.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn poll_cells_elsewhere(&mut self) {
        let Some(reading) = &mut self.cells_read else {
            return;
        };
        let Some(read) = reading.job.take() else {
            return;
        };
        let slide = std::mem::take(&mut reading.slide);
        let had = reading.had.take();
        self.cells_read = None;
        self.take_cells(&slide, had, read);
    }

    /// Show what was `read` for `slide`, when that is not what it shows by
    /// now. Whether it was shown.
    fn take_cells(
        &mut self,
        slide: &patina_core::SlideId,
        had: Option<String>,
        read: Result<Option<(Detections, String)>, String>,
    ) -> bool {
        let (cells, print) = match read {
            Ok(Some((d, print))) => (d, Some(print)),
            Ok(None) => (Detections::new(), None),
            Err(e) => {
                log::warn!("cells saved elsewhere: {e}");
                return false;
            }
        };
        let open = self.project.as_ref().and_then(|p| p.open.as_ref());
        let Some(open) = open.filter(|o| o.slide == *slide) else {
            return false;
        };
        let mine = self.slide.as_ref().map(|s| s.detections.generation());
        if print == open.detections_fingerprint || mine != Some(open.saved_detections) {
            return false;
        }
        if had != open.detections_fingerprint {
            // This window saved or read another set meanwhile, so what was
            // read may be the older one.
            self.read_cells_again();
            return false;
        }
        self.show_cells_from_elsewhere(cells, print);
        true
    }

    /// Put `next`, which the server has, in place of the open slide's cells,
    /// and say so.
    fn show_cells_from_elsewhere(&mut self, next: Detections, print: Option<String>) {
        let (Some(p), Some(s)) = (&mut self.project, &mut self.slide) else {
            return;
        };
        let Some(open) = &mut p.open else { return };
        let (was, now) = (s.detections.len(), next.len());
        let same = was == now && s.detections.marks() == next.marks();
        let before = s.detections.exchange(next);
        s.follow_names();
        // This is what the server has: nothing to save back.
        open.saved_detections = s.detections.generation();
        let had = std::mem::replace(&mut open.detections_fingerprint, print);
        open.detections_replaced = false;
        if let Some(job) = &mut self.server_job
            && job.project == p.id
            && job.slide == open.slide
        {
            job.held.push((had, before));
            if job.held.len() > HELD {
                job.held.remove(0);
            }
        }
        self.fit_detection_panels(false);
        let text = if was != now {
            format!("Cells changed elsewhere are shown ({was} → {now} cells)")
        } else if same {
            "Measurements changed elsewhere are shown".to_owned()
        } else {
            "Cells changed elsewhere are shown".to_owned()
        };
        let at = self.ctx.input(|i| i.time);
        self.toasts.push(Notice::news(text), at);
    }

    /// The cells that a finished job on the server started from, for Undo:
    /// `had` is what the window showed until it read the job's result. None
    /// when that isn't known, or when someone changed the result since, as
    /// Undo would take their cells away with it.
    pub(super) fn cells_before_job(
        &self,
        job: &mut crate::server_analysis::ServerJob,
        had: (Option<String>, Detections),
    ) -> Option<Detections> {
        let result = &job.status.result;
        let open = self.project.as_ref()?.open.as_ref()?;
        if let Some(after) = result.get("after_fingerprint")
            && after.as_str() != open.detections_fingerprint.as_deref()
        {
            return None;
        }
        // A server from before these were sent.
        let Some(before) = result.get("before_fingerprint") else {
            return Some(had.1);
        };
        let before = before.as_str();
        std::iter::once(had)
            .chain(std::mem::take(&mut job.held).into_iter().rev())
            .find(|(print, _)| print.as_deref() == before)
            .map(|(_, cells)| cells)
    }
}
