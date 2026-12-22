//! QIDO-RS search over the studies a project holds (step S3 of
//! docs/dicom-server.md): studies, series and instances, in one study or
//! across the project.
//!
//! Searches run on the archive's index, not the files, so only indexed
//! attributes can be matched and returned (see [`ATTRS`]). Matching follows
//! PS3.4 C.2.2.2: an empty value matches anything; UIDs may be a list; dates
//! and times may be a range (`20240101-20241231`, `-2024`, `2024-`); other
//! text matches exactly, or with `*` and `?` wildcards, and person names
//! regardless of case. A search may also name attributes of the levels
//! above (patient ID in a series search). Searching by anything else is
//! refused, rather than silently ignored.

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::extract::{Path as UrlPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use patina_dicom_store::{Instance, SeriesRow, StudyRow};
use serde_json::{Value, json};

use crate::dicomweb::{base, blocking, check_accept, dicom_json, held, uid, ur};
#[allow(unused_imports)]
use crate::error::ErrorBody;
use crate::error::{ApiError, ApiResult};
use crate::server::{Caller, Server, St};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Level {
    Study,
    Series,
    Instance,
}

/// An attribute QIDO can match and return: keyword, tag, VR, level.
type Attr = (&'static str, &'static str, &'static str, Level);

const ATTRS: &[Attr] = &[
    ("StudyInstanceUID", "0020000D", "UI", Level::Study),
    ("PatientName", "00100010", "PN", Level::Study),
    ("PatientID", "00100020", "LO", Level::Study),
    ("PatientBirthDate", "00100030", "DA", Level::Study),
    ("PatientSex", "00100040", "CS", Level::Study),
    ("StudyDate", "00080020", "DA", Level::Study),
    ("StudyTime", "00080030", "TM", Level::Study),
    ("AccessionNumber", "00080050", "SH", Level::Study),
    ("StudyID", "00200010", "SH", Level::Study),
    ("StudyDescription", "00081030", "LO", Level::Study),
    ("ReferringPhysicianName", "00080090", "PN", Level::Study),
    ("ModalitiesInStudy", "00080061", "CS", Level::Study),
    ("NumberOfStudyRelatedSeries", "00201206", "IS", Level::Study),
    (
        "NumberOfStudyRelatedInstances",
        "00201208",
        "IS",
        Level::Study,
    ),
    ("SeriesInstanceUID", "0020000E", "UI", Level::Series),
    ("Modality", "00080060", "CS", Level::Series),
    ("SeriesNumber", "00200011", "IS", Level::Series),
    ("SeriesDescription", "0008103E", "LO", Level::Series),
    ("BodyPartExamined", "00180015", "CS", Level::Series),
    (
        "NumberOfSeriesRelatedInstances",
        "00201209",
        "IS",
        Level::Series,
    ),
    ("SOPInstanceUID", "00080018", "UI", Level::Instance),
    ("SOPClassUID", "00080016", "UI", Level::Instance),
    ("InstanceNumber", "00200013", "IS", Level::Instance),
    ("Rows", "00280010", "US", Level::Instance),
    ("Columns", "00280011", "US", Level::Instance),
    ("NumberOfFrames", "00280008", "IS", Level::Instance),
    (
        "AvailableTransferSyntaxUID",
        "00083002",
        "UI",
        Level::Instance,
    ),
];

fn attr(key: &str) -> Option<&'static Attr> {
    let key = key.trim();
    ATTRS
        .iter()
        .find(|a| a.0.eq_ignore_ascii_case(key) || a.1.eq_ignore_ascii_case(key))
}

/// One result's attributes, by tag: its values as text.
type Record = BTreeMap<&'static str, Vec<String>>;

fn some(v: &str) -> Vec<String> {
    if v.is_empty() {
        Vec::new()
    } else {
        vec![v.to_owned()]
    }
}

fn number(v: Option<i64>) -> Vec<String> {
    v.map(|n| vec![n.to_string()]).unwrap_or_default()
}

fn study_record(s: &StudyRow) -> Record {
    BTreeMap::from([
        ("0020000D", some(&s.study_instance_uid)),
        ("00100010", some(&s.patient_name)),
        ("00100020", some(&s.patient_id)),
        ("00100030", some(&s.patient_birth_date)),
        ("00100040", some(&s.patient_sex)),
        ("00080020", some(&s.study_date)),
        ("00080030", some(&s.study_time)),
        ("00080050", some(&s.accession_number)),
        ("00200010", some(&s.study_id)),
        ("00081030", some(&s.study_description)),
        ("00080090", some(&s.referring_physician_name)),
        ("00080061", s.modalities.clone()),
        ("00201206", number(Some(s.series))),
        ("00201208", number(Some(s.instances))),
    ])
}

fn series_record(s: &SeriesRow) -> Record {
    BTreeMap::from([
        ("0020000D", some(&s.study_instance_uid)),
        ("0020000E", some(&s.series_instance_uid)),
        ("00080060", some(&s.modality)),
        ("00200011", number(s.series_number)),
        ("0008103E", some(&s.series_description)),
        ("00180015", some(&s.body_part_examined)),
        ("00201209", number(Some(s.instances))),
    ])
}

fn instance_record(i: &Instance) -> Record {
    BTreeMap::from([
        ("0020000D", some(&i.study_instance_uid)),
        ("0020000E", some(&i.series_instance_uid)),
        ("00080018", some(&i.sop_instance_uid)),
        ("00080016", some(&i.sop_class_uid)),
        ("00200013", number(i.instance_number)),
        ("00280010", number(i.rows)),
        ("00280011", number(i.columns)),
        ("00280008", number(i.frames)),
        ("00083002", some(&i.transfer_syntax_uid)),
    ])
}

/// `*` any run of characters, `?` any one.
fn wildcard(pattern: &[char], text: &[char]) -> bool {
    match pattern.split_first() {
        None => text.is_empty(),
        Some(('*', rest)) => (0..=text.len()).any(|i| wildcard(rest, &text[i..])),
        Some(('?', rest)) => !text.is_empty() && wildcard(rest, &text[1..]),
        Some((c, rest)) => text.first() == Some(c) && wildcard(rest, &text[1..]),
    }
}

/// Does one value match the query value `q` for an attribute of `vr`?
fn matches_one(vr: &str, q: &str, value: &str) -> bool {
    match vr {
        "UI" => q.split(['\\', ',']).any(|u| u.trim() == value),
        "DA" | "TM" | "DT" if q.contains('-') => {
            let (from, to) = q.split_once('-').unwrap_or((q, q));
            let from = from.trim();
            let to = to.trim();
            // Times compare by their digits: "1015" is within "1000-1100".
            let v = value.trim();
            (from.is_empty() || v >= from) && (to.is_empty() || v <= to || v.starts_with(to))
        }
        "IS" | "US" => q.trim().parse::<i64>().ok() == value.parse::<i64>().ok(),
        "PN" => {
            let p: Vec<char> = q.to_lowercase().chars().collect();
            let t: Vec<char> = value.to_lowercase().chars().collect();
            wildcard(&p, &t)
        }
        _ => {
            let p: Vec<char> = q.chars().collect();
            let t: Vec<char> = value.chars().collect();
            wildcard(&p, &t)
        }
    }
}

/// The parsed search: attributes to match, and paging.
struct Search {
    filters: Vec<(&'static Attr, String)>,
    limit: Option<usize>,
    offset: usize,
}

fn search(params: &[(String, String)], level: Level) -> ApiResult<Search> {
    let mut s = Search {
        filters: Vec::new(),
        limit: None,
        offset: 0,
    };
    let number = |k: &str, v: &str| {
        v.trim()
            .parse::<usize>()
            .map_err(|_| ApiError::bad(format!("{k} must be a whole number, not {v}")))
    };
    for (k, v) in params {
        match k.to_ascii_lowercase().as_str() {
            "limit" => s.limit = Some(number(k, v)?),
            "offset" => s.offset = number(k, v)?,
            // Every indexed attribute is always returned; fuzzy matching of
            // names is not offered.
            "includefield" | "fuzzymatching" => {}
            _ => {
                let a = attr(k).ok_or_else(|| {
                    ApiError::bad(format!("cannot search by {k}; see docs/dicom-server.md"))
                })?;
                if a.3 > level {
                    return Err(ApiError::bad(format!(
                        "{} is not an attribute of this search's level or above",
                        a.0
                    )));
                }
                if !v.is_empty() {
                    s.filters.push((a, v.clone()));
                }
            }
        }
    }
    Ok(s)
}

impl Search {
    /// Does `record` match every filter of `level` (filters of other levels
    /// are left for the records they belong to)?
    fn keeps(&self, record: &Record, level: Level) -> bool {
        self.filters
            .iter()
            .filter(|(a, _)| a.3 == level)
            .all(|((_, tag, vr, _), q)| {
                record
                    .get(tag)
                    .is_some_and(|vals| vals.iter().any(|v| matches_one(vr, q, v)))
            })
    }

    fn page<T>(&self, v: Vec<T>) -> Vec<T> {
        let it = v.into_iter().skip(self.offset);
        match self.limit {
            Some(n) if n > 0 => it.take(n).collect(),
            _ => it.collect(),
        }
    }
}

/// A record as DICOM JSON, with its RetrieveURL.
fn to_json(record: &Record, url: String) -> Value {
    let mut m = serde_json::Map::new();
    for (tag, values) in record {
        let vr = ATTRS.iter().find(|a| a.1 == *tag).map_or("UN", |a| a.2);
        let v = if values.is_empty() {
            json!({ "vr": vr })
        } else {
            let vals: Vec<Value> = values
                .iter()
                .map(|x| match vr {
                    "PN" => json!({ "Alphabetic": x }),
                    "IS" | "US" => x.parse::<i64>().map_or_else(|_| json!(x), |n| json!(n)),
                    _ => json!(x),
                })
                .collect();
            json!({ "vr": vr, "Value": vals })
        };
        m.insert((*tag).to_owned(), v);
    }
    m.insert("00081190".into(), ur(url));
    Value::Object(m)
}

/// The project's studies that match, as index rows, newest first.
async fn find_studies(
    st: &Server,
    p: &str,
    s: &Search,
    only: Option<&str>,
) -> ApiResult<Vec<(StudyRow, Record)>> {
    let held = match only {
        Some(study) => vec![study.to_owned()],
        None => st.db.dicom_studies(p)?,
    };
    let archive = st.archive()?;
    let rows = blocking(move || {
        let mut out = Vec::new();
        for uid in held {
            match archive.study(&uid) {
                Ok(r) => out.push(r),
                Err(patina_dicom_store::Error::NotFound(_)) => {}
                Err(e) => return Err(e),
            }
        }
        Ok(out)
    })
    .await?;
    let mut rows: Vec<_> = rows
        .into_iter()
        .map(|r| {
            let rec = study_record(&r);
            (r, rec)
        })
        .filter(|(_, rec)| s.keeps(rec, Level::Study))
        .collect();
    rows.sort_by(|a, b| {
        (&b.0.study_date, &b.0.study_time)
            .cmp(&(&a.0.study_date, &a.0.study_time))
            .then_with(|| a.0.study_instance_uid.cmp(&b.0.study_instance_uid))
    });
    Ok(rows)
}

/// The matching series of the given studies, by study then series number.
async fn find_series(
    st: &Server,
    studies: Vec<String>,
    s: &Search,
    only: Option<&str>,
) -> ApiResult<Vec<(SeriesRow, Record)>> {
    let archive = st.archive()?;
    let only = only.map(str::to_owned);
    let rows = blocking(move || {
        let mut out = Vec::new();
        for study in studies {
            for r in archive.series(&study)? {
                if only.as_ref().is_none_or(|o| *o == r.series_instance_uid) {
                    out.push(r);
                }
            }
        }
        Ok(out)
    })
    .await?;
    let mut rows: Vec<_> = rows
        .into_iter()
        .map(|r| {
            let rec = series_record(&r);
            (r, rec)
        })
        .filter(|(_, rec)| s.keeps(rec, Level::Series))
        .collect();
    rows.sort_by(|a, b| {
        (
            &a.0.study_instance_uid,
            a.0.series_number,
            &a.0.series_instance_uid,
        )
            .cmp(&(
                &b.0.study_instance_uid,
                b.0.series_number,
                &b.0.series_instance_uid,
            ))
    });
    Ok(rows)
}

async fn find_instances(
    st: &Server,
    series: Vec<String>,
    s: &Search,
) -> ApiResult<Vec<(Instance, Record)>> {
    let archive = st.archive()?;
    let rows = blocking(move || {
        let mut out = Vec::new();
        for se in series {
            out.extend(archive.instances(&se)?);
        }
        Ok(out)
    })
    .await?;
    let mut rows: Vec<_> = rows
        .into_iter()
        .map(|r| {
            let rec = instance_record(&r);
            (r, rec)
        })
        .filter(|(_, rec)| s.keeps(rec, Level::Instance))
        .collect();
    rows.sort_by(|a, b| {
        (
            &a.0.series_instance_uid,
            a.0.instance_number,
            &a.0.sop_instance_uid,
        )
            .cmp(&(
                &b.0.series_instance_uid,
                b.0.instance_number,
                &b.0.sop_instance_uid,
            ))
    });
    Ok(rows)
}

type Params = Query<Vec<(String, String)>>;

fn answer(items: Vec<Value>) -> Response {
    dicom_json(StatusCode::OK, Value::Array(items))
}

fn series_url(base: &str, r: &SeriesRow) -> String {
    format!(
        "{base}/studies/{}/series/{}",
        r.study_instance_uid, r.series_instance_uid
    )
}

fn instance_url(base: &str, r: &Instance) -> String {
    format!(
        "{base}/studies/{}/series/{}/instances/{}",
        r.study_instance_uid, r.series_instance_uid, r.sop_instance_uid
    )
}

/// Series search, the study filters already applied to `studies`.
async fn series_answer(
    st: &Server,
    headers: &HeaderMap,
    p: &str,
    studies: Vec<String>,
    s: &Search,
) -> ApiResult<Response> {
    let base = base(st, headers, p);
    let rows = find_series(st, studies, s, None).await?;
    Ok(answer(
        s.page(rows)
            .iter()
            .map(|(r, rec)| to_json(rec, series_url(&base, r)))
            .collect(),
    ))
}

async fn instances_answer(
    st: &Server,
    headers: &HeaderMap,
    p: &str,
    series: Vec<String>,
    s: &Search,
) -> ApiResult<Response> {
    let base = base(st, headers, p);
    let rows = find_instances(st, series, s).await?;
    Ok(answer(
        s.page(rows)
            .iter()
            .map(|(r, rec)| to_json(rec, instance_url(&base, r)))
            .collect(),
    ))
}

const FILTERS: &str = "Attributes to match (PatientName, PatientID, StudyDate, AccessionNumber, ModalitiesInStudy, Modality, SeriesInstanceUID, ... or their tags), plus limit, offset, includefield";

/// `GET .../dicomweb/studies`: the project's studies that match.
#[utoipa::path(
    get,
    path = "/api/v1/projects/{p}/dicomweb/studies",
    tag = "dicom",
    summary = "Search the project's studies (QIDO-RS)",
    params(("p" = String, Path, description = "Project id"), ("query" = Option<String>, Query, description = FILTERS)),
    responses((status = 200, description = "Matching studies in DICOM JSON (application/dicom+json)"), (status = 400, description = "An attribute that cannot be searched", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 404, description = "No such project", body = ErrorBody), (status = 406, description = "Not a type this resource is served as", body = ErrorBody))
)]
pub(crate) async fn search_studies(
    State(st): St,
    c: Caller,
    UrlPath(p): UrlPath<String>,
    Query(params): Params,
    headers: HeaderMap,
) -> ApiResult<Response> {
    check_accept(&headers, false)?;
    st.visible(&c.user, &p)?;
    let s = search(&params, Level::Study)?;
    let base = base(&st, &headers, &p);
    let rows = find_studies(&st, &p, &s, None).await?;
    Ok(answer(
        s.page(rows)
            .iter()
            .map(|(r, rec)| to_json(rec, format!("{base}/studies/{}", r.study_instance_uid)))
            .collect(),
    ))
}

