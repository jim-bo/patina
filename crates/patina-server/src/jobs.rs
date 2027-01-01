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
//! Jobs are kept behind [`crate::records::JobRecords`] (`jobs.db` in the data
//! folder), so they outlive a restart: finished jobs stay listed, jobs for workers stay queued (or
//! running, if the worker reports again in time), and jobs the server was
//! running itself are started again where they can be (cell detection and
//! PHI checks) or marked failed with a note that the server stopped.
//!
//! Several copies of the server may share one list
//! ([`crate::records::SharedJobs`]). Each keeps a copy in memory, reads what
//! changed before it answers, and makes each change only if the kept job is
//! as it knew it, so one worker gets a job and one end is recorded. A copy
//! says every few seconds how its own jobs get on, which is also when it
//! hears that one was cancelled elsewhere. Jobs of a copy that has been
//! silent for a [`LEASE`] are taken over by another.

use crate::compute::ComputeTarget;
use crate::governance::Tag;
use crate::sync::{Locked, Shared, wait};
use std::collections::VecDeque;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::time::{Duration, Instant};

use patina_core::analysis::CANCELLED;
use patina_core::{JobStatus, Progress, Region};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::docs::{ShortTerm, now_ms};
use crate::job_db::{JobRow, SqliteJobs};
use crate::records::{JobRecords, SharedJob, SharedJobs};

/// Finished jobs kept for status queries; older ones are forgotten.
pub const KEEP_FINISHED: usize = 500;

/// How long a worker may go without reporting before its job is offered
/// to another worker.
pub const LEASE: Duration = Duration::from_secs(60);

/// A worker that asked for jobs this recently counts as there, for
/// placing jobs on `jobs = "auto"` locations.
pub const RECENT: Duration = Duration::from_secs(120);

/// A worker as the server last heard from it.
#[derive(Debug, Clone, Serialize, Deserialize)]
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
    /// In milliseconds since 1970.
    last: i64,
}

impl SeenWorker {
    pub fn seconds_ago(&self) -> f64 {
        now_ms().saturating_sub(self.last).max(0) as f64 / 1000.0
    }

    fn is_live(&self) -> bool {
        self.seconds_ago() < RECENT.as_secs_f64()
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

/// What is said when the machine started for a job never reported or stopped.
pub const GONE: &str = "The machine it ran on stopped before it finished. Start it again.";

/// The work itself: runs on a worker thread, reports to the progress, and
/// returns what it produced (shown as the job's `result`).
pub type Work = Box<dyn FnOnce(&Progress) -> Result<Value, String> + Send>;

/// What a new job is, for its status.
#[derive(Debug, Clone, Default, PartialEq)]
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
    /// Run by this server's threads, not by a worker or another copy of the
    /// server.
    here: bool,
    /// [`SharedJob::version`], as this server last knew it.
    version: AtomicU64,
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

/// What is known of each slide of a batch.
fn slides_in(result: &Value) -> &[Value] {
    result["slides"].as_array().map_or(&[], Vec::as_slice)
}

fn is_finished(state: &str) -> bool {
    matches!(state, "done" | "failed" | "cancelled")
}

impl Job {
    /// A job from the kept list. `lease`: when whoever has it loses it.
    fn kept(r: JobRow, queued_at: Instant, lease: Option<Instant>) -> Self {
        let now = Instant::now();
        let state = state_name(&r.state);
        let progress = Arc::new(Progress::new());
        progress.set_total(r.total);
        progress.set_done(r.done);
        progress.set_message(r.message);
        // Cancelled, but not stopped yet.
        if r.state == "cancelling" {
            progress.cancel();
        }
        let live = !is_finished(state);
        Self {
            id: r.id,
            seq: r.seq,
            spec: r.spec,
            created: r.created,
            queued_at,
            progress,
            remote: r.remote,
            here: false,
            version: AtomicU64::new(0),
            state: Mutex::new(State {
                state,
                started: (live && state == "running").then_some(now),
                seconds_before: if live { r.seconds } else { 0.0 },
                seconds: r.seconds,
                finished: r.finished,
                result: r.result,
                error: r.error,
                worker: r.worker,
                lease,
                attempts: r.attempts,
            }),
        }
    }

    pub fn status(&self) -> JobStatus {
        let st = self.state.locked();
        let (done, total) = self.progress.counts();
        let state = if st.state == "running" && self.progress.cancelled() {
            "cancelling"
        } else {
            st.state
        };
        let finished = is_finished(state);
        JobStatus {
            id: self.id.clone(),
            kind: self.spec.kind.clone(),
            state: state.to_owned(),
            user: self.spec.user.clone(),
            project: self.spec.project.clone(),
            slide: self.spec.slide.clone(),
            slide_name: None,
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
            run: self.run().map(str::to_owned),
            ahead: None,
        }
    }

    /// The job as it is kept.
    fn row(&self) -> JobRow {
        let st = self.status();
        JobRow {
            id: self.id.clone(),
            seq: self.seq,
            spec: self.spec.clone(),
            remote: self.remote,
            created: self.created.clone(),
            state: st.state,
            finished: st.finished,
            seconds: st.seconds,
            done: st.done,
            total: st.total,
            message: st.message,
            result: st.result,
            error: st.error,
            worker: st.worker,
            attempts: self.state.locked().attempts,
        }
    }

    pub fn is_finished(&self) -> bool {
        is_finished(self.state.locked().state)
    }

    /// What the jobs started together with it share.
    pub fn run(&self) -> Option<&str> {
        self.spec.task.as_ref()?["run"].as_str()
    }

    /// The slides of a worker's batch that are done (see [`crate::steps`]).
    pub fn finished_slides(&self) -> Vec<String> {
        slides_in(&self.state.locked().result)
            .iter()
            .filter_map(|s| s["slide"].as_str().map(str::to_owned))
            .collect()
    }

    fn state(&self) -> &'static str {
        self.state.locked().state
    }

    /// Ask the job to stop. A queued job never starts; a running one
    /// stops at its next check. Prefer [`Jobs::cancel`], which also
    /// settles a queued worker job at once.
    pub fn cancel(&self) {
        self.progress.cancel();
    }
}

/// Runs a job again that another server had, or this one before it stopped.
type Rebuild = Arc<dyn Fn(&Job) -> Option<Work> + Send + Sync>;

/// The list that several servers share.
struct Everywhere {
    list: Arc<dyn SharedJobs>,
    /// This server's name in it, new at every start.
    me: String,
    /// Jobs that finished before this are known here, and when the last look
    /// at the list began.
    known_until: Mutex<(i64, Option<Instant>)>,
}

/// What finished this long before the last look is looked at again, because
/// clocks differ and a change takes a while to be kept.
const LOOK_BACK_MS: i64 = 120_000;

/// What the workers that asked for jobs are kept as, and for how long.
const WORKERS: &str = "worker";
const WORKERS_LAST: Duration = Duration::from_secs(24 * 3600);

/// The job list and the queue its workers take from.
pub struct Jobs {
    workers: usize,
    started: Mutex<usize>,
    all: Mutex<Vec<Arc<Job>>>,
    queue: Mutex<VecDeque<(Arc<Job>, Work)>>,
    wake: Condvar,
    next: AtomicU64,
    /// Where the list is kept, or `None` for in memory only.
    records: Option<Arc<dyn JobRecords>>,
    /// Set when other servers use the same list.
    everywhere: Option<Everywhere>,
    lease: Duration,
    /// The workers that asked for jobs.
    seen: ShortTerm,
    /// Where worker jobs may run (`[[jobs.compute]]`); empty for anywhere.
    targets: std::sync::RwLock<Vec<ComputeTarget>>,
    /// Jobs the server was running when it last stopped, waiting for
    /// [`Jobs::resume`].
    interrupted: Mutex<Vec<Arc<Job>>>,
    rebuild: Mutex<Option<Rebuild>>,
    /// Called with each job as it finishes (the server records it in the
    /// audit log).
    #[allow(clippy::type_complexity)]
    on_finish: Mutex<Option<Arc<dyn Fn(&Job) + Send + Sync>>>,
}

impl Jobs {
    /// Jobs kept in memory only (tests, and servers with no data folder).
    pub fn new(workers: usize) -> Self {
        Self::empty(workers, None)
    }

