//! Which data may go where, and the log of what went.
//!
//! Every slide has a [`Tag`]: a data class (`public`, `deidentified`,
//! `limited` or `identified`) and whether it is sensitive. It is the stricter
//! of the tag of the place it is in (`data_class` and `sensitive` of its
//! `[[storage]]` table) and the slide's own, if it has one. A place without a
//! tag counts as identified, and an address on the internet as public.
//!
//! A compute target says what it may touch (`allows` in `[[jobs.compute]]`,
//! nothing but public data when left out). The tag is compared with it when
//! work is started, when it is handed out, and when the machine that does it
//! starts. With no targets listed, a worker near a location may touch what
//! that location is tagged for, and no more.
//!
//! Anyone who may organise a project can make a slide's tag stricter. Only an
//! administrator can loosen one, with a reason, and not through an agent.
//!
//! Each time slide data is handed to another machine, copied there
//! ([`crate::nearer`]), deleted from it or refused, there is an entry with the action [`MOVE`] in the audit log ([`movements`]).

use std::sync::Arc;

use axum::extract::{Path as UrlPath, Query, State};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use patina_core::Action;
use patina_core::project::{KeyValue, Slide, SlideQuery};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::compute::ComputeTarget;
use crate::db::{AuditEntry, User};
use crate::error::{ApiError, ApiResult, ErrorBody};
use crate::jobs::{Job, JobSpec};
use crate::server::{Caller, Server, St, p_id, require_admin};
use crate::worker::{HasJob, conflict, worker_name};

/// The action of every entry of the movement log.
pub const MOVE: &str = "data_move";

/// The key-values a slide's own tag is kept as. Only this module writes them.
const SOURCE: &str = "governance";
const CLASS: &str = "Data class";
const SENSITIVE: &str = "Sensitive data";

/// Whether plain metadata commands must leave this source alone.
pub fn reserved(source: &str) -> bool {
    source.eq_ignore_ascii_case(SOURCE)
}

/// The same for a key, whatever its source.
pub fn reserved_key(key: &str) -> bool {
    [CLASS, SENSITIVE]
        .iter()
        .any(|k| k.eq_ignore_ascii_case(key))
}

/// How freely data may move, the freest first.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, utoipa::ToSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum Class {
    Public,
    Deidentified,
    Limited,
    Identified,
}

impl Class {
    pub const ALL: [Class; 4] = [
        Class::Public,
        Class::Deidentified,
        Class::Limited,
        Class::Identified,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Class::Public => "public",
            Class::Deidentified => "deidentified",
            Class::Limited => "limited",
            Class::Identified => "identified",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.name() == s)
    }
}

/// What a slide's data is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[schema(as = DataTag)]
pub struct Tag {
    pub class: Class,
    /// Needs a place that says it takes sensitive data, whatever its class.
    #[serde(default)]
    pub sensitive: bool,
}

impl std::fmt::Display for Tag {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let sensitive = if self.sensitive { "sensitive " } else { "" };
        write!(f, "{sensitive}{}", self.class.name())
    }
}

impl Tag {
    /// For data nothing is known of.
    pub const STRICTEST: Tag = Tag {
        class: Class::Identified,
        sensitive: true,
    };

    pub fn stricter(self, other: Tag) -> Tag {
        Tag {
            class: self.class.max(other.class),
            sensitive: self.sensitive || other.sensitive,
        }
    }

    /// Whether everything that may have data tagged `other` may have this.
    pub fn within(self, other: Tag) -> bool {
        self.stricter(other) == other
    }

    /// The tag of the place a slide is in.
    pub fn of_place(uri: &str) -> Tag {
        if let Some(name) = patina_slide::locations::name_in(uri) {
            return Self::of_location(name);
        }
        let public = (patina_slide::is_stream_url(uri) && !patina_slide::is_account_url(uri))
            || uri.starts_with("patina:");
        Tag {
            class: if public {
                Class::Public
            } else {
                Class::Identified
            },
            sensitive: false,
        }
    }

    pub fn of_location(name: &str) -> Tag {
        let loc = patina_slide::locations::get(name);
        let class = loc.as_ref().and_then(|l| l.data_class.as_deref());
        Tag {
            class: class.and_then(Class::parse).unwrap_or(Class::Identified),
            sensitive: loc.is_some_and(|l| l.sensitive),
        }
    }

