//! Studies from the NCI Imaging Data Commons (IDC), pulled into a project's
//! DICOM archive from IDC's own public copy. Nothing is re-hosted: Patina
//! fetches the files a person asks for, from `s3://idc-open-data`, to the
//! server's archive.
//!
//! Finding studies uses IDC's own index, `idc_index.parquet`, which IDC
//! publishes with each release (the file the `idc-index` Python package
//! reads). The server downloads it once (about 80 MB) and keeps the columns
//! it searches in SQLite, `<data>/dicom/idc/idc-<version>.db`, so searches
//! are quick and work across restarts. `[dicom] idc_version` picks the
//! release.
//!
//! Each series is one folder in the bucket, named by IDC's CRDC series
//! UUID. Importing lists the folder, fetches each file, checks its size
//! and MD5 (the bucket's ETag), and stores it as STOW would.

use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::{Path as UrlPath, Query, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use patina_core::{Action, JobStatus, Progress};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use utoipa::{IntoParams, ToSchema};

use crate::dicomweb::{blocking_api, store_one};
use crate::error::ErrorBody;
use crate::error::{ApiError, ApiResult};
use crate::jobs::JobSpec;
use crate::server::{Caller, Server, St};
use crate::sync::Locked;

/// The IDC release whose index is used unless `[dicom] idc_version` says.
pub const DEFAULT_VERSION: &str = "26.0.0";
const BUCKET: &str = "idc-open-data";
/// The most one import may fetch unless `[dicom] idc_max_gb` says.
pub const DEFAULT_MAX_GB: f64 = 20.0;

fn index_url(version: &str) -> String {
    format!(
        "https://storage.googleapis.com/idc-index-data-artifacts/{version}/release_artifacts/idc_index.parquet"
    )
}

fn agent() -> ureq::Agent {
    let tls = ureq::tls::TlsConfig::builder()
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .build();
    ureq::Agent::config_builder()
        .tls_config(tls)
        .user_agent(concat!("patina-server/", env!("CARGO_PKG_VERSION")))
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_global(Some(Duration::from_secs(600)))
        .build()
        .new_agent()
}

// ---- The index ----

/// Columns of `idc_index.parquet` kept, in table order.
const COLUMNS: [&str; 17] = [
    "collection_id",
    "PatientID",
    "PatientAge",
    "PatientSex",
    "StudyInstanceUID",
    "StudyDate",
    "StudyDescription",
    "SeriesInstanceUID",
    "SeriesNumber",
    "SeriesDescription",
    "Modality",
    "BodyPartExamined",
    "instanceCount",
    "series_size_MB",
    "license_short_name",
    "source_DOI",
    "crdc_series_uuid",
];

const SCHEMA: &str = "
CREATE TABLE series (
    collection TEXT NOT NULL, patient TEXT, age TEXT, sex TEXT,
    study TEXT NOT NULL, study_date TEXT, study_description TEXT,
    series TEXT NOT NULL, series_number TEXT, series_description TEXT,
    modality TEXT, body_part TEXT, instances INTEGER, size_mb REAL,
    licence TEXT, doi TEXT, folder TEXT NOT NULL
);
";
const INDEXES: &str = "
CREATE INDEX series_study ON series(study);
CREATE UNIQUE INDEX series_series ON series(series);
CREATE INDEX series_patient ON series(patient);
CREATE INDEX series_collection ON series(collection, modality);
";

/// Build the SQLite index at `db` from an `idc_index.parquet` file.
pub fn build_index(parquet: &Path, db: &Path) -> Result<u64, String> {
    use parquet::file::reader::{FileReader, SerializedFileReader};
    use parquet::record::Field;
    use parquet::schema::types::Type;

    let reader = SerializedFileReader::new(File::open(parquet).map_err(|e| e.to_string())?)
        .map_err(|e| format!("reading the IDC index: {e}"))?;
    let fields = reader
        .metadata()
        .file_metadata()
        .schema_descr()
        .root_schema()
        .get_fields()
        .to_vec();
    let mut picked = Vec::new();
    for name in COLUMNS {
        let f = fields
            .iter()
            .find(|f| f.name() == name)
            .ok_or_else(|| format!("the IDC index has no {name} column"))?;
        picked.push(f.clone());
    }
    let projection = Type::group_type_builder("schema")
        .with_fields(picked)
        .build()
        .map_err(|e| e.to_string())?;
    let tmp = db.with_extension("db.part");
    let _ = std::fs::remove_file(&tmp);
    let mut c = Connection::open(&tmp).map_err(|e| e.to_string())?;
    c.execute_batch(SCHEMA).map_err(|e| e.to_string())?;
    let tx = c.transaction().map_err(|e| e.to_string())?;
    let mut n = 0u64;
    {
        let mut ins = tx
            .prepare(&format!(
                "INSERT OR IGNORE INTO series VALUES ({})",
                ["?"; 17].join(",")
            ))
            .map_err(|e| e.to_string())?;
        let rows = reader
            .get_row_iter(Some(projection))
            .map_err(|e| e.to_string())?;
        for row in rows {
            let row = row.map_err(|e| e.to_string())?;
            let vals: Vec<rusqlite::types::Value> = row
                .get_column_iter()
                .map(|(_, f)| match f {
                    Field::Str(s) => rusqlite::types::Value::Text(s.clone()),
                    Field::Long(i) => rusqlite::types::Value::Integer(*i),
                    Field::Int(i) => rusqlite::types::Value::Integer(i64::from(*i)),
                    Field::Double(d) => rusqlite::types::Value::Real(*d),
                    Field::Float(d) => rusqlite::types::Value::Real(f64::from(*d)),
                    _ => rusqlite::types::Value::Null,
                })
                .collect();
            ins.execute(rusqlite::params_from_iter(vals))
                .map_err(|e| e.to_string())?;
            n += 1;
        }
    }
    tx.commit().map_err(|e| e.to_string())?;
    c.execute_batch(INDEXES).map_err(|e| e.to_string())?;
    drop(c);
    std::fs::rename(&tmp, db).map_err(|e| e.to_string())?;
    Ok(n)
}

/// The IDC index, opened (and if need be downloaded and built) when
/// first asked for.
#[derive(Default)]
pub(crate) struct IdcIndex(Mutex<Option<Arc<Mutex<Connection>>>>);

impl Server {
    fn idc_version(&self) -> String {
        self.config()
            .dicom
            .idc_version
            .clone()
            .unwrap_or_else(|| DEFAULT_VERSION.into())
    }

    /// The index, built on first use. Blocking: the first call downloads
    /// IDC's index file and can take a minute.
    fn idc(&self) -> Result<Arc<Mutex<Connection>>, String> {
        let mut slot = self.idc.0.locked();
        if let Some(c) = slot.as_ref() {
            return Ok(c.clone());
        }
        let version = self.idc_version();
        let dir = self.config().data_dir.join("dicom").join("idc");
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let db = dir.join(format!("idc-{version}.db"));
        if !db.exists() {
            let parquet = dir.join(format!("idc_index-{version}.parquet"));
            download(&index_url(&version), &parquet)?;
            let n = build_index(&parquet, &db)?;
            let _ = std::fs::remove_file(&parquet);
            log::info!("IDC index {version}: {n} series");
        }
        let c = Arc::new(Mutex::new(
            Connection::open(&db).map_err(|e| e.to_string())?,
        ));
        *slot = Some(c.clone());
        Ok(c)
    }
}

fn download(url: &str, to: &Path) -> Result<(), String> {
    let part = to.with_extension("part");
    let resp = agent().get(url).call().map_err(|e| format!("{url}: {e}"))?;
    let mut f = File::create(&part).map_err(|e| e.to_string())?;
    std::io::copy(
        &mut resp.into_body().into_with_config().limit(2 << 30).reader(),
        &mut f,
    )
    .map_err(|e| format!("{url}: {e}"))?;
    std::fs::rename(&part, to).map_err(|e| e.to_string())
}

// ---- Search ----

#[derive(Debug, Default, Deserialize, IntoParams, ToSchema)]
#[into_params(parameter_in = Query)]
pub struct StudyQuery {
    /// IDC collection id, such as `nlst` or `tcga_luad`.
    pub collection: Option<String>,
    /// A modality the study has, such as `CT` or `MR`.
    pub modality: Option<String>,
    /// Patient ID.
    pub patient: Option<String>,
    /// Study Instance UID.
    pub study: Option<String>,
    /// Body part examined, such as `CHEST`.
    pub body_part: Option<String>,
    /// Words in the study or series description.
    pub text: Option<String>,
    /// At most this many studies (default 50, at most 500).
    pub limit: Option<u32>,
    pub offset: Option<u32>,
}

/// One IDC study, as search lists it.
#[derive(Debug, Serialize, ToSchema)]
pub struct IdcStudy {
    pub study_uid: String,
    pub collection: String,
    pub patient: Option<String>,
    pub date: Option<String>,
    pub description: Option<String>,
    pub modalities: Vec<String>,
    pub series: u32,
    pub instances: i64,
    pub size_mb: f64,
    pub licence: Option<String>,
    pub doi: Option<String>,
}

/// Studies in the IDC index.
#[derive(Debug, Serialize, ToSchema)]
pub struct IdcStudies {
    /// The IDC release searched.
    pub version: String,
    pub studies: Vec<IdcStudy>,
}

/// Search IDC's studies: every filter given must hold for some series of
/// the study.
pub fn search(c: &Connection, q: &StudyQuery) -> Result<Vec<IdcStudy>, String> {
    let mut wh = Vec::new();
    let mut args: Vec<String> = Vec::new();
    let mut eq = |col: &str, v: &Option<String>, upper: bool| {
        if let Some(v) = v.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
            wh.push(format!("{col} = ?"));
            args.push(if upper {
                v.to_ascii_uppercase()
            } else {
                v.to_owned()
            });
        }
    };
    eq("collection", &q.collection, false);
    eq("modality", &q.modality, true);
    eq("patient", &q.patient, false);
    eq("study", &q.study, false);
    eq("body_part", &q.body_part, true);
    if let Some(t) = q.text.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
        wh.push("(study_description LIKE ? OR series_description LIKE ?)".into());
        let like = format!("%{}%", t.replace(['%', '_'], ""));
        args.push(like.clone());
        args.push(like);
    }
    let limit = q.limit.unwrap_or(50).clamp(1, 500);
    let offset = q.offset.unwrap_or(0);
    let filter = if wh.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", wh.join(" AND "))
    };
    let sql = format!(
        "SELECT study FROM series {filter} GROUP BY study ORDER BY MIN(collection), MIN(patient), study LIMIT {limit} OFFSET {offset}"
    );
    let mut stmt = c.prepare(&sql).map_err(|e| e.to_string())?;
    let uids: Vec<String> = stmt
        .query_map(rusqlite::params_from_iter(&args), |r| r.get(0))
        .map_err(|e| e.to_string())?
        .collect::<Result<_, _>>()
        .map_err(|e| e.to_string())?;
    uids.iter().map(|u| study(c, u)).collect()
}

