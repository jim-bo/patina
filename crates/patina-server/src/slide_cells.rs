//! Counting the cells of a project's slides into its patient data, as a job:
//! a slide can have millions, and they are read one slide after another. The
//! same counting as on the desktop ([`patina_core::slide_cells`]).

use std::collections::BTreeSet;
use std::sync::Arc;

use axum::Json;
use axum::extract::{Path as UrlPath, State};
use axum::http::StatusCode;
use patina_core::analysis::{CANCELLED, JobStatus};
use patina_core::slide_cells::{self, OnSlide, What};
use patina_core::spatial::{Settings, groups};
use patina_core::{Action, Progress, Slide, SlideQuery};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::anatomy::under_way;
use crate::db::User;
use crate::error::{ApiError, ApiResult, ErrorBody};
use crate::jobs::{Job, JobSpec, Work};
use crate::server::{Caller, Server, St, p_id};
use crate::sync::wait;

pub(crate) const KIND: &str = "count_cells";

/// Which slides, and where on them.
#[derive(Clone, Default, PartialEq, Deserialize, Serialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields, default)]
#[schema(as = CellsAsk)]
pub(crate) struct Ask {
    /// Count only inside the outlines of this annotation class, such as
    /// `Tumor`. Without it, all the cells of a slide.
    within: String,
    /// In place of counting: measure how near the cells lie to each other or
    /// to a border. `from` and `to` name two classes of cells, `radius_um` how
    /// near neighbours are, `border` an annotation class and `band_um` how
    /// wide the bands along it are. `within` goes in here then.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<Object>)]
    distances: Option<Settings>,
    /// In place of counting: put the cells in groups by the classes of the
    /// cells nearest to them, and give the share of each group. The groups are
    /// learned on all the slides together, or are those of `like`, the `model`
    /// of an earlier result.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<Object>)]
    groups: Option<groups::Settings>,
    /// Slide ids (default: every slide of the project).
    slides: Vec<String>,
}

impl Ask {
    fn what(&self) -> Result<What, String> {
        What::of(&self.within, self.distances.clone(), self.groups.clone())
    }
}

impl Server {
    pub(crate) fn cells_again(self: &Arc<Self>, job: &Job) -> Option<Work> {
        let spec = &job.spec;
        let task = spec.task.as_ref().filter(|_| spec.kind == KIND)?;
        let user = wait(self.db.user_by_login(&spec.user)).ok()?;
        let ask = serde_json::from_value(task.clone()).ok()?;
        Some(work(self.clone(), user, spec.project.clone()?, ask))
    }

    /// The slides asked for, without what this person may not see of others'
    /// work.
    async fn to_count(&self, user: &User, p: &str, ask: &Ask) -> ApiResult<Vec<Slide>> {
        let (_, access, h) = self.visible(user, p).await?;
        access
            .check(Action::Organise)
            .map_err(ApiError::forbidden)?;
        let mut all = h
            .store
            .query_slides(&p_id(&h), &SlideQuery::default())
            .await?;
        if !ask.slides.is_empty() {
            let asked: BTreeSet<&str> = ask.slides.iter().map(String::as_str).collect();
            all.retain(|s| asked.contains(s.id.as_str()));
            if all.len() < asked.len() {
                return Err(ApiError::bad("some of these slides are not in the project"));
            }
        }
        Ok(all)
    }

    /// The outlines `user` may see on a slide.
    async fn drawn(
        &self,
        user: &User,
        p: &str,
        s: &str,
    ) -> ApiResult<Vec<patina_core::Annotation>> {
        let (_, access, h) = self.visible(user, p).await?;
        let saved = h.store.load_annotations(&p_id(&h), &s.to_owned()).await?;
        let sight = self.sight(user, &access, p, s).await?;
        let seen = sight.split(saved.features).0;
        Ok(patina_core::geojson::parse(&seen).map_err(ApiError::bad)?.0)
    }

    async fn keep_counts(
        &self,
        user: &User,
        p: &str,
        done: slide_cells::Work,
    ) -> ApiResult<slide_cells::Report> {
        let (h, _g, _) = self.writable(user, p, Action::Organise).await?;
        let had = h.store.list_clinical(&p_id(&h)).await?;
        let (t, report) = done.table(&had).map_err(ApiError::bad)?;
        let stored = h.store.save_clinical(&p_id(&h), &t).await?;
        let detail = json!({ "rows": stored.rows.len(), "slides": report.slides });
        self.audit(user, "clinical_save", Some(p), Some(&stored.id), detail)
            .await;
        Ok(report)
    }
}

