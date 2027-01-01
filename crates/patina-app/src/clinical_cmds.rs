//! Commands for patient and sample data ([`patina_core::clinical`]): import
//! a table from a file or from the study that published it, map its columns
//! to the shared fields, and find patients.

use patina_api::undo::ProjectEdit;
use patina_api::{Command, Extension, Menu, Registry, Value, Viewer, json};
use patina_core::Action as Permission;
use patina_core::clinical::{self, Column, Patient, Place, Table};
use patina_core::clinical_stats::{self, Ask, Who};
use patina_core::measured::{self, Measures};
use patina_core::project::KvCondition;
#[cfg(not(target_arch = "wasm32"))]
use patina_core::project::{Slide, SlideQuery};
#[cfg(not(target_arch = "wasm32"))]
use patina_core::slide_cells::{self, Report, Work};
#[cfg(not(target_arch = "wasm32"))]
use patina_core::spatial::groups::Model;

use crate::loader::block_on;
use crate::project_cmds::{Ctx, changed, e, obj, opt_str, project, remember};

pub struct ClinicalCommands;

/// Patients in one answer, unless more are asked for.
const PATIENTS: usize = 50;

fn tables(ctx: &Ctx) -> Result<Vec<Table>, String> {
    block_on(ctx.0.list_clinical(&ctx.1)).map_err(e)
}

/// A table by id or name.
fn table(ctx: &Ctx, args: &Value) -> Result<Table, String> {
    let want = opt_str(args, "table").ok_or("table is required: an id from clinical.tables")?;
    tables(ctx)?
        .into_iter()
        .find(|t| t.id == want || t.name == want)
        .ok_or_else(|| format!("no patient data {want} in the project"))
}

/// Everything about a table but its rows.
fn about(t: &Table) -> Value {
    let mut out = serde_json::to_value(t).unwrap_or_default();
    out["rows"] = t.rows.len().into();
    out
}

fn columns_schema() -> Value {
    let fields: Vec<&str> = clinical::fields().iter().map(|f| f.id.as_str()).collect();
    json!({
        "type": "array",
        "description": "Which columns give a shared field. Fields and their values are in clinical.fields. Check each against the study's own description of its columns: a wrong mapping makes studies look comparable when they are not",
        "items": {"type": "object", "required": ["source", "field"], "properties": {
            "source": {"type": "string", "description": "The column, exactly as the table names it"},
            "field": {"type": "string", "enum": fields},
            "detail": {"type": "string", "description": "What has to be known to compare it: pathologic, at diagnosis, the grading system"},
            "values": {"type": "object", "description": "Published values and the field's value each stands for, such as {\"1\": \"male\"}. An empty text means not stated; * is every value not named", "additionalProperties": {"type": "string"}},
            "scale": {"type": "number", "description": "What to multiply a number by to get the field's unit: 30.4375 for months to days"}
        }}
    })
}

fn columns(args: &Value) -> Result<Option<Vec<Column>>, String> {
    match &args["columns"] {
        Value::Null => Ok(None),
        c => serde_json::from_value(c.clone())
            .map(Some)
            .map_err(|err| format!("bad columns: {err}")),
    }
}

/// Store tables, with one step of undo for all of them.
fn store(v: &mut dyn Viewer, ctx: &Ctx, label: String, new: &[Table]) -> Result<(), String> {
    let old = tables(ctx)?;
    let mut back = Vec::new();
    let mut failed = None;
    for t in new {
        if let Err(err) = block_on(ctx.0.save_clinical(&ctx.1, t)) {
            failed = Some(e(err));
            break;
        }
        back.push((t.id.clone(), old.iter().find(|o| o.id == t.id).cloned()));
    }
    if !back.is_empty() {
        remember(v, label, Some(ProjectEdit::Clinical(back)));
    }
    failed.map_or(Ok(()), Err)
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) use import::missing;

#[cfg(not(target_arch = "wasm32"))]
mod import {
    use patina_catalog::clinical as published;
    use patina_core::clinical::{Origin, Reach};
    use patina_core::clinical_import::{Wish, published_for};

    use super::*;
    use crate::project_cmds::str_list;

    const TOOLS: published::Tools = published::Tools {
        add_published: "clinical_add_published",
        import: "clinical_import",
    };

