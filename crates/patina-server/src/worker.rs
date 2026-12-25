//! Jobs run near the data: a `patina-server worker` on a computer that can
//! reach a storage location (a cluster login node, a GPU box beside the
//! archive) claims the server's jobs on that location's slides, runs them
//! there, and sends the results back. The server never moves the slide.
//!
//! A location opts in with `jobs = "worker"` in its `[[storage]]` table.
//! The worker signs in with an API token of an account that is an
//! administrator or listed in `[jobs] workers`, and is set up with the same
//! location names (its own `[[storage]]` tables), pointing at the storage
//! as that computer sees it.
//!
//! The protocol, all under `/api/v1/worker/`:
//!
//! - `POST claim` `{name, locations, kinds, detectors}`: the oldest queued
//!   job the worker can run, or `{"job": null}`. The claim lasts one lease
//!   ([`crate::jobs::LEASE`]).
//! - `POST jobs/{id}/report` `{name, done, total, message}`: progress;
//!   renews the lease. Answers `{"cancel": true}` when someone cancelled.
//! - `POST jobs/{id}/detections?name=` with the detections
//!   ([`Detections::encode`]) as the body: stored with the slide, which
//!   finishes the job.
//! - `POST jobs/{id}/fail` `{name, error}`: the job failed (`"cancelled"`
//!   when it stopped because it was cancelled).
//!
//! Machines that share one job have more calls: [`crate::parts`].
//!
//! A worker that stops reporting loses its claim when the lease runs out,
//! and the job goes back to the queue for another (at most
//! [`crate::jobs::MAX_ATTEMPTS`] times).

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::{FromRequestParts, Path as UrlPath, Query, State};
use axum::http::request::Parts;
use axum::routing::post;
use axum::{Json, Router};
use patina_core::analysis::{CANCELLED, merge_detections};
use patina_core::{Detections, Detector, DetectorOutput, Progress, Region, TileSource, WithInfo};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::error::{ApiError, ApiResult};
use crate::server::{Caller, Server, St};

/// `[jobs]` in `server.toml`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JobsConfig {
    /// Accounts (besides administrators) whose tokens may claim jobs as
    /// workers. Give a worker its own account, not a person's.
    #[serde(default)]
    pub workers: Vec<String>,
    /// A file with the secret (its first line) by which the machines of
    /// `cloud_run` say who they are. It opens only the calls about a job
    /// such a machine has.
    #[serde(default)]
    pub token_file: Option<PathBuf>,
    /// Run cell detection on Cloud Run (see [`crate::cloud_run`]).
    #[serde(default)]
    pub cloud_run: Option<crate::cloud_run::CloudRunConfig>,
    /// Where worker jobs may run (`[[jobs.compute]]`): see [`crate::compute`].
    #[serde(default)]
    pub compute: Vec<crate::compute::ComputeTarget>,
}

impl JobsConfig {
    /// The hash of the token of `cloud_run`'s machines, or what is wrong with
    /// the settings.
    pub(crate) fn machines_token(&self) -> Result<Option<String>, String> {
        let Some(run) = &self.cloud_run else {
            return Ok(None);
        };
        run.check()?;
        let file = self.token_file.as_ref();
        let file = file.ok_or("[jobs.cloud_run] needs [jobs] token_file")?;
        let secret = crate::limits::secret_in(file)?;
        Ok(Some(crate::auth::token_hash(&secret)))
    }
}

/// Who a job was given to: a worker's account, or a machine started for it.
pub(crate) struct HasJob(pub(crate) String);

impl FromRequestParts<Arc<Server>> for HasJob {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, st: &Arc<Server>) -> ApiResult<Self> {
        let given = crate::server::request_token_hash(&parts.headers, parts.uri.path());
        if given.is_some() && given == st.machines {
            return Ok(Self(crate::cloud_run::LOGIN.into()));
        }
        let c = <Caller as FromRequestParts<Arc<Server>>>::from_request_parts(parts, st).await?;
        may_work(st, &c)?;
        // Not a person's to claim: it would be taken for such a machine.
        if c.user.login == crate::cloud_run::LOGIN {
            return Err(ApiError::forbidden(
                "this account's name is taken by the server",
            ));
        }
        Ok(Self(c.user.login))
    }
}

fn may_work(st: &Server, c: &Caller) -> ApiResult<()> {
    if c.user.admin || st.config().jobs.workers.contains(&c.user.login) {
        Ok(())
    } else {
        Err(ApiError::forbidden(
            "only administrators and the accounts in [jobs] workers run jobs as workers",
        ))
    }
}

