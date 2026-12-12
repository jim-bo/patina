//! Local Patina projects.
//!
//! A project is one SQLite file (`*.patina`) that the person owns, like a
//! QuPath project folder, organised like OMERO: project > dataset > slide,
//! with project-wide tags, key-value metadata with a source, display
//! settings and annotations per slide. Slide files stay where they are and
//! are never moved or deleted; paths inside the project's folder are stored
//! relative to it, so the project and its slides can move together.
//!
//! [`LocalStore`] is the [`ProjectStore`] for one such file. A future server
//! implements the same trait, so the app treats both alike.
//!
//! [`qupath`] imports a QuPath `project.qpproj`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use async_trait::async_trait;
use patina_core::project::{
    AnnotationSet, Dataset, DatasetId, Details, DisplaySettings, KeyValue, NewSlide, ProjectId,
    ProjectInfo, ProjectStore, RegistrationId, RegistrationRecord, Slide, SlideId, SlideQuery,
    SlideRef, SlideUpdate, Tag, TrashEntry,
};
use patina_core::{PatinaError, Result};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

pub mod qupath;

/// The file extension of a Patina project.
pub const EXTENSION: &str = "patina";

/// Bumped when the schema changes; [`LocalStore::open`] migrates older files.
pub const SCHEMA_VERSION: i64 = 1;

const SCHEMA: &str = r#"
CREATE TABLE project (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    uuid TEXT NOT NULL,
    name TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    schema_version INTEGER NOT NULL,
    created_by TEXT NOT NULL, created_at TEXT NOT NULL, updated_at TEXT NOT NULL
);
CREATE TABLE dataset (
    id INTEGER PRIMARY KEY,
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
    deleted_at TEXT NOT NULL
);
CREATE INDEX slide_kv_key ON slide_kv(key);
CREATE INDEX dataset_slide_slide ON dataset_slide(slide_id);
CREATE INDEX slide_tag_tag ON slide_tag(tag_id);
"#;

fn db(e: rusqlite::Error) -> PatinaError {
    PatinaError::Backend(format!("project database: {e}"))
}

fn parse_id(id: &str, what: &str) -> Result<i64> {
    id.parse()
        .map_err(|_| PatinaError::NotFound(format!("{what} {id}")))
}

fn now() -> String {
    patina_core::time::now_rfc3339().unwrap_or_default()
}

/// One project file.
pub struct LocalStore {
    conn: Mutex<Connection>,
    /// The project file, or `None` for an in-memory project (tests).
    path: Option<PathBuf>,
    /// The folder relative paths are resolved against.
    base: Option<PathBuf>,
    uuid: String,
    /// Who `created_by` names: the person's login, `agent` or `script`.
    actor: Mutex<String>,
}

impl LocalStore {
    /// Create a new project file. Fails if `path` exists.
    pub fn create(path: impl AsRef<Path>, name: &str, user: &str) -> Result<Self> {
        let path = path.as_ref();
        if path.exists() {
            return Err(PatinaError::Backend(format!(
                "{} already exists",
                path.display()
            )));
        }
        let conn = Connection::open(path).map_err(db)?;
        Self::init(conn, Some(path.to_path_buf()), name, user)
    }

