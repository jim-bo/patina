//! Scans of public studies in a project ([`patina_core::scans`]), and the
//! images that patient data is joined to: slides, those scans, and the
//! studies of the project's DICOM archive.

use axum::Json;
use axum::extract::{Path as UrlPath, State};
use axum::http::StatusCode;
use patina_core::Action;
use patina_core::project::{Slide, SlideQuery};
use patina_core::scans::{self, ScanSet};
use serde_json::{Value, json};

use crate::db::User;
use crate::dicomweb::blocking_api;
use crate::error::{ApiError, ApiResult, ErrorBody};
use crate::server::{Caller, Handle, Server, St, p_id};

/// Every image of the project that can have a patient. A study of the
/// archive is `study:<UID>` and its patient the Patient ID.
pub(crate) async fn images_of(st: &Server, h: &Handle, p: &str) -> ApiResult<Vec<Slide>> {
    let mut out = h
        .store
        .query_slides(&p_id(h), &SlideQuery::default())
        .await?;
    out.extend(scans::as_images(&h.store.list_scans(&p_id(h)).await?));
    let held = st.db.dicom_studies(p).await?;
    if !held.is_empty() {
        let archive = st.archive()?;
        out.extend(
            blocking_api(move || {
                let studies = held.iter().filter_map(|uid| match archive.study(uid) {
                    Ok(s) => Some(scans::image(
                        &format!("study:{uid}"),
                        &s.study_description,
                        &s.patient_id,
                        "",
                    )),
                    Err(e) => {
                        log::warn!("no patient for a study of the archive: {e}");
                        None
                    }
                });
                Ok(studies.collect::<Vec<_>>())
            })
            .await?,
        );
    }
    Ok(out)
}

/// Add scans to those the project has of the same dataset. Returns how many
/// were new.
pub(crate) async fn add(st: &Server, user: &User, p: &str, set: ScanSet) -> ApiResult<usize> {
    let (h, _g, _) = st.writable(user, p, Action::Organise).await?;
    let old = h.store.list_scans(&p_id(&h)).await?;
    let mut all = set.clone();
    let new = match old.into_iter().find(|s| s.catalog == set.catalog) {
        Some(had) => {
            all.scans = had.scans;
            all.add(set.scans)
        }
        None => all.scans.len(),
    };
    if new > 0 {
        h.store.save_scans(&p_id(&h), &all).await?;
    }
    Ok(new)
}

#[utoipa::path(
    get,
    path = "/api/v1/projects/{p}/scans",
    tag = "scans",
    summary = "The project's scans of public studies, by catalog dataset",
    description = "They are read from where they are published. Scans that were sent to the project are in its DICOM archive (`/dicomweb/studies`).",
    params(("p" = String, Path, description = "Project id")),
    responses((status = 200, body = Vec<ScanSet>), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn list(
    State(st): St,
    c: Caller,
    UrlPath(p): UrlPath<String>,
) -> ApiResult<Json<Vec<ScanSet>>> {
    let (_, _, h) = st.visible(&c.user, &p).await?;
    Ok(Json(h.store.list_scans(&p_id(&h)).await?))
}

#[utoipa::path(
    put,
    path = "/api/v1/projects/{p}/scans/{catalog}",
    tag = "scans",
    summary = "Set which scans of a catalog dataset the project has",
    params(("p" = String, Path, description = "Project id"), ("catalog" = String, Path, description = "Catalog dataset id")),
    request_body = ScanSet,
    responses((status = 200, body = ScanSet), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn save(
    State(st): St,
    c: Caller,
    UrlPath((p, catalog)): UrlPath<(String, String)>,
    Json(set): Json<ScanSet>,
) -> ApiResult<Json<ScanSet>> {
    if set.catalog != catalog {
        return Err(ApiError::bad("the scans are of another dataset"));
    }
    set.check().map_err(ApiError::bad)?;
    let (h, _g, _) = st.writable(&c.user, &p, Action::Organise).await?;
    let stored = h.store.save_scans(&p_id(&h), &set).await?;
    let n = json!({ "scans": stored.scans.len() });
    st.audit(&c.user, "scans_save", Some(&p), Some(&catalog), n)
        .await;
    Ok(Json(stored))
}

#[utoipa::path(
    delete,
    path = "/api/v1/projects/{p}/scans/{catalog}",
    tag = "scans",
    summary = "Remove a catalog dataset's scans from the project",
    params(("p" = String, Path, description = "Project id"), ("catalog" = String, Path, description = "Catalog dataset id")),
    responses((status = 204, description = "Done"), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn delete(
    State(st): St,
    c: Caller,
    UrlPath((p, catalog)): UrlPath<(String, String)>,
) -> ApiResult<StatusCode> {
    let (h, _g, _) = st.writable(&c.user, &p, Action::Organise).await?;
    h.store.delete_scans(&p_id(&h), &catalog).await?;
    st.audit(
        &c.user,
        "scans_remove",
        Some(&p),
        Some(&catalog),
        Value::Null,
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}
