//! Cell detection and measuring on the server.
//!
//! The same detectors as the desktop app (StarDist, KongNet and Cellpose-SAM from
//! `patina-analysis`, built in Rust from the weights their authors publish)
//! run here as background [jobs](crate::jobs), so the browser build, a
//! desktop connected to the server, and agents over `/mcp` can analyse
//! slides the server holds without moving pixels. Results are merged into
//! the slide's stored detections (`/detections`) exactly as the desktop
//! merges a local run: objects inside the region are replaced, measurements
//! land on the cells they were measured for, and gating is re-applied.
//!
//! The server hosts no models either: an administrator downloads them from
//! upstream (`POST /api/v1/analysis/models/download`, or
//! `patina-server --data DIR models download`), with the pinned checksums
//! of `patina-analysis`'s catalogue.
//!
//! Starting a job needs [`Action::Annotate`] on the project, the same as
//! storing detections; the check is repeated when results are written, so
//! access taken away during a run is respected. Every start and outcome
//! goes into the audit log.
//!
//! Routes:
//! * `GET  /api/v1/analysis/detectors`: what can run here.
//! * `GET  /api/v1/analysis/models`: models on offer and installed.
//! * `POST /api/v1/analysis/models/download`: (administrators) download.
//! * `POST /api/v1/projects/{p}/slides/{s}/analysis`: start a job.
//! * `POST /api/v1/projects/{p}/slides/{s}/analysis/estimate`: what a whole
//!   slide takes.
//! * `GET  /api/v1/projects/{p}/slides/{s}/detections/summary`.
//! * `GET  /api/v1/jobs`, `GET /api/v1/jobs/{id}`,
//!   `POST /api/v1/jobs/{id}/cancel`.

use crate::error::ErrorBody;
use crate::governance::Tag;
use crate::sync::{Locked, Shared};
use std::path::PathBuf;
use std::sync::Arc;

use axum::extract::{Path as UrlPath, Query, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use patina_core::analysis::{merge_detections, merge_measurements};
use patina_core::{
    Action, Detections, Detector, JobStatus, Plan, Progress, Region, TileSource, WithInfo,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::db::User;
use crate::dicomweb::blocking_api;
use crate::error::{ApiError, ApiResult};
use crate::jobs::{Job, JobSpec};
use crate::limits::WholeSlideLimits;
use crate::server::{Caller, Server, St, p_id, slide_source};
use crate::sync::wait;

/// What is stored for a slide whose cells are being changed.
pub(crate) struct OnSlide<'a> {
    store: &'a dyn patina_core::ProjectStore,
    project: &'a patina_core::ProjectId,
    slide: &'a patina_core::SlideId,
}

impl OnSlide<'_> {
    pub(crate) fn detections(&self) -> Result<Option<Vec<u8>>, String> {
        wait(self.store.load_detections(self.project, self.slide)).map_err(|e| e.to_string())
    }

    /// See [`patina_core::cell_sets::keep_before_run`].
    pub(crate) fn keep_before(
        &self,
        cells: &Detections,
        region: &Region,
        run: &Value,
        by: &str,
    ) -> Result<Option<patina_core::PredictionLayer>, String> {
        let at = (self.project, self.slide);
        let kept = patina_core::cell_sets::keep_before_run;
        wait(kept(self.store, at, cells, region, run, by))
            .map_err(|e| format!("could not keep the cells that were there: {e}"))
    }
}

impl Server {
    /// Folders searched for models: every `PATINA_MODELS` entry, then the
    /// server's own model folder.
    pub fn model_dirs(&self) -> Vec<PathBuf> {
        let mut dirs = Vec::new();
        if let Some(v) = std::env::var_os("PATINA_MODELS") {
            dirs.extend(std::env::split_paths(&v).filter(|p| !p.as_os_str().is_empty()));
        }
        dirs.push(self.models_dir());
        dirs
    }

    /// Where downloaded models go.
    pub fn models_dir(&self) -> PathBuf {
        self.config()
            .models_dir
            .clone()
            .unwrap_or_else(|| self.config().shared_dir().join("models"))
    }

    /// Look for models again (after a download, or when files were copied
    /// in by hand).
    pub fn rescan_models(&self) {
        let mut found = patina_analysis::detectors_in(&self.model_dirs());
        for d in self.extra_detectors.locked().iter() {
            found.retain(|x| x.id() != d.id());
            found.push(d.clone());
        }
        *self.detectors.writing() = found;
    }

    /// [`Self::rescan_models`] if there are models that no detector here is
    /// for: another copy of the server downloaded them, or a person did.
    fn notice_new_models(&self) {
        let have = self.detectors();
        let new = patina_analysis::detectors_in(&self.model_dirs())
            .iter()
            .any(|d| !have.iter().any(|h| h.id() == d.id()));
        if new {
            self.rescan_models();
        }
    }

    /// Offer a detector that is not a model file, such as an extension's
    /// or a test's.
    pub fn add_detector(&self, d: Arc<dyn Detector>) {
        self.extra_detectors.locked().push(d.clone());
        let mut list = self.detectors.writing();
        list.retain(|x| x.id() != d.id());
        list.push(d);
    }

    pub fn detectors(&self) -> Vec<Arc<dyn Detector>> {
        self.detectors.reading().clone()
    }

    pub(crate) fn detector(&self, id: &str) -> ApiResult<Arc<dyn Detector>> {
        let mut list = self.detectors();
        if !list.iter().any(|d| d.id() == id) {
            self.notice_new_models();
            list = self.detectors();
        }
        list.iter().find(|d| d.id() == id).cloned().ok_or_else(|| {
            let ids: Vec<&str> = list.iter().map(|d| d.id()).collect();
            if ids.is_empty() {
                ApiError::bad(format!(
                    "no detector {id}: this server has no detection models yet; an \
                     administrator can download them (download_models)"
                ))
            } else {
                ApiError::bad(format!("no detector {id}; this server has {ids:?}"))
            }
        })
    }