    fn slides(ctx: &Ctx) -> Result<Vec<Slide>, String> {
        block_on(ctx.0.query_slides(&ctx.1, &SlideQuery::default())).map_err(e)
    }

    /// The studies of the project that have no patient data, and what an
    /// agent could do about each.
    pub(crate) fn missing(ctx: &Ctx) -> Result<Vec<Value>, String> {
        let entries = patina_catalog::builtin();
        Ok(published::missing(
            &slides(ctx)?,
            &tables(ctx)?,
            &entries,
            &TOOLS,
        ))
    }

    pub fn file(v: &mut dyn Viewer, args: &Value) -> Result<Value, String> {
        let Some(path) = opt_str(args, "path") else {
            if !v.by_person() {
                return Err("path is required: the file with the table".into());
            }
            v.request_project_dialog("import-clinical");
            return Ok(Value::Null);
        };
        let keep = str_list(&args["keep"]);
        if !keep.is_empty() && !v.by_person() {
            return Err("only a person may import columns that can identify a patient: they tick them in File > Import patient data".into());
        }
        let ctx = project(v)?;
        let bytes = std::fs::read(&path).map_err(|err| format!("{path}: {err}"))?;
        let sheet = opt_str(args, "sheet").unwrap_or_default();
        let csv = published::read(&bytes, &sheet).map_err(|err| format!("{path}: {err}"))?;
        let file = std::path::Path::new(&path)
            .file_name()
            .map_or_else(|| path.clone(), |n| n.to_string_lossy().into_owned());
        let wish = Wish {
            patient: opt_str(args, "patient"),
            sample: opt_str(args, "sample"),
            columns: columns(args)?,
            keep,
            reach: Reach {
                catalog: str_list(&args["study"]),
            },
            published: false,
        };
        let text = |k: &str| opt_str(args, k).unwrap_or_default();
        let origin = Origin {
            from: file.clone(),
            page: text("page"),
            licence: text("licence"),
            citation: text("citation"),
        };
        let id = format!("file:{file}");
        let name = opt_str(args, "name").unwrap_or(file);
        let (out, t) = published::import(
            &csv,
            &slides(&ctx)?,
            &tables(&ctx)?,
            (&id, &name),
            wish,
            origin,
        )?;
        if args["dry_run"] == true {
            return Ok(out);
        }
        let t = t.ok_or("no patient of this project is in the table; nothing was imported")?;
        store(v, &ctx, format!("Import {name}"), &[t])?;
        changed(v, out)
    }

    pub fn published(v: &mut dyn Viewer, args: &Value) -> Result<Value, String> {
        let ctx = project(v)?;
        let slides = slides(&ctx)?;
        let dry = args["dry_run"] == true;
        // A slide opened from the catalog is by itself in the library, which
        // doesn't know its case or its study: a project does.
        let library = ctx.1 == crate::project::LIBRARY_ID;
        let known = !published_for(&slides).is_empty();
        if !dry && v.by_person() && args.get("tables").is_none() && (known || library) {
            v.request_project_dialog("published-clinical");
            return Ok(Value::Null);
        }
        if library && !known {
            return Err("patient data is kept in a project, and none is open: make one with project.new, add the slides with catalog.add-to-project, then call this again. A slide that is open over a project joins it with catalog.add-open".into());
        }
        let (out, new) = published::add_published(&slides, &str_list(&args["tables"]))?;
        if dry {
            return Ok(json!({ "tables": out }));
        }
        if new.is_empty() {
            let why = out.iter().find_map(|o| o["error"].as_str());
            return Err(why.unwrap_or("nothing was added").to_owned());
        }
        store(v, &ctx, "Add published patient data".into(), &new)?;
        if v.by_person() {
            v.notify("Published patient data added. It is under Patients in the project.".into());
        }
        changed(v, json!({ "tables": out }))
    }
}

fn map(v: &mut dyn Viewer, args: &Value) -> Result<Value, String> {
    let ctx = project(v)?;
    let mut t = table(&ctx, args)?;
    t.columns = columns(args)?.ok_or("columns is required")?;
    t.check()?;
    store(
        v,
        &ctx,
        format!("Map the columns of {}", t.name),
        &[t.clone()],
    )?;
    changed(v, about(&t))
}