/// The name a worker goes by: the one it gives, after the account's login.
pub(crate) fn worker_name(login: &str, name: Option<&str>) -> String {
    match name.map(str::trim).filter(|n| !n.is_empty()) {
        Some(n) => format!("{login}/{n}"),
        None => login.to_owned(),
    }
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct Claim {
    #[serde(default)]
    name: Option<String>,
    /// The storage locations the worker reaches.
    locations: Vec<String>,
    /// The job kinds it runs; empty for any.
    #[serde(default)]
    kinds: Vec<String>,
    /// The detectors it has; empty for any.
    #[serde(default)]
    detectors: Vec<String>,
    /// Where its networks run: `cpu`, `cuda:0`, `metal:0`.
    #[serde(default)]
    device: Option<String>,
    /// The compute target it serves (`[[jobs.compute]]`); needed when the
    /// server lists any.
    #[serde(default)]
    target: Option<String>,
}

#[utoipa::path(
    post,
    path = "/api/v1/worker/claim",
    tag = "jobs",
    summary = "Workers: take the oldest queued job on data this worker reaches",
    request_body = Claim,
    responses((status = 200, body = serde_json::Value), (status = 401, description = "Not signed in", body = crate::error::ErrorBody), (status = 403, description = "Not a worker", body = crate::error::ErrorBody))
)]
pub(crate) async fn claim(
    State(st): St,
    c: Caller,
    Json(body): Json<Claim>,
) -> ApiResult<Json<Value>> {
    may_work(&st, &c)?;
    let name = worker_name(&c.user.login, body.name.as_deref());
    let targets = &st.config().jobs.compute;
    let target = body
        .target
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty());
    match target {
        None if !targets.is_empty() => {
            return Err(ApiError::bad(
                "this server lists compute targets ([[jobs.compute]]): say which one this worker serves (worker --target NAME)",
            ));
        }
        None => {}
        Some(t) => {
            let found = targets.iter().find(|x| x.name == t).ok_or_else(|| {
                ApiError::bad(format!("no compute target {t} in [[jobs.compute]]"))
            })?;
            if !found.admits(&c.user.login) {
                return Err(ApiError::forbidden(format!(
                    "{} may not serve the compute target {t}",
                    c.user.login
                )));
            }
        }
    }
    let target = target.map(str::to_owned);
    let body = Arc::new(body);
    let job = loop {
        let (worker, target, body) = (name.clone(), target.clone(), body.clone());
        let claimed = st.jobs.run(move |jobs| {
            jobs.claim(
                &worker,
                &body.locations,
                &body.kinds,
                &body.detectors,
                body.device.as_deref(),
                target.as_deref(),
            )
        });
        let Some(job) = claimed.await else {
            return Ok(Json(json!({ "job": null })));
        };
        match st.check_hand_out(&c.user.login, &name, &job, true).await {
            Ok(()) => break job,
            // Its slides were tagged more strictly meanwhile, and it has
            // failed: the next one.
            Err(e) if e.status == axum::http::StatusCode::FORBIDDEN => {}
            Err(e) => return Err(e),
        }
    };
    st.db
        .audit(
            &c.user.login,
            "job_claimed",
            job.spec.project.as_deref(),
            job.spec.slide.as_deref(),
            json!({ "job": job.id, "worker": name }),
        )
        .await
        .map_err(ApiError::internal)?;
    Ok(Json(handed_out(&job, &name)))
}

/// A claimed job as a worker sees it.
fn handed_out(job: &crate::jobs::Job, worker: &str) -> Value {
    json!({
        "job": {
            "id": job.id,
            "kind": job.spec.kind,
            "label": job.spec.label,
            "detector": job.spec.detector,
            "region": job.spec.region,
            "location": job.spec.location,
            "task": job.spec.task,
            "finished": job.finished_slides(),
        },
        "worker": worker,
        "lease_seconds": crate::jobs::LEASE.as_secs(),
    })
}

#[utoipa::path(
    get,
    path = "/api/v1/worker/jobs/{id}",
    tag = "jobs",
    summary = "Workers: a job this worker claimed, for the batch job a launcher started",
    params(("id" = String, Path, description = "Job id"), ("name" = Option<String>, Query, description = "The worker's name, as it claimed the job")),
    responses((status = 200, body = serde_json::Value), (status = 403, description = "Not a worker", body = crate::error::ErrorBody), (status = 409, description = "Not this worker's job", body = crate::error::ErrorBody))
)]
pub(crate) async fn claimed(
    State(st): St,
    HasJob(login): HasJob,
    UrlPath(id): UrlPath<String>,
    Query(q): Query<Named>,
) -> ApiResult<Json<Value>> {
    let name = worker_name(&login, q.name.as_deref());
    let worker = name.clone();
    let held = st.jobs.run(move |jobs| jobs.held_job(&id, &worker));
    let job = held.await.map_err(conflict)?;
    st.check_hand_out(&login, &name, &job, false).await?;
    Ok(Json(handed_out(&job, &name)))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct Report {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    done: usize,
    #[serde(default)]
    total: usize,
    #[serde(default)]
    message: Option<String>,
    /// Which part of a shared job this is about ([`crate::parts`]).
    #[serde(default)]
    part: Option<usize>,
}

#[utoipa::path(
    post,
    path = "/api/v1/worker/jobs/{id}/report",
    tag = "jobs",
    summary = "Workers: report progress on a claimed job; says whether to stop",
    params(("id" = String, Path, description = "Job id")),
    request_body = Report,
    responses((status = 200, body = serde_json::Value), (status = 403, description = "Not a worker", body = crate::error::ErrorBody), (status = 409, description = "Not this worker's job", body = crate::error::ErrorBody))
)]
pub(crate) async fn report(
    State(st): St,
    HasJob(login): HasJob,
    UrlPath(id): UrlPath<String>,
    Json(body): Json<Report>,
) -> ApiResult<Json<Value>> {
    let name = worker_name(&login, body.name.as_deref());
    let cancel = match body.part {
        Some(part) => crate::parts::report(&st, id, name, part, body.done, body.message).await?,
        None => {
            let report = st
                .jobs
                .run(move |jobs| jobs.report(&id, &name, body.done, body.total, body.message));
            report.await.map_err(conflict)?
        }
    };
    Ok(Json(json!({ "cancel": cancel })))
}

