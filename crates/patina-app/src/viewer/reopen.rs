//! Back and Forward to a slide or a project that is no longer the open one
//! (#944): what is open in each place, and opening it again.

use super::compare::Canvas;
use super::*;
use crate::nav::{Opened, Place, Stop};
#[cfg(not(target_arch = "wasm32"))]
use crate::{nav::ProjectAt, project::Session};

#[cfg(not(target_arch = "wasm32"))]
fn project_at(p: &Session) -> ProjectAt {
    let id = p.id.to_string();
    match (&p.server_url, &p.path) {
        (Some(url), _) => ProjectAt::Server(url.clone(), id),
        (None, Some(path)) if !p.in_library && !p.library_view => ProjectAt::File(path.clone()),
        _ => ProjectAt::Library(id),
    }
}

impl State {
    /// What `place` shows now, or would show if it were gone to. The browser
    /// keeps its own history.
    #[cfg(target_arch = "wasm32")]
    pub(super) fn open_at(&self, _: Place) -> Option<Opened> {
        None
    }

    #[cfg(target_arch = "wasm32")]
    pub(super) fn return_to(&mut self, s: &Stop, _: Option<&Canvas>) -> Option<Stop> {
        self.open_stop(s)
    }

    /// What `place` shows now, or would show if it were gone to.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn open_at(&self, place: Place) -> Option<Opened> {
        // The project, and the library behind it or before it when a slide
        // is open by itself.
        let sessions = || self.project.iter().chain(&self.aside);
        match place {
            Place::Projects => {
                let p = sessions().find(|p| !p.library_view);
                p.or(self.project.as_ref())
                    .map(project_at)
                    .map(Opened::Project)
            }
            Place::Viewer => {
                let Some(s) = &self.slide else {
                    return self.series_label().map(Opened::Other);
                };
                let of = sessions().find_map(|p| Some((p, p.open.as_ref()?)));
                Some(match (of, &s.uri) {
                    (Some((p, _)), Some(uri)) if p.library_view && self.aside.is_some() => {
                        Opened::Address(uri.clone())
                    }
                    (Some((p, open)), _) => Opened::Slide(project_at(p), open.slide.to_string()),
                    (None, Some(uri)) => Opened::Address(uri.clone()),
                    (None, None) => Opened::Other(s.info().name.clone()),
                })
            }
            Place::Home | Place::Catalog | Place::Work => None,
        }
    }

    /// Make a stop of the history one that can be gone to, opening again
    /// what was open there with the canvas as it `was`, or None if it can't
    /// be. A slide that is still open stays where it was moved since.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn return_to(&mut self, s: &Stop, was: Option<&Canvas>) -> Option<Stop> {
        if let Some(open) = &s.open
            && self.open_at(s.place).as_ref() != Some(open)
        {
            if let Err(e) = self.reopen(open) {
                log::debug!("not going back to {open:?}: {e}");
                return None;
            }
            if let Some(was) = was {
                self.put_canvas_back(was);
            }
        }
        self.open_stop(s)
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn reopen(&mut self, what: &Opened) -> Result<(), String> {
        let (at, slide) = match what {
            Opened::Other(name) => return Err(format!("{name} can't be opened again from here")),
            Opened::Address(uri) => {
                if crate::project::is_local_file(uri) && !std::path::Path::new(uri).exists() {
                    return Err(format!("{uri} is gone"));
                }
                self.put_review_away();
                self.open_target(uri);
                return self.take_error();
            }
            Opened::Project(at) => (at, None),
            Opened::Slide(at, slide) => (at, Some(slide)),
        };
        // A slide open by itself gives way to its project.
        self.project_in_front();
        if self.project.as_ref().map(project_at).as_ref() != Some(at) {
            let session = self.session_at(at)?;
            if let Some(id) = slide
                && session.slide(id).is_none()
            {
                return Err(format!("slide {id} is no longer in its project"));
            }
            self.put_review_away();
            self.close_project_quietly();
            self.project = Some(session);
            if let ProjectAt::Server(url, _) = at {
                self.start_source = Some(e_url(url, &self.servers));
            }
            self.refresh_library();
        }
        match slide {
            Some(id) => self.open_project_slide(id),
            None => Ok(()),
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn session_at(&self, at: &ProjectAt) -> Result<Session, String> {
        match at {
            ProjectAt::Library(id) => {
                let lib = self.library.as_ref().ok_or("there is no slide library")?;
                let there =
                    id == crate::project::LIBRARY_ID || lib.projects.iter().any(|p| p.id == *id);
                there.then_some(()).ok_or("the project is gone")?;
                lib.session(id)
            }
            ProjectAt::File(path) => {
                if !std::path::Path::new(path).exists() {
                    return Err(format!("{path} is gone"));
                }
                crate::project::open_local(path, None, &self.actor())
            }
            ProjectAt::Server(url, id) => {
                let e = self.servers.find(url).ok_or("signed out of its server")?;
                crate::project::open_server(e, id)
            }
        }
    }
}
