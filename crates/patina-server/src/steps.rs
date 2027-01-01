//! Work over many slides, run where the slides are.
//!
//! A step is one kind of work done slide by slide: cell detection
//! (`detect`), measuring cells (`measure`), slide QC (`slide_qc`), the PHI
//! check (`phi_check`) and describing the tissue in numbers (`embed`).
//! [`Server::start_step`] starts one over a list of
//! slides. Slides that a worker should read ([`crate::analysis::place`]) go
//! to workers, a batch of slides to a job; the rest run on this server. The
//! jobs started together share a run id.
//!
//! A worker does a batch slide after slide and sends each result as it is
//! ready ([`slide_result`]), so a worker that stops loses one slide's work,
//! not the batch's: whoever claims the job next is told which slides are
//! finished. The programs that compute a result ([`compute`]) and store it
//! ([`Server::keep`]) are the same here and on a worker.
//!
//! A run leaves out slides whose stored result was made by the same step
//! with the same settings ([`Server::is_done`]), unless told `again`.
//! Measuring is always done again, because its cells may have changed.
//!
//! Large results, such as embeddings, are files next to the data
//! (`results_in` of the location); the server keeps where each is.
//!
//! To add a step: a kind in [`KINDS`], an [`Outcome`], an arm in [`compute`]
//! and one in [`Server::keep`].

use std::collections::{BTreeMap, HashSet};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use patina_core::analysis::{CANCELLED, merge_measurements};
use patina_core::project::{KEY_EMBEDDING, SOURCE_EMBEDDING, Slide, SlideQuery};
use patina_core::stain::Stain;
use patina_core::{
    Action, Channels, Detections, Detector, JobStatus, Progress, Region, TileSource, WithInfo,
};
use patina_phi::images::TextReader;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::db::User;
use crate::error::{ApiError, ApiResult, ErrorBody};
use crate::governance::Tag;
use crate::jobs::{Job, JobSpec, Work};
use crate::server::{Caller, Server, St, p_id};
use crate::sync::wait;
use crate::worker::{Client, HasJob, Named, conflict, reporting, urlencode, worker_name};

pub const DETECT: &str = "detect";
pub const MEASURE: &str = "measure";
pub const SLIDE_QC: &str = "slide_qc";
/// The setting that says which workflow's step a check is for: its
/// `workflow`, `step` and `template`. What it measured is kept with that step.
pub const FOR_RUN: &str = "for_run";
pub const PHI_CHECK: &str = "phi_check";

pub const EMBED: &str = "embed";

/// What a worker of this version runs.
pub const KINDS: [&str; 5] = [DETECT, MEASURE, SLIDE_QC, PHI_CHECK, EMBED];

/// Slides given to a worker at once.
const BATCH: usize = 10;

/// Most jobs of one run and place: a larger run gets larger batches, so that
/// it stays on the job list until it is finished.
const MOST_JOBS: usize = 200;

/// One slide of a batch, as the job names it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct SlideTask {
    pub slide: String,
    pub uri: String,
    /// Its address, when `uri` is that of a copy nearer by.
    #[serde(skip)]
    pub at: String,
    /// Its pixel size and channel names as the project has them, for the
    /// steps that go by them, and which of two stains it has. Never the rest
    /// of its metadata.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub record: Option<Slide>,
}

/// A slide's embedding: the file, which stays next to the slide, and what
/// made it. The server keeps this, not the numbers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct EmbeddingFile {
    /// On the computer that made it, and on those that share the folder.
    path: String,
    bytes: u64,
    sha256: String,
    encoder: String,
    tiles: usize,
    dim: usize,
    pixel_size_um: f64,
}

impl EmbeddingFile {
    /// The key-values a slide keeps about it. `more` is added to its record.
    pub(crate) fn pairs(&self, more: Value) -> [(String, String); 2] {
        let mut record = json!(self);
        if let (Some(r), Value::Object(more)) = (record.as_object_mut(), more) {
            r.extend(more);
            r.insert("at".into(), json!(patina_core::time::now_rfc3339()));
        }
        [
            (
                format!("Embedding: {}", self.encoder),
                format!("{} tiles of {} numbers", self.tiles, self.dim),
            ),
            (
                format!("{KEY_EMBEDDING}{}", self.encoder),
                record.to_string(),
            ),
        ]
    }

    pub(crate) fn tiles(&self) -> usize {
        self.tiles
    }

    pub(crate) fn path(&self) -> &str {
        &self.path
    }
}

/// What a step made of one slide.
pub(crate) enum Outcome {
    /// Cells, as [`Detections::encode`] writes them, with their run.
    Cells(Vec<u8>),
    Measured {
        columns: Vec<String>,
        /// Each cell's id and values.
        rows: Vec<(u64, Vec<f32>)>,
    },
    Qc(Box<patina_phi::qc::QcReport>),
    Phi(Box<patina_phi::Report>),
    /// A file next to the data, and what is in it.
    Embedded(EmbeddingFile),
    /// It could not be done, and why.
    Failed(String),
}

impl Outcome {
    /// One line of JSON, then the numbers as they are.
    pub(crate) fn encode(self) -> Result<Vec<u8>, String> {
        let (head, body) = match self {
            Outcome::Cells(d) => (json!({ "kind": DETECT }), d),
            Outcome::Measured { columns, rows } => {
                let mut b = Vec::with_capacity(rows.len() * (8 + 4 * columns.len()));
                for (id, values) in &rows {
                    b.extend(id.to_le_bytes());
                    values.iter().for_each(|v| b.extend(v.to_le_bytes()));
                }
                (json!({ "kind": MEASURE, "columns": columns }), b)
            }
            Outcome::Qc(r) => (json!({ "kind": SLIDE_QC, "report": r }), Vec::new()),
            Outcome::Phi(r) => (json!({ "kind": PHI_CHECK, "report": r }), Vec::new()),
            Outcome::Embedded(f) => (json!({ "kind": EMBED, "report": f }), Vec::new()),
            Outcome::Failed(e) => (json!({ "kind": "failed", "error": e }), Vec::new()),
        };
        let mut out = serde_json::to_vec(&head).map_err(|e| e.to_string())?;
        out.push(b'\n');
        out.extend(body);
        Ok(out)
    }

