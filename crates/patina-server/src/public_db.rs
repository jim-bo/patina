//! What a public server keeps to apply its limits (`crate::limits`): when
//! each project was last used, which groups are people's own, and how much
//! annotation each person keeps.
//!
//! The tables are added with `CREATE TABLE IF NOT EXISTS` when the
//! database opens, like the study tables.

use patina_core::Result;
use rusqlite::{Connection, OptionalExtension, params};

use super::{Group, SqliteDb, group_row, now};
use crate::records::GuestRecords;

pub(super) const TABLES: &str = r#"
-- When anyone last opened, viewed or changed each project.
CREATE TABLE IF NOT EXISTS project_activity (
    project TEXT PRIMARY KEY,
    at TEXT NOT NULL
);
-- Groups that are one person's own (`[limits] personal_groups`); their
-- projects expire after `[limits] idle_days` without use.
CREATE TABLE IF NOT EXISTS personal_group (
    group_id INTEGER PRIMARY KEY REFERENCES grp(id) ON DELETE CASCADE,
    user_id INTEGER NOT NULL UNIQUE REFERENCES user(id) ON DELETE CASCADE
);
-- The size of each person's annotations on each slide, as GeoJSON bytes.
CREATE TABLE IF NOT EXISTS annotation_usage (
    login TEXT NOT NULL,
    project TEXT NOT NULL,
    slide TEXT NOT NULL,
    bytes INTEGER NOT NULL,
    PRIMARY KEY (login, project, slide)
);
-- Accounts made by "Try it as a guest" (`[guests]`): no password, so once
-- their sign-ins end nobody can use them again.
CREATE TABLE IF NOT EXISTS guest_user (
    user_id INTEGER PRIMARY KEY REFERENCES user(id) ON DELETE CASCADE,
    created_at TEXT NOT NULL
);
"#;

pub(super) fn create(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(TABLES)
}

impl SqliteDb {
    fn usage_total(c: &Connection, login: &str) -> rusqlite::Result<u64> {
        c.query_row(
            "SELECT COALESCE(SUM(bytes), 0) FROM annotation_usage WHERE login = ?1",
            [login],
            |r| r.get::<_, i64>(0),
        )
        .map(|n| u64::try_from(n).unwrap_or(0))
    }
}

#[async_trait::async_trait]
impl GuestRecords for SqliteDb {
    async fn add_guest(&self, user: i64) -> Result<()> {
        self.with(|c| {
            c.execute(
                "INSERT OR IGNORE INTO guest_user (user_id, created_at) VALUES (?1, ?2)",
                params![user, now()],
            )
        })?;
        Ok(())
    }

    async fn is_guest(&self, user: i64) -> Result<bool> {
        self.with(|c| {
            c.query_row(
                "SELECT count(*) FROM guest_user WHERE user_id = ?1",
                [user],
                |r| r.get::<_, i64>(0),
            )
        })
        .map(|n| n > 0)
    }

    async fn finished_guests(&self, before: &str) -> Result<Vec<i64>> {
        let at = now();
        self.with(|c| {
            let mut s = c.prepare(
                "SELECT g.user_id FROM guest_user g JOIN user u ON u.id = g.user_id
                 WHERE u.disabled = 0 AND g.created_at < ?1
                   AND NOT EXISTS (SELECT 1 FROM token t WHERE t.user_id = g.user_id
                                   AND (t.expires_at IS NULL OR t.expires_at > ?2))",
            )?;
            s.query_map(params![before, at], |r| r.get(0))?
                .collect::<rusqlite::Result<Vec<i64>>>()
        })
    }

    async fn touch_project(&self, project: &str) -> Result<()> {
        self.with(|c| {
            c.execute(
                "INSERT INTO project_activity (project, at) VALUES (?1, ?2)
                 ON CONFLICT (project) DO UPDATE SET at = ?2",
                params![project, now()],
            )
        })?;
        Ok(())
    }

    async fn last_activity(&self, project: &str) -> Result<Option<String>> {
        self.with(|c| {
            c.query_row(
                "SELECT COALESCE(a.at, p.created_at) FROM project p
                 LEFT JOIN project_activity a ON a.project = p.uuid WHERE p.uuid = ?1",
                [project],
                |r| r.get(0),
            )
            .optional()
        })
    }

    async fn idle_personal_projects(&self, cutoff: &str) -> Result<Vec<String>> {
        self.with(|c| {
            let mut st = c.prepare(
                "SELECT p.uuid FROM project p
                 JOIN personal_group g ON g.group_id = p.group_id
                 LEFT JOIN project_activity a ON a.project = p.uuid
                 WHERE COALESCE(a.at, p.created_at) < ?1 ORDER BY p.uuid",
            )?;
            let rows = st.query_map([cutoff], |r| r.get(0))?;
            rows.collect()
        })
    }

    async fn is_personal_group(&self, group: i64) -> Result<bool> {
        self.with(|c| {
            c.query_row(
                "SELECT count(*) FROM personal_group WHERE group_id = ?1",
                [group],
                |r| r.get::<_, i64>(0),
            )
        })
        .map(|n| n > 0)
    }

    async fn personal_group(&self, user: i64) -> Result<Option<Group>> {
        self.with(|c| {
            c.query_row(
                "SELECT g.id, g.name, g.description, g.level FROM grp g
                 JOIN personal_group p ON p.group_id = g.id WHERE p.user_id = ?1",
                [user],
                |r| group_row(r, 0),
            )
            .optional()
        })
    }

    async fn set_personal_group(&self, group: i64, user: i64) -> Result<()> {
        self.with(|c| {
            c.execute(
                "INSERT OR IGNORE INTO personal_group (group_id, user_id) VALUES (?1, ?2)",
                params![group, user],
            )
        })?;
        Ok(())
    }

    async fn owned_projects(&self, owner_id: i64) -> Result<usize> {
        self.with(|c| {
            c.query_row(
                "SELECT count(*) FROM project WHERE owner_id = ?1",
                [owner_id],
                |r| r.get::<_, i64>(0),
            )
        })
        .map(|n| usize::try_from(n).unwrap_or(0))
    }

    async fn set_annotation_usage(
        &self,
        login: &str,
        project: &str,
        slide: &str,
        bytes: u64,
    ) -> Result<u64> {
        self.with(|c| {
            c.execute(
                "INSERT INTO annotation_usage (login, project, slide, bytes) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (login, project, slide) DO UPDATE SET bytes = ?4",
                params![login, project, slide, i64::try_from(bytes).unwrap_or(i64::MAX)],
            )?;
            Self::usage_total(c, login)
        })
    }

    async fn annotation_usage_except(
        &self,
        login: &str,
        project: &str,
        slide: &str,
    ) -> Result<u64> {
        self.with(|c| {
            c.query_row(
                "SELECT COALESCE(SUM(bytes), 0) FROM annotation_usage
                 WHERE login = ?1 AND NOT (project = ?2 AND slide = ?3)",
                params![login, project, slide],
                |r| r.get::<_, i64>(0),
            )
        })
        .map(|n| u64::try_from(n).unwrap_or(0))
    }
}
