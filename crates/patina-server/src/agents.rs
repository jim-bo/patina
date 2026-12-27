//! Which AI agents may see slides that can hold patient data.
//!
//! An administrator records each AI connection the institution has approved
//! for patient data ([`crate::db::AiConnection`]: what it is, under which
//! agreement, approved by whom) and issues tokens for it. **The token is how
//! the server knows which AI is asking**: MCP clients name themselves, and
//! any program can claim any name. Patina keeps the approval; it cannot
//! check that it is true, nor that the token went into the program it was
//! issued for.
//!
//! With `[agents] phi = "approved"`, any other agent gets only slides that
//! are de-identified or from a public dataset, and a project's lists only
//! while every slide in it is. A slide nobody has looked at counts as
//! holding PHI.
//!
//! **Where it hooks in.** One middleware ([`gate`]) in front of every
//! route. [`scope`] says what each route shows, and a route it does not know
//! is refused. The access log keeps each refusal as `agent.refused`.

use std::sync::Arc;

use axum::body::Body;
use axum::extract::{MatchedPath, Path as UrlPath, RawPathParams, State};
use axum::http::{HeaderValue, Method, Request, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, RequestExt, Router};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::access_log::AccessEntry;
use crate::auth;
use crate::db::{AiConnection, Db, NewAiConnection};
#[allow(unused_imports)]
use crate::error::ErrorBody;
use crate::error::{ApiError, ApiResult};
use crate::server::{AGENT_HEADER, Caller, Server, St, p_id, require_admin};

/// `[agents]` in the config file.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct AgentsConfig {
    /// Off: `/mcp` and every other request by an agent is refused.
    pub enabled: bool,
    pub phi: AgentPhi,
    /// Let any agent see slides on which the automatic PHI check found
    /// nothing, though no person has looked at them.
    pub checked_is_enough: bool,
}

/// Which agents may see slides that can hold PHI.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AgentPhi {
    /// Any agent sees what its user may.
    #[default]
    Any,
    /// Only the AI connections an administrator approved.
    Approved,
}

impl Default for AgentsConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            phi: AgentPhi::Any,
            checked_is_enough: false,
        }
    }
}

impl AgentsConfig {
    /// As `GET /api/v1/server` says it: `off`, `any` or `approved`.
    pub fn name(&self) -> &'static str {
        match (self.enabled, self.phi) {
            (false, _) => "off",
            (true, AgentPhi::Any) => "any",
            (true, AgentPhi::Approved) => "approved",
        }
    }

    /// Whether a slide with this PHI status is safe for any agent.
    pub fn cleared(&self, phi: &str) -> bool {
        matches!(phi, "deidentified" | patina_core::setup::PUBLIC_SOURCE)
            || (self.checked_is_enough && phi == "no_findings")
    }
}

/// `[agents]` and the approvals kept in one computer's data folder, for the
/// desktop app: it and `patina serve` go by the same file and the same
/// database, so an AI is approved once for both.
pub struct Local {
    dir: std::path::PathBuf,
    pub config: AgentsConfig,
    db: std::sync::OnceLock<Db>,
}

impl Local {
    /// The settings in `dir`. With a `server.toml` that cannot be read, no
    /// agent counts as approved for less than it asks: the strict setting
    /// holds, and the second value says why.
    pub fn load(dir: &std::path::Path) -> (Self, Option<String>) {
        let (config, why) = match local_config(dir) {
            Ok(c) => (c, None),
            Err(e) => (
                AgentsConfig {
                    phi: AgentPhi::Approved,
                    ..Default::default()
                },
                Some(e),
            ),
        };
        let local = Self {
            dir: dir.to_owned(),
            config,
            db: std::sync::OnceLock::new(),
        };
        (local, why)
    }

    /// The approved AI connection `token` belongs to, while the approval
    /// and the token last. Looked up at every call, so ending one works at
    /// once.
    pub async fn approved(&self, token: &str) -> Option<i64> {
        if self.db.get().is_none() {
            if !self.dir.join("server.db").is_file() {
                return None;
            }
            match Db::open(&self.dir) {
                Ok(db) => drop(self.db.set(db)),
                Err(e) => log::error!("AI approvals: {e}"),
            }
        }
        let db = self.db.get()?;
        let hash = auth::token_hash(token);
        let found = match db.user_for_token(&hash).await {
            Ok(Some(_)) => db.ai_of_token(&hash).await,
            Ok(None) => Ok(None),
            Err(e) => Err(e),
        };
        match found {
            Ok(Some((id, true))) => Some(id),
            Ok(_) => None,
            Err(e) => {
                log::error!("AI approvals: {e}");
                None
            }
        }
    }
}

