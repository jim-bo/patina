//! Workflow runs on this computer: the same runs, steps and checks as on a
//! server, kept in the slide library with the person at the desk as the
//! only reviewer. The answers to `workflow.*` have the server's shapes, so
//! the Set up, Progress, QC check and My work windows work on both.
//! See `docs/workflows.md`.

use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use patina_core::pixel_classifier as pc;
use patina_core::project::{ProjectStore, SlideQuery};
use patina_core::work::{self, Workflow};
use patina_core::workflow::{self as wft, TemplateSummary};
use patina_core::{Detector, Slide};
use patina_project::LocalStore;
use serde_json::{Value, json};

use crate::loader::block_on;
use crate::toasts::Notice;

/// What the `server` argument of the `workflow.*` commands is for this
/// computer's library.
pub const LOCAL: &str = "local";

/// The automatic steps this computer runs itself.
const RUNS_HERE: [&str; 11] = [
    "qc.tissue",
    "qc.metrics",
    wft::QC_MULTIPLEX,
    "classify.train",
    "classify.pixels",
    "analysis.detect",
    "multiplex.score",
    "report.case",
    "multiplex.measure",
    "multiplex.phenotype",
    "detections.remove-flagged",
];

/// What the automatic steps run with: the cell detectors on offer and the
/// folder the pixel classifiers are kept in.
#[derive(Default, Clone)]
pub struct Tools {
    pub detectors: Vec<Arc<dyn Detector>>,
    pub classifiers: Option<PathBuf>,
}

/// The detector a run asked for, else StarDist's H&E or fluorescence model
/// when it is installed, else nuclei by threshold, which needs no model.
fn detector_for(
    tools: &Tools,
    wanted: &str,
    fluorescence: bool,
) -> Result<Arc<dyn Detector>, String> {
    let find = |id: &str| tools.detectors.iter().find(|d| d.id() == id).cloned();
    if !wanted.is_empty() {
        let d = find(wanted).ok_or_else(|| format!("no cell detector {wanted}"))?;
        d.available()?;
        return Ok(d);
    }
    let stardist = if fluorescence {
        "stardist-fluo"
    } else {
        "stardist-he"
    };
    if let Some(d) = find(stardist).filter(|d| d.available().is_ok()) {
        return Ok(d);
    }
    find(patina_analysis::threshold::ID).ok_or_else(|| "no cell detector".to_owned())
}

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

/// The person's cases and open checks in every library run other than PHI
/// review (whose cases each project lists itself), as a server's My work
/// lists them: the cases by stage, for the list and review mode, and each
/// step waiting on the person.
pub fn my_work(store: &LocalStore, me: &str) -> (Vec<work::WorkItem>, Vec<wft::TaskItem>) {
    let Ok(runs) = store.workflow_runs(None) else {
        return (Vec::new(), Vec::new());
    };
    let mut items = Vec::new();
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
        if w.template != wft::PHI_REVIEW {
            items.extend(work::my_items(
                me,
                &mine,
                &name,
                work::case_rows(&mine, &all, &[], Some(me)),
            ));
        }
        out.extend(wft::my_tasks(me, &t, &mine, &name, &all, &[]));
    }
    out.sort_by_key(|t| match t.state {
        wft::TaskState::SentBack => 0,
        wft::TaskState::Stale => 1,
        _ => 2,
    });
    (items, out)
}

/// A run's automatic steps, going on in the background so the window stays
/// usable: training and mapping can take a minute or more.
pub struct Job {
    pub project: String,
    rx: std::sync::mpsc::Receiver<Result<Value, String>>,
}

impl Job {
    pub fn start(
        store: Arc<LocalStore>,
        tools: Tools,
        project: &str,
        args: &Value,
        ctx: &egui::Context,
    ) -> Self {
        let (tx, rx) = std::sync::mpsc::channel();
        let (p, args, ctx) = (project.to_owned(), args.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(request(&store, &tools, &p, "run", &args));
            ctx.request_repaint();
        });
        Job {
            project: project.to_owned(),
            rx,
        }
    }

    /// What it did, once it is over.
    pub fn poll(&self) -> Option<Result<Value, String>> {
        use std::sync::mpsc::TryRecvError;
        match self.rx.try_recv() {
            Ok(r) => Some(r),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                Some(Err("the automatic steps stopped unexpectedly".into()))
            }
        }
    }
}

/// What a run of the automatic steps did, for the status line: the first
/// thing that went wrong, or how the classifier it trained scores.
pub fn told(out: &Value) -> Notice {
    let all = out["measured"].as_array().cloned().unwrap_or_default();
    let failed: Vec<&str> = all.iter().filter_map(|v| v["error"].as_str()).collect();
    if let Some(e) = failed.first() {
        return Notice::error(match failed.len() {
            1 => format!("An automatic step could not run: {e}"),
            n => format!("{n} automatic steps could not run. The first: {e}"),
        });
    }
    if let Some(t) = all.iter().find(|v| v["job"] == "classify.train") {
        let score = crate::pixels::score_text(&t["held_out"])
            .map(|s| format!(" Dice on held-out slides (0 to 1): {s}."))
            .unwrap_or_default();
        return Notice::news(format!(
            "Trained {} on {} slide(s).{score}",
            t["classifier"].as_str().unwrap_or_default(),
            t["slides"]
        ));
    }
    Notice::news(match all.len() {
        0 => "No automatic step was ready. Finish the open checks first.".into(),
        n => format!("Automatic steps done: {n}"),
    })
}

