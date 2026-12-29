//! One detection job that several machines share: a whole slide, which would
//! take one of them hours.
//!
//! The job's task says into how many parts it goes, `"parts": {"of": 20,
//! "tiles": 12000}`, and each machine takes the one that has its number
//! (Cloud Run's `CLOUD_RUN_TASK_INDEX`). They all work out the same tiles from
//! the same slide, so nobody has to hand those out ([`Detector::detect_share`]).
//! The machine that is done last puts the parts together, so that the server,
//! which is small, never has the cells of a whole slide in memory one by one.
//!
//! The calls, besides those of any worker ([`crate::worker`]):
//!
//! - `POST jobs/{id}/pieces/{piece}?name=`: keep some bytes. Google Cloud takes
//!   32 MB in a request, so what is larger comes in several pieces.
//! - `GET jobs/{id}/pieces/{piece}?name=`: read them.
//! - `POST jobs/{id}/parts/{part}` `{name, pieces}`: the part is done, and in
//!   that many pieces. Answers `{"join": [[part, pieces], ...]}` to the last
//!   one, which now joins them, and `{"join": null}` to the others.
//! - `POST jobs/{id}/joined` `{name, pieces, bytes, objects}`: the cells of the
//!   whole slide are in the pieces `all-0`, `all-1` and so on. They take the
//!   place of those the slide had, which finishes the job.
//!
//! When a machine that had begun is silent for a [`LEASE`], the job fails and
//! the others are told to stop: what they find is of no use without its part,
//! and each costs. One that never began may still be waiting for its turn; if
//! it never comes, the others end, nobody reports any more, and the job fails
//! like any whose worker is gone.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::body::Bytes;
use axum::extract::{Path as UrlPath, Query, State};
use axum::routing::post;
use axum::{Json, Router};
use patina_core::analysis::CANCELLED;
use patina_core::{Detections, Detector, Progress, Region, Share, TileSource};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::docs::{Files, ShortTerm};
use crate::error::{ApiError, ApiResult, ErrorBody};
use crate::jobs::{GONE, Job, JobSpec, LEASE};
use crate::server::{Server, St};
use crate::sync::{Locked, runtime, wait};
use crate::worker::{Client, HasJob, Named, conflict, urlencode, worker_name};

/// Bytes in a piece at most.
const PIECE: usize = 16 << 20;

/// The most cells of one slide. To send them the server has them all in
/// memory, about a gigabyte for so many.
const MOST_CELLS: usize = 1_200_000;

/// What the parts of a job are kept as, for as long as a job can take.
const PARTS: &str = "detection_parts";
const PARTS_LAST: Duration = Duration::from_secs(24 * 3600);
/// How many tiles a part has done, for as long as its machine is not missed.
const HEARD: &str = "detection_heard";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Kept {
    /// The pieces there are, to delete them in the end.
    pieces: BTreeSet<String>,
    /// The parts that are done, and in how many pieces.
    done: BTreeMap<usize, usize>,
    /// The part that was done last.
    last: Option<usize>,
}

impl Kept {
    /// `part` is done. The parts to join, if it is for this one to do; also
    /// when it asks again, because it never got the answer.
    fn finish(&mut self, part: usize, pieces: usize, of: usize) -> Option<Vec<(usize, usize)>> {
        self.done.insert(part, pieces);
        if self.done.len() == of && self.last.is_none() {
            self.last = Some(part);
        }
        (self.last == Some(part)).then(|| self.done.iter().map(|(a, b)| (*a, *b)).collect())
    }
}

/// Whether machines share this job.
pub(crate) fn is_shared(spec: &JobSpec) -> bool {
    spec.task.as_ref().is_some_and(|t| t["parts"].is_object())
}

/// Of a job that machines share: how many parts it has, and tiles.
fn size(job: &Job) -> ApiResult<(usize, usize)> {
    let parts = job.spec.task.as_ref().map(|t| &t["parts"]);
    let n = |k: &str| Some(parts?[k].as_u64()? as usize);
    match (n("of"), n("tiles")) {
        (Some(of), Some(tiles)) if of > 0 => Ok((of, tiles)),
        _ => Err(ApiError::bad("nobody shares this job")),
    }
}