pub(crate) fn conflict(e: String) -> ApiError {
    ApiError::new(axum::http::StatusCode::CONFLICT, e)
}

#[derive(Deserialize)]
pub(crate) struct Named {
    #[serde(default)]
    pub(crate) name: Option<String>,
}

#[utoipa::path(
    post,
    path = "/api/v1/worker/jobs/{id}/detections",
    tag = "jobs",
    summary = "Workers: send a detection job's results, which finishes it",
    params(("id" = String, Path, description = "Job id"), ("name" = Option<String>, Query, description = "The worker's name, as it claimed the job")),
    request_body(content = Vec<u8>, content_type = "application/octet-stream"),
    responses((status = 200, body = patina_core::JobStatus), (status = 400, description = "Not detections", body = crate::error::ErrorBody), (status = 403, description = "Not a worker", body = crate::error::ErrorBody), (status = 409, description = "Not this worker's job", body = crate::error::ErrorBody))
)]
pub(crate) async fn detections(
    State(st): St,
    HasJob(login): HasJob,
    UrlPath(id): UrlPath<String>,
    Query(q): Query<Named>,
    body: Bytes,
) -> ApiResult<Json<patina_core::JobStatus>> {
    let name = worker_name(&login, q.name.as_deref());
    let (job_id, worker) = (id.clone(), name.clone());
    let held = st.jobs.run(move |jobs| jobs.holding(&job_id, &worker));
    let job = held.await.map_err(conflict)?;
    let (Some(project), Some(slide), Some(region)) = (
        job.spec.project.clone(),
        job.spec.slide.clone(),
        job.spec.region.clone(),
    ) else {
        return Err(ApiError::bad(format!("job {id} is not a detection job")));
    };
    let found = Detections::decode(&body)
        .map_err(|e| ApiError::bad(format!("the body is not detections: {e}")))?;
    let out = output_of(found);
    let user = job.spec.user.clone();
    let server = st.clone();
    let stored = tokio::task::spawn_blocking(move || {
        server.update_detections(&user, &project, &slide, |d| {
            let n = merge_detections(d, &region, out);
            (n, d.len())
        })
    })
    .await
    .map_err(ApiError::internal)?;
    let result = stored.map(|(n, total)| json!({ "objects": n, "total": total }));
    let end = st.jobs.run(move |jobs| jobs.complete(&id, &name, result));
    Ok(Json(end.await.map_err(conflict)?.status()))
}

/// A worker's detections as a detector's output, to merge like the
/// server's own.
pub(crate) fn output_of(d: Detections) -> DetectorOutput {
    let rows = (0..d.len())
        .filter_map(|i| Some((d.get(i)?.clone(), d.row(i).to_vec())))
        .collect();
    DetectorOutput {
        columns: d.columns().to_vec(),
        rows,
        run: d.runs.first().cloned().unwrap_or(Value::Null),
    }
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct Fail {
    #[serde(default)]
    name: Option<String>,
    error: String,
}

#[utoipa::path(
    post,
    path = "/api/v1/worker/jobs/{id}/fail",
    tag = "jobs",
    summary = "Workers: say a claimed job failed (or stopped, with error \"cancelled\")",
    params(("id" = String, Path, description = "Job id")),
    request_body = Fail,
    responses((status = 200, body = patina_core::JobStatus), (status = 403, description = "Not a worker", body = crate::error::ErrorBody), (status = 409, description = "Not this worker's job", body = crate::error::ErrorBody))
)]
pub(crate) async fn fail(
    State(st): St,
    HasJob(login): HasJob,
    UrlPath(id): UrlPath<String>,
    Json(body): Json<Fail>,
) -> ApiResult<Json<patina_core::JobStatus>> {
    let name = worker_name(&login, body.name.as_deref());
    let end = st
        .jobs
        .run(move |jobs| jobs.complete(&id, &name, Err(body.error)));
    Ok(Json(end.await.map_err(conflict)?.status()))
}