    /// The slide's own tag. A value nobody knows is the strictest.
    fn own(metadata: &[KeyValue]) -> Option<Tag> {
        let value = |key: &str| {
            let mut mine = metadata.iter().filter(|kv| kv.source == SOURCE);
            mine.find(|kv| kv.key == key).map(|kv| kv.value.as_str())
        };
        let (class, sensitive) = (value(CLASS), value(SENSITIVE));
        if class.is_none() && sensitive.is_none() {
            return None;
        }
        Some(Tag {
            class: class.map_or(Class::Public, |c| {
                Class::parse(c).unwrap_or(Class::Identified)
            }),
            sensitive: sensitive.is_some_and(|s| s != "no"),
        })
    }

    pub fn of(slide: &Slide) -> Tag {
        let place = Self::of_place(&slide.uri);
        Self::own(&slide.metadata).map_or(place, |own| own.stricter(place))
    }

    /// The tag of a job's data, as it was when the job was started.
    pub fn of_job(job: &Job) -> Tag {
        Self::of_spec(&job.spec)
    }

    pub fn of_spec(spec: &JobSpec) -> Tag {
        let kept = spec.task.as_ref().map(|t| &t["data"]);
        let kept = kept.and_then(|d| serde_json::from_value(d.clone()).ok());
        let place = spec.location.as_deref().map(Self::of_location);
        kept.or(place).unwrap_or(Tag::STRICTEST)
    }
}

/// The slides a job is about.
fn slides_of(job: &Job) -> Vec<String> {
    let named = crate::steps::named_in(job);
    if named.is_empty() {
        return job.spec.slide.iter().cloned().collect();
    }
    named
}

/// Whether a job on `location` with data tagged `tag` may go to `target`, or,
/// with no targets listed, to any worker there. The error says why not.
pub fn may_go(
    tag: Tag,
    location: &str,
    target: Option<&ComputeTarget>,
    targets: &[ComputeTarget],
) -> Result<(), String> {
    match target {
        Some(t) if t.may_run(location, tag) => Ok(()),
        Some(t) => Err(format!(
            "the compute target {} may not have {tag} data from {location}",
            t.name
        )),
        None if !targets.is_empty() => Err("the worker names no compute target".into()),
        None => {
            let place = Tag::of_location(location);
            if tag.within(place) {
                return Ok(());
            }
            Err(format!(
                "the slide is tagged {tag}, stricter than its location {location} ({place}): list a compute target in [[jobs.compute]] that allows it"
            ))
        }
    }
}

/// One line of the movement log.
#[derive(Debug, Clone, Default, Serialize)]
pub(crate) struct Movement<'a> {
    /// `hand_out`, `refused`, `copy` (about to be made), `copied` or
    /// `deleted`.
    pub what: &'a str,
    pub slides: Vec<String>,
    pub from: String,
    pub to: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<Tag>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub job: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run: Option<String>,
    /// What allowed or refused it.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub rule: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    /// The address of a slide whose copy was deleted.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub addresses: Vec<String>,
}

impl Server {
    /// Add to the movement log. An error means it is not there, so nothing
    /// may be moved.
    pub(crate) async fn log_move(
        &self,
        login: &str,
        project: Option<&str>,
        m: &Movement<'_>,
    ) -> ApiResult<()> {
        let one = match &m.slides[..] {
            [one] => Some(one.as_str()),
            _ => None,
        };
        self.db
            .audit(login, MOVE, project, one, json!(m))
            .await
            .map_err(ApiError::internal)
    }

    /// The tags of slides as they are now. One that can't be read has the
    /// strictest.
    pub(crate) async fn tags_of(&self, user: &User, project: &str, ids: &[String]) -> Vec<Tag> {
        let Ok((_, _, h)) = self.visible(user, project).await else {
            return vec![Tag::STRICTEST; ids.len()];
        };
        let mut tags = Vec::with_capacity(ids.len());
        for id in ids {
            let slide = h.store.get_slide(&p_id(&h), id).await;
            tags.push(slide.map_or(Tag::STRICTEST, |s| Tag::of(&s)));
        }
        tags
    }

