//! Workflows over the CT series of a project's DICOM archive: a model
//! outlines the anatomy, a person accepts the outlines or leaves the scan
//! out, and the accepted ones are measured into the patient data.
//!
//! The step functions of [`patina_core::workflow`] read slide records, so a
//! series is given to them as one. Whether it is outlined is read from the
//! archive, never remembered: outlines drawn again make the person's answer
//! stale. What a person answered and what was measured is kept in the run
//! ([`Workflow::records`]).

use std::collections::BTreeMap;
use std::sync::Arc;

use patina_core::project::{KeyValue, Slide};
use patina_core::setup::CASE_KEY;
use patina_core::work::{self, Workflow};
use patina_core::workflow::{self as wft, StepRecord, TaskState, Template};
use serde_json::{Value, json};

use crate::anatomy::{FEWEST, kept, series_of, under_way};
use crate::db::{self, User};
use crate::dicomweb::{archive_error, blocking_api};
use crate::error::{ApiError, ApiResult};
use crate::features::{ForStep, Task, names};
use crate::jobs::Job;
use crate::server::{Handle, Server};
use crate::{anatomy, features};

/// The steps' commands that work on scans.
pub(crate) const COMMANDS: [&str; 2] = [OUTLINE, MEASURE];
const OUTLINE: &str = "anatomy.outline";
const MEASURE: &str = "features.measure";

/// What a run's settings ask for.
struct Plan {
    structures: Vec<String>,
    fast: bool,
}

impl Plan {
    fn of(t: &Template, w: &Workflow) -> ApiResult<Self> {
        let text = |name: &str| {
            let v = wft::setting(t, w, name);
            v.as_str().unwrap_or_default().trim().to_owned()
        };
        let fast = match text("network").as_str() {
            "fine" => false,
            "coarse" => true,
            other => {
                return Err(ApiError::bad(format!(
                    "network is fine or coarse, not {other:?}"
                )));
            }
        };
        Ok(Self {
            structures: names(text("structures").split(','))?,
            fast,
        })
    }
}

/// Refuse a run whose settings can't be followed.
pub(crate) fn check(t: &Template, w: &Workflow) -> ApiResult<()> {
    Plan::of(t, w).map(|_| ())
}

fn step_of<'a>(t: &'a Template, command: &str) -> Option<&'a str> {
    let mut all = t.steps.iter();
    let s = all.find(|s| s.command.as_deref() == Some(command))?;
    Some(&s.id)
}

fn does(job: &Job, w: &Workflow) -> bool {
    let task = job.spec.task.as_ref();
    task.is_some_and(|t| t["step"]["workflow"] == w.id.as_str())
}

/// The CT series of the project's archive as the run's records, with what
/// each step has done.
pub(crate) async fn units(st: &Server, t: &Template, w: &Workflow) -> ApiResult<Vec<Slide>> {
    let studies = st.db.dicom_studies(&w.project).await?;
    if studies.is_empty() {
        return Ok(Vec::new());
    }
    let busy = |jobs: Vec<Arc<Job>>| -> Vec<String> {
        let on = jobs.iter().filter_map(|j| series_of(j));
        on.map(str::to_owned).collect()
    };
    let outlining = busy(under_way(st, anatomy::KIND).await);
    let mut measuring = under_way(st, features::KIND).await;
    measuring.retain(|j| does(j, w));
    let measuring = busy(measuring);
    let archive = st.archive()?;
    let (outline, measure) = (step_of(t, OUTLINE), step_of(t, MEASURE));
    let (outline, measure) = (outline.map(str::to_owned), measure.map(str::to_owned));
    let (run, mut records) = (w.id.clone(), w.records.clone());
    blocking_api(move || {
        let mut out = Vec::new();
        for study in studies {
            let about = archive.study(&study).map_err(archive_error)?;
            let have = kept(archive.as_ref(), &study).map_err(ApiError::internal)?;
            for s in archive.series(&study).map_err(archive_error)? {
                if s.modality != "CT" || s.instances < FEWEST {
                    continue;
                }
                let uid = &s.series_instance_uid;
                let id = wft::scan_id(&study, uid);
                let mut done = records.remove(&id).unwrap_or_default();
                if let Some(step) = &outline {
                    let file = have.iter().find(|h| h.0 == *uid);
                    let outputs = file.map(|h| ("outlines".to_owned(), json!(h.1)));
                    let state = match outlining.contains(uid) {
                        true => Some(TaskState::Running),
                        false => file.map(|_| TaskState::Done),
                    };
                    if let Some(state) = state {
                        let r = record(state, outputs.into_iter().collect());
                        done.insert(step.clone(), r);
                    }
                }
                if let Some(step) = measure.as_ref().filter(|_| measuring.contains(uid)) {
                    done.insert(step.clone(), record(TaskState::Running, BTreeMap::new()));
                }
                let mut metadata = Vec::new();
                let patient = about.patient_id.trim();
                if !patient.is_empty() {
                    metadata.push(pair("", CASE_KEY.into(), patient.to_owned()));
                }
                for (step, r) in &done {
                    let value = serde_json::to_string(r).map_err(ApiError::internal)?;
                    metadata.push(pair(wft::SOURCE, wft::record_key(&run, step), value));
                }
                let name = match s.series_description.trim() {
                    "" => format!("CT, {} slices", s.instances),
                    d => d.to_owned(),
                };
                out.push(Slide {
                    uri: id.clone(),
                    id,
                    name,
                    metadata,
                    ..Slide::default()
                });
            }
        }
        out.sort_by(|a, b| (&a.name, &a.id).cmp(&(&b.name, &b.id)));
        Ok(out)
    })
    .await
}

