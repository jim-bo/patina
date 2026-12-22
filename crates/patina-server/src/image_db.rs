//! Images: one record per slide file or URL on the server, shared by every
//! project that uses it, as OMERO keeps one Image however many datasets
//! link to it.
//!
//! A project's slide is a row in that project's own file holding a URI,
//! its name in the project, case, key-values and annotations. The server
//! links each project slide to the image for its URI (`image_link`), and
//! keeps on the image what belongs to the pixels rather than to a project:
//! the slide's info, so registering a file another project already uses
//! needs no open, and its PHI status, so one check serves every project.
//!
//! The tables are added with `CREATE TABLE IF NOT EXISTS` when the
//! database opens, like the study tables. A server that had projects
//! before them fills them in on its first start ([`Db::images_are_new`]).

use std::collections::HashMap;

use patina_core::Result;
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use sha2::{Digest, Sha256};

use super::{Db, PhiFlag, now};

pub(super) const TABLES: &str = r#"
CREATE TABLE IF NOT EXISTS image (
    -- A hash of the URI, so the same file gets the same id on every
    -- server start and in every project.
    id TEXT PRIMARY KEY,
    uri TEXT NOT NULL UNIQUE,
    -- patina_core::SlideInfo as JSON, once the server has opened it.
    info TEXT,
    phi TEXT NOT NULL DEFAULT 'unknown',
    phi_set_by TEXT,
    phi_set_at TEXT,
    created_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS image_link (
    project TEXT NOT NULL,
    slide TEXT NOT NULL,
    image TEXT NOT NULL REFERENCES image(id),
    PRIMARY KEY (project, slide)
);
CREATE INDEX IF NOT EXISTS image_link_image ON image_link (image);
"#;

/// Create the tables; true when they did not exist before, so a server
/// with older projects knows to link them.
pub(super) fn create(conn: &Connection) -> rusqlite::Result<bool> {
    let existed: i64 = conn.query_row(
        "SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name = 'image'",
        [],
        |r| r.get(0),
    )?;
    conn.execute_batch(TABLES)?;
    Ok(existed == 0)
}

/// The image id for a URI: the first 20 hex digits of its SHA-256.
pub fn image_id(uri: &str) -> String {
    let d = Sha256::digest(uri.as_bytes());
    d.iter().take(10).map(|b| format!("{b:02x}")).collect()
}

/// How much a PHI state holds a slide back, for merging two projects'
/// statuses into one image: the more careful one wins. `unknown` ranks
/// above `no_findings`, since nobody has looked.
fn caution(state: &str) -> u8 {
    match state {
        "contains_phi" => 5,
        "flagged" => 4,
        "unknown" => 3,
        "no_findings" => 2,
        "deidentified" => 1,
        _ => 0, // public_source
    }
}

/// One image.
#[derive(Debug, Clone)]
pub struct ImageRow {
    pub id: String,
    pub uri: String,
    pub info: Option<String>,
    pub phi: String,
}

fn link_one(
    tx: &Transaction<'_>,
    project: &str,
    slide: &str,
    uri: &str,
    at: &str,
) -> rusqlite::Result<()> {
    let id = image_id(uri);
    tx.execute(
        "INSERT INTO image (id, uri, created_at) VALUES (?1, ?2, ?3)
         ON CONFLICT (id) DO NOTHING",
        params![id, uri, at],
    )?;
    let had: Option<String> = tx
        .query_row(
            "SELECT image FROM image_link WHERE project = ?1 AND slide = ?2",
            params![project, slide],
            |r| r.get(0),
        )
        .optional()?;
    if had.as_deref() == Some(id.as_str()) {
        return Ok(());
    }
    tx.execute(
        "INSERT INTO image_link (project, slide, image) VALUES (?1, ?2, ?3)
         ON CONFLICT (project, slide) DO UPDATE SET image = ?3",
        params![project, slide, id],
    )?;
    // A slide pointed at a moved file (relink) keeps its PHI status.
    if let Some(old) = had {
        tx.execute(
            "UPDATE image SET (phi, phi_set_by, phi_set_at) =
                (SELECT phi, phi_set_by, phi_set_at FROM image WHERE id = ?2)
             WHERE id = ?1 AND phi = 'unknown'",
            params![id, old],
        )?;
    }
    // A status this project recorded before images existed joins the
    // image's: the more careful of the two stays.
    let flag: Option<PhiFlag> = tx
        .query_row(
            "SELECT phi, phi_set_by, phi_set_at FROM slide_flag WHERE project = ?1 AND slide = ?2",
            params![project, slide],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    if let Some((phi, by, set_at)) = flag {
        let cur: String =
            tx.query_row("SELECT phi FROM image WHERE id = ?1", [&id], |r| r.get(0))?;
        if cur == "unknown" || caution(&phi) > caution(&cur) {
            tx.execute(
                "UPDATE image SET phi = ?2, phi_set_by = ?3, phi_set_at = ?4 WHERE id = ?1",
                params![id, phi, by, set_at],
            )?;
        }
    }
    Ok(())
}

impl Db {
    /// True when this start created the image tables, so projects made
    /// before them still need linking.
    pub fn images_are_new(&self) -> bool {
        self.images_new
    }

    /// Make a project's links match its slides: `(slide id, uri)` for every
    /// slide it holds now. Links to slides it no longer holds go.
    pub fn sync_image_links(&self, project: &str, slides: &[(String, String)]) -> Result<()> {
        let at = now();
        self.with(|c| {
            let tx = c.transaction()?;
            for (slide, uri) in slides {
                link_one(&tx, project, slide, uri, &at)?;
            }
            let keep: std::collections::HashSet<&str> =
                slides.iter().map(|(s, _)| s.as_str()).collect();
            let linked: Vec<String> = {
                let mut st = tx.prepare("SELECT slide FROM image_link WHERE project = ?1")?;
                let rows = st.query_map([project], |r| r.get(0))?;
                rows.collect::<rusqlite::Result<_>>()?
            };
            for s in linked.iter().filter(|s| !keep.contains(s.as_str())) {
                tx.execute(
                    "DELETE FROM image_link WHERE project = ?1 AND slide = ?2",
                    params![project, s],
                )?;
            }
            tx.commit()
        })
    }

    /// Link slides just added to a project, leaving its other links alone:
    /// unlike [`Db::sync_image_links`], no slower in a large project.
    pub fn link_images(&self, project: &str, slides: &[(String, String)]) -> Result<()> {
        let at = now();
        self.with(|c| {
            let tx = c.transaction()?;
            for (slide, uri) in slides {
                link_one(&tx, project, slide, uri, &at)?;
            }
            tx.commit()
        })
    }

    /// Forget a deleted project's links.
    pub fn unlink_project(&self, project: &str) -> Result<()> {
        self.with(|c| c.execute("DELETE FROM image_link WHERE project = ?1", [project]))?;
        Ok(())
    }

    /// The image for a URI, if the server has one.
    pub fn image_by_uri(&self, uri: &str) -> Result<Option<ImageRow>> {
        self.image(&image_id(uri))
    }

    pub fn image(&self, id: &str) -> Result<Option<ImageRow>> {
        self.with(|c| {
            c.query_row(
                "SELECT id, uri, info, phi FROM image WHERE id = ?1",
                [id],
                |r| {
                    Ok(ImageRow {
                        id: r.get(0)?,
                        uri: r.get(1)?,
                        info: r.get(2)?,
                        phi: r.get(3)?,
                    })
                },
            )
            .optional()
        })
    }

    /// Keep an image's info (JSON) once the server has opened it.
    pub fn set_image_info(&self, uri: &str, info: &str) -> Result<()> {
        let id = image_id(uri);
        self.with(|c| {
            c.execute(
                "INSERT INTO image (id, uri, info, created_at) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (id) DO UPDATE SET info = ?3",
                params![id, uri, info, now()],
            )
        })?;
        Ok(())
    }

    /// The image each of a project's slides links to, by slide id.
    pub fn image_links(&self, project: &str) -> Result<HashMap<String, String>> {
        self.with(|c| {
            let mut st = c.prepare("SELECT slide, image FROM image_link WHERE project = ?1")?;
            let rows = st.query_map([project], |r| Ok((r.get(0)?, r.get(1)?)))?;
            rows.collect()
        })
    }

    /// The image one project slide links to.
    pub fn image_of(&self, project: &str, slide: &str) -> Result<Option<String>> {
        self.with(|c| {
            c.query_row(
                "SELECT image FROM image_link WHERE project = ?1 AND slide = ?2",
                params![project, slide],
                |r| r.get(0),
            )
            .optional()
        })
    }

    /// Every `(project, slide)` that links to an image.
    pub fn image_users(&self, image: &str) -> Result<Vec<(String, String)>> {
        self.with(|c| {
            let mut st = c.prepare(
                "SELECT project, slide FROM image_link WHERE image = ?1 ORDER BY project, slide",
            )?;
            let rows = st.query_map([image], |r| Ok((r.get(0)?, r.get(1)?)))?;
            rows.collect()
        })
    }
}
