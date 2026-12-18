//! Figure table: each project's multipanel figures
//! ([`patina_figure::Figure`]), stored whole as JSON with an owner and a
//! revision that goes up on every change.
//!
//! Added with `CREATE TABLE IF NOT EXISTS` when the database opens, like
//! the study and workflow tables.

use patina_core::Result;
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;

use super::{Db, now};

pub(super) const TABLES: &str = r#"
CREATE TABLE IF NOT EXISTS figure (
    id TEXT PRIMARY KEY,
    project TEXT NOT NULL,
    name TEXT NOT NULL,
    owner TEXT NOT NULL,
    -- The whole figure as JSON (patina_figure::Figure).
    definition TEXT NOT NULL,
    revision INTEGER NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS figure_project ON figure(project);
"#;

pub(super) fn create(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(TABLES)
}

/// One stored figure.
#[derive(Debug, Clone, Serialize)]
pub struct FigureRow {
    pub id: String,
    pub project: String,
    pub name: String,
    pub owner: String,
    #[serde(skip)]
    pub definition: String,
    pub revision: u64,
    pub created_at: String,
    pub updated_at: String,
}

fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<FigureRow> {
    Ok(FigureRow {
        id: r.get(0)?,
        project: r.get(1)?,
        name: r.get(2)?,
        owner: r.get(3)?,
        definition: r.get(4)?,
        revision: r.get::<_, i64>(5)? as u64,
        created_at: r.get(6)?,
        updated_at: r.get(7)?,
    })
}

const COLUMNS: &str = "id, project, name, owner, definition, revision, created_at, updated_at";

impl Db {
    pub fn insert_figure(
        &self,
        id: &str,
        project: &str,
        name: &str,
        owner: &str,
        definition: &str,
    ) -> Result<()> {
        let t = now();
        self.with(|c| {
            c.execute(
                "INSERT INTO figure (id, project, name, owner, definition, revision, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, 1, ?6, ?6)",
                params![id, project, name, owner, definition, t],
            )
        })?;
        Ok(())
    }

    /// Replace a figure if it is still at `revision`; returns the new
    /// revision, or `None` when someone changed it first.
    pub fn update_figure(
        &self,
        id: &str,
        revision: u64,
        name: &str,
        definition: &str,
    ) -> Result<Option<u64>> {
        let t = now();
        let n = self.with(|c| {
            c.execute(
                "UPDATE figure SET name = ?3, definition = ?4, revision = revision + 1, updated_at = ?5
                 WHERE id = ?1 AND revision = ?2",
                params![id, revision as i64, name, definition, t],
            )
        })?;
        Ok((n == 1).then_some(revision + 1))
    }

    pub fn figure(&self, project: &str, id: &str) -> Result<Option<FigureRow>> {
        self.with(|c| {
            c.query_row(
                &format!("SELECT {COLUMNS} FROM figure WHERE project = ?1 AND id = ?2"),
                [project, id],
                row,
            )
            .optional()
        })
    }

    /// The project's figures, oldest first.
    pub fn figures(&self, project: &str) -> Result<Vec<FigureRow>> {
        self.with(|c| {
            let mut s = c.prepare(&format!(
                "SELECT {COLUMNS} FROM figure WHERE project = ?1 ORDER BY created_at, id"
            ))?;
            s.query_map([project], row)?.collect()
        })
    }

    pub fn delete_figure(&self, id: &str) -> Result<()> {
        self.with(|c| c.execute("DELETE FROM figure WHERE id = ?1", [id]))
            .map(|_| ())
    }

    /// Remove a deleted project's figures.
    pub fn delete_project_figures(&self, project: &str) -> Result<()> {
        self.with(|c| c.execute("DELETE FROM figure WHERE project = ?1", [project]))
            .map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stale_revision_is_refused() {
        let d = Db::in_memory().unwrap();
        d.insert_figure("f1", "p", "Figure 1", "alice", "{}")
            .unwrap();
        assert_eq!(d.update_figure("f1", 1, "F", "{}").unwrap(), Some(2));
        assert_eq!(d.update_figure("f1", 1, "G", "{}").unwrap(), None);
        assert_eq!(d.figure("p", "f1").unwrap().unwrap().name, "F");
        assert!(d.figure("q", "f1").unwrap().is_none());
        d.delete_project_figures("p").unwrap();
        assert!(d.figures("p").unwrap().is_empty());
    }
}
