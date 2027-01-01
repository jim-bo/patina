//! Findings: something seen in a patient, with a mark on every image that
//! shows it, a CT slice and an H&E slide alike.
//!
//! - `GET  /api/v1/projects/{p}/findings` the project's findings;
//! - `POST .../findings` add one (name, color, marks);
//! - `PUT  .../findings/{f}` replace its name, colour and marks;
//! - `DELETE .../findings/{f}`;
//! - `POST .../findings/{f}/carry` look for it on another CT ([`crate::carry`]).
//!
//! A mark on a slide points at one of the slide's annotations, which stays
//! where annotations are kept. A mark on a scan is an outline or a line on
//! one slice, in that slice's pixels, kept here. A finding names no
//! patient: it is of the patient whose images its marks are on, so nothing
//! identifying is stored again. Nothing here says two marks are at the same
//! place in the body, only that a person called them one finding.
//!
//! Seeing findings needs the right to see the project. Making one needs the
//! right to annotate, and changing or deleting someone else's the right to
//! edit other people's annotations, as for annotations.

use axum::extract::{Path as UrlPath, State};
use axum::http::StatusCode;
use axum::routing::{get, put};
use axum::{Json, Router};
use patina_core::{Access, Action};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::db::FindingRow;
#[allow(unused_imports)]
use crate::error::ErrorBody;
use crate::error::{ApiError, ApiResult};
use crate::server::{Caller, Handle, Server, St, p_id};

const MAX_NAME: usize = 200;
const MAX_MARKS: usize = 100;
const MAX_POINTS: usize = 2000;
/// Most findings in one project.
const MAX_FINDINGS: usize = 5000;

/// How a finding looks on one image.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(tag = "on", rename_all = "lowercase", deny_unknown_fields)]
pub enum Mark {
    /// One of a project slide's annotations.
    Slide { slide: String, annotation: String },
    /// An outline, or a line, on one slice of a scan.
    Scan {
        /// `study:<Study Instance UID>` in the project's archive, or
        /// `idc:<series UUID>` in the Imaging Data Commons.
        scan: String,
        /// Series Instance UID.
        series: String,
        /// SOP Instance UID of the slice.
        instance: String,
        /// The slice's number, from 0 in patient order.
        slice: u32,
        /// Joined up; false for a line that measures a distance.
        closed: bool,
        /// Column and row in the slice's pixels.
        points: Vec<[f64; 2]>,
        /// Row then column spacing in mm, when the scan says.
        spacing: Option<[f64; 2]>,
        /// The project slide this outline is the place of, as a person
        /// judged it: zooming into it opens the slide. It does not mean that
        /// the slide is registered to the scan.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        slide: Option<String>,
        /// Set on a place a program found for the finding on another scan
        /// ([`crate::carry`]). It is a circle to look in, not an outline of
        /// the lesion, so it has no `spacing` and no size.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        carried: Option<Carried>,
    },
}

/// Where a mark that a program placed comes from.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Carried {
    /// Series Instance UID of the scan the finding was outlined on.
    pub from: String,
    /// The surroundings look much the same on both scans. False asks for a
    /// closer look.
    pub sure: bool,
    /// A person looked and says that the finding is there.
    #[serde(default)]
    pub checked: bool,
}

/// What a person sets on a finding.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Body {
    pub name: String,
    /// `#rrggbb`.
    pub color: String,
    pub marks: Vec<Mark>,
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[schema(as = FindingChange)]
pub(crate) struct Change {
    /// The revision this change was made from; a newer one is a conflict.
    base_revision: u64,
    finding: Body,
}

/// A finding as the API returns it.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct Finding {
    id: String,
    #[serde(flatten)]
    body: Body,
    owner: String,
    /// The caller may change it.
    editable: bool,
    revision: u64,
    created_at: String,
    updated_at: String,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct Findings {
    findings: Vec<Finding>,
    /// The caller may add findings here.
    can_add: bool,
    /// The caller may have a finding looked for on the patient's other CTs.
    can_carry: bool,
}

pub(crate) fn may_change(access: &Access, owner: &str) -> bool {
    access.allows(Action::Annotate)
        && (owner == access.user || access.allows(Action::EditOthersAnnotations))
}

fn out(row: FindingRow, access: &Access) -> ApiResult<Finding> {
    Ok(Finding {
        body: serde_json::from_str(&row.body).map_err(ApiError::internal)?,
        editable: may_change(access, &row.owner),
        id: row.id,
        owner: row.owner,
        revision: row.revision,
        created_at: row.created_at,
        updated_at: row.updated_at,
    })
}

