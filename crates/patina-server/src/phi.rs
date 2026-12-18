//! The PHI check on the server (Phase 10a; see `docs/phi.md`). The server
//! holds the slide files, so it checks them: every slide added to a project
//! (`POST .../slides` or `.../slides/register`) is checked in a background
//! job, and `POST .../phi/check` checks slides again. Each result is kept
//! with the slide by [`patina_phi::record`] (pairs under source `phi`, the
//! `needs-review` tag when flagged, Candidate boxes for writing on the
//! slide), and the slide's PHI status becomes `flagged` or `no_findings`,
//! unless a person already set `contains_phi` or `deidentified`.

#[allow(unused_imports)]
use crate::error::ErrorBody;
use std::path::Path;
use std::sync::{Arc, Mutex};

use axum::extract::{Path as UrlPath, State};
use axum::routing::post;
use axum::{Json, Router};
use patina_core::project::ProjectStore;
use patina_core::{Action, JobStatus, Progress};
use patina_phi::images::{Ocrs, TextReader};
use patina_phi::{Options, Rules};
use pollster::block_on;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::db::User;
use crate::error::{ApiError, ApiResult};
use crate::jobs::JobSpec;
use crate::server::{Caller, Server, St, p_id};

/// `[phi]` in the server's config file.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct PhiConfig {
    /// Check every slide added to a project (default true).
    pub check_on_add: bool,
    /// The rules the check runs under: empty for Patina's defaults,
    /// `submission` for files a de-identification pipeline made (any label,
    /// macro, thumbnail or other image left in them is a finding), or the
    /// path of a site rules file, which goes in front of the defaults.
    pub rules: String,
}

impl Default for PhiConfig {
    fn default() -> Self {
        Self {
            check_on_add: true,
            rules: String::new(),
        }
    }
}

impl PhiConfig {
    /// The rules this config names.
    pub fn load_rules(&self) -> Result<Rules, String> {
        Rules::load(&self.rules).map_err(|e| format!("[phi] rules: {e}"))
    }
}

/// The OCR models' name in the server's model folder and in
/// `POST /api/v1/analysis/models/download`.
pub const OCR_MODELS: &str = "ocrs";

/// Who the check records as having set a slide's PHI status.
pub const CHECKER: &str = "phi-check";

/// Statuses the check may replace; `contains_phi` and `deidentified` are a
/// person's and stay.
const REPLACEABLE: [&str; 4] = [
    "unknown",
    "flagged",
    "no_findings",
    patina_core::setup::PUBLIC_SOURCE,
];

static READER: Mutex<Option<Arc<Ocrs>>> = Mutex::new(None);

/// The OCR reader, once its models are in the server's model folder
/// (`ocrs` beside the detectors).
fn reader(models: &Path) -> Option<Arc<Ocrs>> {
    let mut r = READER.lock().ok()?;
    if r.is_none() {
        let dir = models.join(OCR_MODELS);
        if !patina_phi::models::ocrs_installed(&dir) {
            return None;
        }
        match Ocrs::load(&dir) {
            Ok(o) => *r = Some(Arc::new(o)),
            Err(e) => log::warn!("PHI check: OCR models did not load: {e}"),
        }
    }
    r.clone()
}

impl Server {
    /// Mark slides added from public dataset `dataset` as `public_source`
    /// (never over a status already set), recorded and audited as the
    /// person who added them.
    pub(crate) fn mark_public_source(
        &self,
        user: &User,
        project: &str,
        slides: &[String],
        dataset: &str,
    ) {
        let fresh: Vec<String> = slides
            .iter()
            .filter(|s| self.db.phi(project, s).is_ok_and(|p| p == "unknown"))
            .cloned()
            .collect();
        if fresh.is_empty() {
            return;
        }
        let state = patina_core::setup::PUBLIC_SOURCE;
        match self.db.set_phi(project, &fresh, state, &user.login) {
            Ok(old) => {
                for (s, was) in fresh.iter().zip(&old) {
                    self.audit(
                        user,
                        "phi_set",
                        Some(project),
                        Some(s),
                        serde_json::json!({
                            "from": was,
                            "to": state,
                            "reason": format!("public dataset {dataset}, added without a PHI check"),
                        }),
                    );
                }
            }
            Err(e) => log::warn!("{project}: could not mark public slides: {e}"),
        }
    }

    /// Whether slides added to a project are checked for PHI (on unless
    /// `[phi] check_on_add = false` in `server.toml`).
    pub(crate) fn check_phi_on_add(&self) -> bool {
        self.config().phi.check_on_add
    }