#[utoipa::path(
    get,
    path = "/api/v1/workers",
    tag = "jobs",
    summary = "Administrators: the workers heard from in the last day",
    responses((status = 200, body = serde_json::Value), (status = 403, description = "Not an administrator", body = crate::error::ErrorBody))
)]
pub(crate) async fn list_workers(State(st): St, c: Caller) -> ApiResult<Json<Value>> {
    if !c.user.admin {
        return Err(ApiError::forbidden("only administrators list workers"));
    }
    let list = st.jobs.run(|jobs| {
        let list = jobs.workers().into_iter().map(|w| {
            json!({
                "name": w.name,
                "locations": w.locations,
                "kinds": w.kinds,
                "detectors": w.detectors,
                "device": w.device,
                "target": w.target,
                "last_seen": w.last_seen,
                "seconds_ago": w.seconds_ago().round(),
                "live": w.seconds_ago() < crate::jobs::RECENT.as_secs_f64(),
                "running": jobs.running_on(&w.name),
            })
        });
        list.collect::<Vec<Value>>()
    });
    Ok(Json(json!({ "workers": list.await })))
}

pub(crate) fn routes() -> Router<Arc<Server>> {
    Router::new()
        .route("/api/v1/workers", axum::routing::get(list_workers))
        .route("/api/v1/worker/claim", post(claim))
        .route("/api/v1/worker/jobs/{id}", axum::routing::get(claimed))
        .route("/api/v1/worker/jobs/{id}/report", post(report))
        .route("/api/v1/worker/jobs/{id}/detections", post(detections))
        .route("/api/v1/worker/jobs/{id}/fail", post(fail))
}

// ---------------------------------------------------------------------
// The worker itself.

pub const USAGE: &str = "Usage: patina-server worker --server URL --storage FILE [options]

Runs Patina jobs near the data. The worker claims the server's queued jobs
on slides in the storage locations FILE sets up (its [[storage]] tables,
with the same names the server uses, pointing at the storage as this
computer sees it), runs them here, and sends the results back. The slides
never leave this computer's storage.

The server only hands it jobs on locations set to jobs = \"worker\" there.
It signs in with the API token in PATINA_TOKEN, of an administrator or an
account listed in the server's [jobs] workers.

Options:
  --server URL     the Patina server, such as https://patina.example.org
  --storage FILE   storage locations (server.toml or storage.toml form)
  --name NAME      what the server calls this worker (default: the host name)
  --models DIR     detection models (default: PATINA_MODELS, else ./models)
  --device NAME    where StarDist and Cellpose-SAM run: cpu (default), cuda,
                   cuda:N or metal; a GPU needs a build with --features cuda
                   (or metal). Also PATINA_DEVICE.
  --once           run at most one job, then stop
  --poll SECS      seconds between asks when there is nothing to do (default 10)
  --ca-cert FILE   PEM certificate of the server's own CA, if it has one

  --target NAME    the compute target this worker serves, when the server
                   lists targets in [[jobs.compute]]

