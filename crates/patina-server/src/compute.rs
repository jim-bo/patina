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
//! location's data class, and no better ranked target that could run the
//! job is live (unless the job has waited longer than that target's
//! `overflow_after`). A job on a location that no target may run is
//! refused at the start, rather than left waiting or moved.

use serde::Deserialize;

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
    /// Data classes it may touch; left out for any. A location with no
    /// data class is only run on targets that leave this out.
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

/// The data classes a storage location can have.
const CLASSES: [&str; 4] = ["identified", "limited", "deidentified", "public"];

fn one() -> u32 {
    1
}

impl ComputeTarget {
    /// Whether it may run jobs on `location` (by name).
    pub fn may_run(&self, location: &str) -> bool {
        if !self.reaches.is_empty() && !self.reaches.iter().any(|r| r == location) {
            return false;
        }
        match &self.allows {
            None => true,
            Some(allowed) => patina_slide::locations::get(location)
                .and_then(|l| l.data_class.clone())
                .is_some_and(|c| allowed.contains(&c)),
        }
    }

    /// Whether `account` may serve it.
    pub fn admits(&self, account: &str) -> bool {
        self.accounts.is_empty() || self.accounts.iter().any(|a| a == account)
    }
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
            if !CLASSES.contains(&c.as_str()) {
                return Err(format!(
                    "[[jobs.compute]] {}: allows {c:?}, which is not {}",
                    t.name,
                    CLASSES.join(", ")
                ));
            }
        }
    }
    Ok(())
}

/// Why no target may run jobs on `location`, for the refusal.
pub fn why_none(location: &str) -> String {
    let class = patina_slide::locations::get(location)
        .and_then(|l| l.data_class.clone())
        .map_or_else(|| "no data class".to_owned(), |c| format!("data class {c}"));
    format!(
        "no compute target in [[jobs.compute]] may run jobs on {location} ({class}): add {location} to a target's reaches, and its data class to the target's allows"
    )
}