fn work(st: Arc<Server>, user: User, p: String, ask: Ask) -> Work {
    Box::new(move |pr: &Progress| {
        let _runtime = crate::sync::runtime().enter();
        let said = |e: ApiError| e.message;
        let slides = wait(st.to_count(&user, &p, &ask)).map_err(said)?;
        let what = ask.what()?;
        pr.set_total(slides.len());
        pr.set_message("Counting cells");
        let read = |s: &Slide| {
            let mut on = OnSlide {
                cells: st.read_detections(&user, &p, &s.id)?,
                drawn: Vec::new(),
                microns_per_pixel: slide_cells::pixel_size(s),
                size: None,
            };
            // Without cells nothing else is needed.
            if !on.cells.is_empty() {
                on.drawn = wait(st.drawn(&user, &p, &s.id)).map_err(said)?;
                // Its size says how much of an outline is on it.
                if on.microns_per_pixel.is_none() || !on.drawn.is_empty() {
                    let file = st.open_source(&s.uri).ok();
                    let info = file.as_ref().map(|f| f.info());
                    let known = on.microns_per_pixel;
                    on.microns_per_pixel = known.or(info.and_then(|i| i.microns_per_pixel));
                    on.size = info.and_then(slide_cells::size_of);
                }
            }
            Ok(on)
        };
        let done = slide_cells::run(&slides, &what, read, |_| {
            pr.step();
            match pr.cancelled() {
                true => Err(CANCELLED.into()),
                false => Ok(()),
            }
        })?;
        // Checks the right to again: they may have lost it while it ran.
        let report = wait(st.keep_counts(&user, &p, done)).map_err(said)?;
        serde_json::to_value(report).map_err(|e| e.to_string())
    })
}

#[utoipa::path(
    post,
    path = "/api/v1/projects/{p}/patient-data/cells",
    tag = "clinical",
    summary = "Count the cells of slides into the patient data",
    description = "A background job. Counts the cells that were detected on each slide: how many there are, the share of each class and of each positive marker, and how many there are per mm² where the area they were searched for in is known. With `distances`, measures instead how near the cells of one class lie to those of another, how often they are neighbours against chance, and densities in bands along a border. With `groups`, puts the cells of all the slides in groups by the classes of the cells nearest to them, and gives the share of each group on each slide; the job's `result` then has the groups too. The numbers go into the project's patient data, one table for each `within` or set of `distances` or `groups` with a row for each slide, in place of earlier rows of the same slides. The job's `result` names the table, the slides left out and those without a density, and says why.",
    params(("p" = String, Path, description = "Project id")),
    request_body = Ask,
    responses((status = 200, body = JobStatus), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody), (status = 409, description = "They are being counted already", body = ErrorBody))
)]
pub(crate) async fn start(
    State(st): St,
    c: Caller,
    UrlPath(p): UrlPath<String>,
    Json(mut ask): Json<Ask>,
) -> ApiResult<Json<JobStatus>> {
    ask.within = ask.within.trim().to_owned();
    let what = ask.what().map_err(ApiError::bad)?;
    st.to_count(&c.user, &p, &ask).await?;
    let busy = under_way(&st, KIND).await;
    let same = |j: &Arc<Job>| {
        let of = j.spec.task.as_ref();
        let of = of.and_then(|t| serde_json::from_value::<Ask>(t.clone()).ok());
        j.spec.project.as_ref() == Some(&p) && of.is_some_and(|o| o.what().as_ref() == Ok(&what))
    };
    if busy.iter().any(same) {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "These cells are being counted already",
        ));
    }
    let mut detail = serde_json::to_value(&ask).unwrap_or_default();
    let spec = JobSpec {
        kind: KIND.into(),
        user: c.user.login.clone(),
        project: Some(p.clone()),
        label: what.table_name().1,
        task: Some(detail.clone()),
        ..JobSpec::default()
    };
    let job = st
        .jobs
        .submit(spec, work(st.clone(), c.user.clone(), p.clone(), ask));
    detail["kind"] = KIND.into();
    detail["job"] = job.id.clone().into();
    st.audit(&c.user, "analysis_start", Some(&p), None, detail)
        .await;
    Ok(Json(job.status()))
}