On a cluster login node, add --slurm: each job then runs as a Slurm batch
job (on a compute node, which reads the slide from the cluster's storage)
rather than on this computer. With --processes, each job runs in a process
of its own here instead (in a container too, with --wrap-with).

  --slurm              submit each job with sbatch
  --processes          run each job as a child process
  --sbatch-args ARGS   more sbatch options, such as \"--partition gpu --gres gpu:1\"
  --wrap-with CMD      run the job inside CMD, such as
                       \"apptainer exec --nv /opt/patina/patina.sif\"
  --spool DIR          a folder the jobs also see, for each job's details and
                       log (default ./patina-spool)
  --max-jobs N         jobs given to Slurm (or run) at once (default 4)
  --stay MINUTES       let one Slurm job (or process) do job after job, with its
                       models loaded, until this long after its start or
                       nothing is left to do; keep it below Slurm's --time
  --exe PATH           the patina-server the jobs run (default: this one)

A launcher runs each job with one of:

  patina-server worker exec FILE       the details a launcher wrote to FILE
  patina-server worker exec --job ID   the job a launcher claimed, read from
                                       the server; the rest comes from the
                                       environment (see docs/compute.md)
  patina-server worker exec            the same, for the job in PATINA_JOB

The Patina app on someone's own computer uses these over SSH, with no
server (see docs/clusters.md):

  patina-server worker exec --folder DIR     do the work DIR/job.json asks
                                             for, and leave the results in DIR
  patina-server worker about [--models DIR]  what this program can run, as JSON";

/// How a worker runs.
pub struct WorkerOptions {
    pub server: String,
    pub token: String,
    pub name: String,
    /// Run at most one job.
    pub once: bool,
    pub poll: Duration,
    pub ca_cert: Option<PathBuf>,
    /// The locations to claim jobs for; every one set up here if empty.
    pub locations: Vec<String>,
    /// Folders with models, for the PHI check's OCR.
    pub models: Vec<PathBuf>,
    /// Where networks run (`cpu`, `cuda:0`), told to the server.
    pub device: String,
    /// The compute target it serves (`[[jobs.compute]]` on the server).
    pub target: Option<String>,
    /// Hand each job to a launcher instead of running it here.
    pub launch: Option<Launch>,
}

/// Where a worker hands its jobs.
pub enum Launch {
    Slurm(crate::slurm::SlurmOptions),
    Processes(crate::launcher::LaunchOptions),
}

impl WorkerOptions {
    /// What the worker says when it asks for a job.
    pub(crate) fn claim_body(&self, locations: &[String], detectors: &[String]) -> Value {
        let target = self.target.as_deref();
        ask(&self.name, &self.device, target, locations, detectors)
    }
}

/// The request for a job, from a worker of this name.
pub(crate) fn ask(
    name: &str,
    device: &str,
    target: Option<&str>,
    locations: &[String],
    detectors: &[String],
) -> Value {
    json!({
        "name": name, "locations": locations, "kinds": crate::steps::KINDS,
        "detectors": detectors, "device": device, "target": target,
    })
}

/// The storage locations set up in this process.
pub(crate) fn locations_here() -> Vec<String> {
    let all = patina_slide::locations::all();
    all.iter().map(|l| l.name.clone()).collect()
}

/// The detectors and encoders that can run here.
pub(crate) fn detectors_here(detectors: &[Arc<dyn Detector>], models: &[PathBuf]) -> Vec<String> {
    let ready = detectors.iter().filter(|d| d.available().is_ok());
    let ids = ready.map(|d| d.id().to_owned());
    ids.chain(crate::steps::encoders(models)).collect()
}

/// `patina-server worker ...`.
pub fn main(args: &[String]) -> Result<(), String> {
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!("{USAGE}");
        return Ok(());
    }
    let mut server = None;
    let mut storage = None;
    let mut name = None;
    let mut models = None;
    let mut once = false;
    let mut poll = 10u64;
    let mut ca_cert = None;
    let mut slurm = false;
    let mut processes = false;
    let mut target = None;
    let mut sbatch_args = String::new();
    let mut wrap_with = String::new();
    let mut spool = PathBuf::from("patina-spool");
    let mut max_jobs = 4usize;
    let mut exe = None;
    let mut stay = None;
    let mut device = None;
    if args.first().map(String::as_str) == Some("about") {
        let models = match (args.get(1).map(String::as_str), args.get(2)) {
            (Some("--models"), Some(dir)) => Some(dir.as_str()),
            (None, _) => None,
            _ => return Err(format!("about takes --models DIR\n\n{USAGE}")),
        };
        println!("{}", crate::cluster::folder::about(models));
        return Ok(());
    }
    if args.first().map(String::as_str) == Some("exec") {
        return match (args.get(1).map(String::as_str), args.get(2)) {
            (Some("--job"), Some(id)) => crate::launcher::exec_job(id),
            (Some("--folder"), Some(dir)) => {
                crate::cluster::folder::exec(std::path::Path::new(dir))
            }
            (None, None) => match std::env::var("PATINA_JOB") {
                Ok(id) if !id.is_empty() => crate::launcher::exec_job(&id),
                _ => Err(format!(
                    "exec needs a file, --job ID, or PATINA_JOB\n\n{USAGE}"
                )),
            },
            (Some(file), None) if !file.starts_with('-') => {
                crate::launcher::exec_file(std::path::Path::new(file))
            }
            _ => Err(format!("exec needs a file, or --job ID\n\n{USAGE}")),
        };
    }
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut value = || {
            it.next()
                .cloned()
                .ok_or_else(|| format!("{a} needs a value\n\n{USAGE}"))
        };
        match a.as_str() {
            "--server" => server = Some(value()?),
            "--storage" => storage = Some(PathBuf::from(value()?)),
            "--name" => name = Some(value()?),
            "--models" => models = Some(PathBuf::from(value()?)),
            "--once" => once = true,
            "--poll" => {
                poll = value()?
                    .parse()
                    .map_err(|_| "--poll takes whole seconds".to_owned())?;
            }
            "--ca-cert" => ca_cert = Some(PathBuf::from(value()?)),
            "--slurm" => slurm = true,
            "--processes" => processes = true,
            "--target" => target = Some(value()?),
            "--sbatch-args" => sbatch_args = value()?,
            "--wrap-with" => wrap_with = value()?,
            "--spool" => spool = PathBuf::from(value()?),
            "--max-jobs" => {
                max_jobs = value()?
                    .parse()
                    .map_err(|_| "--max-jobs takes a whole number".to_owned())?;
            }
            "--stay" => {
                let minutes: u64 = value()?
                    .parse()
                    .map_err(|_| "--stay takes whole minutes".to_owned())?;
                stay = Some(Duration::from_secs(minutes * 60));
            }
            "--exe" => exe = Some(PathBuf::from(value()?)),
            "--device" => device = Some(value()?),
            other => return Err(format!("unknown option {other}\n\n{USAGE}")),
        }
    }
    let server = server.ok_or_else(|| format!("--server is needed\n\n{USAGE}"))?;
    if slurm && processes {
        return Err("--slurm and --processes do not go together".into());
    }
    let storage = storage.ok_or_else(|| format!("--storage is needed\n\n{USAGE}"))?;
    // The device is opened here, before any job, so a worker asked for a
    // GPU it cannot use stops at once rather than fail every job. With Slurm
    // it is the batch jobs' device: a login node has no GPU to open.
    let device = match device {
        Some(d) if slurm => {
            patina_analysis::device::parse(&d)?;
            d
        }
        Some(d) => {
            patina_analysis::device::choose(&d)?;
            patina_analysis::device::describe()
        }
        None => patina_analysis::device::describe(),
    };
    let token = std::env::var("PATINA_TOKEN")
        .map_err(|_| "set PATINA_TOKEN to the worker account's API token".to_owned())?;
    let locations = patina_slide::locations::load_file(&storage).map_err(|e| e.to_string())?;
    if locations.is_empty() {
        return Err(format!("{}: no [[storage]] locations", storage.display()));
    }
    patina_slide::locations::set(locations);
    let mut dirs = Vec::new();
    if let Some(v) = std::env::var_os("PATINA_MODELS") {
        dirs.extend(std::env::split_paths(&v).filter(|p| !p.as_os_str().is_empty()));
    }
    let models = models.unwrap_or_else(|| PathBuf::from("models"));
    dirs.push(models.clone());
    let detectors = patina_analysis::detectors_in(&dirs);
    let name = name
        .or_else(|| std::env::var("HOSTNAME").ok())
        .or_else(|| {
            std::fs::read_to_string("/etc/hostname")
                .ok()
                .map(|s| s.trim().to_owned())
        })
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| "worker".into());
    let opts = WorkerOptions {
        server,
        token,
        name,
        once,
        poll: Duration::from_secs(poll.max(1)),
        ca_cert,
        locations: Vec::new(),
        models: dirs,
        device: device.clone(),
        target,
        launch: if slurm || processes {
            let exe = match exe {
                Some(e) => e,
                None => std::env::current_exe().map_err(|e| format!("this program's path: {e}"))?,
            };
            let launch = crate::launcher::LaunchOptions {
                wrap_with: wrap_with.split_whitespace().map(str::to_owned).collect(),
                spool: std::path::absolute(&spool)
                    .map_err(|e| format!("{}: {e}", spool.display()))?,
                max_jobs: max_jobs.max(1),
                exe,
                storage: std::path::absolute(&storage)
                    .map_err(|e| format!("{}: {e}", storage.display()))?,
                models: std::path::absolute(&models).ok(),
                stay,
            };
            Some(if slurm {
                Launch::Slurm(crate::slurm::SlurmOptions {
                    sbatch_args: sbatch_args.split_whitespace().map(str::to_owned).collect(),
                    launch,
                })
            } else {
                Launch::Processes(launch)
            })
        } else {
            None
        },
    };
    run(&opts, &detectors, &AtomicBool::new(false))
}