/// `workflow.<op>` on a library project. `progress` and `tasks` are the
/// viewer's, which builds its windows from [`full`].
pub fn request(
    store: &LocalStore,
    tools: &Tools,
    project: &str,
    op: &str,
    args: &Value,
) -> Result<Value, String> {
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
        "run" => run(store, tools, &p, wf()?, args),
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
    if wft::SERVER_ONLY.contains(&template) {
        return Err("this workflow is for a project on a server".into());
    }
    let version = args["template_version"].as_u64().map(|v| v as u32);
    let t = wft::find(template, version)
        .filter(|t| wft::offered_id(&t.id, wft::experimental()))
        .ok_or_else(|| format!("no template {template}"))?;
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

/// Run the automatic steps where they are ready, here and now, until none
/// is: a step that finishes may open the next (classify, then the gate).
/// A step that fails on a slide stays ready, with the error in the answer.
fn run(
    store: &LocalStore,
    tools: &Tools,
    project: &str,
    id: &str,
    args: &Value,
) -> Result<Value, String> {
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
    let step = args["step"].as_str().filter(|s| !s.is_empty());
    // A step with a command this computer does not run in bulk: say so
    // rather than run nothing and say nothing.
    if let Some(x) = step
        && let Some(s) = t.steps.iter().find(|s| s.id == x)
        && let Some(cmd) = s.command.as_deref()
        && !RUNS_HERE.contains(&cmd)
    {
        return Err(format!(
            "step {x} ({}) runs {cmd}, which is not run in bulk here: do it on each slide from its sheet. workflow.run runs {}.",
            s.name,
            RUNS_HERE.join(", ")
        ));
    }
    let mut out = Vec::new();
    let mut tried: HashSet<(String, String)> = HashSet::new();
    loop {
        let all = slides(store, project)?;
        let due =
            wft::due_runs(&t, &w, &all, &[], step, &only, &RUNS_HERE).map_err(|e| e.to_string())?;
        let mut any = false;
        for (job, list) in &due {
            // One classifier for all the slides due, not one each.
            if job == "classify.train" {
                let mine: Vec<&Slide> = list
                    .iter()
                    .filter(|(s, _)| tried.insert((job.clone(), s.clone())))
                    .filter_map(|(s, _)| all.iter().find(|x| &x.id == s))
                    .collect();
                if mine.is_empty() {
                    continue;
                }
                any = true;
                {
                    let mut v = run_train(store, tools, &t, &w, project, &all, &mine)
                        .unwrap_or_else(|e| json!({ "error": e }));
                    v["job"] = json!(job);
                    out.push(v);
                }
                // The slides it changed are read again before the rest.
                break;
            }
            for (slide, uri) in list {
                if !tried.insert((job.clone(), slide.clone())) {
                    continue;
                }
                any = true;
                let s = all.iter().find(|s| &s.id == slide).ok_or("slide gone")?;
                let r = match job.as_str() {
                    "qc" => run_qc(store, &t, &w, project, slide, uri),
                    wft::QC_MULTIPLEX => run_multiplex_qc(store, &t, &w, project, s),
                    "classify.pixels" => run_classify(store, tools, &t, &w, project, s),
                    "analysis.detect" => run_detect(store, tools, &t, &w, project, s),
                    "multiplex.score" => run_score(store, &t, &w, project, s),
                    "report.case" => run_report(store, &t, &w, project, s),
                    "multiplex.measure" => run_measure(store, &t, &w, project, s),
                    "multiplex.phenotype" => run_phenotype(store, &t, &w, project, s),
                    "detections.remove-flagged" => run_remove(store, &t, &w, project, s),
                    other => Err(format!("{other} does not run here")),
                };
                let mut v = r.unwrap_or_else(|e| json!({ "error": e }));
                v["slide"] = json!(slide);
                v["job"] = json!(job);
                out.push(v);
            }
        }
        if !any {
            break;
        }
    }
    // Slides a gate sent back to a person: My work lists them first, and
    // the reply names them so the viewer can say so.
    let all = slides(store, project)?;
    let sent_back: Vec<&str> = all
        .iter()
        .filter(|s| only.is_empty() || only.iter().any(|o| *o == s.id || *o == s.name))
        .filter(|s| w.covers(&work::case_of(s)) && !work::is_copy(s))
        .filter(|s| wft::run_stage(&t, &w, s).stage == work::Stage::SentBack)
        .map(|s| s.name.as_str())
        .collect();
    Ok(json!({ "jobs": [], "slides": out.len(), "measured": out, "sent_back": sent_back }))
}

fn run_qc(
    store: &LocalStore,
    t: &wft::Template,
    w: &Workflow,
    project: &str,
    slide: &str,
    uri: &str,
) -> Result<Value, String> {
    let options = patina_phi::qc::Options::from_value(&wft::setting(t, w, "min_part_mm2"))?;
    let r = patina_phi::qc::check_path(std::path::Path::new(uri), &options)?;
    block_on(patina_phi::qc::record(
        store,
        &project.to_owned(),
        &slide.to_owned(),
        &r,
    ))
    .map_err(|e| e.to_string())?;
    Ok(json!({
        "tissue_mm2": r.mm2(r.tissue_mm2),
        "usable_mm2": r.mm2(r.usable_mm2),
        "blur": r.blur,
        "pen_marks": r.pen_marks,
    }))
}

/// The multiplex slide QC: kept with the slide, and with the run's step.
fn run_multiplex_qc(
    store: &LocalStore,
    t: &wft::Template,
    w: &Workflow,
    project: &str,
    slide: &Slide,
) -> Result<Value, String> {
    let step = t
        .steps
        .iter()
        .find(|s| s.command.as_deref() == Some(wft::QC_MULTIPLEX))
        .ok_or("the template has no such step")?;
    let options = patina_phi::qc::Options {
        multiplex: Some(patina_core::multiplex_qc::Settings::of_run(t, w)?),
        ..Default::default()
    };
    let r = patina_phi::qc::check_path(std::path::Path::new(&slide.uri), &options)?;
    let m = r
        .multiplex
        .as_ref()
        .ok_or("these checks read multiplex slides only")?;
    block_on(patina_phi::qc::record(
        store,
        &project.to_owned(),
        &slide.id,
        &r,
    ))
    .map_err(|e| e.to_string())?;
    record_step(store, t, w, project, slide, &step.id, m.summary.outputs())?;
    Ok(json!({ "multiplex": m.summary.lines() }))
}

/// A run's setting as text, or the template's default.
fn setting(t: &wft::Template, w: &Workflow, name: &str) -> String {
    match wft::setting(t, w, name) {
        Value::String(s) => s,
        Value::Null => String::new(),
        v => v.to_string(),
    }
}

/// Keep an automatic step's record on a slide.
fn record_step(
    store: &LocalStore,
    t: &wft::Template,
    w: &Workflow,
    project: &str,
    slide: &Slide,
    step: &str,
    outputs: BTreeMap<String, Value>,
) -> Result<(), String> {
    let rec = wft::StepRecord {
        state: wft::TaskState::Done,
        by: "patina".into(),
        at: patina_core::time::now_rfc3339().unwrap_or_default(),
        template: t.key(),
        outputs,
        note: String::new(),
        inputs: wft::inputs_of(t, w, slide, step),
        agent: false,
    };
    keep(store, t, w, project, slide, step, &rec)
}

/// The slides a step's record goes on: the slide, or for a step on the
/// case every slide of its case in the run's project.
fn targets(
    store: &LocalStore,
    t: &wft::Template,
    project: &str,
    slide: &Slide,
    step: &str,
) -> Result<Vec<Slide>, String> {
    let case_step = t.step(step).is_some_and(|s| s.on == wft::Unit::Case);
    if !case_step {
        return Ok(vec![slide.clone()]);
    }
    let case = work::case_of(slide);
    Ok(slides(store, project)?
        .into_iter()
        .filter(|s| work::case_of(s) == case)
        .collect())
}

/// Keep a step record on the slide (or its case's slides), each with the
/// inputs it was given from there.
fn keep(
    store: &LocalStore,
    t: &wft::Template,
    w: &Workflow,
    project: &str,
    slide: &Slide,
    step: &str,
    rec: &wft::StepRecord,
) -> Result<(), String> {
    for s in targets(store, t, project, slide, step)? {
        let mut r = rec.clone();
        if !r.inputs.is_empty() || s.id != slide.id {
            r.inputs = wft::inputs_of(t, w, &s, step);
        }
        let value = serde_json::to_string(&r).map_err(|e| e.to_string())?;
        block_on(store.set_metadata(
            &project.to_owned(),
            std::slice::from_ref(&s.id),
            wft::SOURCE,
            &[(wft::record_key(&w.id, step), value)],
        ))
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// A step argument, with `settings.<name>` read from the run.
fn step_arg(t: &wft::Template, w: &Workflow, command: &str, key: &str) -> String {
    let v = t
        .steps
        .iter()
        .find(|s| s.command.as_deref() == Some(command))
        .map(|s| s.args[key].clone())
        .unwrap_or_default();
    match v.as_str().and_then(|x| x.strip_prefix("settings.")) {
        Some(name) => setting(t, w, name),
        None => match v {
            Value::String(s) => s,
            Value::Null => String::new(),
            v => v.to_string(),
        },
    }
}

/// The id of the step of `t` that runs `command`.
fn step_of<'a>(t: &'a wft::Template, command: &str) -> Result<&'a str, String> {
    t.steps
        .iter()
        .find(|s| s.command.as_deref() == Some(command))
        .map(|s| s.id.as_str())
        .ok_or_else(|| format!("{} has no {command} step", t.key()))
}

fn round3(x: f64) -> f64 {
    (x * 1000.0).round() / 1000.0
}

/// Run the run's pixel classifier on a slide. Its outputs are each class's
/// area (`<class>_mm2`, lower case) and `tumour_mm2`, the area of the
/// run's tumour class.
fn run_classify(
    store: &LocalStore,
    tools: &Tools,
    t: &wft::Template,
    w: &Workflow,
    project: &str,
    slide: &Slide,
) -> Result<Value, String> {
    let dir = tools
        .classifiers
        .as_ref()
        .ok_or("no settings folder with pixel classifiers")?;
    let name = setting(t, w, "classifier");
    let c = crate::pixels::load(dir, &name)?;
    let areas = crate::pixels::classify_slide(
        store,
        project,
        slide,
        &c,
        crate::pixels::DEFAULT_MIN_AREA_UM2,
    )?;
    let tumour = setting(t, w, "tumour_class");
    let mut outputs: BTreeMap<String, Value> = areas
        .iter()
        .map(|(k, v)| (format!("{}_mm2", k.to_lowercase()), json!(round3(*v))))
        .collect();
    let tumour_mm2 = areas
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(&tumour))
        .map_or(0.0, |(_, v)| *v);
    if !tumour.is_empty() {
        outputs.insert("tumour_mm2".into(), json!(round3(tumour_mm2)));
    }
    outputs.insert("classifier".into(), json!(c.name));
    let step = step_of(t, "classify.pixels")?;
    record_step(store, t, w, project, slide, step, outputs)?;
    Ok(json!({ "classifier": c.name, "areas_mm2": areas, "tumour_mm2": round3(tumour_mm2) }))
}

