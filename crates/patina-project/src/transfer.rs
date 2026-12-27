//! Copying projects between stores: importing a project file into the
//! library, and exporting one of the library's projects as a project file.
//!
//! A slide the destination already has (the same file) is not copied
//! again: the project gets that slide, and the copy fills in only what the
//! destination is missing. Annotations that differ from the destination's
//! go to its trash rather than overwrite anything.

use std::collections::HashMap;
use std::path::Path;

use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use serde_json::json;

use super::{LocalStore, Within, db, detections, now};
use patina_core::project::{Details, ProjectId};
use patina_core::{PatinaError, Result};

/// What [`LocalStore::import_file`] did.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct ImportReport {
    /// The projects the file held, by id, in the library.
    pub projects: Vec<String>,
    /// Those that were already in the library, so nothing was copied.
    pub already: Vec<String>,
    /// Slides new to the library.
    pub slides_added: usize,
    /// Slides the library already had (the same file), now in the project.
    pub slides_merged: usize,
    /// Annotation sets that differed from the library's for the same slide;
    /// they are kept in the library's trash.
    pub annotation_conflicts: usize,
}

/// What [`LocalStore::export_project`] wrote.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ExportReport {
    pub path: String,
    pub project: String,
    pub slides: usize,
    pub datasets: usize,
}

/// Everything recorded about one slide, read from the source.
struct SlideData {
    row: SlideRow,
    files: Vec<(String, String, Details)>,
    channels: Vec<String>,
    kv: Vec<(String, i64, String, String, Details)>,
    tags: Vec<(String, String, Option<String>, Details)>,
    display: Option<(String, Details)>,
    annotations: Option<(i64, String, Details)>,
    detections: Option<(Vec<u8>, Details)>,
    /// PHI status: state, reason, set by, set at.
    phi: Option<(String, String, String, String)>,
}

struct SlideRow {
    name: String,
    description: String,
    reader: Option<String>,
    series: Option<i64>,
    px: Option<f64>,
    py: Option<f64>,
    fpx: Option<f64>,
    fpy: Option<f64>,
    overridden: bool,
    thumbnail: Option<Vec<u8>>,
    counts: String,
    details: Details,
}

fn details(r: &rusqlite::Row<'_>, at: usize) -> rusqlite::Result<Details> {
    Ok(Details {
        created_by: r.get(at)?,
        created_at: r.get(at + 1)?,
        updated_at: r.get(at + 2)?,
    })
}

