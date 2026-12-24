//! The desktop app's access log: which slides and studies were shown on
//! this computer, what was exported, and what an agent did.
//!
//! The same append-only file as the server's
//! ([`patina_server::access_log`]), `access.db` in the settings folder. The
//! action log (`state.action-log`) is for agents and people working together
//! and is gone when Patina quits; this one stays.
//!
//! **Where it hooks in.** Slides open in a dozen ways, so nothing here waits
//! to be told: [`Access::shown`] compares what is on screen with what was,
//! every frame and after every agent call, and writes what is new. Commands
//! are written as the registry runs them.
//!
//! Entries hold ids and command names, never what a command was given: a
//! note or a search can name a patient. A slide opened outside a project
//! has no id, so its path is written.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use patina_api::{Value, json};
use patina_server::access_log::{AccessEntry, AccessLog, AccessLogConfig};
use patina_server::wait;
use serde::Deserialize;

use crate::actions::Source;

/// `access_log` in `settings.json`. No command changes it, so an agent
/// cannot turn the log off.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
struct Settings {
    enabled: bool,
    /// Copy new entries into this folder as JSON Lines files.
    export_dir: Option<PathBuf>,
    export_secs: u64,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: true,
            export_dir: None,
            export_secs: 60,
        }
    }
}

/// Something on screen that the log is about.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct Shown {
    /// As the server names them: `slide.view`, `dicom.view`,
    /// `project.browse`.
    pub action: &'static str,
    /// The server a project is on; `None` on this computer.
    pub server: Option<String>,
    pub project: Option<String>,
    pub target: Option<String>,
}

pub struct Access {
    log: Arc<AccessLog>,
    user: String,
    /// Tells one run of the app from another.
    session: String,
    computer: Option<String>,
    on_screen: HashSet<Shown>,
    /// Who asked for a study whose listing has not arrived yet.
    waiting: Option<Source>,
    failed: Option<String>,
    /// The approved AI connection whose call is running.
    ai: Option<i64>,
}

impl Access {
    /// The log in `config_dir`, or `None` where it is turned off. An error
    /// means nothing is being written, which the person should hear.
    pub fn open(config_dir: &Path, user: &str) -> Result<Option<Self>, String> {
        let settings = match crate::models::Settings::load(config_dir).get("access_log") {
            Some(v) => serde_json::from_value(v.clone()).unwrap_or_else(|e| {
                log::error!("settings.json: access_log: {e}; using the defaults");
                Settings::default()
            }),
            None => Settings::default(),
        };
        if !settings.enabled {
            return Ok(None);
        }
        let log = AccessLog::open(config_dir, &AccessLogConfig::default())
            .map(Arc::new)
            .map_err(|e| e.to_string())?;
        if let Some(dir) = settings.export_dir {
            copy_to(&log, dir, Duration::from_secs(settings.export_secs.max(1)));
        }
        Ok(Some(Self {
            log,
            user: user.to_owned(),
            session: format!("{:016x}", crate::actions::id_seed()),
            computer: gethostname::gethostname().into_string().ok(),
            on_screen: HashSet::new(),
            waiting: None,
            failed: None,
            ai: None,
        }))
    }

    /// Whose agent's call runs next: an approved AI connection's id.
    pub fn acting(&mut self, ai: Option<i64>) {
        self.ai = ai;
    }

    /// An agent asked for something it may not see.
    pub fn refused(&mut self, what: &str, at: Shown) {
        let at = Shown {
            action: "agent.refused",
            ..at
        };
        let e = self.entry(Source::Agent, at, json!({ "command": what }));
        self.write(e, false);
    }

    /// Why the last entry could not be written, once.
    pub fn take_failure(&mut self) -> Option<String> {
        self.failed.take()
    }