/// The open project's patients or, in the library and with `all`, those of
/// every project beside it, with which these are.
/// with the measured numbers that `measures`, the filters and `also` ask for.
fn people(
    ctx: &Ctx,
    args: &Value,
    (measures, who, also): (&Measures, &Who, &[&str]),
) -> Result<(Vec<Patient>, Option<Vec<Place>>), String> {
    let (mut people, read) = if args["all"] == true || ctx.1 == crate::project::LIBRARY_ID {
        let (people, read) = block_on(ctx.0.patients_across()).map_err(e)?;
        (people, Some(read))
    } else {
        (block_on(ctx.0.list_patients(&ctx.1)).map_err(e)?, None)
    };
    let filters = who.filters.iter().map(|f| f.field.as_str());
    let asked = filters
        .chain(also.iter().copied())
        .any(measured::is_measured);
    if asked || !measures.measured.is_empty() {
        let mut from = Vec::new();
        match &read {
            None => from = block_on(ctx.0.tables_by_patient(&ctx.1)).map_err(e)?,
            Some(places) => {
                for at in places {
                    let id = at.id.as_str().into();
                    from.extend(block_on(ctx.0.tables_by_patient(&id)).map_err(e)?);
                }
            }
        }
        measured::attach(&mut people, &from, measures, who, also);
    }
    Ok((people, read))
}

/// The patients of the project's tables who have no image, or of those of the
/// projects that were read.
fn imageless(
    ctx: &Ctx,
    read: Option<&[Place]>,
    text: &str,
) -> Result<Option<clinical_stats::Imageless>, String> {
    let ids: Vec<patina_core::project::ProjectId> = match read {
        None => vec![ctx.1.clone()],
        Some(places) => places.iter().map(|p| p.id.as_str().into()).collect(),
    };
    let mut out: Option<clinical_stats::Imageless> = None;
    for id in ids {
        let tables = block_on(ctx.0.list_clinical(&id)).map_err(e)?;
        if tables.is_empty() {
            continue;
        }
        let images = block_on(ctx.0.images(&id)).map_err(e)?;
        out = match (out, clinical_stats::imageless(&tables, &images, text)) {
            (Some(a), Some(b)) => Some(a.and(b)),
            (a, b) => a.or(b),
        };
    }
    Ok(out)
}

fn measures(args: &Value) -> Result<Measures, String> {
    let get = |k: &str, or: Value| args.get(k).cloned().unwrap_or(or);
    serde_json::from_value(json!({
        "measured": get("measured", json!([])),
        "checked": get("checked", json!(false)),
    }))
    .map_err(|err| format!("bad measured: {err}"))
}

fn measured_schema() -> Value {
    json!({"type": "array", "items": {"type": "string"}, "description": "Numbers that Patina measured on the scans and slides, such as an organ's volume: measured:<table id>/<column>, for a table with measured in clinical.tables and a column of its units. There is one for each scan or slide, with who outlined it and whether a person checked that: never pick one or take a mean without saying so"})
}

fn checked_schema() -> Value {
    json!({"type": "boolean", "description": "Only measured numbers whose outline a person checked"})
}

fn all_schema() -> Value {
    json!({"type": "boolean", "description": "The patients of every project in the same library or on the same server, not of the open one alone. A public study's patient is counted once, and projects says which projects were read"})
}

/// Whom the arguments `filters` and `text` ask about.
fn who(args: &Value) -> Result<Who, String> {
    let who: Who = serde_json::from_value(json!({
        "filters": args.get("filters").cloned().unwrap_or_else(|| json!([])),
        "text": opt_str(args, "text").unwrap_or_default(),
    }))
    .map_err(|err| format!("bad filters: {err}"))?;
    who.check()?;
    Ok(who)
}

fn filters_schema() -> Value {
    json!({
        "type": "array",
        "description": "All must hold. Everything in one filter is an alternative",
        "items": {"type": "object", "required": ["field"], "properties": {
            "field": {"type": "string", "description": "A field's id, from clinical.fields; study: the catalog dataset the images come from, own for none; or a measured number, measured:<table id>/<column>"},
            "any": {"type": "array", "items": {"type": "string"}, "description": "Values, by the field's own ids. Stage III takes IIIA too"},
            "from": {"type": "number", "description": "From this number"},
            "to": {"type": "number", "description": "Below this number"},
            "missing": {"type": "boolean", "description": "Patients with no value that can be compared"}
        }}
    })
}