    /// A slide's pixels, from the reader cache.
    pub(crate) fn open_source(&self, uri: &str) -> patina_core::Result<Arc<dyn TileSource>> {
        if let Some(s) = self.sources.get(uri) {
            return Ok(s);
        }
        let s = crate::server::open_uri(uri)?;
        self.sources.insert(uri.to_owned(), s.clone());
        Ok(s)
    }

    /// The slide as its project record describes it (edited channel names
    /// and pixel size), so measurements are named as people see them.
    fn project_slide(
        &self,
        user: &User,
        project: &str,
        slide: &str,
    ) -> Result<Arc<dyn TileSource>, String> {
        let (_, _, h) = wait(self.visible(user, project)).map_err(|e| e.message)?;
        let rec =
            wait(h.store.get_slide(&p_id(&h), &slide.to_owned())).map_err(|e| e.to_string())?;
        let source = self.open_source(&rec.uri).map_err(|e| e.to_string())?;
        let info = rec.apply_to(source.info());
        Ok(Arc::new(WithInfo::new(source, info)))
    }

    /// A slide's stored detections.
    pub(crate) fn read_detections(
        &self,
        user: &User,
        project: &str,
        slide: &str,
    ) -> Result<Detections, String> {
        let (_, _, h) = wait(self.visible(user, project)).map_err(|e| e.message)?;
        match wait(h.store.load_detections(&p_id(&h), &slide.to_owned()))
            .map_err(|e| e.to_string())?
        {
            Some(b) => Detections::decode(&b),
            None => Ok(Detections::new()),
        }
    }

    /// Change a slide's stored detections with `f`, as `user`, under the
    /// project's write lock. Access is checked again here: it may have
    /// been taken away while the job ran. Returns the fingerprints of the
    /// set before and after it, too.
    pub(crate) fn update_detections<R>(
        &self,
        user: &str,
        project: &str,
        slide: &str,
        f: impl FnOnce(&mut Detections) -> R,
    ) -> Result<(R, [Option<String>; 2]), String> {
        self.change_detections(user, project, slide, |on| {
            let raw = on.detections()?;
            let before_fp = raw.as_deref().map(Detections::fingerprint);
            let mut dets = match raw {
                Some(b) => Detections::decode(&b)?,
                None => Detections::new(),
            };
            let r = f(&mut dets);
            let data = (!dets.is_empty()).then(|| dets.encode());
            let after_fp = data.as_deref().map(Detections::fingerprint);
            Ok(((r, [before_fp, after_fp]), data))
        })
    }

    /// Put what a run found on a slide. Another model's cells that it takes
    /// the place of are kept as a set of their own first. Returns what the
    /// job says of it.
    pub(crate) fn put_cells(
        &self,
        user: &str,
        project: &str,
        slide: &str,
        region: &Region,
        out: patina_core::analysis::DetectorOutput,
    ) -> Result<Value, String> {
        let (objects, total, before_fp, after_fp, kept) =
            self.change_detections(user, project, slide, |on| {
                let raw = on.detections()?;
                let before_fp = raw.as_deref().map(Detections::fingerprint);
                let mut d = match raw {
                    Some(b) => Detections::decode(&b)?,
                    None => Detections::new(),
                };
                let kept = on.keep_before(&d, region, &out.run, user)?;
                let n = merge_detections(&mut d, region, out);
                let data = (!d.is_empty()).then(|| d.encode());
                let after_fp = data.as_deref().map(Detections::fingerprint);
                Ok(((n, d.len(), before_fp, after_fp, kept), data))
            })?;
        if let Some(l) = &kept {
            self.kept_cells(project, slide, l);
        }
        let mut r = json!({
            "objects": objects, "total": total,
            "before_fingerprint": before_fp, "after_fingerprint": after_fp,
        });
        if let Some(l) = kept {
            r["kept"] = json!({ "id": l.id, "name": l.name });
        }
        Ok(r)
    }

    /// Tell the windows on a slide that a set of its cells was kept.
    pub(crate) fn kept_cells(
        &self,
        project: &str,
        slide: &str,
        layer: &patina_core::PredictionLayer,
    ) {
        wait(self.notify_changed(
            project,
            slide,
            json!({ "what": "predictions", "layer": layer.id, "fingerprint": layer.summary().fingerprint }),
        ));
    }

    /// [`Self::update_detections`], in the form they are stored in.
    pub(crate) fn change_detections<R>(
        &self,
        user: &str,
        project: &str,
        slide: &str,
        f: impl FnOnce(&OnSlide) -> Result<(R, Option<Vec<u8>>), String>,
    ) -> Result<R, String> {
        let user = wait(self.db.user_by_login(user)).map_err(|e| e.to_string())?;
        if user.disabled {
            return Err(format!("{} is disabled; results not stored", user.login));
        }
        let (_, access, h) = wait(self.visible(&user, project)).map_err(|e| e.message)?;
        access
            .check(Action::Annotate)
            .map_err(|e| format!("results not stored: {e}"))?;
        let _guard = wait(h.lock()).map_err(|e| e.to_string())?;
        let pid = p_id(&h);
        let slide = slide.to_owned();
        let (r, data) = f(&OnSlide {
            store: h.store.as_ref(),
            project: &pid,
            slide: &slide,
        })?;
        let fingerprint = data.as_deref().map(Detections::fingerprint);
        wait(h.store.save_detections(&pid, &slide, data)).map_err(|e| e.to_string())?;
        wait(self.notify_changed(
            project,
            &slide,
            serde_json::json!({ "what": "detections", "fingerprint": fingerprint }),
        ));
        Ok(r)
    }

    /// Start again the jobs this server was running when it last stopped:
    /// cell detection runs again from the start (its results replace the
    /// region's, so nothing is doubled), a PHI check goes on with the slides
    /// it had not come to; other jobs fail with a note.
    pub(crate) fn resume_jobs(self: &Arc<Self>) {
        let weak = Arc::downgrade(self);
        self.jobs
            .resume(move |job| weak.upgrade()?.rebuild_job(job));
    }

