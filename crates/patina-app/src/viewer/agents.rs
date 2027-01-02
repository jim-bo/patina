//! Which AI may see slides that can hold patient data, in the desktop app.
//!
//! The app goes by the same `[agents]` settings and the same approvals as
//! this computer's server ([`patina_server::agents::Local`]), so an AI is
//! approved once for both. A slide or project on another server is held to
//! that server's rule as well: where it shows patient data only to AI it has
//! approved, a call has to come through that server, from such an AI. What
//! the server asks is what it said when the app signed in.
//!
//! **Where it hooks in.** Every agent's command comes off one queue, with
//! the [`Approval`] it arrived under. [`shows`] sorts each command by what
//! its answer could hold, and one it does not know counts as showing
//! anything. What is on screen can change while a command runs, and a
//! command can open a slide, so the answer is held to the same rule again
//! before it goes out. Scripts (`--automation FILE`) and people are not
//! agents.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, Instant};

use patina_server::agents::{AgentPhi, AgentsConfig, Local};
use serde_json::Value;

use super::*;
use crate::access::Shown;

/// How long a server's PHI statuses are used before asking again.
const KEEP: Duration = Duration::from_secs(3);

/// What a command's answer can hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Shows {
    /// Nothing of anyone's slides.
    Nothing,
    /// What it opens; what is open before does not matter.
    Opens,
    /// The slides on screen.
    Slides,
    /// Those and the open project's lists, which name its slides and cases.
    Project,
    /// Any slide or person's data on this computer or its servers.
    Anything,
}

pub(super) fn shows(cmd: &Cmd) -> Shows {
    match cmd {
        Cmd::Run(id, _) => command_shows(id),
        Cmd::Open(_) | Cmd::Demo | Cmd::DemoMultiplex => Shows::Opens,
        Cmd::Wait | Cmd::Sleep(_) | Cmd::Commands | Cmd::Window(..) | Cmd::Quit => Shows::Nothing,
        // The window has menus, lists and dialogs, and a click reaches them.
        Cmd::Capture { window: true, .. }
        | Cmd::Screenshot(_)
        | Cmd::Key(..)
        | Cmd::Click(..)
        | Cmd::Drag(..)
        | Cmd::Scroll(..)
        | Cmd::Hover(..)
        | Cmd::RunAsPerson(..) => Shows::Anything,
        _ => Shows::Slides,
    }
}

fn command_shows(id: &str) -> Shows {
    match id {
        "file.demo"
        | "file.open-path"
        | "file.open-xenium"
        | "file.open-visium-hd"
        | "catalog.open"
        | "catalog.section"
        | "catalog.next-section"
        | "catalog.previous-section"
        | "series.open"
        | "project.new"
        | "project.open"
        | "project.open-slide"
        | "server.open-project"
        | "server.open-view-only"
        | "compare.open" => return Shows::Opens,
        "project.close"
        | "server.sign-in-methods"
        | "phi.install-models"
        | "help.panel"
        | "go.catalog"
        | "go.viewer"
        | "analysis.detectors"
        | "analysis.list-models"
        | "analysis.download-models"
        | "analysis.download-status" => return Shows::Nothing,
        // These name projects.
        "catalog.plan"
        | "catalog.add-open"
        | "catalog.add-to-project"
        | "catalog.add-layer"
        | "catalog.job" => {
            return Shows::Project;
        }
        // The clipboard, the log of earlier commands and other projects.
        "edit.paste" | "state.action-log" | "project.recent" | "mapping.reuse"
        | "file.import-notes" => return Shows::Anything,
        "file.import-annotations" | "file.export-annotations" | "file.export-notes" => {
            return Shows::Slides;
        }
        _ => {}
    }
    match id.split('.').next().unwrap_or_default() {
        "catalog" => Shows::Nothing,
        "analysis" | "anatomy" | "cellsets" | "channels" | "compare" | "density" | "detections"
        | "edit" | "embedding" | "explore" | "features" | "genes" | "image" | "layers" | "lens"
        | "multiplex" | "notes" | "objects" | "population" | "predictions" | "select"
        | "spatial" | "selection" | "series" | "state" | "stats" | "tools" | "view" => {
            Shows::Slides
        }
        "mapping" | "phi" | "project" | "qc" | "registration" | "review" => Shows::Project,
        // Figures, classifiers, reader studies, work, workflows, the
        // library, servers, and whatever is added later.
        _ => Shows::Anything,
    }
}

type Statuses = HashMap<String, String>;
/// The server's address (none on this computer) and the project's id.
type ProjectKey = (Option<String>, String);

#[derive(Default)]
pub(super) struct Gate {
    local: Option<Arc<Local>>,
    /// PHI statuses of projects on servers.
    seen: RefCell<HashMap<ProjectKey, (Instant, Statuses)>>,
}

