//! Commands for patient and sample data ([`patina_core::clinical`]): import
//! a table from a file or from the study that published it, map its columns
//! to the shared fields, and find patients.

use patina_api::undo::ProjectEdit;
use patina_api::{Command, Extension, Menu, Registry, Value, Viewer, json};
use patina_core::Action as Permission;
use patina_core::clinical::{self, Column, Table};
use patina_core::project::{KvCondition, SlideQuery};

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
mod import {
    use patina_core::clinical::{Origin, Reach};
    use patina_core::clinical_import::{self, Plan, Wish, published_for};
    use patina_core::project::Slide;

    use super::*;
    use crate::project_cmds::str_list;

    fn slides(ctx: &Ctx) -> Result<Vec<Slide>, String> {
        block_on(ctx.0.query_slides(&ctx.1, &SlideQuery::default())).map_err(e)
    }

    /// What a person should know before the table is stored.
    fn warnings(plan: &Plan, reach: &Reach, slides: &[Slide]) -> Vec<String> {
        let mut out = Vec::new();
        let mut studies: Vec<_> = slides.iter().map(clinical::catalog_of).collect();
        studies.sort_unstable();
        studies.dedup();
        if plan.plain_numbers && reach.catalog.is_empty() && studies.len() > 1 {
            out.push("Patients are plain numbers here, and the project has slides of more than one study, which may use the same numbers for other people. Name the study this table is about.".into());
        }
        if plan.matched == 0 {
            out.push("No patient of this project is in the table.".into());
        }
        if plan.slides_without_case > 0 {
            out.push(format!(
                "Slides that name no case, and so get no patient data: {}.",
                plan.slides_without_case
            ));
        }
        let left: Vec<String> = plan
            .identifying
            .iter()
            .filter(|i| !i.kept)
            .map(|i| format!("{} (looks like {})", i.column, i.kind))
            .collect();
        if !left.is_empty() {
            out.push(format!(
                "Left out, as they may identify a person: {}.",
                left.join(", ")
            ));
        }
        out
    }

    fn told(plan: &Plan, reach: &Reach, slides: &[Slide]) -> Value {
        let mut out = serde_json::to_value(plan).unwrap_or_default();
        out["warnings"] = json!(warnings(plan, reach, slides));
        out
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
        let csv = patina_catalog::clinical::read(&bytes, &sheet)
            .map_err(|err| format!("{path}: {err}"))?;
        let file = std::path::Path::new(&path)
            .file_name()
            .map_or_else(|| path.clone(), |n| n.to_string_lossy().into_owned());
        let id = format!("file:{file}");
        let slides = slides(&ctx)?;
        let reach = Reach {
            catalog: str_list(&args["study"]),
        };
        let mut wish = Wish {
            patient: opt_str(args, "patient"),
            sample: opt_str(args, "sample"),
            columns: columns(args)?,
            keep,
            reach: reach.clone(),
            published: false,
        };
        // The same file again keeps the mapping a person agreed to, for
        // the columns it still has.
        if wish.columns.is_none()
            && let Some(old) = tables(&ctx)?.into_iter().find(|t| t.id == id)
        {
            let there = clinical_import::plan(&csv, &slides, &wish)?.headers;
            let mut kept = old.columns;
            kept.retain(|c| there.contains(&c.source));
            wish.columns = Some(kept);
        }
        let plan = clinical_import::plan(&csv, &slides, &wish)?;
        let mut out = told(&plan, &reach, &slides);
        out["table"] = id.clone().into();
        if args["dry_run"] == true {
            return Ok(out);
        }
        if plan.matched == 0 {
            return Err("no patient of this project is in the table; nothing was imported".into());
        }
        let origin = Origin {
            from: file.clone(),
            ..Origin::default()
        };
        let name = opt_str(args, "name").unwrap_or(file);
        let t = plan.table(&csv, &id, &name, reach, origin);
        store(v, &ctx, format!("Import {name}"), &[t])?;
        changed(v, out)
    }

    pub fn published(v: &mut dyn Viewer, args: &Value) -> Result<Value, String> {
        let ctx = project(v)?;
        let slides = slides(&ctx)?;
        let only = str_list(&args["tables"]);
        let all = published_for(&slides);
        if let Some(x) = only.iter().find(|x| all.iter().all(|p| p.id != **x)) {
            return Err(format!(
                "no published table {x} is about slides of this project"
            ));
        }
        if all.is_empty() {
            return Err("Patina knows no published patient data for the slides of this project. Import a file instead".into());
        }
        let dry = args["dry_run"] == true;
        if !dry && v.by_person() && args.get("tables").is_none() {
            v.request_project_dialog("published-clinical");
            return Ok(Value::Null);
        }
        let mut new = Vec::new();
        let mut out = Vec::new();
        for p in all
            .into_iter()
            .filter(|p| only.is_empty() || only.contains(&p.id))
        {
            let cases = p.cases(&slides);
            let mut one = json!({
                "table": p.id, "name": p.name, "page": p.page, "licence": p.licence,
                "citation": p.citation, "notes": p.notes,
            });
            let got = if cases.is_empty() {
                Err("the study's slides name no case".to_owned())
            } else {
                patina_catalog::clinical::fetch(p, &cases).and_then(|csv| p.read(csv, &slides))
            };
            match got {
                Ok((plan, _)) if plan.matched == 0 => {
                    one["error"] = "no patient of this project is in the table".into();
                }
                Ok((plan, t)) => {
                    one["plan"] = told(&plan, &t.reach, &slides);
                    new.push(t);
                }
                Err(err) => one["error"] = err.into(),
            }
            out.push(one);
        }
        if dry {
            return Ok(json!({ "tables": out }));
        }
        if new.is_empty() {
            let why = out.iter().find_map(|o| o["error"].as_str());
            return Err(why.unwrap_or("nothing was added").to_owned());
        }
        store(v, &ctx, "Add published patient data".into(), &new)?;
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

fn patients(v: &mut dyn Viewer, args: &Value) -> Result<Value, String> {
    let ctx = project(v)?;
    let conditions: Vec<KvCondition> = match &args["where"] {
        Value::Null => Vec::new(),
        w => serde_json::from_value(w.clone()).map_err(|err| format!("bad where: {err}"))?,
    };
    clinical::check_conditions(&conditions)?;
    let slides = block_on(ctx.0.query_slides(&ctx.1, &SlideQuery::default())).map_err(e)?;
    let all = clinical::patients(&tables(&ctx)?, &slides);
    let of = all.len();
    let found: Vec<_> = all.into_iter().filter(|p| p.matches(&conditions)).collect();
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
    Ok(json!({ "patients": of, "found": found.len(), "shown": shown }))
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
                    let all = tables(&project(v)?)?;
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
                        "where": {"type": "array", "description": "Conditions on shared fields; all must hold. A patient whose value is not stated, or cannot be compared, passes none", "items": {"type": "object", "required": ["key", "op"], "properties": {
                            "key": {"type": "string", "description": "A field's id, from clinical.fields"},
                            "op": {"type": "string", "enum": ["=", "!=", "<", "<=", ">", ">=", "contains", "exists"]},
                            "value": {"type": "string"}
                        }}},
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
            .describe("The project's patients with their slides, samples and shared values, for all studies in it. Each value has the published words beside the comparable one, and detail says what to know before comparing (pathologic or clinical, the grading system). A value of null was published but does not fit the field."),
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
