//! WADO-RS frames and rendered images (step S4 of docs/dicom-server.md),
//! what viewers such as OHIF ask for to show a study.
//!
//! Frames come as `multipart/related; type="application/octet-stream"`,
//! one part per frame, each naming its transfer syntax. A caller that
//! accepts `transfer-syntax=*` (OHIF does) or an image type gets the frames
//! as stored, compressed or not. Otherwise compressed frames are decoded
//! to Explicit VR Little Endian, as PS3.18 makes the default. A request for
//! another transfer syntax that is not the stored one is refused (406):
//! Patina does not re-encode.
//!
//! Bulk data, the binary values WADO-RS metadata refers to by
//! `BulkDataURI`, comes the same way, one part per value (or per fragment
//! of encapsulated Pixel Data).

use axum::extract::{Path as UrlPath, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};

use crate::dicomweb::{blocking, instances, media_type, multipart_of, param};
#[allow(unused_imports)]
use crate::error::ErrorBody;
use crate::error::{ApiError, ApiResult};
use crate::server::{Caller, St};

/// What the caller's Accept header allows for frames.
struct Wants {
    as_stored: bool,
    /// A transfer syntax asked for by UID (not `*`).
    syntax: Option<String>,
}

fn wants(headers: &HeaderMap) -> ApiResult<Wants> {
    let Some(accept) = headers.get(header::ACCEPT).and_then(|v| v.to_str().ok()) else {
        return Ok(Wants {
            as_stored: false,
            syntax: None,
        });
    };
    let mut w = Wants {
        as_stored: false,
        syntax: None,
    };
    let mut any = false;
    for a in accept.split(',') {
        let t = media_type(a);
        let inner = if t == "multipart/related" {
            param(a, "type")
                .map(str::to_ascii_lowercase)
                .unwrap_or_else(|| "application/octet-stream".into())
        } else {
            t.clone()
        };
        let ts = param(a, "transfer-syntax");
        match inner.as_str() {
            "*/*" => any = true,
            "application/octet-stream" => {
                any = true;
                match ts {
                    Some("*") => w.as_stored = true,
                    Some(uid) if uid != patina_dicom_store::frames::EXPLICIT_LE => {
                        w.syntax = Some(uid.to_owned());
                    }
                    _ => {}
                }
            }
            t if t.starts_with("image/") => {
                any = true;
                w.as_stored = true;
            }
            _ => {}
        }
    }
    if any {
        Ok(w)
    } else {
        Err(ApiError::new(
            StatusCode::NOT_ACCEPTABLE,
            "frames are served as multipart/related; type=\"application/octet-stream\"",
        ))
    }
}

/// Frame numbers from the URL: `1`, or a list such as `1,3,5`.
fn numbers(list: &str) -> ApiResult<Vec<u32>> {
    let v: Result<Vec<u32>, _> = list.split(',').map(|n| n.trim().parse::<u32>()).collect();
    match v {
        Ok(v) if !v.is_empty() && v.iter().all(|&n| n > 0) => Ok(v),
        _ => Err(ApiError::bad(format!(
            "frames are numbered from 1, as a list such as 1,2,3, not {list}"
        ))),
    }
}

