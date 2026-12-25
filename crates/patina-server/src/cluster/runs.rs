//! Runs given to clusters: sent, watched, brought home, tidied up.
//!
//! What is under way is kept in `cluster-runs.json`, so closing the app or
//! losing the network loses nothing: the job goes on, and whoever opens the
//! app next goes on watching it. Results are brought as files into
//! `cluster-results/` and handed to the app with [`Runs::ready`], which puts
//! them on the slides and says so with [`Runs::kept`].
//!
//! Every step can be done twice. A copy that arrived is not sent again, and a
//! job is submitted only after asking Slurm for one of the same name, because
//! a connection may break between the two.
//!
//! One program looks after the runs at a time (a lock on
//! `cluster-runs.lock`); there is a thread for each cluster with work.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use patina_core::analysis::{DetectorOutput, Region};
use patina_core::project::Slide;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::folder::{FORMAT, JobFile, JobSlide, Said};
use super::ssh::{Login, Trouble, random};
use super::{Cluster, Way};
use crate::governance::Tag;
pub use crate::steps::{DETECT, EMBED, SLIDE_QC};
use crate::steps::{Outcome, SlideTask};

/// How often a cluster is asked how its jobs are.
const EVERY: Duration = Duration::from_secs(10);
/// The same in the first minute after something changed.
const SOON: Duration = Duration::from_secs(3);
/// The longest wait between two tries to reach it.
const LONGEST: Duration = Duration::from_secs(120);
/// Finished runs kept on the list.
const HISTORY: usize = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    /// Copies are on their way, or the job is not submitted yet.
    Sending,
    /// In Slurm's queue.
    Queued,
    Running,
    Done,
    Failed,
    Cancelled,
}

