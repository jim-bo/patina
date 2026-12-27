//! Sharing a project with single people and with other groups, asking for
//! access, and finding people by name.
//!
//! A project's group decides who opens it to begin with. Sharing adds to
//! that, one project at a time: someone it is shared with sees that project
//! and nothing else of the group's. The levels are the groups' own
//! ([`PermissionLevel`]), and [`Server::access`] puts the two together, so
//! every route follows both.
//!
//! Only who may manage a project (its owner, a group owner, an
//! administrator) shares it, only in person (not through an agent), and
//! every change is in the audit log.

use std::sync::Arc;

use axum::extract::{Path as UrlPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use patina_core::{Access, Action, GroupRole, PermissionLevel};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::agents::Ai;
use crate::db::{Group, Member, ProjectRow, ShareTo, User};
#[allow(unused_imports)]
use crate::error::ErrorBody;
use crate::error::{ApiError, ApiResult};
use crate::server::{AGENT_HEADER, Caller, Config, Server, St};

/// How many people a search offers.
const FOUND: usize = 8;

/// `[sharing]` in the config file.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct SharingConfig {
    /// May a project be shared with people outside its group, and with
    /// other groups? Not set: yes, except in PHI mode, on a server with
    /// guests and on one for public datasets only.
    pub outside_group: Option<bool>,
}

/// Who projects can be shared with here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum Sharing {
    /// Anyone with an account, and any group.
    Anyone,
    /// The members of the project's own group.
    Group,
    /// Nobody: one account, or a server that takes no changes.
    Off,
}

impl Config {
    pub fn sharing(&self) -> Sharing {
        let guarded = self.phi_mode
            || self.guests.enabled
            || self.slides.sources == crate::limits::SlideSources::Catalog;
        if self.single_user.is_some() || self.read_only {
            Sharing::Off
        } else if self.sharing.outside_group.unwrap_or(!guarded) {
            Sharing::Anyone
        } else {
            Sharing::Group
        }
    }
}

/// A person, as others see them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct Person {
    pub login: String,
    pub display_name: String,
}

impl Person {
    /// What to call them: their display name, or the login without one.
    pub fn name(&self) -> &str {
        Some(self.display_name.trim())
            .filter(|n| !n.is_empty())
            .unwrap_or(&self.login)
    }
}

impl From<&User> for Person {
    fn from(u: &User) -> Self {
        Self {
            login: u.login.clone(),
            display_name: u.display_name.clone(),
        }
    }
}

/// Someone a project is shared with, or a group.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct Share {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<Person>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    pub level: PermissionLevel,
    /// The login of who shared it.
    pub by: String,
    pub at: String,
    /// It has no effect now: the server's `[sharing] outside_group` keeps
    /// projects inside their groups.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub paused: bool,
}

/// Someone who asked for access.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct AccessRequest {
    pub user: Person,
    pub at: String,
}

/// Who can open a project, and why.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct ProjectSharing {
    pub owner: Person,
    pub group: Group,
    /// How many people are in the group.
    pub group_size: usize,
    /// Who they are, for its members and administrators; empty for others.
    pub members: Vec<Member>,
    pub shares: Vec<Share>,
    /// Who asked for access, for those who may give it.
    pub requests: Vec<AccessRequest>,
    /// May you change this?
    pub may_share: bool,
    /// Why not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why_not: Option<String>,
    /// Who it can be shared with on this server.
    pub sharing: Sharing,
}

/// A person or a group: one of the two.
#[derive(Debug, Clone, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ShareWith {
    /// A login.
    #[serde(default)]
    user: Option<String>,
    /// A group's name.
    #[serde(default)]
    group: Option<String>,
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct NewShare {
    /// A login.
    #[serde(default)]
    user: Option<String>,
    /// A group's name.
    #[serde(default)]
    group: Option<String>,
    /// `read-only`, `read-annotate` or `read-write`.
    level: PermissionLevel,
}