    fn rebuild_job(self: &Arc<Self>, job: &Job) -> Option<crate::jobs::Work> {
        let spec = &job.spec;
        if spec.kind == "phi_check" {
            let work = self.phi_work_again(job)?;
            log::info!("starting job {} again after the restart", job.id);
            return Some(work);
        }
        if let Some(work) = self.step_again(job) {
            log::info!("starting job {} again after the restart", job.id);
            return Some(work);
        }
        let again = self.anatomy_again(job);
        let again = again.or_else(|| self.features_again(job));
        let again = again.or_else(|| self.carry_again(job));
        if let Some(work) = again.or_else(|| self.cells_again(job)) {
            log::info!("starting job {} again after the restart", job.id);
            return Some(work);
        }
        if spec.kind != "detect" {
            return None;
        }
        let user = wait(self.db.user_by_login(&spec.user)).ok()?;
        let det = self.detector(spec.detector.as_deref()?).ok()?;
        det.available().ok()?;
        let params = spec
            .task
            .as_ref()
            .and_then(|t| t.get("params"))
            .cloned()
            .unwrap_or_else(|| json!({}));
        log::info!("starting job {} again after the restart", job.id);
        Some(detect_work(
            self.clone(),
            user,
            spec.project.clone()?,
            spec.slide.clone()?,
            det,
            spec.region.clone()?,
            params,
        ))
    }

    /// Record each finished job in the audit log.
    pub(crate) fn audit_jobs(self: &Arc<Self>) {
        let weak = Arc::downgrade(self);
        self.jobs.set_on_finish(Arc::new(move |job: &Job| {
            let Some(st) = weak.upgrade() else { return };
            let s = job.status();
            let action = match s.state.as_str() {
                "done" => "analysis_done",
                "cancelled" => "analysis_cancelled",
                _ => "analysis_failed",
            };
            let detail = json!({
                "job": s.id, "kind": s.kind, "detector": s.detector,
                "seconds": s.seconds, "result": s.result, "error": s.error,
            });
            if crate::parts::is_shared(&job.spec) {
                st.parts.over(&st.short_term, &job.id);
            }
            if let Err(e) = wait(st.db.audit(
                &s.user,
                action,
                s.project.as_deref(),
                s.slide.as_deref(),
                detail,
            )) {
                log::error!("audit log: {e}");
            }
        }));
    }
}

/// A detector as `GET /analysis/detectors` lists it.
pub fn detector_json(d: &dyn Detector) -> Value {
    json!({
        "id": d.id(),
        "label": d.label(),
        "description": d.description(),
        "about": d.about(),
        "available": d.available().err().map_or(Value::Bool(true), Value::String),
        "params": d.params(),
        "made_for": d.made_for(),
    })
}

#[utoipa::path(
    get,
    path = "/api/v1/analysis/detectors",
    tag = "jobs",
    summary = "The detectors and slide encoders this server can run, with their parameters or how they were trained, and how much the caller may run them",
    responses((status = 200, body = serde_json::Value), (status = 401, description = "Not signed in", body = ErrorBody))
)]
pub(crate) async fn list_detectors(State(st): St, c: Caller) -> ApiResult<Json<Value>> {
    let limits = &st.config().limits;
    // Whether the caller may use them, and how much.
    let mut detection = json!({
        "open": limits.detection.is_some() || !limits.analysis_admins_only || c.user.admin,
    });
    if let Some(l) = &limits.detection {
        detection["max_area_mm2"] = json!((l.max_area_mm2 > 0.0).then_some(l.max_area_mm2));
        detection["runs_per_day"] = json!((l.runs_per_day > 0).then_some(l.runs_per_day));
        detection["runs_left"] = json!(st.runs_left(l.runs(), &c.user.login).await?);
        if let (Some(w), Some(_)) = (&l.whole_slide, &st.config().jobs.cloud_run) {
            detection["whole_slide"] = json!({
                "max_tissue_mm2": (w.max_tissue_mm2 > 0.0).then_some(w.max_tissue_mm2),
                "runs_per_day": (w.runs_per_day > 0).then_some(w.runs_per_day),
                "runs_left": st.runs_left(w.runs(), &c.user.login).await?,
            });
        }
    }
    let (list, encoders) = blocking_api(move || {
        st.notice_new_models();
        let encoders = patina_analysis::embed::installed(&st.model_dirs());
        Ok((st.detectors(), encoders))
    })
    .await?;
    let encoders: Vec<Value> = encoders
        .into_iter()
        .map(|m| {
            json!({
                "id": m.name, "label": m.title, "pixel_size_um": m.pixel_size_um,
                "licence": m.licence, "training_data": m.training_data,
                "training": m.training, "fluorescence": m.fluorescence,
            })
        })
        .collect();
    let list: Vec<Value> = list.iter().map(|d| detector_json(d.as_ref())).collect();
    Ok(Json(json!({
        "detectors": list, "encoders": encoders, "detection": detection,
    })))
}

#[utoipa::path(
    get,
    path = "/api/v1/analysis/models",
    tag = "jobs",
    summary = "The models this server knows and whether each is downloaded",
    responses((status = 200, body = serde_json::Value), (status = 401, description = "Not signed in", body = ErrorBody))
)]
pub(crate) async fn list_models(State(st): St, c: Caller) -> ApiResult<Json<Value>> {
    let installed: Vec<String> = patina_analysis::find_models(&st.model_dirs())
        .into_iter()
        .map(|m| m.name)
        .collect();
    let offers: Vec<Value> = patina_analysis::fetch::catalogue()
        .models
        .into_iter()
        .map(|o| {
            let size: u64 = o.files.iter().map(|f| f.size).sum();
            json!({
                "name": o.name, "title": o.title, "licence": o.licence, "gated": o.gated,
                "training_data_licence": o.training_data_licence, "bytes": size,
                "installed": installed.contains(&o.name),
            })
        })
        .collect();
    let mut v = json!({ "models": offers, "installed": installed });
    if c.user.admin {
        v["folder"] = json!(st.models_dir().display().to_string());
    }
    Ok(Json(v))
}

#[derive(Deserialize, Default, utoipa::ToSchema)]
pub(crate) struct Download {
    #[serde(default)]
    models: Vec<String>,
}