fn summary(v: &mut dyn Viewer, args: &Value) -> Result<Value, String> {
    let ctx = project(v)?;
    let who = who(args)?;
    let text = |k| opt_str(args, k).unwrap_or_default();
    let ask = Ask {
        by: text("by"),
        x: text("x"),
        y: text("y"),
        measures: measures(args)?,
    };
    ask.check()?;
    let also = [&*ask.by, &*ask.x, &*ask.y];
    let (all, read) = people(&ctx, args, (&ask.measures, &who, &also))?;
    let mut sum = clinical_stats::summary(&all, &who, &ask);
    sum.imageless = imageless(&ctx, read.as_deref(), &who.text)?;
    let mut out = serde_json::to_value(sum).map_err(|err| err.to_string())?;
    if let Some(read) = read {
        out["projects"] = json!(read);
    }
    Ok(out)
}

/// The patients that the arguments ask for, in order, out of how many.
struct Found {
    of: usize,
    found: Vec<Patient>,
    read: Option<Vec<Place>>,
    /// For the saved table.
    #[cfg(not(target_arch = "wasm32"))]
    measures: Measures,
}

fn find(ctx: &Ctx, args: &Value) -> Result<Found, String> {
    let conditions: Vec<KvCondition> = match &args["where"] {
        Value::Null => Vec::new(),
        w => serde_json::from_value(w.clone()).map_err(|err| format!("bad where: {err}"))?,
    };
    clinical::check_conditions(&conditions)?;
    let who = who(args)?;
    let sort = opt_str(args, "sort").unwrap_or_default();
    if !sort.is_empty() && clinical_stats::field(&sort).is_none() {
        return Err(format!("there is no shared field {sort}"));
    }
    let measures = measures(args)?;
    let (all, read) = people(ctx, args, (&measures, &who, &[&sort]))?;
    let of = all.len();
    let all = clinical_stats::find(all, &who, &sort, args["down"] == true);
    Ok(Found {
        of,
        found: all.into_iter().filter(|p| p.matches(&conditions)).collect(),
        read,
        #[cfg(not(target_arch = "wasm32"))]
        measures,
    })
}

/// Write the patients to a file.
#[cfg(not(target_arch = "wasm32"))]
fn export(v: &mut dyn Viewer, args: &Value) -> Result<Value, String> {
    let ctx = project(v)?;
    let Some(path) = opt_str(args, "path") else {
        if !v.by_person() {
            return Err("path is required: the new CSV file".into());
        }
        v.request_project_dialog("export-clinical");
        return Ok(Value::Null);
    };
    let f = find(&ctx, args)?;
    let text = measured::csv(&f.found, &f.measures);
    // Spreadsheets read a file as UTF-8 only with the mark in front.
    std::fs::write(&path, format!("\u{feff}{text}")).map_err(|err| format!("{path}: {err}"))?;
    Ok(json!({ "path": path, "patients": f.found.len(), "rows": text.lines().count() - 1 }))
}

/// Store what was counted, with one step of undo.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn keep_cells(v: &mut dyn Viewer, work: Work) -> Result<Report, String> {
    let ctx = project(v)?;
    let (t, report) = work.table(&tables(&ctx)?)?;
    store(v, &ctx, "Count cells".into(), &[t])?;
    v.project_changed();
    Ok(report)
}

/// The groups by neighbourhood that the project's slides were put in.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn group_models(p: &crate::project::Session) -> Vec<Model> {
    let tables = block_on(p.store.list_clinical(&p.id)).unwrap_or_default();
    slide_cells::models(&tables)
}

