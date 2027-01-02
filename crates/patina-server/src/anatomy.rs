//! Outlining anatomy on the CT series of a project's DICOM archive: a job
//! for one series, or one for each series of a study or project. A model
//! draws the outlines (`patina-anatomy`), and they are kept in the archive
//! as a DICOM Segmentation in the scan's own study, so every viewer finds
//! them where it looks for outlines. A new run replaces the last one.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use patina_anatomy::run::{Networks, Outliner};
use patina_core::analysis::CANCELLED;
use patina_core::{Action, JobStatus, Progress};
use patina_dicom_store::{DicomStore, SeriesRow};
use patina_radiology::anatomy::{GROUPS, group};
use patina_radiology::{Found, Segmentation, Series, SeriesSource, SlicePixels};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::db::User;
use crate::dicomweb::{blocking_api, held, store_one};
use crate::error::{ApiError, ApiResult, ErrorBody};
use crate::jobs::{Job, JobSpec, Work};
use crate::server::{Caller, Server, St};
use crate::sync::{Locked, wait};

pub(crate) const KIND: &str = "anatomy";

/// Series with fewer slices are scouts and the like: left out unless named.
pub(crate) const FEWEST: i64 = 10;

/// What the outlines' series is called, by `patina-anatomy`.
const CALLED: &str = "Anatomy outlined by a model";

pub(crate) type Archive = Arc<dyn DicomStore>;

/// One series of the archive.
pub(crate) struct Stored {
    archive: Archive,
    row: SeriesRow,
}

impl Stored {
    pub(crate) fn row(&self) -> &SeriesRow {
        &self.row
    }

    pub(crate) fn read(&self) -> Result<Series, String> {
        let uid = &self.row.series_instance_uid;
        let list = self.archive.instances(uid).map_err(|e| e.to_string())?;
        let mut headers = Vec::with_capacity(list.len());
        for i in list {
            let bytes = self.archive.retrieve(&i.sop_instance_uid);
            let bytes = bytes.map_err(|e| e.to_string())?;
            let header = patina_radiology::header_from_part10(&bytes, i.sop_instance_uid);
            headers.push(header.map_err(|e| e.to_string())?);
        }
        let all = patina_radiology::series_from_headers(headers);
        all.into_iter()
            .next()
            .ok_or_else(|| "it holds no images".into())
    }
}

#[async_trait]
impl SeriesSource for Stored {
    fn name(&self) -> String {
        self.row.series_description.clone()
    }

    async fn find(&self) -> patina_radiology::Result<Found> {
        let series = self.read().map_err(patina_radiology::Error::Unsupported)?;
        Ok(Found {
            series: vec![series],
            ..Found::default()
        })
    }

    async fn pixels(&self, series: &Series, index: usize) -> patina_radiology::Result<SlicePixels> {
        let no = |e: String| patina_radiology::Error::Unsupported(e);
        let slice = series.slices.get(index);
        let slice = slice.ok_or_else(|| no(format!("no slice {index}")))?;
        let bytes = self.archive.retrieve(&slice.key);
        bytes
            .map(SlicePixels::Part10)
            .map_err(|e| no(e.to_string()))
    }
}

/// The series that each file of outlines read so far is on, by its SOP
/// Instance UID; `None` for a file Patina did not make. What a UID names
/// never changes, and reading the file again takes time in a large project.
static READ: LazyLock<Mutex<HashMap<String, Option<String>>>> = LazyLock::new(Mutex::default);

