//! The access log: who looked at, searched, downloaded or exported what.
//!
//! The audit table in `server.db` records changes. This records reads, in
//! a database of its own (`access.db` in the data folder), so a busy
//! viewer does not grow the main database and the log can be kept, copied
//! and handed over by itself.
//!
//! **Where it hooks in.** One middleware ([`record`]) around every route,
//! not a call in each handler: [`rule`] says what each route shows, and a
//! route it does not know is logged as `api.read` rather than missed. A
//! test (`tests/access_log.rs`) fails when a new route has no rule.
//!
//! **One entry per opening, not per tile.** The first read of a slide by a
//! sign-in is written; the same sign-in reading the same slide again within
//! `[access_log] repeat_minutes` is not. Exports are written every time.
//!
//! **Tampering.** The table refuses updates and deletes, and each entry
//! holds the SHA-256 of itself and the entry before it, so a changed or
//! missing entry breaks the chain ([`AccessLog::verify`]). Someone who can
//! write the file can rebuild the whole chain or cut off its end, which
//! only a copy kept elsewhere shows: that is what [`AccessLog::ship`] is
//! for.
//!
//! **No patient details.** Entries hold ids, never slide or case names or
//! the words of a search.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use axum::body::Body;
use axum::extract::{MatchedPath, RawPathParams, State};
use axum::http::{Method, Request, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::{Json, RequestExt};
use patina_core::{Action, PatinaError};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::error::ErrorBody;
use crate::error::{ApiError, ApiResult};
use crate::server::{AGENT_HEADER, Caller, Server, St, require_admin};
use crate::sso::Peer;

/// `[access_log]` in the config file.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct AccessLogConfig {
    pub enabled: bool,
    /// Refuse a read (503) when its entry cannot be written, such as on a
    /// full disk. Off: the read goes through and the server's log says so.
    pub required: bool,
    /// The same sign-in reading the same thing again within this many
    /// minutes adds no entry. 0 writes one for every request.
    pub repeat_minutes: u64,
    /// Copy new access and audit entries into this folder as JSON Lines
    /// files, for whatever collects logs here.
    pub export_dir: Option<PathBuf>,
    /// Seconds between copies.
    pub export_secs: u64,
}

impl Default for AccessLogConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            required: false,
            repeat_minutes: 30,
            export_dir: None,
            export_secs: 60,
        }
    }
}

// ---- what each route shows ----

