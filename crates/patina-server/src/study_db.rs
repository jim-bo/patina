//! Reader-study tables: study definitions, the current read per reader,
//! arm and case, and every earlier revision of a read.
//!
//! The tables are added with `CREATE TABLE IF NOT EXISTS` when the
//! database opens, so an older server database gains them without a
//! migration step.

use patina_core::Result;
use patina_core::study::{Read, ReadStatus, ReadSummary, Study};
use rusqlite::{Connection, OptionalExtension, params};

use super::{Db, db, now};

pub(super) const TABLES: &str = r#"
CREATE TABLE IF NOT EXISTS study (
    id TEXT PRIMARY KEY,
    project TEXT NOT NULL,
    coordinator TEXT NOT NULL,
    status TEXT NOT NULL,
    -- The whole study definition as JSON (patina_core::study::Study).
    definition TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
-- The current state of each read. `seeded` separates an AI model's
-- deliberately wrong read of a case from its normal one.
CREATE TABLE IF NOT EXISTS study_read (
    study TEXT NOT NULL REFERENCES study(id) ON DELETE CASCADE,
    reader TEXT NOT NULL,
    arm TEXT NOT NULL,
    case_id TEXT NOT NULL,
    seeded INTEGER NOT NULL DEFAULT 0,
    status TEXT NOT NULL,
    read TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (study, reader, arm, case_id, seeded)
);
-- Each submitted read as it was, before any later change: a locked read
-- keeps its first answer, and every revision after it.
CREATE TABLE IF NOT EXISTS study_read_revision (
    study TEXT NOT NULL REFERENCES study(id) ON DELETE CASCADE,
    reader TEXT NOT NULL,
    arm TEXT NOT NULL,
    case_id TEXT NOT NULL,
    seeded INTEGER NOT NULL DEFAULT 0,
    revision INTEGER NOT NULL,
    saved_at TEXT NOT NULL,
    read TEXT NOT NULL,
    PRIMARY KEY (study, reader, arm, case_id, seeded, revision)
);
CREATE TRIGGER IF NOT EXISTS study_read_revision_no_update BEFORE UPDATE ON study_read_revision
    BEGIN SELECT RAISE(ABORT, 'read revisions are append-only'); END;
"#;

pub(super) fn create(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(TABLES)
}

fn status_text(s: patina_core::study::StudyStatus) -> String {
    serde_json::to_value(s)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default()
}

fn parse<T: serde::de::DeserializeOwned>(text: &str) -> rusqlite::Result<T> {
    serde_json::from_str(text).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e))
    })
}

impl Db {
    pub fn save_study(&self, s: &Study) -> Result<()> {
        let def = serde_json::to_string(s)
            .map_err(|e| db(rusqlite::Error::ToSqlConversionFailure(Box::new(e))))?;
        let t = now();
        self.with(|c| {
            c.execute(
                "INSERT INTO study (id, project, coordinator, status, definition, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)
                 ON CONFLICT(id) DO UPDATE SET status = ?4, definition = ?5, updated_at = ?6",
                params![s.id, s.project, s.coordinator, status_text(s.status), def, t],
            )
        })?;
        Ok(())
    }

    pub fn study(&self, id: &str) -> Result<Option<Study>> {
        self.with(|c| {
            c.query_row("SELECT definition FROM study WHERE id = ?1", [id], |r| {
                r.get::<_, String>(0)
            })
            .optional()?
            .map(|t| parse(&t))
            .transpose()
        })
    }

    pub fn studies(&self) -> Result<Vec<Study>> {
        self.with(|c| {
            let mut s = c.prepare("SELECT definition FROM study ORDER BY created_at, id")?;
            s.query_map([], |r| r.get::<_, String>(0))?
                .map(|t| parse(&t?))
                .collect()
        })
    }

    pub fn delete_study(&self, id: &str) -> Result<()> {
        self.with(|c| c.execute("DELETE FROM study WHERE id = ?1", [id]))?;
        Ok(())
    }

    pub fn study_read(
        &self,
        study: &str,
        reader: &str,
        arm: &str,
        case: &str,
        seeded: bool,
    ) -> Result<Option<Read>> {
        self.with(|c| {
            c.query_row(
                "SELECT read FROM study_read
                 WHERE study = ?1 AND reader = ?2 AND arm = ?3 AND case_id = ?4 AND seeded = ?5",
                params![study, reader, arm, case, seeded],
                |r| r.get::<_, String>(0),
            )
            .optional()?
            .map(|t| parse(&t))
            .transpose()
        })
    }

    /// Store a read. A read that was already submitted is copied to the
    /// revision table first, so nothing submitted is ever lost.
    pub fn put_study_read(&self, study: &str, r: &Read) -> Result<()> {
        let text = serde_json::to_string(r)
            .map_err(|e| db(rusqlite::Error::ToSqlConversionFailure(Box::new(e))))?;
        let status = if r.status == ReadStatus::Submitted {
            "submitted"
        } else {
            "draft"
        };
        let t = now();
        self.with(|c| {
            let tx = c.transaction()?;
            let old: Option<String> = tx
                .query_row(
                    "SELECT read FROM study_read
                     WHERE study = ?1 AND reader = ?2 AND arm = ?3 AND case_id = ?4 AND seeded = ?5
                       AND status = 'submitted'",
                    params![study, r.reader, r.arm, r.case, r.seeded],
                    |x| x.get(0),
                )
                .optional()?;
            if let Some(old) = old {
                let prev: Read = parse(&old)?;
                tx.execute(
                    "INSERT OR IGNORE INTO study_read_revision
                     (study, reader, arm, case_id, seeded, revision, saved_at, read)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                    params![study, r.reader, r.arm, r.case, r.seeded, prev.revision, t, old],
                )?;
            }
            tx.execute(
                "INSERT INTO study_read (study, reader, arm, case_id, seeded, status, read, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                 ON CONFLICT(study, reader, arm, case_id, seeded)
                 DO UPDATE SET status = ?6, read = ?7, updated_at = ?8",
                params![study, r.reader, r.arm, r.case, r.seeded, status, text, t],
            )?;
            tx.commit()
        })
    }

    /// Every read of a study, AI and reference reads included.
    pub fn study_reads(&self, study: &str) -> Result<Vec<Read>> {
        self.with(|c| {
            let mut s = c.prepare(
                "SELECT read FROM study_read WHERE study = ?1 ORDER BY reader, arm, case_id, seeded",
            )?;
            s.query_map([study], |r| r.get::<_, String>(0))?
                .map(|t| parse(&t?))
                .collect()
        })
    }

    pub fn study_read_summaries(&self, study: &str) -> Result<Vec<ReadSummary>> {
        Ok(self.study_reads(study)?.iter().map(Read::summary).collect())
    }

    /// Earlier revisions of one read, oldest first.
    pub fn study_read_revisions(
        &self,
        study: &str,
        reader: &str,
        arm: &str,
        case: &str,
    ) -> Result<Vec<Read>> {
        self.with(|c| {
            let mut s = c.prepare(
                "SELECT read FROM study_read_revision
                 WHERE study = ?1 AND reader = ?2 AND arm = ?3 AND case_id = ?4 AND seeded = 0
                 ORDER BY revision",
            )?;
            s.query_map(params![study, reader, arm, case], |r| r.get::<_, String>(0))?
                .map(|t| parse(&t?))
                .collect()
        })
    }
}