/// Claim and run jobs until `stop` is set (or after one, with `once`).
pub fn run(
    opts: &WorkerOptions,
    detectors: &[Arc<dyn Detector>],
    stop: &AtomicBool,
) -> Result<(), String> {
    let client = Client::new(&opts.server, &opts.token, opts.ca_cert.as_deref())?;
    let locations: Vec<String> = if opts.locations.is_empty() {
        locations_here()
    } else {
        opts.locations.clone()
    };
    let ids = detectors_here(detectors, &opts.models);
    log::info!(
        "worker {} for {} with locations {locations:?} and detectors {ids:?}",
        opts.name,
        opts.server
    );
    match &opts.launch {
        Some(Launch::Slurm(s)) => {
            let mut l = crate::slurm::Slurm { opts: s.clone() };
            return crate::launcher::drive(opts, &mut l, &locations, &ids, stop);
        }
        Some(Launch::Processes(p)) => {
            let mut l = crate::launcher::Processes::new(p.clone());
            return crate::launcher::drive(opts, &mut l, &locations, &ids, stop);
        }
        None => {}
    }
    while !stop.load(Ordering::Relaxed) {
        let claimed =
            client.post_json("/api/v1/worker/claim", &opts.claim_body(&locations, &ids))?;
        let job = &claimed["job"];
        if job.is_null() {
            if opts.once {
                return Ok(());
            }
            std::thread::sleep(opts.poll);
            continue;
        }
        let id = job["id"].as_str().unwrap_or_default().to_owned();
        log::info!("job {id}: {}", job["label"].as_str().unwrap_or("?"));
        match run_job(&client, &opts.name, job, detectors, &opts.models) {
            Ok(what) => log::info!("job {id}: {what}"),
            Err(e) => {
                log::warn!("job {id}: {e}");
                if let Err(e) = client.post_json(
                    &format!("/api/v1/worker/jobs/{id}/fail"),
                    &json!({ "name": opts.name, "error": e }),
                ) {
                    log::warn!("job {id}: could not say it failed: {e}");
                }
            }
        }
        if opts.once {
            return Ok(());
        }
    }
    Ok(())
}