    /// Check slides (id, path) of a project in one background job.
    pub(crate) fn start_phi_check(
        self: &Arc<Self>,
        user: &User,
        project: &str,
        slides: Vec<(String, String)>,
    ) -> JobStatus {
        let spec = JobSpec {
            kind: "phi_check".into(),
            user: user.login.clone(),
            project: Some(project.to_owned()),
            slide: (slides.len() == 1).then(|| slides[0].0.clone()),
            label: format!(
                "Check {} slide{} for PHI",
                slides.len(),
                if slides.len() == 1 { "" } else { "s" }
            ),
            ..Default::default()
        };
        let (server, login, proj) = (self.clone(), user.login.clone(), project.to_owned());
        let job = self.jobs.submit(
            spec,
            Box::new(move |pr: &Progress| {
                pr.set_total(slides.len());
                let mut out = Vec::new();
                for (id, uri) in &slides {
                    if pr.cancelled() {
                        return Err(patina_core::analysis::CANCELLED.into());
                    }
                    pr.set_message("Checking for PHI");
                    out.push(match server.phi_check_one(&login, &proj, id, uri) {
                        Ok(v) => v,
                        Err(e) => json!({ "slide": id, "error": e }),
                    });
                    pr.step();
                }
                let flagged = out.iter().filter(|r| r["status"] == "flagged").count();
                Ok(json!({ "checked": out.len(), "flagged": flagged, "slides": out }))
            }),
        );
        job.status()
    }

    /// Check one slide file and keep the result.
    fn phi_check_one(
        &self,
        login: &str,
        project: &str,
        slide: &str,
        uri: &str,
    ) -> Result<Value, String> {
        // A file on this server, or a slide it streams from a public bucket.
        if !patina_slide::is_stream_url(uri) && !Path::new(uri).exists() {
            return Err("not a file on this server".into());
        }
        let rules = self.config().phi.load_rules()?;
        let reader = reader(&self.models_dir());
        let report = patina_phi::check_with(
            Path::new(uri),
            &Options {
                rules: &rules,
                reader: reader.as_deref().map(|r| r as &dyn TextReader),
                overview: true,
            },
        );
        let user = self.db.user_by_login(login).map_err(|e| e.to_string())?;
        let (_, _, h) = self.visible(&user, project).map_err(|e| e.message)?;
        let done = {
            let _guard = h.write.blocking_lock();
            h.store.set_actor(&user.login);
            block_on(patina_phi::record::record(
                &h.store,
                &p_id(&h),
                &slide.to_owned(),
                &report,
            ))
            .map_err(|e| e.to_string())?
        };
        let state = report.status.as_str();
        let was = self.db.phi(project, slide).map_err(|e| e.to_string())?;
        let set = REPLACEABLE.contains(&was.as_str());
        if set && was != state {
            self.db
                .set_phi(project, &[slide.to_owned()], state, CHECKER)
                .map_err(|e| e.to_string())?;
        }
        self.audit(
            &user,
            "phi_check",
            Some(project),
            Some(slide),
            json!({
                "status": state,
                "findings": report.findings.len(),
                "rules": report.rules_version,
                "phi": if set { state } else { was.as_str() },
            }),
        );
        Ok(json!({
            "slide": slide,
            "status": state,
            "findings": report.findings.len(),
            "high": report.high(),
            "candidates": done.candidates,
            "ocr": report.engines.contains_key("ocr"),
            "phi": if set { state.to_owned() } else { was },
        }))
    }
}

#[derive(Deserialize, Default, utoipa::ToSchema)]
pub(crate) struct CheckBody {
    #[serde(default)]
    slides: Vec<String>,
}

/// Check slides again (all of the project's when none are named), in a
/// background job; poll `GET /api/v1/jobs/{id}`.
#[utoipa::path(
    post,
    path = "/api/v1/projects/{p}/phi/check",
    tag = "phi",
    summary = "Check slides for PHI again (all of the project's when none are named), in a background job",
    params(("p" = String, Path, description = "Project id")),
    request_body = Option<CheckBody>,
    responses((status = 200, body = JobStatus), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn check(
    State(st): St,
    c: Caller,
    UrlPath(p): UrlPath<String>,
    body: Option<Json<CheckBody>>,
) -> ApiResult<Json<JobStatus>> {
    let want = body.map(|b| b.0.slides).unwrap_or_default();
    let (h, _g, _) = st.writable(&c.user, &p, Action::Annotate).await?;
    let all = h.store.list_slides(&p_id(&h)).await?;
    let slides: Vec<(String, String)> = if want.is_empty() {
        all.into_iter().map(|s| (s.id, s.uri)).collect()
    } else {
        want.iter()
            .map(|w| {
                all.iter()
                    .find(|s| &s.id == w)
                    .map(|s| (s.id.clone(), s.uri.clone()))
                    .ok_or_else(|| ApiError::not_found(format!("slide {w}")))
            })
            .collect::<ApiResult<_>>()?
    };
    if slides.is_empty() {
        return Err(ApiError::bad("the project has no slides"));
    }
    Ok(Json(st.start_phi_check(&c.user, &p, slides)))
}

pub(crate) fn routes() -> Router<Arc<Server>> {
    Router::new().route("/api/v1/projects/{p}/phi/check", post(check))
}
