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

#[allow(unused_imports)]
use crate::error::ErrorBody;
use std::path::PathBuf;
use std::sync::Arc;

use axum::extract::{Path as UrlPath, Query, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use patina_catalog::{Ctl, Entry, Lock, LockRow, api, layers_onto, views_onto};
use patina_core::setup::RegisterRequest;
use patina_core::{Action, JobStatus, Progress};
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
    params(("q" = Option<String>, Query, description = "Words and facet:value terms (loads, has, organ, stain, modality, licence, source, state)")),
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
    /// Layer ids; every layer of the dataset when left out, none when empty.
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
    id: &str,
    body: &LoadBody,
) -> ApiResult<(Entry, Lock, Vec<LockRow>, Vec<patina_catalog::Layer>)> {
    let (entry, lock) = st.entry_and_lock(id).await?;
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
    let (_, access, _) = st.visible(&c.user, &p)?;
    access
        .check(Action::Organise)
        .map_err(ApiError::forbidden)?;
    let (entry, lock, picked, layers) = chosen(&st, &id, &body).await?;
    Ok(Json(api::plan_json(
        &entry,
        &lock,
        &picked,
        &layers,
        &st.catalog_files(&entry.id),
        body.phi_check,
        json!({"kind": "server project", "project": p}),
    )))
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
    let (_, access, _) = st.visible(&c.user, &p)?;
    access
        .check(Action::Organise)
        .map_err(ApiError::forbidden)?;
    access
        .check(Action::Annotate)
        .map_err(ApiError::forbidden)?;
    let (entry, lock, picked, layers) = chosen(&st, &id, &body).await?;
    let rows: Vec<LockRow> = picked
        .into_iter()
        .filter(|r| r.action == "stream")
        .collect();
    if rows.is_empty() {
        return Err(ApiError::bad(format!(
            "{id}: none of those slides can be streamed (download them with `patina catalog fetch`)"
        )));
    }
    Ok(Json(st.start_catalog_load(
        &c.user,
        &p,
        entry,
        lock,
        rows,
        layers,
        body.phi_check,
    )))
}

impl Server {
    #[allow(clippy::too_many_arguments)]
    fn start_catalog_load(
        self: &Arc<Self>,
        user: &User,
        project: &str,
        entry: Entry,
        lock: Lock,
        rows: Vec<LockRow>,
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
                "Load {} slide{} of {}",
                rows.len(),
                if rows.len() == 1 { "" } else { "s" },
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
                        &h.store,
                        &p_id(&h),
                        &entry,
                        &lock,
                        &layers,
                        &on,
                        &st.catalog_files(&entry.id),
                        Ctl {
                            cancel: Some(&stop),
                            progress: Some(&step),
                        },
                    );
                    stopped = pr.cancelled();
                    layer_out = out;
                }
                // Channel views from the publisher's Minerva story: a
                // failure to read it leaves the slides as they are.
                let mut views_out = None;
                if entry.views.is_some() && !on.is_empty() && !stopped {
                    pr.set_message("Adding channel views");
                    if let Ok((h, _g, _)) = rt.block_on(st.writable(&user, &p, Action::Organise)) {
                        views_out = views_onto(&h.store, &p_id(&h), &entry, &lock, &on);
                    }
                }
                let result = json!({
                    "dataset": entry.id,
                    "version": lock.version,
                    "added": added,
                    "existing": existing,
                    "failed": failed,
                    "errors": errors,
                    "phi": if phi_check { "checking" } else { patina_core::setup::PUBLIC_SOURCE },
                    "layers": layer_out,
                    "views": views_out,
                    "stopped": stopped,
                });
                st.audit(&user, "catalog_load", Some(&p), None, result.clone());
                Ok(result)
            }),
        );
        job.status()
    }
}

pub(crate) fn routes() -> Router<Arc<Server>> {
    Router::new()
        .route("/api/v1/catalog", get(search))
        .route("/api/v1/catalog/{id}", get(show))
        .route("/api/v1/catalog/{id}/slides", get(slides))
        .route("/api/v1/catalog/{id}/croissant", get(croissant))
        .route("/api/v1/projects/{p}/catalog/{id}/plan", post(plan))
        .route("/api/v1/projects/{p}/catalog/{id}/load", post(load))
}
