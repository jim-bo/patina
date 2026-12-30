//! The public data catalog on the server (`docs/reference/catalog.md`):
//! search it, read a dataset and its slides, plan a load and load it into a
//! project as a background job, with the same answers the desktop's
//! `catalog.*` commands give ([`patina_catalog::api`]).
//!
//! The entries are the ones built into Patina plus any TOML files in
//! `<data dir>/catalog`. A dataset's file list (its lock) is resolved from
//! its source the first time it is asked for and kept in
//! `<data dir>/catalog-locks`; layer files are fetched into
//! `<data dir>/catalog-files/<id>`. Slides are streamed from where they are
//! published and never copied.
//!
//! A load registers the chosen slides (one dataset per catalog label, each
//! slide with its case and what the catalog says about it), then puts the
//! dataset's annotation layers on them. Catalog slides need not be in the
//! server's slide folders: their URLs come from the server's own catalog,
//! not from the caller. Slides are not checked for PHI unless the load asks
//! (`phi_check`); otherwise they are marked `public_source`.
//!
//! An administrator can keep a study on the server's own storage
//! ([`keep`], [`patina_catalog::copies`]): it downloads in the background,
//! and slides already loaded from it are read there once their file is in.

use crate::error::ErrorBody;
use std::path::PathBuf;
use std::sync::Arc;

use axum::extract::{Path as UrlPath, Query, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use patina_catalog::{Ctl, Entry, Lock, LockRow, api, layers_onto, views_onto};
use patina_core::setup::RegisterRequest;
use patina_core::{Action, JobStatus, Progress};
use patina_slide::accounts::Site;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::db::User;
use crate::error::{ApiError, ApiResult};
use crate::jobs::JobSpec;
use crate::server::{Caller, Server, St, p_id};

impl Server {
    pub(crate) fn catalog_entries(&self) -> Vec<Entry> {
        let dir = self.config().data_dir.join("catalog");
        patina_catalog::all(&[dir.as_path()]).0
    }

    pub(crate) fn catalog_entry(&self, id: &str) -> ApiResult<Entry> {
        let all = self.catalog_entries();
        patina_catalog::find(&all, id)
            .cloned()
            .map_err(ApiError::not_found)
    }

    fn lock_path(&self, entry: &Entry) -> PathBuf {
        self.config()
            .data_dir
            .join("catalog-locks")
            .join(entry.lock_name())
    }

    /// The dataset's lock if this server has resolved it.
    fn cached_lock(&self, entry: &Entry) -> Option<Lock> {
        let text = std::fs::read_to_string(self.lock_path(entry)).ok()?;
        Lock::parse(&text).ok()
    }

    /// The dataset's lock: the one kept, else resolved from its source now
    /// (blocking) and kept.
    fn catalog_lock(&self, entry: &Entry) -> Result<Lock, String> {
        if let Some(l) = self.cached_lock(entry) {
            return Ok(l);
        }
        let lock = patina_catalog::resolve(entry)?;
        let path = self.lock_path(entry);
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Err(e) = std::fs::write(&path, lock.to_tsv()) {
            log::warn!("could not keep {}: {e}", path.display());
        }
        Ok(lock)
    }

    fn catalog_files(&self, id: &str) -> PathBuf {
        self.config().data_dir.join("catalog-files").join(id)
    }

    /// [`Self::entry_and_lock`] for a dataset whose slides may be on a
    /// server: not one that each person needs their own access to.
    async fn loadable(self: &Arc<Self>, id: &str) -> ApiResult<(Entry, Lock)> {
        if let Some(why) = self.catalog_entry(id)?.server_refusal(false) {
            return Err(ApiError::forbidden(why));
        }
        self.entry_and_lock(id).await
    }

    /// [`Self::loadable`] for `user`, who may add a dataset that each person
    /// needs their own access to once they have it, where the server takes
    /// those ([`crate::personal`]).
    async fn loadable_by(self: &Arc<Self>, user: &User, id: &str) -> ApiResult<(Entry, Lock)> {
        let entry = self.catalog_entry(id)?;
        if self.personal.is_none() || !matches!(entry.account(), Some((Site::HuggingFace, _))) {
            return self.loadable(id).await;
        }
        let (entry, lock) = self.entry_and_lock(id).await?;
        if let Some(r) = lock
            .rows
            .iter()
            .find(|r| patina_slide::is_account_url(&r.url))
        {
            self.check_personal(user, &r.url).await?;
        }
        Ok((entry, lock))
    }

    /// The entry and its lock, resolving off the async threads.
    async fn entry_and_lock(self: &Arc<Self>, id: &str) -> ApiResult<(Entry, Lock)> {
        let entry = self.catalog_entry(id)?;
        let (st, e) = (self.clone(), entry.clone());
        let lock = tokio::task::spawn_blocking(move || st.catalog_lock(&e))
            .await
            .map_err(ApiError::internal)?
            .map_err(|e| ApiError::bad(format!("cannot list {id}'s files: {e}")))?;
        Ok((entry, lock))
    }
}

#[derive(Deserialize, Default)]
pub(crate) struct SearchArgs {
    #[serde(default)]
    q: String,
}

/// Search the catalog's loadable datasets.
#[utoipa::path(
    get,
    path = "/api/v1/catalog",
    tag = "catalog",
    summary = "Search the public data catalog",
    params(("q" = Option<String>, Query, description = "Words and facet:value terms (loads, has, organ, stain, modality, licence, access, source, state)")),
    responses((status = 200, description = "query, count, datasets (summaries) and facets (value, count, picked)", body = Object), (status = 401, description = "Not signed in", body = ErrorBody))
)]
pub(crate) async fn search(State(st): St, _c: Caller, Query(a): Query<SearchArgs>) -> Json<Value> {
    Json(api::search_json(&st.catalog_entries(), &a.q))
}

