//! The trash: what [`LocalStore`] keeps of what is removed, and putting it
//! back.

use patina_core::clinical::Table;
use patina_core::project::{
    AnnotationSet, CheckPoints, Dataset, Details, DisplaySettings, ProjectId, ProjectInfo,
    RegistrationRecord, Restored, Slide, SlideFiles, Tag, TrashedPhi, TrashedPrediction,
    TrashedSlide,
};
use patina_core::scans::ScanSet;
use patina_core::{PatinaError, PredictionSummary, Result};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::{
    LocalStore, Within, dataset_row, db, now, parse_id, put_clinical, put_scans, set_pairs,
    tally_of,
};

/// The larger parts of a removed slide, beside its entry in the trash.
pub(crate) const TRASH_PARTS: &str = "CREATE TABLE IF NOT EXISTS trash_part (
    trash_id INTEGER NOT NULL REFERENCES trash(id) ON DELETE CASCADE,
    what TEXT NOT NULL,
    data BLOB NOT NULL,
    PRIMARY KEY (trash_id, what)
);";

/// One row of the trash.
struct Entry {
    id: i64,
    kind: String,
    name: String,
    payload: Value,
    deleted_at: String,
    project: Option<i64>,
}

fn unreadable(e: impl std::fmt::Display) -> PatinaError {
    PatinaError::Backend(format!("this entry of the trash is unreadable: {e}"))
}

fn part<T: DeserializeOwned>(payload: &Value, name: &str) -> Result<T> {
    serde_json::from_value(payload[name].clone()).map_err(unreadable)
}

fn json_text(v: &impl serde::Serialize) -> Result<String> {
    serde_json::to_string(v).map_err(unreadable)
}

/// `id` if no row of `table` has it, so that a new row can take it back.
fn if_free(c: &Connection, table: &str, id: &str) -> Result<Option<i64>> {
    let Ok(id) = id.parse::<i64>() else {
        return Ok(None);
    };
    let taken = c
        .prepare(&format!("SELECT 1 FROM {table} WHERE id = ?1"))
        .and_then(|mut st| st.exists([id]))
        .map_err(db)?;
    Ok((!taken).then_some(id))
}

/// How many annotations of each class there are, as a slide's row has it.
fn counts_of(features: &Value) -> Result<String> {
    json_text(&patina_core::geojson::class_counts(features))
}

fn has_shapes(features: &Value) -> bool {
    features["features"]
        .as_array()
        .is_some_and(|f| !f.is_empty())
}

impl LocalStore {
    // ---- putting in ----

    /// The files of slides, by id.
    pub(crate) fn files_of(&self, c: &Connection, ids: &[String]) -> rusqlite::Result<SlideFiles> {
        let mut st = c.prepare(
            "SELECT path, is_relative FROM slide_file WHERE slide_id = ?1 AND role = 'main'
             ORDER BY id LIMIT 1",
        )?;
        let mut out = SlideFiles::new();
        for id in ids {
            let file = st
                .query_row([id], |r| {
                    Ok(self.resolve(&r.get::<_, String>(0)?, r.get(1)?))
                })
                .optional()?;
            out.extend(file.map(|f| (id.clone(), f)));
        }
        Ok(out)
    }