/// Count the cells of slides into the patient data.
#[cfg(not(target_arch = "wasm32"))]
fn count_cells(v: &mut dyn Viewer, args: &Value) -> Result<Value, String> {
    let ctx = project(v)?;
    let asked = args.as_object().is_some_and(|a| !a.is_empty());
    if v.by_person() && !asked {
        v.request_project_dialog("count-cells");
        return Ok(Value::Null);
    }
    // The open slide's last cells and outlines count too.
    v.save_open_annotations();
    let mut slides = block_on(ctx.0.query_slides(&ctx.1, &SlideQuery::default())).map_err(e)?;
    let ids = crate::project_cmds::str_list(&args["slides"]);
    if !ids.is_empty() {
        slides.retain(|s| ids.contains(&s.id));
        if slides.len() < ids.len() {
            return Err("some of these slides are not in the project".into());
        }
    }
    let within = opt_str(args, "within").unwrap_or_default();
    let groups = match &args["groups"] {
        Value::Null => None,
        g => Some(crate::spatial::group_settings(g)?),
    };
    let read = |s: &Slide| crate::slide_cells_ui::read(ctx.0.as_ref(), &ctx.1, s);
    let distances = match &args["distances"] {
        Value::Null => None,
        d => Some(crate::spatial::settings(d)?),
    };
    let step = |_: &Slide| Ok(());
    let what = slide_cells::What::of(&within, distances, groups)?;
    let work = slide_cells::run(&slides, &what, read, step)?;
    let report = keep_cells(v, work)?;
    serde_json::to_value(report).map_err(|err| err.to_string())
}

fn patients(v: &mut dyn Viewer, args: &Value) -> Result<Value, String> {
    let ctx = project(v)?;
    let who = who(args)?;
    let Found {
        of, found, read, ..
    } = find(&ctx, args)?;
    let n = |k: &str, or: usize| {
        args[k]
            .as_u64()
            .map_or(or, |n| usize::try_from(n).unwrap_or(usize::MAX))
    };
    let shown: Vec<_> = found
        .iter()
        .skip(n("offset", 0))
        .take(n("limit", PATIENTS))
        .collect();
    let mut out = json!({ "patients": of, "found": found.len(), "shown": shown });
    if !who.filters.is_empty() {
        out["fitting"] = clinical_stats::fitting(&shown, &who);
    }
    if let Some(none) = imageless(&ctx, read.as_deref(), &who.text)? {
        out["imageless"] = json!(none);
    }
    if let Some(read) = read {
        out["projects"] = json!(read);
    }
    Ok(out)
}

