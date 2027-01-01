//! Patina's DICOM archive (step S1 of the Rust-native DICOM server plan).
//!
//! [`NativeStore`] keeps each instance as the Part 10 file it arrived as,
//! under `root/studies/<study>/<series>/<instance>.dcm`, and indexes
//! patients, studies, series and instances in SQLite (`root/index.db`) so
//! searches need not open files. Later steps put DICOMweb (STOW, WADO,
//! QIDO) on top in patina-server.
//!
//! Everything goes through the [`DicomStore`] trait, so an Orthanc server
//! can stand in as a backup, and the side-by-side tests can run the same
//! scenario against both.

mod orthanc;

pub mod bulk;
pub mod frames;
pub use bulk::{bulk, metadata};
pub use frames::{Frames, frames, rendered};

pub use orthanc::OrthancStore;

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use dicom_dictionary_std::tags;
use dicom_object::file::ReadPreamble;
use dicom_object::{DefaultDicomObject, OpenFileOptions};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// What can go wrong storing or finding DICOM.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("not a DICOM file: {0}")]
    NotDicom(String),
    #[error("missing or invalid {0}")]
    Missing(&'static str),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("storage: {0}")]
    Io(#[from] std::io::Error),
    #[error("index: {0}")]
    Index(#[from] rusqlite::Error),
    /// An archive kept elsewhere than in this crate.
    #[error("archive: {0}")]
    Elsewhere(String),
}

pub type Result<T> = std::result::Result<T, Error>;

/// One stored instance.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Instance {
    pub sop_instance_uid: String,
    pub sop_class_uid: String,
    pub series_instance_uid: String,
    pub study_instance_uid: String,
    pub instance_number: Option<i64>,
    pub transfer_syntax_uid: String,
    pub rows: Option<i64>,
    pub columns: Option<i64>,
    pub frames: Option<i64>,
    pub size: i64,
    pub sha256: String,
}

/// One series and how many instances it has.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SeriesRow {
    pub series_instance_uid: String,
    pub study_instance_uid: String,
    pub modality: String,
    pub series_number: Option<i64>,
    pub series_description: String,
    pub body_part_examined: String,
    pub instances: i64,
}

/// One study with its patient, the modalities in it and its counts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StudyRow {
    pub study_instance_uid: String,
    pub patient_id: String,
    pub patient_name: String,
    pub patient_birth_date: String,
    pub patient_sex: String,
    pub study_date: String,
    pub study_time: String,
    pub accession_number: String,
    pub study_id: String,
    pub study_description: String,
    pub referring_physician_name: String,
    pub modalities: Vec<String>,
    pub series: i64,
    pub instances: i64,
}

/// What [`DicomStore::store`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// A new instance.
    Stored,
    /// The same SOP Instance UID with different bytes: the new file wins.
    Replaced,
    /// Exactly the same bytes were already stored.
    Unchanged,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Stored {
    pub outcome: Outcome,
    pub instance: Instance,
}

/// A DICOM archive: Patina's own ([`NativeStore`]) or, as a backup, an
/// Orthanc server.
pub trait DicomStore: Send + Sync {
    /// Store one Part 10 file (with or without its 128-byte preamble).
    fn store(&self, bytes: &[u8]) -> Result<Stored>;
    /// The Part 10 file of one instance, as stored.
    fn retrieve(&self, sop_instance_uid: &str) -> Result<Vec<u8>>;
    fn studies(&self) -> Result<Vec<StudyRow>>;
    fn study(&self, study_instance_uid: &str) -> Result<StudyRow>;
    fn series(&self, study_instance_uid: &str) -> Result<Vec<SeriesRow>>;
    fn instances(&self, series_instance_uid: &str) -> Result<Vec<Instance>>;
    fn instance(&self, sop_instance_uid: &str) -> Result<Instance>;
    /// Delete a study with its series and instances; returns instances
    /// removed.
    fn delete_study(&self, study_instance_uid: &str) -> Result<u64>;
    fn delete_series(&self, series_instance_uid: &str) -> Result<u64>;
    fn delete_instance(&self, sop_instance_uid: &str) -> Result<u64>;
}

