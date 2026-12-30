//! Analysis on a Patina server: cell detection and compartment measuring
//! of a server project's slide, run by the server as a background job.
//!
//! The browser build has no detectors of its own, so this is how it
//! analyses; the desktop app offers it beside running locally ("Run on:
//! this computer or the server"), which keeps pixels on the server and the
//! work off the laptop. The server stores the results with the slide; when
//! the job finishes the viewer reloads the slide's detections from it.

use std::sync::Arc;

use patina_api::{Detector, DetectorOutput, Progress, Region, Value, json};
use patina_core::JobStatus;
use patina_core::analysis::MadeFor;
use patina_remote::ServerStore;

use crate::toasts::{Kind, Notice};

/// A detector the server offers. It carries the server's description and
/// parameters for menus, dialogs and agents; the server runs it.
pub struct RemoteDetector {
    id: String,
    label: String,
    description: String,
    about: String,
    params: Value,
    made_for: MadeFor,
    available: Result<(), String>,
}

impl RemoteDetector {
    /// From one entry of the server's detector list.
    pub fn from_json(v: &Value) -> Option<Self> {
        Some(Self {
            id: v["id"].as_str()?.to_owned(),
            label: v["label"].as_str().unwrap_or_default().to_owned(),
            description: v["description"].as_str().unwrap_or_default().to_owned(),
            about: v["about"].as_str().unwrap_or_default().to_owned(),
            params: v
                .get("params")
                .cloned()
                .unwrap_or_else(|| json!({"type": "object"})),
            made_for: serde_json::from_value(v["made_for"].clone()).unwrap_or_default(),
            available: match &v["available"] {
                Value::String(why) => Err(why.clone()),
                _ => Ok(()),
            },
        })
    }
}

impl Detector for RemoteDetector {
    fn id(&self) -> &str {
        &self.id
    }

    fn label(&self) -> &str {
        &self.label
    }

    fn description(&self) -> &str {
        &self.description
    }

    fn about(&self) -> &str {
        &self.about
    }

    fn params(&self) -> Value {
        self.params.clone()
    }

    fn made_for(&self) -> MadeFor {
        self.made_for.clone()
    }

    fn available(&self) -> Result<(), String> {
        self.available.clone()
    }

    fn detect(
        &self,
        _source: &dyn patina_core::TileSource,
        _region: &Region,
        _params: &Value,
        _progress: &Progress,
    ) -> Result<DetectorOutput, String> {
        Err(format!("{} runs on the server", self.label))
    }
}

/// The detectors a server offers, for the dialog and `analysis.detectors`.
pub fn detectors(store: &ServerStore) -> Result<Vec<Arc<dyn Detector>>, String> {
    Ok(store
        .detectors()
        .map_err(|e| e.to_string())?
        .iter()
        .filter_map(RemoteDetector::from_json)
        .map(|d| Arc::new(d) as Arc<dyn Detector>)
        .collect())
}

/// How often a running job's status is fetched, in seconds, when it has run
/// for `seconds`: a job of a minute need not be asked after twice a second.
pub fn poll_secs(seconds: f64) -> f64 {
    if seconds < 10.0 { 0.5 } else { 2.0 }
}

/// A job running on the server for the open slide.
pub struct ServerJob {
    pub store: Arc<ServerStore>,
    pub project: String,
    pub slide: String,
    /// The latest status the server reported.
    pub status: JobStatus,
    /// When the status was last fetched (egui time).
    pub polled: f64,
    /// Errors fetching the status in a row; the job is given up on after a
    /// few (the server may be gone).
    pub errors: u32,
    /// Sets of cells the window showed before those that were saved
    /// elsewhere while the job ran, oldest first, with their fingerprints:
    /// Undo goes back to the one the job started from.
    pub held: Vec<(Option<String>, patina_core::Detections)>,
}

impl ServerJob {
    /// Start `body` (as `POST .../analysis` takes it) on the server.
    pub fn start(
        store: Arc<ServerStore>,
        project: &str,
        slide: &str,
        body: Value,
        now: f64,
    ) -> Result<Self, String> {
        let status = store
            .start_analysis(project, slide, body)
            .map_err(|e| e.to_string())?;
        Ok(Self {
            store,
            project: project.to_owned(),
            slide: slide.to_owned(),
            status,
            polled: now,
            errors: 0,
            held: Vec::new(),
        })
    }

    /// Fetch the status if it is time. Returns true when the job has
    /// finished (or cannot be reached any more).
    pub fn poll(&mut self, now: f64) -> bool {
        if self.status.finished() {
            return true;
        }
        if now - self.polled < poll_secs(self.status.seconds) {
            return false;
        }
        self.polled = now;
        match self.store.job(&self.status.id) {
            Ok(s) => {
                self.errors = 0;
                self.status = s;
            }
            Err(e) => {
                self.errors += 1;
                if self.errors >= 10 {
                    self.status.state = "failed".into();
                    self.status.error = Some(format!("lost touch with the server: {e}"));
                }
            }
        }
        self.status.finished()
    }

    pub fn cancel(&mut self) {
        match self.store.cancel_job(&self.status.id) {
            Ok(s) => self.status = s,
            Err(e) => log::warn!("cancel {}: {e}", self.status.id),
        }
    }

    /// The status as `analysis.status` reports it.
    pub fn json(&self) -> Value {
        let s = &self.status;
        let mut v = json!({
            "state": s.state,
            "on": "server",
            "job": s.id,
            "task": if s.kind == "measure" { "measure" } else { "detect" },
            "detector": s.detector,
            "region": s.region.as_ref().map(|r| r.bounds),
            "parent": s.region.as_ref().and_then(|r| r.parent.clone()),
            "done": s.done,
            "total": s.total,
            "fraction": s.fraction,
            "message": s.message,
            "seconds": s.seconds,
            "ahead": s.ahead,
        });
        if !s.result.is_null() {
            v["result"] = s.result.clone();
        }
        if let Some(e) = &s.error {
            v["error"] = json!(e);
        }
        v
    }

    /// One line for the status bar or a toast.
    pub fn notice(&self) -> Notice {
        let s = &self.status;
        let what = if s.label.is_empty() {
            "Analysis"
        } else {
            &s.label
        };
        let text = match s.state.as_str() {
            "done" => match s.kind.as_str() {
                "measure" => format!(
                    "{what} on the server: {} values in {} cells in {:.1} s",
                    s.result["columns"], s.result["cells"], s.seconds
                ),
                _ => format!(
                    "{what} on the server: {} objects in {:.1} s",
                    s.result["objects"], s.seconds
                ),
            },
            "cancelled" => format!("{what} on the server cancelled"),
            "failed" => format!(
                "{what} on the server failed: {}",
                s.error.as_deref().unwrap_or("unknown error")
            ),
            "queued" if s.ahead > Some(0) => {
                format!("{what}: waiting for another run on the server to end")
            }
            "queued" => format!("{what}: starting on the server"),
            _ => format!("{what}: running on the server"),
        };
        let kind = match s.state.as_str() {
            "failed" => Kind::Error,
            "done" | "cancelled" => Kind::News,
            _ => Kind::Progress,
        };
        Notice { text, kind }
    }
}