impl Extension for ClinicalCommands {
    fn name(&self) -> &'static str {
        "clinical"
    }

    fn register(&self, r: &mut Registry) {
        #[cfg(not(target_arch = "wasm32"))]
        r.add(
            Command::with_args(
                "clinical.import",
                "Import patient data…",
                Menu::File,
                obj(
                    json!({
                        "path": {"type": "string", "description": "A table with one row for each patient or sample: CSV, TSV, a cBioPortal clinical file or an .xlsx workbook"},
                        "sheet": {"type": "string", "description": "The sheet of a workbook (default: the first)"},
                        "patient": {"type": "string", "description": "The column that names the patient; by default the one with the most cases of this project"},
                        "sample": {"type": "string", "description": "The column that names the sample, in a table of samples"},
                        "study": {"type": "array", "items": {"type": "string"}, "description": "Catalog dataset ids: the table is only about slides loaded from these"},
                        "columns": columns_schema(),
                        "keep": {"type": "array", "items": {"type": "string"}, "description": "Columns that may identify a patient, to import all the same. Only a person can ask for this"},
                        "name": {"type": "string", "description": "What to call the table (default: the file's name)"},
                        "page": {"type": "string", "description": "The web page a published table comes from"},
                        "licence": {"type": "string", "description": "The licence of the table itself, as its page states it"},
                        "citation": {"type": "string", "description": "The paper or dataset to cite for it"},
                        "dry_run": {"type": "boolean", "description": "Only report what would be imported, with suggested columns"}
                    }),
                    &[],
                ),
                import::file,
            )
            .needs_project()
            .requires(Permission::Organise)
            .describe("Import a table of patients or samples from a file, joined to slides by their Case value. Every column is kept as published, except those that look as if they identify a person (names, dates, record numbers), which are left out. Call it with dry_run first: suggested lists columns that could give a shared field, how many values fit and which do not. Show the person what you would map, then pass the agreed ones as columns; none are mapped otherwise. The same file again replaces the table and keeps its mapping."),
        );
        #[cfg(not(target_arch = "wasm32"))]
        r.add(
            Command::with_args(
                "clinical.add-published",
                "Add published patient data…",
                Menu::File,
                obj(
                    json!({
                        "tables": {"type": "array", "items": {"type": "string"}, "description": "Table ids from a dry run (default: all there are for this project)"},
                        "dry_run": {"type": "boolean", "description": "Only report which tables there are and what each would add"}
                    }),
                    &[],
                ),
                import::published,
            )
            .needs_project()
            .requires(Permission::Organise)
            .describe("Add the patient and sample tables that the studies of this project's catalog slides published, read from the publisher now (it takes a few seconds). Their columns are already mapped to the shared fields. Each comes with its licence, citation and notes on what cannot be compared; tell the person about them. Adding one again reads it anew. Patina knows such tables for TCGA and a few other studies."),
        );
        r.add(
            Command::with_args(
                "clinical.tables",
                "Patient data tables",
                Menu::File,
                json!({"type": "object"}),
                |v, _| {
                    let ctx = project(v)?;
                    let all = block_on(ctx.0.tables_by_patient(&ctx.1)).map_err(e)?;
                    Ok(all.iter().map(about).collect())
                },
            )
            .read_only()
            .hidden()
            .needs_project()
            .describe("The project's tables of patients and samples: where each comes from, its licence, how many rows, every column, and which columns give a shared field."),
        );
        r.add(
            Command::with_args(
                "clinical.patients",
                "Find patients",
                Menu::File,
                obj(
                    json!({
                        "all": all_schema(),
                        "where": {"type": "array", "description": "Conditions on shared fields; all must hold. A patient whose value is not stated, or cannot be compared, passes none", "items": {"type": "object", "required": ["key", "op"], "properties": {
                            "key": {"type": "string", "description": "A field's id, from clinical.fields"},
                            "op": {"type": "string", "enum": ["=", "!=", "<", "<=", ">", ">=", "contains", "exists"]},
                            "value": {"type": "string"}
                        }}},
                        "filters": filters_schema(),
                        "text": {"type": "string", "description": "Part of a patient's name"},
                        "measured": measured_schema(),
                        "checked": checked_schema(),
                        "sort": {"type": "string", "description": "A field's id or measured number to sort by (default: the patients' names)"},
                        "down": {"type": "boolean", "description": "Largest or last first"},
                        "limit": {"type": "integer", "minimum": 1, "description": "Default 50"},
                        "offset": {"type": "integer", "minimum": 0}
                    }),
                    &[],
                ),
                patients,
            )
            .read_only()
            .hidden()
            .needs_project()
            .describe("The project's patients with their slides, scans, samples and shared values, for all studies in it. Each value has the published words beside the comparable one, and detail says what to know before comparing (pathologic or clinical, the grading system). A value of null was published but does not fit the field. With filters, fitting has for each patient shown the ids of the slides that fit: a patient's samples can differ, so use those and not all of their slides. imageless names the patients of the tables that no slide or scan is of: they are in no number here. A measured number with changed was counted before the slide's cells last changed: count them again (clinical.count-cells) before you report it."),
        );
        #[cfg(not(target_arch = "wasm32"))]
        r.add(
            Command::with_args(
                "clinical.count-cells",
                "Count cells on slides…",
                Menu::File,
                obj(
                    json!({
                        "within": {"type": "string", "description": "Count only inside the outlines of this annotation class, exactly as it is on the slides, such as Tumor"},
                        "distances": {"type": "object", "properties": patina_core::spatial::schema(), "description": "In place of counting, measure how the cells are arranged on each slide, with the settings of spatial.measure: two classes, a border, or both. Its own table for each set of settings"},
                        "groups": {"type": "object", "properties": patina_core::spatial::groups::schema(), "description": "In place of counting, put the cells in groups by who their neighbours are, as spatial.group does, and give the share of each group on each slide. The groups are learned on all the slides together, each slide counting the same, and come back as groups in the answer: give them to spatial.group as like to see them on a slide. With like, those groups are found again"},
                        "slides": {"type": "array", "items": {"type": "string"}, "description": "Slide ids (default: every slide of the project)"}
                    }),
                    &[],
                ),
                count_cells,
            )
            .hidden()
            .needs_project()
            .requires(Permission::Organise)
            .describe("Put the cells already detected on the project's slides into its patient data, a row for each slide, to compare between patients: how many, the share of each class and of each positive marker, and cells per mm² where the area searched is known. Counts all cells of a slide or, with within, only those inside the outlines of one annotation class: give it to compare densities, because a whole slide has bare glass on it. The answer names the table, the slides left out and those without a density, and why: tell the person about both. Then clinical.tables lists the numbers under measured. Nobody has checked the cells of a model: say so. Counting again replaces the slides' earlier numbers. You can undo it."),
        );
        #[cfg(not(target_arch = "wasm32"))]
        r.add(
            Command::with_args(
                "clinical.export",
                "Save patients as a table…",
                Menu::File,
                obj(
                    json!({
                        "path": {"type": "string", "description": "The new CSV file"},
                        "all": all_schema(),
                        "filters": filters_schema(),
                        "text": {"type": "string", "description": "Part of a patient's name"},
                        "measured": measured_schema(),
                        "checked": checked_schema(),
                        "sort": {"type": "string", "description": "A field's id or measured number to sort by (default: the patients' names)"},
                        "down": {"type": "boolean", "description": "Largest or last first"}
                    }),
                    &[],
                ),
                export,
            )
            .hidden()
            .needs_project()
            .describe("Save the patients who fit as a table (CSV): a column for each shared field that anyone has a value for, with how it was stated, and for each number in measured. A row for each patient or, with measured numbers, for each scan or slide they were measured on. It holds the patients' names as the project has them, so tell the person where it is."),
        );
        r.add(
            Command::with_args(
                "clinical.summary",
                "Summarise patients",
                Menu::File,
                obj(
                    json!({
                        "all": all_schema(),
                        "filters": filters_schema(),
                        "text": {"type": "string", "description": "Part of a patient's name"},
                        "by": {"type": "string", "description": "Split survival by this field's id, or by group: the patients who fit against all others"},
                        "measured": measured_schema(),
                        "checked": checked_schema(),
                        "x": {"type": "string", "description": "With y, two number fields or measured numbers: also list each patient's values of both, once for each scan or slide that was measured"},
                        "y": {"type": "string"}
                    }),
                    &[],
                ),
                summary,
            )
            .read_only()
            .hidden()
            .needs_project()
            .describe("Count the project's patients by each shared field, and estimate how long they lived. Every count comes twice: of all patients, and of those who fit the filters; a field's own chart leaves out the filter on that field. Survival is the Kaplan-Meier estimate in days with a log-rank test, not adjusted for anything: say so when you report it. The person sees the same under the project's Summary tab (go.projects with tab summary)."),
        );
        r.add(
            Command::with_args(
                "clinical.fields",
                "Shared patient fields",
                Menu::File,
                json!({"type": "object"}),
                |_, _| Ok(serde_json::to_value(clinical::fields()).unwrap_or_default()),
            )
            .read_only()
            .hidden()
            .describe("The fields that can be compared between studies: id, what each means, its unit or its values, with NCI Thesaurus codes."),
        );
        r.add(
            Command::with_args(
                "clinical.map",
                "Map patient data columns",
                Menu::File,
                obj(
                    json!({
                        "table": {"type": "string", "description": "A table's id or name"},
                        "columns": columns_schema()
                    }),
                    &["table", "columns"],
                ),
                map,
            )
            .hidden()
            .needs_project()
            .requires(Permission::Organise)
            .describe("Set which columns of a table give a shared field, in place of those it has now. The published values do not change. Agree the mapping with the person first."),
        );
        r.add(
            Command::with_args(
                "clinical.remove",
                "Remove patient data",
                Menu::File,
                obj(
                    json!({"table": {"type": "string", "description": "A table's id or name"}}),
                    &["table"],
                ),
                |v, args| {
                    let ctx = project(v)?;
                    let t = table(&ctx, args)?;
                    block_on(ctx.0.delete_clinical(&ctx.1, &t.id)).map_err(e)?;
                    let label = format!("Remove {}", t.name);
                    let id = t.id.clone();
                    remember(
                        v,
                        label,
                        Some(ProjectEdit::Clinical(vec![(id.clone(), Some(t))])),
                    );
                    changed(v, json!({ "removed": id }))
                },
            )
            .hidden()
            .needs_project()
            .requires(Permission::Organise)
            .describe("Remove a table of patients or samples from the project. Slides stay. It can be undone until Patina is closed; after that it has to be imported again."),
        );
    }
}
