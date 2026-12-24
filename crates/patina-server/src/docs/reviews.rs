//! Figures, findings, reader studies, views of slides and review workflows.

use std::collections::HashSet;

use async_trait::async_trait;
use patina_core::Result;
use patina_core::study::{Read, ReadStatus, ReadSummary, Study};
use patina_core::work::{Assignment, Workflow};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{Docs, Query, Row, Text, Tx, failed, key, number, random, seq, whole};
use crate::db::{FigureRow, FindingRow, ViewRow, may_concern, now};
use crate::records::{FigureRecords, FindingRecords, StudyRecords, ViewRecords, WorkflowRecords};

fn text(v: &impl Serialize) -> Result<String> {
    serde_json::to_string(v).map_err(failed)
}

fn parse<T: DeserializeOwned>(text: &str) -> Result<T> {
    serde_json::from_str(text).map_err(failed)
}

// ---- figures and findings ----

#[derive(Serialize, Deserialize)]
struct FigureDoc {
    id: String,
    project: String,
    name: String,
    owner: String,
    definition: Text,
    revision: u64,
    seq: i64,
    created_at: String,
    updated_at: String,
}

impl Row for FigureDoc {
    const KIND: &'static str = "figure";

    fn key(&self) -> String {
        key(&[&self.id])
    }
}

#[derive(Serialize, Deserialize)]
struct FindingDoc {
    id: String,
    project: String,
    owner: String,
    body: Text,
    revision: u64,
    seq: i64,
    created_at: String,
    updated_at: String,
}

impl Row for FindingDoc {
    const KIND: &'static str = "finding";

    fn key(&self) -> String {
        key(&[&self.id])
    }
}

impl Docs {
    async fn figure_row(&self, f: FigureDoc) -> Result<FigureRow> {
        Ok(FigureRow {
            definition: self.read_text(f.definition).await?,
            id: f.id,
            project: f.project,
            name: f.name,
            owner: f.owner,
            revision: f.revision,
            created_at: f.created_at,
            updated_at: f.updated_at,
        })
    }

    async fn finding_row(&self, f: FindingDoc) -> Result<FindingRow> {
        Ok(FindingRow {
            body: self.read_text(f.body).await?,
            id: f.id,
            owner: f.owner,
            revision: f.revision,
            created_at: f.created_at,
            updated_at: f.updated_at,
        })
    }

    /// Clear up after a save: the text that no document names, which is the
    /// one it replaced, or the new one if it was not saved.
    async fn saved<T>(&self, new: Text, done: Result<Option<(Text, T)>>) -> Result<Option<T>> {
        match done {
            Ok(Some((old, out))) => {
                self.drop_texts([old]).await;
                Ok(Some(out))
            }
            other => {
                self.drop_texts([new]).await;
                other.map(|_| None)
            }
        }
    }
}

#[async_trait]
impl FigureRecords for Docs {
    async fn insert_figure(
        &self,
        id: &str,
        project: &str,
        name: &str,
        owner: &str,
        definition: &str,
    ) -> Result<()> {
        let t = now();
        let f = FigureDoc {
            id: id.to_owned(),
            project: project.to_owned(),
            name: name.to_owned(),
            owner: owner.to_owned(),
            definition: self.keep_text("figures", definition).await?,
            revision: 1,
            seq: seq(),
            created_at: t.clone(),
            updated_at: t,
        };
        whole!(self, |t| {
            if t.get::<FigureDoc>(&f.key()).await?.is_some() {
                return Err(failed(format!("a figure {id} already exists")));
            }
            t.put(&f)
        })
    }

    async fn update_figure(
        &self,
        id: &str,
        revision: u64,
        name: &str,
        definition: &str,
    ) -> Result<Option<u64>> {
        let new = self.keep_text("figures", definition).await?;
        let done = whole!(self, |t| {
            let f: Option<FigureDoc> = t.get(&key(&[id])).await?;
            let Some(mut f) = f.filter(|f| f.revision == revision) else {
                return Ok(None);
            };
            f.revision += 1;
            name.clone_into(&mut f.name);
            f.updated_at = now();
            let old = std::mem::replace(&mut f.definition, new.clone());
            t.put(&f)?;
            Ok(Some((old, f.revision)))
        });
        self.saved(new, done).await
    }

