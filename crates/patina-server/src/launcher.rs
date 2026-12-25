//! Launchers: how a worker runs the jobs it claims somewhere other than in
//! its own process, on a batch system next to the data.
//!
//! Every backend shares one shape. The worker claims a job from the server
//! as any worker does, hands it to a [`Launcher`] (Slurm's `sbatch`, a
//! child process, and later Cloud Run, Cloud Batch, AWS Batch, Azure,
//! Kubernetes or GA4GH TES), and watches it with [`drive`]:
//!
//! - while the backend holds the job in its queue, the worker reports for
//!   it, so the claim on the server does not run out, and cancels it on the
//!   backend when someone cancels the Patina job;
//! - once it runs, the job reports for itself (it runs `patina-server
//!   worker exec`, which reads the slide, sends the results and says when
//!   it failed);
//! - a job that ends without sending results fails the Patina job, with
//!   what the backend says about it (the end of its log).
//!
//! A launcher never puts the API token in a file or on a command line: it
//! gets it in [`Launcher::submit`] and passes it to the job through the
//! job's environment, as the backend allows (sbatch passes the submitting
//! environment on; a cloud backend reads it from its secret store).
//!
//! To add a backend, implement [`Launcher`] and call [`drive`] with it; the
//! conformance tests in `tests/launchers.rs` say whether it behaves.
//! `docs/compute.md` describes the contract for people writing one.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::worker::{Client, WorkerOptions};

/// A claimed job, ready to hand to a backend.
#[derive(Debug, Clone)]
pub struct Run {
    /// The Patina job's id (letters, digits and `-` only).
    pub id: String,
    /// What `patina-server worker exec` needs to run it, never the token:
    /// `server`, `name` (the worker's), `ca_cert`, `device` and `job` (as
    /// the server handed it out). A launcher adds what the job needs to
    /// find on its side, such as `storage` and `models`.
    pub details: Value,
}

/// What a backend says about a job it was given.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    /// Waiting to start: the worker keeps the claim alive for it.
    Queued,
    /// Running: the job reports for itself.
    Running,
    /// Ended, having sent its results or said it failed.
    Done,
    /// Ended without sending anything; why, for the Patina job's error.
    Failed(String),
}

/// One backend that runs claimed jobs.
pub trait Launcher {
    /// What messages call the backend: `"Slurm"`.
    fn backend(&self) -> &str;
    /// Jobs given to the backend at once.
    fn max_jobs(&self) -> usize;
    /// Start `run`, passing `token` to it only through its environment.
    /// Returns the backend's own id for the job.
    fn submit(&mut self, run: &Run, token: &str) -> Result<String, String>;
    /// Where the job `handle` is now.
    fn poll(&mut self, run: &Run, handle: &str) -> State;
    /// Stop it (called while it is [`State::Queued`]; a running job sees
    /// the cancel itself when it next reports).
    fn cancel(&mut self, run: &Run, handle: &str);
}

/// A job handed to a launcher.
struct Live {
    run: Run,
    handle: String,
    /// Seen running: it reports for itself from then on.
    started: bool,
}

/// Claim jobs and hand them to `launcher` until `stop` is set (with
/// `once`: one job, waited for).
pub fn drive(
    opts: &WorkerOptions,
    launcher: &mut dyn Launcher,
    locations: &[String],
    detectors: &[String],
    stop: &AtomicBool,
) -> Result<(), String> {
    let client = Client::new(&opts.server, &opts.token, opts.ca_cert.as_deref())?;
    let backend = launcher.backend().to_owned();
    let mut live: Vec<Live> = Vec::new();
    let mut claimed = 0usize;
    while !stop.load(Ordering::Relaxed) {
        if live.len() < launcher.max_jobs().max(1) && !(opts.once && claimed > 0) {
            let got = client.post_json(
                "/api/v1/worker/claim",
                &opts.claim_body(locations, detectors),
            )?;
            let job = &got["job"];
            if !job.is_null() {
                claimed += 1;
                let id = job["id"].as_str().unwrap_or_default().to_owned();
                if !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') || id.is_empty() {
                    fail(
                        &client,
                        &opts.name,
                        &id,
                        &format!("unexpected job id {id:?}"),
                    );
                    continue;
                }
                let run = Run {
                    id: id.clone(),
                    details: json!({
                        "server": opts.server,
                        "name": opts.name,
                        "ca_cert": opts.ca_cert,
                        "device": opts.device,
                        "target": opts.target,
                        "job": job,
                    }),
                };
                match launcher.submit(&run, &opts.token) {
                    Ok(handle) => {
                        log::info!("job {id}: {backend} job {handle}");
                        report(&client, &opts.name, &id, &queued(&backend, &handle));
                        live.push(Live {
                            run,
                            handle,
                            started: false,
                        });
                    }
                    Err(e) => fail(
                        &client,
                        &opts.name,
                        &id,
                        &format!("could not submit it to {backend}: {e}"),
                    ),
                }
                // Ask again at once while there may be more.
                continue;
            } else if opts.once && claimed == 0 && live.is_empty() {
                return Ok(());
            }
        }
        live.retain_mut(|l| watch(&client, opts, launcher, &backend, l));
        if opts.once && claimed > 0 && live.is_empty() {
            return Ok(());
        }
        std::thread::sleep(opts.poll);
    }
    Ok(())
}

