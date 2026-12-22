//! An Orthanc server as a [`DicomStore`]: the backup to the native store,
//! and the reference the side-by-side tests compare it with.
//!
//! Searches go through Orthanc's DICOMweb plugin (QIDO-RS), the standard
//! interface both stores will serve. Storing, retrieving and deleting use
//! Orthanc's own REST API (`/instances`, `/tools/lookup`), which has no
//! DICOMweb equivalent for delete.
//!
//! Orthanc's QIDO answers carry no file size or checksum, so [`Instance`]s
//! from here have `size` 0 and an empty `sha256`.

use serde_json::Value;

use crate::{DicomStore, Error, Instance, Outcome, Result, SeriesRow, Stored, StudyRow, read};

/// An Orthanc server reached over HTTP, such as `http://localhost:8042`,
/// with the DICOMweb plugin at `/dicom-web/`.
pub struct OrthancStore {
    base: String,
    dicomweb: String,
    auth: Option<String>,
    agent: ureq::Agent,
}

fn http(e: impl std::fmt::Display) -> Error {
    Error::Io(std::io::Error::other(format!("orthanc: {e}")))
}

/// The first value of a DICOM JSON attribute as text; person names as
/// their alphabetic form.
fn json_text(ds: &Value, tag: &str) -> String {
    match &ds[tag]["Value"][0] {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Object(o) => o
            .get("Alphabetic")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        _ => String::new(),
    }
}