    pub(crate) fn decode(bytes: &[u8]) -> Result<Self, String> {
        let end = bytes.iter().position(|b| *b == b'\n').ok_or("no header")?;
        let mut head: Value =
            serde_json::from_slice(&bytes[..end]).map_err(|e| format!("header: {e}"))?;
        let body = &bytes[end + 1..];
        let report = head["report"].take();
        let bad = |e: serde_json::Error| format!("report: {e}");
        Ok(match head["kind"].as_str().unwrap_or_default() {
            DETECT => Outcome::Cells(body.to_vec()),
            MEASURE => {
                let columns: Vec<String> = serde_json::from_value(head["columns"].take())
                    .map_err(|e| format!("columns: {e}"))?;
                let size = 8 + 4 * columns.len();
                if !body.len().is_multiple_of(size) {
                    return Err("the measurements are cut short".into());
                }
                let rows = body.chunks_exact(size).map(|row| {
                    let (id, values) = row.split_at(8);
                    let id = id.try_into().map_or(0, u64::from_le_bytes);
                    let values = values.as_chunks::<4>().0.iter();
                    (id, values.map(|v| f32::from_le_bytes(*v)).collect())
                });
                Outcome::Measured {
                    rows: rows.collect(),
                    columns,
                }
            }
            SLIDE_QC => Outcome::Qc(serde_json::from_value(report).map_err(bad)?),
            PHI_CHECK => Outcome::Phi(serde_json::from_value(report).map_err(bad)?),
            EMBED => Outcome::Embedded(serde_json::from_value(report).map_err(bad)?),
            "failed" => Outcome::Failed(head["error"].as_str().unwrap_or("it failed").to_owned()),
            other => return Err(format!("no step {other:?}")),
        })
    }

    fn kind(&self) -> Option<&'static str> {
        match self {
            Outcome::Cells(_) => Some(DETECT),
            Outcome::Measured { .. } => Some(MEASURE),
            Outcome::Qc(_) => Some(SLIDE_QC),
            Outcome::Phi(_) => Some(PHI_CHECK),
            Outcome::Embedded(_) => Some(EMBED),
            Outcome::Failed(_) => None,
        }
    }
}

// ---------------------------------------------------------------------
// Computing, here or on a worker.

/// What the computer at hand has for running steps.
pub(crate) struct Tools<'a> {
    pub detectors: &'a [Arc<dyn Detector>],
    /// Where encoders and the PHI check's OCR models are looked for.
    pub models: &'a [PathBuf],
    /// Where large results go when the slide's location doesn't say.
    pub results: Option<PathBuf>,
}

/// Open a slide for a job, with the project's own pixel size and channel
/// names.
pub(crate) fn open(uri: &str, record: Option<Slide>) -> Result<Arc<dyn TileSource>, String> {
    let source = crate::server::open_uri(uri).map_err(|e| format!("{uri}: {e}"))?;
    Ok(match record {
        Some(rec) => {
            let info = rec.apply_to(source.info());
            Arc::new(WithInfo::new(source, info))
        }
        None => source,
    })
}

/// What a job is told of a slide: how to read its pixels, the names that its
/// dataset gives the channels (#883) and which stain it has.
fn for_job(mut s: Slide) -> Slide {
    let stain = Stain::of_slide(&s);
    s.metadata
        .retain(|kv| kv.key == patina_core::mapping::KEY_MAPPING);
    if let Some(x) = stain {
        s.metadata.push(patina_core::project::KeyValue {
            key: patina_core::stain::STAIN_KEY.into(),
            value: x.id().into(),
            source: patina_core::SOURCE_USER.into(),
        });
    }
    s.description.clear();
    s.tags.clear();
    s
}

/// Do a step on one slide. `cells` fetches the slide's stored detections,
/// for the steps that start from them.
pub(crate) fn compute(
    kind: &str,
    detector: Option<&str>,
    task: &Value,
    slide: &SlideTask,
    tools: &Tools,
    cells: &dyn Fn() -> Result<Vec<u8>, String>,
    progress: &Progress,
) -> Result<Outcome, String> {
    let mut params = task["params"].clone();
    let stain = slide.record.as_ref().and_then(Stain::of_slide);
    // Each slide of the task has its own; fluorescence ones have none.
    if matches!(kind, DETECT | MEASURE) && stain.is_some() {
        patina_core::stain::fill(&mut params, stain);
    }
    let params = &params;
    match kind {
        DETECT => {
            let want = detector.ok_or("the job names no detector")?;
            let det = tools
                .detectors
                .iter()
                .find(|d| d.id() == want)
                .ok_or_else(|| format!("no detector {want} here"))?;
            let source = open(&slide.uri, slide.record.clone())?;
            let info = source.info();
            det.fits(&info.channels)?;
            // The whole slide, unless the task is about a part of it.
            let region = match &task["region"] {
                Value::Null => Region::rect(0.0, 0.0, info.width() as f64, info.height() as f64),
                r => serde_json::from_value(r.clone()).map_err(|e| format!("region: {e}"))?,
            };
            let out = det.detect(source.as_ref(), &region, params, progress)?;
            let mut found = Detections::new();
            found.append(&out.columns, out.rows);
            found.runs.push(out.run);
            Ok(Outcome::Cells(found.encode()))
        }
        MEASURE => {
            let dets = Detections::decode(&cells()?)?;
            if dets.is_empty() {
                return Err("no detections to measure: run cell detection first".into());
            }
            let (objects, ids) = patina_analysis::compartments::objects_of(&dets);
            drop(dets);
            let source = open(&slide.uri, slide.record.clone())?;
            let names = channel_names(&source.info().channels);
            let params = patina_analysis::compartments::MeasureParams::from_args(params, &names)?;
            let (columns, rows) = patina_analysis::compartments::measure(
                source.as_ref(),
                &names,
                &objects,
                &params,
                progress,
            )?;
            let rows = rows.into_iter();
            Ok(Outcome::Measured {
                columns,
                rows: rows.filter_map(|(k, v)| Some((*ids.get(k)?, v))).collect(),
            })
        }
        SLIDE_QC => {
            readable(&slide.uri)?;
            let options = patina_phi::qc::Options::from_params(params)?;
            let path = Path::new(&slide.uri);
            let go_on = |_| !progress.cancelled();
            let r = match &slide.record {
                Some(rec) => {
                    let at = Slide {
                        uri: slide.uri.clone(),
                        ..rec.clone()
                    };
                    patina_phi::qc::check_slide(&at, &options, &go_on)
                }
                None => patina_phi::qc::check_path_with(path, &options, &go_on),
            }?;
            Ok(Outcome::Qc(Box::new(r)))
        }
        PHI_CHECK => {
            readable(&slide.uri)?;
            let rules = rules_of(&task["rules"])?;
            let reader = tools.models.iter().find_map(|m| crate::phi::reader(m));
            // Without OCR the check would find less than the server's own.
            if reader.is_none() && task["ocr"] == true {
                return Err(format!(
                    "the server's PHI check reads text, and there are no {} models here",
                    crate::phi::OCR_MODELS
                ));
            }
            let report = patina_phi::check_with(
                Path::new(&slide.uri),
                &patina_phi::Options {
                    rules: &rules,
                    reader: reader.as_deref().map(|r| r as &dyn TextReader),
                    overview: true,
                },
            );
            Ok(Outcome::Phi(Box::new(report)))
        }
        EMBED => {
            let id = detector.ok_or("the job names no encoder")?;
            let project = task["project"].as_str().ok_or("the job names no project")?;
            let folder = results_for(&slide.at, tools)?;
            let encoder = patina_analysis::embed::open(id, tools.models)?;
            let params = patina_analysis::embed::Params::from_value(params)?;
            let source = open(&slide.uri, slide.record.clone())?;
            let made = patina_analysis::embed::embed(
                source.as_ref(),
                encoder.as_ref(),
                &params,
                progress,
            )?;
            let um = params.pixel_size_um;
            // Some of the tiles never take the place of all of them.
            let some = params.tiles.map(|n| format!("_{n}tiles"));
            let folder = folder.join("embeddings").join(plain(project)).join(format!(
                "{}_{}px_{um}um{}",
                plain(id),
                made.tile,
                some.unwrap_or_default()
            ));
            let e = |e: std::io::Error| format!("{}: {e}", folder.display());
            patina_slide::near::private_dir(&folder, true).map_err(e)?;
            // By the slide's id, because its name may tell who the patient is.
            let path = folder.join(format!("{}.h5", plain(&slide.slide)));
            let tag = task["data"].clone();
            let tag = serde_json::from_value::<Tag>(tag).unwrap_or(Tag::STRICTEST);
            made.save(&path, &slide.slide, &tag.to_string())?;
            let (bytes, sha256) = checksum(&path).map_err(e)?;
            Ok(Outcome::Embedded(EmbeddingFile {
                path: path.display().to_string(),
                bytes,
                sha256,
                encoder: id.to_owned(),
                tiles: made.coords.len(),
                dim: made.dim,
                pixel_size_um: um,
            }))
        }
        other => Err(format!("no step {other:?} here")),
    }
}

