//! DICOMweb for the radiology studies a project holds (step S2 of
//! docs/dicom-server.md): STOW-RS to store, WADO-RS to retrieve files and
//! metadata, under `/api/v1/projects/{p}/dicomweb`.
//!
//! The archive behind it is one [`DicomStore`] for the whole server:
//! Patina's own ([`NativeStore`] in `<data>/dicom`, or
//! [`crate::docs::Archive`] with `[database]`) or an Orthanc server
//! (`[dicom] orthanc`). The archive knows nothing of projects. Which
//! project holds which study is in the server database
//! ([`crate::db::Claim`]), and that is what permissions go by: seeing a
//! project's studies needs `View`, storing and deleting needs `Organise`,
//! as for slides. A study belongs to the project that first stored it;
//! other projects may not add to it or read it. A project in the trash
//! keeps its studies, so bringing it back loses nothing.
//!
//! Search (QIDO-RS) is in [`crate::qido`], frames and rendered images in
//! [`crate::frames`]. Not yet: bulk data, and transcoding whole files.
//! Files come back in the transfer syntax they were stored in, and each
//! part says which.

use std::sync::{Arc, OnceLock};

use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path as UrlPath, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use patina_core::Action;
use patina_dicom_store::{DicomStore, Instance, NativeStore, OrthancStore};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::db::Claim;
use crate::error::ErrorBody;
use crate::error::{ApiError, ApiResult};
use crate::server::{Caller, Config, Server, St};

/// `[dicom]` in the config file.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DicomConfig {
    /// Use this Orthanc server (with its DICOMweb plugin) as the archive
    /// instead of Patina's own, such as `http://127.0.0.1:8042`. Keep it
    /// private: Patina is the only door to it.
    pub orthanc: Option<String>,
    /// Orthanc's user name, when it asks for one.
    pub orthanc_user: Option<String>,
    /// The environment variable that holds Orthanc's password.
    pub orthanc_password_env: Option<String>,
    /// The Imaging Data Commons release whose index finds studies to pull
    /// (default: the one this Patina was tested with).
    pub idc_version: Option<String>,
    /// The most one pull from the Imaging Data Commons may fetch, in GB
    /// (default 20).
    pub idc_max_gb: Option<f64>,
    /// Keep the files of studies pulled from a public source when the
    /// last project holding them is deleted, so a later pull need not
    /// download them again (default false: they are deleted).
    #[serde(default)]
    pub keep_public_studies: bool,
}

/// The archive, opened when first needed so servers without radiology
/// never make the folder.
#[derive(Default)]
pub(crate) struct Archive(OnceLock<Arc<dyn DicomStore>>);

impl Archive {
    /// Use this one, unless the settings name an Orthanc server or the data
    /// folder holds an archive already.
    pub(crate) fn set(&self, c: &Config, archive: Option<Arc<dyn DicomStore>>) {
        let Some(a) = archive.filter(|_| c.dicom.orthanc.is_none()) else {
            return;
        };
        let folder = c.data_dir.join("dicom");
        if folder.join("index.db").exists() {
            log::warn!(
                "the DICOM archive stays in {}, where other copies of the server can't see it",
                folder.display()
            );
            return;
        }
        let _ = self.0.set(a);
    }
}

impl Server {
    pub(crate) fn archive(&self) -> ApiResult<Arc<dyn DicomStore>> {
        if let Some(a) = self.dicom.0.get() {
            return Ok(a.clone());
        }
        let c = &self.config().dicom;
        let a: Arc<dyn DicomStore> = match &c.orthanc {
            Some(url) => {
                let o = OrthancStore::new(url);
                match (&c.orthanc_user, &c.orthanc_password_env) {
                    (Some(user), Some(env)) => {
                        let password = std::env::var(env).map_err(|_| {
                            ApiError::internal(format!(
                                "[dicom] orthanc_password_env: {env} is not set"
                            ))
                        })?;
                        Arc::new(o.with_basic_auth(user, &password))
                    }
                    _ => Arc::new(o),
                }
            }
            None => Arc::new(
                NativeStore::open(self.config().data_dir.join("dicom"))
                    .map_err(|e| ApiError::internal(format!("DICOM archive: {e}")))?,
            ),
        };
        Ok(self.dicom.0.get_or_init(|| a).clone())
    }
}