    fn empty(workers: usize, records: Option<Arc<dyn JobRecords>>) -> Self {
        Self {
            workers: workers.max(1),
            started: Mutex::new(0),
            all: Mutex::new(Vec::new()),
            queue: Mutex::new(VecDeque::new()),
            wake: Condvar::new(),
            next: AtomicU64::new(1),
            records,
            everywhere: None,
            lease: LEASE,
            seen: ShortTerm::alone(),
            targets: Default::default(),
            interrupted: Mutex::new(Vec::new()),
            rebuild: Mutex::new(None),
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
        let records = SqliteJobs::open(path).map_err(|e| e.to_string())?;
        Self::with_records(workers, Arc::new(records), ShortTerm::alone())
    }

    /// [`Jobs::open`], with the list kept in `records`, and what is known of
    /// the workers in `seen`.
    pub fn with_records(
        workers: usize,
        records: Arc<dyn JobRecords>,
        seen: ShortTerm,
    ) -> Result<Self, String> {
        let text = |e: patina_core::PatinaError| e.to_string();
        wait(records.forget_finished_jobs(KEEP_FINISHED)).map_err(text)?;
        let shared = records.shared();
        let mut jobs = Self::empty(workers, Some(records.clone()));
        jobs.seen = seen;
        if let Some(list) = shared {
            let e = Everywhere {
                list,
                me: format!("{}{}", short_random(), short_random()),
                known_until: Mutex::new((0, None)),
            };
            jobs.look(&e).map_err(text)?;
            jobs.everywhere = Some(e);
            return Ok(jobs);
        }
        let now = Instant::now();
        let mut max = 0;
        let mut all = Vec::new();
        let mut interrupted = Vec::new();
        for r in wait(records.jobs()).map_err(text)? {
            max = max.max(r.seq);
            // A running worker job keeps its claim for one lease, so the
            // worker can report again.
            let lease = (r.remote && state_name(&r.state) == "running").then(|| now + LEASE);
            let job = Arc::new(Job::kept(r, now, lease));
            if !job.is_finished() && !job.remote {
                interrupted.push(job.clone());
            }
            all.push(job);
        }
        jobs.next.store(max + 1, Ordering::Relaxed);
        *jobs.all.locked() = all;
        *jobs.interrupted.locked() = interrupted;
        Ok(jobs)
    }

    /// Start again, through `rebuild`, the jobs the server was running
    /// when it stopped; those it cannot rebuild fail with [`INTERRUPTED`].
    /// From then on also the jobs of other servers that stopped. Call it
    /// once, when the server is ready to run jobs.
    pub fn resume(
        self: &Arc<Self>,
        rebuild: impl Fn(&Job) -> Option<Work> + Send + Sync + 'static,
    ) {
        *self.rebuild.locked() = Some(Arc::new(rebuild));
        let list = std::mem::take(&mut *self.interrupted.locked());
        for job in list {
            self.start_again(&job);
        }
        if self.everywhere.is_some() {
            let weak = Arc::downgrade(self);
            let every = self.lease / 20;
            let spawned = std::thread::Builder::new()
                .name("patina-job-list".into())
                .spawn(move || {
                    for n in 1u64.. {
                        std::thread::sleep(every);
                        let Some(jobs) = weak.upgrade() else { return };
                        jobs.say_how_they_get_on();
                        if n % 10 == 0 {
                            jobs.sweep();
                        }
                    }
                });
            if let Err(e) = spawned {
                log::error!("could not start keeping up with other servers' jobs: {e}");
            }
        }
    }

    /// Queue a job of this server that was interrupted, or fail it.
    fn start_again(self: &Arc<Self>, job: &Arc<Job>) {
        let end = |why: &str| {
            finish(job, Instant::now(), Err(why.into()));
            self.save(job);
        };
        if job.progress.cancelled() {
            return end(CANCELLED);
        }
        let rebuild = self.rebuild.locked().clone();
        let Some(work) = rebuild.and_then(|r| r(job)) else {
            return end(INTERRUPTED);
        };
        {
            let mut st = job.state.locked();
            st.state = "queued";
            st.started = None;
        }
        job.progress.set_done(0);
        job.progress
            .set_message("Started again after the server restarted");
        if self.save(job) {
            self.queue.locked().push_back((job.clone(), work));
            self.ensure_workers();
            self.wake.notify_one();
        }
    }

    /// Run `f`, which may have to wait for the database, away from the
    /// threads that answer requests.
    pub async fn run<T: Send + 'static>(
        self: &Arc<Self>,
        f: impl FnOnce(&Arc<Self>) -> T + Send + 'static,
    ) -> T {
        let jobs = self.clone();
        match tokio::task::spawn_blocking(move || f(&jobs)).await {
            Ok(out) => out,
            Err(e) => std::panic::resume_unwind(e.into_panic()),
        }
    }