/// `[agents]` in the `server.toml` of a data folder. PHI mode asks for
/// approval whatever the rest says.
pub(crate) fn local_config(dir: &std::path::Path) -> Result<AgentsConfig, String> {
    let f = dir.join("server.toml");
    if !f.is_file() {
        return Ok(AgentsConfig::default());
    }
    let file = crate::oidc::ServerFile::load(&f)?;
    let mut agents = file.agents;
    if file.server.phi_mode {
        agents.phi = AgentPhi::Approved;
    }
    Ok(agents)
}

/// Marks the requests `/mcp` makes for an agent. It lives beside the
/// request, not in it, so nothing outside the server can set it.
#[derive(Clone, Copy)]
pub(crate) struct ViaMcp;

/// The approved AI connection a request comes from.
#[derive(Clone, Copy)]
pub(crate) struct Ai(pub i64);

/// What a route shows, for an agent that is not approved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// No slide, study or person's data.
    Open,
    /// One slide's (`{p}` and `{s}`).
    Slide,
    /// A project's (`{p}`).
    Project,
    /// The project's patients: also those of its DICOM archive.
    Patients,
    /// One image file's (`{i}`).
    Image,
    /// One job's (`{id}`).
    Job,
    /// Anything might be in it.
    Closed,
}

/// What a request to `route` (its template) shows.
pub fn scope(method: &Method, route: &str) -> Scope {
    match route {
        "/api/v1/server"
        | "/api/v1/me"
        | "/api/v1/terms"
        | "/api/v1/openapi.json"
        | "/api/v1/projects"
        | "/api/v1/projects/{p}/access"
        | "/api/v1/groups"
        | "/api/v1/patient-fields"
        | "/api/v1/workflow-templates"
        | "/api/v1/workflow-templates/{t}"
        | "/api/v1/workflow-templates/check" => return Scope::Open,
        "/api/v1/jobs/{id}" | "/api/v1/jobs/{id}/cancel" => return Scope::Job,
        // A study's descriptions and pixels have no PHI status to go by.
        // Copying a public study in shows nothing of the others.
        "/api/v1/projects/{p}/dicomweb/idc" => return Scope::Project,
        r if r.starts_with("/api/v1/projects/{p}/dicomweb/")
            || r.starts_with("/api/v1/projects/{p}/anatomy")
            || r.starts_with("/api/v1/projects/{p}/features") =>
        {
            return Scope::Closed;
        }
        // Names scans and says what was seen in them.
        r if r.starts_with("/api/v1/projects/{p}/findings") => return Scope::Closed,
        // Names deleted slides, whose status is gone.
        "/api/v1/projects/{p}/trash" | "/api/v1/projects/{p}/trash/{entry}/restore" => {
            return Scope::Closed;
        }
        r if r.starts_with("/api/v1/images/{i}/") => return Scope::Image,
        r if r.starts_with("/api/v1/projects/{p}/slides/{s}") => return Scope::Slide,
        r if r.starts_with("/api/v1/projects/{p}/patient-data")
            || r.starts_with("/api/v1/projects/{p}/clinical")
            // The cases of a run over scans are Patient IDs.
            || r.starts_with("/api/v1/projects/{p}/workflows") =>
        {
            return Scope::Patients;
        }
        r if r.starts_with("/api/v1/projects/{p}") => return Scope::Project,
        _ => {}
    }
    // Public datasets, and models from where they are published.
    if route.starts_with("/api/v1/catalog")
        || route.starts_with("/api/v1/idc/")
        || (route.starts_with("/api/v1/analysis/") && *method == Method::GET)
        || route == "/api/v1/analysis/models/download"
    {
        return Scope::Open;
    }
    Scope::Closed
}

const HOW: &str = "This server shows patient data only to AI connections its administrator has \
                   approved, and this one is not. Ask the administrator for an approved token.";