/// `GET .../dicomweb/series`: matching series across the project's studies.
#[utoipa::path(
    get,
    path = "/api/v1/projects/{p}/dicomweb/series",
    tag = "dicom",
    summary = "Search series across the project's studies (QIDO-RS)",
    params(("p" = String, Path, description = "Project id"), ("query" = Option<String>, Query, description = FILTERS)),
    responses((status = 200, description = "Matching series in DICOM JSON (application/dicom+json)"), (status = 400, description = "An attribute that cannot be searched", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 404, description = "No such project", body = ErrorBody), (status = 406, description = "Not a type this resource is served as", body = ErrorBody))
)]
pub(crate) async fn search_all_series(
    State(st): St,
    c: Caller,
    UrlPath(p): UrlPath<String>,
    Query(params): Params,
    headers: HeaderMap,
) -> ApiResult<Response> {
    check_accept(&headers, false)?;
    st.visible(&c.user, &p)?;
    let s = search(&params, Level::Series)?;
    let studies = find_studies(&st, &p, &s, None).await?;
    let studies = studies
        .into_iter()
        .map(|r| r.0.study_instance_uid)
        .collect();
    series_answer(&st, &headers, &p, studies, &s).await
}

/// `GET .../dicomweb/studies/{study}/series`.
#[utoipa::path(
    get,
    path = "/api/v1/projects/{p}/dicomweb/studies/{study}/series",
    tag = "dicom",
    summary = "Search a study's series (QIDO-RS)",
    params(("p" = String, Path, description = "Project id"), ("study" = String, Path, description = "Study Instance UID"), ("query" = Option<String>, Query, description = FILTERS)),
    responses((status = 200, description = "Matching series in DICOM JSON (application/dicom+json)"), (status = 400, description = "An attribute that cannot be searched", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 404, description = "No such project or study", body = ErrorBody), (status = 406, description = "Not a type this resource is served as", body = ErrorBody))
)]
pub(crate) async fn search_study_series(
    State(st): St,
    c: Caller,
    UrlPath((p, study)): UrlPath<(String, String)>,
    Query(params): Params,
    headers: HeaderMap,
) -> ApiResult<Response> {
    check_accept(&headers, false)?;
    held(&st, &c, &p, &study)?;
    let s = search(&params, Level::Series)?;
    let studies = find_studies(&st, &p, &s, Some(&study)).await?;
    let studies = studies
        .into_iter()
        .map(|r| r.0.study_instance_uid)
        .collect();
    series_answer(&st, &headers, &p, studies, &s).await
}