/// What an entry is about: the path parameter that names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Nothing,
    /// A path parameter.
    Param(&'static str),
    /// `?slide=`.
    SlideQuery,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rule {
    Log {
        action: &'static str,
        target: Target,
        /// Write every one, however soon after the last.
        always: bool,
    },
    /// Shows no slide, study or person's data, or is in the audit log.
    Skip,
    /// A route nobody has sorted yet.
    Unknown,
}

const fn log(action: &'static str, target: Target) -> Rule {
    Rule::Log {
        action,
        target,
        always: false,
    }
}

const fn export(target: Target) -> Rule {
    Rule::Log {
        action: "export",
        target,
        always: true,
    }
}

/// What a request to `route` (its template, such as
/// `/api/v1/projects/{p}/slides/{s}/info`) shows.
pub fn rule(method: &Method, route: &str) -> Rule {
    use Target::{Nothing, Param, SlideQuery};
    if *method == Method::POST {
        // Reads that are POSTs only because what is asked for is a body.
        return match route {
            "/api/v1/projects/{p}/slides/query" => log("project.browse", Nothing),
            "/api/v1/projects/{p}/slides/{s}/region" => log("slide.view", Param("s")),
            "/api/v1/viewers/call" => log("viewer.agent", Nothing),
            // Other changes are the audit log's.
            _ => Rule::Skip,
        };
    }
    if !matches!(*method, Method::GET | Method::HEAD) {
        return Rule::Skip;
    }
    if let Some(rest) = route.strip_prefix("/api/v1/projects/{p}/slides/{s}") {
        return match rest {
            "/info" | "/tiles/{level}/{col}/{row}" => log("slide.view", Param("s")),
            "/associated/{name}" => log("slide.label", Param("s")),
            "/thumbnail" => log("project.browse", Nothing),
            ""
            | "/display"
            | "/detections"
            | "/detections/summary"
            | "/annotations"
            | "/annotations/revisions"
            | "/annotations/revisions/{r}"
            | "/notes"
            | "/notes/rev"
            | "/notes/changes"
            | "/views" => log("slide.data", Param("s")),
            _ => Rule::Unknown,
        };
    }
    if let Some(rest) = route.strip_prefix("/api/v1/projects/{p}/dicomweb") {
        // A search names no single study; anything under a series does.
        return match rest {
            "/studies"
            | "/series"
            | "/instances"
            | "/studies/{study}/series"
            | "/studies/{study}/instances"
            | "/studies/{study}/series/{series}/instances" => log("dicom.search", Nothing),
            r if r.starts_with("/studies/{study}") => log("dicom.view", Param("study")),
            _ => Rule::Unknown,
        };
    }
    match route {
        "/api/v1/projects/{p}"
        | "/api/v1/projects/{p}/slides"
        | "/api/v1/projects/{p}/slides/query"
        | "/api/v1/projects/{p}/datasets"
        | "/api/v1/projects/{p}/tags"
        | "/api/v1/projects/{p}/trash"
        | "/api/v1/projects/{p}/phi"
        | "/api/v1/projects/{p}/phi/triage"
        | "/api/v1/projects/{p}/review"
        | "/api/v1/projects/{p}/workflows"
        | "/api/v1/projects/{p}/workflows/{w}"
        | "/api/v1/projects/{p}/findings"
        | "/api/v1/projects/{p}/figures"
        | "/home/thumbnails/{p}/{s}" => log("project.browse", Nothing),
        "/api/v1/projects/{p}/review/sheet" => log("slide.data", SlideQuery),
        "/api/v1/projects/{p}/review/values" => log("slide.identifiers", SlideQuery),
        "/api/v1/projects/{p}/review/export" | "/api/v1/projects/{p}/phi/certificate" => {
            export(Nothing)
        }
        "/api/v1/projects/{p}/figures/{f}" | "/api/v1/projects/{p}/figures/{f}/preview" => {
            log("figure.view", Param("f"))
        }
        "/api/v1/projects/{p}/figures/{f}/export" => export(Param("f")),
        "/api/v1/images/{i}/info"
        | "/api/v1/images/{i}/stats"
        | "/api/v1/images/{i}/tiles/{level}/{col}/{row}" => log("slide.view", Param("i")),
        "/api/v1/images/{i}/associated/{name}" => log("slide.label", Param("i")),
        "/api/v1/studies/{id}/slides/{case}/info"
        | "/api/v1/studies/{id}/slides/{case}/tiles/{level}/{col}/{row}" => {
            log("study.case", Param("case"))
        }
        "/api/v1/studies/{id}/slides/{case}/associated/{name}" => log("slide.label", Param("case")),
        "/api/v1/studies/{id}/reads/{arm}/{case}"
        | "/api/v1/studies/{id}/reads/{arm}/{case}/ai" => log("study.case", Param("case")),
        "/api/v1/studies/{id}"
        | "/api/v1/studies/{id}/worklist"
        | "/api/v1/studies/{id}/progress"
        | "/api/v1/studies/{id}/results" => log("study.browse", Param("id")),
        "/api/v1/studies/{id}/export/{kind}" => export(Param("id")),
        "/api/v1/files" => log("files.browse", Nothing),
        "/api/v1/audit" | "/api/v1/access-log" | "/api/v1/access-log/verify" => {
            log("log.read", Nothing)
        }
        "/home" | "/api/v1/home" | "/api/v1/my-work" => log("home.browse", Nothing),
        // Names of projects and studies, accounts, jobs, settings, public
        // datasets, pages and scripts.
        "/api/v1/projects/{p}/access"
        | "/api/v1/projects"
        | "/api/v1/studies"
        | "/api/v1/users"
        | "/api/v1/groups"
        | "/api/v1/groups/{id}/members"
        | "/api/v1/server"
        | "/api/v1/me"
        | "/api/v1/terms"
        | "/api/v1/jobs"
        | "/api/v1/jobs/{id}"
        | "/api/v1/workers"
        | "/api/v1/worker/jobs/{id}"
        | "/api/v1/viewers"
        | "/api/v1/viewers/connect"
        | "/api/v1/viewers/{v}"
        | "/api/v1/openapi.json"
        | "/api/v1/workflow-templates"
        | "/api/v1/workflow-templates/{t}"
        | "/api/v1/ai-connections" => Rule::Skip,
        r if r.starts_with("/api/v1/catalog")
            || r.starts_with("/api/v1/idc/")
            || r.starts_with("/api/v1/analysis/")
            || r.starts_with("/api/v1/auth/") =>
        {
            Rule::Skip
        }
        r if r.starts_with("/api/v1/") => Rule::Unknown,
        _ => Rule::Skip,
    }
}

// ---- the log ----

/// One read, as written and as exported.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct AccessEntry {
    pub id: i64,
    pub at: String,
    /// The account's login.
    pub actor: String,
    /// Tells one sign-in from another: the start of its token's hash,
    /// which cannot be turned back into the token.
    pub session: String,
    /// The address the request came from.
    pub address: Option<String>,
    /// The program, as it names itself (`User-Agent`).
    pub client: Option<String>,
    /// Whether an AI agent asked, through `/mcp`.
    pub agent: bool,
    /// `slide.view`, `slide.label`, `slide.data`, `slide.identifiers`,
    /// `project.browse`, `dicom.view`, `dicom.search`, `study.case`,
    /// `export` and so on (docs/access-log.md lists them).
    pub action: String,
    pub project: Option<String>,
    /// The id of the slide, study, figure or image.
    pub target: Option<String>,
    /// The id of the image file, which stays the same when several
    /// projects use one slide file.
    pub image: Option<String>,
    #[schema(value_type = Object)]
    pub detail: Value,
    /// SHA-256 over this entry and the hash of the one before it.
    pub hash: String,
}