/// `[sharing]` and the caller let this project be shared.
fn may_share(st: &Server, access: &Access) -> Result<(), String> {
    if st.config().sharing() == Sharing::Off {
        return Err("Projects can't be shared on this server.".into());
    }
    access.check(Action::Manage).map_err(|_| {
        format!(
            "Only {} or an owner of the group {} can share this project.",
            access.owner,
            access.group.as_deref().unwrap_or("")
        )
    })
}

/// Agents read who a project is shared with; people decide it.
fn in_person(headers: &HeaderMap, ai: Option<Extension<Ai>>) -> ApiResult<()> {
    if ai.is_some() || headers.contains_key(AGENT_HEADER) {
        return Err(ApiError::forbidden(
            "an agent can't share a project; a person does that in Patina",
        ));
    }
    Ok(())
}

async fn sharing_of(st: &Server, row: &ProjectRow, access: &Access) -> ApiResult<ProjectSharing> {
    let (owner, all, shares) = tokio::try_join!(
        st.db.user_by_login(&row.owner),
        st.db.members(row.group.id),
        st.db.shares(&row.uuid),
    )?;
    let sharing = st.config().sharing();
    let may = may_share(st, access);
    let mut out = ProjectSharing {
        owner: (&owner).into(),
        group: row.group.clone(),
        group_size: all.len(),
        members: Vec::new(),
        shares: Vec::new(),
        requests: Vec::new(),
        may_share: may.is_ok(),
        why_not: may.err(),
        sharing,
    };
    for s in shares {
        let person = Person {
            login: s.name.clone(),
            display_name: s.display_name,
        };
        let inside = match s.to {
            ShareTo::User(_) => all.iter().any(|m| m.login == s.name),
            ShareTo::Group(id) => id == row.group.id,
        };
        let is_user = matches!(s.to, ShareTo::User(_));
        match s.level {
            Some(level) => out.shares.push(Share {
                group: (!is_user).then_some(s.name),
                user: is_user.then_some(person),
                level,
                by: s.by,
                at: s.at,
                paused: !inside && sharing != Sharing::Anyone,
            }),
            None if out.may_share => out.requests.push(AccessRequest {
                user: person,
                at: s.at,
            }),
            None => {}
        }
    }
    if access.role.is_some() || access.admin {
        out.members = all;
    }
    Ok(out)
}