    fn entry(&self, source: Source, at: Shown, mut detail: Value) -> AccessEntry {
        if let Some(s) = at.server {
            detail["server"] = s.into();
        }
        if source == Source::Agent
            && let Some(id) = self.ai
        {
            detail["ai"] = id.into();
        }
        if source == Source::Script {
            detail["script"] = true.into();
        }
        AccessEntry {
            actor: self.user.clone(),
            session: self.session.clone(),
            address: self.computer.clone(),
            client: Some(concat!("Patina desktop ", env!("CARGO_PKG_VERSION")).into()),
            agent: source == Source::Agent,
            action: at.action.into(),
            project: at.project,
            target: at.target,
            detail,
            ..Default::default()
        }
    }

    fn write(&mut self, e: AccessEntry, always: bool) {
        let done = if always {
            wait(self.log.write(e))
                .map(|_| ())
                .map_err(|e| e.to_string())
        } else {
            wait(self.log.write_once(e))
        };
        if let Err(e) = done {
            log::error!("{e}");
            self.failed = Some(e);
        }
    }

    /// What is on screen now, and who has acted since the last call.
    /// `waiting`: a study was asked for and is still loading.
    pub fn shown(&mut self, now: HashSet<Shown>, waiting: bool, source: Source) {
        if now != self.on_screen {
            let by = self.waiting.unwrap_or(source);
            let mut new: Vec<_> = now.difference(&self.on_screen).cloned().collect();
            new.sort_by_key(|s| s.action);
            for s in new {
                let e = self.entry(by, s, json!({}));
                self.write(e, true);
            }
            self.on_screen = now;
        }
        self.waiting = waiting.then(|| self.waiting.unwrap_or(source));
    }

    /// An agent was given a picture of the slide, or of the whole window.
    pub fn picture(&mut self, at: Shown, region: Option<[f64; 4]>, window: bool) {
        let at = Shown {
            action: "slide.picture",
            ..at
        };
        let detail = if window {
            json!({ "window": true })
        } else {
            json!({ "region": region })
        };
        let e = self.entry(Source::Agent, at, detail);
        self.write(e, true);
    }

    /// A command ran. Exports and an agent's changes are written every time;
    /// an agent's reads and a person's changes (whose edits have a history
    /// of their own) once each half hour.
    pub fn ran(&mut self, source: Source, command: &str, read_only: bool, at: Shown, ok: bool) {
        let export = exports(command);
        if !export && read_only && source != Source::Agent {
            return;
        }
        let mut detail = json!({ "command": command });
        if !ok {
            detail["failed"] = true.into();
        }
        let at = Shown {
            action: if export { "export" } else { "command" },
            ..at
        };
        let always = export || (source == Source::Agent && !read_only);
        let e = self.entry(source, at, detail);
        self.write(e, always);
    }
}

/// Commands that take data out of Patina.
fn exports(command: &str) -> bool {
    command
        .split(['.', '-'])
        .any(|w| w == "export" || w == "report")
        || matches!(
            command,
            "edit.copy" | "edit.cut" | "multiplex.save-gating" | "review.make-copy"
        )
}

/// Copy new entries to `dir` for as long as the log is open.
fn copy_to(log: &Arc<AccessLog>, dir: PathBuf, every: Duration) {
    let log = Arc::downgrade(log);
    let started = std::thread::Builder::new()
        .name("access-log-export".into())
        .spawn(move || {
            while let Some(l) = log.upgrade() {
                if let Err(e) = l.ship(None, &dir) {
                    log::error!("copying the access log: {e}");
                }
                drop(l);
                std::thread::sleep(every);
            }
        });
    if let Err(e) = started {
        log::error!("cannot copy the access log to a folder: {e}");
    }
}