impl LocalStore {
    /// Import a project file (`*.patina`, any schema version) into the
    /// library. Each project in it becomes one of the library's projects,
    /// keeping its id, so importing the same file again finds the project
    /// already there and copies nothing. With `as_projects` false, only the
    /// slides are added, to no project (the old scratch project).
    ///
    /// The file is read, never changed: it is copied to a temporary
    /// database first (SQLite's for the name "": on disk, as a project can
    /// be larger than memory, and gone when closed), and an older file is
    /// upgraded there.
    pub fn import_file(&self, path: &Path, as_projects: bool) -> Result<ImportReport> {
        let mut conn = Connection::open("").map_err(db)?;
        conn.restore(
            rusqlite::MAIN_DB,
            path,
            None::<fn(rusqlite::backup::Progress)>,
        )
        .map_err(|e| PatinaError::Backend(format!("{}: {e}", path.display())))?;
        let src = LocalStore::from_connection(conn, Some(path.to_path_buf()), &self.actor())
            .map_err(|e| PatinaError::Backend(format!("{}: {e}", path.display())))?;
        if src.library {
            return Err(PatinaError::Backend(format!(
                "{} is a Patina library, not a project file",
                path.display()
            )));
        }
        let origin = path.display().to_string();
        let mut report = ImportReport::default();
        let mut map: HashMap<i64, i64> = HashMap::new();
        let projects: Vec<(i64, String, String, String, Details)> = src.with(|c| {
            let mut st = c.prepare(
                "SELECT id, uuid, name, description, created_by, created_at, updated_at
                 FROM project ORDER BY id",
            )?;
            st.query_map([], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, details(r, 4)?))
            })?
            .collect()
        })?;
        if !as_projects {
            let all: Vec<i64> = src.with(|c| {
                let mut st = c.prepare("SELECT id FROM slide ORDER BY id")?;
                st.query_map([], |r| r.get(0))?.collect()
            })?;
            for sid in all {
                copy_slide(&src, self, sid, &origin, &mut map, &mut report)?;
            }
            copy_classes(&src, self)?;
            return Ok(report);
        }
        for (pid, uuid, name, description, d) in projects {
            if self.find_project(&uuid)?.is_some_and(|u| u == uuid) {
                report.already.push(uuid.clone());
                report.projects.push(uuid);
                continue;
            }
            let dst_pid = self.insert_project(&uuid, &name, &description, Some(&d))?;
            copy_project(&src, pid, self, dst_pid, &origin, &mut map, &mut report)?;
            report.projects.push(uuid);
        }
        copy_classes(&src, self)?;
        Ok(report)
    }

    /// Write one project to a new project file at `path`, to share or back
    /// up: its slides (paths inside the file's folder stored relative to
    /// it), datasets, tags, metadata, display settings, annotations and
    /// detections. The project keeps its id, so importing the file back
    /// into this library finds it already there.
    pub fn export_project(&self, project: &ProjectId, path: &Path) -> Result<ExportReport> {
        let Within::Project(pid) = self.within(project)? else {
            return Err(PatinaError::Unsupported(
                "export a project, not the whole library".into(),
            ));
        };
        if path.exists() {
            return Err(PatinaError::Backend(format!(
                "{} already exists",
                path.display()
            )));
        }
        let info = self.project_info(project)?;
        let write = || -> Result<ExportReport> {
            let conn = Connection::open(path).map_err(db)?;
            let dst = LocalStore::init(conn, Some(path.to_path_buf()), false, &self.actor())?;
            let dst_pid =
                dst.insert_project(&info.id, &info.name, &info.description, Some(&info.details))?;
            let mut report = ImportReport::default();
            let mut map = HashMap::new();
            let origin = self
                .path
                .as_ref()
                .map_or_else(|| "the library".into(), |p| p.display().to_string());
            copy_project(self, pid, &dst, dst_pid, &origin, &mut map, &mut report)?;
            copy_classes(self, &dst)?;
            let datasets = dst
                .with(|c| c.query_row("SELECT COUNT(*) FROM dataset", [], |r| r.get::<_, i64>(0)))?
                as usize;
            dst.with(|c| c.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);"))?;
            Ok(ExportReport {
                path: path.display().to_string(),
                project: info.id.clone(),
                slides: map.len(),
                datasets,
            })
        };
        let r = write();
        if r.is_err() {
            let _ = std::fs::remove_file(path);
        }
        r
    }
}

