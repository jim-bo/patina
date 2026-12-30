//! Project commands: create and open projects, add slides, organise them
//! into datasets, tag them, set and import metadata, filter, and copy
//! display settings. Every project action is a command here, so the
//! browser, scripts and agents (over MCP) share one path and one action log.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use patina_api::undo::{ProjectEdit, Thing, Values};
use patina_api::{Command, Extension, Key, Menu, Modifiers, Registry, Value, Viewer, json};
use patina_core::Action as Permission;
use patina_core::metadata_csv;
use patina_core::project::{
    DisplaySettings, NewSlide, ProjectId, ProjectStore, SOURCE_USER, SlideQuery, SlideUpdate,
};

use crate::loader::block_on;
use crate::project::{SlideFiles, expand_slide_paths, scans_left_out, slide_json};

pub struct ProjectCommands;

pub(crate) type Ctx = (Arc<dyn ProjectStore>, ProjectId);

pub(crate) fn project(v: &dyn Viewer) -> Result<Ctx, String> {
    v.project().ok_or_else(|| "no project is open".to_owned())
}

pub(crate) fn e(err: patina_core::PatinaError) -> String {
    err.to_string()
}

pub(crate) fn str_list(v: &Value) -> Vec<String> {
    match v {
        Value::Array(a) => a
            .iter()
            .filter_map(|x| match x {
                Value::String(s) => Some(s.clone()),
                Value::Number(n) => Some(n.to_string()),
                _ => None,
            })
            .collect(),
        Value::String(s) => vec![s.clone()],
        Value::Number(n) => vec![n.to_string()],
        _ => Vec::new(),
    }
}

/// The slides named in `args.slides` (ids or exact names), or else the
/// browser's selection, or else the open slide.
fn slides(v: &dyn Viewer, (store, p): &Ctx, args: &Value) -> Result<Vec<String>, String> {
    let named = str_list(&args["slides"]);
    let ids = if named.is_empty() {
        let sel = v.project_selection();
        if sel.is_empty() {
            v.open_project_slide_id().into_iter().collect()
        } else {
            sel
        }
    } else {
        let all = block_on(store.query_slides(p, &SlideQuery::default())).map_err(e)?;
        named
            .iter()
            .map(|n| {
                all.iter()
                    .find(|s| &s.id == n)
                    .or_else(|| all.iter().find(|s| &s.name == n))
                    .map(|s| s.id.clone())
                    .ok_or_else(|| format!("no slide {n} in the project"))
            })
            .collect::<Result<_, _>>()?
    };
    if ids.is_empty() {
        return Err("no slides given or selected".into());
    }
    Ok(ids)
}

/// A dataset by id or name.
fn dataset(ctx: &Ctx, key: &Value) -> Result<String, String> {
    let k = str_list(key)
        .pop()
        .ok_or("a dataset id or name is required")?;
    let all = block_on(ctx.0.list_datasets(&ctx.1)).map_err(e)?;
    all.iter()
        .find(|d| d.id == k)
        .or_else(|| all.iter().find(|d| d.name.eq_ignore_ascii_case(&k)))
        .map(|d| d.id.clone())
        .ok_or_else(|| format!("no dataset {k}"))
}

/// `project.register-slides`: the same registering as the server's
/// `register_slides` (patina_core::setup). A server project registers on
/// its server, which opens the files; a local one opens them here.
fn register_slides(v: &mut dyn Viewer, args: &Value) -> Result<Value, String> {
    let req: patina_core::setup::RegisterRequest =
        serde_json::from_value(args.clone()).map_err(|err| format!("bad arguments: {err}"))?;
    let (store, p) = project(v)?;
    let result = if v.project_access().is_some() {
        block_on(store.register_slides(&p, &req)).map_err(e)?
    } else {
        block_on(patina_core::setup::register(
            store.as_ref(),
            &p,
            &req,
            |entry| async move {
                let path = entry.path.trim().to_owned();
                let src = crate::project::open_uri(&path)
                    .map_err(|err| format!("cannot open {path}: {err}"))?;
                let info = src.info();
                Ok(NewSlide {
                    uri: path,
                    pixel_size: info.microns_per_pixel.map(|m| [m, m]),
                    ..Default::default()
                })
            },
        ))
        .map_err(e)?
    };
    changed(v, serde_json::to_value(&result).unwrap_or(Value::Null))
}

pub(crate) fn opt_str(args: &Value, key: &str) -> Option<String> {
    args[key].as_str().map(str::to_owned)
}

pub(crate) fn changed(v: &mut dyn Viewer, result: Value) -> Result<Value, String> {
    v.project_changed();
    Ok(result)
}

const SLIDES: &str = "Slide ids or names; defaults to the browser selection, then the open slide";

fn slides_schema() -> Value {
    json!({"type": "array", "items": {"type": "string"}, "description": SLIDES})
}

fn add_slides(v: &mut dyn Viewer, args: &Value) -> Result<Value, String> {
    let paths = str_list(&args["paths"]);
    if paths.is_empty() {
        v.request_project_dialog("add-slides");
        return Ok(Value::Null);
    }
    let paths_said = paths.join(", ");
    if v.project().is_none() {
        // Nothing open: slides go into the library.
        v.open_library()?;
    }
    let ctx = project(v)?;
    let (store, p) = &ctx;
    // A server project's paths are on the server, which
    // checks them; local ones are expanded here.
    let found = if v.project_access().is_some() {
        SlideFiles {
            slides: paths,
            ..Default::default()
        }
    } else {
        expand_slide_paths(&paths)
    };
    found.check()?;
    let files = &found.slides;
    if files.is_empty() {
        return Err(found.why_none(&paths_said));
    }
    // Slides already in the project before this call, so only slides
    // joining it are said to bring annotations.
    let before: Vec<patina_core::SlideId> = block_on(store.list_slides(p))
        .map(|l| l.into_iter().map(|s| s.id).collect())
        .unwrap_or_default();
    let mut ids = Vec::new();
    for f in files {
        let name = std::path::Path::new(f)
            .file_name()
            .map_or_else(|| f.clone(), |n| n.to_string_lossy().into_owned());
        let name = match f.as_str() {
            crate::project::DEMO_URI => "Demo slide".into(),
            crate::project::DEMO_MULTIPLEX_URI => "Demo multiplex".into(),
            _ => name,
        };
        ids.push(
            block_on(store.add_slide(
                p,
                NewSlide {
                    name,
                    uri: f.clone(),
                    ..Default::default()
                },
            ))
            .map_err(e)?,
        );
    }
    if let Some(d) = opt_str(args, "dataset").filter(|d| !d.is_empty()) {
        let id = match dataset(&ctx, &json!(d)) {
            Ok(id) => id,
            Err(_) => block_on(store.create_dataset(p, &d, "")).map_err(e)?.id,
        };
        block_on(store.link_slides(p, &id, &ids)).map_err(e)?;
    }
    let tags = str_list(&args["tags"]);
    if !tags.is_empty() {
        block_on(store.tag_slides(p, &ids, &tags, &[])).map_err(e)?;
    }
    let joined: Vec<_> = ids
        .iter()
        .filter(|i| !before.contains(i))
        .cloned()
        .collect();
    let came_with = came_with(&ctx, &joined);
    let notes = [
        came_with_notice(&came_with),
        scans_left_out(found.scan_files),
    ];
    let notes: Vec<String> = notes.into_iter().flatten().collect();
    if !notes.is_empty() {
        v.notify(notes.join(" "));
    }
    let mut out =
        json!({ "added": joined.len(), "existing": ids.len() - joined.len(), "ids": ids });
    if !came_with.is_empty() {
        out["came_with"] = json!(came_with);
    }
    if found.scan_files > 0 {
        out["scan_files_left_out"] = json!(found.scan_files);
    }
    changed(v, out)
}

