//! Local Patina stores: the slide library and project files.
//!
//! One SQLite file holds one or more projects, organised like OMERO:
//! project > dataset > slide, with tags, key-value metadata with a source,
//! display settings and annotations per slide. Slide files stay where they
//! are and are never moved, changed or deleted.
//!
//! There are two kinds of file:
//!
//! - **The library** (`library.db` in Patina's settings folder): every slide
//!   the person has opened or added, wherever it lives, and every project as
//!   a collection of those slides. A slide is one record however many
//!   projects hold it, so its tags, metadata, annotations and display
//!   settings are the same in each. The pseudo-project [`LIBRARY_ID`] is
//!   every slide; in it, the projects show where a project's datasets do.
//! - **A project file** (`NAME.patina`): one project, standalone, to share
//!   or back up. Paths inside the file's folder are stored relative to it,
//!   so the project and its slides can move together. The library imports
//!   and exports these ([`LocalStore::import_file`],
//!   [`LocalStore::export_project`]); the server keeps one per project.
//!
//! [`LocalStore`] is the [`ProjectStore`] for either kind. The server
//! implements the same trait, so the app treats them alike.
//!
//! [`qupath`] imports a QuPath `project.qpproj`.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use patina_core::clinical::Table;
use patina_core::phi_standing::PhiStanding;
use patina_core::project::{
    AnnotationSet, CheckPoints, Dataset, DatasetId, Details, DisplaySettings, KeyValue, NewSlide,
    ProjectId, ProjectInfo, ProjectStore, RegistrationId, RegistrationRecord, Restored, Slide,
    SlideId, SlideQuery, SlideRef, SlideUpdate, Tag, TrashEntry,
};
use patina_core::scans::ScanSet;
use patina_core::setup::{PhiStatus, phi_after_check, phi_by_hand};
use patina_core::{PatinaError, Result};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use serde_json::{Value, json};

mod detections;
pub mod qupath;
mod transfer;
mod trash;

pub use transfer::{ExportReport, ImportReport};

/// The file extension of a Patina project.
pub const EXTENSION: &str = "patina";

/// The library's file name in Patina's settings folder.
pub const LIBRARY_FILE: &str = "library.db";

/// The id of the pseudo-project that is the whole library.
pub const LIBRARY_ID: &str = "library";

/// Bumped when the schema changes; [`LocalStore::open`] migrates older files.
/// Version 1 held exactly one project; version 2 holds any number, with
/// slides shared between them.
pub const SCHEMA_VERSION: i64 = 2;

