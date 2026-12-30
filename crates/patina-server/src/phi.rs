//! The PHI check on the server (Phase 10a; see `docs/phi.md`). The server
//! holds the slide files, so it checks them: every slide added to a project
//! (`POST .../slides` or `.../slides/register`) is checked in a background
//! job, and `POST .../phi/check` checks slides again. Each result is kept
//! with the slide by [`patina_phi::record`] (pairs under source `phi`, the
//! `needs-review` tag when flagged, Candidate boxes for writing on the
//! slide), and the slide's PHI status becomes `flagged` or `no_findings`,
//! unless a person already set `contains_phi` or `deidentified`.

use crate::error::ErrorBody;
use crate::sync::Locked;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use axum::extract::{Path as UrlPath, Query, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use patina_core::project::SlideQuery;
use patina_core::{Action, JobStatus, Progress};
use patina_phi::images::{Ocrs, TextReader};
use patina_phi::{Options, Rules};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::db::User;
use crate::error::{ApiError, ApiResult};
use crate::jobs::{Job, Work};
use crate::server::{Caller, Server, St, p_id};
use crate::steps::Step;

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
pub(crate) fn reader(models: &Path) -> Option<Arc<Ocrs>> {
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

/// Slides a check reads at once: half the cores, so the server stays
/// quick to answer, and few enough to hold in memory.
fn readers() -> usize {
    std::thread::available_parallelism()
        .map_or(1, |n| n.get() / 2)
        .clamp(1, 8)
}

impl Server {
    /// Mark slides added from public dataset `dataset` as `public_source`
    /// (never over a status already set), recorded and audited as the
    /// person who added them.
    pub(crate) async fn mark_public_source(
        &self,
        user: &User,
        project: &str,
        slides: &[String],
        dataset: &str,
    ) {
        let mut fresh = Vec::new();
        for s in slides {
            if self.db.phi(project, s).await.is_ok_and(|p| p == "unknown") {
                fresh.push(s.clone());
            }
        }
        if fresh.is_empty() {
            return;
        }
        let state = patina_core::setup::PUBLIC_SOURCE;
        match self.db.set_phi(project, &fresh, state, &user.login).await {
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
                    ).await;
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

    /// Check slides (id, path) of a project in the background, each where
    /// its data is worked on ([`crate::steps`]). At least one job.
    pub(crate) async fn start_phi_check(
        self: &Arc<Self>,
        user: &User,
        project: &str,
        slides: Vec<(String, String)>,
    ) -> Vec<JobStatus> {
        self.start_step(user, project, Step::phi_check(), slides)
            .await
    }

    /// The work of a check the server was running when it stopped: the
    /// slides it had not come to yet.
    pub(crate) fn phi_work_again(self: &Arc<Self>, job: &Job) -> Option<Work> {
        let project = job.spec.project.clone()?;
        let user = crate::sync::wait(self.db.user_by_login(&job.spec.user)).ok()?;
        let want: std::collections::HashSet<&str> = job.spec.task.as_ref()?["slides"]
            .as_array()?
            .iter()
            .filter_map(Value::as_str)
            .collect();
        let (_, _, h) = crate::sync::wait(self.visible(&user, &project)).ok()?;
        let all =
            crate::sync::wait(h.store.query_slides(&p_id(&h), &SlideQuery::default())).ok()?;
        let left = all
            .into_iter()
            .filter(|s| want.contains(s.id.as_str()))
            // Both are UTC times written the same way.
            .filter(|s| {
                !s.metadata.iter().any(|kv| {
                    kv.source == patina_phi::record::SOURCE
                        && kv.key == patina_phi::record::KEY_CHECKED
                        && kv.value > job.created
                })
            })
            .map(|s| (s.id, s.uri))
            .collect();
        Some(self.phi_work(user.login, project, left))
    }

    pub(crate) fn phi_work(
        self: &Arc<Self>,
        login: String,
        project: String,
        slides: Vec<(String, String)>,
    ) -> Work {
        let server = self.clone();
        Box::new(move |pr: &Progress| {
            pr.set_total(slides.len());
            pr.set_message("Checking for PHI");
            // Once for the job: compiling the rules takes longer than
            // checking a small file.
            let rules = server.config().phi.load_rules();
            // Reading a slide keeps one core busy, so several are read at
            // once; results are stored one at a time.
            let next = AtomicUsize::new(0);
            let out: Vec<Mutex<Value>> = slides.iter().map(|_| Mutex::default()).collect();
            std::thread::scope(|s| {
                for _ in 0..readers().min(slides.len()) {
                    s.spawn(|| {
                        while !pr.cancelled()
                            && let i = next.fetch_add(1, Ordering::Relaxed)
                            && let Some((id, uri)) = slides.get(i)
                        {
                            let r = rules
                                .as_ref()
                                .map_err(String::clone)
                                .and_then(|rules| {
                                    server.phi_check_one(&login, &project, id, uri, rules)
                                })
                                .unwrap_or_else(|e| json!({ "slide": id, "error": e }));
                            *out[i].locked() = r;
                            pr.step();
                        }
                    });
                }
            });
            if pr.cancelled() {
                return Err(patina_core::analysis::CANCELLED.into());
            }
            let out: Vec<Value> = out
                .into_iter()
                .map(|v| v.into_inner().expect("check result"))
                .collect();
            let failed = out.iter().filter(|r| r["error"].is_string()).count();
            let checked = out.len() - failed;
            let flagged = out.iter().filter(|r| r["status"] == "flagged").count();
            Ok(json!({
                "checked": checked,
                "flagged": flagged,
                "failed": failed,
                "slides": out,
            }))
        })
    }

    /// Check one slide file and keep the result.
    fn phi_check_one(
        &self,
        login: &str,
        project: &str,
        slide: &str,
        uri: &str,
        rules: &Rules,
    ) -> Result<Value, String> {
        // A file on this server, or a slide it streams from a public bucket.
        crate::steps::readable(uri)?;
        let reader = reader(&self.models_dir());
        let report = patina_phi::check_with(
            Path::new(uri),
            &Options {
                rules,
                reader: reader.as_deref().map(|r| r as &dyn TextReader),
                overview: true,
            },
        );
        self.keep_phi(login, project, slide, &report)
    }

    /// Keep the result of a check with its slide.
    pub(crate) fn keep_phi(
        &self,
        login: &str,
        project: &str,
        slide: &str,
        report: &patina_phi::Report,
    ) -> Result<Value, String> {
        let user = crate::sync::wait(self.db.user_by_login(login)).map_err(|e| e.to_string())?;
        let (_, _, h) = crate::sync::wait(self.visible(&user, project)).map_err(|e| e.message)?;
        let done = {
            let _guard = crate::sync::wait(h.lock()).map_err(|e| e.to_string())?;
            crate::sync::wait(patina_phi::record::record(
                &*h.store,
                &p_id(&h),
                &slide.to_owned(),
                report,
            ))
            .map_err(|e| e.to_string())?
        };
        let state = report.status.as_str();
        let was = crate::sync::wait(self.db.phi(project, slide)).map_err(|e| e.to_string())?;
        let set = REPLACEABLE.contains(&was.as_str());
        if set && was != state {
            crate::sync::wait(
                self.db
                    .set_phi(project, &[slide.to_owned()], state, CHECKER),
            )
            .map_err(|e| e.to_string())?;
        }
        crate::sync::wait(self.audit(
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
        ));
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
#[schema(as = PhiCheckBody)]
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
    // With slides in several places there are several jobs, all with the run id
    // of the first.
    let jobs = st.start_phi_check(&c.user, &p, slides).await;
    jobs.into_iter()
        .next()
        .map(Json)
        .ok_or_else(|| ApiError::internal("no check was started"))
}

/// The project's slides with their pairs, and each one's PHI status.
async fn slides_and_status(
    st: &Server,
    c: &Caller,
    p: &str,
) -> ApiResult<(
    Vec<patina_core::Slide>,
    std::collections::BTreeMap<String, String>,
)> {
    let (_, _, h) = st.visible(&c.user, p).await?;
    let slides = h
        .store
        .query_slides(&p_id(&h), &patina_core::project::SlideQuery::default())
        .await?;
    let phi = st
        .db
        .phi_states(p)
        .await?
        .into_iter()
        .map(|(k, (v, _, _))| (k, v))
        .collect();
    Ok((slides, phi))
}

#[derive(Deserialize, Default)]
pub(crate) struct TriageQuery {
    /// Most example slide names listed per leak (default 5).
    examples: Option<usize>,
}

/// Every slide in one triage bucket, riskiest first (`not_checked`,
/// `writing`, `leak`, `marks`, `clean`, `signed_off`), by case, from the
/// stored PHI check reports; and the leaks (metadata fields and images
/// flagged) grouped by kind and field across all slides, so a fault in a
/// de-identification pipeline shows once. Masked values only.
#[utoipa::path(
    get,
    path = "/api/v1/projects/{p}/phi/triage",
    tag = "phi",
    summary = "Sort a project's slides into PHI triage buckets by case, with leaks grouped by field",
    params(("p" = String, Path, description = "Project id"), ("examples" = Option<usize>, Query, description = "Example slide names per leak (default 5)")),
    responses((status = 200, body = serde_json::Value), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn triage(
    State(st): St,
    c: Caller,
    UrlPath(p): UrlPath<String>,
    Query(q): Query<TriageQuery>,
) -> ApiResult<Json<Value>> {
    let (slides, phi) = slides_and_status(&st, &c, &p).await?;
    Ok(Json(patina_core::phi_triage::triage(
        &slides,
        &phi,
        q.examples.unwrap_or(5).min(50),
    )))
}

#[derive(Deserialize, Default)]
pub(crate) struct CertificateQuery {
    /// `csv` adds the rows as CSV text.
    format: Option<String>,
    /// Fingerprint every file again and say which changed since its check.
    verify: Option<bool>,
}

/// The PHI certificate of a project: every slide with its file's
/// fingerprint as checked, the rules and time of the check, its findings,
/// its PHI status, who signed it off and when, any second check and any
/// de-identified copy; and whether the set is complete (every slide signed
/// off, every slide needing a copy has one). Audited as `phi_certificate`.
#[utoipa::path(
    get,
    path = "/api/v1/projects/{p}/phi/certificate",
    tag = "phi",
    summary = "The PHI certificate: each slide's check, status and sign-off, and whether the set is complete",
    params(("p" = String, Path, description = "Project id"), ("format" = Option<String>, Query, description = "csv adds the rows as CSV text"), ("verify" = Option<bool>, Query, description = "Fingerprint every file again and mark those changed since their check")),
    responses((status = 200, body = serde_json::Value), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn certificate(
    State(st): St,
    c: Caller,
    UrlPath(p): UrlPath<String>,
    Query(q): Query<CertificateQuery>,
) -> ApiResult<Json<Value>> {
    let (slides, phi) = slides_and_status(&st, &c, &p).await?;
    let mut cert = patina_core::phi_triage::certificate(&slides, &phi);
    if q.verify == Some(true) {
        let changed = tokio::task::spawn_blocking(move || {
            slides
                .iter()
                .filter_map(|s| {
                    let report: Value = s
                        .metadata
                        .iter()
                        .find(|kv| {
                            kv.source == patina_core::project::SOURCE_PHI
                                && kv.key == patina_core::project::KEY_PHI_REPORT
                        })
                        .and_then(|kv| serde_json::from_str(&kv.value).ok())?;
                    patina_phi::file_changed(Path::new(&s.uri), &report).map(|w| (s.id.clone(), w))
                })
                .collect::<std::collections::BTreeMap<_, _>>()
        })
        .await
        .map_err(|e| crate::error::ApiError::internal(e.to_string()))?;
        patina_core::phi_triage::mark_changed(&mut cert, &changed);
    }
    cert["project"] = json!(p);
    cert["made_at"] = json!(crate::db::now());
    cert["made_by"] = json!(c.user.login);
    if q.format.as_deref() == Some("csv") {
        cert["csv"] = json!(patina_core::phi_triage::certificate_csv(&cert));
    }
    st.audit(
        &c.user,
        "phi_certificate",
        Some(&p),
        None,
        json!({
            "slides": cert["slides"],
            "signed_off": cert["signed_off"],
            "complete": cert["complete"],
            "verified": q.verify == Some(true),
        }),
    )
    .await;
    Ok(Json(cert))
}

pub(crate) fn routes() -> Router<Arc<Server>> {
    Router::new()
        .route("/api/v1/projects/{p}/phi/check", post(check))
        .route("/api/v1/projects/{p}/phi/triage", get(triage))
        .route("/api/v1/projects/{p}/phi/certificate", get(certificate))
}