    async fn figure(&self, project: &str, id: &str) -> Result<Option<FigureRow>> {
        let f: Option<FigureDoc> = self.get(&key(&[id])).await?;
        match f.filter(|f| f.project == project) {
            Some(f) => self.figure_row(f).await.map(Some),
            None => Ok(None),
        }
    }

    async fn figures(&self, project: &str) -> Result<Vec<FigureRow>> {
        let all = self.find(Query::of("project", project).by("seq")).await?;
        let mut out = Vec::with_capacity(all.len());
        for f in all {
            out.push(self.figure_row(f).await?);
        }
        Ok(out)
    }

    async fn delete_figure(&self, id: &str) -> Result<()> {
        let id = key(&[id]);
        let old = whole!(self, |t| {
            let old: Option<FigureDoc> = t.get(&id).await?;
            t.delete::<FigureDoc>(&id);
            Ok(old)
        })?;
        self.drop_texts(old.map(|f| f.definition)).await;
        Ok(())
    }

    async fn delete_project_figures(&self, project: &str) -> Result<()> {
        let old = whole!(self, |t| {
            let old: Vec<FigureDoc> = t.find(Query::of("project", project)).await?;
            for f in &old {
                t.delete::<FigureDoc>(&f.key());
            }
            Ok(old)
        })?;
        self.drop_texts(old.into_iter().map(|f| f.definition)).await;
        Ok(())
    }
}

#[async_trait]
impl FindingRecords for Docs {
    async fn insert_finding(&self, id: &str, project: &str, owner: &str, body: &str) -> Result<()> {
        let t = now();
        let f = FindingDoc {
            id: id.to_owned(),
            project: project.to_owned(),
            owner: owner.to_owned(),
            body: self.keep_text("findings", body).await?,
            revision: 1,
            seq: seq(),
            created_at: t.clone(),
            updated_at: t,
        };
        whole!(self, |t| {
            if t.get::<FindingDoc>(&f.key()).await?.is_some() {
                return Err(failed(format!("a finding {id} already exists")));
            }
            t.put(&f)
        })
    }

    async fn update_finding(&self, id: &str, revision: u64, body: &str) -> Result<bool> {
        let new = self.keep_text("findings", body).await?;
        let done = whole!(self, |t| {
            let f: Option<FindingDoc> = t.get(&key(&[id])).await?;
            let Some(mut f) = f.filter(|f| f.revision == revision) else {
                return Ok(None);
            };
            f.revision += 1;
            f.updated_at = now();
            let old = std::mem::replace(&mut f.body, new.clone());
            t.put(&f)?;
            Ok(Some((old, ())))
        });
        Ok(self.saved(new, done).await?.is_some())
    }

    async fn finding(&self, project: &str, id: &str) -> Result<Option<FindingRow>> {
        let f: Option<FindingDoc> = self.get(&key(&[id])).await?;
        match f.filter(|f| f.project == project) {
            Some(f) => self.finding_row(f).await.map(Some),
            None => Ok(None),
        }
    }

    async fn findings(&self, project: &str) -> Result<Vec<FindingRow>> {
        let all = self.find(Query::of("project", project).by("seq")).await?;
        let mut out = Vec::with_capacity(all.len());
        for f in all {
            out.push(self.finding_row(f).await?);
        }
        Ok(out)
    }

    async fn delete_finding(&self, id: &str) -> Result<()> {
        let id = key(&[id]);
        let old = whole!(self, |t| {
            let old: Option<FindingDoc> = t.get(&id).await?;
            t.delete::<FindingDoc>(&id);
            Ok(old)
        })?;
        self.drop_texts(old.map(|f| f.body)).await;
        Ok(())
    }

    async fn delete_project_findings(&self, project: &str) -> Result<()> {
        let old = whole!(self, |t| {
            let old: Vec<FindingDoc> = t.find(Query::of("project", project)).await?;
            for f in &old {
                t.delete::<FindingDoc>(&f.key());
            }
            Ok(old)
        })?;
        self.drop_texts(old.into_iter().map(|f| f.body)).await;
        Ok(())
    }
}

