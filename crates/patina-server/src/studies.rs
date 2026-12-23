//! Reader studies on the server: `/api/v1/studies`.
//!
//! The server is where blinding holds. Readers never get project access
//! for a study: they reach a case's pixels through the study (under its
//! blinded case id, without the slide name, metadata or label images), and
//! they only ever get their own reads back. AI output is sent for a case
//! only when the arm's mode allows it at that moment (after the first
//! answers are locked, in a second-read arm). A blinded coordinator sees
//! progress counts, not answers, until the study is locked. Every read
//! saved, every submission, every AI reveal and every export goes to the
//! audit log.
//!
//! The rules themselves are in `patina_core::study`, shared with the app.

use crate::error::ErrorBody;
use std::sync::Arc;

use axum::extract::{Path as UrlPath, Query, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use patina_core::study::{
    AiModel, Mode, REFERENCE, Read, ReadEvent, ReadStatus, Study, StudyStatus, TrailStep, progress,
};
use patina_core::study_results::{
    Truth, ai_read_from_detections, derive_answers, imrmc, reads_csv, results, shapes_geojson,
};
use patina_core::{Action, Detections, PatinaError, SlideInfo, TileKey, TileSource};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::db::{self, User};
use crate::error::{ApiError, ApiResult};
use crate::pixels;
use crate::server::{Caller, Server, open_uri, p_id};

type St = State<Arc<Server>>;

/// What the caller is to a study.
struct Role {
    coordinator: bool,
    reader: bool,
}

fn not_found(id: &str) -> ApiError {
    ApiError::not_found(format!("study {id}"))
}

/// The study and the caller's role. Anyone who is neither coordinator nor
/// (once it is open) reader gets 404, as if it did not exist.
async fn load(st: &Server, user: &User, id: &str) -> ApiResult<(Study, Role)> {
    let s = st.db.study(id).await?.ok_or_else(|| not_found(id))?;
    let mut coordinator = user.admin || s.coordinator == user.login;
    if !coordinator && let Some(row) = st.db.project(&s.project).await? {
        coordinator = st.access(user, &row).await?.allows(Action::Manage);
    }
    let reader = s.status != StudyStatus::Draft && s.readers.contains(&user.login);
    if !coordinator && !reader {
        return Err(not_found(id));
    }
    Ok((
        s,
        Role {
            coordinator,
            reader,
        },
    ))
}

fn need_coordinator(r: &Role) -> ApiResult<()> {
    if r.coordinator {
        Ok(())
    } else {
        Err(ApiError::forbidden(
            "only the study's coordinator may do this",
        ))
    }
}

fn need_reader(r: &Role) -> ApiResult<()> {
    if r.reader {
        Ok(())
    } else {
        Err(ApiError::forbidden("you are not a reader in this study"))
    }
}

/// Answers and exports: only once locked if the coordinator is blind.
fn need_unblinded(s: &Study, r: &Role) -> ApiResult<()> {
    need_coordinator(r)?;
    if s.blinding.coordinator_blind && s.status != StudyStatus::Locked {
        return Err(ApiError::forbidden(
            "the study is blinded: answers and results are available once it is locked",
        ));
    }
    Ok(())
}

fn summary(s: &Study, role: &Role) -> Value {
    json!({
        "id": s.id,
        "title": s.title,
        "status": s.status,
        "project": if role.coordinator { json!(s.project) } else { Value::Null },
        "role": if role.coordinator { "coordinator" } else { "reader" },
        "arms": s.arms.len(),
        "cases": s.cases.len(),
        "readers": if role.coordinator { s.readers.len() } else { 0 },
    })
}

#[utoipa::path(
    get,
    path = "/api/v1/studies",
    tag = "studies",
    summary = "The reader studies you run or read in",
    responses((status = 200, body = Vec<serde_json::Value>), (status = 401, description = "Not signed in", body = ErrorBody))
)]
pub(crate) async fn list(State(st): St, c: Caller) -> ApiResult<Json<Vec<Value>>> {
    Ok(Json(studies_for(&st, &c.user).await?))
}

/// The studies `user` reads or coordinates, as `GET /api/v1/studies`
/// lists them.
pub(crate) async fn studies_for(st: &Server, user: &crate::db::User) -> ApiResult<Vec<Value>> {
    let mut out = Vec::new();
    for s in st.db.studies().await? {
        if let Ok((s, role)) = load(st, user, &s.id).await {
            out.push(summary(&s, &role));
        }
    }
    Ok(out)
}