fn study(c: &Connection, uid: &str) -> Result<IdcStudy, String> {
    let s = series_of(c, uid)?;
    let first = s.first().ok_or_else(|| format!("no study {uid} in IDC"))?;
    let mut modalities: Vec<String> = s.iter().filter_map(|x| x.modality.clone()).collect();
    modalities.sort();
    modalities.dedup();
    Ok(IdcStudy {
        study_uid: uid.to_owned(),
        collection: first.collection.clone(),
        patient: first.patient.clone(),
        date: first.study_date.clone(),
        description: first.study_description.clone(),
        modalities,
        series: s.len() as u32,
        instances: s.iter().map(|x| x.instances).sum(),
        size_mb: s.iter().map(|x| x.size_mb).sum(),
        licence: first.licence.clone(),
        doi: first.doi.clone(),
    })
}

/// One IDC series.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct IdcSeries {
    pub series_uid: String,
    pub study_uid: String,
    pub collection: String,
    pub patient: Option<String>,
    pub study_date: Option<String>,
    pub study_description: Option<String>,
    pub number: Option<String>,
    pub description: Option<String>,
    pub modality: Option<String>,
    pub body_part: Option<String>,
    pub instances: i64,
    pub size_mb: f64,
    pub licence: Option<String>,
    pub doi: Option<String>,
    /// The series' folder in `s3://idc-open-data`.
    pub folder: String,
}