const SCHEMA: &str = r#"
CREATE TABLE store_meta (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
CREATE TABLE project (
    id INTEGER PRIMARY KEY,
    uuid TEXT NOT NULL UNIQUE,
    name TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    schema_version INTEGER NOT NULL,
    opened_at TEXT,
    created_by TEXT NOT NULL, created_at TEXT NOT NULL, updated_at TEXT NOT NULL
);
CREATE TABLE dataset (
    id INTEGER PRIMARY KEY,
    project_id INTEGER NOT NULL REFERENCES project(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    sort_order INTEGER NOT NULL DEFAULT 0,
    created_by TEXT NOT NULL, created_at TEXT NOT NULL, updated_at TEXT NOT NULL
);
CREATE TABLE slide (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    reader TEXT,
    series INTEGER,
    pixel_size_x REAL, pixel_size_y REAL,
    file_pixel_size_x REAL, file_pixel_size_y REAL,
    pixel_size_overridden INTEGER NOT NULL DEFAULT 0,
    thumbnail BLOB,
    annotation_counts TEXT NOT NULL DEFAULT '{}',
    created_by TEXT NOT NULL, created_at TEXT NOT NULL, updated_at TEXT NOT NULL
);
CREATE TABLE slide_file (
    id INTEGER PRIMARY KEY,
    slide_id INTEGER NOT NULL REFERENCES slide(id) ON DELETE CASCADE,
    path TEXT NOT NULL,
    is_relative INTEGER NOT NULL DEFAULT 0,
    role TEXT NOT NULL DEFAULT 'main',
    created_by TEXT NOT NULL, created_at TEXT NOT NULL, updated_at TEXT NOT NULL
);
CREATE TABLE project_slide (
    project_id INTEGER NOT NULL REFERENCES project(id) ON DELETE CASCADE,
    slide_id INTEGER NOT NULL REFERENCES slide(id) ON DELETE CASCADE,
    created_by TEXT NOT NULL, created_at TEXT NOT NULL, updated_at TEXT NOT NULL,
    PRIMARY KEY (project_id, slide_id)
);
CREATE TABLE dataset_slide (
    dataset_id INTEGER NOT NULL REFERENCES dataset(id) ON DELETE CASCADE,
    slide_id INTEGER NOT NULL REFERENCES slide(id) ON DELETE CASCADE,
    created_by TEXT NOT NULL, created_at TEXT NOT NULL, updated_at TEXT NOT NULL,
    PRIMARY KEY (dataset_id, slide_id)
);
CREATE TABLE tag (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL UNIQUE COLLATE NOCASE,
    description TEXT NOT NULL DEFAULT '',
    colour TEXT,
    created_by TEXT NOT NULL, created_at TEXT NOT NULL, updated_at TEXT NOT NULL
);
CREATE TABLE slide_tag (
    slide_id INTEGER NOT NULL REFERENCES slide(id) ON DELETE CASCADE,
    tag_id INTEGER NOT NULL REFERENCES tag(id) ON DELETE CASCADE,
    created_by TEXT NOT NULL, created_at TEXT NOT NULL, updated_at TEXT NOT NULL,
    PRIMARY KEY (slide_id, tag_id)
);
CREATE TABLE slide_kv (
    id INTEGER PRIMARY KEY,
    slide_id INTEGER NOT NULL REFERENCES slide(id) ON DELETE CASCADE,
    source TEXT NOT NULL,
    position INTEGER NOT NULL,
    key TEXT NOT NULL,
    value TEXT NOT NULL,
    created_by TEXT NOT NULL, created_at TEXT NOT NULL, updated_at TEXT NOT NULL,
    UNIQUE (slide_id, source, key)
);
CREATE TABLE channel_name (
    slide_id INTEGER NOT NULL REFERENCES slide(id) ON DELETE CASCADE,
    idx INTEGER NOT NULL,
    name TEXT NOT NULL,
    PRIMARY KEY (slide_id, idx)
);
CREATE TABLE display_settings (
    slide_id INTEGER PRIMARY KEY REFERENCES slide(id) ON DELETE CASCADE,
    json TEXT NOT NULL,
    created_by TEXT NOT NULL, created_at TEXT NOT NULL, updated_at TEXT NOT NULL
);
CREATE TABLE annotation_set (
    slide_id INTEGER PRIMARY KEY REFERENCES slide(id) ON DELETE CASCADE,
    revision INTEGER NOT NULL,
    geojson TEXT NOT NULL,
    created_by TEXT NOT NULL, created_at TEXT NOT NULL, updated_at TEXT NOT NULL
);
CREATE TABLE path_class (
    name TEXT PRIMARY KEY,
    colour TEXT NOT NULL,
    created_by TEXT NOT NULL, created_at TEXT NOT NULL, updated_at TEXT NOT NULL
);
CREATE TABLE trash (
    id INTEGER PRIMARY KEY,
    kind TEXT NOT NULL,
    name TEXT NOT NULL,
    payload TEXT NOT NULL,
    deleted_by TEXT NOT NULL,
    deleted_at TEXT NOT NULL,
    project_id INTEGER
);
CREATE INDEX slide_kv_key ON slide_kv(key);
CREATE INDEX dataset_slide_slide ON dataset_slide(slide_id);
CREATE INDEX slide_tag_tag ON slide_tag(tag_id);
CREATE INDEX project_slide_slide ON project_slide(slide_id);
CREATE INDEX slide_file_path ON slide_file(path);
CREATE INDEX dataset_project ON dataset(project_id);
PRAGMA user_version = 2;
"#;

/// Version 1 (one project per file) to version 2. Run with foreign keys
/// off, as SQLite needs for rebuilding a table.
const MIGRATE_1_2: &str = r#"
BEGIN;
CREATE TABLE project_v2 (
    id INTEGER PRIMARY KEY,
    uuid TEXT NOT NULL UNIQUE,
    name TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    schema_version INTEGER NOT NULL,
    opened_at TEXT,
    created_by TEXT NOT NULL, created_at TEXT NOT NULL, updated_at TEXT NOT NULL
);
INSERT INTO project_v2 (id, uuid, name, description, schema_version, created_by, created_at, updated_at)
    SELECT id, uuid, name, description, 2, created_by, created_at, updated_at FROM project;
DROP TABLE project;
ALTER TABLE project_v2 RENAME TO project;
ALTER TABLE dataset ADD COLUMN project_id INTEGER NOT NULL DEFAULT 1
    REFERENCES project(id) ON DELETE CASCADE;
CREATE TABLE project_slide (
    project_id INTEGER NOT NULL REFERENCES project(id) ON DELETE CASCADE,
    slide_id INTEGER NOT NULL REFERENCES slide(id) ON DELETE CASCADE,
    created_by TEXT NOT NULL, created_at TEXT NOT NULL, updated_at TEXT NOT NULL,
    PRIMARY KEY (project_id, slide_id)
);
INSERT INTO project_slide (project_id, slide_id, created_by, created_at, updated_at)
    SELECT 1, id, created_by, created_at, updated_at FROM slide;
ALTER TABLE trash ADD COLUMN project_id INTEGER;
UPDATE trash SET project_id = 1;
CREATE TABLE store_meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
INSERT INTO store_meta (key, value) VALUES ('kind', 'project');
CREATE INDEX project_slide_slide ON project_slide(slide_id);
CREATE INDEX slide_file_path ON slide_file(path);
CREATE INDEX dataset_project ON dataset(project_id);
PRAGMA user_version = 2;
COMMIT;
"#;

fn db(e: rusqlite::Error) -> PatinaError {
    PatinaError::Backend(format!("project database: {e}"))
}

fn parse_id(id: &str, what: &str) -> Result<i64> {
    id.parse()
        .map_err(|_| PatinaError::NotFound(format!("{what} {id}")))
}

/// A saved note set's counts, as stored beside it.
fn tally_of(json: &str) -> String {
    let t = serde_json::from_str::<patina_core::notes::NoteSet>(json)
        .map(|n| n.tally())
        .unwrap_or_default();
    serde_json::to_string(&t).expect("tally serialises")
}

fn now() -> String {
    patina_core::time::now_rfc3339().unwrap_or_default()
}

/// What a call reaches: the whole library, or one project (by row id).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Within {
    Library,
    Project(i64),
}

impl Within {
    /// SQL that is true for the slides (column `col`) this reaches.
    fn slides(self, col: &str) -> String {
        match self {
            Within::Library => "1".into(),
            Within::Project(p) => {
                format!("{col} IN (SELECT slide_id FROM project_slide WHERE project_id = {p})")
            }
        }
    }

    /// The same for one slide, by row id (a value or `?1`). Looks up one row
    /// where [`Within::slides`] lists the whole project first, which made
    /// every call about one slide slower as its project grew.
    fn slide(self, id: impl std::fmt::Display) -> String {
        match self {
            Within::Library => "1".into(),
            Within::Project(p) => format!(
                "EXISTS (SELECT 1 FROM project_slide WHERE project_id = {p} AND slide_id = {id})"
            ),
        }
    }

    fn project(self) -> Option<i64> {
        match self {
            Within::Library => None,
            Within::Project(p) => Some(p),
        }
    }
}

/// A project as the library lists it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ProjectSummary {
    pub id: String,
    pub name: String,
    pub description: String,
    pub slides: usize,
    pub datasets: usize,
    /// When it was last opened in the app, if ever.
    pub opened_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// Finds one slide's files without reading every slide's; added to files
/// made before it when they are opened.
const FILES_BY_SLIDE: &str = "CREATE INDEX IF NOT EXISTS slide_file_slide ON slide_file(slide_id)";

/// A library or project file, open for one person ([`Self::acting_as`]
/// opens it for another).
pub struct LocalStore {
    conn: Arc<Mutex<Connection>>,
    /// The file, or `None` for a store in memory (tests).
    path: Option<PathBuf>,
    /// The folder relative paths are resolved against: a project file's
    /// folder. The library stores every path whole.
    base: Option<PathBuf>,
    /// True for the library.
    library: bool,
    /// The first project's id, or [`LIBRARY_ID`].
    default_id: String,
    /// Who `created_by` names: the person's login, `agent` or `script`.
    actor: Mutex<String>,
}

impl LocalStore {
    /// Create a new project file with one project. Fails if `path` exists.
    pub fn create(path: impl AsRef<Path>, name: &str, user: &str) -> Result<Self> {
        Self::create_with_id(path, name, user, &new_uuid())
    }

    /// [`Self::create`] with the project's id chosen by the caller, so that
    /// a project made again from the same recipe keeps its links.
    pub fn create_with_id(
        path: impl AsRef<Path>,
        name: &str,
        user: &str,
        id: &str,
    ) -> Result<Self> {
        if !is_project_id(id) {
            return Err(PatinaError::Backend(format!(
                "{id:?} is not a project id: use a lower-case UUID"
            )));
        }
        let path = path.as_ref();
        if path.exists() {
            return Err(PatinaError::Backend(format!(
                "{} already exists",
                path.display()
            )));
        }
        let conn = Connection::open(path).map_err(db)?;
        let mut s = Self::init(conn, Some(path.to_path_buf()), false, user)?;
        let info = s.create_project_as(id, name, "")?;
        s.default_id = info.id;
        Ok(s)
    }

    /// Open an existing project file (or the library), migrating a file from
    /// an older Patina.
    pub fn open(path: impl AsRef<Path>, user: &str) -> Result<Self> {
        let path = path.as_ref();
        if !path.is_file() {
            return Err(PatinaError::NotFound(path.display().to_string()));
        }
        let conn = Connection::open(path).map_err(db)?;
        Self::from_connection(conn, Some(path.to_path_buf()), user).map_err(|e| match e {
            PatinaError::Backend(m) => PatinaError::Backend(format!("{}: {m}", path.display())),
            e => e,
        })
    }

    /// Open the library at `path`, creating it if it is not there yet.
    pub fn open_library(path: impl AsRef<Path>, user: &str) -> Result<Self> {
        let path = path.as_ref();
        if path.is_file() {
            let s = Self::open(path, user)?;
            if !s.library {
                return Err(PatinaError::Backend(format!(
                    "{} is a project file, not a library",
                    path.display()
                )));
            }
            return Ok(s);
        }
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)
                .map_err(|e| PatinaError::Backend(format!("{}: {e}", dir.display())))?;
        }
        let conn = Connection::open(path).map_err(db)?;
        Self::init(conn, Some(path.to_path_buf()), true, user)
    }

    /// A project that lives only in memory, for tests and scratch work.
    pub fn in_memory(name: &str, user: &str) -> Result<Self> {
        let conn = Connection::open_in_memory().map_err(db)?;
        let mut s = Self::init(conn, None, false, user)?;
        let info = s.create_project(name, "")?;
        s.default_id = info.id;
        Ok(s)
    }

    /// A library that lives only in memory, for tests.
    pub fn library_in_memory(user: &str) -> Result<Self> {
        let conn = Connection::open_in_memory().map_err(db)?;
        Self::init(conn, None, true, user)
    }

    /// A store over an open connection: check the schema and migrate it.
    fn from_connection(conn: Connection, path: Option<PathBuf>, user: &str) -> Result<Self> {
        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .map_err(db)?;
        let version = if version > 0 {
            version
        } else {
            conn.query_row("SELECT schema_version FROM project LIMIT 1", [], |r| {
                r.get(0)
            })
            .map_err(|e| PatinaError::Backend(format!("not a Patina project: {e}")))?
        };
        if version > SCHEMA_VERSION {
            return Err(PatinaError::Unsupported(format!(
                "made by a newer Patina (schema {version})"
            )));
        }
        if version < 2 {
            conn.execute_batch("PRAGMA foreign_keys = OFF;")
                .map_err(db)?;
            conn.execute_batch(MIGRATE_1_2).map_err(|e| {
                let _ = conn.execute_batch("ROLLBACK;");
                db(e)
            })?;
        }
        Self::setup(&conn)?;
        conn.execute_batch(FILES_BY_SLIDE).map_err(db)?;
        let kind: String = conn
            .query_row("SELECT value FROM store_meta WHERE key = 'kind'", [], |r| {
                r.get(0)
            })
            .optional()
            .map_err(db)?
            .unwrap_or_else(|| "project".into());
        let library = kind == "library";
        let default_id = if library {
            LIBRARY_ID.to_owned()
        } else {
            conn.query_row("SELECT uuid FROM project ORDER BY id LIMIT 1", [], |r| {
                r.get(0)
            })
            .optional()
            .map_err(db)?
            .unwrap_or_default()
        };
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
            base: if library {
                None
            } else {
                path.as_deref()
                    .and_then(Path::parent)
                    .map(Path::to_path_buf)
            },
            path,
            library,
            default_id,
            actor: Mutex::new(user.to_owned()),
        })
    }

    fn setup(conn: &Connection) -> Result<()> {
        conn.execute_batch(
            // The limit gives back the room a large set of detections took
            // in the journal, which would stay until the file is closed.
            "PRAGMA foreign_keys = ON; PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL;
             PRAGMA journal_size_limit = 67108864;",
        )
        .map_err(db)?;
        // Phase 4. Added with IF NOT EXISTS so Phase 3 projects open
        // unchanged and older apps ignore the table.
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS detection_set (
                slide_id INTEGER PRIMARY KEY REFERENCES slide(id) ON DELETE CASCADE,
                data BLOB NOT NULL,
                created_by TEXT NOT NULL, created_at TEXT NOT NULL, updated_at TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS detection_part (
                slide_id INTEGER NOT NULL REFERENCES detection_set(slide_id) ON DELETE CASCADE,
                part INTEGER NOT NULL,
                data BLOB NOT NULL,
                PRIMARY KEY (slide_id, part)
            );
            CREATE TABLE IF NOT EXISTS prediction_layer (
                slide_id INTEGER NOT NULL REFERENCES slide(id) ON DELETE CASCADE,
                layer_id TEXT NOT NULL,
                summary TEXT NOT NULL,
                data BLOB NOT NULL,
                created_by TEXT NOT NULL, created_at TEXT NOT NULL, updated_at TEXT NOT NULL,
                PRIMARY KEY (slide_id, layer_id)
            );
            CREATE TABLE IF NOT EXISTS gene_set (
                slide_id INTEGER PRIMARY KEY REFERENCES detection_set(slide_id) ON DELETE CASCADE,
                fingerprint TEXT NOT NULL,
                data BLOB NOT NULL
            );
            CREATE TABLE IF NOT EXISTS gene_part (
                slide_id INTEGER NOT NULL REFERENCES gene_set(slide_id) ON DELETE CASCADE,
                part INTEGER NOT NULL,
                data BLOB NOT NULL,
                PRIMARY KEY (slide_id, part)
            );
            CREATE TABLE IF NOT EXISTS registration (
                id INTEGER PRIMARY KEY,
                fixed_id INTEGER NOT NULL REFERENCES slide(id) ON DELETE CASCADE,
                moving_id INTEGER NOT NULL REFERENCES slide(id) ON DELETE CASCADE,
                method TEXT NOT NULL,
                json TEXT NOT NULL,
                revision INTEGER NOT NULL,
                created_by TEXT NOT NULL, created_at TEXT NOT NULL, updated_at TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS check_points (
                fixed_id INTEGER NOT NULL REFERENCES slide(id) ON DELETE CASCADE,
                moving_id INTEGER NOT NULL REFERENCES slide(id) ON DELETE CASCADE,
                json TEXT NOT NULL,
                updated_by TEXT NOT NULL, updated_at TEXT NOT NULL,
                PRIMARY KEY (fixed_id, moving_id)
            );
            CREATE TABLE IF NOT EXISTS slide_phi (
                slide_id INTEGER PRIMARY KEY REFERENCES slide(id) ON DELETE CASCADE,
                state TEXT NOT NULL,
                reason TEXT NOT NULL DEFAULT '',
                set_by TEXT NOT NULL, set_at TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS note_set (
                slide_id INTEGER PRIMARY KEY REFERENCES slide(id) ON DELETE CASCADE,
                json TEXT NOT NULL,
                created_by TEXT NOT NULL, created_at TEXT NOT NULL, updated_at TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS clinical_table (
                seq INTEGER PRIMARY KEY,
                project_id INTEGER NOT NULL REFERENCES project(id) ON DELETE CASCADE,
                id TEXT NOT NULL,
                json TEXT NOT NULL,
                UNIQUE (project_id, id)
            );
            CREATE TABLE IF NOT EXISTS scan_set (
                seq INTEGER PRIMARY KEY,
                project_id INTEGER NOT NULL REFERENCES project(id) ON DELETE CASCADE,
                id TEXT NOT NULL,
                json TEXT NOT NULL,
                UNIQUE (project_id, id)
            );
            CREATE TABLE IF NOT EXISTS workflow_run (
                id TEXT PRIMARY KEY,
                project TEXT NOT NULL,
                json TEXT NOT NULL
            );",
        )
        .map_err(db)?;
        conn.execute_batch(trash::TRASH_PARTS).map_err(db)?;
        // Agent notes counts (Phase 15, N5), for slide lists: added to
        // note_set tables made before them, filled on the next save.
        let has_tally: bool = conn
            .query_row(
                "SELECT COUNT(*) FROM pragma_table_info('note_set') WHERE name = 'tally'",
                [],
                |r| r.get::<_, i64>(0),
            )
            .map_err(db)?
            > 0;
        if !has_tally {
            conn.execute_batch("ALTER TABLE note_set ADD COLUMN tally TEXT")
                .map_err(db)?;
        }
        Ok(())
    }

    /// Write slides' PHI status (the rules are the callers').
    /// Where de-identified copies go: a `deidentified` folder beside the
    /// library or project file (the temp folder for a store in memory).
    fn copies_dir(&self) -> PathBuf {
        self.path.as_deref().and_then(Path::parent).map_or_else(
            || std::env::temp_dir().join("patina-deidentified"),
            |d| d.join("deidentified"),
        )
    }

    fn write_phi(&self, ids: &[i64], state: &str, reason: &str, by: &str) -> Result<()> {
        let t = now();
        self.with(|c| {
            let mut st = c.prepare(
                "INSERT INTO slide_phi (slide_id, state, reason, set_by, set_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT (slide_id) DO UPDATE SET state = ?2, reason = ?3, set_by = ?4, set_at = ?5",
            )?;
            for id in ids {
                st.execute(params![id, state, reason, by, t])?;
            }
            Ok(())
        })
    }

    /// A slide's PHI status, `unknown` when none was set.
    fn phi_of(&self, id: i64) -> Result<String> {
        Ok(self
            .with(|c| {
                c.query_row(
                    "SELECT state FROM slide_phi WHERE slide_id = ?1",
                    [id],
                    |r| r.get::<_, String>(0),
                )
                .optional()
            })?
            .unwrap_or_else(|| "unknown".into()))
    }

    fn init(conn: Connection, path: Option<PathBuf>, library: bool, user: &str) -> Result<Self> {
        Self::setup(&conn)?;
        conn.execute_batch(SCHEMA).map_err(db)?;
        conn.execute_batch(FILES_BY_SLIDE).map_err(db)?;
        let t = now();
        conn.execute(
            "INSERT INTO store_meta (key, value) VALUES ('kind', ?1), ('created_at', ?2), ('created_by', ?3)",
            params![if library { "library" } else { "project" }, t, user],
        )
        .map_err(db)?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
            base: if library {
                None
            } else {
                path.as_deref()
                    .and_then(Path::parent)
                    .map(Path::to_path_buf)
            },
            path,
            library,
            default_id: if library {
                LIBRARY_ID.to_owned()
            } else {
                String::new()
            },
            actor: Mutex::new(user.to_owned()),
        })
    }

    /// The file.
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// The id to open by default: a project file's (first) project, or
    /// [`LIBRARY_ID`] for the library.
    pub fn id(&self) -> &str {
        &self.default_id
    }

    /// True for the library.
    pub fn is_library(&self) -> bool {
        self.library
    }

    /// Workflow runs on this computer (`patina_core::work::Workflow`): every
    /// run, or a project's, oldest first. Their results live with the
    /// slides as pairs, as on a server.
    pub fn workflow_runs(&self, project: Option<&str>) -> Result<Vec<patina_core::work::Workflow>> {
        let rows: Vec<String> = self.with(|c| {
            let mut st = c.prepare(
                "SELECT json FROM workflow_run WHERE ?1 IS NULL OR project = ?1 ORDER BY rowid",
            )?;
            st.query_map([project], |r| r.get(0))?.collect()
        })?;
        rows.iter()
            .map(|t| serde_json::from_str(t).map_err(|e| PatinaError::Backend(e.to_string())))
            .collect()
    }

    /// Add or replace a workflow run.
    pub fn save_workflow_run(&self, w: &patina_core::work::Workflow) -> Result<()> {
        let text = serde_json::to_string(w).map_err(|e| PatinaError::Backend(e.to_string()))?;
        self.with(|c| {
            c.execute(
                "INSERT INTO workflow_run (id, project, json) VALUES (?1, ?2, ?3)
                 ON CONFLICT(id) DO UPDATE SET project = ?2, json = ?3",
                params![w.id, w.project, text],
            )
        })?;
        Ok(())
    }

    /// Forget a workflow run; its results stay with the slides. True if
    /// there was one.
    pub fn delete_workflow_run(&self, id: &str) -> Result<bool> {
        Ok(self.with(|c| c.execute("DELETE FROM workflow_run WHERE id = ?1", [id]))? > 0)
    }

    /// The same open file for `actor`: changes made through what this returns
    /// are recorded as theirs, whoever else is changing the file.
    pub fn acting_as(&self, actor: &str) -> Self {
        Self {
            conn: self.conn.clone(),
            path: self.path.clone(),
            base: self.base.clone(),
            library: self.library,
            default_id: self.default_id.clone(),
            actor: Mutex::new(actor.to_owned()),
        }
    }

    /// Set who the next changes made through this are recorded as made by.
    pub fn set_actor(&self, actor: &str) {
        *self.actor.lock().expect("actor lock") = actor.to_owned();
    }

    pub fn actor(&self) -> String {
        self.actor.lock().expect("actor lock").clone()
    }

    /// Add a project. In the library it starts empty; add slides to it.
    pub fn create_project(&self, name: &str, description: &str) -> Result<ProjectInfo> {
        self.create_project_as(&new_uuid(), name, description)
    }

    fn create_project_as(&self, uuid: &str, name: &str, description: &str) -> Result<ProjectInfo> {
        let name = name.trim();
        if name.is_empty() {
            return Err(PatinaError::Backend("a project needs a name".into()));
        }
        self.insert_project(uuid, name, description, None)?;
        self.project_info(uuid)
    }

    /// Insert a project row; `details` keeps those of a copied project.
    fn insert_project(
        &self,
        uuid: &str,
        name: &str,
        description: &str,
        details: Option<&Details>,
    ) -> Result<i64> {
        let (actor, t) = (self.actor(), now());
        let (by, at, up) = match details {
            Some(d) => (
                d.created_by.clone(),
                d.created_at.clone(),
                d.updated_at.clone(),
            ),
            None => (actor, t.clone(), t),
        };
        self.with(|c| {
            c.execute(
                "INSERT INTO project (uuid, name, description, schema_version, created_by, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![uuid, name, description, SCHEMA_VERSION, by, at, up],
            )?;
            Ok(c.last_insert_rowid())
        })
    }

    /// Find a project by id or exact name (ignoring case).
    pub fn find_project(&self, id_or_name: &str) -> Result<Option<String>> {
        self.with(|c| {
            if let Some(u) = c
                .query_row(
                    "SELECT uuid FROM project WHERE uuid = ?1",
                    [id_or_name],
                    |r| r.get(0),
                )
                .optional()?
            {
                return Ok(Some(u));
            }
            c.query_row(
                "SELECT uuid FROM project WHERE name = ?1 COLLATE NOCASE ORDER BY id LIMIT 1",
                [id_or_name.trim()],
                |r| r.get(0),
            )
            .optional()
        })
    }

    /// Record that a project was opened now, for the start screen's order.
    pub fn mark_opened(&self, project: &str) -> Result<()> {
        let t = now();
        self.with(|c| {
            c.execute(
                "UPDATE project SET opened_at = ?2 WHERE uuid = ?1",
                params![project, t],
            )
        })?;
        Ok(())
    }

    /// Every project with its counts, last opened first.
    pub fn projects(&self) -> Result<Vec<ProjectSummary>> {
        self.with(|c| {
            let mut st = c.prepare(
                "SELECT p.uuid, p.name, p.description,
                        (SELECT COUNT(*) FROM project_slide WHERE project_id = p.id),
                        (SELECT COUNT(*) FROM dataset WHERE project_id = p.id),
                        p.opened_at, p.created_at, p.updated_at
                 FROM project p
                 ORDER BY p.opened_at IS NULL, p.opened_at DESC, p.name COLLATE NOCASE",
            )?;
            st.query_map([], |r| {
                Ok(ProjectSummary {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    description: r.get(2)?,
                    slides: r.get::<_, i64>(3)? as usize,
                    datasets: r.get::<_, i64>(4)? as usize,
                    opened_at: r.get(5)?,
                    created_at: r.get(6)?,
                    updated_at: r.get(7)?,
                })
            })?
            .collect()
        })
    }

    /// How many slides the store holds in all.
    pub fn slide_count(&self) -> Result<usize> {
        self.with(|c| c.query_row("SELECT COUNT(*) FROM slide", [], |r| r.get::<_, i64>(0)))
            .map(|n| n as usize)
    }

    /// What the slides at `uris` are called, for those the store has.
    pub fn names_at(&self, uris: &[String]) -> Result<std::collections::HashMap<String, String>> {
        self.with(|c| {
            let mut out = std::collections::HashMap::new();
            for uri in uris {
                if let Some(id) = self.slide_by_uri(c, uri)? {
                    let name =
                        c.query_row("SELECT name FROM slide WHERE id = ?1", [id], |r| r.get(0))?;
                    out.insert(uri.clone(), name);
                }
            }
            Ok(out)
        })
    }

    /// What `project` reaches.
    fn within(&self, project: &ProjectId) -> Result<Within> {
        if self.library && project == LIBRARY_ID {
            return Ok(Within::Library);
        }
        self.with(|c| {
            c.query_row("SELECT id FROM project WHERE uuid = ?1", [project], |r| {
                r.get(0)
            })
            .optional()
        })?
        .map(Within::Project)
        .ok_or_else(|| PatinaError::NotFound(format!("project {project}")))
    }

    /// A project's tables of patients and samples, the oldest first.
    fn clinical_of(&self, project: i64) -> Result<Vec<Table>> {
        let rows: Vec<String> = self.with(|c| {
            let mut st =
                c.prepare("SELECT json FROM clinical_table WHERE project_id = ?1 ORDER BY seq")?;
            st.query_map([project], |r| r.get(0))?.collect()
        })?;
        rows.iter()
            .map(|json| {
                serde_json::from_str(json).map_err(|e| {
                    PatinaError::Backend(format!("a table of patient data is unreadable: {e}"))
                })
            })
            .collect()
    }

    /// A project's scans of public studies, the oldest first.
    fn scans_of(&self, project: i64) -> Result<Vec<ScanSet>> {
        let rows: Vec<String> = self.with(|c| {
            let mut st =
                c.prepare("SELECT json FROM scan_set WHERE project_id = ?1 ORDER BY seq")?;
            st.query_map([project], |r| r.get(0))?.collect()
        })?;
        rows.iter()
            .map(|json| {
                serde_json::from_str(json)
                    .map_err(|e| PatinaError::Backend(format!("a set of scans is unreadable: {e}")))
            })
            .collect()
    }

    /// Refuse to link slides unless both are in this project.
    fn both_in_project(&self, w: &Within, slides: [i64; 2]) -> Result<()> {
        let sql = format!(
            "SELECT COUNT(*) FROM slide WHERE id = ?1 AND {}",
            w.slides("id")
        );
        for slide in slides {
            let n: i64 = self.with(|c| c.query_row(&sql, [slide], |r| r.get(0)))?;
            if n == 0 {
                return Err(PatinaError::NotFound(format!(
                    "slide {slide} in this project"
                )));
            }
        }
        Ok(())
    }

    fn with<T>(&self, f: impl FnOnce(&mut Connection) -> rusqlite::Result<T>) -> Result<T> {
        let mut c = self.conn.lock().expect("project lock");
        f(&mut c).map_err(db)
    }

    /// Store `uri` relative to the project folder when it is inside it.
    fn store_path(&self, uri: &str) -> (String, bool) {
        if let Some(base) = &self.base
            && let Ok(rel) = Path::new(uri).strip_prefix(base)
        {
            return (rel.to_string_lossy().replace('\\', "/"), true);
        }
        (uri.to_owned(), false)
    }

    fn resolve(&self, path: &str, relative: bool) -> String {
        match (&self.base, relative) {
            (Some(base), true) => base.join(path).to_string_lossy().into_owned(),
            _ => path.to_owned(),
        }
    }

    fn library_info(&self) -> Result<ProjectInfo> {
        let (by, at): (String, String) = self.with(|c| {
            let get = |k: &str| {
                c.query_row("SELECT value FROM store_meta WHERE key = ?1", [k], |r| {
                    r.get::<_, String>(0)
                })
                .optional()
                .map(Option::unwrap_or_default)
            };
            Ok((get("created_by")?, get("created_at")?))
        })?;
        Ok(ProjectInfo {
            id: LIBRARY_ID.into(),
            name: "Library".into(),
            description: String::new(),
            details: Details {
                created_by: by,
                updated_at: at.clone(),
                created_at: at,
            },
        })
    }

    fn project_info(&self, uuid: &str) -> Result<ProjectInfo> {
        if self.library && uuid == LIBRARY_ID {
            return self.library_info();
        }
        self.with(|c| {
            c.query_row(
                "SELECT uuid, name, description, created_by, created_at, updated_at FROM project WHERE uuid = ?1",
                [uuid],
                project_row,
            )
            .optional()
        })?
        .ok_or_else(|| PatinaError::NotFound(format!("project {uuid}")))
    }

    /// A dataset of project `p`; in the library, a project shown as one.
    fn dataset(&self, w: Within, id: &str) -> Result<Dataset> {
        let found = match w {
            Within::Project(p) => {
                let id = parse_id(id, "dataset")?;
                self.with(|c| {
                    c.query_row(
                        "SELECT d.id, d.name, d.description, d.created_by, d.created_at, d.updated_at,
                                (SELECT COUNT(*) FROM dataset_slide WHERE dataset_id = d.id)
                         FROM dataset d WHERE d.id = ?1 AND d.project_id = ?2",
                        [id, p],
                        dataset_row,
                    )
                    .optional()
                })?
            }
            Within::Library => self.with(|c| {
                c.query_row(
                    &format!("{PROJECT_AS_DATASET} WHERE p.uuid = ?1"),
                    [id],
                    dataset_row_text,
                )
                .optional()
            })?,
        };
        found.ok_or_else(|| PatinaError::NotFound(format!("dataset {id}")))
    }

    fn tag_id(&self, c: &Connection, name: &str) -> rusqlite::Result<Option<i64>> {
        c.query_row("SELECT id FROM tag WHERE name = ?1", [name], |r| r.get(0))
            .optional()
    }

    /// Find a tag by id or name.
    fn find_tag(&self, c: &Connection, tag: &str) -> rusqlite::Result<Option<i64>> {
        if let Ok(id) = tag.parse::<i64>()
            && c.query_row("SELECT 1 FROM tag WHERE id = ?1", [id], |_| Ok(()))
                .optional()?
                .is_some()
        {
            return Ok(Some(id));
        }
        self.tag_id(c, tag)
    }

    /// Every slide `w` reaches with its files, links, tags, metadata and
    /// channel names. In a project, `datasets` are its dataset ids; in the
    /// library, the ids of the projects that hold the slide.
    fn all_slides(&self, w: Within, only: Option<i64>) -> Result<Vec<Slide>> {
        self.with(|c| {
            let mut slides: BTreeMap<i64, Slide> = BTreeMap::new();
            let filter = match only {
                Some(id) => format!(" WHERE id = {id} AND {}", w.slide(id)),
                None => format!(" WHERE {}", w.slides("id")),
            };
            let mut st = c.prepare(&format!(
                "SELECT id, name, description, reader, series, pixel_size_x, pixel_size_y,
                        pixel_size_overridden, thumbnail IS NOT NULL, annotation_counts,
                        created_by, created_at, updated_at,
                        (SELECT d.updated_at FROM detection_set d WHERE d.slide_id = slide.id)
                 FROM slide{filter}"
            ))?;
            let rows = st.query_map([], |r| {
                let x: Option<f64> = r.get(5)?;
                let y: Option<f64> = r.get(6)?;
                let counts: String = r.get(9)?;
                Ok((
                    r.get::<_, i64>(0)?,
                    Slide {
                        id: r.get::<_, i64>(0)?.to_string(),
                        name: r.get(1)?,
                        description: r.get(2)?,
                        reader: r.get(3)?,
                        series: r.get(4)?,
                        pixel_size: x.zip(y).map(|(x, y)| [x, y]),
                        pixel_size_overridden: r.get(7)?,
                        has_thumbnail: r.get(8)?,
                        annotation_counts: serde_json::from_str(&counts).unwrap_or_default(),
                        cells: r.get(13)?,
                        details: Details {
                            created_by: r.get(10)?,
                            created_at: r.get(11)?,
                            updated_at: r.get(12)?,
                        },
                        ..Default::default()
                    },
                ))
            })?;
            for row in rows {
                let (id, s) = row?;
                slides.insert(id, s);
            }
            if slides.is_empty() {
                return Ok(Vec::new());
            }
            let sid = |col: &str| {
                only.map_or(String::new(), |id| format!(" WHERE {col} = {id}"))
            };
            let mut st = c.prepare(&format!(
                "SELECT slide_id, path, is_relative FROM slide_file{} ORDER BY id",
                sid("slide_id")
            ))?;
            for row in st.query_map([], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, bool>(2)?))
            })? {
                let (id, p, rel) = row?;
                if let Some(s) = slides.get_mut(&id)
                    && s.uri.is_empty()
                {
                    s.uri = self.resolve(&p, rel);
                }
            }
            let links = match w {
                Within::Project(p) => format!(
                    "SELECT ds.slide_id, CAST(ds.dataset_id AS TEXT) FROM dataset_slide ds
                     JOIN dataset d ON d.id = ds.dataset_id
                     WHERE d.project_id = {p}{} ORDER BY ds.dataset_id",
                    only.map_or(String::new(), |id| format!(" AND ds.slide_id = {id}"))
                ),
                Within::Library => format!(
                    "SELECT ps.slide_id, p.uuid FROM project_slide ps
                     JOIN project p ON p.id = ps.project_id{}
                     ORDER BY p.name COLLATE NOCASE",
                    only.map_or(String::new(), |id| format!(" WHERE ps.slide_id = {id}"))
                ),
            };
            let mut st = c.prepare(&links)?;
            for row in st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))? {
                let (id, d) = row?;
                if let Some(s) = slides.get_mut(&id) {
                    s.datasets.push(d);
                }
            }
            let mut st = c.prepare(&format!(
                "SELECT st.slide_id, t.name FROM slide_tag st JOIN tag t ON t.id = st.tag_id{}
                 ORDER BY t.name COLLATE NOCASE",
                sid("st.slide_id")
            ))?;
            for row in st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))? {
                let (id, t) = row?;
                if let Some(s) = slides.get_mut(&id) {
                    s.tags.push(t);
                }
            }
            let mut st = c.prepare(&format!(
                "SELECT slide_id, key, value, source FROM slide_kv{} ORDER BY slide_id, source, position, id",
                sid("slide_id")
            ))?;
            for row in st.query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    KeyValue {
                        key: r.get(1)?,
                        value: r.get(2)?,
                        source: r.get(3)?,
                    },
                ))
            })? {
                let (id, kv) = row?;
                if let Some(s) = slides.get_mut(&id) {
                    s.metadata.push(kv);
                }
            }
            let mut st = c.prepare(&format!(
                "SELECT slide_id, name FROM channel_name{} ORDER BY slide_id, idx",
                sid("slide_id")
            ))?;
            for row in st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))? {
                let (id, n) = row?;
                if let Some(s) = slides.get_mut(&id) {
                    s.channel_names.push(n);
                }
            }
            // Agent notes counts; computed once for sets saved before
            // there were counts.
            let mut st = c.prepare(&format!(
                "SELECT slide_id, tally, CASE WHEN tally IS NULL THEN json END FROM note_set{}",
                sid("slide_id")
            ))?;
            for row in st.query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, Option<String>>(2)?,
                ))
            })? {
                let (id, tally, json) = row?;
                if let Some(s) = slides.get_mut(&id) {
                    let t = tally.or_else(|| json.map(|j| tally_of(&j)));
                    s.notes = t
                        .and_then(|t| serde_json::from_str(&t).ok())
                        .unwrap_or_default();
                }
            }
            // Reader pairs sort after the others.
            for s in slides.values_mut() {
                s.metadata
                    .sort_by_key(|kv| u8::from(kv.source == patina_core::SOURCE_READER));
            }
            Ok(slides.into_values().collect())
        })
    }

    fn touch_slides(c: &Connection, ids: &[i64], t: &str) -> rusqlite::Result<()> {
        let mut st = c.prepare("UPDATE slide SET updated_at = ?2 WHERE id = ?1")?;
        for id in ids {
            st.execute(params![id, t])?;
        }
        Ok(())
    }

    /// The row ids of `slides`, which must all be in `w`.
    fn slide_ids(&self, w: Within, slides: &[SlideId]) -> Result<Vec<i64>> {
        let ids: Vec<i64> = slides
            .iter()
            .map(|s| parse_id(s, "slide"))
            .collect::<Result<_>>()?;
        let known: usize = self.with(|c| {
            let mut st = c.prepare(&format!(
                "SELECT 1 FROM slide WHERE id = ?1 AND {}",
                w.slide("?1")
            ))?;
            let mut n = 0;
            for id in &ids {
                if st.exists([id])? {
                    n += 1;
                }
            }
            Ok(n)
        })?;
        if known != ids.len() {
            return Err(PatinaError::NotFound("one or more slides".into()));
        }
        Ok(ids)
    }

    /// The slide whose main file is `uri`, if the store has one.
    fn slide_by_uri(&self, c: &Connection, uri: &str) -> rusqlite::Result<Option<i64>> {
        let (path, rel) = self.store_path(uri);
        c.query_row(
            "SELECT slide_id FROM slide_file WHERE path = ?1 AND is_relative = ?2 AND role = 'main'
             ORDER BY slide_id LIMIT 1",
            params![path, rel],
            |r| r.get(0),
        )
        .optional()
    }

    /// Put slides into project `p`.
    fn add_members(
        c: &Connection,
        p: i64,
        ids: &[i64],
        actor: &str,
        t: &str,
    ) -> rusqlite::Result<usize> {
        let mut st = c.prepare(
            "INSERT OR IGNORE INTO project_slide (project_id, slide_id, created_by, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?4)",
        )?;
        let mut n = 0;
        for id in ids {
            n += st.execute(params![p, id, actor, t])?;
        }
        c.execute(
            "UPDATE project SET updated_at = ?2 WHERE id = ?1",
            params![p, t],
        )?;
        Ok(n)
    }

    /// Take slides out of project `p` and its datasets.
    fn remove_members(c: &Connection, p: i64, ids: &[i64], t: &str) -> rusqlite::Result<usize> {
        let mut n = 0;
        for id in ids {
            c.execute(
                "DELETE FROM dataset_slide WHERE slide_id = ?1
                 AND dataset_id IN (SELECT id FROM dataset WHERE project_id = ?2)",
                params![id, p],
            )?;
            n += c.execute(
                "DELETE FROM project_slide WHERE project_id = ?1 AND slide_id = ?2",
                params![p, id],
            )?;
        }
        c.execute(
            "UPDATE project SET updated_at = ?2 WHERE id = ?1",
            params![p, t],
        )?;
        Ok(n)
    }

    /// The tag query for `w`: counts are of the slides `w` reaches, and a
    /// project lists the tags its slides use plus tags no slide uses yet.
    fn tag_select(w: Within) -> String {
        format!(
            "SELECT * FROM (SELECT t.id, t.name, t.description, t.colour, t.created_by, t.created_at,
                t.updated_at,
                (SELECT COUNT(*) FROM slide_tag st WHERE st.tag_id = t.id AND {}) AS n,
                (SELECT COUNT(*) FROM slide_tag st WHERE st.tag_id = t.id) AS total
             FROM tag t) WHERE n > 0 OR total = 0",
            w.slides("st.slide_id")
        )
    }
}