impl Server {
    /// Let go of the studies a deleted project held, and delete from the
    /// archive those no other project holds. A failure is logged, not
    /// returned: the project is already gone.
    pub(crate) async fn release_project_dicom(&self, project: &str) {
        let free = match self.db.release_project_dicom(project).await {
            Ok(f) => f,
            Err(e) => {
                log::warn!("releasing the studies of {project}: {e}");
                return;
            }
        };
        if free.is_empty() {
            return;
        }
        let keep_public = self.config().dicom.keep_public_studies;
        let archive = match self.archive() {
            Ok(a) => a,
            Err(e) => {
                log::warn!("DICOM archive: {}", e.message);
                return;
            }
        };
        for study in free {
            if keep_public && self.db.dicom_study_is_public(&study).await.unwrap_or(false) {
                continue;
            }
            match archive.delete_study(&study) {
                Ok(_) | Err(patina_dicom_store::Error::NotFound(_)) => {
                    if let Err(e) = self.db.forget_dicom_public(&study).await {
                        log::warn!("study {study}: {e}");
                    }
                }
                Err(e) => log::warn!("deleting study {study} from the archive: {e}"),
            }
        }
    }
}

pub(crate) fn archive_error(e: patina_dicom_store::Error) -> ApiError {
    match e {
        patina_dicom_store::Error::NotFound(what) => ApiError::not_found(what),
        patina_dicom_store::Error::NotDicom(_) | patina_dicom_store::Error::Missing(_) => {
            ApiError::bad(e)
        }
        e => ApiError::internal(format!("DICOM archive: {e}")),
    }
}

/// Run blocking work that answers in API errors off the async workers.
pub(crate) async fn blocking_api<T: Send + 'static>(
    f: impl FnOnce() -> ApiResult<T> + Send + 'static,
) -> ApiResult<T> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(ApiError::internal)?
}

/// Run a blocking archive call off the async workers.
pub(crate) async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, patina_dicom_store::Error> + Send + 'static,
) -> ApiResult<T> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(ApiError::internal)?
        .map_err(archive_error)
}

// ---- multipart/related (RFC 2387), as STOW and WADO use it ----

/// The value of parameter `name` in a header such as
/// `multipart/related; type="application/dicom"; boundary=abc`.
pub(crate) fn param<'a>(value: &'a str, name: &str) -> Option<&'a str> {
    value.split(';').skip(1).find_map(|p| {
        let (k, v) = p.split_once('=')?;
        k.trim()
            .eq_ignore_ascii_case(name)
            .then(|| v.trim().trim_matches('"'))
    })
}

pub(crate) fn media_type(value: &str) -> String {
    value
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase()
}

/// One part of a multipart body: its headers' Content-Type, and its bytes.
struct Part<'a> {
    content_type: Option<String>,
    body: &'a [u8],
}

fn find(hay: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if needle.is_empty() || hay.len() < needle.len() {
        return None;
    }
    (from..=hay.len() - needle.len()).find(|&i| &hay[i..i + needle.len()] == needle)
}

/// Split a multipart body on `boundary`. Parts end at CRLF `--boundary`;
/// anything before the first boundary and after the last is ignored.
fn parts<'a>(body: &'a [u8], boundary: &str) -> Result<Vec<Part<'a>>, String> {
    let delim = format!("--{boundary}");
    let delim = delim.as_bytes();
    let mut at = find(body, delim, 0).ok_or("no multipart boundary in the body")? + delim.len();
    let mut out = Vec::new();
    loop {
        if body[at..].starts_with(b"--") {
            return Ok(out);
        }
        // The rest of the boundary line.
        let line_end = find(body, b"\r\n", at).ok_or("a multipart boundary line has no end")?;
        // The blank line after the headers; right after the boundary line
        // when a part has no headers.
        let head_end = find(body, b"\r\n\r\n", line_end)
            .ok_or("a multipart part has no blank line after its headers")?;
        let headers = if head_end > line_end {
            std::str::from_utf8(&body[line_end + 2..head_end]).unwrap_or("")
        } else {
            ""
        };
        let content_type = headers.split("\r\n").find_map(|h| {
            let (k, v) = h.split_once(':')?;
            k.trim()
                .eq_ignore_ascii_case("content-type")
                .then(|| v.trim().to_owned())
        });
        let start = head_end + 4;
        let mut close = Vec::with_capacity(delim.len() + 2);
        close.extend_from_slice(b"\r\n");
        close.extend_from_slice(delim);
        let end = find(body, &close, start).ok_or("a multipart part has no closing boundary")?;
        out.push(Part {
            content_type,
            body: &body[start..end],
        });
        at = end + close.len();
    }
}

