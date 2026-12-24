//! Review workflows on the server: who reviews which case of a project, and
//! each person's My work list ([`patina_core::work`]).
//!
//! - `GET  /api/v1/my-work` the caller's cases in every workflow, open ones
//!   first, with counts;
//! - `GET  /api/v1/projects/{p}/workflows` the project's workflows with
//!   their totals;
//! - `POST .../workflows` create one (name, reviewers, optional cases,
//!   protocol and due date; `distribute: true` hands the cases out);
//! - `GET  .../workflows/{w}` one workflow: every case with its slides'
//!   stages and assignee, and each reviewer's share;
//! - `PATCH .../workflows/{w}` change its name, reviewers, protocol, due
//!   date or cases;
//! - `DELETE .../workflows/{w}` remove it (the slides' answers and
//!   sign-offs stay);
//! - `POST .../workflows/{w}/assign` give cases to a person, or take them
//!   back (`assignee: null`);
//! - `POST .../workflows/{w}/distribute` hand every unassigned case to the
//!   reviewers, evenly by slide count;
//! - `POST .../workflows/{w}/run` run the template's automatic steps on
//!   the slides where they are ready (slide QC, the PHI check), in a
//!   background job;
//! - `POST .../workflows/{w}/answer` a person's answers to a step's sheet
//!   on one slide (MCP `answer_step` for agents, on steps a template opens
//!   to them; sign-offs and reviews are a person's);
//! - `GET  /api/v1/workflow-templates` the templates a run can follow
//!   ([`patina_core::workflow`]), with whether each can run yet;
//! - `GET  /api/v1/workflow-templates/{t}` one template: its steps, its
//!   TOML and what is wrong with it;
//! - `POST /api/v1/workflow-templates/check` check a template's TOML
//!   without saving it.
//!
//! A workflow's detail carries `template` (the template's summary) and
//! `grid`: every case and slide with each step's state.
//!
//! Seeing a workflow needs the right to see the project; setting one up or
//! assigning needs the right to organise it, and an assignee must be able
//! to annotate it (answering the decision sheet is annotating). Agents may
//! do all of this over MCP, and answer the steps a template opens to
//! agents; only a person signs a slide off or reviews.

use crate::error::ErrorBody;
use std::sync::Arc;

use axum::extract::{Path as UrlPath, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use patina_core::Action;
use patina_core::project::{Slide, SlideQuery};
use patina_core::work::{self, Workflow};
use patina_core::workflow::{self as wft, TemplateSummary};
use patina_core::{JobStatus, Progress};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::db::{self, ProjectRow};
use crate::error::{ApiError, ApiResult};
use crate::server::{Caller, Handle, Server, St, p_id};

/// Most cases one `assign` call may change.
pub const ASSIGN_MAX: usize = 1000;

async fn slides(h: &Handle) -> ApiResult<Vec<Slide>> {
    Ok(h.store
        .query_slides(&p_id(h), &SlideQuery::default())
        .await?)
}

async fn project_name(h: &Handle) -> String {
    h.store
        .list_projects()
        .await
        .ok()
        .and_then(|v| v.into_iter().next())
        .map(|p| p.name)
        .unwrap_or_default()
}

/// The workflow, if it belongs to the project.
async fn workflow_of(st: &Server, project: &str, id: &str) -> ApiResult<Workflow> {
    st.db
        .workflow(id)
        .await?
        .filter(|w| w.project == project)
        .ok_or_else(|| ApiError::not_found(format!("workflow {id}")))
}

/// Refuse people who are not users or may not annotate the project.
async fn check_people(st: &Server, row: &ProjectRow, logins: &[String]) -> ApiResult<()> {
    for l in logins {
        let user = st
            .db
            .user_by_login(l)
            .await
            .map_err(|_| ApiError::bad(format!("no user {l} on this server")))?;
        if !st.access(&user, row).await?.allows(Action::Annotate) {
            return Err(ApiError::bad(format!(
                "{l} may not annotate this project, so cannot review it; add them to its group first"
            )));
        }
    }
    Ok(())
}

async fn rows(st: &Server, h: &Handle, w: &Workflow) -> ApiResult<Vec<work::CaseRow>> {
    let a = st.db.assignments(&w.id).await?;
    Ok(work::case_rows(w, &slides(h).await?, &a, None))
}

fn listed(w: &Workflow, rows: &[work::CaseRow]) -> Value {
    let mut v = json!(w);
    v["summary"] = json!(work::summary(rows));
    v
}

async fn detail(st: &Server, h: &Handle, w: &Workflow) -> ApiResult<Value> {
    let a = st.db.assignments(&w.id).await?;
    let all = slides(h).await?;
    let rows = work::case_rows(w, &all, &a, None);
    let mut v = listed(w, &rows);
    v["reviewer_rows"] = json!(work::reviewer_rows(w, &rows));
    v["case_rows"] = json!(rows);
    if let Some(t) = wft::template_of(w) {
        v["template_summary"] = json!(TemplateSummary::of(&t, true));
        v["grid"] = json!(wft::run_grid(&t, w, &all, &a));
    }
    Ok(v)
}

/// The templates a workflow can follow.
#[utoipa::path(
    get,
    path = "/api/v1/workflow-templates",
    tag = "work",
    summary = "Workflow templates",
    responses((status = 200, body = Vec<patina_core::workflow::TemplateSummary>), (status = 401, description = "Not signed in", body = ErrorBody))
)]
pub(crate) async fn list_templates(_c: Caller) -> Json<Vec<TemplateSummary>> {
    Json(templates())
}

