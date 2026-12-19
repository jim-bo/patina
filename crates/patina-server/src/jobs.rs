//! Background jobs: work that takes longer than a request, such as cell
//! detection over a whole slide, run on the server's own threads with
//! progress and cancel.
//!
//! A job is queued when a request starts it and runs on one of a few
//! worker threads (`Config::analysis_workers`, default one, since each job
//! already uses every core). Clients poll `GET /api/v1/jobs/{id}`; nothing
//! depends on the client staying connected, so a browser tab can close
//! and the results still land in the project. Jobs live in memory: a
//! restart forgets them (the audit log keeps what ran).

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::time::{Duration, Instant};

use patina_core::analysis::CANCELLED;
use patina_core::{JobStatus, Progress, Region};
use serde_json::Value;

/// Finished jobs kept for status queries; older ones are forgotten.
pub const KEEP_FINISHED: usize = 500;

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
}

struct State {
    state: &'static str,
    started: Option<Instant>,
    seconds: f64,
    finished: Option<String>,
    result: Value,
    error: Option<String>,
}

/// One job: what it is, its progress and its outcome.
pub struct Job {
    pub id: String,
    pub spec: JobSpec,
    pub created: String,
    pub progress: Arc<Progress>,
    state: Mutex<State>,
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
                (false, Some(t)) => t.elapsed().as_secs_f64(),
                _ => st.seconds,
            },
            result: st.result.clone(),
            error: st.error.clone(),
        }
    }

    pub fn is_finished(&self) -> bool {
        matches!(
            self.state.lock().expect("job state").state,
            "done" | "failed" | "cancelled"
        )
    }

    /// Ask the job to stop. A queued job never starts; a running one
    /// stops at its next check.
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
    /// Called with each job as it finishes (the server records it in the
    /// audit log).
    #[allow(clippy::type_complexity)]
    on_finish: Mutex<Option<Arc<dyn Fn(&Job) + Send + Sync>>>,
}

impl Jobs {
    pub fn new(workers: usize) -> Self {
        Self {
            workers: workers.max(1),
            started: Mutex::new(0),
            all: Mutex::new(Vec::new()),
            queue: Mutex::new(VecDeque::new()),
            wake: Condvar::new(),
            next: AtomicU64::new(1),
            on_finish: Mutex::new(None),
        }
    }

    /// Queue `work`. Returns the job, already listed.
    pub fn submit(self: &Arc<Self>, spec: JobSpec, work: Work) -> Arc<Job> {
        let n = self.next.fetch_add(1, Ordering::Relaxed);
        let job = Arc::new(Job {
            id: format!("j{n}-{}", short_random()),
            spec,
            created: patina_core::time::now_rfc3339().unwrap_or_default(),
            progress: Arc::new(Progress::new()),
            state: Mutex::new(State {
                state: "queued",
                started: None,
                seconds: 0.0,
                finished: None,
                result: Value::Null,
                error: None,
            }),
        });
        {
            let mut all = self.all.lock().expect("jobs");
            all.push(job.clone());
            // Forget the oldest finished jobs beyond the limit.
            let finished = all.iter().filter(|j| j.is_finished()).count();
            if finished > KEEP_FINISHED {
                let mut drop = finished - KEEP_FINISHED;
                all.retain(|j| {
                    if drop > 0 && j.is_finished() {
                        drop -= 1;
                        false
                    } else {
                        true
                    }
                });
            }
        }
        self.queue
            .lock()
            .expect("job queue")
            .push_back((job.clone(), work));
        self.ensure_workers();
        self.wake.notify_one();
        job
    }

    pub fn set_on_finish(&self, f: Arc<dyn Fn(&Job) + Send + Sync>) {
        *self.on_finish.lock().expect("on_finish") = Some(f);
    }

    pub fn get(&self, id: &str) -> Option<Arc<Job>> {
        self.all
            .lock()
            .expect("jobs")
            .iter()
            .find(|j| j.id == id)
            .cloned()
    }

    /// Every job, newest first.
    pub fn list(&self) -> Vec<Arc<Job>> {
        let mut v = self.all.lock().expect("jobs").clone();
        v.reverse();
        v
    }

    /// Jobs queued ahead of `id`.
    pub fn position(&self, id: &str) -> Option<usize> {
        self.queue
            .lock()
            .expect("job queue")
            .iter()
            .position(|(j, _)| j.id == id)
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
        run(&job, work);
        if let Some(j) = jobs.upgrade() {
            let f = j.on_finish.lock().expect("on_finish").clone();
            if let Some(f) = f {
                f(&job);
            }
        }
    }
}

fn run(job: &Job, work: Work) {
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
    st.seconds = st.started.map_or(0.0, |_| t0.elapsed().as_secs_f64());
    st.finished = patina_core::time::now_rfc3339();
    match result {
        Ok(v) => {
            st.state = "done";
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
}
