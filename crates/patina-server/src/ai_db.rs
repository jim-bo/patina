//! AI connections an administrator has approved, and which tokens belong
//! to them (`crate::agents`).
//!
//! Added with `CREATE TABLE IF NOT EXISTS` when the database opens, like
//! the study and workflow tables. An approval is ended, never deleted: who
//! approved what, and until when, has to be answerable later.

use patina_core::Result;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use super::{Db, now};

pub(super) fn create(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS ai_connection (
            id INTEGER PRIMARY KEY,
            name TEXT NOT NULL,
            service TEXT NOT NULL,
            agreement TEXT NOT NULL,
            approved_by TEXT NOT NULL,
            note TEXT NOT NULL DEFAULT '',
            added_by TEXT NOT NULL,
            added_at TEXT NOT NULL,
            expires_at TEXT,
            ended_by TEXT,
            ended_at TEXT
        );
        CREATE TABLE IF NOT EXISTS ai_token (
            hash TEXT PRIMARY KEY REFERENCES token(hash) ON DELETE CASCADE,
            connection INTEGER NOT NULL REFERENCES ai_connection(id)
        );
        CREATE INDEX IF NOT EXISTS ai_token_connection ON ai_token(connection);",
    )
}

/// An AI connection as an administrator records it. Patina keeps the
/// statement; it cannot check that it is true.
#[derive(Debug, Clone, Default, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewAiConnection {
    /// Such as `Claude for the pathology group`.
    pub name: String,
    /// The AI and how it is reached, such as `Claude Opus through our AWS
    /// Bedrock account`.
    pub service: String,
    /// What allows it to receive patient data: the business associate
    /// agreement or the internal approval, with its number or date.
    pub agreement: String,
    /// Who at the institution approved it.
    pub approved_by: String,
    #[serde(default)]
    pub note: String,
    /// The approval ends then (a date or time, UTC).
    #[serde(default)]
    pub expires_at: Option<String>,
}

/// An approved AI connection.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct AiConnection {
    pub id: i64,
    pub name: String,
    pub service: String,
    pub agreement: String,
    pub approved_by: String,
    pub note: String,
    /// The administrator who recorded it.
    pub added_by: String,
    pub added_at: String,
    pub expires_at: Option<String>,
    pub ended_by: Option<String>,
    pub ended_at: Option<String>,
    /// Whether its tokens work now.
    pub active: bool,
    pub tokens: Vec<AiToken>,
}

/// A token of an AI connection, without the token itself.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct AiToken {
    /// Whom the AI acts for.
    pub login: String,
    pub created_at: String,
    pub last_used_at: Option<String>,
    pub expires_at: Option<String>,
}

const COLS: &str = "id, name, service, agreement, approved_by, note, added_by, added_at, \
                    expires_at, ended_by, ended_at";

fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<AiConnection> {
    let expires_at: Option<String> = r.get(8)?;
    let ended_at: Option<String> = r.get(10)?;
    Ok(AiConnection {
        id: r.get(0)?,
        name: r.get(1)?,
        service: r.get(2)?,
        agreement: r.get(3)?,
        approved_by: r.get(4)?,
        note: r.get(5)?,
        added_by: r.get(6)?,
        added_at: r.get(7)?,
        active: ended_at.is_none() && expires_at.as_ref().is_none_or(|e| *e > now()),
        expires_at,
        ended_by: r.get(9)?,
        ended_at,
        tokens: Vec::new(),
    })
}

impl Db {
    pub fn add_ai_connection(&self, c: &NewAiConnection, by: &str) -> Result<AiConnection> {
        let id = self.with(|db| {
            db.execute(
                "INSERT INTO ai_connection
                    (name, service, agreement, approved_by, note, added_by, added_at, expires_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    c.name,
                    c.service,
                    c.agreement,
                    c.approved_by,
                    c.note,
                    by,
                    now(),
                    c.expires_at
                ],
            )?;
            Ok(db.last_insert_rowid())
        })?;
        self.ai_connection(id)
    }

    pub fn ai_connection(&self, id: i64) -> Result<AiConnection> {
        self.ai_connections()?
            .into_iter()
            .find(|c| c.id == id)
            .ok_or_else(|| patina_core::PatinaError::NotFound(format!("AI connection {id}")))
    }

    /// Every connection ever approved, newest first, with its tokens.
    pub fn ai_connections(&self) -> Result<Vec<AiConnection>> {
        self.with(|c| {
            let mut all: Vec<AiConnection> = c
                .prepare(&format!(
                    "SELECT {COLS} FROM ai_connection ORDER BY id DESC"
                ))?
                .query_map([], row)?
                .collect::<rusqlite::Result<_>>()?;
            let mut tokens = c.prepare(
                "SELECT u.login, t.created_at, t.last_used_at, t.expires_at
                   FROM ai_token a JOIN token t ON t.hash = a.hash JOIN user u ON u.id = t.user_id
                  WHERE a.connection = ?1 ORDER BY t.id",
            )?;
            for a in &mut all {
                a.tokens = tokens
                    .query_map([a.id], |r| {
                        Ok(AiToken {
                            login: r.get(0)?,
                            created_at: r.get(1)?,
                            last_used_at: r.get(2)?,
                            expires_at: r.get(3)?,
                        })
                    })?
                    .collect::<rusqlite::Result<_>>()?;
            }
            Ok(all)
        })
    }

    /// End an approval: its tokens stop working at once.
    pub fn end_ai_connection(&self, id: i64, by: &str) -> Result<()> {
        self.with(|c| {
            let t = c.transaction()?;
            t.execute(
                "UPDATE ai_connection SET ended_by = ?2, ended_at = ?3
                  WHERE id = ?1 AND ended_at IS NULL",
                params![id, by, now()],
            )?;
            t.execute(
                "DELETE FROM token WHERE hash IN (SELECT hash FROM ai_token WHERE connection = ?1)",
                [id],
            )?;
            t.commit()
        })
    }

    /// A token with which this connection acts for `user`.
    pub fn add_ai_token(
        &self,
        connection: i64,
        user: i64,
        hash: &str,
        name: &str,
        expires_at: &str,
    ) -> Result<()> {
        self.with(|c| {
            let t = c.transaction()?;
            t.execute(
                "INSERT INTO token (user_id, hash, name, created_at, expires_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![user, hash, name, now(), expires_at],
            )?;
            t.execute(
                "INSERT INTO ai_token (hash, connection) VALUES (?1, ?2)",
                params![hash, connection],
            )?;
            t.commit()
        })
    }

    /// The connection a token belongs to, and whether it is still approved.
    pub fn ai_of_token(&self, hash: &str) -> Result<Option<(i64, bool)>> {
        self.with(|c| {
            c.query_row(
                "SELECT c.id, c.ended_at IS NULL AND (c.expires_at IS NULL OR c.expires_at > ?2)
                   FROM ai_token t JOIN ai_connection c ON c.id = t.connection
                  WHERE t.hash = ?1",
                params![hash, now()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
        })
    }
}