fn pair(source: &str, key: String, value: String) -> KeyValue {
    KeyValue {
        key,
        value,
        source: source.to_owned(),
    }
}

fn record(state: TaskState, outputs: BTreeMap<String, Value>) -> StepRecord {
    StepRecord {
        state,
        by: String::new(),
        at: String::new(),
        template: String::new(),
        outputs,
        note: String::new(),
        inputs: String::new(),
        agent: false,
    }
}

/// The jobs of a run: `jobs` that wait or run now, and `problems`, why the
/// last one failed on a scan where its step is still due.
pub(crate) async fn jobs_of(st: &Server, t: &Template, w: &Workflow, all: &[Slide]) -> Value {
    let jobs = st.jobs.run(|jobs| jobs.list()).await;
    let (mut now, mut problems) = (Vec::new(), Vec::new());
    for unit in all {
        let states = wft::slide_states(t, w, unit);
        let series = wft::scan_parts(&unit.id).map(|x| x.1);
        for (kind, command) in [(anatomy::KIND, OUTLINE), (features::KIND, MEASURE)] {
            let step = step_of(t, command);
            let state = states.iter().find(|(s, _)| Some(s.as_str()) == step);
            // Newest first.
            let last = jobs.iter().find(|j| {
                let mine = kind == anatomy::KIND || does(j, w);
                j.spec.kind == kind && series_of(j) == series && mine
            });
            let (Some((step, state)), Some(last)) = (state, last) else {
                continue;
            };
            let job = last.status();
            if !last.is_finished() {
                now.push(json!(job));
            } else if job.state == "failed" && matches!(state, TaskState::Ready | TaskState::Stale)
            {
                problems.push(json!({ "slide": unit.id, "name": unit.name, "step": step,
                    "why": job.error }));
            }
        }
    }
    json!({ "jobs": now, "problems": problems })
}

/// Put the `problems` of [`jobs_of`] on the scans they are about, so that a
/// list says a step failed instead of that it is waited for.
pub(crate) fn say_problems(t: &Template, jobs: &Value, rows: &mut [work::CaseRow]) {
    let mut why = BTreeMap::new();
    for p in jobs["problems"].as_array().into_iter().flatten() {
        let step = p["step"].as_str().unwrap_or_default();
        let name = t.step(step).map_or(step, |s| s.name.as_str());
        let told = p["why"].as_str().filter(|w| !w.trim().is_empty());
        let text = format!("{name}: {}", told.unwrap_or("it failed"));
        // The first step that failed is the one the others wait for.
        why.entry(p["slide"].as_str().unwrap_or_default())
            .or_insert(text);
    }
    for c in rows {
        for s in &mut c.slides {
            s.problem = why.get(s.id.as_str()).cloned();
        }
        if let Some(n) = &mut c.next {
            n.problem = why.get(n.id.as_str()).cloned();
        }
    }
}

