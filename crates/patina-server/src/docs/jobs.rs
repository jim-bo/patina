//! The job list.

use async_trait::async_trait;
use patina_core::Result;
use patina_core::analysis::Region;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{Docs, Query, Row, failed, key, whole};
use crate::job_db::JobRow;
use crate::jobs::JobSpec;
use crate::records::JobRecords;

#[derive(Serialize, Deserialize)]
struct JobDoc {
    id: String,
    seq: u64,
    kind: String,
    user: String,
    project: Option<String>,
    slide: Option<String>,
    label: String,
    detector: Option<String>,
    /// These three are JSON.
    region: Option<String>,
    task: Option<String>,
    result: Option<String>,
    location: Option<String>,
    remote: bool,
    created: String,
    state: String,
    /// It is done, failed or cancelled, and stays so.
    finished: bool,
    finished_at: Option<String>,
    seconds: f64,
    done: usize,
    total: usize,
    message: String,
    error: Option<String>,
    worker: Option<String>,
    attempts: u32,
}

impl Row for JobDoc {
    const KIND: &'static str = "job";

    fn key(&self) -> String {
        key(&[&self.id])
    }
}

fn json(v: &Value) -> Option<String> {
    (!v.is_null()).then(|| v.to_string())
}

fn is_finished(state: &str) -> bool {
    matches!(state, "done" | "failed" | "cancelled")
}

impl JobDoc {
    fn new(j: &JobRow) -> Result<Self> {
        let s = &j.spec;
        let region = s.region.as_ref().map(serde_json::to_string).transpose();
        Ok(Self {
            id: j.id.clone(),
            seq: j.seq,
            kind: s.kind.clone(),
            user: s.user.clone(),
            project: s.project.clone(),
            slide: s.slide.clone(),
            label: s.label.clone(),
            detector: s.detector.clone(),
            region: region.map_err(failed)?,
            task: s.task.as_ref().map(Value::to_string),
            result: json(&j.result),
            location: s.location.clone(),
            remote: j.remote,
            created: j.created.clone(),
            state: j.state.clone(),
            finished: is_finished(&j.state),
            finished_at: j.finished.clone(),
            seconds: j.seconds,
            done: j.done,
            total: j.total,
            message: j.message.clone(),
            error: j.error.clone(),
            worker: j.worker.clone(),
            attempts: j.attempts,
        })
    }

    fn row(self) -> JobRow {
        let parse = |t: Option<String>| t.and_then(|t| serde_json::from_str::<Value>(&t).ok());
        JobRow {
            id: self.id,
            seq: self.seq,
            spec: JobSpec {
                kind: self.kind,
                user: self.user,
                project: self.project,
                slide: self.slide,
                label: self.label,
                detector: self.detector,
                region: self
                    .region
                    .and_then(|t| serde_json::from_str::<Region>(&t).ok()),
                location: self.location,
                task: parse(self.task),
            },
            remote: self.remote,
            created: self.created,
            state: self.state,
            finished: self.finished_at,
            seconds: self.seconds,
            done: self.done,
            total: self.total,
            message: self.message,
            result: parse(self.result).unwrap_or(Value::Null),
            error: self.error,
            worker: self.worker,
            attempts: self.attempts,
        }
    }
}

#[async_trait]
impl JobRecords for Docs {
    async fn add_job(&self, j: &JobRow) -> Result<()> {
        let new = JobDoc::new(j)?;
        whole!(self, |t| {
            if t.get::<JobDoc>(&new.key()).await?.is_some() {
                return Err(failed(format!("a job {} already exists", j.id)));
            }
            t.put(&new)
        })
    }

    async fn save_job(&self, j: &JobRow) -> Result<()> {
        whole!(self, |t| {
            let was: Option<JobDoc> = t.get(&key(&[&j.id])).await?;
            if let Some(was) = was.filter(|w| !w.finished) {
                t.put(&JobDoc {
                    state: j.state.clone(),
                    finished: is_finished(&j.state),
                    finished_at: j.finished.clone(),
                    seconds: j.seconds,
                    done: j.done,
                    total: j.total,
                    message: j.message.clone(),
                    result: json(&j.result),
                    error: j.error.clone(),
                    worker: j.worker.clone(),
                    attempts: j.attempts,
                    ..was
                })?;
            }
            Ok(())
        })
    }

    async fn remove_jobs(&self, ids: &[String]) -> Result<()> {
        whole!(self, |t| {
            for id in ids {
                t.delete::<JobDoc>(&key(&[id]));
            }
            Ok(())
        })
    }

    async fn forget_finished_jobs(&self, keep: usize) -> Result<()> {
        whole!(self, |t| {
            let q = Query::of("finished", true).latest("seq");
            for j in t.find::<JobDoc>(q).await?.iter().skip(keep) {
                t.delete::<JobDoc>(&j.key());
            }
            Ok(())
        })
    }

    async fn jobs(&self) -> Result<Vec<JobRow>> {
        let all: Vec<JobDoc> = self.find(Query::all().by("seq")).await?;
        Ok(all.into_iter().map(JobDoc::row).collect())
    }
}
