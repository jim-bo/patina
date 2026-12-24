//! The job list.

use std::sync::Arc;

use async_trait::async_trait;
use patina_core::Result;
use patina_core::analysis::Region;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{Counter, Docs, Query, Row, failed, key, now_ms, whole};
use crate::job_db::JobRow;
use crate::jobs::JobSpec;
use crate::records::{JobRecords, SharedJob, SharedJobs};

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
    /// These are as in [`SharedJob`].
    #[serde(default)]
    version: u64,
    #[serde(default)]
    server: Option<String>,
    #[serde(default)]
    lease: Option<i64>,
    /// When it finished, in milliseconds since 1970.
    #[serde(default)]
    ended: i64,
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
            version: 1,
            server: None,
            lease: None,
            ended: if is_finished(&j.state) { now_ms() } else { 0 },
        })
    }

    /// The same job as `j` says it got on.
    fn got_on(self, j: &JobRow) -> Self {
        Self {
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
            version: self.version + 1,
            ended: if is_finished(&j.state) { now_ms() } else { 0 },
            ..self
        }
    }

    fn shared(self) -> SharedJob {
        SharedJob {
            version: self.version,
            server: self.server.clone(),
            lease: self.lease,
            row: self.row(),
        }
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
                t.put(&was.got_on(j))?;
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

    fn shared(&self) -> Option<Arc<dyn SharedJobs>> {
        Some(Arc::new(self.clone()))
    }
}

#[async_trait]
impl SharedJobs for Docs {
    async fn new_number(&self) -> Result<u64> {
        whole!(self, |t| {
            if t.get::<Counter>(NUMBER).await?.is_none() {
                // Jobs from before they were counted.
                let q = Query::all().latest("seq").limit(1);
                let last = t.find::<JobDoc>(q).await?.first().map_or(0, |j| j.seq);
                t.put(&Counter {
                    name: NUMBER.into(),
                    last: i64::try_from(last).map_err(failed)?,
                })?;
            }
            u64::try_from(t.next(NUMBER).await?).map_err(failed)
        })
    }

    async fn add(&self, j: &SharedJob) -> Result<()> {
        let new = JobDoc {
            server: j.server.clone(),
            lease: j.lease,
            ..JobDoc::new(&j.row)?
        };
        whole!(self, |t| {
            if t.get::<JobDoc>(&new.key()).await?.is_some() {
                return Err(failed(format!("a job {} already exists", j.row.id)));
            }
            t.put(&new)
        })
    }

    async fn change(&self, j: &SharedJob) -> Result<bool> {
        whole!(self, |t| {
            let was: Option<JobDoc> = t.get(&key(&[&j.row.id])).await?;
            let Some(was) = was.filter(|w| w.version == j.version && !w.finished) else {
                return Ok(false);
            };
            t.put(&JobDoc {
                server: j.server.clone(),
                lease: j.lease,
                ..was.got_on(&j.row)
            })?;
            Ok(true)
        })
    }

    async fn job(&self, id: &str) -> Result<Option<SharedJob>> {
        let j: Option<JobDoc> = self.get(&key(&[id])).await?;
        Ok(j.map(JobDoc::shared))
    }

    async fn since(&self, ms: i64) -> Result<Vec<SharedJob>> {
        // In this order, a job that finishes in between is in both.
        let live: Vec<JobDoc> = self.find(Query::of("finished", false)).await?;
        let mut ended = Query::of("finished", true);
        if ms > 0 {
            ended = ended.from("ended", ms);
        }
        let mut all: Vec<SharedJob> = self
            .find::<JobDoc>(ended)
            .await?
            .into_iter()
            .map(JobDoc::shared)
            .collect();
        for j in live {
            if !all.iter().any(|a| a.row.id == j.id) {
                all.push(j.shared());
            }
        }
        all.sort_by_key(|j| j.row.seq);
        Ok(all)
    }
}

/// The series that numbers jobs.
const NUMBER: &str = "job";