fn queued(backend: &str, handle: &str) -> String {
    format!("Waiting in the {backend} queue as job {handle}")
}

/// Look at a job given to the backend; `false` once nothing more is to be
/// done.
fn watch(
    client: &Client,
    opts: &WorkerOptions,
    launcher: &mut dyn Launcher,
    backend: &str,
    l: &mut Live,
) -> bool {
    match launcher.poll(&l.run, &l.handle) {
        State::Done => {
            log::info!("job {}: {backend} job {} finished", l.run.id, l.handle);
            false
        }
        State::Queued if !l.started => {
            if report(client, &opts.name, &l.run.id, &queued(backend, &l.handle)) {
                launcher.cancel(&l.run, &l.handle);
                fail(
                    client,
                    &opts.name,
                    &l.run.id,
                    patina_core::analysis::CANCELLED,
                );
                return false;
            }
            true
        }
        State::Queued => true,
        State::Running => {
            l.started = true;
            true
        }
        State::Failed(why) => {
            fail(
                client,
                &opts.name,
                &l.run.id,
                &format!(
                    "{backend} job {} ended without sending results: {why}",
                    l.handle
                ),
            );
            false
        }
    }
}

/// Report for a queued job; returns whether to cancel it.
fn report(client: &Client, name: &str, id: &str, message: &str) -> bool {
    match client.post_json(
        &format!("/api/v1/worker/jobs/{id}/report"),
        &json!({ "name": name, "done": 0, "total": 0, "message": message }),
    ) {
        Ok(r) => r["cancel"] == true,
        Err(e) => {
            log::warn!("job {id}: report: {e}");
            false
        }
    }
}

pub(crate) fn fail(client: &Client, name: &str, id: &str, error: &str) {
    if let Err(e) = client.post_json(
        &format!("/api/v1/worker/jobs/{id}/fail"),
        &json!({ "name": name, "error": error }),
    ) {
        log::warn!("job {id}: could not say it failed: {e}");
    }
}

// ---------------------------------------------------------------------
// The spool folder that the file-based launchers share.

/// How a worker hands jobs to a backend that shares a folder with it
/// (`--slurm` and `--processes`).
#[derive(Debug, Clone)]
pub struct LaunchOptions {
    /// A command the job runs inside, such as `apptainer exec --nv x.sif`.
    pub wrap_with: Vec<String>,
    /// A folder the job also sees: each job's details and log.
    pub spool: PathBuf,
    /// Jobs given to the backend at once.
    pub max_jobs: usize,
    /// The `patina-server` the job runs.
    pub exe: PathBuf,
    /// The storage locations file, as the job sees it.
    pub storage: PathBuf,
    /// The models folder, as the job sees it.
    pub models: Option<PathBuf>,
    /// How long one backend job goes on taking Patina jobs, counted from its
    /// start; without it, each does one.
    pub stay: Option<Duration>,
}

impl LaunchOptions {
    /// Write the job's details where the job will look, and return the
    /// file. Readable by its owner only, and never with the token in it.
    pub fn write(&self, run: &Run) -> Result<PathBuf, String> {
        std::fs::create_dir_all(&self.spool)
            .map_err(|e| format!("{}: {e}", self.spool.display()))?;
        let file = self.spool.join(format!("{}.json", run.id));
        let mut details = run.details.clone();
        if let Some(o) = details.as_object_mut() {
            o.insert("storage".into(), json!(self.storage));
            o.insert("models".into(), json!(self.models));
            o.insert("stay_seconds".into(), json!(self.stay.map(|s| s.as_secs())));
        }
        write_private(&file, details.to_string().as_bytes())?;
        let _ = std::fs::remove_file(done_file(&file));
        Ok(file)
    }

    /// The job's command line: `[wrap...] patina-server worker exec FILE`.
    pub fn command(&self, file: &Path) -> Vec<String> {
        let mut c = self.wrap_with.clone();
        c.push(self.exe.display().to_string());
        c.extend(["worker".into(), "exec".into()]);
        c.push(file.display().to_string());
        c
    }