/// Copy project `src_pid` of `src` into project `dst_pid` of `dst`: its
/// slides, datasets and their links, and its trash.
fn copy_project(
    src: &LocalStore,
    src_pid: i64,
    dst: &LocalStore,
    dst_pid: i64,
    origin: &str,
    map: &mut HashMap<i64, i64>,
    report: &mut ImportReport,
) -> Result<()> {
    let members: Vec<(i64, Details)> = src.with(|c| {
        let mut st = c.prepare(
            "SELECT slide_id, created_by, created_at, updated_at FROM project_slide
             WHERE project_id = ?1 ORDER BY slide_id",
        )?;
        st.query_map([src_pid], |r| Ok((r.get(0)?, details(r, 1)?)))?
            .collect()
    })?;
    for (sid, d) in &members {
        let to = copy_slide(src, dst, *sid, origin, map, report)?;
        dst.with(|c| {
            c.execute(
                "INSERT OR IGNORE INTO project_slide (project_id, slide_id, created_by, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![dst_pid, to, d.created_by, d.created_at, d.updated_at],
            )
        })?;
    }
    for t in src.clinical_of(src_pid)? {
        dst.with(|c| super::put_clinical(c, dst_pid, &t))?;
    }
    for s in src.scans_of(src_pid)? {
        dst.with(|c| super::put_scans(c, dst_pid, &s))?;
    }
    let datasets: Vec<(i64, String, String, i64, Details)> = src.with(|c| {
        let mut st = c.prepare(
            "SELECT id, name, description, sort_order, created_by, created_at, updated_at
             FROM dataset WHERE project_id = ?1 ORDER BY id",
        )?;
        st.query_map([src_pid], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, details(r, 4)?))
        })?
        .collect()
    })?;
    for (did, name, description, order, d) in datasets {
        let links: Vec<(i64, Details)> = src.with(|c| {
            let mut st = c.prepare(
                "SELECT slide_id, created_by, created_at, updated_at FROM dataset_slide
                 WHERE dataset_id = ?1",
            )?;
            st.query_map([did], |r| Ok((r.get(0)?, details(r, 1)?)))?
                .collect()
        })?;
        dst.with(|c| {
            let tx = c.transaction()?;
            tx.execute(
                "INSERT INTO dataset (project_id, name, description, sort_order, created_by, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![dst_pid, name, description, order, d.created_by, d.created_at, d.updated_at],
            )?;
            let new = tx.last_insert_rowid();
            for (sid, ld) in &links {
                if let Some(to) = map.get(sid) {
                    tx.execute(
                        "INSERT OR IGNORE INTO dataset_slide (dataset_id, slide_id, created_by, created_at, updated_at)
                         VALUES (?1, ?2, ?3, ?4, ?5)",
                        params![new, to, ld.created_by, ld.created_at, ld.updated_at],
                    )?;
                }
            }
            tx.commit()
        })?;
    }
    type Entry = (String, String, String, String, String, i64);
    let trash: Vec<Entry> = src.with(|c| {
        let mut st = c.prepare(
            "SELECT kind, name, payload, deleted_by, deleted_at, id FROM trash
             WHERE project_id = ?1 ORDER BY id",
        )?;
        st.query_map([src_pid], |r| {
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
    dst.with(|c| {
        for (kind, name, payload, by, at, was) in &trash {
            c.execute(
                "INSERT INTO trash (kind, name, payload, deleted_by, deleted_at, project_id)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![kind, name, payload, by, at, dst_pid],
            )?;
            let id = c.last_insert_rowid();
            // One at a time: a large set of detections has many parts.
            let from = src.conn.lock().expect("project lock");
            let mut st = from.prepare("SELECT what, data FROM trash_part WHERE trash_id = ?1")?;
            let mut parts = st.query([was])?;
            while let Some(r) = parts.next()? {
                c.execute(
                    "INSERT INTO trash_part (trash_id, what, data) VALUES (?1, ?2, ?3)",
                    params![id, r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?],
                )?;
            }
        }
        Ok(())
    })
}

fn copy_classes(src: &LocalStore, dst: &LocalStore) -> Result<()> {
    let classes: Vec<(String, String, Details)> = src.with(|c| {
        let mut st =
            c.prepare("SELECT name, colour, created_by, created_at, updated_at FROM path_class")?;
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, details(r, 2)?)))?
            .collect()
    })?;
    dst.with(|c| {
        for (name, colour, d) in &classes {
            c.execute(
                "INSERT OR IGNORE INTO path_class (name, colour, created_by, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![name, colour, d.created_by, d.created_at, d.updated_at],
            )?;
        }
        Ok(())
    })
}