impl AccessEntry {
    /// The entry as a line of CSV, safe to open in a spreadsheet: a client
    /// chooses its own name, and one starting with `=` would be a formula.
    pub fn csv(&self) -> String {
        let cell = |v: &str| {
            let v = if v.starts_with(['=', '+', '-', '@', '\t', '\r']) {
                format!("'{v}")
            } else {
                v.to_owned()
            };
            if v.contains([',', '"', '\n', '\r']) {
                format!("\"{}\"", v.replace('"', "\"\""))
            } else {
                v
            }
        };
        let o = |v: &Option<String>| cell(v.as_deref().unwrap_or(""));
        [
            self.id.to_string(),
            self.at.clone(),
            cell(&self.actor),
            self.session.clone(),
            o(&self.address),
            o(&self.client),
            self.agent.to_string(),
            self.action.clone(),
            o(&self.project),
            o(&self.target),
            o(&self.image),
            cell(&self.detail.to_string()),
            self.hash.clone(),
        ]
        .join(",")
    }

    fn hash_after(&self, prev: &str) -> String {
        let body = json!([
            prev,
            self.id,
            self.at,
            self.actor,
            self.session,
            self.address,
            self.client,
            self.agent,
            self.action,
            self.project,
            self.target,
            self.image,
            self.detail,
        ]);
        Sha256::digest(body.to_string().as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }
}

/// Which entries to list.
#[derive(Debug, Clone, Default)]
pub struct Filter {
    pub project: Option<String>,
    pub actor: Option<String>,
    pub action: Option<String>,
    /// A slide, study, figure or image id.
    pub target: Option<String>,
    /// At or after, RFC 3339 UTC.
    pub since: Option<String>,
    /// Before.
    pub until: Option<String>,
    /// Entries with a lower id, for paging.
    pub before: Option<i64>,
}

/// What [`AccessLog::verify`] found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, utoipa::ToSchema)]
pub struct Verified {
    pub ok: bool,
    /// Entries checked.
    pub entries: i64,
    /// The first entry that does not follow from the one before it.
    pub broken_at: Option<i64>,
    /// The last entry's hash. Keep it elsewhere: the same log checked later
    /// must still hold it.
    pub last_hash: Option<String>,
}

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

pub struct AccessLog {
    conn: Mutex<Connection>,
    /// Reads written lately: who, from which sign-in, of what.
    recent: moka::sync::Cache<String, ()>,
    config: AccessLogConfig,
}

impl AccessLog {
    /// Open the log in the data folder, creating it if needed.
    pub fn open(dir: &Path, config: &AccessLogConfig) -> patina_core::Result<Self> {
        std::fs::create_dir_all(dir)?;
        let path = dir.join("access.db");
        let conn = Connection::open(&path).map_err(sql)?;
        // Made for this user alone; SQLite gives its side files the same mode.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
        }
        Self::init(conn, config)
    }