/// `patina access-log`: print or check this computer's log.
pub fn main(args: &[String]) -> i32 {
    let Some(dir) = crate::default_config_dir() else {
        eprintln!("no settings folder");
        return 1;
    };
    match patina_server::cli::access_log(&dir, args) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use patina_server::access_log::Filter;

    fn slide(id: &str) -> Shown {
        Shown {
            action: "slide.view",
            project: Some("p".into()),
            target: Some(id.into()),
            ..Default::default()
        }
    }

    fn entries(dir: &Path) -> Vec<AccessEntry> {
        let log = AccessLog::open(dir, &AccessLogConfig::default()).unwrap();
        assert!(log.verify().unwrap().ok);
        let mut all = wait(log.list(&Filter::default(), 100)).unwrap();
        all.reverse();
        all
    }

    #[test]
    fn what_is_shown_is_written_once_and_stays_after_quitting() {
        let dir = tempfile::tempdir().unwrap();
        for _ in 0..2 {
            let mut a = Access::open(dir.path(), "ann").unwrap().unwrap();
            a.shown(HashSet::from([slide("1")]), false, Source::User);
            a.shown(HashSet::from([slide("1")]), false, Source::User);
            a.shown(
                HashSet::from([slide("1"), slide("2")]),
                false,
                Source::Agent,
            );
        }
        let all = entries(dir.path());
        let got: Vec<_> = all
            .iter()
            .map(|e| (e.target.as_deref().unwrap(), e.agent))
            .collect();
        assert_eq!(got, [("1", false), ("2", true), ("1", false), ("2", true)]);
        assert_ne!(all[0].session, all[2].session);
    }

    #[test]
    fn a_study_that_loads_later_is_the_agents_who_asked() {
        let dir = tempfile::tempdir().unwrap();
        let mut a = Access::open(dir.path(), "ann").unwrap().unwrap();
        a.shown(HashSet::new(), true, Source::Agent);
        a.shown(HashSet::new(), true, Source::User);
        a.shown(HashSet::from([slide("ct")]), false, Source::User);
        a.shown(HashSet::from([slide("next")]), false, Source::User);
        let by: Vec<bool> = entries(dir.path()).iter().map(|e| e.agent).collect();
        assert_eq!(by, [true, false]);
    }

    #[test]
    fn exports_and_agent_changes_are_written_every_time() {
        let dir = tempfile::tempdir().unwrap();
        let mut a = Access::open(dir.path(), "ann").unwrap().unwrap();
        for _ in 0..2 {
            a.ran(Source::User, "figure.export", false, slide("1"), true);
            a.ran(Source::User, "view.zoom", false, slide("1"), true);
            a.ran(Source::User, "layers.list", true, slide("1"), true);
            a.ran(Source::Agent, "objects.add", false, slide("1"), false);
            a.ran(Source::Agent, "layers.list", true, slide("1"), true);
        }
        let all = entries(dir.path());
        let count = |c: &str| all.iter().filter(|e| e.detail["command"] == c).count();
        assert_eq!(count("figure.export"), 2);
        assert_eq!(count("view.zoom"), 1);
        assert_eq!(count("objects.add"), 2);
        assert_eq!(count("layers.list"), 1);
        assert_eq!(all[0].action, "export");
        assert_eq!(all[2].detail["failed"], true);
    }

    #[test]
    fn it_can_be_turned_off_and_copied_to_a_folder() {
        let dir = tempfile::tempdir().unwrap();
        let set = |v: Value| {
            std::fs::write(
                dir.path().join("settings.json"),
                json!({ "access_log": v }).to_string(),
            )
            .unwrap();
        };
        set(json!({ "enabled": false }));
        assert!(Access::open(dir.path(), "ann").unwrap().is_none());

        let out = tempfile::tempdir().unwrap();
        set(json!({ "export_dir": out.path(), "export_secs": 1 }));
        let mut a = Access::open(dir.path(), "ann").unwrap().unwrap();
        a.shown(HashSet::from([slide("1")]), false, Source::User);
        let end = std::time::Instant::now() + Duration::from_secs(20);
        while std::fs::read_dir(out.path()).unwrap().next().is_none() {
            assert!(std::time::Instant::now() < end, "not copied");
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}