const SERIES_COLS: &str = "series, study, collection, patient, study_date, study_description, series_number, series_description, modality, body_part, instances, size_mb, licence, doi, folder";

fn series_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<IdcSeries> {
    Ok(IdcSeries {
        series_uid: r.get(0)?,
        study_uid: r.get(1)?,
        collection: r.get(2)?,
        patient: r.get(3)?,
        study_date: r.get(4)?,
        study_description: r.get(5)?,
        number: r.get(6)?,
        description: r.get(7)?,
        modality: r.get(8)?,
        body_part: r.get(9)?,
        instances: r.get::<_, Option<i64>>(10)?.unwrap_or(0),
        size_mb: r.get::<_, Option<f64>>(11)?.unwrap_or(0.0),
        licence: r.get(12)?,
        doi: r.get(13)?,
        folder: r.get(14)?,
    })
}

/// A study's series, in series number order.
pub fn series_of(c: &Connection, study: &str) -> Result<Vec<IdcSeries>, String> {
    let mut stmt = c
        .prepare(&format!(
            "SELECT {SERIES_COLS} FROM series WHERE study = ? ORDER BY CAST(series_number AS INTEGER), series"
        ))
        .map_err(|e| e.to_string())?;
    stmt.query_map(params![study], series_row)
        .map_err(|e| e.to_string())?
        .collect::<Result<_, _>>()
        .map_err(|e| e.to_string())
}