/// The outlines Patina keeps in a study: the scan's series, and their file.
pub(crate) fn kept(archive: &dyn DicomStore, study: &str) -> Result<Vec<(String, String)>, String> {
    let mut out = Vec::new();
    for s in archive.series(study).map_err(|e| e.to_string())? {
        if s.modality != "SEG" || s.series_description != CALLED {
            continue;
        }
        let files = archive.instances(&s.series_instance_uid);
        for i in files.map_err(|e| e.to_string())? {
            let sop = i.sop_instance_uid;
            let had = READ.locked().get(&sop).cloned();
            let on = match had {
                Some(on) => on,
                None => {
                    let bytes = archive.retrieve(&sop).map_err(|e| e.to_string())?;
                    let on = match Segmentation::read(&bytes) {
                        Ok(m) => (m.maker == patina_radiology::anatomy::MAKER).then_some(m.series),
                        Err(e) => {
                            log::warn!("outlines {sop}: {e}");
                            None
                        }
                    };
                    READ.locked().insert(sop.clone(), on.clone());
                    on
                }
            };
            out.extend(on.map(|series| (series, sop)));
        }
    }
    Ok(out)
}

/// The structures in a file of outlines, with their volumes on `series`.
fn structures(bytes: &[u8], series: &Series) -> Result<Value, String> {
    let mask = Segmentation::read(bytes).and_then(|m| m.place(series));
    let mask = mask.map_err(|e| e.to_string())?;
    let list: Vec<Value> = mask
        .structures()
        .iter()
        .map(|s| {
            json!({
                "number": s.number,
                "name": s.name,
                "group": GROUPS[group(&s.name)],
                "volume_ml": mask.volume_ml(s.number),
                "reaches_end_of_scan": mask.cut_off(s.number),
            })
        })
        .collect();
    Ok(json!({
        "model": mask.structures().first().map(|s| &s.program),
        "structures": list,
    }))
}

impl Server {
    /// Outline anatomy with this instead of the networks, for tests.
    pub fn set_outliner(&self, o: Arc<dyn Outliner>) {
        *crate::sync::Shared::writing(&self.outliner) = Some(o);
    }

    fn outliner(&self) -> Arc<dyn Outliner> {
        let given = crate::sync::Shared::reading(&self.outliner).clone();
        given.unwrap_or_else(|| {
            Arc::new(Networks {
                dir: Some(self.models_dir()),
            })
        })
    }

    pub(crate) fn anatomy_again(self: &Arc<Self>, job: &Job) -> Option<Work> {
        let spec = &job.spec;
        let task = spec.task.as_ref().filter(|_| spec.kind == KIND)?;
        let user = wait(self.db.user_by_login(&spec.user)).ok()?;
        Some(work(
            self.clone(),
            user,
            spec.project.clone()?,
            task["study"].as_str()?.to_owned(),
            task["series"].as_str()?.to_owned(),
            task["fast"] == true,
        ))
    }
}

/// The series `uid` of `study`, or why there is none.
pub(crate) fn find(archive: &Archive, study: &str, uid: &str) -> Result<Stored, String> {
    let all = archive.series(study).map_err(|e| e.to_string())?;
    let row = all.into_iter().find(|s| s.series_instance_uid == uid);
    Ok(Stored {
        archive: archive.clone(),
        row: row.ok_or_else(|| format!("series {uid} is no longer there"))?,
    })
}

/// Outline one series and keep the outlines.
fn work(st: Arc<Server>, user: User, p: String, study: String, series: String, fast: bool) -> Work {
    Box::new(move |pr: &Progress| {
        pr.set_message("Reading the scan");
        let archive = st.archive().map_err(|e| e.message)?;
        let on = find(&archive, &study, &series)?;
        let scan = on.read()?;
        let bytes = st.outliner().outline(&scan, &on, fast, pr)?;
        if pr.cancelled() {
            return Err(CANCELLED.into());
        }
        pr.set_message("Storing the outlines");
        // They may have lost the right to while it ran.
        let (_, access, _) = wait(st.visible(&user, &p)).map_err(|e| e.message)?;
        access.check(Action::Organise)?;
        let made = structures(&bytes, &scan)?;
        let before = kept(archive.as_ref(), &study)?;
        let new = store_one(&st, archive.as_ref(), &p, &user.login, Some(&study), &bytes)
            .map_err(|_| "the outlines could not be stored in the archive")?;
        for (on, sop) in before {
            if on == series && sop != new.sop_instance_uid {
                archive.delete_instance(&sop).map_err(|e| e.to_string())?;
            }
        }
        let n = made["structures"].as_array().map_or(0, Vec::len);
        Ok(json!({
            "study": study,
            "series": series,
            "structures": n,
            "model": made["model"],
            "checked": false,
            "outlines": new.sop_instance_uid,
        }))
    })
}

