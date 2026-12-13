//! Reader studies on a server: [`ServerStore`] calls for `/api/v1/studies`.
//!
//! The server enforces blinding; these calls only carry what it allows.
//! A study case opens like a slide with [`ServerStore::open_study_case`],
//! under its blinded case id.

use std::sync::Arc;

use patina_core::study::{Read, Study};
use patina_core::{PatinaError, Result, TileSource};
use serde_json::{Value, json};

use crate::store::ServerStore;

fn parse<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    serde_json::from_slice(bytes)
        .map_err(|e| PatinaError::Backend(format!("unexpected reply: {e}")))
}

fn seg(s: &str) -> String {
    s.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

impl ServerStore {
    /// Any study call: `path` is under `/api/v1/studies` (empty for the
    /// list). Returns the JSON reply, or `null` for an empty one.
    pub fn study_call(&self, method: &str, path: &str, body: Option<Value>) -> Result<Value> {
        let bytes = self.raw(method, &format!("/studies{path}"), body)?;
        if bytes.is_empty() {
            return Ok(Value::Null);
        }
        parse(&bytes)
    }

    /// Studies the user coordinates or reads in.
    pub fn studies(&self) -> Result<Vec<Value>> {
        parse(&self.raw("GET", "/studies", None)?)
    }

    /// Create a draft study in a server project; the server assigns its id
    /// and makes the caller its coordinator.
    pub fn create_study(&self, project: &str, study: &Study) -> Result<Study> {
        let body = serde_json::to_value(study).map_err(|e| PatinaError::Backend(e.to_string()))?;
        parse(&self.raw(
            "POST",
            &format!("/projects/{}/studies", seg(project)),
            Some(body),
        )?)
    }

    /// The study as the server shows it to this user (a reader gets the
    /// blinded view).
    pub fn study(&self, id: &str) -> Result<Value> {
        self.study_call("GET", &format!("/{}", seg(id)), None)
    }

    pub fn study_worklist(&self, id: &str) -> Result<Value> {
        self.study_call("GET", &format!("/{}/worklist", seg(id)), None)
    }

    pub fn study_read(&self, id: &str, arm: &str, case: &str) -> Result<Read> {
        parse(&self.raw(
            "GET",
            &format!("/studies/{}/reads/{}/{}", seg(id), seg(arm), seg(case)),
            None,
        )?)
    }

    /// Save a read: `answers`, active `seconds`, new `trail` steps and
    /// `events`, and `submit`.
    pub fn save_study_read(&self, id: &str, arm: &str, case: &str, body: Value) -> Result<Value> {
        self.study_call(
            "PUT",
            &format!("/{}/reads/{}/{}", seg(id), seg(arm), seg(case)),
            Some(body),
        )
    }

    /// The AI output for a case, when the arm allows it now.
    pub fn study_ai(&self, id: &str, arm: &str, case: &str) -> Result<Value> {
        self.study_call(
            "GET",
            &format!("/{}/reads/{}/{}/ai", seg(id), seg(arm), seg(case)),
            None,
        )
    }

    /// An export as text: `reads.csv`, `shapes.geojson`, `imrmc.txt`
    /// (with `query` such as `question=grade&positive=2%2B`),
    /// `protocol.json` or `audit.json`.
    pub fn study_export(&self, id: &str, kind: &str, query: &str) -> Result<String> {
        let q = if query.is_empty() {
            String::new()
        } else {
            format!("?{query}")
        };
        let bytes = self.raw(
            "GET",
            &format!("/studies/{}/export/{}{q}", seg(id), seg(kind)),
            None,
        )?;
        String::from_utf8(bytes).map_err(|e| PatinaError::Backend(e.to_string()))
    }

    /// Open a study case's pixels, blinded, with the user's token.
    pub fn open_study_case(&self, id: &str, case: &str) -> Result<Arc<dyn TileSource>> {
        self.open_slide(&format!(
            "{}/api/v1/studies/{}/slides/{}",
            self.url(),
            seg(id),
            seg(case)
        ))
    }

    /// Lock the study: no more reads; results become available.
    pub fn lock_study(&self, id: &str) -> Result<Value> {
        self.study_call("POST", &format!("/{}/lock", seg(id)), Some(json!({})))
    }
}