/// A UID as PS3.5 9.1 allows: digits and dots, at most 64 characters, no
/// empty components. Anything else is refused, since UIDs become file
/// names.
pub fn valid_uid(uid: &str) -> bool {
    !uid.is_empty()
        && uid.len() <= 64
        && uid.bytes().all(|b| b.is_ascii_digit() || b == b'.')
        && uid
            .split('.')
            .all(|c| !c.is_empty() && (c == "0" || !c.starts_with('0')))
}

/// Lenient UID check for stored files: real archives hold UIDs with
/// leading zeros in components, which PS3.5 forbids but which are harmless
/// as file names.
fn safe_uid(uid: &str) -> bool {
    !uid.is_empty()
        && uid.len() <= 64
        && uid.bytes().all(|b| b.is_ascii_digit() || b == b'.')
        && !uid.starts_with('.')
}

fn text(obj: &DefaultDicomObject, tag: dicom_core::Tag) -> String {
    obj.element_opt(tag)
        .ok()
        .flatten()
        .and_then(|e| e.to_str().ok())
        .map(|s| s.trim_end_matches(['\0', ' ']).trim().to_owned())
        .unwrap_or_default()
}

fn int(obj: &DefaultDicomObject, tag: dicom_core::Tag) -> Option<i64> {
    obj.element_opt(tag)
        .ok()
        .flatten()
        .and_then(|e| e.to_int::<i64>().ok())
}

/// What one Part 10 file would be indexed as, without storing it: STOW
/// checks the study before anything is written.
pub fn identify(bytes: &[u8]) -> Result<Instance> {
    read(bytes).map(|p| p.instance)
}

/// PS3.18 F.2.3: DS and IS values are JSON numbers. dicom-json gives them
/// as the strings they were read as; turn each into a number, keeping the
/// string when it is not one (a malformed file says what it says).
fn numbers(v: &mut serde_json::Value) {
    use serde_json::Value;
    let Value::Object(attrs) = v else { return };
    for a in attrs.values_mut() {
        let vr = a.get("vr").and_then(Value::as_str).unwrap_or("").to_owned();
        let Some(Value::Array(values)) = a.get_mut("Value") else {
            continue;
        };
        match vr.as_str() {
            "DS" | "IS" => {
                for x in values.iter_mut() {
                    if let Value::String(s) = x {
                        let t = s.trim();
                        let n = if vr == "IS" {
                            t.parse::<i64>().ok().map(Value::from)
                        } else {
                            t.parse::<f64>()
                                .ok()
                                .and_then(serde_json::Number::from_f64)
                                .map(|n| {
                                    // "2" in a DS stays an integer, as Orthanc
                                    // and DCMJS write it.
                                    t.parse::<i64>()
                                        .map(Value::from)
                                        .unwrap_or(Value::Number(n))
                                })
                        };
                        if let Some(n) = n {
                            *x = n;
                        }
                    }
                }
            }
            "SQ" => values.iter_mut().for_each(numbers),
            _ => {}
        }
    }
}

/// Parse a Part 10 file, stopping before Pixel Data when `header_only`.
fn open(bytes: &[u8], header_only: bool) -> Result<DefaultDicomObject> {
    let preamble = if bytes.len() >= 132 && &bytes[128..132] == b"DICM" {
        ReadPreamble::Always
    } else if bytes.len() >= 4 && &bytes[..4] == b"DICM" {
        ReadPreamble::Never
    } else {
        return Err(Error::NotDicom("no DICM marker".into()));
    };
    let o = OpenFileOptions::new().read_preamble(preamble);
    let o = if header_only {
        o.read_until(tags::PIXEL_DATA)
    } else {
        o
    };
    o.from_reader(bytes)
        .map_err(|e| Error::NotDicom(e.to_string()))
}

/// What an archive's index says of one file.
pub struct Parsed {
    pub instance: Instance,
    /// Without its count.
    pub series: SeriesRow,
    /// Without its counts and modalities.
    pub study: StudyRow,
}

/// `new`, or what was known before where the new file says nothing. A file
/// that takes the place of one that did say it (a copy with the patient taken
/// out, say) does clear it.
fn said(new: &mut String, had: &str, replaced: Option<&str>) {
    if new.is_empty() && replaced.is_none_or(str::is_empty) {
        had.clone_into(new);
    }
}