impl State {
    pub fn over(self) -> bool {
        matches!(self, State::Done | State::Failed | State::Cancelled)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SlideState {
    Waiting,
    /// The result is on this computer, not on the slide yet.
    Fetched,
    /// On the slide; what it says.
    Kept(String),
    Failed(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunSlide {
    pub id: String,
    pub name: String,
    pub way: Way,
    pub state: SlideState,
    /// Its pixel size and channel names, with nothing about the patient.
    record: Slide,
    data: Tag,
}

/// One step over some slides, as one Slurm job.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Run {
    pub id: String,
    /// The cluster as it was set up then.
    pub cluster: Cluster,
    pub step: String,
    /// What to call it: "Detect cells".
    pub label: String,
    pub detector: Option<String>,
    pub params: Value,
    pub region: Option<Region>,
    pub project: String,
    pub slides: Vec<RunSlide>,
    pub state: State,
    /// Slurm's id for the job.
    pub slurm: Option<String>,
    /// How it is, for people.
    pub message: String,
    /// Why the cluster cannot be asked just now.
    pub trouble: Option<String>,
    /// It does not let us in: no more tries until someone says so, because a
    /// site may lock out an account that keeps failing.
    #[serde(default)]
    pub paused: bool,
    pub said: Said,
    /// When it was started and ended, RFC 3339.
    pub started: String,
    pub ended: Option<String>,
    /// Its folder on the cluster is still to be removed.
    pub untidy: bool,
    /// Looks at the queue in a row that did not have it.
    #[serde(default)]
    gone: u8,
}

impl Run {
    /// Whether there is something to do for it on the cluster.
    pub fn active(&self) -> bool {
        !self.state.over() || self.untidy
    }

    pub fn finished_slides(&self) -> usize {
        let open = |s: &&RunSlide| s.state != SlideState::Waiting;
        self.slides.iter().filter(open).count()
    }

    /// The run in numbers, 0 to 1.
    pub fn fraction(&self) -> f32 {
        let here = if self.said.total > 0 {
            self.said.done as f32 / self.said.total as f32
        } else {
            0.0
        };
        let n = self.slides.len().max(1) as f32;
        let done = self.finished_slides().max(self.said.slides) as f32;
        ((done + here) / n).min(1.0)
    }

    fn end(&mut self, state: State, message: impl Into<String>) {
        self.state = state;
        self.message = message.into();
        self.ended = patina_core::time::now_rfc3339();
    }

    /// Every slide without a result failed because of `why`.
    fn fail_rest(&mut self, why: &str) {
        for s in &mut self.slides {
            if s.state == SlideState::Waiting {
                s.state = SlideState::Failed(why.to_owned());
            }
        }
    }

    /// Over once every slide has a result.
    fn settle(&mut self) {
        let failed = |s: &&RunSlide| matches!(s.state, SlideState::Failed(_));
        let failed = self.slides.iter().filter(failed).count();
        let all = self.slides.len();
        match failed {
            0 => self.end(State::Done, "Finished"),
            n if n == all => {
                let why = self.slides.iter().find_map(|s| match &s.state {
                    SlideState::Failed(e) => Some(e.clone()),
                    _ => None,
                });
                self.end(State::Failed, why.unwrap_or_default());
            }
            n => self.end(State::Done, format!("Finished; {n} of {all} slides failed")),
        }
    }

    fn job(&self) -> JobFile {
        let c = &self.cluster;
        let text = |s: &str| (!s.is_empty()).then(|| s.to_owned());
        let slides = self.slides.iter().enumerate();
        JobFile {
            format: FORMAT,
            kind: self.step.clone(),
            detector: self.detector.clone(),
            params: self.params.clone(),
            region: self.region.clone(),
            project: self.project.clone(),
            models: text(&c.models),
            device: text(&c.device),
            slides: slides
                .map(|(n, s)| JobSlide {
                    task: SlideTask {
                        slide: s.id.clone(),
                        uri: match &s.way {
                            Way::There(uri) => uri.clone(),
                            Way::Copy { file, .. } => copy_name(n, file),
                        },
                        at: String::new(),
                        record: Some(s.record.clone()),
                    },
                    data: s.data,
                })
                .collect(),
        }
    }
}

/// A copy's name on the cluster: a number, because a file's own name may say
/// who the patient is.
fn copy_name(n: usize, file: &Path) -> String {
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    let name = name.to_ascii_lowercase();
    let ext = file.extension().unwrap_or_default().to_string_lossy();
    let ome = [".ome.tif", ".ome.tiff", ".ome.btf"];
    let ome = ome.iter().any(|e| name.ends_with(e));
    format!(
        "in/{n}{}.{}",
        if ome { ".ome" } else { "" },
        ext.to_ascii_lowercase()
    )
}

/// What the cluster is to know of a slide's record: how to read the pixels.
fn bare(slide: &Slide) -> Slide {
    let mapping = patina_core::mapping::KEY_MAPPING;
    let metadata = slide.metadata.iter().filter(|kv| kv.key == mapping);
    Slide {
        id: slide.id.clone(),
        pixel_size: slide.pixel_size,
        pixel_size_overridden: slide.pixel_size_overridden,
        channel_names: slide.channel_names.clone(),
        metadata: metadata.cloned().collect(),
        ..Slide::default()
    }
}

/// What to run.
#[derive(Debug, Clone)]
pub struct Order {
    /// `detect`, `slide_qc` or `embed`.
    pub step: String,
    pub detector: Option<String>,
    pub params: Value,
    /// A part of the slide, for cell detection on one slide.
    pub region: Option<Region>,
    pub project: String,
    pub slides: Vec<Slide>,
}

/// A result to put on its slide.
#[derive(Debug, Clone)]
pub struct Ready {
    pub run: String,
    /// Its place in the run.
    pub n: usize,
    pub project: String,
    pub slide: String,
    pub region: Option<Region>,
    pub file: PathBuf,
    /// The cluster's name.
    pub cluster: String,
    pub data: Tag,
}

/// What came back for a slide.
pub enum Made {
    Cells(DetectorOutput),
    Qc(Box<patina_phi::qc::QcReport>),
    /// A file that stays on the cluster: the key-values to keep about it, and
    /// what to say.
    Embedding(Vec<(String, String)>, String),
}

impl Ready {
    /// Read the result, or why the slide has none.
    pub fn read(&self) -> Result<Made, String> {
        let bytes = std::fs::read(&self.file).map_err(|e| e.to_string())?;
        match Outcome::decode(&bytes)? {
            Outcome::Cells(d) => {
                let mut d = patina_core::Detections::decode(&d)?;
                if let Some(run) = d.runs.first_mut().and_then(Value::as_object_mut) {
                    run.insert("cluster".into(), json!(self.cluster));
                }
                Ok(Made::Cells(crate::worker::output_of(d)))
            }
            Outcome::Qc(r) => Ok(Made::Qc(r)),
            Outcome::Embedded(f) => Ok(Made::Embedding(
                f.pairs(json!({ "data": self.data, "cluster": self.cluster }))
                    .into(),
                format!("{} tiles, in {}", f.tiles(), f.path()),
            )),
            Outcome::Failed(e) => Err(e),
            _ => Err("not a result this app knows".into()),
        }
    }
}

#[derive(Default)]
struct Inner {
    runs: Vec<Run>,
    /// Clusters (by name) a thread looks after.
    watched: HashSet<String>,
    /// Stops what is being sent for a run.
    stops: HashMap<String, Arc<AtomicBool>>,
    /// Held while this program looks after the runs.
    lock: Option<std::fs::File>,
}

/// The runs of this computer.
pub struct Runs {
    config: PathBuf,
    askpass: Option<PathBuf>,
    inner: Mutex<Inner>,
    /// Told when there is something new to do.
    news: Condvar,
    /// Counts changes, for whoever shows the list.
    version: AtomicU64,
    changed: Box<dyn Fn() + Send + Sync>,
    ending: Arc<AtomicBool>,
}

impl Runs {
    /// The runs kept in `config`, and go on with those that are not over.
    /// `changed` is called from other threads whenever something changes.
    pub fn open(
        config: &Path,
        askpass: Option<PathBuf>,
        changed: impl Fn() + Send + Sync + 'static,
    ) -> Arc<Self> {
        let me = Arc::new(Self {
            config: config.to_owned(),
            askpass,
            inner: Mutex::new(Inner {
                runs: read(config),
                ..Inner::default()
            }),
            news: Condvar::new(),
            version: AtomicU64::new(1),
            changed: Box::new(changed),
            ending: Arc::new(AtomicBool::new(false)),
        });
        if me.inner().runs.iter().any(Run::active)
            && let Err(e) = me.clone().watch()
        {
            log::info!("{e}");
        }
        me
    }

    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Goes up with every change.
    pub fn version(&self) -> u64 {
        self.version.load(Ordering::Relaxed)
    }

    /// All runs, the newest first.
    pub fn list(&self) -> Vec<Run> {
        let mut all = self.inner().runs.clone();
        all.reverse();
        all
    }

    /// Whether anything is under way.
    pub fn busy(&self) -> bool {
        self.inner().runs.iter().any(|r| !r.state.over())
    }

    /// Give `order` to `cluster`. Nothing is sent when a slide may not go
    /// there or cannot; the error says which and why.
    pub fn start(self: &Arc<Self>, cluster: &Cluster, order: Order) -> Result<String, String> {
        cluster.check()?;
        let label = match order.step.as_str() {
            DETECT => "Detect cells",
            SLIDE_QC => "Slide QC",
            EMBED => "Embed slides",
            other => return Err(format!("no step {other:?} for a cluster")),
        };
        if order.slides.is_empty() {
            return Err("no slides".into());
        }
        if order.step != SLIDE_QC && order.detector.is_none() {
            return Err("name the model".into());
        }
        let mut slides = Vec::new();
        let mut not = Vec::new();
        for s in &order.slides {
            match cluster.way(s) {
                Ok(way) => slides.push(RunSlide {
                    id: s.id.clone(),
                    name: s.name.clone(),
                    way,
                    state: SlideState::Waiting,
                    record: bare(s),
                    data: Tag::of(s),
                }),
                Err(e) => not.push(format!("{}: {e}", s.name)),
            }
        }
        if let Some(first) = not.first() {
            let more = match not.len() {
                1 => String::new(),
                n => format!(" (and {} more slides)", n - 1),
            };
            return Err(format!("nothing was sent. {first}{more}"));
        }
        self.hold()?;
        let mut kept = cluster.clone();
        kept.about = Value::Null;
        let run = Run {
            id: format!("c{}", random(6)),
            cluster: kept,
            step: order.step,
            label: label.into(),
            detector: order.detector,
            params: order.params,
            region: order.region,
            project: order.project,
            slides,
            state: State::Sending,
            slurm: None,
            message: "Connecting".into(),
            trouble: None,
            paused: false,
            said: Said::default(),
            started: patina_core::time::now_rfc3339().unwrap_or_default(),
            ended: None,
            untidy: false,
            gone: 0,
        };
        let id = run.id.clone();
        {
            let mut inner = self.inner();
            inner.runs.push(run);
            // The oldest finished ones go.
            let extra = inner.runs.len().saturating_sub(HISTORY);
            let mut gone = 0;
            inner.runs.retain(|r| {
                let drop = gone < extra && !r.active() && !waits(r);
                gone += usize::from(drop);
                !drop
            });
        }
        self.told();
        self.clone().watch()?;
        Ok(id)
    }

    /// Stop a run. Results that are home already stay.
    pub fn cancel(self: &Arc<Self>, id: &str) -> Result<(), String> {
        self.hold()?;
        {
            let mut inner = self.inner();
            let run = inner.runs.iter_mut().find(|r| r.id == id);
            let run = run.ok_or_else(|| format!("no run {id}"))?;
            if run.state.over() {
                return Ok(());
            }
            run.fail_rest("cancelled");
            run.end(State::Cancelled, "Cancelled");
            if let Some(s) = inner.stops.get(id) {
                s.store(true, Ordering::Relaxed);
            }
        }
        self.told();
        self.clone().watch()
    }

    /// Try clusters again now, those that did not let us in too.
    pub fn retry(self: &Arc<Self>) -> Result<(), String> {
        self.hold()?;
        for r in &mut self.inner().runs {
            r.paused = false;
        }
        self.told();
        self.clone().watch()
    }

    /// Results that wait to be put on their slides.
    pub fn ready(&self) -> Vec<Ready> {
        let inner = self.inner();
        if inner.lock.is_none() {
            return Vec::new();
        }
        let mut all = Vec::new();
        for r in &inner.runs {
            for (n, s) in r.slides.iter().enumerate() {
                if s.state == SlideState::Fetched {
                    all.push(Ready {
                        run: r.id.clone(),
                        n,
                        project: r.project.clone(),
                        slide: s.id.clone(),
                        region: r.region.clone(),
                        file: self.result(&r.id, n),
                        cluster: r.cluster.name.clone(),
                        data: s.data,
                    });
                }
            }
        }
        all
    }

    /// A result is on its slide, or could not be put there.
    pub fn kept(&self, ready: &Ready, how: Result<String, String>) {
        self.change(&ready.run, |r| {
            if let Some(s) = r.slides.get_mut(ready.n) {
                s.state = match how {
                    Ok(what) => SlideState::Kept(what),
                    Err(e) => SlideState::Failed(e),
                };
            }
            // Its end may have been told before this one was read.
            if r.state == State::Done && !waits(r) {
                r.settle();
            }
        });
        let _ = std::fs::remove_file(&ready.file);
        let _ = std::fs::remove_dir(self.config.join("cluster-results").join(&ready.run));
    }

    /// Stop looking after the runs, as the app ends. The jobs go on.
    pub fn close(&self) {
        self.ending.store(true, Ordering::Relaxed);
        let inner = self.inner();
        for s in inner.stops.values() {
            s.store(true, Ordering::Relaxed);
        }
        let mine = inner.runs.iter().filter(|r| r.active());
        let logins: Vec<Login> = mine
            .map(|r| r.cluster.login(self.askpass.as_deref()))
            .collect();
        drop(inner);
        self.news.notify_all();
        super::ssh::close(&logins);
    }

    fn result(&self, run: &str, n: usize) -> PathBuf {
        let all = self.config.join("cluster-results");
        all.join(run).join(n.to_string())
    }

    /// Be the one program that looks after the runs.
    fn hold(&self) -> Result<(), String> {
        let mut inner = self.inner();
        if inner.lock.is_some() {
            return Ok(());
        }
        let path = self.config.join("cluster-runs.lock");
        let e = |e: std::io::Error| format!("{}: {e}", path.display());
        std::fs::create_dir_all(&self.config).map_err(e)?;
        let file = std::fs::File::create(&path).map_err(e)?;
        file.try_lock().map_err(|_| {
            "another open Patina looks after the runs on clusters: use that one".to_owned()
        })?;
        inner.lock = Some(file);
        // The other one may have changed them since.
        inner.runs = read(&self.config);
        Ok(())
    }

    /// Keep the list and tell whoever shows it.
    fn told(&self) {
        {
            let inner = self.inner();
            let kept = serde_json::to_vec(&inner.runs).map_err(|e| e.to_string());
            let file = self.config.join("cluster-runs.json");
            if let Err(e) = kept.and_then(|t| super::replace(&file, &t)) {
                log::error!("{e}");
            }
        }
        self.version.fetch_add(1, Ordering::Relaxed);
        self.news.notify_all();
        (self.changed)();
    }

    /// Change a run, and tell if that made a difference.
    fn change(&self, id: &str, f: impl FnOnce(&mut Run)) {
        let mut differs = false;
        if let Some(r) = self.inner().runs.iter_mut().find(|r| r.id == id) {
            let before = json!(r);
            f(r);
            differs = before != json!(r);
        }
        if differs {
            self.told();
        }
    }

    fn get(&self, id: &str) -> Option<Run> {
        self.inner().runs.iter().find(|r| r.id == id).cloned()
    }

    /// Have a thread for every cluster with something to do.
    fn watch(self: Arc<Self>) -> Result<(), String> {
        self.hold()?;
        let names: Vec<String> = {
            let mut inner = self.inner();
            let inner = &mut *inner;
            let busy = inner.runs.iter().filter(|r| r.active());
            busy.map(|r| r.cluster.name.clone())
                .filter(|n| inner.watched.insert(n.clone()))
                .collect()
        };
        for name in names {
            let me = self.clone();
            std::thread::Builder::new()
                .name("cluster".into())
                .spawn(move || me.look_after(&name))
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    /// The thread of one cluster: until nothing is left to do there.
    fn look_after(self: Arc<Self>, name: &str) {
        let mut wait = EVERY;
        let mut known = HashSet::new();
        let mut news = Instant::now();
        loop {
            let ids: Vec<String> = {
                let mut inner = self.inner();
                let mine = inner.runs.iter();
                let mine = mine.filter(|r| r.cluster.name == name && r.active());
                let ids: Vec<String> = mine.map(|r| r.id.clone()).collect();
                if ids.is_empty() || self.ending.load(Ordering::Relaxed) {
                    inner.watched.remove(name);
                    return;
                }
                ids
            };
            let mut lost = false;
            for id in &ids {
                match self.attend(id) {
                    Ok(()) => {}
                    Err(Trouble::Stopped) => {}
                    Err(t) => {
                        let refused = matches!(t, Trouble::Refused(_));
                        lost |= !refused;
                        self.change(id, |r| {
                            r.trouble = Some(t.to_string());
                            r.paused = refused;
                        });
                        if !refused {
                            break;
                        }
                    }
                }
            }
            let mut inner = self.inner();
            let now = marks(&inner.runs, name);
            if now != known {
                news = Instant::now();
                known = now;
            }
            wait = if lost {
                (wait * 2).clamp(EVERY, LONGEST)
            } else if known.iter().any(|(_, s, paused)| s.over() && !paused) {
                // Only its folder is left to remove.
                Duration::from_secs(1)
            } else if news.elapsed() < Duration::from_secs(60) {
                SOON
            } else {
                EVERY
            };
            // At once when there is something new: a run, a cancel.
            let until = Instant::now() + wait;
            while Instant::now() < until && !self.ending.load(Ordering::Relaxed) {
                let left = until.saturating_duration_since(Instant::now());
                inner = self
                    .news
                    .wait_timeout(inner, left)
                    .unwrap_or_else(PoisonError::into_inner)
                    .0;
                if marks(&inner.runs, name) != known {
                    break;
                }
            }
        }
    }

    /// Do what is next for a run.
    fn attend(&self, id: &str) -> Result<(), Trouble> {
        let Some(run) = self.get(id).filter(|r| r.active() && !r.paused) else {
            return Ok(());
        };
        let stop = Arc::new(AtomicBool::new(self.ending.load(Ordering::Relaxed)));
        self.inner().stops.insert(id.to_owned(), stop.clone());
        let r = if run.state.over() {
            self.tidy(&run, &stop)
        } else if run.slurm.is_none() {
            self.send(&run, &stop)
        } else {
            self.look(&run, &stop)
        };
        self.inner().stops.remove(id);
        if r.is_ok() {
            self.change(id, |r| r.trouble = None);
        }
        r
    }

    fn login(&self, run: &Run) -> Login {
        run.cluster.login(self.askpass.as_deref())
    }

    /// Send what the job needs and submit it.
    fn send(&self, run: &Run, stop: &AtomicBool) -> Result<(), Trouble> {
        let id = &run.id;
        let login = self.login(run);
        let base = format!("{}/runs/{id}", run.cluster.base());
        self.change(id, |r| r.untidy = true);
        // What is there already, from a try that was cut short.
        let ran = login.run(
            &format!(
                "umask 077; mkdir -p {base}/in {base}/out && cd {base}/in || exit 1\n\
                 for f in *; do [ -f \"$f\" ] && echo \"$(wc -c < \"$f\") $f\"; done; true"
            ),
            stop,
        )?;
        let there = match ran.ok() {
            Ok(t) => t,
            Err(e) => return self.no(run, &format!("could not make a folder there: {e}")),
        };
        let there: HashSet<(u64, &str)> = there
            .lines()
            .filter_map(|l| l.trim().split_once(' '))
            .filter_map(|(n, f)| Some((n.parse().ok()?, f)))
            .collect();
        let copies = run.slides.iter().enumerate();
        let copies: Vec<(usize, &PathBuf, u64)> = copies
            .filter_map(|(n, s)| match &s.way {
                Way::Copy { file, bytes } => Some((n, file, *bytes)),
                Way::There(_) => None,
            })
            .collect();
        let all: u64 = copies.iter().map(|c| c.2).sum();
        let mut gone = 0;
        for (n, file, bytes) in copies {
            let name = copy_name(n, file);
            let short = name.trim_start_matches("in/");
            if !there.contains(&(bytes, short)) {
                let open = std::fs::File::open(file).and_then(|f| {
                    let now = f.metadata()?.len();
                    Ok((f, now))
                });
                let mut from = match open {
                    Ok((f, now)) if now == bytes => f,
                    Ok(_) => {
                        return self.no(run, "a slide's file changed while it was being sent");
                    }
                    Err(e) => return self.no(run, &format!("{}: {e}", file.display())),
                };
                let last = AtomicU64::new(0);
                let began = Instant::now();
                self.sending(id, gone, all);
                let sent = |b: u64| {
                    let now = began.elapsed().as_secs();
                    if last.swap(now, Ordering::Relaxed) != now {
                        self.sending(id, gone + b, all);
                    }
                };
                let script = format!(
                    "umask 077; cd {base} || exit 1\nhead -c {bytes} > {name}.part || exit 1\n\
                     [ \"$(wc -c < {name}.part)\" -eq {bytes} ] && mv {name}.part {name}"
                );
                let ran = login.send(&script, &mut from, bytes, &sent, stop)?;
                if let Err(e) = ran.ok() {
                    return self.no(run, &format!("could not send a slide: {e}"));
                }
            }
            gone += bytes;
        }
        let job = match serde_json::to_vec(&run.job()) {
            Ok(j) => j,
            Err(e) => return self.no(run, &e.to_string()),
        };
        let bytes = job.len() as u64;
        // One job, however often this is tried: its id is kept there, and
        // Slurm is asked for a job of this name before there is another.
        let c = &run.cluster;
        let script = format!(
            r#"umask 077; cd {base} || exit 1
head -c {bytes} > job.json || exit 1
if [ -s slurm-id ]; then cat slurm-id; exit 0; fi
queue=$(squeue -h -u "$(id -un)" -n patina-{id} -o %i 2>&1) || {{ echo "$queue" >&2; exit 1; }}
job=$(printf '%s\n' "$queue" | head -n 1)
if [ -z "$job" ] && [ ! -e done ]; then
  job=$(sbatch --parsable --job-name=patina-{id} --chdir="$PWD" --output=log.txt {args} --wrap={wrap}) || {{ scancel -n patina-{id} -u "$(id -un)" 2>/dev/null; exit 1; }}
fi
job=$(printf '%s\n' "$job" | tail -n 1)
echo "${{job%%;*}}" > slurm-id; cat slurm-id"#,
            args = c.sbatch_args(),
            wrap = crate::slurm::quote(&format!("{} worker exec --folder .", c.command())),
        );
        self.change(id, |r| r.message = "Giving the job to Slurm".into());
        let ran = login.send(&script, &mut job.as_slice(), bytes, &|_| {}, stop)?;
        match ran.ok() {
            Ok(t) => {
                let job = t.lines().last().unwrap_or_default().trim().to_owned();
                log::info!("run {id}: Slurm job {job} on {}", c.name);
                self.change(id, |r| {
                    r.slurm = Some(job.clone());
                    if !r.state.over() {
                        r.state = State::Queued;
                        r.message = format!("Waiting in the Slurm queue as job {job}");
                    }
                });
                Ok(())
            }
            Err(e) => self.no(run, &format!("Slurm did not take the job: {e}")),
        }
    }

    fn sending(&self, id: &str, gone: u64, all: u64) {
        let mb = |b: u64| b.div_ceil(1_000_000);
        self.change(id, |r| {
            r.message = format!("Sending slides: {} of {} MB", mb(gone), mb(all));
        });
    }

    /// The run cannot be done.
    fn no(&self, run: &Run, why: &str) -> Result<(), Trouble> {
        self.change(&run.id, |r| {
            if !r.state.over() {
                r.fail_rest(why);
                r.end(State::Failed, why);
            }
        });
        Ok(())
    }

    /// See how the job is, and bring what is ready.
    fn look(&self, run: &Run, stop: &AtomicBool) -> Result<(), Trouble> {
        let login = self.login(run);
        let base = format!("{}/runs/{}", run.cluster.base(), run.id);
        // The queue first: a job that leaves it after this was seen still has
        // its files looked at.
        let script = format!(
            r#"if q=$(squeue -h -u "$(id -un)" -o '%i %T %r' 2>&1); then echo "queue"; printf '%s\n' "$q" | sed 's/^/job /'; fi
cd {base} 2>/dev/null || {{ echo missing; exit 0; }}
[ -e done ] && echo "done"
for f in out/*; do case $f in *.part|'out/*') ;; *) echo "out ${{f#out/}} $(wc -c < "$f")";; esac; done
[ -s progress.json ] && echo "said $(cat progress.json)"
[ -s log.txt ] && tail -n 5 log.txt | sed 's/^/log /'
true"#
        );
        let text = match login.run(&script, stop)?.ok() {
            Ok(t) => t,
            Err(e) => return Err(Trouble::Unreachable(e)),
        };
        let seen = Seen::parse(&text, run.slurm.as_deref().unwrap_or_default());
        for (n, bytes) in &seen.out {
            if run.slides.get(*n).map(|s| &s.state) != Some(&SlideState::Waiting) {
                continue;
            }
            let file = self.result(&run.id, *n);
            if let Some(d) = file.parent() {
                patina_slide::near::private_dir(d, true)
                    .map_err(|e| Trouble::Here(e.to_string()))?;
            }
            let part = file.with_extension("part");
            let ran = login.fetch(&format!("cat {base}/out/{n}"), &part, stop)?;
            let got = std::fs::metadata(&part).map_or(0, |m| m.len());
            if ran.code != 0 || got != *bytes {
                return Err(Trouble::Unreachable("a result came in part".into()));
            }
            std::fs::rename(&part, &file).map_err(|e| Trouble::Here(e.to_string()))?;
            self.change(&run.id, |r| {
                if r.slides[*n].state == SlideState::Waiting {
                    r.slides[*n].state = SlideState::Fetched;
                }
            });
        }
        self.change(&run.id, |r| seen.apply(r));
        Ok(())
    }

    /// Stop the job if it goes on, and remove the run's folder.
    fn tidy(&self, run: &Run, stop: &AtomicBool) -> Result<(), Trouble> {
        let base = format!("{}/runs", run.cluster.base());
        let id = &run.id;
        // By name too: it may have been submitted without our hearing of it.
        let script = format!(
            "cd {base} || exit 0\n\
             {}rm -rf {id} 2>/dev/null || {{ sleep 2; rm -rf {id}; }}",
            if run.state == State::Done {
                String::new()
            } else {
                format!("scancel -n patina-{id} -u \"$(id -un)\" 2>/dev/null; sleep 1\n")
            }
        );
        let ran = self.login(run).run(&script, stop)?;
        ran.ok()
            .map_err(|e| Trouble::Unreachable(format!("could not remove its folder: {e}")))?;
        self.change(id, |r| r.untidy = false);
        Ok(())
    }
}

/// Whether a result waits to be put on its slide.
fn waits(r: &Run) -> bool {
    r.slides.iter().any(|s| s.state == SlideState::Fetched)
}

/// What makes a cluster's thread look again before its time.
fn marks(runs: &[Run], name: &str) -> HashSet<(String, State, bool)> {
    let mine = runs.iter().filter(|r| r.cluster.name == name && r.active());
    mine.map(|r| (r.id.clone(), r.state, r.paused)).collect()
}

fn read(config: &Path) -> Vec<Run> {
    let file = config.join("cluster-runs.json");
    match std::fs::read(&file) {
        Ok(t) => serde_json::from_slice(&t).unwrap_or_else(|e| {
            log::error!("{}: {e}", file.display());
            Vec::new()
        }),
        Err(_) => Vec::new(),
    }
}

/// What a look at a run's folder and the queue showed.
#[derive(Debug, Default, PartialEq)]
struct Seen {
    /// Whether Slurm answered.
    asked: bool,
    /// The job's state and why it waits, while Slurm has it.
    job: Option<(String, String)>,
    /// The folder is gone.
    missing: bool,
    done: bool,
    /// Results that are complete: slide and size.
    out: Vec<(usize, u64)>,
    said: Option<Said>,
    log: Vec<String>,
}

impl Seen {
    fn parse(text: &str, slurm: &str) -> Self {
        let mut s = Self::default();
        for line in text.lines() {
            let (word, rest) = line.split_once(' ').unwrap_or((line, ""));
            match word {
                "queue" => s.asked = true,
                "missing" => s.missing = true,
                "done" => s.done = true,
                "job" => {
                    let mut w = rest.split_whitespace();
                    if w.next() == Some(slurm) {
                        let state = w.next().unwrap_or_default().to_owned();
                        s.job = Some((state, w.collect::<Vec<_>>().join(" ")));
                    }
                }
                "out" => {
                    if let Some((n, b)) = rest.split_once(' ')
                        && let (Ok(n), Ok(b)) = (n.parse(), b.trim().parse())
                    {
                        s.out.push((n, b));
                    }
                }
                "said" => s.said = serde_json::from_str(rest).ok(),
                "log" => s.log.push(rest.to_owned()),
                _ => {}
            }
        }
        s
    }

    /// What it means for the run, once the results seen are home.
    fn apply(&self, r: &mut Run) {
        if r.state.over() {
            return;
        }
        if let Some(said) = &self.said {
            r.said = said.clone();
        }
        if self.done {
            r.fail_rest("the job left no result for it");
            r.settle();
            return;
        }
        let slurm = r.slurm.clone().unwrap_or_default();
        match &self.job {
            Some((state, why)) => {
                r.gone = 0;
                if matches!(
                    state.as_str(),
                    "PENDING" | "CONFIGURING" | "REQUEUED" | "SUSPENDED"
                ) {
                    r.state = State::Queued;
                    r.message = match why.as_str() {
                        "" | "None" => format!("Waiting in the Slurm queue as job {slurm}"),
                        w => format!("Waiting in the Slurm queue as job {slurm} ({w})"),
                    };
                } else {
                    r.state = State::Running;
                    let all = r.slides.len();
                    let what = r.said.message.trim();
                    r.message = match (all, what) {
                        (1, "") => format!("Running as Slurm job {slurm}"),
                        (1, w) => w.to_owned(),
                        (_, "") => format!("Slide {} of {all}", (r.said.slides + 1).min(all)),
                        (_, w) => format!("Slide {} of {all}: {w}", (r.said.slides + 1).min(all)),
                    };
                }
            }
            // Slurm did not answer: nothing is known.
            None if !self.asked => {}
            // Its files may reach the login node a little after its end.
            None if r.gone == 0 && !self.missing => r.gone = 1,
            None => {
                let why = if self.missing {
                    "its folder on the cluster is gone".to_owned()
                } else if self.log.is_empty() {
                    format!("Slurm job {slurm} ended without a word (was it cancelled there?)")
                } else {
                    format!("Slurm job {slurm} stopped: {}", self.log.join(" / "))
                };
                r.fail_rest(&why);
                r.settle();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(slides: usize) -> Run {
        let slide = |n: usize| RunSlide {
            id: n.to_string(),
            name: format!("Slide {n}"),
            way: Way::There("patina:demo".into()),
            state: SlideState::Waiting,
            record: Slide::default(),
            data: Tag::STRICTEST,
        };
        Run {
            id: "c1".into(),
            cluster: Cluster::default(),
            step: DETECT.into(),
            label: String::new(),
            detector: None,
            params: Value::Null,
            region: None,
            project: "p".into(),
            slides: (0..slides).map(slide).collect(),
            state: State::Queued,
            slurm: Some("7".into()),
            message: String::new(),
            trouble: None,
            paused: false,
            said: Said::default(),
            started: String::new(),
            ended: None,
            untidy: true,
            gone: 0,
        }
    }

    #[test]
    fn a_job_is_followed_from_the_queue_to_its_end() {
        let mut r = run(2);
        Seen::parse("queue\njob 6 RUNNING None\njob 7 PENDING Priority\n", "7").apply(&mut r);
        assert_eq!(r.state, State::Queued);
        assert!(r.message.contains("Priority"), "{}", r.message);
        let text = "queue\njob 7 RUNNING None\nout 0 12\nsaid {\"slides\":1,\"done\":1,\"total\":2,\"message\":\"\"}\n";
        let seen = Seen::parse(text, "7");
        assert_eq!(seen.out, [(0, 12)]);
        r.slides[0].state = SlideState::Fetched;
        seen.apply(&mut r);
        assert_eq!(
            (r.state, r.message.as_str()),
            (State::Running, "Slide 2 of 2")
        );
        assert!((r.fraction() - 0.75).abs() < 1e-6);
        r.slides[1].state = SlideState::Fetched;
        Seen::parse("queue\njob \ndone\n", "7").apply(&mut r);
        assert_eq!(r.state, State::Done);
    }

    /// A queue that does not answer, or a job that has just left it, is no
    /// reason to give a run up.
    #[test]
    fn a_job_is_lost_only_when_slurm_says_so_twice() {
        let mut r = run(2);
        for _ in 0..5 {
            Seen::parse("", "7").apply(&mut r);
        }
        assert_eq!(r.state, State::Queued);
        let gone = Seen::parse("queue\njob \nlog slurmstepd: DUE TO TIME LIMIT\n", "7");
        gone.apply(&mut r);
        assert_eq!(r.state, State::Queued);
        r.slides[0].state = SlideState::Fetched;
        gone.apply(&mut r);
        assert_eq!(r.state, State::Done);
        assert!(r.message.contains("1 of 2"));
        let SlideState::Failed(why) = &r.slides[1].state else {
            panic!("it has no result");
        };
        assert!(why.contains("TIME LIMIT"));
    }

    #[test]
    fn what_is_sent_names_nobody() {
        let mut s = Slide {
            id: "s1".into(),
            name: "Jane Doe".into(),
            description: "Jane".into(),
            uri: "/x/Jane Doe.OME.TIFF".into(),
            tags: vec!["Jane".into()],
            channel_names: vec!["DAPI".into()],
            ..Slide::default()
        };
        s.metadata.push(patina_core::project::KeyValue {
            source: "file".into(),
            key: "Patient".into(),
            value: "Jane".into(),
        });
        let mut r = run(1);
        r.slides[0].way = Way::Copy {
            file: s.uri.clone().into(),
            bytes: 1,
        };
        r.slides[0].record = bare(&s);
        let sent = json!(r.job()).to_string();
        assert!(!sent.contains("Jane") && !sent.contains("Doe"), "{sent}");
        assert!(sent.contains("in/0.ome.tiff") && sent.contains("DAPI"));
    }
}
