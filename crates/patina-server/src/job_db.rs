//! The job list in SQLite: `jobs.db` in the data folder, a row a job.

use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

use patina_core::{PatinaError, Result};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde_json::Value;

use crate::jobs::JobSpec;
use crate::records::JobRecords;
use crate::sync::Locked;

/// A job as it is kept.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct JobRow {
    pub id: String,
    /// Its place in the list; a later job has a larger one.
    pub seq: u64,
    pub spec: JobSpec,
    /// Run by a worker near the data rather than by the server.
    pub remote: bool,
    pub created: String,
    /// `queued`, `running`, `cancelling`, `done`, `failed` or `cancelled`.
    pub state: String,
    pub finished: Option<String>,
    pub seconds: f64,
    pub done: usize,
    pub total: usize,
    pub message: String,
    pub result: Value,
    pub error: Option<String>,
    pub worker: Option<String>,
    pub attempts: u32,
}

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS job (
    id TEXT PRIMARY KEY,
    seq INTEGER NOT NULL,
    kind TEXT NOT NULL,
    user TEXT NOT NULL,
    project TEXT,
    slide TEXT,
    label TEXT NOT NULL,
    detector TEXT,
    region TEXT,
    location TEXT,
    task TEXT,
    remote INTEGER NOT NULL,
    created TEXT NOT NULL,
    state TEXT NOT NULL,
    finished TEXT,
    seconds REAL NOT NULL DEFAULT 0,
    done INTEGER NOT NULL DEFAULT 0,
    total INTEGER NOT NULL DEFAULT 0,
    message TEXT NOT NULL DEFAULT '',
    result TEXT,
    error TEXT,
    worker TEXT,
    attempts INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS job_seq ON job (seq);
";

/// `jobs.db`.
pub struct SqliteJobs {
    conn: Mutex<Connection>,
}

fn sql(e: rusqlite::Error) -> PatinaError {
    PatinaError::Backend(format!("jobs.db: {e}"))
}

fn json_text(v: &Value) -> Option<String> {
    (!v.is_null()).then(|| v.to_string())
}

fn row(r: &Row<'_>) -> rusqlite::Result<JobRow> {
    let json = |i: usize| -> rusqlite::Result<Option<Value>> {
        Ok(r.get::<_, Option<String>>(i)?
            .and_then(|t| serde_json::from_str(&t).ok()))
    };
    Ok(JobRow {
        id: r.get(0)?,
        seq: r.get::<_, i64>(1)?.max(0) as u64,
        spec: JobSpec {
            kind: r.get(2)?,
            user: r.get(3)?,
            project: r.get(4)?,
            slide: r.get(5)?,
            label: r.get(6)?,
            detector: r.get(7)?,
            region: json(8)?.and_then(|v| serde_json::from_value(v).ok()),
            location: r.get(9)?,
            task: json(10)?,
        },
        remote: r.get(11)?,
        created: r.get(12)?,
        state: r.get(13)?,
        finished: r.get(14)?,
        seconds: r.get(15)?,
        done: r.get::<_, i64>(16)?.max(0) as usize,
        total: r.get::<_, i64>(17)?.max(0) as usize,
        message: r.get(18)?,
        result: json(19)?.unwrap_or(Value::Null),
        error: r.get(20)?,
        worker: r.get(21)?,
        attempts: r.get(22)?,
    })
}

impl SqliteJobs {
    /// The list in the file at `path`, made if it is not there yet.
    pub fn open(path: &Path) -> Result<Self> {
        Self::init(Connection::open(path))
            .map_err(|e| PatinaError::Backend(format!("{}: {e}", path.display())))
    }

    /// An empty list that is gone when dropped, for tests.
    pub fn in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()).map_err(sql)
    }

    fn init(conn: rusqlite::Result<Connection>) -> rusqlite::Result<Self> {
        let conn = conn?;
        conn.busy_timeout(Duration::from_secs(5))?;
        conn.execute_batch(SCHEMA)?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    fn with<T>(&self, f: impl FnOnce(&mut Connection) -> rusqlite::Result<T>) -> Result<T> {
        f(&mut self.conn.locked()).map_err(sql)
    }
}

#[async_trait::async_trait]
impl JobRecords for SqliteJobs {
    async fn add_job(&self, j: &JobRow) -> Result<()> {
        let s = &j.spec;
        let region = s
            .region
            .as_ref()
            .and_then(|r| serde_json::to_string(r).ok());
        let task = s.task.as_ref().map(Value::to_string);
        self.with(|c| {
            c.execute(
                "INSERT INTO job (id, seq, kind, user, project, slide, label, detector, region,
                                  location, task, remote, created, state, finished, seconds, done,
                                  total, message, result, error, worker, attempts)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16,
                         ?17, ?18, ?19, ?20, ?21, ?22, ?23)",
                params![
                    j.id,
                    j.seq as i64,
                    s.kind,
                    s.user,
                    s.project,
                    s.slide,
                    s.label,
                    s.detector,
                    region,
                    s.location,
                    task,
                    j.remote,
                    j.created,
                    j.state,
                    j.finished,
                    j.seconds,
                    j.done as i64,
                    j.total as i64,
                    j.message,
                    json_text(&j.result),
                    j.error,
                    j.worker,
                    j.attempts
                ],
            )
        })?;
        Ok(())
    }

    async fn save_job(&self, j: &JobRow) -> Result<()> {
        self.with(|c| {
            c.execute(
                "UPDATE job SET state = ?2, finished = ?3, seconds = ?4, done = ?5, total = ?6,
                 message = ?7, result = ?8, error = ?9, worker = ?10, attempts = ?11
                 WHERE id = ?1 AND state NOT IN ('done', 'failed', 'cancelled')",
                params![
                    j.id,
                    j.state,
                    j.finished,
                    j.seconds,
                    j.done as i64,
                    j.total as i64,
                    j.message,
                    json_text(&j.result),
                    j.error,
                    j.worker,
                    j.attempts
                ],
            )
        })?;
        Ok(())
    }

    async fn remove_jobs(&self, ids: &[String]) -> Result<()> {
        self.with(|c| {
            let t = c.transaction()?;
            for id in ids {
                t.execute("DELETE FROM job WHERE id = ?1", [id])?;
            }
            t.commit()
        })
    }

    async fn forget_finished_jobs(&self, keep: usize) -> Result<()> {
        self.with(|c| {
            let last: Option<i64> = c
                .query_row(
                    "SELECT seq FROM job WHERE state IN ('done', 'failed', 'cancelled')
                     ORDER BY seq DESC LIMIT 1 OFFSET ?1",
                    [keep as i64],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(seq) = last {
                c.execute(
                    "DELETE FROM job
                     WHERE seq <= ?1 AND state IN ('done', 'failed', 'cancelled')",
                    [seq],
                )?;
            }
            Ok(())
        })
    }

    async fn jobs(&self) -> Result<Vec<JobRow>> {
        self.with(|c| {
            c.prepare(
                "SELECT id, seq, kind, user, project, slide, label, detector, region, location,
                        task, remote, created, state, finished, seconds, done, total, message,
                        result, error, worker, attempts
                 FROM job ORDER BY seq",
            )?
            .query_map([], row)?
            .collect()
        })
    }
}