    // ---- a list that other servers use too ----

    /// Learn what other servers did.
    fn sync(&self) {
        if let Some(e) = &self.everywhere
            && let Err(e) = self.look(e)
        {
            log::warn!("could not read the job list: {e}");
        }
    }

    fn look(&self, e: &Everywhere) -> patina_core::Result<()> {
        let asked = Instant::now();
        let (known, looked) = &mut *e.known_until.locked();
        // Someone looked while this waited its turn.
        if looked.is_some_and(|l| l > asked) {
            return Ok(());
        }
        let (now, looking) = (now_ms(), Instant::now());
        let news = wait(e.list.since(*known))?;
        let there: std::collections::HashSet<String> =
            news.iter().map(|k| k.row.id.clone()).collect();
        for k in news {
            self.learn(e, k);
        }
        let mut all = self.all.locked();
        // Not finished here and not on the list: removed since.
        all.retain(|j| j.here || j.is_finished() || there.contains(&j.id));
        forget_old(&mut all);
        *known = now - LOOK_BACK_MS;
        *looked = Some(looking);
        Ok(())
    }

    /// Learn how one job is getting on.
    fn look_at(&self, id: &str) {
        let Some(e) = &self.everywhere else { return };
        match wait(e.list.job(id)) {
            Ok(Some(k)) => self.learn(e, k),
            Ok(None) => {}
            Err(e) => log::warn!("could not read the job {id}: {e}"),
        }
    }

    /// Take over what is kept of a job, if that is newer.
    fn learn(&self, e: &Everywhere, k: SharedJob) {
        let mut all = self.all.locked();
        let at = all.iter().position(|j| j.id == k.row.id);
        if let Some(i) = at {
            let j = &all[i];
            if k.version <= j.version.load(Ordering::Relaxed) {
                return;
            }
            if j.here {
                let mine = k.server.as_ref() == Some(&e.me) && !is_finished(&k.row.state);
                if !mine || k.row.state == "cancelling" {
                    j.cancel();
                }
                if mine {
                    return;
                }
            }
        }
        let now = Instant::now();
        let waited = patina_core::time::parse_rfc3339(&k.row.created)
            .and_then(|t| u64::try_from(patina_core::time::now_secs()? - t).ok())
            .map_or(Duration::ZERO, Duration::from_secs);
        let lease = k.lease.map(|l| {
            let left = u64::try_from(l.saturating_sub(now_ms())).unwrap_or(0);
            now + Duration::from_millis(left)
        });
        let job = Job::kept(k.row, now.checked_sub(waited).unwrap_or(now), lease);
        job.version.store(k.version, Ordering::Relaxed);
        put_in(&mut all, Arc::new(job));
    }

    /// The job as it is to be kept.
    fn as_shared(&self, e: &Everywhere, job: &Job) -> SharedJob {
        // Read first, so that it is not newer than what it goes with.
        let version = job.version.load(Ordering::Acquire);
        let lease = if job.here {
            Some(Instant::now() + self.lease)
        } else {
            job.state.locked().lease
        };
        SharedJob {
            row: job.row(),
            version,
            server: job.here.then(|| e.me.clone()),
            lease: lease.map(|l| {
                let left = l.saturating_duration_since(Instant::now());
                now_ms() + i64::try_from(left.as_millis()).unwrap_or(i64::MAX / 2)
            }),
        }
    }

    /// Keep a change of `job`, which was made in memory already. False if
    /// somebody else changed the job meanwhile, and then what they made of it
    /// is in the list. With `insist`, only if they gave it to someone else or
    /// it has finished.
    fn save_shared(&self, e: &Everywhere, job: &Job, insist: bool) -> bool {
        loop {
            let new = self.as_shared(e, job);
            match wait(e.list.change(&new)) {
                Ok(true) => {
                    job.version.fetch_max(new.version + 1, Ordering::Release);
                    return true;
                }
                Ok(false) => {}
                Err(why) => {
                    log::warn!("could not save the job {}: {why}", job.id);
                    if !insist {
                        // What is kept counts, at the next look.
                        job.version.store(0, Ordering::Release);
                    }
                    return insist;
                }
            }
            let kept = match wait(e.list.job(&job.id)) {
                Ok(Some(k)) => k,
                // It was removed.
                Ok(None) => return false,
                Err(why) => {
                    log::warn!("could not read the job {}: {why}", job.id);
                    return insist;
                }
            };
            let same = !is_finished(&kept.row.state)
                && kept.server == new.server
                && kept.row.worker == new.row.worker
                && kept.row.attempts == new.row.attempts;
            if !(insist && same) {
                self.learn(e, kept);
                return false;
            }
            if kept.row.state == "cancelling" {
                job.cancel();
            }
            job.version.fetch_max(kept.version, Ordering::Release);
        }
    }

