//! Background jobs: work that takes longer than a request, such as cell
//! detection over a whole slide, with progress and cancel.
//!
//! Most jobs run on the server's own worker threads
//! (`Config::analysis_workers`, default one, since each job already uses
//! every core). A job on a slide in a storage location set to
//! `jobs = "worker"` is run instead by a `patina-server worker` that can
//! reach the same storage: it claims the job over the API, reports
//! progress, and sends the results back (see [`crate::worker`]). Clients
//! poll `GET /api/v1/jobs/{id}` either way; nothing depends on the client
//! staying connected.
//!
//! Jobs are kept in `jobs.db` in the data folder, so they outlive a
//! restart: finished jobs stay listed, jobs for workers stay queued (or
//! running, if the worker reports again in time), and jobs the server was
//! running itself are started again where they can be (cell detection and
//! PHI checks) or marked failed with a note that the server stopped.

use crate::compute::ComputeTarget;
use std::collections::VecDeque;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::time::{Duration, Instant};

use patina_core::analysis::CANCELLED;
use patina_core::{JobStatus, Progress, Region};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;

/// Finished jobs kept for status queries; older ones are forgotten.
pub const KEEP_FINISHED: usize = 500;

/// How long a worker may go without reporting before its job is offered
/// to another worker.
pub const LEASE: Duration = Duration::from_secs(60);

/// A worker that asked for jobs this recently counts as there, for
/// placing jobs on `jobs = "auto"` locations.
pub const RECENT: Duration = Duration::from_secs(120);

/// A worker as the server last heard from it.
#[derive(Debug, Clone)]
pub struct SeenWorker {
    pub name: String,
    pub locations: Vec<String>,
    pub kinds: Vec<String>,
    pub detectors: Vec<String>,
    /// Where its networks run, as it says (`cpu`, `cuda:0`).
    pub device: Option<String>,
    /// The compute target it serves, if it named one.
    pub target: Option<String>,
    /// RFC 3339.
    pub last_seen: String,
    last: Instant,
}

impl SeenWorker {
    pub fn seconds_ago(&self) -> f64 {
        self.last.elapsed().as_secs_f64()
    }

    /// Whether it would take a `kind` job on `location` with `detector`.
    pub fn takes(&self, location: &str, kind: &str, detector: Option<&str>) -> bool {
        self.locations.iter().any(|l| l == location)
            && (self.kinds.is_empty() || self.kinds.iter().any(|k| k == kind))
            && (self.detectors.is_empty()
                || detector.is_none_or(|d| self.detectors.iter().any(|x| x == d)))
    }
}

/// Times a job is handed to a worker before it fails for good.
pub const MAX_ATTEMPTS: u32 = 3;

/// What a server restart says about a job it could not start again.
pub const INTERRUPTED: &str = "The server stopped before this job finished. Start it again.";

/// The work itself: runs on a worker thread, reports to the progress, and
/// returns what it produced (shown as the job's `result`).
pub type Work = Box<dyn FnOnce(&Progress) -> Result<Value, String> + Send>;

/// What a new job is, for its status.
#[derive(Debug, Clone, Default)]
pub struct JobSpec {
    pub kind: String,
    pub user: String,
    pub project: Option<String>,
    pub slide: Option<String>,
    pub label: String,
    pub detector: Option<String>,
    pub region: Option<Region>,
    /// The storage location the slide is in, if any.
    pub location: Option<String>,
    /// What is needed to run the job again: given to a worker, and used
    /// to start the job again after a restart. Kept with the job.
    pub task: Option<Value>,
}

struct State {
    state: &'static str,
    started: Option<Instant>,
    /// Seconds run before `started` (a job restored after a restart).
    seconds_before: f64,
    seconds: f64,
    finished: Option<String>,
    result: Value,
    error: Option<String>,
    /// The worker that claimed it, for worker jobs.
    worker: Option<String>,
    /// When the worker's claim runs out unless it reports.
    lease: Option<Instant>,
    attempts: u32,
}

/// One job: what it is, its progress and its outcome.
pub struct Job {
    pub id: String,
    seq: u64,
    pub spec: JobSpec,
    pub created: String,
    /// When it was listed (or, after a restart, restored).
    queued_at: Instant,
    pub progress: Arc<Progress>,
    /// Run by a worker near the data rather than by the server.
    pub remote: bool,
    state: Mutex<State>,
}

fn state_name(s: &str) -> &'static str {
    match s {
        "running" | "cancelling" => "running",
        "done" => "done",
        "failed" => "failed",
        "cancelled" => "cancelled",
        _ => "queued",
    }
}

impl Job {
    pub fn status(&self) -> JobStatus {
        let st = self.state.lock().expect("job state");
        let (done, total) = self.progress.counts();
        let state = if st.state == "running" && self.progress.cancelled() {
            "cancelling"
        } else {
            st.state
        };
        let finished = matches!(state, "done" | "failed" | "cancelled");
        JobStatus {
            id: self.id.clone(),
            kind: self.spec.kind.clone(),
            state: state.to_owned(),
            user: self.spec.user.clone(),
            project: self.spec.project.clone(),
            slide: self.spec.slide.clone(),
            label: self.spec.label.clone(),
            detector: self.spec.detector.clone(),
            region: self.spec.region.clone(),
            done,
            total,
            fraction: if state == "done" {
                1.0
            } else {
                self.progress.fraction()
            },
            message: self.progress.message(),
            created: self.created.clone(),
            finished: st.finished.clone(),
            seconds: match (finished, st.started) {
                (false, Some(t)) => st.seconds_before + t.elapsed().as_secs_f64(),
                _ => st.seconds,
            },
            result: st.result.clone(),
            error: st.error.clone(),
            location: self.spec.location.clone(),
            worker: st.worker.clone(),
            placement: self
                .spec
                .task
                .as_ref()
                .and_then(|t| t["placement"].as_str())
                .map(str::to_owned),
        }
    }

