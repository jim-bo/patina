//! Review queues on the server: the same queue the desktop viewer's review
//! panel works through ([`patina_core::review`]), as routes an agent or a
//! script can drive without a viewer, and so over remote MCP.
//!
//! - `GET  /api/v1/projects/{p}/review?tag=` the queue: counts, every slide
//!   in order with its decision, and the next undecided slide;
//! - `POST .../review/start` fix the queue order (resuming keeps it);
//! - `POST .../review/decide` record a decision on a queue slide;
//! - `GET  .../review/export?tag=` the decisions as CSV and the `Redact`
//!   regions as one GeoJSON FeatureCollection;
//! - `POST .../review/candidates` replace queue slides' `Candidate` boxes
//!   with regions a detector flagged;
//! - `GET  .../review/sheet?slide=` one slide's PHI decision sheet
//!   ([`patina_core::review_sheet`]);
//! - `GET  .../review/values?slide=` the real values of its metadata
//!   fields, for the person reviewing (audited; not an MCP tool);
//! - `POST .../review/answer` answer one item on it;
//! - `POST .../review/suggest` an agent's suggested answers, which the
//!   person reviewing accepts or overrules (never answers themselves);
//! - `POST .../review/sign-off` sign the slide off, setting its PHI status;
//! - `POST .../review/sign-off-clean` sign off, in one go, the named slides
//!   whose check found nothing (a person's step, refused to agents);
//! - `POST .../review/approve-case` take the suggestions standing on a
//!   case's slides and sign every one off, or none (a person's step,
//!   refused to agents);
//! - `POST .../review/second-check` confirm someone else's sign-off, or send
//!   the slide back to them with a note;
//! - `POST .../review/withdraw` withdraw a sign-off, with the reason (a
//!   person's step, refused to agents).
//!
//! Decisions and order are slide key-value pairs from the source `review`,
//! so a review started here can be finished in the desktop viewer, and the
//! other way round. Every change goes through the server's permission
//! checks (deciding and importing need the right to annotate; replacing
//! someone else's candidate boxes needs the right to edit others'
//! annotations), the annotation history and the audit log.

use crate::error::ErrorBody;
use std::collections::BTreeMap;
use std::sync::Arc;

use axum::extract::{Path as UrlPath, Query, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use patina_core::Action;
use patina_core::case_approval as approval;
use patina_core::project::{Slide, SlideFilter, SlideQuery};
use patina_core::review::{
    self as rv, DEFAULT_TAG, Decision, KEY_AT, KEY_BY, KEY_NOTE, KEY_ORDER, SOURCE,
};
use patina_core::review_sheet as sheet;
use patina_core::review_triage;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::annotations;
use crate::db;
use crate::error::{ApiError, ApiResult};
use crate::server::{Caller, Handle, Server, St, p_id, slide_url};

/// Most slides one `review/candidates` call may change.
pub const CANDIDATES_MAX: usize = 200;
/// Most slides one `review/sign-off-clean` call may sign off.
pub const CLEAN_MAX: usize = 1000;

#[derive(Deserialize, Default)]
pub(crate) struct TagQuery {
    tag: Option<String>,
}

fn tag_or_default(tag: Option<String>) -> String {
    tag.filter(|t| !t.is_empty())
        .unwrap_or_else(|| DEFAULT_TAG.to_owned())
}

/// Refuses an agent what only a person does in a PHI review.
fn person_only(headers: &axum::http::HeaderMap, what: &str) -> ApiResult<()> {
    if headers.contains_key(crate::server::AGENT_HEADER) {
        return Err(ApiError::forbidden(format!(
            "{what} is a person's step; an agent may suggest answers (suggest_answers)"
        )));
    }
    Ok(())
}

/// The project's slides with `tag`, with their URIs pointing at this server
/// (file paths stay private).
async fn tagged(h: &Handle, project: &str, tag: &str) -> ApiResult<Vec<Slide>> {
    let q = SlideQuery {
        filter: SlideFilter {
            tags: vec![tag.to_owned()],
            ..Default::default()
        },
        ..Default::default()
    };
    let mut v = h.store.query_slides(&p_id(h), &q).await?;
    for s in &mut v {
        s.uri = slide_url(project, &s.id);
    }
    Ok(v)
}

/// The queue as the status route returns it.
fn status(tag: &str, slides: &[Slide]) -> Value {
    let q = rv::queue(slides, tag);
    let (counts, decided) = rv::counts(&q);
    let next = rv::next_undecided(&q, None)
        .map(|i| json!({ "position": i + 1, "id": q[i].id, "name": q[i].name }));
    let list: Vec<Value> = q
        .iter()
        .enumerate()
        .map(|(i, s)| {
            json!({
                "position": i + 1,
                "id": s.id,
                "name": s.name,
                "ordered": rv::order(s).is_some(),
                "decision": rv::decision(s).map(Decision::id),
                "note": rv::pair(s, KEY_NOTE),
                "decided_by": rv::pair(s, KEY_BY),
                "decided_at": rv::pair(s, KEY_AT),
            })
        })
        .collect();
    json!({
        "tag": tag,
        "total": q.len(),
        "decided": decided,
        "remaining": q.len() - decided,
        "counts": counts,
        "next": next,
        "slides": list,
    })
}

/// A queue slide by id or name.
fn find<'a>(slides: &'a [Slide], tag: &str, slide: &str) -> ApiResult<&'a Slide> {
    let mut hits = slides.iter().filter(|s| s.id == slide || s.name == slide);
    let s = hits
        .next()
        .ok_or_else(|| ApiError::not_found(format!("no slide {slide} is tagged {tag}")))?;
    if s.id != slide && hits.next().is_some() {
        return Err(ApiError::bad(format!(
            "several slides tagged {tag} are named {slide}; use the slide id"
        )));
    }
    Ok(s)
}