/// `GET .../dicomweb/instances`: matching instances across the project.
#[utoipa::path(
    get,
    path = "/api/v1/projects/{p}/dicomweb/instances",
    tag = "dicom",
    summary = "Search instances across the project's studies (QIDO-RS)",
    params(("p" = String, Path, description = "Project id"), ("query" = Option<String>, Query, description = FILTERS)),
    responses((status = 200, description = "Matching instances in DICOM JSON (application/dicom+json)"), (status = 400, description = "An attribute that cannot be searched", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 404, description = "No such project", body = ErrorBody), (status = 406, description = "Not a type this resource is served as", body = ErrorBody))
)]
pub(crate) async fn search_all_instances(
    State(st): St,
    c: Caller,
    UrlPath(p): UrlPath<String>,
    Query(params): Params,
    headers: HeaderMap,
) -> ApiResult<Response> {
    check_accept(&headers, false)?;
    st.visible(&c.user, &p)?;
    let s = search(&params, Level::Instance)?;
    instances_in(&st, &headers, &p, None, None, &s).await
}

/// `GET .../dicomweb/studies/{study}/instances`.
#[utoipa::path(
    get,
    path = "/api/v1/projects/{p}/dicomweb/studies/{study}/instances",
    tag = "dicom",
    summary = "Search a study's instances (QIDO-RS)",
    params(("p" = String, Path, description = "Project id"), ("study" = String, Path, description = "Study Instance UID"), ("query" = Option<String>, Query, description = FILTERS)),
    responses((status = 200, description = "Matching instances in DICOM JSON (application/dicom+json)"), (status = 400, description = "An attribute that cannot be searched", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 404, description = "No such project or study", body = ErrorBody), (status = 406, description = "Not a type this resource is served as", body = ErrorBody))
)]
pub(crate) async fn search_study_instances(
    State(st): St,
    c: Caller,
    UrlPath((p, study)): UrlPath<(String, String)>,
    Query(params): Params,
    headers: HeaderMap,
) -> ApiResult<Response> {
    check_accept(&headers, false)?;
    held(&st, &c, &p, &study)?;
    let s = search(&params, Level::Instance)?;
    instances_in(&st, &headers, &p, Some(&study), None, &s).await
}

