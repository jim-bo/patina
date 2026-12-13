//! Reading in a reader study: the `study.*` commands and the session they
//! share with the study panel.
//!
//! A reader opens a study on a signed-in server, works down their
//! worklist, and for each case answers the task form: typed answers on the
//! panel, regions and points drawn with the ordinary tools, and cells from
//! cell detection with marker positivity from the gating panel. The
//! session collects those into the read and saves it to the server, which
//! enforces the blinding (see `patina_server::studies`). The case opens
//! under its blinded id, through the study, never through the project.
//!
//! AI output, where the arm allows it, shows as locked annotations owned by
//! `ai:<model>` (concurrent and second read), or becomes the reader's
//! starting shapes and cells (pre-annotation). Showing and hiding it is
//! logged with the read.
//!
//! The coordinator's commands (create, open, lock, reference, AI reads,
//! progress, results, exports) pass through to the server.

use std::sync::Arc;
use std::time::Instant;

use patina_api::{Command, CommandResult, Extension, Menu, Registry, Value, Viewer, json};
use patina_core::study::{
    AI_PREFIX, Mode, Question, QuestionKind, ReadEvent, ReadStatus, Study, TrailStep,
};
use patina_core::{Annotation, Detections, PathClass, Shape, TileSource};
use patina_remote::ServerStore;
use serde_json::Map;

/// Owner of the case-region outline drawn for the reader.
pub const REGION_OWNER: &str = "study";
/// Class of AI shapes shown to the reader.
pub const AI_CLASS: &str = "AI";
const AI_COLOR: [u8; 3] = [236, 72, 153];

/// What the app gives the study commands.
pub trait StudyHost: Viewer {
    fn study_slot(&mut self) -> &mut Option<StudySession>;
    fn study_slot_ref(&self) -> Option<&StudySession>;
    /// A signed-in server's client, by URL or name.
    fn study_store(&self, server: &str) -> Result<Arc<ServerStore>, String>;
    /// Show this source in the viewer (closing any open project slide).
    fn open_study_source(&mut self, source: Arc<dyn TileSource>);
}

/// The open study and the case being read.
pub struct StudySession {
    pub server: String,
    pub store: Arc<ServerStore>,
    pub id: String,
    pub title: String,
    pub protocol: String,
    pub role: String,
    pub form: Vec<Question>,
    /// Arm id → (name, mode).
    pub arms: Vec<(String, String, Mode)>,
    /// Case id → region.
    pub regions: Vec<(String, Option<[f64; 4]>)>,
    pub worklist: Value,
    pub current: Option<CaseRead>,
}

/// The read in progress.
pub struct CaseRead {
    pub arm: String,
    pub case: String,
    pub mode: Mode,
    /// Typed answers (category, ordinal, percentage, count).
    pub answers: Map<String, Value>,
    pub status: ReadStatus,
    pub first_locked: bool,
    pub revision: u32,
    started: Instant,
    /// Seconds already spent in earlier sittings.
    base_seconds: f64,
    trail: Vec<TrailStep>,
    last_trail: f64,
    events: Vec<ReadEvent>,
    /// The AI output, once fetched.
    pub ai: Option<Value>,
    pub ai_shown: bool,
}

impl CaseRead {
    pub fn seconds(&self) -> f64 {
        self.base_seconds + self.started.elapsed().as_secs_f64()
    }

    fn event(&mut self, kind: &str, detail: Value) {
        let t = self.seconds();
        self.events.push(ReadEvent {
            t,
            kind: kind.into(),
            detail,
        });
    }
}

impl StudySession {
    pub fn arm_name(&self, id: &str) -> String {
        self.arms
            .iter()
            .find(|a| a.0 == id)
            .map_or_else(|| id.to_owned(), |a| a.1.clone())
    }

    fn mode(&self, arm: &str) -> Mode {
        self.arms
            .iter()
            .find(|a| a.0 == arm)
            .map(|a| a.2)
            .unwrap_or_default()
    }

    fn region(&self, case: &str) -> Option<[f64; 4]> {
        self.regions.iter().find(|r| r.0 == case).and_then(|r| r.1)
    }