    pub fn in_memory(config: &AccessLogConfig) -> patina_core::Result<Self> {
        Self::init(Connection::open_in_memory().map_err(sql)?, config)
    }

    fn init(conn: Connection, config: &AccessLogConfig) -> patina_core::Result<Self> {
        conn.execute_batch(
            "PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL; PRAGMA busy_timeout = 5000;",
        )
        .map_err(sql)?;
        conn.execute_batch(SCHEMA).map_err(sql)?;
        Ok(Self {
            conn: Mutex::new(conn),
            recent: moka::sync::Cache::builder()
                .max_capacity(100_000)
                .time_to_live(Duration::from_secs(config.repeat_minutes.max(1) * 60))
                .build(),
            config: config.clone(),
        })
    }

    pub fn config(&self) -> &AccessLogConfig {
        &self.config
    }

    fn with<T>(
        &self,
        f: impl FnOnce(&mut Connection) -> rusqlite::Result<T>,
    ) -> patina_core::Result<T> {
        let mut c = self
            .conn
            .lock()
            .map_err(|_| PatinaError::Backend("access log: lock poisoned".into()))?;
        f(&mut c).map_err(sql)
    }

    /// Write an entry; its id, time and hash are filled in here.
    pub fn write(&self, mut e: AccessEntry) -> patina_core::Result<AccessEntry> {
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

    /// Write an entry unless the same sign-in read the same thing lately.
    /// Of several requests at once, one writes and the rest wait for it.
    pub fn write_once(&self, e: AccessEntry) -> Result<(), String> {
        let key = repeat_key(&e);
        self.write_once_as(key, e)
    }

    /// [`Self::write_once`], where `key` is the entry's [`repeat_key`] from
    /// before anything was added to it.
    fn write_once_as(&self, key: String, e: AccessEntry) -> Result<(), String> {
        let write = || self.write(e).map(|_| ()).map_err(|e| e.to_string());
        if self.config.repeat_minutes == 0 {
            return write();
        }
        self.recent
            .try_get_with(key, write)
            .map_err(|e| e.to_string())
    }

    /// Whether an entry with this [`repeat_key`] was written lately.
    fn written_lately(&self, key: &str) -> bool {
        self.config.repeat_minutes > 0 && self.recent.contains_key(key)
    }

    /// Matching entries, newest first.
    pub fn list(&self, f: &Filter, limit: usize) -> patina_core::Result<Vec<AccessEntry>> {
        self.with(|c| {
            c.prepare(&format!("{} ORDER BY id DESC LIMIT ?9", select()))?
                .query_map(filter_params!(f, 0, limit as i64), row)?
                .collect()
        })
    }

    /// Call `each` with every matching entry, oldest first.
    pub fn each(
        &self,
        f: &Filter,
        mut each: impl FnMut(&AccessEntry) -> std::io::Result<()>,
    ) -> std::io::Result<()> {
        let mut last = 0;
        loop {
            let page: Vec<AccessEntry> = self
                .with(|c| {
                    c.prepare(&format!("{} ORDER BY id LIMIT ?9", select()))?
                        .query_map(filter_params!(f, last, 5000), row)?
                        .collect()
                })
                .map_err(|e| std::io::Error::other(e.to_string()))?;
            let Some(e) = page.last() else { return Ok(()) };
            last = e.id;
            page.iter().try_for_each(&mut each)?;
        }
    }

    /// Entries after `id`, oldest first.
    fn after(&self, id: i64, limit: usize) -> patina_core::Result<Vec<AccessEntry>> {
        self.with(|c| {
            c.prepare(&format!(
                "SELECT {COLS} FROM access WHERE id > ?1 ORDER BY id LIMIT ?2"
            ))?
            .query_map(params![id, limit as i64], row)?
            .collect()
        })
    }

    /// Check that every entry follows from the one before it.
    pub fn verify(&self) -> patina_core::Result<Verified> {
        let (mut last, mut prev) = (0, String::new());
        loop {
            // A page at a time, so writers are not kept waiting.
            let page = self.after(last, 5000)?;
            if page.is_empty() {
                break;
            }
            for e in page {
                if e.id != last + 1 || e.hash != e.hash_after(&prev) {
                    return Ok(Verified {
                        ok: false,
                        entries: last,
                        broken_at: Some(e.id),
                        last_hash: None,
                    });
                }
                last = e.id;
                prev = e.hash;
            }
        }
        Ok(Verified {
            ok: true,
            entries: last,
            broken_at: None,
            last_hash: (last > 0).then_some(prev),
        })
    }

    fn shipped(&self, log: &str) -> patina_core::Result<i64> {
        self.with(|c| {
            Ok(
                c.query_row("SELECT id FROM shipped WHERE log = ?1", [log], |r| r.get(0))
                    .optional()?
                    .unwrap_or(0),
            )
        })
    }

    fn set_shipped(&self, log: &str, id: i64) -> patina_core::Result<()> {
        self.with(|c| {
            c.execute(
                "INSERT INTO shipped (log, id) VALUES (?1, ?2)
                 ON CONFLICT (log) DO UPDATE SET id = ?2",
                params![log, id],
            )
        })?;
        Ok(())
    }

    /// Copy the entries not yet copied into `dir`, one finished file a
    /// batch: `access-<first id>-<last id>.jsonl`, and `audit-...` for the
    /// log of changes. A file appears whole or not at all and is never
    /// added to, as Snowflake and other loaders expect. After a crash
    /// between writing a file and noting it, a batch may be copied twice:
    /// each line's `id` tells.
    pub fn ship(&self, db: Option<&crate::db::Db>, dir: &Path) -> patina_core::Result<usize> {
        const BATCH: usize = 10_000;
        std::fs::create_dir_all(dir)?;
        let mut files = 0;
        loop {
            let rows = self.after(self.shipped("access")?, BATCH)?;
            let Some(last) = rows.last().map(|e| e.id) else {
                break;
            };
            write_lines(dir, "access", rows[0].id, last, &rows)?;
            self.set_shipped("access", last)?;
            files += 1;
        }
        // The desktop app has no log of changes in a database.
        while let Some(db) = db {
            let rows = crate::sync::wait(db.audit_after(self.shipped("audit")?, BATCH))?;
            let Some(last) = rows.last().map(|e| e.id) else {
                break;
            };
            write_lines(dir, "audit", rows[0].id, last, &rows)?;
            self.set_shipped("audit", last)?;
            files += 1;
        }
        Ok(files)
    }
}

/// Write `rows` to `<dir>/<log>-<first>-<last>.jsonl`, a JSON object a line,
/// each with `log` saying which it came from.
fn write_lines<T: Serialize>(
    dir: &Path,
    log: &str,
    first: i64,
    last: i64,
    rows: &[T],
) -> patina_core::Result<()> {
    use std::io::Write;
    let name = format!("{log}-{first:012}-{last:012}.jsonl");
    // A name collectors looking for *.jsonl pass over until it is whole.
    let tmp = dir.join(format!(".{name}.part"));
    let mut open = std::fs::OpenOptions::new();
    open.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // The folder's group may read it: the collector's account.
        open.mode(0o640);
    }
    let mut out = std::io::BufWriter::new(open.open(&tmp)?);
    for r in rows {
        let mut v = serde_json::to_value(r)
            .map_err(|e| PatinaError::Backend(format!("access log: {e}")))?;
        v["log"] = json!(log);
        writeln!(out, "{v}")?;
    }
    out.into_inner()
        .map_err(std::io::IntoInnerError::into_error)?
        .sync_all()?;
    std::fs::rename(&tmp, dir.join(name))?;
    Ok(())
}

