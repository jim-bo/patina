//! The server database: users, sign-in tokens, groups, the project index,
//! annotation history and the audit log.
//!
//! Each project's own data (slides, datasets, tags, key-values, display
//! settings, the current annotations) lives in its own Patina project file,
//! the same SQLite format the desktop app writes, under `projects/` in the
//! data folder. This file only says who owns each project, which group it
//! is in, and keeps what a desktop project has no need for.

use crate::sync::Locked;
use std::path::Path;
use std::sync::Mutex;

use patina_core::{GroupRole, PatinaError, PermissionLevel, Result, RevisionInfo};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

pub const SCHEMA_VERSION: i64 = 4;

const SCHEMA: &str = r#"
CREATE TABLE meta (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
CREATE TABLE user (
    id INTEGER PRIMARY KEY,
    login TEXT NOT NULL UNIQUE COLLATE NOCASE,
    display_name TEXT NOT NULL DEFAULT '',
    -- Argon2id PHC string; NULL for accounts that sign in only through OIDC.
    password_hash TEXT,
    -- OIDC issuer and subject, once single sign-on is configured.
    oidc_issuer TEXT,
    oidc_subject TEXT,
    is_admin INTEGER NOT NULL DEFAULT 0,
    -- The single sign-on provider whose group mapping made this user an
    -- administrator, so a later sign-in can take it back (schema 3).
    admin_managed_by TEXT,
    disabled INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL,
    UNIQUE (oidc_issuer, oidc_subject)
);
CREATE TABLE token (
    id INTEGER PRIMARY KEY,
    user_id INTEGER NOT NULL REFERENCES user(id) ON DELETE CASCADE,
    -- SHA-256 of the token, hex. The token itself is never stored.
    hash TEXT NOT NULL UNIQUE,
    name TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL,
    last_used_at TEXT,
    expires_at TEXT,
    -- Browser sessions end after this many seconds unused (schema 2).
    idle_secs INTEGER
);
CREATE TABLE grp (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL UNIQUE COLLATE NOCASE,
    description TEXT NOT NULL DEFAULT '',
    level TEXT NOT NULL,
    created_at TEXT NOT NULL
);
CREATE TABLE member (
    group_id INTEGER NOT NULL REFERENCES grp(id) ON DELETE CASCADE,
    user_id INTEGER NOT NULL REFERENCES user(id) ON DELETE CASCADE,
    role TEXT NOT NULL,
    -- The single sign-on provider whose group mapping granted this
    -- membership; NULL for memberships made by hand (schema 3).
    managed_by TEXT,
    PRIMARY KEY (group_id, user_id)
);
CREATE TABLE project (
    uuid TEXT PRIMARY KEY,
    group_id INTEGER NOT NULL REFERENCES grp(id),
    owner_id INTEGER NOT NULL REFERENCES user(id),
    -- Relative to the data folder.
    file TEXT NOT NULL,
    created_at TEXT NOT NULL
);
-- Every saved revision of a slide's annotations, so nothing is ever lost
-- and any earlier state can be read back.
CREATE TABLE annotation_revision (
    project TEXT NOT NULL,
    slide TEXT NOT NULL,
    revision INTEGER NOT NULL,
    saved_by TEXT NOT NULL,
    saved_at TEXT NOT NULL,
    features INTEGER NOT NULL,
    geojson TEXT NOT NULL,
    via TEXT,
    PRIMARY KEY (project, slide, revision)
);
-- Room for per-slide policy flags. `phi` is recorded but not yet enforced:
-- the PHI policy (which states, who may certify, what each state gates) is
-- still being designed.
CREATE TABLE slide_flag (
    project TEXT NOT NULL,
    slide TEXT NOT NULL,
    phi TEXT NOT NULL DEFAULT 'unknown',
    phi_set_by TEXT,
    phi_set_at TEXT,
    PRIMARY KEY (project, slide)
);
-- Append-only.
CREATE TABLE audit (
    id INTEGER PRIMARY KEY,
    at TEXT NOT NULL,
    actor TEXT NOT NULL,
    action TEXT NOT NULL,
    project TEXT,
    target TEXT,
    detail TEXT NOT NULL DEFAULT '{}'
);
CREATE INDEX audit_project ON audit(project, id);
CREATE TRIGGER audit_no_update BEFORE UPDATE ON audit
    BEGIN SELECT RAISE(ABORT, 'the audit log is append-only'); END;
CREATE TRIGGER audit_no_delete BEFORE DELETE ON audit
    BEGIN SELECT RAISE(ABORT, 'the audit log is append-only'); END;
"#;

#[path = "ai_db.rs"]
mod ai_db;
#[path = "dicom_db.rs"]
mod dicom_db;
#[path = "figure_db.rs"]
mod figure_db;
#[path = "finding_db.rs"]
mod finding_db;
#[path = "image_db.rs"]
mod image_db;
#[path = "public_db.rs"]
mod public_db;
#[path = "study_db.rs"]
mod study_db;
#[path = "view_db.rs"]
mod view_db;
#[path = "workflow_db.rs"]
mod workflow_db;
pub use ai_db::{AiConnection, AiToken, NewAiConnection};
pub use dicom_db::Claim;
pub use figure_db::FigureRow;
pub use finding_db::FindingRow;
pub use image_db::{ImageRow, image_id};
pub use view_db::ViewRow;

/// The slides each person opened lately, for the home page. Added
/// without a schema bump: older servers simply have no history yet.
const RECENT_OPENS: &str = "
CREATE TABLE IF NOT EXISTS recent_open (
    user_id INTEGER NOT NULL REFERENCES user(id) ON DELETE CASCADE,
    project TEXT NOT NULL,
    slide TEXT NOT NULL,
    at TEXT NOT NULL,
    PRIMARY KEY (user_id, project, slide)
);
CREATE INDEX IF NOT EXISTS recent_open_at ON recent_open (user_id, at);
";

/// Who accepted which version of the terms of use (`[site.terms]`), and
/// when. Added without a schema bump, like `recent_open`.
const TERMS_ACCEPTED: &str = "
CREATE TABLE IF NOT EXISTS terms_accepted (
    user_id INTEGER NOT NULL REFERENCES user(id) ON DELETE CASCADE,
    version TEXT NOT NULL,
    at TEXT NOT NULL,
    PRIMARY KEY (user_id, version)
);
";

/// How many slides [`Db::recent_opens`] remembers per person.
pub const RECENT_KEPT: usize = 50;

fn db(e: rusqlite::Error) -> PatinaError {
    PatinaError::Backend(format!("server database: {e}"))
}

/// A slide's PHI state, who set it and when.
pub type PhiFlag = (String, Option<String>, Option<String>);

pub fn now() -> String {
    patina_core::time::now_rfc3339().unwrap_or_default()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct User {
    pub id: i64,
    pub login: String,
    pub display_name: String,
    pub admin: bool,
    #[serde(default)]
    pub disabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct Group {
    pub id: i64,
    pub name: String,
    pub description: String,
    pub level: PermissionLevel,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct Member {
    pub login: String,
    pub display_name: String,
    pub role: GroupRole,
}

/// A group the signed-in user belongs to, with their role.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct Membership {
    pub group: Group,
    pub role: GroupRole,
}

/// A project's place on the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectRow {
    pub uuid: String,
    pub group: Group,
    pub owner: String,
    pub file: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct AuditEntry {
    pub id: i64,
    pub at: String,
    pub actor: String,
    pub action: String,
    pub project: Option<String>,
    pub target: Option<String>,
    pub detail: serde_json::Value,
}

/// The server database.
pub struct Db {
    conn: Mutex<Connection>,
    /// This start created the image tables (`image_db`).
    images_new: bool,
}

fn role_str(r: GroupRole) -> &'static str {
    match r {
        GroupRole::Owner => "owner",
        GroupRole::Member => "member",
    }
}

fn parse_role(s: &str) -> GroupRole {
    if s == "owner" {
        GroupRole::Owner
    } else {
        GroupRole::Member
    }
}

fn group_row(r: &rusqlite::Row<'_>, at: usize) -> rusqlite::Result<Group> {
    let level: String = r.get(at + 3)?;
    Ok(Group {
        id: r.get(at)?,
        name: r.get(at + 1)?,
        description: r.get(at + 2)?,
        level: PermissionLevel::parse(&level).unwrap_or(PermissionLevel::Private),
    })
}

fn user_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<User> {
    Ok(User {
        id: r.get(0)?,
        login: r.get(1)?,
        display_name: r.get(2)?,
        admin: r.get(3)?,
        disabled: r.get(4)?,
    })
}

fn audit_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<AuditEntry> {
    let detail: String = r.get(6)?;
    Ok(AuditEntry {
        id: r.get(0)?,
        at: r.get(1)?,
        actor: r.get(2)?,
        action: r.get(3)?,
        project: r.get(4)?,
        target: r.get(5)?,
        detail: serde_json::from_str(&detail).unwrap_or_default(),
    })
}

const USER_COLS: &str = "id, login, display_name, is_admin, disabled";

impl Db {
    /// Open the database in `dir`, creating it if needed.
    pub fn open(dir: &Path) -> Result<Self> {
        std::fs::create_dir_all(dir)?;
        let conn = Connection::open(dir.join("server.db")).map_err(db)?;
        Self::init(conn)
    }

    pub fn in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory().map_err(db)?)
    }

    fn init(conn: Connection) -> Result<Self> {
        conn.execute_batch(
            "PRAGMA foreign_keys = ON; PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL;
             PRAGMA busy_timeout = 5000;",
        )
        .map_err(db)?;
        let exists: bool = conn
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE name = 'meta'",
                [],
                |r| r.get::<_, i64>(0),
            )
            .map_err(db)?
            > 0;
        if !exists {
            conn.execute_batch(SCHEMA).map_err(db)?;
            conn.execute(
                "INSERT INTO meta (key, value) VALUES ('schema_version', ?1)",
                [SCHEMA_VERSION.to_string()],
            )
            .map_err(db)?;
        } else {
            let v: String = conn
                .query_row(
                    "SELECT value FROM meta WHERE key = 'schema_version'",
                    [],
                    |r| r.get(0),
                )
                .map_err(db)?;
            let v = v.parse::<i64>().unwrap_or(0);
            if v > SCHEMA_VERSION {
                return Err(PatinaError::Unsupported(format!(
                    "the server database was made by a newer Patina (schema {v})"
                )));
            }
            if v < 2 {
                conn.execute_batch(
                    "BEGIN;
                     ALTER TABLE token ADD COLUMN idle_secs INTEGER;
                     UPDATE meta SET value = '2' WHERE key = 'schema_version';
                     COMMIT;",
                )
                .map_err(db)?;
            }
            if v < 3 {
                conn.execute_batch(
                    "BEGIN;
                     ALTER TABLE member ADD COLUMN managed_by TEXT;
                     ALTER TABLE user ADD COLUMN admin_managed_by TEXT;
                     UPDATE meta SET value = '3' WHERE key = 'schema_version';
                     COMMIT;",
                )
                .map_err(db)?;
            }
            if v < 4 {
                conn.execute_batch(
                    "BEGIN;
                     ALTER TABLE annotation_revision ADD COLUMN via TEXT;
                     UPDATE meta SET value = '4' WHERE key = 'schema_version';
                     COMMIT;",
                )
                .map_err(db)?;
            }
        }
        study_db::create(&conn).map_err(db)?;
        workflow_db::create(&conn).map_err(db)?;
        figure_db::create(&conn).map_err(db)?;
        finding_db::create(&conn).map_err(db)?;
        ai_db::create(&conn).map_err(db)?;
        view_db::create(&conn).map_err(db)?;
        dicom_db::create(&conn).map_err(db)?;
        let images_new = image_db::create(&conn).map_err(db)?;
        public_db::create(&conn).map_err(db)?;
        conn.execute_batch(RECENT_OPENS).map_err(db)?;
        conn.execute_batch(TERMS_ACCEPTED).map_err(db)?;
        Ok(Self {
            conn: Mutex::new(conn),
            images_new,
        })
    }

    fn with<T>(&self, f: impl FnOnce(&mut Connection) -> rusqlite::Result<T>) -> Result<T> {
        let mut c = self.conn.locked();
        f(&mut c).map_err(db)
    }

    // ---- users ----

    pub fn user_count(&self) -> Result<i64> {
        self.with(|c| c.query_row("SELECT count(*) FROM user", [], |r| r.get(0)))
    }

    pub fn create_user(
        &self,
        login: &str,
        display_name: &str,
        password_hash: Option<&str>,
        admin: bool,
    ) -> Result<User> {
        let login = login.trim();
        if login.is_empty()
            || !login
                .chars()
                .all(|c| c.is_alphanumeric() || "._-@".contains(c))
        {
            return Err(PatinaError::Backend(format!(
                "invalid login {login:?}: use letters, digits and . _ - @"
            )));
        }
        let id = self
            .with(|c| {
                c.execute(
                    "INSERT INTO user (login, display_name, password_hash, is_admin, created_at)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![login, display_name, password_hash, admin, now()],
                )?;
                Ok(c.last_insert_rowid())
            })
            .map_err(|e| match e {
                PatinaError::Backend(m) if m.contains("UNIQUE") => {
                    PatinaError::Backend(format!("a user {login} already exists"))
                }
                e => e,
            })?;
        self.user_by_id(id)
    }

    pub fn user_by_id(&self, id: i64) -> Result<User> {
        self.with(|c| {
            c.query_row(
                &format!("SELECT {USER_COLS} FROM user WHERE id = ?1"),
                [id],
                user_row,
            )
            .optional()
        })?
        .ok_or_else(|| PatinaError::NotFound(format!("user {id}")))
    }

    pub fn user_by_login(&self, login: &str) -> Result<User> {
        self.with(|c| {
            c.query_row(
                &format!("SELECT {USER_COLS} FROM user WHERE login = ?1"),
                [login],
                user_row,
            )
            .optional()
        })?
        .ok_or_else(|| PatinaError::NotFound(format!("user {login}")))
    }

    pub fn list_users(&self) -> Result<Vec<User>> {
        self.with(|c| {
            let mut s = c.prepare(&format!("SELECT {USER_COLS} FROM user ORDER BY login"))?;
            s.query_map([], user_row)?.collect()
        })
    }

    pub fn password_hash(&self, login: &str) -> Result<Option<(User, Option<String>)>> {
        self.with(|c| {
            c.query_row(
                &format!("SELECT {USER_COLS}, password_hash FROM user WHERE login = ?1"),
                [login],
                |r| Ok((user_row(r)?, r.get(5)?)),
            )
            .optional()
        })
    }

    /// Change a password and end every sign-in of the account but `keep`
    /// (a token hash).
    pub fn set_password_hash(&self, user: i64, hash: &str, keep: Option<&str>) -> Result<()> {
        self.with(|c| {
            let t = c.transaction()?;
            t.execute(
                "UPDATE user SET password_hash = ?2 WHERE id = ?1",
                params![user, hash],
            )?;
            t.execute(
                "DELETE FROM token WHERE user_id = ?1 AND hash IS NOT ?2",
                params![user, keep],
            )?;
            t.commit()
        })
    }

    /// End the sign-ins that would never end by themselves; how many.
    pub fn end_endless_tokens(&self) -> Result<usize> {
        self.with(|c| {
            c.execute(
                "DELETE FROM token WHERE expires_at IS NULL AND idle_secs IS NULL",
                [],
            )
        })
    }

    pub fn set_disabled(&self, user: i64, disabled: bool) -> Result<()> {
        self.with(|c| {
            c.execute(
                "UPDATE user SET disabled = ?2 WHERE id = ?1",
                params![user, disabled],
            )?;
            if disabled {
                c.execute("DELETE FROM token WHERE user_id = ?1", [user])?;
            }
            Ok(())
        })
    }

    // ---- single sign-on ----

    /// The user signed in through `issuer` as `subject`, if any.
    pub fn user_by_oidc(&self, issuer: &str, subject: &str) -> Result<Option<User>> {
        self.with(|c| {
            c.query_row(
                &format!(
                    "SELECT {USER_COLS} FROM user WHERE oidc_issuer = ?1 AND oidc_subject = ?2"
                ),
                params![issuer, subject],
                user_row,
            )
            .optional()
        })
    }

    /// Is this login taken?
    pub fn login_exists(&self, login: &str) -> Result<bool> {
        self.with(|c| {
            c.query_row("SELECT count(*) FROM user WHERE login = ?1", [login], |r| {
                r.get::<_, i64>(0)
            })
        })
        .map(|n| n > 0)
    }

    /// Tie a user to a single sign-on identity. Refused if another user
    /// already has it.
    pub fn link_oidc(&self, user: i64, issuer: &str, subject: &str) -> Result<()> {
        self.with(|c| {
            c.execute(
                "UPDATE user SET oidc_issuer = ?2, oidc_subject = ?3 WHERE id = ?1",
                params![user, issuer, subject],
            )
        })
        .map_err(|e| match e {
            PatinaError::Backend(m) if m.contains("UNIQUE") => {
                PatinaError::Backend("another user already has this sign-in".into())
            }
            e => e,
        })?;
        Ok(())
    }

    pub fn set_display_name(&self, user: i64, name: &str) -> Result<()> {
        self.with(|c| {
            c.execute(
                "UPDATE user SET display_name = ?2 WHERE id = ?1",
                params![user, name],
            )
        })?;
        Ok(())
    }

    /// Who made the user an administrator: `None` by hand (or not an
    /// administrator), `Some(provider)` through that provider's mapping.
    pub fn admin_managed_by(&self, user: i64) -> Result<Option<String>> {
        self.with(|c| {
            c.query_row(
                "SELECT admin_managed_by FROM user WHERE id = ?1",
                [user],
                |r| r.get(0),
            )
        })
    }

    /// Make the user an administrator or not, recording which provider's
    /// mapping did it (`None`: by hand).
    pub fn set_admin(&self, user: i64, admin: bool, managed_by: Option<&str>) -> Result<()> {
        self.with(|c| {
            c.execute(
                "UPDATE user SET is_admin = ?2, admin_managed_by = ?3 WHERE id = ?1",
                params![user, admin, managed_by],
            )
        })?;
        Ok(())
    }

    /// The membership's role and whether a provider manages it.
    pub fn membership(&self, group: i64, user: i64) -> Result<Option<(GroupRole, Option<String>)>> {
        self.with(|c| {
            c.query_row(
                "SELECT role, managed_by FROM member WHERE group_id = ?1 AND user_id = ?2",
                params![group, user],
                |r| Ok((parse_role(&r.get::<_, String>(0)?), r.get(1)?)),
            )
            .optional()
        })
    }

    /// Add or change a membership on behalf of a provider's mapping.
    pub fn set_managed_member(
        &self,
        group: i64,
        user: i64,
        role: GroupRole,
        provider: &str,
    ) -> Result<()> {
        self.with(|c| {
            c.execute(
                "INSERT INTO member (group_id, user_id, role, managed_by) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (group_id, user_id) DO UPDATE SET role = ?3, managed_by = ?4",
                params![group, user, role_str(role), provider],
            )
        })?;
        Ok(())
    }

    /// The groups whose membership `provider` manages for `user`.
    pub fn managed_groups(&self, user: i64, provider: &str) -> Result<Vec<i64>> {
        self.with(|c| {
            let mut s = c.prepare(
                "SELECT group_id FROM member WHERE user_id = ?1 AND managed_by = ?2 ORDER BY group_id",
            )?;
            s.query_map(params![user, provider], |r| r.get(0))?.collect()
        })
    }

    // ---- tokens ----

    pub fn add_token(&self, user: i64, hash: &str, name: &str) -> Result<()> {
        self.add_session(user, hash, name, None, None)
    }

    /// A token that ends at `expires_at` (RFC 3339), or after `idle_secs`
    /// unused, such as a browser session.
    pub fn add_session(
        &self,
        user: i64,
        hash: &str,
        name: &str,
        expires_at: Option<&str>,
        idle_secs: Option<u64>,
    ) -> Result<()> {
        self.with(|c| {
            c.execute(
                "INSERT INTO token (user_id, hash, name, created_at, expires_at, idle_secs)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    user,
                    hash,
                    name,
                    now(),
                    expires_at,
                    idle_secs.map(|s| s as i64)
                ],
            )
        })?;
        Ok(())
    }

    /// The user a token hash belongs to, if the token is valid.
    /// Whether a token with this hash was ever issued and not yet removed,
    /// expired or not: tells a wrong token from an expired one.
    pub fn token_known(&self, hash: &str) -> Result<bool> {
        self.with(|c| {
            Ok(
                c.query_row("SELECT 1 FROM token WHERE hash = ?1", params![hash], |_| {
                    Ok(())
                })
                .optional()?
                .is_some(),
            )
        })
    }

    pub fn user_for_token(&self, hash: &str) -> Result<Option<User>> {
        let t = now();
        self.with(|c| {
            let user = c
                .query_row(
                    "SELECT u.id, u.login, u.display_name, u.is_admin, u.disabled
                     FROM token t JOIN user u ON u.id = t.user_id
                     WHERE t.hash = ?1 AND u.disabled = 0
                       AND (t.expires_at IS NULL OR t.expires_at > ?2)
                       AND (t.idle_secs IS NULL
                            OR strftime('%s', ?2)
                               - strftime('%s', COALESCE(t.last_used_at, t.created_at))
                               < t.idle_secs)",
                    params![hash, t],
                    user_row,
                )
                .optional()?;
            if user.is_some() {
                c.execute(
                    "UPDATE token SET last_used_at = ?2 WHERE hash = ?1",
                    params![hash, t],
                )?;
            }
            Ok(user)
        })
    }

    pub fn revoke_token(&self, hash: &str) -> Result<()> {
        self.with(|c| c.execute("DELETE FROM token WHERE hash = ?1", [hash]))?;
        Ok(())
    }

    // ---- groups ----

    pub fn create_group(
        &self,
        name: &str,
        description: &str,
        level: PermissionLevel,
    ) -> Result<Group> {
        let id = self
            .with(|c| {
                c.execute(
                    "INSERT INTO grp (name, description, level, created_at) VALUES (?1, ?2, ?3, ?4)",
                    params![name.trim(), description, level.as_str(), now()],
                )?;
                Ok(c.last_insert_rowid())
            })
            .map_err(|e| match e {
                PatinaError::Backend(m) if m.contains("UNIQUE") => {
                    PatinaError::Backend(format!("a group {name} already exists"))
                }
                e => e,
            })?;
        self.group(id)
    }

    pub fn group(&self, id: i64) -> Result<Group> {
        self.with(|c| {
            c.query_row(
                "SELECT id, name, description, level FROM grp WHERE id = ?1",
                [id],
                |r| group_row(r, 0),
            )
            .optional()
        })?
        .ok_or_else(|| PatinaError::NotFound(format!("group {id}")))
    }

    pub fn group_by_name(&self, name: &str) -> Result<Group> {
        self.with(|c| {
            c.query_row(
                "SELECT id, name, description, level FROM grp WHERE name = ?1",
                [name],
                |r| group_row(r, 0),
            )
            .optional()
        })?
        .ok_or_else(|| PatinaError::NotFound(format!("group {name}")))
    }

    pub fn list_groups(&self) -> Result<Vec<Group>> {
        self.with(|c| {
            let mut s = c.prepare("SELECT id, name, description, level FROM grp ORDER BY name")?;
            s.query_map([], |r| group_row(r, 0))?.collect()
        })
    }

    pub fn update_group(
        &self,
        id: i64,
        name: Option<&str>,
        description: Option<&str>,
        level: Option<PermissionLevel>,
    ) -> Result<Group> {
        self.with(|c| {
            if let Some(n) = name {
                c.execute("UPDATE grp SET name = ?2 WHERE id = ?1", params![id, n])?;
            }
            if let Some(d) = description {
                c.execute(
                    "UPDATE grp SET description = ?2 WHERE id = ?1",
                    params![id, d],
                )?;
            }
            if let Some(l) = level {
                c.execute(
                    "UPDATE grp SET level = ?2 WHERE id = ?1",
                    params![id, l.as_str()],
                )?;
            }
            Ok(())
        })?;
        self.group(id)
    }

    pub fn set_member(&self, group: i64, user: i64, role: GroupRole) -> Result<()> {
        self.with(|c| {
            c.execute(
                "INSERT INTO member (group_id, user_id, role) VALUES (?1, ?2, ?3)
                 ON CONFLICT (group_id, user_id) DO UPDATE SET role = ?3, managed_by = NULL",
                params![group, user, role_str(role)],
            )
        })?;
        Ok(())
    }

    pub fn remove_member(&self, group: i64, user: i64) -> Result<bool> {
        Ok(self.with(|c| {
            c.execute(
                "DELETE FROM member WHERE group_id = ?1 AND user_id = ?2",
                params![group, user],
            )
        })? > 0)
    }

    pub fn members(&self, group: i64) -> Result<Vec<Member>> {
        self.with(|c| {
            let mut s = c.prepare(
                "SELECT u.login, u.display_name, m.role FROM member m JOIN user u ON u.id = m.user_id
                 WHERE m.group_id = ?1 ORDER BY u.login",
            )?;
            s.query_map([group], |r| {
                let role: String = r.get(2)?;
                Ok(Member {
                    login: r.get(0)?,
                    display_name: r.get(1)?,
                    role: parse_role(&role),
                })
            })?
            .collect()
        })
    }

    pub fn memberships(&self, user: i64) -> Result<Vec<Membership>> {
        self.with(|c| {
            let mut s = c.prepare(
                "SELECT g.id, g.name, g.description, g.level, m.role
                 FROM member m JOIN grp g ON g.id = m.group_id
                 WHERE m.user_id = ?1 ORDER BY g.name",
            )?;
            s.query_map([user], |r| {
                let role: String = r.get(4)?;
                Ok(Membership {
                    group: group_row(r, 0)?,
                    role: parse_role(&role),
                })
            })?
            .collect()
        })
    }

    pub fn role(&self, group: i64, user: i64) -> Result<Option<GroupRole>> {
        let r: Option<String> = self.with(|c| {
            c.query_row(
                "SELECT role FROM member WHERE group_id = ?1 AND user_id = ?2",
                params![group, user],
                |r| r.get(0),
            )
            .optional()
        })?;
        Ok(r.as_deref().map(parse_role))
    }

    // ---- projects ----

    pub fn add_project(&self, uuid: &str, group: i64, owner: i64, file: &str) -> Result<()> {
        self.with(|c| {
            c.execute(
                "INSERT INTO project (uuid, group_id, owner_id, file, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![uuid, group, owner, file, now()],
            )
        })?;
        Ok(())
    }

    /// When `user` accepted `version` of the terms of use, if they have.
    pub fn terms_accepted(&self, user: i64, version: &str) -> Result<Option<String>> {
        self.with(|c| {
            c.query_row(
                "SELECT at FROM terms_accepted WHERE user_id = ?1 AND version = ?2",
                params![user, version],
                |r| r.get(0),
            )
            .optional()
        })
    }

    /// `user` accepts `version` of the terms of use now. Returns when (the
    /// first time, if they had already).
    pub fn accept_terms(&self, user: i64, version: &str) -> Result<String> {
        let at = now();
        self.with(|c| {
            c.execute(
                "INSERT INTO terms_accepted (user_id, version, at) VALUES (?1, ?2, ?3)
                 ON CONFLICT (user_id, version) DO NOTHING",
                params![user, version, at],
            )?;
            c.query_row(
                "SELECT at FROM terms_accepted WHERE user_id = ?1 AND version = ?2",
                params![user, version],
                |r| r.get(0),
            )
        })
    }

    /// `user` opened `slide` of `project` now. Keeps the newest
    /// [`RECENT_KEPT`] per person.
    pub fn record_open(&self, user: i64, project: &str, slide: &str) -> Result<()> {
        let at = now();
        self.with(|c| {
            let tx = c.transaction()?;
            tx.execute(
                "INSERT INTO recent_open (user_id, project, slide, at) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (user_id, project, slide) DO UPDATE SET at = ?4",
                params![user, project, slide, at],
            )?;
            tx.execute(
                "DELETE FROM recent_open WHERE user_id = ?1 AND rowid NOT IN
                 (SELECT rowid FROM recent_open WHERE user_id = ?1 ORDER BY at DESC, rowid DESC LIMIT ?2)",
                params![user, RECENT_KEPT as i64],
            )?;
            tx.commit()
        })
    }

    /// `(project, slide, at)` that `user` opened, newest first.
    pub fn recent_opens(&self, user: i64) -> Result<Vec<(String, String, String)>> {
        self.with(|c| {
            let mut s = c.prepare(
                "SELECT project, slide, at FROM recent_open WHERE user_id = ?1
                 ORDER BY at DESC, rowid DESC",
            )?;
            s.query_map([user], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect()
        })
    }

    pub fn remove_project(&self, uuid: &str) -> Result<()> {
        self.with(|c| {
            c.execute("DELETE FROM recent_open WHERE project = ?1", [uuid])?;
            c.execute("DELETE FROM image_link WHERE project = ?1", [uuid])?;
            c.execute("DELETE FROM project_activity WHERE project = ?1", [uuid])?;
            c.execute("DELETE FROM annotation_usage WHERE project = ?1", [uuid])?;
            c.execute("DELETE FROM project WHERE uuid = ?1", [uuid])
        })?;
        Ok(())
    }

    pub fn move_project(&self, uuid: &str, group: i64) -> Result<()> {
        self.with(|c| {
            c.execute(
                "UPDATE project SET group_id = ?2 WHERE uuid = ?1",
                params![uuid, group],
            )
        })?;
        Ok(())
    }

    const PROJECT_SELECT: &str =
        "SELECT p.uuid, p.file, u.login, g.id, g.name, g.description, g.level
         FROM project p JOIN user u ON u.id = p.owner_id JOIN grp g ON g.id = p.group_id";

    fn project_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<ProjectRow> {
        Ok(ProjectRow {
            uuid: r.get(0)?,
            file: r.get(1)?,
            owner: r.get(2)?,
            group: group_row(r, 3)?,
        })
    }

    pub fn project(&self, uuid: &str) -> Result<Option<ProjectRow>> {
        self.with(|c| {
            c.query_row(
                &format!("{} WHERE p.uuid = ?1", Self::PROJECT_SELECT),
                [uuid],
                Self::project_row,
            )
            .optional()
        })
    }

    pub fn projects(&self) -> Result<Vec<ProjectRow>> {
        self.with(|c| {
            let mut s = c.prepare(&format!("{} ORDER BY p.created_at", Self::PROJECT_SELECT))?;
            s.query_map([], Self::project_row)?.collect()
        })
    }

    // ---- annotation history ----

    #[allow(clippy::too_many_arguments)]
    pub fn add_revision(
        &self,
        project: &str,
        slide: &str,
        revision: u64,
        saved_by: &str,
        via: Option<&str>,
        features: usize,
        geojson: &str,
    ) -> Result<()> {
        self.with(|c| {
            c.execute(
                "INSERT OR REPLACE INTO annotation_revision
                 (project, slide, revision, saved_by, saved_at, features, geojson, via)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    project,
                    slide,
                    revision as i64,
                    saved_by,
                    now(),
                    features as i64,
                    geojson,
                    via
                ],
            )
        })?;
        Ok(())
    }

    /// Keep only the newest `keep` saved versions of a slide's annotations.
    pub fn prune_revisions(&self, project: &str, slide: &str, keep: usize) -> Result<()> {
        self.with(|c| {
            c.execute(
                "DELETE FROM annotation_revision WHERE project = ?1 AND slide = ?2
                 AND revision NOT IN (SELECT revision FROM annotation_revision
                   WHERE project = ?1 AND slide = ?2 ORDER BY revision DESC LIMIT ?3)",
                params![project, slide, keep as i64],
            )
        })?;
        Ok(())
    }

    pub fn revisions(&self, project: &str, slide: &str) -> Result<Vec<RevisionInfo>> {
        self.with(|c| {
            let mut s = c.prepare(
                "SELECT revision, saved_by, saved_at, features, via FROM annotation_revision
                 WHERE project = ?1 AND slide = ?2 ORDER BY revision DESC",
            )?;
            s.query_map(params![project, slide], |r| {
                Ok(RevisionInfo {
                    revision: r.get::<_, i64>(0)? as u64,
                    saved_by: r.get(1)?,
                    saved_at: r.get(2)?,
                    features: r.get::<_, i64>(3)? as usize,
                    via: r.get(4)?,
                })
            })?
            .collect()
        })
    }

    pub fn revision(&self, project: &str, slide: &str, revision: u64) -> Result<Option<String>> {
        self.with(|c| {
            c.query_row(
                "SELECT geojson FROM annotation_revision
                 WHERE project = ?1 AND slide = ?2 AND revision = ?3",
                params![project, slide, revision as i64],
                |r| r.get(0),
            )
            .optional()
        })
    }

    // ---- slide flags ----

    /// A slide's PHI status: its image's, once the slide is linked to one
    /// (`image_db`), else what was recorded for the slide; `unknown` until
    /// someone sets it.
    pub fn phi(&self, project: &str, slide: &str) -> Result<String> {
        Ok(self
            .with(|c| {
                c.query_row(
                    "SELECT COALESCE(
                        (SELECT i.phi FROM image_link l JOIN image i ON i.id = l.image
                          WHERE l.project = ?1 AND l.slide = ?2),
                        (SELECT phi FROM slide_flag WHERE project = ?1 AND slide = ?2))",
                    params![project, slide],
                    |r| r.get::<_, Option<String>>(0),
                )
            })?
            .unwrap_or_else(|| "unknown".to_owned()))
    }

    /// Every PHI status recorded in a project, by slide id. Slides with no
    /// row are `unknown`.
    pub fn phi_states(&self, project: &str) -> Result<std::collections::HashMap<String, PhiFlag>> {
        self.with(|c| {
            let mut out = std::collections::HashMap::new();
            let mut st = c.prepare(
                "SELECT slide, phi, phi_set_by, phi_set_at FROM slide_flag WHERE project = ?1",
            )?;
            for r in st.query_map(params![project], |r| {
                Ok((r.get::<_, String>(0)?, (r.get(1)?, r.get(2)?, r.get(3)?)))
            })? {
                let (k, v) = r?;
                out.insert(k, v);
            }
            let mut st = c.prepare(
                "SELECT l.slide, i.phi, i.phi_set_by, i.phi_set_at
                   FROM image_link l JOIN image i ON i.id = l.image WHERE l.project = ?1",
            )?;
            for r in st.query_map(params![project], |r| {
                Ok((r.get::<_, String>(0)?, (r.get(1)?, r.get(2)?, r.get(3)?)))
            })? {
                let (k, v) = r?;
                out.insert(k, v);
            }
            Ok(out)
        })
    }

    /// Set slides' PHI status, returning each slide's previous state. A
    /// slide linked to an image sets the image's status, which every
    /// project using that image shares.
    pub fn set_phi(
        &self,
        project: &str,
        slides: &[String],
        state: &str,
        by: &str,
    ) -> Result<Vec<String>> {
        let at = now();
        self.with(|c| {
            let tx = c.transaction()?;
            let mut old = Vec::with_capacity(slides.len());
            for s in slides {
                let image: Option<String> = tx
                    .query_row(
                        "SELECT image FROM image_link WHERE project = ?1 AND slide = ?2",
                        params![project, s],
                        |r| r.get(0),
                    )
                    .optional()?;
                if let Some(image) = image {
                    let prev: String =
                        tx.query_row("SELECT phi FROM image WHERE id = ?1", [&image], |r| {
                            r.get(0)
                        })?;
                    old.push(prev);
                    tx.execute(
                        "UPDATE image SET phi = ?2, phi_set_by = ?3, phi_set_at = ?4 WHERE id = ?1",
                        params![image, state, by, at],
                    )?;
                    continue;
                }
                let prev: Option<String> = tx
                    .query_row(
                        "SELECT phi FROM slide_flag WHERE project = ?1 AND slide = ?2",
                        params![project, s],
                        |r| r.get(0),
                    )
                    .optional()?;
                old.push(prev.unwrap_or_else(|| "unknown".to_owned()));
                tx.execute(
                    "INSERT INTO slide_flag (project, slide, phi, phi_set_by, phi_set_at)
                     VALUES (?1, ?2, ?3, ?4, ?5)
                     ON CONFLICT (project, slide) DO UPDATE
                     SET phi = ?3, phi_set_by = ?4, phi_set_at = ?5",
                    params![project, s, state, by, at],
                )?;
            }
            tx.commit()?;
            Ok(old)
        })
    }

    // ---- audit ----

    pub fn audit(
        &self,
        actor: &str,
        action: &str,
        project: Option<&str>,
        target: Option<&str>,
        detail: serde_json::Value,
    ) -> Result<()> {
        self.with(|c| {
            c.execute(
                "INSERT INTO audit (at, actor, action, project, target, detail)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![now(), actor, action, project, target, detail.to_string()],
            )
        })?;
        Ok(())
    }

    /// Entries after `id`, oldest first, for copying the log elsewhere.
    pub fn audit_after(&self, id: i64, limit: usize) -> Result<Vec<AuditEntry>> {
        self.with(|c| {
            c.prepare(
                "SELECT id, at, actor, action, project, target, detail FROM audit
                 WHERE id > ?1 ORDER BY id LIMIT ?2",
            )?
            .query_map(params![id, limit as i64], audit_row)?
            .collect()
        })
    }

    /// Newest first. `project` narrows to one project; `before` pages back.
    pub fn audit_log(
        &self,
        project: Option<&str>,
        before: Option<i64>,
        limit: usize,
    ) -> Result<Vec<AuditEntry>> {
        self.with(|c| {
            let mut s = c.prepare(
                "SELECT id, at, actor, action, project, target, detail FROM audit
                 WHERE (?1 IS NULL OR project = ?1) AND (?2 IS NULL OR id < ?2)
                 ORDER BY id DESC LIMIT ?3",
            )?;
            s.query_map(params![project, before, limit as i64], audit_row)?
                .collect()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audit_log_is_append_only() {
        let d = Db::in_memory().unwrap();
        d.audit("a", "test", None, None, serde_json::json!({}))
            .unwrap();
        let r = d.with(|c| c.execute("DELETE FROM audit", []));
        assert!(r.is_err());
        let r = d.with(|c| c.execute("UPDATE audit SET actor = 'b'", []));
        assert!(r.is_err());
        assert_eq!(d.audit_log(None, None, 10).unwrap().len(), 1);
    }

    #[test]
    fn memberships_and_roles() {
        let d = Db::in_memory().unwrap();
        let u = d.create_user("alice", "Alice", None, false).unwrap();
        let g = d
            .create_group("lab", "", PermissionLevel::ReadAnnotate)
            .unwrap();
        d.set_member(g.id, u.id, GroupRole::Member).unwrap();
        d.set_member(g.id, u.id, GroupRole::Owner).unwrap();
        assert_eq!(d.role(g.id, u.id).unwrap(), Some(GroupRole::Owner));
        assert_eq!(d.memberships(u.id).unwrap()[0].group.name, "lab");
        assert!(d.create_user("alice", "", None, false).is_err());
        assert!(d.create_user("bad login", "", None, false).is_err());
    }
}