#[utoipa::path(
    post,
    path = "/api/v1/projects/{p}/studies",
    tag = "studies",
    summary = "Make a draft reader study in a project",
    params(("p" = String, Path, description = "Project id")),
    request_body = Study,
    responses((status = 200, body = Study), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn create(
    State(st): St,
    c: Caller,
    UrlPath(p): UrlPath<String>,
    Json(mut s): Json<Study>,
) -> ApiResult<Json<Study>> {
    let (_, access, _) = st.visible(&c.user, &p).await?;
    access
        .check(Action::Organise)
        .map_err(ApiError::forbidden)?;
    s.id = format!(
        "st-{}",
        crate::auth::new_token()?.replace(['-', '_'], "x")[..12].to_owned()
    );
    s.project = p.clone();
    s.coordinator = c.user.login.clone();
    s.status = StudyStatus::Draft;
    s.created = db::now();
    s.opened = None;
    s.normalise();
    st.db.save_study(&s).await?;
    st.audit(
        &c.user,
        "study_create",
        Some(&p),
        Some(&s.id),
        json!({"title": s.title}),
    )
    .await;
    Ok(Json(s))
}

#[utoipa::path(
    get,
    path = "/api/v1/studies/{id}",
    tag = "studies",
    summary = "A study: its definition, and your role in it",
    params(("id" = String, Path, description = "Study id")),
    responses((status = 200, body = serde_json::Value), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn get_study(
    State(st): St,
    c: Caller,
    UrlPath(id): UrlPath<String>,
) -> ApiResult<Json<Value>> {
    let (s, role) = load(&st, &c.user, &id).await?;
    if role.coordinator {
        let mut v = serde_json::to_value(&s).map_err(ApiError::internal)?;
        v["role"] = json!("coordinator");
        v["reader"] = json!(role.reader);
        return Ok(Json(v));
    }
    Ok(Json(s.reader_view()))
}

/// Replace a draft's definition.
#[utoipa::path(
    put,
    path = "/api/v1/studies/{id}",
    tag = "studies",
    summary = "Replace a draft study's definition",
    params(("id" = String, Path, description = "Study id")),
    request_body = Study,
    responses((status = 200, body = Study), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn update(
    State(st): St,
    c: Caller,
    UrlPath(id): UrlPath<String>,
    Json(mut new): Json<Study>,
) -> ApiResult<Json<Study>> {
    let (s, role) = load(&st, &c.user, &id).await?;
    need_coordinator(&role)?;
    if s.status != StudyStatus::Draft {
        return Err(ApiError::bad(
            "the study is open: its case list, form and arms are frozen",
        ));
    }
    new.id = s.id.clone();
    new.project = s.project.clone();
    new.coordinator = s.coordinator.clone();
    new.status = StudyStatus::Draft;
    new.created = s.created.clone();
    if new.design.seed.is_empty() {
        new.design.seed = s.design.seed.clone();
    }
    new.normalise();
    st.db.save_study(&new).await?;
    st.audit(
        &c.user,
        "study_update",
        Some(&s.project),
        Some(&id),
        json!({}),
    )
    .await;
    Ok(Json(new))
}

#[utoipa::path(
    delete,
    path = "/api/v1/studies/{id}",
    tag = "studies",
    summary = "Delete a draft study",
    params(("id" = String, Path, description = "Study id")),
    responses((status = 204, description = "Done"), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn delete(
    State(st): St,
    c: Caller,
    UrlPath(id): UrlPath<String>,
) -> ApiResult<StatusCode> {
    let (s, role) = load(&st, &c.user, &id).await?;
    need_coordinator(&role)?;
    if s.status != StudyStatus::Draft {
        return Err(ApiError::bad(
            "only a draft study can be deleted; lock it instead",
        ));
    }
    st.db.delete_study(&id).await?;
    st.audit(
        &c.user,
        "study_delete",
        Some(&s.project),
        Some(&id),
        json!({}),
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}

/// Validate, check every case's slide is in the project, and open.
#[utoipa::path(
    post,
    path = "/api/v1/studies/{id}/open",
    tag = "studies",
    summary = "Check a draft and open it for reading",
    params(("id" = String, Path, description = "Study id")),
    responses((status = 200, body = Study), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn open(
    State(st): St,
    c: Caller,
    UrlPath(id): UrlPath<String>,
) -> ApiResult<Json<Study>> {
    let (mut s, role) = load(&st, &c.user, &id).await?;
    need_coordinator(&role)?;
    if s.status != StudyStatus::Draft {
        return Err(ApiError::bad("the study is already open"));
    }
    s.validate().map_err(ApiError::bad)?;
    let row = st
        .db
        .project(&s.project)
        .await?
        .ok_or_else(|| ApiError::bad("the study's project no longer exists"))?;
    let h = st.handle(&row, &row.owner).await?;
    for case in &s.cases {
        h.store
            .get_slide(&p_id(&h), &case.slide)
            .await
            .map_err(|_| {
                ApiError::bad(format!(
                    "case {}: slide {} is not in the project",
                    case.id, case.slide
                ))
            })?;
    }
    for r in &s.readers {
        st.db
            .user_by_login(r)
            .await
            .map_err(|_| ApiError::bad(format!("reader {r} has no account on this server")))?;
    }
    s.status = StudyStatus::Open;
    s.opened = Some(db::now());
    st.db.save_study(&s).await?;
    st.audit(
        &c.user,
        "study_open",
        Some(&s.project),
        Some(&id),
        json!({"protocol": s, "cases": s.cases.len(), "readers": s.readers}),
    )
    .await;
    Ok(Json(s))
}

#[utoipa::path(
    post,
    path = "/api/v1/studies/{id}/lock",
    tag = "studies",
    summary = "Close a study to further reads",
    params(("id" = String, Path, description = "Study id")),
    responses((status = 200, body = Study), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn lock(
    State(st): St,
    c: Caller,
    UrlPath(id): UrlPath<String>,
) -> ApiResult<Json<Study>> {
    let (mut s, role) = load(&st, &c.user, &id).await?;
    need_coordinator(&role)?;
    if s.status != StudyStatus::Open {
        return Err(ApiError::bad("only an open study can be locked"));
    }
    s.status = StudyStatus::Locked;
    st.db.save_study(&s).await?;
    st.audit(
        &c.user,
        "study_lock",
        Some(&s.project),
        Some(&id),
        json!({}),
    )
    .await;
    Ok(Json(s))
}

/// The caller's reads in order, with status and when each may start.
#[utoipa::path(
    get,
    path = "/api/v1/studies/{id}/worklist",
    tag = "studies",
    summary = "Your reads in order, with status and when each may start",
    params(("id" = String, Path, description = "Study id")),
    responses((status = 200, body = serde_json::Value), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn worklist(
    State(st): St,
    c: Caller,
    UrlPath(id): UrlPath<String>,
) -> ApiResult<Json<Value>> {
    let (s, role) = load(&st, &c.user, &id).await?;
    need_reader(&role)?;
    let me = &c.user.login;
    let mine: Vec<_> = st
        .db
        .study_read_summaries(&id)
        .await?
        .into_iter()
        .filter(|r| &r.reader == me)
        .collect();
    let items: Vec<Value> = s
        .worklist(me)
        .into_iter()
        .map(|(arm, case)| {
            let r = mine.iter().find(|r| r.arm == arm && r.case == case);
            let mode = s.arm(&arm).map(|a| a.mode).unwrap_or_default();
            json!({
                "arm": arm,
                "mode": mode,
                "case": case,
                "training": s.case(&case).is_some_and(|c| c.training),
                "status": r.map_or("not_started", |r| match r.status {
                    ReadStatus::Draft => "draft",
                    ReadStatus::Submitted => "submitted",
                }),
                "available_after": s.washout_until(&mine, me, &arm, &case).map(patina_core::time::rfc3339),
            })
        })
        .collect();
    let done = items.iter().filter(|i| i["status"] == "submitted").count();
    Ok(Json(
        json!({"study": id, "reader": me, "done": done, "total": items.len(), "items": items}),
    ))
}

fn check_item(s: &Study, me: &str, arm: &str, case: &str) -> ApiResult<Mode> {
    if !s.worklist(me).iter().any(|(a, c)| a == arm && c == case) {
        return Err(ApiError::not_found(format!(
            "no case {case} in arm {arm} for you"
        )));
    }
    Ok(s.arm(arm).map(|a| a.mode).unwrap_or_default())
}

/// The caller's read of a case (an empty draft if not started).
#[utoipa::path(
    get,
    path = "/api/v1/studies/{id}/reads/{arm}/{case}",
    tag = "studies",
    summary = "Your read of a case (an empty draft if not started)",
    params(("id" = String, Path, description = "Study id"), ("arm" = String, Path, description = "Study arm"), ("case" = String, Path, description = "Case id")),
    responses((status = 200, body = Read), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn get_read(
    State(st): St,
    c: Caller,
    UrlPath((id, arm, case)): UrlPath<(String, String, String)>,
) -> ApiResult<Json<Read>> {
    let (s, role) = load(&st, &c.user, &id).await?;
    need_reader(&role)?;
    check_item(&s, &c.user.login, &arm, &case)?;
    let r = st
        .db
        .study_read(&id, &c.user.login, &arm, &case, false)
        .await?
        .unwrap_or_else(|| Read {
            reader: c.user.login.clone(),
            arm,
            case,
            ..Default::default()
        });
    Ok(Json(r))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct SaveRead {
    #[serde(default)]
    answers: Map<String, Value>,
    #[serde(default)]
    seconds: f64,
    #[serde(default)]
    trail: Vec<TrailStep>,
    #[serde(default)]
    events: Vec<ReadEvent>,
    /// Submit (or, in a second-read arm, lock the first answers) after
    /// saving.
    #[serde(default)]
    submit: bool,
}

/// Save a read; with `submit`, lock it. In a second-read arm the first
/// submit locks the first answers and reveals the AI; the second submits.
/// A change to a submitted read becomes a new, audited revision.
#[utoipa::path(
    put,
    path = "/api/v1/studies/{id}/reads/{arm}/{case}",
    tag = "studies",
    summary = "Save your read of a case; with submit, lock it",
    params(("id" = String, Path, description = "Study id"), ("arm" = String, Path, description = "Study arm"), ("case" = String, Path, description = "Case id")),
    request_body = SaveRead,
    responses((status = 200, body = serde_json::Value), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn save_read(
    State(st): St,
    c: Caller,
    UrlPath((id, arm, case)): UrlPath<(String, String, String)>,
    Json(b): Json<SaveRead>,
) -> ApiResult<Json<Value>> {
    let (s, role) = load(&st, &c.user, &id).await?;
    need_reader(&role)?;
    if s.status != StudyStatus::Open {
        return Err(ApiError::forbidden("the study is locked: no more reads"));
    }
    let me = c.user.login.clone();
    let mode = check_item(&s, &me, &arm, &case)?;
    let mine = st.db.study_read_summaries(&id).await?;
    if let Some(t) = s.washout_until(&mine, &me, &arm, &case) {
        return Err(ApiError::forbidden(format!(
            "washout: this case opens for you in this arm on {}",
            patina_core::time::rfc3339(t)
        )));
    }
    let mut r = st
        .db
        .study_read(&id, &me, &arm, &case, false)
        .await?
        .unwrap_or_else(|| Read {
            reader: me.clone(),
            arm: arm.clone(),
            case: case.clone(),
            started: db::now(),
            ..Default::default()
        });
    let was_submitted = r.status == ReadStatus::Submitted;
    let mut answers = b.answers;
    derive_answers(&s.form, &mut answers);
    let changed = answers != r.answers;
    r.answers = answers;
    r.seconds = r.seconds.max(b.seconds);
    r.trail.extend(b.trail);
    r.events.extend(b.events);
    r.check(&s.form, b.submit).map_err(ApiError::bad)?;
    let mut stage = "saved";
    if was_submitted {
        if changed {
            r.revision += 1;
            stage = "revised";
        }
    } else if b.submit {
        if mode == Mode::SecondRead && r.first_answers.is_none() {
            r.first_answers = Some(r.answers.clone());
            r.events.push(ReadEvent {
                t: r.seconds,
                kind: "ai_revealed".into(),
                detail: json!({"model": s.ai.as_ref().map(|m| &m.model)}),
            });
            stage = "first_answers_locked";
        } else {
            r.status = ReadStatus::Submitted;
            r.submitted = Some(db::now());
            stage = "submitted";
        }
    }
    st.db.put_study_read(&id, &r).await?;
    if stage != "saved" {
        st.audit(
            &c.user,
            &format!("study_read_{stage}"),
            Some(&s.project),
            Some(&id),
            json!({"arm": arm, "case": case, "revision": r.revision}),
        )
        .await;
    }
    Ok(Json(json!({
        "stage": stage,
        "status": r.status,
        "revision": r.revision,
        "first_answers_locked": r.first_answers.is_some(),
        "ai_available": mode.ai_visible(r.first_answers.is_some()),
    })))
}

/// The AI output for a case, when the arm's mode allows it now.
#[utoipa::path(
    get,
    path = "/api/v1/studies/{id}/reads/{arm}/{case}/ai",
    tag = "studies",
    summary = "The AI output for a case, when the arm's mode allows it now",
    params(("id" = String, Path, description = "Study id"), ("arm" = String, Path, description = "Study arm"), ("case" = String, Path, description = "Case id")),
    responses((status = 200, body = serde_json::Value), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn ai_output(
    State(st): St,
    c: Caller,
    UrlPath((id, arm, case)): UrlPath<(String, String, String)>,
) -> ApiResult<Json<Value>> {
    let (s, role) = load(&st, &c.user, &id).await?;
    need_reader(&role)?;
    let mode = check_item(&s, &c.user.login, &arm, &case)?;
    let locked = st
        .db
        .study_read(&id, &c.user.login, &arm, &case, false)
        .await?
        .is_some_and(|r| r.first_answers.is_some() || r.status == ReadStatus::Submitted);
    if !mode.ai_visible(locked) {
        return Err(ApiError::forbidden(match mode {
            Mode::SecondRead => "submit your first answers to see the AI output",
            _ => "this arm is read without AI",
        }));
    }
    let model = s.ai.clone().unwrap_or_default();
    let seeded = s.case(&case).is_some_and(|c| c.seeded_ai_error);
    let read = match seeded {
        true => {
            st.db
                .study_read(&id, &model.reader(), &ai_arm(&s), &case, true)
                .await?
        }
        false => None,
    }
    .or(st
        .db
        .study_read(&id, &model.reader(), &ai_arm(&s), &case, false)
        .await?)
    .ok_or_else(|| ApiError::not_found("no AI output for this case yet"))?;
    st.audit(
        &c.user,
        "study_ai_shown",
        Some(&s.project),
        Some(&id),
        json!({"arm": arm, "case": case, "model": model.model, "version": read.model_version}),
    )
    .await;
    // The reader sees the model's answers, not whether this case is seeded.
    Ok(Json(json!({
        "model": model.model,
        "version": model.version,
        "answers": read.answers,
    })))
}

fn ai_arm(s: &Study) -> String {
    s.arms
        .iter()
        .find(|a| a.mode == Mode::AiReader)
        .map_or_else(|| "ai".to_owned(), |a| a.id.clone())
}

// ---- coordinator: reference and AI reads ----

#[derive(Deserialize)]
pub(crate) struct Answers {
    answers: Map<String, Value>,
}

#[utoipa::path(
    put,
    path = "/api/v1/studies/{id}/reference/{case}",
    tag = "studies",
    summary = "Set a case's reference answers",
    params(("id" = String, Path, description = "Study id"), ("case" = String, Path, description = "Case id")),
    request_body = serde_json::Value,
    responses((status = 200, body = Read), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn set_reference(
    State(st): St,
    c: Caller,
    UrlPath((id, case)): UrlPath<(String, String)>,
    Json(b): Json<Answers>,
) -> ApiResult<Json<Read>> {
    let (s, role) = load(&st, &c.user, &id).await?;
    need_coordinator(&role)?;
    s.case(&case)
        .ok_or_else(|| ApiError::not_found(format!("case {case}")))?;
    let mut answers = b.answers;
    derive_answers(&s.form, &mut answers);
    let prev = st
        .db
        .study_read(&id, REFERENCE, REFERENCE, &case, false)
        .await?;
    let r = Read {
        reader: REFERENCE.into(),
        arm: REFERENCE.into(),
        case: case.clone(),
        answers,
        status: ReadStatus::Submitted,
        started: db::now(),
        submitted: Some(db::now()),
        revision: prev.map_or(0, |p| p.revision + 1),
        ..Default::default()
    };
    r.check(&s.form, false).map_err(ApiError::bad)?;
    st.db.put_study_read(&id, &r).await?;
    st.audit(
        &c.user,
        "study_reference_set",
        Some(&s.project),
        Some(&id),
        json!({"case": case}),
    )
    .await;
    Ok(Json(r))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct AiRead {
    case: String,
    answers: Map<String, Value>,
    #[serde(default)]
    seeded: bool,
}

/// Store an AI model's read of a case, as computed elsewhere. `seeded`
/// marks the deliberately wrong read shown on seeded cases.
#[utoipa::path(
    post,
    path = "/api/v1/studies/{id}/ai-reads",
    tag = "studies",
    summary = "Store an AI model's read of a case, computed elsewhere",
    params(("id" = String, Path, description = "Study id")),
    request_body = AiRead,
    responses((status = 200, body = serde_json::Value), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn put_ai_read(
    State(st): St,
    c: Caller,
    UrlPath(id): UrlPath<String>,
    Json(b): Json<AiRead>,
) -> ApiResult<Json<Value>> {
    let (s, role) = load(&st, &c.user, &id).await?;
    need_coordinator(&role)?;
    let model =
        s.ai.clone()
            .ok_or_else(|| ApiError::bad("the study has no AI model"))?;
    s.case(&b.case)
        .ok_or_else(|| ApiError::not_found(format!("case {}", b.case)))?;
    let mut answers = b.answers;
    derive_answers(&s.form, &mut answers);
    let r = Read {
        reader: model.reader(),
        arm: ai_arm(&s),
        case: b.case.clone(),
        answers,
        status: ReadStatus::Submitted,
        started: db::now(),
        submitted: Some(db::now()),
        model_version: Some(model.version.clone()),
        seeded: b.seeded,
        ..Default::default()
    };
    r.check(&s.form, false).map_err(ApiError::bad)?;
    st.db.put_study_read(&id, &r).await?;
    st.audit(
        &c.user,
        "study_ai_read",
        Some(&s.project),
        Some(&id),
        json!({"case": b.case, "seeded": b.seeded, "model": model.model, "version": model.version}),
    )
    .await;
    Ok(Json(json!({"case": b.case, "seeded": b.seeded})))
}

/// AI reads for every case from the detections stored on the project's
/// slides (cells with the gating's positivity calls).
#[utoipa::path(
    post,
    path = "/api/v1/studies/{id}/ai-reads/from-detections",
    tag = "studies",
    summary = "Make AI reads for every case from the detections stored on its slides",
    params(("id" = String, Path, description = "Study id")),
    responses((status = 200, body = serde_json::Value), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn ai_from_detections(
    State(st): St,
    c: Caller,
    UrlPath(id): UrlPath<String>,
) -> ApiResult<Json<Value>> {
    let (s, role) = load(&st, &c.user, &id).await?;
    need_coordinator(&role)?;
    let model: AiModel =
        s.ai.clone()
            .ok_or_else(|| ApiError::bad("the study has no AI model"))?;
    let row = st
        .db
        .project(&s.project)
        .await?
        .ok_or_else(|| ApiError::bad("the study's project no longer exists"))?;
    let h = st.handle(&row, &row.owner).await?;
    let (mut done, mut missing) = (Vec::new(), Vec::new());
    for case in &s.cases {
        let Some(blob) = h.store.load_detections(&p_id(&h), &case.slide).await? else {
            missing.push(case.id.clone());
            continue;
        };
        let dets = Detections::decode(&blob).map_err(ApiError::internal)?;
        let r = ai_read_from_detections(&s, case, &dets, &model).map_err(ApiError::bad)?;
        st.db.put_study_read(&id, &r).await?;
        done.push(case.id.clone());
    }
    st.audit(
        &c.user,
        "study_ai_reads",
        Some(&s.project),
        Some(&id),
        json!({"model": model.model, "version": model.version, "cases": done, "missing": missing}),
    )
    .await;
    Ok(Json(json!({"cases": done, "missing_detections": missing})))
}

// ---- coordinator: progress, results, exports ----

#[utoipa::path(
    get,
    path = "/api/v1/studies/{id}/progress",
    tag = "studies",
    summary = "How far each reader has got",
    params(("id" = String, Path, description = "Study id")),
    responses((status = 200, body = serde_json::Value), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn get_progress(
    State(st): St,
    c: Caller,
    UrlPath(id): UrlPath<String>,
) -> ApiResult<Json<Value>> {
    let (s, role) = load(&st, &c.user, &id).await?;
    need_coordinator(&role)?;
    Ok(Json(progress(&s, &st.db.study_read_summaries(&id).await?)))
}

#[derive(Deserialize)]
pub(crate) struct ResultsQuery {
    #[serde(default = "default_reps")]
    reps: usize,
    #[serde(default = "default_adjudicate")]
    adjudicate_above: f64,
}

fn default_reps() -> usize {
    1000
}
fn default_adjudicate() -> f64 {
    0.25
}

#[utoipa::path(
    get,
    path = "/api/v1/studies/{id}/results",
    tag = "studies",
    summary = "Agreement and accuracy results (unblinded roles only)",
    params(("id" = String, Path, description = "Study id"), ("reps" = Option<usize>, Query, description = "Bootstrap repetitions"), ("adjudicate_above" = Option<f64>, Query, description = "Flag cases whose readers disagree more than this")),
    responses((status = 200, body = serde_json::Value), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn get_results(
    State(st): St,
    c: Caller,
    UrlPath(id): UrlPath<String>,
    Query(q): Query<ResultsQuery>,
) -> ApiResult<Json<Value>> {
    let (s, role) = load(&st, &c.user, &id).await?;
    need_unblinded(&s, &role)?;
    let reads = st.db.study_reads(&id).await?;
    let reps = q.reps.min(10_000);
    let out = tokio::task::spawn_blocking(move || results(&s, &reads, reps, q.adjudicate_above))
        .await
        .map_err(ApiError::internal)?;
    Ok(Json(out))
}

#[derive(Deserialize)]
pub(crate) struct ExportQuery {
    question: Option<String>,
    /// Comma-separated answers counted as positive (iMRMC truth).
    positive: Option<String>,
    threshold: Option<f64>,
}

#[utoipa::path(
    get,
    path = "/api/v1/studies/{id}/export/{kind}",
    tag = "studies",
    summary = "Export reads, shapes, the protocol, iMRMC input or the audit log",
    params(("id" = String, Path, description = "Study id"), ("kind" = String, Path, description = "reads.csv, shapes.geojson, protocol.json, imrmc.txt or audit.json"), ("question" = Option<String>, Query, description = "For imrmc.txt: the question"), ("positive" = Option<String>, Query, description = "For imrmc.txt: comma-separated answers counted as positive"), ("threshold" = Option<f64>, Query, description = "For imrmc.txt: a numeric answer at or above this is positive")),
    responses((status = 200, description = "The file", content_type = "text/plain"), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn export(
    State(st): St,
    c: Caller,
    UrlPath((id, kind)): UrlPath<(String, String)>,
    Query(q): Query<ExportQuery>,
) -> ApiResult<Response> {
    let (s, role) = load(&st, &c.user, &id).await?;
    need_unblinded(&s, &role)?;
    let reads = st.db.study_reads(&id).await?;
    let (mime, body) = match kind.as_str() {
        "reads.csv" => ("text/csv; charset=utf-8", reads_csv(&s, &reads)),
        "shapes.geojson" => (
            "application/geo+json",
            shapes_geojson(&s, &reads).to_string(),
        ),
        "protocol.json" => (
            "application/json",
            serde_json::to_string_pretty(&s).map_err(ApiError::internal)?,
        ),
        "imrmc.txt" => {
            let question = q
                .question
                .ok_or_else(|| ApiError::bad("say which question (?question=...)"))?;
            let truth = Truth {
                positive: q
                    .positive
                    .map(|p| {
                        p.split(',')
                            .map(|x| x.trim().to_owned())
                            .filter(|x| !x.is_empty())
                            .collect()
                    })
                    .unwrap_or_default(),
                threshold: q.threshold,
            };
            (
                "text/plain; charset=utf-8",
                imrmc(&s, &reads, &question, &truth).map_err(ApiError::bad)?,
            )
        }
        "audit.json" => {
            let log: Vec<_> = st
                .db
                .audit_log(Some(&s.project), None, 100_000)
                .await?
                .into_iter()
                .filter(|e| e.target.as_deref() == Some(id.as_str()))
                .collect();
            (
                "application/json",
                serde_json::to_string_pretty(&log).map_err(ApiError::internal)?,
            )
        }
        other => {
            return Err(ApiError::not_found(format!(
                "no export {other:?}: try reads.csv, shapes.geojson, imrmc.txt, protocol.json or audit.json"
            )));
        }
    };
    st.audit(
        &c.user,
        "study_export",
        Some(&s.project),
        Some(&id),
        json!({"kind": kind}),
    )
    .await;
    Ok(([(header::CONTENT_TYPE, mime)], body).into_response())
}

// ---- case pixels, blinded ----

async fn case_source(
    st: &Server,
    c: &Caller,
    id: &str,
    case: &str,
) -> ApiResult<(Study, String, Arc<dyn TileSource>)> {
    let (s, _) = load(st, &c.user, id).await?;
    let slide = s
        .case(case)
        .ok_or_else(|| ApiError::not_found(format!("case {case}")))?
        .slide
        .clone();
    let row = st
        .db
        .project(&s.project)
        .await?
        .ok_or_else(|| ApiError::not_found("the study's project"))?;
    let h = st.handle(&row, &row.owner).await?;
    let uri = h.store.get_slide(&p_id(&h), &slide).await?.uri;
    let sources = st.sources.clone();
    let key = uri.clone();
    let source = tokio::task::spawn_blocking(move || -> ApiResult<Arc<dyn TileSource>> {
        if let Some(s) = sources.get(&uri) {
            return Ok(s);
        }
        let s = open_uri(&uri)?;
        sources.insert(uri, s.clone());
        Ok(s)
    })
    .await
    .map_err(ApiError::internal)??;
    Ok((s, key, source))
}

/// What a reader may know about a case's slide.
pub fn blinded_info(s: &Study, case: &str, info: &SlideInfo) -> SlideInfo {
    let mut i = info.clone();
    if s.blinding.hide_slide_names {
        i.name = case.to_owned();
        i.vendor = None;
    }
    if s.blinding.hide_label_images {
        i.associated.retain(|a| a == "thumbnail");
    }
    i
}

#[utoipa::path(
    get,
    path = "/api/v1/studies/{id}/slides/{case}/info",
    tag = "studies",
    summary = "A case's slide info, without revealing the slide's identity",
    params(("id" = String, Path, description = "Study id"), ("case" = String, Path, description = "Case id")),
    responses((status = 200, body = SlideInfo), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn case_info(
    State(st): St,
    c: Caller,
    UrlPath((id, case)): UrlPath<(String, String)>,
) -> ApiResult<Json<SlideInfo>> {
    let (s, _, source) = case_source(&st, &c, &id, &case).await?;
    Ok(Json(blinded_info(&s, &case, source.info())))
}

#[utoipa::path(
    get,
    path = "/api/v1/studies/{id}/slides/{case}/tiles/{level}/{col}/{row}",
    tag = "studies",
    summary = "A tile of a case's slide",
    params(("id" = String, Path, description = "Study id"), ("case" = String, Path, description = "Case id"), ("level" = u32, Path, description = "Pyramid level (0 is full resolution)"), ("col" = u64, Path, description = "Tile column"), ("row" = u64, Path, description = "Tile row")),
    responses((status = 200, description = "The tile image", content_type = "image/jpeg"), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn case_tile(
    State(st): St,
    c: Caller,
    UrlPath((id, case, level, col, row)): UrlPath<(String, String, u32, u64, u64)>,
) -> ApiResult<Response> {
    let (_, uri, source) = case_source(&st, &c, &id, &case).await?;
    let key = (uri, level, col, row);
    if let Some(t) = st.tiles.get(&key) {
        return Ok(pixels::image_response(t.0, t.1.clone()));
    }
    let tk = TileKey::new(level, col, row);
    let (mime, bytes) = tokio::task::spawn_blocking(move || {
        let t = pixels::pollster_block_on(source.tile(tk))?;
        pixels::encode(t, true)
    })
    .await
    .map_err(ApiError::internal)??;
    st.tiles.insert(key, Arc::new((mime, bytes.clone())));
    Ok(pixels::image_response(mime, bytes))
}

#[utoipa::path(
    get,
    path = "/api/v1/studies/{id}/slides/{case}/associated/{name}",
    tag = "studies",
    summary = "An associated image of a case's slide",
    params(("id" = String, Path, description = "Study id"), ("case" = String, Path, description = "Case id"), ("name" = String, Path, description = "Associated image name, such as label or macro")),
    responses((status = 200, description = "The image", content_type = "image/png"), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn case_associated(
    State(st): St,
    c: Caller,
    UrlPath((id, case, name)): UrlPath<(String, String, String)>,
) -> ApiResult<Response> {
    let (s, _, source) = case_source(&st, &c, &id, &case).await?;
    if !blinded_info(&s, &case, source.info())
        .associated
        .contains(&name)
    {
        return Err(PatinaError::NotFound(format!("associated image {name}")).into());
    }
    let (mime, bytes) = tokio::task::spawn_blocking(move || {
        let t = pixels::pollster_block_on(source.associated(&name))?;
        pixels::encode(t, false)
    })
    .await
    .map_err(ApiError::internal)??;
    Ok(pixels::image_response(mime, bytes))
}

/// The `/api/v1/studies` routes.
pub fn routes(server: Arc<Server>) -> Router {
    let study = "/api/v1/studies/{id}";
    let read = "/api/v1/studies/{id}/reads/{arm}/{case}";
    // Under `slides/` so `patina-remote`'s `HttpSource` opens it as a slide.
    let case = "/api/v1/studies/{id}/slides/{case}";
    Router::new()
        .route("/api/v1/studies", get(list))
        .route("/api/v1/projects/{p}/studies", post(create))
        .route(study, get(get_study).put(update).delete(delete))
        .route(&format!("{study}/open"), post(open))
        .route(&format!("{study}/lock"), post(lock))
        .route(&format!("{study}/worklist"), get(worklist))
        .route(read, get(get_read).put(save_read))
        .route(&format!("{read}/ai"), get(ai_output))
        .route(&format!("{study}/reference/{{case}}"), put(set_reference))
        .route(&format!("{study}/ai-reads"), post(put_ai_read))
        .route(
            &format!("{study}/ai-reads/from-detections"),
            post(ai_from_detections),
        )
        .route(&format!("{study}/progress"), get(get_progress))
        .route(&format!("{study}/results"), get(get_results))
        .route(&format!("{study}/export/{{kind}}"), get(export))
        .route(&format!("{case}/info"), get(case_info))
        .route(
            &format!("{case}/tiles/{{level}}/{{col}}/{{row}}"),
            get(case_tile),
        )
        .route(&format!("{case}/associated/{{name}}"), get(case_associated))
        .with_state(server)
}