/// Download models from where their authors publish them (or the
/// `PATINA_MODELS_URL` mirror), checking each file's SHA-256.
#[utoipa::path(
    post,
    path = "/api/v1/analysis/models/download",
    tag = "jobs",
    summary = "Download models (administrators), checking each file; returns the job",
    request_body = Download,
    responses((status = 200, body = JobStatus), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody))
)]
pub(crate) async fn download_models(
    State(st): St,
    c: Caller,
    Json(body): Json<Download>,
) -> ApiResult<Json<JobStatus>> {
    if !c.user.admin {
        return Err(ApiError::forbidden(
            "only administrators download models to the server",
        ));
    }
    let names = body.models;
    let dest = st.models_dir();
    let label = if names.is_empty() {
        "Download every model".to_owned()
    } else {
        format!("Download {}", names.join(", "))
    };
    st.audit(
        &c.user,
        "models_download",
        None,
        None,
        json!({ "models": names }),
    )
    .await;
    let server = st.clone();
    let job = st.jobs.submit(
        JobSpec {
            kind: "models".into(),
            user: c.user.login.clone(),
            label,
            ..Default::default()
        },
        Box::new(move |p: &Progress| {
            // `ocrs` is the PHI check's OCR (docs/phi.md), fetched from the
            // ocrs project's own storage; every other name is a detector.
            let ocr = names.is_empty() || names.iter().any(|n| n == crate::phi::OCR_MODELS);
            let detectors: Vec<String> = names
                .iter()
                .filter(|n| *n != crate::phi::OCR_MODELS)
                .cloned()
                .collect();
            let mut installed = Vec::new();
            if names.is_empty() || !detectors.is_empty() {
                let source = patina_analysis::fetch::default_source();
                let got = patina_analysis::fetch::install(&source, &dest, &detectors, p)?;
                server.rescan_models();
                installed.extend(got.into_iter().map(|o| o.name));
            }
            if ocr {
                p.set_message("Downloading the PHI check's OCR models");
                patina_phi::models::install_ocrs(&dest.join(crate::phi::OCR_MODELS))?;
                installed.push(crate::phi::OCR_MODELS.to_owned());
            }
            Ok(json!({ "models": installed }))
        }),
    );
    Ok(Json(job.status()))
}