/// Where the parts are until they are joined, and how far each is.
pub(crate) struct Parts {
    files: Arc<dyn Files>,
    /// The machines this server heard of, by job and part. One that starts
    /// again may forget them: they report again.
    heard: Mutex<HashMap<String, BTreeMap<usize, Heard>>>,
}

/// What a machine said last, and when.
struct Heard {
    tiles: usize,
    at: Instant,
}

fn file(job: &str, piece: &str) -> String {
    format!("parts/{job}/{piece}")
}

impl Parts {
    pub(crate) fn new(files: Arc<dyn Files>) -> Self {
        Self {
            files,
            heard: Mutex::default(),
        }
    }

    /// Note that `part` has done so many tiles. Returns how many all of them
    /// have, and a part that has more to do and was silent for a [`LEASE`], if
    /// any. `whole` says how many tiles a part has.
    fn so_far(
        &self,
        job: &str,
        (part, tiles): (usize, usize),
        now: Instant,
        whole: impl Fn(usize) -> usize,
    ) -> (usize, Option<usize>) {
        let mut heard = self.heard.locked();
        let of_job = heard.entry(job.to_owned()).or_default();
        // Nobody was heard for a while: it is this server that was away.
        let last = of_job.values().map(|h| h.at).max();
        if last.is_some_and(|l| now.duration_since(l) > LEASE / 2) {
            of_job.values_mut().for_each(|h| h.at = now);
        }
        of_job.insert(part, Heard { tiles, at: now });
        let silent = |(p, h): (&usize, &Heard)| {
            (h.tiles < whole(*p) && now.duration_since(h.at) > LEASE).then_some(*p)
        };
        let done = of_job.values().map(|h| h.tiles).sum();
        (done, of_job.iter().find_map(silent))
    }

    async fn put(&self, name: String, bytes: Vec<u8>) -> ApiResult<()> {
        let files = self.files.clone();
        let done = runtime().spawn(async move { files.put(&name, bytes).await });
        Ok(done.await.map_err(ApiError::internal)??)
    }

    async fn get(&self, name: String) -> ApiResult<Vec<u8>> {
        let files = self.files.clone();
        let what = name.clone();
        let got = runtime().spawn(async move { files.get(&name).await });
        let got = got.await.map_err(ApiError::internal)??;
        got.ok_or_else(|| ApiError::not_found(what))
    }

    /// The job has ended: nobody needs its parts any more.
    pub(crate) fn over(&self, short_term: &ShortTerm, job: &str) {
        self.heard.locked().remove(job);
        let kept = wait(short_term.take::<Kept>(PARTS, job));
        let pieces = match kept {
            Ok(kept) => kept.unwrap_or_default().pieces,
            Err(e) => {
                log::warn!("job {job}: its parts are left behind: {e}");
                return;
            }
        };
        for piece in pieces {
            let (files, name) = (self.files.clone(), file(job, &piece));
            runtime().spawn(async move {
                if let Err(e) = files.delete(&name).await {
                    log::warn!("could not delete the file {name}: {e}");
                }
            });
        }
    }
}

// ---------------------------------------------------------------------
// The server's side.