/// A multipart/related response of DICOM files.
fn multipart(files: Vec<(Vec<u8>, String)>) -> ApiResult<Response> {
    let parts = files
        .into_iter()
        .map(|(b, ts)| (b, format!("application/dicom; transfer-syntax={ts}")))
        .collect();
    multipart_of("application/dicom", parts)
}

/// A multipart/related response whose parts are `(bytes, Content-Type)`.
pub(crate) fn multipart_of(kind: &str, parts: Vec<(Vec<u8>, String)>) -> ApiResult<Response> {
    let boundary = format!(
        "patina-{}",
        crate::auth::new_token()?.replace(['-', '_'], "")
    );
    let mut body = Vec::with_capacity(parts.iter().map(|f| f.0.len() + 120).sum());
    for (bytes, ct) in parts {
        body.extend_from_slice(format!("--{boundary}\r\nContent-Type: {ct}\r\n\r\n").as_bytes());
        body.extend_from_slice(&bytes);
        body.extend_from_slice(b"\r\n");
    }
    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    let ct = format!("multipart/related; type=\"{kind}\"; boundary={boundary}");
    Ok((
        [(
            header::CONTENT_TYPE,
            HeaderValue::from_str(&ct).map_err(ApiError::internal)?,
        )],
        body,
    )
        .into_response())
}

pub(crate) fn dicom_json(status: StatusCode, v: Value) -> Response {
    (
        status,
        [(header::CONTENT_TYPE, "application/dicom+json")],
        v.to_string(),
    )
        .into_response()
}

/// The caller asked for something WADO can give: multipart/related DICOM
/// files (`want_files`) or DICOM JSON. No Accept header means anything.
pub(crate) fn check_accept(headers: &HeaderMap, want_files: bool) -> ApiResult<()> {
    let Some(accept) = headers.get(header::ACCEPT).and_then(|v| v.to_str().ok()) else {
        return Ok(());
    };
    let ok = accept.split(',').any(|a| {
        let t = media_type(a);
        t == "*/*"
            || if want_files {
                t == "multipart/related"
                    && param(a, "type")
                        .is_none_or(|ty| ty.eq_ignore_ascii_case("application/dicom"))
            } else {
                t == "application/dicom+json" || t == "application/json"
            }
    });
    if ok {
        Ok(())
    } else {
        let can = if want_files {
            "multipart/related; type=\"application/dicom\""
        } else {
            "application/dicom+json"
        };
        Err(ApiError::new(
            StatusCode::NOT_ACCEPTABLE,
            format!("this resource is served as {can}"),
        ))
    }
}

// ---- URLs and checks ----

/// The project's DICOMweb root as the caller reached the server, such as
/// `https://patina.example.org/api/v1/projects/{p}/dicomweb`: PS3.18 has
/// Retrieve URLs absolute.
pub(crate) fn base(st: &Server, headers: &HeaderMap, p: &str) -> String {
    format!(
        "{}/api/v1/projects/{p}/dicomweb",
        crate::home::origin(st, headers)
    )
}

pub(crate) fn uid(u: &str) -> ApiResult<&str> {
    // Digits and dots: real archives hold UIDs with leading zeros, which
    // PS3.5 forbids but which do no harm.
    if !u.is_empty() && u.len() <= 64 && u.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
        Ok(u)
    } else {
        Err(ApiError::bad(format!("not a DICOM UID: {u}")))
    }
}

/// The project, if the caller may see it, and the study, if the project
/// holds it. A study the project does not hold is "not found", whether or
/// not the archive has it.
pub(crate) async fn held(st: &Server, c: &Caller, p: &str, study: &str) -> ApiResult<()> {
    st.visible(&c.user, p).await?;
    uid(study)?;
    if st.db.holds_dicom_study(p, study).await? {
        Ok(())
    } else {
        Err(ApiError::not_found(format!("study {study}")))
    }
}

// ---- STOW-RS ----

/// PS3.18 10.5 failure reasons used here.
mod reason {
    /// Processing failure.
    pub const PROCESSING: u16 = 0x0110;
    /// Not authorised: another project holds the study.
    pub const NOT_AUTHORISED: u16 = 0x0124;
    /// Cannot understand: not a DICOM file.
    pub const CANNOT_UNDERSTAND: u16 = 0xC000;
    /// The instance's study is not the one in the URL.
    pub const STUDY_MISMATCH: u16 = 0xC409;
}

pub(crate) fn ui(v: &str) -> Value {
    json!({"vr": "UI", "Value": [v]})
}

