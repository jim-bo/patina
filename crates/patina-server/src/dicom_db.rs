//! Which project holds which DICOM study. The archive itself
//! (patina-dicom-store) knows nothing of projects; permissions come from
//! this table: a person may see a study when they may see a project that
//! holds it.
//!
//! Added with `CREATE TABLE IF NOT EXISTS`, like the other later tables.

use patina_core::Result;
use rusqlite::{Connection, OptionalExtension, params};

use super::{Db, now};

const TABLES: &str = "
CREATE TABLE IF NOT EXISTS dicom_study (
    project TEXT NOT NULL,
    study_uid TEXT NOT NULL,
    added_by TEXT NOT NULL,
    added_at TEXT NOT NULL,
    PRIMARY KEY (project, study_uid)
);
CREATE INDEX IF NOT EXISTS dicom_study_uid ON dicom_study (study_uid);
CREATE TABLE IF NOT EXISTS dicom_public (
    study_uid TEXT PRIMARY KEY,
    source TEXT NOT NULL,
    added_at TEXT NOT NULL
);
";

pub(super) fn create(c: &Connection) -> rusqlite::Result<()> {
    c.execute_batch(TABLES)
}

/// What [`Db::claim_dicom_study`] found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Claim {
    /// The project already held the study.
    Held,
    /// The study was new to the server; the project now holds it.
    New,
    /// Another project holds the study, so this one may not add to it.
    Taken,
}

impl Db {
    /// Let `project` store instances of `study`: it may if it already
    /// holds the study, or if no project does (then it holds it from now
    /// on). One transaction, so two projects cannot both claim a new study.
    pub fn claim_dicom_study(&self, project: &str, study: &str, login: &str) -> Result<Claim> {
        self.with(|c| {
            let tx = c.transaction()?;
            let holders: Vec<String> = {
                let mut q = tx.prepare("SELECT project FROM dicom_study WHERE study_uid = ?1")?;
                q.query_map([study], |r| r.get(0))?
                    .collect::<rusqlite::Result<_>>()?
            };
            let claim = if holders.iter().any(|p| p == project) {
                Claim::Held
            } else if holders.is_empty() {
                tx.execute(
                    "INSERT INTO dicom_study (project, study_uid, added_by, added_at)
                     VALUES (?1, ?2, ?3, ?4)",
                    params![project, study, login, now()],
                )?;
                Claim::New
            } else {
                Claim::Taken
            };
            tx.commit()?;
            Ok(claim)
        })
    }

    /// Does `project` hold `study`?
    pub fn holds_dicom_study(&self, project: &str, study: &str) -> Result<bool> {
        self.with(|c| {
            c.query_row(
                "SELECT 1 FROM dicom_study WHERE project = ?1 AND study_uid = ?2",
                params![project, study],
                |_| Ok(()),
            )
            .optional()
            .map(|r| r.is_some())
        })
    }

    /// Whether a project other than `project` holds `study`.
    pub fn dicom_study_holder_other(&self, project: &str, study: &str) -> Result<bool> {
        self.with(|c| {
            c.query_row(
                "SELECT 1 FROM dicom_study WHERE project <> ?1 AND study_uid = ?2",
                params![project, study],
                |_| Ok(()),
            )
            .optional()
            .map(|r| r.is_some())
        })
    }

    /// The studies `project` holds, oldest first.
    pub fn dicom_studies(&self, project: &str) -> Result<Vec<String>> {
        self.with(|c| {
            let mut q = c.prepare(
                "SELECT study_uid FROM dicom_study WHERE project = ?1 ORDER BY added_at, rowid",
            )?;
            q.query_map([project], |r| r.get(0))?.collect()
        })
    }

    /// Let go of every study `project` holds. Returns the studies no
    /// project holds any more, for the caller to delete from the archive.
    pub fn release_project_dicom(&self, project: &str) -> Result<Vec<String>> {
        self.with(|c| {
            let tx = c.transaction()?;
            let held: Vec<String> = {
                let mut q = tx.prepare("SELECT study_uid FROM dicom_study WHERE project = ?1")?;
                q.query_map([project], |r| r.get(0))?
                    .collect::<rusqlite::Result<_>>()?
            };
            tx.execute("DELETE FROM dicom_study WHERE project = ?1", [project])?;
            let mut free = Vec::new();
            for study in held {
                let other = tx
                    .query_row(
                        "SELECT 1 FROM dicom_study WHERE study_uid = ?1",
                        [&study],
                        |_| Ok(()),
                    )
                    .optional()?;
                if other.is_none() {
                    free.push(study);
                }
            }
            tx.commit()?;
            Ok(free)
        })
    }

    /// Note that `study` came from a public source (`source`, such as
    /// `idc`), so `[dicom] keep_public_studies` may keep its files.
    pub fn mark_dicom_public(&self, study: &str, source: &str) -> Result<()> {
        self.with(|c| {
            c.execute(
                "INSERT OR IGNORE INTO dicom_public (study_uid, source, added_at)
                 VALUES (?1, ?2, ?3)",
                params![study, source, now()],
            )
        })?;
        Ok(())
    }

    /// Did `study` come from a public source?
    pub fn dicom_study_is_public(&self, study: &str) -> Result<bool> {
        self.with(|c| {
            c.query_row(
                "SELECT 1 FROM dicom_public WHERE study_uid = ?1",
                [study],
                |_| Ok(()),
            )
            .optional()
            .map(|r| r.is_some())
        })
    }

    /// Forget that `study` came from a public source: its files are gone.
    pub fn forget_dicom_public(&self, study: &str) -> Result<()> {
        self.with(|c| c.execute("DELETE FROM dicom_public WHERE study_uid = ?1", [study]))?;
        Ok(())
    }

    /// Take `study` out of `project`. Returns whether any project still
    /// holds it, so the caller knows when to delete it from the archive.
    pub fn release_dicom_study(&self, project: &str, study: &str) -> Result<bool> {
        self.with(|c| {
            c.execute(
                "DELETE FROM dicom_study WHERE project = ?1 AND study_uid = ?2",
                params![project, study],
            )?;
            c.query_row(
                "SELECT 1 FROM dicom_study WHERE study_uid = ?1",
                [study],
                |_| Ok(()),
            )
            .optional()
            .map(|r| r.is_some())
        })
    }
}
