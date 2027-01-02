//! Looking for a finding on another CT of the same patient: a job that lays
//! the two scans on each other (`patina_anatomy::follow`) and marks the place
//! on the other one.
//!
//! What it adds is a circle to look in, not an outline: it is a little wider
//! than the outline it comes from, has no size, and says that nobody has
//! checked it until a person does. A lesion may have grown, shrunk or gone,
//! and an outline of its old size would read as "unchanged".

use std::sync::Arc;

use axum::extract::{Path as UrlPath, State};
use axum::http::StatusCode;
use axum::routing::post;
use axum::{Json, Router};
use patina_anatomy::follow::{self, Small, lay};
use patina_anatomy::scan::Layout;
use patina_core::analysis::CANCELLED;
use patina_core::{Action, JobStatus, Progress};
use patina_dicom_store::{DicomStore, SeriesRow, StudyRow};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::anatomy::{Archive, FEWEST, Stored, allowed, find, under_way};
use crate::db::User;
use crate::dicomweb::{archive_error, blocking_api, held};
use crate::error::{ApiError, ApiResult, ErrorBody};
use crate::findings::{Body, Carried, Mark, check_owner, may_change, row_of};
use crate::jobs::{Job, JobSpec, Work};
use crate::server::{Caller, Server, St};
use crate::sync::wait;

pub(crate) const KIND: &str = "carry";

/// How much wider than the outline the circle is, in mm: on the scans it was
/// tried on, half of the lesions were within 6 mm of its middle.
const WIDER: f64 = 10.0;
/// Series of a study tried one after another, the likeliest first.
const TRIES: usize = 3;
/// Corners of the circle.
const CORNERS: u32 = 48;

/// Where to look for a finding.
#[derive(Debug, Default, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
#[schema(as = CarryAsk)]
pub(crate) struct Ask {
    /// Which of the finding's marks to start from, counted from 0. Without
    /// it, its last outline on a CT of the project's archive.
    mark: Option<usize>,
    /// Study Instance UID of the CT to look on. Without it, the patient's
    /// next CT by study date.
    study: Option<String>,
    /// Series Instance UID, with its study. Without it, the series most like
    /// the one that is outlined.
    series: Option<String>,
}

/// What the job has to do, kept with it.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Task {
    finding: String,
    /// The outline it starts from, as it was.
    mark: Mark,
    study: String,
    series: Option<String>,
}

/// The study a mark on a scan of the archive is in.
fn study_of(m: &Mark) -> Option<&str> {
    match m {
        Mark::Scan { scan, .. } => scan.strip_prefix("study:"),
        Mark::Slide { .. } => None,
    }
}

/// An outline a person drew around something, which a place can start from.
fn is_outline(m: &Mark) -> bool {
    matches!(
        m,
        Mark::Scan {
            slide: None,
            carried: None,
            ..
        }
    ) && study_of(m).is_some()
}

/// A place a program proposed that nobody has looked at.
fn unchecked(m: &Mark) -> bool {
    matches!(m, Mark::Scan { carried: Some(c), .. } if !c.checked)
}

/// Whether `m` keeps the finding from being looked for on `study`.
fn marked_on(m: &Mark, study: &str) -> bool {
    study_of(m) == Some(study) && !unchecked(m)
}

fn when(s: &StudyRow) -> (&str, &str) {
    (&s.study_date, &s.study_time)
}

/// The patient's first CT after `study`, by date.
fn next_ct(
    archive: &dyn DicomStore,
    studies: Vec<String>,
    study: &str,
) -> Result<Option<String>, String> {
    let of = |uid: &str| archive.study(uid).map_err(|e| e.to_string());
    let now = of(study)?;
    if now.patient_id.trim().is_empty() || now.study_date.is_empty() {
        return Ok(None);
    }
    let mut later = Vec::new();
    for uid in studies.iter().filter(|u| *u != study) {
        let s = of(uid)?;
        let ct = s.modalities.iter().any(|m| m == "CT");
        if ct && s.patient_id == now.patient_id && when(&s) > when(&now) {
            later.push(s);
        }
    }
    let first = later.into_iter().min_by(|a, b| when(a).cmp(&when(b)));
    Ok(first.map(|s| s.study_instance_uid))
}