/// `POST .../analysis`: `kind` is `detect` (the default) or `measure`.
///
/// Detection takes `detector`, `params` and a region: `region` (bounds,
/// rings, parent, as the desktop sends it), `rect` `[x, y, w, h]`,
/// `whole_slide: true`, or `annotation` (an area annotation's id).
/// Measuring takes `params` as `multiplex.measure` does.
#[utoipa::path(
    post,
    path = "/api/v1/projects/{p}/slides/{s}/analysis",
    tag = "jobs",
    summary = "Run detection or measuring on a slide in a background job",
    params(("p" = String, Path, description = "Project id"), ("s" = String, Path, description = "Slide id")),
    request_body = serde_json::Value,
    responses((status = 200, body = JobStatus), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody), (status = 429, description = "The day's runs are used up", body = ErrorBody), (status = 503, description = "No machine could be started", body = ErrorBody))
)]
pub(crate) async fn start_analysis(
    State(st): St,
    c: Caller,
    UrlPath((p, s)): UrlPath<(String, String)>,
    Json(body): Json<Value>,
) -> ApiResult<Json<JobStatus>> {
    let kind = body["kind"].as_str().unwrap_or("detect");
    let limits = (kind == "detect")
        .then_some(st.config().limits.detection.as_ref())
        .flatten();
    if limits.is_none() && st.config().limits.analysis_admins_only && !c.user.admin {
        return Err(ApiError::forbidden(match kind {
            "measure" => "Measuring cells is not open to everyone on this server",
            _ => "Cell detection is not open to everyone on this server",
        }));
    }
    let (_, access, h) = st.visible(&c.user, &p).await?;
    access
        .check(Action::Annotate)
        .map_err(|e| ApiError::forbidden(format!("analysis stores detections: {e}")))?;
    let rec = h.store.get_slide(&p_id(&h), &s).await?;
    crate::personal::not_for_everyone(&rec.uri)?;
    let (_, source) = slide_source(&st, &c, &p, &s).await?;
    let tag = Tag::of(&rec);
    let info = rec.apply_to(source.info());
    let mut params = body.get("params").cloned().unwrap_or_else(|| json!({}));
    if info.channels.is_rgb() {
        patina_core::stain::fill(&mut params, patina_core::stain::Stain::of_slide(&rec));
    }
    let mut on_cloud = false;
    // What limits a whole slide that machines share.
    let mut whole: Option<Whole> = None;
    let (spec, work): (JobSpec, Option<crate::jobs::Work>) = match kind {
        "detect" => {
            let id = body["detector"]
                .as_str()
                .ok_or_else(|| ApiError::bad("detector is required (see list_detectors)"))?;
            let location = patina_slide::locations::name_in(&rec.uri).map(str::to_owned);
            let slide = (s.clone(), rec.uri.clone());
            let placed = place_or_log(&st, &c.user, &p, slide, tag, "detect", Some(id)).await;
            let (on_worker, placement) = placed?;
            // A slide that no worker is near, on a server that starts a
            // machine for each run.
            on_cloud = !on_worker && location.is_none() && st.config().jobs.cloud_run.is_some();
            if on_cloud
                && patina_slide::is_stream_url(&rec.uri)
                && let Err(why) = crate::compute::on_started_machine(tag)
            {
                let slide = [(s.clone(), rec.uri.clone())];
                st.log_refused(&c.user, &p, &slide, &location, tag, &why)
                    .await;
                return Err(ApiError::forbidden(why));
            }
            let placement = if on_cloud {
                "on a machine started for it".to_owned()
            } else {
                placement
            };
            // On a worker near the data, the worker has the models, so the
            // server need not.
            let det = match st.detector(id) {
                Ok(d) => Some(d),
                Err(_) if on_worker => None,
                Err(e) => return Err(e),
            };
            if let Some(det) = &det {
                if !on_worker {
                    det.available().map_err(ApiError::bad)?;
                }
                det.fits(&info.channels).map_err(ApiError::bad)?;
            }
            let (w, h_) = (info.width() as f64, info.height() as f64);
            let region = if let Some(r) = body.get("region").filter(|r| !r.is_null()) {
                let mut r: Region = serde_json::from_value(r.clone())
                    .map_err(|e| ApiError::bad(format!("region: {e}")))?;
                r.bounds = [
                    r.bounds[0].max(0.0),
                    r.bounds[1].max(0.0),
                    r.bounds[2].min(w),
                    r.bounds[3].min(h_),
                ];
                r
            } else if let Some(r) = Region::from_args(&body, w, h_).map_err(ApiError::bad)? {
                r
            } else if let Some(a) = body["annotation"].as_str() {
                let saved = h.store.load_annotations(&p_id(&h), &s).await?;
                let sight = st.sight(&c.user, &access, &p, &s).await?;
                let (anns, _) = patina_core::geojson::parse(&sight.split(saved.features).0)
                    .map_err(ApiError::bad)?;
                let ann = anns
                    .iter()
                    .find(|x| x.id == a)
                    .ok_or_else(|| ApiError::bad(format!("no annotation {a} on this slide")))?;
                Region::of_annotation(ann, w, h_).map_err(ApiError::bad)?
            } else {
                return Err(ApiError::bad(
                    "say where: region, rect [x, y, width, height], whole_slide or annotation",
                ));
            };
            if region.width() <= 0.0 || region.height() <= 0.0 {
                return Err(ApiError::bad("the region is empty"));
            }
            if let Some(most) = whole_slides(&st).filter(|_| on_cloud && is_whole(&region, w, h_)) {
                let det = det
                    .clone()
                    .ok_or_else(|| ApiError::internal("no detector"))?;
                params = whole_params(params);
                whole = Some(Whole::plan(&st, most, det, &rec, &region, &params).await?);
            } else if let Some(l) = limits {
                l.check_area(region.width(), region.height(), info.microns_per_pixel)
                    .map_err(ApiError::bad)?;
            }
            let spec = JobSpec {
                kind: "detect".into(),
                user: c.user.login.clone(),
                project: Some(p.clone()),
                slide: Some(s.clone()),
                label: det
                    .as_ref()
                    .map_or_else(|| id.to_owned(), |d| d.label().to_owned()),
                detector: Some(id.to_owned()),
                region: Some(region.clone()),
                location,
                // What a worker, or this server after a restart, needs to
                // run it: the slide's file and record, and the parameters.
                task: Some(json!({
                    "uri": rec.uri, "record": rec, "params": params, "placement": placement,
                    "parts": whole.as_ref().map(Whole::parts),
                    "data": tag,
                })),
            };
            let work = match det {
                Some(det) if !on_worker && !on_cloud => Some(detect_work(
                    st.clone(),
                    c.user.clone(),
                    p.clone(),
                    s.clone(),
                    det,
                    region,
                    params,
                )),
                _ => None,
            };
            (spec, work)
        }
        "measure" => {
            let names = crate::steps::channel_names(&info.channels);
            let mp = patina_analysis::compartments::MeasureParams::from_args(&params, &names)
                .map_err(ApiError::bad)?;
            let slide = (s.clone(), rec.uri.clone());
            if place_or_log(&st, &c.user, &p, slide, tag, "measure", None)
                .await?
                .0
            {
                let step = crate::steps::Step {
                    kind: crate::steps::MEASURE,
                    label: "Measure cell compartments".into(),
                    detector: None,
                    params,
                };
                let slides = vec![(s.clone(), rec.uri.clone())];
                let jobs = st.start_step(&c.user, &p, step, slides).await;
                let job = jobs.into_iter().next();
                let job = job.ok_or_else(|| ApiError::internal("no job was started"))?;
                let detail = json!({
                    "kind": kind, "params": body.get("params"), "location": job.location,
                    "job": job.id,
                });
                st.audit(&c.user, "analysis_start", Some(&p), Some(&s), detail)
                    .await;
                return Ok(Json(job));
            }
            let spec = JobSpec {
                kind: "measure".into(),
                user: c.user.login.clone(),
                project: Some(p.clone()),
                slide: Some(s.clone()),
                label: "Measure cell compartments".into(),
                ..Default::default()
            };
            let (server, user, proj, slide) = (st.clone(), c.user.clone(), p.clone(), s.clone());
            let work: crate::jobs::Work = Box::new(move |pr: &Progress| {
                let dets = server.read_detections(&user, &proj, &slide)?;
                if dets.is_empty() {
                    return Err("no detections to measure: run cell detection first".into());
                }
                let (objects, ids) = patina_analysis::compartments::objects_of(&dets);
                drop(dets);
                let src = server.project_slide(&user, &proj, &slide)?;
                let (columns, rows) = patina_analysis::compartments::measure(
                    src.as_ref(),
                    &names,
                    &objects,
                    &mp,
                    pr,
                )?;
                pr.set_message("Storing measurements");
                let ((cells, cols, gating), [before_fp, after_fp]) =
                    server.update_detections(&user.login, &proj, &slide, |d| {
                        merge_measurements(d, &ids, &columns, rows)
                    })?;
                let mut r = json!({
                    "cells": cells,
                    "columns": cols,
                    "before_fingerprint": before_fp,
                    "after_fingerprint": after_fp,
                });
                if let Some(g) = gating {
                    r["gating_error"] = json!(g);
                }
                Ok(r)
            });
            (spec, Some(work))
        }
        other => {
            return Err(ApiError::bad(format!(
                "unknown kind {other}; use detect or measure"
            )));
        }
    };
    let detail = json!({
        "kind": spec.kind, "detector": spec.detector,
        "region": spec.region.as_ref().map(|r| r.bounds), "params": body.get("params"),
        "location": spec.location,
    });
    // Last, so that what is refused doesn't count.
    let runs = match (&whole, limits) {
        (Some(w), _) => Some(w.limits.runs()),
        (None, Some(l)) => Some(l.runs()),
        (None, None) => None,
    };
    let counted = match runs {
        Some(runs) => Some((runs, st.count_run(runs, &c.user.login).await?)),
        None => None,
    };
    let job = match work {
        Some(work) => st.jobs.submit(spec, work),
        None if on_cloud => {
            match start_machines(&st, spec, whole.map(|w| (w.machines, w.plan.tiles))).await {
                Ok(job) => job,
                Err(e) => {
                    if let Some((runs, ids)) = &counted {
                        st.give_run_back(*runs, ids).await;
                    }
                    return Err(e);
                }
            }
        }
        None => st.jobs.submit_remote(spec),
    };
    let mut detail = detail;
    detail["job"] = json!(job.id);
    st.audit(&c.user, "analysis_start", Some(&p), Some(&s), detail)
        .await;
    Ok(Json(job.status()))
}