/// Middleware: hold agents to `[agents]`, and approved connections to
/// `/mcp`. People and programs acting as themselves pass straight through.
pub(crate) async fn gate(
    State(st): State<Arc<Server>>,
    mut req: Request<Body>,
    next: Next,
) -> Response {
    let hash = crate::server::request_token_hash(req.headers(), req.uri().path());
    let ai = match hash.as_deref() {
        Some(h) => match st.db.ai_of_token(h).await {
            Ok(a) => a,
            Err(e) => return ApiError::from(e).into_response(),
        },
        None => None,
    };
    if ai.is_none() && !req.headers().contains_key(AGENT_HEADER) {
        return next.run(req).await;
    }
    let route = req
        .extensions()
        .get::<MatchedPath>()
        .map(|m| m.as_str().to_owned())
        .unwrap_or_default();
    let params: Vec<(String, String)> = match req.extract_parts::<RawPathParams>().await {
        Ok(p) => p
            .iter()
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .collect(),
        Err(_) => Vec::new(),
    };
    let refused = match ai {
        Some((_, active)) => approved(&st, &req, &route, active),
        None => unapproved(&st, req.method(), &route, &params).await,
    };
    if let Err(e) = refused {
        // Who was told no, and about what, for whoever reviews the log.
        if let Some(h) = hash
            && let Some(log) = &st.access
            && let Ok(Some(user)) = st.db.user_for_token(&h).await
        {
            let param = |k: &str| params.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
            let entry = AccessEntry {
                actor: user.login,
                session: h.chars().take(16).collect(),
                client: crate::access_log::client(req.headers()),
                agent: true,
                action: "agent.refused".into(),
                project: param("p"),
                target: param("s").or_else(|| param("study")).or_else(|| param("i")),
                detail: json!({ "route": route, "ai": ai.map(|(id, _)| id) }),
                ..AccessEntry::default()
            };
            if let Err(e) = log.write_once(entry).await {
                log::error!("{e}");
            }
        }
        return e.into_response();
    }
    if let Some((id, _)) = ai {
        req.headers_mut()
            .insert(AGENT_HEADER, HeaderValue::from_static("1"));
        req.extensions_mut().insert(Ai(id));
    }
    next.run(req).await
}

fn off() -> ApiError {
    ApiError::forbidden("AI agents are turned off on this server")
}

/// A token of an approved connection is for `/mcp`, and for the files its
/// replies link to. Elsewhere it could sign in as the person or approve
/// another connection.
fn approved(st: &Server, req: &Request<Body>, route: &str, active: bool) -> ApiResult<()> {
    if !st.config().agents.enabled {
        return Err(off());
    }
    if !active {
        return Err(ApiError::forbidden(
            "the approval of this AI connection has ended; ask the server's administrator",
        ));
    }
    let reads = matches!(*req.method(), Method::GET | Method::HEAD);
    if req.extensions().get::<ViaMcp>().is_some()
        || (reads && route.starts_with("/api/v1/projects/{p}"))
    {
        return Ok(());
    }
    Err(ApiError::forbidden(
        "this token is for an AI connection and works at /mcp only",
    ))
}

async fn unapproved(
    st: &Arc<Server>,
    method: &Method,
    route: &str,
    params: &[(String, String)],
) -> ApiResult<()> {
    let cfg = &st.config().agents;
    if !cfg.enabled {
        return Err(off());
    }
    if cfg.phi == AgentPhi::Any {
        return Ok(());
    }
    let param = |k: &str| {
        params
            .iter()
            .find(|(n, _)| n == k)
            .map(|(_, v)| v.as_str())
            .unwrap_or_default()
    };
    match scope(method, route) {
        Scope::Open => Ok(()),
        Scope::Slide => slide_ok(st, param("p"), param("s")).await,
        Scope::Project => project_ok(st, param("p")).await,
        Scope::Patients => {
            project_ok(st, param("p")).await?;
            archive_ok(st, param("p")).await
        }
        Scope::Image => match st.db.image(param("i")).await? {
            Some(i) if cfg.cleared(&i.phi) => Ok(()),
            _ => Err(ApiError::forbidden(format!(
                "this image may hold patient data. {HOW}"
            ))),
        },
        Scope::Job => match job(st, param("id")).await {
            Some(j) => match (&j.spec.project, &j.spec.slide) {
                (Some(p), Some(s)) => slide_ok(st, p, s).await,
                (Some(p), None) => project_ok(st, p).await,
                // Downloads of models and public studies.
                (None, _) => Ok(()),
            },
            // The route says it is not there.
            None => Ok(()),
        },
        Scope::Closed => Err(ApiError::forbidden(format!(
            "this could show patient data. {HOW}"
        ))),
    }
}