/// The CT series of `study` to try, the one most like `like` first.
fn series_to_try(
    archive: &Archive,
    study: &str,
    named: Option<&str>,
    like: &SeriesRow,
) -> Result<Vec<SeriesRow>, String> {
    let all = archive.series(study).map_err(|e| e.to_string())?;
    if let Some(uid) = named {
        let one = all.into_iter().find(|s| s.series_instance_uid == uid);
        let one = one.ok_or_else(|| format!("series {uid} is not in that study"))?;
        return Ok(vec![one]);
    }
    let fits = |s: &SeriesRow| s.modality == "CT" && s.instances >= FEWEST;
    let mut all: Vec<SeriesRow> = all.into_iter().filter(fits).collect();
    if all.is_empty() {
        return Err(format!(
            "that study has no CT series of {FEWEST} slices or more"
        ));
    }
    let said = |s: &SeriesRow| s.series_description.trim().to_lowercase();
    all.sort_by_key(|s| {
        let slices = (s.instances - like.instances).abs();
        (said(s) != said(like), slices, s.series_number)
    });
    all.truncate(TRIES);
    Ok(all)
}

/// A scan made small, and how it lies.
fn small(
    on: &Stored,
    what: &str,
    pr: &Progress,
) -> Result<(patina_radiology::Series, Layout, Small), String> {
    let scan = on.read()?;
    if scan.modality != "CT" {
        return Err(format!(
            "this is tested on CT only, and the {what} is a {} series",
            scan.modality
        ));
    }
    let layout = Layout::of(&scan).map_err(|e| format!("the {what} can't be used: {e}"))?;
    let slices = scan.slices.len();
    let volume = layout.read(&scan, on, &|n| {
        pr.set_message(format!("Reading the {what}: {n} of {slices} slices"));
    })?;
    let small = Small::of(&volume);
    Ok((scan, layout, small))
}

/// A circle of `radius` mm about a place on a slice of `size` rows and
/// columns whose pixels are `mm` high and wide.
fn circle([row, col]: [f64; 2], radius: f64, mm: [f64; 2], size: [f64; 2]) -> Vec<[f64; 2]> {
    let round = |v: f64| (v * 100.0).round() / 100.0;
    (0..CORNERS)
        .map(|i| {
            let t = f64::from(i) / f64::from(CORNERS) * std::f64::consts::TAU;
            let x = (col + radius / mm[1] * t.cos()).clamp(0.0, size[1]);
            let y = (row + radius / mm[0] * t.sin()).clamp(0.0, size[0]);
            [round(x), round(y)]
        })
        .collect()
}

/// The finding's place on the study asked for.
fn look(archive: &Archive, task: &Task, pr: &Progress) -> Result<Mark, String> {
    let Mark::Scan {
        series,
        instance,
        points,
        ..
    } = &task.mark
    else {
        return Err("only an outline on a CT can be looked for on another".into());
    };
    let on = find(archive, study_of(&task.mark).unwrap_or_default(), series)?;
    let (scan, layout, from) = small(&on, "scan it is outlined on", pr)?;
    let slice = scan.slices.iter();
    let slice = slice
        .enumerate()
        .find(|(_, s)| s.sop_instance_uid == *instance)
        .ok_or("the slice it is outlined on is no longer there")?
        .0;
    let mm: Vec<[f64; 3]> = points
        .iter()
        .map(|[x, y]| layout.place(slice, *y, *x))
        .collect();
    // The middle of what the points span, whichever way they are spread.
    let middle: [f64; 3] = std::array::from_fn(|k| {
        let (lo, hi) = mm.iter().fold((f64::MAX, f64::MIN), |(lo, hi), p| {
            (lo.min(p[k]), hi.max(p[k]))
        });
        f64::midpoint(lo, hi)
    });
    let away = |p: &[f64; 3]| {
        (0..3)
            .map(|k| (p[k] - middle[k]).powi(2))
            .sum::<f64>()
            .sqrt()
    };
    let radius = mm.iter().map(away).fold(0.0, f64::max);

    let named = task.series.as_deref();
    let mut why = Vec::new();
    for row in series_to_try(archive, &task.study, named, on.row())? {
        if pr.cancelled() {
            return Err(CANCELLED.into());
        }
        let onto = find(archive, &task.study, &row.series_instance_uid)?;
        let found = small(&onto, "other scan", pr).and_then(|(scan, layout, onto)| {
            pr.set_message("Laying the scans on each other");
            let place = lay(&from, &onto)?.find(middle, radius)?;
            let on = layout.on_slice(place.at);
            let (k, y, x) = on.ok_or("the other scan doesn't reach that part of the body")?;
            let mm = scan
                .pixel_spacing
                .ok_or("the other scan has no pixel size")?;
            let size = [f64::from(scan.rows), f64::from(scan.cols)];
            Ok(Mark::Scan {
                scan: format!("study:{}", task.study),
                series: scan.series_instance_uid.clone(),
                instance: scan.slices[k].sop_instance_uid.clone(),
                slice: k as u32,
                closed: true,
                points: circle([y, x], radius + WIDER, mm, size),
                spacing: None,
                slide: None,
                carried: Some(Carried {
                    from: series.clone(),
                    sure: place.alike >= follow::SURE,
                    checked: false,
                }),
            })
        });
        match found {
            Ok(m) => return Ok(m),
            Err(e) if why.contains(&e) => {}
            Err(e) => why.push(e),
        }
    }
    Err(why.join("; "))
}