impl Gate {
    /// The settings and approvals under `config_dir`, and what is wrong
    /// with them, for the person.
    pub fn load(config_dir: &Path) -> (Self, Option<String>) {
        let (local, why) = Local::load(&config_dir.join("server"));
        let why = why.map(|e| {
            log::error!("{e}");
            format!(
                "{e}. Until it is fixed, only approved AI sees slides that may hold patient data."
            )
        });
        let gate = Self {
            local: Some(Arc::new(local)),
            seen: Default::default(),
        };
        (gate, why)
    }

    pub fn approvals(&self) -> Option<Arc<Local>> {
        self.local.clone()
    }

    fn config(&self) -> AgentsConfig {
        self.local
            .as_ref()
            .map(|l| l.config.clone())
            .unwrap_or_default()
    }

    /// The PHI status of each slide in the open project. What cannot be
    /// read is unknown.
    fn statuses(&self, p: &crate::project::Session) -> Statuses {
        let key = (p.server_url.clone(), p.id.clone());
        if p.server_url.is_some()
            && let Some((at, s)) = self.seen.borrow().get(&key)
            && at.elapsed() < KEEP
        {
            return s.clone();
        }
        let s: Statuses = match block_on(p.store.phi_states(&p.id)) {
            Ok(all) => all.into_iter().map(|s| (s.slide, s.phi)).collect(),
            Err(e) => {
                log::warn!("PHI statuses: {e}");
                Statuses::new()
            }
        };
        self.seen
            .borrow_mut()
            .insert(key, (Instant::now(), s.clone()));
        s
    }
}

const HOW: &str = "The person at this computer can approve an AI connection with `patina ai`.";

fn held(what: &str) -> String {
    format!(
        "{what}, and Patina here shows patient data only to AI connections that are approved. {HOW}"
    )
}

impl ViewerApp {
    /// Why an AI with this approval may not see patient data kept on
    /// `server` (none: this computer).
    fn barred(&self, server: Option<&str>, from: &Approval) -> Result<(), String> {
        let here = self.agents.config().phi == AgentPhi::Approved;
        if here && *from == Approval::None {
            return Err(held("this may hold patient data"));
        }
        let Some(url) = server else { return Ok(()) };
        let entry = self.state.servers.entries.iter().find(|e| e.url == url);
        let rule = entry
            .and_then(|e| e.store.as_ref())
            .map_or("", |s| s.agents());
        let ok = match (rule, from) {
            ("off", _) => false,
            ("approved", Approval::Server(by, _)) => by == url,
            // One list of approvals for the app and its own server.
            ("approved", Approval::Here(_)) => entry.is_some_and(|e| e.local),
            ("approved", Approval::None) => false,
            _ => true,
        };
        if ok {
            return Ok(());
        }
        Err(match rule {
            "off" => format!("{url} has turned AI agents off"),
            _ => format!(
                "this may hold patient data, and {url} shows that only to AI connections its \
                 administrator has approved. Ask them for a token, and drive this window through \
                 that server's MCP"
            ),
        })
    }

    /// Whether what is on screen may be seen. `project`: its lists too.
    fn on_screen(&self, project: bool, from: &Approval) -> Result<(), String> {
        let cfg = self.agents.config();
        let open = self.state.project.as_ref();
        let mut statuses: Option<Statuses> = None;
        for Shown {
            action,
            server,
            target,
            ..
        } in self.state.all_shown()
        {
            let Err(why) = self.barred(server.as_deref(), from) else {
                continue;
            };
            let clear = match action {
                "slide.view" => {
                    let id = target.unwrap_or_default();
                    let phi = open.and_then(|p| {
                        statuses
                            .get_or_insert_with(|| self.agents.statuses(p))
                            .get(&id)
                    });
                    phi.is_some_and(|s| cfg.cleared(s))
                        || id == crate::project::DEMO_URI
                        || id == crate::project::DEMO_MULTIPLEX_URI
                }
                "project.browse" => {
                    !project
                        || open.is_some_and(|p| {
                            let s = statuses.get_or_insert_with(|| self.agents.statuses(p));
                            p.slides
                                .iter()
                                .all(|x| s.get(&x.id).is_some_and(|s| cfg.cleared(s)))
                                && s.values().all(|s| cfg.cleared(s))
                        })
                }
                // Radiology studies have no PHI status.
                _ => false,
            };
            if !clear {
                return Err(why);
            }
        }
        // The project behind a catalog slide, which project commands bring
        // back in front.
        if project
            && let Some(p) = &self.state.aside
            && let Err(why) = self.barred(p.server_url.as_deref(), from)
        {
            let s = self.agents.statuses(p);
            let known = |x: &patina_core::Slide| s.get(&*x.id).is_some_and(|s| cfg.cleared(s));
            if !p.slides.iter().all(known) || !s.values().all(|s| cfg.cleared(s)) {
                return Err(why);
            }
        }
        // Even cleared slides are not for agents on a server without any.
        let behind = self.state.aside.as_ref().filter(|_| project);
        for p in open.into_iter().chain(behind) {
            if let Some(url) = p.server_url.as_deref()
                && self.server_rule(url) == "off"
            {
                return self.barred(Some(url), from);
            }
        }
        Ok(())
    }