/// What one machine says of its part, as progress of the whole job. Returns
/// whether it should stop.
pub(crate) async fn report(
    st: &Arc<Server>,
    id: String,
    worker: String,
    part: usize,
    done: usize,
    message: Option<String>,
) -> ApiResult<bool> {
    let job = held_by(st, worker.clone(), &id).await?;
    let (of, tiles) = size(&job)?;
    let whole = |part| Share { part, of }.range(tiles).len();
    let name = |part| format!("{id}/{part}");
    st.short_term.put(HEARD, &name(part), &done, LEASE).await?;
    let (done, silent) = st.parts.so_far(&id, (part, done), Instant::now(), whole);
    // It may have reported to another copy of this server.
    let gone = match silent {
        Some(p) if st.short_term.get::<usize>(HEARD, &name(p)).await?.is_none() => {
            let kept = st.short_term.get::<Kept>(PARTS, &id).await?;
            (!kept.is_some_and(|k| k.done.contains_key(&p))).then_some(p)
        }
        _ => None,
    };
    if let Some(gone) = gone {
        log::warn!("job {id}: the machine with part {gone} of {of} is gone");
        let end = st
            .jobs
            .run(move |jobs| jobs.complete(&id, &worker, Err(GONE.into())));
        end.await.map_err(conflict)?;
        return Ok(true);
    }
    let done = done.min(tiles);
    let report = st
        .jobs
        .run(move |jobs| jobs.report(&id, &worker, done, tiles, message));
    report.await.map_err(conflict)
}

/// The job `id`, if the caller has it and it is shared.
async fn held(st: &Arc<Server>, login: &str, name: Option<&str>, id: &str) -> ApiResult<Arc<Job>> {
    held_by(st, worker_name(login, name), id).await
}

async fn held_by(st: &Arc<Server>, worker: String, id: &str) -> ApiResult<Arc<Job>> {
    let id = id.to_owned();
    let held = st.jobs.run(move |jobs| jobs.held_job(&id, &worker));
    let job = held.await.map_err(conflict)?;
    size(&job)?;
    Ok(job)
}

fn is_piece(piece: &str) -> ApiResult<()> {
    let plain = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-';
    if (1..=40).contains(&piece.len()) && piece.bytes().all(plain) {
        Ok(())
    } else {
        Err(ApiError::bad("no name for a piece"))
    }
}

#[utoipa::path(
    post,
    path = "/api/v1/worker/jobs/{id}/pieces/{piece}",
    tag = "jobs",
    summary = "Machines that share a job: keep a piece of a result",
    params(("id" = String, Path, description = "Job id"), ("piece" = String, Path, description = "The piece's name"), ("name" = Option<String>, Query, description = "The worker's name")),
    request_body(content = Vec<u8>, content_type = "application/octet-stream"),
    responses((status = 200, body = serde_json::Value), (status = 403, description = "Not a worker", body = ErrorBody), (status = 409, description = "Not this worker's job", body = ErrorBody))
)]
pub(crate) async fn keep_piece(
    State(st): St,
    HasJob(login): HasJob,
    UrlPath((id, piece)): UrlPath<(String, String)>,
    Query(q): Query<Named>,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    is_piece(&piece)?;
    held(&st, &login, q.name.as_deref(), &id).await?;
    // Noted first, so that it is deleted whatever happens.
    let note = |k: &mut Option<Kept>| {
        k.get_or_insert_default().pieces.insert(piece.clone());
    };
    st.short_term.change(PARTS, &id, PARTS_LAST, note).await?;
    st.parts.put(file(&id, &piece), body.to_vec()).await?;
    Ok(Json(json!({})))
}