/// The added slides that already had annotations: a slide is one record in
/// the library, shared by every project it is in, and its annotations come
/// with it (N22). Each entry names the slide, how many annotations it has,
/// and the other projects it is in ("Library" alone when it was only
/// browsed there).
fn came_with(ctx: &Ctx, ids: &[patina_core::SlideId]) -> Vec<Value> {
    let (store, p) = ctx;
    let mut out = Vec::new();
    let mut projects: Option<Vec<(String, Vec<patina_core::SlideId>)>> = None;
    for id in ids {
        let Ok(set) = block_on(store.load_annotations(p, id)) else {
            continue;
        };
        let n = set.features["features"].as_array().map_or(0, Vec::len);
        if n == 0 {
            continue;
        }
        let others = projects.get_or_insert_with(|| {
            block_on(store.list_projects())
                .unwrap_or_default()
                .into_iter()
                .filter(|i| i.id != *p && i.id != crate::project::LIBRARY_ID)
                .filter_map(|i| {
                    let slides = block_on(store.list_slides(&i.id)).ok()?;
                    Some((i.name, slides.into_iter().map(|s| s.id).collect()))
                })
                .collect()
        });
        let mut from: Vec<&str> = others
            .iter()
            .filter(|(_, slides)| slides.contains(id))
            .map(|(name, _)| name.as_str())
            .collect();
        if from.is_empty() {
            from.push("Library");
        }
        let name = block_on(store.get_slide(p, id)).map_or_else(|_| id.to_string(), |s| s.name);
        out.push(json!({ "slide": id, "name": name, "annotations": n, "from": from }));
    }
    out
}