/// Which series to outline, and how.
#[derive(Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
#[schema(as = OutlineAsk)]
pub(crate) struct Ask {
    /// Study Instance UID. Without it, every study of the project.
    study: Option<String>,
    /// Series Instance UID, with its study. Without it, every CT series that
    /// has at least 10 slices and no outlines from here yet.
    series: Option<String>,
    /// The coarse network (voxels of 3 mm instead of 1.5 mm): much faster,
    /// and small structures come out rough.
    #[serde(default)]
    fast: bool,
}

/// The jobs started.
#[derive(serde::Serialize, utoipa::ToSchema)]
pub(crate) struct Started {
    pub jobs: Vec<JobStatus>,
    /// CT series left alone: outlined already or with too few slices, or
    /// without outlines that can be measured.
    pub left_out: usize,
}

pub(crate) fn allowed(st: &Server, c: &Caller) -> ApiResult<()> {
    let limits = &st.config().limits;
    if (limits.analysis_admins_only || limits.detection.is_some()) && !c.user.admin {
        return Err(ApiError::forbidden(
            "Working on scans is not open to everyone on this server",
        ));
    }
    Ok(())
}

/// The jobs of a kind that run now or wait.
pub(crate) async fn under_way(st: &Server, kind: &str) -> Vec<Arc<Job>> {
    let all = st.jobs.run(|jobs| jobs.list()).await;
    all.into_iter()
        .filter(|j| j.spec.kind == kind && !j.is_finished())
        .collect()
}

pub(crate) fn series_of(j: &Job) -> Option<&str> {
    j.spec.task.as_ref()?["series"].as_str()
}

#[utoipa::path(
    post,
    path = "/api/v1/projects/{p}/anatomy",
    tag = "dicom",
    summary = "Outline organs, bones, muscles and vessels on CT series of the project's archive",
    description = "One background job for each series. A model draws the outlines and nobody has checked them. They are kept in the scan's study as a DICOM Segmentation and replace earlier ones from here. The first run downloads the network from its authors.",
    params(("p" = String, Path, description = "Project id")),
    request_body = Ask,
    responses((status = 200, body = Started), (status = 400, description = "The series can't be outlined, and why", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody), (status = 409, description = "It is being outlined already", body = ErrorBody))
)]
pub(crate) async fn start(
    State(st): St,
    c: Caller,
    UrlPath(p): UrlPath<String>,
    Json(ask): Json<Ask>,
) -> ApiResult<Json<Started>> {
    allowed(&st, &c)?;
    let (_, access, _) = st.visible(&c.user, &p).await?;
    access
        .check(Action::Organise)
        .map_err(ApiError::forbidden)?;
    let studies = match &ask.study {
        Some(s) => {
            held(&st, &c, &p, s).await?;
            vec![s.clone()]
        }
        None if ask.series.is_some() => {
            return Err(ApiError::bad("say which study the series is in"));
        }
        None => st.db.dicom_studies(&p).await?,
    };
    let busy = under_way(&st, KIND).await;
    let is_busy = |uid: &str| busy.iter().any(|j| series_of(j) == Some(uid));
    if ask.series.as_deref().is_some_and(is_busy) {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "This series is being outlined already",
        ));
    }
    let archive = st.archive()?;
    let named = ask.series.clone();
    let (chosen, mut left_out) = blocking_api(move || match named {
        Some(uid) => {
            let on = find(&archive, &studies[0], &uid).map_err(ApiError::not_found)?;
            let fits = on
                .read()
                .and_then(|s| patina_anatomy::scan::Layout::of(&s).map(|_| ()));
            fits.map_err(|e| ApiError::bad(format!("This series can't be outlined: {e}")))?;
            Ok((vec![on.row], 0))
        }
        None => {
            let (mut out, mut left) = (Vec::new(), 0);
            for study in studies {
                let all = archive
                    .series(&study)
                    .map_err(crate::dicomweb::archive_error)?;
                let ct = all.into_iter().filter(|s| s.modality == "CT");
                let (ct, few): (Vec<_>, Vec<_>) = ct.partition(|s| s.instances >= FEWEST);
                let have = kept(archive.as_ref(), &study).map_err(ApiError::internal)?;
                let outlined = |s: &SeriesRow| have.iter().any(|h| h.0 == s.series_instance_uid);
                let (had, new): (Vec<_>, Vec<_>) = ct.into_iter().partition(outlined);
                left += few.len() + had.len();
                out.extend(new);
            }
            Ok((out, left))
        }
    })
    .await?;
    let mut jobs = Vec::new();
    for s in chosen {
        if is_busy(&s.series_instance_uid) {
            left_out += 1;
            continue;
        }
        let on = (&*s.study_instance_uid, &*s.series_instance_uid);
        let job = submit(&st, &c.user, &p, on, &s.series_description, ask.fast).await;
        jobs.push(job.status());
    }
    Ok(Json(Started { jobs, left_out }))
}