fn json_int(ds: &Value, tag: &str) -> Option<i64> {
    match &ds[tag]["Value"][0] {
        Value::Number(n) => n.as_i64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

fn json_texts(ds: &Value, tag: &str) -> Vec<String> {
    ds[tag]["Value"]
        .as_array()
        .map(|v| {
            v.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

impl OrthancStore {
    /// `base` is the server root, such as `http://localhost:8042`.
    pub fn new(base: &str) -> Self {
        let base = base.trim_end_matches('/').to_owned();
        Self {
            dicomweb: format!("{base}/dicom-web"),
            base,
            auth: None,
            agent: ureq::Agent::config_builder()
                .timeout_global(Some(std::time::Duration::from_secs(120)))
                .http_status_as_error(false)
                .build()
                .into(),
        }
    }

    /// Use HTTP basic authentication.
    pub fn with_basic_auth(mut self, user: &str, password: &str) -> Self {
        let token = base64_encode(format!("{user}:{password}").as_bytes());
        self.auth = Some(format!("Basic {token}"));
        self
    }

    fn send(&self, method: &str, url: &str, body: Option<(&str, &[u8])>) -> Result<(u16, Vec<u8>)> {
        let a = &self.agent;
        macro_rules! auth {
            ($r:expr) => {{
                let r = $r;
                match &self.auth {
                    Some(h) => r.header("Authorization", h),
                    None => r,
                }
            }};
        }
        let resp = match (method, body) {
            ("GET", _) => auth!(a.get(url))
                .header("Accept", "application/json")
                .call(),
            ("DELETE", _) => auth!(a.delete(url)).call(),
            ("POST", Some((ct, b))) => auth!(a.post(url)).content_type(ct).send(b),
            ("POST", None) => auth!(a.post(url)).send(&[][..]),
            (m, _) => return Err(http(format!("unknown method {m}"))),
        };
        let mut resp = resp.map_err(http)?;
        let status = resp.status().as_u16();
        let body = resp
            .body_mut()
            .with_config()
            .limit(2 << 30)
            .read_to_vec()
            .map_err(http)?;
        Ok((status, body))
    }

    fn json(&self, method: &str, url: &str, body: Option<(&str, &[u8])>) -> Result<Value> {
        let (status, body) = self.send(method, url, body)?;
        if status == 404 {
            return Err(Error::NotFound(url.to_owned()));
        }
        if !(200..300).contains(&status) {
            return Err(http(format!(
                "{method} {url}: HTTP {status}: {}",
                String::from_utf8_lossy(&body)
            )));
        }
        if body.is_empty() || status == 204 {
            return Ok(Value::Array(Vec::new()));
        }
        serde_json::from_slice(&body).map_err(http)
    }

    /// Orthanc's own id for a UID at a level (`Study`, `Series`, `Instance`).
    fn lookup(&self, uid: &str, level: &str) -> Result<String> {
        let found = self.json(
            "POST",
            &format!("{}/tools/lookup", self.base),
            Some(("text/plain", uid.as_bytes())),
        )?;
        found
            .as_array()
            .into_iter()
            .flatten()
            .find(|f| f["Type"] == level)
            .and_then(|f| f["ID"].as_str())
            .map(str::to_owned)
            .ok_or_else(|| Error::NotFound(format!("{} {uid}", level.to_lowercase())))
    }

    fn delete(&self, level: &str, path: &str, uid: &str, count: i64) -> Result<u64> {
        let id = self.lookup(uid, level)?;
        self.json("DELETE", &format!("{}/{path}/{id}", self.base), None)?;
        Ok(count as u64)
    }

    fn instance_from(ds: &Value) -> Instance {
        Instance {
            sop_instance_uid: json_text(ds, "00080018"),
            sop_class_uid: json_text(ds, "00080016"),
            series_instance_uid: json_text(ds, "0020000E"),
            study_instance_uid: json_text(ds, "0020000D"),
            instance_number: json_int(ds, "00200013"),
            transfer_syntax_uid: json_text(ds, "00083002"),
            rows: json_int(ds, "00280010"),
            columns: json_int(ds, "00280011"),
            frames: json_int(ds, "00280008"),
            size: 0,
            sha256: String::new(),
        }
    }
}

fn base64_encode(bytes: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for c in bytes.chunks(3) {
        let n = (u32::from(c[0]) << 16)
            | (u32::from(*c.get(1).unwrap_or(&0)) << 8)
            | u32::from(*c.get(2).unwrap_or(&0));
        for (i, shift) in [18, 12, 6, 0].into_iter().enumerate() {
            if i <= c.len() {
                out.push(T[((n >> shift) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

const STUDY_FIELDS: &str = "includefield=00100020&includefield=00100010&includefield=00100030\
    &includefield=00100040&includefield=00080020&includefield=00080030&includefield=00080050\
    &includefield=00200010&includefield=00081030&includefield=00080090&includefield=00080061\
    &includefield=00201206&includefield=00201208";

impl DicomStore for OrthancStore {
    fn store(&self, bytes: &[u8]) -> Result<Stored> {
        let parsed = read(bytes)?;
        let r = self.json(
            "POST",
            &format!("{}/instances", self.base),
            Some(("application/dicom", bytes)),
        )?;
        let outcome = match r["Status"].as_str() {
            Some("AlreadyStored") => Outcome::Unchanged,
            Some("Success") => Outcome::Stored,
            other => return Err(http(format!("store answered {other:?}"))),
        };
        Ok(Stored {
            outcome,
            instance: parsed.instance,
        })
    }

    fn retrieve(&self, sop_instance_uid: &str) -> Result<Vec<u8>> {
        let id = self.lookup(sop_instance_uid, "Instance")?;
        let (status, body) =
            self.send("GET", &format!("{}/instances/{id}/file", self.base), None)?;
        if status != 200 {
            return Err(http(format!("retrieve: HTTP {status}")));
        }
        Ok(body)
    }

    fn studies(&self) -> Result<Vec<StudyRow>> {
        let found = self.json(
            "GET",
            &format!("{}/studies?{STUDY_FIELDS}", self.dicomweb),
            None,
        )?;
        let mut rows: Vec<StudyRow> = found
            .as_array()
            .into_iter()
            .flatten()
            .map(|ds| {
                let mut m = json_texts(ds, "00080061");
                m.sort();
                StudyRow {
                    study_instance_uid: json_text(ds, "0020000D"),
                    patient_id: json_text(ds, "00100020"),
                    patient_name: json_text(ds, "00100010"),
                    patient_birth_date: json_text(ds, "00100030"),
                    patient_sex: json_text(ds, "00100040"),
                    study_date: json_text(ds, "00080020"),
                    study_time: json_text(ds, "00080030"),
                    accession_number: json_text(ds, "00080050"),
                    study_id: json_text(ds, "00200010"),
                    study_description: json_text(ds, "00081030"),
                    referring_physician_name: json_text(ds, "00080090"),
                    modalities: m,
                    series: json_int(ds, "00201206").unwrap_or(0),
                    instances: json_int(ds, "00201208").unwrap_or(0),
                }
            })
            .collect();
        rows.sort_by(|a, b| {
            (&a.study_date, &a.study_time, &a.study_instance_uid).cmp(&(
                &b.study_date,
                &b.study_time,
                &b.study_instance_uid,
            ))
        });
        Ok(rows)
    }

    fn study(&self, study_instance_uid: &str) -> Result<StudyRow> {
        self.studies()?
            .into_iter()
            .find(|s| s.study_instance_uid == study_instance_uid)
            .ok_or_else(|| Error::NotFound(format!("study {study_instance_uid}")))
    }

    fn series(&self, study_instance_uid: &str) -> Result<Vec<SeriesRow>> {
        let found = self.json(
            "GET",
            &format!(
                "{}/studies/{study_instance_uid}/series?includefield=00080060&includefield=00200011\
                 &includefield=0008103E&includefield=00180015&includefield=00201209",
                self.dicomweb
            ),
            None,
        )?;
        let mut rows: Vec<SeriesRow> = found
            .as_array()
            .into_iter()
            .flatten()
            .map(|ds| SeriesRow {
                series_instance_uid: json_text(ds, "0020000E"),
                study_instance_uid: study_instance_uid.to_owned(),
                modality: json_text(ds, "00080060"),
                series_number: json_int(ds, "00200011"),
                series_description: json_text(ds, "0008103E"),
                body_part_examined: json_text(ds, "00180015"),
                instances: json_int(ds, "00201209").unwrap_or(0),
            })
            .collect();
        if rows.is_empty() {
            self.study(study_instance_uid)?;
        }
        rows.sort_by(|a, b| {
            (a.series_number, &a.series_instance_uid)
                .cmp(&(b.series_number, &b.series_instance_uid))
        });
        Ok(rows)
    }

    fn instances(&self, series_instance_uid: &str) -> Result<Vec<Instance>> {
        let found = self.json(
            "GET",
            &format!(
                "{}/instances?SeriesInstanceUID={series_instance_uid}&includefield=00200013\
                 &includefield=00083002&includefield=00280010&includefield=00280011&includefield=00280008",
                self.dicomweb
            ),
            None,
        )?;
        let mut rows: Vec<Instance> = found
            .as_array()
            .into_iter()
            .flatten()
            .map(Self::instance_from)
            .collect();
        if rows.is_empty() {
            return Err(Error::NotFound(format!("series {series_instance_uid}")));
        }
        rows.sort_by(|a, b| {
            (a.instance_number, &a.sop_instance_uid).cmp(&(b.instance_number, &b.sop_instance_uid))
        });
        Ok(rows)
    }

    fn instance(&self, sop_instance_uid: &str) -> Result<Instance> {
        let found = self.json(
            "GET",
            &format!(
                "{}/instances?SOPInstanceUID={sop_instance_uid}&includefield=00200013\
                 &includefield=00083002&includefield=00280010&includefield=00280011&includefield=00280008",
                self.dicomweb
            ),
            None,
        )?;
        found
            .as_array()
            .and_then(|a| a.first())
            .map(Self::instance_from)
            .ok_or_else(|| Error::NotFound(format!("instance {sop_instance_uid}")))
    }

    fn delete_study(&self, study_instance_uid: &str) -> Result<u64> {
        let n = self.study(study_instance_uid)?.instances;
        self.delete("Study", "studies", study_instance_uid, n)
    }

    fn delete_series(&self, series_instance_uid: &str) -> Result<u64> {
        let n = self.instances(series_instance_uid)?.len() as i64;
        self.delete("Series", "series", series_instance_uid, n)
    }

    fn delete_instance(&self, sop_instance_uid: &str) -> Result<u64> {
        self.delete("Instance", "instances", sop_instance_uid, 1)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn base64() {
        assert_eq!(
            super::base64_encode(b"alice:orthanctest"),
            "YWxpY2U6b3J0aGFuY3Rlc3Q="
        );
        assert_eq!(super::base64_encode(b"ab"), "YWI=");
        assert_eq!(super::base64_encode(b"abc"), "YWJj");
    }
}