/// Copy new entries to `[access_log] export_dir` for as long as the server
/// runs.
pub(crate) fn start_shipping(st: &Arc<Server>) {
    let Some(log) = st.access.clone() else { return };
    let Some(dir) = log.config.export_dir.clone() else {
        return;
    };
    let every = Duration::from_secs(log.config.export_secs.max(1));
    let st = Arc::downgrade(st);
    // A thread of its own: the routes are built before the runtime starts.
    let started = std::thread::Builder::new()
        .name("access-log-export".into())
        .spawn(move || {
            while let Some(s) = st.upgrade() {
                // Nothing is lost: the next round starts where this one did.
                if let Err(e) = log.ship(Some(&s.db), &dir) {
                    log::error!("copying the access log: {e}");
                }
                drop(s);
                std::thread::sleep(every);
            }
        });
    if let Err(e) = started {
        log::error!("cannot copy the access log to a folder: {e}");
    }
}

/// What makes two reads the same one: who, how and what.
fn repeat_key(e: &AccessEntry) -> String {
    json!([
        e.session, e.address, e.agent, e.action, e.project, e.target, e.detail
    ])
    .to_string()
}

// ---- the middleware ----

/// Filled in by [`Caller`] once it knows who is asking, so the token is
/// looked up once a request.
#[derive(Clone, Default)]
pub(crate) struct Who(Arc<OnceLock<(String, String)>>);