    pub fn is_finished(&self) -> bool {
        matches!(
            self.state.lock().expect("job state").state,
            "done" | "failed" | "cancelled"
        )
    }

    fn state(&self) -> &'static str {
        self.state.lock().expect("job state").state
    }

    /// Ask the job to stop. A queued job never starts; a running one
    /// stops at its next check. Prefer [`Jobs::cancel`], which also
    /// settles a queued worker job at once.
    pub fn cancel(&self) {
        self.progress.cancel();
    }
}

/// The job list and the queue its workers take from.
pub struct Jobs {
    workers: usize,
    started: Mutex<usize>,
    all: Mutex<Vec<Arc<Job>>>,
    queue: Mutex<VecDeque<(Arc<Job>, Work)>>,
    wake: Condvar,
    next: AtomicU64,
    store: Option<Store>,
    lease: Duration,
    seen: Mutex<std::collections::HashMap<String, SeenWorker>>,
    /// Where worker jobs may run (`[[jobs.compute]]`); empty for anywhere.
    targets: std::sync::RwLock<Vec<ComputeTarget>>,
    /// Jobs the server was running when it last stopped, waiting for
    /// [`Jobs::resume`].
    interrupted: Mutex<Vec<Arc<Job>>>,
    /// Called with each job as it finishes (the server records it in the
    /// audit log).
    #[allow(clippy::type_complexity)]
    on_finish: Mutex<Option<Arc<dyn Fn(&Job) + Send + Sync>>>,
}

impl Jobs {
    /// Jobs kept in memory only (tests, and servers with no data folder).
    pub fn new(workers: usize) -> Self {
        Self::with_store(workers, None)
    }

    fn with_store(workers: usize, store: Option<Store>) -> Self {
        Self {
            workers: workers.max(1),
            started: Mutex::new(0),
            all: Mutex::new(Vec::new()),
            queue: Mutex::new(VecDeque::new()),
            wake: Condvar::new(),
            next: AtomicU64::new(1),
            store,
            lease: LEASE,
            seen: Mutex::new(std::collections::HashMap::new()),
            targets: Default::default(),
            interrupted: Mutex::new(Vec::new()),
            on_finish: Mutex::new(None),
        }
    }

    /// How long a worker's claim lasts without a report ([`LEASE`]).
    pub fn with_lease(mut self, lease: Duration) -> Self {
        self.lease = lease;
        self
    }

    /// Jobs kept in the SQLite file at `path`, with those from before
    /// listed again. Worker jobs carry on; jobs the server was running
    /// itself wait for [`Jobs::resume`].
    pub fn open(workers: usize, path: &Path) -> Result<Self, String> {
        let store = Store::open(path)?;
        let rows = store.load()?;
        let jobs = Self::with_store(workers, Some(store));
        let mut max = 0;
        let mut all = Vec::new();
        let mut interrupted = Vec::new();
        let now = Instant::now();
        for r in rows {
            max = max.max(r.seq);
            let state = state_name(&r.state);
            let progress = Arc::new(Progress::new());
            progress.set_total(r.total);
            progress.set_done(r.done);
            progress.set_message(r.message.clone());
            // Cancelled, but not stopped yet when the server went down.
            if r.state == "cancelling" {
                progress.cancel();
            }
            let live = matches!(state, "queued" | "running");
            let job = Arc::new(Job {
                id: r.id,
                seq: r.seq,
                spec: r.spec,
                created: r.created,
                queued_at: now,
                progress,
                remote: r.remote,
                state: Mutex::new(State {
                    state,
                    // A running worker job keeps its claim for one lease,
                    // so the worker can report again.
                    started: (live && state == "running").then_some(now),
                    seconds_before: if live { r.seconds } else { 0.0 },
                    seconds: r.seconds,
                    finished: r.finished,
                    result: r.result,
                    error: r.error,
                    worker: r.worker,
                    lease: (r.remote && state == "running").then(|| now + LEASE),
                    attempts: r.attempts,
                }),
            });
            if live && !job.remote {
                interrupted.push(job.clone());
            }
            all.push(job);
        }
        jobs.next.store(max + 1, Ordering::Relaxed);
        *jobs.all.lock().expect("jobs") = all;
        *jobs.interrupted.lock().expect("jobs") = interrupted;
        Ok(jobs)
    }

    /// Start again, through `rebuild`, the jobs the server was running
    /// when it stopped; those it cannot rebuild fail with [`INTERRUPTED`].
    /// Does nothing the second time.
    pub fn resume(self: &Arc<Self>, rebuild: impl Fn(&Job) -> Option<Work>) {
        let list = std::mem::take(&mut *self.interrupted.lock().expect("jobs"));
        for job in list {
            if job.progress.cancelled() {
                finish(&job, Instant::now(), Err(CANCELLED.into()));
                self.save(&job);
                continue;
            }
            match rebuild(&job) {
                Some(work) => {
                    {
                        let mut st = job.state.lock().expect("job state");
                        st.state = "queued";
                        st.started = None;
                    }
                    job.progress.set_done(0);
                    job.progress
                        .set_message("Started again after the server restarted");
                    self.save(&job);
                    self.queue
                        .lock()
                        .expect("job queue")
                        .push_back((job.clone(), work));
                    self.ensure_workers();
                    self.wake.notify_one();
                }
                None => {
                    finish(&job, Instant::now(), Err(INTERRUPTED.into()));
                    self.save(&job);
                }
            }
        }
    }