/// Start the job that outlines one series (`on`: its study and its own UID).
pub(crate) async fn submit(
    st: &Arc<Server>,
    user: &User,
    p: &str,
    on: (&str, &str),
    name: &str,
    fast: bool,
) -> Arc<Job> {
    let (study, series) = (on.0.to_owned(), on.1.to_owned());
    let label = match name {
        "" => "Outline anatomy".to_owned(),
        d => format!("Outline anatomy: {d}"),
    };
    let spec = JobSpec {
        kind: KIND.into(),
        user: user.login.clone(),
        project: Some(p.to_owned()),
        label,
        task: Some(json!({ "study": study, "series": series, "fast": fast })),
        ..JobSpec::default()
    };
    let work = work(st.clone(), user.clone(), p.to_owned(), study, series, fast);
    let job = st.jobs.submit(spec, work);
    let detail = json!({ "kind": KIND, "series": on.1, "fast": fast, "job": job.id });
    st.audit(user, "analysis_start", Some(p), Some(on.0), detail)
        .await;
    job
}

#[derive(Deserialize)]
pub(crate) struct Which {
    study: Option<String>,
}

#[utoipa::path(
    get,
    path = "/api/v1/projects/{p}/anatomy",
    tag = "dicom",
    summary = "The CT series of the project's archive: which have anatomy outlined, and the jobs under way",
    params(("p" = String, Path, description = "Project id"), ("study" = Option<String>, Query, description = "Only this study")),
    responses((status = 200, description = "`allowed`: whether you may start it; `series`: one entry each", body = serde_json::Value), (status = 401, description = "Not signed in", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn list(
    State(st): St,
    c: Caller,
    UrlPath(p): UrlPath<String>,
    Query(q): Query<Which>,
) -> ApiResult<Json<Value>> {
    let (_, access, _) = st.visible(&c.user, &p).await?;
    let studies = match q.study {
        Some(s) => {
            held(&st, &c, &p, &s).await?;
            vec![s]
        }
        None => st.db.dicom_studies(&p).await?,
    };
    let mut series = Vec::new();
    if !studies.is_empty() {
        let busy = under_way(&st, KIND).await;
        let archive = st.archive()?;
        series = blocking_api(move || {
            let mut out = Vec::new();
            for study in studies {
                let all = archive
                    .series(&study)
                    .map_err(crate::dicomweb::archive_error)?;
                let have = kept(archive.as_ref(), &study).map_err(ApiError::internal)?;
                for s in all.into_iter().filter(|s| s.modality == "CT") {
                    let uid = &s.series_instance_uid;
                    let job = busy.iter().find(|j| series_of(j) == Some(uid));
                    out.push(json!({
                        "study": study,
                        "series": uid,
                        "description": s.series_description,
                        "slices": s.instances,
                        "outlined": have.iter().any(|h| h.0 == *uid),
                        "job": job.map(|j| j.status()),
                    }));
                }
            }
            Ok(out)
        })
        .await?;
    }
    let may = allowed(&st, &c).is_ok() && access.allows(Action::Organise);
    Ok(Json(json!({ "allowed": may, "series": series })))
}

/// The file of the outlines from here on a series.
async fn file_of(st: &Server, study: &str, series: &str) -> ApiResult<(Archive, String)> {
    let archive = st.archive()?;
    let (a, study, series) = (archive.clone(), study.to_owned(), series.to_owned());
    let sop = blocking_api(move || {
        let have = kept(a.as_ref(), &study).map_err(ApiError::internal)?;
        let one = have.into_iter().find(|h| h.0 == series);
        one.map(|h| h.1)
            .ok_or_else(|| ApiError::not_found("anatomy outlined on this series"))
    })
    .await?;
    Ok((archive, sop))
}

#[utoipa::path(
    get,
    path = "/api/v1/projects/{p}/anatomy/{study}/{series}",
    tag = "dicom",
    summary = "The structures outlined on a CT series, with their volumes",
    description = "`volume_ml` is a minimum where `reaches_end_of_scan` is true. A model drew the outlines and nobody has checked them.",
    params(("p" = String, Path, description = "Project id"), ("study" = String, Path, description = "Study Instance UID"), ("series" = String, Path, description = "Series Instance UID of the CT")),
    responses((status = 200, body = serde_json::Value), (status = 401, description = "Not signed in", body = ErrorBody), (status = 404, description = "Not found, or nothing is outlined", body = ErrorBody))
)]
pub(crate) async fn volumes(
    State(st): St,
    c: Caller,
    UrlPath((p, study, series)): UrlPath<(String, String, String)>,
) -> ApiResult<Json<Value>> {
    held(&st, &c, &p, &study).await?;
    let (archive, sop) = file_of(&st, &study, &series).await?;
    let v = blocking_api(move || {
        let bytes = archive
            .retrieve(&sop)
            .map_err(crate::dicomweb::archive_error)?;
        let read = find(&archive, &study, &series).and_then(|on| on.read());
        let mut v = read
            .and_then(|s| structures(&bytes, &s))
            .map_err(ApiError::internal)?;
        v["study"] = study.into();
        v["series"] = series.into();
        v["outlines"] = sop.into();
        v["checked"] = false.into();
        Ok(v)
    });
    Ok(Json(v.await?))
}

