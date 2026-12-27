//! Projects read independently, and who has finished which slide (see
//! `reading.rs`).

use patina_core::Result;
use rusqlite::{Connection, OptionalExtension, params};

use super::{SqliteDb, now};
use crate::records::ReadingRecords;

const TABLES: &str = "
CREATE TABLE IF NOT EXISTS independent_reading (
    project TEXT PRIMARY KEY,
    since TEXT NOT NULL,
    by_user TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS reading_done (
    project TEXT NOT NULL,
    slide TEXT NOT NULL,
    user_id INTEGER NOT NULL REFERENCES user(id) ON DELETE CASCADE,
    at TEXT NOT NULL,
    PRIMARY KEY (project, slide, user_id)
);
";

pub(super) fn create(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(TABLES)
}

pub(super) fn remove_project(c: &Connection, project: &str) -> rusqlite::Result<()> {
    c.execute(
        "DELETE FROM independent_reading WHERE project = ?1",
        [project],
    )?;
    c.execute("DELETE FROM reading_done WHERE project = ?1", [project])?;
    Ok(())
}

/// A project is read independently.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Independent {
    /// What was there before then everyone sees.
    pub since: String,
    /// The login of who turned it on.
    pub by: String,
}

/// Someone finished a slide.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DoneRow {
    pub slide: String,
    pub login: String,
    pub display_name: String,
    pub at: String,
}

#[async_trait::async_trait]
impl ReadingRecords for SqliteDb {
    async fn independent(&self, project: &str) -> Result<Option<Independent>> {
        self.with(|c| {
            c.query_row(
                "SELECT since, by_user FROM independent_reading WHERE project = ?1",
                [project],
                |r| {
                    Ok(Independent {
                        since: r.get(0)?,
                        by: r.get(1)?,
                    })
                },
            )
            .optional()
        })
    }

    async fn set_independent(&self, project: &str, by: Option<&str>) -> Result<()> {
        self.with(|c| {
            let tx = c.transaction()?;
            match by {
                Some(by) => {
                    tx.execute(
                        "INSERT INTO independent_reading (project, since, by_user)
                         VALUES (?1, ?2, ?3) ON CONFLICT (project) DO NOTHING",
                        params![project, now(), by],
                    )?;
                }
                None => remove_project(&tx, project)?,
            }
            tx.commit()
        })
    }

    async fn finish_reading(&self, project: &str, slide: &str, user: i64) -> Result<bool> {
        self.with(|c| {
            let n = c.execute(
                "INSERT INTO reading_done (project, slide, user_id, at) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (project, slide, user_id) DO NOTHING",
                params![project, slide, user, now()],
            )?;
            Ok(n > 0)
        })
    }

    async fn finished_reading(&self, project: &str, slide: Option<&str>) -> Result<Vec<DoneRow>> {
        self.with(|c| {
            let mut s = c.prepare(
                "SELECT d.slide, u.login, u.display_name, d.at
                 FROM reading_done d JOIN user u ON u.id = d.user_id
                 WHERE d.project = ?1 AND (?2 IS NULL OR d.slide = ?2)
                 ORDER BY d.at, d.slide, u.login",
            )?;
            s.query_map(params![project, slide], |r| {
                Ok(DoneRow {
                    slide: r.get(0)?,
                    login: r.get(1)?,
                    display_name: r.get(2)?,
                    at: r.get(3)?,
                })
            })?
            .collect()
        })
    }
}
