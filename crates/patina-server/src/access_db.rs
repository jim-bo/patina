//! The access log in SQLite: `access.db` in the data folder, a file of its
//! own so a busy viewer does not grow the main database.

use std::path::Path;
use std::sync::Mutex;

use patina_core::{PatinaError, Result};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde_json::Value;

use crate::access_log::{AccessEntry, Filter};
use crate::records::AccessRecords;
use crate::sync::Locked;

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS access (
    id INTEGER PRIMARY KEY,
    at TEXT NOT NULL,
    actor TEXT NOT NULL,
    session TEXT NOT NULL,
    address TEXT,
    client TEXT,
    agent INTEGER NOT NULL,
    action TEXT NOT NULL,
    project TEXT,
    target TEXT,
    image TEXT,
    detail TEXT NOT NULL,
    hash TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS access_project ON access(project, id);
CREATE INDEX IF NOT EXISTS access_target ON access(target, id);
CREATE INDEX IF NOT EXISTS access_image ON access(image, id);
CREATE INDEX IF NOT EXISTS access_actor ON access(actor, id);
CREATE TRIGGER IF NOT EXISTS access_no_update BEFORE UPDATE ON access
    BEGIN SELECT RAISE(ABORT, 'the access log is append-only'); END;
CREATE TRIGGER IF NOT EXISTS access_no_delete BEFORE DELETE ON access
    BEGIN SELECT RAISE(ABORT, 'the access log is append-only'); END;
-- How far each log has been copied to `export_dir`.
CREATE TABLE IF NOT EXISTS shipped (log TEXT PRIMARY KEY, id INTEGER NOT NULL);
"#;

const COLS: &str =
    "id, at, actor, session, address, client, agent, action, project, target, image, detail, hash";

fn select() -> String {
    format!(
        "SELECT {COLS} FROM access
         WHERE (?1 IS NULL OR project = ?1) AND (?2 IS NULL OR actor = ?2 COLLATE NOCASE)
           AND (?3 IS NULL OR action = ?3) AND (?4 IS NULL OR target = ?4 OR image = ?4)
           AND (?5 IS NULL OR at >= ?5) AND (?6 IS NULL OR at < ?6)
           AND (?7 IS NULL OR id < ?7) AND id > ?8"
    )
}

/// What [`select`] takes, then `LIMIT`.
macro_rules! filter_params {
    ($f:expr, $after:expr, $limit:expr) => {
        params![
            $f.project, $f.actor, $f.action, $f.target, $f.since, $f.until, $f.before, $after,
            $limit
        ]
    };
}

fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<AccessEntry> {
    let detail: String = r.get(11)?;
    Ok(AccessEntry {
        id: r.get(0)?,
        at: r.get(1)?,
        actor: r.get(2)?,
        session: r.get(3)?,
        address: r.get(4)?,
        client: r.get(5)?,
        agent: r.get(6)?,
        action: r.get(7)?,
        project: r.get(8)?,
        target: r.get(9)?,
        image: r.get(10)?,
        // An edit that breaks the JSON must break the chain, not reading.
        detail: serde_json::from_str(&detail).unwrap_or(Value::String(detail)),
        hash: r.get(12)?,
    })
}

fn sql(e: rusqlite::Error) -> PatinaError {
    PatinaError::Backend(format!("access log: {e}"))
}

/// `access.db`.
pub struct SqliteAccess {
    conn: Mutex<Connection>,
}

impl SqliteAccess {
    /// Open the log in the folder `dir`, creating it if needed.
    pub fn open(dir: &Path) -> Result<Self> {
        std::fs::create_dir_all(dir)?;
        let path = dir.join("access.db");
        let conn = Connection::open(&path).map_err(sql)?;
        // Made for this user alone; SQLite gives its side files the same mode.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
        }
        Self::init(conn)
    }

    /// An empty log that is gone when dropped, for tests.
    pub fn in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory().map_err(sql)?)
    }

    fn init(conn: Connection) -> Result<Self> {
        conn.execute_batch(
            "PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL; PRAGMA busy_timeout = 5000;",
        )
        .map_err(sql)?;
        conn.execute_batch(SCHEMA).map_err(sql)?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    fn with<T>(&self, f: impl FnOnce(&mut Connection) -> rusqlite::Result<T>) -> Result<T> {
        f(&mut self.conn.locked()).map_err(sql)
    }
}

#[async_trait::async_trait]
impl AccessRecords for SqliteAccess {
    async fn append(&self, mut e: AccessEntry) -> Result<AccessEntry> {
        self.with(|c| {
            // Takes the write lock before reading the last hash, so two
            // processes on one log cannot both follow the same entry.
            let t = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let last: Option<(i64, String)> = t
                .query_row(
                    "SELECT id, hash FROM access ORDER BY id DESC LIMIT 1",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let (id, prev) = last.unwrap_or_default();
            e.id = id + 1;
            e.at = crate::db::now();
            e.hash = e.hash_after(&prev);
            t.execute(
                &format!(
                    "INSERT INTO access ({COLS})
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)"
                ),
                params![
                    e.id,
                    e.at,
                    e.actor,
                    e.session,
                    e.address,
                    e.client,
                    e.agent,
                    e.action,
                    e.project,
                    e.target,
                    e.image,
                    e.detail.to_string(),
                    e.hash
                ],
            )?;
            t.commit()?;
            Ok(e)
        })
    }

    async fn newest(&self, f: &Filter, limit: usize) -> Result<Vec<AccessEntry>> {
        self.with(|c| {
            c.prepare(&format!("{} ORDER BY id DESC LIMIT ?9", select()))?
                .query_map(filter_params!(f, 0, limit as i64), row)?
                .collect()
        })
    }

    async fn after(&self, f: &Filter, id: i64, limit: usize) -> Result<Vec<AccessEntry>> {
        self.with(|c| {
            c.prepare(&format!("{} ORDER BY id LIMIT ?9", select()))?
                .query_map(filter_params!(f, id, limit as i64), row)?
                .collect()
        })
    }

    async fn shipped(&self, log: &str) -> Result<i64> {
        self.with(|c| {
            Ok(
                c.query_row("SELECT id FROM shipped WHERE log = ?1", [log], |r| r.get(0))
                    .optional()?
                    .unwrap_or(0),
            )
        })
    }

    async fn set_shipped(&self, log: &str, id: i64) -> Result<()> {
        self.with(|c| {
            c.execute(
                "INSERT INTO shipped (log, id) VALUES (?1, ?2)
                 ON CONFLICT (log) DO UPDATE SET id = ?2",
                params![log, id],
            )
        })?;
        Ok(())
    }
}
