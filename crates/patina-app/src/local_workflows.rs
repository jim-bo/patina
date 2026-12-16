//! Workflow runs on this computer: the same runs, steps and checks as on a
//! server, kept in the slide library with the person at the desk as the
//! only reviewer. The answers to `workflow.*` have the server's shapes, so
//! the Set up, Progress, QC check and My work windows work on both.
//! See `docs/workflows.md`.

use patina_core::Slide;
use patina_core::project::{ProjectStore, SlideQuery};
use patina_core::work::{self, Workflow};
use patina_core::workflow::{self as wft, TemplateSummary};
use patina_project::LocalStore;
use serde_json::{Value, json};

use crate::loader::block_on;

/// What the `server` argument of the `workflow.*` commands is for this
/// computer's library.
pub const LOCAL: &str = "local";

/// The automatic steps this computer runs itself.
const RUNS_HERE: [&str; 2] = ["qc.tissue", "qc.metrics"];

/// A library project's id and name, by id or name.
pub fn project(store: &LocalStore, project: &str) -> Result<(String, String), String> {
    let id = store
        .find_project(project)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("no project {project} in the library"))?;
    let name = store
        .projects()
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|p| p.id == id)
        .map_or_else(|| id.clone(), |p| p.name);
    Ok((id, name))
}

pub fn slides(store: &LocalStore, project: &str) -> Result<Vec<Slide>, String> {
    block_on(store.query_slides(&project.to_owned(), &SlideQuery::default()))
        .map_err(|e| e.to_string())
}

fn run_of(store: &LocalStore, project: &str, id: &str) -> Result<Workflow, String> {
    store
        .workflow_runs(Some(project))
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|w| w.id == id)
        .ok_or_else(|| format!("no workflow {id} on this project"))
}

/// A run as `workflow.status` lists it: with its summary, and in full with
/// its cases and each step's slides. Every case is the person's own.
fn detail(w: &Workflow, slides: &[Slide], me: &str, full: bool) -> Value {
    let rows = work::case_rows(w, slides, &[], Some(me));
    let mut v = json!(w);
    v["summary"] = json!(work::summary(&rows));
    if full {
        v["reviewer_rows"] = json!(work::reviewer_rows(w, &rows));
        v["case_rows"] = json!(rows);
        if let Some(t) = wft::template_of(w) {
            v["template_summary"] = json!(TemplateSummary::of(&t, true));
            v["grid"] = json!(wft::run_grid(&t, w, slides, &[]));
        }
    }
    v
}

/// Every run of a project in full, its slides and its name: what the
/// Progress and QC check windows are built from.
pub fn full(store: &LocalStore, project: &str) -> Result<(Vec<Value>, Vec<Slide>, String), String> {
    let (id, name) = self::project(store, project)?;
    let all = slides(store, &id)?;
    let me = store.actor();
    let runs = store.workflow_runs(Some(&id)).map_err(|e| e.to_string())?;
    let list = runs.iter().map(|w| detail(w, &all, &me, true)).collect();
    Ok((list, all, name))
}

/// The person's open checks in every library run: each step waiting on
/// them, as a server's My work lists them.
pub fn my_tasks(store: &LocalStore, me: &str) -> Vec<wft::TaskItem> {
    let Ok(runs) = store.workflow_runs(None) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for w in runs {
        let Some(t) = wft::template_of(&w) else {
            continue;
        };
        let Ok((_, name)) = project(store, &w.project) else {
            continue;
        };
        let Ok(all) = slides(store, &w.project) else {
            continue;
        };
        // The person at the desk reviews every case here.
        let mut mine = w.clone();
        mine.reviewers = vec![me.to_owned()];
        out.extend(wft::my_tasks(me, &t, &mine, &name, &all, &[]));
    }
    out.sort_by_key(|t| match t.state {
        wft::TaskState::SentBack => 0,
        wft::TaskState::Stale => 1,
        _ => 2,
    });
    out
}

/// `workflow.<op>` on a library project. `progress` and `tasks` are the
/// viewer's, which builds its windows from [`full`].
pub fn request(store: &LocalStore, project: &str, op: &str, args: &Value) -> Result<Value, String> {
    let (p, _) = self::project(store, project)?;
    let me = store.actor();
    let wf = || {
        args["workflow"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "workflow is required".to_owned())
    };
    match op {
        "list" | "status" => {
            let all = slides(store, &p)?;
            let runs = store.workflow_runs(Some(&p)).map_err(|e| e.to_string())?;
            match args["workflow"].as_str().filter(|s| !s.is_empty()) {
                Some(id) => {
                    let w = runs
                        .iter()
                        .find(|w| w.id == id)
                        .ok_or_else(|| format!("no workflow {id} on this project"))?;
                    Ok(detail(w, &all, &me, true))
                }
                None => Ok(json!(
                    runs.iter()
                        .map(|w| detail(w, &all, &me, false))
                        .collect::<Vec<_>>()
                )),
            }
        }
        "create" => create(store, &p, &me, args),
        "delete" => {
            let id = wf()?;
            run_of(store, &p, id)?;
            store.delete_workflow_run(id).map_err(|e| e.to_string())?;
            Ok(json!({ "deleted": id }))
        }
        "assign" | "distribute" => {
            Err("on this computer every case is yours; hand cases out on a server project".into())
        }
        "run" => run(store, &p, wf()?, args),
        "answer" => answer(store, &p, &me, wf()?, args),
        _ => Err(format!("unknown workflow request {op}")),
    }
}