    /// Log that work on slides (id, path) was refused when it was started.
    pub(crate) async fn log_refused(
        &self,
        user: &User,
        project: &str,
        slides: &[(String, String)],
        location: &Option<String>,
        tag: Tag,
        why: &str,
    ) {
        let m = Movement {
            what: "refused",
            slides: slides.iter().map(|(id, _)| id.clone()).collect(),
            from: location.clone().unwrap_or_default(),
            to: "any compute target".into(),
            data: Some(tag),
            rule: why.to_owned(),
            ..Movement::default()
        };
        // Nothing moved, so the refusal stands whether or not this is kept.
        if let Err(e) = self.log_move(&user.login, Some(project), &m).await {
            log::error!("movement log: {}", e.message);
        }
    }

    /// The strictest tag of a job's slides as they are now.
    async fn tag_now(&self, job: &Job) -> Tag {
        let user = self.db.user_by_login(&job.spec.user).await;
        let (Ok(user), Some(project)) = (user, job.spec.project.as_deref()) else {
            return Tag::STRICTEST;
        };
        let slides = slides_of(job);
        let tags = self.tags_of(&user, project, &slides).await;
        tags.into_iter()
            .reduce(Tag::stricter)
            .unwrap_or(Tag::STRICTEST)
    }

    /// Check a claimed job against its slides' tags of this moment, which may
    /// have changed since it was started, and log that `worker` gets it
    /// (`log_it`) or was refused it. A refused job fails.
    pub(crate) async fn check_hand_out(
        self: &Arc<Self>,
        login: &str,
        worker: &str,
        job: &Arc<Job>,
        log_it: bool,
    ) -> ApiResult<()> {
        let location = job.spec.location.clone().unwrap_or_default();
        let targets = self.jobs.targets();
        let name = self.target_of(worker).await;
        let target = name.and_then(|n| targets.iter().find(|t| t.name == n));
        let tag = self.tag_now(job).await;
        let verdict = match &job.spec.location {
            Some(at) => may_go(tag, at, target, &targets),
            None => crate::compute::on_started_machine(tag),
        };
        if verdict.is_ok() && !log_it {
            return Ok(());
        }
        let to = target.map_or(worker.to_owned(), |t| format!("{} ({worker})", t.name));
        let m = Movement {
            what: if verdict.is_ok() {
                "hand_out"
            } else {
                "refused"
            },
            slides: slides_of(job),
            from: location.clone(),
            to,
            data: Some(tag),
            job: Some(job.id.clone()),
            run: job.run().map(str::to_owned),
            rule: match (&verdict, target) {
                (Err(e), _) => e.clone(),
                (_, Some(t)) => format!("{} allows {tag}", t.name),
                (_, None) => format!("workers at {location} may have {tag}"),
            },
            ..Movement::default()
        };
        let logged = self.log_move(login, job.spec.project.as_deref(), &m).await;
        let (why, error) = match (verdict, logged) {
            (Err(e), _) => (e.clone(), ApiError::forbidden(e)),
            (_, Err(e)) => (
                "the movement log could not be written, so no data may move".into(),
                e,
            ),
            _ => return Ok(()),
        };
        let (id, by) = (job.id.clone(), worker.to_owned());
        let ended = self.jobs.run(move |jobs| jobs.complete(&id, &by, Err(why)));
        if let Err(e) = ended.await {
            log::warn!("job {}: {e}", job.id);
        }
        Err(error)
    }

    /// The compute target a worker said it serves when it last asked.
    async fn target_of(&self, worker: &str) -> Option<String> {
        let worker = worker.to_owned();
        let seen = self.jobs.run(|jobs| jobs.workers()).await;
        seen.into_iter().find(|w| w.name == worker)?.target
    }

    /// Stop the jobs whose worker may no longer have their slides, after the
    /// tags of `slides` got stricter.
    async fn stop_refused(self: &Arc<Self>, project: &str, slides: &[String]) -> Vec<String> {
        let jobs = self.jobs.run(|jobs| jobs.list()).await;
        let targets = self.jobs.targets();
        let mut stopped = Vec::new();
        for job in jobs {
            let status = job.status();
            if status.finished()
                || job.spec.project.as_deref() != Some(project)
                || !slides_of(&job).iter().any(|s| slides.contains(s))
            {
                continue;
            }
            // One nobody has yet is checked when it is handed out.
            let Some(worker) = status.worker else {
                continue;
            };
            let name = self.target_of(&worker).await;
            let target = name.and_then(|n| targets.iter().find(|t| t.name == n));
            let tag = self.tag_now(&job).await;
            let verdict = match &job.spec.location {
                Some(at) => may_go(tag, at, target, &targets),
                None => crate::compute::on_started_machine(tag),
            };
            if verdict.is_err() {
                stopped.push(job.id.clone());
                self.jobs.run(move |jobs| jobs.cancel(&job)).await;
            }
        }
        stopped
    }
}