/// The encoders among the models in these folders.
pub(crate) fn encoders(models: &[PathBuf]) -> Vec<String> {
    let cards = patina_analysis::embed::installed(models).into_iter();
    cards.map(|c| c.name).collect()
}

/// Where large results of the slide at `uri` go.
fn results_for(uri: &str, tools: &Tools) -> Result<PathBuf, String> {
    let location = patina_slide::locations::location_of(uri);
    let own = location.as_ref().and_then(|l| l.results.clone());
    own.or_else(|| tools.results.clone()).ok_or_else(|| {
        let name = location.map_or_else(|| uri.to_owned(), |l| l.name.clone());
        format!("set results_in for the storage location {name}, where embeddings are written")
    })
}

/// An id as the name of a file or folder.
fn plain(id: &str) -> String {
    let keep = |c: char| c.is_ascii_alphanumeric() || "-_.".contains(c);
    let name: String = id.chars().map(|c| if keep(c) { c } else { '_' }).collect();
    // Never `..`, or a hidden file.
    format!("{}{}", if name.starts_with('.') { "_" } else { "" }, name)
}

fn checksum(path: &Path) -> std::io::Result<(u64, String)> {
    use sha2::Digest;
    use std::io::Read;
    let mut f = std::fs::File::open(path)?;
    let mut hash = sha2::Sha256::new();
    let mut buf = vec![0; 1 << 20];
    let mut bytes = 0;
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
        bytes += n as u64;
    }
    let hex = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    Ok((bytes, hex))
}

pub(crate) fn channel_names(channels: &Channels) -> Vec<String> {
    match channels {
        Channels::Multi { channels, .. } => channels.iter().map(|c| c.name.clone()).collect(),
        Channels::Rgb => Vec::new(),
    }
}

/// A file this computer has, or a slide it streams.
pub(crate) fn readable(uri: &str) -> Result<(), String> {
    crate::server::not_personal(uri)?;
    if patina_slide::is_stream_url(uri) || Path::new(uri).exists() {
        Ok(())
    } else {
        Err("not a file on this server".into())
    }
}

/// The PHI rules as the job carries them: a shipped set by name, or the text
/// of the site's own file.
fn rules_of(v: &Value) -> Result<patina_phi::Rules, String> {
    match v["site"].as_str() {
        Some(text) => patina_phi::Rules::with_site(text),
        None => patina_phi::Rules::load(v["name"].as_str().unwrap_or_default()),
    }
}

/// [`compute`], where a crash or an error is the slide's outcome. `None`
/// when cancelled.
pub(crate) fn outcome(
    progress: &Progress,
    f: impl FnOnce() -> Result<Outcome, String>,
) -> Option<Outcome> {
    let r = catch_unwind(AssertUnwindSafe(f))
        .unwrap_or_else(|_| Err("the program crashed on this slide".into()));
    if progress.cancelled() {
        return None;
    }
    Some(r.unwrap_or_else(Outcome::Failed))
}

/// Whether a claimed job is a batch of slides.
pub(crate) fn is_batch(job: &Value) -> bool {
    job["task"]["slides"].is_array()
}