#[utoipa::path(
    get,
    path = "/api/v1/worker/jobs/{id}/pieces/{piece}",
    tag = "jobs",
    summary = "Machines that share a job: read a piece of a result",
    params(("id" = String, Path, description = "Job id"), ("piece" = String, Path, description = "The piece's name"), ("name" = Option<String>, Query, description = "The worker's name")),
    responses((status = 200, description = "Its bytes", content_type = "application/octet-stream"), (status = 403, description = "Not a worker", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody), (status = 409, description = "Not this worker's job", body = ErrorBody))
)]
pub(crate) async fn read_piece(
    State(st): St,
    HasJob(login): HasJob,
    UrlPath((id, piece)): UrlPath<(String, String)>,
    Query(q): Query<Named>,
) -> ApiResult<Vec<u8>> {
    is_piece(&piece)?;
    held(&st, &login, q.name.as_deref(), &id).await?;
    st.parts.get(file(&id, &piece)).await
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct PartDone {
    #[serde(default)]
    name: Option<String>,
    pieces: usize,
}

#[utoipa::path(
    post,
    path = "/api/v1/worker/jobs/{id}/parts/{part}",
    tag = "jobs",
    summary = "Machines that share a job: this part is done; says to the last one what to join",
    params(("id" = String, Path, description = "Job id"), ("part" = usize, Path, description = "Which part, from 0")),
    request_body = PartDone,
    responses((status = 200, body = serde_json::Value), (status = 400, description = "No such part", body = ErrorBody), (status = 403, description = "Not a worker", body = ErrorBody), (status = 409, description = "Not this worker's job", body = ErrorBody))
)]
pub(crate) async fn part_done(
    State(st): St,
    HasJob(login): HasJob,
    UrlPath((id, part)): UrlPath<(String, usize)>,
    Json(body): Json<PartDone>,
) -> ApiResult<Json<Value>> {
    let job = held(&st, &login, body.name.as_deref(), &id).await?;
    let (of, tiles) = size(&job)?;
    if part >= of {
        return Err(ApiError::bad(format!("part {part} of {of}")));
    }
    let n = Share { part, of }.range(tiles).len();
    let worker = worker_name(&login, body.name.as_deref());
    report(&st, id.clone(), worker, part, n, None).await?;
    let finish = |k: &mut Option<Kept>| k.get_or_insert_default().finish(part, body.pieces, of);
    let join = st.short_term.change(PARTS, &id, PARTS_LAST, finish).await?;
    Ok(Json(json!({ "join": join })))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct Joined {
    #[serde(default)]
    name: Option<String>,
    pieces: usize,
    /// In all of them together.
    bytes: usize,
    objects: usize,
}

#[utoipa::path(
    post,
    path = "/api/v1/worker/jobs/{id}/joined",
    tag = "jobs",
    summary = "Machines that share a job: the joined result is in the pieces all-0, all-1, ...; this finishes the job",
    params(("id" = String, Path, description = "Job id")),
    request_body = Joined,
    responses((status = 200, body = patina_core::JobStatus), (status = 400, description = "A piece is not whole", body = ErrorBody), (status = 403, description = "Not a worker", body = ErrorBody), (status = 409, description = "Not this worker's job", body = ErrorBody))
)]
pub(crate) async fn joined(
    State(st): St,
    HasJob(login): HasJob,
    UrlPath(id): UrlPath<String>,
    Json(body): Json<Joined>,
) -> ApiResult<Json<patina_core::JobStatus>> {
    let job = held(&st, &login, body.name.as_deref(), &id).await?;
    let mut all = Vec::new();
    for k in 0..body.pieces {
        all.extend(st.parts.get(file(&id, &joined_piece(k))).await?);
    }
    if all.len() != body.bytes {
        let why = format!("{} bytes came, not {}", all.len(), body.bytes);
        return Err(ApiError::bad(why));
    }
    let (Some(project), Some(slide)) = (job.spec.project.clone(), job.spec.slide.clone()) else {
        return Err(ApiError::bad(format!("job {id} is on no slide")));
    };
    let user = job.spec.user.clone();
    let server = st.clone();
    let stored = tokio::task::spawn_blocking(move || {
        // In place of every cell there was; those of another model are kept.
        let kept = server.change_detections(&user, &project, &slide, |on| {
            let kept = match on.detections()? {
                Some(had) => {
                    let run = Detections::decode(&all)?.runs.first().cloned();
                    let everywhere = Region::rect(f64::MIN, f64::MIN, f64::MAX, f64::MAX);
                    let had = Detections::decode(&had)?;
                    on.keep_before(&had, &everywhere, &run.unwrap_or_default(), &user)?
                }
                None => None,
            };
            Ok((kept, (body.objects > 0).then_some(all)))
        })?;
        let mut r = json!({ "objects": body.objects, "total": body.objects });
        if let Some(l) = kept {
            server.kept_cells(&project, &slide, &l);
            r["kept"] = json!({ "id": l.id, "name": l.name });
        }
        Ok(r)
    });
    let result = stored.await.map_err(ApiError::internal)?;
    let worker = worker_name(&login, body.name.as_deref());
    let end = st.jobs.run(move |jobs| jobs.complete(&id, &worker, result));
    Ok(Json(end.await.map_err(conflict)?.status()))
}