    /// The worklist item after the current one that is not submitted and
    /// open now.
    fn next_item(&self) -> Option<(String, String)> {
        let items = self.worklist["items"].as_array()?;
        let cur = self
            .current
            .as_ref()
            .map(|c| (c.arm.as_str(), c.case.as_str()));
        let open = |i: &&Value| i["status"] != "submitted" && i["available_after"].is_null();
        let key = |i: &Value| {
            (
                i["arm"].as_str().unwrap_or_default().to_owned(),
                i["case"].as_str().unwrap_or_default().to_owned(),
            )
        };
        let pos = cur.and_then(|c| {
            items
                .iter()
                .position(|i| i["arm"] == c.0 && i["case"] == c.1)
        });
        let after = pos.map_or(0, |p| p + 1);
        items[after..]
            .iter()
            .chain(&items[..after])
            .find(|i| open(i) && Some(key(i)) != cur.map(|c| (c.0.to_owned(), c.1.to_owned())))
            .map(key)
    }

    pub fn to_json(&self) -> Value {
        let cur = self.current.as_ref().map(|c| {
            json!({
                "arm": c.arm,
                "arm_name": self.arm_name(&c.arm),
                "mode": c.mode,
                "case": c.case,
                "answers": c.answers,
                "status": c.status,
                "first_answers_locked": c.first_locked,
                "revision": c.revision,
                "seconds": (c.seconds() * 10.0).round() / 10.0,
                "ai_available": c.mode.ai_visible(c.first_locked) && c.mode != Mode::PreAnnotation,
                "ai_shown": c.ai_shown,
                "trail_steps": c.trail.len(),
            })
        });
        json!({
            "server": self.server,
            "study": self.id,
            "title": self.title,
            "role": self.role,
            "form": self.form,
            "done": self.worklist["done"],
            "total": self.worklist["total"],
            "current": cur,
        })
    }
}

// ---- answers in the viewer ----

fn fc(features: Vec<Value>) -> Value {
    json!({"type": "FeatureCollection", "features": features})
}

fn is_reader_shape(a: &Annotation) -> bool {
    !a.owner
        .as_deref()
        .is_some_and(|o| o.starts_with(AI_PREFIX) || o == REGION_OWNER)
}

/// The drawn answers: regions and points from the annotations, cells from
/// the detections with their gating.
fn shape_answers(
    v: &dyn Viewer,
    form: &[Question],
    region: Option<[f64; 4]>,
) -> Result<Map<String, Value>, String> {
    let mut out = Map::new();
    let region_questions = form
        .iter()
        .filter(|q| matches!(q.kind, QuestionKind::Region { .. }))
        .count();
    for q in form {
        match &q.kind {
            QuestionKind::Region { class } => {
                let Some(anns) = v.annotations() else {
                    continue;
                };
                let classes = anns.classes();
                let f: Vec<Value> = anns
                    .all()
                    .iter()
                    .filter(|a| is_reader_shape(a) && a.shape.is_area())
                    .filter(|a| match class {
                        Some(c) => a.class.as_deref() == Some(c.as_str()),
                        None => region_questions == 1,
                    })
                    .map(|a| patina_core::geojson::to_feature(a, classes))
                    .collect();
                out.insert(q.id.clone(), fc(f));
            }
            QuestionKind::Points { .. } => {
                let Some(anns) = v.annotations() else {
                    continue;
                };
                let classes = anns.classes();
                let f: Vec<Value> = anns
                    .all()
                    .iter()
                    .filter(|a| is_reader_shape(a) && matches!(a.shape, Shape::Points(_)))
                    .map(|a| patina_core::geojson::to_feature(a, classes))
                    .collect();
                out.insert(q.id.clone(), fc(f));
            }
            QuestionKind::Cells { .. } => {
                if let Some(d) = v.detections().filter(|d| !d.is_empty()) {
                    out.insert(
                        q.id.clone(),
                        patina_core::study_results::cells_answer(d, region)?,
                    );
                }
            }
            _ => {}
        }
    }
    Ok(out)
}