    fn new_job(&self, spec: JobSpec, remote: bool) -> Arc<Job> {
        let n = self.next.fetch_add(1, Ordering::Relaxed);
        let job = Arc::new(Job {
            id: format!("j{n}-{}", short_random()),
            seq: n,
            spec,
            created: patina_core::time::now_rfc3339().unwrap_or_default(),
            queued_at: Instant::now(),
            progress: Arc::new(Progress::new()),
            remote,
            state: Mutex::new(State {
                state: "queued",
                started: None,
                seconds_before: 0.0,
                seconds: 0.0,
                finished: None,
                result: Value::Null,
                error: None,
                worker: None,
                lease: None,
                attempts: 0,
            }),
        });
        {
            let mut all = self.all.lock().expect("jobs");
            all.push(job.clone());
            // Forget the oldest finished jobs beyond the limit.
            let finished = all.iter().filter(|j| j.is_finished()).count();
            if finished > KEEP_FINISHED {
                let mut drop = finished - KEEP_FINISHED;
                let mut gone = Vec::new();
                all.retain(|j| {
                    if drop > 0 && j.is_finished() {
                        drop -= 1;
                        gone.push(j.id.clone());
                        false
                    } else {
                        true
                    }
                });
                if let Some(s) = &self.store {
                    s.forget(&gone);
                }
            }
        }
        if let Some(s) = &self.store {
            s.insert(&job);
        }
        job
    }

    /// Queue `work` on the server's own threads. Returns the job, already
    /// listed.
    pub fn submit(self: &Arc<Self>, spec: JobSpec, work: Work) -> Arc<Job> {
        let job = self.new_job(spec, false);
        self.queue
            .lock()
            .expect("job queue")
            .push_back((job.clone(), work));
        self.ensure_workers();
        self.wake.notify_one();
        job
    }

    /// List a job for a worker near the data to claim (`spec.location`
    /// says which storage it needs, `spec.task` what to do).
    pub fn submit_remote(&self, spec: JobSpec) -> Arc<Job> {
        let at = spec.location.clone().unwrap_or_default();
        let live = self
            .live_worker(&at, &spec.kind, spec.detector.as_deref())
            .is_some();
        let job = self.new_job(spec, true);
        job.progress.set_message(if live {
            format!("Waiting for a worker that can reach {at}")
        } else {
            format!(
                "Waiting for a worker that can reach {at} (none has asked for jobs in the last {} minutes)",
                RECENT.as_secs() / 60
            )
        });
        self.save(&job);
        job
    }

    pub fn set_on_finish(&self, f: Arc<dyn Fn(&Job) + Send + Sync>) {
        *self.on_finish.lock().expect("on_finish") = Some(f);
    }

    fn finished(&self, job: &Job) {
        self.save(job);
        let f = self.on_finish.lock().expect("on_finish").clone();
        if let Some(f) = f {
            f(job);
        }
    }

    fn save(&self, job: &Job) {
        if let Some(s) = &self.store {
            s.save(job);
        }
    }

    pub fn get(&self, id: &str) -> Option<Arc<Job>> {
        self.sweep();
        self.all
            .lock()
            .expect("jobs")
            .iter()
            .find(|j| j.id == id)
            .cloned()
    }

    /// Every job, newest first.
    pub fn list(&self) -> Vec<Arc<Job>> {
        self.sweep();
        let mut v = self.all.lock().expect("jobs").clone();
        v.reverse();
        v
    }

    /// Jobs queued ahead of `id` (on the server's threads, or for workers
    /// that reach the same location).
    pub fn position(&self, id: &str) -> Option<usize> {
        if let Some(n) = self
            .queue
            .lock()
            .expect("job queue")
            .iter()
            .position(|(j, _)| j.id == id)
        {
            return Some(n);
        }
        let all = self.all.lock().expect("jobs");
        let job = all.iter().find(|j| j.id == id)?;
        if !job.remote || job.state() != "queued" {
            return None;
        }
        Some(
            all.iter()
                .filter(|j| {
                    j.remote
                        && j.seq < job.seq
                        && j.spec.location == job.spec.location
                        && j.state() == "queued"
                })
                .count(),
        )
    }

    /// Cancel a job. A queued job is cancelled at once; anything running
    /// stops at its next check (a worker hears at its next report).
    pub fn cancel(&self, job: &Job) {
        job.cancel();
        if job.state() == "queued" {
            finish(job, Instant::now(), Err(CANCELLED.into()));
            self.finished(job);
        } else if job.state() == "running" {
            // Kept, so a restart before the job stops does not forget it.
            self.save(job);
        }
    }

    /// Give claims that ran out back to the queue, or fail the job after
    /// [`MAX_ATTEMPTS`] workers stopped answering.
    pub fn sweep(&self) {
        let now = Instant::now();
        let expired: Vec<Arc<Job>> = self
            .all
            .lock()
            .expect("jobs")
            .iter()
            .filter(|j| {
                j.remote && {
                    let st = j.state.lock().expect("job state");
                    st.state == "running" && st.lease.is_some_and(|l| l <= now)
                }
            })
            .cloned()
            .collect();
        for job in expired {
            let (attempts, worker) = {
                let st = job.state.lock().expect("job state");
                (st.attempts, st.worker.clone().unwrap_or_default())
            };
            if job.progress.cancelled() {
                finish(&job, now, Err(CANCELLED.into()));
                self.finished(&job);
            } else if attempts >= MAX_ATTEMPTS {
                finish(
                    &job,
                    now,
                    Err(format!(
                        "the worker stopped reporting ({attempts} tries, last {worker})"
                    )),
                );
                self.finished(&job);
            } else {
                {
                    let mut st = job.state.lock().expect("job state");
                    st.state = "queued";
                    st.worker = None;
                    st.lease = None;
                    if let Some(t) = st.started.take() {
                        st.seconds_before += t.elapsed().as_secs_f64();
                    }
                }
                job.progress.set_done(0);
                job.progress.set_message(format!(
                    "Waiting for a worker that can reach {} ({worker} stopped reporting)",
                    job.spec.location.as_deref().unwrap_or("the data")
                ));
                self.save(&job);
            }
        }
    }