/// A slide's tag, and where it comes from.
fn tag_json(s: &Slide) -> Value {
    json!({
        "slide": s.id, "name": s.name, "tag": Tag::of(s),
        "place": Tag::of_place(&s.uri), "own": Tag::own(&s.metadata),
    })
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct SetTag {
    /// Slide ids.
    slides: Vec<String>,
    class: Class,
    #[serde(default)]
    sensitive: bool,
    /// Why. Needed to loosen a tag.
    #[serde(default)]
    reason: String,
}

#[utoipa::path(
    get,
    path = "/api/v1/projects/{p}/data-tags",
    tag = "slides",
    summary = "Each slide's data class and whether it is sensitive: the stricter of its place's tag and its own",
    params(("p" = String, Path, description = "Project id")),
    responses((status = 200, body = Vec<serde_json::Value>), (status = 401, description = "Not signed in", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn data_tags(
    State(st): St,
    c: Caller,
    UrlPath(p): UrlPath<String>,
) -> ApiResult<Json<Vec<Value>>> {
    let (_, _, h) = st.visible(&c.user, &p).await?;
    let query = SlideQuery::default();
    let slides = h.store.query_slides(&p_id(&h), &query).await?;
    Ok(Json(slides.iter().map(tag_json).collect()))
}

#[utoipa::path(
    put,
    path = "/api/v1/projects/{p}/data-tags",
    tag = "slides",
    summary = "Tag slides with a data class. Making a tag stricter needs the right to organise; loosening one, an administrator and a reason",
    params(("p" = String, Path, description = "Project id")),
    request_body = SetTag,
    responses((status = 200, body = serde_json::Value, description = "`slides` with their tags, and `stopped` jobs that may no longer have them"), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn set_data_tags(
    State(st): St,
    c: Caller,
    UrlPath(p): UrlPath<String>,
    headers: axum::http::HeaderMap,
    Json(b): Json<SetTag>,
) -> ApiResult<Json<Value>> {
    if b.slides.is_empty() {
        return Err(ApiError::bad("name the slides to tag"));
    }
    let new = Tag {
        class: b.class,
        sensitive: b.sensitive,
    };
    let reason = b.reason.trim();
    let tagged = {
        let (h, _g, _) = st.writable(&c.user, &p, Action::Organise).await?;
        let pid = p_id(&h);
        let mut before = Vec::new();
        let mut looser = false;
        for id in &b.slides {
            let own = Tag::own(&h.store.get_slide(&pid, id).await?.metadata);
            looser |= own.is_some_and(|own| !own.within(new));
            before.push(json!({ "slide": id, "own": own }));
        }
        if looser {
            if headers.contains_key(crate::server::AGENT_HEADER) {
                return Err(ApiError::forbidden(
                    "loosening a data tag is a person's to do, not an agent's",
                ));
            }
            if !c.user.admin {
                return Err(ApiError::forbidden(
                    "only an administrator may loosen a data tag",
                ));
            }
            if reason.is_empty() {
                return Err(ApiError::bad("say why the data tag may be loosened"));
            }
        }
        // First the log: a change that can't be logged isn't made.
        let detail = json!({
            "slides": b.slides, "before": before, "class": new.class,
            "sensitive": new.sensitive, "loosened": looser, "reason": reason,
        });
        st.db
            .audit(&c.user.login, "data_tag", Some(&p), None, detail)
            .await
            .map_err(ApiError::internal)?;
        let sensitive = if new.sensitive { "yes" } else { "no" };
        let pairs = [
            (CLASS.to_owned(), new.class.name().to_owned()),
            (SENSITIVE.to_owned(), sensitive.to_owned()),
        ];
        h.store
            .set_metadata(&pid, &b.slides, SOURCE, &pairs)
            .await?;
        let mut tagged = Vec::new();
        for id in &b.slides {
            tagged.push(tag_json(&h.store.get_slide(&pid, id).await?));
        }
        tagged
    };
    let stopped = st.stop_refused(&p, &b.slides).await;
    Ok(Json(json!({ "slides": tagged, "stopped": stopped })))
}

/// What a worker is about to do with a slide's data, or did.
#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct WorkerMove {
    /// The worker's name, as it claimed the job.
    #[serde(default)]
    name: Option<String>,
    /// `copy`, before copying the slide to its computer: ask first, and only
    /// go on when the answer is yes. `copied`, when it is there. `deleted`,
    /// when it removed copies.
    what: String,
    /// The slide, for `copy` and `copied`.
    #[serde(default)]
    slide: Option<String>,
    /// The folder.
    to: String,
    /// The data classes the folder takes, and `sensitive`.
    #[serde(default)]
    allows: Vec<String>,
    #[serde(default)]
    bytes: Option<u64>,
    #[serde(default)]
    sha256: Option<String>,
    /// The addresses of the slides whose copies were deleted.
    #[serde(default)]
    addresses: Vec<String>,
}

#[utoipa::path(
    post,
    path = "/api/v1/worker/jobs/{id}/moves",
    tag = "jobs",
    summary = "Workers: ask to copy a slide nearer, and tell the movement log what was copied or deleted",
    params(("id" = String, Path, description = "Job id")),
    request_body = WorkerMove,
    responses((status = 200, body = serde_json::Value), (status = 400, description = "Bad request", body = ErrorBody), (status = 403, description = "Not a worker, or the slide may not be copied there", body = ErrorBody), (status = 409, description = "Not this worker's job", body = ErrorBody))
)]
pub(crate) async fn worker_move(
    State(st): St,
    HasJob(login): HasJob,
    UrlPath(id): UrlPath<String>,
    Json(b): Json<WorkerMove>,
) -> ApiResult<Json<Value>> {
    let what = match b.what.as_str() {
        "copy" => "copy",
        "copied" => "copied",
        "deleted" => "deleted",
        other => return Err(ApiError::bad(format!("no movement {other:?}"))),
    };
    let worker = worker_name(&login, b.name.as_deref());
    let (job, by) = (id.clone(), worker.clone());
    let held = st.jobs.run(move |jobs| jobs.held_job(&job, &by)).await;
    let job = held.map_err(conflict)?;
    let mut m = Movement {
        what,
        from: job.spec.location.clone().unwrap_or_default(),
        to: format!("{} on {worker}", b.to),
        job: Some(id),
        run: job.run().map(str::to_owned),
        bytes: b.bytes,
        sha256: b.sha256,
        addresses: b.addresses,
        ..Movement::default()
    };
    if what == "deleted" {
        // They may be of any project.
        m.from = m.to;
        m.to = String::new();
        st.log_move(&login, None, &m).await?;
        return Ok(Json(json!({ "ok": true })));
    }
    let slide = b
        .slide
        .filter(|s| slides_of(&job).contains(s))
        .ok_or_else(|| ApiError::bad("name a slide of the job"))?;
    let project = job.spec.project.as_deref();
    let user = st.db.user_by_login(&job.spec.user).await?;
    let slides = vec![slide];
    let tags = st
        .tags_of(&user, project.unwrap_or_default(), &slides)
        .await;
    let tag = tags.into_iter().next().unwrap_or(Tag::STRICTEST);
    m.slides = slides;
    m.data = Some(tag);
    let allowed = crate::compute::allows(&b.allows, tag);
    if what == "copy" && !allowed {
        m.what = "refused";
        m.rule = format!("keep_allows of {} leaves out {tag}", b.to);
        let why = m.rule.clone();
        st.log_move(&login, project, &m).await?;
        return Err(ApiError::forbidden(why));
    }
    if what == "copy" {
        m.rule = format!("keep_allows of {} takes {tag}", b.to);
    }
    st.log_move(&login, project, &m).await?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize, utoipa::IntoParams)]
