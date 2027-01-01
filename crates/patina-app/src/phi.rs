//! The PHI check in the app (Phase 10a; see `docs/phi.md`): new local slides
//! are checked in the background as they are read for their thumbnails,
//! and `phi.*` commands check, report and fetch the OCR models. The result is
//! kept with the slide by [`patina_phi::record`]: pairs under the source
//! `phi`, the `needs-review` tag when flagged, and Candidate boxes for writing
//! on the slide.
//!
//! Server projects are checked by their server, which holds the files.

use std::path::Path;
use std::sync::{Arc, Mutex};

use patina_api::{Command, Extension, Menu, Registry, Viewer};
use patina_core::Action as Permission;
use patina_core::project::{ProjectId, ProjectStore, SlideId};
use patina_core::setup;
use patina_phi::images::Ocrs;
use patina_phi::record::{self, Recorded};
use patina_phi::{Options, Report, Rules};
use serde_json::{Value, json};

use crate::loader::block_on;

/// The OCR models, loaded once they are installed and then kept.
static READER: Mutex<Option<Arc<Ocrs>>> = Mutex::new(None);

fn ocr_dir() -> Option<std::path::PathBuf> {
    patina_analysis::model::data_dir().map(|d| patina_phi::models::ocrs_dir(&d))
}

/// The OCR reader, or `None` while the models are not installed.
pub fn reader() -> Option<Arc<Ocrs>> {
    let mut r = READER.lock().ok()?;
    if r.is_none() {
        let dir = ocr_dir().filter(|d| patina_phi::models::ocrs_installed(d))?;
        match Ocrs::load(&dir) {
            Ok(o) => *r = Some(Arc::new(o)),
            Err(e) => log::warn!("PHI check: OCR models did not load: {e}"),
        }
    }
    r.clone()
}

/// Whether a slide URI is a file or folder on this computer that the
/// check can read.
pub fn is_local_file(uri: &str) -> bool {
    !uri.contains("://") && !uri.starts_with("patina:") && Path::new(uri).exists()
}

/// Check one local slide file and keep the result with the slide.
pub fn check_and_record(
    store: &dyn ProjectStore,
    project: &ProjectId,
    slide: &SlideId,
    uri: &str,
    overview: bool,
) -> Result<(Report, Recorded), String> {
    if !is_local_file(uri) {
        return Err(format!(
            "{uri} is not a file on this computer; a server checks its own slides"
        ));
    }
    let rules = Rules::default_rules();
    let reader = reader();
    let report = patina_phi::check_with(
        Path::new(uri),
        &Options {
            rules: &rules,
            reader: reader
                .as_deref()
                .map(|r| r as &dyn patina_phi::images::TextReader),
            overview,
        },
    );
    let done =
        block_on(record::record(store, project, slide, &report)).map_err(|e| e.to_string())?;
    block_on(store.record_phi_check(project, slide, done.flagged)).map_err(|e| e.to_string())?;
    let waiting = [patina_core::project::KEY_PHI_WAITING.to_owned()];
    let one = std::slice::from_ref(slide);
    block_on(store.remove_metadata(project, one, Some(record::SOURCE), &waiting))
        .map_err(|e| e.to_string())?;
    Ok((report, done))
}

/// What a command returns about one report: no file names, masked
/// excerpts only.
fn summary(report: &Report) -> Value {
    json!({
        "status": report.status.as_str(),
        "findings": report.findings.len(),
        "high": report.high(),
        "checked_at": report.checked_at,
        "rules_version": report.rules_version,
        "ocr": report.engines.contains_key("ocr"),
    })
}

pub type Ctx = (Arc<dyn ProjectStore>, ProjectId);

pub(crate) fn project(v: &dyn Viewer) -> Result<Ctx, String> {
    v.project().ok_or_else(|| "no project is open".to_owned())
}