pub(crate) fn ur(v: String) -> Value {
    json!({"vr": "UR", "Value": [v]})
}

/// `POST .../dicomweb/studies`: store the files of a multipart/related
/// body. Each file is checked on its own; the answer lists those stored
/// and those refused (PS3.18 10.5.3): 200 when all were stored, 202 when
/// some were, 409 when none were.
#[utoipa::path(
    post,
    path = "/api/v1/projects/{p}/dicomweb/studies",
    tag = "dicom",
    summary = "Store DICOM files (STOW-RS, multipart/related)",
    params(("p" = String, Path, description = "Project id")),
    responses((status = 200, description = "All stored: the stored instances, in DICOM JSON", body = Object, content_type = "application/dicom+json"), (status = 202, description = "Some stored: stored and refused instances, in DICOM JSON", body = Object, content_type = "application/dicom+json"), (status = 409, description = "None stored: the refused instances and why, in DICOM JSON (PS3.18 10.5.3)", body = Object, content_type = "application/dicom+json"), (status = 403, description = "May not change the project", body = ErrorBody), (status = 415, description = "Not multipart/related application/dicom", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 404, description = "No such project or study", body = ErrorBody))
)]
pub(crate) async fn stow(
    State(st): St,
    c: Caller,
    UrlPath(p): UrlPath<String>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Response> {
    store_files(st, c, p, None, headers, body).await
}

/// `POST .../dicomweb/studies/{study}`: as [`stow`], for one study only.
#[utoipa::path(
    post,
    path = "/api/v1/projects/{p}/dicomweb/studies/{study}",
    tag = "dicom",
    summary = "Store DICOM files of one study (STOW-RS)",
    params(("p" = String, Path, description = "Project id"), ("study" = String, Path, description = "Study Instance UID")),
    responses((status = 200, description = "All stored: the stored instances, in DICOM JSON", body = Object, content_type = "application/dicom+json"), (status = 202, description = "Some stored: stored and refused instances, in DICOM JSON", body = Object, content_type = "application/dicom+json"), (status = 409, description = "None stored: the refused instances and why, in DICOM JSON (PS3.18 10.5.3)", body = Object, content_type = "application/dicom+json"), (status = 403, description = "May not change the project", body = ErrorBody), (status = 415, description = "Not multipart/related application/dicom", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 404, description = "No such project or study", body = ErrorBody))
)]
pub(crate) async fn stow_study(
    State(st): St,
    c: Caller,
    UrlPath((p, study)): UrlPath<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Response> {
    uid(&study)?;
    store_files(st, c, p, Some(study), headers, body).await
}

async fn store_files(
    st: Arc<Server>,
    c: Caller,
    p: String,
    only: Option<String>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Response> {
    let (_, access, _) = st.visible(&c.user, &p).await?;
    access
        .check(Action::Organise)
        .map_err(ApiError::forbidden)?;
    let ct = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if media_type(ct) != "multipart/related" {
        return Err(ApiError::new(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "send multipart/related; type=\"application/dicom\"",
        ));
    }
    if let Some(t) = param(ct, "type")
        && !t.eq_ignore_ascii_case("application/dicom")
    {
        return Err(ApiError::new(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            format!("only application/dicom parts can be stored, not {t}"),
        ));
    }
    let boundary = param(ct, "boundary")
        .ok_or_else(|| ApiError::bad("the Content-Type has no boundary"))?
        .to_owned();
    let archive = st.archive()?;
    let login = c.user.login.clone();
    let base = base(&st, &headers, &p);
    let st2 = st.clone();
    let p2 = p.clone();
    let (stored, failed, studies) = tokio::task::spawn_blocking(move || -> ApiResult<_> {
        let parts = parts(&body, &boundary).map_err(ApiError::bad)?;
        let mut stored = Vec::new();
        let mut failed = Vec::new();
        let mut studies: Vec<String> = Vec::new();
        for part in parts {
            if let Some(t) = &part.content_type
                && media_type(t) != "application/dicom"
            {
                failed.push((None, reason::CANNOT_UNDERSTAND));
                continue;
            }
            match store_one(
                &st2,
                archive.as_ref(),
                &p2,
                &login,
                only.as_deref(),
                part.body,
            ) {
                Ok(i) => {
                    if !studies.contains(&i.study_instance_uid) {
                        studies.push(i.study_instance_uid.clone());
                    }
                    stored.push(i);
                }
                Err(f) => failed.push(f),
            }
        }
        Ok((stored, failed, studies))
    })
    .await
    .map_err(ApiError::internal)??;

    let instance_url = |i: &Instance| {
        format!(
            "{base}/studies/{}/series/{}/instances/{}",
            i.study_instance_uid, i.series_instance_uid, i.sop_instance_uid
        )
    };
    let mut answer = serde_json::Map::new();
    if let [one] = studies.as_slice() {
        answer.insert("00081190".into(), ur(format!("{base}/studies/{one}")));
    }
    if !failed.is_empty() {
        let items: Vec<Value> = failed
            .iter()
            .map(|(i, why)| {
                let mut m = serde_json::Map::new();
                if let Some(i) = i {
                    m.insert("00081150".into(), ui(&i.sop_class_uid));
                    m.insert("00081155".into(), ui(&i.sop_instance_uid));
                }
                m.insert("00081197".into(), json!({"vr": "US", "Value": [why]}));
                Value::Object(m)
            })
            .collect();
        answer.insert("00081198".into(), json!({"vr": "SQ", "Value": items}));
    }
    if !stored.is_empty() {
        let items: Vec<Value> = stored
            .iter()
            .map(|i| {
                json!({
                    "00081150": ui(&i.sop_class_uid),
                    "00081155": ui(&i.sop_instance_uid),
                    "00081190": ur(instance_url(i)),
                })
            })
            .collect();
        answer.insert("00081199".into(), json!({"vr": "SQ", "Value": items}));
    }
    st.audit(
        &c.user,
        "dicom.store",
        Some(&p),
        studies.first().map(String::as_str),
        json!({"stored": stored.len(), "failed": failed.len(), "studies": studies}),
    )
    .await;
    let status = match (stored.is_empty(), failed.is_empty()) {
        (_, true) => StatusCode::OK,
        (false, false) => StatusCode::ACCEPTED,
        (true, false) => StatusCode::CONFLICT,
    };
    Ok(dicom_json(status, Value::Object(answer)))
}

/// Store one Part 10 file for project `p`: refused (with its PS3.18
/// failure reason) when it is not DICOM, not of the study `only` names,
/// or of a study another project holds. Blocking.
// The refusal carries the instance for the STOW answer; it is made once
// per refused file, so its size does not matter.
#[allow(clippy::result_large_err)]
pub(crate) fn store_one(
    st: &Server,
    archive: &dyn DicomStore,
    p: &str,
    login: &str,
    only: Option<&str>,
    bytes: &[u8],
) -> Result<Instance, (Option<Instance>, u16)> {
    let inst =
        patina_dicom_store::identify(bytes).map_err(|_| (None, reason::CANNOT_UNDERSTAND))?;
    if only.is_some_and(|s| s != inst.study_instance_uid) {
        return Err((Some(inst), reason::STUDY_MISMATCH));
    }
    let claim = match crate::sync::wait(st.db.claim_dicom_study(p, &inst.study_instance_uid, login))
    {
        Ok(c) => c,
        Err(e) => {
            log::warn!("claiming {}: {}", inst.study_instance_uid, e);
            return Err((Some(inst), reason::PROCESSING));
        }
    };
    if claim == Claim::Taken {
        return Err((Some(inst), reason::NOT_AUTHORISED));
    }
    match archive.store(bytes) {
        Ok(s) => Ok(s.instance),
        Err(e) => {
            log::warn!("storing {}: {e}", inst.sop_instance_uid);
            // A study claimed for this file alone is let go again.
            if claim == Claim::New && archive.study(&inst.study_instance_uid).is_err() {
                let _ = crate::sync::wait(st.db.release_dicom_study(p, &inst.study_instance_uid));
            }
            Err((Some(inst), reason::PROCESSING))
        }
    }
}

// ---- WADO-RS ----

/// The instances to answer with, checked to belong where the URL says.
pub(crate) async fn instances(
    st: &Server,
    c: &Caller,
    p: &str,
    study: &str,
    series: Option<&str>,
    sop: Option<&str>,
) -> ApiResult<Vec<Instance>> {
    held(st, c, p, study).await?;
    let archive = st.archive()?;
    let (study, series, sop) = (
        study.to_owned(),
        series.map(|s| uid(s).map(str::to_owned)).transpose()?,
        sop.map(|s| uid(s).map(str::to_owned)).transpose()?,
    );
    blocking(move || {
        let missing = |what: &str| patina_dicom_store::Error::NotFound(what.to_owned());
        if let Some(sop) = &sop {
            let i = archive.instance(sop)?;
            if i.study_instance_uid != study
                || series.as_ref().is_some_and(|s| *s != i.series_instance_uid)
            {
                return Err(missing(&format!("instance {sop}")));
            }
            return Ok(vec![i]);
        }
        let all = archive.series(&study)?;
        let mut out = Vec::new();
        for s in all {
            if series.as_ref().is_some_and(|x| *x != s.series_instance_uid) {
                continue;
            }
            out.extend(archive.instances(&s.series_instance_uid)?);
        }
        if out.is_empty() {
            return Err(missing(&match &series {
                Some(s) => format!("series {s}"),
                None => format!("study {study}"),
            }));
        }
        Ok(out)
    })
    .await
}

async fn files(st: &Server, list: Vec<Instance>) -> ApiResult<Response> {
    let archive = st.archive()?;
    let files = blocking(move || {
        list.into_iter()
            .map(|i| {
                Ok((
                    archive.retrieve(&i.sop_instance_uid)?,
                    i.transfer_syntax_uid,
                ))
            })
            .collect::<Result<Vec<_>, _>>()
    })
    .await?;
    multipart(files)
}

/// An instance's absolute WADO-RS URL under the project's root.
pub(crate) fn instance_url(root: &str, i: &Instance) -> String {
    format!(
        "{root}/studies/{}/series/{}/instances/{}",
        i.study_instance_uid, i.series_instance_uid, i.sop_instance_uid
    )
}

async fn metadata(
    st: &Server,
    headers: &HeaderMap,
    p: &str,
    list: Vec<Instance>,
) -> ApiResult<Response> {
    let archive = st.archive()?;
    let root = base(st, headers, p);
    // Every file is read and parsed: a study of hundreds of images is
    // spread over the cores, in order.
    let items = blocking(move || {
        let one = |i: &Instance| {
            patina_dicom_store::metadata(
                &archive.retrieve(&i.sop_instance_uid)?,
                &instance_url(&root, i),
            )
        };
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(8));
        let chunk = list.len().div_ceil(threads).max(16);
        std::thread::scope(|sc| {
            let parts: Vec<_> = list
                .chunks(chunk)
                .map(|c| sc.spawn(move || c.iter().map(one).collect::<Result<Vec<_>, _>>()))
                .collect();
            let mut items = Vec::with_capacity(list.len());
            for p in parts {
                items.extend(p.join().map_err(|_| {
                    patina_dicom_store::Error::NotDicom("a metadata thread panicked".into())
                })??);
            }
            Ok::<_, patina_dicom_store::Error>(items)
        })
    })
    .await?;
    Ok(dicom_json(StatusCode::OK, Value::Array(items)))
}

#[utoipa::path(
    get,
    path = "/api/v1/projects/{p}/dicomweb/studies/{study}",
    tag = "dicom",
    summary = "A study's files (WADO-RS)",
    params(("p" = String, Path, description = "Project id"), ("study" = String, Path, description = "Study Instance UID")),
    responses((status = 200, description = "multipart/related; type=\"application/dicom\": the files as stored"), (status = 406, description = "Not a type this resource is served as", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 404, description = "No such project or study", body = ErrorBody))
)]
pub(crate) async fn get_study(
    State(st): St,
    c: Caller,
    UrlPath((p, study)): UrlPath<(String, String)>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    check_accept(&headers, true)?;
    let list = instances(&st, &c, &p, &study, None, None).await?;
    files(&st, list).await
}