/// Start the jobs of a run's automatic steps that are due.
pub(crate) async fn start(
    st: &Arc<Server>,
    user: &User,
    t: &Template,
    w: &Workflow,
    all: &[Slide],
    mut due: BTreeMap<String, Vec<(String, String)>>,
) -> ApiResult<Value> {
    let plan = Plan::of(t, w)?;
    let mut jobs = Vec::new();
    let unit = |id: &str| all.iter().find(|s| s.id == id);
    for (id, _) in due.remove(OUTLINE).unwrap_or_default() {
        let (Some(s), Some(on)) = (unit(&id), wft::scan_parts(&id)) else {
            continue;
        };
        let job = anatomy::submit(st, user, &w.project, on, &s.name, plan.fast).await;
        jobs.push(job.status());
    }
    let step = step_of(t, MEASURE).unwrap_or_default();
    for (id, _) in due.remove(MEASURE).unwrap_or_default() {
        let (Some(s), Some(on)) = (unit(&id), wft::scan_parts(&id)) else {
            continue;
        };
        let task = Task {
            study: on.0.to_owned(),
            series: on.1.to_owned(),
            structures: plan.structures.clone(),
            // The step is due only on outlines Patina's model drew.
            outlines: Some("patina".into()),
            settings: "ct".into(),
            step: Some(ForStep {
                workflow: w.id.clone(),
                step: step.to_owned(),
                inputs: wft::inputs_of(t, w, s, step),
            }),
        };
        let job = features::submit(st, user, &w.project, &s.name, task).await;
        jobs.push(job.status());
    }
    Ok(json!({ "slides": jobs.len(), "jobs": jobs }))
}

/// The run, if what a job measured is still what a person accepted: the
/// same outlines, the same answer, the same settings.
pub(crate) async fn still_accepted(
    st: &Server,
    p: &str,
    task: &Task,
    step: &ForStep,
) -> ApiResult<Workflow> {
    let w = crate::workflows::workflow_of(st, p, &step.workflow).await?;
    let id = wft::scan_id(&task.study, &task.series);
    let changed = || ApiError::bad("The outlines or their check changed while it was measured");
    let t = wft::template_of(&w).ok_or_else(changed)?;
    let all = units(st, &t, &w).await?;
    let unit = all.iter().find(|s| s.id == id).ok_or_else(changed)?;
    if wft::inputs_of(&t, &w, unit, &step.step) != step.inputs {
        return Err(changed());
    }
    Ok(w)
}

/// Note in the run that a series was measured, and into which tables.
pub(crate) fn measured(w: &mut Workflow, task: &Task, s: &ForStep, by: &str, tables: &[String]) {
    let mut r = record(
        TaskState::Done,
        [("tables".to_owned(), json!(tables))].into(),
    );
    r.by = by.to_owned();
    r.at = db::now();
    r.template = format!("{}@{}", w.template, w.template_version);
    r.inputs.clone_from(&s.inputs);
    let id = wft::scan_id(&task.study, &task.series);
    w.records.entry(id).or_default().insert(s.step.clone(), r);
}

/// Keep a person's answer on one scan. The caller holds the project. An
/// answer that leaves the scan out takes its numbers out of the patient data.
pub(crate) async fn keep_answer(
    st: &Server,
    user: &User,
    h: &Handle,
    (t, w): (&Template, &mut Workflow),
    unit: &str,
    (step, answer): (&str, StepRecord),
) -> ApiResult<()> {
    let left_out = t.step(step).is_some_and(|s| {
        let o = &s.sheet["outcome"];
        let given = o["from"].as_str().and_then(|k| answer.outputs.get(k));
        let stops = o["stop_on"].as_array();
        given.is_some_and(|v| stops.is_some_and(|a| a.contains(v)))
    });
    let records = w.records.entry(unit.to_owned()).or_default();
    records.insert(step.to_owned(), answer);
    if left_out
        && let Some(r) = step_of(t, MEASURE).and_then(|m| records.remove(m))
        && let Some((_, series)) = wft::scan_parts(unit)
    {
        let tables = r.outputs.get("tables").cloned().unwrap_or_default();
        let tables: Vec<String> = serde_json::from_value(tables).unwrap_or_default();
        st.drop_features(user, h, &tables, series).await?;
    }
    st.db.save_workflow(w).await?;
    Ok(())
}