impl StudyRow {
    /// This study as a file just stored gives it, with what the archive
    /// already knew (`had`) where the file leaves a field empty: a mask or a
    /// report often comes without its patient. `replaced` is what the older
    /// copy of the same file said, if there was one.
    #[must_use]
    pub fn joined(mut self, had: &Self, replaced: Option<&Self>) -> Self {
        let replaced = replaced.filter(|r| r.study_instance_uid == self.study_instance_uid);
        macro_rules! join {
            ($($f:ident)*) => { $(said(&mut self.$f, &had.$f, replaced.map(|r| r.$f.as_str()));)* };
        }
        join!(patient_id patient_name patient_birth_date patient_sex study_date study_time
            accession_number study_id study_description referring_physician_name);
        self
    }
}

impl SeriesRow {
    /// As [`StudyRow::joined`]. The count of instances stays this one's.
    #[must_use]
    pub fn joined(mut self, had: &Self, replaced: Option<&Self>) -> Self {
        let replaced = replaced.filter(|r| r.series_instance_uid == self.series_instance_uid);
        macro_rules! join {
            ($($f:ident)*) => { $(said(&mut self.$f, &had.$f, replaced.map(|r| r.$f.as_str()));)* };
        }
        join!(modality series_description body_part_examined);
        if replaced.is_none_or(|r| r.series_number.is_none()) {
            self.series_number = self.series_number.or(had.series_number);
        }
        self
    }
}

/// Read a Part 10 file for an archive's index. Refuses one that is cut
/// short or damaged.
pub fn read(bytes: &[u8]) -> Result<Parsed> {
    // The whole file, Pixel Data included, so a cut-off or damaged file is
    // refused before it can replace a good copy.
    let obj = open(bytes, false)?;
    // An image without its pixels is a file cut short at an element
    // boundary.
    if obj.element_opt(tags::ROWS).ok().flatten().is_some()
        && obj.element_opt(tags::PIXEL_DATA).ok().flatten().is_none()
        && obj
            .element_opt(tags::FLOAT_PIXEL_DATA)
            .ok()
            .flatten()
            .is_none()
        && obj
            .element_opt(tags::DOUBLE_FLOAT_PIXEL_DATA)
            .ok()
            .flatten()
            .is_none()
    {
        return Err(Error::Missing("Pixel Data"));
    }
    let uid = |tag, what| {
        let v = text(&obj, tag);
        if safe_uid(&v) {
            Ok(v)
        } else {
            Err(Error::Missing(what))
        }
    };
    let sop = uid(tags::SOP_INSTANCE_UID, "SOP Instance UID")?;
    let series = uid(tags::SERIES_INSTANCE_UID, "Series Instance UID")?;
    let study = uid(tags::STUDY_INSTANCE_UID, "Study Instance UID")?;
    let sop_class = {
        let c = text(&obj, tags::SOP_CLASS_UID);
        if c.is_empty() {
            obj.meta()
                .media_storage_sop_class_uid()
                .trim_end_matches('\0')
                .to_owned()
        } else {
            c
        }
    };
    let sha = format!("{:x}", Sha256::digest(bytes));
    Ok(Parsed {
        instance: Instance {
            sop_instance_uid: sop,
            sop_class_uid: sop_class,
            series_instance_uid: series.clone(),
            study_instance_uid: study.clone(),
            instance_number: int(&obj, tags::INSTANCE_NUMBER),
            transfer_syntax_uid: obj
                .meta()
                .transfer_syntax()
                .trim_end_matches('\0')
                .to_owned(),
            rows: int(&obj, tags::ROWS),
            columns: int(&obj, tags::COLUMNS),
            frames: int(&obj, tags::NUMBER_OF_FRAMES),
            size: bytes.len() as i64,
            sha256: sha,
        },
        series: SeriesRow {
            series_instance_uid: series,
            study_instance_uid: study.clone(),
            modality: text(&obj, tags::MODALITY),
            series_number: int(&obj, tags::SERIES_NUMBER),
            series_description: text(&obj, tags::SERIES_DESCRIPTION),
            body_part_examined: text(&obj, tags::BODY_PART_EXAMINED),
            instances: 0,
        },
        study: StudyRow {
            study_instance_uid: study,
            patient_id: text(&obj, tags::PATIENT_ID),
            patient_name: text(&obj, tags::PATIENT_NAME),
            patient_birth_date: text(&obj, tags::PATIENT_BIRTH_DATE),
            patient_sex: text(&obj, tags::PATIENT_SEX),
            study_date: text(&obj, tags::STUDY_DATE),
            study_time: text(&obj, tags::STUDY_TIME),
            accession_number: text(&obj, tags::ACCESSION_NUMBER),
            study_id: text(&obj, tags::STUDY_ID),
            study_description: text(&obj, tags::STUDY_DESCRIPTION),
            referring_physician_name: text(&obj, tags::REFERRING_PHYSICIAN_NAME),
            modalities: Vec::new(),
            series: 0,
            instances: 0,
        },
    })
}