impl Body {
    /// The body tidied, or what is wrong with it.
    pub(crate) fn checked(mut self) -> Result<Self, String> {
        self.name = self.name.trim().to_owned();
        if self.name.is_empty() || self.name.chars().count() > MAX_NAME {
            return Err(format!("a finding needs a name of 1 to {MAX_NAME} letters"));
        }
        let hex = self.color.strip_prefix('#').unwrap_or_default();
        if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("color must look like #ffb224".into());
        }
        if self.marks.is_empty() || self.marks.len() > MAX_MARKS {
            return Err(format!("a finding has 1 to {MAX_MARKS} marks"));
        }
        for m in &self.marks {
            m.check()?;
        }
        Ok(self)
    }
}

impl Mark {
    fn check(&self) -> Result<(), String> {
        let id = |what: &str, s: &str| {
            if s.is_empty() || s.len() > 200 {
                Err(format!("a mark needs its {what}"))
            } else {
                Ok(())
            }
        };
        match self {
            Self::Slide { slide, annotation } => {
                id("slide", slide)?;
                id("annotation", annotation)
            }
            Self::Scan {
                scan,
                series,
                instance,
                closed,
                points,
                spacing,
                slide,
                carried,
                ..
            } => {
                id("scan", scan)?;
                id("series", series)?;
                id("instance", instance)?;
                if !["study:", "idc:", "idc-nc:", "idc-2:"]
                    .iter()
                    .any(|k| scan.starts_with(k))
                {
                    return Err("scan must be study:<UID> or idc:<UUID>".into());
                }
                let least = if *closed { 3 } else { 2 };
                if points.len() < least || points.len() > MAX_POINTS {
                    return Err(format!("a mark has {least} to {MAX_POINTS} points"));
                }
                if points.iter().flatten().any(|v| !(0.0..=1e5).contains(v)) {
                    return Err("a mark's points must lie on the slice".into());
                }
                if spacing.is_some_and(|s| s.iter().any(|v| !(v.is_finite() && *v > 0.0))) {
                    return Err("spacing must be two sizes in mm".into());
                }
                if let Some(slide) = slide {
                    id("slide", slide)?;
                    if !closed {
                        return Err("a slide's place is an outline, not a line".into());
                    }
                }
                if let Some(c) = carried {
                    id("first scan", &c.from)?;
                    if spacing.is_some() || slide.is_some() || !closed {
                        return Err("a place carried over from another scan has no size".into());
                    }
                }
                Ok(())
            }
        }
    }
}

/// Refuse marks on images the project does not hold. Marks it had before
/// are left alone: an image may have been taken out since.
async fn on_images(
    st: &Server,
    h: &Handle,
    p: &str,
    marks: &[Mark],
    before: &[Mark],
) -> ApiResult<()> {
    for m in marks.iter().filter(|m| !before.contains(m)) {
        match m {
            Mark::Slide { slide, .. } => {
                h.store.get_slide(&p_id(h), slide).await?;
            }
            Mark::Scan { scan, slide, .. } => {
                if let Some(slide) = slide {
                    h.store.get_slide(&p_id(h), slide).await?;
                }
                if let Some(uid) = scan.strip_prefix("study:")
                    && !st.db.holds_dicom_study(p, uid).await?
                {
                    return Err(ApiError::not_found("that scan in this project"));
                }
            }
        }
    }
    Ok(())
}

pub(crate) async fn row_of(st: &Server, p: &str, f: &str) -> ApiResult<FindingRow> {
    st.db
        .finding(p, f)
        .await?
        .ok_or_else(|| ApiError::not_found(format!("finding {f}")))
}

pub(crate) fn check_owner(access: &Access, row: &FindingRow) -> ApiResult<()> {
    if row.owner != access.user {
        access
            .check(Action::EditOthersAnnotations)
            .map_err(ApiError::forbidden)?;
    }
    Ok(())
}