/// `GET .../instances/{sop}/frames/{frames}`.
#[utoipa::path(
    get,
    path = "/api/v1/projects/{p}/dicomweb/studies/{study}/series/{series}/instances/{sop}/frames/{frames}",
    tag = "dicom",
    summary = "Frames of one instance (WADO-RS)",
    params(("p" = String, Path, description = "Project id"), ("study" = String, Path, description = "Study Instance UID"), ("series" = String, Path, description = "Series Instance UID"), ("sop" = String, Path, description = "SOP Instance UID"), ("frames" = String, Path, description = "Frame numbers from 1, such as 1 or 1,2,3")),
    responses((status = 200, description = "multipart/related; type=\"application/octet-stream\": one part per frame, each with its transfer-syntax"), (status = 400, description = "Not a list of frame numbers", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 404, description = "No such project, study, instance or frame", body = ErrorBody), (status = 406, description = "A transfer syntax Patina cannot give", body = ErrorBody))
)]
pub(crate) async fn get_frames(
    State(st): St,
    c: Caller,
    UrlPath((p, study, series, sop, list)): UrlPath<(String, String, String, String, String)>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let w = wants(&headers)?;
    let numbers = numbers(&list)?;
    let inst = instances(&st, &c, &p, &study, Some(&series), Some(&sop)).await?;
    let archive = st.archive()?;
    let sop = inst[0].sop_instance_uid.clone();
    let frames = blocking(move || {
        let bytes = archive.retrieve(&sop)?;
        patina_dicom_store::frames(&bytes, &numbers, w.as_stored)
    })
    .await?;
    if let Some(want) = &w.syntax
        && *want != frames.transfer_syntax
    {
        return Err(ApiError::new(
            StatusCode::NOT_ACCEPTABLE,
            format!(
                "the frames are in {}; Patina gives them as stored (transfer-syntax=*) or decoded",
                frames.transfer_syntax
            ),
        ));
    }
    let ct = format!(
        "application/octet-stream; transfer-syntax={}",
        frames.transfer_syntax
    );
    multipart_of(
        "application/octet-stream",
        frames.frames.into_iter().map(|f| (f, ct.clone())).collect(),
    )
}

/// Project, study, series and SOP Instance UIDs from the URL.
type InstancePath = (String, String, String, String);

async fn render(
    st: St,
    c: Caller,
    (p, study, series, sop): InstancePath,
    frame: u32,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let accept = headers
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("image/jpeg");
    let png = accept
        .split(',')
        .map(media_type)
        .find(|t| t == "image/png" || t == "image/jpeg" || t == "image/*" || t == "*/*")
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::NOT_ACCEPTABLE,
                "rendered images are image/jpeg or image/png",
            )
        })?
        == "image/png";
    let State(st) = st;
    let inst = instances(&st, &c, &p, &study, Some(&series), Some(&sop)).await?;
    let archive = st.archive()?;
    let sop = inst[0].sop_instance_uid.clone();
    let img = blocking(move || {
        let bytes = archive.retrieve(&sop)?;
        patina_dicom_store::rendered(&bytes, frame, png)
    })
    .await?;
    let ct = if png { "image/png" } else { "image/jpeg" };
    Ok(([(header::CONTENT_TYPE, ct)], img).into_response())
}

/// `GET .../instances/{sop}/rendered`: the first frame as an image.
#[utoipa::path(
    get,
    path = "/api/v1/projects/{p}/dicomweb/studies/{study}/series/{series}/instances/{sop}/rendered",
    tag = "dicom",
    summary = "An instance as a JPEG or PNG (WADO-RS rendered)",
    params(("p" = String, Path, description = "Project id"), ("study" = String, Path, description = "Study Instance UID"), ("series" = String, Path, description = "Series Instance UID"), ("sop" = String, Path, description = "SOP Instance UID")),
    responses((status = 200, description = "image/jpeg, or image/png when asked for"), (status = 401, description = "Not signed in", body = ErrorBody), (status = 404, description = "No such project, study or instance", body = ErrorBody), (status = 406, description = "Not JPEG or PNG", body = ErrorBody))
)]
pub(crate) async fn rendered_instance(
    st: St,
    c: Caller,
    UrlPath(path): UrlPath<InstancePath>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    render(st, c, path, 1, headers).await
}