/// The limits for whole slides that machines share, on a server that does
/// them.
fn whole_slides(st: &Server) -> Option<&WholeSlideLimits> {
    st.config().jobs.cloud_run.as_ref()?;
    st.config().limits.detection.as_ref()?.whole_slide.as_ref()
}

/// Whether a region is all of a slide. A window sends the region itself, so
/// `whole_slide` need not be there.
fn is_whole(r: &Region, width: f64, height: f64) -> bool {
    r.rings.is_empty() && r.bounds == [0.0, 0.0, width, height]
}

/// A whole slide has hundreds of thousands of cells, so there is less of
/// each: the nucleus alone, and only the mean of each channel.
fn whole_params(params: Value) -> Value {
    let mut p = match params {
        Value::Object(p) => p,
        _ => serde_json::Map::new(),
    };
    p.insert("skip_empty".into(), json!(true));
    p.insert("compact".into(), json!(true));
    p.insert("cell_expansion_um".into(), json!(0));
    Value::Object(p)
}

/// A whole slide, and how many machines share it.
struct Whole {
    limits: WholeSlideLimits,
    plan: Plan,
    /// About, on such a machine.
    seconds_a_tile: usize,
    machines: usize,
}

impl Whole {
    /// Look where the slide has tissue. Refused if it is more than the
    /// limits say.
    async fn plan(
        st: &Arc<Server>,
        limits: &WholeSlideLimits,
        det: Arc<dyn Detector>,
        rec: &patina_core::project::Slide,
        region: &Region,
        params: &Value,
    ) -> ApiResult<Self> {
        let (server, rec) = (st.clone(), rec.clone());
        let (region, params) = (region.clone(), params.clone());
        let seconds_a_tile = det.seconds_a_tile();
        let plan = blocking_api(move || {
            let source = server.open_source(&rec.uri).map_err(ApiError::internal)?;
            let info = rec.apply_to(source.info());
            let source = WithInfo::new(source, info);
            let plan = det.plan(&source, &region, &params);
            plan.map_err(ApiError::bad)?.ok_or_else(|| {
                ApiError::bad(format!("{} can't do a whole slide here", det.label()))
            })
        });
        let plan = plan.await?;
        if plan.tiles == 0 {
            return Err(ApiError::bad("No tissue was found on this slide"));
        }
        limits.check_tissue(plan.area_mm2).map_err(ApiError::bad)?;
        let run = st.config().jobs.cloud_run.as_ref();
        Ok(Self {
            limits: limits.clone(),
            seconds_a_tile,
            plan,
            machines: run.map_or(1, |r| r.machines(plan.tiles)),
        })
    }

    /// For the machines ([`crate::parts`]).
    fn parts(&self) -> Value {
        json!({ "of": self.machines, "tiles": self.plan.tiles })
    }

    /// Minutes until the cells are there: starting, the tiles of each machine,
    /// and putting it all together.
    fn minutes(&self) -> usize {
        let tiles = self.plan.tiles.div_ceil(self.machines);
        (90 + tiles * self.seconds_a_tile).div_ceil(60)
    }
}

