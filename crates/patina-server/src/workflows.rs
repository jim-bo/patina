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
//! do all of this over MCP; only a person signs a slide off.

#[allow(unused_imports)]
use crate::error::ErrorBody;
use std::sync::Arc;

use axum::extract::{Path as UrlPath, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use patina_core::Action;
use patina_core::project::{ProjectStore, Slide, SlideQuery};
use patina_core::work::{self, Workflow};
use patina_core::workflow::{self as wft, TemplateSummary};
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
fn workflow_of(st: &Server, project: &str, id: &str) -> ApiResult<Workflow> {
    st.db
        .workflow(id)?
        .filter(|w| w.project == project)
        .ok_or_else(|| ApiError::not_found(format!("workflow {id}")))
}

/// Refuse people who are not users or may not annotate the project.
fn check_people(st: &Server, row: &ProjectRow, logins: &[String]) -> ApiResult<()> {
    for l in logins {
        let user = st
            .db
            .user_by_login(l)
            .map_err(|_| ApiError::bad(format!("no user {l} on this server")))?;
        if !st.access(&user, row)?.allows(Action::Annotate) {
            return Err(ApiError::bad(format!(
                "{l} may not annotate this project, so cannot review it; add them to its group first"
            )));
        }
    }
    Ok(())
}

async fn rows(st: &Server, h: &Handle, w: &Workflow) -> ApiResult<Vec<work::CaseRow>> {
    let a = st.db.assignments(&w.id)?;
    Ok(work::case_rows(w, &slides(h).await?, &a, None))
}

fn listed(w: &Workflow, rows: &[work::CaseRow]) -> Value {
    let mut v = json!(w);
    v["summary"] = json!(work::summary(rows));
    v
}

async fn detail(st: &Server, h: &Handle, w: &Workflow) -> ApiResult<Value> {
    let a = st.db.assignments(&w.id)?;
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
    wft::builtin()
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
    for w in st.db.workflows_for(me)? {
        let Ok((_, _, h)) = st.visible(user, &w.project) else {
            continue;
        };
        let name = project_name(&h).await;
        let r = rows(st, &h, &w).await?;
        items.extend(work::my_items(me, &w, &name, r));
    }
    Ok(work::my_work(me, items))
}

#[utoipa::path(
    get,
    path = "/api/v1/projects/{p}/workflows",
    tag = "work",
    summary = "A project's review workflows",
    params(("p" = String, Path, description = "Project id")),
    responses((status = 200, body = Vec<serde_json::Value>), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn list(
    State(st): St,
    c: Caller,
    UrlPath(p): UrlPath<String>,
) -> ApiResult<Json<Vec<Value>>> {
    let (_, _, h) = st.visible(&c.user, &p)?;
    let mut out = Vec::new();
    for w in st.db.workflows(&p)? {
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
    let (row, access, h) = st.visible(&c.user, &p)?;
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
    w.normalise().map_err(ApiError::bad)?;
    check_people(&st, &row, &w.reviewers)?;
    check_people(&st, &row, &w.second_checkers)?;
    if b.distribute && w.reviewers.is_empty() {
        return Err(ApiError::bad("distribute needs at least one reviewer"));
    }
    st.db.save_workflow(&w)?;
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
    );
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
            st.db.assign(&w.id, &cases, Some(reviewer), by)?;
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
    let (_, _, h) = st.visible(&c.user, &p)?;
    let w = workflow_of(&st, &p, &id)?;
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
    let (row, access, h) = st.visible(&c.user, &p)?;
    access
        .check(Action::Organise)
        .map_err(ApiError::forbidden)?;
    let mut w = workflow_of(&st, &p, &id)?;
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
    check_people(&st, &row, &w.reviewers)?;
    check_people(&st, &row, &w.second_checkers)?;
    st.db.save_workflow(&w)?;
    st.audit(
        &c.user,
        "workflow_change",
        Some(&p),
        Some(&w.id),
        json!({ "name": w.name, "reviewers": w.reviewers, "cases": w.cases, "due": w.due }),
    );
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
    let (_, access, _) = st.visible(&c.user, &p)?;
    access
        .check(Action::Organise)
        .map_err(ApiError::forbidden)?;
    let w = workflow_of(&st, &p, &id)?;
    st.db.delete_workflow(&w.id)?;
    st.audit(
        &c.user,
        "workflow_delete",
        Some(&p),
        Some(&w.id),
        json!({ "name": w.name }),
    );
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
    let (row, access, h) = st.visible(&c.user, &p)?;
    access
        .check(Action::Organise)
        .map_err(ApiError::forbidden)?;
    let w = workflow_of(&st, &p, &id)?;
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
        check_people(&st, &row, &[a.to_owned()])?;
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
    let n = st.db.assign(&w.id, &b.cases, assignee, &c.user.login)?;
    st.audit(
        &c.user,
        "workflow_assign",
        Some(&p),
        Some(&w.id),
        json!({ "cases": b.cases, "assignee": assignee, "changed": n }),
    );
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
    let (row, access, h) = st.visible(&c.user, &p)?;
    access
        .check(Action::Organise)
        .map_err(ApiError::forbidden)?;
    let mut w = workflow_of(&st, &p, &id)?;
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
    check_people(&st, &row, &w.reviewers)?;
    let n = hand_out(&st, &h, &w, &c.user.login).await?;
    st.audit(
        &c.user,
        "workflow_distribute",
        Some(&p),
        Some(&w.id),
        json!({ "reviewers": w.reviewers, "assigned": n }),
    );
    let mut v = detail(&st, &h, &w).await?;
    v["assigned"] = json!(n);
    Ok(Json(v))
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
        .route("/api/v1/workflow-templates", get(list_templates))
        .route("/api/v1/workflow-templates/check", post(check_template))
        .route("/api/v1/workflow-templates/{t}", get(get_template))
}