/// One dataset.
#[utoipa::path(
    get,
    path = "/api/v1/catalog/{id}",
    tag = "catalog",
    summary = "One catalog dataset: licence, citation, files, layers and (once resolved) its slide totals",
    params(("id" = String, Path, description = "Dataset id")),
    responses((status = 200, body = Object), (status = 401, description = "Not signed in", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn show(
    State(st): St,
    _c: Caller,
    UrlPath(id): UrlPath<String>,
) -> ApiResult<Json<Value>> {
    let entry = st.catalog_entry(&id)?;
    let lock = st.cached_lock(&entry);
    Ok(Json(api::show_json(&entry, lock.as_ref())))
}

/// The outlines published for a scan.
#[utoipa::path(
    get,
    path = "/api/v1/catalog/outlines/{scan}",
    tag = "catalog",
    summary = "The outlines others published for one of the catalog's scans, and who made them",
    params(("scan" = String, Path, description = "The scan's CRDC series UUID in the Imaging Data Commons")),
    responses((status = 200, description = "outlines: for each file its source, set, made, software (nobody drew or corrected it), title, note, doi and licence; none for a scan without any", body = Object), (status = 401, description = "Not signed in", body = ErrorBody))
)]
pub(crate) async fn outlines(_c: Caller, UrlPath(scan): UrlPath<String>) -> Json<Value> {
    // The first call unpacks the list, which takes a moment.
    let found = tokio::task::spawn_blocking(move || patina_catalog::outlines::of_scan(&scan)).await;
    Json(json!({ "outlines": found.unwrap_or_default() }))
}

