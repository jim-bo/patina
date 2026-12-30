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
//!   background job; for a run over scans, outlining anatomy and measuring
//!   (`crate::scan_runs`);
//! - `POST .../workflows/{w}/answer` a person's answers to a step's sheet
//!   on one slide (MCP `answer_step` for agents, on steps a template opens
//!   to them; sign-offs and reviews are a person's);
//! - `GET  /api/v1/projects/{p}/slides/{s}/person-steps` what the
//!   project's runs ask a person about one slide: each step's sheet, the
//!   answers so far, what was measured and which limits it is outside;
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
use std::collections::BTreeMap;
use std::sync::Arc;

use axum::extract::{Path as UrlPath, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use patina_core::Action;
use patina_core::multiplex_qc;
use patina_core::project::{Slide, SlideQuery};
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

/// What a run works through: the project's slides or, for a template over
/// scans, the CT series of its archive.
async fn units(st: &Server, h: &Handle, w: &Workflow) -> ApiResult<Vec<Slide>> {
    match wft::template_of(w).filter(wft::on_scans) {
        Some(t) => crate::scan_runs::units(st, &t, w).await,
        None => slides(h).await,
    }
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
pub(crate) async fn workflow_of(st: &Server, project: &str, id: &str) -> ApiResult<Workflow> {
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
    Ok(work::case_rows(w, &units(st, h, w).await?, &a, None))
}

/// A run without the step records of its scans, which `grid` sums up.
fn shown(w: &Workflow) -> Value {
    let mut v = json!(w);
    if let Some(o) = v.as_object_mut() {
        o.remove("records");
    }
    v
}

fn listed(w: &Workflow, rows: &[work::CaseRow]) -> Value {
    let mut v = shown(w);
    v["summary"] = json!(work::summary(rows));
    v
}

async fn detail(st: &Server, h: &Handle, w: &Workflow) -> ApiResult<Value> {
    let a = st.db.assignments(&w.id).await?;
    let all = units(st, h, w).await?;
    let mut rows = work::case_rows(w, &all, &a, None);
    let template = wft::template_of(w);
    let mut jobs = Value::Null;
    if let Some(t) = template.as_ref().filter(|t| wft::on_scans(t)) {
        jobs = crate::scan_runs::jobs_of(st, t, w, &all).await;
        crate::scan_runs::say_problems(t, &jobs, &mut rows);
    }
    let mut v = listed(w, &rows);
    v["reviewer_rows"] = json!(work::reviewer_rows(w, &rows));
    v["case_rows"] = json!(rows);
    if let Some(t) = template {
        v["template_summary"] = json!(TemplateSummary::of(&t, true));
        v["grid"] = json!(wft::run_grid(&t, w, &all, &a));
        let multiplex = multiplex_state(st, w, &t, &all).await;
        if !multiplex.is_null() {
            v["multiplex_qc"] = multiplex;
        }
        if wft::on_scans(&t) {
            v["jobs"] = jobs["jobs"].clone();
            v["problems"] = jobs["problems"].clone();
            v["answers"] = json!(answers_of(&t, w));
        }
    }
    Ok(v)
}

/// What people answered on the scans of a run, by scan and step, so that a
/// sheet opened again shows it.
fn answers_of(t: &wft::Template, w: &Workflow) -> Value {
    let person = |step: &str| {
        let s = t.step(step);
        s.is_some_and(|s| s.kind == wft::StepKind::Human)
    };
    let of = |r: &BTreeMap<String, wft::StepRecord>| -> Value {
        let mine = r.iter().filter(|(step, _)| person(step));
        mine.map(|(step, r)| {
            (
                step.clone(),
                json!({ "answers": r.outputs, "by": r.by, "at": r.at }),
            )
        })
        .collect()
    };
    w.records
        .iter()
        .map(|(id, r)| (id.clone(), of(r)))
        .collect()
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
        .filter(|t| wft::offered_on_server(&t.id, wft::experimental()))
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
            let all = units(st, &h, &w).await?;
            let mut r = work::case_rows(&w, &all, &a, None);
            if wft::on_scans(&t) {
                let jobs = crate::scan_runs::jobs_of(st, &t, &w, &all).await;
                crate::scan_runs::say_problems(&t, &jobs, &mut r);
            }
            items.extend(work::my_items(me, &w, &name, r));
            tasks.extend(wft::my_tasks(me, &t, &w, &name, &all, &a));
        }
    }
    let mut out = work::my_work(me, items);
    out.tasks = tasks;
    (out.notes, out.mentions) = notes_for(st, user).await;
    Ok(out)
}