#[utoipa::path(
    delete,
    path = "/api/v1/projects/{p}/anatomy/{study}/{series}",
    tag = "dicom",
    summary = "Remove the anatomy outlined on a CT series",
    description = "Only outlines made here: those that came with the study stay.",
    params(("p" = String, Path, description = "Project id"), ("study" = String, Path, description = "Study Instance UID"), ("series" = String, Path, description = "Series Instance UID of the CT")),
    responses((status = 204, description = "Removed"), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found, or nothing is outlined", body = ErrorBody))
)]
pub(crate) async fn remove(
    State(st): St,
    c: Caller,
    UrlPath((p, study, series)): UrlPath<(String, String, String)>,
) -> ApiResult<StatusCode> {
    held(&st, &c, &p, &study).await?;
    let (_, access, _) = st.visible(&c.user, &p).await?;
    access
        .check(Action::Organise)
        .map_err(ApiError::forbidden)?;
    let (archive, sop) = file_of(&st, &study, &series).await?;
    let gone = sop.clone();
    crate::dicomweb::blocking(move || archive.delete_instance(&gone)).await?;
    let detail = json!({ "series": series, "outlines": sop });
    st.audit(&c.user, "anatomy_remove", Some(&p), Some(&study), detail)
        .await;
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) fn routes() -> Router<Arc<Server>> {
    Router::new()
        .route("/api/v1/projects/{p}/anatomy", post(start).get(list))
        .route(
            "/api/v1/projects/{p}/anatomy/{study}/{series}",
            get(volumes).delete(remove),
        )
}