/// `POST .../analysis/estimate`: what finding the cells of the whole slide
/// takes, without starting it.
#[utoipa::path(
    post,
    path = "/api/v1/projects/{p}/slides/{s}/analysis/estimate",
    tag = "jobs",
    summary = "How much tissue a whole slide has, and how long finding its cells takes; starts nothing",
    params(("p" = String, Path, description = "Project id"), ("s" = String, Path, description = "Slide id")),
    request_body(content = serde_json::Value, description = "detector (default: the first that suits the slide) and params"),
    responses((status = 200, description = "tissue_mm2, machines and minutes", body = serde_json::Value), (status = 400, description = "Not on this slide or this server", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn estimate_analysis(
    State(st): St,
    c: Caller,
    UrlPath((p, s)): UrlPath<(String, String)>,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    let limits = whole_slides(&st)
        .ok_or_else(|| ApiError::bad("This server doesn't do whole slides on machines"))?;
    let (_, access, h) = st.visible(&c.user, &p).await?;
    access
        .check(Action::Annotate)
        .map_err(|e| ApiError::forbidden(format!("analysis stores detections: {e}")))?;
    let rec = h.store.get_slide(&p_id(&h), &s).await?;
    crate::personal::not_for_everyone(&rec.uri)?;
    let (_, source) = slide_source(&st, &c, &p, &s).await?;
    let info = rec.apply_to(source.info());
    let det = match body["detector"].as_str() {
        Some(id) => st.detector(id)?,
        None => {
            let mut all = st.detectors().into_iter();
            all.find(|d| d.available().is_ok() && d.fits(&info.channels).is_ok())
                .ok_or_else(|| ApiError::bad("no detector here suits this slide"))?
        }
    };
    det.fits(&info.channels).map_err(ApiError::bad)?;
    let region = Region::rect(0.0, 0.0, info.width() as f64, info.height() as f64);
    let params = whole_params(body["params"].clone());
    let whole = Whole::plan(&st, limits, det, &rec, &region, &params).await?;
    Ok(Json(json!({
        "tissue_mm2": whole.plan.area_mm2.map(|a| (a * 10.0).round() / 10.0),
        "tiles": whole.plan.tiles,
        "machines": whole.machines,
        "minutes": whole.minutes(),
    })))
}

/// List a job and start the machine that runs it, or those that share it
/// ([`crate::cloud_run`]).
async fn start_machines(
    st: &Arc<Server>,
    spec: JobSpec,
    share: Option<(usize, usize)>,
) -> ApiResult<Arc<Job>> {
    use crate::cloud_run::{LOGIN, NAME, START};
    let run = st.config().jobs.cloud_run.clone();
    let run = run.ok_or_else(|| ApiError::internal("no [jobs.cloud_run]"))?;
    let started = st.jobs.run(move |jobs| {
        let worker = format!("{LOGIN}/{NAME}");
        let job = jobs.submit_to(spec, &worker, START);
        run.start(&job.id, share)
            .map(|()| job.clone())
            .map_err(|e| {
                log::error!("job {}: {e}", job.id);
                let why =
                    "No machine could be started to find the cells. Try again in a few minutes";
                if let Err(e) = jobs.complete(&job.id, &worker, Err(why.into())) {
                    log::warn!("job {}: {e}", job.id);
                }
                why
            })
    });
    started
        .await
        .map_err(|why| ApiError::new(axum::http::StatusCode::SERVICE_UNAVAILABLE, why))
}

/// [`place`], with a refusal in the movement log.
async fn place_or_log(
    st: &Server,
    user: &User,
    project: &str,
    slide: (String, String),
    tag: Tag,
    kind: &'static str,
    detector: Option<&str>,
) -> ApiResult<(bool, String)> {
    let placed = place(st, &slide.1, tag, kind, detector).await;
    if let Err(e) = &placed {
        let location = patina_slide::locations::name_in(&slide.1).map(str::to_owned);
        st.log_refused(user, project, &[slide], &location, tag, &e.message)
            .await;
    }
    placed
}

/// Where a `kind` of job (with `detector`, for detection) on the slide at
/// `uri` runs: on a worker (`true`) or the server, and why, for the job's status. Data is never
/// moved to reach compute: a location set to `worker` waits for a worker
/// rather than fall back to the server.
pub(crate) async fn place(
    st: &Server,
    uri: &str,
    tag: Tag,
    kind: &'static str,
    detector: Option<&str>,
) -> ApiResult<(bool, String)> {
    use patina_slide::locations::JobsAt;
    let Some(loc) = patina_slide::locations::location_of(uri) else {
        return Ok((false, "on the server".into()));
    };
    // With compute targets listed, a job no target may run is refused
    // (jobs = worker) or kept on the server (auto), never sent elsewhere.
    let targets = st.jobs.targets();
    if !targets.is_empty()
        && loc.jobs != JobsAt::Server
        && !targets.iter().any(|t| t.may_run(&loc.name, tag))
    {
        let why = crate::compute::why_none(&loc.name, tag);
        return match loc.jobs {
            JobsAt::Worker => Err(ApiError::bad(why)),
            _ => Ok((false, format!("on the server ({why})"))),
        };
    }
    // Without targets, a worker may have what its location is tagged for.
    if targets.is_empty()
        && loc.jobs != JobsAt::Server
        && let Err(why) = crate::governance::may_go(tag, &loc.name, None, &targets)
    {
        return match loc.jobs {
            JobsAt::Worker => Err(ApiError::bad(why)),
            _ => Ok((false, format!("on the server ({why})"))),
        };
    }
    let (name, detector) = (loc.name.clone(), detector.map(str::to_owned));
    let live = st
        .jobs
        .run(move |jobs| jobs.live_worker(&name, tag, kind, detector.as_deref()))
        .await;
    Ok(match (loc.jobs, live) {
        (JobsAt::Server, _) => (
            false,
            format!("on the server ({} has jobs = server)", loc.name),
        ),
        (JobsAt::Worker, Some(w)) => (
            true,
            format!("on a worker next to {} ({w} is there)", loc.name),
        ),
        (JobsAt::Worker, None) => (
            true,
            format!(
                "on a worker next to {} (jobs = worker; it waits for one)",
                loc.name
            ),
        ),
        (JobsAt::Auto, Some(w)) => (
            true,
            format!("on a worker next to {} ({w} is there)", loc.name),
        ),
        (JobsAt::Auto, None) => (
            false,
            format!(
                "on the server (no worker for {} has asked lately)",
                loc.name
            ),
        ),
    })
}

/// Cell detection over `region` of a project's slide, run on this
/// server, with the results stored with the slide.
fn detect_work(
    server: Arc<Server>,
    user: User,
    proj: String,
    slide: String,
    det: Arc<dyn Detector>,
    region: Region,
    params: Value,
) -> crate::jobs::Work {
    Box::new(move |pr: &Progress| {
        let src = server.project_slide(&user, &proj, &slide)?;
        let out = det.detect(src.as_ref(), &region, &params, pr)?;
        if pr.cancelled() {
            return Err(patina_core::analysis::CANCELLED.into());
        }
        pr.set_message("Storing detections");
        server.put_cells(&user.login, &proj, &slide, &region, out)
    })
}

fn may_see(c: &Caller, j: &Job) -> bool {
    c.user.admin || j.spec.user == c.user.login
}

#[derive(Deserialize)]
pub(crate) struct JobQuery {
    project: Option<String>,
    slide: Option<String>,
    /// Only queued and running jobs.
    #[serde(default)]
    active: bool,
    limit: Option<usize>,
}

/// The caller's jobs (administrators: everyone's), newest first.
#[utoipa::path(
    get,
    path = "/api/v1/jobs",
    tag = "jobs",
    summary = "Your analysis jobs (administrators: everyone's), newest first",
    params(("project" = Option<String>, Query, description = "Only this project"), ("slide" = Option<String>, Query, description = "Only this slide"), ("active" = Option<bool>, Query, description = "Only queued and running jobs"), ("limit" = Option<usize>, Query, description = "At most this many (default 100, at most 500)")),
    responses((status = 200, body = Vec<JobStatus>), (status = 401, description = "Not signed in", body = ErrorBody))
)]
pub(crate) async fn list_jobs(
    State(st): St,
    c: Caller,
    Query(q): Query<JobQuery>,
) -> Json<Vec<JobStatus>> {
    let list = st.jobs.run(|jobs| jobs.list()).await;
    let list = list
        .into_iter()
        .filter(|j| may_see(&c, j))
        .filter(|j| q.project.is_none() || j.spec.project == q.project)
        .filter(|j| q.slide.is_none() || j.spec.slide == q.slide)
        .filter(|j| !q.active || !j.is_finished())
        .take(q.limit.unwrap_or(100).min(500))
        .map(|j| j.status())
        .collect();
    Json(list)
}

