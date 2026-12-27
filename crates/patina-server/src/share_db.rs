//! Who a project is shared with besides its group, and who asked to be let
//! in. One row for each person or group, because either is one answer to
//! "may they open it": a request is a row with no level yet.
//!
//! The table is added with `CREATE TABLE IF NOT EXISTS` when the database
//! opens, like the study tables.

use std::collections::HashMap;

use patina_core::{PermissionLevel, Result};
use rusqlite::{Connection, params};

use super::{SqliteDb, now};
use crate::records::ShareRecords;

const TABLES: &str = "
CREATE TABLE IF NOT EXISTS project_share (
    project TEXT NOT NULL,
    kind TEXT NOT NULL,       -- user or group
    who INTEGER NOT NULL,     -- user.id or grp.id
    level TEXT,               -- NULL: asked for, not given
    added_by TEXT NOT NULL,
    at TEXT NOT NULL,
    PRIMARY KEY (project, kind, who)
);
";

pub(super) fn create(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(TABLES)
}

/// Who a project is shared with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ShareTo {
    User(i64),
    Group(i64),
}

impl ShareTo {
    pub(crate) fn parts(self) -> (&'static str, i64) {
        match self {
            ShareTo::User(id) => ("user", id),
            ShareTo::Group(id) => ("group", id),
        }
    }

    pub(crate) fn of(kind: &str, id: i64) -> Self {
        if kind == "group" {
            ShareTo::Group(id)
        } else {
            ShareTo::User(id)
        }
    }
}

/// One person or group a project is shared with, or who asked for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShareRow {
    pub to: ShareTo,
    /// The person's login or the group's name.
    pub name: String,
    /// The person's display name; empty for a group.
    pub display_name: String,
    /// `None`: asked for, not given.
    pub level: Option<PermissionLevel>,
    /// The login of who shared it, or of who asked.
    pub by: String,
    pub at: String,
}

#[async_trait::async_trait]
impl ShareRecords for SqliteDb {
    async fn set_share(
        &self,
        project: &str,
        to: ShareTo,
        level: PermissionLevel,
        by: &str,
    ) -> Result<()> {
        let (kind, who) = to.parts();
        self.with(|c| {
            c.execute(
                "INSERT INTO project_share (project, kind, who, level, added_by, at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT (project, kind, who) DO UPDATE
                 SET level = excluded.level, added_by = excluded.added_by, at = excluded.at",
                params![project, kind, who, level.as_str(), by, now()],
            )
        })?;
        Ok(())
    }

    async fn ask_access(&self, project: &str, user: i64) -> Result<bool> {
        Ok(self.with(|c| {
            c.execute(
                "INSERT OR IGNORE INTO project_share (project, kind, who, level, added_by, at)
                 SELECT ?1, 'user', id, NULL, login, ?3 FROM user WHERE id = ?2",
                params![project, user, now()],
            )
        })? > 0)
    }

    async fn remove_share(&self, project: &str, to: ShareTo) -> Result<bool> {
        let (kind, who) = to.parts();
        Ok(self.with(|c| {
            c.execute(
                "DELETE FROM project_share WHERE project = ?1 AND kind = ?2 AND who = ?3",
                params![project, kind, who],
            )
        })? > 0)
    }

    async fn shares(&self, project: &str) -> Result<Vec<ShareRow>> {
        self.with(|c| {
            let mut s = c.prepare(
                "SELECT s.kind, s.who, COALESCE(u.login, g.name), COALESCE(u.display_name, ''),
                        s.level, s.added_by, s.at
                 FROM project_share s
                 LEFT JOIN user u ON s.kind = 'user' AND u.id = s.who
                 LEFT JOIN grp g ON s.kind = 'group' AND g.id = s.who
                 WHERE s.project = ?1 AND COALESCE(u.login, g.name) IS NOT NULL
                 ORDER BY s.at, s.kind, s.who",
            )?;
            s.query_map([project], |r| {
                let kind: String = r.get(0)?;
                let level: Option<String> = r.get(4)?;
                Ok(ShareRow {
                    to: ShareTo::of(&kind, r.get(1)?),
                    name: r.get(2)?,
                    display_name: r.get(3)?,
                    level: level.as_deref().and_then(PermissionLevel::parse),
                    by: r.get(5)?,
                    at: r.get(6)?,
                })
            })?
            .collect()
        })
    }

    async fn shared_level(&self, project: &str, user: i64) -> Result<Option<PermissionLevel>> {
        let levels: Vec<String> = self.with(|c| {
            let mut s = c.prepare_cached(
                "SELECT level FROM project_share WHERE project = ?1 AND level IS NOT NULL AND (
                     (kind = 'user' AND who = ?2) OR
                     (kind = 'group' AND who IN (SELECT group_id FROM member WHERE user_id = ?2)))",
            )?;
            s.query_map(params![project, user], |r| r.get(0))?.collect()
        })?;
        Ok(levels
            .iter()
            .filter_map(|l| PermissionLevel::parse(l))
            .max())
    }

    async fn access_requests(&self) -> Result<HashMap<String, usize>> {
        self.with(|c| {
            let mut s = c.prepare(
                "SELECT project, count(*) FROM project_share WHERE level IS NULL GROUP BY project",
            )?;
            s.query_map([], |r| {
                let n: i64 = r.get(1)?;
                Ok((r.get(0)?, usize::try_from(n).unwrap_or(0)))
            })?
            .collect()
        })
    }
}