impl Who {
    pub(crate) fn set(&self, login: &str, token_hash: &str) {
        let _ = self.0.set((login.to_owned(), token_hash.to_owned()));
    }
}

/// Middleware: write an entry for a successful read before its answer goes
/// out. With `required`, a read whose entry cannot be written is refused.
pub(crate) async fn record(
    State(st): State<Arc<Server>>,
    mut req: Request<Body>,
    next: Next,
) -> Response {
    let Some(log) = st.access.clone() else {
        return next.run(req).await;
    };
    let route = req
        .extensions()
        .get::<MatchedPath>()
        .map(|m| m.as_str().to_owned());
    let (action, target, always) = match route.as_deref().map(|r| rule(req.method(), r)) {
        Some(Rule::Log {
            action,
            target,
            always,
        }) => (action, target, always),
        Some(Rule::Unknown) => ("api.read", Target::Nothing, false),
        Some(Rule::Skip) | None => return next.run(req).await,
    };
    let params: Vec<(String, String)> = match req.extract_parts::<RawPathParams>().await {
        Ok(p) => p
            .iter()
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .collect(),
        Err(_) => Vec::new(),
    };
    let param = |k: &str| params.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
    let peer = req.extract_parts::<Peer>().await.ok().and_then(|p| p.0);
    let mut detail = serde_json::Map::new();
    for k in ["name", "kind", "id"] {
        if target != Target::Param(k)
            && let Some(v) = param(k)
        {
            // The reader study of a case; a label or macro; an export's kind.
            detail.insert(if k == "id" { "study" } else { k }.into(), json!(v));
        }
    }
    if let Some(ai) = req.extensions().get::<crate::agents::Ai>() {
        detail.insert("ai".into(), json!(ai.0));
    }
    if action == "api.read" {
        detail.insert("route".into(), json!(route));
    }
    let entry = AccessEntry {
        address: peer.map(|p| p.ip().to_canonical().to_string()),
        client: client(req.headers()),
        agent: req.headers().contains_key(AGENT_HEADER),
        action: action.to_owned(),
        project: param("p"),
        target: match target {
            Target::Nothing => None,
            Target::Param(k) => param(k),
            Target::SlideQuery => query_param(req.uri().query().unwrap_or(""), "slide"),
        },
        detail: Value::Object(detail),
        ..AccessEntry::default()
    };
    let by_image = route.as_deref().is_some_and(|r| r.contains("/images/{i}"));
    let token = crate::server::request_token_hash(req.headers(), req.uri().path());
    let who = Who::default();
    req.extensions_mut().insert(who.clone());

    let resp = next.run(req).await;
    if !resp.status().is_success() && resp.status() != StatusCode::NOT_MODIFIED {
        return resp;
    }
    // Pages that read the session cookie themselves do not go through
    // `Caller`. Nobody signed in: a public image, which anyone may see.
    let who = match (who.0.get().cloned(), token) {
        (None, Some(hash)) => match st.db.user_for_token(&hash).await {
            Ok(Some(user)) => Some((user.login, hash)),
            _ => None,
        },
        (who, _) => who,
    };
    let Some((login, hash)) = who else {
        return resp;
    };
    let entry = AccessEntry {
        actor: login,
        session: hash.chars().take(16).collect(),
        ..entry
    };
    // Adds what costs a lookup, only when an entry is to be written.
    let complete = async |e: &mut AccessEntry| {
        if by_image {
            e.image = e.target.clone();
            // The project, when only one uses the file.
            if let Some(i) = &e.image
                && let Ok(mut users) = st.db.image_users(i).await
            {
                users.dedup_by(|a, b| a.0 == b.0);
                if let [(p, s)] = users.as_slice() {
                    e.project = Some(p.clone());
                    e.target = Some(s.clone());
                }
            }
        } else if let (true, Some(p), Some(s)) =
            (e.action.starts_with("slide."), &e.project, &e.target)
        {
            e.image = st.db.image_of(p, s).await.ok().flatten();
        }
    };
    let written = if always {
        log.write(entry).map(|_| ()).map_err(|e| e.to_string())
    } else {
        let key = repeat_key(&entry);
        if log.written_lately(&key) {
            return resp;
        }
        let mut entry = entry;
        complete(&mut entry).await;
        log.write_once_as(key, entry)
    };
    match written {
        Ok(()) => resp,
        Err(e) => {
            log::error!("{e}");
            if log.config.required {
                ApiError::new(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "the server cannot write its access log, so it shows nothing until that is fixed; tell its administrator",
                )
                .into_response()
            } else {
                resp
            }
        }
    }
}