/// Train the run's classifier on every slide whose example areas a person
/// has approved in it, and note the result on the slides `due` it and on
/// those whose map nobody has approved yet, so they are mapped again. A
/// slide whose map was approved keeps that map.
fn run_train(
    store: &LocalStore,
    tools: &Tools,
    t: &wft::Template,
    w: &Workflow,
    project: &str,
    all: &[Slide],
    due: &[&Slide],
) -> Result<Value, String> {
    let dir = tools
        .classifiers
        .as_ref()
        .ok_or("no settings folder to keep pixel classifiers in")?;
    let step = step_of(t, "classify.train")?;
    let needs = t.step(step).map(|s| s.needs.clone()).unwrap_or_default();
    let um: f64 = setting(t, w, "um_per_px")
        .parse()
        .map_err(|_| "the run's resolution (um_per_px) is not a number")?;
    if !(0.25..=64.0).contains(&um) {
        return Err("the run's resolution (um_per_px) is between 0.25 and 64".into());
    }
    let mut teach = Vec::new();
    let mut open = Vec::new();
    for s in all {
        if !w.covers(&work::case_of(s)) || work::is_copy(s) || pc::held_out(s) {
            continue;
        }
        let states = wft::slide_states(t, w, s);
        let done = |id: &str| {
            states
                .iter()
                .any(|(i, st)| i == id && *st == wft::TaskState::Done)
        };
        // Its examples approved, and the slide not left out.
        let trained = states
            .iter()
            .any(|(i, st)| i == step && *st != wft::TaskState::Skipped);
        if !needs.iter().all(|n| done(n)) || !trained {
            continue;
        }
        teach.push(s.clone());
        if !states.iter().all(|(_, st)| st.finished()) {
            open.push(s);
        }
    }
    let spec = crate::pixels::Spec {
        name: setting(t, w, "classifier"),
        classes: wft::class_list(&json!(setting(t, w, "classes"))),
        um,
        model: setting(t, w, "model"),
        drafts: false,
    };
    let c = crate::pixels::train_on(store, project, &teach, all, &spec)?;
    crate::pixels::keep(dir, &c)?;
    let mut outputs = BTreeMap::new();
    outputs.insert("classifier".to_owned(), json!(c.name));
    outputs.insert("trained_at".to_owned(), json!(c.created_at));
    outputs.insert("slides".to_owned(), json!(teach.len()));
    // Which examples it learnt from, so that training again within the
    // same second still counts as new.
    let examples: Vec<String> = teach
        .iter()
        .map(|s| wft::inputs_of(t, w, s, step))
        .collect();
    outputs.insert(
        "_examples".to_owned(),
        json!(wft::digest(&examples.concat())),
    );
    let held_out = c.held_out.as_ref().map(crate::pixels::score_json);
    if let Some(s) = held_out.as_ref().and_then(crate::pixels::score_text) {
        outputs.insert("held_out_dice".to_owned(), json!(s));
    }
    for s in all {
        if due.iter().any(|d| d.id == s.id) || open.iter().any(|o| o.id == s.id) {
            record_step(store, t, w, project, s, step, outputs.clone())?;
        }
    }
    Ok(json!({ "classifier": c.name, "slides": teach.len(), "held_out": held_out }))
}