    /// Hand the oldest queued worker job that `worker` can run to it:
    /// one on a slide in one of `locations`, of one of `kinds` (any kind
    /// if empty), and for detection, with one of its `detectors` (any if
    /// empty).
    #[allow(clippy::too_many_arguments)]
    pub fn claim(
        &self,
        worker: &str,
        locations: &[String],
        kinds: &[String],
        detectors: &[String],
        device: Option<&str>,
        target: Option<&str>,
    ) -> Option<Arc<Job>> {
        self.seen.lock().expect("workers").insert(
            worker.to_owned(),
            SeenWorker {
                name: worker.to_owned(),
                locations: locations.to_vec(),
                kinds: kinds.to_vec(),
                detectors: detectors.to_vec(),
                device: device.map(str::to_owned),
                target: target.map(str::to_owned),
                last_seen: patina_core::time::now_rfc3339().unwrap_or_default(),
                last: Instant::now(),
            },
        );
        self.sweep();
        let targets = self.targets();
        let mine = target.and_then(|t| targets.iter().find(|x| x.name == t));
        // With targets listed, a worker that names none (or an unknown one)
        // gets nothing.
        if !targets.is_empty() && mine.is_none() {
            return None;
        }
        let seen = self.workers();
        let all = self.all.lock().expect("jobs");
        let job = all.iter().find(|j| {
            let Some(loc) = j.spec.location.as_deref() else {
                return false;
            };
            if let Some(t) = mine
                && (!t.may_run(loc) || self.better_target(t, &targets, &seen, j))
            {
                return false;
            }
            j.remote
                && !j.progress.cancelled()
                && j.state() == "queued"
                && j.spec
                    .location
                    .as_ref()
                    .is_some_and(|l| locations.contains(l))
                && (kinds.is_empty() || kinds.contains(&j.spec.kind))
                && (detectors.is_empty()
                    || j.spec
                        .detector
                        .as_ref()
                        .is_none_or(|d| detectors.contains(d)))
        })?;
        {
            let mut st = job.state.lock().expect("job state");
            st.state = "running";
            st.started = Some(Instant::now());
            st.worker = Some(worker.to_owned());
            st.lease = Some(Instant::now() + self.lease);
            st.attempts += 1;
        }
        job.progress.set_message(format!("Running on {worker}"));
        let job = job.clone();
        drop(all);
        self.save(&job);
        Some(job)
    }

    /// The running worker job `id`, if `worker` holds it.
    fn held(&self, id: &str, worker: &str) -> Result<Arc<Job>, String> {
        let job = self
            .all
            .lock()
            .expect("jobs")
            .iter()
            .find(|j| j.id == id)
            .cloned()
            .ok_or_else(|| format!("no job {id}"))?;
        let st = job.state.lock().expect("job state");
        if !job.remote || st.state != "running" || st.worker.as_deref() != Some(worker) {
            return Err(format!(
                "job {id} is not running on {worker} (it is {})",
                st.state
            ));
        }
        drop(st);
        Ok(job)
    }

    /// A worker's report on a job it holds: extends its claim. Returns
    /// whether the job should stop.
    pub fn report(
        &self,
        id: &str,
        worker: &str,
        done: usize,
        total: usize,
        message: Option<String>,
    ) -> Result<bool, String> {
        let job = self.held(id, worker)?;
        if let Some(w) = self.seen.lock().expect("workers").get_mut(worker) {
            w.last = Instant::now();
            w.last_seen = patina_core::time::now_rfc3339().unwrap_or_default();
        }
        job.state.lock().expect("job state").lease = Some(Instant::now() + self.lease);
        job.progress.set_total(total);
        job.progress.set_done(done);
        if let Some(m) = message {
            job.progress.set_message(m);
        }
        self.save(&job);
        Ok(job.progress.cancelled())
    }

    /// Workers heard from since the server started, most recent first.
    pub fn workers(&self) -> Vec<SeenWorker> {
        let mut v: Vec<SeenWorker> = self
            .seen
            .lock()
            .expect("workers")
            .values()
            .cloned()
            .collect();
        v.sort_by_key(|w| std::cmp::Reverse(w.last));
        v
    }

    /// A worker that asked lately ([`RECENT`]) and would take this job
    /// (and, with compute targets listed, serves one that may run it).
    pub fn live_worker(
        &self,
        location: &str,
        kind: &str,
        detector: Option<&str>,
    ) -> Option<String> {
        let targets = self.targets();
        self.workers()
            .into_iter()
            .find(|w| {
                w.last.elapsed() < RECENT
                    && w.takes(location, kind, detector)
                    && (targets.is_empty()
                        || w.target.as_deref().is_some_and(|t| {
                            targets.iter().any(|x| x.name == t && x.may_run(location))
                        }))
            })
            .map(|w| w.name)
    }

    /// Set where worker jobs may run (`[[jobs.compute]]`).
    pub fn set_targets(&self, targets: Vec<ComputeTarget>) {
        *self.targets.write().expect("targets") = targets;
    }

    pub fn targets(&self) -> Vec<ComputeTarget> {
        self.targets.read().expect("targets").clone()
    }

    /// Whether a target ranked above `t` that may run `job` has a live
    /// worker for it, and the job has not yet waited that target's
    /// `overflow_after`.
    fn better_target(
        &self,
        t: &ComputeTarget,
        targets: &[ComputeTarget],
        seen: &[SeenWorker],
        job: &Job,
    ) -> bool {
        let Some(loc) = job.spec.location.as_deref() else {
            return false;
        };
        targets.iter().any(|b| {
            b.rank < t.rank
                && b.may_run(loc)
                && b.overflow_after
                    .is_none_or(|s| job.queued_at.elapsed() < Duration::from_secs(s))
                && seen.iter().any(|w| {
                    w.target.as_deref() == Some(b.name.as_str())
                        && w.last.elapsed() < RECENT
                        && w.takes(loc, &job.spec.kind, job.spec.detector.as_deref())
                })
        })
    }