/// `GET .../dicomweb/studies/{study}/series/{series}/instances`.
#[utoipa::path(
    get,
    path = "/api/v1/projects/{p}/dicomweb/studies/{study}/series/{series}/instances",
    tag = "dicom",
    summary = "Search a series' instances (QIDO-RS)",
    params(("p" = String, Path, description = "Project id"), ("study" = String, Path, description = "Study Instance UID"), ("series" = String, Path, description = "Series Instance UID"), ("query" = Option<String>, Query, description = FILTERS)),
    responses((status = 200, description = "Matching instances in DICOM JSON (application/dicom+json)"), (status = 400, description = "An attribute that cannot be searched", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 404, description = "No such project or study", body = ErrorBody), (status = 406, description = "Not a type this resource is served as", body = ErrorBody))
)]
pub(crate) async fn search_series_instances(
    State(st): St,
    c: Caller,
    UrlPath((p, study, series)): UrlPath<(String, String, String)>,
    Query(params): Params,
    headers: HeaderMap,
) -> ApiResult<Response> {
    check_accept(&headers, false)?;
    held(&st, &c, &p, &study)?;
    uid(&series)?;
    let s = search(&params, Level::Instance)?;
    instances_in(&st, &headers, &p, Some(&study), Some(&series), &s).await
}