    pub fn log_file(&self, run: &Run) -> PathBuf {
        self.spool.join(format!("{}.log", run.id))
    }

    pub fn details_file(&self, run: &Run) -> PathBuf {
        self.spool.join(format!("{}.json", run.id))
    }

    /// Whether the job wrote its marker on the way out.
    pub fn finished(&self, run: &Run) -> bool {
        done_file(&self.details_file(run)).exists()
    }

    /// The last lines of the job's log, joined with ` / `.
    pub fn log_tail(&self, run: &Run, lines: usize) -> String {
        let log = std::fs::read_to_string(self.log_file(run)).unwrap_or_default();
        let mut tail: Vec<&str> = log.lines().rev().take(lines).collect();
        tail.reverse();
        tail.join(" / ")
    }
}

pub(crate) fn done_file(file: &Path) -> PathBuf {
    file.with_extension("done")
}

pub(crate) fn write_private(path: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    o.open(path)
        .and_then(|mut f| f.write_all(bytes))
        .map_err(|e| format!("{}: {e}", path.display()))
}

// ---------------------------------------------------------------------
// Child processes: the simplest launcher, and the reference one.

/// Runs each job as a child process on this computer (`worker
/// --processes`): `patina-server worker exec`, wrapped in a container
/// command if one is given (`--wrap-with "docker run --rm --gpus all ..."`).
/// Several jobs run at once, each in its own process.
pub struct Processes {
    pub opts: LaunchOptions,
    children: HashMap<String, Child>,
}

impl Processes {
    pub fn new(opts: LaunchOptions) -> Self {
        Self {
            opts,
            children: HashMap::new(),
        }
    }
}

impl Launcher for Processes {
    fn backend(&self) -> &str {
        "process"
    }

    fn max_jobs(&self) -> usize {
        self.opts.max_jobs
    }

    fn submit(&mut self, run: &Run, token: &str) -> Result<String, String> {
        let file = self.opts.write(run)?;
        let cmd = self.opts.command(&file);
        let log = std::fs::File::create(self.opts.log_file(run))
            .map_err(|e| format!("{}: {e}", self.opts.log_file(run).display()))?;
        let child = Command::new(&cmd[0])
            .args(&cmd[1..])
            .env("PATINA_TOKEN", token)
            .stdin(Stdio::null())
            .stdout(log.try_clone().map_err(|e| e.to_string())?)
            .stderr(log)
            .spawn()
            .map_err(|e| format!("{}: {e}", cmd[0]))?;
        let pid = child.id().to_string();
        self.children.insert(run.id.clone(), child);
        Ok(pid)
    }

    fn poll(&mut self, run: &Run, _handle: &str) -> State {
        let Some(child) = self.children.get_mut(&run.id) else {
            return State::Failed("the worker lost track of its process".into());
        };
        match child.try_wait() {
            Ok(None) => State::Running,
            Ok(Some(status)) => {
                self.children.remove(&run.id);
                if self.opts.finished(run) {
                    State::Done
                } else {
                    let tail = self.opts.log_tail(run, 5);
                    State::Failed(if tail.is_empty() {
                        format!("it exited ({status}) with no output")
                    } else {
                        tail
                    })
                }
            }
            Err(e) => State::Failed(e.to_string()),
        }
    }