#[utoipa::path(
    get,
    path = "/api/v1/projects/{p}/dicomweb/studies/{study}/series/{series}",
    tag = "dicom",
    summary = "A series' files (WADO-RS)",
    params(("p" = String, Path, description = "Project id"), ("study" = String, Path, description = "Study Instance UID"), ("series" = String, Path, description = "Series Instance UID")),
    responses((status = 200, description = "multipart/related; type=\"application/dicom\": the files as stored"), (status = 406, description = "Not a type this resource is served as", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 404, description = "No such project or study", body = ErrorBody))
)]
pub(crate) async fn get_series(
    State(st): St,
    c: Caller,
    UrlPath((p, study, series)): UrlPath<(String, String, String)>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    check_accept(&headers, true)?;
    let list = instances(&st, &c, &p, &study, Some(&series), None).await?;
    files(&st, list).await
}

#[utoipa::path(
    get,
    path = "/api/v1/projects/{p}/dicomweb/studies/{study}/series/{series}/instances/{sop}",
    tag = "dicom",
    summary = "One instance's file (WADO-RS)",
    params(("p" = String, Path, description = "Project id"), ("study" = String, Path, description = "Study Instance UID"), ("series" = String, Path, description = "Series Instance UID"), ("sop" = String, Path, description = "SOP Instance UID")),
    responses((status = 200, description = "multipart/related; type=\"application/dicom\": the files as stored"), (status = 406, description = "Not a type this resource is served as", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 404, description = "No such project or study", body = ErrorBody))
)]
pub(crate) async fn get_instance(
    State(st): St,
    c: Caller,
    UrlPath((p, study, series, sop)): UrlPath<(String, String, String, String)>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    // One instance may also come as a bare application/dicom body, which
    // several clients ask for.
    let single = headers
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|a| {
            a.split(',').any(|t| media_type(t) == "application/dicom")
                && !a.split(',').any(|t| media_type(t) == "multipart/related")
        });
    if !single {
        check_accept(&headers, true)?;
    }
    let list = instances(&st, &c, &p, &study, Some(&series), Some(&sop)).await?;
    if single {
        let archive = st.archive()?;
        let i = list[0].clone();
        let bytes = blocking(move || archive.retrieve(&i.sop_instance_uid)).await?;
        return Ok(([(header::CONTENT_TYPE, "application/dicom")], bytes).into_response());
    }
    files(&st, list).await
}