/// The slides a command means: `slides` (ids or names), `all`, or else the
/// selection, or else the open slide.
pub(crate) fn targets(
    v: &dyn Viewer,
    ctx: &Ctx,
    args: &Value,
) -> Result<Vec<patina_core::Slide>, String> {
    let all =
        block_on(ctx.0.query_slides(&ctx.1, &Default::default())).map_err(|e| e.to_string())?;
    if args["all"].as_bool() == Some(true) {
        return Ok(all);
    }
    let wanted: Vec<String> = match args["slides"].as_array() {
        Some(a) => a
            .iter()
            .filter_map(|s| s.as_str().map(str::to_owned))
            .collect(),
        None => {
            let sel = v.project_selection();
            if sel.is_empty() {
                v.open_project_slide_id().into_iter().collect()
            } else {
                sel
            }
        }
    };
    if wanted.is_empty() {
        return Err("no slide: open one, select some, or pass slides or all".into());
    }
    wanted
        .iter()
        .map(|w| {
            all.iter()
                .find(|s| &s.id == w || &s.name == w)
                .cloned()
                .ok_or_else(|| format!("no slide {w} in this project"))
        })
        .collect()
}

fn check(v: &mut dyn Viewer, args: &Value) -> Result<Value, String> {
    let ctx = project(v)?;
    let slides = targets(v, &ctx, args)?;
    if args["background"].as_bool() == Some(true) {
        let (here, not): (Vec<_>, Vec<_>) = slides.into_iter().partition(|s| is_local_file(&s.uri));
        let ids: Vec<SlideId> = here.into_iter().map(|s| s.id).collect();
        if ids.is_empty() {
            return Err(
                "none of these slides is a file on this computer, so they can't be checked here"
                    .into(),
            );
        }
        v.check_phi_in_background(&ids)?;
        let mut said = format!(
            "Checking {} slide{} for PHI",
            ids.len(),
            if ids.len() == 1 { "" } else { "s" }
        );
        if !not.is_empty() {
            said += &format!(
                ". {} can't be checked here: {} not on this computer",
                not.len(),
                if not.len() == 1 {
                    "its file is"
                } else {
                    "their files are"
                }
            );
        }
        v.notify(said);
        let not: Vec<String> = not.into_iter().map(|s| s.id).collect();
        return Ok(json!({ "checking": ids, "not_here": not }));
    }
    let overview = args["overview"].as_bool().unwrap_or(true);
    let open = v.open_project_slide_id();
    let mut out = Vec::new();
    let mut sync_open = false;
    for s in &slides {
        match check_and_record(ctx.0.as_ref(), &ctx.1, &s.id, &s.uri, overview) {
            Ok((report, done)) => {
                sync_open |= done.annotations_changed && open.as_deref() == Some(s.id.as_str());
                let mut r = summary(&report);
                r["slide"] = json!(s.id);
                r["candidates"] = json!(done.candidates);
                out.push(r);
            }
            Err(e) => out.push(json!({"slide": s.id, "error": e})),
        }
    }
    if sync_open && let Some(o) = &open {
        v.sync_open_annotations(o);
    }
    v.project_changed();
    let failed = out.iter().filter(|r| r["error"].is_string()).count();
    let flagged = out.iter().filter(|r| r["status"] == "flagged").count();
    Ok(json!({
        "checked": out.len() - failed,
        "flagged": flagged,
        "failed": failed,
        "ocr": reader().is_some(),
        "slides": out,
    }))
}

const MIN_PART_HELP: &str = "Pieces of tissue smaller than this many mm² are ignored: 0.02 (the default) suits biopsies, 0.25 resections";

/// Slide QC on slide files on this computer: tissue area and outline,
/// blur, folds, pen, brightness, contrast and stain, kept with
/// each slide.
fn qc_check(v: &mut dyn Viewer, args: &Value) -> Result<Value, String> {
    if args["background"].as_bool() == Some(true) {
        return v.slide_qc("start", args);
    }
    let (ctx, options, slides) = qc_plan(v, args)?;
    let open = v.open_project_slide_id();
    let mut out = Vec::new();
    for s in &slides {
        let row = qc_one(ctx.0.as_ref(), &ctx.1, s, &options);
        if row["error"].is_null() && open.as_ref() == Some(&s.id) {
            v.sync_open_annotations(&s.id);
        }
        out.push(row);
    }
    v.project_changed();
    Ok(json!({ "slides": out }))
}

pub type QcPlan = (Ctx, patina_phi::qc::Options, Vec<patina_core::Slide>);