async fn job(st: &Server, id: &str) -> Option<std::sync::Arc<crate::jobs::Job>> {
    let id = id.to_owned();
    st.jobs.run(move |jobs| jobs.get(&id)).await
}

async fn slide_ok(st: &Server, p: &str, s: &str) -> ApiResult<()> {
    let phi = st.db.phi(p, s).await?;
    if st.config().agents.cleared(&phi) {
        return Ok(());
    }
    Err(ApiError::forbidden(format!(
        "this slide may hold patient data (PHI status: {phi}). {HOW}"
    )))
}

/// A project's lists name its slides and cases, so every slide counts.
async fn project_ok(st: &Arc<Server>, p: &str) -> ApiResult<()> {
    let Some(row) = st.db.project(p).await? else {
        // The route says it is not there.
        return Ok(());
    };
    let h = st.handle(&row, &row.owner).await?;
    let states = st.db.phi_states(p).await?;
    let slides = h.store.list_slides(&p_id(&h)).await?;
    let held = slides
        .iter()
        .filter(|s| {
            let phi = states.get(&s.id).map_or("unknown", |f| f.0.as_str());
            !st.config().agents.cleared(phi)
        })
        .count();
    if held == 0 {
        return Ok(());
    }
    Err(ApiError::forbidden(format!(
        "{held} of this project's {} slides may hold patient data, and its lists name them. {HOW}",
        slides.len()
    )))
}

/// A scan's Patient ID has no PHI status to go by, unless it came from a
/// public source.
async fn archive_ok(st: &Server, p: &str) -> ApiResult<()> {
    for study in st.db.dicom_studies(p).await? {
        if !st.db.dicom_study_is_public(&study).await? {
            return Err(ApiError::forbidden(format!(
                "this project's DICOM archive may hold patient data, and its patients are listed by Patient ID. {HOW}"
            )));
        }
    }
    Ok(())
}

// ---- approvals ----

/// The longest a token of an AI connection may last.
const MAX_DAYS: u32 = 366;

/// Check and tidy what an administrator gave.
pub(crate) fn check(mut c: NewAiConnection) -> Result<NewAiConnection, String> {
    for (name, v) in [
        ("name", &mut c.name),
        ("service", &mut c.service),
        ("agreement", &mut c.agreement),
        ("approved_by", &mut c.approved_by),
    ] {
        *v = v.trim().to_owned();
        if v.is_empty() {
            return Err(format!("{name} is missing"));
        }
    }
    if let Some(t) = &c.expires_at {
        let t = crate::access_log::time(t)?;
        if t <= crate::db::now() {
            return Err(format!("the approval ends at {t}, which has passed"));
        }
        c.expires_at = Some(t);
    }
    Ok(c)
}

/// Issue a token with which connection `id` acts for `login`. Only its hash
/// is kept.
pub async fn issue(db: &Db, id: i64, login: &str, days: u32) -> Result<(String, String), String> {
    let e = |e: patina_core::PatinaError| e.to_string();
    if !(1..=MAX_DAYS).contains(&days) {
        return Err(format!("days must be 1 to {MAX_DAYS}"));
    }
    let c = db.ai_connection(id).await.map_err(e)?;
    if !c.active {
        return Err(format!("the approval of {} has ended", c.name));
    }
    let user = db.user_by_login(login).await.map_err(e)?;
    if user.disabled {
        return Err(format!("the account {login} is disabled"));
    }
    let until = patina_core::time::now_secs().unwrap_or(0) + i64::from(days) * 86_400;
    let mut until = patina_core::time::rfc3339(until);
    if let Some(end) = c.expires_at.filter(|end| *end < until) {
        until = end;
    }
    let token = auth::new_token().map_err(e)?;
    db.add_ai_token(
        id,
        user.id,
        &auth::token_hash(&token),
        &format!("AI: {}", c.name),
        &until,
    )
    .await
    .map_err(e)?;
    Ok((token, until))
}