/// Run one claimed job; returns what was sent.
pub(crate) fn run_job(
    client: &Client,
    name: &str,
    job: &Value,
    detectors: &[Arc<dyn Detector>],
    models: &[PathBuf],
) -> Result<String, String> {
    if crate::steps::is_batch(job) {
        let tools = crate::steps::Tools {
            detectors,
            models,
            results: None,
        };
        return crate::steps::run(client, name, job, &tools);
    }
    run_detect(client, name, job, detectors).map(|n| format!("sent {n} objects"))
}

/// Do `work` while reporting its progress every few seconds, well inside the
/// lease, and cancel it when someone cancels the job. `say` gives the units
/// done and in all, and the message. `part` is this machine's, where several
/// share the job.
pub(crate) fn reporting<R>(
    client: &Client,
    name: &str,
    id: &str,
    part: Option<usize>,
    progress: &Arc<Progress>,
    say: impl Fn(&Progress) -> ((usize, usize), String) + Send + 'static,
    work: impl FnOnce() -> R,
) -> R {
    let finished = Arc::new(AtomicBool::new(false));
    let reporter = {
        let (client, progress, finished, name, id) = (
            client.clone(),
            progress.clone(),
            finished.clone(),
            name.to_owned(),
            id.to_owned(),
        );
        std::thread::spawn(move || {
            let every = (crate::jobs::LEASE / 6).max(Duration::from_secs(1));
            let tick = Duration::from_millis(50);
            let mut waited = every;
            while !finished.load(Ordering::Relaxed) {
                if waited >= every {
                    waited = Duration::ZERO;
                    let ((done, total), message) = say(&progress);
                    match client.post_json(
                        &format!("/api/v1/worker/jobs/{id}/report"),
                        &json!({ "name": name, "done": done, "total": total, "message": message, "part": part }),
                    ) {
                        Ok(r) if r["cancel"] == true => progress.cancel(),
                        Ok(_) => {}
                        // Not this worker's any more, so nobody wants what
                        // it finds.
                        Err(e) if e.contains(": 409 ") => {
                            log::warn!("job {id}: {e}");
                            progress.cancel();
                        }
                        Err(e) => log::warn!("job {id}: report: {e}"),
                    }
                }
                std::thread::sleep(tick);
                waited += tick;
            }
        })
    };
    let out = work();
    finished.store(true, Ordering::Relaxed);
    let _ = reporter.join();
    out
}

/// Run one claimed detection job; returns how many objects were sent.
pub(crate) fn run_detect(
    client: &Client,
    name: &str,
    job: &Value,
    detectors: &[Arc<dyn Detector>],
) -> Result<usize, String> {
    let id = job["id"].as_str().unwrap_or_default().to_owned();
    let task = &job["task"];
    let uri = task["uri"].as_str().ok_or("the job names no slide")?;
    let want = job["detector"]
        .as_str()
        .ok_or("the job names no detector")?;
    let det = detectors
        .iter()
        .find(|d| d.id() == want)
        .ok_or_else(|| format!("this worker has no detector {want}"))?;
    let region: Region = serde_json::from_value(job["region"].clone())
        .map_err(|e| format!("the job's region: {e}"))?;
    let params = task.get("params").cloned().unwrap_or_else(|| json!({}));
    // Made-up slides (`patina:`) are the same on every machine; any other
    // slide is read from its address.
    let source = if uri.starts_with("patina:") {
        crate::server::open_uri(uri)
    } else {
        let reading = crate::nearer::For {
            client,
            name,
            job: &id,
            slide: "",
            all_of_it: false,
        };
        let at = reading.place(uri, &|_| true);
        if at == uri {
            patina_slide::open_url(uri)
        } else {
            crate::server::open_uri(&at)
        }
    }
    .map_err(|e| format!("{uri}: {e}"))?;
    // The project's own corrections (pixel size, channel names) apply here
    // as they do on the server.
    let source: Arc<dyn TileSource> =
        match serde_json::from_value::<patina_core::project::Slide>(task["record"].clone()) {
            Ok(rec) => {
                let info = rec.apply_to(source.info());
                Arc::new(WithInfo::new(source, info))
            }
            Err(_) => source,
        };

    let share = crate::parts::mine(task)?;
    let progress = Arc::new(Progress::new());
    let part = share.map(|s| s.part);
    let say = |p: &Progress| (p.counts(), p.message());
    if let Some(share) = share {
        let job = crate::parts::Shared {
            client,
            name,
            id: &id,
            share,
        };
        return reporting(client, name, &id, part, &progress, say, || {
            job.run(det.as_ref(), source.as_ref(), &region, &params, &progress)
        });
    }
    let out = reporting(client, name, &id, part, &progress, say, || {
        det.detect(source.as_ref(), &region, &params, &progress)
    });
    let out = out?;
    if progress.cancelled() {
        return Err(CANCELLED.into());
    }
    let n = out.rows.len();
    let mut dets = Detections::new();
    dets.append(&out.columns, out.rows);
    dets.runs.push(run_by(name, out.run));
    client.post_bytes(
        &format!(
            "/api/v1/worker/jobs/{id}/detections?name={}",
            urlencode(name)
        ),
        dets.encode(),
    )?;
    Ok(n)
}

