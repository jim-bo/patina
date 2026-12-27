//! What others did since you were last there: `GET /api/v1/news`, by project
//! and slide. The viewer says when a slide is opened (`/opened` in
//! `home.rs`) and left (`/left` here).

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use axum::extract::{Path as UrlPath, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};

use crate::error::ApiResult;
#[allow(unused_imports)]
use crate::error::ErrorBody;
use crate::server::{Caller, Server, St};
use crate::shares::Person;

/// What is new on one slide.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct SlideNews {
    /// Who changed it since you last had it open, the latest first.
    pub people: Vec<Person>,
    /// `note`, `annotation` or both.
    pub what: Vec<String>,
    /// When it last changed.
    pub at: String,
}

/// What is new, by project id and slide id. A project you have not opened a
/// slide of is left out: there all of it would be new.
#[derive(Debug, Clone, Default, Serialize, Deserialize, utoipa::ToSchema)]
pub struct News {
    pub projects: BTreeMap<String, BTreeMap<String, SlideNews>>,
}

#[utoipa::path(
    get,
    path = "/api/v1/news",
    tag = "home",
    summary = "What other people changed on slides since you last had them open",
    responses((status = 200, body = News), (status = 401, description = "Not signed in", body = ErrorBody))
)]
pub(crate) async fn news(State(st): St, c: Caller) -> ApiResult<Json<News>> {
    let mut out = News::default();
    for (project, rows) in st.db.news(c.user.id).await? {
        let Ok((_, access, h)) = st.visible(&c.user, &project).await else {
            continue;
        };
        let mut sights = HashMap::new();
        let mut slides: BTreeMap<String, SlideNews> = BTreeMap::new();
        for r in rows {
            // Not what they may not see yet.
            if !sights.contains_key(&r.slide) {
                let sight = st.sight(&c.user, &access, &project, &r.slide).await?;
                sights.insert(r.slide.clone(), sight);
            }
            if sights[&r.slide].hides(Some(&r.login), Some(&r.at)) {
                continue;
            }
            let s = slides.entry(r.slide).or_insert_with(|| SlideNews {
                people: Vec::new(),
                what: Vec::new(),
                at: r.at,
            });
            if !s.people.iter().any(|p| p.login == r.login) {
                s.people.push(Person {
                    login: r.login,
                    display_name: r.display_name,
                });
            }
            if !s.what.contains(&r.what) {
                s.what.push(r.what);
            }
        }
        // Slides that were taken out of the project since.
        let mut here = BTreeMap::new();
        for (id, s) in slides {
            if h.store.get_slide(&h.id, &id).await.is_ok() {
                here.insert(id, s);
            }
        }
        if !here.is_empty() {
            out.projects.insert(project, here);
        }
    }
    Ok(Json(out))
}

#[utoipa::path(
    post,
    path = "/api/v1/projects/{p}/slides/{s}/left",
    tag = "home",
    summary = "The viewer closed this slide: what changed while it was open has been seen",
    params(("p" = String, Path, description = "Project id"), ("s" = String, Path, description = "Slide id")),
    responses((status = 204, description = "Recorded"), (status = 401, description = "Not signed in", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn left(
    State(st): St,
    c: Caller,
    UrlPath((p, s)): UrlPath<(String, String)>,
) -> ApiResult<StatusCode> {
    st.visible(&c.user, &p).await?;
    st.db.slide_left(c.user.id, &p, &s).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub fn routes() -> Router<Arc<Server>> {
    Router::new()
        .route("/api/v1/news", get(news))
        .route("/api/v1/projects/{p}/slides/{s}/left", post(left))
}
