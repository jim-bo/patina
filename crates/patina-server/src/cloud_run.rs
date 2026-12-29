//! Cell detection on Google Cloud Run: a small server that sleeps when
//! nobody uses it starts a machine of its own for each run, and the machine
//! is gone when the run is over.
//!
//! ```toml
//! [jobs]
//! token_file = "/secrets/jobs/value"
//!
//! [jobs.cloud_run]
//! job = "projects/PROJECT/locations/REGION/jobs/NAME"
//! ```
//!
//! No worker has to wait for work, unlike with a [launcher](crate::launcher):
//! the server itself starts the Cloud Run job, as the service account it runs
//! as, and names the Patina job in the environment (`PATINA_JOB`). The machine
//! runs `patina-server worker exec`, which fetches that job, reports, and
//! sends the cells like any worker, so all the server does meanwhile is
//! answer requests. A machine that never reports loses the job after
//! [`START`]; it is not started again, because each start costs money.

use std::sync::Arc;
use std::time::Duration;

use serde::Deserialize;
use serde_json::{Value, json};

const API: &str = "https://run.googleapis.com";

/// The worker that all these machines are, to the server.
pub const LOGIN: &str = "cloud-run";
pub const NAME: &str = "detect";

/// How long a machine may take to start and open the slide.
pub const START: Duration = Duration::from_secs(240);

/// `[jobs.cloud_run]`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CloudRunConfig {
    /// The Cloud Run job to run, `projects/P/locations/R/jobs/NAME`.
    pub job: String,
    /// Another address for Google's API and for its tokens, for tests.
    #[serde(default)]
    pub api: Option<String>,
    #[serde(default)]
    pub token_url: Option<String>,
    /// A whole slide is shared among as many machines as it takes for each to
    /// have about this many tiles (default 600, about ten minutes).
    #[serde(default)]
    pub tiles_per_machine: Option<usize>,
}

/// Machines for one run at most, however large the slide.
const MOST_MACHINES: usize = 40;
const TILES: usize = 600;

/// How long one of the machines that share a slide may take, in seconds: twice
/// what it should, at about a second a tile, and 20 minutes at least. For a
/// run on one machine it is what the Cloud Run job says.
fn share_seconds(machines: usize, tiles: usize) -> usize {
    (2 * tiles.div_ceil(machines.max(1))).max(1200)
}

impl CloudRunConfig {
    pub fn check(&self) -> Result<(), String> {
        let parts: Vec<&str> = self.job.split('/').collect();
        let plain = |s: &str| {
            !s.is_empty()
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b))
        };
        match parts[..] {
            ["projects", p, "locations", r, "jobs", j] if [p, r, j].into_iter().all(plain) => {
                Ok(())
            }
            _ => Err(format!(
                "[jobs.cloud_run] job {:?} is not projects/PROJECT/locations/REGION/jobs/NAME",
                self.job
            )),
        }
    }

    /// How many machines share a slide with this many tiles to look at.
    pub fn machines(&self, tiles: usize) -> usize {
        let each = self.tiles_per_machine.unwrap_or(TILES).max(1);
        tiles.div_ceil(each).clamp(1, MOST_MACHINES)
    }

    /// Start a machine for the Patina job `id`, or as many as share its tiles
    /// (`share` is machines and tiles). It waits for Google's answer, so call it away from the threads that
    /// answer requests.
    pub fn start(&self, id: &str, share: Option<(usize, usize)>) -> Result<(), String> {
        let agent = agent();
        let token_url = self.token_url.as_deref();
        let token = token(&agent, token_url.unwrap_or(crate::docs::GOOGLE_TOKEN))?;
        let api = self.api.as_deref().unwrap_or(API);
        let env = json!([{ "name": "PATINA_JOB", "value": id }]);
        let mut overrides = json!({ "containerOverrides": [{ "env": env }] });
        if let Some((machines, tiles)) = share {
            // Each finds its number in CLOUD_RUN_TASK_INDEX.
            overrides["taskCount"] = json!(machines);
            overrides["timeout"] = json!(format!("{}s", share_seconds(machines, tiles)));
        }
        let mut r = agent
            .post(format!("{api}/v2/{}:run", self.job))
            .header("authorization", format!("Bearer {token}"))
            .header("content-type", "application/json")
            .send(json!({ "overrides": overrides }).to_string())
            .map_err(|e| format!("Cloud Run: {e}"))?;
        if r.status().is_success() {
            return Ok(());
        }
        let text = r.body_mut().read_to_string().unwrap_or_default();
        let said: Value = serde_json::from_str(&text).unwrap_or_default();
        let why = said["error"]["message"].as_str().unwrap_or_default();
        Err(format!("Cloud Run: {}: {why}", r.status()))
    }
}

fn agent() -> ureq::Agent {
    #[allow(deprecated)] // the one that builds without cmake
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let tls = ureq::tls::TlsConfig::builder()
        .unversioned_rustls_crypto_provider(provider)
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .build();
    ureq::Agent::config_builder()
        .tls_config(tls)
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(30)))
        .build()
        .new_agent()
}

/// A token of the service account this server runs as.
fn token(agent: &ureq::Agent, url: &str) -> Result<String, String> {
    let r = agent.get(url).header("Metadata-Flavor", "Google").call();
    let mut r = r.map_err(|e| format!("no sign-in from Google Cloud: {e}"))?;
    let text = r.body_mut().read_to_string().unwrap_or_default();
    // Never with the text, which may hold the token.
    let said: Value = serde_json::from_str(&text).unwrap_or_default();
    let token = said["access_token"].as_str().map(str::to_owned);
    token.ok_or_else(|| format!("no sign-in from Google Cloud: {}", r.status()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_job_is_a_whole_name() {
        let named = |job: &str| CloudRunConfig {
            job: job.into(),
            api: None,
            token_url: None,
            tiles_per_machine: None,
        };
        assert!(
            named("projects/p-1/locations/us-east4/jobs/cells")
                .check()
                .is_ok()
        );
        for bad in [
            "cells",
            "projects/p/locations/r/jobs/",
            "projects/p/locations/r/jobs/a?b",
        ] {
            assert!(named(bad).check().is_err(), "{bad}");
        }
        let run = named("projects/p/locations/r/jobs/j");
        let machines = [0, 600, 601, 12_800, 1_000_000].map(|n| run.machines(n));
        assert_eq!(machines, [1, 1, 2, 22, MOST_MACHINES]);
        // With no more machines to be had, each gets the time its tiles take.
        assert_eq!(share_seconds(22, 12_800), 1200);
        assert_eq!(share_seconds(MOST_MACHINES, 40_000), 2000);
    }
}