/// Run a claimed batch on this worker, sending each slide's result.
pub(crate) fn run(
    client: &Client,
    name: &str,
    job: &Value,
    tools: &Tools,
) -> Result<String, String> {
    let id = job["id"].as_str().unwrap_or_default();
    let kind = job["kind"].as_str().unwrap_or_default();
    let task = &job["task"];
    let slides: Vec<SlideTask> =
        serde_json::from_value(task["slides"].clone()).map_err(|e| format!("slides: {e}"))?;
    let finished: HashSet<&str> = job["finished"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let all = slides.len();
    let mut sent = 0;
    for (i, s) in slides.iter().enumerate() {
        if finished.contains(s.slide.as_str()) {
            continue;
        }
        let progress = Arc::new(Progress::new());
        let at = format!("/api/v1/worker/jobs/{id}/slides/{}", urlencode(&s.slide));
        let who = urlencode(name);
        let cells = || client.get_bytes(&format!("{at}/detections?name={who}"));
        // One slide says how far it is itself; several, which one it is.
        let say = move |p: &Progress| match (all, p.message()) {
            (1, m) => (p.counts(), m),
            (_, m) if m.is_empty() => ((i, all), format!("Slide {} of {all}", i + 1)),
            (_, m) => ((i, all), format!("Slide {} of {all}: {m}", i + 1)),
        };
        let out = reporting(client, name, id, None, &progress, say, || {
            outcome(&progress, || {
                let mut s = s.clone();
                s.at = s.uri.clone();
                // The PHI check reads little, and the slide's own address.
                if kind != PHI_CHECK {
                    let reading = crate::nearer::For {
                        client,
                        name,
                        job: id,
                        slide: &s.slide,
                        all_of_it: matches!(kind, DETECT | MEASURE | EMBED),
                    };
                    s.uri = reading.place(&s.uri, &|m| {
                        progress.set_message(m);
                        !progress.cancelled()
                    });
                }
                compute(
                    kind,
                    job["detector"].as_str(),
                    task,
                    &s,
                    tools,
                    &cells,
                    &progress,
                )
            })
        });
        let Some(mut out) = out else {
            return Err(CANCELLED.into());
        };
        if let Outcome::Cells(d) = &mut out {
            *d = stamped(d, |run| {
                run.insert("worker".into(), json!(name));
                run.insert("device".into(), json!(patina_analysis::device::describe()));
            })?;
        }
        client.post_bytes(&format!("{at}?name={who}"), out.encode()?)?;
        sent += 1;
    }
    Ok(format!("sent the results of {sent} slides"))
}

/// Add to the record of the run that made these cells.
pub(crate) fn stamped(
    cells: &[u8],
    f: impl FnOnce(&mut serde_json::Map<String, Value>),
) -> Result<Vec<u8>, String> {
    let mut d = Detections::decode(cells)?;
    if let Some(run) = d.runs.first_mut().and_then(Value::as_object_mut) {
        f(run);
    }
    Ok(d.encode())
}

// ---------------------------------------------------------------------
// The server's side.

/// What is run, for [`Server::start_step`].
#[derive(Debug, Clone, Default)]
pub(crate) struct Step {
    pub kind: &'static str,
    /// What the job list calls it: "Slide QC".
    pub label: String,
    pub detector: Option<String>,
    pub params: Value,
}

impl Step {
    pub fn phi_check() -> Self {
        Self {
            kind: PHI_CHECK,
            label: "PHI check".into(),
            ..Self::default()
        }
    }

    pub fn slide_qc(options: &patina_phi::qc::Options) -> Self {
        Self {
            kind: SLIDE_QC,
            label: "Slide QC".into(),
            params: options.to_params(),
            ..Self::default()
        }
    }

    /// The same for every run of the same program with the same settings;
    /// kept with the cells it finds.
    fn mark(&self) -> String {
        use sha2::Digest;
        let what = json!([self.kind, self.detector, self.params]).to_string();
        let hash = sha2::Sha256::digest(what.as_bytes());
        hash.iter().take(8).map(|b| format!("{b:02x}")).collect()
    }
}

fn count(n: usize) -> String {
    format!("{n} slide{}", if n == 1 { "" } else { "s" })
}

impl Server {
    /// Start `step` on slides (id, path) of a project, each where
    /// [`crate::analysis::place`] says. Returns the jobs, which share a run
    /// id; slides that may not run anywhere are in a job that failed.
    pub(crate) async fn start_step(
        self: &Arc<Self>,
        user: &User,
        project: &str,
        step: Step,
        slides: Vec<(String, String)>,
    ) -> Vec<JobStatus> {
        let run = format!(
            "r{}{}",
            crate::jobs::short_random(),
            crate::jobs::short_random()
        );
        // By storage location and tag, which are what decide the place.
        let ids: Vec<String> = slides.iter().map(|(id, _)| id.clone()).collect();
        let tags = self.tags_of(user, project, &ids).await;
        let mut groups: BTreeMap<_, Vec<(String, String)>> = BTreeMap::new();
        for (s, tag) in slides.into_iter().zip(tags) {
            let at = patina_slide::locations::name_in(&s.1).map(str::to_owned);
            groups
                .entry((at, tag.class, tag.sensitive))
                .or_default()
                .push(s);
        }
        let mut here = Vec::new();
        let mut jobs = Vec::new();
        for ((location, class, sensitive), slides) in groups {
            let tag = Tag { class, sensitive };
            let uri = slides[0].1.clone();
            let at =
                crate::analysis::place(self, &uri, tag, step.kind, step.detector.as_deref()).await;
            match at {
                Ok((false, _)) => here.extend(slides),
                Ok((true, placement)) => {
                    let size = BATCH.max(slides.len().div_ceil(MOST_JOBS));
                    for batch in slides.chunks(size) {
                        let mut task = self
                            .batch(user, project, &step, batch, &run, &placement)
                            .await;
                        task["data"] = json!(tag);
                        let spec = self.spec(user, project, &step, batch, location.clone(), task);
                        let job = self.jobs.run(move |jobs| jobs.submit_remote(spec));
                        jobs.push(job.await.status());
                    }
                }
                Err(e) => {
                    let task = json!({ "run": run, "placement": "nowhere", "data": tag });
                    self.log_refused(user, project, &slides, &location, tag, &e.message)
                        .await;
                    let spec = self.spec(user, project, &step, &slides, location, task);
                    let why = e.message;
                    jobs.push(self.jobs.submit(spec, Box::new(move |_| Err(why))).status());
                }
            }
        }
        if !here.is_empty() {
            let mut task = self
                .batch(user, project, &step, &here, &run, "on the server")
                .await;
            let work = match step.kind {
                PHI_CHECK => {
                    // Enough to start again after a restart.
                    let ids: Vec<&str> = here.iter().map(|(id, _)| id.as_str()).collect();
                    task = json!({ "slides": ids, "run": run });
                    self.phi_work(user.login.clone(), project.to_owned(), here.clone())
                }
                _ => self.work(user.clone(), project.to_owned(), step.clone(), &task, false),
            };
            let spec = self.spec(user, project, &step, &here, None, task);
            jobs.push(self.jobs.submit(spec, work).status());
        }
        jobs
    }

    fn spec(
        &self,
        user: &User,
        project: &str,
        step: &Step,
        slides: &[(String, String)],
        location: Option<String>,
        task: Value,
    ) -> JobSpec {
        JobSpec {
            kind: step.kind.into(),
            user: user.login.clone(),
            project: Some(project.to_owned()),
            slide: (slides.len() == 1).then(|| slides[0].0.clone()),
            label: match step.kind {
                PHI_CHECK => format!("Check {} for PHI", count(slides.len())),
                _ => format!("{} on {}", step.label, count(slides.len())),
            },
            detector: step.detector.clone(),
            region: None,
            location,
            task: Some(task),
        }
    }

    /// What a worker, or this server after a restart, needs to do a batch.
    async fn batch(
        &self,
        user: &User,
        project: &str,
        step: &Step,
        slides: &[(String, String)],
        run: &str,
        placement: &str,
    ) -> Value {
        let mut records = std::collections::HashMap::new();
        if matches!(step.kind, DETECT | MEASURE | EMBED | SLIDE_QC)
            && let Ok((_, _, h)) = self.visible(user, project).await
        {
            for (id, _) in slides {
                if let Ok(s) = h.store.get_slide(&p_id(&h), id).await {
                    records.insert(id.clone(), for_job(s));
                }
            }
        }
        let list: Vec<SlideTask> = slides
            .iter()
            .map(|(id, uri)| SlideTask {
                slide: id.clone(),
                uri: uri.clone(),
                at: String::new(),
                record: records.remove(id),
            })
            .collect();
        let mut task = json!({
            "slides": list, "params": step.params, "run": run, "placement": placement,
            "mark": step.mark(),
        });
        if step.kind == EMBED {
            task["project"] = json!(project);
        }
        if step.kind == PHI_CHECK {
            let rules = &self.config().phi.rules;
            // Its own file is not on the worker.
            task["rules"] = match std::fs::read_to_string(rules.trim()) {
                Ok(text) => json!({ "site": text }),
                Err(_) => json!({ "name": rules }),
            };
            task["ocr"] = json!(crate::phi::reader(&self.models_dir()).is_some());
        }
        task
    }

    /// The work of a batch on this server. `resumed`: leave out slides done
    /// before a restart.
    fn work(
        self: &Arc<Self>,
        user: User,
        project: String,
        step: Step,
        task: &Value,
        resumed: bool,
    ) -> Work {
        let (server, task) = (self.clone(), task.clone());
        Box::new(move |progress: &Progress| {
            let slides: Vec<SlideTask> = serde_json::from_value(task["slides"].clone())
                .map_err(|e| format!("slides: {e}"))?;
            let detectors = server.detectors();
            let models = server.model_dirs();
            let tools = Tools {
                detectors: &detectors,
                models: &models,
                results: Some(server.config().data_dir.join("results")),
            };
            let all = slides.len();
            let several = all > 1;
            if several {
                progress.set_total(all);
            }
            let mut done = Vec::new();
            for (i, s) in slides.into_iter().enumerate() {
                let s = &SlideTask {
                    at: s.uri.clone(),
                    ..s
                };
                if progress.cancelled() {
                    return Err(CANCELLED.into());
                }
                if resumed && server.is_done(&user, &project, &step, &s.slide) {
                    done.push(json!({ "slide": s.slide, "unchanged": true }));
                    continue;
                }
                let cells = || {
                    let d = server.read_detections(&user, &project, &s.slide)?;
                    Ok(d.encode())
                };
                if several {
                    progress.set_message(format!("Slide {} of {all}", i + 1));
                }
                // Several slides are counted, not the tiles of each.
                let own = Progress::new();
                let p = if several { &own } else { progress };
                let det = step.detector.as_deref();
                let out = std::thread::scope(|scope| {
                    let run = scope.spawn(|| {
                        outcome(p, || compute(step.kind, det, &task, s, &tools, &cells, p))
                    });
                    while !run.is_finished() {
                        if progress.cancelled() {
                            own.cancel();
                        }
                        std::thread::sleep(std::time::Duration::from_millis(20));
                    }
                    run.join().unwrap_or(None)
                });
                let Some(out) = out else {
                    return Err(CANCELLED.into());
                };
                done.push(server.keep(&user.login, &project, &s.slide, &task, out));
                if several {
                    progress.set_done(i + 1);
                }
            }
            summary(step.kind, done)
        })
    }

    /// Start a batch again after a restart.
    pub(crate) fn step_again(self: &Arc<Self>, job: &Job) -> Option<Work> {
        let spec = &job.spec;
        let task = spec.task.as_ref().filter(|t| t["slides"].is_array())?;
        let step = Step {
            kind: KINDS.into_iter().find(|k| *k == spec.kind)?,
            label: String::new(),
            detector: spec.detector.clone(),
            params: task["params"].clone(),
        };
        let user = wait(self.db.user_by_login(&spec.user)).ok()?;
        Some(self.work(user, spec.project.clone()?, step, task, true))
    }

    /// Store what a step made of a slide, as the person who started it, and
    /// say what that was.
    fn keep(
        self: &Arc<Self>,
        login: &str,
        project: &str,
        slide: &str,
        task: &Value,
        out: Outcome,
    ) -> Value {
        let kept = match out {
            Outcome::Failed(e) => Err(e),
            Outcome::Cells(d) => self.keep_cells(login, project, slide, task, &d),
            Outcome::Measured { columns, rows } => {
                let ids: Vec<u64> = rows.iter().map(|(id, _)| *id).collect();
                let rows = rows.into_iter().map(|(_, v)| v).enumerate().collect();
                self.update_detections(login, project, slide, |d| {
                    merge_measurements(d, &ids, &columns, rows)
                })
                .map(|((cells, columns, gating), _)| {
                    let mut r = json!({ "cells": cells, "columns": columns });
                    if let Some(g) = gating {
                        r["gating_error"] = json!(g);
                    }
                    r
                })
            }
            Outcome::Qc(r) => self.keep_qc(login, project, slide, &r, &task["params"][FOR_RUN]),
            Outcome::Phi(r) => self.keep_phi(login, project, slide, &r),
            Outcome::Embedded(f) => self.keep_embedding(login, project, slide, task, &f),
        };
        let mut v = kept.unwrap_or_else(|e| json!({ "error": e }));
        v["slide"] = json!(slide);
        v
    }

    fn keep_cells(
        &self,
        login: &str,
        project: &str,
        slide: &str,
        task: &Value,
        cells: &[u8],
    ) -> Result<Value, String> {
        let mut found = Detections::decode(cells)?;
        if let Some(run) = found.runs.first_mut().and_then(Value::as_object_mut) {
            run.insert("mark".into(), task["mark"].clone());
        }
        // The whole slide: these replace every cell there was.
        let all = Region::rect(f64::MIN, f64::MIN, f64::MAX, f64::MAX);
        let out = crate::worker::output_of(found);
        let mut r = self.put_cells(login, project, slide, &all, out)?;
        // Of use only to a window that is following the job.
        if let Some(r) = r.as_object_mut() {
            r.remove("before_fingerprint");
            r.remove("after_fingerprint");
        }
        Ok(r)
    }

    /// Keep where a slide's embedding is, with the slide.
    fn keep_embedding(
        &self,
        login: &str,
        project: &str,
        slide: &str,
        task: &Value,
        file: &EmbeddingFile,
    ) -> Result<Value, String> {
        let pairs = file.pairs(json!({ "mark": task["mark"], "data": task["data"] }));
        let user = wait(self.db.user_by_login(login)).map_err(|e| e.to_string())?;
        let (h, _g, _) =
            wait(self.writable(&user, project, Action::Annotate)).map_err(|e| e.message)?;
        let slides = [slide.to_owned()];
        wait(
            h.store
                .set_metadata(&p_id(&h), &slides, SOURCE_EMBEDDING, &pairs),
        )
        .map_err(|e| e.to_string())?;
        Ok(json!(file))
    }

    /// Whether the slide's stored result was made by this step with these
    /// settings.
    fn is_done(&self, user: &User, project: &str, step: &Step, slide: &str) -> bool {
        let record = || {
            let (_, _, h) = wait(self.visible(user, project)).ok()?;
            wait(h.store.get_slide(&p_id(&h), &slide.to_owned())).ok()
        };
        match step.kind {
            DETECT => {
                let mark = step.mark();
                self.read_detections(user, project, slide)
                    .is_ok_and(|d| d.runs.last().is_some_and(|r| r["mark"] == mark.as_str()))
            }
            EMBED => {
                let Some(s) = record() else { return false };
                let key = format!(
                    "{KEY_EMBEDDING}{}",
                    step.detector.as_deref().unwrap_or_default()
                );
                let mark = step.mark();
                s.metadata.iter().any(|kv| {
                    kv.source == SOURCE_EMBEDDING
                        && kv.key == key
                        && serde_json::from_str::<Value>(&kv.value)
                            .is_ok_and(|r| r["mark"] == mark.as_str())
                })
            }
            SLIDE_QC => {
                let Some(s) = record() else { return false };
                let is = |key: &str, value: &str| {
                    s.metadata
                        .iter()
                        .any(|kv| kv.source == "qc" && kv.key == key && kv.value == value)
                };
                let Ok(o) = patina_phi::qc::Options::from_params(&step.params) else {
                    return false;
                };
                let size = patina_phi::qc::round(o.min_part_mm2, 4);
                (is("QC rules", patina_phi::qc::RULES) && is("QC smallest piece mm2", &size))
                    || o.multiplex
                        .is_some_and(|m| is(patina_phi::qc::KEY_MADE_WITH, &m.fingerprint()))
            }
            PHI_CHECK => {
                let Some(r) = record().and_then(|s| patina_phi::record::stored_report(&s)) else {
                    return false;
                };
                let ocr = crate::phi::reader(&self.models_dir()).is_some();
                self.config()
                    .phi
                    .load_rules()
                    .is_ok_and(|now| now.version == r.rules_version)
                    && (r.engines.contains_key("ocr") || !ocr)
            }
            _ => false,
        }
    }
}

/// A job's result, from those of its slides.
fn summary(kind: &str, slides: Vec<Value>) -> Result<Value, String> {
    let error = |v: &Value| v["error"].as_str().map(str::to_owned);
    let failed = slides.iter().filter(|s| error(s).is_some()).count();
    if matches!(kind, DETECT | MEASURE | EMBED) {
        // Nothing came of it.
        if failed == slides.len()
            && let Some(e) = slides.first().and_then(error)
        {
            return Err(e);
        }
        if let [one] = &slides[..] {
            let mut one = one.clone();
            if let Some(o) = one.as_object_mut() {
                o.remove("slide");
            }
            return Ok(one);
        }
    }
    // Those that failed were neither checked nor measured.
    let worked = slides.len() - failed;
    let mut r = match kind {
        PHI_CHECK => json!({
            "checked": worked,
            "flagged": slides.iter().filter(|s| s["status"] == "flagged").count(),
        }),
        SLIDE_QC => json!({ "measured": worked }),
        _ => json!({}),
    };
    r["failed"] = json!(failed);
    r["slides"] = json!(slides);
    Ok(r)
}

/// The slides a job's task names.
pub(crate) fn named_in(job: &Job) -> Vec<String> {
    let task = job.spec.task.as_ref();
    task.and_then(|t| t["slides"].as_array())
        .into_iter()
        .flatten()
        .filter_map(|s| s["slide"].as_str().or(s.as_str()).map(str::to_owned))
        .collect()
}

/// The job `worker` holds, if `slide` is one of its batch.
async fn holding(st: &Arc<Server>, id: &str, worker: &str, slide: &str) -> ApiResult<Arc<Job>> {
    let (id, worker) = (id.to_owned(), worker.to_owned());
    let held = st.jobs.run(move |jobs| jobs.holding(&id, &worker));
    let job = held.await.map_err(conflict)?;
    if !named_in(&job).iter().any(|s| s == slide) {
        return Err(ApiError::bad(format!(
            "slide {slide} is not in job {}",
            job.id
        )));
    }
    Ok(job)
}

#[utoipa::path(
    post,
    path = "/api/v1/worker/jobs/{id}/slides/{slide}",
    tag = "jobs",
    summary = "Workers: send one slide's result of a job over several slides; the last one finishes the job",
    params(("id" = String, Path, description = "Job id"), ("slide" = String, Path, description = "Slide id"), ("name" = Option<String>, Query, description = "The worker's name, as it claimed the job")),
    request_body(content = Vec<u8>, content_type = "application/octet-stream", description = "A line of JSON (`kind`, and `report`, `columns` or `error`), then the cells or measurements"),
    responses((status = 200, body = JobStatus), (status = 400, description = "Not a result of this job", body = ErrorBody), (status = 403, description = "Not a worker", body = ErrorBody), (status = 409, description = "Not this worker's job", body = ErrorBody))
)]
pub(crate) async fn slide_result(
    State(st): St,
    HasJob(login): HasJob,
    UrlPath((id, slide)): UrlPath<(String, String)>,
    Query(q): Query<Named>,
    body: Bytes,
) -> ApiResult<Json<JobStatus>> {
    let name = worker_name(&login, q.name.as_deref());
    let job = holding(&st, &id, &name, &slide).await?;
    // Sent twice, because the first answer got lost.
    if job.finished_slides().contains(&slide) {
        return Ok(Json(job.status()));
    }
    let out = Outcome::decode(&body).map_err(ApiError::bad)?;
    if out.kind().is_some_and(|k| k != job.spec.kind) {
        return Err(ApiError::bad(format!("job {id} is {}", job.spec.kind)));
    }
    let Some(project) = job.spec.project.clone() else {
        return Err(ApiError::bad(format!("job {id} is of no project")));
    };
    let server = st.clone();
    let status = tokio::task::spawn_blocking(move || {
        let task = job.spec.task.clone().unwrap_or_default();
        let kept = server.keep(&job.spec.user, &project, &slide, &task, out);
        let done = server.jobs.add_slide(&id, &name, kept)?;
        if done.len() < named_in(&job).len() {
            return Ok(job.status());
        }
        let result = summary(&job.spec.kind, done);
        server.jobs.complete(&id, &name, result).map(|j| j.status())
    });
    let status = status.await.map_err(ApiError::internal)?;
    Ok(Json(status.map_err(conflict)?))
}

