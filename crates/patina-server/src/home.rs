//! The home page's data: `GET /api/v1/home` and the `/home` page share
//! [`summary`], and the viewer reports the slides it opens with
//! `POST /api/v1/projects/{p}/slides/{s}/opened` so the page can offer
//! them again.

use crate::error::ErrorBody;
use std::collections::HashMap;
use std::sync::Arc;

use axum::extract::{Path as UrlPath, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use patina_core::Action;
use patina_core::home::{HomeAdmin, HomeHelp, HomeProject, HomeSummary, HomeUser, RecentSlide};

use crate::db::User;
use crate::error::{ApiError, ApiResult};
use crate::server::{Caller, Server, St};

/// How many recent slides the home page lists, besides "Continue".
const RECENT_SHOWN: usize = 12;

/// Everything on `user`'s home page. `origin` (such as
/// `https://patina.example.org`) makes the MCP address absolute.
pub(crate) async fn summary(st: &Server, user: &User, origin: &str) -> ApiResult<HomeSummary> {
    // Projects the user may see, with their names and slide counts.
    let mut projects = Vec::new();
    let mut names = HashMap::new();
    let asked = st.db.access_requests().await?;
    for row in st.db.projects().await? {
        let Ok((row, access, h)) = st.visible(user, &row.uuid).await else {
            continue;
        };
        let info = h
            .store
            .list_projects()
            .await?
            .into_iter()
            .next()
            .ok_or_else(|| ApiError::internal("empty project file"))?;
        names.insert(row.uuid.clone(), (info.name.clone(), h.clone()));
        projects.push(HomeProject {
            id: row.uuid.clone(),
            name: info.name,
            description: info.description,
            group: row.group.name.clone(),
            level: access
                .level_here()
                .unwrap_or(row.group.level)
                .as_str()
                .to_owned(),
            owner: row.owner.clone(),
            shared: access.role.is_none() && access.shared.is_some(),
            requests: asked
                .get(&row.uuid)
                .copied()
                .filter(|_| access.allows(Action::Manage)),
            slides: h.store.count_slides(&h.id).await.unwrap_or(0),
            last_opened: None,
        });
    }

    // Recent slides that still exist and are still visible.
    let mut recent = Vec::new();
    for (project, slide, at) in st.db.recent_opens(user.id).await? {
        if let Some(p) = projects.iter_mut().find(|p| p.id == project)
            && p.last_opened.is_none()
        {
            p.last_opened = Some(at.clone());
        }
        if recent.len() > RECENT_SHOWN {
            continue;
        }
        let Some((project_name, h)) = names.get(&project) else {
            continue;
        };
        let Ok(s) = h.store.get_slide(&h.id, &slide).await else {
            continue;
        };
        recent.push(RecentSlide {
            project,
            project_name: project_name.clone(),
            slide,
            slide_name: s.name,
            at,
        });
    }
    // Most recently opened first, then by name.
    projects.sort_by(|a, b| {
        b.last_opened
            .cmp(&a.last_opened)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    let continue_with = (!recent.is_empty()).then(|| recent.remove(0));

    let mut jobs: Vec<_> = st
        .jobs
        .list()
        .into_iter()
        .filter(|j| j.spec.user == user.login)
        .map(|j| j.status())
        .take(5)
        .collect();
    // Which slide each was for, while it is there and may be seen.
    for j in &mut jobs {
        if let (Some(p), Some(s)) = (&j.project, &j.slide)
            && let Some((_, h)) = names.get(p)
            && let Ok(s) = h.store.get_slide(&h.id, s).await
        {
            j.slide_name = Some(s.name);
        }
    }

    let admin = if user.admin {
        Some(HomeAdmin {
            users: st.db.list_users().await?.len(),
            groups: st.db.list_groups().await?.len(),
            providers: st.sso.providers().into_iter().map(|p| p.id).collect(),
        })
    } else {
        None
    };

    Ok(HomeSummary {
        server: st.config().name.clone(),
        user: HomeUser {
            login: user.login.clone(),
            name: user.display_name.clone(),
            admin: user.admin,
        },
        continue_with,
        work: crate::workflows::my_work_for(st, user).await?,
        studies: crate::studies::studies_for(st, user).await?,
        jobs,
        projects,
        recent,
        help: HomeHelp {
            docs: st.site.docs_link(),
            mcp: format!("{}/mcp", origin.trim_end_matches('/')),
        },
        admin,
    })
}

/// This server's address as the caller reached it: `public_url`, else
/// the request's `Host` with the scheme the server speaks.
pub(crate) fn origin(st: &Server, headers: &axum::http::HeaderMap) -> String {
    if let Some(u) = &st.config().public_url {
        return u.trim_end_matches('/').to_owned();
    }
    let host = headers
        .get(axum::http::header::HOST)
        .and_then(|h| h.to_str().ok())
        .unwrap_or("localhost");
    let scheme = if st.config().sessions.secure {
        "https"
    } else {
        "http"
    };
    format!("{scheme}://{host}")
}

/// `GET /api/v1/home`.
#[utoipa::path(
    get,
    path = "/api/v1/home",
    tag = "home",
    summary = "Everything on your home page: continue, work, projects, recent slides, help",
    responses((status = 200, body = HomeSummary), (status = 401, description = "Not signed in", body = ErrorBody))
)]
pub(crate) async fn home(
    State(st): St,
    c: Caller,
    headers: axum::http::HeaderMap,
) -> ApiResult<Json<HomeSummary>> {
    let origin = origin(&st, &headers);
    Ok(Json(summary(&st, &c.user, &origin).await?))
}

/// What the viewer is told on opening a slide.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, utoipa::ToSchema)]
pub struct Opened {
    /// When you last had it open before now, to mark what is new since;
    /// `null` the first time.
    pub before: Option<String>,
}

/// `POST /api/v1/projects/{p}/slides/{s}/opened`: the viewer opened the
/// slide. Anyone who may see the project may say so.
#[utoipa::path(
    post,
    path = "/api/v1/projects/{p}/slides/{s}/opened",
    tag = "home",
    summary = "The viewer opened this slide (for Continue and Recent slides)",
    params(("p" = String, Path, description = "Project id"), ("s" = String, Path, description = "Slide id")),
    responses((status = 200, description = "Recorded", body = Opened), (status = 401, description = "Not signed in", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn opened(
    State(st): St,
    c: Caller,
    UrlPath((p, s)): UrlPath<(String, String)>,
) -> ApiResult<Json<Opened>> {
    let (_, _, h) = st.visible(&c.user, &p).await?;
    h.store.get_slide(&h.id, &s).await?;
    st.db.record_open(c.user.id, &p, &s).await?;
    let before = st.db.slide_opened(c.user.id, &p, &s).await?;
    Ok(Json(Opened { before }))
}

pub fn routes(server: Arc<Server>) -> Router {
    Router::new()
        .route("/api/v1/home", get(home))
        .route("/api/v1/projects/{p}/slides/{s}/opened", post(opened))
        .with_state(server)
}