fn one_series(c: &Connection, uid: &str) -> Result<Option<IdcSeries>, String> {
    let mut stmt = c
        .prepare(&format!(
            "SELECT {SERIES_COLS} FROM series WHERE series = ?"
        ))
        .map_err(|e| e.to_string())?;
    let mut rows = stmt
        .query_map(params![uid], series_row)
        .map_err(|e| e.to_string())?;
    rows.next().transpose().map_err(|e| e.to_string())
}

fn index_error(e: String) -> ApiError {
    ApiError::new(
        axum::http::StatusCode::BAD_GATEWAY,
        format!("the IDC index: {e}"),
    )
}

/// `GET /api/v1/idc/studies`.
#[utoipa::path(
    get,
    path = "/api/v1/idc/studies",
    tag = "dicom",
    summary = "Search the Imaging Data Commons' studies (the first search downloads IDC's index, about 80 MB)",
    params(StudyQuery),
    responses((status = 200, body = IdcStudies), (status = 401, description = "Not signed in", body = ErrorBody), (status = 502, description = "IDC's index could not be fetched or read", body = ErrorBody))
)]
pub(crate) async fn search_studies(
    State(st): St,
    _c: Caller,
    Query(q): Query<StudyQuery>,
) -> ApiResult<Json<IdcStudies>> {
    let st2 = st.clone();
    let studies = blocking_api(move || {
        let c = st2.idc().map_err(index_error)?;
        let c = c.locked();
        search(&c, &q).map_err(index_error)
    })
    .await?;
    Ok(Json(IdcStudies {
        version: st.idc_version(),
        studies,
    }))
}

/// `GET /api/v1/idc/studies/{study}/series`.
#[utoipa::path(
    get,
    path = "/api/v1/idc/studies/{study}/series",
    tag = "dicom",
    summary = "One Imaging Data Commons study's series",
    params(("study" = String, Path, description = "Study Instance UID")),
    responses((status = 200, body = Vec<IdcSeries>), (status = 401, description = "Not signed in", body = ErrorBody), (status = 404, description = "Not in IDC", body = ErrorBody), (status = 502, description = "IDC's index could not be fetched or read", body = ErrorBody))
)]
pub(crate) async fn study_series(
    State(st): St,
    _c: Caller,
    UrlPath(study): UrlPath<String>,
) -> ApiResult<Json<Vec<IdcSeries>>> {
    let list = blocking_api(move || {
        let c = st.idc().map_err(index_error)?;
        let c = c.locked();
        series_of(&c, &study).map_err(index_error)
    })
    .await?;
    if list.is_empty() {
        return Err(ApiError::not_found("no such study in IDC"));
    }
    Ok(Json(list))
}