    /// Open an existing project file.
    pub fn open(path: impl AsRef<Path>, user: &str) -> Result<Self> {
        let path = path.as_ref();
        if !path.is_file() {
            return Err(PatinaError::NotFound(path.display().to_string()));
        }
        let conn = Connection::open(path).map_err(db)?;
        Self::setup(&conn)?;
        let (uuid, version): (String, i64) = conn
            .query_row("SELECT uuid, schema_version FROM project", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .map_err(|e| {
                PatinaError::Backend(format!("{} is not a Patina project: {e}", path.display()))
            })?;
        if version > SCHEMA_VERSION {
            return Err(PatinaError::Unsupported(format!(
                "{} was made by a newer Patina (schema {version})",
                path.display()
            )));
        }
        Ok(Self {
            conn: Mutex::new(conn),
            base: path.parent().map(Path::to_path_buf),
            path: Some(path.to_path_buf()),
            uuid,
            actor: Mutex::new(user.to_owned()),
        })
    }

    /// A project that lives only in memory, for tests and scratch work.
    pub fn in_memory(name: &str, user: &str) -> Result<Self> {
        let conn = Connection::open_in_memory().map_err(db)?;
        Self::init(conn, None, name, user)
    }

    fn setup(conn: &Connection) -> Result<()> {
        conn.execute_batch(
            "PRAGMA foreign_keys = ON; PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL;",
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
            CREATE TABLE IF NOT EXISTS registration (
                id INTEGER PRIMARY KEY,
                fixed_id INTEGER NOT NULL REFERENCES slide(id) ON DELETE CASCADE,
                moving_id INTEGER NOT NULL REFERENCES slide(id) ON DELETE CASCADE,
                method TEXT NOT NULL,
                json TEXT NOT NULL,
                revision INTEGER NOT NULL,
                created_by TEXT NOT NULL, created_at TEXT NOT NULL, updated_at TEXT NOT NULL
            );",
        )
        .map_err(db)
    }

    fn init(conn: Connection, path: Option<PathBuf>, name: &str, user: &str) -> Result<Self> {
        Self::setup(&conn)?;
        conn.execute_batch(SCHEMA).map_err(db)?;
        let uuid = new_uuid();
        let t = now();
        conn.execute(
            "INSERT INTO project (id, uuid, name, schema_version, created_by, created_at, updated_at)
             VALUES (1, ?1, ?2, ?3, ?4, ?5, ?5)",
            params![uuid, name, SCHEMA_VERSION, user, t],
        )
        .map_err(db)?;
        Ok(Self {
            conn: Mutex::new(conn),
            base: path
                .as_deref()
                .and_then(Path::parent)
                .map(Path::to_path_buf),
            path,
            uuid,
            actor: Mutex::new(user.to_owned()),
        })
    }

    /// The project file.
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// The project's id, a UUID stored in the file.
    pub fn id(&self) -> &str {
        &self.uuid
    }

    /// Set who the next changes are recorded as made by.
    pub fn set_actor(&self, actor: &str) {
        *self.actor.lock().expect("actor lock") = actor.to_owned();
    }

    pub fn actor(&self) -> String {
        self.actor.lock().expect("actor lock").clone()
    }

    fn check(&self, project: &ProjectId) -> Result<()> {
        if project == &self.uuid {
            Ok(())
        } else {
            Err(PatinaError::NotFound(format!("project {project}")))
        }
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

    fn project_info(&self) -> Result<ProjectInfo> {
        self.with(|c| {
            c.query_row(
                "SELECT name, description, created_by, created_at, updated_at FROM project",
                [],
                |r| {
                    Ok(ProjectInfo {
                        id: self.uuid.clone(),
                        name: r.get(0)?,
                        description: r.get(1)?,
                        details: Details {
                            created_by: r.get(2)?,
                            created_at: r.get(3)?,
                            updated_at: r.get(4)?,
                        },
                    })
                },
            )
        })
    }

    fn dataset(&self, id: i64) -> Result<Dataset> {
        self.with(|c| {
            c.query_row(
                "SELECT d.id, d.name, d.description, d.created_by, d.created_at, d.updated_at,
                        (SELECT COUNT(*) FROM dataset_slide WHERE dataset_id = d.id)
                 FROM dataset d WHERE d.id = ?1",
                [id],
                dataset_row,
            )
            .optional()
        })?
        .ok_or_else(|| PatinaError::NotFound(format!("dataset {id}")))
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

    /// Every slide with its files, links, tags, metadata and channel names.
    fn all_slides(&self, only: Option<i64>) -> Result<Vec<Slide>> {
        self.with(|c| {
            let mut slides: BTreeMap<i64, Slide> = BTreeMap::new();
            let filter = only.map_or(String::new(), |id| format!(" WHERE id = {id}"));
            let mut st = c.prepare(&format!(
                "SELECT id, name, description, reader, series, pixel_size_x, pixel_size_y,
                        pixel_size_overridden, thumbnail IS NOT NULL, annotation_counts,
                        created_by, created_at, updated_at FROM slide{filter}"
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
            let mut st = c.prepare(&format!(
                "SELECT slide_id, dataset_id FROM dataset_slide{} ORDER BY dataset_id",
                sid("slide_id")
            ))?;
            for row in st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))? {
                let (id, d) = row?;
                if let Some(s) = slides.get_mut(&id) {
                    s.datasets.push(d.to_string());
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

    fn slide_ids(&self, slides: &[SlideId]) -> Result<Vec<i64>> {
        let ids: Vec<i64> = slides
            .iter()
            .map(|s| parse_id(s, "slide"))
            .collect::<Result<_>>()?;
        let known: usize = self.with(|c| {
            let mut st = c.prepare("SELECT 1 FROM slide WHERE id = ?1")?;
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

const TAG_SELECT: &str = "SELECT t.id, t.name, t.description, t.colour, t.created_by, t.created_at,
    t.updated_at, (SELECT COUNT(*) FROM slide_tag WHERE tag_id = t.id) FROM tag t";

/// A random UUID v4 from the clock, the process id and a counter.
fn new_uuid() -> String {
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

/// Annotation counts by class name from a GeoJSON `FeatureCollection`.
fn count_classes(features: &Value) -> BTreeMap<String, usize> {
    let mut m = BTreeMap::new();
    for f in features["features"].as_array().into_iter().flatten() {
        let class = f["properties"]["classification"]["name"]
            .as_str()
            .unwrap_or("")
            .to_owned();
        *m.entry(class).or_insert(0) += 1;
    }
    m
}

#[async_trait]
impl ProjectStore for LocalStore {
    fn display_name(&self) -> &str {
        "This computer"
    }

    async fn list_projects(&self) -> Result<Vec<ProjectInfo>> {
        Ok(vec![self.project_info()?])
    }

    async fn list_slides(&self, project: &ProjectId) -> Result<Vec<SlideRef>> {
        self.check(project)?;
        Ok(self.all_slides(None)?.iter().map(Slide::as_ref).collect())
    }

    async fn load_annotations(
        &self,
        project: &ProjectId,
        slide: &SlideId,
    ) -> Result<AnnotationSet> {
        self.check(project)?;
        let id = parse_id(slide, "slide")?;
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
        self.check(project)?;
        let id = self.slide_ids(std::slice::from_ref(slide))?[0];
        let actor = self.actor();
        let t = now();
        let counts = serde_json::to_string(&count_classes(&features)).unwrap_or_default();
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
        self.check(project)?;
        let id = parse_id(slide, "slide")?;
        self.with(|c| {
            c.query_row(
                "SELECT data FROM detection_set WHERE slide_id = ?1",
                [id],
                |r| r.get(0),
            )
            .optional()
        })
    }

    async fn save_detections(
        &self,
        project: &ProjectId,
        slide: &SlideId,
        data: Option<Vec<u8>>,
    ) -> Result<()> {
        self.check(project)?;
        let id = self.slide_ids(std::slice::from_ref(slide))?[0];
        let actor = self.actor();
        let t = now();
        self.with(|c| {
            match data {
                None => c.execute("DELETE FROM detection_set WHERE slide_id = ?1", [id])?,
                Some(d) => c.execute(
                    "INSERT INTO detection_set (slide_id, data, created_by, created_at, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?4)
                     ON CONFLICT (slide_id) DO UPDATE SET data = ?2, updated_at = ?4",
                    params![id, d, actor, t],
                )?,
            };
            Ok(())
        })
    }

    async fn update_project(
        &self,
        project: &ProjectId,
        name: Option<String>,
        description: Option<String>,
    ) -> Result<ProjectInfo> {
        self.check(project)?;
        let t = now();
        self.with(|c| {
            if let Some(n) = &name {
                c.execute(
                    "UPDATE project SET name = ?1, updated_at = ?2",
                    params![n, t],
                )?;
            }
            if let Some(d) = &description {
                c.execute(
                    "UPDATE project SET description = ?1, updated_at = ?2",
                    params![d, t],
                )?;
            }
            Ok(())
        })?;
        self.project_info()
    }

    async fn list_datasets(&self, project: &ProjectId) -> Result<Vec<Dataset>> {
        self.check(project)?;
        self.with(|c| {
            let mut st = c.prepare(
                "SELECT d.id, d.name, d.description, d.created_by, d.created_at, d.updated_at,
                        (SELECT COUNT(*) FROM dataset_slide WHERE dataset_id = d.id)
                 FROM dataset d ORDER BY d.sort_order, d.name COLLATE NOCASE, d.id",
            )?;
            st.query_map([], dataset_row)?.collect()
        })
    }

    async fn create_dataset(
        &self,
        project: &ProjectId,
        name: &str,
        description: &str,
    ) -> Result<Dataset> {
        self.check(project)?;
        let name = name.trim();
        if name.is_empty() {
            return Err(PatinaError::Backend("a dataset needs a name".into()));
        }
        let (actor, t) = (self.actor(), now());
        let id = self.with(|c| {
            c.execute(
                "INSERT INTO dataset (name, description, created_by, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?4)",
                params![name, description, actor, t],
            )?;
            Ok(c.last_insert_rowid())
        })?;
        self.dataset(id)
    }

    async fn update_dataset(
        &self,
        project: &ProjectId,
        dataset: &DatasetId,
        name: Option<String>,
        description: Option<String>,
    ) -> Result<Dataset> {
        self.check(project)?;
        let id = parse_id(dataset, "dataset")?;
        self.dataset(id)?;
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
        self.dataset(id)
    }

    async fn delete_dataset(&self, project: &ProjectId, dataset: &DatasetId) -> Result<()> {
        self.check(project)?;
        let id = parse_id(dataset, "dataset")?;
        let d = self.dataset(id)?;
        let (actor, t) = (self.actor(), now());
        let members: Vec<String> = self.with(|c| {
            let mut st = c.prepare("SELECT slide_id FROM dataset_slide WHERE dataset_id = ?1")?;
            st.query_map([id], |r| Ok(r.get::<_, i64>(0)?.to_string()))?
                .collect()
        })?;
        let payload = json!({ "dataset": d, "slides": members }).to_string();
        self.with(|c| {
            let tx = c.transaction()?;
            tx.execute(
                "INSERT INTO trash (kind, name, payload, deleted_by, deleted_at)
                 VALUES ('dataset', ?1, ?2, ?3, ?4)",
                params![d.name, payload, actor, t],
            )?;
            // Links go with the dataset (ON DELETE CASCADE); slides stay.
            tx.execute("DELETE FROM dataset WHERE id = ?1", [id])?;
            tx.commit()
        })
    }

    async fn link_slides(
        &self,
        project: &ProjectId,
        dataset: &DatasetId,
        slides: &[SlideId],
    ) -> Result<usize> {
        self.check(project)?;
        let d = parse_id(dataset, "dataset")?;
        self.dataset(d)?;
        let ids = self.slide_ids(slides)?;
        let (actor, t) = (self.actor(), now());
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
        self.check(project)?;
        let d = parse_id(dataset, "dataset")?;
        self.dataset(d)?;
        let ids = self.slide_ids(slides)?;
        let t = now();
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
        self.check(project)?;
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
            tx.commit()?;
            Ok(id)
        })?;
        Ok(id.to_string())
    }

    async fn get_slide(&self, project: &ProjectId, slide: &SlideId) -> Result<Slide> {
        self.check(project)?;
        let id = parse_id(slide, "slide")?;
        self.all_slides(Some(id))?
            .pop()
            .ok_or_else(|| PatinaError::NotFound(format!("slide {slide}")))
    }

    async fn query_slides(&self, project: &ProjectId, query: &SlideQuery) -> Result<Vec<Slide>> {
        self.check(project)?;
        Ok(query.apply(self.all_slides(None)?))
    }

    async fn update_slide(
        &self,
        project: &ProjectId,
        slide: &SlideId,
        update: SlideUpdate,
    ) -> Result<Slide> {
        self.check(project)?;
        let id = self.slide_ids(std::slice::from_ref(slide))?[0];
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
        self.check(project)?;
        let ids = self.slide_ids(slides)?;
        let (actor, t) = (self.actor(), now());
        let mut n = 0;
        for (id, sid) in ids.iter().zip(slides) {
            let slide = self.get_slide(project, sid).await?;
            let ann = self.load_annotations(project, sid).await?;
            let display = self.load_display(project, sid).await?;
            let payload = json!({ "slide": slide, "annotations": ann, "display": display });
            self.with(|c| {
                let tx = c.transaction()?;
                tx.execute(
                    "INSERT INTO trash (kind, name, payload, deleted_by, deleted_at)
                     VALUES ('slide', ?1, ?2, ?3, ?4)",
                    params![slide.name, payload.to_string(), actor, t],
                )?;
                n += tx.execute("DELETE FROM slide WHERE id = ?1", [id])?;
                tx.commit()
            })?;
        }
        Ok(n)
    }

    async fn list_tags(&self, project: &ProjectId) -> Result<Vec<Tag>> {
        self.check(project)?;
        self.with(|c| {
            let mut st = c.prepare(&format!("{TAG_SELECT} ORDER BY t.name COLLATE NOCASE"))?;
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
        self.check(project)?;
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
            c.query_row(&format!("{TAG_SELECT} WHERE t.id = ?1"), [id], tag_row)
        })
    }

    async fn delete_tag(&self, project: &ProjectId, tag: &str) -> Result<()> {
        self.check(project)?;
        let (actor, t) = (self.actor(), now());
        let found = self.with(|c| {
            let Some(id) = self.find_tag(c, tag)? else {
                return Ok(false);
            };
            let tg = c.query_row(&format!("{TAG_SELECT} WHERE t.id = ?1"), [id], tag_row)?;
            let mut st = c.prepare("SELECT slide_id FROM slide_tag WHERE tag_id = ?1")?;
            let slides: Vec<String> = st
                .query_map([id], |r| Ok(r.get::<_, i64>(0)?.to_string()))?
                .collect::<rusqlite::Result<_>>()?;
            let payload = json!({ "tag": tg, "slides": slides }).to_string();
            let tx = c.unchecked_transaction()?;
            tx.execute(
                "INSERT INTO trash (kind, name, payload, deleted_by, deleted_at)
                 VALUES ('tag', ?1, ?2, ?3, ?4)",
                params![tg.name, payload, actor, t],
            )?;
            tx.execute("DELETE FROM tag WHERE id = ?1", [id])?;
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
        self.check(project)?;
        let ids = self.slide_ids(slides)?;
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
        self.check(project)?;
        let ids = self.slide_ids(slides)?;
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
        self.check(project)?;
        let ids = self.slide_ids(slides)?;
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
        self.check(project)?;
        let ids = self.slide_ids(&rows.iter().map(|(s, _)| s.clone()).collect::<Vec<_>>())?;
        let (actor, t) = (self.actor(), now());
        self.with(|c| {
            let tx = c.transaction()?;
            tx.execute("DELETE FROM slide_kv WHERE source = ?1", [source])?;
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
        self.check(project)?;
        let id = parse_id(slide, "slide")?;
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
        self.check(project)?;
        let ids = self.slide_ids(slides)?;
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
        self.check(project)?;
        let id = parse_id(slide, "slide")?;
        Ok(self
            .with(|c| {
                c.query_row("SELECT thumbnail FROM slide WHERE id = ?1", [id], |r| {
                    r.get(0)
                })
                .optional()
            })?
            .flatten())
    }

    async fn set_thumbnail(&self, project: &ProjectId, slide: &SlideId, png: &[u8]) -> Result<()> {
        self.check(project)?;
        let id = parse_id(slide, "slide")?;
        self.with(|c| {
            c.execute(
                "UPDATE slide SET thumbnail = ?2 WHERE id = ?1",
                params![id, png],
            )
        })?;
        Ok(())
    }

    async fn list_trash(&self, project: &ProjectId) -> Result<Vec<TrashEntry>> {
        self.check(project)?;
        self.with(|c| {
            let mut st = c.prepare(
                "SELECT id, kind, name, payload, deleted_by, deleted_at FROM trash ORDER BY id",
            )?;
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

    async fn relink(&self, project: &ProjectId, from: &str, to: &str) -> Result<usize> {
        self.check(project)?;
        if from.is_empty() {
            return Ok(0);
        }
        let t = now();
        let files: Vec<(i64, String, bool)> = self.with(|c| {
            let mut st = c.prepare("SELECT id, path, is_relative FROM slide_file")?;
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
        self.check(project)?;
        let rows: Vec<(i64, String, i64, String, String, String)> = self.with(|c| {
            let mut st = c.prepare(
                "SELECT id, json, revision, created_by, created_at, updated_at
                 FROM registration ORDER BY id",
            )?;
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
        self.check(project)?;
        let fixed = parse_id(&record.fixed, "slide")?;
        let moving = parse_id(&record.moving, "slide")?;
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
        self.check(project)?;
        let key = parse_id(id, "registration")?;
        let n = self.with(|c| c.execute("DELETE FROM registration WHERE id = ?1", [key]))?;
        if n == 0 {
            return Err(PatinaError::NotFound(format!("registration {id}")));
        }
        Ok(())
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