/// A run's record, with where it ran.
pub(crate) fn run_by(name: &str, mut run: Value) -> Value {
    if let Some(o) = run.as_object_mut() {
        o.insert("worker".into(), json!(name));
        o.insert("device".into(), json!(patina_analysis::device::describe()));
    }
    run
}

pub(crate) fn urlencode(s: &str) -> String {
    s.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

/// The worker's side of the API.
#[derive(Clone)]
pub(crate) struct Client {
    agent: ureq::Agent,
    base: String,
    auth: String,
    /// What a server behind a site wants of whoever goes around the site
    /// (`PATINA_PROXY_SECRET`).
    proxy: Option<String>,
}

impl Client {
    pub(crate) fn new(
        server: &str,
        token: &str,
        ca_cert: Option<&std::path::Path>,
    ) -> Result<Self, String> {
        use ureq::tls::{Certificate, RootCerts, TlsConfig};
        let pem = match ca_cert {
            Some(p) => Some(std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()))?),
            None => None,
        };
        let roots = match &pem {
            Some(pem) => RootCerts::new_with_certs(&[Certificate::from_pem(pem)
                .map_err(|e| format!("CA certificate: {e}"))?
                .to_owned()]),
            None => RootCerts::PlatformVerifier,
        };
        // ring, as the server's own sign-in client uses.
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let tls = TlsConfig::builder()
            .root_certs(roots)
            .unversioned_rustls_crypto_provider(provider)
            .build();
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(300)))
            .http_status_as_error(false)
            .tls_config(tls)
            .build()
            .into();
        Ok(Self {
            agent,
            base: server.trim_end_matches('/').to_owned(),
            auth: format!("Bearer {}", token.trim()),
            proxy: std::env::var("PATINA_PROXY_SECRET")
                .ok()
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty()),
        })
    }

    fn answer(
        &self,
        path: &str,
        r: Result<ureq::http::Response<ureq::Body>, ureq::Error>,
    ) -> Result<Value, String> {
        let mut r = r.map_err(|e| format!("{}{path}: {e}", self.base))?;
        let status = r.status();
        let text = r.body_mut().read_to_string().unwrap_or_default();
        let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        if !status.is_success() {
            let why = v["message"].as_str().map_or(text.clone(), str::to_owned);
            return Err(format!("{path}: {status}: {why}"));
        }
        Ok(v)
    }

    fn signed<B>(&self, r: ureq::RequestBuilder<B>) -> ureq::RequestBuilder<B> {
        let r = r.header("authorization", &self.auth);
        match &self.proxy {
            Some(s) => r.header(crate::limits::PROXY_SECRET, s),
            None => r,
        }
    }

    pub(crate) fn post_json(&self, path: &str, body: &Value) -> Result<Value, String> {
        let r = self
            .signed(self.agent.post(format!("{}{path}", self.base)))
            .header("content-type", "application/json")
            .send(body.to_string());
        self.answer(path, r)
    }

    pub(crate) fn get_json(&self, path: &str) -> Result<Value, String> {
        let r = self
            .signed(self.agent.get(format!("{}{path}", self.base)))
            .call();
        self.answer(path, r)
    }

    pub(crate) fn get_bytes(&self, path: &str) -> Result<Vec<u8>, String> {
        let r = self
            .signed(self.agent.get(format!("{}{path}", self.base)))
            .call();
        match r {
            Ok(mut r) if r.status().is_success() => r
                .body_mut()
                .with_config()
                .limit(u64::MAX)
                .read_to_vec()
                .map_err(|e| format!("{path}: {e}")),
            r => self.answer(path, r).map(|_| Vec::new()),
        }
    }

    pub(crate) fn post_bytes(&self, path: &str, body: Vec<u8>) -> Result<Value, String> {
        let r = self
            .signed(self.agent.post(format!("{}{path}", self.base)))
            .header("content-type", "application/octet-stream")
            .send(&body[..]);
        self.answer(path, r)
    }
}