/// Slides whose agent notes, written for `user`, wait for them, and the
/// notes that mention them: in every project they can see (Phase 15).
async fn notes_for(
    st: &Server,
    user: &crate::db::User,
) -> (Vec<work::NotesItem>, Vec<work::MentionItem>) {
    let mut out = Vec::new();
    let mut mentions = Vec::new();
    let Ok(rows) = st.db.projects().await else {
        return (out, mentions);
    };
    let q = SlideQuery {
        filter: patina_core::project::SlideFilter {
            notes_for: Some(user.login.clone()),
            ..Default::default()
        },
        ..Default::default()
    };
    for row in rows {
        let Ok(access) = st.access(user, &row).await else {
            continue;
        };
        if !access.allows(Action::View) {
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
        for s in &slides {
            if s.notes.mentioned.contains(&user.login)
                && let Ok(Some(json)) = h.store.load_notes(&p_id(&h), &s.id).await
                && let Ok(set) = patina_core::notes::NoteSet::decode(&json)
                && let Ok(sight) = st.sight(user, &access, &row.uuid, &s.id).await
            {
                let set = sight.notes(set);
                mentions.extend(work::mention_items(&user.login, &row.uuid, &name, s, &set));
            }
        }
    }
    // The latest first, whichever project it is in.
    mentions.sort_by(|a, b| b.at.cmp(&a.at));
    (out, mentions)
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
            out.push(shown(&w));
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
    settings: BTreeMap<String, Value>,
    /// Take the settings of a lab's own check that a person has signed
    /// (template `mxif-qc-check`), for a run of `mxif-qc`. A setting given
    /// here instead of taken from it shows as changed since the check.
    #[serde(default)]
    checked_by: Option<CheckedBy>,
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct CheckedBy {
    project: String,
    workflow: String,
}

/// The signed version of check `from`, with its settings put into `w`.
async fn take_checked(
    st: &Server,
    c: &Caller,
    from: &CheckedBy,
    w: &mut Workflow,
) -> ApiResult<()> {
    if w.template != wft::MULTIPLEX_QC {
        return Err(ApiError::bad(format!(
            "checked_by goes with the template {}",
            wft::MULTIPLEX_QC
        )));
    }
    st.visible(&c.user, &from.project).await?;
    let check = workflow_of(st, &from.project, &from.workflow).await?;
    let (Some(lock), Some(t)) = (&check.lock, wft::template_of(&check)) else {
        return Err(ApiError::bad(format!(
            "nobody has signed the check {:?} yet",
            check.name
        )));
    };
    for k in multiplex_qc::SETTINGS {
        w.settings
            .entry(k.to_owned())
            .or_insert_with(|| wft::setting(&t, &check, k));
    }
    w.lock = Some(lock.clone());
    Ok(())
}

/// What a run of the multiplex slide QC, or a lab's check of it, says of
/// itself.
async fn multiplex_state(st: &Server, w: &Workflow, t: &wft::Template, all: &[Slide]) -> Value {
    let Ok(settings) = multiplex_qc::Settings::of_run(t, w) else {
        return Value::Null;
    };
    if w.template == wft::MULTIPLEX_QC {
        let (holds, text) = multiplex_qc::standing(&settings, w.lock.as_ref());
        return json!({ "checked": holds, "text": text, "settings": settings.text(), "lock": w.lock });
    }
    if w.template != wft::MULTIPLEX_CHECK {
        return Value::Null;
    }
    // Once signed, it says what was signed.
    let limits = wft::check_limits(t, w);
    let tally = match &w.lock {
        Some(l) => l.tally.clone(),
        None => wft::check_tally(t, w, all).unwrap_or_default(),
    };
    let mut people = BTreeMap::new();
    for login in tally.people.iter().chain(w.lock.as_ref().map(|l| &l.by)) {
        if let Ok(u) = st.db.user_by_login(login).await {
            people.insert(login.clone(), u.display_name);
        }
    }
    json!({
        "tally": tally,
        "limits": limits,
        "unmet": limits.unmet(&tally),
        "settings": settings.text(),
        "names": people,
        "lock": w.lock,
        "fault_names": multiplex_qc::FAULTS.iter().map(|f| (f.key, f.name)).collect::<BTreeMap<_, _>>(),
    })
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct LockBody {
    /// What the version is for, in the signer's words.
    scope: String,
}

/// A person signs the version that a lab's check has tested: its settings,
/// the rules' version, the report and what it is for are kept. Refused while
/// slides are still to judge or the run's own limits are not met. There is no
/// tool for agents that does this.
#[utoipa::path(
    post,
    path = "/api/v1/projects/{p}/workflows/{w}/lock",
    tag = "work",
    summary = "Sign the version of the multiplex slide QC that a lab's check has tested",
    params(("p" = String, Path, description = "Project id"), ("w" = String, Path, description = "Workflow id")),
    request_body = LockBody,
    responses((status = 200, body = serde_json::Value), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn lock(
    State(st): St,
    c: Caller,
    UrlPath((p, id)): UrlPath<(String, String)>,
    Json(b): Json<LockBody>,
) -> ApiResult<Json<Value>> {
    let (h, _g, _) = st.writable(&c.user, &p, Action::Organise).await?;
    let mut w = workflow_of(&st, &p, &id).await?;
    let t =
        wft::template_of(&w).ok_or_else(|| ApiError::bad(format!("no template {}", w.template)))?;
    if w.template != wft::MULTIPLEX_CHECK {
        return Err(ApiError::bad(
            "only a check of the multiplex QC is signed here",
        ));
    }
    if let Some(l) = &w.lock {
        return Err(ApiError::bad(format!(
            "signed already, by {} on {}: start another check to change it",
            l.by, l.at
        )));
    }
    let scope = b.scope.trim();
    if scope.is_empty() {
        return Err(ApiError::bad("say what the version is for"));
    }
    let limits = wft::check_limits(&t, &w);
    let tally = wft::check_tally(&t, &w, &units(&st, &h, &w).await?).unwrap_or_default();
    let unmet = limits.unmet(&tally);
    if !unmet.is_empty() || tally.slides == 0 {
        return Err(ApiError::bad(format!(
            "this version can't be signed yet: {}",
            unmet.join("; ")
        )));
    }
    let settings = multiplex_qc::Settings::of_run(&t, &w).map_err(ApiError::bad)?;
    w.lock = Some(multiplex_qc::Lock {
        project: p.clone(),
        workflow: w.id.clone(),
        name: w.name.clone(),
        by: c.user.login.clone(),
        at: db::now(),
        scope: scope.to_owned(),
        made_with: settings.fingerprint(),
        limits,
        tally,
    });
    st.db.save_workflow(&w).await?;
    st.audit(
        &c.user,
        "workflow_lock",
        Some(&p),
        Some(&w.id),
        json!({ "name": w.name, "scope": scope, "made_with": settings.fingerprint() }),
    )
    .await;
    Ok(Json(detail(&st, &h, &w).await?))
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
        records: BTreeMap::new(),
        lock: None,
    };
    if let Some(from) = &b.checked_by {
        take_checked(&st, &c, from, &mut w).await?;
    }
    if !wft::offered_on_server(&w.template, wft::experimental()) {
        return Err(ApiError::bad(format!(
            "template {} is not offered on a server: set it up on a project of your computer",
            w.template
        )));
    }
    w.normalise().map_err(ApiError::bad)?;
    if let Some(t) = wft::template_of(&w).filter(wft::on_scans) {
        crate::scan_runs::check(&t, &w)?;
    }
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
#[schema(as = WorkflowChange)]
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
    // The project is held: a job may be adding what it did to the run.
    let (row, _, _) = st.visible(&c.user, &p).await?;
    let (h, _g, _) = st.writable(&c.user, &p, Action::Organise).await?;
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
#[schema(as = WorkflowRun)]
pub(crate) struct RunBody {
    /// One step; every automatic step when left out.
    #[serde(default)]
    step: Option<String>,
    /// Some slides; every slide of the run when left out.
    #[serde(default)]
    slides: Vec<String>,
}

/// The automatic steps a server runs itself.
const RUNS_HERE: [&str; 6] = [
    "qc.tissue",
    "qc.metrics",
    wft::QC_MULTIPLEX,
    "phi.check",
    crate::scan_runs::COMMANDS[0],
    crate::scan_runs::COMMANDS[1],
];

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
    let on_scans = wft::on_scans(&t);
    if on_scans {
        // Its jobs store outlines and patient data, as when started by hand.
        crate::anatomy::allowed(&st, &c)?;
        access
            .check(Action::Organise)
            .map_err(ApiError::forbidden)?;
    }
    let a = st.db.assignments(&w.id).await?;
    let all = units(&st, &h, &w).await?;
    let mut due = wft::due_runs(&t, &w, &all, &a, b.step.as_deref(), &b.slides, &RUNS_HERE)
        .map_err(|e| match e {
            wft::RunError::NoStep(m) => ApiError::bad(m),
            e @ wft::RunError::NotInRun(_) => ApiError::not_found(e.to_string()),
        })?;
    if on_scans {
        let out = crate::scan_runs::start(&st, &c.user, &t, &w, &all, due).await?;
        let detail = json!({ "step": b.step, "scans": out["slides"] });
        st.audit(&c.user, "workflow_run", Some(&p), Some(&w.id), detail)
            .await;
        return Ok(Json(out));
    }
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
    let multiplex = due.remove(wft::QC_MULTIPLEX).unwrap_or_default();
    let mut jobs = Vec::new();
    if !multiplex.is_empty()
        && let Some(s) = t
            .steps
            .iter()
            .find(|s| s.command.as_deref() == Some(wft::QC_MULTIPLEX))
    {
        let settings = multiplex_qc::Settings::of_run(&t, &w).map_err(ApiError::bad)?;
        let mut step = crate::steps::Step::slide_qc(&patina_phi::qc::Options {
            multiplex: Some(settings),
            ..Default::default()
        });
        step.params[crate::steps::FOR_RUN] =
            json!({ "workflow": w.id, "step": s.id, "template": t.key() });
        jobs.extend(st.start_step(&c.user, &p, step, multiplex.clone()).await);
    }
    if !qc.is_empty() {
        let options = patina_phi::qc::Options::from_value(&wft::setting(&t, &w, "min_part_mm2"))
            .map_err(ApiError::bad)?;
        let step = crate::steps::Step::slide_qc(&options);
        jobs.extend(st.start_step(&c.user, &p, step, qc.clone()).await);
    }
    if !phi.is_empty() {
        jobs.extend(st.start_phi_check(&c.user, &p, phi.clone()).await);
    }
    st.audit(
        &c.user,
        "workflow_run",
        Some(&p),
        Some(&w.id),
        json!({ "step": b.step, "qc": qc.len() + multiplex.len(), "phi_check": phi.len() }),
    )
    .await;
    let mut out = json!({ "jobs": jobs, "slides": qc.len() + phi.len() + multiplex.len() });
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
    /// Keep the QC of a slide with it, and with the workflow step `run`
    /// names, if any.
    pub(crate) fn keep_qc(
        &self,
        login: &str,
        project: &str,
        slide: &str,
        r: &patina_phi::qc::QcReport,
        run: &Value,
    ) -> Result<Value, String> {
        let step = match (run["workflow"].as_str(), run["step"].as_str()) {
            (Some(w), Some(s)) => {
                let m = r
                    .multiplex
                    .as_ref()
                    .ok_or("these checks read multiplex slides only")?;
                let rec = wft::StepRecord {
                    state: wft::TaskState::Done,
                    by: login.to_owned(),
                    at: db::now(),
                    template: run["template"].as_str().unwrap_or_default().to_owned(),
                    outputs: m.summary.outputs(),
                    note: String::new(),
                    inputs: String::new(),
                    agent: false,
                };
                let value = serde_json::to_string(&rec).map_err(|e| e.to_string())?;
                Some((wft::record_key(w, s), value))
            }
            _ => None,
        };
        let user = crate::sync::wait(self.db.user_by_login(login)).map_err(|e| e.to_string())?;
        let (_, _, h) = crate::sync::wait(self.visible(&user, project)).map_err(|e| e.message)?;
        {
            let _guard = crate::sync::wait(h.lock()).map_err(|e| e.to_string())?;
            crate::sync::wait(patina_phi::qc::record(
                &*h.store,
                &p_id(&h),
                &slide.to_owned(),
                r,
            ))
            .map_err(|e| e.to_string())?;
            if let Some(pair) = step {
                crate::sync::wait(h.store.set_metadata(
                    &p_id(&h),
                    &[slide.to_owned()],
                    wft::SOURCE,
                    &[pair],
                ))
                .map_err(|e| e.to_string())?;
            }
        }
        crate::sync::wait(self.audit(
            &user,
            "slide_qc",
            Some(project),
            Some(slide),
            json!({ "tissue_mm2": r.mm2(r.tissue_mm2), "blur": r.blur, "pen_marks": r.pen_marks }),
        ));
        Ok(json!({
            "slide": slide,
            "tissue_mm2": r.mm2(r.tissue_mm2),
            "usable_mm2": r.mm2(r.usable_mm2),
            "blur": r.blur,
            "pen_marks": r.pen_marks,
            "multiplex": r.multiplex.as_ref().map(|m| m.summary.lines()),
        }))
    }
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct StepAnswer {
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
    request_body = StepAnswer,
    responses((status = 200, body = serde_json::Value), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn answer(
    State(st): St,
    c: Caller,
    UrlPath((p, id)): UrlPath<(String, String)>,
    Json(b): Json<StepAnswer>,
) -> ApiResult<Json<Value>> {
    let (h, _g, _) = st.writable(&c.user, &p, Action::Annotate).await?;
    let mut w = workflow_of(&st, &p, &id).await?;
    let t =
        wft::template_of(&w).ok_or_else(|| ApiError::bad(format!("no template {}", w.template)))?;
    let all = units(&st, &h, &w).await?;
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
    if w.template == wft::MULTIPLEX_CHECK && w.lock.is_some() {
        return Err(ApiError::bad(
            "this check is signed: its answers can't change. Start another check",
        ));
    }
    // Once saved, the person sees what the rules said of the slide.
    if judged_already(&t, &w, s) {
        return Err(ApiError::bad(
            "this slide's areas are judged, and its outlines were shown since: the answers can't change",
        ));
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
    if wft::on_scans(&t) {
        let answer = (b.step.as_str(), rec.clone());
        crate::scan_runs::keep_answer(&st, &c.user, &h, (&t, &mut w), &s.id, answer).await?;
    } else {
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
    }
    st.audit(
        &c.user,
        "workflow_answer",
        Some(&p),
        Some(&s.id),
        json!({ "workflow": w.id, "step": b.step, "answers": rec.outputs, "agent": b.agent }),
    )
    .await;
    let s = units(&st, &h, &w)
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

/// Whether the areas of this slide in a lab's check have been judged.
fn judged_already(t: &wft::Template, w: &Workflow, s: &Slide) -> bool {
    w.template == wft::MULTIPLEX_CHECK
        && wft::slide_states(t, w, s)
            .iter()
            .any(|(i, x)| i == "judge" && *x == wft::TaskState::Done)
}

/// A person's step, and whether the caller may answer it.
#[derive(serde::Serialize, utoipa::ToSchema)]
pub(crate) struct StepForMe {
    #[serde(flatten)]
    step: wft::PersonStep,
    /// The caller may annotate the project and is one of the run's
    /// reviewers. False for a lab's check once its areas are judged.
    may_answer: bool,
}

/// The person steps of the project's workflows on one slide, open or
/// answered: what a sheet beside the slide shows. PHI reviews have a sheet
/// of their own (`/review/sheet`).
#[utoipa::path(
    get,
    path = "/api/v1/projects/{p}/slides/{s}/person-steps",
    tag = "work",
    summary = "What the project's workflows ask a person about one slide",
    params(("p" = String, Path, description = "Project id"), ("s" = String, Path, description = "Slide id")),
    responses((status = 200, body = Vec<StepForMe>), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn person_steps(
    State(st): St,
    c: Caller,
    UrlPath((p, s)): UrlPath<(String, String)>,
) -> ApiResult<Json<Vec<StepForMe>>> {
    let (_, access, h) = st.visible(&c.user, &p).await?;
    let slide = h.store.get_slide(&p_id(&h), &s).await?;
    let mut out = Vec::new();
    for w in st.db.workflows(&p).await? {
        let Some(t) = wft::template_of(&w) else {
            continue;
        };
        if w.template == wft::PHI_REVIEW
            || wft::on_scans(&t)
            || !w.covers(&work::case_of(&slide))
            || work::is_copy(&slide)
        {
            continue;
        }
        let may_answer = access.allows(Action::Annotate)
            && (w.reviewers.is_empty() || w.reviewers.contains(&c.user.login))
            && !judged_already(&t, &w, &slide);
        out.extend(
            wft::person_steps(&t, &w, &slide)
                .into_iter()
                .map(|step| StepForMe { step, may_answer }),
        );
    }
    Ok(Json(out))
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
        .route(&format!("{base}/{{w}}/lock"), post(lock))
        .route(&format!("{base}/{{w}}/answer"), post(answer))
        .route(
            "/api/v1/projects/{p}/slides/{s}/person-steps",
            get(person_steps),
        )
        .route("/api/v1/workflow-templates", get(list_templates))
        .route("/api/v1/workflow-templates/check", post(check_template))
        .route("/api/v1/workflow-templates/{t}", get(get_template))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_a_server_can_run_is_listed_without_the_experimental_switch() {
        wft::set_experimental(false);
        let ids: Vec<String> = templates().into_iter().map(|t| t.id).collect();
        let want = [
            wft::PHI_REVIEW,
            "slide-qc",
            "ct-anatomy",
            "mxif-qc",
            wft::MULTIPLEX_CHECK,
        ];
        assert_eq!(ids, want);
    }
}