#[utoipa::path(
    get,
    path = "/api/v1/projects/{p}/findings",
    tag = "findings",
    summary = "A project's findings, with their marks on scans and slides",
    params(("p" = String, Path, description = "Project id")),
    responses((status = 200, body = Findings), (status = 401, description = "Not signed in", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn list(
    State(st): St,
    c: Caller,
    UrlPath(p): UrlPath<String>,
) -> ApiResult<Json<Findings>> {
    let (_, access, _) = st.visible(&c.user, &p).await?;
    Ok(Json(Findings {
        findings: st
            .db
            .findings(&p)
            .await?
            .into_iter()
            .map(|r| out(r, &access))
            .collect::<ApiResult<_>>()?,
        can_add: access.allows(Action::Annotate),
        can_carry: access.allows(Action::Annotate) && crate::anatomy::allowed(&st, &c).is_ok(),
    }))
}

#[utoipa::path(
    post,
    path = "/api/v1/projects/{p}/findings",
    tag = "findings",
    summary = "Add a finding",
    params(("p" = String, Path, description = "Project id")),
    request_body = Body,
    responses((status = 200, body = Finding), (status = 400, description = "Bad request", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "No such slide or scan here", body = ErrorBody))
)]
pub(crate) async fn create(
    State(st): St,
    c: Caller,
    UrlPath(p): UrlPath<String>,
    Json(b): Json<Body>,
) -> ApiResult<Json<Finding>> {
    let b = b.checked().map_err(ApiError::bad)?;
    let (h, _guard, access) = st.writable(&c.user, &p, Action::Annotate).await?;
    on_images(&st, &h, &p, &b.marks, &[]).await?;
    if st.db.findings(&p).await?.len() >= MAX_FINDINGS {
        return Err(ApiError::bad(format!(
            "a project holds at most {MAX_FINDINGS} findings"
        )));
    }
    let id = format!(
        "find-{}",
        &crate::auth::new_token()?.replace(['-', '_'], "x")[..12]
    );
    let text = serde_json::to_string(&b).map_err(ApiError::internal)?;
    st.db.insert_finding(&id, &p, &c.user.login, &text).await?;
    st.audit(
        &c.user,
        "finding_create",
        Some(&p),
        Some(&id),
        json!({ "finding": b }),
    )
    .await;
    Ok(Json(out(row_of(&st, &p, &id).await?, &access)?))
}

#[utoipa::path(
    put,
    path = "/api/v1/projects/{p}/findings/{f}",
    tag = "findings",
    summary = "Change a finding's name, colour and marks",
    params(("p" = String, Path, description = "Project id"), ("f" = String, Path, description = "Finding id")),
    request_body = Change,
    responses((status = 200, body = Finding), (status = 400, description = "Bad request", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody), (status = 409, description = "Changed since base_revision", body = ErrorBody))
)]
pub(crate) async fn change(
    State(st): St,
    c: Caller,
    UrlPath((p, f)): UrlPath<(String, String)>,
    Json(b): Json<Change>,
) -> ApiResult<Json<Finding>> {
    let new = b.finding.checked().map_err(ApiError::bad)?;
    let (h, _guard, access) = st.writable(&c.user, &p, Action::Annotate).await?;
    let row = row_of(&st, &p, &f).await?;
    check_owner(&access, &row)?;
    let old: Body = serde_json::from_str(&row.body).map_err(ApiError::internal)?;
    on_images(&st, &h, &p, &new.marks, &old.marks).await?;
    let text = serde_json::to_string(&new).map_err(ApiError::internal)?;
    if b.base_revision != row.revision || !st.db.update_finding(&f, row.revision, &text).await? {
        let mut e = ApiError::new(
            StatusCode::CONFLICT,
            "someone changed this finding meanwhile; read it again",
        );
        e.conflict = Some((b.base_revision, row.revision));
        return Err(e);
    }
    st.audit(
        &c.user,
        "finding_change",
        Some(&p),
        Some(&f),
        json!({ "from": old, "to": new }),
    )
    .await;
    Ok(Json(out(row_of(&st, &p, &f).await?, &access)?))
}

#[utoipa::path(
    delete,
    path = "/api/v1/projects/{p}/findings/{f}",
    tag = "findings",
    summary = "Delete a finding; annotations it points at stay on their slides",
    params(("p" = String, Path, description = "Project id"), ("f" = String, Path, description = "Finding id")),
    responses((status = 204, description = "Done"), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn delete(
    State(st): St,
    c: Caller,
    UrlPath((p, f)): UrlPath<(String, String)>,
) -> ApiResult<StatusCode> {
    let (_h, _guard, access) = st.writable(&c.user, &p, Action::Annotate).await?;
    let row = row_of(&st, &p, &f).await?;
    check_owner(&access, &row)?;
    st.db.delete_finding(&f).await?;
    let was: Value = serde_json::from_str(&row.body).map_err(ApiError::internal)?;
    st.audit(
        &c.user,
        "finding_delete",
        Some(&p),
        Some(&f),
        json!({ "finding": was }),
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}

pub fn routes() -> Router<std::sync::Arc<Server>> {
    Router::new()
        .route("/api/v1/projects/{p}/findings", get(list).post(create))
        .route(
            "/api/v1/projects/{p}/findings/{f}",
            put(change).delete(delete),
        )
}