#[utoipa::path(
    get,
    path = "/api/v1/ai-connections",
    tag = "agents",
    summary = "AI connections approved for patient data, ended ones included (administrators)",
    responses((status = 200, body = Vec<AiConnection>), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody))
)]
pub(crate) async fn list(State(st): St, c: Caller) -> ApiResult<Json<Vec<AiConnection>>> {
    require_admin(&c.user)?;
    Ok(Json(st.db.ai_connections().await?))
}

#[utoipa::path(
    post,
    path = "/api/v1/ai-connections",
    tag = "agents",
    summary = "Record that an AI connection is approved for patient data (administrators)",
    request_body = NewAiConnection,
    responses((status = 200, body = AiConnection), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody))
)]
pub(crate) async fn add(
    State(st): St,
    c: Caller,
    Json(b): Json<NewAiConnection>,
) -> ApiResult<Json<AiConnection>> {
    require_admin(&c.user)?;
    let b = check(b).map_err(ApiError::bad)?;
    let a = st.db.add_ai_connection(&b, &c.user.login).await?;
    st.audit(
        &c.user,
        "ai_approve",
        None,
        Some(&a.id.to_string()),
        json!(b),
    )
    .await;
    Ok(Json(a))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct NewAiToken {
    /// Whom the AI acts for: it can do only what this person may.
    login: String,
    /// How long the token works (default 90, at most 366). It never
    /// outlasts the approval.
    #[serde(default = "days")]
    days: u32,
}

fn days() -> u32 {
    90
}

#[derive(Serialize, utoipa::ToSchema)]
pub(crate) struct IssuedAiToken {
    /// Shown this once.
    token: String,
    expires_at: String,
}

#[utoipa::path(
    post,
    path = "/api/v1/ai-connections/{id}/tokens",
    tag = "agents",
    summary = "Issue a token with which an approved AI connection acts for a person at /mcp (administrators)",
    params(("id" = i64, Path, description = "AI connection id")),
    request_body = NewAiToken,
    responses((status = 200, body = IssuedAiToken), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody))
)]
pub(crate) async fn add_token(
    State(st): St,
    c: Caller,
    UrlPath(id): UrlPath<i64>,
    Json(b): Json<NewAiToken>,
) -> ApiResult<Json<IssuedAiToken>> {
    require_admin(&c.user)?;
    let (token, expires_at) = issue(&st.db, id, &b.login, b.days)
        .await
        .map_err(ApiError::bad)?;
    st.audit(
        &c.user,
        "ai_token",
        None,
        Some(&id.to_string()),
        json!({ "login": b.login, "expires_at": expires_at }),
    )
    .await;
    Ok(Json(IssuedAiToken { token, expires_at }))
}

#[utoipa::path(
    post,
    path = "/api/v1/ai-connections/{id}/end",
    tag = "agents",
    summary = "End an AI connection's approval: its tokens stop working at once (administrators)",
    params(("id" = i64, Path, description = "AI connection id")),
    responses((status = 200, body = AiConnection), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn end(
    State(st): St,
    c: Caller,
    UrlPath(id): UrlPath<i64>,
) -> ApiResult<Json<AiConnection>> {
    require_admin(&c.user)?;
    st.db.ai_connection(id).await?;
    st.db.end_ai_connection(id, &c.user.login).await?;
    st.audit(&c.user, "ai_end", None, Some(&id.to_string()), json!({}))
        .await;
    Ok(Json(st.db.ai_connection(id).await?))
}

pub(crate) fn routes() -> Router<Arc<Server>> {
    Router::new()
        .route("/api/v1/ai-connections", get(list).post(add))
        .route("/api/v1/ai-connections/{id}/tokens", post(add_token))
        .route("/api/v1/ai-connections/{id}/end", post(end))
}

/// Refuse `/mcp` itself, before any tool runs.
pub(crate) async fn mcp_refusal(st: &Server, token_hash: &str) -> Option<Response> {
    let e = if !st.config().agents.enabled {
        off()
    } else {
        match st.db.ai_of_token(token_hash).await {
            Ok(Some((_, false))) => ApiError::new(
                StatusCode::FORBIDDEN,
                "the approval of this AI connection has ended; ask the server's administrator",
            ),
            Ok(_) => return None,
            Err(e) => ApiError::from(e),
        }
    };
    Some(e.into_response())
}
