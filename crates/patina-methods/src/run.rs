//! Running a method's command: its job folder, progress, Cancel and time
//! limit.

use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use patina_core::phi_standing::PhiStanding;
use serde::Serialize;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::manifest::{Modality, Scope, hex};
use crate::results::{self, Results};
use crate::{Consent, Method, cleared};

/// How long a command has after being asked to stop.
const GRACE: Duration = Duration::from_secs(5);
/// How much of what it printed is kept for an error message.
const LOG_BYTES: usize = 8 << 10;
/// A line longer than this is cut into pieces, so memory stays bounded.
const LINE_BYTES: u64 = 64 << 10;

/// The slide a method is to read. No name, case or key-values: a method gets
/// what it needs to read the pixels and nothing about the patient.
#[derive(Debug, Clone, Serialize)]
pub struct SlideInput {
    /// The slide's file, or a DICOM slide's folder, on this computer.
    pub path: PathBuf,
    pub modality: Modality,
    /// Size at full resolution, in pixels.
    pub width: u64,
    pub height: u64,
    pub um_per_px: Option<f64>,
    pub channels: Vec<String>,
}

/// What to run a method on.
#[derive(Debug, Clone)]
pub struct Request {
    pub slide: SlideInput,
    /// Where the slide stands with patient details, from the project it is
    /// in. A slide in no project is `NotChecked`.
    pub standing: PhiStanding,
    /// The outlined area, in full-size pixels. Needed by a method that works
    /// on an area.
    pub roi: Option<Vec<[f64; 2]>>,
    pub params: Map<String, Value>,
    /// GeoJSON of the outlines in the classes the method asks for.
    pub annotations: Option<Value>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Progress {
    pub done: f64,
    /// 0 until the method says how much there is to do.
    pub total: f64,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Failure {
    Cancelled,
    /// Why, for the person who started it.
    Failed(String),
}

const GO: u8 = 0;
const CANCEL: u8 = 1;
/// Stop without the time to tidy up: Patina is closing.
const KILL: u8 = 2;

/// A running method. Dropping it stops the command.
pub struct Run {
    stop: Arc<AtomicU8>,
    progress: Arc<Mutex<Progress>>,
    outcome: mpsc::Receiver<Result<Results, Failure>>,
    thread: Option<JoinHandle<()>>,
}

impl Run {
    /// Checks everything and starts the command. An error means nothing ran.
    pub fn start(method: &Method, consent: &Consent, request: Request) -> Result<Self, String> {
        // The files may have changed since the list was shown.
        let method = Method::load(&method.dir)?;
        consent.check(&method)?;
        cleared(request.standing)?;
        let params = Value::Object(method.params(&request.params)?);
        let slide = &request.slide;
        if !method.modalities.contains(&slide.modality) {
            return Err(format!("{} doesn't read this kind of image.", method.name));
        }
        if !slide.path.is_absolute() || !slide.path.exists() {
            return Err(
                "Outside methods read the slide's file, and this slide has none on this computer."
                    .into(),
            );
        }
        let roi = match method.scope {
            Scope::Roi => match request.roi {
                Some(r) if r.len() >= 3 => Some(r),
                _ => return Err(format!("{} needs an outlined area.", method.name)),
            },
            Scope::Slide => None,
        };
        let job = job_folder(&method, slide, &roi, &params, request.annotations.as_ref())
            .map_err(|e| format!("Couldn't prepare the job folder: {e}"))?;
        let mut child = command(&method, job.path())
            .spawn()
            .map_err(|e| spawn_error(&method, &e))?;

        let progress = Arc::new(Mutex::new(Progress::default()));
        let said = Arc::new(Mutex::new(Said::default()));
        let readers = [
            child.stdout.take().map(|out| {
                let (progress, said) = (progress.clone(), said.clone());
                std::thread::spawn(move || {
                    lines(out, |line| match update(line) {
                        Some(Update::Progress(p)) => *lock(&progress) = p,
                        Some(Update::Error(e)) => lock(&said).error = Some(e),
                        None => lock(&said).log(line),
                    });
                })
            }),
            child.stderr.take().map(|err| {
                let said = said.clone();
                std::thread::spawn(move || lines(err, |line| lock(&said).log(line)))
            }),
        ];
        let stop = Arc::new(AtomicU8::new(GO));
        let (tx, outcome) = mpsc::channel();
        let size = [slide.width, slide.height];
        let um_per_px = slide.um_per_px;
        let key = key(&method, &params, &roi);
        let area = json!(roi);
        let given = request.annotations.as_ref();
        let outlines = given.map(outlines_digest);
        let flag = stop.clone();
        let thread = std::thread::spawn(move || {
            let limit = method.resources.max_wall_minutes;
            let end = watch(&mut child, &flag, limit);
            // Not joined without end: a program that left the group on purpose
            // can still hold the output open.
            let ended = Instant::now();
            let reading = |r: &Option<JoinHandle<()>>| r.as_ref().is_some_and(|r| !r.is_finished());
            while readers.iter().any(reading) && ended.elapsed() < GRACE {
                std::thread::sleep(Duration::from_millis(5));
            }
            let result = end.and_then(|status| {
                if !status.success() {
                    return Err(Failure::Failed(lock(&said).failure(&method, status)));
                }
                let cx = results::Context {
                    method: &method,
                    key: &key,
                    params: &params,
                    area: &area,
                    outlines: outlines.as_deref(),
                    size,
                    um_per_px,
                };
                results::read(&job.path().join("out"), &cx)
                    .map_err(|e| Failure::Failed(format!("{}: {e}", method.name)))
            });
            // The job folder goes before anyone hears of the result.
            drop(job);
            let _ = tx.send(result);
        });
        Ok(Self {
            stop,
            progress,
            outcome,
            thread: Some(thread),
        })
    }

    pub fn progress(&self) -> Progress {
        lock(&self.progress).clone()
    }

    /// Asks the command to stop, and makes it after a few seconds.
    pub fn cancel(&self) {
        self.stop.fetch_max(CANCEL, Ordering::Relaxed);
    }

    /// The outcome, once, when there is one. Never waits.
    pub fn poll(&self) -> Option<Result<Results, Failure>> {
        self.outcome.try_recv().ok()
    }

    /// Waits for the end.
    pub fn wait(self) -> Result<Results, Failure> {
        let lost = || Failure::Failed("the run ended without a result".into());
        self.outcome.recv().map_err(|_| lost())?
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        self.stop.store(KILL, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// What a run on a whole slide will be known by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Planned {
    /// The same for every slide that is run with these settings.
    pub key: String,
    /// The settings that are not the method's own, in words.
    pub changed: String,
    /// The ids of the layers it will leave on the slide.
    pub layers: Vec<String>,
}

impl Method {
    /// Checks the parameters and says what a run with them will leave.
    pub fn planned(&self, params: &Map<String, Value>) -> Result<Planned, String> {
        let params = Value::Object(self.params(params)?);
        let key = key(self, &params, &None);
        let kinds = [
            (self.outputs.prediction_map, "map"),
            (self.outputs.scored_points, "points"),
        ];
        let kinds = kinds.iter().filter(|(on, _)| *on);
        Ok(Planned {
            changed: results::changed(self, &params),
            layers: kinds
                .map(|(_, kind)| results::layer_id(self, &key, kind))
                .collect(),
            key,
        })
    }
}

/// Tells the outlines a run was given from others, to know whether its
/// results still stand.
pub fn outlines_digest(outlines: &Value) -> String {
    hex(&Sha256::digest(outlines.to_string()))[..12].to_owned()
}

/// Changes when anything that could change the result does, but for the
/// outlines it is given.
fn key(method: &Method, params: &Value, roi: &Option<Vec<[f64; 2]>>) -> String {
    let all = json!([method.digest, params, roi]).to_string();
    hex(&Sha256::digest(all))[..12].to_owned()
}

fn job_folder(
    method: &Method,
    slide: &SlideInput,
    roi: &Option<Vec<[f64; 2]>>,
    params: &Value,
    annotations: Option<&Value>,
) -> std::io::Result<tempfile::TempDir> {
    // tempfile makes it readable by this user alone.
    let job = tempfile::Builder::new()
        .prefix("patina-method-")
        .tempdir()?;
    let out = job.path().join("out");
    std::fs::create_dir(&out)?;
    let mut request = json!({
        "schema": 1,
        "method": { "id": method.id, "version": method.version },
        "params": params,
        "slide": slide,
        "roi": roi,
        "inputs": method.inputs,
        "annotations": null,
        "out": out,
    });
    if !method.inputs.annotations.is_empty()
        && let Some(a) = annotations
    {
        let path = job.path().join("annotations.geojson");
        std::fs::write(&path, a.to_string())?;
        request["annotations"] = json!(path);
    }
    std::fs::write(
        job.path().join("request.json"),
        serde_json::to_vec_pretty(&request)?,
    )?;
    Ok(job)
}

/// Passed on because programs don't work without them, or don't find their
/// graphics card, proxy or downloaded models. Everything else, tokens and
/// passwords among it, stays with Patina unless the manifest names it.
const ENV: &[&str] = &[
    "HOME",
    "USER",
    "LOGNAME",
    "LANG",
    "TZ",
    "TMPDIR",
    "TEMP",
    "TMP",
    "LD_LIBRARY_PATH",
    "CUDA_VISIBLE_DEVICES",
    "CUDA_HOME",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "NO_PROXY",
    "http_proxy",
    "https_proxy",
    "no_proxy",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "REQUESTS_CA_BUNDLE",
    "XDG_CACHE_HOME",
    "XDG_DATA_HOME",
    "UV_CACHE_DIR",
    "HF_HOME",
    "TORCH_HOME",
    "SYSTEMROOT",
    "SYSTEMDRIVE",
    "USERPROFILE",
    "APPDATA",
    "LOCALAPPDATA",
    "PATHEXT",
    "COMSPEC",
];

fn command(method: &Method, job: &Path) -> Command {
    let mut c = Command::new(&method.argv[0]);
    c.args(&method.argv[1..])
        .current_dir(&method.dir)
        .env_clear()
        .env("PATH", search_path())
        .env("PATINA_JOB_DIR", job)
        // Python holds its output back otherwise, and progress with it.
        .env("PYTHONUNBUFFERED", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for name in ENV
        .iter()
        .copied()
        .chain(method.env.iter().map(String::as_str))
    {
        if let Some(v) = std::env::var_os(name) {
            c.env(name, v);
        }
    }
    // Its own group, so that stopping it stops what it started: `uv run`
    // starts Python, and Python starts its workers.
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut c, 0);
    c
}

/// PATH, and the places `uv` and Python are usually installed: an app opened
/// from the Mac's Dock gets a PATH without them.
fn search_path() -> std::ffi::OsString {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut dirs: Vec<PathBuf> = std::env::split_paths(&path).collect();
    if cfg!(unix) {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let own = home
            .iter()
            .flat_map(|h| [h.join(".local/bin"), h.join(".cargo/bin")]);
        let shared = ["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from);
        for dir in own.chain(shared) {
            if !dirs.contains(&dir) {
                dirs.push(dir);
            }
        }
    }
    std::env::join_paths(dirs).unwrap_or(path)
}

fn spawn_error(method: &Method, e: &std::io::Error) -> String {
    let program = &method.argv[0];
    if e.kind() == std::io::ErrorKind::NotFound {
        return format!(
            "{} needs `{program}`, which isn't on this computer.",
            method.name
        );
    }
    format!("{} couldn't start `{program}`: {e}", method.name)
}

/// Waits for the command to end, or ends it.
fn watch(child: &mut Child, stop: &AtomicU8, minutes: Option<f64>) -> Result<ExitStatus, Failure> {
    let started = Instant::now();
    let limit = minutes.and_then(|m| Duration::try_from_secs_f64(m * 60.0).ok());
    let mut asked: Option<(Instant, Failure)> = None;
    let mut forced = false;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                // Whatever it left behind would hold its output open.
                signal(child, true);
                return match asked {
                    Some((_, why)) => Err(why),
                    None => Ok(status),
                };
            }
            Ok(None) => {}
            Err(e) => {
                signal(child, true);
                return Err(Failure::Failed(format!("lost sight of the command: {e}")));
            }
        }
        let flag = stop.load(Ordering::Relaxed);
        if asked.is_none() {
            let why = if flag != GO {
                Some(Failure::Cancelled)
            } else if limit.is_some_and(|l| started.elapsed() > l) {
                let m = minutes.unwrap_or_default();
                Some(Failure::Failed(format!(
                    "stopped: it ran longer than the {m} minutes its method.toml allows"
                )))
            } else {
                None
            };
            if let Some(why) = why {
                signal(child, false);
                asked = Some((Instant::now(), why));
            }
        }
        let late = asked.as_ref().is_some_and(|(at, _)| at.elapsed() > GRACE);
        if !forced && (flag == KILL || late) {
            signal(child, true);
            forced = true;
        }
        std::thread::sleep(Duration::from_millis(30));
    }
}

/// Asks the command and all it started to stop, or makes them.
#[cfg(unix)]
fn signal(child: &mut Child, force: bool) {
    use rustix::process::{Pid, Signal, kill_process_group};
    let how = if force { Signal::KILL } else { Signal::TERM };
    if let Some(pid) = i32::try_from(child.id()).ok().and_then(Pid::from_raw) {
        let _ = kill_process_group(pid, how);
    }
}

/// Only the command itself; what it started is left. Windows is not built yet.
#[cfg(not(unix))]
fn signal(child: &mut Child, _force: bool) {
    let _ = child.kill();
}

fn lines(from: impl Read, mut f: impl FnMut(&str)) {
    let mut from = BufReader::new(from);
    let mut line = Vec::new();
    loop {
        line.clear();
        match from.by_ref().take(LINE_BYTES).read_until(b'\n', &mut line) {
            Ok(0) | Err(_) => return,
            Ok(_) => f(String::from_utf8_lossy(&line).trim_end()),
        }
    }
}

enum Update {
    Progress(Progress),
    Error(String),
}

/// A line of progress or an error. Anything else is something it printed.
fn update(line: &str) -> Option<Update> {
    let v: Value = serde_json::from_str(line).ok()?;
    if let Some(e) = v["error"].as_str() {
        return Some(Update::Error(e.to_owned()));
    }
    Some(Update::Progress(Progress {
        done: v["done"].as_f64()?,
        total: v["total"].as_f64().unwrap_or(0.0),
        message: v["message"].as_str().unwrap_or_default().to_owned(),
    }))
}

#[derive(Default)]
struct Said {
    error: Option<String>,
    log: String,
}

impl Said {
    fn log(&mut self, line: &str) {
        self.log.push_str(line);
        self.log.push('\n');
        if self.log.len() > LOG_BYTES * 2 {
            let from = self.log.ceil_char_boundary(self.log.len() - LOG_BYTES);
            self.log.drain(..from);
        }
    }

    /// Its own words if it gave any, else the end of what it printed.
    fn failure(&self, method: &Method, status: ExitStatus) -> String {
        if let Some(e) = &self.error {
            return format!("{}: {e}", method.name);
        }
        let from = self
            .log
            .ceil_char_boundary(self.log.len().saturating_sub(LOG_BYTES));
        let log = self.log[from..].trim();
        let log = if log.is_empty() {
            "It printed nothing."
        } else {
            log
        };
        format!("{} failed ({status}).\n{log}", method.name)
    }
}