// ---- Import ----

/// What to pull from IDC: whole studies, single series, or both.
#[derive(Debug, Default, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ImportBody {
    #[serde(default)]
    pub studies: Vec<String>,
    #[serde(default)]
    pub series: Vec<String>,
}

/// `POST /api/v1/projects/{p}/dicomweb/idc`.
#[utoipa::path(
    post,
    path = "/api/v1/projects/{p}/dicomweb/idc",
    tag = "dicom",
    summary = "Pull studies or series from the Imaging Data Commons into the project's archive, in a background job",
    params(("p" = String, Path, description = "Project id")),
    request_body = ImportBody,
    responses((status = 200, body = JobStatus), (status = 400, description = "Nothing to pull, or more than [dicom] idc_max_gb", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "May not change the project, or another project holds a study", body = ErrorBody), (status = 404, description = "No such project, or not in IDC", body = ErrorBody), (status = 502, description = "IDC's index could not be fetched or read", body = ErrorBody))
)]
pub(crate) async fn import(
    State(st): St,
    c: Caller,
    UrlPath(p): UrlPath<String>,
    Json(body): Json<ImportBody>,
) -> ApiResult<Json<JobStatus>> {
    let (_, access, _) = st.visible(&c.user, &p).await?;
    access
        .check(Action::Organise)
        .map_err(ApiError::forbidden)?;
    if body.studies.is_empty() && body.series.is_empty() {
        return Err(ApiError::bad("name studies or series to pull"));
    }
    let st2 = st.clone();
    let picked = blocking_api(move || {
        let c = st2.idc().map_err(index_error)?;
        let c = c.locked();
        let mut out: Vec<IdcSeries> = Vec::new();
        for s in &body.studies {
            let list = series_of(&c, s.trim()).map_err(index_error)?;
            if list.is_empty() {
                return Err(ApiError::not_found(format!("study {s} is not in IDC")));
            }
            out.extend(list);
        }
        for s in &body.series {
            let one = one_series(&c, s.trim())
                .map_err(index_error)?
                .ok_or_else(|| ApiError::not_found(format!("series {s} is not in IDC")))?;
            out.push(one);
        }
        let mut seen = std::collections::HashSet::new();
        out.retain(|s| seen.insert(s.series_uid.clone()));
        Ok(out)
    })
    .await?;
    let max_gb = st.config().dicom.idc_max_gb.unwrap_or(DEFAULT_MAX_GB);
    let mb: f64 = picked.iter().map(|s| s.size_mb).sum();
    if mb / 1000.0 > max_gb {
        return Err(ApiError::bad(format!(
            "that is {:.1} GB, more than this server pulls at once ({max_gb} GB, [dicom] idc_max_gb)",
            mb / 1000.0
        )));
    }
    for study in picked.iter().map(|s| &s.study_uid) {
        if st.db.dicom_study_holder_other(&p, study).await? {
            return Err(ApiError::forbidden(format!(
                "another project holds study {study}"
            )));
        }
    }
    let studies: Vec<String> = {
        let mut seen = std::collections::HashSet::new();
        picked
            .iter()
            .filter(|s| seen.insert(s.study_uid.clone()))
            .map(|s| s.study_uid.clone())
            .collect()
    };
    let spec = JobSpec {
        kind: "idc_import".into(),
        user: c.user.login.clone(),
        project: Some(p.clone()),
        label: format!(
            "Pull {} series ({:.0} MB) from the Imaging Data Commons",
            picked.len(),
            mb
        ),
        ..Default::default()
    };
    let archive = st.archive()?;
    let (st2, user) = (st.clone(), c.user.clone());
    let job = st.jobs.submit(
        spec,
        Box::new(move |pr: &Progress| {
            let total: i64 = picked.iter().map(|s| s.instances).sum();
            pr.set_total(total.max(1) as usize);
            let (mut stored, mut failed, mut bytes) = (0usize, Vec::<String>::new(), 0u64);
            let mut reused = 0usize;
            for study in &studies {
                if let Err(e) = crate::sync::wait(st2.db.mark_dicom_public(study, "idc")) {
                    log::warn!("study {study}: {e}");
                }
            }
            for s in &picked {
                if pr.cancelled() {
                    return Err(patina_core::analysis::CANCELLED.into());
                }
                // A series the archive already holds whole (kept by
                // `[dicom] keep_public_studies`) is not downloaded again.
                let have = archive
                    .instances(&s.series_uid)
                    .map(|v| v.len())
                    .unwrap_or(0);
                if s.instances > 0
                    && have as i64 >= s.instances
                    && !matches!(
                        crate::sync::wait(st2.db.claim_dicom_study(&p, &s.study_uid, &user.login)),
                        Ok(crate::db::Claim::Taken) | Err(_)
                    )
                {
                    reused += have;
                    for _ in 0..have {
                        pr.step();
                    }
                    continue;
                }
                pr.set_message(format!(
                    "{} {} {}",
                    s.modality.as_deref().unwrap_or(""),
                    s.description.as_deref().unwrap_or(""),
                    s.series_uid
                ));
                let objects = patina_catalog::list_s3(BUCKET, &format!("{}/", s.folder))?;
                let r = fetch_series(&objects, pr, |b| {
                    store_one(&st2, archive.as_ref(), &p, &user.login, None, b)
                        .map(|_| ())
                        .map_err(|(i, why)| {
                            format!(
                                "{}: failure {why:04X}",
                                i.map(|i| i.sop_instance_uid).unwrap_or_default()
                            )
                        })
                });
                stored += r.stored;
                bytes += r.bytes;
                failed.extend(r.failed);
            }
            crate::sync::wait(st2.audit(
                &user,
                "dicom.idc_import",
                Some(&p),
                studies.first().map(String::as_str),
                json!({"stored": stored, "reused": reused, "failed": failed.len(), "studies": studies}),
            ));
            Ok(json!({
                "stored": stored,
                "reused": reused,
                "failed": failed,
                "bytes": bytes,
                "studies": studies,
                "series": picked.iter().map(|s| json!({
                    "series_uid": s.series_uid,
                    "collection": s.collection,
                    "licence": s.licence,
                    "doi": s.doi,
                })).collect::<Vec<Value>>(),
            }))
        }),
    );
    Ok(Json(job.status()))
}