/// One line saying which added slides brought annotations, and from where.
fn came_with_notice(came: &[Value]) -> Option<String> {
    let first = came.first()?;
    let n = first["annotations"].as_u64().unwrap_or(0);
    let from: Vec<&str> = first["from"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let mut line = format!(
        "{} comes with {n} annotation{} from {}",
        first["name"].as_str().unwrap_or("The slide"),
        if n == 1 { "" } else { "s" },
        from.join(", ")
    );
    if came.len() > 1 {
        line.push_str(&format!(
            ", and {} more slide{} bring their annotations too",
            came.len() - 1,
            if came.len() == 2 { "" } else { "s" }
        ));
    }
    line.push_str(". Annotations belong to the slide and are shared by every project it is in.");
    Some(line)
}

/// Whether an entry of the trash can come back while the open slide is
/// open: its annotations would clash with those on screen.
pub(crate) fn fits_open_slide(v: &dyn Viewer, id: &str) -> Result<(), String> {
    let (store, p) = project(v)?;
    let Some(open) = v.open_project_slide_id() else {
        return Ok(());
    };
    let entry = block_on(store.list_trash(&p))
        .map_err(e)?
        .into_iter()
        .find(|t| t.id == id);
    let uri = block_on(store.get_slide(&p, &open)).map_err(e)?.uri;
    if entry.is_some_and(|t| match &*t.kind {
        "annotations" => t.payload["slide"] == open.as_str(),
        _ => t.payload["slide"]["uri"] == uri.as_str() && !t.payload["annotations"].is_null(),
    }) {
        return Err("close the slide before putting its annotations back".into());
    }
    Ok(())
}

/// The slides of the open project with these ids, as they are now.
fn records(ctx: &Ctx, ids: &[String]) -> Result<Vec<patina_core::Slide>, String> {
    if ids.len() <= 3 {
        let get = |id| block_on(ctx.0.get_slide(&ctx.1, id)).map_err(e);
        return ids.iter().map(get).collect();
    }
    let all = block_on(ctx.0.query_slides(&ctx.1, &SlideQuery::default())).map_err(e)?;
    let ids: std::collections::HashSet<&String> = ids.iter().collect();
    Ok(all.into_iter().filter(|s| ids.contains(&s.id)).collect())
}

/// Hand Undo the edits that take a change back, `None` when it went to the
/// trash and is not found there.
pub(crate) fn remember(v: &mut dyn Viewer, label: String, back: Option<ProjectEdit>) {
    v.remember(label, back.into_iter().collect());
}

/// Delete something and remember where in the trash it is.
fn delete(v: &mut dyn Viewer, ctx: &Ctx, label: String, thing: &Thing) {
    let back = block_on(thing.in_trash(ctx.0.as_ref(), &ctx.1));
    remember(v, label, back.ok());
}

/// The name of a dataset, for Undo.
fn dataset_name(ctx: &Ctx, id: &str) -> String {
    let all = block_on(ctx.0.list_datasets(&ctx.1)).unwrap_or_default();
    all.into_iter()
        .find(|d| d.id == id)
        .map_or_else(|| id.to_owned(), |d| d.name)
}

/// "Demo slide", or "3 slides".
fn these(slides: &[patina_core::Slide]) -> String {
    match slides {
        [one] => one.name.clone(),
        many => format!("{} slides", many.len()),
    }
}

/// Run a change to these slides' tags, datasets or values, and remember how
/// to take back what it came to: it may name a tag some already had.
fn track<T>(
    v: &mut dyn Viewer,
    ctx: &Ctx,
    ids: &[String],
    label: impl FnOnce(&[patina_core::Slide]) -> String,
    change: impl FnOnce() -> Result<T, patina_core::PatinaError>,
) -> Result<T, String> {
    let before = records(ctx, ids)?;
    let tags = block_on(ctx.0.list_tags(&ctx.1)).map_err(e)?;
    let result = change().map_err(e);
    // A change of several steps that failed half way can be taken back too.
    if let Ok(after) = records(ctx, ids) {
        let known: BTreeSet<_> = tags.into_iter().map(|t| t.name).collect();
        v.remember(label(&before), way_back(&before, &after, &known));
    }
    result
}

/// The edits that bring the slides' tags, datasets and values from `now`
/// to `then`. `tags` are those there were then.
fn way_back(
    then: &[patina_core::Slide],
    now: &[patina_core::Slide],
    tags: &BTreeSet<String>,
) -> Vec<ProjectEdit> {
    let (mut add, mut remove) = (Vec::new(), Vec::new());
    let mut made = BTreeSet::new();
    let mut members: BTreeMap<String, (Vec<String>, Vec<String>)> = BTreeMap::new();
    // Slides whose values change alike go in one edit.
    type Keys = Vec<(String, Option<String>, Option<String>)>;
    let mut values: BTreeMap<(String, Keys), Vec<String>> = BTreeMap::new();
    for (a, b) in then
        .iter()
        .filter_map(|a| Some((a, now.iter().find(|b| b.id == a.id)?)))
    {
        let id = || a.id.clone();
        for t in a.tags.iter().filter(|t| !b.tags.contains(t)) {
            add.push((id(), t.clone()));
        }
        for t in b.tags.iter().filter(|t| !a.tags.contains(t)) {
            remove.push((id(), t.clone()));
            if !tags.contains(t) {
                made.insert(t.clone());
            }
        }
        for d in a.datasets.iter().filter(|d| !b.datasets.contains(d)) {
            members.entry(d.clone()).or_default().0.push(id());
        }
        for d in b.datasets.iter().filter(|d| !a.datasets.contains(d)) {
            members.entry(d.clone()).or_default().1.push(id());
        }
        let of = |s: &patina_core::Slide| -> BTreeMap<(String, String), String> {
            let pairs = s.metadata.iter();
            pairs
                .map(|m| ((m.source.clone(), m.key.clone()), m.value.clone()))
                .collect()
        };
        let (x, y) = (of(a), of(b));
        let mut own: BTreeMap<String, Keys> = BTreeMap::new();
        for k in x.keys().chain(y.keys()).collect::<BTreeSet<_>>() {
            if x.get(k) != y.get(k) {
                let to = (k.1.clone(), x.get(k).cloned(), y.get(k).cloned());
                own.entry(k.0.clone()).or_default().push(to);
            }
        }
        for (source, keys) in own {
            values.entry((source, keys)).or_default().push(id());
        }
    }
    let mut out = Vec::new();
    if !(add.is_empty() && remove.is_empty()) {
        out.push(ProjectEdit::Tags {
            add,
            remove,
            made: made.into_iter().collect(),
        });
    }
    out.extend(
        members
            .into_iter()
            .map(|(dataset, (add, remove))| ProjectEdit::Members {
                dataset,
                add,
                remove,
            }),
    );
    if !values.is_empty() {
        let each = values.into_iter().map(|((source, keys), slides)| Values {
            slides,
            source,
            keys,
        });
        out.push(ProjectEdit::Values(each.collect()));
    }
    out
}

/// Most slides whose saved display settings are read, one by one, so that
/// replacing them can be undone.
const DISPLAYS: usize = 500;

/// Save display settings on slides, `None` for the defaults, and remember
/// what they had.
fn save_displays(
    v: &mut dyn Viewer,
    ctx: &Ctx,
    label: &str,
    ids: &[String],
    to: Option<&DisplaySettings>,
) -> Result<(), String> {
    let open = v.open_project_slide_id();
    let is_open = |id: &String| open.as_ref() == Some(id);
    let had = if ids.len() <= DISPLAYS {
        ids.iter()
            .map(|id| {
                let now = match v.current_display().filter(|_| is_open(id)) {
                    Some(d) => Some(d),
                    None => block_on(ctx.0.load_display(&ctx.1, id)).map_err(e)?,
                };
                Ok((id.clone(), now, to.cloned()))
            })
            .collect::<Result<Vec<_>, String>>()?
    } else {
        Vec::new()
    };
    block_on(ctx.0.save_display(&ctx.1, ids, to)).map_err(e)?;
    if ids.iter().any(is_open) {
        v.reload_display();
    }
    let back = Some(had).filter(|h| !h.is_empty());
    remember(v, label.to_owned(), back.map(ProjectEdit::Displays));
    Ok(())
}

fn restore(v: &mut dyn Viewer, args: &Value) -> Result<Value, String> {
    let (store, p) = project(v)?;
    let id = opt_str(args, "entry").ok_or("entry is required: an id from project.trash")?;
    fits_open_slide(v, &id)?;
    let back = block_on(store.restore(&p, &id)).map_err(e)?;
    let mut said = match &*back.kind {
        "annotations" => format!(
            "The annotations {} had before are back. The others are in the trash now.",
            back.name
        ),
        "prediction" => format!("The prediction layer {} is back.", back.name),
        kind => format!("The {kind} {} is back.", back.name),
    };
    if back.kind == "prediction" {
        v.reload_predictions();
    }
    for left in &back.left_out {
        said.push(' ');
        said.push_str(left);
    }
    v.notify(said);
    let thing = match &*back.kind {
        "slide" => Some(Thing::Slides(vec![back.id.clone()])),
        "dataset" => Some(Thing::Dataset(back.id.clone())),
        "tag" => Some(Thing::Tag(back.name.clone())),
        _ => None,
    };
    let label = format!("Put back {}", back.name);
    remember(v, label, thing.map(ProjectEdit::Delete));
    changed(v, serde_json::to_value(&back).unwrap_or(Value::Null))
}

pub(crate) fn obj(props: Value, required: &[&str]) -> Value {
    json!({"type": "object", "properties": props, "required": required})
}

fn query_schema() -> Value {
    json!({
        "type": "object",
        "description": "A SlideQuery. filter.scope is \"all\", \"unsorted\", {\"dataset\": id} or {\"tag\": name}; filter.metadata conditions compare numbers as numbers.",
        "properties": {
            "filter": {"type": "object", "properties": {
                "scope": {},
                "name": {"type": "string", "description": "Text the name contains"},
                "tags": {"type": "array", "items": {"type": "string"}, "description": "Tags the slide must all have"},
                "metadata": {"type": "array", "items": {"type": "object", "properties": {
                    "key": {"type": "string"},
                    "op": {"enum": ["=", "!=", "<", "<=", ">", ">=", "contains", "exists"]},
                    "value": {"type": "string"}
                }, "required": ["key", "op"]}},
                "notes_to_review": {"type": "boolean", "description": "Only slides with agent findings to review or questions to answer"}
            }},
            "sort_by": {"type": "string", "description": "name, added, or a metadata key"},
            "descending": {"type": "boolean"}
        }
    })
}

fn parse_query(args: &Value) -> Result<SlideQuery, String> {
    let q = if args.get("query").is_some() {
        &args["query"]
    } else {
        args
    };
    serde_json::from_value(q.clone()).map_err(|e| format!("bad query: {e}"))
}

fn info_json(ctx: &Ctx) -> Result<Value, String> {
    let (store, p) = ctx;
    let info = block_on(store.project_info(p))
        .map_err(e)?
        .ok_or("project not found")?;
    let slides = block_on(store.query_slides(p, &SlideQuery::default())).map_err(e)?;
    let datasets = block_on(store.list_datasets(p)).map_err(e)?;
    let tags = block_on(store.list_tags(p)).map_err(e)?;
    #[cfg_attr(target_arch = "wasm32", allow(unused_mut))]
    let mut out = json!({
        "id": info.id,
        "name": info.name,
        "description": info.description,
        "created_by": info.details.created_by,
        "created_at": info.details.created_at,
        "slides": slides.len(),
        "unsorted": slides.iter().filter(|s| s.datasets.is_empty()).count(),
        "datasets": datasets,
        "tags": tags,
    });
    #[cfg(not(target_arch = "wasm32"))]
    {
        let missing = crate::clinical_cmds::missing(ctx)?;
        if !missing.is_empty() {
            out["patient_data_missing"] = missing.into();
        }
    }
    Ok(out)
}

/// Display settings to copy: the open slide's live ones, or a slide's
/// saved ones.
fn display_of(v: &dyn Viewer, ctx: &Ctx, slide: Option<&str>) -> Result<DisplaySettings, String> {
    match slide {
        Some(s) if v.open_project_slide_id().as_deref() != Some(s) => {
            block_on(ctx.0.load_display(&ctx.1, &s.to_owned()))
                .map_err(e)?
                .ok_or_else(|| "that slide has default display settings".into())
        }
        _ => v
            .current_display()
            .ok_or_else(|| "open a slide to copy its display settings".into()),
    }
}

impl Extension for ProjectCommands {
    fn name(&self) -> &'static str {
        "projects"
    }

    fn register(&self, r: &mut Registry) {
        let cmd = Modifiers::COMMAND;
        let cmd_shift = Modifiers::COMMAND | Modifiers::SHIFT;

        r.add(
            Command::with_args(
                "project.new",
                "New project…",
                Menu::File,
                obj(
                    json!({
                        "name": {"type": "string"},
                        "path": {"type": "string", "description": "Without the slide library only: the new project file (*.patina)"}
                    }),
                    &[],
                ),
                |v, args| {
                    let path = opt_str(args, "path");
                    let name = opt_str(args, "name").or_else(|| {
                        path.as_deref().map(|p| {
                            std::path::Path::new(p)
                                .file_stem()
                                .map_or("Project".into(), |s| s.to_string_lossy().into_owned())
                        })
                    });
                    let Some(name) = name else {
                        // An agent gets an error, not a dialog in the
                        // person's window (N13).
                        if !v.by_person() {
                            return Err("name is required".into());
                        }
                        v.request_project_dialog("new");
                        return Ok(Value::Null);
                    };
                    v.open_project(path.as_deref().unwrap_or(""), Some(&name))
                },
            )
            .describe("Create a project and open it. With the slide library (the normal desktop app) it is made in the library and only `name` is needed; use project.export to write it to a file. Slides stay where they are."),
        );
        r.add(
            Command::with_args(
                "project.open",
                "Open project…",
                Menu::File,
                obj(json!({"path": {"type": "string", "description": "A project in the library (id or name), or a project file (*.patina) to import and open"}}), &[]),
                |v, args| {
                    let Some(path) = opt_str(args, "path") else {
                        v.request_project_dialog("open");
                        return Ok(Value::Null);
                    };
                    v.open_project(&path, None)
                },
            )
            .shortcut(cmd_shift, Key::O)
            .describe("Open a project and show its browser: one of the library's projects by id or name (see project.recent), or a project file, which is imported into the library the first time (the file is not changed)."),
        );
        r.add(
            Command::with_args(
                "library.open",
                "Slide library",
                Menu::File,
                json!({"type": "object"}),
                |v, _| v.open_library(),
            )
            .shortcut(cmd_shift, Key::L)
            .describe("Show the slide library: every slide opened or added on this computer, wherever it is, with the projects that hold them."),
        );
        r.add(
            Command::with_args(
                "project.export",
                "Save project as file…",
                Menu::File,
                obj(json!({"path": {"type": "string", "description": "The new project file (*.patina); it must not exist"}}), &[]),
                |v, args| {
                    let Some(path) = opt_str(args, "path") else {
                        v.request_project_dialog("export");
                        return Ok(Value::Null);
                    };
                    v.export_project(&path)
                },
            )
            .needs_project()
            .describe("Write the open project to a standalone project file, to share or back up: slides (paths beside the file stored relative to it), datasets, tags, metadata, display settings, annotations and detections. Slide files are not copied."),
        );
        r.add(
            Command::new("project.close", "Close project", Menu::File, |v| {
                v.close_project()
            })
            .needs_project()
            .describe("Save and close the open project."),
        );
        r.add(
            Command::new("project.browser", "Project browser", Menu::File, |v| {
                let show = !v.project_browser_visible();
                v.show_project_browser(show);
            })
            .needs_project()
            .shortcut(cmd_shift, Key::P)
            .describe("Switch between the project browser and the open slide."),
        );
        r.add(
            Command::with_args(
                "project.add-slides",
                "Add slides…",
                Menu::File,
                obj(
                    json!({
                        "paths": {"type": "array", "items": {"type": "string"}, "description": "Slide files, .zarr folders, or folders to search"},
                        "dataset": {"type": "string", "description": "Dataset id or name to put them in; created if it does not exist"},
                        "tags": {"type": "array", "items": {"type": "string"}}
                    }),
                    &[],
                ),
                add_slides,
            )
            .requires(Permission::Organise)
            .describe("Add slide files or folders (searched recursively; OME-Zarr folders count as one slide) to the open project, or to the slide library when none is open, optionally into a dataset and with tags. Files are not copied or moved, and a file already in the library is the same slide, with its annotations: annotations belong to the slide and are shared by every project it is in. The reply's came_with lists added slides that already had annotations, with their count and the other projects they are in (\"Library\" when only browsed)."),
        );
        r.add(
            Command::with_args(
                "project.register-slides",
                "Add slides with their cases",
                Menu::File,
                patina_core::setup::register_schema(
                    false,
                    "A slide file or OME-Zarr folder: on this computer for a local project, a path under the server's slide folders for a server project.",
                ),
                register_slides,
            )
            .hidden()
            .needs_project()
            .requires(Permission::Organise)
            .describe("Add slide files to the open project as a study's slides, each with its case (kept as the 'Case' key-value) and optional key-values, and put them all in a dataset (by id or name; created if missing) and under tags. Each file is opened first; a file already in the project is reused, not added twice, so a retry is safe. One bad file does not stop the rest: the reply lists each file's slide id or error. At most 200 files per call; a larger study is imported by a person. Tag slides 'needs-review' to queue them for review. New local slides are checked for PHI in the background (phi.status shows the result)."),
        );
        r.add(
            Command::with_args(
                "project.add-folder",
                "Add folder of slides…",
                Menu::File,
                obj(
                    json!({
                        "path": {"type": "string", "description": "The folder; without it a person picks one"},
                        "dataset": {"type": "string", "description": "Dataset id or name to put the slides in; created if it does not exist"},
                        "tags": {"type": "array", "items": {"type": "string"}}
                    }),
                    &[],
                ),
                |v, args| {
                    let Some(path) = opt_str(args, "path") else {
                        // An agent names the folder; only a person gets
                        // the picker (N18).
                        if !v.by_person() {
                            return Err("path is required: the folder to add".into());
                        }
                        v.request_project_dialog("add-folder");
                        return Ok(Value::Null);
                    };
                    let mut a = args.clone();
                    a["paths"] = json!([path]);
                    if let Some(o) = a.as_object_mut() {
                        o.remove("path");
                    }
                    add_slides(v, &a)
                },
            )
            .requires(Permission::Organise)
            .describe("Add every slide in a folder and its subfolders (or the folder itself if it is an OME-Zarr image) to the open project, optionally into a dataset and with tags. Files of scans (CT, MRI, PET) stay out, and the reply counts them. Without a path, a person picks the folder."),
        );
        r.add(
            Command::with_args(
                "project.import-csv",
                "Import metadata from CSV…",
                Menu::File,
                obj(
                    json!({
                        "path": {"type": "string"},
                        "column": {"type": "string", "description": "The column naming slides; by default the one that matches most"},
                        "dry_run": {"type": "boolean", "description": "Only report what would match"}
                    }),
                    &[],
                ),
                |v, args| {
                    let Some(path) = opt_str(args, "path") else {
                        v.request_project_dialog("import-csv");
                        return Ok(Value::Null);
                    };
                    let (store, p) = project(v)?;
                    let text = std::fs::read_to_string(&path).map_err(|err| format!("{path}: {err}"))?;
                    let column = opt_str(args, "column");
                    let dry = args["dry_run"].as_bool().unwrap_or(false);
                    let plan = block_on(metadata_csv::import(
                        store.as_ref(),
                        &p,
                        &path,
                        &text,
                        column.as_deref(),
                        dry,
                    ))
                    .map_err(e)?;
                    let out = serde_json::to_value(&plan).unwrap_or(Value::Null);
                    if dry { Ok(out) } else { changed(v, out) }
                },
            )
            .needs_project()
            .requires(Permission::Organise)
            .describe("Import key-value metadata from a CSV file: one column names slides (by name or file name), every other column becomes a key. Re-importing the same file name replaces the last import."),
        );
        // QuPath projects are files on this computer.
        #[cfg(not(target_arch = "wasm32"))]
        r.add(
            Command::with_args(
                "project.import-qupath",
                "Import QuPath project…",
                Menu::File,
                obj(
                    json!({
                        "qpproj": {"type": "string", "description": "project.qpproj or its folder"},
                        "path": {"type": "string", "description": "A new Patina project file to create; without it, import into the open project"}
                    }),
                    &[],
                ),
                |v, args| {
                    let Some(qp) = opt_str(args, "qpproj") else {
                        v.request_project_dialog("import-qupath");
                        return Ok(Value::Null);
                    };
                    let qp = std::path::PathBuf::from(qp);
                    if let Some(path) = opt_str(args, "path") {
                        let (name, _) = patina_project::qupath::read(&qp).map_err(e)?;
                        v.open_project(&path, Some(&name))?;
                    }
                    let (store, p) = project(v)?;
                    let report = block_on(patina_project::qupath::import(store.as_ref(), &p, &qp))
                        .map_err(e)?;
                    changed(v, serde_json::to_value(&report).unwrap_or(Value::Null))
                },
            )
            .describe("Import a QuPath project's images, names, descriptions, metadata and tags (not its objects; export those as GeoJSON)."),
        );
        r.add(
            Command::with_args(
                "project.relink",
                "Relink moved slides…",
                Menu::File,
                obj(
                    json!({"from": {"type": "string"}, "to": {"type": "string"}}),
                    &[],
                ),
                |v, args| {
                    let (Some(from), Some(to)) = (opt_str(args, "from"), opt_str(args, "to")) else {
                        v.request_project_dialog("relink");
                        return Ok(Value::Null);
                    };
                    let (store, p) = project(v)?;
                    let n = block_on(store.relink(&p, &from, &to)).map_err(e)?;
                    changed(v, json!({ "relinked": n }))
                },
            )
            .needs_project()
            .requires(Permission::Manage)
            .describe("Point slides whose path starts with one prefix at another, for slide files that moved."),
        );

        // ---- Reading ----
        r.add(
            Command::with_args(
                "project.info",
                "Project info",
                Menu::File,
                json!({"type": "object"}),
                |v, _| info_json(&project(v)?),
            )
            .read_only()
            .hidden()
            .needs_project()
            .describe("The open project: name, slide count, datasets and tags. patient_data_missing lists its studies that have no table of patients, with what to do next about each."),
        );
        r.add(
            Command::with_args(
                "project.list-slides",
                "List slides",
                Menu::File,
                query_schema(),
                |v, args| {
                    let (store, p) = project(v)?;
                    let q = parse_query(args)?;
                    let slides = block_on(store.query_slides(&p, &q)).map_err(e)?;
                    Ok(json!({
                        "count": slides.len(),
                        "slides": slides.iter().map(slide_json).collect::<Vec<_>>(),
                    }))
                },
            )
            .read_only()
            .hidden()
            .needs_project()
            .describe("The project's slides that pass a filter (dataset, unsorted or tag node; name text; tags; key-value conditions such as age > 60), sorted by name, date added or a key."),
        );
        r.add(
            Command::with_args(
                "project.slide",
                "Slide details",
                Menu::File,
                obj(json!({"slide": {"type": "string"}}), &["slide"]),
                |v, args| {
                    let ctx = project(v)?;
                    let id = slides(v, &ctx, &json!({"slides": args["slide"]}))?.remove(0);
                    let s = block_on(ctx.0.get_slide(&ctx.1, &id)).map_err(e)?;
                    Ok(slide_json(&s))
                },
            )
            .read_only()
            .hidden()
            .needs_project()
            .describe("Everything the project records about one slide."),
        );
        r.add(
            Command::with_args("project.trash", "Project trash", Menu::File, json!({"type": "object"}), |v, _| {
                let (store, p) = project(v)?;
                let t = block_on(store.list_trash(&p)).map_err(e)?;
                Ok(serde_json::to_value(t).unwrap_or(Value::Null))
            })
            .read_only()
            .hidden()
            .needs_project()
            .describe("What was removed from the project (slides with their annotations, datasets, tags, prediction layers). project.restore puts one back by its id."),
        );
        r.add(
            Command::new("project.open-trash", "Trash…", Menu::File, |v| {
                v.request_project_dialog("trash");
            })
            .needs_project()
            .requires(Permission::Organise)
            .describe("Show what was removed from the open project or the slide library, to put it back. An agent reads it with project.trash."),
        );
        r.add(
            Command::with_args(
                "project.restore",
                "Put back from the trash",
                Menu::File,
                obj(
                    json!({"entry": {"type": "string", "description": "The entry's id, from project.trash"}}),
                    &["entry"],
                ),
                restore,
            )
            .hidden()
            .needs_project()
            .requires(Permission::Organise)
            .describe("Put something back from the trash, by its id in project.trash: a slide with its annotations, cells, tags, values, datasets and registrations; a dataset or a tag on the slides that had it; a prediction layer on its slide; in the library also a project. The reply's left_out says what could not come back. An entry of kind 'annotations' changes places with the slide's present annotations, which are in the trash afterwards."),
        );
        r.add(
            Command::with_args(
                "project.recent",
                "Recent projects",
                Menu::File,
                json!({"type": "object"}),
                |v, _| Ok(v.recent_projects()),
            )
            .read_only()
            .hidden()
            .describe("The slide library's projects, last opened first: id, name, slide and dataset counts."),
        );

        // ---- Browser state ----
        r.add(
            Command::with_args(
                "project.open-slide",
                "Open slide from project",
                Menu::File,
                obj(json!({"slide": {"type": "string"}}), &["slide"]),
                |v, args| {
                    let ctx = project(v)?;
                    let id = slides(v, &ctx, &json!({"slides": args["slide"]}))?.remove(0);
                    v.open_project_slide(&id)?;
                    Ok(json!({ "slide": id }))
                },
            )
            .hidden()
            .needs_project()
            .describe("Open one of the project's slides in the viewer with its saved annotations and display settings."),
        );
        r.add(
            Command::with_args(
                "project.filter",
                "Filter slides",
                Menu::File,
                query_schema(),
                |v, args| {
                    let q = parse_query(args)?;
                    v.set_project_query(q.clone());
                    v.show_project_browser(true);
                    let (store, p) = project(v)?;
                    let n = block_on(store.query_slides(&p, &q)).map_err(e)?.len();
                    Ok(json!({ "count": n }))
                },
            )
            .hidden()
            .needs_project()
            .describe("Set the project browser's tree node, filters and order (empty arguments clear them)."),
        );
        r.add(
            Command::with_args(
                "project.select",
                "Select slides",
                Menu::File,
                obj(json!({"slides": slides_schema()}), &["slides"]),
                |v, args| {
                    let ctx = project(v)?;
                    let ids = if str_list(&args["slides"]).is_empty() {
                        Vec::new()
                    } else {
                        slides(v, &ctx, args)?
                    };
                    v.set_project_selection(ids.clone());
                    Ok(json!({ "selected": ids }))
                },
            )
            .hidden()
            .needs_project()
            .describe("Select slides in the project browser; later commands act on the selection by default."),
        );

        // ---- Editing ----
        r.add(
            Command::with_args(
                "project.update",
                "Edit project",
                Menu::File,
                obj(
                    json!({"name": {"type": "string"}, "description": {"type": "string"}}),
                    &[],
                ),
                |v, args| {
                    let (store, p) = project(v)?;
                    let edit = ProjectEdit::Project {
                        name: opt_str(args, "name"),
                        description: opt_str(args, "description"),
                    };
                    let back = block_on(edit.now(store.as_ref(), &p)).map_err(e)?;
                    let i = block_on(store.update_project(
                        &p,
                        opt_str(args, "name"),
                        opt_str(args, "description"),
                    ))
                    .map_err(e)?;
                    remember(v, "Edit project".into(), Some(back));
                    changed(v, serde_json::to_value(i).unwrap_or(Value::Null))
                },
            )
            .hidden()
            .needs_project()
            .requires(Permission::Organise)
            .describe("Rename the project or change its description."),
        );
        r.add(
            Command::with_args(
                "project.update-slide",
                "Edit slide",
                Menu::File,
                obj(
                    json!({
                        "slide": {"type": "string"},
                        "name": {"type": "string"},
                        "description": {"type": "string"},
                        "pixel_size": {"description": "[x, y] microns per pixel, a number for both, or null to reset to the file's value"},
                        "channel_names": {"type": "array", "items": {"type": "string"}}
                    }),
                    &[],
                ),
                |v, args| {
                    let ctx = project(v)?;
                    let target = if args["slide"].is_null() { json!({}) } else { json!({"slides": args["slide"]}) };
                    let id = slides(v, &ctx, &target)?.remove(0);
                    let pixel_size = match args.get("pixel_size") {
                        None => None,
                        Some(Value::Null) => Some(None),
                        Some(Value::Number(n)) => {
                            let x = n.as_f64().ok_or("bad pixel size")?;
                            Some(Some([x, x]))
                        }
                        Some(Value::Array(a)) if a.len() == 2 => Some(Some([
                            a[0].as_f64().ok_or("bad pixel size")?,
                            a[1].as_f64().ok_or("bad pixel size")?,
                        ])),
                        Some(_) => return Err("pixel_size is [x, y], a number or null".into()),
                    };
                    if let Some(Some([x, y])) = pixel_size
                        && !(x > 0.0 && y > 0.0)
                    {
                        return Err("pixel sizes must be positive".into());
                    }
                    let update = SlideUpdate {
                        name: opt_str(args, "name"),
                        description: opt_str(args, "description"),
                        pixel_size,
                        channel_names: args.get("channel_names").map(str_list),
                        ..Default::default()
                    };
                    let edit = ProjectEdit::Slide {
                        id: id.clone(),
                        update: update.clone(),
                    };
                    let back = block_on(edit.now(ctx.0.as_ref(), &ctx.1)).map_err(e)?;
                    let s = block_on(ctx.0.update_slide(&ctx.1, &id, update)).map_err(e)?;
                    remember(v, format!("Edit {}", s.name), Some(back));
                    changed(v, slide_json(&s))
                },
            )
            .hidden()
            .needs_project()
            .requires(Permission::Organise)
            .describe("Change a slide's name, description, pixel size (or reset it) or channel names."),
        );
        r.add(
            Command::with_args(
                "project.remove-slides",
                "Remove from project",
                Menu::File,
                obj(json!({"slides": slides_schema()}), &[]),
                |v, args| {
                    let ctx = project(v)?;
                    let ids = slides(v, &ctx, args)?;
                    if v.open_project_slide_id().is_some_and(|o| ids.contains(&o)) {
                        return Err("close the slide before removing it from the project".into());
                    }
                    let label = format!("Remove {}", these(&records(&ctx, &ids)?));
                    let n = block_on(ctx.0.remove_slides(&ctx.1, &ids)).map_err(e)?;
                    delete(v, &ctx, label, &Thing::Slides(ids));
                    changed(v, json!({ "removed": n }))
                },
            )
            .hidden()
            .needs_project()
            .requires(Permission::Organise)
            .describe("Remove slides from the project. Their annotations go to the project trash, from which project.restore puts them back; slide files are never touched."),
        );

        // ---- Datasets ----
        r.add(
            Command::with_args(
                "project.datasets",
                "Datasets",
                Menu::File,
                json!({"type": "object"}),
                |v, _| {
                    let (store, p) = project(v)?;
                    Ok(
                        serde_json::to_value(block_on(store.list_datasets(&p)).map_err(e)?)
                            .unwrap_or(Value::Null),
                    )
                },
            )
            .read_only()
            .hidden()
            .needs_project()
            .describe("The project's datasets with slide counts."),
        );
        r.add(
            Command::with_args(
                "project.create-dataset",
                "New dataset",
                Menu::File,
                obj(
                    json!({"name": {"type": "string"}, "description": {"type": "string"}, "slides": slides_schema()}),
                    &["name"],
                ),
                |v, args| {
                    let ctx = project(v)?;
                    let name = opt_str(args, "name").ok_or("a name is required")?;
                    // Resolve the slides first: a missing one leaves no
                    // empty dataset behind (N19).
                    let ids = if str_list(&args["slides"]).is_empty() {
                        Vec::new()
                    } else {
                        slides(v, &ctx, args)?
                    };
                    let mut d = block_on(ctx.0.create_dataset(&ctx.1, &name, &opt_str(args, "description").unwrap_or_default()))
                        .map_err(e)?;
                    if !ids.is_empty() {
                        block_on(ctx.0.link_slides(&ctx.1, &d.id, &ids)).map_err(e)?;
                        // The dataset was created empty; read it back so the
                        // reply carries the count after linking.
                        if let Some(now) = block_on(ctx.0.list_datasets(&ctx.1))
                            .map_err(e)?
                            .into_iter()
                            .find(|x| x.id == d.id)
                        {
                            d = now;
                        }
                    }
                    let made = Thing::Dataset(d.id.clone());
                    let label = format!("New dataset {}", d.name);
                    remember(v, label, Some(ProjectEdit::Delete(made)));
                    changed(v, serde_json::to_value(d).unwrap_or(Value::Null))
                },
            )
            .hidden()
            .needs_project()
            .requires(Permission::Organise)
            .describe("Create a dataset, optionally with slides in it."),
        );
        r.add(
            Command::with_args(
                "project.update-dataset",
                "Edit dataset",
                Menu::File,
                obj(
                    json!({"dataset": {"type": "string"}, "name": {"type": "string"}, "description": {"type": "string"}}),
                    &["dataset"],
                ),
                |v, args| {
                    let ctx = project(v)?;
                    let id = dataset(&ctx, &args["dataset"])?;
                    let edit = ProjectEdit::Dataset {
                        id: id.clone(),
                        name: opt_str(args, "name"),
                        description: opt_str(args, "description"),
                    };
                    let back = block_on(edit.now(ctx.0.as_ref(), &ctx.1)).map_err(e)?;
                    let d = block_on(ctx.0.update_dataset(&ctx.1, &id, opt_str(args, "name"), opt_str(args, "description")))
                        .map_err(e)?;
                    remember(v, format!("Edit dataset {}", d.name), Some(back));
                    changed(v, serde_json::to_value(d).unwrap_or(Value::Null))
                },
            )
            .hidden()
            .needs_project()
            .requires(Permission::Organise)
            .describe("Rename a dataset or change its description."),
        );
        r.add(
            Command::with_args(
                "project.delete-dataset",
                "Delete dataset",
                Menu::File,
                obj(json!({"dataset": {"type": "string"}}), &["dataset"]),
                |v, args| {
                    let ctx = project(v)?;
                    let id = dataset(&ctx, &args["dataset"])?;
                    let label = format!("Delete dataset {}", dataset_name(&ctx, &id));
                    block_on(ctx.0.delete_dataset(&ctx.1, &id)).map_err(e)?;
                    delete(v, &ctx, label, &Thing::Dataset(id.clone()));
                    changed(v, json!({ "deleted": id }))
                },
            )
            .hidden()
            .needs_project()
            .requires(Permission::Organise)
            .describe("Delete a dataset. Its slides stay in the project, in their other datasets or Unsorted. It goes to the project trash (project.restore puts it back)."),
        );
        r.add(
            Command::with_args(
                "project.link",
                "Add to dataset",
                Menu::File,
                obj(
                    json!({"dataset": {"type": "string"}, "slides": slides_schema()}),
                    &["dataset"],
                ),
                |v, args| {
                    let ctx = project(v)?;
                    let id = dataset(&ctx, &args["dataset"])?;
                    let ids = slides(v, &ctx, args)?;
                    let name = dataset_name(&ctx, &id);
                    let n = track(
                        v,
                        &ctx,
                        &ids,
                        |s| format!("Add {} to {name}", these(s)),
                        || block_on(ctx.0.link_slides(&ctx.1, &id, &ids)),
                    )?;
                    changed(v, json!({ "linked": n }))
                },
            )
            .hidden()
            .needs_project()
            .requires(Permission::Organise)
            .describe("Put slides in a dataset as well as any they are already in."),
        );
        r.add(
            Command::with_args(
                "project.unlink",
                "Remove from dataset",
                Menu::File,
                obj(
                    json!({"dataset": {"type": "string"}, "slides": slides_schema()}),
                    &["dataset"],
                ),
                |v, args| {
                    let ctx = project(v)?;
                    let id = dataset(&ctx, &args["dataset"])?;
                    let ids = slides(v, &ctx, args)?;
                    let name = dataset_name(&ctx, &id);
                    let n = track(
                        v,
                        &ctx,
                        &ids,
                        |s| format!("Take {} out of {name}", these(s)),
                        || block_on(ctx.0.unlink_slides(&ctx.1, &id, &ids)),
                    )?;
                    changed(v, json!({ "unlinked": n }))
                },
            )
            .hidden()
            .needs_project()
            .requires(Permission::Organise)
            .describe("Take slides out of a dataset; they stay in the project."),
        );
        r.add(
            Command::with_args(
                "project.move",
                "Move to dataset",
                Menu::File,
                obj(
                    json!({"dataset": {"type": "string", "description": "Target dataset"}, "from": {"type": "string", "description": "Dataset to take them out of; by default every other one"}, "slides": slides_schema()}),
                    &["dataset"],
                ),
                |v, args| {
                    let ctx = project(v)?;
                    let to = dataset(&ctx, &args["dataset"])?;
                    let ids = slides(v, &ctx, args)?;
                    let from: Vec<String> = if args["from"].is_null() {
                        block_on(ctx.0.list_datasets(&ctx.1))
                            .map_err(e)?
                            .into_iter()
                            .map(|d| d.id)
                            .filter(|d| d != &to)
                            .collect()
                    } else {
                        vec![dataset(&ctx, &args["from"])?]
                    };
                    let name = dataset_name(&ctx, &to);
                    track(
                        v,
                        &ctx,
                        &ids,
                        |s| format!("Move {} to {name}", these(s)),
                        || {
                            block_on(ctx.0.link_slides(&ctx.1, &to, &ids))?;
                            for f in &from {
                                block_on(ctx.0.unlink_slides(&ctx.1, f, &ids))?;
                            }
                            Ok(())
                        },
                    )?;
                    changed(v, json!({ "moved": ids.len() }))
                },
            )
            .hidden()
            .needs_project()
            .requires(Permission::Organise)
            .describe("Move slides into a dataset, out of the one named in from (or out of every other)."),
        );

        // ---- Tags ----
        r.add(
            Command::with_args(
                "project.tags",
                "Tags",
                Menu::File,
                json!({"type": "object"}),
                |v, _| {
                    let (store, p) = project(v)?;
                    Ok(
                        serde_json::to_value(block_on(store.list_tags(&p)).map_err(e)?)
                            .unwrap_or(Value::Null),
                    )
                },
            )
            .read_only()
            .hidden()
            .needs_project()
            .describe("The project's tags with slide counts."),
        );
        r.add(
            Command::with_args(
                "project.tag",
                "Tag slides",
                Menu::File,
                obj(
                    json!({
                        "slides": slides_schema(),
                        "add": {"type": "array", "items": {"type": "string"}},
                        "remove": {"type": "array", "items": {"type": "string"}}
                    }),
                    &[],
                ),
                |v, args| {
                    let ctx = project(v)?;
                    let ids = slides(v, &ctx, args)?;
                    let (add, remove) = (str_list(&args["add"]), str_list(&args["remove"]));
                    if add.is_empty() && remove.is_empty() {
                        return Err("give tags to add or remove".into());
                    }
                    let label = match (&add[..], &remove[..]) {
                        ([t], []) => format!("Add tag {t}"),
                        ([], [t]) => format!("Remove tag {t}"),
                        _ => "Change tags".to_owned(),
                    };
                    track(
                        v,
                        &ctx,
                        &ids,
                        |_| label,
                        || block_on(ctx.0.tag_slides(&ctx.1, &ids, &add, &remove)),
                    )?;
                    changed(v, json!({ "slides": ids.len() }))
                },
            )
            .hidden()
            .needs_project()
            .requires(Permission::Annotate)
            .describe(
                "Add and remove tags (by name) on slides; new tag names are created project-wide.",
            ),
        );
        r.add(
            Command::with_args(
                "project.update-tag",
                "Edit tag",
                Menu::File,
                obj(
                    json!({"tag": {"type": "string"}, "name": {"type": "string"}, "description": {"type": "string"}, "colour": {"type": ["string", "null"], "description": "RRGGBB"}}),
                    &["tag"],
                ),
                |v, args| {
                    let (store, p) = project(v)?;
                    let tag = opt_str(args, "tag").ok_or("a tag is required")?;
                    let colour = args.get("colour").map(|c| c.as_str().map(|s| s.trim_start_matches('#').to_owned()));
                    let edit = ProjectEdit::Tag {
                        name: tag.clone(),
                        to: opt_str(args, "name"),
                        description: opt_str(args, "description"),
                        colour: colour.clone(),
                    };
                    let back = block_on(edit.now(store.as_ref(), &p)).map_err(e)?;
                    let t = block_on(store.update_tag(&p, &tag, opt_str(args, "name"), opt_str(args, "description"), colour))
                        .map_err(e)?;
                    remember(v, format!("Edit tag {}", t.name), Some(back));
                    changed(v, serde_json::to_value(t).unwrap_or(Value::Null))
                },
            )
            .hidden()
            .needs_project()
            .requires(Permission::Organise)
            .describe("Rename a tag or change its description or colour (created if missing)."),
        );
        r.add(
            Command::with_args(
                "project.delete-tag",
                "Delete tag",
                Menu::File,
                obj(json!({"tag": {"type": "string"}}), &["tag"]),
                |v, args| {
                    let ctx = project(v)?;
                    let tag = opt_str(args, "tag").ok_or("a tag is required")?;
                    block_on(ctx.0.delete_tag(&ctx.1, &tag)).map_err(e)?;
                    delete(
                        v,
                        &ctx,
                        format!("Delete tag {tag}"),
                        &Thing::Tag(tag.clone()),
                    );
                    changed(v, json!({ "deleted": tag }))
                },
            )
            .hidden()
            .needs_project()
            .requires(Permission::Organise)
            .describe("Delete a tag from the project and every slide."),
        );

        // ---- Key-value metadata ----
        r.add(
            Command::with_args(
                "project.set-metadata",
                "Set metadata",
                Menu::File,
                obj(
                    json!({
                        "slides": slides_schema(),
                        "pairs": {"description": "{\"key\": \"value\"} or [[key, value], ...]"},
                        "source": {"type": "string", "description": "Defaults to user"}
                    }),
                    &["pairs"],
                ),
                |v, args| {
                    let ctx = project(v)?;
                    let ids = slides(v, &ctx, args)?;
                    let pairs: Vec<(String, String)> = match &args["pairs"] {
                        Value::Object(m) => m
                            .iter()
                            .map(|(k, v)| (k.clone(), v.as_str().map_or_else(|| v.to_string(), str::to_owned)))
                            .collect(),
                        Value::Array(a) => a
                            .iter()
                            .filter_map(|p| {
                                let k = p.get(0)?.as_str()?.to_owned();
                                let v = p.get(1)?;
                                Some((k, v.as_str().map_or_else(|| v.to_string(), str::to_owned)))
                            })
                            .collect(),
                        _ => return Err("pairs is an object or a list of [key, value]".into()),
                    };
                    let source = opt_str(args, "source").unwrap_or_else(|| SOURCE_USER.into());
                    if patina_core::mapping_draft::reserved(&source) {
                        return Err("clean channel names are set with channels.clean-names and mapping.draft".into());
                    }
                    let label = match &pairs[..] {
                        [(k, _)] => format!("Set {k}"),
                        _ => "Set values".to_owned(),
                    };
                    track(
                        v,
                        &ctx,
                        &ids,
                        |_| label,
                        || block_on(ctx.0.set_metadata(&ctx.1, &ids, &source, &pairs)),
                    )?;
                    changed(v, json!({ "slides": ids.len(), "pairs": pairs.len() }))
                },
            )
            .hidden()
            .needs_project()
            .requires(Permission::Annotate)
            .describe("Set key-value pairs on slides (one value per key per source; source defaults to user)."),
        );
        r.add(
            Command::with_args(
                "project.remove-metadata",
                "Remove metadata",
                Menu::File,
                obj(
                    json!({"slides": slides_schema(), "keys": {"type": "array", "items": {"type": "string"}}, "source": {"type": "string", "description": "Only from this source; by default every source"}}),
                    &["keys"],
                ),
                |v, args| {
                    let ctx = project(v)?;
                    let ids = slides(v, &ctx, args)?;
                    let keys = str_list(&args["keys"]);
                    let source = opt_str(args, "source");
                    if keys.iter().any(|k| patina_core::mapping_draft::reserved_key(k)) {
                        return Err("clean channel names are taken off with channels.clean-names".into());
                    }
                    let label = match &keys[..] {
                        [k] => format!("Remove {k}"),
                        _ => "Remove values".to_owned(),
                    };
                    let n = track(
                        v,
                        &ctx,
                        &ids,
                        |_| label,
                        || block_on(ctx.0.remove_metadata(&ctx.1, &ids, source.as_deref(), &keys)),
                    )?;
                    changed(v, json!({ "removed": n }))
                },
            )
            .hidden()
            .needs_project()
            .requires(Permission::Annotate)
            .describe("Remove keys from slides."),
        );

        // ---- Display settings ----
        r.add(
            Command::with_args(
                "project.copy-display",
                "Copy display settings",
                Menu::View,
                obj(json!({"slide": {"type": "string", "description": "Copy a saved slide's settings instead of the open slide's"}}), &[]),
                |v, args| {
                    let ctx = project(v)?;
                    let d = display_of(v, &ctx, args["slide"].as_str())?;
                    let out = serde_json::to_value(&d).unwrap_or(Value::Null);
                    v.set_display_clipboard(Some(d));
                    Ok(out)
                },
            )
            .shortcut(cmd_shift, Key::C)
            .needs_project()
            .describe("Copy the open slide's brightness, contrast, gamma and channel colours and ranges."),
        );
        r.add(
            Command::with_args(
                "project.paste-display",
                "Paste display settings",
                Menu::View,
                obj(
                    json!({"slides": slides_schema(), "dataset": {"type": "string", "description": "Apply to every slide in this dataset"}}),
                    &[],
                ),
                |v, args| {
                    let ctx = project(v)?;
                    let d = v.display_clipboard().ok_or("copy display settings first")?;
                    let ids = if args["dataset"].is_null() {
                        slides(v, &ctx, args)?
                    } else {
                        let id = dataset(&ctx, &args["dataset"])?;
                        block_on(ctx.0.query_slides(
                            &ctx.1,
                            &SlideQuery {
                                filter: patina_core::SlideFilter {
                                    scope: patina_core::Scope::Dataset(id),
                                    ..Default::default()
                                },
                                ..Default::default()
                            },
                        ))
                        .map_err(e)?
                        .into_iter()
                        .map(|s| s.id)
                        .collect()
                    };
                    save_displays(v, &ctx, "Paste display settings", &ids, Some(&d))?;
                    changed(v, json!({ "slides": ids.len() }))
                },
            )
            .shortcut(cmd_shift, Key::V)
            .needs_project()
            .requires(Permission::Organise)
            .describe("Apply copied display settings to slides, or to every slide in a dataset. Channel settings apply to slides with the same number of channels."),
        );
        r.add(
            Command::with_args(
                "project.reset-display",
                "Reset saved display settings",
                Menu::View,
                obj(json!({"slides": slides_schema()}), &[]),
                |v, args| {
                    let ctx = project(v)?;
                    let ids = slides(v, &ctx, args)?;
                    save_displays(v, &ctx, "Reset display settings", &ids, None)?;
                    changed(v, json!({ "slides": ids.len() }))
                },
            )
            .needs_project()
            .requires(Permission::Organise)
            .describe("Go back to default display settings on slides."),
        );
        let _ = cmd;
    }
}