// ---- reader studies ----

#[derive(Serialize, Deserialize)]
struct StudyDoc {
    id: String,
    /// [`Study`] as JSON.
    definition: String,
    seq: i64,
    created_at: String,
    updated_at: String,
}

impl Row for StudyDoc {
    const KIND: &'static str = "study";

    fn key(&self) -> String {
        key(&[&self.id])
    }
}

/// The current state of a read.
#[derive(Serialize, Deserialize)]
struct ReadDoc {
    study: String,
    reader: String,
    arm: String,
    case: String,
    seeded: bool,
    /// [`Read`] as JSON.
    read: String,
    updated_at: String,
}

fn read_key(study: &str, reader: &str, arm: &str, case: &str, seeded: bool) -> String {
    let seeded = if seeded { "seeded" } else { "" };
    key(&[study, reader, arm, case, seeded])
}

impl Row for ReadDoc {
    const KIND: &'static str = "study_read";

    fn key(&self) -> String {
        read_key(
            &self.study,
            &self.reader,
            &self.arm,
            &self.case,
            self.seeded,
        )
    }
}

/// A submitted read as it was before a later change.
#[derive(Serialize, Deserialize)]
struct ReadRevisionDoc {
    /// The read's id.
    of: String,
    study: String,
    revision: u32,
    read: String,
    saved_at: String,
}

impl Row for ReadRevisionDoc {
    const KIND: &'static str = "study_read_revision";

    fn key(&self) -> String {
        key(&[&self.of, &self.revision.to_string()])
    }
}

#[async_trait]
impl StudyRecords for Docs {
    async fn save_study(&self, s: &Study) -> Result<()> {
        let definition = text(s)?;
        whole!(self, |t| {
            let at = now();
            let was: Option<StudyDoc> = t.get(&key(&[&s.id])).await?;
            let (seq, created_at) =
                was.map_or_else(|| (seq(), at.clone()), |w| (w.seq, w.created_at));
            t.put(&StudyDoc {
                id: s.id.clone(),
                definition: definition.clone(),
                seq,
                created_at,
                updated_at: at,
            })
        })
    }

    async fn study(&self, id: &str) -> Result<Option<Study>> {
        let s: Option<StudyDoc> = self.get(&key(&[id])).await?;
        s.map(|s| parse(&s.definition)).transpose()
    }

    async fn studies(&self) -> Result<Vec<Study>> {
        let all: Vec<StudyDoc> = self.find(Query::all().by("seq")).await?;
        all.iter().map(|s| parse(&s.definition)).collect()
    }

    async fn delete_study(&self, id: &str) -> Result<()> {
        whole!(self, |t| {
            // Read before its reads, so that one saved at this moment, which
            // holds the study, is not left behind.
            t.get::<StudyDoc>(&key(&[id])).await?;
            for r in t.find::<ReadDoc>(Query::of("study", id)).await? {
                t.delete::<ReadDoc>(&r.key());
            }
            for r in t.find::<ReadRevisionDoc>(Query::of("study", id)).await? {
                t.delete::<ReadRevisionDoc>(&r.key());
            }
            t.delete::<StudyDoc>(&key(&[id]));
            Ok(())
        })
    }

    async fn study_read(
        &self,
        study: &str,
        reader: &str,
        arm: &str,
        case: &str,
        seeded: bool,
    ) -> Result<Option<Read>> {
        let id = read_key(study, reader, arm, case, seeded);
        let r: Option<ReadDoc> = self.get(&id).await?;
        r.map(|r| parse(&r.read)).transpose()
    }