/// One dataset as Croissant.
#[utoipa::path(
    get,
    path = "/api/v1/catalog/{id}/croissant",
    tag = "catalog",
    summary = "A catalog dataset as Croissant 1.0 JSON-LD (MLCommons), with its files once resolved",
    params(("id" = String, Path, description = "Dataset id")),
    responses((status = 200, body = Object), (status = 401, description = "Not signed in", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn croissant(
    State(st): St,
    _c: Caller,
    UrlPath(id): UrlPath<String>,
) -> ApiResult<Json<Value>> {
    let entry = st.catalog_entry(&id)?;
    let lock = st.cached_lock(&entry);
    Ok(Json(patina_catalog::croissant::croissant(
        &entry,
        lock.as_ref(),
    )))
}

#[derive(Deserialize, Serialize, Default)]
pub(crate) struct SlidesArgs {
    #[serde(default, rename = "where", skip_serializing_if = "Option::is_none")]
    where_: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    filter: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    limit: Option<u64>,
}

/// A dataset's slides.
#[utoipa::path(
    get,
    path = "/api/v1/catalog/{id}/slides",
    tag = "catalog",
    summary = "A catalog dataset's slides with their fields, filtered, and the field facets",
    params(
        ("id" = String, Path, description = "Dataset id"),
        ("where" = Option<String>, Query, description = "Terms such as organ:ovary -fixative:formalin objective:>=40"),
        ("filter" = Option<String>, Query, description = "Words to find in any field"),
        ("limit" = Option<u64>, Query, description = "At most this many slides listed (default 50); total counts all")
    ),
    responses((status = 200, description = "total, bytes, slides and facets", body = Object), (status = 400, description = "The source could not be listed", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn slides(
    State(st): St,
    _c: Caller,
    UrlPath(id): UrlPath<String>,
    Query(a): Query<SlidesArgs>,
) -> ApiResult<Json<Value>> {
    let (entry, lock) = st.entry_and_lock(&id).await?;
    let args = serde_json::to_value(&a).map_err(ApiError::internal)?;
    Ok(Json(api::slides_json(&entry, &lock, &args)))
}

/// How many slides' headers one request reads, unless it asks for more.
const NAMES_SLIDES: u32 = 12;
const NAMES_MOST: u32 = 200;

#[derive(Deserialize)]
pub(crate) struct NamesArgs {
    #[serde(default)]
    slides: Option<u32>,
    #[serde(default)]
    draft: bool,
}

/// Read some of a dataset's channel names, off the async threads.
async fn read_names(
    st: &Arc<Server>,
    id: &str,
    slides: Option<u32>,
) -> ApiResult<(Entry, usize, patina_catalog::names::Names)> {
    let (entry, lock) = st.loadable(id).await?;
    let limit = slides.unwrap_or(NAMES_SLIDES).clamp(1, NAMES_MOST) as usize;
    tokio::task::spawn_blocking(move || {
        let all = patina_catalog::names::choose(&lock, usize::MAX).len();
        let names = patina_catalog::names::read(&patina_catalog::names::choose(&lock, limit));
        (entry, all, names)
    })
    .await
    .map_err(ApiError::internal)
}

/// A dataset's channel names.
#[utoipa::path(
    get,
    path = "/api/v1/catalog/{id}/channels",
    tag = "catalog",
    summary = "The channel names in a catalog dataset's files, to draft a mapping from",
    params(
        ("id" = String, Path, description = "Dataset id"),
        ("slides" = Option<u32>, Query, description = "Read at most this many slides' headers (default 12, up to 200): one of each stain first, the rest spread over the dataset"),
        ("draft" = Option<bool>, Query, description = "Also return a mapping file to start from")
    ),
    responses((status = 200, description = "slides, dataset_slides, panels, channels (name, slides, marker, recorded, look_at) and draft", body = Object), (status = 400, description = "The source could not be listed", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn channels(
    State(st): St,
    _c: Caller,
    UrlPath(id): UrlPath<String>,
    Query(a): Query<NamesArgs>,
) -> ApiResult<Json<Value>> {
    let (entry, all, names) = read_names(&st, &id, a.slides).await?;
    let mut v = names.seen.report();
    v["dataset_slides"] = all.into();
    v["pictures"] = names.pictures.into();
    v["failed"] = json!(names.failed);
    if a.draft {
        let dataset = format!("{}@{}", entry.id, entry.version);
        v["draft"] = patina_core::mapping_draft::draft(&dataset, &names.seen).into();
    }
    Ok(Json(v))
}

#[derive(Deserialize, utoipa::ToSchema)]
#[schema(as = MappingCheck)]
pub(crate) struct CheckBody {
    /// The mapping file (TOML).
    text: String,
    /// Also compare it with the channel names in the dataset's files.
    #[serde(default)]
    files: bool,
    /// Read at most this many slides for that (default 12, up to 200).
    #[serde(default)]
    slides: Option<u32>,
}

/// Check a mapping file. Nothing is saved.
#[utoipa::path(
    post,
    path = "/api/v1/catalog/{id}/mapping/check",
    tag = "catalog",
    summary = "Check a mapping file for a catalog dataset, without saving it",
    params(("id" = String, Path, description = "Dataset id")),
    request_body = CheckBody,
    responses((status = 200, description = "ok, and check: problems, waiting (rows for a person) and notes", body = Object), (status = 401, description = "Not signed in", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn check_mapping(
    State(st): St,
    _c: Caller,
    UrlPath(id): UrlPath<String>,
    Json(b): Json<CheckBody>,
) -> ApiResult<Json<Value>> {
    let entry = st.catalog_entry(&id)?;
    let seen = if b.files {
        Some(read_names(&st, &id, b.slides).await?.2.seen)
    } else {
        None
    };
    let mut r = patina_core::mapping_draft::review(&b.text, seen.as_ref());
    let want = format!("{}@{}", entry.id, entry.version);
    if let Ok(m) = patina_core::mapping::Mapping::read(&b.text)
        && m.dataset != want
    {
        r.problems
            .push(format!("dataset is {want}, not {:?}", m.dataset));
    }
    Ok(Json(json!({"ok": r.ok(), "check": r})))
}

/// Which of a dataset's slides and layers to load.
#[derive(Deserialize, Serialize, Default, utoipa::ToSchema)]
pub(crate) struct LoadBody {
    /// Slide names or file keys; all the dataset's when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    slides: Vec<String>,
    /// Terms such as `organ:ovary objective:>=40`.
    #[serde(default, rename = "where", skip_serializing_if = "Option::is_none")]
    where_: Option<String>,
    /// Words to find in any field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    filter: Option<String>,
    /// Layer ids; when left out, every layer of the dataset but those marked
    /// `on_request` (their files are large); none when empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    layers: Option<Vec<String>>,
    /// Check the slides for PHI as they are added (default no: public data
    /// is marked `public_source`).
    #[serde(default)]
    phi_check: bool,
}

/// What a load would choose: the entry, lock, slides and layers.
async fn chosen(
    st: &Arc<Server>,
    user: &User,
    id: &str,
    body: &LoadBody,
) -> ApiResult<(Entry, Lock, Vec<LockRow>, Vec<patina_catalog::Layer>)> {
    let (entry, lock) = st.loadable_by(user, id).await?;
    if body.phi_check && entry.account().is_some() {
        return Err(ApiError::bad(format!(
            "{id}: each person reads these slides with their own account, so the server cannot check them for PHI. Load them without phi_check"
        )));
    }
    let args = serde_json::to_value(body).map_err(ApiError::internal)?;
    let picked = api::choose(&entry, &lock, &args).map_err(ApiError::bad)?;
    let layers = api::pick_layers(&entry, &args).map_err(ApiError::bad)?;
    Ok((entry, lock, picked, layers))
}

/// Plan a load.
#[utoipa::path(
    post,
    path = "/api/v1/projects/{p}/catalog/{id}/plan",
    tag = "catalog",
    summary = "What loading a catalog dataset into the project would do, without doing it",
    params(("p" = String, Path, description = "Project id"), ("id" = String, Path, description = "Dataset id")),
    request_body = Option<LoadBody>,
    responses((status = 200, description = "slides, cases, datasets, stream_bytes, layers with bytes_to_fetch, free_bytes, fits and the PHI state", body = Object), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn plan(
    State(st): St,
    c: Caller,
    UrlPath((p, id)): UrlPath<(String, String)>,
    body: Option<Json<LoadBody>>,
) -> ApiResult<Json<Value>> {
    let body = body.map(|b| b.0).unwrap_or_default();
    let (_, access, _) = st.visible(&c.user, &p).await?;
    access
        .check(Action::Organise)
        .map_err(ApiError::forbidden)?;
    let (entry, lock, picked, layers) = chosen(&st, &c.user, &id, &body).await?;
    let scans = api::scans_of(&entry, &lock, &picked).scans;
    let slides: Vec<LockRow> = picked.into_iter().filter(|r| r.role != "series").collect();
    let mut plan = api::plan_json(
        &entry,
        &lock,
        &slides,
        &layers,
        &st.catalog_files(&entry.id),
        body.phi_check,
        json!({"kind": "server project", "project": p}),
    );
    plan["scans"] = scans.len().into();
    Ok(Json(plan))
}

/// Load a dataset into a project, in a background job.
#[utoipa::path(
    post,
    path = "/api/v1/projects/{p}/catalog/{id}/load",
    tag = "catalog",
    summary = "Load a catalog dataset's slides and annotation layers into the project, in a background job",
    params(("p" = String, Path, description = "Project id"), ("id" = String, Path, description = "Dataset id")),
    request_body = Option<LoadBody>,
    responses((status = 200, body = JobStatus), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn load(
    State(st): St,
    c: Caller,
    UrlPath((p, id)): UrlPath<(String, String)>,
    body: Option<Json<LoadBody>>,
) -> ApiResult<Json<JobStatus>> {
    let body = body.map(|b| b.0).unwrap_or_default();
    let (_, access, _) = st.visible(&c.user, &p).await?;
    access
        .check(Action::Organise)
        .map_err(ApiError::forbidden)?;
    access
        .check(Action::Annotate)
        .map_err(ApiError::forbidden)?;
    let (entry, lock, picked, layers) = chosen(&st, &c.user, &id, &body).await?;
    let scans = api::scans_of(&entry, &lock, &picked);
    let rows: Vec<LockRow> = picked
        .into_iter()
        .filter(patina_catalog::copies::opens)
        .collect();
    if rows.is_empty() && scans.scans.is_empty() {
        return Err(ApiError::bad(format!(
            "{id}: none of those images can be streamed (an administrator can keep a copy of them on the server first: catalog_keep_copy)"
        )));
    }
    Ok(Json(st.start_catalog_load(
        &c.user,
        &p,
        entry,
        lock,
        (rows, scans),
        layers,
        body.phi_check,
    )))
}

/// "3 slides and 1 scan".
fn images(slides: usize, scans: usize) -> String {
    let some = |n: usize, what: &str| match n {
        0 => None,
        1 => Some(format!("1 {what}")),
        _ => Some(format!("{n} {what}s")),
    };
    let all: Vec<String> = [some(slides, "slide"), some(scans, "scan")]
        .into_iter()
        .flatten()
        .collect();
    all.join(" and ")
}

impl Server {
    #[allow(clippy::too_many_arguments)]
    fn start_catalog_load(
        self: &Arc<Self>,
        user: &User,
        project: &str,
        entry: Entry,
        lock: Lock,
        (rows, scans): (Vec<LockRow>, patina_core::scans::ScanSet),
        layers: Vec<patina_catalog::Layer>,
        phi_check: bool,
    ) -> JobStatus {
        let layer_slides: usize = layers
            .iter()
            .map(|l| {
                rows.iter()
                    .filter(|r| l.row_for(&lock, &r.slide).is_some())
                    .count()
            })
            .sum();
        let spec = JobSpec {
            kind: "catalog_load".into(),
            user: user.login.clone(),
            project: Some(project.to_owned()),
            label: format!(
                "Load {} of {}",
                images(rows.len(), scans.scans.len()),
                entry.title
            ),
            ..Default::default()
        };
        let (st, user, p) = (self.clone(), user.clone(), project.to_owned());
        let rt = tokio::runtime::Handle::current();
        let job = self.jobs.submit(
            spec,
            Box::new(move |pr: &Progress| {
                pr.set_total(rows.len() + layer_slides);
                let refs: Vec<&LockRow> = rows.iter().collect();
                let (mut added, mut existing, mut failed) = (0usize, 0usize, 0usize);
                let mut errors: Vec<String> = Vec::new();
                let mut on: Vec<(String, String)> = Vec::new();
                for (label, n, body) in api::register_bodies(&lock, &refs, phi_check) {
                    if pr.cancelled() {
                        return Err(patina_core::analysis::CANCELLED.into());
                    }
                    pr.set_message(if label.is_empty() {
                        "Adding slides".to_owned()
                    } else {
                        format!("Adding slides: {label}")
                    });
                    let req: RegisterRequest =
                        serde_json::from_value(body).map_err(|e| e.to_string())?;
                    let r = rt
                        .block_on(crate::server::register_slides_all(
                            st.clone(),
                            user.clone(),
                            p.clone(),
                            req,
                            true,
                        ))
                        .map_err(|e| e.message)?
                        .0;
                    added += r.added;
                    existing += r.existing;
                    failed += r.failed;
                    for s in r.slides {
                        match (s.id, s.error) {
                            (Some(id), _) => {
                                let name = s.name.unwrap_or_else(|| {
                                    rows.iter()
                                        .find(|x| x.url == s.path)
                                        .map(|x| x.slide.clone())
                                        .unwrap_or_default()
                                });
                                on.push((id, name));
                            }
                            (None, Some(e)) => errors.push(format!("{}: {e}", s.path)),
                            (None, None) => {}
                        }
                    }
                    for _ in 0..n {
                        pr.step();
                    }
                }
                let mut scans_added = 0;
                if !scans.scans.is_empty() {
                    pr.set_message("Adding scans");
                    scans_added = rt
                        .block_on(crate::scans::add(&st, &user, &p, scans))
                        .map_err(|e| e.message)?;
                }
                let mut layer_out = Vec::new();
                let mut stopped = false;
                if !layers.is_empty() && !on.is_empty() {
                    pr.set_message("Adding annotation layers");
                    let (h, _g, _) = rt
                        .block_on(st.writable(&user, &p, Action::Annotate))
                        .map_err(|e| e.message)?;
                    let stop = || pr.cancelled();
                    let step = |n: u64| {
                        for _ in 0..n {
                            pr.step();
                        }
                    };
                    let (out, _) = layers_onto(
                        &*h.store,
                        &p_id(&h),
                        &entry,
                        &lock,
                        &layers,
                        &on,
                        &st.catalog_files(&entry.id),
                        Ctl {
                            cancel: Some(&stop),
                            progress: Some(&step),
                            bytes: None,
                            most_detections: Some(patina_core::MOST_SENT),
                        },
                    );
                    stopped = pr.cancelled();
                    layer_out = out;
                }
                // Channel views from the publisher's Minerva story: a
                // failure to read it leaves the slides as they are.
                let mut views_out = None;
                if patina_catalog::has_views(&entry) && !on.is_empty() && !stopped {
                    pr.set_message("Adding channel views");
                    if let Ok((h, _g, _)) = rt.block_on(st.writable(&user, &p, Action::Organise)) {
                        views_out = views_onto(&*h.store, &p_id(&h), &entry, &lock, &on);
                    }
                }
                let mut result = json!({
                    "dataset": entry.id,
                    "version": lock.version,
                    "added": added,
                    "existing": existing,
                    "failed": failed,
                    "scans_added": scans_added,
                    "errors": errors,
                    "phi": if phi_check { "checking" } else { patina_core::setup::PUBLIC_SOURCE },
                    "layers": layer_out,
                    "views": views_out,
                    "stopped": stopped,
                });
                crate::sync::wait(st.audit(&user, "catalog_load", Some(&p), None, result.clone()));
                let missing = rt.block_on(crate::clinical::missing_of(&st, &user, &p, &entry.id));
                if !missing.is_empty() {
                    result["patient_data_missing"] = missing.into();
                }
                Ok(result)
            }),
        );
        job.status()
    }
}

/// Which of a dataset's files to keep on the server, and where.
#[derive(Deserialize, Serialize, Default, utoipa::ToSchema)]
pub(crate) struct KeepBody {
    /// Slide names or file keys; the whole study when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    slides: Vec<String>,
    /// Terms such as `organ:ovary objective:>=40`.
    #[serde(default, rename = "where", skip_serializing_if = "Option::is_none")]
    where_: Option<String>,
    /// Words to find in any field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    filter: Option<String>,
    /// Layer ids whose files come too; when left out, every layer but those
    /// marked `on_request`; none when empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    layers: Option<Vec<String>>,
    /// The folder to keep it in, inside a shared-folder storage location
    /// the server can write to (`loc://archive/public`); the study gets its
    /// own folder there. Left out: the server's data folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    folder: Option<String>,
}

#[derive(Deserialize, Serialize, utoipa::ToSchema)]
pub(crate) struct PauseBody {
    /// Pause the download, or carry on (trying failed files again).
    paused: bool,
}

/// Copies fill the server's disk, so they are its administrators' affair.
fn copies_admin(c: &Caller) -> ApiResult<()> {
    if c.user.admin {
        Ok(())
    } else {
        Err(ApiError::forbidden(
            "only an administrator may see or change the studies kept on the server",
        ))
    }
}

/// The studies kept on the server.
#[utoipa::path(
    get,
    path = "/api/v1/catalog/copies",
    tag = "catalog",
    summary = "The catalog studies kept on the server's own storage, and how far each download is (administrators)",
    responses((status = 200, description = "copies: id, folder, state (checking, downloading, waiting, paused, incomplete, complete), files, files_done, bytes, bytes_done, waiting_for, failed and errors", body = Object), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not an administrator", body = ErrorBody))
)]
pub(crate) async fn copies(State(st): St, c: Caller) -> ApiResult<Json<Value>> {
    copies_admin(&c)?;
    st.copies.refresh();
    Ok(Json(
        json!({"copies": st.copies.statuses(), "problem": st.copies.problem()}),
    ))
}

/// Keep a study on the server.
#[utoipa::path(
    post,
    path = "/api/v1/catalog/{id}/copy",
    tag = "catalog",
    summary = "Keep a copy of a catalog study (or some of its slides) on the server, downloading in the background (administrators)",
    params(("id" = String, Path, description = "Dataset id")),
    request_body = Option<KeepBody>,
    responses((status = 200, description = "The copy, as GET /api/v1/catalog/copies lists it", body = Object), (status = 400, description = "It does not fit, or the folder cannot be used", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not an administrator", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn keep(
    State(st): St,
    c: Caller,
    UrlPath(id): UrlPath<String>,
    body: Option<Json<KeepBody>>,
) -> ApiResult<Json<Value>> {
    copies_admin(&c)?;
    let body = body.map(|b| b.0).unwrap_or_default();
    let folder = match &body.folder {
        None => std::path::absolute(st.config().data_dir.join("catalog-copies"))
            .map_err(ApiError::internal)?,
        Some(url) => match patina_slide::locations::resolve(url) {
            Ok(patina_slide::locations::Resolved::File(p)) => p,
            Ok(_) => {
                return Err(ApiError::bad(format!(
                    "{url}: a copy needs a shared folder, not a bucket"
                )));
            }
            Err(e) => return Err(ApiError::bad(e.to_string())),
        },
    };
    let (entry, lock) = st.loadable(&id).await?;
    let args = serde_json::to_value(&body).map_err(ApiError::internal)?;
    let picked = api::choose(&entry, &lock, &args).map_err(ApiError::bad)?;
    let layers = api::pick_layers(&entry, &args).map_err(ApiError::bad)?;
    let s = st.clone();
    let status = tokio::task::spawn_blocking(move || {
        let rows = patina_catalog::copies::rows_for(&entry, &lock, &picked, &layers);
        s.copies.keep(&entry, &lock, &rows, &folder)
    })
    .await
    .map_err(ApiError::internal)?
    .map_err(ApiError::bad)?;
    let status = json!(status);
    st.audit(&c.user, "catalog_keep_copy", None, None, status.clone())
        .await;
    Ok(Json(status))
}

/// Pause or carry on with a copy.
#[utoipa::path(
    patch,
    path = "/api/v1/catalog/{id}/copy",
    tag = "catalog",
    summary = "Pause the download of a study kept on the server, or carry on with it (administrators)",
    params(("id" = String, Path, description = "Dataset id")),
    request_body = PauseBody,
    responses((status = 200, body = Object), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not an administrator", body = ErrorBody), (status = 404, description = "No copy of it", body = ErrorBody))
)]
pub(crate) async fn pause_copy(
    State(st): St,
    c: Caller,
    UrlPath(id): UrlPath<String>,
    Json(b): Json<PauseBody>,
) -> ApiResult<Json<Value>> {
    copies_admin(&c)?;
    let s = st
        .copies
        .pause(&id, b.paused)
        .map_err(ApiError::not_found)?;
    let what = json!({"id": id, "paused": b.paused});
    st.audit(&c.user, "catalog_pause_copy", None, None, what)
        .await;
    Ok(Json(json!(s)))
}

/// Delete a copy.
#[utoipa::path(
    delete,
    path = "/api/v1/catalog/{id}/copy",
    tag = "catalog",
    summary = "Delete a study kept on the server: its files go and its slides stream again (administrators)",
    params(("id" = String, Path, description = "Dataset id")),
    responses((status = 200, body = Object), (status = 400, description = "Its folder is not there", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not an administrator", body = ErrorBody), (status = 404, description = "No copy of it", body = ErrorBody))
)]
pub(crate) async fn delete_copy(
    State(st): St,
    c: Caller,
    UrlPath(id): UrlPath<String>,
) -> ApiResult<Json<Value>> {
    copies_admin(&c)?;
    let Some(s) = st.copies.status(&id) else {
        return Err(ApiError::not_found(format!(
            "there is no local copy of {id}"
        )));
    };
    st.copies.remove(&id, true).map_err(ApiError::bad)?;
    st.audit(&c.user, "catalog_delete_copy", None, None, json!(s))
        .await;
    Ok(Json(json!({"deleted": id})))
}

pub(crate) fn routes() -> Router<Arc<Server>> {
    Router::new()
        .route("/api/v1/catalog", get(search))
        .route("/api/v1/catalog/copies", get(copies))
        .route("/api/v1/catalog/outlines/{scan}", get(outlines))
        .route("/api/v1/catalog/{id}", get(show))
        .route(
            "/api/v1/catalog/{id}/copy",
            post(keep).patch(pause_copy).delete(delete_copy),
        )
        .route("/api/v1/catalog/{id}/slides", get(slides))
        .route("/api/v1/catalog/{id}/channels", get(channels))
        .route("/api/v1/catalog/{id}/mapping/check", post(check_mapping))
        .route("/api/v1/catalog/{id}/croissant", get(croissant))
        .route("/api/v1/projects/{p}/catalog/{id}/plan", post(plan))
        .route("/api/v1/projects/{p}/catalog/{id}/load", post(load))
}