#[utoipa::path(
    get,
    path = "/api/v1/projects/{p}/dicomweb/studies/{study}/metadata",
    tag = "dicom",
    summary = "A study's metadata as DICOM JSON (WADO-RS)",
    params(("p" = String, Path, description = "Project id"), ("study" = String, Path, description = "Study Instance UID")),
    responses((status = 200, description = "DICOM JSON (application/dicom+json), one object per instance"), (status = 406, description = "Not a type this resource is served as", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 404, description = "No such project or study", body = ErrorBody))
)]
pub(crate) async fn study_metadata(
    State(st): St,
    c: Caller,
    UrlPath((p, study)): UrlPath<(String, String)>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    check_accept(&headers, false)?;
    let list = instances(&st, &c, &p, &study, None, None).await?;
    metadata(&st, &headers, &p, list).await
}

#[utoipa::path(
    get,
    path = "/api/v1/projects/{p}/dicomweb/studies/{study}/series/{series}/metadata",
    tag = "dicom",
    summary = "A series' metadata as DICOM JSON (WADO-RS)",
    params(("p" = String, Path, description = "Project id"), ("study" = String, Path, description = "Study Instance UID"), ("series" = String, Path, description = "Series Instance UID")),
    responses((status = 200, description = "DICOM JSON (application/dicom+json), one object per instance"), (status = 406, description = "Not a type this resource is served as", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 404, description = "No such project or study", body = ErrorBody))
)]
pub(crate) async fn series_metadata(
    State(st): St,
    c: Caller,
    UrlPath((p, study, series)): UrlPath<(String, String, String)>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    check_accept(&headers, false)?;
    let list = instances(&st, &c, &p, &study, Some(&series), None).await?;
    metadata(&st, &headers, &p, list).await
}