async fn instances_in(
    st: &Arc<Server>,
    headers: &HeaderMap,
    p: &str,
    study: Option<&str>,
    series: Option<&str>,
    s: &Search,
) -> ApiResult<Response> {
    let studies = find_studies(st, p, s, study).await?;
    let studies = studies
        .into_iter()
        .map(|r| r.0.study_instance_uid)
        .collect();
    let series = find_series(st, studies, s, series).await?;
    let series = series
        .into_iter()
        .map(|r| r.0.series_instance_uid)
        .collect();
    instances_answer(st, headers, p, series, s).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_as_ps3_4_says() {
        assert!(matches_one("PN", "phan*", "Phantom^Test"));
        assert!(matches_one("PN", "*^test", "Phantom^Test"));
        assert!(!matches_one("PN", "test", "Phantom^Test"));
        assert!(matches_one("LO", "PHANTOM-00?", "PHANTOM-001"));
        assert!(!matches_one("LO", "phantom-001", "PHANTOM-001"));
        assert!(matches_one("UI", "1.2.3,1.2.4", "1.2.4"));
        assert!(matches_one("UI", "1.2.3\\1.2.4", "1.2.3"));
        assert!(!matches_one("UI", "1.2.3", "1.2.34"));
        assert!(matches_one("DA", "20261201-20261231", "20261221"));
        assert!(matches_one("DA", "-20261221", "20261221"));
        assert!(matches_one("DA", "20261222-", "20261223"));
        assert!(!matches_one("DA", "20261222-", "20261221"));
        assert!(matches_one("TM", "1000-1100", "101500"));
        assert!(matches_one("DA", "20261221", "20261221"));
        assert!(matches_one("IS", "02", "2"));
    }

    #[test]
    fn refuses_what_it_cannot_search() {
        let p = |k: &str, v: &str| vec![(k.to_owned(), v.to_owned())];
        assert!(search(&p("PatientName", "x"), Level::Study).is_ok());
        assert!(search(&p("00100010", "x"), Level::Study).is_ok());
        assert!(search(&p("Modality", "CT"), Level::Study).is_err());
        assert!(search(&p("Modality", "CT"), Level::Series).is_ok());
        assert!(search(&p("OperatorsName", "x"), Level::Study).is_err());
        assert!(search(&p("limit", "x"), Level::Study).is_err());
        let s = search(&p("PatientID", ""), Level::Study).unwrap();
        assert!(s.filters.is_empty());
    }
}