pub(crate) struct MovesQuery {
    /// One project's; without it, every project's (administrators).
    project: Option<String>,
    /// One slide's.
    slide: Option<String>,
    /// Entries before this id: `next` of the page before.
    before: Option<i64>,
    /// At most this many, 200 unless said.
    limit: Option<usize>,
}

/// Entries of the audit log looked through for one page.
const LOOK_THROUGH: usize = 20_000;

#[utoipa::path(
    get,
    path = "/api/v1/movements",
    tag = "admin",
    summary = "The movement log, newest first: slide data handed to other machines or copied, copies deleted, and what was refused. `next` is where to go on",
    params(MovesQuery),
    responses((status = 200, body = serde_json::Value, description = "`movements` and `next`"), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody))
)]
pub(crate) async fn movements(
    State(st): St,
    c: Caller,
    Query(q): Query<MovesQuery>,
) -> ApiResult<Json<Value>> {
    match &q.project {
        Some(p) => {
            let (_, access, _) = st.visible(&c.user, p).await?;
            access.check(Action::Manage).map_err(ApiError::forbidden)?;
        }
        None => require_admin(&c.user)?,
    }
    let limit = q.limit.unwrap_or(200).clamp(1, 1000);
    let wanted = |e: &AuditEntry| {
        e.action == MOVE
            && q.slide.as_deref().is_none_or(|s| {
                let slides = e.detail["slides"].as_array();
                slides.is_some_and(|l| l.iter().any(|x| x == s))
            })
    };
    let mut found: Vec<AuditEntry> = Vec::new();
    let mut before = q.before;
    let mut looked = 0;
    let mut next = None;
    while found.len() < limit && looked < LOOK_THROUGH {
        let page = st.db.audit_log(q.project.as_deref(), before, 1000).await?;
        looked += page.len();
        let last = page.len() < 1000;
        next = page.last().map(|e| e.id).filter(|_| !last);
        before = next;
        found.extend(page.into_iter().filter(|e| wanted(e)));
        if last {
            break;
        }
    }
    if found.len() > limit {
        found.truncate(limit);
        next = found.last().map(|e| e.id);
    }
    Ok(Json(json!({ "movements": found, "next": next })))
}