fn create(store: &LocalStore, project: &str, me: &str, args: &Value) -> Result<Value, String> {
    let template = args["template"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or("template is required on this computer (workflow.templates lists them)")?;
    if template == wft::PHI_REVIEW {
        return Err("the library's PHI review needs no set up: My work lists its cases".into());
    }
    let version = args["template_version"].as_u64().map(|v| v as u32);
    let t = wft::find(template, version).ok_or_else(|| format!("no template {template}"))?;
    let mut w = Workflow::phi(project);
    w.id = patina_project::new_workflow_id();
    w.name = args["name"].as_str().unwrap_or(&t.name).to_owned();
    w.protocol = args["protocol"].as_str().unwrap_or_default().to_owned();
    w.due = args["due"]
        .as_str()
        .map(str::trim)
        .filter(|d| !d.is_empty())
        .map(str::to_owned);
    w.cases = args["cases"].as_array().map(|a| {
        a.iter()
            .filter_map(|c| c.as_str().map(str::to_owned))
            .collect()
    });
    w.template = t.id.clone();
    w.template_version = t.version;
    if let Some(o) = args["settings"].as_object() {
        w.settings = o.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    }
    w.created_by = me.to_owned();
    w.created_at = patina_core::time::now_rfc3339().unwrap_or_default();
    w.normalise()?;
    store.save_workflow_run(&w).map_err(|e| e.to_string())?;
    Ok(detail(&w, &slides(store, project)?, me, true))
}

/// Run the automatic steps where they are ready, here and now.
fn run(store: &LocalStore, project: &str, id: &str, args: &Value) -> Result<Value, String> {
    let w = run_of(store, project, id)?;
    let t = wft::template_of(&w).ok_or_else(|| format!("no template {}", w.template))?;
    let only: Vec<String> = args["slides"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|s| s.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    let all = slides(store, project)?;
    let due = wft::due_runs(
        &t,
        &w,
        &all,
        &[],
        args["step"].as_str().filter(|s| !s.is_empty()),
        &only,
        &RUNS_HERE,
    )
    .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    let p = project.to_owned();
    for (slide, uri) in due.get("qc").into_iter().flatten() {
        let r = match patina_phi::qc::check_path(std::path::Path::new(uri)) {
            Ok(r) => r,
            Err(e) => {
                out.push(json!({ "slide": slide, "error": e }));
                continue;
            }
        };
        match block_on(patina_phi::qc::record(store, &p, slide, &r)) {
            Ok(_) => out.push(json!({
                "slide": slide,
                "tissue_mm2": r.tissue_mm2,
                "blur": r.blur,
                "pen_marks": r.pen_marks,
            })),
            Err(e) => out.push(json!({ "slide": slide, "error": e.to_string() })),
        }
    }
    Ok(json!({ "jobs": [], "slides": out.len(), "measured": out }))
}

fn answer(
    store: &LocalStore,
    project: &str,
    me: &str,
    id: &str,
    args: &Value,
) -> Result<Value, String> {
    let slide = args["slide"].as_str().ok_or("slide is required")?;
    let step = args["step"].as_str().ok_or("step is required")?;
    let w = run_of(store, project, id)?;
    let t = wft::template_of(&w).ok_or_else(|| format!("no template {}", w.template))?;
    let all = slides(store, project)?;
    let s = all
        .iter()
        .find(|s| s.id == slide || s.name == slide)
        .ok_or_else(|| format!("no slide {slide}"))?;
    let at = patina_core::time::now_rfc3339().unwrap_or_default();
    let rec = wft::answer_on(&t, &w, s, step, &args["answers"], me, &at)?;
    let value = serde_json::to_string(&rec).map_err(|e| e.to_string())?;
    block_on(store.set_metadata(
        &project.to_owned(),
        std::slice::from_ref(&s.id),
        wft::SOURCE,
        &[(wft::record_key(&w.id, step), value)],
    ))
    .map_err(|e| e.to_string())?;
    let s = slides(store, project)?
        .into_iter()
        .find(|x| x.id == s.id)
        .ok_or("slide gone")?;
    let states: Vec<Value> = wft::slide_states(&t, &w, &s)
        .into_iter()
        .map(|(i, x)| json!({ "step": i, "state": x }))
        .collect();
    Ok(json!({ "slide": s.id, "record": rec, "states": states }))
}