#[utoipa::path(
    get,
    path = "/api/v1/worker/jobs/{id}/slides/{slide}/detections",
    tag = "jobs",
    summary = "Workers: the stored cells of a slide of a measuring job",
    params(("id" = String, Path, description = "Job id"), ("slide" = String, Path, description = "Slide id"), ("name" = Option<String>, Query, description = "The worker's name, as it claimed the job")),
    responses((status = 200, body = Vec<u8>, content_type = "application/octet-stream"), (status = 403, description = "Not a worker", body = ErrorBody), (status = 409, description = "Not this worker's job", body = ErrorBody))
)]
pub(crate) async fn slide_cells(
    State(st): St,
    HasJob(login): HasJob,
    UrlPath((id, slide)): UrlPath<(String, String)>,
    Query(q): Query<Named>,
) -> ApiResult<Response> {
    let name = worker_name(&login, q.name.as_deref());
    let job = holding(&st, &id, &name, &slide).await?;
    let project = job.spec.project.clone().unwrap_or_default();
    let user = st.db.user_by_login(&job.spec.user).await?;
    let server = st.clone();
    let cells = tokio::task::spawn_blocking(move || {
        let d = server.read_detections(&user, &project, &slide)?;
        Ok(d.encode())
    });
    let cells: Result<Vec<u8>, String> = cells.await.map_err(ApiError::internal)?;
    let cells = cells.map_err(ApiError::bad)?;
    let kind = [(axum::http::header::CONTENT_TYPE, "application/octet-stream")];
    Ok((StatusCode::OK, kind, cells).into_response())
}

