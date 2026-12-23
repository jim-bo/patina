//! Slide view table: which part of which slide was read as a picture, at
//! what zoom, with which channels, when and by whom (`crate::regions`).
//!
//! Kept like the audit log: rows are only ever added. Added with
//! `CREATE TABLE IF NOT EXISTS` when the database opens, like the figure
//! table.

use patina_core::Result;
use patina_core::coverage::View;
use rusqlite::{Connection, params};
use serde::Serialize;
use serde_json::Value;

use super::{SqliteDb, now};
use crate::records::ViewRecords;

pub(super) const TABLES: &str = r#"
CREATE TABLE IF NOT EXISTS slide_view (
    id INTEGER PRIMARY KEY,
    project TEXT NOT NULL,
    slide TEXT NOT NULL,
    at TEXT NOT NULL,
    actor TEXT NOT NULL,
    -- 1 when an agent asked (over /mcp).
    agent INTEGER NOT NULL,
    -- Level-0 pixels.
    x REAL NOT NULL,
    y REAL NOT NULL,
    w REAL NOT NULL,
    h REAL NOT NULL,
    -- Level-0 pixels per pixel of the picture.
    downsample REAL NOT NULL,
    -- The channels shown, as JSON; null for an RGB slide.
    channels TEXT,
    -- region or tile.
    via TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS slide_view_slide ON slide_view(project, slide, id);
CREATE TRIGGER IF NOT EXISTS slide_view_no_update BEFORE UPDATE ON slide_view
    BEGIN SELECT RAISE(ABORT, 'the view record is append-only'); END;
CREATE TRIGGER IF NOT EXISTS slide_view_no_delete BEFORE DELETE ON slide_view
    BEGIN SELECT RAISE(ABORT, 'the view record is append-only'); END;
"#;

pub(super) fn create(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(TABLES)
}

/// One view of a slide.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ViewRow {
    pub at: String,
    pub by: String,
    pub agent: bool,
    /// x, y, width, height in level-0 pixels.
    pub region: [f64; 4],
    pub downsample: f64,
    #[serde(skip_serializing_if = "Value::is_null")]
    pub channels: Value,
    pub via: String,
}

impl ViewRow {
    pub fn view(&self) -> View {
        View {
            rect: self.region,
            downsample: self.downsample,
        }
    }
}

#[async_trait::async_trait]
impl ViewRecords for SqliteDb {
    async fn add_view(&self, project: &str, slide: &str, v: &ViewRow) -> Result<()> {
        let channels = (!v.channels.is_null()).then(|| v.channels.to_string());
        let [x, y, w, h] = v.region;
        self.with(|c| {
            c.prepare_cached(
                "INSERT INTO slide_view (project, slide, at, actor, agent, x, y, w, h, downsample, channels, via)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            )?
            .execute(params![
                project,
                slide,
                now(),
                v.by,
                v.agent,
                x,
                y,
                w,
                h,
                v.downsample,
                channels,
                v.via
            ])
        })?;
        Ok(())
    }

    async fn views(&self, project: &str, slide: &str) -> Result<Vec<ViewRow>> {
        self.with(|c| {
            c.prepare(
                "SELECT at, actor, agent, x, y, w, h, downsample, channels, via
                 FROM slide_view WHERE project = ?1 AND slide = ?2 ORDER BY id",
            )?
            .query_map(params![project, slide], |r| {
                Ok(ViewRow {
                    at: r.get(0)?,
                    by: r.get(1)?,
                    agent: r.get(2)?,
                    region: [r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?],
                    downsample: r.get(7)?,
                    channels: r
                        .get::<_, Option<String>>(8)?
                        .and_then(|s| serde_json::from_str(&s).ok())
                        .unwrap_or(Value::Null),
                    via: r.get(9)?,
                })
            })?
            .collect()
        })
    }
}