pub(crate) fn routes() -> Router<Arc<Server>> {
    let job = "/api/v1/worker/jobs/{id}";
    Router::new()
        .route(
            &format!("{job}/pieces/{{piece}}"),
            post(keep_piece).get(read_piece),
        )
        .route(&format!("{job}/parts/{{part}}"), post(part_done))
        .route(&format!("{job}/joined"), post(joined))
}

// ---------------------------------------------------------------------
// The machine's side.

/// The share of this machine in the job, or `None` for the whole job.
pub(crate) fn mine(task: &Value) -> Result<Option<Share>, String> {
    let Some(of) = task["parts"]["of"].as_u64() else {
        return Ok(None);
    };
    let part = std::env::var("CLOUD_RUN_TASK_INDEX").ok();
    let part = part.and_then(|p| p.parse().ok());
    let part = part.ok_or("this job is shared, and CLOUD_RUN_TASK_INDEX doesn't say which part")?;
    if part >= of as usize {
        return Err(format!("there is no part {part} of {of}"));
    }
    let of = of as usize;
    Ok(Some(Share { part, of }))
}

fn joined_piece(k: usize) -> String {
    format!("all-{k}")
}

fn part_piece(part: usize, k: usize) -> String {
    format!("p{part}-{k}")
}

/// Try again what may have gone wrong on the way. So much work hangs on it
/// that one lost connection must not be the end.
fn insist<T>(what: impl Fn() -> Result<T, String>) -> Result<T, String> {
    let mut wait = Duration::from_secs(1);
    for _ in 0..3 {
        match what() {
            // Somebody ended the job.
            Err(e) if e.contains(": 409 ") => return Err(e),
            Err(e) => log::warn!("{e}; trying again"),
            done => return done,
        }
        std::thread::sleep(wait);
        wait *= 3;
    }
    what()
}

/// A job this machine has a share of.
pub(crate) struct Shared<'a> {
    pub client: &'a Client,
    pub name: &'a str,
    pub id: &'a str,
    pub share: Share,
}