/// The program, as it names itself.
pub(crate) fn client(h: &axum::http::HeaderMap) -> Option<String> {
    h.get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .map(|v| v.chars().take(200).collect())
}

/// A query parameter, percent-decoded.
fn query_param(query: &str, name: &str) -> Option<String> {
    openidconnect::url::form_urlencoded::parse(query.as_bytes())
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.into_owned())
}

// ---- reading it ----

#[derive(Deserialize)]
pub(crate) struct AccessQuery {
    #[serde(default)]
    project: Option<String>,
    #[serde(default)]
    actor: Option<String>,
    #[serde(default)]
    action: Option<String>,
    #[serde(default)]
    target: Option<String>,
    #[serde(default)]
    since: Option<String>,
    #[serde(default)]
    until: Option<String>,
    #[serde(default)]
    before: Option<i64>,
    #[serde(default)]
    limit: Option<usize>,
}

/// A date or time as the log writes times, so they compare as text.
pub(crate) fn time(s: &str) -> Result<String, String> {
    patina_core::time::parse_time(s)
        .map(patina_core::time::rfc3339)
        .ok_or_else(|| {
            format!("{s:?} is not a date or time such as 2026-12-31 or 2026-12-31T08:00:00Z")
        })
}

fn log_of(st: &Server) -> ApiResult<Arc<AccessLog>> {
    st.access.clone().ok_or_else(|| {
        ApiError::not_found("this server keeps no access log ([access_log] enabled)")
    })
}

#[utoipa::path(
    get,
    path = "/api/v1/access-log",
    tag = "audit",
    summary = "Who looked at, searched, downloaded or exported what, newest first: all of it for administrators, a project's for its owners",
    params(("project" = Option<String>, Query, description = "Only this project"), ("actor" = Option<String>, Query, description = "Only this login"), ("action" = Option<String>, Query, description = "Only this action, such as slide.view or export"), ("target" = Option<String>, Query, description = "Only this slide, study, figure or image id"), ("since" = Option<String>, Query, description = "At or after this date or time (UTC)"), ("until" = Option<String>, Query, description = "Before this date or time (UTC)"), ("before" = Option<i64>, Query, description = "Entries before this id, for paging"), ("limit" = Option<usize>, Query, description = "At most this many (default 200, at most 1000)")),
    responses((status = 200, body = Vec<AccessEntry>), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "No access log is kept", body = ErrorBody))
)]
pub(crate) async fn list(
    State(st): St,
    c: Caller,
    axum::extract::Query(q): axum::extract::Query<AccessQuery>,
) -> ApiResult<Json<Vec<AccessEntry>>> {
    match &q.project {
        Some(p) => {
            let (_, access, _) = st.visible(&c.user, p).await?;
            access.check(Action::Manage).map_err(ApiError::forbidden)?;
        }
        None => require_admin(&c.user)?,
    }
    let when = |t: Option<String>| t.map(|t| time(&t)).transpose().map_err(ApiError::bad);
    let f = Filter {
        project: q.project,
        actor: q.actor,
        action: q.action,
        target: q.target,
        since: when(q.since)?,
        until: when(q.until)?,
        before: q.before,
    };
    let limit = q.limit.unwrap_or(200).min(1000);
    Ok(Json(log_of(&st)?.list(&f, limit)?))
}