/// `GET .../instances/{sop}/frames/{frames}/rendered`: the first frame
/// listed, as an image.
#[utoipa::path(
    get,
    path = "/api/v1/projects/{p}/dicomweb/studies/{study}/series/{series}/instances/{sop}/frames/{frames}/rendered",
    tag = "dicom",
    summary = "A frame as a JPEG or PNG (WADO-RS rendered)",
    params(("p" = String, Path, description = "Project id"), ("study" = String, Path, description = "Study Instance UID"), ("series" = String, Path, description = "Series Instance UID"), ("sop" = String, Path, description = "SOP Instance UID"), ("frames" = String, Path, description = "Frame number from 1")),
    responses((status = 200, description = "image/jpeg, or image/png when asked for"), (status = 400, description = "Not a frame number", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 404, description = "No such project, study, instance or frame", body = ErrorBody), (status = 406, description = "Not JPEG or PNG", body = ErrorBody))
)]
pub(crate) async fn rendered_frame(
    st: St,
    c: Caller,
    UrlPath((p, study, series, sop, list)): UrlPath<(String, String, String, String, String)>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let frame = numbers(&list)?[0];
    render(st, c, (p, study, series, sop), frame, headers).await
}

/// `GET .../instances/{sop}/bulk/{tag}`: a binary value the metadata
/// refers to by `BulkDataURI`.
#[utoipa::path(
    get,
    path = "/api/v1/projects/{p}/dicomweb/studies/{study}/series/{series}/instances/{sop}/bulk/{tag}",
    tag = "dicom",
    summary = "One attribute's value of an instance (WADO-RS bulkdata)",
    params(("p" = String, Path, description = "Project id"), ("study" = String, Path, description = "Study Instance UID"), ("series" = String, Path, description = "Series Instance UID"), ("sop" = String, Path, description = "SOP Instance UID"), ("tag" = String, Path, description = "The attribute's tag as eight hex digits, such as 7fe00010")),
    responses((status = 200, description = "multipart/related; type=\"application/octet-stream\": the value, or the offset table and each fragment of compressed Pixel Data"), (status = 400, description = "Not a tag, or a sequence", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 404, description = "No such project, study, instance or attribute", body = ErrorBody), (status = 406, description = "Not application/octet-stream", body = ErrorBody))
)]
pub(crate) async fn get_bulk(
    State(st): St,
    c: Caller,
    UrlPath((p, study, series, sop, tag)): UrlPath<(String, String, String, String, String)>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let single = bulk_accept(&headers)?;
    let inst = instances(&st, &c, &p, &study, Some(&series), Some(&sop)).await?;
    let archive = st.archive()?;
    let sop = inst[0].sop_instance_uid.clone();
    let mut parts = blocking(move || {
        let bytes = archive.retrieve(&sop)?;
        patina_dicom_store::bulk(&bytes, &tag)
    })
    .await?;
    if single && parts.len() == 1 {
        let body = parts.pop().unwrap_or_default();
        return Ok(([(header::CONTENT_TYPE, "application/octet-stream")], body).into_response());
    }
    multipart_of(
        "application/octet-stream",
        parts
            .into_iter()
            .map(|b| (b, "application/octet-stream".to_owned()))
            .collect(),
    )
}

/// Whether bulk data may come as a bare `application/octet-stream` body
/// (the caller asked for that and not multipart); refuses other types.
fn bulk_accept(headers: &HeaderMap) -> ApiResult<bool> {
    let Some(accept) = headers.get(header::ACCEPT).and_then(|v| v.to_str().ok()) else {
        return Ok(false);
    };
    let (mut multi, mut single) = (false, false);
    for a in accept.split(',') {
        match media_type(a).as_str() {
            "*/*" => multi = true,
            "multipart/related" => {
                multi |= param(a, "type").is_none_or(|t| {
                    t.eq_ignore_ascii_case("application/octet-stream") || t == "*/*"
                })
            }
            "application/octet-stream" => single = true,
            _ => {}
        }
    }
    if multi || single {
        Ok(single && !multi)
    } else {
        Err(ApiError::new(
            StatusCode::NOT_ACCEPTABLE,
            "bulk data is served as multipart/related; type=\"application/octet-stream\"",
        ))
    }
}