fn dataset_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Dataset> {
    Ok(Dataset {
        id: r.get::<_, i64>(0)?.to_string(),
        name: r.get(1)?,
        description: r.get(2)?,
        details: Details {
            created_by: r.get(3)?,
            created_at: r.get(4)?,
            updated_at: r.get(5)?,
        },
        slide_count: r.get::<_, i64>(6)? as usize,
    })
}

fn tag_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Tag> {
    Ok(Tag {
        id: r.get::<_, i64>(0)?.to_string(),
        name: r.get(1)?,
        description: r.get(2)?,
        colour: r.get(3)?,
        details: Details {
            created_by: r.get(4)?,
            created_at: r.get(5)?,
            updated_at: r.get(6)?,
        },
        slide_count: r.get::<_, i64>(7)? as usize,
    })
}

/// Projects shown as datasets in the library view.
const PROJECT_AS_DATASET: &str = "SELECT p.uuid, p.name, p.description, p.created_by, p.created_at,
    p.updated_at, (SELECT COUNT(*) FROM project_slide WHERE project_id = p.id) FROM project p";

fn dataset_row_text(r: &rusqlite::Row<'_>) -> rusqlite::Result<Dataset> {
    Ok(Dataset {
        id: r.get(0)?,
        name: r.get(1)?,
        description: r.get(2)?,
        details: Details {
            created_by: r.get(3)?,
            created_at: r.get(4)?,
            updated_at: r.get(5)?,
        },
        slide_count: r.get::<_, i64>(6)? as usize,
    })
}