/// Put the place on the finding, if it is still as it was.
async fn keep(st: &Server, user: &User, p: &str, task: &Task, mark: &Mark) -> ApiResult<usize> {
    for _ in 0..5 {
        // They may have lost the right to while it ran.
        let (_, access, _) = st.visible(user, p).await?;
        let row = row_of(st, p, &task.finding).await?;
        access
            .check(Action::Annotate)
            .map_err(ApiError::forbidden)?;
        check_owner(&access, &row)?;
        let old: Body = serde_json::from_str(&row.body).map_err(ApiError::internal)?;
        if !old.marks.contains(&task.mark) {
            return Err(ApiError::bad(
                "the outline it started from was changed or taken off meanwhile",
            ));
        }
        if old.marks.iter().any(|m| marked_on(m, &task.study)) {
            return Err(ApiError::bad("it was marked on that scan meanwhile"));
        }
        let mut new = old.clone();
        new.marks.retain(|m| study_of(m) != Some(&*task.study));
        new.marks.push(mark.clone());
        let at = new.marks.len() - 1;
        let new = new.checked().map_err(ApiError::bad)?;
        let text = serde_json::to_string(&new).map_err(ApiError::internal)?;
        if st
            .db
            .update_finding(&task.finding, row.revision, &text)
            .await?
        {
            let detail = json!({ "from": old, "to": new, "by": "program" });
            st.audit(user, "finding_change", Some(p), Some(&task.finding), detail)
                .await;
            return Ok(at);
        }
    }
    Err(ApiError::bad("the finding kept changing; try again"))
}

fn work(st: Arc<Server>, user: User, p: String, task: Task) -> Work {
    Box::new(move |pr: &Progress| {
        pr.set_message("Reading the scans");
        let archive = st.archive().map_err(|e| e.message)?;
        let mark = look(&archive, &task, pr)?;
        if pr.cancelled() {
            return Err(CANCELLED.into());
        }
        let at = wait(keep(&st, &user, &p, &task, &mark)).map_err(|e| e.message)?;
        let mut out = json!({ "finding": task.finding, "mark": at, "checked": false });
        if let Mark::Scan {
            series,
            slice,
            carried: Some(c),
            ..
        } = &mark
        {
            out["study"] = json!(task.study);
            out["series"] = json!(series);
            out["slice"] = json!(slice);
            out["sure"] = json!(c.sure);
        }
        Ok(out)
    })
}

impl Server {
    pub(crate) fn carry_again(self: &Arc<Self>, job: &Job) -> Option<Work> {
        let spec = &job.spec;
        let task = spec.task.clone().filter(|_| spec.kind == KIND)?;
        let user = wait(self.db.user_by_login(&spec.user)).ok()?;
        let task = serde_json::from_value(task).ok()?;
        Some(work(self.clone(), user, spec.project.clone()?, task))
    }
}