    fn server_rule(&self, url: &str) -> String {
        self.state
            .servers
            .entries
            .iter()
            .find(|e| e.url == url)
            .and_then(|e| e.store.as_ref())
            .map(|s| s.agents().to_owned())
            .unwrap_or_default()
    }

    /// Whether this agent may see everything the app can reach.
    fn anywhere(&self, from: &Approval) -> Result<(), String> {
        self.barred(None, from)?;
        for e in &self.state.servers.entries {
            if e.store.is_some() {
                self.barred(Some(&e.url), from)?;
            }
        }
        Ok(())
    }

    /// Before an agent's command runs.
    pub(super) fn may(&mut self, cmd: &Cmd, from: &Approval) -> Result<(), String> {
        let id = match from {
            Approval::None => None,
            Approval::Here(id) | Approval::Server(_, id) => Some(*id),
        };
        if let Some(a) = &mut self.state.access {
            a.acting(id);
        }
        if matches!(cmd, Cmd::Quit) {
            return Ok(());
        }
        if !self.agents.config().enabled {
            return Err("AI agents are turned off in Patina on this computer".into());
        }
        match shows(cmd) {
            Shows::Nothing | Shows::Opens => Ok(()),
            Shows::Slides => self.on_screen(false, from),
            Shows::Project => self.on_screen(true, from),
            Shows::Anything => self.anywhere(from),
        }
    }

    /// After it ran: its answer, or why the agent may not have it.
    #[allow(clippy::type_complexity)]
    pub(super) fn may_tell(
        &self,
        cmd: &Cmd,
        from: &Approval,
        result: Result<Value, String>,
    ) -> Result<Result<Value, String>, String> {
        match shows(cmd) {
            Shows::Nothing => return Ok(result),
            Shows::Anything => {
                self.anywhere(from)?;
                return Ok(result);
            }
            Shows::Opens => {
                self.on_screen(false, from)?;
                // It may list what the project or the server does have.
                if result.is_err() && self.anywhere(from).is_err() {
                    return Ok(Err("it could not be opened".into()));
                }
            }
            Shows::Slides => self.on_screen(false, from)?,
            Shows::Project => self.on_screen(true, from)?,
        }
        // The project's name and its other slides, beside an open slide.
        let Ok(mut v) = result else {
            return Ok(result);
        };
        if shows(cmd) != Shows::Project && self.on_screen(true, from).is_err() {
            match cmd {
                Cmd::State => strip(&mut v),
                Cmd::Run(id, _) if id == "state.get" => strip(&mut v),
                Cmd::Run(id, _) if shows(cmd) == Shows::Opens || id.starts_with("compare.") => {
                    v = Value::Null;
                }
                _ => {}
            }
        }
        Ok(Ok(v))
    }

    /// Tell the agent no, and the access log that it asked.
    pub(super) fn refuse(&mut self, cmd: &Cmd, reply: Option<Reply>, why: String) {
        let what = match cmd {
            Cmd::Run(id, _) => id.as_str(),
            Cmd::Capture { .. } | Cmd::Screenshot(_) => "screenshot",
            Cmd::NotesAwait { ask: true, .. } => "notes.ask",
            Cmd::NotesAwait { .. } => "notes.wait",
            _ => "automation",
        };
        let at = self.state.command_at();
        if let Some(a) = &mut self.state.access {
            a.refused(what, at);
        }
        if let Some(r) = reply {
            let _ = r.send(automation::reply(Err(why)));
        }
    }
}

fn strip(state: &mut Value) {
    if let Some(m) = state.as_object_mut() {
        m.remove("project");
        m.remove("compare");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A new group of commands is refused to unapproved AI until someone
    /// decides what it shows, and this says which groups that holds for.
    #[test]
    fn every_command_group_is_sorted() {
        let r = crate::extensions::registry();
        let closed: std::collections::BTreeSet<&str> = r
            .commands()
            .iter()
            .filter(|c| command_shows(c.id) == Shows::Anything)
            .filter_map(|c| c.id.split('.').next())
            .collect();
        let expect = [
            "classify", "clinical", "cluster", "edit", "figure", "file", "findings", "go", "guide",
            "library", "mapping", "method", "project", "scans", "server", "settings", "state",
            "study", "trident", "work", "workflow",
        ];
        assert_eq!(closed.into_iter().collect::<Vec<_>>(), expect);
        for id in ["state.get", "view.set", "notes.post", "spatial.get"] {
            assert_eq!(command_shows(id), Shows::Slides, "{id}");
        }
        assert_eq!(command_shows("review.sheet"), Shows::Project);
        assert_eq!(command_shows("new.thing"), Shows::Anything);
    }
}