fn project_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<ProjectInfo> {
    Ok(ProjectInfo {
        id: r.get(0)?,
        name: r.get(1)?,
        description: r.get(2)?,
        details: Details {
            created_by: r.get(3)?,
            created_at: r.get(4)?,
            updated_at: r.get(5)?,
        },
    })
}

/// Whether `id` has the form of a project id: a lower-case, hyphenated UUID.
pub fn is_project_id(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => matches!(b, b'0'..=b'9' | b'a'..=b'f'),
        })
}

/// A new workflow run's id, `wf-` and 12 hex digits.
pub fn new_workflow_id() -> String {
    format!("wf-{}", &new_uuid().replace('-', "")[..12])
}

/// A random UUID v4 from the clock, the process id and a counter.
pub fn new_uuid() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let mut x =
        t ^ u64::from(std::process::id()).rotate_left(29) ^ N.fetch_add(1, Ordering::Relaxed);
    let mut next = || {
        x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = x;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    };
    let (a, b) = (next(), next());
    let a = (a & 0xffff_ffff_ffff_0fff) | 0x4000;
    let b = (b & 0x3fff_ffff_ffff_ffff) | 0x8000_0000_0000_0000;
    format!(
        "{:08x}-{:04x}-{:04x}-{:04x}-{:012x}",
        a >> 32,
        (a >> 16) & 0xffff,
        a & 0xffff,
        b >> 48,
        b & 0xffff_ffff_ffff
    )
}

/// Store a table of patients or samples, in place of the one with its id.
fn put_clinical(c: &Connection, project: i64, table: &Table) -> rusqlite::Result<()> {
    let json = serde_json::to_string(table)
        .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
    c.execute(
        "INSERT INTO clinical_table (project_id, id, json) VALUES (?1, ?2, ?3)
         ON CONFLICT (project_id, id) DO UPDATE SET json = ?3",
        params![project, table.id, json],
    )?;
    Ok(())
}

/// Store a set of scans, in place of the one of its dataset.
fn put_scans(c: &Connection, project: i64, set: &ScanSet) -> rusqlite::Result<()> {
    let json = serde_json::to_string(set)
        .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
    c.execute(
        "INSERT INTO scan_set (project_id, id, json) VALUES (?1, ?2, ?3)
         ON CONFLICT (project_id, id) DO UPDATE SET json = ?3",
        params![project, set.catalog, json],
    )?;
    Ok(())
}

#[async_trait]
impl ProjectStore for LocalStore {
    fn display_name(&self) -> &str {
        "This computer"
    }

    async fn list_projects(&self) -> Result<Vec<ProjectInfo>> {
        let mut out = Vec::new();
        if self.library {
            out.push(self.library_info()?);
        }
        out.extend(self.with(|c| {
            let mut st = c.prepare(
                "SELECT uuid, name, description, created_by, created_at, updated_at
                 FROM project ORDER BY id",
            )?;
            st.query_map([], project_row)?
                .collect::<rusqlite::Result<Vec<_>>>()
        })?);
        Ok(out)
    }

    async fn list_slides(&self, project: &ProjectId) -> Result<Vec<SlideRef>> {
        let w = self.within(project)?;
        // Only the three columns: adding a slide asks this, and full
        // records take ten times as long.
        self.with(|c| {
            let mut st = c.prepare(&format!(
                "SELECT s.id, s.name, f.path, f.is_relative FROM slide s
                 LEFT JOIN slide_file f
                   ON f.id = (SELECT MIN(id) FROM slide_file WHERE slide_id = s.id)
                 WHERE {} ORDER BY s.id",
                w.slides("s.id")
            ))?;
            st.query_map([], |r| {
                let path: Option<String> = r.get(2)?;
                let relative: Option<bool> = r.get(3)?;
                Ok(SlideRef {
                    id: r.get::<_, i64>(0)?.to_string(),
                    name: r.get(1)?,
                    uri: path
                        .map(|p| self.resolve(&p, relative.unwrap_or(false)))
                        .unwrap_or_default(),
                })
            })?
            .collect()
        })
    }

    async fn count_slides(&self, project: &ProjectId) -> Result<usize> {
        let w = self.within(project)?;
        let sql = format!("SELECT COUNT(*) FROM slide s WHERE {}", w.slides("s.id"));
        self.with(|c| c.query_row(&sql, [], |r| r.get::<_, i64>(0)))
            .map(|n| n as usize)
    }