    /// Everything kept with a slide that is about to be deleted, but for
    /// what [`Self::keep_parts`] keeps.
    pub(crate) fn whole_slide(
        &self,
        id: i64,
        slide: Slide,
        annotations: AnnotationSet,
        display: Option<DisplaySettings>,
    ) -> Result<TrashedSlide> {
        self.with(|c| {
            let file_pixel_size = c.query_row(
                "SELECT file_pixel_size_x, file_pixel_size_y FROM slide WHERE id = ?1",
                [id],
                |r| {
                    let (x, y): (Option<f64>, Option<f64>) = (r.get(0)?, r.get(1)?);
                    Ok(x.zip(y).map(|(x, y)| [x, y]))
                },
            )?;
            let notes = c
                .query_row("SELECT json FROM note_set WHERE slide_id = ?1", [id], |r| {
                    r.get(0)
                })
                .optional()?;
            let phi = c
                .query_row(
                    "SELECT state, reason, set_by, set_at FROM slide_phi WHERE slide_id = ?1",
                    [id],
                    |r| {
                        Ok(TrashedPhi {
                            state: r.get(0)?,
                            reason: r.get(1)?,
                            set_by: r.get(2)?,
                            set_at: r.get(3)?,
                        })
                    },
                )
                .optional()?;
            let datasets = c
                .prepare(
                    "SELECT d.id, d.name, d.description, d.created_by, d.created_at, d.updated_at,
                            (SELECT COUNT(*) FROM dataset_slide WHERE dataset_id = d.id)
                     FROM dataset d JOIN dataset_slide ds ON ds.dataset_id = d.id
                     WHERE ds.slide_id = ?1 ORDER BY d.id",
                )?
                .query_map([id], dataset_row)?
                .collect::<rusqlite::Result<_>>()?;
            let mut others = Vec::new();
            let mut registrations = Vec::new();
            let mut st = c.prepare(
                "SELECT id, json, revision, created_by, created_at, updated_at, fixed_id, moving_id
                 FROM registration WHERE fixed_id = ?1 OR moving_id = ?1 ORDER BY id",
            )?;
            let mut rows = st.query([id])?;
            while let Some(r) = rows.next()? {
                // One that can't be read could not be shown either.
                let Ok(mut reg) =
                    serde_json::from_str::<RegistrationRecord>(&r.get::<_, String>(1)?)
                else {
                    continue;
                };
                reg.id = r.get::<_, i64>(0)?.to_string();
                reg.revision = r.get::<_, i64>(2)? as u64;
                reg.created_by = r.get(3)?;
                reg.created_at = r.get(4)?;
                reg.updated_at = r.get(5)?;
                reg.fixed = r.get::<_, i64>(6)?.to_string();
                reg.moving = r.get::<_, i64>(7)?.to_string();
                others.extend([reg.fixed.clone(), reg.moving.clone()]);
                registrations.push(reg);
            }
            let mut check_points = Vec::new();
            let mut st = c.prepare(
                "SELECT fixed_id, moving_id, json FROM check_points
                 WHERE fixed_id = ?1 OR moving_id = ?1",
            )?;
            let mut rows = st.query([id])?;
            while let Some(r) = rows.next()? {
                let Ok(points) = serde_json::from_str(&r.get::<_, String>(2)?) else {
                    continue;
                };
                let check = CheckPoints {
                    fixed: r.get::<_, i64>(0)?.to_string(),
                    moving: r.get::<_, i64>(1)?.to_string(),
                    points,
                };
                others.extend([check.fixed.clone(), check.moving.clone()]);
                check_points.push(check);
            }
            Ok(TrashedSlide {
                files: self.files_of(c, &others)?,
                slide,
                annotations: Some(annotations),
                display,
                file_pixel_size,
                notes,
                phi,
                datasets,
                registrations,
                check_points,
            })
        })
    }

    /// Keep a slide's detections and thumbnail with the entry just made.
    pub(crate) fn keep_parts(c: &Connection, slide: i64) -> rusqlite::Result<()> {
        let entry = c.last_insert_rowid();
        c.execute(
            "INSERT INTO trash_part (trash_id, what, data)
             SELECT ?1, 'detections', data FROM detection_set WHERE slide_id = ?2",
            [entry, slide],
        )?;
        // A large set's parts (see detections.rs), each under its number.
        c.execute(
            "INSERT INTO trash_part (trash_id, what, data)
             SELECT ?1, 'detections ' || part, data FROM detection_part WHERE slide_id = ?2",
            [entry, slide],
        )?;
        c.execute(
            "INSERT INTO trash_part (trash_id, what, data)
             SELECT ?1, 'genes ' || fingerprint, data FROM gene_set WHERE slide_id = ?2",
            [entry, slide],
        )?;
        c.execute(
            "INSERT INTO trash_part (trash_id, what, data)
             SELECT ?1, 'gene_part ' || part, data FROM gene_part WHERE slide_id = ?2",
            [entry, slide],
        )?;
        c.execute(
            "INSERT INTO trash_part (trash_id, what, data)
             SELECT ?1, 'prediction ' || layer_id, data FROM prediction_layer WHERE slide_id = ?2
             UNION ALL
             SELECT ?1, 'summary ' || layer_id, summary FROM prediction_layer WHERE slide_id = ?2",
            [entry, slide],
        )?;
        c.execute(
            "INSERT INTO trash_part (trash_id, what, data)
             SELECT ?1, 'thumbnail', thumbnail FROM slide WHERE id = ?2 AND thumbnail IS NOT NULL",
            [entry, slide],
        )?;
        Ok(())
    }