/// What a `qc.check` would measure, and how.
pub fn qc_plan(v: &dyn Viewer, args: &Value) -> Result<QcPlan, String> {
    let ctx = project(v)?;
    let options = patina_phi::qc::Options::from_params(args)?;
    let slides = targets(v, &ctx, args)?;
    Ok((ctx, options, slides))
}

/// Measure one slide and keep the result with it: its row in the reply.
pub fn qc_one(
    store: &dyn ProjectStore,
    project: &ProjectId,
    s: &patina_core::Slide,
    options: &patina_phi::qc::Options,
) -> Value {
    if !is_local_file(&s.uri) {
        return json!({"slide": s.id, "error": "not a file on this computer; a server runs QC on its own slides (workflow.run)"});
    }
    let r = match patina_phi::qc::check_slide(s, options, &|_| true) {
        Ok(r) => r,
        Err(e) => return json!({"slide": s.id, "error": e}),
    };
    let rec = match block_on(patina_phi::qc::record(store, project, &s.id, &r)) {
        Ok(rec) => rec,
        Err(e) => return json!({"slide": s.id, "error": e.to_string()}),
    };
    json!({
        "slide": s.id,
        "tissue_mm2": r.mm2(r.tissue_mm2),
        "usable_mm2": r.mm2(r.usable_mm2),
        "blur": r.blur,
        "fold": r.fold,
        "pen": r.pen,
        "not_outlined": r.not_outlined,
        "brightness": r.brightness,
        "contrast": r.contrast,
        "stain": r.stain,
        "pen_marks": r.pen_marks,
        "tissue_parts": r.tissue.len(),
        "ignored_parts": r.ignored.len(),
        "ignored_mm2": r.mm2(r.ignored_mm2),
        "min_part_mm2": r.min_part_mm2,
        "multiplex": r.multiplex.as_ref().map(|m| m.summary.lines()),
        // What it did to the slide's annotations (N23).
        "annotations": {
            "added": rec.added,
            "removed": rec.removed,
            "note": format!(
                "added {} annotation(s): {} Tissue, {} Ignored, {} of {}{}",
                rec.added,
                r.tissue.len(),
                r.ignored.len(),
                r.artefacts.len() + r.multiplex.as_ref().map_or(0, |m| m.faults.len()),
                if r.multiplex.is_some() { "faults" } else { "blur, folds or pen" },
                if rec.removed > 0 {
                    format!(", replacing {} from an earlier QC run", rec.removed)
                } else {
                    String::new()
                }
            ),
        },
    })
}

fn report(v: &mut dyn Viewer, args: &Value) -> Result<Value, String> {
    let ctx = project(v)?;
    let mut slides = targets(v, &ctx, args)?;
    if slides.len() != 1 {
        return Err("give one slide".into());
    }
    let s = slides.remove(0);
    match record::stored_report(&s) {
        Some(r) => serde_json::to_value(&r).map_err(|e| e.to_string()),
        None => Ok(json!({"status": "unchecked"})),
    }
}

/// Every slide's PHI status, or only those in `state`.
fn status(v: &mut dyn Viewer, args: &Value) -> Result<Value, String> {
    let (store, p) = project(v)?;
    let mut all = block_on(store.phi_states(&p)).map_err(|e| e.to_string())?;
    if let Some(want) = args["state"].as_str().filter(|s| !s.is_empty()) {
        all.retain(|s| s.phi == want);
    }
    let mut counts = serde_json::Map::new();
    for s in &all {
        let n = counts.entry(s.phi.clone()).or_insert(json!(0));
        *n = json!(n.as_u64().unwrap_or(0) + 1);
    }
    Ok(json!({ "counts": counts, "slides": all }))
}