#[utoipa::path(
    get,
    path = "/api/v1/projects/{p}/shares",
    tag = "projects",
    summary = "Who can open a project, and why: its owner, its group, and who it is shared with",
    params(("p" = String, Path, description = "Project id")),
    responses((status = 200, body = ProjectSharing), (status = 401, description = "Not signed in", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn list(
    State(st): St,
    c: Caller,
    UrlPath(p): UrlPath<String>,
) -> ApiResult<Json<ProjectSharing>> {
    let (row, access, _) = st.visible(&c.user, &p).await?;
    Ok(Json(sharing_of(&st, &row, &access).await?))
}

/// The person or group named, for someone who may name it: a group only by
/// its members, so that nobody learns of one by guessing.
async fn find(
    st: &Server,
    caller: &User,
    user: Option<&str>,
    group: Option<&str>,
) -> ApiResult<(ShareTo, String, Option<User>)> {
    match (user, group) {
        (Some(login), None) => {
            let u = st.db.user_by_login(login.trim()).await?;
            Ok((ShareTo::User(u.id), u.login.clone(), Some(u)))
        }
        (None, Some(name)) => {
            let missing = || ApiError::not_found(format!("group {name}"));
            let g = st
                .db
                .group_by_name(name.trim())
                .await
                .map_err(|_| missing())?;
            if !caller.admin && st.db.role(g.id, caller.id).await?.is_none() {
                return Err(missing());
            }
            Ok((ShareTo::Group(g.id), g.name, None))
        }
        _ => Err(ApiError::bad("say one of user and group")),
    }
}

#[utoipa::path(
    put,
    path = "/api/v1/projects/{p}/shares",
    tag = "projects",
    summary = "Share a project with a person or a group, or change what they may do (its owner, group owners)",
    description = "Also answers a request for access. Refused for agents.",
    params(("p" = String, Path, description = "Project id")),
    request_body = NewShare,
    responses((status = 200, body = ProjectSharing), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn set(
    State(st): St,
    c: Caller,
    UrlPath(p): UrlPath<String>,
    headers: HeaderMap,
    ai: Option<Extension<Ai>>,
    Json(b): Json<NewShare>,
) -> ApiResult<Json<ProjectSharing>> {
    in_person(&headers, ai)?;
    let (row, access, _) = st.visible(&c.user, &p).await?;
    may_share(&st, &access).map_err(ApiError::forbidden)?;
    if b.level == PermissionLevel::Private {
        return Err(ApiError::bad(
            "share it to view (read-only), annotate (read-annotate) or edit (read-write)",
        ));
    }
    let (to, name, user) = find(&st, &c.user, b.user.as_deref(), b.group.as_deref()).await?;
    let group = &row.group;
    let inside = match &user {
        Some(u) => {
            if u.disabled {
                return Err(ApiError::bad(format!("{name}'s account is disabled")));
            }
            if u.login == row.owner {
                return Err(ApiError::bad(format!("{name} owns this project")));
            }
            let role = st.db.role(group.id, u.id).await?;
            if role == Some(GroupRole::Owner) {
                return Err(ApiError::bad(format!(
                    "{name} can do everything here already, as an owner of the group {}",
                    group.name
                )));
            }
            role.is_some()
        }
        None => to == ShareTo::Group(group.id),
    };
    if !inside && st.config().sharing() != Sharing::Anyone {
        return Err(ApiError::forbidden(format!(
            "On this server a project is shared only inside its group, and {name} is not in {}",
            group.name
        )));
    }
    if inside && b.level <= group.level {
        return Err(ApiError::bad(format!(
            "{name} can do that already: the group {} is {}",
            group.name,
            group.level.as_str()
        )));
    }
    st.db.set_share(&p, to, b.level, &c.user.login).await?;
    st.here.rules_changed();
    let kind = to.parts().0;
    st.audit(
        &c.user,
        "project_share",
        Some(&p),
        Some(&name),
        json!({ "with": kind, "level": b.level }),
    )
    .await;
    Ok(Json(sharing_of(&st, &row, &access).await?))
}

#[utoipa::path(
    post,
    path = "/api/v1/projects/{p}/shares/remove",
    tag = "projects",
    summary = "Stop sharing a project with a person or a group, or turn down a request",
    description = "Its owner and group owners may, and anyone for themselves. Refused for agents.",
    params(("p" = String, Path, description = "Project id")),
    request_body = ShareWith,
    responses((status = 204, description = "Done"), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn remove(
    State(st): St,
    c: Caller,
    UrlPath(p): UrlPath<String>,
    headers: HeaderMap,
    ai: Option<Extension<Ai>>,
    Json(b): Json<ShareWith>,
) -> ApiResult<StatusCode> {
    in_person(&headers, ai)?;
    let (_, access, _) = st.visible(&c.user, &p).await?;
    let leaving = b
        .user
        .as_deref()
        .is_some_and(|u| u.eq_ignore_ascii_case(&c.user.login));
    if !leaving {
        may_share(&st, &access).map_err(ApiError::forbidden)?;
    }
    // A group shared with before is found among the shares, so that who
    // manages the project can end it without being in the group.
    let row = st.db.shares(&p).await?.into_iter().find(|s| {
        let named = match s.to {
            ShareTo::User(_) => &b.user,
            ShareTo::Group(_) => &b.group,
        };
        named
            .as_ref()
            .is_some_and(|n| n.eq_ignore_ascii_case(&s.name))
    });
    let Some(row) = row else {
        return Err(ApiError::not_found("a share like that"));
    };
    st.db.remove_share(&p, row.to).await?;
    st.here.rules_changed();
    st.audit(
        &c.user,
        if row.level.is_some() {
            "project_unshare"
        } else {
            "access_declined"
        },
        Some(&p),
        Some(&row.name),
        json!({ "with": row.to.parts().0, "level": row.level }),
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}

/// The answer says nothing about whether there is such a project.
#[utoipa::path(
    post,
    path = "/api/v1/projects/{p}/access-request",
    tag = "projects",
    summary = "Ask for access to a project you have a link to",
    description = "The answer is the same whether or not there is such a project. Its owner and group owners see the request beside the project.",
    params(("p" = String, Path, description = "Project id")),
    responses((status = 204, description = "Asked, if there is such a project"), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Guests can't ask, nor on a server without sharing", body = ErrorBody))
)]
pub(crate) async fn ask(
    State(st): St,
    c: Caller,
    UrlPath(p): UrlPath<String>,
    headers: HeaderMap,
    ai: Option<Extension<Ai>>,
) -> ApiResult<StatusCode> {
    in_person(&headers, ai)?;
    if st.config().sharing() == Sharing::Off || st.db.is_guest(c.user.id).await? {
        return Err(ApiError::forbidden("you can't ask for access here"));
    }
    if let Some(row) = st.db.project(&p).await?
        && !st.access(&c.user, &row).await?.allows(Action::View)
        && st.db.ask_access(&p, c.user.id).await?
    {
        st.audit(&c.user, "access_asked", Some(&p), None, json!({}))
            .await;
    }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub(crate) struct PeopleQuery {
    q: String,
    #[serde(default)]
    project: Option<String>,
    #[serde(default)]
    group: Option<i64>,
}

/// People and groups that a search found.
#[derive(Debug, Default, Serialize, Deserialize, utoipa::ToSchema)]
pub struct Found {
    pub people: Vec<Person>,
    /// Names of groups you are in.
    pub groups: Vec<String>,
}

#[utoipa::path(
    get,
    path = "/api/v1/people",
    tag = "groups",
    summary = "Find people by name or login, to share a project with or add to a group",
    description = "For those who may do so: say which project or which group it is for. Guests and disabled accounts are left out.",
    params(("q" = String, Query, description = "Part of a name or login"), ("project" = Option<String>, Query, description = "The project to share (its owner, group owners): finds groups too"), ("group" = Option<i64>, Query, description = "The group to add to (its owners)")),
    responses((status = 200, body = Found), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn people(
    State(st): St,
    c: Caller,
    Query(q): Query<PeopleQuery>,
) -> ApiResult<Json<Found>> {
    let mut only: Option<Vec<Member>> = None;
    let mut groups = Vec::new();
    match (&q.project, q.group) {
        (Some(p), None) => {
            let (row, access, _) = st.visible(&c.user, p).await?;
            may_share(&st, &access).map_err(ApiError::forbidden)?;
            if st.config().sharing() == Sharing::Anyone {
                groups = if c.user.admin {
                    st.db.list_groups().await?
                } else {
                    let mine = st.db.memberships(c.user.id).await?;
                    mine.into_iter().map(|m| m.group).collect()
                };
            } else {
                only = Some(st.db.members(row.group.id).await?);
                groups.push(row.group);
            }
        }
        (None, Some(g)) => crate::server::require_group_owner(&st, &c.user, g).await?,
        _ => return Err(ApiError::bad("say one of project and group")),
    }
    let words = q.q.trim().to_lowercase();
    let mut found = Found::default();
    if words.is_empty() {
        return Ok(Json(found));
    }
    let fits = |s: &str| s.to_lowercase().contains(&words);
    for u in st.db.list_users().await? {
        if found.people.len() == FOUND {
            break;
        }
        if !u.disabled
            && u.id != c.user.id
            && (fits(&u.login) || fits(&u.display_name))
            && only
                .as_ref()
                .is_none_or(|all| all.iter().any(|m| m.login == u.login))
            && !st.db.is_guest(u.id).await?
        {
            found.people.push((&u).into());
        }
    }
    for g in groups {
        if fits(&g.name) && !st.db.is_personal_group(g.id).await? {
            found.groups.push(g.name);
        }
    }
    found.groups.truncate(FOUND);
    Ok(Json(found))
}

pub fn routes() -> Router<Arc<Server>> {
    Router::new()
        .route("/api/v1/projects/{p}/shares", get(list).put(set))
        .route("/api/v1/projects/{p}/shares/remove", post(remove))
        .route("/api/v1/projects/{p}/access-request", post(ask))
        .route("/api/v1/people", get(people))
}