async fn job_of(st: &Server, c: &Caller, id: &str) -> ApiResult<Arc<Job>> {
    let wanted = id.to_owned();
    st.jobs
        .run(move |jobs| jobs.get(&wanted))
        .await
        .filter(|j| may_see(c, j))
        .ok_or_else(|| ApiError::not_found(format!("job {id}")))
}

#[utoipa::path(
    get,
    path = "/api/v1/jobs/{id}",
    tag = "jobs",
    summary = "One job, with its place in the queue",
    params(("id" = String, Path, description = "Job id")),
    responses((status = 200, body = JobStatus), (status = 401, description = "Not signed in", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn get_job(
    State(st): St,
    c: Caller,
    UrlPath(id): UrlPath<String>,
) -> ApiResult<Json<Value>> {
    let j = job_of(&st, &c, &id).await?;
    let of = id.clone();
    let ahead = st.jobs.run(move |jobs| jobs.ahead(&of)).await;
    let status = JobStatus {
        ahead,
        ..j.status()
    };
    let mut v = serde_json::to_value(status).map_err(ApiError::internal)?;
    if let Some(n) = st.jobs.run(move |jobs| jobs.position(&id)).await {
        v["queue_position"] = json!(n);
    }
    Ok(Json(v))
}

#[utoipa::path(
    post,
    path = "/api/v1/jobs/{id}/cancel",
    tag = "jobs",
    summary = "Cancel a queued or running job",
    params(("id" = String, Path, description = "Job id")),
    responses((status = 200, body = JobStatus), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn cancel_job(
    State(st): St,
    c: Caller,
    UrlPath(id): UrlPath<String>,
) -> ApiResult<Json<JobStatus>> {
    let mut j = job_of(&st, &c, &id).await?;
    if !j.is_finished() {
        j = st.jobs.run(move |jobs| jobs.cancel(&j)).await;
        st.audit(
            &c.user,
            "analysis_cancel",
            j.spec.project.as_deref(),
            j.spec.slide.as_deref(),
            json!({ "job": j.id }),
        )
        .await;
    }
    Ok(Json(j.status()))
}

/// Count, classes, per-measurement statistics and runs of a slide's
/// detections, as the desktop's `detections.summary` reports them.
#[utoipa::path(
    get,
    path = "/api/v1/projects/{p}/slides/{s}/detections/summary",
    tag = "annotations",
    summary = "Counts and classes of a slide's stored detections",
    params(("p" = String, Path, description = "Project id"), ("s" = String, Path, description = "Slide id")),
    responses((status = 200, body = serde_json::Value), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn detections_summary(
    State(st): St,
    c: Caller,
    UrlPath((p, s)): UrlPath<(String, String)>,
) -> ApiResult<Json<Value>> {
    let (_, _, h) = st.visible(&c.user, &p).await?;
    let Some(bytes) = h.store.load_detections(&p_id(&h), &s).await? else {
        return Ok(Json(json!({ "count": 0 })));
    };
    let _turn = crate::server::turn_to_decode(bytes.len()).await;
    let d = tokio::task::spawn_blocking(move || Detections::decode(&bytes))
        .await
        .map_err(ApiError::internal)?
        .map_err(ApiError::internal)?;
    Ok(Json(summary_json(&d)))
}

/// The detections' summary as JSON.
pub fn summary_json(d: &Detections) -> Value {
    let finite = |v: f64| if v.is_finite() { json!(v) } else { Value::Null };
    let cols: Vec<Value> = d
        .summary()
        .into_iter()
        .map(|s| {
            json!({"name": s.name, "count": s.count, "mean": finite(s.mean),
                   "std": finite(s.std), "min": finite(s.min), "max": finite(s.max)})
        })
        .collect();
    json!({
        "count": d.len(),
        // Every detection is one cell, as Explore counts them; some also
        // carry a cell outline around the nucleus (N64).
        "cells": d.len(),
        "cell_outlines": d.items().iter().filter(|x| x.is_cell()).count(),
        "classes": d.class_counts(),
        "measurements": cols,
        "runs": d.runs,
        "gating": d.gating,
    })
}

/// The analysis and job routes.
pub(crate) fn routes() -> Router<Arc<Server>> {
    let slide = "/api/v1/projects/{p}/slides/{s}";
    Router::new()
        .route("/api/v1/analysis/detectors", get(list_detectors))
        .route("/api/v1/analysis/models", get(list_models))
        .route("/api/v1/analysis/models/download", post(download_models))
        .route(&format!("{slide}/analysis"), post(start_analysis))
        .route(
            &format!("{slide}/analysis/estimate"),
            post(estimate_analysis),
        )
        .route(
            &format!("{slide}/detections/summary"),
            get(detections_summary),
        )
        .route("/api/v1/jobs", get(list_jobs))
        .route("/api/v1/jobs/{id}", get(get_job))
        .route("/api/v1/jobs/{id}/cancel", post(cancel_job))
}

#[cfg(test)]
mod tests {
    use super::*;
    use patina_core::detection::Detection;

    /// N64: nuclei with no cell outline (Cellpose-SAM, StarDist) gave
    /// `cells: 0` beside `count: 190`, while Explore said 190 cells.
    #[test]
    fn every_detection_counts_as_a_cell() {
        let ring = |x: f32| vec![[x, 0.0], [x + 4.0, 0.0], [x + 4.0, 4.0], [x, 4.0]];
        let mut d = Detections::new();
        let mut rows: Vec<(Detection, Vec<f32>)> = (0..5)
            .map(|i| {
                (
                    Detection {
                        nucleus: ring(i as f32 * 10.0),
                        ..Detection::default()
                    },
                    vec![],
                )
            })
            .collect();
        rows[0].0.cell = ring(-2.0);
        d.append(&[], rows);
        let v = summary_json(&d);
        assert_eq!(
            (v["count"].as_u64(), v["cells"].as_u64()),
            (Some(5), Some(5))
        );
        assert_eq!(v["cell_outlines"], 1);
    }
}