#[utoipa::path(
    get,
    path = "/api/v1/access-log/verify",
    tag = "audit",
    summary = "Check that no entry of the access log was changed or taken out (administrators)",
    responses((status = 200, body = Verified), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not an administrator", body = ErrorBody), (status = 404, description = "No access log is kept", body = ErrorBody))
)]
pub(crate) async fn verify(State(st): St, c: Caller) -> ApiResult<Json<Verified>> {
    require_admin(&c.user)?;
    let log = log_of(&st)?;
    let v = tokio::task::spawn_blocking(move || log.verify())
        .await
        .map_err(ApiError::internal)??;
    Ok(Json(v))
}

pub(crate) fn routes() -> axum::Router<Arc<Server>> {
    use axum::routing::get;
    axum::Router::new()
        .route("/api/v1/access-log", get(list))
        .route("/api/v1/access-log/verify", get(verify))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(actor: &str) -> AccessEntry {
        AccessEntry {
            actor: actor.into(),
            action: "slide.view".into(),
            target: Some("s1".into()),
            detail: json!({}),
            ..AccessEntry::default()
        }
    }

    #[test]
    fn a_changed_or_missing_entry_breaks_the_chain() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = AccessLogConfig::default();
        let log = AccessLog::open(dir.path(), &cfg).unwrap();
        for a in ["alice", "bob", "carol"] {
            log.write(entry(a)).unwrap();
        }
        let v = log.verify().unwrap();
        assert!(v.ok && v.entries == 3 && v.last_hash.is_some());

        // The triggers refuse both.
        let other = Connection::open(dir.path().join("access.db")).unwrap();
        assert!(other.execute("DELETE FROM access", []).is_err());
        assert!(other.execute("UPDATE access SET actor = 'x'", []).is_err());

        // Someone with the file drops them first.
        other
            .execute_batch(
                "DROP TRIGGER access_no_update; UPDATE access SET actor = 'x' WHERE id = 2;",
            )
            .unwrap();
        let v = log.verify().unwrap();
        assert_eq!((v.ok, v.broken_at), (false, Some(2)));
        other
            .execute_batch(
                "UPDATE access SET actor = 'bob' WHERE id = 2;
                 DROP TRIGGER access_no_delete; DELETE FROM access WHERE id = 2;",
            )
            .unwrap();
        assert_eq!(log.verify().unwrap().broken_at, Some(3));
    }

    #[test]
    fn repeats_are_written_once_and_a_failed_write_is_tried_again() {
        let log = AccessLog::in_memory(&AccessLogConfig::default()).unwrap();
        for _ in 0..5 {
            log.write_once(entry("alice")).unwrap();
        }
        assert_eq!(log.list(&Filter::default(), 10).unwrap().len(), 1);
        let mut e = entry("alice");
        e.target = Some("s2".into());
        log.with(|c| c.execute_batch("ALTER TABLE access RENAME TO gone"))
            .unwrap();
        assert!(log.write_once(e.clone()).is_err());
        log.with(|c| c.execute_batch("ALTER TABLE gone RENAME TO access"))
            .unwrap();
        log.write_once(e).unwrap();
        assert_eq!(log.list(&Filter::default(), 10).unwrap().len(), 2);
    }

    #[test]
    fn copies_come_as_whole_files_and_go_on_where_they_stopped() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::Db::in_memory().unwrap();
        crate::sync::wait(db.audit("alice", "login", None, None, json!({}))).unwrap();
        let log = AccessLog::in_memory(&AccessLogConfig::default()).unwrap();
        log.write(entry("alice")).unwrap();
        log.write(entry("bob")).unwrap();
        assert_eq!(log.ship(Some(&db), dir.path()).unwrap(), 2);
        assert_eq!(log.ship(Some(&db), dir.path()).unwrap(), 0);
        log.write(entry("carol")).unwrap();
        assert_eq!(log.ship(Some(&db), dir.path()).unwrap(), 1);
        let mut names: Vec<String> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|f| f.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        assert_eq!(
            names,
            [
                "access-000000000001-000000000002.jsonl",
                "access-000000000003-000000000003.jsonl",
                "audit-000000000001-000000000001.jsonl"
            ]
        );
        let text = std::fs::read_to_string(dir.path().join(&names[0])).unwrap();
        let first: Value = serde_json::from_str(text.lines().next().unwrap()).unwrap();
        assert_eq!(first["actor"], "alice");
        assert_eq!(first["log"], "access");
        assert_eq!(text.lines().count(), 2);
    }
}