    /// Keep the progress of this server's own jobs, and with that its claim
    /// on them.
    fn say_how_they_get_on(&self) {
        let mine: Vec<Arc<Job>> = self
            .all
            .locked()
            .iter()
            .filter(|j| j.here)
            .cloned()
            .collect();
        for job in mine.iter().filter(|j| !j.is_finished()) {
            self.save(job);
        }
    }

    /// Take over a job whose server stopped.
    fn take_over(self: &Arc<Self>, e: &Everywhere, job: &Job) {
        let mut row = job.row();
        row.attempts += 1;
        let tries = row.attempts;
        let mut mine = Job::kept(row, job.queued_at, None);
        mine.here = true;
        mine.version = AtomicU64::new(job.version.load(Ordering::Relaxed));
        let mine = Arc::new(mine);
        if !self.save_shared(e, &mine, false) {
            return;
        }
        log::info!("taking over job {} of a server that stopped", mine.id);
        put_in(&mut self.all.locked(), mine.clone());
        if tries >= MAX_ATTEMPTS {
            finish(&mine, Instant::now(), Err(INTERRUPTED.into()));
            self.save(&mine);
        } else {
            self.start_again(&mine);
        }
    }

    fn new_job(&self, spec: JobSpec, remote: bool, message: &str) -> Arc<Job> {
        let progress = Arc::new(Progress::new());
        progress.set_message(message);
        let shared = self.everywhere.as_ref();
        let n = shared.and_then(|e| {
            wait(e.list.new_number())
                .inspect_err(|e| log::warn!("could not number a job: {e}"))
                .ok()
        });
        let n = n.unwrap_or_else(|| self.next.fetch_add(1, Ordering::Relaxed));
        self.next.fetch_max(n + 1, Ordering::Relaxed);
        let job = Arc::new(Job {
            id: format!("j{n}-{}", short_random()),
            seq: n,
            spec,
            created: patina_core::time::now_rfc3339().unwrap_or_default(),
            queued_at: Instant::now(),
            progress,
            remote,
            here: !remote,
            version: AtomicU64::new(u64::from(shared.is_some())),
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
        if let Some(e) = shared {
            // First, so that nobody finds it missing from the list.
            logged("add a job", wait(e.list.add(&self.as_shared(e, &job))));
        }
        let gone = {
            let mut all = self.all.locked();
            put_in(&mut all, job.clone());
            forget_old(&mut all)
        };
        if let Some(r) = &self.records {
            if shared.is_none() {
                if !gone.is_empty() {
                    logged("forget old jobs", wait(r.remove_jobs(&gone)));
                }
                logged("add a job", wait(r.add_job(&job.row())));
            } else if n.is_multiple_of(50) {
                // It reads them all, so only now and then.
                logged(
                    "forget old jobs",
                    wait(r.forget_finished_jobs(KEEP_FINISHED)),
                );
            }
        }
        job
    }

    /// Queue `work` on the server's own threads. Returns the job, already
    /// listed.
    pub fn submit(self: &Arc<Self>, spec: JobSpec, work: Work) -> Arc<Job> {
        let job = self.new_job(spec, false, "");
        self.queue.locked().push_back((job.clone(), work));
        self.ensure_workers();
        self.wake.notify_one();
        job
    }

    /// List a job for a worker near the data to claim (`spec.location`
    /// says which storage it needs, `spec.task` what to do).
    pub fn submit_remote(&self, spec: JobSpec) -> Arc<Job> {
        let at = spec.location.clone().unwrap_or_default();
        let tag = Tag::of_spec(&spec);
        let live = self
            .live_worker(&at, tag, &spec.kind, spec.detector.as_deref())
            .is_some();
        let message = if live {
            format!("Waiting for a worker that can reach {at}")
        } else {
            format!(
                "Waiting for a worker that can reach {at} (none has asked for jobs in the last {} minutes)",
                RECENT.as_secs() / 60
            )
        };
        self.new_job(spec, true, &message)
    }

    /// List a job that `worker` has from the start, because a machine is being
    /// started for it alone. It has `starting` to report for the first time;
    /// after that it is like any worker, but nobody else gets the job if it
    /// stops.
    pub fn submit_to(&self, spec: JobSpec, worker: &str, starting: Duration) -> Arc<Job> {
        debug_assert!(spec.location.is_none(), "a job others may claim");
        let job = self.new_job(spec, true, "Starting a machine for it");
        {
            let mut st = job.state.locked();
            st.state = "running";
            st.started = Some(Instant::now());
            st.worker = Some(worker.to_owned());
            st.lease = Some(Instant::now() + starting);
            st.attempts = 1;
        }
        self.save_if_first(&job);
        job
    }

    pub fn set_on_finish(&self, f: Arc<dyn Fn(&Job) + Send + Sync>) {
        *self.on_finish.locked() = Some(f);
    }

    fn finished(&self, job: &Job) {
        if !self.save(job) {
            // Somebody else ended it, or has it now.
            return;
        }
        self.tell_finished(job);
    }

    fn tell_finished(&self, job: &Job) {
        let f = self.on_finish.locked().clone();
        if let Some(f) = f {
            f(job);
        }
    }

    /// False if the job is somebody else's by now.
    fn save(&self, job: &Job) -> bool {
        if let Some(e) = &self.everywhere {
            return self.save_shared(e, job, true);
        }
        if let Some(r) = &self.records {
            logged("save a job", wait(r.save_job(&job.row())));
        }
        true
    }

    /// Keep a change to a job that anyone may make at this moment, such as
    /// claiming it. False if someone was first.
    fn save_if_first(&self, job: &Job) -> bool {
        match &self.everywhere {
            Some(e) => self.save_shared(e, job, false),
            None => self.save(job),
        }
    }

    pub fn get(self: &Arc<Self>, id: &str) -> Option<Arc<Job>> {
        self.sweep();
        self.all.locked().iter().find(|j| j.id == id).cloned()
    }

    /// Every job, newest first.
    pub fn list(self: &Arc<Self>) -> Vec<Arc<Job>> {
        self.sweep();
        let mut v = self.all.locked().clone();
        v.reverse();
        v
    }

    /// Jobs queued ahead of `id` (on the server's threads, or for workers
    /// that reach the same location).
    pub fn position(&self, id: &str) -> Option<usize> {
        if let Some(n) = self.queue.locked().iter().position(|(j, _)| j.id == id) {
            return Some(n);
        }
        let all = self.all.locked();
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

    /// How many jobs must end before the queued job `id` can start: 0 for one
    /// that is only starting.
    pub fn ahead(&self, id: &str) -> Option<usize> {
        let queued = self.position(id)?;
        let all = self.all.locked();
        let job = all.iter().find(|j| j.id == id)?;
        if job.remote {
            return Some(queued);
        }
        let running = |j: &&Arc<Job>| j.here && j.state() == "running";
        let busy = all.iter().filter(running).count();
        Some((queued + busy + 1).saturating_sub(self.workers))
    }

    /// Cancel a job, and return it as it is then. A queued job is cancelled
    /// at once; anything running stops at its next check (a worker hears at
    /// its next report, another server within seconds).
    pub fn cancel(&self, job: &Arc<Job>) -> Arc<Job> {
        let mut job = job.clone();
        for _ in 0..10 {
            self.look_at(&job.id);
            if let Some(j) = self.all.locked().iter().find(|j| j.id == job.id) {
                job = j.clone();
            }
            if job.is_finished() {
                break;
            }
            job.cancel();
            let queued = job.state() == "queued";
            if queued {
                finish(&job, Instant::now(), Err(CANCELLED.into()));
            }
            let saved = if job.here {
                self.save(&job)
            } else {
                // Kept, so a restart before the job stops does not forget it.
                self.save_if_first(&job)
            };
            if saved {
                if queued {
                    self.tell_finished(&job);
                }
                break;
            }
        }
        job
    }

    /// Give claims that ran out back to the queue, or fail the job after
    /// [`MAX_ATTEMPTS`] workers stopped answering. Take over the jobs of
    /// other servers that stopped.
    pub fn sweep(self: &Arc<Self>) {
        self.sync();
        if let Some(e) = &self.everywhere
            && self.rebuild.locked().is_some()
        {
            let lost = |j: &&Arc<Job>| {
                let st = j.state.locked();
                !j.remote
                    && !j.here
                    && !is_finished(st.state)
                    && st.lease.is_none_or(|l| l <= Instant::now())
            };
            let lost: Vec<Arc<Job>> = self.all.locked().iter().filter(lost).cloned().collect();
            for job in lost {
                self.take_over(e, &job);
            }
        }
        let now = Instant::now();
        let expired: Vec<Arc<Job>> = self
            .all
            .locked()
            .iter()
            .filter(|j| {
                j.remote && {
                    let st = j.state.locked();
                    st.state == "running" && st.lease.is_some_and(|l| l <= now)
                }
            })
            .cloned()
            .collect();
        for job in expired {
            let (attempts, worker) = {
                let st = job.state.locked();
                (st.attempts, st.worker.clone().unwrap_or_default())
            };
            if job.progress.cancelled() {
                finish(&job, now, Err(CANCELLED.into()));
                if self.save_if_first(&job) {
                    self.tell_finished(&job);
                }
            } else if job.spec.location.is_none() {
                // Its machine was for this job only ([`Self::submit_to`]).
                finish(&job, now, Err(GONE.into()));
                if self.save_if_first(&job) {
                    self.tell_finished(&job);
                }
            } else if attempts >= MAX_ATTEMPTS {
                finish(
                    &job,
                    now,
                    Err(format!(
                        "the worker stopped reporting ({attempts} tries, last {worker})"
                    )),
                );
                if self.save_if_first(&job) {
                    self.tell_finished(&job);
                }
            } else {
                {
                    let mut st = job.state.locked();
                    st.state = "queued";
                    st.worker = None;
                    st.lease = None;
                    if let Some(t) = st.started.take() {
                        st.seconds_before += t.elapsed().as_secs_f64();
                    }
                }
                job.progress.set_done(job.finished_slides().len());
                job.progress.set_message(format!(
                    "Waiting for a worker that can reach {} ({worker} stopped reporting)",
                    job.spec.location.as_deref().unwrap_or("the data")
                ));
                self.save_if_first(&job);
            }
        }
    }

    /// Hand the oldest queued worker job that `worker` can run to it:
    /// one on a slide in one of `locations`, of one of `kinds` (any kind
    /// if empty), and for detection, with one of its `detectors` (any if
    /// empty).
    #[allow(clippy::too_many_arguments)]
    pub fn claim(
        self: &Arc<Self>,
        worker: &str,
        locations: &[String],
        kinds: &[String],
        detectors: &[String],
        device: Option<&str>,
        target: Option<&str>,
    ) -> Option<Arc<Job>> {
        self.saw(SeenWorker {
            name: worker.to_owned(),
            locations: locations.to_vec(),
            kinds: kinds.to_vec(),
            detectors: detectors.to_vec(),
            device: device.map(str::to_owned),
            target: target.map(str::to_owned),
            last_seen: patina_core::time::now_rfc3339().unwrap_or_default(),
            last: now_ms(),
        });
        self.sweep();
        let targets = self.targets();
        let mine = target.and_then(|t| targets.iter().find(|x| x.name == t));
        // With targets listed, a worker that names none (or an unknown one)
        // gets nothing.
        if !targets.is_empty() && mine.is_none() {
            return None;
        }
        let seen = self.workers();
        loop {
            let all = self.all.locked();
            let job = all.iter().find(|j| {
                let Some(loc) = j.spec.location.as_deref() else {
                    return false;
                };
                if crate::governance::may_go(Tag::of_job(j), loc, mine, &targets).is_err() {
                    return false;
                }
                if let Some(t) = mine
                    && (self.better_target(t, &targets, &seen, j))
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
                let mut st = job.state.locked();
                st.state = "running";
                st.started = Some(Instant::now());
                st.worker = Some(worker.to_owned());
                st.lease = Some(Instant::now() + self.lease);
                st.attempts += 1;
            }
            job.progress.set_message(format!("Running on {worker}"));
            let job = job.clone();
            drop(all);
            if self.save_if_first(&job) {
                return Some(job);
            }
            // Another server gave it away, or it was cancelled: the next one.
        }
    }

    /// Remember a worker that asked for jobs.
    fn saw(&self, w: SeenWorker) {
        let put = self.seen.put(WORKERS, &w.name, &w, WORKERS_LAST);
        logged("remember a worker", wait(put));
    }

    /// The running worker job `id`, if `worker` holds it.
    fn held(&self, id: &str, worker: &str) -> Result<Arc<Job>, String> {
        self.look_at(id);
        let found = self.all.locked().iter().find(|j| j.id == id).cloned();
        let job = found.ok_or_else(|| format!("no job {id}"))?;
        let st = job.state.locked();
        if !job.remote || st.state != "running" || st.worker.as_deref() != Some(worker) {
            return Err(not_held(id, worker, st.state));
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
        let now = |w: &mut Option<SeenWorker>| {
            if let Some(w) = w {
                w.last = now_ms();
                w.last_seen = patina_core::time::now_rfc3339().unwrap_or_default();
            }
        };
        let seen = self.seen.change(WORKERS, worker, WORKERS_LAST, now);
        logged("remember a worker", wait(seen));
        job.state.locked().lease = Some(Instant::now() + self.lease);
        job.progress.set_total(total);
        job.progress.set_done(done);
        if let Some(m) = message {
            job.progress.set_message(m);
        }
        if !self.save(&job) {
            return Err(not_held(id, worker, "someone else's"));
        }
        Ok(job.progress.cancelled())
    }

    /// Add what `worker` made of one slide of its batch, and return what
    /// there is by now. The batch got on, so the times it was handed out
    /// before no longer count against it.
    pub fn add_slide(&self, id: &str, worker: &str, slide: Value) -> Result<Vec<Value>, String> {
        let job = self.held(id, worker)?;
        let slides = {
            let mut st = job.state.locked();
            let mut slides = slides_in(&st.result).to_vec();
            slides.retain(|s| s["slide"] != slide["slide"]);
            slides.push(slide);
            st.result = serde_json::json!({ "slides": slides });
            st.lease = Some(Instant::now() + self.lease);
            st.attempts = 1;
            slides
        };
        if job.progress.counts().1 > 1 {
            job.progress.set_done(slides.len());
        }
        if !self.save(&job) {
            return Err(not_held(id, worker, "someone else's"));
        }
        Ok(slides)
    }

    /// Workers heard from in the last day, most recent first.
    pub fn workers(&self) -> Vec<SeenWorker> {
        let mut v: Vec<SeenWorker> = wait(self.seen.all(WORKERS)).unwrap_or_else(|e| {
            log::warn!("could not list the workers: {e}");
            Vec::new()
        });
        v.sort_by_key(|w| std::cmp::Reverse(w.last));
        v
    }

    /// A worker that asked lately ([`RECENT`]) and would take this job
    /// and may have data with this tag.
    pub fn live_worker(
        &self,
        location: &str,
        tag: Tag,
        kind: &str,
        detector: Option<&str>,
    ) -> Option<String> {
        let targets = self.targets();
        self.workers()
            .into_iter()
            .find(|w| {
                w.is_live() && w.takes(location, kind, detector) && {
                    let name = w.target.as_deref();
                    let mine = name.and_then(|t| targets.iter().find(|x| x.name == t));
                    crate::governance::may_go(tag, location, mine, &targets).is_ok()
                }
            })
            .map(|w| w.name)
    }

    /// Set where worker jobs may run (`[[jobs.compute]]`).
    pub fn set_targets(&self, targets: Vec<ComputeTarget>) {
        *self.targets.writing() = targets;
    }

    pub fn targets(&self) -> Vec<ComputeTarget> {
        self.targets.reading().clone()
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
                && b.may_run(loc, Tag::of_job(job))
                && b.overflow_after
                    .is_none_or(|s| job.queued_at.elapsed() < Duration::from_secs(s))
                && seen.iter().any(|w| {
                    w.target.as_deref() == Some(b.name.as_str())
                        && w.is_live()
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
            .locked()
            .iter()
            .filter(|j| {
                j.remote && {
                    let st = j.state.locked();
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
        let t0 = job.state.locked().started.unwrap_or_else(Instant::now);
        finish(&job, t0, result);
        if !self.save(&job) {
            return Err(not_held(id, worker, "someone else's"));
        }
        self.tell_finished(&job);
        Ok(job)
    }

    fn ensure_workers(self: &Arc<Self>) {
        let mut started = self.started.locked();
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

fn not_held(id: &str, worker: &str, is: &str) -> String {
    format!("job {id} is not running on {worker} (it is {is})")
}

/// Put a job in its place in the list, instead of what was known of it.
fn put_in(all: &mut Vec<Arc<Job>>, job: Arc<Job>) {
    match all.iter().position(|j| j.id == job.id) {
        Some(i) => all[i] = job,
        None => {
            let i = all.partition_point(|j| j.seq <= job.seq);
            all.insert(i, job);
        }
    }
}

/// Drop the oldest finished jobs beyond [`KEEP_FINISHED`]. Returns their ids.
fn forget_old(all: &mut Vec<Arc<Job>>) -> Vec<String> {
    let finished = all.iter().filter(|j| j.is_finished()).count();
    let mut drop = finished.saturating_sub(KEEP_FINISHED);
    let mut gone = Vec::new();
    all.retain(|j| {
        let old = drop > 0 && j.is_finished();
        if old {
            drop -= 1;
            gone.push(j.id.clone());
        }
        !old
    });
    gone
}

/// Take jobs until the server is gone.
fn worker(jobs: Weak<Jobs>) {
    loop {
        let next = {
            let Some(j) = jobs.upgrade() else { return };
            let mut q = j.queue.locked();
            if q.is_empty() {
                // Wake now and then to notice the server is gone.
                q = j
                    .wake
                    .wait_timeout(q, Duration::from_secs(2))
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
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
        let mut st = job.state.locked();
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
    let mut st = job.state.locked();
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

/// A change to the kept list that fails is logged, never fatal: the job
/// itself carries on in memory.
fn logged(what: &str, r: patina_core::Result<()>) {
    if let Err(e) = r {
        log::warn!("could not {what}: {e}");
    }
}

/// A few random hex digits, so job ids cannot be guessed in order.
pub(crate) fn short_random() -> String {
    let mut b = [0u8; 4];
    if getrandom::fill(&mut b).is_err() {
        return "0".into();
    }
    b.iter().map(|x| format!("{x:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_machine_that_never_reports_loses_its_job_for_good() {
        let jobs = Arc::new(Jobs::new(1));
        let spec = || JobSpec {
            kind: "detect".into(),
            ..Default::default()
        };
        let lost = jobs.submit_to(spec(), "cloud/x", Duration::ZERO);
        let kept = jobs.submit_to(spec(), "cloud/x", Duration::from_secs(60));
        assert!(!jobs.report(&kept.id, "cloud/x", 1, 2, None).unwrap());
        let s = jobs.get(&lost.id).unwrap().status();
        assert_eq!(
            (s.state.as_str(), s.error.as_deref()),
            ("failed", Some(GONE))
        );
        assert!(jobs.report(&lost.id, "cloud/x", 1, 2, None).is_err());
        assert_eq!(jobs.get(&kept.id).unwrap().status().state, "running");
        // No worker is given either, whatever it says it reaches.
        assert!(
            jobs.claim("w", &[String::new()], &[], &[], None, None)
                .is_none()
        );
    }

    fn outcome(job: &Job) -> JobStatus {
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
        let s = outcome(&a);
        assert_eq!(s.state, "done");
        assert_eq!(s.result["objects"], 3);
        assert_eq!((s.done, s.total), (2, 2));
        let s = outcome(&b);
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
        assert_eq!(outcome(&running).state, "cancelled");
        assert_eq!(outcome(&queued).state, "cancelled");
    }

    #[test]
    fn a_panic_fails_the_job() {
        let jobs = Arc::new(Jobs::new(1));
        let j = jobs.submit(JobSpec::default(), Box::new(|_| panic!("boom")));
        let s = outcome(&j);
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
            outcome(&done);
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
        let again = outcome(&jobs.get(&local).unwrap());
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
    fn says_whether_another_job_is_in_the_way() {
        let jobs = Arc::new(Jobs::new(1));
        let (go, wait) = std::sync::mpsc::channel::<()>();
        let mut spec = remote_spec("archive");
        spec.location = None;
        let first = jobs.submit(
            spec.clone(),
            Box::new(move |_| {
                wait.recv().ok();
                Ok(Value::Null)
            }),
        );
        while first.status().state != "running" {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(jobs.ahead(&first.id), None, "it runs");
        let second = jobs.submit(spec.clone(), Box::new(|_| Ok(Value::Null)));
        let third = jobs.submit(spec, Box::new(|_| Ok(Value::Null)));
        assert_eq!(jobs.position(&second.id), Some(0));
        assert_eq!(jobs.ahead(&second.id), Some(1));
        assert_eq!(jobs.ahead(&third.id), Some(2));
        go.send(()).unwrap();
        // For a worker: only those queued before it.
        let a = jobs.submit_remote(remote_spec("archive"));
        let b = jobs.submit_remote(remote_spec("archive"));
        assert_eq!((jobs.ahead(&a.id), jobs.ahead(&b.id)), (Some(0), Some(1)));
    }

    #[test]
    fn workers_claim_report_and_finish() {
        let jobs = Arc::new(Jobs::new(1));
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
            let jobs = Arc::new(Jobs::open(1, &db).unwrap());
            let a = jobs.submit_remote(remote_spec("archive"));
            let b = jobs.submit_remote(remote_spec("archive"));
            jobs.claim("w1", &["archive".into()], &[], &[], None, None)
                .unwrap();
            jobs.claim("w1", &["archive".into()], &[], &[], None, None)
                .unwrap();
            jobs.cancel(&a);
            (a.id.clone(), b.id.clone())
        };
        let jobs = Arc::new(Jobs::open(1, &db).unwrap());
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
        let jobs = Arc::new(Jobs::new(1).with_lease(Duration::from_millis(50)));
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
        let jobs = Arc::new(Jobs::new(1));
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
        let tag = Tag::of_location("hosp");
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
        assert_eq!(jobs.live_worker("hosp", tag, "detect", None), None);
        let got = jobs
            .claim("h1", &all, &[], &[], None, Some("cluster"))
            .unwrap();
        assert_eq!(got.id, hosp.id);
        assert_eq!(
            jobs.live_worker("hosp", tag, "detect", None).as_deref(),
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

    /// Servers on one list, whose claims last `lease`.
    fn servers<const N: usize>(lease: Duration) -> [Arc<Jobs>; N] {
        use crate::docs::{Docs, Folder, memory::Memory};
        let docs = Docs::new(Memory::default(), Folder::new(Path::new("/nowhere")));
        [(); N].map(|()| {
            let d = docs.another_server();
            let seen = ShortTerm::shared(d.clone());
            let jobs = Jobs::with_records(1, Arc::new(d), seen).unwrap();
            Arc::new(jobs.with_lease(lease))
        })
    }

    fn state(jobs: &Arc<Jobs>, id: &str) -> String {
        jobs.get(id).unwrap().status().state
    }

    fn claim(jobs: &Arc<Jobs>, worker: &str) -> Option<Arc<Job>> {
        jobs.claim(worker, &["archive".into()], &[], &[], None, None)
    }

    #[test]
    fn a_worker_may_ask_another_server_each_time() {
        let [a, b, c] = servers(LEASE);
        let job = a.submit_remote(remote_spec("archive")).id.clone();
        assert_eq!(state(&b, &job), "queued");
        assert_eq!(b.position(&job), Some(0));
        assert_eq!(claim(&b, "w1").unwrap().id, job);
        assert_eq!(
            a.live_worker("archive", Tag::of_location("archive"), "detect", None)
                .as_deref(),
            Some("w1")
        );
        assert_eq!(state(&c, &job), "running");
        assert_eq!(c.running_on("w1"), 1);
        assert!(claim(&c, "w2").is_none());
        assert!(c.report(&job, "w2", 1, 4, None).is_err());
        assert!(!c.report(&job, "w1", 1, 4, Some("Tiles".into())).unwrap());
        assert_eq!(a.get(&job).unwrap().status().message, "Tiles");
        // Cancelled on one, heard through another.
        a.cancel(&a.get(&job).unwrap());
        assert_eq!(state(&b, &job), "cancelling");
        assert!(b.report(&job, "w1", 2, 4, None).unwrap());
        b.complete(&job, "w1", Err(CANCELLED.into())).unwrap();
        assert!(c.complete(&job, "w1", Ok(Value::Null)).is_err());
        for s in [&a, &b, &c] {
            assert_eq!(state(s, &job), "cancelled");
        }
        // Numbers go on, and the list is in the same order everywhere.
        let more: Vec<String> = [&c, &a, &b, &a]
            .map(|s| s.submit_remote(remote_spec("archive")).id.clone())
            .into();
        for s in [&a, &b, &c] {
            let ids: Vec<String> = s.list().iter().rev().map(|j| j.id.clone()).collect();
            assert_eq!(ids[1..], more[..]);
        }
    }

    #[test]
    fn a_job_goes_to_one_worker_and_ends_once() {
        let all: [_; 3] = servers(LEASE);
        let ended = Arc::new(AtomicU64::new(0));
        for s in &all {
            let ended = ended.clone();
            s.set_on_finish(Arc::new(move |_| {
                ended.fetch_add(1, Ordering::Relaxed);
            }));
        }
        for _ in 0..6 {
            all[0].submit_remote(remote_spec("archive"));
        }
        let got = Mutex::new(Vec::new());
        std::thread::scope(|scope| {
            for i in 0..12 {
                let (all, got) = (&all, &got);
                scope.spawn(move || {
                    let w = format!("w{i}");
                    if let Some(j) = claim(&all[i % 3], &w) {
                        got.locked().push(j.id.clone());
                        // Said twice at once, through two servers.
                        let ok = std::thread::scope(|scope| {
                            let tell = |s: usize| {
                                let (jobs, id, w) = (&all[s % 3], &j.id, &w);
                                scope.spawn(move || jobs.complete(id, w, Ok(Value::Null)).is_ok())
                            };
                            let two = [tell(i), tell(i + 1)];
                            two.map(|t| t.join().unwrap())
                        });
                        assert_eq!(ok.iter().filter(|o| **o).count(), 1);
                    }
                });
            }
        });
        let mut got = got.into_inner().unwrap();
        got.sort();
        got.dedup();
        assert_eq!(got.len(), 6);
        assert_eq!(ended.load(Ordering::Relaxed), 6);
    }

    /// Runs until it is cancelled.
    fn endless() -> Work {
        Box::new(|p| {
            while !p.cancelled() {
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(CANCELLED.into())
        })
    }

    fn until(what: &str, mut ok: impl FnMut() -> bool) {
        for _ in 0..3000 {
            if ok() {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("not within 30 s: {what}");
    }

    #[test]
    fn a_servers_own_job_is_seen_and_cancelled_through_another() {
        let [a, b] = servers(Duration::from_secs(1));
        for s in [&a, &b] {
            s.resume(|_| None);
        }
        let job = a.submit(JobSpec::default(), endless());
        until("running", || state(&b, &job.id) == "running");
        job.progress.set_message("Half way");
        until("its progress", || {
            b.get(&job.id).unwrap().status().message == "Half way"
        });
        // It is kept for longer than a claim lasts.
        std::thread::sleep(Duration::from_millis(1500));
        assert_eq!(state(&b, &job.id), "running");
        b.cancel(&b.get(&job.id).unwrap());
        assert_eq!(outcome(&job).state, "cancelled");
        until("its end", || state(&b, &job.id) == "cancelled");
    }

    #[test]
    fn a_job_of_a_server_that_stopped_is_taken_over() {
        let [a, b, c] = servers(Duration::from_millis(300));
        // `a` never says how its jobs get on, as if it had stopped.
        let again = a.submit(remote_spec("x"), endless());
        let other = JobSpec {
            kind: "publish".into(),
            ..Default::default()
        };
        let other = a.submit(other, endless());
        for s in [&b, &c] {
            s.resume(|j| {
                (j.spec.kind == "detect")
                    .then(|| Box::new(|_: &Progress| Ok(serde_json::json!({ "again": 1 }))) as Work)
            });
        }
        until("done by another", || state(&c, &again.id) == "done");
        assert_eq!(c.get(&again.id).unwrap().status().result["again"], 1);
        until("given up", || state(&b, &other.id) == "failed");
        let said = b.get(&other.id).unwrap().status().error;
        assert_eq!(said.as_deref(), Some(INTERRUPTED));
        // The first server comes back to find that it lost them.
        a.say_how_they_get_on();
        until("stopped", || again.is_finished());
        assert_eq!(state(&a, &again.id), "done");
    }
}