    fn cancel(&mut self, run: &Run, _handle: &str) {
        if let Some(mut c) = self.children.remove(&run.id) {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

// ---------------------------------------------------------------------
// Running a job a launcher started.

/// `patina-server worker exec FILE`: run one job a launcher handed over,
/// from the details file it wrote.
pub fn exec_file(file: &Path) -> Result<(), String> {
    let text = std::fs::read_to_string(file).map_err(|e| format!("{}: {e}", file.display()))?;
    let d: Value = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", file.display()))?;
    let outcome = exec(&d);
    write_private(&done_file(file), b"")?;
    outcome
}

/// `patina-server worker exec --job ID`: run one job a launcher claimed,
/// with nothing but the environment to go on, as a cloud batch job has:
/// `PATINA_SERVER`, `PATINA_TOKEN`, `PATINA_WORKER_NAME` (the launching
/// worker's `--name`), `PATINA_STORAGE` (a storage locations file) or
/// `PATINA_STORAGE_TOML` (its text), and optionally `PATINA_MODELS`,
/// `PATINA_DEVICE` and `PATINA_CA_CERT`. The job itself comes from the
/// server, which hands it out only to the worker that claimed it.
pub fn exec_job(id: &str) -> Result<(), String> {
    let var = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
    let server = var("PATINA_SERVER").ok_or("PATINA_SERVER is not set")?;
    let name = var("PATINA_WORKER_NAME").ok_or("PATINA_WORKER_NAME is not set")?;
    let token = var("PATINA_TOKEN").ok_or("PATINA_TOKEN is not set in the job's environment")?;
    let ca = var("PATINA_CA_CERT");
    let client = Client::new(&server, &token, ca.as_deref().map(Path::new))?;
    let got = client.get_json(&format!(
        "/api/v1/worker/jobs/{}?name={}",
        crate::worker::urlencode(id),
        crate::worker::urlencode(&name)
    ))?;
    let storage = match (var("PATINA_STORAGE"), var("PATINA_STORAGE_TOML")) {
        (Some(f), _) => json!({ "file": f }),
        (None, Some(t)) => json!({ "toml": t }),
        // Enough for a slide streamed from a public address.
        (None, None) if got["job"]["location"].is_null() => json!({ "toml": "" }),
        (None, None) => {
            let e = "neither PATINA_STORAGE nor PATINA_STORAGE_TOML is set".to_owned();
            fail(&client, &name, id, &e);
            return Err(e);
        }
    };
    exec(&json!({
        "server": server,
        "name": name,
        "ca_cert": ca,
        "device": var("PATINA_DEVICE"),
        "storage": storage,
        "models": Value::Null,
        "job": got["job"],
    }))
}

/// Run one job from its details, report it, and send its results; then take
/// more of the server's jobs while there is time for them (`stay_seconds`).
fn exec(d: &Value) -> Result<(), String> {
    let began = Instant::now();
    let token = std::env::var("PATINA_TOKEN")
        .map_err(|_| "PATINA_TOKEN is not set in the job's environment".to_owned())?;
    let server = d["server"].as_str().ok_or("no server")?;
    let name = d["name"].as_str().ok_or("no worker name")?;
    let ca = d["ca_cert"].as_str().map(PathBuf::from);
    let client = Client::new(server, &token, ca.as_deref())?;
    let said = |job: &Value, result: Result<String, String>| {
        let id = job["id"].as_str().unwrap_or_default();
        match result {
            Ok(what) => {
                println!("job {id}: {what}");
                Ok(())
            }
            Err(e) => {
                eprintln!("job {id}: {e}");
                fail(&client, name, id, &e);
                Err(e)
            }
        }
    };
    let ready = (|| {
        if let Some(dev) = d["device"].as_str() {
            patina_analysis::device::choose(dev)?;
        }
        let locations = match &d["storage"] {
            Value::String(f) => patina_slide::locations::load_file(Path::new(f)),
            v if v["file"].is_string() => {
                patina_slide::locations::load_file(Path::new(v["file"].as_str().unwrap_or("")))
            }
            v if v["toml"].is_string() => {
                patina_slide::locations::parse(v["toml"].as_str().unwrap_or(""))
            }
            _ => return Err("no storage locations".to_owned()),
        }
        .map_err(|e| e.to_string())?;
        patina_slide::locations::set(locations);
        let mut dirs = Vec::new();
        if let Some(v) = std::env::var_os("PATINA_MODELS") {
            dirs.extend(std::env::split_paths(&v).filter(|p| !p.as_os_str().is_empty()));
        }
        if let Some(m) = d["models"].as_str() {
            dirs.push(PathBuf::from(m));
        }
        let detectors = patina_analysis::detectors_in(&dirs);
        Ok((detectors, dirs))
    })();
    let (detectors, models) = match ready {
        Ok(r) => r,
        Err(e) => return said(&d["job"], Err(e)),
    };
    let run = |job: &Value| {
        let result = crate::worker::run_job(&client, name, job, &detectors, &models);
        said(job, result)
    };
    run(&d["job"])?;
    let Some(stay) = d["stay_seconds"].as_u64().map(Duration::from_secs) else {
        return Ok(());
    };
    let ask = crate::worker::ask(
        name,
        &patina_analysis::device::describe(),
        d["target"].as_str(),
        &crate::worker::locations_here(),
        &crate::worker::detectors_here(&detectors, &models),
    );
    // Only start what there is time for, going by the longest so far. With
    // nothing to do, or after a failure, give the machine back.
    let mut longest = began.elapsed();
    while began.elapsed() + longest < stay {
        let got = client.post_json("/api/v1/worker/claim", &ask)?;
        if got["job"].is_null() {
            break;
        }
        let start = Instant::now();
        run(&got["job"])?;
        longest = longest.max(start.elapsed());
    }
    Ok(())
}