struct Fetched {
    stored: usize,
    bytes: u64,
    failed: Vec<String>,
}

/// Fetch each object, check it against the listing (size, and MD5 when
/// the ETag is one), and hand it to `store`. A few at a time.
fn fetch_series(
    objects: &[patina_catalog::Object],
    pr: &Progress,
    store: impl Fn(&[u8]) -> Result<(), String> + Sync,
) -> Fetched {
    const THREADS: usize = 6;
    let agent = agent();
    let out = Mutex::new(Fetched {
        stored: 0,
        bytes: 0,
        failed: Vec::new(),
    });
    let next = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..THREADS {
            scope.spawn(|| {
                loop {
                    if pr.cancelled() {
                        return;
                    }
                    let k = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(o) = objects.get(k) else { return };
                    let r = get_checked(&agent, o).and_then(|b| store(&b).map(|()| b.len()));
                    let mut out = out.locked();
                    match r {
                        Ok(n) => {
                            out.stored += 1;
                            out.bytes += n as u64;
                        }
                        Err(e) => out.failed.push(format!("{}: {e}", o.key)),
                    }
                    drop(out);
                    pr.step();
                }
            });
        }
    });
    out.into_inner().expect("fetch tally")
}

fn get_checked(agent: &ureq::Agent, o: &patina_catalog::Object) -> Result<Vec<u8>, String> {
    use md5::Digest;
    let url = format!("https://{BUCKET}.s3.amazonaws.com/{}", o.key);
    let mut last = String::new();
    for attempt in 0..3 {
        if attempt > 0 {
            std::thread::sleep(Duration::from_secs(2 << attempt));
        }
        let resp = match agent.get(&url).call() {
            Ok(r) => r,
            Err(e) => {
                last = e.to_string();
                continue;
            }
        };
        let mut b = Vec::with_capacity(o.size as usize);
        if let Err(e) = resp
            .into_body()
            .into_with_config()
            .limit(o.size + 1)
            .reader()
            .read_to_end(&mut b)
        {
            last = e.to_string();
            continue;
        }
        if b.len() as u64 != o.size {
            last = format!("{} bytes where the bucket lists {}", b.len(), o.size);
            continue;
        }
        // A single-part upload's ETag is the MD5 of the object.
        if o.etag.len() == 32 && !o.etag.contains('-') {
            let md5 = format!("{:x}", md5::Md5::digest(&b));
            if !md5.eq_ignore_ascii_case(&o.etag) {
                last = format!("MD5 {md5} where the bucket lists {}", o.etag);
                continue;
            }
        }
        return Ok(b);
    }
    Err(last)
}