    async fn load_annotations(
        &self,
        project: &ProjectId,
        slide: &SlideId,
    ) -> Result<AnnotationSet> {
        let w = self.within(project)?;
        let id = self.slide_ids(w, std::slice::from_ref(slide))?[0];
        let row: Option<(i64, String)> = self.with(|c| {
            c.query_row(
                "SELECT revision, geojson FROM annotation_set WHERE slide_id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
        })?;
        match row {
            None => Ok(AnnotationSet::empty()),
            Some((rev, json)) => Ok(AnnotationSet {
                revision: rev as u64,
                features: serde_json::from_str(&json)
                    .map_err(|e| PatinaError::Backend(format!("stored annotations: {e}")))?,
                others_hidden: false,
            }),
        }
    }

    async fn save_annotations(
        &self,
        project: &ProjectId,
        slide: &SlideId,
        features: Value,
        base_revision: u64,
    ) -> Result<u64> {
        let w = self.within(project)?;
        let id = self.slide_ids(w, std::slice::from_ref(slide))?[0];
        let actor = self.actor();
        let t = now();
        let counts = serde_json::to_string(&patina_core::geojson::class_counts(&features))
            .unwrap_or_default();
        let json = features.to_string();
        let classes: Vec<(String, String)> = features["features"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|f| {
                let c = &f["properties"]["classification"];
                let name = c["name"].as_str()?.to_owned();
                let rgb = c["color"].as_array()?;
                let hex: String = rgb
                    .iter()
                    .map(|v| format!("{:02x}", v.as_u64().unwrap_or(0).min(255)))
                    .collect();
                Some((name, hex))
            })
            .collect();
        let outcome = self.with(|c| {
            let tx = c.transaction()?;
            let current: i64 = tx
                .query_row(
                    "SELECT revision FROM annotation_set WHERE slide_id = ?1",
                    [id],
                    |r| r.get(0),
                )
                .optional()?
                .unwrap_or(0);
            if current as u64 != base_revision {
                return Ok(Err(current as u64));
            }
            let rev = current + 1;
            tx.execute(
                "INSERT INTO annotation_set (slide_id, revision, geojson, created_by, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?5)
                 ON CONFLICT (slide_id) DO UPDATE SET revision = ?2, geojson = ?3, updated_at = ?5",
                params![id, rev, json, actor, t],
            )?;
            tx.execute(
                "UPDATE slide SET annotation_counts = ?2, updated_at = ?3 WHERE id = ?1",
                params![id, counts, t],
            )?;
            for (name, colour) in &classes {
                tx.execute(
                    "INSERT INTO path_class (name, colour, created_by, created_at, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?4) ON CONFLICT (name) DO NOTHING",
                    params![name, colour, actor, t],
                )?;
            }
            tx.commit()?;
            Ok(Ok(rev as u64))
        })?;
        outcome.map_err(|actual| PatinaError::Conflict {
            expected: base_revision,
            actual,
        })
    }

    async fn load_detections(
        &self,
        project: &ProjectId,
        slide: &SlideId,
    ) -> Result<Option<Vec<u8>>> {
        let w = self.within(project)?;
        let id = self.slide_ids(w, std::slice::from_ref(slide))?[0];
        let mut c = self.conn.lock().expect("project lock");
        // One transaction, so that every part is of the same set.
        let tx = c.transaction().map_err(db)?;
        detections::load(&tx, id)
    }

    async fn read_detections(
        &self,
        project: &ProjectId,
        slide: &SlideId,
    ) -> Result<Option<patina_core::Detections>> {
        let w = self.within(project)?;
        let id = self.slide_ids(w, std::slice::from_ref(slide))?[0];
        let mut c = self.conn.lock().expect("project lock");
        let tx = c.transaction().map_err(db)?;
        detections::read(&tx, id)
    }

    async fn save_detections(
        &self,
        project: &ProjectId,
        slide: &SlideId,
        data: Option<Vec<u8>>,
    ) -> Result<()> {
        let w = self.within(project)?;
        let id = self.slide_ids(w, std::slice::from_ref(slide))?[0];
        match data {
            None => self.with(|c| {
                c.execute("DELETE FROM detection_set WHERE slide_id = ?1", [id])
                    .map(|_| ())
            }),
            Some(d) => self.put_detections(id, d.len(), |w| w.write_all(&d)),
        }
    }

    async fn list_predictions(
        &self,
        project: &ProjectId,
        slide: &SlideId,
    ) -> Result<Vec<patina_core::PredictionSummary>> {
        let w = self.within(project)?;
        let id = self.slide_ids(w, std::slice::from_ref(slide))?[0];
        // Not the layers themselves, which can be hundreds of megabytes.
        let summaries: Vec<String> = self.with(|c| {
            let mut stmt = c.prepare(
                "SELECT summary FROM prediction_layer WHERE slide_id = ?1 ORDER BY layer_id",
            )?;
            let rows = stmt.query_map([id], |r| r.get(0))?;
            rows.collect()
        })?;
        summaries
            .iter()
            .map(|s| serde_json::from_str(s).map_err(|e| PatinaError::Backend(e.to_string())))
            .collect()
    }

    async fn load_prediction(
        &self,
        project: &ProjectId,
        slide: &SlideId,
        layer_id: &str,
    ) -> Result<Option<Vec<u8>>> {
        let w = self.within(project)?;
        let id = self.slide_ids(w, std::slice::from_ref(slide))?[0];
        self.with(|c| {
            c.query_row(
                "SELECT data FROM prediction_layer WHERE slide_id = ?1 AND layer_id = ?2",
                params![id, layer_id],
                |r| r.get(0),
            )
            .optional()
        })
    }

    async fn save_prediction(
        &self,
        project: &ProjectId,
        slide: &SlideId,
        layer_id: &str,
        data: Option<Vec<u8>>,
    ) -> Result<()> {
        patina_core::prediction::validate_layer_id(layer_id).map_err(PatinaError::Backend)?;
        let w = self.within(project)?;
        let id = self.slide_ids(w, std::slice::from_ref(slide))?[0];
        match data {
            None => self.drop_prediction(w, id, layer_id),
            Some(d) => {
                let summary = patina_core::PredictionLayer::decode_summary(&d)
                    .and_then(|s| serde_json::to_string(&s).map_err(|e| e.to_string()))
                    .map_err(PatinaError::Backend)?;
                let ts = now();
                let by = self.actor.lock().expect("actor lock").clone();
                self.with(|c| {
                    c.execute(
                        "INSERT INTO prediction_layer (slide_id, layer_id, summary, data, created_by, created_at, updated_at)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)
                         ON CONFLICT (slide_id, layer_id) DO UPDATE SET summary = excluded.summary, data = excluded.data, updated_at = excluded.updated_at",
                        params![id, layer_id, summary, d, by, ts],
                    )?;
                    Self::prediction_is_back(c, id, &summary)
                })
            }
        }
    }

    async fn write_detections(
        &self,
        project: &ProjectId,
        slide: &SlideId,
        detections: &patina_core::Detections,
    ) -> Result<()> {
        let w = self.within(project)?;
        let id = self.slide_ids(w, std::slice::from_ref(slide))?[0];
        self.put_detections(id, detections.encoded_len(), |w| detections.encode_into(w))
            .map_err(|e| PatinaError::Backend(format!("cell outlines: {e}")))?;
        self.put_genes(id, detections).map_err(|e| {
            PatinaError::Backend(format!("gene counts (cell outlines were saved): {e}"))
        })
    }

    async fn load_notes(&self, project: &ProjectId, slide: &SlideId) -> Result<Option<String>> {
        let w = self.within(project)?;
        let id = self.slide_ids(w, std::slice::from_ref(slide))?[0];
        self.with(|c| {
            c.query_row("SELECT json FROM note_set WHERE slide_id = ?1", [id], |r| {
                r.get(0)
            })
            .optional()
        })
    }

    async fn save_notes(
        &self,
        project: &ProjectId,
        slide: &SlideId,
        json: Option<String>,
    ) -> Result<()> {
        let w = self.within(project)?;
        let id = self.slide_ids(w, std::slice::from_ref(slide))?[0];
        let actor = self.actor();
        let t = now();
        self.with(|c| {
            match json {
                None => c.execute("DELETE FROM note_set WHERE slide_id = ?1", [id])?,
                Some(j) => c.execute(
                    "INSERT INTO note_set (slide_id, json, tally, created_by, created_at, updated_at)
                     VALUES (?1, ?2, ?5, ?3, ?4, ?4)
                     ON CONFLICT (slide_id) DO UPDATE SET json = ?2, tally = ?5, updated_at = ?4",
                    params![id, j, actor, t, tally_of(&j)],
                )?,
            };
            Ok(())
        })
    }

    async fn phi_states(&self, project: &ProjectId) -> Result<Vec<PhiStatus>> {
        let w = self.within(project)?;
        let slides = self.all_slides(w, None)?;
        let mut flags: HashMap<i64, (String, String, String)> = self.with(|c| {
            let mut st = c.prepare("SELECT slide_id, state, set_by, set_at FROM slide_phi")?;
            let rows = st.query_map([], |r| {
                Ok((r.get::<_, i64>(0)?, (r.get(1)?, r.get(2)?, r.get(3)?)))
            })?;
            rows.collect()
        })?;
        Ok(slides
            .into_iter()
            .map(|s| {
                let f = parse_id(&s.id, "slide")
                    .ok()
                    .and_then(|id| flags.remove(&id));
                let state = f.as_ref().map(|(phi, _, _)| phi.as_str());
                let standing = Some(PhiStanding::of(&s, state));
                match f {
                    Some((phi, by, at)) => PhiStatus {
                        standing,
                        found: Vec::new(),
                        slide: s.id,
                        name: s.name,
                        phi,
                        set_by: Some(by),
                        set_at: Some(at),
                    },
                    None => PhiStatus {
                        standing,
                        found: Vec::new(),
                        slide: s.id,
                        name: s.name,
                        phi: "unknown".into(),
                        set_by: None,
                        set_at: None,
                    },
                }
            })
            .collect())
    }

    async fn set_phi(
        &self,
        project: &ProjectId,
        slides: &[SlideId],
        state: &str,
        reason: &str,
    ) -> Result<usize> {
        let state = state.trim();
        phi_by_hand(state).map_err(PatinaError::Forbidden)?;
        if slides.is_empty() {
            return Err(PatinaError::Backend("no slides".into()));
        }
        let ids = self.slide_ids(self.within(project)?, slides)?;
        self.write_phi(&ids, state, reason, &self.actor())?;
        Ok(ids.len())
    }

    async fn sign_off_phi(
        &self,
        project: &ProjectId,
        slide: &SlideId,
        note: Option<String>,
    ) -> Result<String> {
        let id = self.slide_ids(self.within(project)?, std::slice::from_ref(slide))?[0];
        // A file changed since its check is checked again first.
        let s = self.get_slide(project, slide).await?;
        if let Some(why) = patina_phi::changed_since_check(&s) {
            return Err(PatinaError::Backend(why));
        }
        let by = self.actor();
        let reason = note.clone().unwrap_or_default();
        let state =
            patina_core::review_sheet::write_sign_off(self, project, slide, &by, note).await?;
        self.write_phi(&[id], state, &reason, &by)?;
        Ok(state.to_owned())
    }

    async fn approve_case_phi(
        &self,
        project: &ProjectId,
        case: &str,
        slides: &[SlideId],
        note: Option<String>,
    ) -> Result<serde_json::Value> {
        use patina_core::case_approval as approval;
        let pid = self.within(project)?;
        let found = approval::load(self, project, case, slides).await?;
        // A file changed since its check is checked again first.
        let changed = found
            .iter()
            .filter_map(|(s, _)| Some((s.id.clone(), patina_phi::changed_since_check(s)?)))
            .collect();
        let by = self.actor();
        let at = patina_core::time::now_rfc3339();
        let done = approval::plan(&found, &changed, &by, at, note.clone())
            .map_err(|b| PatinaError::Forbidden(approval::refusal(case, &b)))?;
        let reason = note.unwrap_or_else(|| "approved with its case".to_owned());
        for a in &done {
            let one = std::slice::from_ref(&a.slide);
            self.set_metadata(project, one, patina_core::review::SOURCE, &a.pairs)
                .await?;
            let id = self.slide_ids(pid, one)?[0];
            self.write_phi(&[id], a.status, &reason, &by)?;
        }
        Ok(approval::reply(case, &done, found.len()))
    }

    async fn make_deid_copy(
        &self,
        project: &ProjectId,
        slide: &SlideId,
    ) -> Result<serde_json::Value> {
        self.within(project)?;
        let by = self.actor();
        let dir = self.copies_dir();
        let made = patina_phi::deid::make_copy(self, project, slide, &dir, &by).await?;
        let id = self.slide_ids(self.within(project)?, std::slice::from_ref(&made.slide))?[0];
        self.write_phi(
            &[id],
            "deidentified",
            "de-identified copy of a signed-off slide",
            &by,
        )?;
        Ok(serde_json::to_value(&made).unwrap_or_default())
    }

    async fn answer_phi(
        &self,
        project: &ProjectId,
        slide: &SlideId,
        key: &str,
        answer: Option<patina_core::review_sheet::Answer>,
    ) -> Result<bool> {
        let id = self.slide_ids(self.within(project)?, std::slice::from_ref(slide))?[0];
        let by = self.actor();
        let status =
            patina_core::review_sheet::write_answer(self, project, slide, key, answer, &by).await?;
        if let Some(s) = status {
            self.write_phi(&[id], s, "an answer changed after sign-off", &by)?;
        }
        Ok(true)
    }

    async fn withdraw_phi(
        &self,
        project: &ProjectId,
        slide: &SlideId,
        reason: &str,
    ) -> Result<Option<String>> {
        let id = self.slide_ids(self.within(project)?, std::slice::from_ref(slide))?[0];
        let by = self.actor();
        let status =
            patina_core::review_sheet::write_withdrawal(self, project, slide, &by, reason).await?;
        if let Some(s) = status {
            self.write_phi(
                &[id],
                s,
                &format!("sign-off withdrawn: {}", reason.trim()),
                &by,
            )?;
        }
        Ok(status.map(str::to_owned))
    }

    async fn second_check_phi(
        &self,
        project: &ProjectId,
        slide: &SlideId,
        verdict: patina_core::review_sheet::Verdict,
        note: Option<String>,
    ) -> Result<Option<String>> {
        let id = self.slide_ids(self.within(project)?, std::slice::from_ref(slide))?[0];
        let by = self.actor();
        let reason = note.clone().unwrap_or_default();
        let status =
            patina_core::review_sheet::write_second_check(self, project, slide, &by, verdict, note)
                .await?;
        if let Some(s) = status {
            self.write_phi(&[id], s, &reason, &by)?;
        }
        Ok(status.map(str::to_owned))
    }

    async fn record_phi_check(
        &self,
        project: &ProjectId,
        slide: &SlideId,
        flagged: bool,
    ) -> Result<()> {
        let id = self.slide_ids(self.within(project)?, std::slice::from_ref(slide))?[0];
        let next = phi_after_check(&self.phi_of(id)?, flagged);
        self.write_phi(&[id], next, "", "phi-check")
    }

    async fn update_project(
        &self,
        project: &ProjectId,
        name: Option<String>,
        description: Option<String>,
    ) -> Result<ProjectInfo> {
        let Within::Project(p) = self.within(project)? else {
            return Err(PatinaError::Unsupported(
                "the library's name and description are fixed".into(),
            ));
        };
        let t = now();
        self.with(|c| {
            if let Some(n) = name.as_deref().map(str::trim).filter(|n| !n.is_empty()) {
                c.execute(
                    "UPDATE project SET name = ?2, updated_at = ?3 WHERE id = ?1",
                    params![p, n, t],
                )?;
            }
            if let Some(d) = &description {
                c.execute(
                    "UPDATE project SET description = ?2, updated_at = ?3 WHERE id = ?1",
                    params![p, d, t],
                )?;
            }
            Ok(())
        })?;
        self.project_info(project)
    }

    async fn list_datasets(&self, project: &ProjectId) -> Result<Vec<Dataset>> {
        match self.within(project)? {
            Within::Project(p) => self.with(|c| {
                let mut st = c.prepare(
                    "SELECT d.id, d.name, d.description, d.created_by, d.created_at, d.updated_at,
                            (SELECT COUNT(*) FROM dataset_slide WHERE dataset_id = d.id)
                     FROM dataset d WHERE d.project_id = ?1
                     ORDER BY d.sort_order, d.name COLLATE NOCASE, d.id",
                )?;
                st.query_map([p], dataset_row)?.collect()
            }),
            Within::Library => self.with(|c| {
                let mut st = c.prepare(&format!(
                    "{PROJECT_AS_DATASET} ORDER BY p.name COLLATE NOCASE, p.id"
                ))?;
                st.query_map([], dataset_row_text)?.collect()
            }),
        }
    }

    async fn create_dataset(
        &self,
        project: &ProjectId,
        name: &str,
        description: &str,
    ) -> Result<Dataset> {
        let w = self.within(project)?;
        let name = name.trim();
        if name.is_empty() {
            return Err(PatinaError::Backend("a dataset needs a name".into()));
        }
        match w {
            Within::Project(p) => {
                let (actor, t) = (self.actor(), now());
                let id = self.with(|c| {
                    c.execute(
                        "INSERT INTO dataset (project_id, name, description, created_by, created_at, updated_at)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
                        params![p, name, description, actor, t],
                    )?;
                    Ok(c.last_insert_rowid())
                })?;
                self.dataset(w, &id.to_string())
            }
            Within::Library => {
                let info = self.create_project(name, description)?;
                self.dataset(w, &info.id)
            }
        }
    }

    async fn update_dataset(
        &self,
        project: &ProjectId,
        dataset: &DatasetId,
        name: Option<String>,
        description: Option<String>,
    ) -> Result<Dataset> {
        let w = self.within(project)?;
        self.dataset(w, dataset)?;
        if w == Within::Library {
            self.update_project(dataset, name, description).await?;
            return self.dataset(w, dataset);
        }
        let id = parse_id(dataset, "dataset")?;
        let t = now();
        self.with(|c| {
            if let Some(n) = name.as_deref().map(str::trim).filter(|n| !n.is_empty()) {
                c.execute(
                    "UPDATE dataset SET name = ?2, updated_at = ?3 WHERE id = ?1",
                    params![id, n, t],
                )?;
            }
            if let Some(d) = &description {
                c.execute(
                    "UPDATE dataset SET description = ?2, updated_at = ?3 WHERE id = ?1",
                    params![id, d, t],
                )?;
            }
            Ok(())
        })?;
        self.dataset(w, dataset)
    }

    async fn delete_dataset(&self, project: &ProjectId, dataset: &DatasetId) -> Result<()> {
        let w = self.within(project)?;
        let d = self.dataset(w, dataset)?;
        let (actor, t) = (self.actor(), now());
        match w {
            Within::Project(p) => {
                let id = parse_id(dataset, "dataset")?;
                let members: Vec<String> = self.with(|c| {
                    let mut st =
                        c.prepare("SELECT slide_id FROM dataset_slide WHERE dataset_id = ?1")?;
                    st.query_map([id], |r| Ok(r.get::<_, i64>(0)?.to_string()))?
                        .collect()
                })?;
                self.with(|c| {
                    let tx = c.transaction()?;
                    let files = self.files_of(&tx, &members)?;
                    let payload =
                        json!({ "dataset": d, "slides": members, "files": files }).to_string();
                    tx.execute(
                        "INSERT INTO trash (kind, name, payload, deleted_by, deleted_at, project_id)
                         VALUES ('dataset', ?1, ?2, ?3, ?4, ?5)",
                        params![d.name, payload, actor, t, p],
                    )?;
                    // Links go with the dataset (ON DELETE CASCADE); slides stay.
                    tx.execute("DELETE FROM dataset WHERE id = ?1", [id])?;
                    tx.commit()
                })
            }
            Within::Library => {
                // Deleting a project keeps its slides in the library.
                let Within::Project(p) = self.within(dataset)? else {
                    return Err(PatinaError::NotFound(format!("project {dataset}")));
                };
                let info = self.project_info(dataset)?;
                let datasets = self.list_datasets(dataset).await?;
                let clinical = self.clinical_of(p)?;
                let scans = self.scans_of(p)?;
                let (slides, links): (Vec<String>, Vec<(String, String)>) = self.with(|c| {
                    let mut st =
                        c.prepare("SELECT slide_id FROM project_slide WHERE project_id = ?1")?;
                    let slides = st
                        .query_map([p], |r| Ok(r.get::<_, i64>(0)?.to_string()))?
                        .collect::<rusqlite::Result<_>>()?;
                    let mut st = c.prepare(
                        "SELECT ds.dataset_id, ds.slide_id FROM dataset_slide ds
                         JOIN dataset d ON d.id = ds.dataset_id WHERE d.project_id = ?1",
                    )?;
                    let links = st
                        .query_map([p], |r| {
                            Ok((
                                r.get::<_, i64>(0)?.to_string(),
                                r.get::<_, i64>(1)?.to_string(),
                            ))
                        })?
                        .collect::<rusqlite::Result<_>>()?;
                    Ok((slides, links))
                })?;
                self.with(|c| {
                    let tx = c.transaction()?;
                    let payload = json!({
                        "project": info, "datasets": datasets, "slides": slides, "links": links,
                        "clinical": clinical,
                        "scans": scans,
                        "files": self.files_of(&tx, &slides)?,
                    })
                    .to_string();
                    tx.execute(
                        "INSERT INTO trash (kind, name, payload, deleted_by, deleted_at, project_id)
                         VALUES ('project', ?1, ?2, ?3, ?4, NULL)",
                        params![info.name, payload, actor, t],
                    )?;
                    tx.execute("DELETE FROM trash WHERE project_id = ?1", [p])?;
                    tx.execute("DELETE FROM project WHERE id = ?1", [p])?;
                    tx.commit()
                })
            }
        }
    }

    async fn link_slides(
        &self,
        project: &ProjectId,
        dataset: &DatasetId,
        slides: &[SlideId],
    ) -> Result<usize> {
        let w = self.within(project)?;
        self.dataset(w, dataset)?;
        let ids = self.slide_ids(w, slides)?;
        let (actor, t) = (self.actor(), now());
        if w == Within::Library {
            let Within::Project(p) = self.within(dataset)? else {
                return Err(PatinaError::NotFound(format!("project {dataset}")));
            };
            return self.with(|c| {
                let tx = c.transaction()?;
                let n = Self::add_members(&tx, p, &ids, &actor, &t)?;
                tx.commit()?;
                Ok(n)
            });
        }
        let d = parse_id(dataset, "dataset")?;
        self.with(|c| {
            let tx = c.transaction()?;
            let mut n = 0;
            {
                let mut st = tx.prepare(
                    "INSERT OR IGNORE INTO dataset_slide (dataset_id, slide_id, created_by, created_at, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?4)",
                )?;
                for id in &ids {
                    n += st.execute(params![d, id, actor, t])?;
                }
                tx.execute(
                    "UPDATE dataset SET updated_at = ?2 WHERE id = ?1",
                    params![d, t],
                )?;
            }
            tx.commit()?;
            Ok(n)
        })
    }

    async fn unlink_slides(
        &self,
        project: &ProjectId,
        dataset: &DatasetId,
        slides: &[SlideId],
    ) -> Result<usize> {
        let w = self.within(project)?;
        self.dataset(w, dataset)?;
        let ids = self.slide_ids(w, slides)?;
        let t = now();
        if w == Within::Library {
            let Within::Project(p) = self.within(dataset)? else {
                return Err(PatinaError::NotFound(format!("project {dataset}")));
            };
            return self.with(|c| {
                let tx = c.transaction()?;
                let n = Self::remove_members(&tx, p, &ids, &t)?;
                tx.commit()?;
                Ok(n)
            });
        }
        let d = parse_id(dataset, "dataset")?;
        self.with(|c| {
            let tx = c.transaction()?;
            let mut n = 0;
            {
                let mut st = tx
                    .prepare("DELETE FROM dataset_slide WHERE dataset_id = ?1 AND slide_id = ?2")?;
                for id in &ids {
                    n += st.execute(params![d, id])?;
                }
                tx.execute(
                    "UPDATE dataset SET updated_at = ?2 WHERE id = ?1",
                    params![d, t],
                )?;
            }
            tx.commit()?;
            Ok(n)
        })
    }

    async fn add_slide(&self, project: &ProjectId, slide: NewSlide) -> Result<SlideId> {
        let w = self.within(project)?;
        if slide.uri.is_empty() {
            return Err(PatinaError::Backend("a slide needs a path or URL".into()));
        }
        let (actor, t) = (self.actor(), now());
        let (path, rel) = self.store_path(&slide.uri);
        let name = if slide.name.trim().is_empty() {
            Path::new(&slide.uri)
                .file_name()
                .map_or_else(|| slide.uri.clone(), |n| n.to_string_lossy().into_owned())
        } else {
            slide.name.trim().to_owned()
        };
        let id = self.with(|c| {
            let tx = c.transaction()?;
            // A file the store already knows is the same slide: it joins
            // the project with everything recorded about it.
            let id = match self.slide_by_uri(&tx, &slide.uri)? {
                Some(id) => id,
                None => {
                    let (x, y) = (slide.pixel_size.map(|p| p[0]), slide.pixel_size.map(|p| p[1]));
                    tx.execute(
                        "INSERT INTO slide (name, description, reader, series, pixel_size_x, pixel_size_y,
                             file_pixel_size_x, file_pixel_size_y, created_by, created_at, updated_at)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?5, ?6, ?7, ?8, ?8)",
                        params![name, slide.description, slide.reader, slide.series, x, y, actor, t],
                    )?;
                    let id = tx.last_insert_rowid();
                    tx.execute(
                        "INSERT INTO slide_file (slide_id, path, is_relative, role, created_by, created_at, updated_at)
                         VALUES (?1, ?2, ?3, 'main', ?4, ?5, ?5)",
                        params![id, path, rel, actor, t],
                    )?;
                    for (i, n) in slide.channel_names.iter().enumerate() {
                        tx.execute(
                            "INSERT INTO channel_name (slide_id, idx, name) VALUES (?1, ?2, ?3)",
                            params![id, i as i64, n],
                        )?;
                    }
                    id
                }
            };
            if let Within::Project(p) = w {
                Self::add_members(&tx, p, &[id], &actor, &t)?;
            }
            tx.commit()?;
            Ok(id)
        })?;
        // A public dataset's slide, added without a PHI check, is marked as
        // released by its publisher (never over a status already set).
        if let Some(ds) = patina_core::setup::marks_public(&slide)
            && self.phi_of(id)? == "unknown"
        {
            self.write_phi(
                &[id],
                patina_core::setup::PUBLIC_SOURCE,
                &format!("public dataset {ds}, added without a PHI check"),
                &actor,
            )?;
        }
        Ok(id.to_string())
    }

    async fn get_slide(&self, project: &ProjectId, slide: &SlideId) -> Result<Slide> {
        let w = self.within(project)?;
        let id = parse_id(slide, "slide")?;
        self.all_slides(w, Some(id))?
            .pop()
            .ok_or_else(|| PatinaError::NotFound(format!("slide {slide}")))
    }

    async fn query_slides(&self, project: &ProjectId, query: &SlideQuery) -> Result<Vec<Slide>> {
        let w = self.within(project)?;
        // Few slides have agent notes: with only those asked for (My work
        // does, for every project), the others need not be read.
        if query.filter.about_notes() {
            let ids: Vec<i64> = self.with(|c| {
                c.prepare("SELECT slide_id FROM note_set LIMIT 101")?
                    .query_map([], |r| r.get(0))?
                    .collect()
            })?;
            if ids.len() <= 100 {
                let mut slides = Vec::new();
                for id in ids {
                    slides.extend(self.all_slides(w, Some(id))?);
                }
                return Ok(query.apply(slides));
            }
        }
        Ok(query.apply(self.all_slides(w, None)?))
    }

    async fn update_slide(
        &self,
        project: &ProjectId,
        slide: &SlideId,
        update: SlideUpdate,
    ) -> Result<Slide> {
        let w = self.within(project)?;
        let id = self.slide_ids(w, std::slice::from_ref(slide))?[0];
        let t = now();
        self.with(|c| {
            let tx = c.transaction()?;
            if let Some(n) = update
                .name
                .as_deref()
                .map(str::trim)
                .filter(|n| !n.is_empty())
            {
                tx.execute("UPDATE slide SET name = ?2 WHERE id = ?1", params![id, n])?;
            }
            if let Some(d) = &update.description {
                tx.execute(
                    "UPDATE slide SET description = ?2 WHERE id = ?1",
                    params![id, d],
                )?;
            }
            if let Some(r) = &update.reader {
                tx.execute("UPDATE slide SET reader = ?2 WHERE id = ?1", params![id, r])?;
            }
            if let Some(p) = update.file_pixel_size {
                tx.execute(
                    "UPDATE slide SET file_pixel_size_x = ?2, file_pixel_size_y = ?3 WHERE id = ?1",
                    params![id, p[0], p[1]],
                )?;
                tx.execute(
                    "UPDATE slide SET pixel_size_x = ?2, pixel_size_y = ?3
                     WHERE id = ?1 AND pixel_size_overridden = 0",
                    params![id, p[0], p[1]],
                )?;
            }
            match update.pixel_size {
                Some(Some(p)) => {
                    tx.execute(
                        "UPDATE slide SET pixel_size_x = ?2, pixel_size_y = ?3,
                         pixel_size_overridden = 1 WHERE id = ?1",
                        params![id, p[0], p[1]],
                    )?;
                }
                Some(None) => {
                    tx.execute(
                        "UPDATE slide SET pixel_size_x = file_pixel_size_x,
                         pixel_size_y = file_pixel_size_y, pixel_size_overridden = 0 WHERE id = ?1",
                        [id],
                    )?;
                }
                None => {}
            }
            if let Some(names) = &update.channel_names {
                tx.execute("DELETE FROM channel_name WHERE slide_id = ?1", [id])?;
                for (i, n) in names.iter().enumerate() {
                    tx.execute(
                        "INSERT INTO channel_name (slide_id, idx, name) VALUES (?1, ?2, ?3)",
                        params![id, i as i64, n],
                    )?;
                }
            }
            tx.execute(
                "UPDATE slide SET updated_at = ?2 WHERE id = ?1",
                params![id, t],
            )?;
            tx.commit()
        })?;
        self.get_slide(project, slide).await
    }

    async fn remove_slides(&self, project: &ProjectId, slides: &[SlideId]) -> Result<usize> {
        let w = self.within(project)?;
        let ids = self.slide_ids(w, slides)?;
        let (actor, t) = (self.actor(), now());
        let mut n = 0;
        for (id, sid) in ids.iter().zip(slides) {
            let slide = self.get_slide(project, sid).await?;
            // In a project, the slide leaves the project. In the library,
            // or in a project file once no project holds it, the record
            // goes, with its annotations and display settings, to the trash.
            let others: i64 = match w {
                Within::Library => 0,
                Within::Project(p) => self.with(|c| {
                    c.query_row(
                        "SELECT COUNT(*) FROM project_slide WHERE slide_id = ?1 AND project_id != ?2",
                        params![id, p],
                        |r| r.get(0),
                    )
                })?,
            };
            let delete = w == Within::Library || (!self.library && others == 0);
            let payload = if delete {
                let ann = self.load_annotations(project, sid).await?;
                let display = self.load_display(project, sid).await?;
                let kept = self.whole_slide(*id, slide.clone(), ann, display)?;
                serde_json::to_value(&kept)
                    .map_err(|e| PatinaError::Backend(format!("a slide for the trash: {e}")))?
            } else {
                let mut datasets = self.list_datasets(project).await?;
                datasets.retain(|d| slide.datasets.contains(&d.id));
                json!({ "slide": slide, "datasets": datasets })
            };
            self.with(|c| {
                let tx = c.transaction()?;
                tx.execute(
                    "INSERT INTO trash (kind, name, payload, deleted_by, deleted_at, project_id)
                     VALUES ('slide', ?1, ?2, ?3, ?4, ?5)",
                    params![slide.name, payload.to_string(), actor, t, w.project()],
                )?;
                if delete {
                    Self::keep_parts(&tx, *id)?;
                    n += tx.execute("DELETE FROM slide WHERE id = ?1", [id])?;
                } else if let Within::Project(p) = w {
                    n += Self::remove_members(&tx, p, &[*id], &t)?;
                }
                tx.commit()
            })?;
        }
        Ok(n)
    }

    async fn list_tags(&self, project: &ProjectId) -> Result<Vec<Tag>> {
        let w = self.within(project)?;
        self.with(|c| {
            let mut st = c.prepare(&format!(
                "{} ORDER BY name COLLATE NOCASE",
                Self::tag_select(w)
            ))?;
            st.query_map([], tag_row)?.collect()
        })
    }

    async fn update_tag(
        &self,
        project: &ProjectId,
        tag: &str,
        name: Option<String>,
        description: Option<String>,
        colour: Option<Option<String>>,
    ) -> Result<Tag> {
        let w = self.within(project)?;
        let t = now();
        let actor = self.actor();
        self.with(|c| {
            let id = match self.find_tag(c, tag)? {
                Some(id) => id,
                None => {
                    c.execute(
                        "INSERT INTO tag (name, created_by, created_at, updated_at) VALUES (?1, ?2, ?3, ?3)",
                        params![tag.trim(), actor, t],
                    )?;
                    c.last_insert_rowid()
                }
            };
            if let Some(n) = name.as_deref().map(str::trim).filter(|n| !n.is_empty()) {
                c.execute("UPDATE tag SET name = ?2 WHERE id = ?1", params![id, n])?;
            }
            if let Some(d) = &description {
                c.execute("UPDATE tag SET description = ?2 WHERE id = ?1", params![id, d])?;
            }
            if let Some(col) = &colour {
                c.execute("UPDATE tag SET colour = ?2 WHERE id = ?1", params![id, col])?;
            }
            c.execute("UPDATE tag SET updated_at = ?2 WHERE id = ?1", params![id, t])?;
            // Read without the "used here" condition, so a tag used only
            // in other projects still comes back.
            c.query_row(
                &format!(
                    "SELECT t.id, t.name, t.description, t.colour, t.created_by, t.created_at,
                        t.updated_at, (SELECT COUNT(*) FROM slide_tag st WHERE st.tag_id = t.id AND {})
                     FROM tag t WHERE t.id = ?1",
                    w.slides("st.slide_id")
                ),
                [id],
                tag_row,
            )
        })
    }

    async fn delete_tag(&self, project: &ProjectId, tag: &str) -> Result<()> {
        let w = self.within(project)?;
        let (actor, t) = (self.actor(), now());
        let found = self.with(|c| {
            let Some(id) = self.find_tag(c, tag)? else {
                return Ok(false);
            };
            let tg = c.query_row(
                &format!(
                    "SELECT t.id, t.name, t.description, t.colour, t.created_by, t.created_at,
                        t.updated_at, (SELECT COUNT(*) FROM slide_tag st WHERE st.tag_id = t.id AND {})
                     FROM tag t WHERE t.id = ?1",
                    w.slides("st.slide_id")
                ),
                [id],
                tag_row,
            )?;
            let mut st = c.prepare(&format!(
                "SELECT slide_id FROM slide_tag WHERE tag_id = ?1 AND {}",
                w.slides("slide_id")
            ))?;
            let slides: Vec<String> = st
                .query_map([id], |r| Ok(r.get::<_, i64>(0)?.to_string()))?
                .collect::<rusqlite::Result<_>>()?;
            let files = self.files_of(c, &slides)?;
            let payload = json!({ "tag": tg, "slides": slides, "files": files }).to_string();
            let tx = c.unchecked_transaction()?;
            tx.execute(
                "INSERT INTO trash (kind, name, payload, deleted_by, deleted_at, project_id)
                 VALUES ('tag', ?1, ?2, ?3, ?4, ?5)",
                params![tg.name, payload, actor, t, w.project()],
            )?;
            // In a project, the tag comes off its slides; it is deleted
            // once no slide anywhere has it.
            tx.execute(
                &format!(
                    "DELETE FROM slide_tag WHERE tag_id = ?1 AND {}",
                    w.slides("slide_id")
                ),
                [id],
            )?;
            tx.execute(
                "DELETE FROM tag WHERE id = ?1
                 AND NOT EXISTS (SELECT 1 FROM slide_tag WHERE tag_id = ?1)",
                [id],
            )?;
            tx.commit()?;
            Ok(true)
        })?;
        if found {
            Ok(())
        } else {
            Err(PatinaError::NotFound(format!("tag {tag}")))
        }
    }

    async fn tag_slides(
        &self,
        project: &ProjectId,
        slides: &[SlideId],
        add: &[String],
        remove: &[String],
    ) -> Result<()> {
        let w = self.within(project)?;
        let ids = self.slide_ids(w, slides)?;
        let (actor, t) = (self.actor(), now());
        self.with(|c| {
            let tx = c.transaction()?;
            for name in add.iter().map(|s| s.trim()).filter(|s| !s.is_empty()) {
                let tag = match self.tag_id(&tx, name)? {
                    Some(id) => id,
                    None => {
                        tx.execute(
                            "INSERT INTO tag (name, created_by, created_at, updated_at) VALUES (?1, ?2, ?3, ?3)",
                            params![name, actor, t],
                        )?;
                        tx.last_insert_rowid()
                    }
                };
                let mut st = tx.prepare(
                    "INSERT OR IGNORE INTO slide_tag (slide_id, tag_id, created_by, created_at, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?4)",
                )?;
                for id in &ids {
                    st.execute(params![id, tag, actor, t])?;
                }
            }
            for name in remove {
                if let Some(tag) = self.tag_id(&tx, name.trim())? {
                    let mut st =
                        tx.prepare("DELETE FROM slide_tag WHERE slide_id = ?1 AND tag_id = ?2")?;
                    for id in &ids {
                        st.execute(params![id, tag])?;
                    }
                }
            }
            Self::touch_slides(&tx, &ids, &t)?;
            tx.commit()
        })
    }

    async fn set_metadata(
        &self,
        project: &ProjectId,
        slides: &[SlideId],
        source: &str,
        pairs: &[(String, String)],
    ) -> Result<()> {
        let w = self.within(project)?;
        let ids = self.slide_ids(w, slides)?;
        let (actor, t) = (self.actor(), now());
        self.with(|c| {
            let tx = c.transaction()?;
            for id in &ids {
                set_pairs(&tx, *id, source, pairs, &actor, &t)?;
            }
            Self::touch_slides(&tx, &ids, &t)?;
            tx.commit()
        })
    }

    async fn remove_metadata(
        &self,
        project: &ProjectId,
        slides: &[SlideId],
        source: Option<&str>,
        keys: &[String],
    ) -> Result<usize> {
        let w = self.within(project)?;
        let ids = self.slide_ids(w, slides)?;
        let t = now();
        self.with(|c| {
            let tx = c.transaction()?;
            let mut n = 0;
            for id in &ids {
                for k in keys {
                    n += match source {
                        Some(s) => tx.execute(
                            "DELETE FROM slide_kv WHERE slide_id = ?1 AND key = ?2 AND source = ?3",
                            params![id, k, s],
                        )?,
                        None => tx.execute(
                            "DELETE FROM slide_kv WHERE slide_id = ?1 AND key = ?2",
                            params![id, k],
                        )?,
                    };
                }
            }
            Self::touch_slides(&tx, &ids, &t)?;
            tx.commit()?;
            Ok(n)
        })
    }

    async fn replace_metadata_source(
        &self,
        project: &ProjectId,
        source: &str,
        rows: &[(SlideId, Vec<(String, String)>)],
    ) -> Result<()> {
        let w = self.within(project)?;
        let ids = self.slide_ids(w, &rows.iter().map(|(s, _)| s.clone()).collect::<Vec<_>>())?;
        let (actor, t) = (self.actor(), now());
        self.with(|c| {
            let tx = c.transaction()?;
            // Only this project's slides: the same CSV name imported into
            // another project keeps what it wrote there.
            tx.execute(
                &format!(
                    "DELETE FROM slide_kv WHERE source = ?1 AND {}",
                    w.slides("slide_id")
                ),
                [source],
            )?;
            for (id, (_, pairs)) in ids.iter().zip(rows) {
                set_pairs(&tx, *id, source, pairs, &actor, &t)?;
            }
            Self::touch_slides(&tx, &ids, &t)?;
            tx.commit()
        })
    }

    async fn load_display(
        &self,
        project: &ProjectId,
        slide: &SlideId,
    ) -> Result<Option<DisplaySettings>> {
        let w = self.within(project)?;
        let id = self.slide_ids(w, std::slice::from_ref(slide))?[0];
        let json: Option<String> = self.with(|c| {
            c.query_row(
                "SELECT json FROM display_settings WHERE slide_id = ?1",
                [id],
                |r| r.get(0),
            )
            .optional()
        })?;
        Ok(json.and_then(|j| serde_json::from_str(&j).ok()))
    }

    async fn save_display(
        &self,
        project: &ProjectId,
        slides: &[SlideId],
        settings: Option<&DisplaySettings>,
    ) -> Result<()> {
        let w = self.within(project)?;
        let ids = self.slide_ids(w, slides)?;
        let (actor, t) = (self.actor(), now());
        let json = settings.map(|s| serde_json::to_string(s).unwrap_or_default());
        self.with(|c| {
            let tx = c.transaction()?;
            for id in &ids {
                match &json {
                    Some(j) => tx.execute(
                        "INSERT INTO display_settings (slide_id, json, created_by, created_at, updated_at)
                         VALUES (?1, ?2, ?3, ?4, ?4)
                         ON CONFLICT (slide_id) DO UPDATE SET json = ?2, updated_at = ?4",
                        params![id, j, actor, t],
                    )?,
                    None => tx.execute("DELETE FROM display_settings WHERE slide_id = ?1", [id])?,
                };
            }
            tx.commit()
        })
    }

    async fn thumbnail(&self, project: &ProjectId, slide: &SlideId) -> Result<Option<Vec<u8>>> {
        let w = self.within(project)?;
        let id = parse_id(slide, "slide")?;
        Ok(self
            .with(|c| {
                c.query_row(
                    &format!(
                        "SELECT thumbnail FROM slide WHERE id = ?1 AND {}",
                        w.slides("id")
                    ),
                    [id],
                    |r| r.get(0),
                )
                .optional()
            })?
            .flatten())
    }

    async fn set_thumbnail(&self, project: &ProjectId, slide: &SlideId, png: &[u8]) -> Result<()> {
        let w = self.within(project)?;
        let id = self.slide_ids(w, std::slice::from_ref(slide))?[0];
        self.with(|c| {
            c.execute(
                "UPDATE slide SET thumbnail = ?2 WHERE id = ?1",
                params![id, png],
            )
        })?;
        Ok(())
    }

    async fn list_trash(&self, project: &ProjectId) -> Result<Vec<TrashEntry>> {
        let w = self.within(project)?;
        let filter = match w {
            Within::Library => String::new(),
            Within::Project(p) => format!(" WHERE project_id = {p}"),
        };
        self.with(|c| {
            let mut st = c.prepare(&format!(
                "SELECT id, kind, name, payload, deleted_by, deleted_at FROM trash{filter} ORDER BY id"
            ))?;
            st.query_map([], |r| {
                let p: String = r.get(3)?;
                Ok(TrashEntry {
                    id: r.get::<_, i64>(0)?.to_string(),
                    kind: r.get(1)?,
                    name: r.get(2)?,
                    payload: serde_json::from_str(&p).unwrap_or(Value::Null),
                    deleted_by: r.get(4)?,
                    deleted_at: r.get(5)?,
                })
            })?
            .collect()
        })
    }

    async fn restore(&self, project: &ProjectId, entry: &str) -> Result<Restored> {
        self.put_back(project, entry)
    }

    async fn relink(&self, project: &ProjectId, from: &str, to: &str) -> Result<usize> {
        let w = self.within(project)?;
        if from.is_empty() {
            return Ok(0);
        }
        let t = now();
        let files: Vec<(i64, String, bool)> = self.with(|c| {
            let mut st = c.prepare(&format!(
                "SELECT id, path, is_relative FROM slide_file WHERE {}",
                w.slides("slide_id")
            ))?;
            st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect()
        })?;
        let mut n = 0;
        for (id, path, rel) in files {
            let full = self.resolve(&path, rel);
            if let Some(rest) = full.strip_prefix(from) {
                let (p, r) = self.store_path(&format!("{to}{rest}"));
                self.with(|c| {
                    c.execute(
                        "UPDATE slide_file SET path = ?2, is_relative = ?3, updated_at = ?4 WHERE id = ?1",
                        params![id, p, r, t],
                    )
                })?;
                n += 1;
            }
        }
        Ok(n)
    }

    async fn list_registrations(&self, project: &ProjectId) -> Result<Vec<RegistrationRecord>> {
        // A project sees the registrations between its own slides.
        let w = self.within(project)?;
        let sql = format!(
            "SELECT id, json, revision, created_by, created_at, updated_at
             FROM registration WHERE {} AND {} ORDER BY id",
            w.slides("fixed_id"),
            w.slides("moving_id")
        );
        let rows: Vec<(i64, String, i64, String, String, String)> = self.with(|c| {
            let mut st = c.prepare(&sql)?;
            st.query_map([], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            })?
            .collect()
        })?;
        let mut out = Vec::with_capacity(rows.len());
        for (id, json, rev, by, at, up) in rows {
            let mut r: RegistrationRecord = serde_json::from_str(&json).map_err(|e| {
                PatinaError::Backend(format!("registration {id} is unreadable: {e}"))
            })?;
            r.id = id.to_string();
            r.revision = rev as u64;
            r.created_by = by;
            r.created_at = at;
            r.updated_at = up;
            out.push(r);
        }
        Ok(out)
    }

    async fn save_registration(
        &self,
        project: &ProjectId,
        record: &RegistrationRecord,
    ) -> Result<RegistrationRecord> {
        let w = self.within(project)?;
        let fixed = parse_id(&record.fixed, "slide")?;
        let moving = parse_id(&record.moving, "slide")?;
        self.both_in_project(&w, [fixed, moving])?;
        let (actor, t) = (self.actor(), now());
        let mut stored = record.clone();
        stored.id = String::new();
        let json = serde_json::to_string(&stored)
            .map_err(|e| PatinaError::Backend(format!("registration: {e}")))?;
        let id = if record.id.is_empty() {
            self.with(|c| {
                c.execute(
                    "INSERT INTO registration
                     (fixed_id, moving_id, method, json, revision, created_by, created_at, updated_at)
                     VALUES (?1, ?2, ?3, ?4, 1, ?5, ?6, ?6)",
                    params![fixed, moving, record.method, json, actor, t],
                )?;
                Ok(c.last_insert_rowid())
            })?
        } else {
            let id = parse_id(&record.id, "registration")?;
            let n = self.with(|c| {
                c.execute(
                    "UPDATE registration SET fixed_id = ?2, moving_id = ?3, method = ?4, json = ?5,
                     revision = revision + 1, updated_at = ?6 WHERE id = ?1",
                    params![id, fixed, moving, record.method, json, t],
                )
            })?;
            if n == 0 {
                return Err(PatinaError::NotFound(format!("registration {id}")));
            }
            id
        };
        self.list_registrations(project)
            .await?
            .into_iter()
            .find(|r| r.id == id.to_string())
            .ok_or_else(|| PatinaError::NotFound(format!("registration {id}")))
    }

    async fn delete_registration(&self, project: &ProjectId, id: &RegistrationId) -> Result<()> {
        let w = self.within(project)?;
        let key = parse_id(id, "registration")?;
        let sql = format!(
            "DELETE FROM registration WHERE id = ?1 AND {} AND {}",
            w.slides("fixed_id"),
            w.slides("moving_id")
        );
        let n = self.with(|c| c.execute(&sql, [key]))?;
        if n == 0 {
            return Err(PatinaError::NotFound(format!("registration {id}")));
        }
        Ok(())
    }

    async fn list_clinical(&self, project: &ProjectId) -> Result<Vec<Table>> {
        match self.within(project)? {
            Within::Project(p) => self.clinical_of(p),
            Within::Library => Ok(Vec::new()),
        }
    }

    async fn save_clinical(&self, project: &ProjectId, table: &Table) -> Result<Table> {
        let Within::Project(p) = self.within(project)? else {
            return Err(PatinaError::Unsupported(
                "patient data belongs to a project, not to the library: open a project first"
                    .into(),
            ));
        };
        table.check().map_err(PatinaError::Backend)?;
        let old = self.clinical_of(p)?.into_iter().find(|t| t.id == table.id);
        let stored = table.stored(old.as_ref(), &self.actor(), &now());
        self.with(|c| put_clinical(c, p, &stored))?;
        Ok(stored)
    }

    async fn delete_clinical(&self, project: &ProjectId, id: &str) -> Result<()> {
        let gone = || PatinaError::NotFound(format!("patient data {id}"));
        let Within::Project(p) = self.within(project)? else {
            return Err(gone());
        };
        let n = self.with(|c| {
            c.execute(
                "DELETE FROM clinical_table WHERE project_id = ?1 AND id = ?2",
                params![p, id],
            )
        })?;
        if n == 0 { Err(gone()) } else { Ok(()) }
    }

    async fn list_scans(&self, project: &ProjectId) -> Result<Vec<ScanSet>> {
        match self.within(project)? {
            Within::Project(p) => self.scans_of(p),
            Within::Library => Ok(Vec::new()),
        }
    }

    async fn save_scans(&self, project: &ProjectId, set: &ScanSet) -> Result<ScanSet> {
        let Within::Project(p) = self.within(project)? else {
            return Err(PatinaError::Unsupported(
                "these scans belong to a project, not to the library: open a project first".into(),
            ));
        };
        set.check().map_err(PatinaError::Backend)?;
        let old = self
            .scans_of(p)?
            .into_iter()
            .find(|t| t.catalog == set.catalog);
        let stored = set.stored(old.as_ref(), &self.actor(), &now());
        self.with(|c| put_scans(c, p, &stored))?;
        Ok(stored)
    }

    async fn delete_scans(&self, project: &ProjectId, catalog: &str) -> Result<()> {
        let gone = || PatinaError::NotFound(format!("scans of {catalog}"));
        let Within::Project(p) = self.within(project)? else {
            return Err(gone());
        };
        let n = self.with(|c| {
            c.execute(
                "DELETE FROM scan_set WHERE project_id = ?1 AND id = ?2",
                params![p, catalog],
            )
        })?;
        if n == 0 { Err(gone()) } else { Ok(()) }
    }

    async fn list_check_points(&self, project: &ProjectId) -> Result<Vec<CheckPoints>> {
        let w = self.within(project)?;
        let sql = format!(
            "SELECT fixed_id, moving_id, json FROM check_points WHERE {} AND {}",
            w.slides("fixed_id"),
            w.slides("moving_id")
        );
        let rows: Vec<(i64, i64, String)> = self.with(|c| {
            let mut st = c.prepare(&sql)?;
            st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect()
        })?;
        rows.into_iter()
            .map(|(fixed, moving, json)| {
                Ok(CheckPoints {
                    fixed: fixed.to_string(),
                    moving: moving.to_string(),
                    points: serde_json::from_str(&json).map_err(|e| {
                        PatinaError::Backend(format!("the check points are unreadable: {e}"))
                    })?,
                })
            })
            .collect()
    }

    async fn save_check_points(&self, project: &ProjectId, check: &CheckPoints) -> Result<()> {
        let w = self.within(project)?;
        let fixed = parse_id(&check.fixed, "slide")?;
        let moving = parse_id(&check.moving, "slide")?;
        self.both_in_project(&w, [fixed, moving])?;
        let (actor, t) = (self.actor(), now());
        let json = serde_json::to_string(&check.points)
            .map_err(|e| PatinaError::Backend(format!("check points: {e}")))?;
        self.with(|c| {
            let tx = c.transaction()?;
            tx.execute(
                "DELETE FROM check_points WHERE (fixed_id = ?1 AND moving_id = ?2)
                 OR (fixed_id = ?2 AND moving_id = ?1)",
                [fixed, moving],
            )?;
            if !check.points.is_empty() {
                tx.execute(
                    "INSERT INTO check_points (fixed_id, moving_id, json, updated_by, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![fixed, moving, json, actor, t],
                )?;
            }
            tx.commit()
        })
    }
}

fn set_pairs(
    tx: &rusqlite::Transaction<'_>,
    id: i64,
    source: &str,
    pairs: &[(String, String)],
    actor: &str,
    t: &str,
) -> rusqlite::Result<()> {
    let mut pos: i64 = tx.query_row(
        "SELECT COALESCE(MAX(position), -1) + 1 FROM slide_kv WHERE slide_id = ?1 AND source = ?2",
        params![id, source],
        |r| r.get(0),
    )?;
    for (k, v) in pairs {
        let k = k.trim();
        if k.is_empty() {
            continue;
        }
        let changed = tx.execute(
            "UPDATE slide_kv SET value = ?4, updated_at = ?5
             WHERE slide_id = ?1 AND source = ?2 AND key = ?3",
            params![id, source, k, v, t],
        )?;
        if changed == 0 {
            tx.execute(
                "INSERT INTO slide_kv (slide_id, source, position, key, value, created_by, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)",
                params![id, source, pos, k, v, actor, t],
            )?;
            pos += 1;
        }
    }
    Ok(())
}