impl Shared<'_> {
    fn at(&self, what: &str) -> String {
        format!("/api/v1/worker/jobs/{}/{what}", self.id)
    }

    fn piece(&self, piece: &str) -> String {
        let name = urlencode(self.name);
        self.at(&format!("pieces/{piece}?name={name}"))
    }

    /// Returns how many pieces it made.
    fn send(&self, bytes: &[u8], called: impl Fn(usize) -> String) -> Result<usize, String> {
        let pieces = bytes.chunks(PIECE);
        let n = pieces.len();
        for (k, piece) in pieces.enumerate() {
            let at = self.piece(&called(k));
            insist(|| self.client.post_bytes(&at, piece.to_vec()))?;
        }
        Ok(n)
    }

    /// Do this machine's part, and join them all if it is the last. Returns
    /// how many objects it sent.
    pub fn run(
        &self,
        det: &dyn Detector,
        source: &dyn TileSource,
        region: &Region,
        params: &Value,
        progress: &Progress,
    ) -> Result<usize, String> {
        let find = || det.detect_share(source, region, params, self.share, progress);
        let found = match find() {
            // A slide is read over the network, for minutes.
            Err(e) if e != CANCELLED && !progress.cancelled() => {
                log::warn!("job {}: {e}; trying again", self.id);
                progress.set_done(0);
                find()
            }
            found => found,
        }?;
        let mut n = found.rows.len();
        let mut part = Detections::new();
        part.append(&found.columns, found.rows);
        // Also without a cell, for the join.
        part.runs
            .push(json!({ "columns": found.columns, "run": found.run }));
        let bytes = part.encode();
        drop(part);
        let me = self.share.part;
        let pieces = self.send(&bytes, |k| part_piece(me, k))?;
        drop(bytes);
        let at = self.at(&format!("parts/{me}"));
        let done = json!({ "name": self.name, "pieces": pieces });
        let answer = insist(|| self.client.post_json(&at, &done))?;
        let Some(parts) = answer["join"].as_array() else {
            return Ok(n);
        };

        progress.set_message("Putting the cells of all parts together");
        let mut shares = Vec::with_capacity(parts.len());
        for p in parts {
            let (Some(part), Some(pieces)) = (p[0].as_u64(), p[1].as_u64()) else {
                return Err("the server doesn't say what to join".into());
            };
            if progress.cancelled() {
                return Err(CANCELLED.into());
            }
            let mut bytes = Vec::new();
            for k in 0..pieces as usize {
                let at = self.piece(&part_piece(part as usize, k));
                bytes.extend(insist(|| self.client.get_bytes(&at))?);
            }
            let mut out = crate::worker::output_of(Detections::decode(&bytes)?);
            let columns = out.run["columns"].take();
            out.columns = serde_json::from_value(columns).map_err(|e| e.to_string())?;
            out.run = out.run["run"].take();
            shares.push(out);
        }
        let out = det.join(shares)?;
        n = out.rows.len();
        if n > MOST_CELLS {
            return Err(format!(
                "This slide has {n} cells, and at most {MOST_CELLS} can be kept here. Draw around the part you want"
            ));
        }
        let mut all = Detections::new();
        all.append(&out.columns, out.rows);
        let mut run = crate::worker::run_by(self.name, out.run);
        run["machines"] = json!(self.share.of);
        all.runs.push(run);
        let bytes = all.encode();
        drop(all);
        let pieces = self.send(&bytes, joined_piece)?;
        let body = json!({
            "name": self.name, "pieces": pieces, "bytes": bytes.len(), "objects": n,
        });
        if progress.cancelled() {
            return Err(CANCELLED.into());
        }
        // Once: what it does can't be done twice, and it answers when it is
        // done.
        self.client.post_json(&self.at("joined"), &body)?;
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_part_joins_them_and_may_ask_again() {
        let mut k = Kept::default();
        assert_eq!(k.finish(2, 1, 3), None);
        assert_eq!(k.finish(0, 4, 3), None);
        assert_eq!(k.finish(0, 4, 3), None, "one that asks again is no other");
        let all = Some(vec![(0, 4), (1, 1), (2, 1)]);
        assert_eq!(k.finish(1, 1, 3), all);
        assert_eq!(k.finish(1, 1, 3), all);
        assert_eq!(k.finish(2, 1, 3), None);
    }

    #[test]
    fn a_machine_that_falls_silent_is_missed() {
        let parts = Parts::new(Arc::new(crate::docs::Folder::new(std::path::Path::new(
            ".",
        ))));
        let start = Instant::now();
        let says = |part, tiles, seconds| {
            let now = start + Duration::from_secs(seconds);
            parts.so_far("j", (part, tiles), now, |_| 10)
        };
        // Part 3 has not begun, and part 2 is done: neither is missed.
        assert_eq!(says(0, 1, 0), (1, None));
        assert_eq!(says(1, 1, 0), (2, None));
        assert_eq!(says(2, 10, 0), (12, None));
        for t in [10, 20, 30, 40, 50, 60] {
            assert_eq!(says(0, 2, t), (13, None), "after {t} s");
        }
        assert_eq!(says(0, 3, 70), (14, Some(1)));
        // When nobody was heard, it was the server that was away.
        assert_eq!(says(0, 4, 400), (15, None));
        assert_eq!(says(1, 2, 401), (16, None));
    }

    #[test]
    fn names_of_pieces_stay_in_the_folder() {
        for good in [part_piece(12, 3), joined_piece(0)] {
            assert!(is_piece(&good).is_ok(), "{good}");
        }
        for bad in ["", "../x", "a/b", "a.b"] {
            assert!(is_piece(bad).is_err(), "{bad}");
        }
    }
}