const SCHEMA: &str = "
PRAGMA foreign_keys = ON;
CREATE TABLE IF NOT EXISTS studies (
    study_uid TEXT PRIMARY KEY,
    patient_id TEXT NOT NULL, patient_name TEXT NOT NULL,
    patient_birth_date TEXT NOT NULL, patient_sex TEXT NOT NULL,
    study_date TEXT NOT NULL, study_time TEXT NOT NULL,
    accession_number TEXT NOT NULL, study_id TEXT NOT NULL,
    study_description TEXT NOT NULL, referring_physician_name TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS series (
    series_uid TEXT PRIMARY KEY,
    study_uid TEXT NOT NULL REFERENCES studies(study_uid) ON DELETE CASCADE,
    modality TEXT NOT NULL, series_number INTEGER,
    series_description TEXT NOT NULL, body_part_examined TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS series_study ON series(study_uid);
CREATE TABLE IF NOT EXISTS instances (
    sop_uid TEXT PRIMARY KEY,
    series_uid TEXT NOT NULL REFERENCES series(series_uid) ON DELETE CASCADE,
    sop_class_uid TEXT NOT NULL, instance_number INTEGER,
    transfer_syntax_uid TEXT NOT NULL,
    rows INTEGER, columns INTEGER, frames INTEGER,
    size INTEGER NOT NULL, sha256 TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS instances_series ON instances(series_uid);
";

/// Patina's own archive: files on disk and a SQLite index.
pub struct NativeStore {
    root: PathBuf,
    db: Mutex<Connection>,
}

impl NativeStore {
    /// Open (or create) an archive in `root`.
    pub fn open(root: impl AsRef<Path>) -> Result<Self> {
        let root = root.as_ref().to_path_buf();
        std::fs::create_dir_all(root.join("studies"))?;
        let db = Connection::open(root.join("index.db"))?;
        db.execute_batch(SCHEMA)?;
        Ok(Self {
            root,
            db: Mutex::new(db),
        })
    }

    fn path(&self, study: &str, series: &str, sop: &str) -> PathBuf {
        self.root
            .join("studies")
            .join(study)
            .join(series)
            .join(format!("{sop}.dcm"))
    }

    fn db(&self) -> std::sync::MutexGuard<'_, Connection> {
        // A panic while holding the lock leaves SQLite itself consistent.
        self.db
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn study_row(db: &Connection, uid: &str) -> Result<StudyRow> {
        let mut row = db
            .query_row(
                "SELECT study_uid, patient_id, patient_name, patient_birth_date, patient_sex,
                        study_date, study_time, accession_number, study_id, study_description,
                        referring_physician_name,
                        (SELECT COUNT(*) FROM series s WHERE s.study_uid = st.study_uid),
                        (SELECT COUNT(*) FROM instances i JOIN series s ON i.series_uid = s.series_uid
                          WHERE s.study_uid = st.study_uid)
                 FROM studies st WHERE study_uid = ?1",
                [uid],
                |r| {
                    Ok(StudyRow {
                        study_instance_uid: r.get(0)?,
                        patient_id: r.get(1)?,
                        patient_name: r.get(2)?,
                        patient_birth_date: r.get(3)?,
                        patient_sex: r.get(4)?,
                        study_date: r.get(5)?,
                        study_time: r.get(6)?,
                        accession_number: r.get(7)?,
                        study_id: r.get(8)?,
                        study_description: r.get(9)?,
                        referring_physician_name: r.get(10)?,
                        modalities: Vec::new(),
                        series: r.get(11)?,
                        instances: r.get(12)?,
                    })
                },
            )
            .optional()?
            .ok_or_else(|| Error::NotFound(format!("study {uid}")))?;
        let mut stmt =
            db.prepare("SELECT DISTINCT modality FROM series WHERE study_uid = ?1 AND modality != '' ORDER BY modality")?;
        row.modalities = stmt
            .query_map([uid], |r| r.get(0))?
            .collect::<rusqlite::Result<Vec<String>>>()?;
        Ok(row)
    }

    /// A study without its counts and modalities, which take longer to find.
    fn known_study(db: &Connection, uid: &str) -> Result<Option<StudyRow>> {
        let row = db
            .query_row(
                "SELECT study_uid, patient_id, patient_name, patient_birth_date, patient_sex,
                        study_date, study_time, accession_number, study_id, study_description,
                        referring_physician_name
                 FROM studies WHERE study_uid = ?1",
                [uid],
                |r| {
                    Ok(StudyRow {
                        study_instance_uid: r.get(0)?,
                        patient_id: r.get(1)?,
                        patient_name: r.get(2)?,
                        patient_birth_date: r.get(3)?,
                        patient_sex: r.get(4)?,
                        study_date: r.get(5)?,
                        study_time: r.get(6)?,
                        accession_number: r.get(7)?,
                        study_id: r.get(8)?,
                        study_description: r.get(9)?,
                        referring_physician_name: r.get(10)?,
                        modalities: Vec::new(),
                        series: 0,
                        instances: 0,
                    })
                },
            )
            .optional()?;
        Ok(row)
    }

    /// A series without its count.
    fn known_series(db: &Connection, uid: &str) -> Result<Option<SeriesRow>> {
        let row = db
            .query_row(
                "SELECT series_uid, study_uid, modality, series_number, series_description,
                        body_part_examined
                 FROM series WHERE series_uid = ?1",
                [uid],
                |r| {
                    Ok(SeriesRow {
                        series_instance_uid: r.get(0)?,
                        study_instance_uid: r.get(1)?,
                        modality: r.get(2)?,
                        series_number: r.get(3)?,
                        series_description: r.get(4)?,
                        body_part_examined: r.get(5)?,
                        instances: 0,
                    })
                },
            )
            .optional()?;
        Ok(row)
    }

    fn instance_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Instance> {
        Ok(Instance {
            sop_instance_uid: r.get(0)?,
            sop_class_uid: r.get(1)?,
            series_instance_uid: r.get(2)?,
            study_instance_uid: r.get(3)?,
            instance_number: r.get(4)?,
            transfer_syntax_uid: r.get(5)?,
            rows: r.get(6)?,
            columns: r.get(7)?,
            frames: r.get(8)?,
            size: r.get(9)?,
            sha256: r.get(10)?,
        })
    }

    const INSTANCE_COLS: &'static str = "i.sop_uid, i.sop_class_uid, i.series_uid, s.study_uid,
        i.instance_number, i.transfer_syntax_uid, i.rows, i.columns, i.frames, i.size, i.sha256
        FROM instances i JOIN series s ON i.series_uid = s.series_uid";

    /// Remove files whose rows are gone, then empty folders.
    fn remove_files(&self, paths: &[PathBuf]) {
        for p in paths {
            if let Err(e) = std::fs::remove_file(p)
                && e.kind() != std::io::ErrorKind::NotFound
            {
                log::warn!("dicom store: removing {}: {e}", p.display());
            }
            for dir in p.ancestors().skip(1).take(2) {
                // Fails (and stops) once the folder is not empty.
                if std::fs::remove_dir(dir).is_err() {
                    break;
                }
            }
        }
    }

    fn delete_where(&self, filter: &str, uid: &str) -> Result<u64> {
        let mut db = self.db();
        let tx = db.transaction()?;
        let doomed: Vec<(String, String, String)> = {
            let mut stmt = tx.prepare(&format!(
                "SELECT s.study_uid, s.series_uid, i.sop_uid FROM instances i
                 JOIN series s ON i.series_uid = s.series_uid WHERE {filter} = ?1"
            ))?;
            stmt.query_map([uid], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect::<rusqlite::Result<_>>()?
        };
        if doomed.is_empty() {
            return Err(Error::NotFound(uid.to_owned()));
        }
        for (_, _, sop) in &doomed {
            tx.execute("DELETE FROM instances WHERE sop_uid = ?1", [sop])?;
        }
        tx.execute(
            "DELETE FROM series WHERE NOT EXISTS (SELECT 1 FROM instances i WHERE i.series_uid = series.series_uid)",
            [],
        )?;
        tx.execute(
            "DELETE FROM studies WHERE NOT EXISTS (SELECT 1 FROM series s WHERE s.study_uid = studies.study_uid)",
            [],
        )?;
        tx.commit()?;
        drop(db);
        let paths: Vec<PathBuf> = doomed
            .iter()
            .map(|(st, se, sop)| self.path(st, se, sop))
            .collect();
        self.remove_files(&paths);
        Ok(doomed.len() as u64)
    }
}

impl DicomStore for NativeStore {
    fn store(&self, bytes: &[u8]) -> Result<Stored> {
        let p = read(bytes)?;
        let i = &p.instance;
        let mut db = self.db();
        let before: Option<(String, String, String)> = db
            .query_row(
                "SELECT i.sha256, s.study_uid, s.series_uid FROM instances i
                 JOIN series s ON i.series_uid = s.series_uid WHERE i.sop_uid = ?1",
                [&i.sop_instance_uid],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let outcome = match &before {
            None => Outcome::Stored,
            Some((sha, ..)) if *sha == i.sha256 => {
                return Ok(Stored {
                    outcome: Outcome::Unchanged,
                    instance: i.clone(),
                });
            }
            Some(_) => Outcome::Replaced,
        };
        let replaced = before.as_ref().and_then(|(_, study, series)| {
            let old = std::fs::read(self.path(study, series, &i.sop_instance_uid));
            read(&old.ok()?).ok()
        });
        // The file first, written beside its final name and renamed, so a
        // crash never leaves an index row without its file.
        let path = self.path(
            &i.study_instance_uid,
            &i.series_instance_uid,
            &i.sop_instance_uid,
        );
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("dcm.part");
        std::fs::write(&tmp, bytes)?;
        std::fs::rename(&tmp, &path)?;

        let tx = db.transaction()?;
        let mut st = p.study.clone();
        if let Some(had) = Self::known_study(&tx, &st.study_instance_uid)? {
            st = st.joined(&had, replaced.as_ref().map(|r| &r.study));
        }
        tx.execute(
            "INSERT INTO studies VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
             ON CONFLICT(study_uid) DO UPDATE SET
               patient_id = excluded.patient_id, patient_name = excluded.patient_name,
               patient_birth_date = excluded.patient_birth_date, patient_sex = excluded.patient_sex,
               study_date = excluded.study_date, study_time = excluded.study_time,
               accession_number = excluded.accession_number, study_id = excluded.study_id,
               study_description = excluded.study_description,
               referring_physician_name = excluded.referring_physician_name",
            params![
                st.study_instance_uid,
                st.patient_id,
                st.patient_name,
                st.patient_birth_date,
                st.patient_sex,
                st.study_date,
                st.study_time,
                st.accession_number,
                st.study_id,
                st.study_description,
                st.referring_physician_name
            ],
        )?;
        let mut se = p.series.clone();
        if let Some(had) = Self::known_series(&tx, &se.series_instance_uid)? {
            se = se.joined(&had, replaced.as_ref().map(|r| &r.series));
        }
        tx.execute(
            "INSERT INTO series VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(series_uid) DO UPDATE SET
               study_uid = excluded.study_uid, modality = excluded.modality,
               series_number = excluded.series_number,
               series_description = excluded.series_description,
               body_part_examined = excluded.body_part_examined",
            params![
                se.series_instance_uid,
                se.study_instance_uid,
                se.modality,
                se.series_number,
                se.series_description,
                se.body_part_examined
            ],
        )?;
        tx.execute(
            "INSERT INTO instances VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
             ON CONFLICT(sop_uid) DO UPDATE SET
               series_uid = excluded.series_uid, sop_class_uid = excluded.sop_class_uid,
               instance_number = excluded.instance_number,
               transfer_syntax_uid = excluded.transfer_syntax_uid,
               rows = excluded.rows, columns = excluded.columns, frames = excluded.frames,
               size = excluded.size, sha256 = excluded.sha256",
            params![
                i.sop_instance_uid,
                i.series_instance_uid,
                i.sop_class_uid,
                i.instance_number,
                i.transfer_syntax_uid,
                i.rows,
                i.columns,
                i.frames,
                i.size,
                i.sha256
            ],
        )?;
        // An instance that moved to another series or study leaves its old
        // parents empty.
        tx.execute(
            "DELETE FROM series WHERE NOT EXISTS (SELECT 1 FROM instances i WHERE i.series_uid = series.series_uid)",
            [],
        )?;
        tx.execute(
            "DELETE FROM studies WHERE NOT EXISTS (SELECT 1 FROM series s WHERE s.study_uid = studies.study_uid)",
            [],
        )?;
        tx.commit()?;
        drop(db);
        if let Some((_, old_study, old_series)) = before {
            let old = self.path(&old_study, &old_series, &i.sop_instance_uid);
            if old != path {
                self.remove_files(&[old]);
            }
        }
        Ok(Stored {
            outcome,
            instance: i.clone(),
        })
    }

    fn retrieve(&self, sop_instance_uid: &str) -> Result<Vec<u8>> {
        let i = self.instance(sop_instance_uid)?;
        let path = self.path(
            &i.study_instance_uid,
            &i.series_instance_uid,
            &i.sop_instance_uid,
        );
        Ok(std::fs::read(path)?)
    }

    fn studies(&self) -> Result<Vec<StudyRow>> {
        let db = self.db();
        let uids: Vec<String> = db
            .prepare("SELECT study_uid FROM studies ORDER BY study_date, study_time, study_uid")?
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        uids.iter().map(|u| Self::study_row(&db, u)).collect()
    }

    fn study(&self, study_instance_uid: &str) -> Result<StudyRow> {
        Self::study_row(&self.db(), study_instance_uid)
    }

    fn series(&self, study_instance_uid: &str) -> Result<Vec<SeriesRow>> {
        let db = self.db();
        let rows = db
            .prepare(
                "SELECT s.series_uid, s.study_uid, s.modality, s.series_number, s.series_description,
                        s.body_part_examined,
                        (SELECT COUNT(*) FROM instances i WHERE i.series_uid = s.series_uid)
                 FROM series s WHERE s.study_uid = ?1 ORDER BY s.series_number, s.series_uid",
            )?
            .query_map([study_instance_uid], |r| {
                Ok(SeriesRow {
                    series_instance_uid: r.get(0)?,
                    study_instance_uid: r.get(1)?,
                    modality: r.get(2)?,
                    series_number: r.get(3)?,
                    series_description: r.get(4)?,
                    body_part_examined: r.get(5)?,
                    instances: r.get(6)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        if rows.is_empty() {
            // Distinguish an unknown study from an empty answer.
            Self::study_row(&db, study_instance_uid)?;
        }
        Ok(rows)
    }

    fn instances(&self, series_instance_uid: &str) -> Result<Vec<Instance>> {
        let db = self.db();
        let rows = db
            .prepare(&format!(
                "SELECT {} WHERE i.series_uid = ?1 ORDER BY i.instance_number, i.sop_uid",
                Self::INSTANCE_COLS
            ))?
            .query_map([series_instance_uid], Self::instance_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        if rows.is_empty() {
            return Err(Error::NotFound(format!("series {series_instance_uid}")));
        }
        Ok(rows)
    }

    fn instance(&self, sop_instance_uid: &str) -> Result<Instance> {
        self.db()
            .query_row(
                &format!("SELECT {} WHERE i.sop_uid = ?1", Self::INSTANCE_COLS),
                [sop_instance_uid],
                Self::instance_row,
            )
            .optional()?
            .ok_or_else(|| Error::NotFound(format!("instance {sop_instance_uid}")))
    }

    fn delete_study(&self, study_instance_uid: &str) -> Result<u64> {
        self.delete_where("s.study_uid", study_instance_uid)
    }

    fn delete_series(&self, series_instance_uid: &str) -> Result<u64> {
        self.delete_where("s.series_uid", series_instance_uid)
    }

    fn delete_instance(&self, sop_instance_uid: &str) -> Result<u64> {
        self.delete_where("i.sop_uid", sop_instance_uid)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uids() {
        assert!(valid_uid("1.2.840.10008.1.2.1"));
        assert!(!valid_uid("1.2.03"));
        assert!(!valid_uid("1..2"));
        assert!(!valid_uid("../etc"));
        assert!(!valid_uid(&"1".repeat(65)));
        assert!(safe_uid("1.2.03"));
        assert!(!safe_uid("../etc"));
        assert!(!safe_uid("1/2"));
    }
}
