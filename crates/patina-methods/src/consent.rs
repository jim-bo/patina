//! What a person allowed: outside methods at all, and which ones.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use patina_core::phi_standing::PhiStanding;
use serde::{Deserialize, Serialize};

use crate::{Method, load_dir, manifest};

/// Whether a plain command may be given a slide that stands like this with
/// patient details. Only a slide someone signed off, or one its publisher
/// released, will do: a check that found nothing is not a sign-off, and a
/// slide nobody looked at counts as identified.
///
/// A match without a catch-all, so that a new standing has to be decided here.
pub fn cleared(standing: PhiStanding) -> Result<(), String> {
    let why = match standing {
        PhiStanding::PublicSource | PhiStanding::Deidentified => return Ok(()),
        PhiStanding::ContainsPhi => "it contains patient details",
        PhiStanding::Original => {
            "it is the original of a de-identified copy. Run the method on the copy"
        }
        PhiStanding::OutOfDateCopy => "it is an out-of-date copy that is not to be shared",
        PhiStanding::Flagged => "the check for patient details flagged it",
        PhiStanding::BlackoutsUnchecked => "its blackouts wait for a second person's check",
        PhiStanding::NotChecked => "it has not been checked for patient details",
        PhiStanding::NothingFound => {
            "nobody has signed off that it holds no patient details. The check found none"
        }
    };
    Err(format!(
        "An outside method can't open this slide: {why}. A method runs as a program on this \
         computer and could send the slide elsewhere, so it only gets public slides and slides \
         signed off as de-identified."
    ))
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    enabled: bool,
    /// The digest agreed to, by method id.
    methods: BTreeMap<String, String>,
    /// Where the methods are: folders with a `method.toml`, or folders of
    /// such folders.
    folders: Vec<PathBuf>,
}

/// The switch for outside methods, off at first, and the methods a person
/// agreed to, kept in one file. Agreement is to a method as it was: when its
/// manifest or script changes, it has to be given again.
///
/// Changing any of it is for people. No agent's command may call
/// [`set_enabled`](Self::set_enabled) or [`agree`](Self::agree).
#[derive(Debug)]
pub struct Consent {
    path: PathBuf,
    saved: Saved,
}

impl Consent {
    /// From `path`. A missing file means nothing was allowed; a damaged one
    /// is an error, and allows nothing either.
    pub fn load(path: &Path) -> Result<Self, String> {
        let saved = match std::fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|e| format!("{} is damaged: {e}", path.display()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Saved::default(),
            Err(e) => return Err(format!("{}: {e}", path.display())),
        };
        Ok(Self {
            path: path.to_owned(),
            saved,
        })
    }

    pub fn enabled(&self) -> bool {
        self.saved.enabled
    }

    pub fn set_enabled(&mut self, on: bool) -> Result<(), String> {
        self.change(|s| s.enabled = on)
    }

    /// Whether the person agreed to `method` exactly as it was read.
    pub fn agreed(&self, method: &Method) -> bool {
        self.saved.methods.get(&method.id) == Some(&method.digest)
    }

    /// Whether they agreed to an earlier form of it.
    pub fn changed(&self, method: &Method) -> bool {
        self.saved.methods.contains_key(&method.id) && !self.agreed(method)
    }

    pub fn agree(&mut self, method: &Method) -> Result<(), String> {
        self.change(|s| {
            s.methods.insert(method.id.clone(), method.digest.clone());
        })
    }

    pub fn withdraw(&mut self, id: &str) -> Result<(), String> {
        self.change(|s| {
            s.methods.remove(id);
        })
    }

    pub fn folders(&self) -> &[PathBuf] {
        &self.saved.folders
    }

    /// Lists the methods in `dir` from now on. It allows none of them.
    pub fn add_folder(&mut self, dir: &Path) -> Result<(), String> {
        if methods_in(dir).is_empty() {
            return Err(format!(
                "There is no {} in {} or in a folder inside it.",
                manifest::FILE,
                dir.display()
            ));
        }
        self.change(|s| {
            if !s.folders.iter().any(|f| f == dir) {
                s.folders.push(dir.to_owned());
            }
        })
    }

    pub fn remove_folder(&mut self, dir: &Path) -> Result<(), String> {
        self.change(|s| s.folders.retain(|f| f != dir))
    }

    /// Every method in the folders, each with the folder it was listed by.
    pub fn listed(&self) -> Vec<(PathBuf, Result<Method, String>)> {
        let of = |f: &PathBuf| {
            let mut all = methods_in(f);
            if all.is_empty() {
                all.push(Err(format!("{}: no method there any more", f.display())));
            }
            all.into_iter().map(|m| (f.clone(), m)).collect::<Vec<_>>()
        };
        self.saved.folders.iter().flat_map(of).collect()
    }

    /// Saved first, so that what is on disk and what is in force agree.
    fn change(&mut self, f: impl FnOnce(&mut Saved)) -> Result<(), String> {
        let mut next = self.saved.clone();
        f(&mut next);
        let fail = |e: std::io::Error| format!("{}: {e}", self.path.display());
        let dir = self.path.parent().ok_or("no folder to save in")?;
        std::fs::create_dir_all(dir).map_err(fail)?;
        let file = tempfile::NamedTempFile::new_in(dir).map_err(fail)?;
        serde_json::to_writer_pretty(&file, &next).map_err(|e| e.to_string())?;
        file.persist(&self.path).map_err(|e| fail(e.error))?;
        self.saved = next;
        Ok(())
    }

    /// Why `method` may not run, if it may not.
    pub fn check(&self, method: &Method) -> Result<(), String> {
        if !self.enabled() {
            return Err("Outside methods are switched off in this Patina.".into());
        }
        if self.changed(method) {
            return Err(format!(
                "{} has changed since it was allowed. Look at its command and allow it again.",
                method.name
            ));
        }
        if !self.agreed(method) {
            return Err(format!("{} has not been allowed to run yet.", method.name));
        }
        Ok(())
    }
}

fn methods_in(dir: &Path) -> Vec<Result<Method, String>> {
    if dir.join(manifest::FILE).is_file() {
        return vec![Method::load(dir)];
    }
    load_dir(dir)
}
