//! Review workflow tables: each workflow's definition, and who reviews
//! which of its cases. Progress is not stored here: it is read from the
//! slides' own review pairs ([`patina_core::work`]).
//!
//! Like the study tables, these are added with `CREATE TABLE IF NOT
//! EXISTS` when the database opens.

use patina_core::Result;
use patina_core::work::{Assignment, Workflow};
use rusqlite::{Connection, OptionalExtension, params};

use super::{Db, db, now};

pub(super) const TABLES: &str = r#"
CREATE TABLE IF NOT EXISTS workflow (
    id TEXT PRIMARY KEY,
    project TEXT NOT NULL,
    -- The whole definition as JSON (patina_core::work::Workflow).
    definition TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS workflow_project ON workflow(project);
CREATE TABLE IF NOT EXISTS workflow_case (
    workflow TEXT NOT NULL REFERENCES workflow(id) ON DELETE CASCADE,
    case_id TEXT NOT NULL,
    assignee TEXT NOT NULL,
    assigned_by TEXT NOT NULL,
    assigned_at TEXT NOT NULL,
    PRIMARY KEY (workflow, case_id)
);
CREATE INDEX IF NOT EXISTS workflow_case_assignee ON workflow_case(assignee);
"#;

pub(super) fn create(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(TABLES)
}

fn parse(text: &str) -> rusqlite::Result<Workflow> {
    serde_json::from_str(text).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e))
    })
}

impl Db {
    pub fn save_workflow(&self, w: &Workflow) -> Result<()> {
        let def = serde_json::to_string(w)
            .map_err(|e| db(rusqlite::Error::ToSqlConversionFailure(Box::new(e))))?;
        let t = now();
        self.with(|c| {
            c.execute(
                "INSERT INTO workflow (id, project, definition, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?4)
                 ON CONFLICT(id) DO UPDATE SET definition = ?3, updated_at = ?4",
                params![w.id, w.project, def, t],
            )
        })?;
        Ok(())
    }

    pub fn workflow(&self, id: &str) -> Result<Option<Workflow>> {
        self.with(|c| {
            c.query_row("SELECT definition FROM workflow WHERE id = ?1", [id], |r| {
                r.get::<_, String>(0)
            })
            .optional()?
            .map(|t| parse(&t))
            .transpose()
        })
    }

    /// The project's workflows, oldest first.
    pub fn workflows(&self, project: &str) -> Result<Vec<Workflow>> {
        self.with(|c| {
            let mut s = c.prepare(
                "SELECT definition FROM workflow WHERE project = ?1 ORDER BY created_at, id",
            )?;
            s.query_map([project], |r| r.get::<_, String>(0))?
                .map(|t| parse(&t?))
                .collect()
        })
    }

    /// Workflows with a case assigned to `login`, whose second checks may
    /// fall to them, or (other than PHI review) that name them a reviewer,
    /// oldest first.
    pub fn workflows_for(&self, login: &str) -> Result<Vec<Workflow>> {
        let all: Vec<(Workflow, bool)> = self.with(|c| {
            let mut s = c.prepare(
                "SELECT definition, id IN
                   (SELECT workflow FROM workflow_case WHERE assignee = ?1)
                 FROM workflow ORDER BY created_at, id",
            )?;
            s.query_map([login], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?))
            })?
            .map(|t| {
                let (d, mine) = t?;
                Ok((parse(&d)?, mine))
            })
            .collect()
        })?;
        Ok(all
            .into_iter()
            .filter(|(w, mine)| {
                *mine
                    // Other workflows' unassigned cases fall to their
                    // reviewers.
                    || (w.template != patina_core::workflow::PHI_REVIEW
                        && w.reviewers.iter().any(|l| l == login))
                    || (w.second_check > 0
                        && (w.second_checkers.iter().any(|l| l == login)
                            || (w.second_checkers.is_empty()
                                && w.reviewers.iter().any(|l| l == login))))
            })
            .map(|(w, _)| w)
            .collect())
    }

    pub fn delete_workflow(&self, id: &str) -> Result<()> {
        self.with(|c| {
            c.execute("DELETE FROM workflow_case WHERE workflow = ?1", [id])?;
            c.execute("DELETE FROM workflow WHERE id = ?1", [id])
        })?;
        Ok(())
    }

    /// Remove a deleted project's workflows.
    pub fn delete_project_workflows(&self, project: &str) -> Result<()> {
        self.with(|c| {
            c.execute(
                "DELETE FROM workflow_case WHERE workflow IN
                   (SELECT id FROM workflow WHERE project = ?1)",
                [project],
            )?;
            c.execute("DELETE FROM workflow WHERE project = ?1", [project])
        })?;
        Ok(())
    }

    pub fn assignments(&self, workflow: &str) -> Result<Vec<Assignment>> {
        self.with(|c| {
            let mut s = c.prepare(
                "SELECT case_id, assignee, assigned_by, assigned_at FROM workflow_case
                 WHERE workflow = ?1 ORDER BY case_id",
            )?;
            s.query_map([workflow], |r| {
                Ok(Assignment {
                    case: r.get(0)?,
                    assignee: r.get(1)?,
                    assigned_by: r.get(2)?,
                    assigned_at: r.get(3)?,
                })
            })?
            .collect()
        })
    }

    /// Give `cases` to `assignee`, or take them back from whoever has them
    /// when `assignee` is `None`. Returns how many rows changed.
    pub fn assign(
        &self,
        workflow: &str,
        cases: &[String],
        assignee: Option<&str>,
        by: &str,
    ) -> Result<usize> {
        let t = now();
        self.with(|c| {
            let tx = c.transaction()?;
            let mut n = 0;
            for case in cases {
                n += match assignee {
                    Some(a) => tx.execute(
                        "INSERT INTO workflow_case (workflow, case_id, assignee, assigned_by, assigned_at)
                         VALUES (?1, ?2, ?3, ?4, ?5)
                         ON CONFLICT(workflow, case_id) DO UPDATE
                           SET assignee = ?3, assigned_by = ?4, assigned_at = ?5
                           WHERE assignee != ?3",
                        params![workflow, case, a, by, t],
                    )?,
                    None => tx.execute(
                        "DELETE FROM workflow_case WHERE workflow = ?1 AND case_id = ?2",
                        params![workflow, case],
                    )?,
                };
            }
            tx.commit()?;
            Ok(n)
        })
    }
}