    async fn put_study_read(&self, study: &str, r: &Read) -> Result<()> {
        let new = ReadDoc {
            study: study.to_owned(),
            reader: r.reader.clone(),
            arm: r.arm.clone(),
            case: r.case.clone(),
            seeded: r.seeded,
            read: text(r)?,
            updated_at: now(),
        };
        whole!(self, |t| {
            let of_study = key(&[study]);
            if t.get::<StudyDoc>(&of_study).await?.is_none() {
                return Err(failed(format!("no study {study}")));
            }
            t.hold::<StudyDoc>(&of_study);
            if let Some(old) = t.get::<ReadDoc>(&new.key()).await? {
                let was: Read = parse(&old.read)?;
                if was.status == ReadStatus::Submitted {
                    let kept = ReadRevisionDoc {
                        of: new.key(),
                        study: study.to_owned(),
                        revision: was.revision,
                        read: old.read,
                        saved_at: now(),
                    };
                    // The first one kept stays.
                    if t.get::<ReadRevisionDoc>(&kept.key()).await?.is_none() {
                        t.put(&kept)?;
                    }
                }
            }
            t.put(&new)
        })
    }

    async fn study_reads(&self, study: &str) -> Result<Vec<Read>> {
        let mut all: Vec<ReadDoc> = self.find(Query::of("study", study)).await?;
        all.sort_by(|a, b| {
            (&a.reader, &a.arm, &a.case, a.seeded).cmp(&(&b.reader, &b.arm, &b.case, b.seeded))
        });
        all.iter().map(|r| parse(&r.read)).collect()
    }

    async fn study_read_summaries(&self, study: &str) -> Result<Vec<ReadSummary>> {
        let all = self.study_reads(study).await?;
        Ok(all.iter().map(Read::summary).collect())
    }
}

// ---- views ----

#[derive(Serialize, Deserialize)]
struct ViewDoc {
    /// Its id: views made at once by several copies of the server differ.
    id: String,
    /// The slide, as `key(project, slide)`.
    of: String,
    seq: i64,
    at: String,
    actor: String,
    agent: bool,
    region: [f64; 4],
    downsample: f64,
    /// JSON.
    channels: Option<String>,
    via: String,
}

impl Row for ViewDoc {
    const KIND: &'static str = "slide_view";

    fn key(&self) -> String {
        self.id.clone()
    }
}

#[async_trait]
impl ViewRecords for Docs {
    async fn add_view(&self, project: &str, slide: &str, v: &ViewRow) -> Result<()> {
        let seq = seq();
        let new = ViewDoc {
            id: format!("{}-{:016x}", number(seq), random()?),
            of: key(&[project, slide]),
            seq,
            at: now(),
            actor: v.by.clone(),
            agent: v.agent,
            region: v.region,
            downsample: v.downsample,
            channels: (!v.channels.is_null()).then(|| v.channels.to_string()),
            via: v.via.clone(),
        };
        whole!(self, |t| { t.put(&new) })
    }

    async fn views(&self, project: &str, slide: &str) -> Result<Vec<ViewRow>> {
        let q = Query::of("of", key(&[project, slide])).by("seq");
        let all: Vec<ViewDoc> = self.find(q).await?;
        Ok(all
            .into_iter()
            .map(|v| ViewRow {
                at: v.at,
                by: v.actor,
                agent: v.agent,
                region: v.region,
                downsample: v.downsample,
                channels: v
                    .channels
                    .and_then(|c| serde_json::from_str(&c).ok())
                    .unwrap_or(Value::Null),
                via: v.via,
            })
            .collect())
    }
}

// ---- workflows ----

#[derive(Serialize, Deserialize)]
struct WorkflowDoc {
    id: String,
    project: String,
    /// [`Workflow`] as JSON.
    definition: String,
    seq: i64,
    created_at: String,
    updated_at: String,
}

impl Row for WorkflowDoc {
    const KIND: &'static str = "workflow";

    fn key(&self) -> String {
        key(&[&self.id])
    }
}

#[derive(Serialize, Deserialize)]
struct AssignmentDoc {
    workflow: String,
    case: String,
    assignee: String,
    assigned_by: String,
    assigned_at: String,
}

impl Row for AssignmentDoc {
    const KIND: &'static str = "assignment";

    fn key(&self) -> String {
        key(&[&self.workflow, &self.case])
    }
}

async fn remove_workflow(t: &mut Tx<'_>, id: &str) -> Result<()> {
    // Read before its cases, so that one given at this moment, which holds
    // the workflow, is not left behind.
    t.get::<WorkflowDoc>(&key(&[id])).await?;
    for a in t.find::<AssignmentDoc>(Query::of("workflow", id)).await? {
        t.delete::<AssignmentDoc>(&a.key());
    }
    t.delete::<WorkflowDoc>(&key(&[id]));
    Ok(())
}