pub(crate) fn templates() -> Vec<TemplateSummary> {
    wft::offered()
        .iter()
        .map(|t| TemplateSummary::of(t, true))
        .collect()
}

/// One template: its steps, TOML and problems.
#[utoipa::path(
    get,
    path = "/api/v1/workflow-templates/{t}",
    tag = "work",
    summary = "One workflow template",
    params(("t" = String, Path, description = "Template id, optionally with @version")),
    responses((status = 200, description = "The template", body = Object), (status = 404, description = "No such template", body = ErrorBody))
)]
pub(crate) async fn get_template(
    _c: Caller,
    UrlPath(t): UrlPath<String>,
) -> ApiResult<Json<Value>> {
    Ok(Json(wft::detail(&t).map_err(|e| {
        if e.starts_with("no template") {
            ApiError::not_found(e)
        } else {
            ApiError::bad(e)
        }
    })?))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct CheckTemplate {
    /// The template as TOML.
    toml: String,
}

/// Check a template's TOML without saving it.
#[utoipa::path(
    post,
    path = "/api/v1/workflow-templates/check",
    tag = "work",
    summary = "Check a workflow template",
    request_body = CheckTemplate,
    responses((status = 200, description = "ok, runnable, summary and problems", body = Object))
)]
pub(crate) async fn check_template(_c: Caller, Json(b): Json<CheckTemplate>) -> Json<Value> {
    Json(wft::check_text(&b.toml))
}

/// The caller's My work: every case assigned to them in a project they can
/// still see.
#[utoipa::path(
    get,
    path = "/api/v1/my-work",
    tag = "work",
    summary = "Cases assigned to you in review workflows",
    responses((status = 200, body = patina_core::work::MyWork), (status = 401, description = "Not signed in", body = ErrorBody))
)]
pub(crate) async fn my_work(State(st): St, c: Caller) -> ApiResult<Json<work::MyWork>> {
    Ok(Json(my_work_for(&st, &c.user).await?))
}

/// `user`'s cases across the workflows they are in (`/api/v1/my-work`,
/// and the home page's "Your work").
pub(crate) async fn my_work_for(st: &Server, user: &crate::db::User) -> ApiResult<work::MyWork> {
    let me = &user.login;
    let mut items = Vec::new();
    let mut tasks = Vec::new();
    for w in st.db.workflows_for(me).await? {
        let Ok((_, _, h)) = st.visible(user, &w.project).await else {
            continue;
        };
        let name = project_name(&h).await;
        if w.template == wft::PHI_REVIEW {
            // PHI review cases, by their stages.
            let r = rows(st, &h, &w).await?;
            items.extend(work::my_items(me, &w, &name, r));
        } else if let Some(t) = wft::template_of(&w) {
            // Other runs: their cases by the stages their steps put each
            // slide in, so review mode can work through them too, and
            // each person step waiting on me.
            let a = st.db.assignments(&w.id).await?;
            let all = slides(&h).await?;
            items.extend(work::my_items(
                me,
                &w,
                &name,
                work::case_rows(&w, &all, &a, None),
            ));
            tasks.extend(wft::my_tasks(me, &t, &w, &name, &all, &a));
        }
    }
    let mut out = work::my_work(me, items);
    out.tasks = tasks;
    out.notes = notes_for(st, user).await;
    Ok(out)
}