#[utoipa::path(
    get,
    path = "/api/v1/projects/{p}/review",
    tag = "review",
    summary = "The PHI review queue: its slides, their order and decisions",
    params(("p" = String, Path, description = "Project id"), ("tag" = Option<String>, Query, description = "The review tag (default phi-review)")),
    responses((status = 200, body = serde_json::Value), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn get_status(
    State(st): St,
    c: Caller,
    UrlPath(p): UrlPath<String>,
    Query(q): Query<TagQuery>,
) -> ApiResult<Json<Value>> {
    let tag = tag_or_default(q.tag);
    let (_, _, h) = st.visible(&c.user, &p).await?;
    Ok(Json(status(&tag, &tagged(&h, &p, &tag).await?)))
}

#[derive(Deserialize, Default, utoipa::ToSchema)]
#[schema(as = ReviewStart)]
pub(crate) struct StartBody {
    tag: Option<String>,
    #[serde(default)]
    reshuffle: bool,
}

/// Fix the queue order: slides with a place keep it, new ones follow by
/// name. Starting again resumes; `reshuffle` orders every slide afresh.
#[utoipa::path(
    post,
    path = "/api/v1/projects/{p}/review/start",
    tag = "review",
    summary = "Start (or resume) the review queue; reshuffle orders every slide afresh",
    params(("p" = String, Path, description = "Project id")),
    request_body = Option<StartBody>,
    responses((status = 200, body = serde_json::Value), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn start(
    State(st): St,
    c: Caller,
    UrlPath(p): UrlPath<String>,
    body: Option<Json<StartBody>>,
) -> ApiResult<Json<Value>> {
    let b = body.map(|b| b.0).unwrap_or_default();
    let tag = tag_or_default(b.tag);
    let (h, _g, _) = st.writable(&c.user, &p, Action::Annotate).await?;
    let slides = tagged(&h, &p, &tag).await?;
    if slides.is_empty() {
        return Err(ApiError::bad(format!(
            "no slides in the project are tagged {tag}"
        )));
    }
    let plan = rv::plan_order(&slides, b.reshuffle, |new| {
        new.sort_by(|a, b| a.name.cmp(&b.name).then(a.id.cmp(&b.id)));
    });
    for (id, want) in &plan {
        h.store
            .set_metadata(
                &p_id(&h),
                std::slice::from_ref(id),
                SOURCE,
                &[(KEY_ORDER.to_owned(), want.clone())],
            )
            .await?;
    }
    if !plan.is_empty() {
        st.audit(
            &c.user,
            "review_start",
            Some(&p),
            None,
            json!({ "tag": tag, "ordered": plan.len(), "reshuffle": b.reshuffle }),
        )
        .await;
    }
    Ok(Json(status(&tag, &tagged(&h, &p, &tag).await?)))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct DecideBody {
    slide: String,
    decision: String,
    note: Option<String>,
    tag: Option<String>,
}

/// Record a decision (with who and when) on one queue slide. Deciding again
/// replaces the earlier decision; the audit log keeps both.
#[utoipa::path(
    post,
    path = "/api/v1/projects/{p}/review/decide",
    tag = "review",
    summary = "Record a decision on one queue slide",
    params(("p" = String, Path, description = "Project id")),
    request_body = DecideBody,
    responses((status = 200, body = serde_json::Value), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn decide(
    State(st): St,
    c: Caller,
    UrlPath(p): UrlPath<String>,
    Json(b): Json<DecideBody>,
) -> ApiResult<Json<Value>> {
    let tag = tag_or_default(b.tag);
    let d = Decision::parse(&b.decision).ok_or_else(|| {
        ApiError::bad(format!(
            "decision is one of {}",
            Decision::ALL.map(Decision::id).join(", ")
        ))
    })?;
    let (h, _g, _) = st.writable(&c.user, &p, Action::Annotate).await?;
    let slides = tagged(&h, &p, &tag).await?;
    let s = find(&slides, &tag, &b.slide)?.clone();
    // Its name and time are the sign-off's once there is one.
    if rv::pair(&s, sheet::KEY_OUTCOME).is_some() {
        return Err(ApiError::bad(
            "this slide's PHI review is signed off; a second check can send it back",
        ));
    }
    let pairs = rv::decision_pairs(d, &c.user.login, Some(db::now()), b.note.clone());
    h.store
        .set_metadata(&p_id(&h), std::slice::from_ref(&s.id), SOURCE, &pairs)
        .await?;
    // A note from an earlier decision must not outlive a new one without.
    if b.note.is_none() && rv::pair(&s, KEY_NOTE).is_some() {
        h.store
            .remove_metadata(
                &p_id(&h),
                std::slice::from_ref(&s.id),
                Some(SOURCE),
                &[KEY_NOTE.to_owned()],
            )
            .await?;
    }
    st.audit(
        &c.user,
        "review_decide",
        Some(&p),
        Some(&s.id),
        json!({ "tag": tag, "decision": d.id(), "note": b.note }),
    )
    .await;
    let mut out = status(&tag, &tagged(&h, &p, &tag).await?);
    out["decided_slide"] = json!({ "id": s.id, "name": s.name, "decision": d.id() });
    Ok(Json(out))
}

/// The decisions as CSV and every `Redact` region on queue slides.
#[utoipa::path(
    get,
    path = "/api/v1/projects/{p}/review/export",
    tag = "review",
    summary = "The queue's decisions as CSV, and every Redact region",
    params(("p" = String, Path, description = "Project id"), ("tag" = Option<String>, Query, description = "The review tag (default phi-review)")),
    responses((status = 200, body = serde_json::Value), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn export(
    State(st): St,
    c: Caller,
    UrlPath(p): UrlPath<String>,
    Query(q): Query<TagQuery>,
) -> ApiResult<Json<Value>> {
    let tag = tag_or_default(q.tag);
    let (_, access, h) = st.visible(&c.user, &p).await?;
    let slides = tagged(&h, &p, &tag).await?;
    let queue = rv::queue(&slides, &tag);
    let mut features = Vec::new();
    for s in &queue {
        let saved = h.store.load_annotations(&p_id(&h), &s.id).await?;
        let sight = st.sight(&c.user, &access, &p, &s.id).await?;
        features.extend(rv::slide_redactions(s, &sight.split(saved.features).0));
    }
    Ok(Json(json!({
        "tag": tag,
        "slides": queue.len(),
        "csv": rv::decisions_csv(&queue),
        "redactions": { "type": "FeatureCollection", "features": features },
    })))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct CandidatesBody {
    /// Slide id or name to GeoJSON (a FeatureCollection, a Feature or a list
    /// of Features).
    slides: BTreeMap<String, Value>,
    tag: Option<String>,
}

/// Give each new candidate an id unique to this import, so a box a
/// reviewer kept from an earlier import never clashes with it.
fn with_ids(mut features: Vec<Value>, stamp: &str) -> Vec<Value> {
    for (i, f) in features.iter_mut().enumerate() {
        let has = f["id"].as_str().is_some_and(|s| !s.is_empty())
            || f["properties"]["id"]
                .as_str()
                .is_some_and(|s| !s.is_empty());
        if !has {
            f["id"] = json!(format!("candidate-{stamp}-{}", i + 1));
        }
    }
    features
}

/// Replace queue slides' `Candidate` boxes with new ones. Boxes a reviewer
/// reclassified are no longer candidates and stay, and so do locked ones
/// (`kept_locked` counts them). Each slide is saved as
/// a new annotation revision, as `save_annotations` would.
#[utoipa::path(
    post,
    path = "/api/v1/projects/{p}/review/candidates",
    tag = "review",
    summary = "Replace queue slides' Candidate boxes with new ones",
    params(("p" = String, Path, description = "Project id")),
    request_body = CandidatesBody,
    responses((status = 200, body = serde_json::Value), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn candidates(
    State(st): St,
    c: Caller,
    UrlPath(p): UrlPath<String>,
    Json(b): Json<CandidatesBody>,
) -> ApiResult<Json<Value>> {
    let tag = tag_or_default(b.tag);
    if b.slides.is_empty() {
        return Err(ApiError::bad("slides must name at least one slide"));
    }
    if b.slides.len() > CANDIDATES_MAX {
        return Err(ApiError::bad(format!(
            "at most {CANDIDATES_MAX} slides per call"
        )));
    }
    let (h, _g, access) = st.writable(&c.user, &p, Action::Annotate).await?;
    let slides = tagged(&h, &p, &tag).await?;
    let pid = p_id(&h);
    let now = db::now();
    // Random, so two imports in the same second never share ids.
    let stamp: String = crate::auth::new_token()?
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .take(10)
        .collect();
    let mut results = Vec::new();
    let (mut done, mut added, mut kept) = (0, 0, 0);
    for (key, geojson) in &b.slides {
        let one = async {
            let s = find(&slides, &tag, key)?;
            let new = rv::candidate_features(geojson).map_err(ApiError::bad)?;
            for f in &new {
                patina_core::geojson::from_feature(f).map_err(ApiError::bad)?;
            }
            let n = new.len();
            let saved = h.store.load_annotations(&pid, &s.id).await?;
            let locked = rv::locked_candidates(&saved.features);
            let all = rv::replace_candidates(&saved.features, with_ids(new, &stamp));
            let (features, changes) = annotations::check_save(&access, &saved.features, all, &now)
                .map_err(ApiError::forbidden)?;
            let json_text = features.to_string();
            let count = features["features"].as_array().map_or(0, Vec::len);
            let revision = h
                .store
                .save_annotations(&pid, &s.id, features, saved.revision)
                .await?;
            st.db
                .add_revision(&p, &s.id, revision, &c.user.login, None, count, &json_text)
                .await?;
            st.prune_revisions(&p, &s.id).await;
            st.audit(
                &c.user,
                "review_candidates",
                Some(&p),
                Some(&s.id),
                json!({
                    "revision": revision,
                    "added": changes.added,
                    "changed": changes.changed,
                    "deleted": changes.deleted,
                }),
            )
            .await;
            Ok::<_, ApiError>(json!({
                "slide": key,
                "id": s.id,
                "candidates": n,
                "kept_locked": locked,
                "revision": revision,
            }))
        };
        // One bad slide does not stop the rest.
        match one.await {
            Ok(v) => {
                done += 1;
                added += v["candidates"].as_u64().unwrap_or(0);
                kept += v["kept_locked"].as_u64().unwrap_or(0);
                results.push(v);
            }
            Err(e) => results.push(json!({ "slide": key, "error": e.message })),
        }
    }
    Ok(Json(json!({
        "tag": tag,
        "slides": done,
        "candidates": added,
        "kept_locked": kept,
        "results": results,
    })))
}

#[derive(Deserialize)]
pub(crate) struct SlideQueryArg {
    slide: String,
}

/// A project slide by id or name (unique in the project).
async fn any_slide(h: &Handle, slide: &str) -> ApiResult<Slide> {
    // By id first: a name means reading the whole project.
    if let Ok(s) = h.store.get_slide(&p_id(h), &slide.to_owned()).await {
        return Ok(s);
    }
    let all = h.store.list_slides(&p_id(h)).await?;
    let mut hits = all.iter().filter(|s| s.id == slide || s.name == slide);
    let s = hits
        .next()
        .ok_or_else(|| ApiError::not_found(format!("slide {slide}")))?;
    if s.id != slide && hits.next().is_some() {
        return Err(ApiError::bad(format!(
            "several slides are named {slide}; use the slide id"
        )));
    }
    Ok(h.store.get_slide(&p_id(h), &s.id).await?)
}

async fn sheet_json(h: &Handle, slide: &String) -> ApiResult<Value> {
    let (s, sheet) = sheet::load(&*h.store, &p_id(h), slide).await?;
    let mut v = sheet.to_json();
    review_triage::add_to_sheet(&mut v, &s);
    v["slide"] = json!({ "id": s.id, "name": s.name });
    Ok(v)
}

/// One slide's PHI decision sheet: every finding as a question, the
/// answers so far and what they add up to.
#[utoipa::path(
    get,
    path = "/api/v1/projects/{p}/review/sheet",
    tag = "review",
    summary = "One slide's PHI decision sheet: findings, answers so far and the outcome",
    params(("p" = String, Path, description = "Project id"), ("slide" = String, Query, description = "Slide id")),
    responses((status = 200, body = serde_json::Value), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn get_sheet(
    State(st): St,
    c: Caller,
    UrlPath(p): UrlPath<String>,
    Query(q): Query<SlideQueryArg>,
) -> ApiResult<Json<Value>> {
    let (_, _, h) = st.visible(&c.user, &p).await?;
    let s = any_slide(&h, &q.slide).await?;
    Ok(Json(sheet_json(&h, &s.id).await?))
}

/// The real values of a slide's metadata fields, for a person reviewing
/// its decision sheet in the viewer. Needs the right to annotate (to
/// review), is audited, and is not an MCP tool: agents only ever see the
/// masked excerpts.
#[utoipa::path(
    get,
    path = "/api/v1/projects/{p}/review/values",
    tag = "review",
    summary = "The real values of a slide's metadata fields, for its reviewer (audited)",
    params(("p" = String, Path, description = "Project id"), ("slide" = String, Query, description = "Slide id")),
    responses((status = 200, body = serde_json::Value), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn get_values(
    State(st): St,
    c: Caller,
    UrlPath(p): UrlPath<String>,
    Query(q): Query<SlideQueryArg>,
) -> ApiResult<Json<Value>> {
    let (_, access, h) = st.visible(&c.user, &p).await?;
    access
        .check(Action::Annotate)
        .map_err(ApiError::forbidden)?;
    let s = any_slide(&h, &q.slide).await?;
    let path = std::path::PathBuf::from(&s.uri);
    let values: BTreeMap<String, String> =
        tokio::task::spawn_blocking(move || patina_phi::inventory::scan(&path).1)
            .await
            .map_err(|e| ApiError::internal(e.to_string()))?
            .into_iter()
            .filter_map(|i| i.value.text().map(|t| (i.location.clone(), t.to_owned())))
            .collect();
    st.audit(
        &c.user,
        "review_values",
        Some(&p),
        Some(&s.id),
        json!({ "fields": values.len() }),
    )
    .await;
    Ok(Json(json!({ "slide": s.id, "values": values })))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct ItemAnswer {
    slide: String,
    /// The item's key, as the sheet lists it.
    key: String,
    /// An answer id, or null to clear the answer.
    answer: Option<String>,
}

/// Answer one item on a slide's decision sheet (or clear its answer).
#[utoipa::path(
    post,
    path = "/api/v1/projects/{p}/review/answer",
    tag = "review",
    summary = "Answer (or clear) one item on a decision sheet",
    params(("p" = String, Path, description = "Project id")),
    request_body = ItemAnswer,
    responses((status = 200, body = serde_json::Value), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn answer(
    State(st): St,
    c: Caller,
    headers: axum::http::HeaderMap,
    UrlPath(p): UrlPath<String>,
    Json(b): Json<ItemAnswer>,
) -> ApiResult<Json<Value>> {
    person_only(&headers, "answering a PHI review")?;
    let a = match b.answer.as_deref() {
        None => None,
        Some(id) => Some(sheet::Answer::parse(id).ok_or_else(|| {
            ApiError::bad(format!(
                "answer is one of {}",
                sheet::Answer::ALL.map(sheet::Answer::id).join(", ")
            ))
        })?),
    };
    let (h, _g, _) = st.writable(&c.user, &p, Action::Annotate).await?;
    let s = any_slide(&h, &b.slide).await?;
    let one = std::slice::from_ref(&s.id);
    let status = sheet::write_answer(&*h.store, &p_id(&h), &s.id, &b.key, a, &c.user.login)
        .await
        .map_err(|e| match e {
            patina_core::PatinaError::Forbidden(why) => ApiError::bad(why),
            e => e.into(),
        })?;
    let mut detail = json!({ "key": b.key, "answer": b.answer });
    if let Some(state) = status {
        let old = st.db.set_phi(&p, one, state, &c.user.login).await?;
        detail["sign_off"] = json!("ended");
        detail["signed_by"] = json!(rv::pair(&s, rv::KEY_BY));
        detail["from"] = json!(old.first());
        detail["to"] = json!(state);
    }
    st.audit(&c.user, "review_answer", Some(&p), Some(&s.id), detail)
        .await;
    Ok(Json(sheet_json(&h, &s.id).await?))
}

/// Why a slide's file changed since its PHI check, read off the thread
/// that serves requests: a folder's fingerprint walks its files.
pub(crate) async fn file_changed(s: &Slide) -> Option<String> {
    let s = s.clone();
    tokio::task::spawn_blocking(move || patina_phi::changed_since_check(&s))
        .await
        .ok()
        .flatten()
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct SuggestItem {
    /// The item's key, as the sheet lists it.
    key: String,
    /// An answer id, or null to take the suggestion back.
    answer: Option<String>,
    /// Why, in a sentence the reviewer reads.
    #[serde(default)]
    why: String,
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct SuggestBody {
    slide: String,
    suggestions: Vec<SuggestItem>,
}

/// Suggest answers to items on a slide's decision sheet, each with a
/// reason. A suggestion is not an answer: the person reviewing sees it on
/// the item and accepts it, or answers otherwise; nothing is signed off.
/// For agents triaging a review; needs the right to annotate.
#[utoipa::path(
    post,
    path = "/api/v1/projects/{p}/review/suggest",
    tag = "review",
    summary = "Suggest answers on a decision sheet, for the reviewer to accept or overrule",
    params(("p" = String, Path, description = "Project id")),
    request_body = SuggestBody,
    responses((status = 200, body = serde_json::Value), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn suggest(
    State(st): St,
    c: Caller,
    UrlPath(p): UrlPath<String>,
    Json(b): Json<SuggestBody>,
) -> ApiResult<Json<Value>> {
    let mut given = Vec::with_capacity(b.suggestions.len());
    for x in &b.suggestions {
        let a = match x.answer.as_deref() {
            None => None,
            Some(id) => Some(sheet::Answer::parse(id).ok_or_else(|| {
                ApiError::bad(format!(
                    "answer is one of {}, or null",
                    sheet::Answer::ALL.map(sheet::Answer::id).join(", ")
                ))
            })?),
        };
        given.push((x.key.clone(), a, x.why.clone()));
    }
    let (h, _g, _) = st.writable(&c.user, &p, Action::Annotate).await?;
    let s = any_slide(&h, &b.slide).await?;
    let (_, built) = sheet::load(&*h.store, &p_id(&h), &s.id).await?;
    let new = sheet::suggest(&built, &sheet::suggestions(&s), &given, &c.user.login)
        .map_err(ApiError::bad)?;
    h.store
        .set_metadata(
            &p_id(&h),
            std::slice::from_ref(&s.id),
            SOURCE,
            &[sheet::suggestions_pair(&new)],
        )
        .await?;
    st.audit(
        &c.user,
        "review_suggest",
        Some(&p),
        Some(&s.id),
        json!({
            "suggestions": given
                .iter()
                .map(|(k, a, _)| (k.clone(), a.map(sheet::Answer::id)))
                .collect::<BTreeMap<_, _>>(),
        }),
    )
    .await;
    Ok(Json(sheet_json(&h, &s.id).await?))
}

/// Record an agent's triage: how risky each slide looks (`none`, `pen`,
/// `look` or `text`) and why, and a line on their case. The reviewer sees
/// it on the decision sheet and in the case bar. It answers nothing,
/// changes no PHI status and signs nothing off; a slide already signed off
/// takes no more. Nothing is recorded unless the whole request is good.
#[utoipa::path(
    post,
    path = "/api/v1/projects/{p}/review/triage",
    tag = "review",
    summary = "Record an agent's triage of slides and their case, for the reviewer to read",
    params(("p" = String, Path, description = "Project id")),
    request_body = review_triage::Request,
    responses((status = 200, body = serde_json::Value), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn triage(
    State(st): St,
    c: Caller,
    UrlPath(p): UrlPath<String>,
    Json(b): Json<review_triage::Request>,
) -> ApiResult<Json<Value>> {
    let author = b
        .author(&c.user.login, Some(db::now()))
        .map_err(ApiError::bad)?;
    let (h, _g, _) = st.writable(&c.user, &p, Action::Annotate).await?;
    let pid = p_id(&h);
    let mut found = Vec::with_capacity(b.slides.len());
    for x in &b.slides {
        found.push(any_slide(&h, &x.slide).await?);
    }
    let in_case = async |case: &str| -> ApiResult<Vec<Slide>> {
        let mut all = h.store.query_slides(&pid, &SlideQuery::default()).await?;
        all.retain(|s| patina_core::work::case_of(s) == case);
        Ok(all)
    };
    let case_slides = match &b.case {
        Some(case) => in_case(case).await?,
        None => Vec::new(),
    };
    let pairs = b
        .pairs(&author, &found, &case_slides)
        .map_err(ApiError::bad)?;
    for (id, pairs) in &pairs {
        h.store
            .set_metadata(&pid, std::slice::from_ref(id), SOURCE, pairs)
            .await?;
    }
    for (x, s) in b.slides.iter().zip(&found) {
        st.audit(
            &c.user,
            "review_triage",
            Some(&p),
            Some(&s.id),
            json!({ "tier": x.tier, "why": x.why, "agent": author.agent, "model": author.model, "prompt_version": author.prompt_version }),
        ).await;
    }
    let mut out = json!({
        "slides": found.iter().zip(&b.slides).map(|(s, x)| json!({ "slide": s.id, "name": s.name, "tier": x.tier })).collect::<Value>(),
    });
    if let Some(case) = &b.case {
        // As people will see it: never below the riskiest of its slides.
        let now = in_case(case).await?;
        let call = review_triage::case_call(&now);
        let tier = review_triage::case_tier(
            call.as_ref(),
            now.iter().filter_map(review_triage::of).map(|t| t.tier),
        );
        let missing: Vec<&str> = now
            .iter()
            .filter(|s| review_triage::of(s).is_none())
            .map(|s| s.name.as_str())
            .collect();
        st.audit(
            &c.user,
            "review_case_triage",
            Some(&p),
            Some(case),
            json!({ "tier": tier, "set": b.case_tier, "summary": b.summary, "agent": author.agent, "model": author.model, "prompt_version": author.prompt_version }),
        ).await;
        out["case"] = json!({ "case": case, "tier": tier, "summary": call.map(|c| c.summary), "slides": now.len(), "without_triage": missing });
    }
    Ok(Json(out))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct SignOffCleanBody {
    /// The slides to sign off, by id (at most 1000). Only those whose
    /// check found nothing are signed off; the rest are listed as skipped.
    slides: Vec<String>,
    note: Option<String>,
}

/// Sign off, in one go, the named slides whose PHI check found nothing
/// (their decision sheet has no items), each as `deidentified` with the
/// caller as signer, exactly as signing each off would. Slides with any
/// item, not checked, checked under older rules or already signed off are
/// skipped with the reason. A person's step: not an MCP tool, and refused
/// to agents.
#[utoipa::path(
    post,
    path = "/api/v1/projects/{p}/review/sign-off-clean",
    tag = "review",
    summary = "Sign off the named slides whose PHI check found nothing (a person's step)",
    params(("p" = String, Path, description = "Project id")),
    request_body = SignOffCleanBody,
    responses((status = 200, body = serde_json::Value), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn sign_off_clean(
    State(st): St,
    c: Caller,
    headers: axum::http::HeaderMap,
    UrlPath(p): UrlPath<String>,
    Json(b): Json<SignOffCleanBody>,
) -> ApiResult<Json<Value>> {
    if headers.contains_key(crate::server::AGENT_HEADER) {
        return Err(ApiError::forbidden(
            "signing off is a person's step; an agent may suggest answers (suggest_answers) but not sign off",
        ));
    }
    if b.slides.is_empty() || b.slides.len() > CLEAN_MAX {
        return Err(ApiError::bad(format!(
            "slides names 1 to {CLEAN_MAX} slides"
        )));
    }
    let (h, _g, _) = st.writable(&c.user, &p, Action::Annotate).await?;
    let mut signed = Vec::new();
    let mut skipped = Vec::new();
    for id in &b.slides {
        let s = match any_slide(&h, id).await {
            Ok(s) => s,
            Err(e) => {
                skipped.push(json!({ "slide": id, "why": e.message }));
                continue;
            }
        };
        let (_, built) = sheet::load(&*h.store, &p_id(&h), &s.id).await?;
        let changed = if sheet::clean(&built) {
            file_changed(&s).await
        } else {
            None
        };
        if !sheet::clean(&built) || changed.is_some() {
            let why = changed.unwrap_or_else(|| sheet::not_clean_reason(&built).to_owned());
            skipped.push(json!({ "slide": s.id, "name": s.name, "why": why }));
            continue;
        }
        let (state, pairs) =
            sheet::sign_off(&built, &c.user.login, Some(db::now()), b.note.clone())
                .map_err(ApiError::bad)?;
        h.store
            .set_metadata(&p_id(&h), std::slice::from_ref(&s.id), SOURCE, &pairs)
            .await?;
        let old = st
            .db
            .set_phi(&p, std::slice::from_ref(&s.id), state, &c.user.login)
            .await?;
        st.audit(
            &c.user,
            "review_sign_off",
            Some(&p),
            Some(&s.id),
            json!({
                "from": old.first(),
                "to": state,
                "summary": built.outcome().summary,
                "clean": true,
                "note": b.note,
            }),
        )
        .await;
        signed.push(json!({ "slide": s.id, "name": s.name, "phi": state }));
    }
    Ok(Json(json!({
        "signed": signed.len(),
        "skipped": skipped.len(),
        "slides": signed,
        "skipped_slides": skipped,
    })))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct ApproveCaseBody {
    case: String,
    /// The case's slides as the person was shown them, by id (at most
    /// 1000). Refused when the case holds others now.
    slides: Vec<String>,
    note: Option<String>,
}

/// Approve a case: take the suggestions standing on its slides' unanswered
/// items as the caller's answers, then sign off every slide not signed off
/// yet, each as signing it off alone would. All or nothing: refused, naming
/// each slide in the way, while any item is unanswered or unsure, an answer
/// removes something, a slide waits for a second look or was put in a risky
/// tier (`look`, `text`) by an agent, or a file changed
/// since its check. A person's step: not an MCP tool, and refused to
/// agents.
#[utoipa::path(
    post,
    path = "/api/v1/projects/{p}/review/approve-case",
    tag = "review",
    summary = "Sign off every slide of a case in one step (a person's step)",
    params(("p" = String, Path, description = "Project id")),
    request_body = ApproveCaseBody,
    responses((status = 200, body = serde_json::Value), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn approve_case(
    State(st): St,
    c: Caller,
    headers: axum::http::HeaderMap,
    UrlPath(p): UrlPath<String>,
    Json(b): Json<ApproveCaseBody>,
) -> ApiResult<Json<Value>> {
    if headers.contains_key(crate::server::AGENT_HEADER) {
        return Err(ApiError::forbidden(
            "approving a case is a person's step; an agent may suggest answers (suggest_answers) and record triage (suggest_triage) but not sign off",
        ));
    }
    if b.slides.is_empty() || b.slides.len() > CLEAN_MAX {
        return Err(ApiError::bad(format!(
            "slides names 1 to {CLEAN_MAX} slides"
        )));
    }
    let (h, _g, _) = st.writable(&c.user, &p, Action::Annotate).await?;
    let pid = p_id(&h);
    let found = approval::load(&*h.store, &pid, &b.case, &b.slides)
        .await
        .map_err(|e| match e {
            patina_core::PatinaError::Forbidden(why) => ApiError::bad(why),
            e => e.into(),
        })?;
    let mut changed = BTreeMap::new();
    for (s, sh) in &found {
        if sh.signed_off.is_none()
            && let Some(why) = file_changed(s).await
        {
            changed.insert(s.id.clone(), why);
        }
    }
    let done = approval::plan(
        &found,
        &changed,
        &c.user.login,
        Some(db::now()),
        b.note.clone(),
    )
    .map_err(|x| ApiError::bad(approval::refusal(&b.case, &x)))?;
    for a in &done {
        let one = std::slice::from_ref(&a.slide);
        h.store.set_metadata(&pid, one, SOURCE, &a.pairs).await?;
        let old = st.db.set_phi(&p, one, a.status, &c.user.login).await?;
        st.audit(
            &c.user,
            "review_sign_off",
            Some(&p),
            Some(&a.slide),
            json!({
                "from": old.first(),
                "to": a.status,
                "summary": a.summary,
                "answers": a.answers.iter().map(|(k, v)| (k.clone(), v.id())).collect::<BTreeMap<_, _>>(),
                "case": b.case,
                "case_approval": true,
                "suggestions_accepted": a.accepted,
                "note": b.note,
            }),
        ).await;
    }
    Ok(Json(approval::reply(&b.case, &done, found.len())))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct SignOffBody {
    slide: String,
    note: Option<String>,
}

/// Sign off a slide's PHI review: refused until every item is answered and
/// none is unsure. Sets the slide's PHI status to `contains_phi` (something
/// must be removed; the slide needs a de-identified copy) or
/// `deidentified` (the signer certifies it as it stands). This is the only
/// way a person sets `deidentified`; it is not an MCP tool, since agents
/// never certify.
#[utoipa::path(
    post,
    path = "/api/v1/projects/{p}/review/sign-off",
    tag = "review",
    summary = "Sign off a slide's PHI review, which sets its PHI status",
    params(("p" = String, Path, description = "Project id")),
    request_body = SignOffBody,
    responses((status = 200, body = serde_json::Value), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn sign_off(
    State(st): St,
    c: Caller,
    headers: axum::http::HeaderMap,
    UrlPath(p): UrlPath<String>,
    Json(b): Json<SignOffBody>,
) -> ApiResult<Json<Value>> {
    person_only(&headers, "signing off")?;
    let (h, _g, _) = st.writable(&c.user, &p, Action::Annotate).await?;
    let s = any_slide(&h, &b.slide).await?;
    let (_, built) = sheet::load(&*h.store, &p_id(&h), &s.id).await?;
    let (state, pairs) = sheet::sign_off(&built, &c.user.login, Some(db::now()), b.note.clone())
        .map_err(ApiError::bad)?;
    if let Some(why) = file_changed(&s).await {
        return Err(ApiError::bad(why));
    }
    h.store
        .set_metadata(&p_id(&h), std::slice::from_ref(&s.id), SOURCE, &pairs)
        .await?;
    let old = st
        .db
        .set_phi(&p, std::slice::from_ref(&s.id), state, &c.user.login)
        .await?;
    let outcome = built.outcome();
    st.audit(
        &c.user,
        "review_sign_off",
        Some(&p),
        Some(&s.id),
        json!({
            "from": old.first(),
            "to": state,
            "summary": outcome.summary,
            "answers": sheet::answers(&s).into_iter().map(|(k, a)| (k, a.id())).collect::<BTreeMap<_, _>>(),
            "note": b.note,
        }),
    ).await;
    let mut v = sheet_json(&h, &s.id).await?;
    v["phi"] = json!(state);
    Ok(Json(v))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct SecondCheckBody {
    slide: String,
    /// `confirm` or `send_back`.
    verdict: String,
    note: Option<String>,
}

/// A second check of a signed-off slide, by someone other than its signer:
/// confirm it, or send it back to the reviewer with a note (which
/// withdraws the sign-off and returns the PHI status to `flagged`). Like
/// sign-off, a person's step: not an MCP tool.
#[utoipa::path(
    post,
    path = "/api/v1/projects/{p}/review/second-check",
    tag = "review",
    summary = "Confirm a signed-off slide, or send it back with a note",
    params(("p" = String, Path, description = "Project id")),
    request_body = SecondCheckBody,
    responses((status = 200, body = serde_json::Value), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn second_check(
    State(st): St,
    c: Caller,
    headers: axum::http::HeaderMap,
    UrlPath(p): UrlPath<String>,
    Json(b): Json<SecondCheckBody>,
) -> ApiResult<Json<Value>> {
    person_only(&headers, "a second check")?;
    let verdict = sheet::Verdict::parse(&b.verdict)
        .ok_or_else(|| ApiError::bad("verdict is confirm or send_back"))?;
    let (h, _g, _) = st.writable(&c.user, &p, Action::Annotate).await?;
    let id = any_slide(&h, &b.slide).await?.id;
    let (s, built) = sheet::load(&*h.store, &p_id(&h), &id).await?;
    let (pairs, remove, status) = sheet::second_check(
        &s,
        &built,
        &c.user.login,
        Some(db::now()),
        verdict,
        b.note.clone(),
    )
    .map_err(ApiError::bad)?;
    let ids = std::slice::from_ref(&s.id);
    h.store.set_metadata(&p_id(&h), ids, SOURCE, &pairs).await?;
    if !remove.is_empty() {
        h.store
            .remove_metadata(&p_id(&h), ids, Some(SOURCE), &remove)
            .await?;
    }
    let mut old = Vec::new();
    if let Some(state) = status {
        old = st.db.set_phi(&p, ids, state, &c.user.login).await?;
    }
    st.audit(
        &c.user,
        "review_second_check",
        Some(&p),
        Some(&s.id),
        json!({ "verdict": verdict.id(), "note": b.note, "from": old.first(), "to": status }),
    )
    .await;
    let mut v = sheet_json(&h, &s.id).await?;
    v["phi"] = json!(status);
    v["second_check"] = json!(verdict.id());
    Ok(Json(v))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct WithdrawBody {
    slide: String,
    /// Why; it stays on the slide's record.
    reason: String,
}

/// Withdraw a slide's sign-off, one's own or someone else's: the slide
/// waits for a decision again (PHI status back to `flagged`), its answers
/// stay, and its record keeps who signed it off and who withdrew that.
/// Anyone who may sign off may do it. Like sign-off, a person's step: not
/// an MCP tool.
#[utoipa::path(
    post,
    path = "/api/v1/projects/{p}/review/withdraw",
    tag = "review",
    summary = "Withdraw a slide's PHI sign-off, with a reason",
    params(("p" = String, Path, description = "Project id")),
    request_body = WithdrawBody,
    responses((status = 200, body = serde_json::Value), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn withdraw(
    State(st): St,
    c: Caller,
    headers: axum::http::HeaderMap,
    UrlPath(p): UrlPath<String>,
    Json(b): Json<WithdrawBody>,
) -> ApiResult<Json<Value>> {
    person_only(&headers, "withdrawing a sign-off")?;
    let (h, _g, _) = st.writable(&c.user, &p, Action::Annotate).await?;
    let id = any_slide(&h, &b.slide).await?.id;
    let (s, built) = sheet::load(&*h.store, &p_id(&h), &id).await?;
    let by = &c.user.login;
    let (pairs, ended, status) =
        sheet::withdraw(&s, &built, by, Some(db::now()), &b.reason).map_err(ApiError::bad)?;
    let ids = std::slice::from_ref(&s.id);
    // The record goes first: no sign-off disappears without one.
    h.store.set_metadata(&p_id(&h), ids, SOURCE, &pairs).await?;
    h.store
        .remove_metadata(&p_id(&h), ids, Some(SOURCE), &ended)
        .await?;
    let mut old = Vec::new();
    if let Some(state) = status {
        old = st.db.set_phi(&p, ids, state, by).await?;
    }
    st.audit(
        &c.user,
        "review_withdraw",
        Some(&p),
        Some(&s.id),
        json!({
            "signed_off": built.signed_off,
            "reason": b.reason.trim(),
            "from": old.first(),
            "to": status,
        }),
    )
    .await;
    let mut v = sheet_json(&h, &s.id).await?;
    v["phi"] = json!(status);
    Ok(Json(v))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct CopyBody {
    slide: String,
}

/// Make a de-identified copy of a signed-off slide from its answers
/// (`patina_phi::deid`), in `deidentified/<project>` under the server's
/// data folder (or `[database] shared`), and add it to the project with PHI status `deidentified`.
/// Needs the right to organise (it adds a slide); audited as `review_copy`.
#[utoipa::path(
    post,
    path = "/api/v1/projects/{p}/review/copy",
    tag = "review",
    summary = "Make a de-identified copy of a signed-off slide",
    params(("p" = String, Path, description = "Project id")),
    request_body = CopyBody,
    responses((status = 200, body = serde_json::Value), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn make_copy(
    State(st): St,
    c: Caller,
    UrlPath(p): UrlPath<String>,
    Json(b): Json<CopyBody>,
) -> ApiResult<Json<Value>> {
    let (h, _g, _) = st.writable(&c.user, &p, Action::Organise).await?;
    let s = any_slide(&h, &b.slide).await?;
    let dir = st
        .config()
        .shared_dir()
        .join(patina_phi::inventory::COPIES)
        .join(&p);
    let made = patina_phi::deid::make_copy(&*h.store, &p_id(&h), &s.id, &dir, &c.user.login)
        .await
        .map_err(|e| ApiError::bad(e.to_string()))?;
    st.db
        .set_phi(
            &p,
            std::slice::from_ref(&made.slide),
            "deidentified",
            &c.user.login,
        )
        .await?;
    st.audit(
        &c.user,
        "review_copy",
        Some(&p),
        Some(&s.id),
        json!({
            "copy": made.slide,
            "profile": made.report.profile,
            "images_dropped": made.report.images_dropped,
            "fields_dropped": made.report.fields_dropped.len(),
            "tiles_redacted": made.report.tiles_redacted,
            "blackouts": made.report.blackouts,
        }),
    )
    .await;
    let mut v = json!(made);
    v["report"]["path"] = json!(made.name);
    Ok(Json(v))
}

pub(crate) fn routes() -> Router<Arc<Server>> {
    let base = "/api/v1/projects/{p}/review";
    Router::new()
        .route(base, get(get_status))
        .route(&format!("{base}/start"), post(start))
        .route(&format!("{base}/decide"), post(decide))
        .route(&format!("{base}/export"), get(export))
        .route(&format!("{base}/candidates"), post(candidates))
        .route(&format!("{base}/sheet"), get(get_sheet))
        .route(&format!("{base}/values"), get(get_values))
        .route(&format!("{base}/answer"), post(answer))
        .route(&format!("{base}/sign-off"), post(sign_off))
        .route(&format!("{base}/suggest"), post(suggest))
        .route(&format!("{base}/triage"), post(triage))
        .route(&format!("{base}/sign-off-clean"), post(sign_off_clean))
        .route(&format!("{base}/approve-case"), post(approve_case))
        .route(&format!("{base}/second-check"), post(second_check))
        .route(&format!("{base}/withdraw"), post(withdraw))
        .route(&format!("{base}/copy"), post(make_copy))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_candidates_get_ids_and_keep_their_own() {
        let out = with_ids(
            vec![
                json!({"type": "Feature", "properties": {}}),
                json!({"type": "Feature", "id": "mine", "properties": {}}),
            ],
            "x7Kq2",
        );
        assert_eq!(out[0]["id"], "candidate-x7Kq2-1");
        assert_eq!(out[1]["id"], "mine");
    }
}