fn read_slide(c: &Connection, sid: i64) -> rusqlite::Result<SlideData> {
    let row = c.query_row(
        "SELECT name, description, reader, series, pixel_size_x, pixel_size_y,
                file_pixel_size_x, file_pixel_size_y, pixel_size_overridden, thumbnail,
                annotation_counts, created_by, created_at, updated_at
         FROM slide WHERE id = ?1",
        [sid],
        |r| {
            Ok(SlideRow {
                name: r.get(0)?,
                description: r.get(1)?,
                reader: r.get(2)?,
                series: r.get(3)?,
                px: r.get(4)?,
                py: r.get(5)?,
                fpx: r.get(6)?,
                fpy: r.get(7)?,
                overridden: r.get(8)?,
                thumbnail: r.get(9)?,
                counts: r.get(10)?,
                details: details(r, 11)?,
            })
        },
    )?;
    let mut st = c.prepare(
        "SELECT path, is_relative, role, created_by, created_at, updated_at
         FROM slide_file WHERE slide_id = ?1 ORDER BY id",
    )?;
    // Kept as (stored path + relative flag encoded, role, details); resolved
    // by the caller, which knows the source's folder.
    let files = st
        .query_map([sid], |r| {
            let p: String = r.get(0)?;
            let rel: bool = r.get(1)?;
            Ok((
                format!("{}{p}", if rel { "r:" } else { "a:" }),
                r.get(2)?,
                details(r, 3)?,
            ))
        })?
        .collect::<rusqlite::Result<_>>()?;
    let mut st = c.prepare("SELECT name FROM channel_name WHERE slide_id = ?1 ORDER BY idx")?;
    let channels = st
        .query_map([sid], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let mut st = c.prepare(
        "SELECT source, position, key, value, created_by, created_at, updated_at
         FROM slide_kv WHERE slide_id = ?1 ORDER BY source, position, id",
    )?;
    let kv = st
        .query_map([sid], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, details(r, 4)?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    let mut st = c.prepare(
        "SELECT t.name, t.description, t.colour, st.created_by, st.created_at, st.updated_at
         FROM slide_tag st JOIN tag t ON t.id = st.tag_id WHERE st.slide_id = ?1",
    )?;
    let tags = st
        .query_map([sid], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, details(r, 3)?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    let display = c
        .query_row(
            "SELECT json, created_by, created_at, updated_at FROM display_settings WHERE slide_id = ?1",
            [sid],
            |r| Ok((r.get(0)?, details(r, 1)?)),
        )
        .optional()?;
    let annotations = c
        .query_row(
            "SELECT revision, geojson, created_by, created_at, updated_at FROM annotation_set WHERE slide_id = ?1",
            [sid],
            |r| Ok((r.get(0)?, r.get(1)?, details(r, 2)?)),
        )
        .optional()?;
    let detections = c
        .query_row(
            "SELECT data, created_by, created_at, updated_at FROM detection_set WHERE slide_id = ?1",
            [sid],
            |r| Ok((r.get(0)?, details(r, 1)?)),
        )
        .optional()?;
    let phi = c
        .query_row(
            "SELECT state, reason, set_by, set_at FROM slide_phi WHERE slide_id = ?1",
            [sid],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    Ok(SlideData {
        row,
        files,
        channels,
        kv,
        tags,
        display,
        annotations,
        detections,
        phi,
    })
}

/// Copy one slide of `src` into `dst`, or join it to the slide `dst`
/// already has for the same file. Returns the slide's id in `dst`.
fn copy_slide(
    src: &LocalStore,
    dst: &LocalStore,
    sid: i64,
    origin: &str,
    map: &mut HashMap<i64, i64>,
    report: &mut ImportReport,
) -> Result<i64> {
    if let Some(to) = map.get(&sid) {
        return Ok(*to);
    }
    let data = src.with(|c| read_slide(c, sid))?;
    // Paths as the destination stores them.
    let files: Vec<(String, bool, String, Details)> = data
        .files
        .iter()
        .map(|(p, role, d)| {
            let (rel, p) = (p.starts_with("r:"), &p[2..]);
            let full = src.resolve(p, rel);
            let (p, rel) = dst.store_path(&full);
            (p, rel, role.clone(), d.clone())
        })
        .collect();
    let main = data
        .files
        .iter()
        .zip(&files)
        .find(|((_, role, _), _)| role == "main")
        .map(|((p, _, _), _)| src.resolve(&p[2..], p.starts_with("r:")));
    let actor = dst.actor();
    let t = now();
    let (to, merged, conflict) = dst.with(|c| {
        let tx = c.transaction()?;
        let existing = match &main {
            Some(uri) => dst.slide_by_uri(&tx, uri)?,
            None => None,
        };
        let r = &data.row;
        let (to, merged) = match existing {
            Some(id) => (id, true),
            None => {
                tx.execute(
                    "INSERT INTO slide (name, description, reader, series, pixel_size_x, pixel_size_y,
                         file_pixel_size_x, file_pixel_size_y, pixel_size_overridden, thumbnail,
                         annotation_counts, created_by, created_at, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
                    params![
                        r.name, r.description, r.reader, r.series, r.px, r.py, r.fpx, r.fpy,
                        r.overridden, r.thumbnail, r.counts, r.details.created_by,
                        r.details.created_at, r.details.updated_at
                    ],
                )?;
                let id = tx.last_insert_rowid();
                for (p, rel, role, d) in &files {
                    tx.execute(
                        "INSERT INTO slide_file (slide_id, path, is_relative, role, created_by, created_at, updated_at)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                        params![id, p, rel, role, d.created_by, d.created_at, d.updated_at],
                    )?;
                }
                for (i, n) in data.channels.iter().enumerate() {
                    tx.execute(
                        "INSERT INTO channel_name (slide_id, idx, name) VALUES (?1, ?2, ?3)",
                        params![id, i as i64, n],
                    )?;
                }
                (id, false)
            }
        };
        if merged && let Some(png) = &r.thumbnail {
            tx.execute(
                "UPDATE slide SET thumbnail = ?2 WHERE id = ?1 AND thumbnail IS NULL",
                params![to, png],
            )?;
        }
        // Metadata and tags: what the destination has stays; the rest is added.
        for (source, pos, key, value, d) in &data.kv {
            tx.execute(
                "INSERT OR IGNORE INTO slide_kv (slide_id, source, position, key, value, created_by, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![to, source, pos, key, value, d.created_by, d.created_at, d.updated_at],
            )?;
        }
        for (name, description, colour, d) in &data.tags {
            let tag: i64 = match tx
                .query_row("SELECT id FROM tag WHERE name = ?1", [name], |r| r.get(0))
                .optional()?
            {
                Some(id) => id,
                None => {
                    tx.execute(
                        "INSERT INTO tag (name, description, colour, created_by, created_at, updated_at)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                        params![name, description, colour, d.created_by, d.created_at, d.updated_at],
                    )?;
                    tx.last_insert_rowid()
                }
            };
            tx.execute(
                "INSERT OR IGNORE INTO slide_tag (slide_id, tag_id, created_by, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![to, tag, d.created_by, d.created_at, d.updated_at],
            )?;
        }
        if let Some((j, d)) = &data.display {
            tx.execute(
                "INSERT OR IGNORE INTO display_settings (slide_id, json, created_by, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![to, j, d.created_by, d.created_at, d.updated_at],
            )?;
        }
        if let Some((bytes, d)) = &data.detections {
            let new = tx.execute(
                "INSERT OR IGNORE INTO detection_set (slide_id, data, created_by, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![to, bytes, d.created_by, d.created_at, d.updated_at],
            )?;
            if new > 0 {
                detections::copy_parts(src, sid, &tx, to)?;
            }
        }
        if let Some((state, reason, by, at)) = &data.phi {
            tx.execute(
                "INSERT OR IGNORE INTO slide_phi (slide_id, state, reason, set_by, set_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![to, state, reason, by, at],
            )?;
        }
        let mut conflict = false;
        if let Some((rev, geojson, d)) = &data.annotations {
            let mine: Option<String> = tx
                .query_row(
                    "SELECT geojson FROM annotation_set WHERE slide_id = ?1",
                    [to],
                    |r| r.get(0),
                )
                .optional()?;
            match mine {
                None => {
                    tx.execute(
                        "INSERT INTO annotation_set (slide_id, revision, geojson, created_by, created_at, updated_at)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                        params![to, rev, geojson, d.created_by, d.created_at, d.updated_at],
                    )?;
                    tx.execute(
                        "UPDATE slide SET annotation_counts = ?2 WHERE id = ?1",
                        params![to, r.counts],
                    )?;
                }
                Some(m) if m == *geojson => {}
                Some(_) => {
                    // Keep both: the destination's stay, these go to its trash.
                    let payload = json!({
                        "slide": to.to_string(),
                        "from": origin,
                        "files": dst.files_of(&tx, &[to.to_string()])?,
                        "annotations": {
                            "revision": rev,
                            "features": serde_json::from_str::<serde_json::Value>(geojson)
                                .unwrap_or(serde_json::Value::Null),
                        },
                    });
                    tx.execute(
                        "INSERT INTO trash (kind, name, payload, deleted_by, deleted_at, project_id)
                         VALUES ('annotations', ?1, ?2, ?3, ?4, NULL)",
                        params![r.name, payload.to_string(), actor, t],
                    )?;
                    conflict = true;
                }
            }
        }
        tx.commit()?;
        Ok((to, merged, conflict))
    })?;
    if merged {
        report.slides_merged += 1;
    } else {
        report.slides_added += 1;
    }
    if conflict {
        report.annotation_conflicts += 1;
    }
    map.insert(sid, to);
    Ok(to)
}