// ---- runs ----

/// A step over many slides.
#[derive(Deserialize, utoipa::ToSchema)]
#[schema(as = StepRun)]
pub(crate) struct RunBody {
    /// `detect`, `measure`, `slide_qc` or `phi_check`.
    step: String,
    /// Slide ids; all of the project's when left out.
    #[serde(default)]
    slides: Vec<String>,
    /// For `detect`: which detector (see `/analysis/detectors`). For
    /// `embed`: which encoder, `dinov2-small` when left out.
    #[serde(default)]
    detector: Option<String>,
    /// The step's settings: the detector's, the measuring's, `min_part_mm2`
    /// for slide QC, or `pixel_size_um`, `min_tissue` and `tiles` (at most so many,
    /// drawn by chance) for embedding.
    #[serde(default)]
    params: Option<Value>,
    /// Also do slides that have this step's result with these settings.
    #[serde(default)]
    again: bool,
}

#[utoipa::path(
    post,
    path = "/api/v1/projects/{p}/runs",
    tag = "jobs",
    summary = "Run a step (cell detection, measuring, slide QC, PHI check, embedding) on many slides, each near its data; slides already done with the same settings are left out",
    params(("p" = String, Path, description = "Project id")),
    request_body = RunBody,
    responses((status = 200, body = serde_json::Value, description = "`run` (its id), `jobs`, `slides` started and `unchanged` slide ids"), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn start_run(
    State(st): St,
    c: Caller,
    UrlPath(p): UrlPath<String>,
    Json(body): Json<RunBody>,
) -> ApiResult<Json<Value>> {
    let Some(kind) = KINDS.into_iter().find(|k| *k == body.step) else {
        return Err(ApiError::bad(format!(
            "no step {:?}; use {}",
            body.step,
            KINDS.join(", ")
        )));
    };
    let limits = &st.config().limits;
    if (limits.analysis_admins_only || limits.detection.is_some()) && !c.user.admin {
        return Err(ApiError::forbidden(
            "Runs over many slides are not open to everyone on this server",
        ));
    }
    let (_, access, h) = st.visible(&c.user, &p).await?;
    access
        .check(Action::Annotate)
        .map_err(|e| ApiError::forbidden(format!("a run stores results: {e}")))?;
    let params = body.params.unwrap_or_else(|| json!({}));
    let step = match kind {
        PHI_CHECK => Step::phi_check(),
        SLIDE_QC => {
            Step::slide_qc(&patina_phi::qc::Options::from_params(&params).map_err(ApiError::bad)?)
        }
        EMBED => {
            let id = body
                .detector
                .unwrap_or_else(|| patina_analysis::dinov2::SMALL.to_owned());
            let params =
                patina_analysis::embed::Params::from_value(&params).map_err(ApiError::bad)?;
            Step {
                kind,
                label: format!("Embed tissue with {id}"),
                params: params.to_value(),
                detector: Some(id),
            }
        }
        MEASURE => Step {
            kind,
            label: "Measure cell compartments".into(),
            params,
            detector: None,
        },
        _ => {
            let id = body
                .detector
                .ok_or_else(|| ApiError::bad("detector is required (see list_detectors)"))?;
            // A worker may have one that the server has not.
            let label = st
                .detector(&id)
                .map_or(id.clone(), |d| d.label().to_owned());
            Step {
                kind,
                label,
                params,
                detector: Some(id),
            }
        }
    };
    let all = h
        .store
        .query_slides(&p_id(&h), &SlideQuery::default())
        .await?;
    let wanted: HashSet<&str> = body.slides.iter().map(String::as_str).collect();
    if let Some(w) = wanted.iter().find(|w| !all.iter().any(|s| s.id == **w)) {
        return Err(ApiError::not_found(format!("slide {w}")));
    }
    let slides: Vec<(String, String)> = all
        .into_iter()
        .filter(|s| wanted.is_empty() || wanted.contains(s.id.as_str()))
        .map(|s| (s.id, s.uri))
        .collect();
    if slides.is_empty() {
        return Err(ApiError::bad("the project has no slides"));
    }
    let (unchanged, left): (Vec<_>, Vec<_>) = if body.again {
        (Vec::new(), slides)
    } else {
        let (server, user, project, step) = (st.clone(), c.user.clone(), p.clone(), step.clone());
        tokio::task::spawn_blocking(move || {
            slides
                .into_iter()
                .partition(|(id, _)| server.is_done(&user, &project, &step, id))
        })
        .await
        .map_err(ApiError::internal)?
    };
    let n = left.len();
    let detail = json!({
        "step": kind, "detector": step.detector, "params": step.params,
        "slides": n, "unchanged": unchanged.len(),
    });
    let jobs = if left.is_empty() {
        Vec::new()
    } else {
        st.start_step(&c.user, &p, step, left).await
    };
    let run = jobs.first().and_then(|j| j.run.clone());
    let mut logged = detail;
    logged["run"] = json!(run);
    st.audit(&c.user, "run_start", Some(&p), None, logged).await;
    let unchanged: Vec<String> = unchanged.into_iter().map(|(id, _)| id).collect();
    Ok(Json(json!({
        "run": run, "slides": n, "unchanged": unchanged, "jobs": jobs,
    })))
}

/// The jobs of a run, oldest first.
async fn jobs_of(st: &Arc<Server>, c: &Caller, p: &str, run: &str) -> ApiResult<Vec<Arc<Job>>> {
    st.visible(&c.user, p).await?;
    let mut jobs = st.jobs.run(|jobs| jobs.list()).await;
    jobs.retain(|j| j.spec.project.as_deref() == Some(p) && j.run() == Some(run));
    jobs.reverse();
    if jobs.is_empty() {
        return Err(ApiError::not_found(format!("run {run}")));
    }
    Ok(jobs)
}

/// How a run is getting on.
fn run_json(run: &str, jobs: &[Arc<Job>]) -> Value {
    let status: Vec<JobStatus> = jobs.iter().map(|j| j.status()).collect();
    let has = |s: &str| status.iter().any(|j| j.state == s);
    let state = if status.iter().any(|j| !j.finished()) {
        if has("queued") && status.iter().all(|j| j.finished() || j.state == "queued") {
            "queued"
        } else {
            "running"
        }
    } else if has("failed") {
        "failed"
    } else if has("cancelled") {
        "cancelled"
    } else {
        "done"
    };
    let mut slides = 0;
    let mut done = 0;
    let mut errors = Vec::new();
    for (job, s) in jobs.iter().zip(&status) {
        let n = named_in(job).len();
        slides += n;
        if let Some(e) = &s.error {
            errors.push(json!({ "job": s.id, "slides": named_in(job), "error": e }));
        }
        match s.result["slides"].as_array() {
            Some(list) => {
                done += list.len();
                for one in list.iter().filter(|v| v["error"].is_string()) {
                    errors.push(json!({ "slide": one["slide"], "error": one["error"] }));
                }
            }
            None if s.state == "done" => done += n,
            // A job on this server says how far it is only by its count.
            None if n > 1 && !s.finished() => done += s.done.min(n),
            None => {}
        }
    }
    json!({
        "run": run,
        "step": jobs.first().map(|j| j.spec.kind.clone()),
        "detector": jobs.first().and_then(|j| j.spec.detector.clone()),
        "state": state,
        "slides": slides,
        "done": done,
        "errors": errors,
        "jobs": status.iter().map(|s| json!({
            "id": s.id, "state": s.state, "done": s.done, "total": s.total,
            "location": s.location, "worker": s.worker, "message": s.message,
            "placement": s.placement, "seconds": s.seconds,
        })).collect::<Vec<_>>(),
    })
}

#[utoipa::path(
    get,
    path = "/api/v1/projects/{p}/runs/{run}",
    tag = "jobs",
    summary = "How a run over many slides is getting on: slides done, errors, and its jobs with where each runs",
    params(("p" = String, Path, description = "Project id"), ("run" = String, Path, description = "Run id")),
    responses((status = 200, body = serde_json::Value), (status = 401, description = "Not signed in", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn get_run(
    State(st): St,
    c: Caller,
    UrlPath((p, run)): UrlPath<(String, String)>,
) -> ApiResult<Json<Value>> {
    let jobs = jobs_of(&st, &c, &p, &run).await?;
    Ok(Json(run_json(&run, &jobs)))
}

#[utoipa::path(
    post,
    path = "/api/v1/projects/{p}/runs/{run}/cancel",
    tag = "jobs",
    summary = "Cancel what is left of a run; finished slides keep their results",
    params(("p" = String, Path, description = "Project id"), ("run" = String, Path, description = "Run id")),
    responses((status = 200, body = serde_json::Value), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn cancel_run(
    State(st): St,
    c: Caller,
    UrlPath((p, run)): UrlPath<(String, String)>,
) -> ApiResult<Json<Value>> {
    let jobs = jobs_of(&st, &c, &p, &run).await?;
    if !c.user.admin && jobs.iter().any(|j| j.spec.user != c.user.login) {
        return Err(ApiError::forbidden("only who started a run cancels it"));
    }
    let left: Vec<Arc<Job>> = jobs.iter().filter(|j| !j.is_finished()).cloned().collect();
    if !left.is_empty() {
        st.jobs
            .run(move |jobs| {
                for j in &left {
                    jobs.cancel(j);
                }
            })
            .await;
        st.audit(&c.user, "run_cancel", Some(&p), None, json!({ "run": run }))
            .await;
    }
    let jobs = jobs_of(&st, &c, &p, &run).await?;
    Ok(Json(run_json(&run, &jobs)))
}

pub(crate) fn routes() -> Router<Arc<Server>> {
    let slide = "/api/v1/worker/jobs/{id}/slides/{slide}";
    Router::new()
        .route(slide, post(slide_result))
        .route(&format!("{slide}/detections"), get(slide_cells))
        .route("/api/v1/projects/{p}/runs", post(start_run))
        .route("/api/v1/projects/{p}/runs/{run}", get(get_run))
        .route("/api/v1/projects/{p}/runs/{run}/cancel", post(cancel_run))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #883: the names that a dataset gives the channels were lost.
    #[test]
    fn a_job_hears_the_datasets_names_and_nothing_about_the_patient() {
        use patina_core::project::KeyValue;
        let pair = |source: &str, key: &str, value: &str| KeyValue {
            source: source.into(),
            key: key.into(),
            value: value.into(),
        };
        let mapping = patina_core::mapping::KEY_MAPPING;
        let s = for_job(Slide {
            description: "for the tumour board".into(),
            tags: vec!["urgent".into()],
            metadata: vec![
                pair("user", "Patient", "P-1"),
                pair(patina_core::mapping::SOURCE_MAPPING, mapping, "{}"),
            ],
            ..Slide::default()
        });
        let keys: Vec<&str> = s.metadata.iter().map(|kv| kv.key.as_str()).collect();
        assert_eq!(keys, [mapping]);
        assert!(s.description.is_empty() && s.tags.is_empty());
    }

    #[test]
    fn slides_that_failed_are_not_counted_as_done() {
        let slides = vec![
            json!({ "slide": "1", "status": "flagged" }),
            json!({ "slide": "2", "error": "not a file on this server" }),
        ];
        let qc = summary(SLIDE_QC, slides.clone()).unwrap();
        assert_eq!((&qc["measured"], &qc["failed"]), (&json!(1), &json!(1)));
        let phi = summary(PHI_CHECK, slides).unwrap();
        assert_eq!((&phi["checked"], &phi["failed"]), (&json!(1), &json!(1)));
    }

    #[test]
    fn measurements_survive_the_journey() {
        let sent = Outcome::Measured {
            columns: vec!["Nucleus: CD3 mean".into(), "Cell: CD3 mean".into()],
            rows: vec![(7, vec![1.5, f32::NAN]), (u64::MAX, vec![-0.0, 3e30])],
        };
        let Outcome::Measured { columns, rows } = Outcome::decode(&sent.encode().unwrap()).unwrap()
        else {
            panic!("another outcome");
        };
        assert_eq!(columns.len(), 2);
        assert_eq!((rows[0].0, rows[0].1[0]), (7, 1.5));
        assert!(rows[0].1[1].is_nan());
        assert_eq!(rows[1], (u64::MAX, vec![-0.0, 3e30]));
        assert!(Outcome::decode(b"{\"kind\":\"measure\",\"columns\":[\"a\"]}\n12345").is_err());
        assert!(Outcome::decode(b"{\"kind\":\"other\"}\n").is_err());
    }

    #[test]
    fn a_batch_with_errors_says_so() {
        let ok = json!({ "slide": "a", "objects": 3 });
        let bad = json!({ "slide": "b", "error": "no such file" });
        let r = summary(DETECT, vec![ok.clone(), bad.clone()]).unwrap();
        assert_eq!(
            (r["failed"].as_u64(), r["slides"].as_array().unwrap().len()),
            (Some(1), 2)
        );
        assert_eq!(
            summary(DETECT, vec![bad.clone()]).unwrap_err(),
            "no such file"
        );
        assert_eq!(summary(MEASURE, vec![ok]).unwrap(), json!({ "objects": 3 }));
        assert_eq!(summary(PHI_CHECK, vec![bad]).unwrap()["failed"], 1);
    }
}