    /// A job `worker` holds, for the batch job its launcher started.
    pub fn held_job(&self, id: &str, worker: &str) -> Result<Arc<Job>, String> {
        self.held(id, worker)
    }

    /// How many worker jobs `worker` is running.
    pub fn running_on(&self, worker: &str) -> usize {
        self.all
            .lock()
            .expect("jobs")
            .iter()
            .filter(|j| {
                j.remote && {
                    let st = j.state.lock().expect("job state");
                    st.state == "running" && st.worker.as_deref() == Some(worker)
                }
            })
            .count()
    }

    /// The job `worker` holds, checked before its results are stored.
    pub fn holding(&self, id: &str, worker: &str) -> Result<Arc<Job>, String> {
        self.held(id, worker)
    }

    /// A worker job's outcome.
    pub fn complete(
        &self,
        id: &str,
        worker: &str,
        result: Result<Value, String>,
    ) -> Result<Arc<Job>, String> {
        let job = self.held(id, worker)?;
        let t0 = job
            .state
            .lock()
            .expect("job state")
            .started
            .unwrap_or_else(Instant::now);
        finish(&job, t0, result);
        self.finished(&job);
        Ok(job)
    }

    fn ensure_workers(self: &Arc<Self>) {
        let mut started = self.started.lock().expect("workers");
        while *started < self.workers {
            *started += 1;
            let weak = Arc::downgrade(self);
            let n = *started;
            let spawned = std::thread::Builder::new()
                .name(format!("patina-job-{n}"))
                .spawn(move || worker(weak));
            if let Err(e) = spawned {
                log::error!("could not start an analysis worker: {e}");
                *started -= 1;
                break;
            }
        }
    }
}

/// Take jobs until the server is gone.
fn worker(jobs: Weak<Jobs>) {
    loop {
        let next = {
            let Some(j) = jobs.upgrade() else { return };
            let mut q = j.queue.lock().expect("job queue");
            if q.is_empty() {
                // Wake now and then to notice the server is gone.
                q = j
                    .wake
                    .wait_timeout(q, Duration::from_secs(2))
                    .expect("job queue")
                    .0;
            }
            q.pop_front()
        };
        let Some((job, work)) = next else { continue };
        if job.is_finished() {
            // Cancelled while it waited.
            continue;
        }
        run(&job, work, &jobs);
        if let Some(j) = jobs.upgrade() {
            j.finished(&job);
        }
    }
}

fn run(job: &Job, work: Work, jobs: &Weak<Jobs>) {
    let t0 = Instant::now();
    if job.progress.cancelled() {
        finish(job, t0, Err(CANCELLED.into()));
        return;
    }
    {
        let mut st = job.state.lock().expect("job state");
        st.state = "running";
        st.started = Some(t0);
    }
    if let Some(j) = jobs.upgrade() {
        j.save(job);
    }
    // A panic in a detector fails the job, not the worker.
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(&job.progress)))
        .unwrap_or_else(|p| {
            let what = p
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| p.downcast_ref::<&str>().map(|s| (*s).to_owned()))
                .unwrap_or_else(|| "unknown".into());
            Err(format!("the job crashed: {what}"))
        });
    finish(job, t0, result);
}

fn finish(job: &Job, t0: Instant, result: Result<Value, String>) {
    let mut st = job.state.lock().expect("job state");
    st.seconds = st.seconds_before + st.started.map_or(0.0, |_| t0.elapsed().as_secs_f64());
    st.finished = patina_core::time::now_rfc3339();
    st.lease = None;
    match result {
        Ok(v) => {
            st.state = "done";
            // A worker's last report can be from well before the end.
            job.progress.set_done(job.progress.counts().1);
            st.result = v;
        }
        Err(e) if e == CANCELLED => st.state = "cancelled",
        Err(e) => {
            st.state = "failed";
            st.error = Some(e);
        }
    }
}