#[utoipa::path(
    post,
    path = "/api/v1/projects/{p}/findings/{f}/carry",
    tag = "findings",
    summary = "Look for a finding outlined on a CT on another CT of the same patient",
    description = "A background job lays the two scans on each other and adds a mark with `carried` to the finding: a circle to look in on the other scan. It is not an outline and has no size, and nobody has checked it. The job fails with the reason where the scans can't be laid on each other or the other one doesn't reach that part of the body. An earlier place on that study that nobody confirmed is replaced.",
    params(("p" = String, Path, description = "Project id"), ("f" = String, Path, description = "Finding id")),
    request_body = Ask,
    responses((status = 200, body = JobStatus), (status = 400, description = "It can't be looked for, and why", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody), (status = 409, description = "It is marked on that scan, or being looked for", body = ErrorBody))
)]
pub(crate) async fn start(
    State(st): St,
    c: Caller,
    UrlPath((p, f)): UrlPath<(String, String)>,
    Json(ask): Json<Ask>,
) -> ApiResult<Json<JobStatus>> {
    allowed(&st, &c)?;
    let (_, access, _) = st.visible(&c.user, &p).await?;
    access
        .check(Action::Annotate)
        .map_err(ApiError::forbidden)?;
    let row = row_of(&st, &p, &f).await?;
    if !may_change(&access, &row.owner) {
        check_owner(&access, &row)?;
    }
    let body: Body = serde_json::from_str(&row.body).map_err(ApiError::internal)?;
    let mark = match ask.mark {
        Some(i) => body.marks.get(i).filter(|m| is_outline(m)),
        None => body.marks.iter().rev().find(|m| is_outline(m)),
    };
    let mark = mark.cloned().ok_or_else(|| {
        ApiError::bad("This needs an outline that a person drew on a CT of this project's archive")
    })?;
    let from = study_of(&mark).unwrap_or_default().to_owned();
    held(&st, &c, &p, &from).await?;
    let study = match ask.study {
        Some(s) => {
            held(&st, &c, &p, &s).await?;
            s
        }
        None if ask.series.is_some() => {
            return Err(ApiError::bad("say which study the series is in"));
        }
        None => {
            let archive = st.archive()?;
            let (all, from) = (st.db.dicom_studies(&p).await?, from.clone());
            let next = blocking_api(move || {
                next_ct(archive.as_ref(), all, &from).map_err(ApiError::internal)
            });
            next.await?.ok_or_else(|| {
                ApiError::bad("This project has no later CT of this patient that it can tell by date. Say which study to look on")
            })?
        }
    };
    if study == from {
        return Err(ApiError::bad("That is the study it is outlined on"));
    }
    let archive = st.archive()?;
    let both = (from.clone(), study.clone());
    let same = blocking_api(move || {
        let of = |uid: &str| archive.study(uid).map_err(archive_error);
        let (a, b) = (of(&both.0)?.patient_id, of(&both.1)?.patient_id);
        Ok(a.trim().is_empty() || b.trim().is_empty() || a.trim() == b.trim())
    });
    if !same.await? {
        return Err(ApiError::bad("That study is of another patient"));
    }
    let conflict = |why: &str| Err(ApiError::new(StatusCode::CONFLICT, why));
    if body.marks.iter().any(|m| marked_on(m, &study)) {
        return conflict("This finding is marked on that scan already");
    }
    let busy = under_way(&st, KIND).await;
    let same = |j: &Arc<Job>| {
        let t = j.spec.task.as_ref();
        t.is_some_and(|t| t["finding"] == *f && t["study"] == *study)
    };
    if busy.iter().any(same) {
        return conflict("It is being looked for on that scan already");
    }
    let task = Task {
        finding: f.clone(),
        mark,
        study,
        series: ask.series,
    };
    let detail = json!({ "kind": KIND, "finding": f, "study": task.study });
    let spec = JobSpec {
        kind: KIND.into(),
        user: c.user.login.clone(),
        project: Some(p.clone()),
        label: format!("Find on another CT: {}", body.name),
        task: Some(serde_json::to_value(&task).map_err(ApiError::internal)?),
        ..JobSpec::default()
    };
    let job = st
        .jobs
        .submit(spec, work(st.clone(), c.user.clone(), p.clone(), task));
    st.audit(&c.user, "analysis_start", Some(&p), Some(&from), detail)
        .await;
    Ok(Json(job.status()))
}

pub fn routes() -> Router<Arc<Server>> {
    Router::new().route("/api/v1/projects/{p}/findings/{f}/carry", post(start))
}