pub(crate) fn routes() -> Router<Arc<Server>> {
    Router::new()
        .route(
            "/api/v1/projects/{p}/data-tags",
            put(set_data_tags).get(data_tags),
        )
        .route("/api/v1/worker/jobs/{id}/moves", post(worker_move))
        .route("/api/v1/movements", get(movements))
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn tag(class: Class, sensitive: bool) -> Tag {
        Tag { class, sensitive }
    }

    fn kv(key: &str, value: &str) -> KeyValue {
        KeyValue {
            source: SOURCE.into(),
            key: key.into(),
            value: value.into(),
        }
    }

    #[test]
    fn the_stricter_tag_wins() {
        let a = tag(Class::Deidentified, true);
        let b = tag(Class::Limited, false);
        assert_eq!(a.stricter(b), tag(Class::Limited, true));
        assert!(!a.within(b) && !b.within(a));
        assert!(a.within(Tag::STRICTEST));
        assert_eq!(a.to_string(), "sensitive deidentified");
    }

    #[test]
    fn places_without_a_tag_are_identified_and_the_internet_public() {
        let of = |uri: &str| Tag::of_place(uri).class;
        assert_eq!(of("/srv/slides/a.svs"), Class::Identified);
        assert_eq!(of("loc://never-heard-of/a.svs"), Class::Identified);
        assert_eq!(of("https://example.org/a.svs"), Class::Identified);
        assert_eq!(of("s3://tcga-2-open/a.svs"), Class::Public);
    }

    #[test]
    fn a_slides_own_tag_only_makes_it_stricter() {
        let mut s = Slide {
            uri: "s3://tcga-2-open/a.svs".into(),
            ..Slide::default()
        };
        assert_eq!(Tag::of(&s), tag(Class::Public, false));
        s.metadata = vec![kv(CLASS, "limited"), kv(SENSITIVE, "yes")];
        assert_eq!(Tag::of(&s), tag(Class::Limited, true));
        // One that a newer version wrote, perhaps.
        s.metadata = vec![kv(CLASS, "secret")];
        assert_eq!(Tag::of(&s).class, Class::Identified);
        s.uri = "/srv/a.svs".into();
        s.metadata = vec![kv(CLASS, "public")];
        assert_eq!(Tag::of(&s).class, Class::Identified);
    }
}
