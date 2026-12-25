//! Compute targets: `[[jobs.compute]]` in `server.toml` names each place
//! worker jobs may run (a hospital cluster, a cloud project), what storage
//! it reaches, which data classes it may touch, and in what order to use
//! them. With none listed, any worker that reaches a location takes its
//! jobs, as before.
//!
//! ```toml
//! [[jobs.compute]]
//! name     = "hospital-a100"
//! launcher = "slurm"                         # what runs it; for people
//! accounts = ["svc-slurm"]                   # who may serve it
//! reaches  = ["pathology-share"]             # storage locations
//! allows   = ["identified", "deidentified"] # data classes
//! rank     = 1                               # tried first
//! overflow_after = 600                       # then others may help
//!
//! [[jobs.compute]]
//! name    = "gcp-l4"
//! launcher = "cloud-run"
//! reaches = ["gs-research"]
//! allows  = ["deidentified"]
//! rank    = 2
//! ```
//!
//! A worker says which target it serves (`worker --target NAME`). It is
//! handed a job only if the target reaches the job's location, allows the
//! data's tag ([`crate::governance`]), and no better ranked target that could run the
//! job is live (unless the job has waited longer than that target's
//! `overflow_after`). A job on a location that no target may run is
//! refused at the start, rather than left waiting or moved.

use serde::Deserialize;

use crate::governance::{Class, Tag};

/// One `[[jobs.compute]]` table.
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ComputeTarget {
    pub name: String,
    /// What runs it (`slurm`, `processes`, `cloud-run`...): shown to
    /// people, not checked.
    #[serde(default)]
    pub launcher: Option<String>,
    /// Accounts that may serve it; empty for any worker account.
    #[serde(default)]
    pub accounts: Vec<String>,
    /// Storage locations it reaches; empty for whichever its workers name.
    #[serde(default)]
    pub reaches: Vec<String>,
    /// Data classes it may touch, and `sensitive` if it may touch sensitive
    /// data of them; left out for public data only.
    #[serde(default)]
    pub allows: Option<Vec<String>>,
    /// Lower is tried first.
    #[serde(default = "one")]
    pub rank: u32,
    /// Seconds a job waits for this target before lower ranked ones may
    /// take it; left out for never.
    #[serde(default)]
    pub overflow_after: Option<u64>,
}

/// In `allows`, beside the data classes.
const SENSITIVE: &str = "sensitive";

fn one() -> u32 {
    1
}

impl ComputeTarget {
    /// Whether it may touch data tagged `tag`.
    pub fn may_touch(&self, tag: Tag) -> bool {
        match &self.allows {
            Some(allowed) => allows(allowed, tag),
            None => tag.class == Class::Public && !tag.sensitive,
        }
    }

    /// Whether it may run jobs on data tagged `tag` in `location` (by name).
    pub fn may_run(&self, location: &str, tag: Tag) -> bool {
        if !self.reaches.is_empty() && !self.reaches.iter().any(|r| r == location) {
            return false;
        }
        self.may_touch(tag)
    }

    /// Whether `account` may serve it.
    pub fn admits(&self, account: &str) -> bool {
        self.accounts.is_empty() || self.accounts.iter().any(|a| a == account)
    }
}

/// Whether a list of data classes, and `sensitive`, takes data tagged `tag`.
pub fn allows(list: &[String], tag: Tag) -> bool {
    let has = |what: &str| list.iter().any(|a| a == what);
    has(tag.class.name()) && (!tag.sensitive || has(SENSITIVE))
}

/// Check the targets: names unique and not empty.
pub fn check(targets: &[ComputeTarget]) -> Result<(), String> {
    let mut seen = std::collections::HashSet::new();
    for t in targets {
        if t.name.trim().is_empty() {
            return Err("[[jobs.compute]]: a target has no name".into());
        }
        if !seen.insert(&t.name) {
            return Err(format!(
                "[[jobs.compute]]: two targets are named {}",
                t.name
            ));
        }
        for c in t.allows.iter().flatten() {
            if c != SENSITIVE && Class::parse(c).is_none() {
                return Err(format!(
                    "[[jobs.compute]] {}: allows {c:?}, which is not {} or {SENSITIVE}",
                    t.name,
                    Class::ALL.map(Class::name).join(", ")
                ));
            }
        }
    }
    Ok(())
}

/// Why no target may run jobs on data tagged `tag` in `location`, for the
/// refusal.
pub fn why_none(location: &str, tag: Tag) -> String {
    format!(
        "no compute target in [[jobs.compute]] may run jobs on {tag} data in {location}: a target needs {location} in its reaches, and what the data is tagged in its allows"
    )
}

/// Whether a machine started for one job, outside the site
/// ([`crate::cloud_run`]), may have data tagged `tag`: public data only.
pub fn on_started_machine(tag: Tag) -> Result<(), String> {
    if tag.class == Class::Public && !tag.sensitive {
        return Ok(());
    }
    Err(format!(
        "the slide is tagged {tag}, and only public slides go to the machines this server starts"
    ))
}