/// Slides whose agent notes, written for `user`, wait for them: in every
/// project they can see (Phase 15).
async fn notes_for(st: &Server, user: &crate::db::User) -> Vec<work::NotesItem> {
    let mut out = Vec::new();
    let Ok(rows) = st.db.projects().await else {
        return out;
    };
    let q = SlideQuery {
        filter: patina_core::project::SlideFilter {
            notes_to_review: true,
            ..Default::default()
        },
        ..Default::default()
    };
    for row in rows {
        if !st
            .access(user, &row)
            .await
            .is_ok_and(|a| a.allows(Action::View))
        {
            continue;
        }
        let Ok(h) = st.handle(&row, &user.login).await else {
            continue;
        };
        let Ok(slides) = h.store.query_slides(&p_id(&h), &q).await else {
            continue;
        };
        if slides.is_empty() {
            continue;
        }
        let name = project_name(&h).await;
        out.extend(work::notes_items(
            Some(&user.login),
            &row.uuid,
            &name,
            &slides,
        ));
    }
    out
}

#[derive(Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub(crate) struct ListQuery {
    /// Leave out each workflow's `summary`, which takes reading every slide.
    #[serde(default)]
    brief: bool,
}

#[utoipa::path(
    get,
    path = "/api/v1/projects/{p}/workflows",
    tag = "work",
    summary = "A project's review workflows",
    params(("p" = String, Path, description = "Project id"), ListQuery),
    responses((status = 200, body = Vec<serde_json::Value>), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn list(
    State(st): St,
    c: Caller,
    UrlPath(p): UrlPath<String>,
    Query(q): Query<ListQuery>,
) -> ApiResult<Json<Vec<Value>>> {
    let (_, _, h) = st.visible(&c.user, &p).await?;
    let mut out = Vec::new();
    for w in st.db.workflows(&p).await? {
        if q.brief {
            out.push(json!(w));
            continue;
        }
        let r = rows(&st, &h, &w).await?;
        out.push(listed(&w, &r));
    }
    Ok(Json(out))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct NewWorkflow {
    name: String,
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    protocol: String,
    #[serde(default)]
    due: Option<String>,
    #[serde(default)]
    reviewers: Vec<String>,
    #[serde(default)]
    cases: Option<Vec<String>>,
    /// Second checks: 0 off, 1 every slide, n one slide in n.
    #[serde(default)]
    second_check: u32,
    #[serde(default)]
    second_checkers: Vec<String>,
    /// Hand the cases out among the reviewers straight away.
    #[serde(default)]
    distribute: bool,
    /// The template to follow; PHI review when left out.
    #[serde(default)]
    template: Option<String>,
    #[serde(default)]
    template_version: Option<u32>,
    #[serde(default)]
    settings: std::collections::BTreeMap<String, Value>,
}

#[utoipa::path(
    post,
    path = "/api/v1/projects/{p}/workflows",
    tag = "work",
    summary = "Start a review workflow over cases, with reviewers and second checks",
    params(("p" = String, Path, description = "Project id")),
    request_body = NewWorkflow,
    responses((status = 200, body = serde_json::Value), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn create(
    State(st): St,
    c: Caller,
    UrlPath(p): UrlPath<String>,
    Json(b): Json<NewWorkflow>,
) -> ApiResult<Json<Value>> {
    let (row, access, h) = st.visible(&c.user, &p).await?;
    access
        .check(Action::Organise)
        .map_err(ApiError::forbidden)?;
    let mut w = Workflow {
        id: format!(
            "wf-{}",
            &crate::auth::new_token()?.replace(['-', '_'], "x")[..12]
        ),
        project: p.clone(),
        kind: b.kind.unwrap_or_else(|| work::KIND_PHI_REVIEW.to_owned()),
        name: b.name,
        protocol: b.protocol,
        due: b.due.filter(|d| !d.trim().is_empty()),
        reviewers: b.reviewers,
        cases: b.cases,
        second_check: b.second_check,
        second_checkers: b.second_checkers,
        created_by: c.user.login.clone(),
        created_at: db::now(),
        template: b.template.unwrap_or_else(|| wft::PHI_REVIEW.to_owned()),
        template_version: b.template_version.unwrap_or(1),
        settings: b.settings,
    };
    if !wft::offered_id(&w.template, wft::experimental()) {
        return Err(ApiError::bad(format!(
            "template {} is experimental and not offered on this server",
            w.template
        )));
    }
    w.normalise().map_err(ApiError::bad)?;
    check_people(&st, &row, &w.reviewers).await?;
    check_people(&st, &row, &w.second_checkers).await?;
    if b.distribute && w.reviewers.is_empty() {
        return Err(ApiError::bad("distribute needs at least one reviewer"));
    }
    st.db.save_workflow(&w).await?;
    let mut handed = 0;
    if b.distribute {
        handed = hand_out(&st, &h, &w, &c.user.login).await?;
    }
    st.audit(
        &c.user,
        "workflow_create",
        Some(&p),
        Some(&w.id),
        json!({ "name": w.name, "reviewers": w.reviewers, "cases": w.cases, "distributed": handed }),
    ).await;
    Ok(Json(detail(&st, &h, &w).await?))
}

/// Give every unassigned case to a reviewer; returns how many.
async fn hand_out(st: &Server, h: &Handle, w: &Workflow, by: &str) -> ApiResult<usize> {
    let r = rows(st, h, w).await?;
    let plan = work::distribute(&r, &w.reviewers);
    for reviewer in &w.reviewers {
        let cases: Vec<String> = plan
            .iter()
            .filter(|(_, who)| who == reviewer)
            .map(|(c, _)| c.clone())
            .collect();
        if !cases.is_empty() {
            st.db.assign(&w.id, &cases, Some(reviewer), by).await?;
        }
    }
    Ok(plan.len())
}

#[utoipa::path(
    get,
    path = "/api/v1/projects/{p}/workflows/{w}",
    tag = "work",
    summary = "One workflow with its tasks and progress",
    params(("p" = String, Path, description = "Project id"), ("w" = String, Path, description = "Workflow id")),
    responses((status = 200, body = serde_json::Value), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn get_one(
    State(st): St,
    c: Caller,
    UrlPath((p, id)): UrlPath<(String, String)>,
) -> ApiResult<Json<Value>> {
    let (_, _, h) = st.visible(&c.user, &p).await?;
    let w = workflow_of(&st, &p, &id).await?;
    Ok(Json(detail(&st, &h, &w).await?))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct Change {
    name: Option<String>,
    protocol: Option<String>,
    /// A date, or `""` to clear it.
    due: Option<String>,
    reviewers: Option<Vec<String>>,
    second_check: Option<u32>,
    second_checkers: Option<Vec<String>>,
    /// The cases covered; `[]` (or `null` with `all_cases`) covers every case.
    cases: Option<Vec<String>>,
    #[serde(default)]
    all_cases: bool,
}

#[utoipa::path(
    patch,
    path = "/api/v1/projects/{p}/workflows/{w}",
    tag = "work",
    summary = "Change a workflow's name, protocol, due date, reviewers or cases",
    params(("p" = String, Path, description = "Project id"), ("w" = String, Path, description = "Workflow id")),
    request_body = Change,
    responses((status = 200, body = serde_json::Value), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn change(
    State(st): St,
    c: Caller,
    UrlPath((p, id)): UrlPath<(String, String)>,
    Json(b): Json<Change>,
) -> ApiResult<Json<Value>> {
    let (row, access, h) = st.visible(&c.user, &p).await?;
    access
        .check(Action::Organise)
        .map_err(ApiError::forbidden)?;
    let mut w = workflow_of(&st, &p, &id).await?;
    if let Some(n) = b.name {
        w.name = n;
    }
    if let Some(t) = b.protocol {
        w.protocol = t;
    }
    if let Some(d) = b.due {
        w.due = Some(d).filter(|d| !d.trim().is_empty());
    }
    if let Some(r) = b.reviewers {
        w.reviewers = r;
    }
    if let Some(n) = b.second_check {
        w.second_check = n;
    }
    if let Some(r) = b.second_checkers {
        w.second_checkers = r;
    }
    if b.all_cases {
        w.cases = None;
    } else if let Some(cs) = b.cases {
        w.cases = (!cs.is_empty()).then_some(cs);
    }
    w.normalise().map_err(ApiError::bad)?;
    check_people(&st, &row, &w.reviewers).await?;
    check_people(&st, &row, &w.second_checkers).await?;
    st.db.save_workflow(&w).await?;
    st.audit(
        &c.user,
        "workflow_change",
        Some(&p),
        Some(&w.id),
        json!({ "name": w.name, "reviewers": w.reviewers, "cases": w.cases, "due": w.due }),
    )
    .await;
    Ok(Json(detail(&st, &h, &w).await?))
}

#[utoipa::path(
    delete,
    path = "/api/v1/projects/{p}/workflows/{w}",
    tag = "work",
    summary = "Delete a workflow (decisions already made stay)",
    params(("p" = String, Path, description = "Project id"), ("w" = String, Path, description = "Workflow id")),
    responses((status = 204, description = "Done"), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn delete(
    State(st): St,
    c: Caller,
    UrlPath((p, id)): UrlPath<(String, String)>,
) -> ApiResult<StatusCode> {
    let (_, access, _) = st.visible(&c.user, &p).await?;
    access
        .check(Action::Organise)
        .map_err(ApiError::forbidden)?;
    let w = workflow_of(&st, &p, &id).await?;
    st.db.delete_workflow(&w.id).await?;
    st.audit(
        &c.user,
        "workflow_delete",
        Some(&p),
        Some(&w.id),
        json!({ "name": w.name }),
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct AssignBody {
    cases: Vec<String>,
    /// A login, or null to take the cases back.
    assignee: Option<String>,
}

#[utoipa::path(
    post,
    path = "/api/v1/projects/{p}/workflows/{w}/assign",
    tag = "work",
    summary = "Assign cases to a person, or take them back",
    params(("p" = String, Path, description = "Project id"), ("w" = String, Path, description = "Workflow id")),
    request_body = AssignBody,
    responses((status = 200, body = serde_json::Value), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn assign(
    State(st): St,
    c: Caller,
    UrlPath((p, id)): UrlPath<(String, String)>,
    Json(b): Json<AssignBody>,
) -> ApiResult<Json<Value>> {
    let (row, access, h) = st.visible(&c.user, &p).await?;
    access
        .check(Action::Organise)
        .map_err(ApiError::forbidden)?;
    let w = workflow_of(&st, &p, &id).await?;
    if b.cases.is_empty() {
        return Err(ApiError::bad("cases is empty"));
    }
    if b.cases.len() > ASSIGN_MAX {
        return Err(ApiError::bad(format!(
            "at most {ASSIGN_MAX} cases per call"
        )));
    }
    let assignee = b
        .assignee
        .as_deref()
        .map(str::trim)
        .filter(|a| !a.is_empty());
    if let Some(a) = assignee {
        check_people(&st, &row, &[a.to_owned()]).await?;
    }
    let known: std::collections::HashSet<String> = rows(&st, &h, &w)
        .await?
        .into_iter()
        .map(|r| r.case)
        .collect();
    let unknown: Vec<&String> = b.cases.iter().filter(|c| !known.contains(*c)).collect();
    if !unknown.is_empty() {
        return Err(ApiError::bad(format!(
            "the workflow has no case {}",
            unknown
                .iter()
                .map(|c| c.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )));
    }
    let n = st
        .db
        .assign(&w.id, &b.cases, assignee, &c.user.login)
        .await?;
    st.audit(
        &c.user,
        "workflow_assign",
        Some(&p),
        Some(&w.id),
        json!({ "cases": b.cases, "assignee": assignee, "changed": n }),
    )
    .await;
    let mut v = detail(&st, &h, &w).await?;
    v["changed"] = json!(n);
    Ok(Json(v))
}

#[derive(Deserialize, Default, utoipa::ToSchema)]
pub(crate) struct DistributeBody {
    /// Hand out among these people instead of the workflow's reviewers.
    #[serde(default)]
    reviewers: Option<Vec<String>>,
}

#[utoipa::path(
    post,
    path = "/api/v1/projects/{p}/workflows/{w}/distribute",
    tag = "work",
    summary = "Hand the unassigned cases out among the reviewers",
    params(("p" = String, Path, description = "Project id"), ("w" = String, Path, description = "Workflow id")),
    request_body = Option<DistributeBody>,
    responses((status = 200, body = serde_json::Value), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn distribute(
    State(st): St,
    c: Caller,
    UrlPath((p, id)): UrlPath<(String, String)>,
    body: Option<Json<DistributeBody>>,
) -> ApiResult<Json<Value>> {
    let (row, access, h) = st.visible(&c.user, &p).await?;
    access
        .check(Action::Organise)
        .map_err(ApiError::forbidden)?;
    let mut w = workflow_of(&st, &p, &id).await?;
    if let Some(Json(DistributeBody { reviewers: Some(r) })) = body {
        let mut tmp = w.clone();
        tmp.reviewers = r;
        tmp.normalise().map_err(ApiError::bad)?;
        w.reviewers = tmp.reviewers;
    }
    if w.reviewers.is_empty() {
        return Err(ApiError::bad(
            "the workflow has no reviewers; give reviewers to hand the cases to",
        ));
    }
    check_people(&st, &row, &w.reviewers).await?;
    let n = hand_out(&st, &h, &w, &c.user.login).await?;
    st.audit(
        &c.user,
        "workflow_distribute",
        Some(&p),
        Some(&w.id),
        json!({ "reviewers": w.reviewers, "assigned": n }),
    )
    .await;
    let mut v = detail(&st, &h, &w).await?;
    v["assigned"] = json!(n);
    Ok(Json(v))
}

#[derive(Deserialize, Default, utoipa::ToSchema)]
pub(crate) struct RunBody {
    /// One step; every automatic step when left out.
    #[serde(default)]
    step: Option<String>,
    /// Some slides; every slide of the run when left out.
    #[serde(default)]
    slides: Vec<String>,
}

/// The automatic steps a server runs itself.
const RUNS_HERE: [&str; 3] = ["qc.tissue", "qc.metrics", "phi.check"];

/// Run the template's automatic steps where they are ready: each slide
/// whose step is ready (or stale) is measured in a background job. QC's
/// two steps are one pass. Returns the jobs started.
#[utoipa::path(
    post,
    path = "/api/v1/projects/{p}/workflows/{w}/run",
    tag = "work",
    summary = "Run a workflow's automatic steps where they are ready, in background jobs",
    params(("p" = String, Path, description = "Project id"), ("w" = String, Path, description = "Workflow id")),
    request_body = Option<RunBody>,
    responses((status = 200, body = serde_json::Value), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn run(
    State(st): St,
    c: Caller,
    UrlPath((p, id)): UrlPath<(String, String)>,
    body: Option<Json<RunBody>>,
) -> ApiResult<Json<Value>> {
    let b = body.map(|b| b.0).unwrap_or_default();
    let (_, access, h) = st.visible(&c.user, &p).await?;
    access
        .check(Action::Annotate)
        .map_err(ApiError::forbidden)?;
    let w = workflow_of(&st, &p, &id).await?;
    let t =
        wft::template_of(&w).ok_or_else(|| ApiError::bad(format!("no template {}", w.template)))?;
    // A step the server does not run itself: say where it is done rather
    // than start nothing and say nothing.
    if let Some(x) = b.step.as_deref()
        && let Some(s) = t.steps.iter().find(|s| s.id == x)
        && let Some(cmd) = s.command.as_deref()
        && !RUNS_HERE.contains(&cmd)
    {
        return Err(ApiError::bad(runs_elsewhere(&s.id, &s.name, cmd)));
    }
    let a = st.db.assignments(&w.id).await?;
    let all = slides(&h).await?;
    let mut due = wft::due_runs(&t, &w, &all, &a, b.step.as_deref(), &b.slides, &RUNS_HERE)
        .map_err(|e| match e {
            wft::RunError::NoStep(m) => ApiError::bad(m),
            e @ wft::RunError::NotInRun(_) => ApiError::not_found(e.to_string()),
        })?;
    // Steps ready on some slides that run elsewhere, to list with the jobs.
    let every: Vec<&str> = t
        .steps
        .iter()
        .filter_map(|s| s.command.as_deref())
        .collect();
    let elsewhere: Vec<Value> =
        wft::due_runs(&t, &w, &all, &a, b.step.as_deref(), &b.slides, &every)
            .unwrap_or_default()
            .into_iter()
            .filter(|(job, _)| job != "qc" && !RUNS_HERE.contains(&job.as_str()))
            .filter_map(|(cmd, list)| {
                let s = t
                    .steps
                    .iter()
                    .find(|s| s.command.as_deref() == Some(cmd.as_str()))?;
                Some(json!({
                    "step": s.id,
                    "command": cmd,
                    "slides": list.len(),
                    "message": runs_elsewhere(&s.id, &s.name, &cmd),
                }))
            })
            .collect();
    let qc = due.remove("qc").unwrap_or_default();
    let phi = due.remove("phi.check").unwrap_or_default();
    let mut jobs = Vec::new();
    if !qc.is_empty() {
        let options = patina_phi::qc::Options::from_value(&wft::setting(&t, &w, "min_part_mm2"))
            .map_err(ApiError::bad)?;
        jobs.push(st.start_qc(&c.user, &p, qc.clone(), options));
    }
    if !phi.is_empty() {
        jobs.push(st.start_phi_check(&c.user, &p, phi.clone()));
    }
    st.audit(
        &c.user,
        "workflow_run",
        Some(&p),
        Some(&w.id),
        json!({ "step": b.step, "qc": qc.len(), "phi_check": phi.len() }),
    )
    .await;
    let mut out = json!({ "jobs": jobs, "slides": qc.len() + phi.len() });
    if !elsewhere.is_empty() {
        out["elsewhere"] = json!(elsewhere);
    }
    Ok(Json(out))
}

/// Where a step the server does not run is done.
fn runs_elsewhere(id: &str, name: &str, cmd: &str) -> String {
    let here = RUNS_HERE.join(", ");
    match cmd {
        "review.make-copy" => format!(
            "step {id} ({name}) is not run in bulk: a person makes each copy from the signed-off slide's decision sheet in the desktop app (Make de-identified copy, or the review.make-copy command). Slides streamed from elsewhere can't be copied; their step shows Not here. The server runs {here} itself."
        ),
        _ => format!(
            "step {id} ({name}) runs {cmd} in the desktop app, not on the server; open a slide of the run there. The server runs {here} itself."
        ),
    }
}

impl Server {
    /// Slide QC on slides (id, path) of a project in one background job.
    pub(crate) fn start_qc(
        self: &Arc<Self>,
        user: &crate::db::User,
        project: &str,
        slides: Vec<(String, String)>,
        options: patina_phi::qc::Options,
    ) -> JobStatus {
        let spec = crate::jobs::JobSpec {
            kind: "slide_qc".into(),
            user: user.login.clone(),
            project: Some(project.to_owned()),
            slide: (slides.len() == 1).then(|| slides[0].0.clone()),
            label: format!(
                "Slide QC on {} slide{}",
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
                    pr.set_message("Measuring tissue and focus");
                    out.push(match server.qc_one(&login, &proj, id, uri, &options) {
                        Ok(v) => v,
                        Err(e) => json!({ "slide": id, "error": e }),
                    });
                    pr.step();
                }
                Ok(json!({ "measured": out.len(), "slides": out }))
            }),
        );
        job.status()
    }

    fn qc_one(
        &self,
        login: &str,
        project: &str,
        slide: &str,
        uri: &str,
        options: &patina_phi::qc::Options,
    ) -> Result<Value, String> {
        if !patina_slide::is_stream_url(uri) && !std::path::Path::new(uri).exists() {
            return Err("not a file on this server".into());
        }
        let r = patina_phi::qc::check_path(std::path::Path::new(uri), options)?;
        let user = crate::sync::wait(self.db.user_by_login(login)).map_err(|e| e.to_string())?;
        let (_, _, h) = crate::sync::wait(self.visible(&user, project)).map_err(|e| e.message)?;
        {
            let _guard = crate::sync::wait(h.lock()).map_err(|e| e.to_string())?;
            crate::sync::wait(patina_phi::qc::record(
                &*h.store,
                &p_id(&h),
                &slide.to_owned(),
                &r,
            ))
            .map_err(|e| e.to_string())?;
        }
        crate::sync::wait(self.audit(
            &user,
            "slide_qc",
            Some(project),
            Some(slide),
            json!({ "tissue_mm2": r.tissue_mm2, "blur": r.blur, "pen_marks": r.pen_marks }),
        ));
        Ok(json!({
            "slide": slide,
            "tissue_mm2": r.tissue_mm2,
            "usable_mm2": r.usable_mm2,
            "blur": r.blur,
            "pen_marks": r.pen_marks,
        }))
    }
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct AnswerBody {
    slide: String,
    step: String,
    /// Item id to answer.
    answers: Value,
    /// An agent answers, not a person (the MCP tool `answer_step` always
    /// says so). Only steps a template opens to agents
    /// (`sign_off = "any"`) take it; the record says an agent answered.
    #[serde(default)]
    agent: bool,
}

/// Answers to a step's sheet on one slide. Needs the right to annotate; a
/// step with a role is answered by the run's reviewers. Agents may answer
/// only steps marked `sign_off = "any"`: sign-offs and reviews are a
/// person's.
#[utoipa::path(
    post,
    path = "/api/v1/projects/{p}/workflows/{w}/answer",
    tag = "work",
    summary = "Answers to a workflow step's sheet on one slide",
    params(("p" = String, Path, description = "Project id"), ("w" = String, Path, description = "Workflow id")),
    request_body = AnswerBody,
    responses((status = 200, body = serde_json::Value), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn answer(
    State(st): St,
    c: Caller,
    UrlPath((p, id)): UrlPath<(String, String)>,
    Json(b): Json<AnswerBody>,
) -> ApiResult<Json<Value>> {
    let (h, _g, _) = st.writable(&c.user, &p, Action::Annotate).await?;
    let w = workflow_of(&st, &p, &id).await?;
    let t =
        wft::template_of(&w).ok_or_else(|| ApiError::bad(format!("no template {}", w.template)))?;
    let all = slides(&h).await?;
    let s = all
        .iter()
        .find(|s| s.id == b.slide || s.name == b.slide)
        .ok_or_else(|| ApiError::not_found(format!("slide {}", b.slide)))?;
    if !w.reviewers.is_empty() && !w.reviewers.contains(&c.user.login) {
        return Err(ApiError::forbidden(format!(
            "{} is not one of this run's reviewers",
            c.user.login
        )));
    }
    // Counts the slide answers itself are counted here, not taken on
    // trust.
    let mut answers = b.answers.clone();
    wft::count_items(&*h.store, &t, &w, &p_id(&h), s, &b.step, &mut answers)
        .await
        .map_err(ApiError::bad)?;
    let rec = wft::answer_on(
        &t,
        &w,
        s,
        &b.step,
        &answers,
        &c.user.login,
        &db::now(),
        b.agent,
    )
    .map_err(ApiError::bad)?;
    wft::approve_examples(&*h.store, &t, &p_id(&h), s, &b.step, &rec)
        .await
        .map_err(ApiError::bad)?;
    let value = serde_json::to_string(&rec).map_err(|e| ApiError::bad(e.to_string()))?;
    h.store
        .set_metadata(
            &p_id(&h),
            std::slice::from_ref(&s.id),
            wft::SOURCE,
            &[(wft::record_key(&w.id, &b.step), value)],
        )
        .await?;
    st.audit(
        &c.user,
        "workflow_answer",
        Some(&p),
        Some(&s.id),
        json!({ "workflow": w.id, "step": b.step, "answers": rec.outputs, "agent": b.agent }),
    )
    .await;
    let s = h
        .store
        .query_slides(&p_id(&h), &SlideQuery::default())
        .await?
        .into_iter()
        .find(|x| x.id == s.id)
        .ok_or_else(|| ApiError::not_found("slide"))?;
    let states: Vec<Value> = wft::slide_states(&t, &w, &s)
        .into_iter()
        .map(|(i, x)| json!({ "step": i, "state": x }))
        .collect();
    Ok(Json(
        json!({ "slide": s.id, "record": rec, "states": states }),
    ))
}

pub(crate) fn routes() -> Router<Arc<Server>> {
    let base = "/api/v1/projects/{p}/workflows";
    Router::new()
        .route("/api/v1/my-work", get(my_work))
        .route(base, get(list).post(create))
        .route(
            &format!("{base}/{{w}}"),
            get(get_one).patch(change).delete(delete),
        )
        .route(&format!("{base}/{{w}}/assign"), post(assign))
        .route(&format!("{base}/{{w}}/distribute"), post(distribute))
        .route(&format!("{base}/{{w}}/run"), post(run))
        .route(&format!("{base}/{{w}}/answer"), post(answer))
        .route("/api/v1/workflow-templates", get(list_templates))
        .route("/api/v1/workflow-templates/check", post(check_template))
        .route("/api/v1/workflow-templates/{t}", get(get_template))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_phi_review_is_listed_without_the_experimental_switch() {
        wft::set_experimental(false);
        let ids: Vec<String> = templates().into_iter().map(|t| t.id).collect();
        assert_eq!(ids, [wft::PHI_REVIEW]);
        assert!(wft::detail("slide-qc").is_err());
    }
}