/// Put a read's drawn answers (or the AI's, for pre-annotation) into the
/// viewer as the reader's own annotations and detections.
fn load_shapes(
    v: &mut dyn Viewer,
    form: &[Question],
    answers: &Map<String, Value>,
    owner: &str,
    region: Option<[f64; 4]>,
) {
    let mut anns = Vec::new();
    // The classes the form asks for, so the reader can pick them.
    let mut classes: Vec<PathClass> = form
        .iter()
        .filter_map(|q| match &q.kind {
            QuestionKind::Region { class: Some(c) } => Some(PathClass::new(c, [200, 0, 0])),
            _ => None,
        })
        .collect();
    let mut cells: Option<Detections> = None;
    for q in form {
        let Some(val) = answers.get(&q.id).filter(|v| !v.is_null()) else {
            continue;
        };
        match &q.kind {
            QuestionKind::Region { .. } | QuestionKind::Points { .. } => {
                let feats = val["features"].as_array().cloned().unwrap_or_default();
                for f in feats {
                    if let Ok((mut a, c)) = patina_core::geojson::from_feature(&f) {
                        a.owner = Some(owner.to_owned());
                        a.locked = false;
                        if let QuestionKind::Region { class: Some(k) } = &q.kind {
                            a.class = Some(k.clone());
                        }
                        if let Some(c) = c
                            && !classes.iter().any(|x| x.name == c.name)
                        {
                            classes.push(c);
                        }
                        anns.push(a);
                    }
                }
            }
            QuestionKind::Cells { .. } => {
                let (mut d, _) = Detections::from_geojson(val);
                if let Ok(g) = patina_core::multiplex::Gating::from_json(&val["gating"])
                    && !g.markers.is_empty()
                {
                    // Thresholds need measurements, which answers do not
                    // carry: keep the gating for the panel, and the calls
                    // as overrides so the classes come back as saved.
                    d.gating = Some(g);
                }
                cells = Some(d);
            }
            _ => {}
        }
    }
    if let Some(r) = region {
        let mut a = Annotation::new(
            String::new(),
            Shape::Rectangle {
                x: r[0],
                y: r[1],
                w: r[2],
                h: r[3],
            },
        );
        a.name = Some("Case region".into());
        a.owner = Some(REGION_OWNER.into());
        a.locked = true;
        anns.push(a);
    }
    if let Some(a) = v.annotations_mut() {
        let mut items = Vec::new();
        for mut x in anns {
            if x.id.is_empty() {
                x.id = a.new_id();
            }
            items.push(x);
        }
        a.load(items, classes);
    }
    if let Some(d) = v.detections_mut() {
        *d = cells.unwrap_or_default();
    }
}