#[async_trait]
impl WorkflowRecords for Docs {
    async fn save_workflow(&self, w: &Workflow) -> Result<()> {
        let definition = text(w)?;
        whole!(self, |t| {
            let at = now();
            let was: Option<WorkflowDoc> = t.get(&key(&[&w.id])).await?;
            // The project stays as it was first saved.
            let (project, seq, created_at) = was.map_or_else(
                || (w.project.clone(), seq(), at.clone()),
                |w| (w.project, w.seq, w.created_at),
            );
            t.put(&WorkflowDoc {
                id: w.id.clone(),
                project,
                definition: definition.clone(),
                seq,
                created_at,
                updated_at: at,
            })
        })
    }

    async fn workflow(&self, id: &str) -> Result<Option<Workflow>> {
        let w: Option<WorkflowDoc> = self.get(&key(&[id])).await?;
        w.map(|w| parse(&w.definition)).transpose()
    }

    async fn workflows(&self, project: &str) -> Result<Vec<Workflow>> {
        let all: Vec<WorkflowDoc> = self.find(Query::of("project", project).by("seq")).await?;
        all.iter().map(|w| parse(&w.definition)).collect()
    }

    async fn workflows_for(&self, login: &str) -> Result<Vec<Workflow>> {
        let given: Vec<AssignmentDoc> = self.find(Query::of("assignee", login)).await?;
        let mine: HashSet<&str> = given.iter().map(|a| &*a.workflow).collect();
        let all: Vec<WorkflowDoc> = self.find(Query::all().by("seq")).await?;
        let mut out = Vec::new();
        for d in all {
            let w: Workflow = parse(&d.definition)?;
            if mine.contains(&*d.id) || may_concern(&w, login) {
                out.push(w);
            }
        }
        Ok(out)
    }

    async fn delete_workflow(&self, id: &str) -> Result<()> {
        whole!(self, |t| { remove_workflow(&mut t, id).await })
    }

    async fn delete_project_workflows(&self, project: &str) -> Result<()> {
        whole!(self, |t| {
            for w in t.find::<WorkflowDoc>(Query::of("project", project)).await? {
                remove_workflow(&mut t, &w.id).await?;
            }
            Ok(())
        })
    }

    async fn assignments(&self, workflow: &str) -> Result<Vec<Assignment>> {
        let q = Query::of("workflow", workflow).by("case");
        let all: Vec<AssignmentDoc> = self.find(q).await?;
        Ok(all
            .into_iter()
            .map(|a| Assignment {
                case: a.case,
                assignee: a.assignee,
                assigned_by: a.assigned_by,
                assigned_at: a.assigned_at,
            })
            .collect())
    }

    async fn assign(
        &self,
        workflow: &str,
        cases: &[String],
        assignee: Option<&str>,
        by: &str,
    ) -> Result<usize> {
        let ids: Vec<String> = cases.iter().map(|c| key(&[workflow, c])).collect();
        whole!(self, |t| {
            let of = key(&[workflow]);
            if t.get::<WorkflowDoc>(&of).await?.is_none() {
                return Err(failed(format!("no workflow {workflow}")));
            }
            t.hold::<WorkflowDoc>(&of);
            t.load::<AssignmentDoc>(ids.iter().cloned()).await?;
            let mut n = 0;
            for (case, id) in cases.iter().zip(&ids) {
                let was: Option<AssignmentDoc> = t.get(id).await?;
                match assignee {
                    Some(a) if was.as_ref().is_none_or(|w| w.assignee != a) => {
                        t.put(&AssignmentDoc {
                            workflow: workflow.to_owned(),
                            case: case.clone(),
                            assignee: a.to_owned(),
                            assigned_by: by.to_owned(),
                            assigned_at: now(),
                        })?;
                        n += 1;
                    }
                    None if was.is_some() => {
                        t.delete::<AssignmentDoc>(id);
                        n += 1;
                    }
                    _ => {}
                }
            }
            Ok(n)
        })
    }
}