/// A few random hex digits, so job ids cannot be guessed in order.
fn short_random() -> String {
    let mut b = [0u8; 4];
    if getrandom::fill(&mut b).is_err() {
        return "0".into();
    }
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// `jobs.db`: one row per job. A failed write is logged, never fatal: the
/// job itself carries on in memory.
struct Store {
    conn: Mutex<Connection>,
}

struct Row {
    id: String,
    seq: u64,
    spec: JobSpec,
    remote: bool,
    created: String,
    state: String,
    finished: Option<String>,
    seconds: f64,
    done: usize,
    total: usize,
    message: String,
    result: Value,
    error: Option<String>,
    worker: Option<String>,
    attempts: u32,
}

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS job (
    id TEXT PRIMARY KEY,
    seq INTEGER NOT NULL,
    kind TEXT NOT NULL,
    user TEXT NOT NULL,
    project TEXT,
    slide TEXT,
    label TEXT NOT NULL,
    detector TEXT,
    region TEXT,
    location TEXT,
    task TEXT,
    remote INTEGER NOT NULL,
    created TEXT NOT NULL,
    state TEXT NOT NULL,
    finished TEXT,
    seconds REAL NOT NULL DEFAULT 0,
    done INTEGER NOT NULL DEFAULT 0,
    total INTEGER NOT NULL DEFAULT 0,
    message TEXT NOT NULL DEFAULT '',
    result TEXT,
    error TEXT,
    worker TEXT,
    attempts INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS job_seq ON job (seq);
";

fn json_text(v: &Value) -> Option<String> {
    (!v.is_null()).then(|| v.to_string())
}

impl Store {
    fn open(path: &Path) -> Result<Self, String> {
        let conn = Connection::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
        conn.busy_timeout(Duration::from_secs(5))
            .and_then(|()| conn.execute_batch(SCHEMA))
            .map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    fn with(&self, what: &str, f: impl FnOnce(&Connection) -> rusqlite::Result<()>) {
        let conn = self.conn.lock().expect("jobs db");
        if let Err(e) = f(&conn) {
            log::warn!("jobs.db: could not {what}: {e}");
        }
    }

    fn insert(&self, job: &Job) {
        let s = &job.spec;
        let region = s
            .region
            .as_ref()
            .and_then(|r| serde_json::to_string(r).ok());
        let task = s.task.as_ref().map(Value::to_string);
        self.with("add a job", |c| {
            c.execute(
                "INSERT INTO job (id, seq, kind, user, project, slide, label, detector, region, location, task, remote, created, state)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, 'queued')",
                params![
                    job.id, job.seq as i64, s.kind, s.user, s.project, s.slide, s.label,
                    s.detector, region, s.location, task, job.remote, job.created
                ],
            )
            .map(|_| ())
        });
    }

    fn save(&self, job: &Job) {
        let st = job.status();
        let attempts = job.state.lock().expect("job state").attempts;
        self.with("save a job", |c| {
            c.execute(
                "UPDATE job SET state = ?2, finished = ?3, seconds = ?4, done = ?5, total = ?6,
                 message = ?7, result = ?8, error = ?9, worker = ?10, attempts = ?11 WHERE id = ?1",
                params![
                    job.id,
                    st.state,
                    st.finished,
                    st.seconds,
                    st.done as i64,
                    st.total as i64,
                    st.message,
                    json_text(&st.result),
                    st.error,
                    st.worker,
                    attempts
                ],
            )
            .map(|_| ())
        });
    }

    fn forget(&self, ids: &[String]) {
        self.with("forget old jobs", |c| {
            for id in ids {
                c.execute("DELETE FROM job WHERE id = ?1", [id])?;
            }
            Ok(())
        });
    }

    /// Every job kept, oldest first, after forgetting the oldest finished
    /// ones beyond [`KEEP_FINISHED`].
    fn load(&self) -> Result<Vec<Row>, String> {
        let conn = self.conn.lock().expect("jobs db");
        let keep: Option<i64> = conn
            .query_row(
                "SELECT seq FROM job WHERE state IN ('done', 'failed', 'cancelled')
                 ORDER BY seq DESC LIMIT 1 OFFSET ?1",
                [KEEP_FINISHED as i64],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        if let Some(seq) = keep {
            conn.execute(
                "DELETE FROM job WHERE seq <= ?1 AND state IN ('done', 'failed', 'cancelled')",
                [seq],
            )
            .map_err(|e| e.to_string())?;
        }
        let mut q = conn
            .prepare(
                "SELECT id, seq, kind, user, project, slide, label, detector, region, location, task,
                        remote, created, state, finished, seconds, done, total, message, result,
                        error, worker, attempts
                 FROM job ORDER BY seq",
            )
            .map_err(|e| e.to_string())?;
        let rows = q
            .query_map([], |r| {
                let json = |i: usize| -> rusqlite::Result<Option<Value>> {
                    Ok(r.get::<_, Option<String>>(i)?
                        .and_then(|t| serde_json::from_str(&t).ok()))
                };
                Ok(Row {
                    id: r.get(0)?,
                    seq: r.get::<_, i64>(1)?.max(0) as u64,
                    spec: JobSpec {
                        kind: r.get(2)?,
                        user: r.get(3)?,
                        project: r.get(4)?,
                        slide: r.get(5)?,
                        label: r.get(6)?,
                        detector: r.get(7)?,
                        region: json(8)?.and_then(|v| serde_json::from_value(v).ok()),
                        location: r.get(9)?,
                        task: json(10)?,
                    },
                    remote: r.get(11)?,
                    created: r.get(12)?,
                    state: r.get(13)?,
                    finished: r.get(14)?,
                    seconds: r.get(15)?,
                    done: r.get::<_, i64>(16)?.max(0) as usize,
                    total: r.get::<_, i64>(17)?.max(0) as usize,
                    message: r.get(18)?,
                    result: json(19)?.unwrap_or(Value::Null),
                    error: r.get(20)?,
                    worker: r.get(21)?,
                    attempts: r.get(22)?,
                })
            })
            .map_err(|e| e.to_string())?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| e.to_string())?;
        Ok(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wait(job: &Job) -> JobStatus {
        // Up to 30 s: a job that panics waits on its backtrace being
        // resolved, which takes seconds on a CI runner with
        // RUST_BACKTRACE set.
        for _ in 0..3000 {
            if job.is_finished() {
                return job.status();
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("job did not finish");
    }

    #[test]
    fn runs_in_order_and_reports() {
        let jobs = Arc::new(Jobs::new(1));
        let a = jobs.submit(
            JobSpec {
                kind: "test".into(),
                ..Default::default()
            },
            Box::new(|p| {
                p.set_total(2);
                p.step();
                p.step();
                Ok(serde_json::json!({ "objects": 3 }))
            }),
        );
        let b = jobs.submit(JobSpec::default(), Box::new(|_| Err("broken".into())));
        let s = wait(&a);
        assert_eq!(s.state, "done");
        assert_eq!(s.result["objects"], 3);
        assert_eq!((s.done, s.total), (2, 2));
        let s = wait(&b);
        assert_eq!(s.state, "failed");
        assert_eq!(s.error.as_deref(), Some("broken"));
        assert_eq!(jobs.list()[0].id, b.id);
    }

    #[test]
    fn cancels_queued_and_running_jobs() {
        let jobs = Arc::new(Jobs::new(1));
        let running = jobs.submit(
            JobSpec::default(),
            Box::new(|p| {
                while !p.cancelled() {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(CANCELLED.into())
            }),
        );
        let queued = jobs.submit(JobSpec::default(), Box::new(|_| Ok(Value::Null)));
        queued.cancel();
        while running.status().state == "queued" {
            std::thread::sleep(Duration::from_millis(5));
        }
        running.cancel();
        assert_eq!(wait(&running).state, "cancelled");
        assert_eq!(wait(&queued).state, "cancelled");
    }

    #[test]
    fn a_panic_fails_the_job() {
        let jobs = Arc::new(Jobs::new(1));
        let j = jobs.submit(JobSpec::default(), Box::new(|_| panic!("boom")));
        let s = wait(&j);
        assert_eq!(s.state, "failed");
        assert!(s.error.unwrap().contains("boom"));
    }

    fn remote_spec(location: &str) -> JobSpec {
        JobSpec {
            kind: "detect".into(),
            user: "alice".into(),
            detector: Some("grid".into()),
            location: Some(location.into()),
            task: Some(serde_json::json!({ "uri": "loc://archive/a.svs" })),
            ..Default::default()
        }
    }

    #[test]
    fn jobs_outlive_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("jobs.db");
        let (done, remote, local, other) = {
            let jobs = Arc::new(Jobs::open(1, &path).unwrap());
            let done = jobs.submit(
                JobSpec {
                    kind: "detect".into(),
                    label: "finished".into(),
                    ..Default::default()
                },
                Box::new(|_| Ok(serde_json::json!({ "objects": 7 }))),
            );
            wait(&done);
            let remote = jobs.submit_remote(remote_spec("archive"));
            // Two jobs the server is still running when it stops.
            let gate = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let g = gate.clone();
            let local = jobs.submit(
                JobSpec {
                    kind: "detect".into(),
                    ..Default::default()
                },
                Box::new(move |_| {
                    while !g.load(Ordering::Relaxed) {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Ok(Value::Null)
                }),
            );
            let other = jobs.submit(
                JobSpec {
                    kind: "phi_check".into(),
                    ..Default::default()
                },
                Box::new(|_| Ok(Value::Null)),
            );
            while local.status().state == "queued" {
                std::thread::sleep(Duration::from_millis(5));
            }
            // Leave the jobs as a stopped server leaves them: the old
            // worker thread never finishes (the gate stays shut).
            let ids = (
                done.id.clone(),
                remote.id.clone(),
                local.id.clone(),
                other.id.clone(),
            );
            std::mem::forget(jobs);
            std::mem::forget(gate);
            ids
        };
        let jobs = Arc::new(Jobs::open(1, &path).unwrap());
        let s = jobs.get(&done).unwrap().status();
        assert_eq!((s.state.as_str(), s.label.as_str()), ("done", "finished"));
        assert_eq!(s.result["objects"], 7);
        assert_eq!(jobs.get(&remote).unwrap().status().state, "queued");
        assert_eq!(
            jobs.get(&remote).unwrap().status().location.as_deref(),
            Some("archive")
        );
        // Detection starts again; anything else fails with a note.
        jobs.resume(|j| {
            (j.spec.kind == "detect")
                .then(|| Box::new(|_: &Progress| Ok(serde_json::json!({ "again": true }))) as Work)
        });
        let again = wait(&jobs.get(&local).unwrap());
        assert_eq!(again.state, "done");
        assert_eq!(again.result["again"], true);
        let s = jobs.get(&other).unwrap().status();
        assert_eq!(s.state, "failed");
        assert_eq!(s.error.as_deref(), Some(INTERRUPTED));
        // New ids carry on after the old ones.
        let next = jobs.submit_remote(remote_spec("archive"));
        assert!(jobs.list().iter().filter(|j| j.id == next.id).count() == 1);
        assert_ne!(next.id, remote);
        // And the worker job is still there to claim.
        let got = jobs
            .claim("w1", &["archive".into()], &[], &[], None, None)
            .unwrap();
        assert_eq!(got.id, remote);
    }

    #[test]
    fn workers_claim_report_and_finish() {
        let jobs = Jobs::new(1);
        let a = jobs.submit_remote(remote_spec("archive"));
        let b = jobs.submit_remote(remote_spec("cluster"));
        assert_eq!(jobs.position(&a.id), Some(0));
        // Only jobs on a location the worker reaches, with its detectors.
        assert!(
            jobs.claim("w1", &["elsewhere".into()], &[], &[], None, None)
                .is_none()
        );
        assert!(
            jobs.claim(
                "w1",
                &["archive".into()],
                &[],
                &["stardist".into()],
                None,
                None
            )
            .is_none()
        );
        let got = jobs
            .claim(
                "w1",
                &["archive".into()],
                &["detect".into()],
                &["grid".into()],
                Some("cuda:0"),
                None,
            )
            .unwrap();
        assert_eq!(jobs.workers()[0].device.as_deref(), Some("cuda:0"));
        assert_eq!(got.id, a.id);
        assert_eq!(a.status().state, "running");
        assert_eq!(a.status().worker.as_deref(), Some("w1"));
        assert!(
            jobs.claim("w2", &["archive".into()], &[], &[], None, None)
                .is_none()
        );
        // Only the worker holding it may report.
        assert!(jobs.report(&a.id, "w2", 1, 2, None).is_err());
        assert!(
            !jobs
                .report(&a.id, "w1", 1, 4, Some("Tiles".into()))
                .unwrap()
        );
        let s = a.status();
        assert_eq!((s.done, s.total, s.message.as_str()), (1, 4, "Tiles"));
        jobs.cancel(&a);
        assert!(
            jobs.report(&a.id, "w1", 2, 4, None).unwrap(),
            "told to stop"
        );
        jobs.complete(&a.id, "w1", Err(CANCELLED.into())).unwrap();
        assert_eq!(a.status().state, "cancelled");
        // A queued worker job is cancelled at once.
        jobs.cancel(&b);
        assert_eq!(b.status().state, "cancelled");
        assert!(
            jobs.claim("w1", &["cluster".into()], &[], &[], None, None)
                .is_none()
        );
        let c = jobs.submit_remote(remote_spec("archive"));
        jobs.claim("w1", &["archive".into()], &[], &[], None, None)
            .unwrap();
        jobs.complete(&c.id, "w1", Ok(serde_json::json!({ "objects": 3 })))
            .unwrap();
        assert_eq!(c.status().state, "done");
        assert!(
            jobs.complete(&c.id, "w1", Ok(Value::Null)).is_err(),
            "only once"
        );
    }

    #[test]
    fn a_restart_does_not_forget_a_cancel() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("jobs.db");
        let (a, b) = {
            let jobs = Jobs::open(1, &db).unwrap();
            let a = jobs.submit_remote(remote_spec("archive"));
            let b = jobs.submit_remote(remote_spec("archive"));
            jobs.claim("w1", &["archive".into()], &[], &[], None, None)
                .unwrap();
            jobs.claim("w1", &["archive".into()], &[], &[], None, None)
                .unwrap();
            jobs.cancel(&a);
            (a.id.clone(), b.id.clone())
        };
        let jobs = Jobs::open(1, &db).unwrap();
        assert_eq!(jobs.get(&a).unwrap().status().state, "cancelling");
        assert_eq!(jobs.get(&b).unwrap().status().state, "running");
        // The worker, still going, is told to stop.
        assert!(jobs.report(&a, "w1", 1, 4, None).unwrap());
        assert!(!jobs.report(&b, "w1", 1, 4, None).unwrap());
        // Its last report was at 1 of 4; done is done.
        jobs.complete(&b, "w1", Ok(Value::Null)).unwrap();
        let s = jobs.get(&b).unwrap().status();
        assert_eq!((s.done, s.total), (4, 4));
    }

    #[test]
    fn a_silent_worker_loses_the_job() {
        let jobs = Jobs::new(1).with_lease(Duration::from_millis(50));
        let a = jobs.submit_remote(remote_spec("archive"));
        for n in 1..=MAX_ATTEMPTS {
            let w = format!("w{n}");
            let got = jobs
                .claim(&w, &["archive".into()], &[], &[], None, None)
                .unwrap();
            assert_eq!(got.id, a.id);
            std::thread::sleep(Duration::from_millis(80));
            jobs.sweep();
            assert!(jobs.report(&a.id, &w, 0, 0, None).is_err(), "claim ran out");
        }
        let s = a.status();
        assert_eq!(s.state, "failed");
        assert!(
            s.error.unwrap().contains("stopped reporting"),
            "{:?}",
            a.status()
        );
    }

    #[test]
    fn compute_targets_decide_who_takes_a_job() {
        // The only unit test that sets locations (they are process-wide).
        patina_slide::locations::set(
            patina_slide::locations::parse(
                "[[storage]]\nname = \"hosp\"\nkind = \"posix\"\nroot = \"/x\"\njobs = \"worker\"\ndata_class = \"identified\"\n\n[[storage]]\nname = \"research\"\nkind = \"posix\"\nroot = \"/y\"\njobs = \"worker\"\ndata_class = \"deidentified\"\n",
            )
            .unwrap(),
        );
        let t = |name: &str, reaches: &[&str], allows: &[&str], rank, overflow| ComputeTarget {
            name: name.into(),
            launcher: None,
            accounts: vec![],
            reaches: reaches.iter().map(|s| s.to_string()).collect(),
            allows: Some(allows.iter().map(|s| s.to_string()).collect()),
            rank,
            overflow_after: overflow,
        };
        let jobs = Jobs::new(1);
        jobs.set_targets(vec![
            t(
                "cluster",
                &["hosp", "research"],
                &["identified", "deidentified"],
                1,
                None,
            ),
            t("cloud", &["research"], &["deidentified"], 2, Some(0)),
        ]);
        let all: Vec<String> = vec!["hosp".into(), "research".into()];
        let hosp = jobs.submit_remote(remote_spec("hosp"));
        // A worker naming no target, or an unknown one, gets nothing.
        assert!(jobs.claim("w0", &all, &[], &[], None, None).is_none());
        assert!(
            jobs.claim("w0", &all, &[], &[], None, Some("nope"))
                .is_none()
        );
        // The cloud never sees identified data, even if it says it reaches it.
        assert!(
            jobs.claim("c1", &all, &[], &[], None, Some("cloud"))
                .is_none()
        );
        assert_eq!(jobs.live_worker("hosp", "detect", None), None);
        let got = jobs
            .claim("h1", &all, &[], &[], None, Some("cluster"))
            .unwrap();
        assert_eq!(got.id, hosp.id);
        assert_eq!(
            jobs.live_worker("hosp", "detect", None).as_deref(),
            Some("h1")
        );

        // The cluster ranks first: while it is live, the cloud waits, unless
        // the job has waited the cluster's overflow_after.
        let research = jobs.submit_remote(remote_spec("research"));
        let mut ts = jobs.targets();
        ts[0].overflow_after = Some(3600);
        jobs.set_targets(ts.clone());
        assert!(
            jobs.claim("c1", &all, &[], &[], None, Some("cloud"))
                .is_none()
        );
        ts[0].overflow_after = Some(0);
        jobs.set_targets(ts);
        let got = jobs
            .claim("c1", &all, &[], &[], None, Some("cloud"))
            .unwrap();
        assert_eq!(got.id, research.id);
        patina_slide::locations::set(Vec::new());
    }
}