/// The union of a slide's area annotations of `class`, in level-0 pixels.
fn class_area(
    store: &LocalStore,
    project: &str,
    slide: &str,
    class: &str,
) -> Result<geo::MultiPolygon<f64>, String> {
    use geo::BooleanOps;
    let saved = block_on(store.load_annotations(&project.to_owned(), &slide.to_owned()))
        .map_err(|e| e.to_string())?;
    let (anns, _) = patina_core::geojson::parse(&saved.features)?;
    let mut area = geo::MultiPolygon::<f64>::new(Vec::new());
    for a in &anns {
        let named = a
            .class
            .as_deref()
            .is_some_and(|c| c.eq_ignore_ascii_case(class));
        if !named || !a.shape.is_area() {
            continue;
        }
        if let Some(mp) = a.shape.to_multi_polygon() {
            area = area.union(&mp);
        }
    }
    Ok(area)
}

/// Detect cells inside the slide's tumour region. Outputs `cells`,
/// `region_mm2` and `cells_per_mm2`.
fn run_detect(
    store: &LocalStore,
    tools: &Tools,
    t: &wft::Template,
    w: &Workflow,
    project: &str,
    slide: &Slide,
) -> Result<Value, String> {
    use geo::Area;
    let (src, info) = open_slide(slide)?;
    let whole = step_arg(t, w, "analysis.detect", "whole_slide") == "true";
    let area = if whole {
        let (w0, h0) = (info.width() as f64, info.height() as f64);
        geo::MultiPolygon::new(vec![geo::Rect::new((0.0, 0.0), (w0, h0)).to_polygon()])
    } else {
        let class = step_arg(t, w, "analysis.detect", "region_class");
        if class.is_empty() {
            return Err("the detect step names no region_class or whole_slide".into());
        }
        let area = class_area(store, project, &slide.id, &class)?;
        if area.0.is_empty() {
            return Err(format!("no {class} region on this slide"));
        }
        area
    };
    let fluorescence = !info.channels.is_rgb();
    let det = detector_for(tools, &setting(t, w, "detector"), fluorescence)?;
    let mpp = info.microns_per_pixel.unwrap_or(0.0);
    let (w0, h0) = (info.width() as f64, info.height() as f64);
    let rings: Vec<Vec<[f32; 2]>> = area
        .iter()
        .flat_map(|p| std::iter::once(p.exterior()).chain(p.interiors()))
        .map(|r| r.0.iter().map(|c| [c.x as f32, c.y as f32]).collect())
        .collect();
    let b = geo::BoundingRect::bounding_rect(&area).ok_or("empty region")?;
    let region = patina_core::Region {
        bounds: [
            b.min().x.max(0.0),
            b.min().y.max(0.0),
            b.max().x.min(w0),
            b.max().y.min(h0),
        ],
        rings,
        parent: None,
    };
    let progress = patina_core::Progress::new();
    let mut params = json!({});
    if !fluorescence {
        patina_core::stain::fill(&mut params, patina_core::stain::Stain::of_slide(slide));
    }
    let out = det.detect(src.as_ref(), &region, &params, &progress)?;
    let p = project.to_owned();
    let mut dets = load_dets(store, &p, &slide.id)?;
    let keep = patina_core::cell_sets::keep_before_run;
    let at = (&p, &slide.id);
    block_on(keep(store, at, &dets, &region, &out.run, &store.actor()))
        .map_err(|e| e.to_string())?;
    let n = patina_core::analysis::merge_detections(&mut dets, &region, out);
    // Every channel in each compartment, for gating, unless a later step
    // measures.
    let measured_later = t
        .steps
        .iter()
        .any(|s| s.command.as_deref() == Some("multiplex.measure"));
    if !measured_later {
        measure_all(src.as_ref(), &info, &mut dets)?;
    }
    save_dets(store, &p, &slide.id, &dets)?;
    let region_mm2 = area.unsigned_area() * mpp * mpp / 1e6;
    let per_mm2 = if region_mm2 > 0.0 {
        n as f64 / region_mm2
    } else {
        0.0
    };
    let mut outputs = BTreeMap::new();
    outputs.insert("cells".to_owned(), json!(n));
    outputs.insert("region_mm2".to_owned(), json!(round3(region_mm2)));
    outputs.insert("cells_per_mm2".to_owned(), json!(per_mm2.round()));
    outputs.insert("detector".to_owned(), json!(det.id()));
    let step = step_of(t, "analysis.detect")?;
    record_step(store, t, w, project, slide, step, outputs)?;
    Ok(json!({ "detector": det.id(), "cells": n, "cells_per_mm2": per_mm2.round() }))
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
    let mut answers = args["answers"].clone();
    block_on(wft::count_items(
        store,
        &t,
        &w,
        project,
        s,
        step,
        &mut answers,
    ))?;
    let agent = args["agent"].as_bool() == Some(true);
    let rec = wft::answer_on(&t, &w, s, step, &answers, me, &at, agent)?;
    match wft::sent_back(&t, &w, s, step, &rec) {
        // Sent back: the reviewed step goes back to whoever did it, and
        // the review waits for it again.
        Some((target, back)) => {
            keep(store, &t, &w, project, s, &target, &back)?;
            for x in targets(store, &t, project, s, step)? {
                block_on(store.remove_metadata(
                    &project.to_owned(),
                    std::slice::from_ref(&x.id),
                    Some(wft::SOURCE),
                    &[wft::record_key(&w.id, step)],
                ))
                .map_err(|e| e.to_string())?;
            }
        }
        None => {
            block_on(wft::approve_examples(store, &t, project, s, step, &rec))?;
            keep(store, &t, &w, project, s, step, &rec)?;
        }
    }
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

/// The slide's pixels as its record describes them (renamed channels,
/// pixel size set by hand).
fn open_slide(
    slide: &Slide,
) -> Result<(Arc<dyn patina_core::TileSource>, patina_core::SlideInfo), String> {
    if !crate::project::is_local_file(&slide.uri) {
        return Err("this step reads slide files on this computer".into());
    }
    let src = patina_slide::open(&slide.uri).map_err(|e| e.to_string())?;
    let info = slide.apply_to(src.info());
    let src: Arc<dyn patina_core::TileSource> =
        Arc::new(patina_core::WithInfo::new(src, info.clone()));
    Ok((src, info))
}

/// Measure every channel of a fluorescence slide in each compartment of
/// every cell. Returns how many columns; brightfield slides are left.
fn measure_all(
    src: &dyn patina_core::TileSource,
    info: &patina_core::SlideInfo,
    dets: &mut patina_core::Detections,
) -> Result<usize, String> {
    let patina_core::Channels::Multi { channels, .. } = &info.channels else {
        return Ok(0);
    };
    let names: Vec<String> = channels.iter().map(|c| c.name.clone()).collect();
    let (objects, ids) = patina_analysis::compartments::objects_of(dets);
    let (columns, rows) = patina_analysis::compartments::measure(
        src,
        &names,
        &objects,
        &patina_analysis::compartments::MeasureParams::default(),
        &patina_core::Progress::new(),
    )?;
    let n = columns.len();
    patina_core::analysis::merge_measurements(dets, &ids, &columns, rows);
    Ok(n)
}

fn save_dets(
    store: &LocalStore,
    project: &str,
    slide: &str,
    dets: &patina_core::Detections,
) -> Result<(), String> {
    let (p, slide) = (project.to_owned(), slide.to_owned());
    if dets.is_empty() {
        block_on(store.save_detections(&p, &slide, None))
    } else {
        block_on(store.write_detections(&p, &slide, dets))
    }
    .map_err(|e| e.to_string())
}

/// Measure every channel of the slide's cells (MCQuant's step).
fn run_measure(
    store: &LocalStore,
    t: &wft::Template,
    w: &Workflow,
    project: &str,
    slide: &Slide,
) -> Result<Value, String> {
    let (src, info) = open_slide(slide)?;
    let mut dets = load_dets(store, project, &slide.id)?;
    if dets.is_empty() {
        return Err("no cells on this slide to measure".into());
    }
    let columns = measure_all(src.as_ref(), &info, &mut dets)?;
    save_dets(store, project, &slide.id, &dets)?;
    let mut outputs = BTreeMap::new();
    outputs.insert("cells".to_owned(), json!(dets.len()));
    outputs.insert("columns".to_owned(), json!(columns));
    record_step(
        store,
        t,
        w,
        project,
        slide,
        step_of(t, "multiplex.measure")?,
        outputs.clone(),
    )?;
    Ok(json!(outputs))
}

/// Call each cell's phenotype from the slide's gating; the outputs are
/// the cells of each class (`<class>_cells`).
fn run_phenotype(
    store: &LocalStore,
    t: &wft::Template,
    w: &Workflow,
    project: &str,
    slide: &Slide,
) -> Result<Value, String> {
    let mut dets = load_dets(store, project, &slide.id)?;
    let g = dets
        .gating
        .clone()
        .filter(|g| !g.markers.is_empty())
        .ok_or("no marker gates on this slide")?;
    let counts = g.apply(&mut dets)?;
    save_dets(store, project, &slide.id, &dets)?;
    let mut outputs: BTreeMap<String, Value> = counts
        .iter()
        .map(|(k, v)| (format!("{}_cells", key(k)), json!(v)))
        .collect();
    outputs.insert("cells".to_owned(), json!(dets.len()));
    outputs.insert("phenotypes".to_owned(), json!(g.phenotypes.len()));
    record_step(
        store,
        t,
        w,
        project,
        slide,
        step_of(t, "multiplex.phenotype")?,
        outputs.clone(),
    )?;
    Ok(json!(outputs))
}

/// The number a person gave on an earlier step's sheet.
fn given(slide: &Slide, w: &Workflow, step: &str, item: &str) -> Option<f64> {
    wft::record(slide, &w.id, step)?.outputs.get(item)?.as_f64()
}

/// CyLinter's clean-up: remove cells in `Artefact` areas, whose first DNA
/// channel's nucleus mean or nucleus area is outside the cut-offs, or whose
/// last/first DNA ratio is below the cycle cut-off (the sheets' answers).
/// Where each went is kept as a point of class `Removed`, so a person can
/// check them.
fn run_remove(
    store: &LocalStore,
    t: &wft::Template,
    w: &Workflow,
    project: &str,
    slide: &Slide,
) -> Result<Value, String> {
    use geo::Contains;
    let mut dets = load_dets(store, project, &slide.id)?;
    if dets.is_empty() {
        return Err("no cells on this slide".into());
    }
    let answer_of = |item: &str| {
        t.steps.iter().find_map(|s| {
            let has = s.sheet["items"]
                .as_array()
                .is_some_and(|a| a.iter().any(|i| i["id"] == item));
            has.then(|| given(slide, w, &s.id, item)).flatten()
        })
    };
    let (dna_lo, dna_hi) = (answer_of("dna_min"), answer_of("dna_max"));
    let (area_lo, area_hi) = (answer_of("area_min"), answer_of("area_max"));
    let ratio_lo = answer_of("ratio_min");
    let artefacts = class_area(store, project, &slide.id, "Artefact")?;
    // The DNA channels, in cycle order, by their nucleus mean columns.
    let dna: Vec<usize> = dets
        .columns()
        .iter()
        .enumerate()
        .filter(|(_, c)| {
            let c = c.to_lowercase();
            c.starts_with("nucleus: ")
                && c.ends_with(" mean")
                && ["dna", "dapi", "hoechst"].iter().any(|k| c.contains(k))
        })
        .map(|(i, _)| i)
        .collect();
    let area_col = dets
        .columns()
        .iter()
        .position(|c| c.starts_with("Nucleus: Area"));
    if (dna_lo.is_some() || dna_hi.is_some() || ratio_lo.is_some()) && dna.is_empty() {
        return Err("no DNA channel measured (a channel named DNA, DAPI or Hoechst)".into());
    }
    let mut why = [0usize; 4];
    let mut gone: std::collections::HashSet<u64> = std::collections::HashSet::new();
    let mut points = Vec::new();
    for i in 0..dets.len() {
        let c = dets.centroid(i);
        let pt = geo::Point::new(f64::from(c[0]), f64::from(c[1]));
        let first = dna.first().map(|&k| f64::from(dets.value(i, k)));
        let last = dna.last().map(|&k| f64::from(dets.value(i, k)));
        let area = area_col.map(|k| f64::from(dets.value(i, k)));
        let out_of = |v: Option<f64>, lo: Option<f64>, hi: Option<f64>| {
            v.is_some_and(|v| lo.is_some_and(|lo| v < lo) || hi.is_some_and(|hi| v > hi))
        };
        let reason = if artefacts.contains(&pt) {
            Some(0)
        } else if out_of(first, dna_lo, dna_hi) {
            Some(1)
        } else if out_of(area, area_lo, area_hi) {
            Some(2)
        } else if let (Some(lo), Some(f), Some(l), true) = (ratio_lo, first, last, dna.len() > 1)
            && f > 0.0
            && l / f < lo
        {
            Some(3)
        } else {
            None
        };
        if let Some(r) = reason {
            why[r] += 1;
            gone.insert(dets.items()[i].id);
            points.push([pt.x(), pt.y()]);
        }
    }
    dets.remove_where(|d, _| gone.contains(&d.id));
    save_dets(store, project, &slide.id, &dets)?;
    // The Removed points, replacing this run's earlier ones.
    let id = format!("wf-{}-removed", w.id);
    let p = project.to_owned();
    let saved = block_on(store.load_annotations(&p, &slide.id)).map_err(|e| e.to_string())?;
    let mut all = saved.features["features"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    all.retain(|f| f["id"] != id.as_str());
    if !points.is_empty() {
        let mut a = patina_core::Annotation::new(id, patina_core::Shape::Points(points));
        a.class = Some("Removed".into());
        a.locked = true;
        let classes = [patina_core::PathClass::new("Removed", [230, 60, 60])];
        all.push(patina_core::geojson::to_feature(&a, &classes));
    }
    block_on(store.save_annotations(
        &p,
        &slide.id,
        json!({ "type": "FeatureCollection", "features": all }),
        saved.revision,
    ))
    .map_err(|e| e.to_string())?;
    let mut outputs = BTreeMap::new();
    outputs.insert("removed".to_owned(), json!(gone.len()));
    outputs.insert("in_artefacts".to_owned(), json!(why[0]));
    outputs.insert("dna_cutoff".to_owned(), json!(why[1]));
    outputs.insert("area_cutoff".to_owned(), json!(why[2]));
    outputs.insert("cycle_loss".to_owned(), json!(why[3]));
    outputs.insert("kept".to_owned(), json!(dets.len()));
    record_step(
        store,
        t,
        w,
        project,
        slide,
        step_of(t, "detections.remove-flagged")?,
        outputs.clone(),
    )?;
    Ok(json!(outputs))
}

fn load_dets(
    store: &LocalStore,
    project: &str,
    slide: &str,
) -> Result<patina_core::Detections, String> {
    block_on(store.read_detections(&project.to_owned(), &slide.to_owned()))
        .map(Option::unwrap_or_default)
        .map_err(|e| e.to_string())
}

/// `CD8` + `_per_mm2`, as an output name: lower case, `-` and spaces as
/// `_`.
fn key(name: &str) -> String {
    name.to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect()
}

/// Score a slide's gated cells in its ROIs: cells per mm² positive for
/// each marker (and CD8+PD-1+ when the panel has both), PD-L1 TPS (the
/// share of tumour cells that are PD-L1+) and CPS (PD-L1+ cells of any type
/// per 100 tumour cells, at most 100). Both are estimates: see
/// [`wft::PD_L1_NOTE`]. Kept as the step's
/// outputs and as `scores` pairs.
fn run_score(
    store: &LocalStore,
    t: &wft::Template,
    w: &Workflow,
    project: &str,
    slide: &Slide,
) -> Result<Value, String> {
    use geo::{Area, Contains};
    let dets = load_dets(store, project, &slide.id)?;
    let gating = dets
        .gating
        .clone()
        .filter(|g| !g.markers.is_empty())
        .ok_or("no marker thresholds on this slide")?;
    let pos = gating.positivity(&dets)?;
    let rois = class_area(store, project, &slide.id, "ROI")?;
    if rois.0.is_empty() {
        return Err("no ROI annotations on this slide".into());
    }
    let mpp = match slide.pixel_size {
        Some([x, y]) => (x + y) / 2.0,
        None => patina_slide::open(&slide.uri)
            .ok()
            .and_then(|s| s.info().microns_per_pixel)
            .ok_or("the slide's pixel size is not known")?,
    };
    let roi_mm2 = rois.unsigned_area() * mpp * mpp / 1e6;
    let inside: Vec<usize> = (0..dets.len())
        .filter(|&i| {
            let c = dets.centroid(i);
            rois.contains(&geo::Point::new(f64::from(c[0]), f64::from(c[1])))
        })
        .collect();
    let m = |name: &str| {
        pos.markers
            .iter()
            .position(|x| x.eq_ignore_ascii_case(name))
    };
    let is = |cell: usize, marker: Option<usize>| {
        marker.is_some_and(|k| pos.get(cell, k).as_bool() == Some(true))
    };
    let mut outputs = BTreeMap::new();
    outputs.insert("cells".to_owned(), json!(inside.len()));
    outputs.insert("roi_mm2".to_owned(), json!(round3(roi_mm2)));
    let density = |n: usize| (n as f64 / roi_mm2.max(1e-9)).round();
    for (k, name) in pos.markers.iter().enumerate() {
        let n = inside.iter().filter(|&&i| is(i, Some(k))).count();
        outputs.insert(format!("{}_per_mm2", key(name)), json!(density(n)));
    }
    if let (Some(cd8), Some(pd1)) = (m("CD8"), m("PD-1")) {
        let n = inside
            .iter()
            .filter(|&&i| is(i, Some(cd8)) && is(i, Some(pd1)))
            .count();
        outputs.insert("cd8_pd_1_per_mm2".to_owned(), json!(density(n)));
    }
    let tumour = m(&setting(t, w, "tumour_marker"));
    if let (Some(tm), Some(pdl1)) = (tumour, m("PD-L1")) {
        let tumour_cells = inside.iter().filter(|&&i| is(i, Some(tm))).count();
        if tumour_cells > 0 {
            let pos_tumour = inside
                .iter()
                .filter(|&&i| is(i, Some(tm)) && is(i, Some(pdl1)))
                .count();
            let pos_all = inside.iter().filter(|&&i| is(i, Some(pdl1))).count();
            let tps = 100.0 * pos_tumour as f64 / tumour_cells as f64;
            let cps = (100.0 * pos_all as f64 / tumour_cells as f64).min(100.0);
            outputs.insert("pd_l1_tps".to_owned(), json!((tps * 10.0).round() / 10.0));
            outputs.insert("pd_l1_cps".to_owned(), json!(cps.round()));
        }
        outputs.insert("tumour_cells".to_owned(), json!(tumour_cells));
    }
    let mut pairs: Vec<(String, String)> = outputs
        .iter()
        .map(|(k, v)| (format!("Score {k}"), v.to_string()))
        .collect();
    if wft::has_pd_l1_scores(&outputs) {
        pairs.push(("Score pd_l1_note".to_owned(), wft::PD_L1_NOTE.to_owned()));
    }
    block_on(store.set_metadata(
        &project.to_owned(),
        std::slice::from_ref(&slide.id),
        "scores",
        &pairs,
    ))
    .map_err(|e| e.to_string())?;
    let step = step_of(t, "multiplex.score")?;
    record_step(store, t, w, project, slide, step, outputs.clone())?;
    Ok(json!(outputs))
}

/// Where a run's reports go: `reports/<run>` beside the slide library.
fn reports_dir(store: &LocalStore, run: &str) -> PathBuf {
    store
        .path()
        .and_then(std::path::Path::parent)
        .map_or_else(
            || std::env::temp_dir().join("patina-reports"),
            |d| d.join("reports"),
        )
        .join(run)
}

/// Write the case's report: one row per slide with every step's outputs
/// and who answered each person's step, as CSV.
fn run_report(
    store: &LocalStore,
    t: &wft::Template,
    w: &Workflow,
    project: &str,
    slide: &Slide,
) -> Result<Value, String> {
    let case = work::case_of(slide);
    let mine: Vec<Slide> = slides(store, project)?
        .into_iter()
        .filter(|s| work::case_of(s) == case)
        .collect();
    let step = step_of(t, "report.case")?;
    let mut columns: Vec<String> = Vec::new();
    let mut rows: Vec<BTreeMap<String, String>> = Vec::new();
    for s in &mine {
        let mut row = BTreeMap::new();
        row.insert("case".to_owned(), case.clone());
        row.insert("slide".to_owned(), s.name.clone());
        for st in &t.steps {
            if st.id == step {
                continue;
            }
            let Some(r) = wft::record(s, &w.id, &st.id) else {
                continue;
            };
            for (k, v) in &r.outputs {
                let v = match v {
                    Value::String(x) => x.clone(),
                    v => v.to_string(),
                };
                row.insert(format!("{}.{k}", st.id), v);
            }
            if wft::has_pd_l1_scores(&r.outputs) {
                row.insert(format!("{}.pd_l1_note", st.id), wft::PD_L1_NOTE.to_owned());
            }
            if !matches!(st.kind, wft::StepKind::Auto) && !r.by.is_empty() {
                row.insert(format!("{}.by", st.id), r.by.clone());
                row.insert(format!("{}.at", st.id), r.at.clone());
            }
        }
        for k in row.keys() {
            if !columns.contains(k) {
                columns.push(k.clone());
            }
        }
        rows.push(row);
    }
    let quote = |x: &str| {
        if x.contains([',', '"', '\n']) {
            format!("\"{}\"", x.replace('"', "\"\""))
        } else {
            x.to_owned()
        }
    };
    let mut csv = columns
        .iter()
        .map(|c| quote(c))
        .collect::<Vec<_>>()
        .join(",");
    csv.push('\n');
    for r in &rows {
        let line: Vec<String> = columns
            .iter()
            .map(|c| quote(r.get(c).map_or("", String::as_str)))
            .collect();
        csv.push_str(&line.join(","));
        csv.push('\n');
    }
    let dir = reports_dir(store, &w.id);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let safe: String = case
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '.' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let path = dir.join(format!("{safe}.csv"));
    std::fs::write(&path, csv).map_err(|e| e.to_string())?;
    let mut outputs = BTreeMap::new();
    outputs.insert("report".to_owned(), json!(path.display().to_string()));
    outputs.insert("slides".to_owned(), json!(mine.len()));
    record_step(store, t, w, project, slide, step, outputs)?;
    Ok(json!({ "report": path.display().to_string() }))
}