/// Set slides' PHI status. An agent or script may only tighten it
/// (patina_core::setup::PHI_BY_AGENT); a person may also send a slide
/// back to unknown, to be checked again.
fn set(v: &mut dyn Viewer, args: &Value) -> Result<Value, String> {
    let state = args["state"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or("state is required")?
        .to_owned();
    if !v.by_person() {
        setup::phi_by_agent(&state)?;
    }
    let need = setup::phi_by_hand(&state)?;
    if let Some(a) = v.project_access() {
        a.check(need)?;
    }
    let ctx = project(v)?;
    let ids: Vec<String> = targets(v, &ctx, args)?.into_iter().map(|s| s.id).collect();
    // Agents only tighten: a person's contains_phi stays.
    let states = block_on(ctx.0.phi_states(&ctx.1)).map_err(|e| e.to_string())?;
    let looser: Vec<&str> = states
        .iter()
        .filter(|s| ids.contains(&s.slide) && setup::phi_loosens(&s.phi, &state))
        .map(|s| s.slide.as_str())
        .collect();
    if let Some(first) = looser.first() {
        if !v.by_person() {
            setup::phi_by_agent_from(first, "contains_phi", &state)?;
        }
        if let Some(a) = v.project_access() {
            a.check(setup::phi_by_hand("unknown")?)?;
        }
    }
    let reason = args["reason"].as_str().unwrap_or("");
    let n = block_on(ctx.0.set_phi(&ctx.1, &ids, &state, reason)).map_err(|e| e.to_string())?;
    v.project_changed();
    Ok(json!({ "set": n, "state": state }))
}

fn install_models(_v: &mut dyn Viewer, _args: &Value) -> Result<Value, String> {
    let dir = ocr_dir().ok_or("no data folder (set one in Settings or PATINA_DATA_DIR)")?;
    patina_phi::models::install_ocrs(&dir)?;
    Ok(json!({"installed": patina_phi::models::OCRS_MODELS, "ocr": reader().is_some()}))
}

pub struct PhiCommands;

impl Extension for PhiCommands {
    fn name(&self) -> &'static str {
        "phi"
    }

    fn register(&self, r: &mut Registry) {
        let slides = json!({
            "slides": {"type": "array", "items": {"type": "string"}, "description": "Slide ids or names; defaults to the selected slides, else the open slide"},
            "all": {"type": "boolean", "description": "Every slide in the project"}
        });
        let mut check_args = slides.clone();
        check_args["overview"] = json!({"type": "boolean", "description": "Also look for writing on the slide itself (default true)"});
        check_args["background"] = json!({"type": "boolean", "description": "Return at once and check the slides one after another in the background; phi.status follows it. A check cut short by closing the app goes on when the project is opened again"});
        r.add(
            Command::with_args(
                "phi.check",
                "Check for PHI",
                Menu::Review,
                json!({"type": "object", "properties": check_args}),
                check,
            )
            .needs_project()
            .requires(Permission::Annotate)
            .describe("Check slide files on this computer for PHI: every metadata field, the file name, label and macro text and barcodes, and writing on the slide. Keeps the result with each slide (pairs under source phi), tags flagged slides needs-review and adds Candidate boxes where writing is. Returns each slide's status and finding count; excerpts stay masked. A clean result is not a certificate."),
        );
        r.add(
            Command::with_args(
                "qc.dialog",
                "Slide QC…",
                Menu::Analyze,
                json!({"type": "object", "properties": {
                    "min_part_mm2": {"type": "number", "description": MIN_PART_HELP},
                    "close": {"type": "boolean", "description": "Close the dialog instead"}
                }}),
                |v, args| v.slide_qc("dialog", args),
            )
            .needs_project()
            .describe("Open the Slide QC dialog: pick the smallest piece of tissue that counts, then check this slide, the selected ones or all of them (qc.check)."),
        );
        let mut qc_args = slides.clone();
        qc_args["min_part_mm2"] = json!({"type": "number", "description": MIN_PART_HELP});
        for (k, help) in [
            (
                "faults",
                "Multiplex slides: the faults that matter (blur, fold, debris, glow, specks, dim, lost, weak-stain; default all), a list or text with commas; \"fold: strict\" sets one apart",
            ),
            (
                "strictness",
                "Multiplex slides: lenient, standard (default) or strict",
            ),
            (
                "markers",
                "Multiplex slides: the markers that matter, by channel name (default all)",
            ),
            (
                "nuclear",
                "Multiplex slides: the nuclear stain's channel, if not recognised",
            ),
            (
                "autofluorescence",
                "Multiplex slides: the autofluorescence channel, if not recognised",
            ),
        ] {
            qc_args[k] = if matches!(k, "faults" | "markers") {
                json!({"type": ["array", "string"], "items": {"type": "string"}, "description": help})
            } else {
                json!({"type": "string", "description": help})
            };
        }
        qc_args["background"] = json!({"type": "boolean", "description": "Return at once and measure in the background; the Slide QC dialog and qc.status follow it"});
        r.add(
            Command::with_args(
                "qc.check",
                "Run slide QC",
                Menu::Analyze,
                json!({"type": "object", "properties": qc_args}),
                qc_check,
            )
            .hidden()
            .needs_project()
            .requires(Permission::Annotate)
            .describe("Slide QC on slide files on this computer. Outlines as annotations, replacing those of an earlier QC run (the reply says how many): the tissue (Tissue, pale tissue such as fat included, holes over empty glass left open), pieces too small to count (Ignored), and Out of focus, Fold and Pen areas. Measures tissue and usable tissue (mm²), the share of the tissue each problem covers, brightness, contrast, mean stain colour and pen marks. On a slide without pixels of 2.6 µm or finer the problems are not outlined, and not_outlined says why. Kept with each slide as pairs under source qc, which slide QC workflows read. Bubbles are not looked for. Outlines can be wrong or missing: a person decides. A multiplex slide is checked with other rules: areas of 333 µm with blur, folds, debris, glow, antibody specks, a dim patch, lost tissue or a weak stain are outlined, and multiplex says how much of the tissue each marker can be read in. Each area is compared with the rest of its slide, so a fault over the whole slide is not found, and the settings are a starting point that each lab checks for itself (template mxif-qc-check, on a server)."),
        );
        r.add(
            Command::with_args(
                "qc.status",
                "Slide QC progress",
                Menu::Analyze,
                json!({"type": "object", "properties": {"stop": {"type": "boolean", "description": "Stop after the slide being measured"}}}),
                |v, args| v.slide_qc("status", args),
            )
            .hidden()
            .describe("The slide QC running in the background, or the last one: whether it runs, how many slides are done, and each one's reply as qc.check gives it."),
        );
        r.add(
            Command::with_args(
                "phi.report",
                "PHI report",
                Menu::Review,
                json!({"type": "object", "properties": slides}),
                report,
            )
            .read_only()
            .hidden()
            .needs_project()
            .describe("One slide's last PHI check report: status, findings with masked excerpts, and regions on its images. {status: unchecked} when it has not been checked."),
        );
        r.add(
            Command::with_args(
                "phi.status",
                "PHI status",
                Menu::Review,
                json!({"type": "object", "properties": {
                    "state": {"type": "string", "enum": setup::PHI_STATES, "description": "Only slides in this state"}
                }}),
                status,
            )
            .read_only()
            .hidden()
            .needs_project()
            .describe(setup::PHI_STATUS_HELP),
        );
        r.add(
            Command::with_args(
                "phi.set",
                "Set PHI status",
                Menu::Review,
                {
                    let mut s = setup::set_phi_schema(false, "Slide ids or names; defaults to the selected slides, else the open slide");
                    // A person may also send slides back to be checked again.
                    s["properties"]["state"]["enum"] = json!(["flagged", "contains_phi", "unknown"]);
                    s["required"] = json!(["state"]);
                    s
                },
                set,
            )
            .hidden()
            .needs_project()
            .requires(Permission::Annotate)
            .describe("Mark slides 'flagged' (likely PHI; say why in reason) or 'contains_phi' (a person confirmed PHI is present and the data is meant to be identified). Agents and scripts can tighten a status but never clear one: 'unknown' (check again) is a person's, 'no_findings' comes only from the PHI check and 'deidentified' only from a person who certifies it."),
        );
        r.add(
            Command::with_args(
                "phi.install-models",
                "Download PHI check OCR models",
                Menu::Review,
                json!({"type": "object"}),
                install_models,
            )
            .describe("Download the OCR models the PHI check uses to read label and macro text (ocrs, about 12 MB) from the ocrs project's own storage, pinned by size and SHA-256, into the data folder."),
        );
    }
}
