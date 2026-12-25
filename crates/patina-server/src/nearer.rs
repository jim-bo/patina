//! A worker reads slides from the nearest copy, and brings one nearer before
//! long work on it ([`patina_slide::near`]).
//!
//! The server is asked before each copy, which checks the slide's data tag
//! against what the folder takes and writes the movement log
//! ([`crate::governance`]). Without its yes, and whenever something goes
//! wrong, the slide is read where it is: a copy only ever saves time.

use patina_slide::near::{self, Keep, Nearest};
use serde_json::{Value, json};

use crate::worker::Client;

/// The job a slide is read for.
pub(crate) struct For<'a> {
    pub client: &'a Client,
    /// The worker's name, as it claimed the job.
    pub name: &'a str,
    pub job: &'a str,
    pub slide: &'a str,
    /// Whether the work reads most of the slide, so that a copy pays off.
    pub all_of_it: bool,
}

impl For<'_> {
    fn tell(&self, mut what: Value) -> Result<Value, String> {
        what["name"] = json!(self.name);
        let path = format!("/api/v1/worker/jobs/{}/moves", self.job);
        self.client.post_json(&path, &what)
    }

    /// Where to read the slide at `uri` from. `say` is told how the copying
    /// goes, and returns false to stop it.
    pub fn place(&self, uri: &str, say: &dyn Fn(String) -> bool) -> String {
        let nearest = near::find(uri).unwrap_or_else(|e| {
            log::warn!("{uri}: {e}");
            Nearest::There
        });
        match nearest {
            Nearest::There => uri.to_owned(),
            Nearest::Copy(p) | Nearest::Kept(p) => p.display().to_string(),
            Nearest::Far { bytes, keep } if self.all_of_it => {
                self.bring(uri, bytes, &keep, say).unwrap_or_else(|e| {
                    log::warn!("{uri}: not copied, read where it is: {e}");
                    uri.to_owned()
                })
            }
            Nearest::Far { .. } => uri.to_owned(),
        }
    }

    fn bring(
        &self,
        uri: &str,
        bytes: u64,
        keep: &Keep,
        say: &dyn Fn(String) -> bool,
    ) -> Result<String, String> {
        let to = keep.folder.display().to_string();
        self.tell(json!({
            "what": "copy", "slide": self.slide, "to": to, "allows": keep.allows, "bytes": bytes,
        }))?;
        let progress = |at: u64| {
            say(format!(
                "Copying the slide nearer: {}%",
                at * 100 / bytes.max(1)
            ))
        };
        let done = near::bring(uri, keep, &progress).map_err(|e| e.to_string())?;
        if !done.removed.is_empty() {
            self.tell(json!({ "what": "deleted", "to": to, "addresses": done.removed }))?;
        }
        self.tell(json!({
            "what": "copied", "slide": self.slide, "to": to, "bytes": done.bytes,
            "sha256": done.sha256,
        }))?;
        Ok(done.path.display().to_string())
    }
}