pub(crate) fn routes() -> Router<Arc<Server>> {
    Router::new()
        .route("/api/v1/idc/studies", get(search_studies))
        .route("/api/v1/idc/studies/{study}/series", get(study_series))
        .route("/api/v1/projects/{p}/dicomweb/idc", post(import))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn small() -> (tempfile::TempDir, Connection) {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("idc.db");
        let n = build_index(
            Path::new(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/data/idc_index_small.parquet"
            )),
            &db,
        )
        .unwrap();
        assert_eq!(n, 4);
        let c = Connection::open(&db).unwrap();
        (dir, c)
    }

    #[test]
    fn searches_studies_by_their_series() {
        let (_d, c) = small();
        let all = search(&c, &StudyQuery::default()).unwrap();
        assert_eq!(all.len(), 3);
        let first = &all[0];
        assert_eq!(first.study_uid, "1.2.3.1");
        assert_eq!(first.modalities, ["CT", "SEG"]);
        assert_eq!((first.series, first.instances), (2, 101));
        assert!((first.size_mb - 52.9).abs() < 1e-9);
        assert_eq!(first.licence.as_deref(), Some("CC BY 4.0"));

        let q = |f: fn(&mut StudyQuery)| {
            let mut q = StudyQuery::default();
            f(&mut q);
            search(&c, &q)
                .unwrap()
                .into_iter()
                .map(|s| s.study_uid)
                .collect::<Vec<_>>()
        };
        assert_eq!(q(|q| q.modality = Some("mr".into())), ["1.2.3.3"]);
        assert_eq!(q(|q| q.collection = Some("demo_ct".into())).len(), 2);
        assert_eq!(q(|q| q.text = Some("mask".into())), ["1.2.3.1"]);
        assert_eq!(q(|q| q.patient = Some("P-2".into())), ["1.2.3.2"]);
        assert_eq!(q(|q| q.body_part = Some("brain".into())), ["1.2.3.3"]);
        assert_eq!(
            q(|q| {
                q.limit = Some(1);
                q.offset = Some(1);
            }),
            ["1.2.3.2"]
        );
        assert!(q(|q| q.study = Some("9.9".into())).is_empty());
    }

    #[test]
    fn lists_a_studys_series_with_their_folders() {
        let (_d, c) = small();
        let s = series_of(&c, "1.2.3.1").unwrap();
        assert_eq!(s.len(), 2);
        assert_eq!(s[0].number.as_deref(), Some("1"), "by series number");
        assert_eq!(s[1].folder, "00000000-0000-0000-0000-000000000001");
        assert_eq!(s[0].body_part, None);
        assert!(one_series(&c, "1.2.3.3.1").unwrap().is_some());
        assert!(one_series(&c, "nope").unwrap().is_none());
    }

    /// The real index, when `PATINA_IDC_PARQUET` names a downloaded
    /// `idc_index.parquet`.
    #[test]
    fn reads_the_real_index() {
        let Ok(path) = std::env::var("PATINA_IDC_PARQUET") else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let t = std::time::Instant::now();
        let n = build_index(Path::new(&path), &dir.path().join("idc.db")).unwrap();
        eprintln!("{n} series in {:?}", t.elapsed());
        assert!(n > 1_000_000);
    }
}