    /// Take a prediction layer off a slide and keep it in the trash. Sets of
    /// cells don't go there: they are saved and dropped as they change places
    /// with the slide's own.
    pub(crate) fn drop_prediction(&self, w: Within, slide: i64, layer: &str) -> Result<()> {
        let (actor, t) = (self.actor(), now());
        self.with(|c| {
            let tx = c.unchecked_transaction()?;
            let found = tx
                .query_row(
                    "SELECT p.summary, s.name FROM prediction_layer p JOIN slide s ON s.id = p.slide_id
                     WHERE p.slide_id = ?1 AND p.layer_id = ?2",
                    params![slide, layer],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
                )
                .optional()?;
            let summary = found.and_then(|(json, on)| {
                let s: PredictionSummary = serde_json::from_str(&json).ok()?;
                (s.kind != "cells").then_some((s, on))
            });
            if let Some((s, on)) = summary {
                let slide_id = slide.to_string();
                let kept = TrashedPrediction {
                    files: self.files_of(&tx, std::slice::from_ref(&slide_id))?,
                    ..TrashedPrediction::of(&slide_id, &s)
                };
                tx.execute(
                    "INSERT INTO trash (kind, name, payload, deleted_by, deleted_at, project_id)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![
                        TrashedPrediction::KIND,
                        format!("{} on {on}", s.name),
                        json!(kept).to_string(),
                        actor,
                        t,
                        w.project()
                    ],
                )?;
                let entry = tx.last_insert_rowid();
                tx.execute(
                    "INSERT INTO trash_part (trash_id, what, data)
                     SELECT ?1, 'prediction ' || layer_id, data FROM prediction_layer
                     WHERE slide_id = ?2 AND layer_id = ?3
                     UNION ALL
                     SELECT ?1, 'summary ' || layer_id, summary FROM prediction_layer
                     WHERE slide_id = ?2 AND layer_id = ?3",
                    params![entry, slide, layer],
                )?;
            }
            tx.execute(
                "DELETE FROM prediction_layer WHERE slide_id = ?1 AND layer_id = ?2",
                params![slide, layer],
            )?;
            tx.commit()
        })
    }

    /// Undo saved a removed layer again as it was, so the trash doesn't need
    /// to keep it.
    pub(crate) fn prediction_is_back(
        c: &Connection,
        slide: i64,
        summary: &str,
    ) -> rusqlite::Result<()> {
        let Ok(s) = serde_json::from_str::<PredictionSummary>(summary) else {
            return Ok(());
        };
        let k = TrashedPrediction::of(&slide.to_string(), &s);
        c.execute(
            "DELETE FROM trash WHERE kind = ?1 AND json_extract(payload, '$.slide') = ?2
             AND json_extract(payload, '$.layer') = ?3 AND json_extract(payload, '$.content') = ?4
             AND json_extract(payload, '$.created_by') = ?5
             AND json_extract(payload, '$.created_at') = ?6",
            params![
                TrashedPrediction::KIND,
                k.slide,
                k.layer,
                k.content,
                k.created_by,
                k.created_at
            ],
        )
        .map(|_| ())
    }

    // ---- putting back ----

    pub(crate) fn put_back(&self, project: &ProjectId, entry: &str) -> Result<Restored> {
        let w = self.within(project)?;
        let mut c = self.conn.lock().expect("project lock");
        let tx = c.transaction().map_err(db)?;
        let id = match layer_entry(&tx, entry)? {
            Some(id) => id,
            None => parse_id(entry, "trash entry")?,
        };
        let e = tx
            .query_row(
                "SELECT kind, name, payload, deleted_at, project_id FROM trash WHERE id = ?1",
                [id],
                |r| {
                    Ok(Entry {
                        id,
                        kind: r.get(0)?,
                        name: r.get(1)?,
                        payload: serde_json::from_str(&r.get::<_, String>(2)?)
                            .unwrap_or(Value::Null),
                        deleted_at: r.get(3)?,
                        project: r.get(4)?,
                    })
                },
            )
            .optional()
            .map_err(db)?
            // A project sees its own entries, the library all.
            .filter(|e| w == Within::Library || e.project == w.project())
            .ok_or_else(|| PatinaError::NotFound(format!("trash entry {entry}")))?;
        let w = e.project.map_or(Within::Library, Within::Project);
        let mut out = Restored {
            kind: e.kind.clone(),
            name: e.name.clone(),
            ..Restored::default()
        };
        match &*e.kind {
            "slide" => self.slide_back(&tx, w, &e, &mut out)?,
            "dataset" => self.dataset_back(&tx, w, &e, &mut out)?,
            "tag" => self.tag_back(&tx, w, &e, &mut out)?,
            "project" => self.project_back(&tx, &e, &mut out)?,
            "annotations" => self.annotations_back(&tx, &e, &mut out)?,
            TrashedPrediction::KIND => self.prediction_back(&tx, &e, &mut out)?,
            other => {
                return Err(PatinaError::Unsupported(format!(
                    "putting back a {other:?}"
                )));
            }
        }
        if e.kind != "annotations" {
            tx.execute("DELETE FROM trash WHERE id = ?1", [e.id])
                .map_err(db)?;
        }
        tx.commit().map_err(db)?;
        Ok(out)
    }

    /// The slide an entry names by `id`, if `w` still has it.
    fn still_here(
        &self,
        c: &Connection,
        w: Within,
        e: &Entry,
        files: &SlideFiles,
        id: &str,
    ) -> Result<Option<i64>> {
        let found = match files.get(id) {
            Some(file) => self.slide_by_uri(c, file).map_err(db)?,
            // Entries of older versions don't say which file it was. In the
            // library they may come from a project file, whose ids mean
            // nothing here.
            None if self.library => None,
            None => c
                .query_row(
                    "SELECT id FROM slide WHERE id = ?1 AND created_at <= ?2",
                    params![id, e.deleted_at],
                    |r| r.get(0),
                )
                .optional()
                .map_err(db)?,
        };
        let Some(id) = found else { return Ok(None) };
        let here = c
            .prepare(&format!("SELECT 1 WHERE {}", w.slide(id)))
            .and_then(|mut st| st.exists([]))
            .map_err(db)?;
        Ok(here.then_some(id))
    }

    /// Those of an entry's `slides` that are still here; says how many are
    /// not.
    fn those_here(
        &self,
        c: &Connection,
        w: Within,
        e: &Entry,
        out: &mut Restored,
    ) -> Result<Vec<i64>> {
        let slides: Vec<String> = part(&e.payload, "slides")?;
        let files: SlideFiles = part(&e.payload, "files").unwrap_or_default();
        let mut here = Vec::with_capacity(slides.len());
        for s in &slides {
            here.extend(self.still_here(c, w, e, &files, s)?);
        }
        out.no_slides(slides.len() - here.len(), slides.len());
        Ok(here)
    }

    fn dataset_back(&self, c: &Connection, w: Within, e: &Entry, out: &mut Restored) -> Result<()> {
        let p = w.project().ok_or_else(|| unreadable("no project"))?;
        let d: Dataset = part(&e.payload, "dataset")?;
        let id = add_dataset(c, p, &d)?;
        for s in self.those_here(c, w, e, out)? {
            link(c, id, s, &d.details)?;
        }
        out.id = id.to_string();
        Ok(())
    }

    fn tag_back(&self, c: &Connection, w: Within, e: &Entry, out: &mut Restored) -> Result<()> {
        let t: Tag = part(&e.payload, "tag")?;
        // In use elsewhere, or made again: the same tag.
        let id = match self.tag_id(c, &t.name).map_err(db)? {
            Some(id) => id,
            None => {
                let d = &t.details;
                c.execute(
                    "INSERT INTO tag (id, name, description, colour, created_by, created_at, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    params![
                        if_free(c, "tag", &t.id)?, t.name, t.description, t.colour,
                        d.created_by, d.created_at, d.updated_at
                    ],
                )
                .map_err(db)?;
                c.last_insert_rowid()
            }
        };
        for s in self.those_here(c, w, e, out)? {
            tag(c, s, id, &t.details)?;
        }
        out.id = id.to_string();
        Ok(())
    }

    /// A project of the library, with its datasets and slides.
    fn project_back(&self, c: &Connection, e: &Entry, out: &mut Restored) -> Result<()> {
        let info: ProjectInfo = part(&e.payload, "project")?;
        let again = c
            .prepare("SELECT 1 FROM project WHERE uuid = ?1")
            .and_then(|mut st| st.exists([&info.id]))
            .map_err(db)?;
        if again {
            return Err(PatinaError::Backend(format!(
                "\"{}\" is in the library again already",
                info.name
            )));
        }
        let d = &info.details;
        c.execute(
            "INSERT INTO project (uuid, name, description, schema_version, created_by, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                info.id, info.name, info.description, crate::SCHEMA_VERSION,
                d.created_by, d.created_at, d.updated_at
            ],
        )
        .map_err(db)?;
        let p = c.last_insert_rowid();
        let here = self.those_here(c, Within::Library, e, out)?;
        Self::add_members(c, p, &here, &self.actor(), &now()).map_err(db)?;
        let files: SlideFiles = part(&e.payload, "files").unwrap_or_default();
        let links: Vec<(String, String)> = part(&e.payload, "links")?;
        for d in part::<Vec<Dataset>>(&e.payload, "datasets")? {
            let id = add_dataset(c, p, &d)?;
            for (_, s) in links.iter().filter(|(of, _)| *of == d.id) {
                if let Some(s) = self.still_here(c, Within::Library, e, &files, s)? {
                    link(c, id, s, &d.details)?;
                }
            }
        }
        // Entries of older versions have none.
        for t in part::<Vec<Table>>(&e.payload, "clinical").unwrap_or_default() {
            put_clinical(c, p, &t).map_err(db)?;
        }
        for s in part::<Vec<ScanSet>>(&e.payload, "scans").unwrap_or_default() {
            put_scans(c, p, &s).map_err(db)?;
        }
        out.id = info.id;
        Ok(())
    }

    fn prediction_back(&self, c: &Connection, e: &Entry, out: &mut Restored) -> Result<()> {
        let kept: TrashedPrediction =
            serde_json::from_value(e.payload.clone()).map_err(unreadable)?;
        let slide = self
            .still_here(c, Within::Library, e, &kept.files, &kept.slide)?
            .ok_or_else(|| {
                PatinaError::Backend(format!(
                    "the slide of \"{}\" is not here any more: put the slide back first",
                    e.name
                ))
            })?;
        let taken = c
            .query_row(
                "SELECT json_extract(summary, '$.name') FROM prediction_layer
                 WHERE slide_id = ?1 AND layer_id = ?2",
                params![slide, kept.layer],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .map_err(db)?;
        if let Some(name) = taken {
            return Err(PatinaError::Backend(format!(
                "the slide has a prediction layer \"{name}\" in its place now: remove that one first"
            )));
        }
        c.execute(
            "INSERT INTO prediction_layer
                 (slide_id, layer_id, summary, data, created_by, created_at, updated_at)
             SELECT ?1, ?3, s.data, p.data, ?4, ?5, ?5 FROM trash_part p JOIN trash_part s
                 ON s.trash_id = p.trash_id AND s.what = 'summary ' || ?3
             WHERE p.trash_id = ?2 AND p.what = 'prediction ' || ?3",
            params![slide, e.id, kept.layer, kept.created_by, now()],
        )
        .map_err(db)?;
        out.id = slide.to_string();
        Ok(())
    }

    /// Annotations that lost their place on a slide to others change places
    /// with them.
    fn annotations_back(&self, c: &Connection, e: &Entry, out: &mut Restored) -> Result<()> {
        let id: String = part(&e.payload, "slide")?;
        let files: SlideFiles = part(&e.payload, "files").unwrap_or_default();
        // These were always written with an id of this store.
        let slide = match files.is_empty() {
            true => if_free(c, "slide", &id)?
                .is_none()
                .then(|| id.parse().ok())
                .flatten(),
            false => self.still_here(c, Within::Library, e, &files, &id)?,
        };
        let slide: i64 = slide.ok_or_else(|| {
            PatinaError::Backend(format!(
                "\"{}\" is not here any more, so there is nothing to put its annotations on",
                e.name
            ))
        })?;
        let back: AnnotationSet = part(&e.payload, "annotations")?;
        let present = annotations_on(c, slide)?.unwrap_or_else(AnnotationSet::empty);
        self.annotate(c, slide, &back.features, present.revision + 1)?;
        let mut payload = e.payload.clone();
        payload["annotations"] = serde_json::to_value(&present).map_err(unreadable)?;
        if let Some(p) = payload.as_object_mut() {
            p.remove("from");
        }
        c.execute(
            "UPDATE trash SET payload = ?2, deleted_by = ?3, deleted_at = ?4 WHERE id = ?1",
            params![e.id, payload.to_string(), self.actor(), now()],
        )
        .map_err(db)?;
        out.id = slide.to_string();
        Ok(())
    }

    fn annotate(&self, c: &Connection, slide: i64, features: &Value, revision: u64) -> Result<()> {
        c.execute(
            "INSERT INTO annotation_set (slide_id, revision, geojson, created_by, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?5)
             ON CONFLICT (slide_id) DO UPDATE SET revision = ?2, geojson = ?3, updated_at = ?5",
            params![slide, revision as i64, features.to_string(), self.actor(), now()],
        )
        .map_err(db)?;
        c.execute(
            "UPDATE slide SET annotation_counts = ?2 WHERE id = ?1",
            params![slide, counts_of(features)?],
        )
        .map_err(db)?;
        Ok(())
    }

    fn slide_back(
        &self,
        tx: &Transaction<'_>,
        w: Within,
        e: &Entry,
        out: &mut Restored,
    ) -> Result<()> {
        let kept: TrashedSlide = serde_json::from_value(e.payload.clone()).map_err(unreadable)?;
        let s = &kept.slide;
        let id = match self.slide_by_uri(tx, &s.uri).map_err(db)? {
            // It only left the project, or it was added again.
            Some(id) => id,
            None => self.new_slide_row(tx, &kept)?,
        };
        out.id = id.to_string();
        if kept.annotations.is_some() {
            self.fill_slide(tx, id, e, &kept, out)?;
        }
        let (actor, t) = (self.actor(), now());
        if let Within::Project(p) = w {
            Self::add_members(tx, p, &[id], &actor, &t).map_err(db)?;
        } else {
            // In the library, a slide's `datasets` are its projects.
            for uuid in &s.datasets {
                let p = tx
                    .query_row("SELECT id FROM project WHERE uuid = ?1", [uuid], |r| {
                        r.get::<_, i64>(0)
                    })
                    .optional()
                    .map_err(db)?;
                match p {
                    Some(p) => {
                        Self::add_members(tx, p, &[id], &actor, &t).map_err(db)?;
                    }
                    None => out
                        .left_out
                        .push("One of the projects it was in has been deleted since.".to_owned()),
                }
            }
        }
        self.back_in_datasets(tx, w, id, e, &kept, out)?;
        self.link_again(tx, id, e, &kept, out)
    }

    fn new_slide_row(&self, c: &Connection, kept: &TrashedSlide) -> Result<i64> {
        let s = &kept.slide;
        let xy = |p: Option<[f64; 2]>| (p.map(|p| p[0]), p.map(|p| p[1]));
        let ((x, y), d) = (xy(s.pixel_size), &s.details);
        let (fx, fy) = xy(kept
            .file_pixel_size
            .or(s.pixel_size.filter(|_| !s.pixel_size_overridden)));
        c.execute(
            "INSERT INTO slide (id, name, description, reader, series, pixel_size_x, pixel_size_y,
                 file_pixel_size_x, file_pixel_size_y, pixel_size_overridden,
                 created_by, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            params![
                if_free(c, "slide", &s.id)?,
                s.name,
                s.description,
                s.reader,
                s.series,
                x,
                y,
                fx,
                fy,
                s.pixel_size_overridden,
                d.created_by,
                d.created_at,
                d.updated_at
            ],
        )
        .map_err(db)?;
        let id = c.last_insert_rowid();
        let (path, relative) = self.store_path(&s.uri);
        c.execute(
            "INSERT INTO slide_file (slide_id, path, is_relative, role, created_by, created_at, updated_at)
             VALUES (?1, ?2, ?3, 'main', ?4, ?5, ?6)",
            params![id, path, relative, d.created_by, d.created_at, d.updated_at],
        )
        .map_err(db)?;
        for (i, n) in s.channel_names.iter().enumerate() {
            c.execute(
                "INSERT INTO channel_name (slide_id, idx, name) VALUES (?1, ?2, ?3)",
                params![id, i as i64, n],
            )
            .map_err(db)?;
        }
        Ok(id)
    }

    /// Give a slide what was recorded about it, wherever it has nothing
    /// newer: it may have been added again.
    fn fill_slide(
        &self,
        tx: &Transaction<'_>,
        id: i64,
        e: &Entry,
        kept: &TrashedSlide,
        out: &mut Restored,
    ) -> Result<()> {
        let (s, d) = (&kept.slide, &kept.slide.details);
        for name in &s.tags {
            let t = match self.tag_id(tx, name).map_err(db)? {
                Some(t) => t,
                None => {
                    tx.execute(
                        "INSERT INTO tag (name, created_by, created_at, updated_at) VALUES (?1, ?2, ?3, ?3)",
                        params![name, self.actor(), now()],
                    )
                    .map_err(db)?;
                    tx.last_insert_rowid()
                }
            };
            tag(tx, id, t, d)?;
        }
        for kv in &s.metadata {
            let has = tx
                .prepare_cached(
                    "SELECT 1 FROM slide_kv WHERE slide_id = ?1 AND source = ?2 AND key = ?3",
                )
                .and_then(|mut st| st.exists(params![id, kv.source, kv.key]))
                .map_err(db)?;
            if !has {
                let pair = [(kv.key.clone(), kv.value.clone())];
                set_pairs(tx, id, &kv.source, &pair, &d.created_by, &d.updated_at).map_err(db)?;
            }
        }
        if let Some(display) = &kept.display {
            tx.execute(
                "INSERT OR IGNORE INTO display_settings (slide_id, json, created_by, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![id, json_text(display)?, d.created_by, d.created_at, d.updated_at],
            )
            .map_err(db)?;
        }
        if let Some(notes) = &kept.notes {
            tx.execute(
                "INSERT OR IGNORE INTO note_set (slide_id, json, tally, created_by, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![id, notes, tally_of(notes), d.created_by, d.created_at, d.updated_at],
            )
            .map_err(db)?;
        }
        if let Some(phi) = &kept.phi {
            tx.execute(
                "INSERT OR IGNORE INTO slide_phi (slide_id, state, reason, set_by, set_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![id, phi.state, phi.reason, phi.set_by, phi.set_at],
            )
            .map_err(db)?;
        }
        let back = tx.execute(
            "INSERT OR IGNORE INTO detection_set (slide_id, data, created_by, created_at, updated_at)
             SELECT ?1, data, ?3, ?4, ?5 FROM trash_part WHERE trash_id = ?2 AND what = 'detections'",
            params![id, e.id, d.created_by, d.created_at, s.cells.as_ref().unwrap_or(&d.updated_at)],
        )
        .map_err(db)?;
        if back > 0 {
            tx.execute(
                "INSERT INTO detection_part (slide_id, part, data)
                 SELECT ?1, CAST(substr(what, 12) AS INTEGER), data FROM trash_part
                 WHERE trash_id = ?2 AND what LIKE 'detections %'",
                [id, e.id],
            )
            .map_err(db)?;
            let genes_back = tx
                .execute(
                    "INSERT INTO gene_set (slide_id, fingerprint, data)
                     SELECT ?1, substr(what, 7), data FROM trash_part
                     WHERE trash_id = ?2 AND what LIKE 'genes %'",
                    [id, e.id],
                )
                .map_err(db)?;
            if genes_back > 0 {
                tx.execute(
                    "INSERT INTO gene_part (slide_id, part, data)
                     SELECT ?1, CAST(substr(what, 11) AS INTEGER), data FROM trash_part
                     WHERE trash_id = ?2 AND what LIKE 'gene_part %'",
                    [id, e.id],
                )
                .map_err(db)?;
            }
        }
        tx.execute(
            "INSERT OR IGNORE INTO prediction_layer
                 (slide_id, layer_id, summary, data, created_by, created_at, updated_at)
             SELECT ?1, substr(p.what, 12), s.data, p.data, ?3, ?4, ?5
             FROM trash_part p JOIN trash_part s
                 ON s.trash_id = p.trash_id AND s.what = 'summary ' || substr(p.what, 12)
             WHERE p.trash_id = ?2 AND p.what LIKE 'prediction %'",
            params![id, e.id, d.created_by, d.created_at, d.updated_at],
        )
        .map_err(db)?;
        tx.execute(
            "UPDATE slide SET thumbnail =
                 (SELECT data FROM trash_part WHERE trash_id = ?2 AND what = 'thumbnail')
             WHERE id = ?1 AND thumbnail IS NULL",
            [id, e.id],
        )
        .map_err(db)?;
        let Some(old) = kept.annotations.as_ref().filter(|a| a.revision > 0) else {
            return Ok(());
        };
        match annotations_on(tx, id)? {
            None => self.annotate(tx, id, &old.features, old.revision),
            Some(new) if new.features == old.features || !has_shapes(&old.features) => Ok(()),
            Some(new) if !has_shapes(&new.features) => {
                self.annotate(tx, id, &old.features, new.revision + 1)
            }
            Some(_) => {
                let payload = json!({
                    "slide": id.to_string(),
                    "annotations": old,
                    "files": SlideFiles::from([(id.to_string(), s.uri.clone())]),
                });
                tx.execute(
                    "INSERT INTO trash (kind, name, payload, deleted_by, deleted_at, project_id)
                     VALUES ('annotations', ?1, ?2, ?3, ?4, ?5)",
                    params![s.name, payload.to_string(), self.actor(), now(), e.project],
                )
                .map_err(db)?;
                out.kept_annotations();
                Ok(())
            }
        }
    }

    /// Put a slide in the datasets it was in.
    fn back_in_datasets(
        &self,
        c: &Connection,
        w: Within,
        slide: i64,
        e: &Entry,
        kept: &TrashedSlide,
        out: &mut Restored,
    ) -> Result<()> {
        // The same dataset has the same time, whatever its id became.
        for d in &kept.datasets {
            let found = c
                .query_row(
                    "SELECT id FROM dataset WHERE created_at = ?2 AND (id = ?1 OR name = ?3)
                     ORDER BY id = ?1 DESC LIMIT 1",
                    params![d.id, d.details.created_at, d.name],
                    |r| r.get::<_, i64>(0),
                )
                .optional()
                .map_err(db)?;
            match found {
                Some(id) => link(c, id, slide, &kept.slide.details)?,
                None => out.no_dataset(&d.name),
            }
        }
        // Entries of older versions have ids only.
        if let (Within::Project(p), true) = (w, kept.datasets.is_empty()) {
            for d in &kept.slide.datasets {
                let found = c
                    .query_row(
                        "SELECT id FROM dataset WHERE id = ?1 AND project_id = ?2 AND created_at <= ?3",
                        params![d, p, e.deleted_at],
                        |r| r.get::<_, i64>(0),
                    )
                    .optional()
                    .map_err(db)?;
                match found {
                    Some(id) => link(c, id, slide, &kept.slide.details)?,
                    None => out
                        .left_out
                        .push("A dataset it was in has been deleted since.".to_owned()),
                }
            }
        }
        Ok(())
    }

    /// Register a slide to the others again as it was.
    fn link_again(
        &self,
        c: &Connection,
        id: i64,
        e: &Entry,
        kept: &TrashedSlide,
        out: &mut Restored,
    ) -> Result<()> {
        let me = &kept.slide.id;
        for r in &kept.registrations {
            let other = if r.fixed == *me { &r.moving } else { &r.fixed };
            let there = self.still_here(c, Within::Library, e, &kept.files, other)?;
            let Some(there) = there else {
                if !self.hand_over(c, kept, other, "registrations", r)? {
                    out.no_registration();
                }
                continue;
            };
            let (fixed, moving) = if r.fixed == *me {
                (id, there)
            } else {
                (there, id)
            };
            let mut stored = r.clone();
            stored.id = String::new();
            stored.fixed = fixed.to_string();
            stored.moving = moving.to_string();
            c.execute(
                "INSERT INTO registration
                 (id, fixed_id, moving_id, method, json, revision, created_by, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    if_free(c, "registration", &r.id)?, fixed, moving, r.method,
                    json_text(&stored)?, r.revision as i64, r.created_by, r.created_at, r.updated_at
                ],
            )
            .map_err(db)?;
        }
        for k in &kept.check_points {
            let other = if k.fixed == *me { &k.moving } else { &k.fixed };
            let there = self.still_here(c, Within::Library, e, &kept.files, other)?;
            let Some(there) = there else {
                self.hand_over(c, kept, other, "check_points", k)?;
                continue;
            };
            let (fixed, moving) = if k.fixed == *me {
                (id, there)
            } else {
                (there, id)
            };
            let has = c
                .prepare(
                    "SELECT 1 FROM check_points WHERE (fixed_id = ?1 AND moving_id = ?2)
                     OR (fixed_id = ?2 AND moving_id = ?1)",
                )
                .and_then(|mut st| st.exists([fixed, moving]))
                .map_err(db)?;
            if !has {
                c.execute(
                    "INSERT INTO check_points (fixed_id, moving_id, json, updated_by, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![fixed, moving, json_text(&k.points)?, self.actor(), now()],
                )
                .map_err(db)?;
            }
        }
        Ok(())
    }

    /// `other`, which a registration links the slide to, may be in the trash
    /// itself: leave the link there, for when it is put back. False if it is
    /// not there either.
    fn hand_over(
        &self,
        c: &Connection,
        kept: &TrashedSlide,
        other: &str,
        list: &str,
        link: &impl serde::Serialize,
    ) -> Result<bool> {
        let Some(file) = kept.files.get(other) else {
            return Ok(false);
        };
        let found = c
            .query_row(
                "SELECT id, payload FROM trash
                 WHERE kind = 'slide' AND json_extract(payload, '$.slide.uri') = ?1
                 AND json_extract(payload, '$.slide.id') = ?2
                 AND json_type(payload, '$.annotations') = 'object'
                 ORDER BY id DESC LIMIT 1",
                [file.as_str(), other],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()
            .map_err(db)?;
        let Some((entry, payload)) = found else {
            return Ok(false);
        };
        let mut payload: Value = serde_json::from_str(&payload).map_err(unreadable)?;
        let link = serde_json::to_value(link).map_err(unreadable)?;
        match payload[list].as_array_mut() {
            Some(all) => all.push(link),
            None => payload[list] = json!([link]),
        }
        payload["files"][&kept.slide.id] = json!(kept.slide.uri);
        c.execute(
            "UPDATE trash SET payload = ?2 WHERE id = ?1",
            params![entry, payload.to_string()],
        )
        .map_err(db)?;
        Ok(true)
    }
}

/// The entry of the prediction layer that [`TrashedPrediction::entry_id`]
/// calls `name`, the latest if it was removed twice.
fn layer_entry(c: &Connection, name: &str) -> Result<Option<i64>> {
    if !name.starts_with("prediction-") {
        return Ok(None);
    }
    let mut st = c
        .prepare("SELECT id, payload FROM trash WHERE kind = ?1 ORDER BY id DESC")
        .map_err(db)?;
    let all = st
        .query_map([TrashedPrediction::KIND], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
        })
        .map_err(db)?;
    for row in all {
        let (id, payload) = row.map_err(db)?;
        let kept = serde_json::from_str::<TrashedPrediction>(&payload);
        if kept.is_ok_and(|k| k.entry_id() == name) {
            return Ok(Some(id));
        }
    }
    Ok(None)
}