/// Show the AI answers as locked annotations owned by the model.
fn show_ai(v: &mut dyn Viewer, form: &[Question], ai: &Value, show: bool) {
    let model = format!("{AI_PREFIX}{}", ai["model"].as_str().unwrap_or("model"));
    let Some(anns) = v.annotations_mut() else {
        return;
    };
    let keep: Vec<Annotation> = anns
        .all()
        .iter()
        .filter(|a| a.owner.as_deref() != Some(model.as_str()))
        .cloned()
        .collect();
    let mut items = keep;
    if show {
        for q in form.iter().filter(|q| q.kind.is_shape()) {
            let feats = ai["answers"][&q.id]["features"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            for f in feats {
                if let Ok((mut a, _)) = patina_core::geojson::from_feature(&f) {
                    a.id = anns.new_id();
                    a.owner = Some(model.clone());
                    a.locked = true;
                    let calls = f["properties"]["calls"].as_object().map(|m| {
                        m.iter()
                            .map(|(k, v)| format!("{k}{}", if v == true { "+" } else { "-" }))
                            .collect::<Vec<_>>()
                            .join(" ")
                    });
                    a.class = Some(AI_CLASS.into());
                    a.name = calls.filter(|c| !c.is_empty());
                    items.push(a);
                }
            }
        }
    }
    anns.load(items, vec![PathClass::new(AI_CLASS, AI_COLOR)]);
}

// ---- operations ----

fn session<H: StudyHost>(h: &mut H) -> Result<&mut StudySession, String> {
    h.study_slot()
        .as_mut()
        .ok_or_else(|| "no study is open: run study.open first".into())
}

fn s(args: &Value, k: &str) -> Option<String> {
    args[k]
        .as_str()
        .map(str::trim)
        .filter(|x| !x.is_empty())
        .map(str::to_owned)
}

fn need(args: &Value, k: &str) -> Result<String, String> {
    s(args, k).ok_or_else(|| format!("{k} is required"))
}

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

/// Open a study as a reader (or coordinator) on a signed-in server.
fn open<H: StudyHost>(h: &mut H, args: &Value) -> CommandResult {
    let server = need(args, "server")?;
    let id = need(args, "study")?;
    let store = h.study_store(&server)?;
    if let Some(old) = h.study_slot().take() {
        drop(old);
    }
    let view = store.study(&id).map_err(err)?;
    let form: Vec<Question> = serde_json::from_value(view["form"].clone()).map_err(err)?;
    let arms = view["arms"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| {
                    let mode = Mode::parse(x["mode"].as_str()?)?;
                    mode.human().then(|| {
                        (
                            x["id"].as_str().unwrap_or_default().to_owned(),
                            x["name"].as_str().unwrap_or_default().to_owned(),
                            mode,
                        )
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let regions = view["cases"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|c| {
                    (
                        c["id"].as_str().unwrap_or_default().to_owned(),
                        serde_json::from_value(c["region"].clone()).ok().flatten(),
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    let role = view["role"].as_str().unwrap_or("reader").to_owned();
    let reader = role == "reader" || view["reader"] == true;
    let worklist = if reader {
        store.study_worklist(&id).map_err(err)?
    } else {
        Value::Null
    };
    let sess = StudySession {
        server,
        store,
        id,
        title: view["title"].as_str().unwrap_or_default().to_owned(),
        protocol: view["protocol"].as_str().unwrap_or_default().to_owned(),
        role,
        form,
        arms,
        regions,
        worklist,
        current: None,
    };
    let out = sess.to_json();
    *h.study_slot() = Some(sess);
    Ok(out)
}

/// Open a worklist item: the given one, or the next not yet submitted.
fn start<H: StudyHost>(h: &mut H, args: &Value) -> CommandResult {
    save_current(h, false)?;
    let sess = session(h)?;
    let (arm, case) = match (s(args, "arm"), s(args, "case")) {
        (Some(a), Some(c)) => (a, c),
        (None, Some(c)) => {
            let items = sess.worklist["items"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            let it = items
                .iter()
                .find(|i| i["case"] == c.as_str() && i["status"] != "submitted")
                .or_else(|| items.iter().find(|i| i["case"] == c.as_str()))
                .ok_or_else(|| format!("case {c} is not on your worklist"))?;
            (it["arm"].as_str().unwrap_or_default().to_owned(), c)
        }
        _ => sess
            .next_item()
            .ok_or("every case on your worklist is done, or waiting for its washout")?,
    };
    let store = sess.store.clone();
    let id = sess.id.clone();
    let form = sess.form.clone();
    let mode = sess.mode(&arm);
    let region = sess.region(&case);
    let read = store.study_read(&id, &arm, &case).map_err(err)?;
    let source = store.open_study_case(&id, &case).map_err(err)?;
    h.open_study_source(source);
    let me = read.reader.clone();
    let mut ai = None;
    let mut shapes = read.answers.clone();
    let untouched = read.answers.is_empty() && read.status == ReadStatus::Draft;
    if mode == Mode::PreAnnotation || mode == Mode::Concurrent {
        ai = store.study_ai(&id, &arm, &case).ok();
    }
    if mode == Mode::SecondRead && read.first_answers.is_some() {
        ai = store.study_ai(&id, &arm, &case).ok();
    }
    if mode == Mode::PreAnnotation
        && untouched
        && let Some(a) = &ai
        && let Some(m) = a["answers"].as_object()
    {
        shapes = m.clone();
    }
    load_shapes(h, &form, &shapes, &me, region);
    let typed: Map<String, Value> = read
        .answers
        .iter()
        .filter(|(k, _)| form.iter().any(|q| &q.id == *k && !q.kind.is_shape()))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let mut cur = CaseRead {
        arm: arm.clone(),
        case: case.clone(),
        mode,
        answers: typed,
        status: read.status,
        first_locked: read.first_answers.is_some(),
        revision: read.revision,
        started: Instant::now(),
        base_seconds: read.seconds,
        trail: Vec::new(),
        last_trail: -1.0,
        events: Vec::new(),
        ai: ai.clone(),
        ai_shown: false,
    };
    if mode == Mode::PreAnnotation && untouched && ai.is_some() {
        cur.event("ai_pre_annotation_loaded", Value::Null);
    }
    let show = matches!(mode, Mode::Concurrent | Mode::SecondRead) && ai.is_some();
    if show {
        show_ai(h, &form, ai.as_ref().expect("ai"), true);
        cur.ai_shown = true;
        cur.event("ai_shown", Value::Null);
    }
    let sess = session(h)?;
    sess.current = Some(cur);
    Ok(sess.to_json())
}

/// Save the current read; with `submit`, lock it (or, in a second-read
/// arm, lock the first answers and show the AI).
fn save_current<H: StudyHost>(h: &mut H, submit: bool) -> CommandResult {
    let Some(sess) = h.study_slot_ref() else {
        return Ok(Value::Null);
    };
    let Some(cur) = &sess.current else {
        return Ok(Value::Null);
    };
    let region = sess.region(&cur.case);
    let form = sess.form.clone();
    let mut answers = cur.answers.clone();
    answers.extend(shape_answers(h, &form, region)?);
    let sess = session(h)?;
    let cur = sess.current.as_mut().expect("current read");
    let body = json!({
        "answers": answers,
        "seconds": cur.seconds(),
        "trail": std::mem::take(&mut cur.trail),
        "events": std::mem::take(&mut cur.events),
        "submit": submit,
    });
    let (arm, case) = (cur.arm.clone(), cur.case.clone());
    let out = sess
        .store
        .save_study_read(&sess.id, &arm, &case, body)
        .map_err(err)?;
    let cur = sess.current.as_mut().expect("current read");
    cur.revision = out["revision"].as_u64().unwrap_or(0) as u32;
    cur.first_locked = out["first_answers_locked"] == true;
    if out["status"] == "submitted" {
        cur.status = ReadStatus::Submitted;
    }
    if submit {
        sess.worklist = sess.store.study_worklist(&sess.id).map_err(err)?;
    }
    if out["stage"] == "first_answers_locked" {
        let ai = sess.store.study_ai(&sess.id, &arm, &case).map_err(err)?;
        let cur = sess.current.as_mut().expect("current read");
        cur.ai = Some(ai.clone());
        cur.ai_shown = true;
        cur.event("ai_shown", Value::Null);
        show_ai(h, &form, &ai, true);
    }
    Ok(out)
}

fn set_ai<H: StudyHost>(h: &mut H, show: bool) -> CommandResult {
    let sess = session(h)?;
    let form = sess.form.clone();
    let (id, store) = (sess.id.clone(), sess.store.clone());
    let cur = sess.current.as_mut().ok_or("no case is open")?;
    if cur.mode == Mode::PreAnnotation {
        return Err(
            "in a pre-annotation arm the AI output is your starting point; edit it in place".into(),
        );
    }
    if show && cur.ai.is_none() {
        cur.ai = Some(store.study_ai(&id, &cur.arm, &cur.case).map_err(err)?);
    }
    let ai = cur.ai.clone().ok_or("no AI output")?;
    cur.ai_shown = show;
    cur.event(if show { "ai_shown" } else { "ai_hidden" }, Value::Null);
    show_ai(h, &form, &ai, show);
    Ok(json!({"ai_shown": show}))
}

/// Record where the reader is looking, at most once a second.
pub fn tick<H: StudyHost>(h: &mut H) {
    let (Some(vp), screen) = (h.viewport(), h.canvas()) else {
        return;
    };
    let Some(cur) = h.study_slot().as_mut().and_then(|s| s.current.as_mut()) else {
        return;
    };
    let t = cur.seconds();
    if t - cur.last_trail < 1.0 {
        return;
    }
    let r = vp.visible_slide_rect(screen);
    let step = TrailStep {
        t: (t * 10.0).round() / 10.0,
        x: r.min.x.round(),
        y: r.min.y.round(),
        w: r.width().round(),
        h: r.height().round(),
    };
    if cur
        .trail
        .last()
        .is_some_and(|l| (l.x, l.y, l.w, l.h) == (step.x, step.y, step.w, step.h))
    {
        cur.last_trail = t;
        return;
    }
    cur.trail.push(step);
    cur.last_trail = t;
}

fn store_of<H: StudyHost>(h: &H, args: &Value) -> Result<(Arc<ServerStore>, String), String> {
    if let Some(server) = s(args, "server") {
        return Ok((h.study_store(&server)?, need(args, "study")?));
    }
    let sess = h
        .study_slot_ref()
        .ok_or("say which server and study, or open one with study.open")?;
    Ok((
        sess.store.clone(),
        s(args, "study").unwrap_or_else(|| sess.id.clone()),
    ))
}

/// Run one study operation. The `study.*` commands call this through
/// [`Viewer::study`].
pub fn run<H: StudyHost>(h: &mut H, op: &str, args: &Value) -> CommandResult {
    match op {
        "list" => {
            let store = h.study_store(&need(args, "server")?)?;
            Ok(Value::Array(store.studies().map_err(err)?))
        }
        "open" => open(h, args),
        "state" => Ok(h
            .study_slot_ref()
            .map_or(Value::Null, StudySession::to_json)),
        "worklist" => {
            let sess = session(h)?;
            sess.worklist = sess.store.study_worklist(&sess.id).map_err(err)?;
            Ok(sess.worklist.clone())
        }
        "start" => start(h, args),
        "next" => {
            save_current(h, false)?;
            start(h, &json!({}))
        }
        "answer" => {
            let q = need(args, "question")?;
            let sess = session(h)?;
            let question = sess
                .form
                .iter()
                .find(|x| x.id == q)
                .ok_or_else(|| format!("the form has no question {q:?}"))?;
            if question.kind.is_shape() {
                return Err(format!(
                    "{} is answered on the slide, not typed",
                    question.label
                ));
            }
            let cur = sess
                .current
                .as_mut()
                .ok_or("no case is open: run study.start")?;
            if cur.status == ReadStatus::Submitted && !args["revise"].as_bool().unwrap_or(false) {
                return Err("this read is submitted; pass revise: true to change it (a new, audited revision)".into());
            }
            let v = args["value"].clone();
            let mut probe = patina_core::study::Read::default();
            probe.answers.insert(q.clone(), v.clone());
            probe.check(&sess.form, false)?;
            let cur = sess.current.as_mut().expect("current read");
            if v.is_null() {
                cur.answers.remove(&q);
            } else {
                cur.answers.insert(q, v);
            }
            Ok(Value::Object(cur.answers.clone()))
        }
        "save" => save_current(h, false),
        "submit" => save_current(h, true),
        "ai" => set_ai(h, args["show"].as_bool().unwrap_or(true)),
        "close" => {
            save_current(h, false)?;
            *h.study_slot() = None;
            Ok(Value::Null)
        }
        // ---- coordinator ----
        "create" => {
            let store = h.study_store(&need(args, "server")?)?;
            let def: Study = serde_json::from_value(args["definition"].clone())
                .map_err(|e| format!("definition: {e}"))?;
            let s = store
                .create_study(&need(args, "project")?, &def)
                .map_err(err)?;
            serde_json::to_value(s).map_err(err)
        }
        "publish" | "lock" | "progress" | "results" | "ai-reads" | "reference" | "update" => {
            let (store, id) = store_of(h, args)?;
            let (method, path, body) = match op {
                "publish" => ("POST", format!("/{id}/open"), Some(json!({}))),
                "lock" => ("POST", format!("/{id}/lock"), Some(json!({}))),
                "progress" => ("GET", format!("/{id}/progress"), None),
                "results" => (
                    "GET",
                    format!(
                        "/{id}/results?reps={}",
                        args["reps"].as_u64().unwrap_or(1000)
                    ),
                    None,
                ),
                "ai-reads" => (
                    "POST",
                    format!("/{id}/ai-reads/from-detections"),
                    Some(json!({})),
                ),
                "update" => ("PUT", format!("/{id}"), Some(args["definition"].clone())),
                _ => (
                    "PUT",
                    format!("/{id}/reference/{}", need(args, "case")?),
                    Some(json!({"answers": args["answers"]})),
                ),
            };
            store.study_call(method, &path, body).map_err(err)
        }
        "export" => {
            let (store, id) = store_of(h, args)?;
            let kind = s(args, "kind").unwrap_or_else(|| "reads.csv".into());
            let text = store
                .study_export(&id, &kind, &s(args, "query").unwrap_or_default())
                .map_err(err)?;
            match s(args, "path") {
                Some(p) => {
                    crate::objects::write_file(&p, &text)?;
                    Ok(json!({"path": p, "bytes": text.len()}))
                }
                None => Ok(json!({"text": text})),
            }
        }
        other => Err(format!("unknown study operation {other:?}")),
    }
}

// ---- the commands ----

pub struct StudyCommands;

fn obj(props: Value, required: &[&str]) -> Value {
    json!({"type": "object", "properties": props, "required": required})
}

const SERVER: &str = "The server's URL or name, as server.list shows it";

impl Extension for StudyCommands {
    fn name(&self) -> &'static str {
        "studies"
    }

    fn register(&self, r: &mut Registry) {
        let mut add = |id: &'static str,
                       title: &'static str,
                       props: Value,
                       req: &[&str],
                       read_only: bool,
                       describe: &'static str| {
            let op = id.trim_start_matches("study.");
            let mut c = Command::with_args(
                id,
                title,
                Menu::File,
                obj(props, req),
                move |v: &mut dyn Viewer, args: &Value| v.study(op, args),
            )
            .hidden()
            .describe(describe);
            if read_only {
                c = c.read_only();
            }
            r.add(c);
        };
        add(
            "study.list",
            "Reader studies",
            json!({"server": {"type": "string", "description": SERVER}}),
            &["server"],
            true,
            "Reader studies on a server that you coordinate or read in: id, title, status and your role.",
        );
        add(
            "study.open",
            "Open reader study",
            json!({"server": {"type": "string", "description": SERVER}, "study": {"type": "string"}}),
            &["server", "study"],
            false,
            "Open a reader study. Readers see it blinded: case ids, the task form and their own worklist, never slide names or other readers' answers.",
        );
        add(
            "study.state",
            "Study state",
            json!({}),
            &[],
            true,
            "The open study and the case being read: arm, mode, typed answers, time spent, whether AI output is available or shown.",
        );
        add(
            "study.worklist",
            "Study worklist",
            json!({}),
            &[],
            true,
            "Your cases in reading order, per arm, with status and any washout date.",
        );
        add(
            "study.start",
            "Start case",
            json!({"arm": {"type": "string"}, "case": {"type": "string", "description": "Blinded case id such as C003; omit for the next case"}}),
            &[],
            false,
            "Open a case from your worklist (the next one if none is given) with your saved draft. Draw regions and points with the annotation tools, detect cells and gate markers for cells questions, and type the rest with study.answer.",
        );
        add(
            "study.next",
            "Next case",
            json!({}),
            &[],
            false,
            "Save the current case as a draft and open the next one on your worklist.",
        );
        add(
            "study.answer",
            "Answer question",
            json!({"question": {"type": "string"}, "value": {"description": "A category or level name, or a number; null clears it"}, "revise": {"type": "boolean"}}),
            &["question"],
            false,
            "Answer a typed question of the task form for the open case.",
        );
        add(
            "study.save",
            "Save read",
            json!({}),
            &[],
            false,
            "Save the open case's answers, drawn shapes and cells as a draft.",
        );
        add(
            "study.submit",
            "Submit read",
            json!({}),
            &[],
            false,
            "Submit the open case. In a second-read arm the first submit locks your first answers and reveals the AI output; submit again to finish. A submitted read can still be changed, as a new audited revision.",
        );
        add(
            "study.ai",
            "Show AI output",
            json!({"show": {"type": "boolean"}}),
            &[],
            false,
            "Show or hide the AI output on the open case, where the arm allows it. Every toggle is recorded with the read.",
        );
        add(
            "study.close",
            "Close study",
            json!({}),
            &[],
            false,
            "Save the open case as a draft and close the study.",
        );
        add(
            "study.create",
            "Create study",
            json!({"server": {"type": "string", "description": SERVER}, "project": {"type": "string"}, "definition": {"type": "object", "description": "Title, protocol, arms (id, name, mode: unaided, ai_reader, second_read, concurrent, pre_annotation), readers, cases (slide ids, optional region, training, seeded_ai_error), form (questions: category, ordinal, percentage, count, points, region, cells), design, blinding, ai"}}),
            &["server", "project", "definition"],
            false,
            "Create a draft reader study in a server project; you become its coordinator.",
        );
        add(
            "study.update",
            "Update study",
            json!({"server": {"type": "string"}, "study": {"type": "string"}, "definition": {"type": "object"}}),
            &["definition"],
            false,
            "Replace a draft study's definition.",
        );
        add(
            "study.publish",
            "Open study for reading",
            json!({"server": {"type": "string"}, "study": {"type": "string"}}),
            &[],
            false,
            "Check a draft study and open it to its readers. The case list, form and arms are frozen from then on.",
        );
        add(
            "study.lock",
            "Lock study",
            json!({"server": {"type": "string"}, "study": {"type": "string"}}),
            &[],
            false,
            "Lock a study: no more reads. Results and exports become available to a blinded coordinator.",
        );
        add(
            "study.reference",
            "Set reference",
            json!({"server": {"type": "string"}, "study": {"type": "string"}, "case": {"type": "string"}, "answers": {"type": "object"}}),
            &["case", "answers"],
            false,
            "Set the reference (ground-truth) answers for a case.",
        );
        add(
            "study.ai-reads",
            "AI reads from detections",
            json!({"server": {"type": "string"}, "study": {"type": "string"}}),
            &[],
            false,
            "Make the AI model's read of every case from the detections and gating stored on the project's slides.",
        );
        add(
            "study.progress",
            "Study progress",
            json!({"server": {"type": "string"}, "study": {"type": "string"}}),
            &[],
            true,
            "Reads done per reader and arm, without answers.",
        );
        add(
            "study.results",
            "Study results",
            json!({"server": {"type": "string"}, "study": {"type": "string"}, "reps": {"type": "integer", "description": "Bootstrap resamples, default 1000"}}),
            &[],
            true,
            "Agreement per question and arm (kappa, weighted kappa, Fleiss, Krippendorff, ICC, Bland-Altman, Dice, IoU, Hausdorff, point and cell F1, aggregated Jaccard, per-marker kappa), against the reference and the AI, second-read changes, seeded-error follow rate, assisted versus unaided with a non-inferiority test, and cases ranked by disagreement.",
        );
        add(
            "study.export",
            "Export study",
            json!({"server": {"type": "string"}, "study": {"type": "string"}, "kind": {"type": "string", "enum": ["reads.csv", "shapes.geojson", "imrmc.txt", "protocol.json", "audit.json"]}, "query": {"type": "string", "description": "For imrmc.txt: question=<id>&positive=<answers>|threshold=<n>"}, "path": {"type": "string"}}),
            &[],
            true,
            "Export a locked study: reads as CSV for R or Python, drawn answers as GeoJSON, the iMRMC input file, the protocol or the audit log. Writes to path, or returns the text.",
        );
    }
}
