//! What is new since a person's last visit: who last changed what on each
//! slide, and when each person last had each slide open. The two compared
//! say "new from Ann"; nothing is counted, so a save costs one row whatever
//! the slide holds.
//!
//! Unlike `recent_open`, a visit is kept for every slide, or slides opened
//! long ago would look new again.

use std::collections::HashMap;

use patina_core::Result;
use rusqlite::{Connection, OptionalExtension, params};

use super::{SqliteDb, now};
use crate::records::NewsRecords;

const TABLES: &str = "
CREATE TABLE IF NOT EXISTS slide_change (
    project TEXT NOT NULL,
    slide TEXT NOT NULL,
    user_id INTEGER NOT NULL REFERENCES user(id) ON DELETE CASCADE,
    what TEXT NOT NULL,       -- note or annotation
    at TEXT NOT NULL,
    PRIMARY KEY (project, slide, user_id, what)
);
CREATE TABLE IF NOT EXISTS slide_visit (
    user_id INTEGER NOT NULL REFERENCES user(id) ON DELETE CASCADE,
    project TEXT NOT NULL,
    slide TEXT NOT NULL,
    at TEXT NOT NULL,
    PRIMARY KEY (user_id, project, slide)
);
";

pub(super) fn create(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(TABLES)
}

pub(super) fn remove_project(c: &Connection, project: &str) -> rusqlite::Result<()> {
    c.execute("DELETE FROM slide_change WHERE project = ?1", [project])?;
    c.execute("DELETE FROM slide_visit WHERE project = ?1", [project])?;
    Ok(())
}

/// What someone changes on a slide.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Changed {
    Note,
    Annotation,
}

impl Changed {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Changed::Note => "note",
            Changed::Annotation => "annotation",
        }
    }
}

/// Someone's latest change of one kind to a slide.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewsRow {
    pub project: String,
    pub slide: String,
    pub login: String,
    pub display_name: String,
    /// `note` or `annotation`.
    pub what: String,
    pub at: String,
}

#[async_trait::async_trait]
impl NewsRecords for SqliteDb {
    async fn slide_changed(
        &self,
        project: &str,
        slide: &str,
        user: i64,
        what: Changed,
    ) -> Result<()> {
        self.with(|c| {
            c.execute(
                "INSERT INTO slide_change (project, slide, user_id, what, at)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT (project, slide, user_id, what) DO UPDATE SET at = ?5",
                params![project, slide, user, what.as_str(), now()],
            )?;
            Ok(())
        })
    }

    async fn slide_opened(&self, user: i64, project: &str, slide: &str) -> Result<Option<String>> {
        self.with(|c| {
            let tx = c.transaction()?;
            let last = tx
                .query_row(
                    "SELECT at FROM slide_visit
                     WHERE user_id = ?1 AND project = ?2 AND slide = ?3",
                    params![user, project, slide],
                    |r| r.get(0),
                )
                .optional()?;
            tx.execute(
                "INSERT INTO slide_visit (user_id, project, slide, at) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (user_id, project, slide) DO UPDATE SET at = ?4",
                params![user, project, slide, now()],
            )?;
            tx.commit()?;
            Ok(last)
        })
    }

    async fn slide_left(&self, user: i64, project: &str, slide: &str) -> Result<()> {
        self.with(|c| {
            c.execute(
                "UPDATE slide_visit SET at = ?4
                 WHERE user_id = ?1 AND project = ?2 AND slide = ?3",
                params![user, project, slide, now()],
            )?;
            Ok(())
        })
    }

    async fn news(&self, user: i64) -> Result<HashMap<String, Vec<NewsRow>>> {
        self.with(|c| {
            let mut s = c.prepare(
                "SELECT c.project, c.slide, u.login, u.display_name, c.what, c.at
                 FROM slide_change c JOIN user u ON u.id = c.user_id
                 LEFT JOIN slide_visit v
                   ON v.user_id = ?1 AND v.project = c.project AND v.slide = c.slide
                 WHERE c.user_id != ?1 AND c.at > coalesce(v.at, '')
                   AND c.project IN (SELECT project FROM slide_visit WHERE user_id = ?1)
                 ORDER BY c.at DESC, c.slide, u.login, c.what",
            )?;
            let mut out: HashMap<String, Vec<NewsRow>> = HashMap::new();
            for row in s.query_map([user], |r| {
                Ok(NewsRow {
                    project: r.get(0)?,
                    slide: r.get(1)?,
                    login: r.get(2)?,
                    display_name: r.get(3)?,
                    what: r.get(4)?,
                    at: r.get(5)?,
                })
            })? {
                let row = row?;
                out.entry(row.project.clone()).or_default().push(row);
            }
            Ok(out)
        })
    }
}