fn annotations_on(c: &Connection, slide: i64) -> Result<Option<AnnotationSet>> {
    c.query_row(
        "SELECT revision, geojson FROM annotation_set WHERE slide_id = ?1",
        [slide],
        |r| {
            Ok(AnnotationSet {
                revision: r.get::<_, i64>(0)? as u64,
                features: serde_json::from_str(&r.get::<_, String>(1)?).unwrap_or(Value::Null),
                others_hidden: false,
            })
        },
    )
    .optional()
    .map_err(db)
}

fn add_dataset(c: &Connection, p: i64, d: &Dataset) -> Result<i64> {
    c.execute(
        "INSERT INTO dataset (id, project_id, name, description, created_by, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            if_free(c, "dataset", &d.id)?, p, d.name, d.description,
            d.details.created_by, d.details.created_at, d.details.updated_at
        ],
    )
    .map_err(db)?;
    Ok(c.last_insert_rowid())
}

fn link(c: &Connection, dataset: i64, slide: i64, d: &Details) -> Result<()> {
    c.execute(
        "INSERT OR IGNORE INTO dataset_slide (dataset_id, slide_id, created_by, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![dataset, slide, d.created_by, d.created_at, d.updated_at],
    )
    .map_err(db)?;
    Ok(())
}

fn tag(c: &Connection, slide: i64, tag: i64, d: &Details) -> Result<()> {
    c.execute(
        "INSERT OR IGNORE INTO slide_tag (slide_id, tag_id, created_by, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![slide, tag, d.created_by, d.created_at, d.updated_at],
    )
    .map_err(db)?;
    Ok(())
}
