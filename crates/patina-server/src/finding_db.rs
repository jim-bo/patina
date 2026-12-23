//! Finding table: what was found in a patient, with a mark on each image
//! that shows it ([`crate::findings`]). A finding is stored whole as JSON,
//! with an owner and a revision that goes up on every change.
//!
//! Added with `CREATE TABLE IF NOT EXISTS` when the database opens, like
//! the figure table.

use patina_core::Result;
use rusqlite::{Connection, OptionalExtension, params};

use super::{Db, now};

pub(super) const TABLES: &str = r#"
CREATE TABLE IF NOT EXISTS finding (
    id TEXT PRIMARY KEY,
    project TEXT NOT NULL,
    owner TEXT NOT NULL,
    -- Name, colour and marks as JSON (crate::findings::Body).
    body TEXT NOT NULL,
    revision INTEGER NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS finding_project ON finding(project);
"#;

pub(super) fn create(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(TABLES)
}

/// One stored finding.
#[derive(Debug, Clone)]
pub struct FindingRow {
    pub id: String,
    pub owner: String,
    pub body: String,
    pub revision: u64,
    pub created_at: String,
    pub updated_at: String,
}

fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<FindingRow> {
    Ok(FindingRow {
        id: r.get(0)?,
        owner: r.get(1)?,
        body: r.get(2)?,
        revision: r.get::<_, i64>(3)? as u64,
        created_at: r.get(4)?,
        updated_at: r.get(5)?,
    })
}

const COLUMNS: &str = "id, owner, body, revision, created_at, updated_at";

impl Db {
    pub fn insert_finding(&self, id: &str, project: &str, owner: &str, body: &str) -> Result<()> {
        let t = now();
        self.with(|c| {
            c.execute(
                "INSERT INTO finding (id, project, owner, body, revision, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, 1, ?5, ?5)",
                params![id, project, owner, body, t],
            )
        })?;
        Ok(())
    }

    /// Replace a finding if it is still at `revision`; false when someone
    /// changed it first.
    pub fn update_finding(&self, id: &str, revision: u64, body: &str) -> Result<bool> {
        let t = now();
        let n = self.with(|c| {
            c.execute(
                "UPDATE finding SET body = ?3, revision = revision + 1, updated_at = ?4
                 WHERE id = ?1 AND revision = ?2",
                params![id, revision as i64, body, t],
            )
        })?;
        Ok(n == 1)
    }

    pub fn finding(&self, project: &str, id: &str) -> Result<Option<FindingRow>> {
        self.with(|c| {
            c.query_row(
                &format!("SELECT {COLUMNS} FROM finding WHERE project = ?1 AND id = ?2"),
                [project, id],
                row,
            )
            .optional()
        })
    }

    /// The project's findings, oldest first.
    pub fn findings(&self, project: &str) -> Result<Vec<FindingRow>> {
        self.with(|c| {
            c.prepare(&format!(
                "SELECT {COLUMNS} FROM finding WHERE project = ?1 ORDER BY created_at, rowid"
            ))?
            .query_map([project], row)?
            .collect()
        })
    }

    pub fn delete_finding(&self, id: &str) -> Result<()> {
        self.with(|c| c.execute("DELETE FROM finding WHERE id = ?1", [id]))
            .map(|_| ())
    }

    /// Remove a deleted project's findings.
    pub fn delete_project_findings(&self, project: &str) -> Result<()> {
        self.with(|c| c.execute("DELETE FROM finding WHERE project = ?1", [project]))
            .map(|_| ())
    }
}