#[utoipa::path(
    get,
    path = "/api/v1/projects/{p}/dicomweb/studies/{study}/series/{series}/instances/{sop}/metadata",
    tag = "dicom",
    summary = "One instance's metadata as DICOM JSON (WADO-RS)",
    params(("p" = String, Path, description = "Project id"), ("study" = String, Path, description = "Study Instance UID"), ("series" = String, Path, description = "Series Instance UID"), ("sop" = String, Path, description = "SOP Instance UID")),
    responses((status = 200, description = "DICOM JSON (application/dicom+json), one object per instance"), (status = 406, description = "Not a type this resource is served as", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 404, description = "No such project or study", body = ErrorBody))
)]
pub(crate) async fn instance_metadata(
    State(st): St,
    c: Caller,
    UrlPath((p, study, series, sop)): UrlPath<(String, String, String, String)>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    check_accept(&headers, false)?;
    let list = instances(&st, &c, &p, &study, Some(&series), Some(&sop)).await?;
    metadata(&st, &headers, &p, list).await
}

/// `DELETE .../dicomweb/studies/{study}`: the project no longer holds the
/// study, and the archive deletes it. Not part of DICOMweb's standard
/// resources, but Orthanc and DCM4CHEE offer the same.
#[utoipa::path(
    delete,
    path = "/api/v1/projects/{p}/dicomweb/studies/{study}",
    tag = "dicom",
    summary = "Take a study out of the project and the archive",
    params(("p" = String, Path, description = "Project id"), ("study" = String, Path, description = "Study Instance UID")),
    responses((status = 204, description = "Deleted"), (status = 403, description = "May not change the project", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 404, description = "No such project or study", body = ErrorBody))
)]
pub(crate) async fn delete_study(
    State(st): St,
    c: Caller,
    UrlPath((p, study)): UrlPath<(String, String)>,
) -> ApiResult<StatusCode> {
    held(&st, &c, &p, &study).await?;
    let (_, access, _) = st.visible(&c.user, &p).await?;
    access
        .check(Action::Organise)
        .map_err(ApiError::forbidden)?;
    let still_held = st.db.release_dicom_study(&p, &study).await?;
    let mut removed = 0;
    if !still_held {
        let archive = st.archive()?;
        let s = study.clone();
        removed = blocking(move || match archive.delete_study(&s) {
            Err(patina_dicom_store::Error::NotFound(_)) => Ok(0),
            r => r,
        })
        .await?;
        st.db.forget_dicom_public(&study).await?;
    }
    st.audit(
        &c.user,
        "dicom.delete",
        Some(&p),
        Some(&study),
        json!({"instances": removed}),
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) fn routes() -> Router<Arc<Server>> {
    let b = "/api/v1/projects/{p}/dicomweb/studies";
    Router::new()
        .route(b, post(stow).get(crate::qido::search_studies))
        .route(
            "/api/v1/projects/{p}/dicomweb/series",
            get(crate::qido::search_all_series),
        )
        .route(
            "/api/v1/projects/{p}/dicomweb/instances",
            get(crate::qido::search_all_instances),
        )
        .route(
            &format!("{b}/{{study}}/series"),
            get(crate::qido::search_study_series),
        )
        .route(
            &format!("{b}/{{study}}/instances"),
            get(crate::qido::search_study_instances),
        )
        .route(
            &format!("{b}/{{study}}/series/{{series}}/instances"),
            get(crate::qido::search_series_instances),
        )
        .route(
            &format!("{b}/{{study}}"),
            post(stow_study).get(get_study).delete(delete_study),
        )
        .route(&format!("{b}/{{study}}/metadata"), get(study_metadata))
        .route(&format!("{b}/{{study}}/series/{{series}}"), get(get_series))
        .route(
            &format!("{b}/{{study}}/series/{{series}}/metadata"),
            get(series_metadata),
        )
        .route(
            &format!("{b}/{{study}}/series/{{series}}/instances/{{sop}}"),
            get(get_instance),
        )
        .route(
            &format!("{b}/{{study}}/series/{{series}}/instances/{{sop}}/metadata"),
            get(instance_metadata),
        )
        .route(
            &format!("{b}/{{study}}/series/{{series}}/instances/{{sop}}/frames/{{frames}}"),
            get(crate::frames::get_frames),
        )
        .route(
            &format!("{b}/{{study}}/series/{{series}}/instances/{{sop}}/rendered"),
            get(crate::frames::rendered_instance),
        )
        .route(
            &format!(
                "{b}/{{study}}/series/{{series}}/instances/{{sop}}/frames/{{frames}}/rendered"
            ),
            get(crate::frames::rendered_frame),
        )
        .route(
            &format!("{b}/{{study}}/series/{{series}}/instances/{{sop}}/bulk/{{tag}}"),
            get(crate::frames::get_bulk),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_multipart_bodies() {
        let body = b"preamble\r\n--b1\r\nContent-Type: application/dicom\r\n\r\nAAA\r\n--b1\r\n\r\nB\r\nB\r\n--b1--\r\n";
        let p = parts(body, "b1").unwrap();
        assert_eq!(p.len(), 2);
        assert_eq!(p[0].content_type.as_deref(), Some("application/dicom"));
        assert_eq!(p[0].body, b"AAA");
        assert_eq!(p[1].content_type, None);
        assert_eq!(p[1].body, b"B\r\nB");
        assert!(parts(b"--b1\r\n\r\nno end", "b1").is_err());
    }

    #[test]
    fn reads_header_parameters() {
        let ct = "Multipart/Related; type=\"application/dicom\"; boundary=abc";
        assert_eq!(media_type(ct), "multipart/related");
        assert_eq!(param(ct, "type"), Some("application/dicom"));
        assert_eq!(param(ct, "boundary"), Some("abc"));
        assert_eq!(param(ct, "start"), None);
    }
}
